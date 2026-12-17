//! Tabelas de partição (MBR, EBR e GPT) de um disco inteiro.

use lazaro_core::text::utf16le_lossy;
use lazaro_core::{BlockSource, LeBytes};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Partition {
    pub start: u64,
    pub len: u64,
    pub name: String,
}

fn read(src: &dyn BlockSource, off: u64, n: usize) -> Option<Vec<u8>> {
    let mut b = vec![0u8; n];
    src.read_at(off, &mut b).ok()?;
    Some(b)
}

/// Lista as partições, em ordem de posição. Vazio se não houver tabela reconhecível.
pub fn list(src: &dyn BlockSource) -> Vec<Partition> {
    let mut out = Vec::new();
    for sector in [u64::from(src.sector_size().max(512)), 512, 4096] {
        out = gpt(src, sector);
        if !out.is_empty() {
            break;
        }
    }
    if out.is_empty() {
        out = mbr(src, u64::from(src.sector_size().max(512)));
    }
    out.retain(|p| p.len > 0 && p.start > 0 && p.start < src.len());
    for p in &mut out {
        p.len = p.len.min(src.len() - p.start);
    }
    out.sort_by_key(|p| p.start);
    out.dedup_by_key(|p| p.start);
    out
}

fn gpt(src: &dyn BlockSource, sector: u64) -> Vec<Partition> {
    let backup = src.len().saturating_sub(sector) / sector * sector;
    for at in [sector, backup] {
        let v = gpt_at(src, at, sector);
        if !v.is_empty() {
            return v;
        }
    }
    Vec::new()
}

fn gpt_at(src: &dyn BlockSource, at: u64, sector: u64) -> Vec<Partition> {
    let Some(h) = read(src, at, 512) else {
        return Vec::new();
    };
    if h.get(0..8) != Some(b"EFI PART") {
        return Vec::new();
    }
    let (Ok(lba), Ok(count), Ok(size)) = (h.u64_at(72), h.u32_at(80), h.u32_at(84)) else {
        return Vec::new();
    };
    if !(128..=4096).contains(&size) || count == 0 || count > 1024 {
        return Vec::new();
    }
    let Some(table) = lba
        .checked_mul(sector)
        .and_then(|off| read(src, off, (count * size) as usize))
    else {
        return Vec::new();
    };
    table
        .chunks_exact(size as usize)
        .filter_map(|e| {
            if e.get(0..16)?.iter().all(|&b| b == 0) {
                return None;
            }
            let (first, last) = (e.u64_at(32).ok()?, e.u64_at(40).ok()?);
            let count = last.checked_sub(first)?.checked_add(1)?;
            let name = utf16le_lossy(e.get(56..128)?);
            Some(Partition {
                start: first.checked_mul(sector)?,
                len: count.checked_mul(sector)?,
                name: name.split('\0').next().unwrap_or("").trim().to_string(),
            })
        })
        .collect()
}

fn mbr_entries(b: &[u8]) -> Vec<(u8, u64, u64)> {
    (0..4)
        .filter_map(|i| {
            let e = b.get(446 + i * 16..462 + i * 16)?;
            let kind = *e.get(4)?;
            let start = u64::from(e.u32_at(8).ok()?);
            let len = u64::from(e.u32_at(12).ok()?);
            (kind != 0 && len > 0).then_some((kind, start, len))
        })
        .collect()
}

fn mbr(src: &dyn BlockSource, sector: u64) -> Vec<Partition> {
    let Some(b) = read(src, 0, 512) else {
        return Vec::new();
    };
    let valid_flags = (0..4).all(|i| matches!(b.get(446 + i * 16), Some(0 | 0x80)));
    if b.get(510..512) != Some(&[0x55, 0xAA]) || !valid_flags {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut add = |start: u64, len: u64| {
        out.push(Partition {
            start: start.saturating_mul(sector),
            len: len.saturating_mul(sector),
            name: String::new(),
        });
    };
    for (kind, start, len) in mbr_entries(&b) {
        match kind {
            0xEE => {}
            0x05 | 0x0F | 0x85 => {
                // partições lógicas encadeadas
                let mut next = start;
                for _ in 0..128 {
                    let Some(e) = next.checked_mul(sector).and_then(|o| read(src, o, 512)) else {
                        break;
                    };
                    if e.get(510..512) != Some(&[0x55, 0xAA]) {
                        break;
                    }
                    let mut link = None;
                    for (k, s, l) in mbr_entries(&e) {
                        if matches!(k, 0x05 | 0x0F | 0x85) {
                            link = Some(start.saturating_add(s));
                        } else {
                            add(next.saturating_add(s), l);
                        }
                    }
                    match link {
                        Some(n) if n > next => next = n,
                        _ => break,
                    }
                }
            }
            _ => add(start, len),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use lazaro_core::MemSource;

    fn entry(kind: u8, start: u32, len: u32) -> [u8; 16] {
        let mut e = [0u8; 16];
        e[4] = kind;
        e[8..12].copy_from_slice(&start.to_le_bytes());
        e[12..16].copy_from_slice(&len.to_le_bytes());
        e
    }

    #[test]
    fn mbr_com_logicas() {
        let mut d = vec![0u8; 512 * 4096];
        d[446..462].copy_from_slice(&entry(7, 64, 100));
        d[462..478].copy_from_slice(&entry(5, 1000, 2000));
        d[510..512].copy_from_slice(&[0x55, 0xAA]);
        let e = 1000 * 512;
        d[e + 446..e + 462].copy_from_slice(&entry(0x0B, 8, 200));
        d[e + 462..e + 478].copy_from_slice(&entry(5, 500, 300));
        d[e + 510..e + 512].copy_from_slice(&[0x55, 0xAA]);
        let e = 1500 * 512;
        d[e + 446..e + 462].copy_from_slice(&entry(7, 8, 100));
        d[e + 510..e + 512].copy_from_slice(&[0x55, 0xAA]);
        let p = list(&MemSource::new(d, 512, "disco"));
        let got: Vec<(u64, u64)> = p.iter().map(|p| (p.start / 512, p.len / 512)).collect();
        assert_eq!(got, vec![(64, 100), (1008, 200), (1508, 100)]);
    }

    #[test]
    fn gpt_principal_e_copia() {
        let mut d = vec![0u8; 512 * 4096];
        let table = |d: &mut Vec<u8>, head: usize, lba: u64| {
            let h = head * 512;
            d[h..h + 8].copy_from_slice(b"EFI PART");
            d[h + 72..h + 80].copy_from_slice(&lba.to_le_bytes());
            d[h + 80..h + 84].copy_from_slice(&128u32.to_le_bytes());
            d[h + 84..h + 88].copy_from_slice(&128u32.to_le_bytes());
            let t = lba as usize * 512;
            d[t] = 1;
            d[t + 32..t + 40].copy_from_slice(&2048u64.to_le_bytes());
            d[t + 40..t + 48].copy_from_slice(&3000u64.to_le_bytes());
            for (i, u) in "Dados".encode_utf16().enumerate() {
                d[t + 56 + i * 2..t + 58 + i * 2].copy_from_slice(&u.to_le_bytes());
            }
        };
        table(&mut d, 1, 2);
        table(&mut d, 4095, 4000);
        let p = list(&MemSource::new(d.clone(), 512, "disco"));
        assert_eq!(p.len(), 1);
        assert_eq!((p[0].start, p[0].len), (2048 * 512, 953 * 512));
        assert_eq!(p[0].name, "Dados");
        d[512..1024].fill(0);
        assert_eq!(list(&MemSource::new(d, 512, "disco")), p);
    }

    #[test]
    fn sem_tabela() {
        assert!(list(&MemSource::new(vec![0u8; 1 << 16], 512, "vazio")).is_empty());
        assert!(list(&MemSource::new(vec![0xAA; 1 << 16], 512, "lixo")).is_empty());
    }
}
