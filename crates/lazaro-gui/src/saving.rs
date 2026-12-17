//! Recuperar: escolher o destino, avisar dos riscos, gravar e dizer o que aconteceu.

use std::path::{Path, PathBuf};

use lazaro_app::export::{self, Entry, Outcome, Phase, Target};
use lazaro_app::{Row, explain, fmt};

use crate::com::{Dialog, Pick, alert, dialog, pick};
use crate::ffi::*;
use crate::frame;
use crate::jobs::{SaveJob, Stop, run_save};
use crate::list;
use crate::state::{Saving, edit, post, read, wins};

/// Como gravar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum How {
    /// Um arquivo sai como ele mesmo; vários, num ZIP.
    Auto,
    /// Arquivos soltos numa pasta.
    Loose,
}

fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{} {many}", fmt::count(n as u64))
    }
}

pub fn start(how: How) {
    let main = wins().main;
    if read(|s| s.saving.is_some()) {
        return;
    }
    let rows = list::selected_rows();
    if rows.is_empty() {
        alert(
            main,
            "Nada selecionado",
            "Clique num arquivo ou numa pasta. Use Ctrl ou Shift para escolher vários.",
        );
        return;
    }
    let (entries, skipped, zip) = read(|s| match &s.an {
        Some(a) => {
            let (e, k) = a.selection(&rows, &s.view);
            (e, k, a.zip_name(&rows))
        }
        None => (Vec::new(), 0, String::new()),
    });
    if entries.is_empty() {
        explain_nothing(&rows);
        return;
    }
    loop {
        let Some(target) = choose(main, how, &entries, &rows, &zip) else {
            return;
        };
        match confirm(main, &entries, &target, skipped) {
            Answer::Go(to_memory) => {
                launch(entries, target, to_memory);
                return;
            }
            Answer::Again => {}
            Answer::Cancel => return,
        }
    }
}

/// A seleção não tem conteúdo: diz por quê.
fn explain_nothing(rows: &[Row]) {
    let why = read(|s| {
        let a = s.an.as_ref()?;
        rows.iter()
            .find_map(|r| s.item(*r))
            .map(|it| explain::reason(it, a.trims))
    });
    alert(
        wins().main,
        "Não há conteúdo para recuperar",
        &why.unwrap_or_else(|| "Os arquivos escolhidos não têm mais conteúdo no disco.".into()),
    );
}

fn choose(main: HWND, how: How, entries: &[Entry], rows: &[Row], zip: &str) -> Option<Target> {
    let split = |p: PathBuf| -> Option<(PathBuf, String)> {
        let name = p.file_name()?.to_string_lossy().into_owned();
        Some((p.parent()?.to_path_buf(), name))
    };
    if how == How::Loose {
        let t = "Escolha a pasta onde gravar os arquivos recuperados";
        return pick(main, Pick::Folder, t, "", &[]).map(Target::Folder);
    }
    // uma pasta com um arquivo só continua sendo uma pasta: vira ZIP
    let single = rows.iter().all(|r| matches!(r, Row::Item(_)));
    match entries {
        [one] if single => {
            let name = lazaro_sink::names::sanitize_component(&one.item.name);
            let ext = lazaro_app::kinds::ext_of(&name);
            let pattern = format!("*.{ext}");
            let mut filters = Vec::new();
            if !ext.is_empty() {
                filters.push(("Mesmo tipo do original", pattern.as_str()));
            }
            filters.push(("Todos os arquivos", "*.*"));
            let p = pick(main, Pick::Save, "Recuperar arquivo", &name, &filters)?;
            let (d, mut n) = split(p)?;
            if !ext.is_empty() && lazaro_app::kinds::ext_of(&n) != ext {
                n = format!("{n}.{ext}");
            }
            Some(Target::File(d, n))
        }
        _ => {
            let filters = [("Arquivo ZIP", "*.zip")];
            let p = pick(
                main,
                Pick::Save,
                "Recuperar selecionados num ZIP",
                zip,
                &filters,
            )?;
            let (d, mut n) = split(p)?;
            if !n.to_lowercase().ends_with(".zip") {
                n.push_str(".zip");
            }
            Some(Target::Zip(d, n))
        }
    }
}

enum Answer {
    /// Gravar; `true` = ler tudo para a memória antes.
    Go(bool),
    Again,
    Cancel,
}

fn confirm(main: HWND, entries: &[Entry], target: &Target, skipped: usize) -> Answer {
    let Some(loc) = read(|s| s.loc.clone()) else {
        return Answer::Cancel;
    };
    let check = match export::check(&loc, entries, target) {
        Ok(c) => c,
        Err(m) => {
            alert(main, "Este destino não serve", &m);
            return Answer::Again;
        }
    };
    if let Some(p) = check.problem {
        let d = Dialog {
            icon: IDI_WARN,
            title: "Não dá para gravar aí",
            text: &p,
            more: "",
            buttons: &["Escolher outro lugar", "Cancelar"],
            default: 0,
        };
        return match dialog(main, &d) {
            Some(0) => Answer::Again,
            _ => Answer::Cancel,
        };
    }
    let bytes: u64 = entries.iter().map(|e| e.item.size).sum();
    if check.same_storage {
        let text = format!(
            "O destino fica na mesma unidade que está sendo recuperada. Gravar ali pode ocupar o \
             espaço de outros arquivos apagados e destruí-los de vez.\n\nSe continuar, o Lázaro \
             lê {} ({}) para a memória antes de gravar o primeiro byte, para não estragar o que \
             você escolheu. Se puder, use outro disco, um pendrive ou um cartão.",
            plural(entries.len(), "arquivo", "arquivos"),
            fmt::size(bytes)
        );
        let d = Dialog {
            icon: IDI_WARN,
            title: "Gravar na mesma unidade é arriscado",
            text: &text,
            more: "",
            buttons: &["Escolher outro lugar", "Gravar assim mesmo", "Cancelar"],
            default: 0,
        };
        return match dialog(main, &d) {
            Some(0) => Answer::Again,
            Some(1) => Answer::Go(true),
            _ => Answer::Cancel,
        };
    }
    if skipped > 0 {
        let text = format!(
            "{} ({}) serão gravados. {} sem conteúdo ficam de fora.",
            plural(entries.len(), "arquivo", "arquivos"),
            fmt::size(bytes),
            plural(skipped, "arquivo", "arquivos")
        );
        let d = Dialog {
            icon: IDI_INFO,
            title: "Parte da seleção não tem mais conteúdo",
            text: &text,
            more: "",
            buttons: &["Recuperar", "Cancelar"],
            default: 0,
        };
        if dialog(main, &d) != Some(0) {
            return Answer::Cancel;
        }
    }
    Answer::Go(false)
}

fn launch(entries: Vec<Entry>, target: Target, to_memory: bool) {
    let stop = Stop::default();
    let job = edit(|s| {
        let a = s.an.as_ref()?;
        let job = SaveJob {
            loc: s.loc.clone()?,
            parts: a.parts.clone(),
            entries,
            target,
            to_memory,
        };
        s.saving = Some(Saving {
            phase: if to_memory {
                Phase::Reading
            } else {
                Phase::Writing
            },
            done: 0,
            total: 0,
            stop: stop.clone(),
        });
        Some(job)
    });
    if let (Some(job), Some(p)) = (job, post()) {
        run_save(&p, job, stop);
    }
    frame::refresh_bottom();
}

/// Terminou: conta o resultado.
pub fn finished(r: Result<Outcome, String>) {
    let main = wins().main;
    edit(|s| s.saving = None);
    frame::refresh_bottom();
    let o = match r {
        Ok(o) => o,
        Err(m) if m == "cancelado" => return,
        Err(m) => {
            alert(main, "Nada foi gravado", &m);
            return;
        }
    };
    let total = o.saved + o.failed.len();
    let title = if o.failed.is_empty() {
        match o.saved {
            1 => "Arquivo recuperado".to_string(),
            n => format!("{} arquivos recuperados", fmt::count(n as u64)),
        }
    } else {
        format!(
            "{} de {} arquivos recuperados",
            fmt::count(o.saved as u64),
            fmt::count(total as u64)
        )
    };
    let mut text = format!(
        "{}\n{} gravados e conferidos: o que está no destino é igual ao que foi lido do disco.",
        o.path.display(),
        fmt::size(o.bytes)
    );
    if !o.warnings.is_empty() {
        text.push_str(&format!(
            "\n\n{} com ressalvas; abra e confira.",
            plural(o.warnings.len(), "aviso", "avisos")
        ));
    }
    let mut more: Vec<String> = Vec::new();
    for (n, m) in &o.failed {
        more.push(format!("Não gravado: {n}\n{m}"));
    }
    for (n, m) in &o.warnings {
        more.push(format!("{n}\n{m}"));
    }
    let hidden = more.len().saturating_sub(12);
    more.truncate(12);
    if hidden > 0 {
        more.push(format!("… e mais {hidden}."));
    }
    let more = more.join("\n\n");
    let d = Dialog {
        icon: if o.failed.is_empty() {
            IDI_INFO
        } else {
            IDI_WARN
        },
        title: &title,
        text: &text,
        more: &more,
        buttons: &["Abrir pasta", "Fechar"],
        default: 0,
    };
    if dialog(main, &d) == Some(0) {
        reveal(&o.path);
    }
}

/// Abre o Explorer com o arquivo selecionado.
fn reveal(p: &Path) {
    let main = wins().main;
    if p.is_dir() {
        shell_execute(main, "open", &p.display().to_string(), "");
    } else {
        let args = format!("/select,\"{}\"", p.display());
        shell_execute(main, "open", "explorer.exe", &args);
    }
}
