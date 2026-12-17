//! Arquivos `$I` da Lixeira do Windows (Vista+).
//!
//! Ao mandar um arquivo para a Lixeira, o Windows o renomeia para `$Rxxxxxx.ext` e cria
//! `$Ixxxxxx.ext` com o caminho original, o tamanho e a hora da exclusão. O `$I` é tão
//! pequeno que costuma ficar residente no registro do `$MFT`: mesmo depois de a Lixeira ser
//! esvaziada, o registro apagado ainda guarda o caminho original do `$R` correspondente.

use lazaro_core::text::utf16le_lossy;
use lazaro_core::{FileTime, LeBytes};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecycleInfo {
    pub original_path: String,
    pub size: u64,
    pub deleted_at: FileTime,
}

/// Interpreta o conteúdo de um `$I` (versões 1 e 2).
pub fn parse(v: &[u8]) -> Option<RecycleInfo> {
    let version = v.u64_at(0).ok()?;
    let size = v.u64_at(8).ok()?;
    let deleted_at = FileTime(v.u64_at(16).ok()?);
    let raw = match version {
        1 => v.bytes_at(24, 520).ok().or_else(|| v.get(24..))?,
        2 => {
            let chars = v.u32_at(24).ok()? as usize;
            if chars == 0 || chars > 32_768 {
                return None;
            }
            v.bytes_at(28, chars * 2).ok()?
        }
        _ => return None,
    };
    let path = utf16le_lossy(raw);
    let path = path.split('\0').next().unwrap_or("").to_string();
    let looks_like_path =
        path.len() >= 3 && (path.get(1..3) == Some(":\\") || path.starts_with("\\\\"));
    if !looks_like_path || !deleted_at.plausible() {
        return None;
    }
    Some(RecycleInfo {
        original_path: path,
        size,
        deleted_at,
    })
}

/// `$IABC123.jpg` → `Some(("I", "ABC123.JPG"))`. A chave liga o `$I` ao `$R`.
pub fn split_name(name: &str) -> Option<(char, String)> {
    let mut it = name.chars();
    if it.next()? != '$' {
        return None;
    }
    let kind = it.next()?.to_ascii_uppercase();
    if kind != 'I' && kind != 'R' {
        return None;
    }
    let rest: String = it.collect();
    if rest.is_empty() {
        return None;
    }
    Some((kind, rest.to_uppercase()))
}

pub fn is_recycle_dir(path: &str) -> bool {
    path.to_ascii_lowercase().contains("\\$recycle.bin")
}

/// Monta um `$I` versão 2 (testes e imagens de demonstração).
#[cfg(any(test, feature = "testvol"))]
pub fn build_v2(path: &str, size: u64, when: FileTime) -> Vec<u8> {
    let mut v = Vec::new();
    v.extend_from_slice(&2u64.to_le_bytes());
    v.extend_from_slice(&size.to_le_bytes());
    v.extend_from_slice(&when.0.to_le_bytes());
    let units: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
    v.extend_from_slice(&(units.len() as u32).to_le_bytes());
    for u in units {
        v.extend_from_slice(&u.to_le_bytes());
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versao_2() {
        let when = FileTime::from_ymd(2026, 11, 30).unwrap();
        let v = build_v2(r"C:\Users\x\Desktop\relatório.docx", 12345, when);
        let info = parse(&v).unwrap();
        assert_eq!(info.original_path, r"C:\Users\x\Desktop\relatório.docx");
        assert_eq!(info.size, 12345);
        assert_eq!(info.deleted_at, when);
    }

    #[test]
    fn versao_1() {
        let when = FileTime::from_ymd(2015, 1, 2).unwrap();
        let mut v = Vec::new();
        v.extend_from_slice(&1u64.to_le_bytes());
        v.extend_from_slice(&7u64.to_le_bytes());
        v.extend_from_slice(&when.0.to_le_bytes());
        let mut name: Vec<u8> = r"D:\a.txt"
            .encode_utf16()
            .flat_map(|u| u.to_le_bytes())
            .collect();
        name.resize(520, 0);
        v.extend_from_slice(&name);
        assert_eq!(parse(&v).unwrap().original_path, r"D:\a.txt");
    }

    #[test]
    fn rejeita_lixo_e_chaves() {
        assert!(parse(&[0u8; 40]).is_none());
        assert!(
            parse(&build_v2(
                "sem-drive",
                1,
                FileTime::from_ymd(2020, 1, 1).unwrap()
            ))
            .is_none()
        );
        assert_eq!(split_name("$Rabc12.jpg"), Some(('R', "ABC12.JPG".into())));
        assert_eq!(split_name("$i9.TXT"), Some(('I', "9.TXT".into())));
        assert_eq!(split_name("foto.jpg"), None);
        assert!(is_recycle_dir(r"\$Recycle.Bin\S-1-5-21"));
    }
}
