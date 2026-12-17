//! Atributos do NTFS: cabeçalho comum e os tipos que o Lázaro interpreta.

use lazaro_core::text::utf16le_lossy;
use lazaro_core::{FileRef, FileTime, LeBytes};

use crate::runlist::{self, Run};

pub const AT_STANDARD_INFORMATION: u32 = 0x10;
pub const AT_ATTRIBUTE_LIST: u32 = 0x20;
pub const AT_FILE_NAME: u32 = 0x30;
pub const AT_VOLUME_NAME: u32 = 0x60;
pub const AT_DATA: u32 = 0x80;
pub const AT_INDEX_ROOT: u32 = 0x90;
pub const AT_INDEX_ALLOCATION: u32 = 0xA0;
pub const AT_BITMAP: u32 = 0xB0;
pub const AT_REPARSE_POINT: u32 = 0xC0;
pub const AT_END: u32 = 0xFFFF_FFFF;

pub const ATTR_FLAG_COMPRESSED: u16 = 0x0001;
pub const ATTR_FLAG_ENCRYPTED: u16 = 0x4000;
pub const ATTR_FLAG_SPARSE: u16 = 0x8000;

#[derive(Debug, Clone)]
pub struct Attribute {
    pub type_code: u32,
    pub name: String,
    pub flags: u16,
    pub id: u16,
    pub body: AttrBody,
}

#[derive(Debug, Clone)]
pub enum AttrBody {
    Resident(Vec<u8>),
    NonResident(NonResident),
}

#[derive(Debug, Clone)]
pub struct NonResident {
    pub start_vcn: u64,
    pub last_vcn: u64,
    pub runs: Vec<Run>,
    pub runlist_complete: bool,
    /// log2 do número de clusters por unidade de compressão (0 = sem compressão).
    pub compression_unit: u8,
    pub alloc_size: u64,
    pub real_size: u64,
    pub init_size: u64,
}

/// Interpreta um atributo a partir do seu cabeçalho. `None` se o cabeçalho for inconsistente.
pub fn parse_attribute(a: &[u8], total_clusters: u64) -> Option<Attribute> {
    let type_code = a.u32_at(0).ok()?;
    let non_resident = a.u8_at(8).ok()?;
    let name_len = usize::from(a.u8_at(9).ok()?);
    let name_off = usize::from(a.u16_at(0x0A).ok()?);
    let flags = a.u16_at(0x0C).ok()?;
    let id = a.u16_at(0x0E).ok()?;
    let name = if name_len > 0 {
        utf16le_lossy(a.bytes_at(name_off, name_len * 2).ok()?)
    } else {
        String::new()
    };
    let body = match non_resident {
        0 => {
            let vlen = a.u32_at(0x10).ok()? as usize;
            let voff = usize::from(a.u16_at(0x14).ok()?);
            AttrBody::Resident(a.bytes_at(voff, vlen).ok()?.to_vec())
        }
        1 => {
            let start_vcn = a.u64_at(0x10).ok()?;
            let last_vcn = a.u64_at(0x18).ok()?;
            let rl_off = usize::from(a.u16_at(0x20).ok()?);
            let compression_unit = a.u8_at(0x22).ok()?;
            let alloc_size = a.u64_at(0x28).ok()?;
            let real_size = a.u64_at(0x30).ok()?;
            let init_size = a.u64_at(0x38).ok()?;
            let rl = a.get(rl_off..).unwrap_or(&[]);
            // last_vcn = u64::MAX (-1) indica atributo sem clusters
            let last = if last_vcn == u64::MAX {
                None
            } else {
                Some(last_vcn)
            };
            let (runs, runlist_complete) = runlist::decode(rl, start_vcn, last, total_clusters);
            AttrBody::NonResident(NonResident {
                start_vcn,
                last_vcn,
                runs,
                runlist_complete,
                compression_unit: if compression_unit > 16 {
                    0
                } else {
                    compression_unit
                },
                alloc_size,
                real_size,
                init_size,
            })
        }
        _ => return None,
    };
    Some(Attribute {
        type_code,
        name,
        flags,
        id,
        body,
    })
}

/// `$STANDARD_INFORMATION`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StdInfo {
    pub created: FileTime,
    pub modified: FileTime,
    pub mft_changed: FileTime,
    pub accessed: FileTime,
    pub dos_attrs: u32,
}

pub fn parse_std_info(v: &[u8]) -> Option<StdInfo> {
    Some(StdInfo {
        created: FileTime(v.u64_at(0).ok()?),
        modified: FileTime(v.u64_at(8).ok()?),
        mft_changed: FileTime(v.u64_at(16).ok()?),
        accessed: FileTime(v.u64_at(24).ok()?),
        dos_attrs: v.u32_at(32).ok()?,
    })
}

/// `$FILE_NAME`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileName {
    pub parent: FileRef,
    pub created: FileTime,
    pub modified: FileTime,
    pub mft_changed: FileTime,
    pub accessed: FileTime,
    pub alloc_size: u64,
    pub real_size: u64,
    pub flags: u32,
    /// 0 POSIX, 1 Win32, 2 DOS, 3 Win32 & DOS.
    pub namespace: u8,
    pub name: String,
}

impl FileName {
    /// Prioridade para escolher o nome a exibir (menor = melhor).
    pub fn rank(&self) -> u8 {
        match self.namespace {
            1 | 3 => 0,
            0 => 1,
            _ => 2,
        }
    }
}

pub fn parse_file_name(v: &[u8]) -> Option<FileName> {
    let name_len = usize::from(v.u8_at(0x40).ok()?);
    if name_len == 0 {
        return None;
    }
    let namespace = v.u8_at(0x41).ok()?;
    if namespace > 3 {
        return None;
    }
    let name = utf16le_lossy(v.bytes_at(0x42, name_len * 2).ok()?);
    Some(FileName {
        parent: FileRef::from_raw(v.u64_at(0).ok()?),
        created: FileTime(v.u64_at(0x08).ok()?),
        modified: FileTime(v.u64_at(0x10).ok()?),
        mft_changed: FileTime(v.u64_at(0x18).ok()?),
        accessed: FileTime(v.u64_at(0x20).ok()?),
        alloc_size: v.u64_at(0x28).ok()?,
        real_size: v.u64_at(0x30).ok()?,
        flags: v.u32_at(0x38).ok()?,
        namespace,
        name,
    })
}

/// Entrada de `$ATTRIBUTE_LIST`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttrListEntry {
    pub type_code: u32,
    pub name: String,
    pub start_vcn: u64,
    pub record: FileRef,
    pub id: u16,
}

pub fn parse_attr_list(v: &[u8]) -> Vec<AttrListEntry> {
    let mut out = Vec::new();
    let mut off = 0usize;
    while off + 0x1A <= v.len() && out.len() < 65_536 {
        let (Ok(type_code), Ok(rec_len)) = (v.u32_at(off), v.u16_at(off + 4)) else {
            break;
        };
        let rec_len = usize::from(rec_len);
        if type_code == AT_END || rec_len < 0x1A || off + rec_len > v.len() {
            break;
        }
        let entry = (|| {
            let name_len = usize::from(v.u8_at(off + 6).ok()?);
            let name_off = usize::from(v.u8_at(off + 7).ok()?);
            let name = if name_len > 0 {
                utf16le_lossy(v.bytes_at(off + name_off, name_len * 2).ok()?)
            } else {
                String::new()
            };
            Some(AttrListEntry {
                type_code,
                name,
                start_vcn: v.u64_at(off + 8).ok()?,
                record: FileRef::from_raw(v.u64_at(off + 0x10).ok()?),
                id: v.u16_at(off + 0x18).ok()?,
            })
        })();
        if let Some(e) = entry {
            out.push(e);
        }
        off += rec_len;
    }
    out
}
