//! Arquivo de imagem (raw / dd, ou VHD fixo) como fonte somente leitura.

use std::fs::File;
use std::path::{Path, PathBuf};

use lazaro_core::{BlockSource, SourceError, SourceErrorKind};

pub struct ImageFile {
    file: File,
    path: PathBuf,
    len: u64,
    sector: u32,
    /// O arquivo terminava com um rodapé de VHD fixo (`conectix`), excluído da fonte.
    pub vhd_footer: bool,
}

impl ImageFile {
    pub fn open(path: &Path, sector: u32) -> Result<Self, SourceError> {
        let file = File::options().read(true).open(path).map_err(|e| {
            SourceError::new(
                SourceErrorKind::Io,
                format!("abrindo {}: {e}", path.display()),
            )
        })?;

        #[cfg(windows)]
        {
            use std::os::windows::io::AsRawHandle;
            crate::win::verify_no_write_rights(file.as_raw_handle() as isize)?;
        }

        let mut len = file
            .metadata()
            .map_err(|e| {
                SourceError::new(
                    SourceErrorKind::Io,
                    format!("metadados de {}: {e}", path.display()),
                )
            })?
            .len();

        let mut vhd_footer = false;
        if len >= 512 && len % 512 == 0 {
            let mut foot = [0u8; 8];
            if read_exact_at(&file, len - 512, &mut foot).is_ok() && &foot == b"conectix" {
                vhd_footer = true;
                len -= 512;
            }
        }

        Ok(ImageFile {
            file,
            path: path.to_path_buf(),
            len,
            sector: if sector.is_power_of_two() && sector >= 512 {
                sector
            } else {
                512
            },
            vhd_footer,
        })
    }
}

fn read_exact_at(file: &File, offset: u64, buf: &mut [u8]) -> std::io::Result<()> {
    let mut done = 0usize;
    while done < buf.len() {
        let rest = buf.get_mut(done..).unwrap_or(&mut []);
        #[cfg(windows)]
        let n = std::os::windows::fs::FileExt::seek_read(file, rest, offset + done as u64)?;
        #[cfg(unix)]
        let n = std::os::unix::fs::FileExt::read_at(file, rest, offset + done as u64)?;
        if n == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "fim do arquivo",
            ));
        }
        done += n;
    }
    Ok(())
}

impl BlockSource for ImageFile {
    fn len(&self) -> u64 {
        self.len
    }

    fn sector_size(&self) -> u32 {
        self.sector
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), SourceError> {
        let end = offset
            .checked_add(buf.len() as u64)
            .filter(|&e| e <= self.len)
            .ok_or_else(|| {
                SourceError::new(SourceErrorKind::OutOfRange, "leitura além do fim da imagem")
            })?;
        let _ = end;
        read_exact_at(&self.file, offset, buf).map_err(|e| {
            SourceError::new(
                SourceErrorKind::Io,
                format!("lendo {} em {offset}: {e}", self.path.display()),
            )
        })
    }

    fn describe(&self) -> String {
        self.path.display().to_string()
    }
}
