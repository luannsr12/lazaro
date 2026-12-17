//! Leitura dos argumentos.

use lazaro_app::{Filter, Kind, Show, SortKey};
use lazaro_core::FileTime;

#[derive(Debug, Clone)]
pub struct Args {
    pub source: String,
    pub filter: Filter,
    pub ids: Vec<String>,
    pub dest: Option<String>,
    pub deep: bool,
    pub include_live: bool,
    pub loose: bool,
    pub same_unit: bool,
    pub yes: bool,
    pub limit: usize,
    pub sort: (SortKey, bool),
}

fn size(s: &str) -> Result<u64, String> {
    let t = s.trim().to_uppercase().replace(',', ".");
    let split = t.find(|c: char| c.is_alphabetic()).unwrap_or(t.len());
    let (n, unit) = t.split_at(split);
    let mul = match unit.trim() {
        "" | "B" => 1.0,
        "K" | "KB" => 1024.0,
        "M" | "MB" => 1024f64.powi(2),
        "G" | "GB" => 1024f64.powi(3),
        "T" | "TB" => 1024f64.powi(4),
        _ => return Err(format!("tamanho inválido: {s}")),
    };
    match n.trim().parse::<f64>() {
        Ok(v) if v >= 0.0 => Ok((v * mul) as u64),
        _ => Err(format!("tamanho inválido: {s}")),
    }
}

fn date(s: &str) -> Result<FileTime, String> {
    let mut p = s.split('-').map(|x| x.parse::<u32>().ok());
    let (y, m, d) = (p.next().flatten(), p.next().flatten(), p.next().flatten());
    match (y, m, d, p.next()) {
        (Some(y), Some(m), Some(d), None) => FileTime::from_ymd(y as i64, m, d),
        _ => None,
    }
    .ok_or_else(|| format!("data inválida: {s} (use AAAA-MM-DD)"))
}

impl Args {
    pub fn parse(args: &[String]) -> Result<Args, String> {
        let mut a = Args {
            source: String::new(),
            filter: Filter::default(),
            ids: Vec::new(),
            dest: None,
            deep: false,
            include_live: false,
            loose: false,
            same_unit: false,
            yes: false,
            limit: 100,
            sort: (SortKey::Size, true),
        };
        let mut it = args.iter();
        while let Some(x) = it.next() {
            let mut value = || {
                it.next()
                    .cloned()
                    .ok_or_else(|| format!("{x} precisa de um valor"))
            };
            match x.as_str() {
                "--profunda" => a.deep = true,
                "--existentes" => {
                    a.include_live = true;
                }
                "--solto" => a.loose = true,
                "--mesma-unidade" => a.same_unit = true,
                "--sim" => a.yes = true,
                "--melhores" => a.filter.show = Show::Best,
                "--perdidos" => a.filter.show = Show::Lost,
                "--tudo" => a.filter.show = Show::All,
                "--nome" => a.filter.text = value()?,
                "--ext" => {
                    a.filter.ext = Some(value()?.trim_start_matches('.').to_lowercase());
                }
                "--tipo" => {
                    for w in value()?.split(',') {
                        let k = Kind::from_word(w.trim())
                            .ok_or_else(|| format!("tipo desconhecido: {w}"))?;
                        a.filter.kinds |= k.bit();
                    }
                }
                "--min" => a.filter.min_size = Some(size(&value()?)?),
                "--max" => a.filter.max_size = Some(size(&value()?)?),
                "--depois" => a.filter.after = Some(date(&value()?)?),
                "--antes" => a.filter.before = Some(date(&value()?)?),
                "--id" => a.ids.extend(
                    value()?
                        .split(',')
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty()),
                ),
                "--para" => a.dest = Some(value()?),
                "--limite" => {
                    a.limit = value()?.parse().map_err(|_| "--limite precisa de número")?;
                }
                "--ordem" => {
                    a.sort = match value()?.as_str() {
                        "tamanho" => (SortKey::Size, true),
                        "nome" => (SortKey::Name, false),
                        "data" => (SortKey::Modified, true),
                        "tipo" => (SortKey::Kind, false),
                        "condicao" | "condição" => (SortKey::Condition, false),
                        o => return Err(format!("ordem desconhecida: {o}")),
                    };
                }
                o if o.starts_with("--") => return Err(format!("opção desconhecida: {o}")),
                s if a.source.is_empty() => a.source = s.to_string(),
                s => return Err(format!("argumento a mais: {s}")),
            }
        }
        if a.source.is_empty() {
            return Err("informe a origem (por exemplo, C: ou uma imagem)".into());
        }
        Ok(a)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &str) -> Result<Args, String> {
        let v: Vec<String> = s.split(' ').map(str::to_string).collect();
        Args::parse(&v)
    }

    #[test]
    fn argumentos() {
        let a = parse("C: --profunda --tipo imagem,video --min 1,5GB --id p0-m1,p0-m2").unwrap();
        assert!(a.deep && a.source == "C:");
        assert_eq!(a.filter.kinds, Kind::Image.bit() | Kind::Video.bit());
        assert_eq!(a.filter.min_size, Some(1_610_612_736));
        assert_eq!(a.ids, vec!["p0-m1", "p0-m2"]);
        let a = parse("x.img --depois 2026-01-31 --ordem nome --ext .JPG").unwrap();
        assert_eq!(a.filter.after, FileTime::from_ymd(2026, 1, 31));
        assert_eq!(a.filter.ext.as_deref(), Some("jpg"));
        for bad in [
            "--profunda",
            "C: --min dois",
            "C: --antes 2026",
            "C: --nada",
            "C: D:",
            "C: --tipo xyz",
            "C: --id",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }
}
