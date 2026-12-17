//! Registros do `$MFT`: fixups, cabeçalho e lista de atributos.

use lazaro_core::{FileRef, LeBytes};

use crate::NtfsError;
use crate::attr::{AT_END, Attribute, parse_attribute};

pub const FLAG_IN_USE: u16 = 0x0001;
pub const FLAG_DIRECTORY: u16 = 0x0002;

/// O NTFS protege cada bloco de 512 bytes de um registro com o *update sequence number*.
pub const FIXUP_STRIDE: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecordSig {
    File,
    /// Marcado como corrompido (normalmente pelo chkdsk).
    Baad,
    /// Só zeros: registro nunca usado.
    Empty,
    /// Outra coisa (lixo, ou não é um registro).
    Other,
}

#[derive(Debug, Clone)]
pub struct RecordHeader {
    pub sig: RecordSig,
    pub lsn: u64,
    pub seq: u16,
    pub link_count: u16,
    pub first_attr: u16,
    pub flags: u16,
    pub used: u32,
    pub alloc: u32,
    pub base: FileRef,
    /// Blocos de 512 bytes cujo USN não confere (escrita "rasgada").
    pub torn_blocks: u16,
}

impl RecordHeader {
    pub fn in_use(&self) -> bool {
        self.flags & FLAG_IN_USE != 0
    }

    pub fn is_dir(&self) -> bool {
        self.flags & FLAG_DIRECTORY != 0
    }

    pub fn is_extension(&self) -> bool {
        self.base.record != 0
    }
}

#[derive(Debug, Clone)]
pub struct Record {
    pub header: RecordHeader,
    pub attrs: Vec<Attribute>,
    /// A lista de atributos parou antes do marcador de fim (corrupção).
    pub attrs_truncated: bool,
}

pub fn signature(buf: &[u8]) -> RecordSig {
    match buf.get(0..4) {
        Some(b"FILE") => RecordSig::File,
        Some(b"BAAD") => RecordSig::Baad,
        _ if buf.iter().all(|&b| b == 0) => RecordSig::Empty,
        _ => RecordSig::Other,
    }
}

/// Aplica os fixups no lugar. Devolve quantos blocos estavam rasgados; blocos rasgados ficam
/// como estão (os bytes atuais são mais plausíveis do que misturar versões).
pub fn apply_fixups(buf: &mut [u8]) -> Result<u16, NtfsError> {
    let usa_off = usize::from(buf.u16_at(4)?);
    let usa_cnt = usize::from(buf.u16_at(6)?);
    if usa_cnt == 0 {
        return Ok(0);
    }
    if usa_cnt > buf.len() / FIXUP_STRIDE + 1 {
        return Err(NtfsError::Corrupt(format!(
            "update sequence array com {usa_cnt} entradas"
        )));
    }
    let usn = buf.u16_at(usa_off)?;
    let mut torn = 0u16;
    for i in 1..usa_cnt {
        let pos = i * FIXUP_STRIDE - 2;
        if pos + 2 > buf.len() {
            break;
        }
        let stored = buf.u16_at(usa_off + 2 * i)?;
        if buf.u16_at(pos)? != usn {
            torn += 1;
            continue;
        }
        if let Some(dst) = buf.get_mut(pos..pos + 2) {
            dst.copy_from_slice(&stored.to_le_bytes());
        }
    }
    Ok(torn)
}

/// Interpreta um registro bruto (aplica os fixups no próprio buffer).
pub fn parse(buf: &mut [u8], total_clusters: u64) -> Result<Record, NtfsError> {
    let sig = signature(buf);
    match sig {
        RecordSig::File | RecordSig::Baad => {}
        RecordSig::Empty => return Err(NtfsError::Corrupt("registro vazio".into())),
        RecordSig::Other => {
            return Err(NtfsError::Corrupt("assinatura de registro ausente".into()));
        }
    }
    let torn_blocks = match apply_fixups(buf) {
        Ok(t) => t,
        Err(_) if sig == RecordSig::Baad => 0,
        Err(e) => return Err(e),
    };
    let b: &[u8] = buf;
    let header = RecordHeader {
        sig,
        lsn: b.u64_at(0x08)?,
        seq: b.u16_at(0x10)?,
        link_count: b.u16_at(0x12)?,
        first_attr: b.u16_at(0x14)?,
        flags: b.u16_at(0x16)?,
        used: b.u32_at(0x18)?,
        alloc: b.u32_at(0x1C)?,
        base: FileRef::from_raw(b.u64_at(0x20)?),
        torn_blocks,
    };

    let used = header.used as usize;
    let end = if used >= usize::from(header.first_attr) && used <= b.len() {
        used
    } else {
        b.len()
    };
    let mut attrs = Vec::new();
    let mut attrs_truncated = true;
    let mut off = usize::from(header.first_attr);
    while off + 4 <= end && attrs.len() < 512 {
        let t = b.u32_at(off)?;
        if t == AT_END {
            attrs_truncated = false;
            break;
        }
        let Ok(len) = b.u32_at(off + 4) else { break };
        let len = len as usize;
        if len < 0x18 || len % 8 != 0 || off + len > end {
            break;
        }
        let Ok(a) = b.bytes_at(off, len) else { break };
        match parse_attribute(a, total_clusters) {
            Some(attr) => attrs.push(attr),
            None => break,
        }
        off += len;
    }
    Ok(Record {
        header,
        attrs,
        attrs_truncated,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testvol::RecordBuilder;

    #[test]
    fn fixups_restauram_bytes() {
        let raw = RecordBuilder::new(7, 3, FLAG_IN_USE)
            .resident_data(&[0xEE; 700])
            .build(1024);
        // os 2 últimos bytes de cada bloco contêm o USN antes dos fixups
        assert_eq!(
            u16::from_le_bytes([raw[510], raw[511]]),
            u16::from_le_bytes([raw[0x30], raw[0x31]])
        );
        let mut buf = raw.clone();
        assert_eq!(apply_fixups(&mut buf).unwrap(), 0);
        assert_eq!(&buf[510..512], &[0xEE, 0xEE]);
    }

    #[test]
    fn bloco_rasgado_e_detectado() {
        let mut raw = RecordBuilder::new(7, 3, FLAG_IN_USE).build(1024);
        raw[1022] ^= 0xFF;
        let rec = parse(&mut raw, 0).unwrap();
        assert_eq!(rec.header.torn_blocks, 1);
    }

    #[test]
    fn nunca_entra_em_panico() {
        let mut x: u64 = 0x0123_4567_89AB_CDEF;
        let base = RecordBuilder::new(9, 1, FLAG_IN_USE).build(1024);
        for _ in 0..20_000 {
            let mut buf = base.clone();
            for _ in 0..(x % 40) {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                let i = (x % 1024) as usize;
                buf[i] = (x >> 32) as u8;
            }
            let _ = parse(&mut buf, x % 100_000);
            let mut junk: Vec<u8> = (0..1024)
                .map(|i| (x.rotate_left(i % 64) >> 3) as u8)
                .collect();
            junk[0..4].copy_from_slice(b"FILE");
            let _ = parse(&mut junk, 0);
        }
    }
}
