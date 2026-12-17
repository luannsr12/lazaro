//! Datas e textos que os formatos trazem nos metadados.

use lazaro_core::FileTime;

const TICKS: u64 = 10_000_000;

/// Data tirada de um arquivo. Anda sempre com a própria marca: quando há mais de uma fonte, a
/// que vence traz o fuso dela.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Stamp {
    pub(crate) time: FileTime,
    /// Hora do relógio de quem gravou, sem fuso conhecido.
    pub(crate) local: bool,
}

impl Stamp {
    pub(crate) fn utc(time: FileTime) -> Self {
        Stamp { time, local: false }
    }

    pub(crate) fn local(time: FileTime) -> Self {
        Stamp { time, local: true }
    }

    /// Desconta o fuso: `minutes` é a diferença da hora gravada para UTC.
    pub(crate) fn at_offset(time: FileTime, minutes: i64) -> Option<Self> {
        let ticks = minutes.checked_mul(60 * TICKS as i64)?;
        let t = FileTime(time.0.checked_add_signed(ticks.checked_neg()?)?);
        t.plausible().then_some(Stamp::utc(t))
    }
}

/// Data e hora de calendário, do jeito que estão escritas. Só devolve datas plausíveis.
pub(crate) fn civil(y: u32, mo: u32, d: u32, h: u32, mi: u32, s: u32) -> Option<FileTime> {
    if h > 23 || mi > 59 || s > 60 {
        return None;
    }
    let day = FileTime::from_ymd(i64::from(y), mo, d)?;
    let secs = u64::from(h * 3600 + mi * 60 + s.min(59));
    let t = FileTime(day.0.checked_add(secs * TICKS)?);
    t.plausible().then_some(t)
}

/// Segundos UTC contados a partir de 1º de janeiro de `year`.
pub(crate) fn since(year: i64, secs: u64) -> Option<Stamp> {
    let base = FileTime::from_ymd(year, 1, 1)?;
    let t = FileTime(base.0.checked_add(secs.checked_mul(TICKS)?)?);
    t.plausible().then_some(Stamp::utc(t))
}

/// FILETIME (UTC) gravado no próprio arquivo.
pub(crate) fn filetime(v: u64) -> Option<Stamp> {
    let t = FileTime(v);
    t.plausible().then_some(Stamp::utc(t))
}

/// Aceita `2026:01:02 03:04:05`, `2026-01-02T03:04:05Z`, `D:20260102030405-03'00'` e
/// `2026-01-02`: junta os 14 primeiros dígitos; os da hora podem faltar. Com fuso escrito, a
/// data sai em UTC; sem ele, é hora local.
pub(crate) fn parse_date(b: &[u8]) -> Option<Stamp> {
    let mut d = [0u32; 14];
    let mut n = 0usize;
    let mut rest: &[u8] = &[];
    for (i, &c) in b.iter().enumerate().take(40) {
        if c.is_ascii_digit() {
            *d.get_mut(n)? = u32::from(c - b'0');
            n += 1;
            if n == 14 {
                rest = b.get(i + 1..).unwrap_or(&[]);
                break;
            }
        } else if n > 0 && matches!(c, b'+' | b'Z' | 0 | b'.')
            // `03:04-03:00`: sem segundos, o traço já é do fuso
            || n == 12
                && c == b'-'
                && matches!(
                    b.get(i + 1..),
                    Some([_, _, b':' | b'\'', ..] | [_, _, b'0'..=b'9', b'0'..=b'9', ..])
                )
        {
            rest = b.get(i..).unwrap_or(&[]);
            break;
        }
    }
    if n < 8 {
        return None;
    }
    let two = |i: usize| -> u32 {
        d.get(i).copied().unwrap_or(0) * 10 + d.get(i + 1).copied().unwrap_or(0)
    };
    let t = civil(
        two(0) * 100 + two(2),
        two(4),
        two(6),
        two(8),
        two(10),
        two(12),
    )?;
    // frações de segundo ficam entre a hora e o fuso
    if let [b'.', frac @ ..] = rest {
        let k = frac.iter().take_while(|c| c.is_ascii_digit()).count();
        rest = frac.get(k..).unwrap_or(&[]);
    }
    match offset(rest) {
        Some(minutes) => Stamp::at_offset(t, minutes),
        None => Some(Stamp::local(t)),
    }
}

/// Fuso em minutos: `Z`, `+02:00`, `-0300`, `-03'00'` ou `-03`.
fn offset(b: &[u8]) -> Option<i64> {
    let (sign, b) = match b {
        [b'Z', ..] => return Some(0),
        [b'+', b @ ..] => (1, b),
        [b'-', b @ ..] => (-1, b),
        _ => return None,
    };
    let two = |b: &[u8]| match b {
        [x, y, ..] if x.is_ascii_digit() && y.is_ascii_digit() => {
            Some(i64::from(x - b'0') * 10 + i64::from(y - b'0'))
        }
        _ => None,
    };
    let hours = two(b)?;
    let minutes = match b.get(2..)? {
        [b':' | b'\'', m @ ..] => two(m).unwrap_or(0),
        m => two(m).unwrap_or(0),
    };
    (hours <= 14 && minutes < 60).then_some(sign * (hours * 60 + minutes))
}

/// Título apresentável: sem controles, sem espaços repetidos nas pontas, até 120 letras.
pub(crate) fn title(s: &str) -> Option<String> {
    let cut = s.split('\0').next().unwrap_or("");
    if cut.contains(char::REPLACEMENT_CHARACTER) {
        return None;
    }
    let mut t: String = cut
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .trim()
        .chars()
        .take(120)
        .collect();
    t.truncate(t.trim_end().len());
    (!t.is_empty()).then_some(t)
}

pub(crate) fn latin1(b: &[u8]) -> String {
    b.iter().map(|&c| char::from(c)).collect()
}

/// UTF-8 se for válido; senão, Latin-1.
pub(crate) fn utf8_or_latin1(b: &[u8]) -> String {
    match std::str::from_utf8(b) {
        Ok(s) => s.to_owned(),
        Err(_) => latin1(b),
    }
}

pub(crate) fn utf16(b: &[u8], be: bool) -> String {
    let units = b.chunks_exact(2).map(|c| {
        let a = [
            c.first().copied().unwrap_or(0),
            c.get(1).copied().unwrap_or(0),
        ];
        if be {
            u16::from_be_bytes(a)
        } else {
            u16::from_le_bytes(a)
        }
    });
    char::decode_utf16(units)
        .map(|r| r.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

/// Posição de `needle` em `hay`.
pub(crate) fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > hay.len() {
        return None;
    }
    let first = needle.first().copied()?;
    let last = hay.len() - needle.len();
    let mut i = 0usize;
    while i <= last {
        i += hay.get(i..=last)?.iter().position(|&b| b == first)?;
        if hay.get(i..i + needle.len()) == Some(needle) {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// Última posição de `needle` em `hay`.
pub(crate) fn rfind(hay: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() {
        return None;
    }
    hay.windows(needle.len()).rposition(|w| w == needle)
}

/// Conteúdo do primeiro elemento XML `<tag ...>texto</tag>`, com as entidades básicas.
pub(crate) fn xml_text(xml: &[u8], tag: &str) -> Option<String> {
    let open = format!("<{tag}");
    let mut from = 0usize;
    loop {
        let rest = xml.get(from..)?;
        let i = find(rest, open.as_bytes())?;
        let after = rest.get(i + open.len()..)?;
        from += i + open.len();
        match after.first() {
            Some(b'>' | b' ' | b'\r' | b'\n' | b'\t') => {}
            _ => continue,
        }
        let gt = find(after, b">")?;
        if gt > 0 && after.get(gt - 1) == Some(&b'/') {
            return None;
        }
        let body = after.get(gt + 1..)?;
        let end = find(body, b"<")?;
        let s = std::str::from_utf8(body.get(..end)?).ok()?;
        return Some(
            s.replace("&lt;", "<")
                .replace("&gt;", ">")
                .replace("&quot;", "\"")
                .replace("&apos;", "'")
                .replace("&#39;", "'")
                .replace("&amp;", "&"),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Data lida, por extenso, e se é hora local.
    fn read(s: &str) -> Option<(String, bool)> {
        parse_date(s.as_bytes()).map(|s| (s.time.to_string(), s.local))
    }

    #[test]
    fn datas_sem_fuso_sao_locais() {
        let at = |t: &str| Some((t.to_string(), true));
        assert_eq!(read("2026:01:02 03:04:05"), at("2026-01-02 03:04:05"));
        assert_eq!(read("2026:01:02 03:04:05\0"), at("2026-01-02 03:04:05"));
        assert_eq!(read("D:20260102030405"), at("2026-01-02 03:04:05"));
        assert_eq!(read("2026-01-02T03:04:05.678"), at("2026-01-02 03:04:05"));
        assert_eq!(read("2026-01-02"), at("2026-01-02 00:00:00"));
        // separador estranho não vira fuso
        assert_eq!(read("2026-01-02-03-04-05"), at("2026-01-02 03:04:05"));
        // fuso impossível: fica a hora escrita
        assert_eq!(read("2026-01-02T03:04:05+99:00"), at("2026-01-02 03:04:05"));
        assert_eq!(read("0000:00:00 00:00:00"), None);
        assert_eq!(read(""), None);
    }

    #[test]
    fn datas_com_fuso_viram_utc() {
        let at = |t: &str| Some((t.to_string(), false));
        assert_eq!(read("2026-01-02T03:04:05Z"), at("2026-01-02 03:04:05"));
        assert_eq!(read("2026-01-02T03:04:05.678Z"), at("2026-01-02 03:04:05"));
        assert_eq!(read("D:20260102030405-03'00'"), at("2026-01-02 06:04:05"));
        assert_eq!(read("D:20260102030405+05'30'"), at("2026-01-01 21:34:05"));
        assert_eq!(read("2026-01-02T03:04:05+0200"), at("2026-01-02 01:04:05"));
        assert_eq!(read("2026-01-02T03:04:05-03"), at("2026-01-02 06:04:05"));
        assert_eq!(read("2026-01-02T03:04-03:00"), at("2026-01-02 06:04:00"));
        assert_eq!(read("D:20260102030405Z00'00'"), at("2026-01-02 03:04:05"));
    }

    #[test]
    fn segundos_desde_uma_epoca() {
        let t = since(1904, 3_850_000_000).unwrap();
        assert_eq!(t.time.to_string(), "2025-12-31 04:26:40");
        assert!(!t.local);
        assert!(since(1904, u64::MAX).is_none());
    }

    #[test]
    fn titulos() {
        assert_eq!(title("  Olá\u{7} mundo \0lixo"), Some("Olá  mundo".into()));
        assert_eq!(title(" \0"), None);
        assert_eq!(title("a\u{FFFD}"), None);
        assert_eq!(
            xml_text(
                b"<a><dc:titles/><dc:title x=\"1\">A &amp; B</dc:title>",
                "dc:title"
            ),
            Some("A & B".into())
        );
        assert_eq!(xml_text(b"<dc:title/>", "dc:title"), None);
        assert_eq!(find(b"aab", b"ab"), Some(1));
        assert_eq!(find(b"aab", b"abc"), None);
        assert_eq!(rfind(b"abab", b"ab"), Some(2));
    }
}
