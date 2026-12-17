//! Exportação do que a pessoa escolheu: um arquivo sai como ele mesmo; vários, num ZIP só
//! (ou soltos numa pasta, se preferir). O conteúdo é lido do disco na hora, conferido, e o
//! que foi gravado é relido antes de receber o nome final.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use lazaro_sink::{Crc32, DestCheck, PendingFile, Span, Times, ZipTimes, ZipWriter, names};

use crate::analyze::{Analysis, Fs, Part};
use crate::fmt;
use crate::location::Location;
use crate::model::{Condition, Item};
use crate::read::{ReadStats, Reader};
use crate::tree::ROOT;
use crate::view::{Row, View};

/// Um arquivo a exportar e o caminho dele dentro do ZIP ou da pasta (`Fotos/a.jpg`).
#[derive(Debug, Clone)]
pub struct Entry {
    pub item: Item,
    pub path: String,
}

#[derive(Debug, Clone)]
pub enum Target {
    /// Um arquivo só: pasta e nome.
    File(PathBuf, String),
    /// Um ZIP: pasta e nome.
    Zip(PathBuf, String),
    /// Arquivos soltos, com as subpastas.
    Folder(PathBuf),
}

impl Target {
    pub fn dir(&self) -> &Path {
        match self {
            Target::File(d, _) | Target::Zip(d, _) | Target::Folder(d) => d,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    /// Lendo tudo para a memória antes de gravar no mesmo disco.
    Reading,
    Writing,
    Verifying,
}

impl Phase {
    pub fn label(self) -> &'static str {
        match self {
            Phase::Reading => "Lendo o conteúdo para a memória",
            Phase::Writing => "Gravando",
            Phase::Verifying => "Conferindo o que foi gravado",
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Outcome {
    /// O arquivo, o ZIP ou a pasta.
    pub path: PathBuf,
    pub saved: usize,
    pub bytes: u64,
    /// (arquivo, motivo) do que não foi gravado.
    pub failed: Vec<(String, String)>,
    /// (arquivo, aviso) do que foi gravado com ressalva.
    pub warnings: Vec<(String, String)>,
}

/// O que se sabe do destino antes de gravar.
#[derive(Debug, Clone)]
pub struct Check {
    pub dest: DestCheck,
    /// Gravar ali pode ocupar o espaço de outros arquivos apagados.
    pub same_storage: bool,
    /// Impede a gravação.
    pub problem: Option<String>,
}

/// Confere o destino sem criar nada.
pub fn check(loc: &Location, entries: &[Entry], target: &Target) -> Result<Check, String> {
    let dest = lazaro_sink::dest::check(target.dir()).map_err(|e| e.to_string())?;
    let same_storage = loc.shares_storage_with(dest.volume.as_deref());
    let total: u64 = entries.iter().map(|e| e.item.size).sum();
    let biggest = match target {
        Target::Zip(..) => total,
        _ => entries.iter().map(|e| e.item.size).max().unwrap_or(0),
    };
    // folga para índices do ZIP e do sistema de arquivos
    let needed = total + entries.len() as u64 * 1024 + (16 << 20);
    let memory = available_memory();
    let problem = if entries.is_empty() {
        Some("Nenhum dos arquivos escolhidos tem conteúdo para recuperar.".to_string())
    } else if dest.free_bytes.is_some_and(|f| f < needed) {
        Some(format!(
            "Não há espaço: são necessários {} e o destino tem {} livres.",
            fmt::size(needed),
            fmt::size(dest.free_bytes.unwrap_or(0))
        ))
    } else if dest.max_4gb && biggest >= 0xFFFF_FFFF {
        Some(
            "O destino usa FAT32, que não aceita arquivos de 4 GB ou mais. Escolha outra unidade."
                .to_string(),
        )
    } else if same_storage && memory.is_some_and(|m| total > m / 10 * 8) {
        Some(format!(
            "Para gravar na mesma unidade, o conteúdo precisa caber na memória antes ({} livres \
             agora), e a seleção tem {}. Escolha outra unidade ou menos arquivos.",
            fmt::size(memory.unwrap_or(0)),
            fmt::size(total)
        ))
    } else {
        None
    };
    Ok(Check {
        dest,
        same_storage,
        problem,
    })
}

fn available_memory() -> Option<u64> {
    #[cfg(windows)]
    {
        lazaro_io::available_memory()
    }
    #[cfg(not(windows))]
    {
        None
    }
}

impl Analysis {
    /// Arquivos que a seleção representa: pastas entram com tudo o que passa no filtro.
    /// Devolve também quantos ficaram de fora por não terem conteúdo.
    pub fn selection(&self, rows: &[Row], view: &View) -> (Vec<Entry>, usize) {
        let mut ids: Vec<u32> = Vec::new();
        let mut seen = HashSet::new();
        let mut base: Option<Vec<u32>> = None;
        let mut meet = |node: u32| {
            let chain = self.tree.chain(node);
            base = Some(match base.take() {
                None => chain,
                Some(b) => {
                    let same = b.iter().zip(&chain).take_while(|(x, y)| x == y).count();
                    b.into_iter().take(same).collect()
                }
            });
        };
        for r in rows {
            match *r {
                Row::Item(i) => {
                    if let (Some(it), true) = (self.item(i), seen.insert(i)) {
                        meet(it.node);
                        ids.push(i);
                    }
                }
                Row::Folder(n) => {
                    meet(self.tree.node(n).map_or(ROOT, |x| x.parent));
                    for f in view.flat(self, n) {
                        if let Row::Item(i) = f {
                            if seen.insert(i) {
                                ids.push(i);
                            }
                        }
                    }
                }
            }
        }
        let depth = base.map_or(1, |b| b.len());
        let mut skipped = 0;
        let mut chosen = Vec::new();
        let mut dirs = HashSet::new();
        for i in ids {
            let Some(it) = self.item(i) else { continue };
            if !it.condition.recoverable() {
                skipped += 1;
                continue;
            }
            let mut dir = String::new();
            for n in self.tree.chain(it.node).into_iter().skip(depth) {
                if let Some(n) = self.tree.node(n) {
                    dir.push_str(&names::sanitize_component(&n.name));
                    dirs.insert(dir.to_lowercase());
                    dir.push('/');
                }
            }
            chosen.push((i, dir));
        }
        let mut used = dirs;
        let mut out = Vec::new();
        for (i, dir) in chosen {
            let Some(it) = self.item(i) else { continue };
            let name = names::sanitize_component(&it.name);
            let mut path = format!("{dir}{name}");
            let mut n = 2;
            while !used.insert(path.to_lowercase()) {
                path = format!("{dir}{}", names::with_counter(&name, n));
                n += 1;
            }
            out.push(Entry {
                item: it.clone(),
                path,
            });
        }
        (out, skipped)
    }

    /// Nome sugerido para o ZIP.
    pub fn zip_name(&self, rows: &[Row]) -> String {
        let one = match rows {
            [Row::Folder(n)] => self.tree.node(*n).map(|n| n.name.clone()),
            _ => None,
        };
        format!(
            "{}.zip",
            names::sanitize_component(&one.unwrap_or_else(|| "Arquivos recuperados".into()))
        )
    }
}

/// Espaço ainda livre segundo o Windows, para notar o que mudou depois da análise.
struct LiveCheck<'a> {
    parts: &'a [Part],
    bitmap: Option<Vec<u8>>,
}

impl LiveCheck<'_> {
    fn new<'a>(loc: &Location, parts: &'a [Part]) -> LiveCheck<'a> {
        let bitmap = match parts {
            [p] if p.fs == Fs::Ntfs && p.offset == 0 => loc.system_bitmap(p.len / p.cluster_size),
            _ => None,
        };
        LiveCheck { parts, bitmap }
    }

    /// Porcentagem do conteúdo ainda em espaço livre.
    fn free_pct(&self, it: &Item) -> Option<u64> {
        let (map, part) = (self.bitmap.as_ref()?, self.parts.first()?);
        let (mut free, mut total) = (0u64, 0u64);
        for e in it.extents() {
            let Some(at) = e.at else { continue };
            let first = at / part.cluster_size;
            for c in first..(at + e.len).div_ceil(part.cluster_size) {
                total += 1;
                let used = map
                    .get((c / 8) as usize)
                    .is_none_or(|b| b >> (c % 8) & 1 == 1);
                free += u64::from(!used);
            }
        }
        (free * 100).checked_div(total)
    }
}

/// Executa a exportação. `to_memory` lê tudo antes de gravar o primeiro byte (obrigatório
/// quando o destino fica na mesma unidade da origem).
pub fn run(
    loc: &Location,
    parts: &[Part],
    entries: &[Entry],
    target: &Target,
    to_memory: bool,
    progress: &mut dyn FnMut(Phase, u64, u64),
    stop: &(dyn Fn() -> bool + Sync),
) -> Result<Outcome, String> {
    let reader = Reader::new(loc.source(), parts);
    let live = LiveCheck::new(loc, parts);
    let total: u64 = entries.iter().map(|e| e.item.size).sum();
    let mut out = Outcome::default();

    // 1) descarta o que outro programa ocupou desde a análise
    let mut todo: Vec<&Entry> = Vec::new();
    for e in entries {
        let now = match e.item.condition {
            Condition::Existing => None,
            _ => live.free_pct(&e.item),
        };
        match now {
            Some(0) => out.failed.push((
                e.path.clone(),
                "o espaço foi ocupado por outro arquivo depois da análise".into(),
            )),
            Some(p) if p < u64::from(e.item.free_pct) => {
                out.warnings.push((
                    e.path.clone(),
                    format!("parte do espaço foi ocupada depois da análise ({p}% ainda livre)"),
                ));
                todo.push(e);
            }
            _ => todo.push(e),
        }
    }

    // 2) leitura antecipada, quando o destino é a mesma unidade
    let mut memory: Vec<Option<Vec<u8>>> = Vec::new();
    if to_memory {
        let mut done = 0u64;
        for e in &todo {
            let mut buf = Vec::new();
            buf.try_reserve_exact(e.item.size as usize)
                .map_err(|_| "memória insuficiente para ler a seleção antes de gravar")?;
            let r = reader.stream(
                &e.item,
                &mut |c| {
                    buf.extend_from_slice(c);
                    done += c.len() as u64;
                    progress(Phase::Reading, done, total);
                    Ok(())
                },
                &|| stop(),
            );
            if stop() {
                return Err("cancelado".into());
            }
            memory.push(accept(&mut out, e, r).then_some(buf));
        }
    }

    // 3) gravação
    let mut w = Writer::open(target)?;
    let mut done = 0u64;
    for (i, e) in todo.iter().enumerate() {
        if stop() {
            return Err("cancelado".into());
        }
        let ready = memory.get_mut(i).map(Option::take);
        if matches!(ready, Some(None)) {
            continue; // já consta como falha
        }
        w.begin(e)?;
        let mut write_error = None;
        let base = done;
        let result = match ready.flatten() {
            Some(data) => {
                for c in data.chunks(1 << 20) {
                    if stop() {
                        return Err("cancelado".into());
                    }
                    w.write(c)?;
                    done += c.len() as u64;
                    progress(Phase::Writing, done, total);
                }
                true
            }
            None => {
                let r = reader.stream(
                    &e.item,
                    &mut |c| {
                        if let Err(m) = w.write(c) {
                            write_error = Some(m.clone());
                            return Err(m);
                        }
                        done += c.len() as u64;
                        progress(Phase::Writing, done, total);
                        Ok(())
                    },
                    &|| stop(),
                );
                if let Some(m) = write_error {
                    return Err(m); // destino com problema: não adianta seguir
                }
                if stop() {
                    return Err("cancelado".into());
                }
                accept(&mut out, e, r)
            }
        };
        if result {
            let size = done - base;
            let saved = w.end(e, &mut |n| progress(Phase::Verifying, n, size))?;
            out.saved += 1;
            out.bytes += size;
            if let Some(p) = saved {
                out.path = p;
            }
        } else {
            w.cancel()?;
        }
    }
    if out.saved == 0 {
        let why = out.failed.first().map(|(n, m)| format!("{n}: {m}."));
        return Err(why.unwrap_or_else(|| "nada foi recuperado.".into()));
    }
    let size = w.written();
    if let Some(p) = w.finish(&mut |n| progress(Phase::Verifying, n, size))? {
        out.path = p;
    }
    Ok(out)
}

/// O que foi lido serve? Registra falhas e avisos.
fn accept(out: &mut Outcome, e: &Entry, r: Result<ReadStats, String>) -> bool {
    let st = match r {
        Ok(st) => st,
        Err(m) => {
            out.failed.push((e.path.clone(), m));
            return false;
        }
    };
    if st.all_zero() {
        out.failed.push((
            e.path.clone(),
            "todo o conteúdo no disco é zero; não havia o que recuperar".into(),
        ));
        return false;
    }
    let mut warn = |m: String| out.warnings.push((e.path.clone(), m));
    if st.unreadable > 0 {
        warn(format!(
            "{} não puderam ser lidos e viraram zeros",
            fmt::size(st.unreadable)
        ));
    }
    if st.from_disk > 0 && st.zero * 10 > st.from_disk * 3 {
        let pct = (st.zero * 100).checked_div(st.from_disk).unwrap_or(0);
        warn(format!("{pct}% do conteúdo no disco é zero"));
    }
    match e.item.condition {
        Condition::Partial => warn("condição parcial: pode abrir com defeitos".into()),
        Condition::Doubtful => warn("o conteúdo pode ser de outro arquivo".into()),
        _ => {}
    }
    true
}

/// Arquivo aberto no modo solto: o temporário e o CRC do que já entrou.
type Loose = (PendingFile, Crc32);

enum Writer<'a> {
    Zip(Box<ZipWriter>),
    Files {
        target: &'a Target,
        current: Option<Loose>,
    },
}

impl Writer<'_> {
    fn open(target: &Target) -> Result<Writer<'_>, String> {
        Ok(match target {
            Target::Zip(dir, name) => {
                let f = PendingFile::create(dir, name).map_err(|e| e.to_string())?;
                Writer::Zip(Box::new(ZipWriter::new(f)))
            }
            _ => Writer::Files {
                target,
                current: None,
            },
        })
    }

    fn begin(&mut self, e: &Entry) -> Result<(), String> {
        let it = &e.item;
        match self {
            Writer::Zip(z) => {
                let ntfs =
                    it.modified
                        .plausible()
                        .then_some((it.modified.0, it.accessed.0, it.created.0));
                let times = ZipTimes {
                    dos: fmt::dos_date_time(it.modified),
                    ntfs,
                };
                z.begin(&e.path, times).map_err(|e| e.to_string())
            }
            Writer::Files { target, current } => {
                let f = match target {
                    Target::File(dir, name) => PendingFile::create(dir, name),
                    t => {
                        let mut dir = t.dir().to_path_buf();
                        let (sub, name) = e.path.rsplit_once('/').unwrap_or(("", &e.path));
                        dir.extend(sub.split('/').filter(|c| !c.is_empty()));
                        PendingFile::create(&dir, name)
                    }
                };
                *current = Some((f.map_err(|e| e.to_string())?, Crc32::new()));
                Ok(())
            }
        }
    }

    fn write(&mut self, data: &[u8]) -> Result<(), String> {
        let r = match self {
            Writer::Zip(z) => z.write_all(data),
            Writer::Files {
                current: Some((f, crc)),
                ..
            } => {
                crc.update(data);
                f.write_all(data)
            }
            Writer::Files { .. } => Ok(()),
        };
        r.map_err(|e| format!("falha ao gravar no destino: {e}"))
    }

    fn cancel(&mut self) -> Result<(), String> {
        match self {
            Writer::Zip(z) => z.cancel().map_err(|e| e.to_string()),
            Writer::Files { current, .. } => {
                *current = None;
                Ok(())
            }
        }
    }

    fn end(&mut self, e: &Entry, progress: &mut dyn FnMut(u64)) -> Result<Option<PathBuf>, String> {
        match self {
            Writer::Zip(z) => z.end().map(|_| None).map_err(|e| e.to_string()),
            Writer::Files { target, current } => {
                let Some((f, crc)) = current.take() else {
                    return Ok(None);
                };
                let times = Times {
                    created: e.item.created,
                    modified: e.item.modified,
                    accessed: e.item.accessed,
                };
                let span = Span {
                    offset: 0,
                    len: f.written(),
                    crc: crc.finish(),
                };
                let p = f
                    .commit(Some(times), &[span], progress)
                    .map_err(|e| e.to_string())?;
                Ok(Some(match target {
                    Target::Folder(d) => d.clone(),
                    _ => p,
                }))
            }
        }
    }

    fn written(&self) -> u64 {
        match self {
            Writer::Zip(z) => z.written(),
            Writer::Files { .. } => 0,
        }
    }

    fn finish(self, progress: &mut dyn FnMut(u64)) -> Result<Option<PathBuf>, String> {
        match self {
            Writer::Zip(z) => z.commit(progress).map(Some).map_err(|e| e.to_string()),
            Writer::Files { .. } => Ok(None),
        }
    }
}
