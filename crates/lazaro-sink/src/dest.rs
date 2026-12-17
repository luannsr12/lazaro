//! Validação do destino antes de gravar qualquer coisa.

use std::io;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct DestCheck {
    /// Caminho absoluto pedido.
    pub path: PathBuf,
    /// Ancestral mais próximo que já existe (é nele que o volume é identificado).
    pub existing_ancestor: PathBuf,
    /// GUID do volume de destino, se o sistema informou.
    pub volume: Option<String>,
    pub free_bytes: Option<u64>,
    /// O sistema de arquivos do destino não aceita arquivos de 4 GB ou mais (FAT32).
    pub max_4gb: bool,
}

/// Analisa a pasta de destino sem criar nada.
pub fn check(dest: &Path) -> io::Result<DestCheck> {
    let s = dest.to_string_lossy();
    if s.starts_with(r"\\.\") || s.starts_with(r"\\?\GLOBALROOT") || s.trim().is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "destino precisa ser uma pasta comum",
        ));
    }
    let path = std::path::absolute(dest)?;
    let mut anc = path.clone();
    loop {
        if anc.exists() {
            break;
        }
        if !anc.pop() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "nenhuma parte do destino existe",
            ));
        }
    }
    if !anc.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{} existe e não é uma pasta", anc.display()),
        ));
    }
    let (volume, free_bytes, max_4gb) = volume_info(&anc);
    Ok(DestCheck {
        path,
        existing_ancestor: anc,
        volume,
        free_bytes,
        max_4gb,
    })
}

#[cfg(windows)]
fn volume_info(p: &Path) -> (Option<String>, Option<u64>, bool) {
    let fs = lazaro_io::filesystem_of_path(p).unwrap_or_default();
    (
        lazaro_io::volume_guid_for_path(p),
        lazaro_io::free_space_for_path(p),
        matches!(fs.as_str(), "FAT" | "FAT32"),
    )
}

#[cfg(not(windows))]
fn volume_info(_p: &Path) -> (Option<String>, Option<u64>, bool) {
    (None, None, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recusa_dispositivos_e_aceita_pasta() {
        assert!(check(Path::new(r"\\.\C:")).is_err());
        let tmp = std::env::temp_dir();
        let c = check(&tmp.join("lazaro-nao-existe").join("sub")).unwrap();
        assert_eq!(c.existing_ancestor, std::path::absolute(&tmp).unwrap());
        #[cfg(windows)]
        assert!(c.volume.is_some() && c.free_bytes.is_some() && !c.max_4gb);
    }
}
