//! Identificação de tipo pelo cabeçalho ("magic numbers") e conferência com a extensão.
//!
//! Serve para dizer, sem abrir o arquivo num programa, se o primeiro cluster de um apagado
//! ainda é do arquivo original (o cabeçalho confere com a extensão) ou se virou outra coisa.

/// Tipo canônico detectado no início dos dados.
pub fn identify(h: &[u8]) -> Option<&'static str> {
    let starts = |m: &[u8]| h.starts_with(m);
    let at = |off: usize, m: &[u8]| h.get(off..off + m.len()) == Some(m);
    if starts(&[0xFF, 0xD8, 0xFF]) {
        return Some("jpg");
    }
    if starts(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return Some("png");
    }
    if starts(b"GIF87a") || starts(b"GIF89a") {
        return Some("gif");
    }
    if starts(b"%PDF-") {
        return Some("pdf");
    }
    if starts(b"PK\x03\x04") || starts(b"PK\x05\x06") {
        return Some("zip");
    }
    if starts(b"Rar!\x1A\x07") {
        return Some("rar");
    }
    if starts(&[b'7', b'z', 0xBC, 0xAF, 0x27, 0x1C]) {
        return Some("7z");
    }
    if starts(&[0x1F, 0x8B, 0x08]) {
        return Some("gz");
    }
    if starts(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]) {
        return Some("ole");
    }
    if starts(b"SQLite format 3\0") {
        return Some("sqlite");
    }
    if starts(b"{\\rtf") {
        return Some("rtf");
    }
    if starts(b"8BPS") {
        return Some("psd");
    }
    if starts(&[0x4C, 0, 0, 0, 0x01, 0x14, 0x02, 0]) {
        return Some("lnk");
    }
    if starts(b"II*\0") || starts(b"MM\0*") {
        return Some("tif");
    }
    if starts(b"RIFF") {
        if at(8, b"WEBP") {
            return Some("webp");
        }
        if at(8, b"WAVE") {
            return Some("wav");
        }
        if at(8, b"AVI ") {
            return Some("avi");
        }
    }
    if at(4, b"ftyp") {
        let brand = h.get(8..12).unwrap_or(&[]);
        return Some(match brand {
            b"heic" | b"heix" | b"hevc" | b"heim" | b"heis" | b"mif1" | b"msf1" | b"avif" => "heic",
            b"qt  " => "mov",
            _ => "mp4",
        });
    }
    if starts(&[0x1A, 0x45, 0xDF, 0xA3]) {
        return Some("mkv");
    }
    if starts(&[0x30, 0x26, 0xB2, 0x75, 0x8E, 0x66, 0xCF, 0x11]) {
        return Some("asf");
    }
    if starts(b"OggS") {
        return Some("ogg");
    }
    if starts(b"fLaC") {
        return Some("flac");
    }
    if starts(b"ID3") || starts(&[0xFF, 0xFB]) || starts(&[0xFF, 0xF3]) || starts(&[0xFF, 0xF2]) {
        return Some("mp3");
    }
    if starts(&[0, 0, 1, 0xBA]) || starts(&[0, 0, 1, 0xB3]) {
        return Some("mpg");
    }
    if starts(b"FLV\x01") {
        return Some("flv");
    }
    if starts(b"MSCF") {
        return Some("cab");
    }
    if starts(&[0, 0, 0, 0x0C, b'j', b'P', b' ', b' ']) {
        return Some("jp2");
    }
    if starts(b"MZ") {
        return Some("exe");
    }
    if starts(b"<?xml") {
        return Some("xml");
    }
    let lower: Vec<u8> = h.iter().take(64).map(|b| b.to_ascii_lowercase()).collect();
    let trimmed: &[u8] = {
        let skip = lower
            .iter()
            .position(|b| !b.is_ascii_whitespace())
            .unwrap_or(lower.len());
        lower.get(skip..).unwrap_or(&[])
    };
    if trimmed.starts_with(b"<!doctype html") || trimmed.starts_with(b"<html") {
        return Some("html");
    }
    if starts(b"BM") && h.len() >= 14 {
        // BM + tamanho plausível + reservados zerados
        let reserved = h.get(6..10) == Some(&[0, 0, 0, 0]);
        if reserved {
            return Some("bmp");
        }
    }
    None
}

/// Tipo canônico que se espera para uma extensão (minúscula, sem ponto).
pub fn expected_for_ext(ext: &str) -> Option<&'static str> {
    Some(match ext {
        "jpg" | "jpeg" | "jpe" | "jfif" => "jpg",
        "png" => "png",
        "gif" => "gif",
        "pdf" => "pdf",
        "zip" | "docx" | "xlsx" | "pptx" | "docm" | "xlsm" | "pptm" | "odt" | "ods" | "odp"
        | "jar" | "apk" | "epub" | "xpi" | "kmz" | "3mf" | "vsdx" | "nupkg" | "aab" => "zip",
        "rar" => "rar",
        "7z" => "7z",
        "gz" | "tgz" => "gz",
        "doc" | "xls" | "ppt" | "msg" | "pub" | "vsd" | "msi" => "ole",
        "sqlite" | "sqlite3" | "db" => "sqlite",
        "rtf" => "rtf",
        "psd" => "psd",
        "lnk" => "lnk",
        "tif" | "tiff" | "cr2" | "nef" | "dng" | "arw" | "orf" | "rw2" | "pef" | "srw" => "tif",
        "webp" => "webp",
        "wav" => "wav",
        "avi" => "avi",
        "mp4" | "m4v" | "m4a" | "3gp" | "3g2" | "f4v" => "mp4",
        "mov" | "qt" => "mov",
        "heic" | "heif" | "avif" => "heic",
        "mkv" | "webm" | "mka" => "mkv",
        "wmv" | "wma" | "asf" => "asf",
        "ogg" | "oga" | "ogv" | "opus" => "ogg",
        "flac" => "flac",
        "mp3" => "mp3",
        "mpg" | "mpeg" | "vob" => "mpg",
        "flv" => "flv",
        "cab" => "cab",
        "jp2" | "j2k" => "jp2",
        "exe" | "dll" | "sys" | "scr" | "ocx" | "cpl" | "efi" => "exe",
        "xml" => "xml",
        "html" | "htm" => "html",
        "bmp" | "dib" => "bmp",
        _ => return None,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeaderMatch {
    /// O cabeçalho é o esperado para a extensão.
    Matches(&'static str),
    /// Esperava-se um tipo e encontrou-se outro (ou nenhum).
    Mismatch {
        expected: &'static str,
        found: Option<&'static str>,
    },
    /// Só zeros (num SSD com TRIM, sinal de conteúdo perdido).
    Zeros,
    /// Extensão sem assinatura conhecida (texto, por exemplo): nada a afirmar.
    Unknown(Option<&'static str>),
}

pub fn check_header(ext: &str, head: &[u8]) -> HeaderMatch {
    if !head.is_empty() && head.iter().all(|&b| b == 0) {
        return HeaderMatch::Zeros;
    }
    let found = identify(head);
    match expected_for_ext(ext) {
        None => HeaderMatch::Unknown(found),
        // mov e mp4 compartilham a estrutura ISO; heic também
        Some(exp)
            if found == Some(exp)
                || (matches!(exp, "mp4" | "mov" | "heic")
                    && matches!(found, Some("mp4" | "mov" | "heic"))) =>
        {
            HeaderMatch::Matches(exp)
        }
        Some(exp) => HeaderMatch::Mismatch {
            expected: exp,
            found,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifica() {
        assert_eq!(identify(&[0xFF, 0xD8, 0xFF, 0xE0]), Some("jpg"));
        assert_eq!(identify(b"\x89PNG\r\n\x1a\nxxxx"), Some("png"));
        assert_eq!(identify(b"\0\0\0\x18ftypheic"), Some("heic"));
        assert_eq!(identify(b"\0\0\0\x18ftypisom"), Some("mp4"));
        assert_eq!(identify(b"RIFF\0\0\0\0WEBPVP8 "), Some("webp"));
        assert_eq!(identify(b"BM\x36\0\0\0\0\0\0\0\x36\0\0\0"), Some("bmp"));
        assert_eq!(identify(b"  <!DOCTYPE html>"), Some("html"));
        assert_eq!(identify(b"texto qualquer"), None);
        assert_eq!(identify(&[]), None);
    }

    #[test]
    fn confere_extensao() {
        assert_eq!(
            check_header("jpeg", &[0xFF, 0xD8, 0xFF, 0xDB]),
            HeaderMatch::Matches("jpg")
        );
        assert_eq!(
            check_header("docx", b"PK\x03\x04"),
            HeaderMatch::Matches("zip")
        );
        assert_eq!(
            check_header("mov", b"\0\0\0\x14ftypisom"),
            HeaderMatch::Matches("mov")
        );
        assert_eq!(
            check_header("jpg", b"PK\x03\x04"),
            HeaderMatch::Mismatch {
                expected: "jpg",
                found: Some("zip")
            }
        );
        assert_eq!(check_header("jpg", &[0; 512]), HeaderMatch::Zeros);
        assert_eq!(check_header("txt", b"ola"), HeaderMatch::Unknown(None));
    }
}
