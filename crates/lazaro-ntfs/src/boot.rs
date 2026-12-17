//! Boot sector do NTFS.

use lazaro_core::LeBytes;

use crate::NtfsError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootSector {
    pub bytes_per_sector: u32,
    pub cluster_size: u32,
    pub total_sectors: u64,
    pub mft_lcn: u64,
    pub mftmirr_lcn: u64,
    pub record_size: u32,
    pub index_size: u32,
    pub serial: u64,
}

impl BootSector {
    pub fn total_clusters(&self) -> u64 {
        self.total_sectors
            .saturating_mul(u64::from(self.bytes_per_sector))
            / u64::from(self.cluster_size)
    }

    pub fn volume_bytes(&self) -> u64 {
        self.total_sectors
            .saturating_mul(u64::from(self.bytes_per_sector))
    }
}

/// Tamanho codificado em i8: positivo = clusters; negativo = 2^(-v) bytes.
fn decode_size(v: i8, cluster: u32) -> Option<u32> {
    if v > 0 {
        u32::try_from(v).ok()?.checked_mul(cluster)
    } else {
        let shift = u32::from(v.unsigned_abs());
        if (9..=16).contains(&shift) {
            Some(1u32 << shift)
        } else {
            None
        }
    }
}

pub fn parse(b: &[u8]) -> Result<BootSector, NtfsError> {
    if b.bytes_at(3, 8)? != b"NTFS    " {
        return Err(NtfsError::NotNtfs(
            "assinatura OEM \"NTFS    \" ausente".into(),
        ));
    }
    if b.u16_at(0x1FE)? != 0xAA55 {
        return Err(NtfsError::NotNtfs("assinatura 0x55AA ausente".into()));
    }
    let bps = u32::from(b.u16_at(0x0B)?);
    if !bps.is_power_of_two() || !(256..=4096).contains(&bps) {
        return Err(NtfsError::NotNtfs(format!(
            "bytes por setor inválido: {bps}"
        )));
    }
    let spc_raw = b.u8_at(0x0D)?;
    let spc: u32 = if spc_raw <= 0x80 {
        u32::from(spc_raw)
    } else {
        let shift = 256 - u32::from(spc_raw);
        if shift > 20 {
            return Err(NtfsError::NotNtfs("setores por cluster inválido".into()));
        }
        1u32 << shift
    };
    if spc == 0 || !spc.is_power_of_two() {
        return Err(NtfsError::NotNtfs(format!(
            "setores por cluster inválido: {spc_raw:#x}"
        )));
    }
    let cluster_size = bps
        .checked_mul(spc)
        .filter(|&c| c <= 2 * 1024 * 1024)
        .ok_or_else(|| NtfsError::NotNtfs("tamanho de cluster inválido".into()))?;
    let total_sectors = b.u64_at(0x28)?;
    let mft_lcn = b.u64_at(0x30)?;
    let mftmirr_lcn = b.u64_at(0x38)?;
    let record_size = decode_size(b.i8_at(0x40)?, cluster_size)
        .filter(|&r| (256..=65536).contains(&r) && r.is_power_of_two())
        .ok_or_else(|| NtfsError::NotNtfs("tamanho de registro MFT inválido".into()))?;
    let index_size = decode_size(b.i8_at(0x44)?, cluster_size)
        .filter(|&r| (256..=65536).contains(&r) && r.is_power_of_two())
        .ok_or_else(|| NtfsError::NotNtfs("tamanho de buffer de índice inválido".into()))?;
    let serial = b.u64_at(0x48)?;

    let boot = BootSector {
        bytes_per_sector: bps,
        cluster_size,
        total_sectors,
        mft_lcn,
        mftmirr_lcn,
        record_size,
        index_size,
        serial,
    };
    if total_sectors == 0 || mft_lcn >= boot.total_clusters() {
        return Err(NtfsError::NotNtfs(
            "localização do $MFT fora do volume".into(),
        ));
    }
    Ok(boot)
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn sample() -> Vec<u8> {
        let mut b = vec![0u8; 512];
        b[3..11].copy_from_slice(b"NTFS    ");
        b[0x0B..0x0D].copy_from_slice(&512u16.to_le_bytes());
        b[0x0D] = 8;
        b[0x28..0x30].copy_from_slice(&(2048u64 * 8).to_le_bytes());
        b[0x30..0x38].copy_from_slice(&4u64.to_le_bytes());
        b[0x38..0x40].copy_from_slice(&2u64.to_le_bytes());
        b[0x40] = 0xF6; // 1024
        b[0x44] = 1; // 1 cluster
        b[0x48..0x50].copy_from_slice(&0x1234_5678u64.to_le_bytes());
        b[0x1FE] = 0x55;
        b[0x1FF] = 0xAA;
        b
    }

    #[test]
    fn valido() {
        let bs = parse(&sample()).unwrap();
        assert_eq!(bs.cluster_size, 4096);
        assert_eq!(bs.record_size, 1024);
        assert_eq!(bs.index_size, 4096);
        assert_eq!(bs.total_clusters(), 2048);
        assert_eq!(bs.mft_lcn, 4);
    }

    #[test]
    fn invalidos() {
        let mut b = sample();
        b[3] = b'X';
        assert!(parse(&b).is_err());
        let mut b = sample();
        b[0x0B] = 3;
        assert!(parse(&b).is_err());
        let mut b = sample();
        b[0x40] = 0x00;
        assert!(parse(&b).is_err());
        let mut b = sample();
        b[0x30..0x38].copy_from_slice(&u64::MAX.to_le_bytes());
        assert!(parse(&b).is_err());
        assert!(parse(&[0u8; 10]).is_err());
    }

    #[test]
    fn clusters_grandes() {
        let mut b = sample();
        b[0x0D] = 0xF4; // 2^12 setores = 2 MiB
        b[0x44] = 0xF4; // índice em bytes (4096), como o formatador faz com clusters grandes
        b[0x28..0x30].copy_from_slice(&(4096u64 * 64).to_le_bytes()); // 64 clusters
        let bs = parse(&b).unwrap();
        assert_eq!(bs.cluster_size, 2 * 1024 * 1024);
        assert_eq!(bs.index_size, 4096);
    }
}
