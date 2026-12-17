//! Somas de verificação usadas pelos formatos. As tabelas são calculadas na compilação.

use crate::stream::{Reader, Seq, word};

/// Oito tabelas para processar 8 bytes por vez (polinômio refletido).
#[allow(clippy::indexing_slicing)] // só roda na compilação: um índice errado nem compila
const fn slicing_tables(poly: u32) -> [[u32; 256]; 8] {
    let mut t = [[0u32; 256]; 8];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 { (c >> 1) ^ poly } else { c >> 1 };
            k += 1;
        }
        t[0][i] = c;
        i += 1;
    }
    let mut n = 1;
    while n < 8 {
        let mut i = 0;
        while i < 256 {
            let c = t[n - 1][i];
            t[n][i] = (c >> 8) ^ t[0][(c & 0xFF) as usize];
            i += 1;
        }
        n += 1;
    }
    t
}

static CRC32_T: [[u32; 256]; 8] = slicing_tables(0xEDB8_8320);
static CRC32C_T: [[u32; 256]; 8] = slicing_tables(0x82F6_3B78);

#[inline(always)]
fn t(tab: &[u32; 256], i: u32) -> u32 {
    tab.get((i & 0xFF) as usize).copied().unwrap_or(0)
}

#[inline]
fn slicing(tabs: &[[u32; 256]; 8], mut c: u32, data: &[u8]) -> u32 {
    let [t0, t1, t2, t3, t4, t5, t6, t7] = tabs;
    let mut blocks = data.chunks_exact(8);
    for b in blocks.by_ref() {
        let v = word(b);
        let lo = c ^ v as u32;
        let hi = (v >> 32) as u32;
        c = t(t7, lo)
            ^ t(t6, lo >> 8)
            ^ t(t5, lo >> 16)
            ^ t(t4, lo >> 24)
            ^ t(t3, hi)
            ^ t(t2, hi >> 8)
            ^ t(t1, hi >> 16)
            ^ t(t0, hi >> 24);
    }
    for &b in blocks.remainder() {
        c = (c >> 8) ^ t(t0, c ^ u32::from(b));
    }
    c
}

/// CRC-32 (zip, gzip, png, rar) acumulativo.
#[derive(Clone, Copy)]
pub(crate) struct Crc32(u32);

impl Crc32 {
    pub(crate) fn new() -> Self {
        Crc32(!0)
    }
    pub(crate) fn update(&mut self, data: &[u8]) {
        self.0 = slicing(&CRC32_T, self.0, data);
    }
    pub(crate) fn finish(self) -> u32 {
        !self.0
    }
}

pub(crate) fn crc32(data: &[u8]) -> u32 {
    let mut c = Crc32::new();
    c.update(data);
    c.finish()
}

/// CRC-32C (VHDX).
pub(crate) fn crc32c(data: &[u8]) -> u32 {
    !slicing(&CRC32C_T, !0, data)
}

/// CRC-32 de `[off, off + len)` do conteúdo, sem carregar tudo. `None` se não couber.
pub(crate) fn crc32_range(rd: &Reader<'_>, off: u64, len: u64) -> Option<u32> {
    if !rd.fits(off, len) {
        return None;
    }
    let mut c = Crc32::new();
    crc32_seq(&mut rd.seq(off), len, &mut c)?;
    Some(c.finish())
}

/// Consome `len` bytes de `q` somando em `c`.
pub(crate) fn crc32_seq(q: &mut Seq<'_>, len: u64, c: &mut Crc32) -> Option<()> {
    let mut left = len;
    while left > 0 {
        let b = q.chunk();
        let n = usize::try_from(left).unwrap_or(usize::MAX).min(b.len());
        if n == 0 {
            return None;
        }
        c.update(b.get(..n)?);
        q.consume(n);
        left -= n as u64;
    }
    Some(())
}

#[allow(clippy::indexing_slicing)] // só roda na compilação: um índice errado nem compila
const fn msb_table32(poly: u32) -> [u32; 256] {
    let mut t = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = (i as u32) << 24;
        let mut k = 0;
        while k < 8 {
            c = if c & 0x8000_0000 != 0 {
                (c << 1) ^ poly
            } else {
                c << 1
            };
            k += 1;
        }
        t[i] = c;
        i += 1;
    }
    t
}

static OGG_T: [u32; 256] = msb_table32(0x04C1_1DB7);

/// CRC das páginas Ogg (não refletido, início zero).
pub(crate) fn crc_ogg(mut c: u32, data: &[u8]) -> u32 {
    for &b in data {
        c = (c << 8) ^ t(&OGG_T, (c >> 24) ^ u32::from(b));
    }
    c
}

#[allow(clippy::indexing_slicing)] // só roda na compilação: um índice errado nem compila
const fn msb_table16(poly: u16) -> [u16; 256] {
    let mut t = [0u16; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = (i as u16) << 8;
        let mut k = 0;
        while k < 8 {
            c = if c & 0x8000 != 0 {
                (c << 1) ^ poly
            } else {
                c << 1
            };
            k += 1;
        }
        t[i] = c;
        i += 1;
    }
    t
}

#[allow(clippy::indexing_slicing)] // só roda na compilação: um índice errado nem compila
const fn msb_table8(poly: u8) -> [u8; 256] {
    let mut t = [0u8; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u8;
        let mut k = 0;
        while k < 8 {
            c = if c & 0x80 != 0 {
                (c << 1) ^ poly
            } else {
                c << 1
            };
            k += 1;
        }
        t[i] = c;
        i += 1;
    }
    t
}

static FLAC16_T: [u16; 256] = msb_table16(0x8005);
static FLAC8_T: [u8; 256] = msb_table8(0x07);

/// CRC-16 dos quadros FLAC.
#[inline]
pub(crate) fn crc16_flac(c: u16, b: u8) -> u16 {
    (c << 8)
        ^ FLAC16_T
            .get(usize::from((c >> 8) as u8 ^ b))
            .copied()
            .unwrap_or(0)
}

/// CRC-8 dos cabeçalhos de quadro FLAC.
#[inline]
pub(crate) fn crc8_flac(c: u8, b: u8) -> u8 {
    FLAC8_T.get(usize::from(c ^ b)).copied().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vetores_conhecidos() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32c(b"123456789"), 0xE306_9283);
        let long: Vec<u8> = (0..1000u32).map(|i| i as u8).collect();
        let mut c = Crc32::new();
        for p in long.chunks(7) {
            c.update(p);
        }
        assert_eq!(c.finish(), crc32(&long));
        // CRC-32/MPEG-2 sem inversão e com início zero
        assert_eq!(crc_ogg(0, b"123456789"), 0x89A1_897F);
        // CRC-16/BUYPASS e CRC-8/SMBUS
        assert_eq!(
            b"123456789".iter().fold(0, |c, &b| crc16_flac(c, b)),
            0xFEE8
        );
        assert_eq!(b"123456789".iter().fold(0, |c, &b| crc8_flac(c, b)), 0xF4);
    }
}
