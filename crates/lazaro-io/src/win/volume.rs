//! Volume, disco ou cópia de sombra do Windows, aberto somente para leitura.

use lazaro_core::{BlockSource, SourceError, SourceErrorKind};

use super::ffi::*;
use super::{
    Handle, ioctl, last_error, map_error, open_read_only, query_bool_property, query_device_number,
};
use crate::aligned::AlignedBuf;

/// Maior leitura física individual.
const MAX_IO: u64 = 4 * 1024 * 1024;

pub struct WinDevice {
    handle: Handle,
    path: String,
    len: u64,
    sector: u32,
    /// O dispositivo aceita TRIM (`None` se a consulta falhou).
    pub trim: Option<bool>,
    /// O dispositivo tem penalidade de busca (HDD). `None` se a consulta falhou.
    pub seek_penalty: Option<bool>,
    pub device_number: Option<u32>,
}

impl WinDevice {
    /// Abre a unidade de uma letra.
    pub fn open_letter(letter: char) -> Result<Self, SourceError> {
        let letter = letter.to_ascii_uppercase();
        if !letter.is_ascii_uppercase() {
            return Err(SourceError::new(
                SourceErrorKind::Io,
                format!("letra de unidade inválida: {letter}"),
            ));
        }
        WinDevice::open(&format!(r"\\.\{letter}:"))
    }

    /// Abre um dispositivo (`\\.\C:`, `\\.\PhysicalDrive1`, `\\?\Volume{...}`, cópia de sombra)
    /// com `GENERIC_READ`, sem buffer do sistema, e verifica os direitos.
    pub fn open(path: &str) -> Result<Self, SourceError> {
        if !is_device_path(path) {
            return Err(SourceError::new(
                SourceErrorKind::Io,
                format!("{path} não é um dispositivo"),
            ));
        }
        let handle = open_read_only(path, FILE_FLAG_NO_BUFFERING, false)?;
        // Permite ler os setores finais (boot sector de backup). Só afeta leituras neste handle.
        let _ = ioctl::<(), ()>(&handle, FSCTL_ALLOW_EXTENDED_DASD_IO, None, &mut ());

        let mut li = GET_LENGTH_INFORMATION::default();
        let len = match ioctl::<(), _>(&handle, IOCTL_DISK_GET_LENGTH_INFO, None, &mut li) {
            Ok(_) => u64::try_from(li.Length)
                .map_err(|_| SourceError::new(SourceErrorKind::Io, "tamanho negativo"))?,
            Err(c) => super::diag::disk_size(&handle)
                .ok_or_else(|| map_error(c, "consultando tamanho da unidade"))?,
        };

        let mut g = DISK_GEOMETRY::default();
        let sector = match ioctl::<(), _>(&handle, IOCTL_DISK_GET_DRIVE_GEOMETRY, None, &mut g) {
            Ok(_)
                if g.BytesPerSector.is_power_of_two()
                    && (512..=4096).contains(&g.BytesPerSector) =>
            {
                g.BytesPerSector
            }
            _ => 512,
        };

        let trim = query_bool_property(&handle, STORAGE_DEVICE_TRIM_PROPERTY);
        let seek_penalty = query_bool_property(&handle, STORAGE_DEVICE_SEEK_PENALTY_PROPERTY);
        let device_number = query_device_number(&handle);

        Ok(WinDevice {
            handle,
            path: path.to_string(),
            len,
            sector,
            trim,
            seek_penalty,
            device_number,
        })
    }

    /// Bitmap de alocação segundo o sistema de arquivos montado (FSCTL_GET_VOLUME_BITMAP).
    /// Bit 1 = cluster em uso. Reflete também o que ainda está no cache do NTFS.
    pub fn volume_bitmap(&self, total_clusters: u64) -> Result<Vec<u8>, SourceError> {
        const CHUNK: usize = 1 << 20; // bytes de bitmap por chamada
        let mut out: Vec<u8> = Vec::with_capacity(total_clusters.div_ceil(8) as usize);
        let mut start_lcn: i64 = 0;
        loop {
            // VOLUME_BITMAP_BUFFER = { StartingLcn: i64, BitmapSize: i64, Buffer: [u8] }
            let mut buf = vec![0u8; 16 + CHUNK];
            let mut ret = 0u32;
            // SAFETY: entrada é um i64; saída tem o tamanho informado.
            let ok = unsafe {
                DeviceIoControl(
                    self.handle.0,
                    FSCTL_GET_VOLUME_BITMAP,
                    (&start_lcn as *const i64).cast(),
                    8,
                    buf.as_mut_ptr().cast(),
                    buf.len() as u32,
                    &mut ret,
                    std::ptr::null_mut(),
                )
            };
            let err = if ok == 0 { last_error() } else { 0 };
            if ok == 0 && err != ERROR_MORE_DATA {
                return Err(map_error(err, "consultando bitmap do volume"));
            }
            let got_start = i64::from_le_bytes(
                buf.get(0..8)
                    .and_then(|s| s.try_into().ok())
                    .unwrap_or([0; 8]),
            );
            let bitmap_clusters = i64::from_le_bytes(
                buf.get(8..16)
                    .and_then(|s| s.try_into().ok())
                    .unwrap_or([0; 8]),
            );
            let data_bytes = (ret as usize).saturating_sub(16);
            if got_start != start_lcn || bitmap_clusters < 0 {
                return Err(SourceError::new(
                    SourceErrorKind::Io,
                    "resposta inesperada do bitmap do volume",
                ));
            }
            out.extend_from_slice(buf.get(16..16 + data_bytes).unwrap_or(&[]));
            if ok != 0 || data_bytes == 0 {
                break;
            }
            start_lcn += (data_bytes as i64) * 8;
            if start_lcn as u64 >= total_clusters {
                break;
            }
        }
        out.truncate(total_clusters.div_ceil(8) as usize);
        Ok(out)
    }

    fn raw_read(&self, offset: u64, buf: &mut [u8]) -> Result<(), SourceError> {
        let mut ov = OVERLAPPED {
            Internal: 0,
            InternalHigh: 0,
            Offset: offset as u32,
            OffsetHigh: (offset >> 32) as u32,
            hEvent: 0,
        };
        let mut read = 0u32;
        // SAFETY: buf é alinhado (AlignedBuf) e do tamanho informado; offset alinhado ao setor.
        let ok = unsafe {
            ReadFile(
                self.handle.0,
                buf.as_mut_ptr(),
                buf.len() as u32,
                &mut read,
                &mut ov,
            )
        };
        if ok == 0 {
            return Err(map_error(
                last_error(),
                &format!("lendo {}: offset {offset}", self.describe()),
            ));
        }
        if read as usize != buf.len() {
            return Err(SourceError::new(
                if read == 0 {
                    SourceErrorKind::OutOfRange
                } else {
                    SourceErrorKind::Io
                },
                format!("leitura curta em {offset}: {read} de {} bytes", buf.len()),
            ));
        }
        Ok(())
    }
}

impl BlockSource for WinDevice {
    fn len(&self) -> u64 {
        self.len
    }

    fn sector_size(&self) -> u32 {
        self.sector
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), SourceError> {
        if buf.is_empty() {
            return Ok(());
        }
        let end = offset
            .checked_add(buf.len() as u64)
            .filter(|&e| e <= self.len)
            .ok_or_else(|| {
                SourceError::new(SourceErrorKind::OutOfRange, "leitura além do fim do volume")
            })?;
        let sector = u64::from(self.sector);
        let a_start = offset / sector * sector;
        let a_end = end.div_ceil(sector) * sector;
        let cap = (a_end - a_start).min(MAX_IO) as usize;
        let mut bounce = AlignedBuf::new(cap, 4096).ok_or_else(|| {
            SourceError::new(SourceErrorKind::Io, "sem memória para buffer alinhado")
        })?;

        let mut pos = a_start;
        while pos < a_end {
            let n = (a_end - pos).min(MAX_IO) as usize;
            let chunk = bounce.as_mut_slice().get_mut(..n).ok_or_else(|| {
                SourceError::new(SourceErrorKind::Io, "buffer interno inconsistente")
            })?;
            self.raw_read(pos, chunk)?;
            let copy_start = pos.max(offset);
            let copy_end = (pos + n as u64).min(end);
            let from = chunk.get((copy_start - pos) as usize..(copy_end - pos) as usize);
            let to = buf.get_mut((copy_start - offset) as usize..(copy_end - offset) as usize);
            match (from, to) {
                (Some(f), Some(t)) => t.copy_from_slice(f),
                _ => {
                    return Err(SourceError::new(
                        SourceErrorKind::Io,
                        "cópia interna fora dos limites",
                    ));
                }
            }
            pos += n as u64;
        }
        Ok(())
    }

    fn describe(&self) -> String {
        self.path.clone()
    }
}

/// Só aceita espaços de nomes de dispositivo, nunca um arquivo comum.
fn is_device_path(path: &str) -> bool {
    let p = path.to_ascii_lowercase();
    let simple = |rest: &str| !rest.is_empty() && !rest.contains(['\\', '/']);
    if let Some(rest) = p.strip_prefix(r"\\.\") {
        return simple(rest);
    }
    if let Some(rest) = p.strip_prefix(r"\\?\globalroot\device\") {
        return simple(rest);
    }
    p.strip_prefix(r"\\?\")
        .is_some_and(|rest| rest.starts_with("volume{") && simple(rest))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn so_dispositivos() {
        assert!(is_device_path(r"\\.\C:"));
        assert!(is_device_path(r"\\.\PhysicalDrive0"));
        assert!(is_device_path(
            r"\\?\GLOBALROOT\Device\HarddiskVolumeShadowCopy3"
        ));
        assert!(is_device_path(
            r"\\?\Volume{11111111-2222-3333-4444-555555555555}"
        ));
        assert!(!is_device_path(r"C:\arquivo.img"));
        assert!(!is_device_path(r"\\?\C:\arquivo.img"));
        assert!(!is_device_path(r"\\.\C:\arquivo.img"));
        assert!(!is_device_path(r"\\.\"));
    }
}
