//! Setor de boot: geometria do volume, validação e uso da cópia de segurança.

use lazaro_core::{BlockSource, LeBytes};

use crate::io::read_lossy;
use crate::{FatError, FatKind};

/// Onde fica a pasta raiz.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RootDir {
    /// FAT12/16: região fixa (bytes) antes da área de dados.
    Fixed { offset: u64, len: u64 },
    /// FAT32 e exFAT: cadeia de clusters comum.
    Chain(u32),
}

#[derive(Debug, Clone)]
pub(crate) struct Geometry {
    pub kind: FatKind,
    /// Bytes por cluster.
    pub cluster: u64,
    /// Início da primeira FAT, em bytes.
    pub fat_offset: u64,
    /// Tamanho de cada cópia da FAT, em bytes.
    pub fat_len: u64,
    pub fat_copies: u64,
    /// Cópia em uso quando o espelhamento está desligado.
    pub active_fat: u64,
    pub root: RootDir,
    /// Posição do cluster 2, em bytes.
    pub data_offset: u64,
    pub clusters: u32,
    /// Rótulo gravado no setor de boot (bytes OEM).
    pub label: Vec<u8>,
    pub used_backup: bool,
}

impl Geometry {
    /// Maior número de cluster válido (o primeiro é o 2).
    pub fn max_cluster(&self) -> u32 {
        self.clusters.saturating_add(1)
    }

    pub fn is_valid(&self, cluster: u32) -> bool {
        cluster >= 2 && cluster <= self.max_cluster()
    }

    /// Posição em bytes de um cluster (que deve ser válido).
    pub fn offset_of(&self, cluster: u32) -> u64 {
        let index = u64::from(cluster.saturating_sub(2));
        self.data_offset
            .saturating_add(index.saturating_mul(self.cluster))
    }

    /// Bytes da área de dados.
    pub fn data_len(&self) -> u64 {
        u64::from(self.clusters).saturating_mul(self.cluster)
    }

    fn same_layout(&self, other: &Geometry) -> bool {
        self.cluster == other.cluster
            && self.fat_offset == other.fat_offset
            && self.fat_len == other.fat_len
            && self.data_offset == other.data_offset
            && self.clusters == other.clusters
            && self.root == other.root
    }

    /// Quanto sobra na FAT32 depois da última entrada usada: formatadores deixam pouca folga.
    fn fat_slack(&self) -> u64 {
        (self.fat_len / 4).abs_diff(u64::from(self.clusters) + 2)
    }

    /// Clusters necessários para `size` bytes.
    pub fn clusters_for(&self, size: u64) -> u64 {
        size.div_ceil(self.cluster.max(1))
    }
}

/// Por que um setor não serviu.
enum Reject {
    /// É claramente outro sistema de arquivos: nem adianta procurar a cópia.
    Foreign(String),
    Invalid(String),
}

impl From<lazaro_core::OutOfBounds> for Reject {
    fn from(e: lazaro_core::OutOfBounds) -> Self {
        Reject::Invalid(e.to_string())
    }
}

fn invalid<T>(msg: impl Into<String>) -> Result<T, Reject> {
    Err(Reject::Invalid(msg.into()))
}

const BOOT_LEN: usize = 512;
const SECTOR_SIZES: [u64; 4] = [512, 1024, 2048, 4096];

/// Lê 512 bytes; `None` quando estão ilegíveis ou fora da fonte.
fn read_boot(src: &dyn BlockSource, offset: u64) -> Result<Option<Vec<u8>>, FatError> {
    let mut buf = vec![0u8; BOOT_LEN];
    let bad = read_lossy(src, offset, &mut buf)?;
    Ok(bad.is_empty().then_some(buf))
}

pub(crate) fn open(src: &dyn BlockSource) -> Result<Geometry, FatError> {
    let head = read_boot(src, 0)?;
    let main = match &head {
        Some(h) => parse(h, src.len()),
        None => invalid("setor de boot ilegível"),
    };
    match main {
        Ok(geo) if geo.kind == FatKind::ExFat => {
            let sector = head.as_deref().map_or(512, exfat_sector_size);
            if exfat_checksum_ok(src, 0, sector)? {
                return Ok(geo);
            }
            // o principal parece bom, mas a soma não confere: só troca por uma cópia íntegra
            match exfat_backup(src, true)? {
                Some(b) => Ok(b),
                None => Ok(geo),
            }
        }
        Ok(geo) if geo.kind == FatKind::Fat32 => {
            let hint = head.as_deref().and_then(|h| h.u16_at(50).ok());
            let main_ok = any_fat_header_ok(src, &geo)?;
            match fat32_backup(src, hint)? {
                // divergência entre as cópias: fica a que explica melhor o tamanho da FAT
                Some(b)
                    if !main_ok || (!b.same_layout(&geo) && b.fat_slack() < geo.fat_slack()) =>
                {
                    Ok(b)
                }
                _ => Ok(geo),
            }
        }
        Ok(geo) => Ok(geo),
        Err(Reject::Foreign(m)) => Err(FatError::NotFat(m)),
        Err(Reject::Invalid(m)) => {
            let hint = head.as_deref().and_then(|h| h.u16_at(50).ok());
            if let Some(b) = fat32_backup(src, hint)? {
                return Ok(b);
            }
            if let Some(b) = exfat_backup(src, false)? {
                return Ok(b);
            }
            Err(FatError::NotFat(m))
        }
    }
}

/// Procura a cópia do boot de um FAT32. Só aceita se a FAT apontada por ela começar como
/// uma FAT de verdade: um setor 6 esquecido de uma formatação antiga não basta.
fn fat32_backup(src: &dyn BlockSource, hint: Option<u16>) -> Result<Option<Geometry>, FatError> {
    let mut tried: Vec<u64> = Vec::new();
    let sectors = hint
        .filter(|h| (1..=64).contains(h))
        .into_iter()
        .chain([6u16]);
    for s in sectors {
        for size in SECTOR_SIZES {
            let off = u64::from(s) * size;
            if tried.contains(&off) {
                continue;
            }
            tried.push(off);
            let Some(h) = read_boot(src, off)? else {
                continue;
            };
            if h.u16_at(510).ok() != Some(0xAA55) {
                continue;
            }
            let Ok(mut geo) = parse(&h, src.len()) else {
                continue;
            };
            if geo.kind == FatKind::Fat32 && any_fat_header_ok(src, &geo)? {
                geo.used_backup = true;
                return Ok(Some(geo));
            }
        }
    }
    Ok(None)
}

/// Cópia do boot do exFAT, no setor 12.
fn exfat_backup(
    src: &dyn BlockSource,
    require_checksum: bool,
) -> Result<Option<Geometry>, FatError> {
    for size in SECTOR_SIZES {
        let off = 12 * size;
        let Some(h) = read_boot(src, off)? else {
            continue;
        };
        if exfat_sector_size(&h) != size {
            continue;
        }
        let Ok(mut geo) = parse(&h, src.len()) else {
            continue;
        };
        if geo.kind != FatKind::ExFat {
            continue;
        }
        let good = exfat_checksum_ok(src, off, size)?
            || (!require_checksum && any_fat_header_ok(src, &geo)?);
        if good {
            geo.used_backup = true;
            return Ok(Some(geo));
        }
    }
    Ok(None)
}

fn exfat_sector_size(h: &[u8]) -> u64 {
    match h.u8_at(108) {
        Ok(s) if (9..=12).contains(&s) => 1u64 << s,
        _ => 512,
    }
}

/// Confere a soma dos 11 primeiros setores de uma região de boot do exFAT, guardada no
/// décimo segundo. `VolumeFlags` (106..108) e `PercentInUse` (112) ficam de fora.
fn exfat_checksum_ok(src: &dyn BlockSource, offset: u64, sector: u64) -> Result<bool, FatError> {
    let mut buf = vec![0u8; (sector as usize).saturating_mul(12)];
    if !read_lossy(src, offset, &mut buf)?.is_empty() {
        return Ok(false);
    }
    let (data, stored) = buf
        .split_at_checked(sector as usize * 11)
        .unwrap_or_default();
    let sum = exfat_boot_checksum(data);
    Ok(!stored.is_empty() && stored.chunks_exact(4).all(|c| c == sum.to_le_bytes()))
}

pub(crate) fn exfat_boot_checksum(data: &[u8]) -> u32 {
    let mut sum: u32 = 0;
    for (i, b) in data.iter().enumerate() {
        if matches!(i, 106 | 107 | 112) {
            continue;
        }
        sum = sum.rotate_right(1).wrapping_add(u32::from(*b));
    }
    sum
}

fn any_fat_header_ok(src: &dyn BlockSource, geo: &Geometry) -> Result<bool, FatError> {
    for copy in 0..geo.fat_copies {
        if fat_header_ok(src, geo, copy)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// A entrada 0 de toda FAT repete o descritor de mídia com o resto em 1.
pub(crate) fn fat_header_ok(
    src: &dyn BlockSource,
    geo: &Geometry,
    copy: u64,
) -> Result<bool, FatError> {
    let mut b = [0u8; 4];
    let off = geo
        .fat_offset
        .saturating_add(copy.saturating_mul(geo.fat_len));
    if !read_lossy(src, off, &mut b)?.is_empty() {
        return Ok(false);
    }
    let v = u32::from_le_bytes(b);
    let media_ok = v & 0xFF >= 0xF0;
    Ok(media_ok
        && match geo.kind {
            FatKind::Fat12 | FatKind::Fat16 => v & 0xFF00 == 0xFF00,
            FatKind::Fat32 => v & 0x0FFF_FF00 == 0x0FFF_FF00,
            FatKind::ExFat => v & 0xFFFF_FF00 == 0xFFFF_FF00,
        })
}

fn parse(h: &[u8], src_len: u64) -> Result<Geometry, Reject> {
    let oem = h.bytes_at(3, 8)?;
    let foreign: &[(&[u8], &str)] = &[
        (b"NTFS    ", "o volume é NTFS"),
        (b"-FVE-FS-", "o volume está protegido pelo BitLocker"),
        (b"ReFS", "o volume é ReFS"),
    ];
    for (sig, msg) in foreign {
        if oem.starts_with(sig) {
            return Err(Reject::Foreign((*msg).to_string()));
        }
    }
    if oem == b"EXFAT   " {
        parse_exfat(h, src_len)
    } else {
        parse_fat(h, src_len)
    }
}

fn parse_fat(h: &[u8], src_len: u64) -> Result<Geometry, Reject> {
    let j0 = h.u8_at(0)?;
    let jump = (j0 == 0xEB && h.u8_at(2)? == 0x90) || j0 == 0xE9;
    let signature = h.u16_at(510)? == 0xAA55;
    let names_fat = h.bytes_at(54, 3)? == b"FAT" || h.bytes_at(82, 3)? == b"FAT";
    if !(jump || (signature && names_fat)) {
        return invalid("sem setor de boot de FAT");
    }
    let sector = u64::from(h.u16_at(11)?);
    if !SECTOR_SIZES.contains(&sector) {
        return invalid(format!("tamanho de setor inválido ({sector})"));
    }
    let per_cluster = u64::from(h.u8_at(13)?);
    if !per_cluster.is_power_of_two() {
        return invalid(format!("setores por cluster inválido ({per_cluster})"));
    }
    let reserved = u64::from(h.u16_at(14)?);
    let copies = u64::from(h.u8_at(16)?);
    let root_entries = u64::from(h.u16_at(17)?);
    let media = h.u8_at(21)?;
    if reserved == 0 || !(1..=4).contains(&copies) || !(media == 0xF0 || media >= 0xF8) {
        return invalid("parâmetros do setor de boot inconsistentes");
    }
    let total16 = u64::from(h.u16_at(19)?);
    let total = if total16 != 0 {
        total16
    } else {
        u64::from(h.u32_at(32)?)
    };
    let fat16_size = u64::from(h.u16_at(22)?);
    // a especificação e o Windows distinguem a estrutura do FAT32 por este campo zerado
    let is32 = fat16_size == 0;
    let fat_size = if is32 {
        u64::from(h.u32_at(36)?)
    } else {
        fat16_size
    };
    if total == 0 || fat_size == 0 || is32 != (root_entries == 0) {
        return invalid("parâmetros do setor de boot inconsistentes");
    }
    let root_sectors = (root_entries * 32).div_ceil(sector);
    let root_start = reserved + copies * fat_size;
    let data_start = root_start + root_sectors;
    if data_start >= total {
        return invalid("área de dados vazia");
    }
    let counted = (total - data_start) / per_cluster;
    let kind = if is32 {
        FatKind::Fat32
    } else if counted < 4085 {
        FatKind::Fat12
    } else if counted < 65_525 {
        FatKind::Fat16
    } else {
        return invalid("clusters demais para FAT16");
    };
    let fat_len = fat_size * sector;
    let fat_entries = match kind {
        FatKind::Fat12 => fat_len * 2 / 3,
        FatKind::Fat16 => fat_len / 2,
        _ => fat_len / 4,
    };
    let clusters = counted.min(fat_entries.saturating_sub(2)).min(0x0FFF_FFF5);
    if clusters == 0 {
        return invalid("nenhum cluster de dados");
    }
    let data_offset = data_start * sector;
    if data_offset >= src_len {
        return invalid("a área de dados começa depois do fim da unidade");
    }
    let (root, active_fat, label_at) = if is32 {
        if h.u16_at(42)? != 0 {
            return invalid("versão de FAT32 desconhecida");
        }
        let root = h.u32_at(44)? & 0x0FFF_FFFF;
        if root < 2 || u64::from(root) > clusters + 1 {
            return invalid("cluster da pasta raiz inválido");
        }
        let flags = u64::from(h.u16_at(40)?);
        let active = if flags & 0x80 != 0 { flags & 0x0F } else { 0 };
        (RootDir::Chain(root), active, 66)
    } else {
        let root = RootDir::Fixed {
            offset: root_start * sector,
            len: root_entries * 32,
        };
        (root, 0, 38)
    };
    // assinatura estendida 0x29: número de série, rótulo e nome do tipo são válidos
    let label = if h.u8_at(label_at)? == 0x29 {
        h.bytes_at(label_at + 5, 11)?.to_vec()
    } else {
        Vec::new()
    };
    Ok(Geometry {
        kind,
        cluster: per_cluster * sector,
        fat_offset: reserved * sector,
        fat_len,
        fat_copies: copies,
        active_fat: if active_fat < copies { active_fat } else { 0 },
        root,
        data_offset,
        clusters: clusters as u32,
        label,
        used_backup: false,
    })
}

fn parse_exfat(h: &[u8], src_len: u64) -> Result<Geometry, Reject> {
    if h.u16_at(510)? != 0xAA55 {
        return invalid("setor de boot do exFAT sem assinatura");
    }
    if h.bytes_at(11, 53)?.iter().any(|&b| b != 0) {
        return invalid("setor de boot do exFAT danificado");
    }
    let sector_shift = u32::from(h.u8_at(108)?);
    let cluster_shift = u32::from(h.u8_at(109)?);
    if !(9..=12).contains(&sector_shift) || cluster_shift > 25 - sector_shift {
        return invalid("tamanho de setor ou de cluster inválido no exFAT");
    }
    let fat_start = u64::from(h.u32_at(80)?);
    let fat_size = u64::from(h.u32_at(84)?);
    let heap_start = u64::from(h.u32_at(88)?);
    let counted = u64::from(h.u32_at(92)?);
    let root = h.u32_at(96)?;
    let copies = u64::from(h.u8_at(110)?);
    if !(1..=2).contains(&copies)
        || fat_start < 12
        || fat_size == 0
        || heap_start < fat_start + fat_size * copies
    {
        return invalid("parâmetros do exFAT inconsistentes");
    }
    let fat_len = fat_size << sector_shift;
    let clusters = counted
        .min((fat_len / 4).saturating_sub(2))
        .min(0xFFFF_FFF5);
    if clusters == 0 || root < 2 || u64::from(root) > clusters + 1 {
        return invalid("parâmetros do exFAT inconsistentes");
    }
    let data_offset = heap_start << sector_shift;
    if data_offset >= src_len {
        return invalid("a área de dados começa depois do fim da unidade");
    }
    let active = u64::from(h.u16_at(106)? & 1);
    Ok(Geometry {
        kind: FatKind::ExFat,
        cluster: 1u64 << (sector_shift + cluster_shift),
        fat_offset: fat_start << sector_shift,
        fat_len,
        fat_copies: copies,
        active_fat: if active < copies { active } else { 0 },
        root: RootDir::Chain(root),
        data_offset,
        clusters: clusters as u32,
        label: Vec::new(),
        used_backup: false,
    })
}
