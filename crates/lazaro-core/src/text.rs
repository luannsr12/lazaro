//! Texto em UTF-16LE (nomes do NTFS).

/// Decodifica UTF-16LE; unidades inválidas viram U+FFFD. Um byte ímpar no fim é ignorado.
pub fn utf16le_lossy(bytes: &[u8]) -> String {
    let units = bytes.chunks_exact(2).map(|c| {
        u16::from_le_bytes([
            c.first().copied().unwrap_or(0),
            c.get(1).copied().unwrap_or(0),
        ])
    });
    char::decode_utf16(units)
        .map(|r| r.unwrap_or(char::REPLACEMENT_CHARACTER))
        .collect()
}

/// `true` se o UTF-16LE for estritamente válido e sem caracteres de controle.
pub fn utf16le_is_clean(bytes: &[u8]) -> bool {
    if bytes.len() % 2 != 0 {
        return false;
    }
    let units = bytes.chunks_exact(2).map(|c| {
        u16::from_le_bytes([
            c.first().copied().unwrap_or(0),
            c.get(1).copied().unwrap_or(0),
        ])
    });
    char::decode_utf16(units).all(|r| matches!(r, Ok(c) if !c.is_control()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodifica() {
        let b: Vec<u8> = "olá.jpg"
            .encode_utf16()
            .flat_map(|u| u.to_le_bytes())
            .collect();
        assert_eq!(utf16le_lossy(&b), "olá.jpg");
        assert!(utf16le_is_clean(&b));
        assert!(!utf16le_is_clean(&[0x00, 0xD8])); // surrogate solto
        assert!(!utf16le_is_clean(&[0x01, 0x00])); // controle
    }
}
