//! FLAC: metadados, depois quadro a quadro. Cada quadro é percorrido bit a bit (sem
//! reconstruir o som) para achar o fim exato, conferido pelo CRC-8 e pelo CRC-16.

use crate::check::{crc8_flac, crc16_flac};
use crate::stream::{Reader, Seq};
use crate::{Category, Found, Quality, found, util};

/// Leitor de bits, do mais significativo para o menos.
struct Bits<'s> {
    q: Seq<'s>,
    buf: u64,
    n: u32,
}

impl Bits<'_> {
    fn fill(&mut self) {
        while self.n <= 56 {
            let Some(b) = self.q.next() else { return };
            self.buf |= u64::from(b) << (56 - self.n);
            self.n += 8;
        }
    }

    #[inline]
    fn take(&mut self, k: u32) -> Option<u32> {
        if k == 0 {
            return Some(0);
        }
        if self.n < k {
            self.fill();
            if self.n < k {
                return None;
            }
        }
        let v = (self.buf >> (64 - k)) as u32;
        self.buf <<= k;
        self.n -= k;
        Some(v)
    }

    fn skip(&mut self, mut k: u64) -> Option<()> {
        while k > 0 {
            let n = k.min(32) as u32;
            self.take(n)?;
            k -= u64::from(n);
        }
        Some(())
    }

    /// Quantos zeros até o próximo 1, que também é consumido.
    #[inline]
    fn unary(&mut self) -> Option<u32> {
        let mut total = 0u32;
        loop {
            if self.n == 0 {
                self.fill();
                if self.n == 0 {
                    return None;
                }
            }
            let z = self.buf.leading_zeros().min(self.n);
            total += z;
            if total > 1 << 20 {
                return None;
            }
            if z < self.n {
                let k = z + 1;
                self.buf = if k == 64 { 0 } else { self.buf << k };
                self.n -= k;
                return Some(total);
            }
            self.buf = 0;
            self.n = 0;
        }
    }
}

struct StreamInfo {
    bits: u32,
    channels: u32,
    total: u64,
    max_block: u32,
}

/// FLAC a partir de `start` (pode haver um ID3v2 antes).
pub(crate) fn examine(rd: &Reader<'_>, start: u64) -> Option<Found> {
    if !rd.is(start, b"fLaC") {
        return None;
    }
    let mut pos = start + 4;
    let mut si = None;
    let mut f = found("flac", "Áudio FLAC", Category::Audio, 0, Quality::Partial);
    loop {
        let b = rd.u8(pos)?;
        let len = u64::from(rd.be24(pos + 1)?);
        let body = pos + 4;
        match b & 0x7F {
            0 => {
                if si.is_some() || len != 34 {
                    return None;
                }
                let (min, max) = (rd.be16(body)?, rd.be16(body + 2)?);
                let v = rd.be64(body + 10)?;
                let rate = v >> 44;
                if min < 16 || max < min || rate == 0 {
                    return None;
                }
                si = Some(StreamInfo {
                    channels: (v >> 41 & 7) as u32 + 1,
                    bits: (v >> 36 & 31) as u32 + 1,
                    total: v & 0xF_FFFF_FFFF,
                    max_block: max.into(),
                });
            }
            4 => f.title = vorbis_title(&rd.vec_upto(body, len.min(64 * 1024))),
            127 => return None,
            _ => {}
        }
        si.as_ref()?;
        pos = body + len;
        if pos > rd.len() {
            return None;
        }
        if b & 0x80 != 0 {
            break;
        }
    }
    let si = si?;
    let audio = pos;
    let mut samples = 0u64;
    let mut frames = 0u32;
    let mut broken = false;
    while si.total == 0 || samples < si.total {
        match frame(rd, pos, &si) {
            Some((end, n)) => {
                pos = end;
                samples += u64::from(n);
                frames = frames.saturating_add(1);
            }
            None => {
                broken = true;
                break;
            }
        }
    }
    if samples == 0 || broken && pos - audio < 2048 && frames < 8 {
        return None;
    }
    f.quality = if si.total == 0 {
        // gravação em fluxo: ninguém anotou quantas amostras eram
        Quality::Declared
    } else if broken {
        Quality::Partial
    } else {
        Quality::Complete
    };
    if f.quality == Quality::Complete && rd.is(pos, b"TAG") && rd.fits(pos, 128) {
        pos += 128;
    }
    f.size = pos;
    Some(f)
}

/// Percorre um quadro. Devolve o fim e quantas amostras por canal ele traz.
fn frame(rd: &Reader<'_>, pos: u64, si: &StreamInfo) -> Option<(u64, u32)> {
    let h = rd.vec_upto(pos, 16);
    let b = |i: usize| h.get(i).copied();
    if b(0)? != 0xFF || b(1)? & 0xFE != 0xF8 {
        return None;
    }
    let (b2, b3) = (b(2)?, b(3)?);
    if b3 & 1 != 0 {
        return None;
    }
    // número do quadro ou da amostra, em UTF-8 estendido
    let mut i = match b(4)?.leading_ones() {
        0 => 5usize,
        n @ 2..=7 => 4 + n as usize,
        _ => return None,
    };
    let block = match b2 >> 4 {
        0 => return None,
        1 => 192,
        n @ 2..=5 => 576 << (n - 2),
        6 => {
            i += 1;
            u32::from(b(i - 1)?) + 1
        }
        7 => {
            i += 2;
            u32::from(u16::from_be_bytes([b(i - 2)?, b(i - 1)?])) + 1
        }
        n => 256u32 << (n - 8),
    };
    match b2 & 15 {
        12 => i += 1,
        13 | 14 => i += 2,
        15 => return None,
        _ => {}
    }
    let crc = h.get(..i)?.iter().fold(0, |c, &x| crc8_flac(c, x));
    if crc != b(i)? || block > si.max_block {
        return None;
    }
    // canal com um bit a mais (o da diferença entre esquerda e direita)
    let (channels, side) = match b3 >> 4 {
        n @ 0..=7 => (u32::from(n) + 1, None),
        9 => (2, Some(0)),
        8 | 10 => (2, Some(1)),
        _ => return None,
    };
    if channels != si.channels {
        return None;
    }
    let bits = match b3 >> 1 & 7 {
        0 => si.bits,
        1 => 8,
        2 => 12,
        4 => 16,
        5 => 20,
        6 => 24,
        7 => 32,
        _ => return None,
    };
    let mut r = Bits {
        q: rd.seq(pos + i as u64 + 1),
        buf: 0,
        n: 0,
    };
    for ch in 0..channels {
        subframe(&mut r, block, bits + u32::from(side == Some(ch)))?;
    }
    r.take(r.n % 8)?;
    r.take(16)?;
    let end = r.q.position() - u64::from(r.n / 8);
    let mut q = rd.seq(pos);
    let mut crc = 0u16;
    let mut left = end - pos;
    while left > 0 {
        let c = q.chunk();
        let n = usize::try_from(left).unwrap_or(usize::MAX).min(c.len());
        if n == 0 {
            return None;
        }
        crc = c.get(..n)?.iter().fold(crc, |a, &x| crc16_flac(a, x));
        q.consume(n);
        left -= n as u64;
    }
    (crc == 0).then_some((end, block))
}

fn subframe(r: &mut Bits<'_>, block: u32, mut bps: u32) -> Option<()> {
    if r.take(1)? != 0 {
        return None;
    }
    let ty = r.take(6)?;
    if r.take(1)? != 0 {
        bps = bps.checked_sub(r.unary()? + 1)?;
    }
    if bps == 0 || bps > 33 {
        return None;
    }
    let order = match ty {
        0 => return r.skip(bps.into()),
        1 => return r.skip(u64::from(bps) * u64::from(block)),
        8..=12 => ty - 8,
        32..=63 => ty - 31,
        _ => return None,
    };
    if order > block {
        return None;
    }
    r.skip(u64::from(order) * u64::from(bps))?;
    if ty >= 32 {
        let prec = r.take(4)? + 1;
        if prec == 16 {
            return None;
        }
        r.skip(5 + u64::from(order) * u64::from(prec))?;
    }
    // resíduo em partições Rice
    let method = r.take(2)?;
    if method > 1 {
        return None;
    }
    let pbits = 4 + method;
    let escape = (1 << pbits) - 1;
    let porder = r.take(4)?;
    if block % (1 << porder) != 0 {
        return None;
    }
    let per = block >> porder;
    for p in 0..1u32 << porder {
        let n = if p == 0 { per.checked_sub(order)? } else { per };
        let k = r.take(pbits)?;
        if k == escape {
            let raw = r.take(5)?;
            r.skip(u64::from(raw) * u64::from(n))?;
        } else {
            for _ in 0..n {
                r.unary()?;
                r.take(k)?;
            }
        }
    }
    Some(())
}

/// `TITLE=` de um bloco de comentários Vorbis (FLAC, Ogg, Opus).
pub(crate) fn vorbis_title(v: &[u8]) -> Option<String> {
    use lazaro_core::LeBytes;
    let vendor = v.u32_at(0).ok()? as usize;
    let mut pos = vendor.checked_add(4)?;
    let n = v.u32_at(pos).ok()?;
    pos = pos.checked_add(4)?;
    for _ in 0..n.min(500) {
        let len = v.u32_at(pos).ok()? as usize;
        let s = v.bytes_at(pos + 4, len).ok()?;
        if s.get(..6)
            .is_some_and(|k| k.eq_ignore_ascii_case(b"TITLE="))
        {
            return util::title(&util::utf8_or_latin1(s.get(6..)?));
        }
        pos = pos.checked_add(4)?.checked_add(len)?;
    }
    None
}
