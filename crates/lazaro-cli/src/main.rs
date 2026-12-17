//! Linha de comando do Lázaro: o mesmo motor da janela, para scripts e terminais.

#![cfg_attr(
    not(test),
    deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)
)]

mod args;

use std::io::{IsTerminal, Write};
use std::path::PathBuf;
use std::time::Instant;

use args::Args;
use lazaro_app::export::{self, Target};
use lazaro_app::fmt::{count, date_time, left, right, size};
use lazaro_app::{
    Analysis, AnalyzeOptions, Location, Row, Show, View, analyze, deep, explain, view,
};

const HELP: &str = "\
Lázaro: recupera arquivos apagados. Só lê a unidade de origem; só grava o que você pedir.

  lazaro unidades
      Lista unidades, discos, partições sem letra e cópias de sombra.

  lazaro analisar ORIGEM [--profunda] [FILTROS] [--ordem CAMPO] [--limite N]
      Procura arquivos apagados e mostra a lista.

  lazaro ver ORIGEM --id ID [--profunda]
      Mostra os detalhes de um arquivo e o que esperar dele.

  lazaro recuperar ORIGEM --para PASTA (--id ID[,ID...] | FILTROS) [--profunda] [--solto]
      Um arquivo é salvo como ele mesmo; vários viram um ZIP. Com --solto, saem soltos.

ORIGEM   C:   |   \\\\.\\PhysicalDrive1   |   caminho de uma imagem (.img, .dd, .raw)

FILTROS
  --nome TEXTO      palavras do nome; aceita *.jpg, \"frase exata\" e -excluir
  --tipo LISTA      imagem, video, audio, documento, compactado, programa, outro
  --ext EXT         só uma extensão
  --min T, --max T  tamanho (ex.: 500KB, 2GB)
  --depois D, --antes D   data de modificação (AAAA-MM-DD)
  --melhores        só condição ótima ou boa
  --perdidos        só o que não tem mais conteúdo
  --tudo            tudo, com ou sem conteúdo

OUTRAS
  --existentes      inclui os arquivos que não foram apagados
  --ordem CAMPO     tamanho (padrão), nome, data, tipo, condicao
  --limite N        linhas mostradas (padrão 100; 0 = todas)
  --mesma-unidade   permite gravar na unidade analisada (lê tudo para a memória antes)
  --sim             não pergunta antes de gravar";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => {}
        Err(m) => {
            eprintln!("Erro: {m}");
            std::process::exit(1);
        }
    }
}

fn run(args: &[String]) -> Result<(), String> {
    let Some((cmd, rest)) = args.split_first() else {
        println!("{HELP}");
        return Ok(());
    };
    match cmd.as_str() {
        "unidades" => drives(),
        "analisar" => list(&Args::parse(rest)?),
        "ver" => show(&Args::parse(rest)?),
        "recuperar" => recover(&Args::parse(rest)?),
        "ajuda" | "--help" | "-h" => {
            println!("{HELP}");
            Ok(())
        }
        "--version" | "-V" | "versao" => {
            println!("Lázaro {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        c => Err(format!(
            "comando desconhecido: {c} (use `lazaro ajuda` para ver os comandos)"
        )),
    }
}

fn drives() -> Result<(), String> {
    for d in lazaro_io::list_devices() {
        let kind = match d.seek_penalty {
            Some(false) => "SSD",
            Some(true) => "HD",
            None => "",
        };
        let mut about: Vec<String> = [&d.filesystem, kind, d.bus]
            .iter()
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .collect();
        if let Some(t) = d.total_bytes {
            about.push(size(t));
        }
        if d.trim == Some(true) {
            about.push("TRIM ativo".into());
        }
        println!(
            "{}\n    {}\n    {}",
            lazaro_app::location::device_title(&d),
            about.join(" · "),
            d.letter().map_or(d.path.clone(), |c| format!("{c}:"))
        );
    }
    Ok(())
}

/// Linha de progresso, só quando há alguém olhando.
struct Meter {
    on: bool,
    last: Option<Instant>,
}

impl Meter {
    fn new() -> Meter {
        Meter {
            on: std::io::stderr().is_terminal(),
            last: None,
        }
    }

    fn show(&mut self, label: &str, done: u64, total: u64) {
        let recent = self.last.is_some_and(|t| t.elapsed().as_millis() < 150);
        if !self.on || (recent && done < total) {
            return;
        }
        self.last = Some(Instant::now());
        let pct = (done * 100)
            .checked_div(total)
            .map(|p| format!(" {p}%"))
            .unwrap_or_default();
        eprint!("\r{}", left(&format!("{label}{pct}"), 70));
        let _ = std::io::stderr().flush();
    }

    fn clear(&self) {
        if self.on {
            eprint!("\r{}\r", left("", 70));
        }
    }
}

fn open(a: &Args) -> Result<(Location, Analysis), String> {
    let loc = Location::open(&a.source).map_err(|e| {
        if e.access_denied {
            "é preciso abrir o terminal como administrador para ler uma unidade".to_string()
        } else {
            e.message
        }
    })?;
    let mut meter = Meter::new();
    let opts = AnalyzeOptions {
        include_live: a.include_live || loc.is_shadow(),
    };
    let mut an = analyze(
        &loc,
        opts,
        &mut |s, d, t| meter.show(s.label(), d, t),
        &|| false,
    )?;
    if a.deep {
        deep::run_into(
            &mut an,
            &loc,
            &mut |p| {
                let l = format!("Análise profunda ({} achados)", count(p.found));
                meter.show(&l, p.done, p.total);
            },
            &|| false,
        )?;
    }
    meter.clear();
    Ok((loc, an))
}

fn print_rows(a: &Analysis, rows: &[Row], limit: usize) {
    let shown = if limit == 0 { rows.len() } else { limit };
    println!(
        "{} {} {} {} ARQUIVO",
        left("ID", 16),
        left("CONDIÇÃO", 15),
        right("TAMANHO", 9),
        left("MODIFICADO", 16)
    );
    for r in rows.iter().take(shown) {
        let Row::Item(i) = *r else { continue };
        let Some(it) = a.item(i) else { continue };
        println!(
            "{} {} {} {} {}\\{}",
            left(&it.key.text(it.part), 16),
            left(it.condition.label(), 15),
            right(&size(it.shown_size()), 9),
            left(&date_time(it.modified), 16),
            a.tree.path(it.node, ""),
            it.name
        );
    }
    if rows.len() > shown {
        println!(
            "… e mais {} (use --limite 0 para ver todos)",
            count((rows.len() - shown) as u64)
        );
    }
}

fn list(args: &Args) -> Result<(), String> {
    let (_, a) = open(args)?;
    let v = View::build(&a, &args.filter);
    let mut rows = v.flat(&a, 0);
    let (key, desc) = args.sort;
    view::sort_rows(&a, &v, &mut rows, key, desc);
    print_rows(&a, &rows, args.limit);
    println!(
        "\n{} arquivos na lista ({}).",
        count(u64::from(v.total)),
        size(v.total_bytes)
    );
    for l in explain::summary(&a) {
        println!("{l}");
    }
    Ok(())
}

fn ids(a: &Analysis, args: &Args) -> Result<Vec<Row>, String> {
    args.ids
        .iter()
        .map(|k| {
            a.find_key(k)
                .map(Row::Item)
                .ok_or_else(|| format!("não existe arquivo com o identificador {k}"))
        })
        .collect()
}

fn show(args: &Args) -> Result<(), String> {
    if args.ids.is_empty() {
        return Err("informe --id".into());
    }
    let (_, a) = open(args)?;
    for r in ids(&a, args)? {
        let Row::Item(i) = r else { continue };
        let Some(it) = a.item(i) else { continue };
        println!("{}", it.name);
        for (k, v) in explain::facts(&a, it) {
            println!("  {} {v}", left(&format!("{k}:"), 20));
        }
        println!("  {} {}", left("Condição:", 20), it.condition.label());
        println!("  {}\n", explain::reason(it, a.trims));
    }
    Ok(())
}

fn recover(args: &Args) -> Result<(), String> {
    let dest = args.dest.clone().ok_or("informe --para PASTA")?;
    if args.ids.is_empty() && !args.filter.is_narrowing() && args.filter.show != Show::Best {
        return Err("diga o que recuperar: --id ou pelo menos um filtro".into());
    }
    let (loc, a) = open(args)?;
    let v = View::build(&a, &args.filter);
    let rows = if args.ids.is_empty() {
        v.flat(&a, 0)
    } else {
        ids(&a, args)?
    };
    let (entries, skipped) = a.selection(&rows, &v);
    let total: u64 = entries.iter().map(|e| e.item.size).sum();
    let dir = PathBuf::from(&dest);
    let target = match entries.as_slice() {
        _ if args.loose => Target::Folder(dir),
        [e] => Target::File(dir, e.item.name.clone()),
        _ => Target::Zip(dir, a.zip_name(&rows)),
    };
    if skipped > 0 {
        println!(
            "{} sem conteúdo para recuperar ficam de fora.",
            count(skipped as u64)
        );
    }
    let check = export::check(&loc, &entries, &target)?;
    if let Some(p) = check.problem {
        return Err(p);
    }
    if check.same_storage && !args.same_unit {
        return Err(
            "o destino fica na unidade analisada: gravar ali pode destruir outros arquivos \
             apagados. Escolha outra unidade ou use --mesma-unidade"
                .into(),
        );
    }
    print_rows(&a, &rows, 20);
    println!(
        "\nRecuperar {} ({}) em {}?",
        match entries.len() {
            1 => "1 arquivo".to_string(),
            n => format!("{} arquivos", count(n as u64)),
        },
        size(total),
        dest
    );
    if !args.yes && !confirm()? {
        println!("Nada foi gravado.");
        return Ok(());
    }
    let mut meter = Meter::new();
    let out = export::run(
        &loc,
        &a.parts,
        &entries,
        &target,
        check.same_storage,
        &mut |p, d, t| meter.show(p.label(), d, t),
        &|| false,
    )?;
    meter.clear();
    for (n, m) in &out.warnings {
        println!("Aviso: {n}: {m}");
    }
    for (n, m) in &out.failed {
        println!("Falhou: {n}: {m}");
    }
    println!(
        "{} de {} salvos e conferidos ({}): {}",
        out.saved,
        entries.len(),
        size(out.bytes),
        out.path.display()
    );
    Ok(())
}

fn confirm() -> Result<bool, String> {
    if !std::io::stdin().is_terminal() {
        return Err("sem terminal para confirmar; use --sim".into());
    }
    print!("Digite s para continuar: ");
    let _ = std::io::stdout().flush();
    let mut s = String::new();
    std::io::stdin()
        .read_line(&mut s)
        .map_err(|e| e.to_string())?;
    Ok(matches!(s.trim().to_lowercase().as_str(), "s" | "sim"))
}
