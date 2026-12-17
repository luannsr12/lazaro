//! Fontes de blocos do Lázaro. **Somente leitura**, por construção:
//!
//! - nenhuma API de escrita do Win32 é declarada neste crate;
//! - todo handle de origem tem os direitos conferidos logo após abrir (invariante I1);
//! - os únicos IOCTL/FSCTL existentes são os da lista branca.
//!
//! O teste `superficie_ffi` falha se qualquer uma dessas regras for quebrada.

pub mod aligned;
pub mod image;
#[cfg(windows)]
pub mod win;

pub use image::ImageFile;
#[cfg(windows)]
pub use win::diag::{Device, DeviceRole, DriveKind, list_devices};
#[cfg(windows)]
pub use win::volume::WinDevice;
#[cfg(windows)]
pub use win::{
    available_memory, device_number_of_volume, filesystem_of_path, free_space_for_path, from_local,
    now, to_local, volume_guid_for_letter, volume_guid_for_path,
};

/// Interpreta `C:` / `c` como letra de unidade.
pub fn parse_drive_letter(spec: &str) -> Option<char> {
    let s = spec.trim().trim_end_matches(['\\', '/']);
    let mut chars = s.chars();
    let c = chars.next()?;
    let rest: String = chars.collect();
    if c.is_ascii_alphabetic() && (rest.is_empty() || rest == ":") {
        Some(c.to_ascii_uppercase())
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letras() {
        assert_eq!(parse_drive_letter("c:"), Some('C'));
        assert_eq!(parse_drive_letter("D"), Some('D'));
        assert_eq!(parse_drive_letter("E:\\"), Some('E'));
        assert_eq!(parse_drive_letter("C:\\img.raw"), None);
        assert_eq!(parse_drive_letter("12"), None);
    }

    /// Invariante I1, verificada no código-fonte: nenhuma API de escrita e só IOCTLs da lista branca.
    #[test]
    fn superficie_ffi() {
        let fontes: &[(&str, &str)] = &[
            ("lib.rs", include_str!("lib.rs")),
            ("aligned.rs", include_str!("aligned.rs")),
            ("image.rs", include_str!("image.rs")),
            ("win/mod.rs", include_str!("win/mod.rs")),
            ("win/ffi.rs", include_str!("win/ffi.rs")),
            ("win/volume.rs", include_str!("win/volume.rs")),
            ("win/diag.rs", include_str!("win/diag.rs")),
        ];
        // Montados em tempo de execução para que este próprio teste não acuse a si mesmo.
        let proibidos: Vec<String> = [
            ["Write", "File"],
            ["Write", "FileEx"],
            ["Delete", "File"],
            ["Move", "File"],
            ["Set", "EndOfFile"],
            ["Set", "FileValidData"],
            ["FSCTL_", "LOCK_VOLUME"],
            ["FSCTL_", "DISMOUNT_VOLUME"],
            ["FSCTL_", "SET_"],
            ["FSCTL_", "MOVE_FILE"],
            ["FSCTL_", "CREATE_USN"],
            ["FSCTL_", "DELETE_USN"],
            ["IOCTL_DISK_", "SET_"],
            ["IOCTL_DISK_", "UPDATE_PROPERTIES"],
            ["PASS", "_THROUGH"],
            ["GENERIC_", "WRITE: u32"],
            [".write(", "true)"],
        ]
        .iter()
        .map(|p| p.concat())
        .collect();
        for (nome, src) in fontes {
            for p in &proibidos {
                assert!(
                    !src.contains(p.as_str()),
                    "{nome} contém o termo proibido `{p}`"
                );
            }
        }

        let permitidos = [
            "IOCTL_DISK_GET_DRIVE_GEOMETRY",
            "IOCTL_DISK_GET_DRIVE_GEOMETRY_EX",
            "IOCTL_DISK_GET_LENGTH_INFO",
            "IOCTL_STORAGE_QUERY_PROPERTY",
            "IOCTL_STORAGE_GET_DEVICE_NUMBER",
            "FSCTL_ALLOW_EXTENDED_DASD_IO",
            "FSCTL_GET_VOLUME_BITMAP",
        ];
        let ffi = include_str!("win/ffi.rs");
        let mut achados = 0;
        for linha in ffi.lines() {
            let l = linha.trim_start();
            if let Some(resto) = l.strip_prefix("pub const ") {
                let nome = resto.split(':').next().unwrap_or("").trim();
                if nome.starts_with("IOCTL_") || nome.starts_with("FSCTL_") {
                    assert!(
                        permitidos.contains(&nome),
                        "IOCTL/FSCTL fora da lista branca: {nome}"
                    );
                    achados += 1;
                }
            }
        }
        assert_eq!(achados, permitidos.len());
    }
}
