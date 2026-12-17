//! Formatação de números e datas.

use lazaro_core::FileTime;

/// Tamanho legível (base 1024, vírgula decimal).
pub fn size(b: u64) -> String {
    const U: [&str; 5] = ["KB", "MB", "GB", "TB", "PB"];
    if b < 1024 {
        return format!("{b} B");
    }
    let mut v = b as f64 / 1024.0;
    let mut i = 0;
    while v >= 1023.95 && i + 1 < U.len() {
        v /= 1024.0;
        i += 1;
    }
    let s = if v < 10.0 {
        format!("{v:.1}")
    } else {
        format!("{v:.0}")
    };
    format!(
        "{} {}",
        s.replace('.', ","),
        U.get(i).copied().unwrap_or("?")
    )
}

/// `2,3 GB (2.469.606.195 bytes)`.
pub fn size_exact(b: u64) -> String {
    if b < 1024 {
        format!("{b} bytes")
    } else {
        format!("{} ({} bytes)", size(b), count(b))
    }
}

/// Milhares separados por ponto.
pub fn count(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push('.');
        }
        out.push(c);
    }
    out
}

/// Hora local.
pub(crate) fn local(t: FileTime) -> FileTime {
    #[cfg(windows)]
    {
        lazaro_io::to_local(t)
    }
    #[cfg(not(windows))]
    {
        t
    }
}

/// `01/12/2026 14:03`, hora local (vazio se não houver).
pub fn date_time(t: FileTime) -> String {
    if !t.plausible() {
        return String::new();
    }
    let d = local(t).to_utc();
    format!(
        "{:02}/{:02}/{:04} {:02}:{:02}",
        d.day, d.month, d.year, d.hour, d.minute
    )
}

/// Data e hora local no formato do DOS, como pede o ZIP.
pub fn dos_date_time(t: FileTime) -> (u16, u16) {
    if !t.plausible() {
        return (0x0021, 0); // 1980-01-01
    }
    let d = local(t).to_utc();
    let year = (d.year.clamp(1980, 2107) - 1980) as u16;
    let date = year << 9 | (d.month as u16) << 5 | d.day as u16;
    let time = u16::from(d.hour) << 11 | u16::from(d.minute) << 5 | (u16::from(d.second) / 2);
    (date, time)
}

/// Tempo restante aproximado.
pub fn eta(seconds: u64) -> String {
    match seconds {
        0..=59 => "menos de 1 minuto".into(),
        60..=3599 => format!("cerca de {} min", seconds.div_ceil(60)),
        _ => format!(
            "cerca de {} h {:02} min",
            seconds / 3600,
            seconds % 3600 / 60
        ),
    }
}

/// Alinha à esquerda/direita contando caracteres (não bytes).
pub fn left(s: &str, w: usize) -> String {
    format!("{s:<w$}")
}

pub fn right(s: &str, w: usize) -> String {
    format!("{s:>w$}")
}

/// Bytes em hexadecimal e em texto, 8 por linha (cabe no painel de detalhes).
pub fn hexdump(data: &[u8], max_lines: usize) -> String {
    let mut out = String::new();
    for (i, chunk) in data.chunks(8).take(max_lines).enumerate() {
        let hex: Vec<String> = chunk.iter().map(|b| format!("{b:02x}")).collect();
        let ascii: String = chunk
            .iter()
            .map(|&b| match b {
                0x20..0x7F => b as char,
                _ => '.',
            })
            .collect();
        out.push_str(&format!("{:04x} {:<23} {ascii}\r\n", i * 8, hex.join(" ")));
    }
    out
}

/// Texto legível do começo de um arquivo (UTF-8, UTF-16 ou Windows-1252), se for texto.
pub fn as_text(data: &[u8]) -> Option<String> {
    let text = if let Some(rest) = data.strip_prefix(&[0xFF, 0xFE]) {
        lazaro_core::text::utf16le_lossy(rest)
    } else {
        let d = data.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(data);
        match std::str::from_utf8(d) {
            Ok(s) => s.to_string(),
            // corte no meio de um caractere, só no fim, num texto que já usava UTF-8
            Err(e) if e.error_len().is_none() && !d.get(..e.valid_up_to())?.is_ascii() => {
                String::from_utf8_lossy(d.get(..e.valid_up_to()).unwrap_or(&[])).into_owned()
            }
            Err(_) => d.iter().map(|&b| b as char).collect(),
        }
    };
    let total = text.chars().count();
    let odd = text
        .chars()
        .filter(|&c| (c.is_control() && !matches!(c, '\r' | '\n' | '\t')) || c == '\u{FFFD}')
        .count();
    (total > 0 && odd * 100 <= total).then(|| text.replace("\r\n", "\n").replace('\n', "\r\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tamanhos() {
        assert_eq!(size(0), "0 B");
        assert_eq!(size(1023), "1023 B");
        assert_eq!(size(1536), "1,5 KB");
        assert_eq!(size(10 * 1024 * 1024), "10 MB");
        assert_eq!(size(1024 * 1024 - 1), "1,0 MB");
        assert_eq!(count(1234567), "1.234.567");
        assert_eq!(count(12), "12");
        assert_eq!(left("ação", 6), "ação  ");
        assert_eq!(right("7", 3), "  7");
    }

    #[test]
    fn texto() {
        assert_eq!(as_text("olá\n".as_bytes()).as_deref(), Some("olá\r\n"));
        assert_eq!(as_text(b"caf\xE9").as_deref(), Some("café"));
        assert!(as_text(&[0, 1, 2, 3, 200, 0, 0]).is_none());
        assert_eq!(as_text(&"éé".as_bytes()[..3]).as_deref(), Some("é"));
    }
}
