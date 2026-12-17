//! Arquivos compactados: RAR 4 e 5, 7z, CAB, TAR e GZIP.

use lazaro_core::LeBytes;

use crate::check::{Crc32, crc32, crc32_range};
use crate::inflate::inflate;
use crate::stream::{Reader, word};
use crate::{Category, Found, Quality, found, util};

pub(crate) const RAR4: [u8; 7] = *b"Rar!\x1A\x07\0";
pub(crate) const RAR5: [u8; 8] = *b"Rar!\x1A\x07\x01\0";
pub(crate) const SEVENZ: [u8; 6] = [b'7', b'z', 0xBC, 0xAF, 0x27, 0x1C];

/// Compactado com um buraco de zeros no meio não está inteiro.
fn hollow(rd: &Reader<'_>, start: u64, end: u64) -> bool {
    end.saturating_sub(start) > 64 * 1024 && rd.zero_percent(start, end) >= 25
}

/// RAR 2 a 4: blocos com CRC de 16 bits no cabeçalho.
pub(crate) fn rar4(rd: &Reader<'_>) -> Option<Found> {
    let mut pos = 7u64;
    let mut files = 0u64;
    let mut main = false;
    let mut ended = false;
    let mut cut = false;
    while let Some(h) = rd.get::<7>(pos) {
        let [c0, c1, ty, f0, f1, s0, s1] = h;
        let flags = u16::from_le_bytes([f0, f1]);
        let size = u64::from(u16::from_le_bytes([s0, s1]));
        if !(0x72..=0x7B).contains(&ty) || size < 7 {
            break;
        }
        let Some(head) = rd.vec(pos, size) else {
            cut = true;
            break;
        };
        let crc = crc32(head.get(2..)?) as u16;
        if crc != u16::from_le_bytes([c0, c1]) {
            break;
        }
        let mut data = 0u64;
        if flags & 0x8000 != 0 || ty == 0x74 || ty == 0x7A {
            data = u64::from(head.u32_at(7).ok()?);
            // arquivos acima de 4 GB trazem a metade alta
            if matches!(ty, 0x74 | 0x7A) && flags & 0x100 != 0 {
                data |= u64::from(head.u32_at(32).ok()?) << 32;
            }
        }
        match ty {
            0x73 => {
                main = true;
                if flags & 0x80 != 0 {
                    // cabeçalhos cifrados: não há como achar o fim
                    return None;
                }
            }
            0x74 => files += 1,
            _ => {}
        }
        let end = pos.checked_add(size)?.checked_add(data)?;
        if end > rd.len() {
            cut = true;
            pos = rd.len();
            break;
        }
        if hollow(rd, pos + size, end) {
            cut = true;
        }
        pos = end;
        if ty == 0x7B {
            ended = true;
            break;
        }
    }
    if !main || files == 0 || pos < 64 {
        return None;
    }
    let quality = match (ended, cut) {
        (_, true) => Quality::Partial,
        (true, _) => Quality::Complete,
        // versões antigas não gravavam o bloco final
        _ => Quality::Declared,
    };
    Some(found("rar", "Arquivo RAR", Category::Archive, pos, quality))
}

/// Inteiro de tamanho variável do RAR 5 (7 bits por byte).
fn vint(b: &[u8], pos: &mut usize) -> Option<u64> {
    let mut v = 0u64;
    for i in 0..10u32 {
        let x = b.u8_at(*pos).ok()?;
        *pos += 1;
        v |= u64::from(x & 0x7F).checked_shl(7 * i)?;
        if x & 0x80 == 0 {
            return Some(v);
        }
    }
    None
}

/// RAR 5: blocos com CRC-32 e inteiros de tamanho variável.
pub(crate) fn rar5(rd: &Reader<'_>) -> Option<Found> {
    let mut pos = 8u64;
    let mut files = 0u64;
    let mut ended = false;
    let mut cut = false;
    while let Some(want) = rd.le32(pos) {
        let h = rd.vec_upto(pos + 4, 10);
        let mut p = 0usize;
        let Some(size) = vint(&h, &mut p) else { break };
        if size == 0 || size > 2 << 20 {
            break;
        }
        let total = p as u64 + size;
        let Some(head) = rd.vec(pos + 4, total) else {
            cut = true;
            break;
        };
        if crc32(&head) != want {
            break;
        }
        let ty = vint(&head, &mut p)?;
        let flags = vint(&head, &mut p)?;
        if flags & 1 != 0 {
            vint(&head, &mut p)?;
        }
        let data = if flags & 2 != 0 {
            vint(&head, &mut p)?
        } else {
            0
        };
        match ty {
            2 => files += 1,
            4 => return None, // cabeçalhos cifrados: não há como achar o fim
            _ => {}
        }
        let body = pos + 4 + total;
        let end = body.checked_add(data)?;
        if end > rd.len() {
            cut = true;
            pos = rd.len();
            break;
        }
        if hollow(rd, body, end) {
            cut = true;
        }
        pos = end;
        if ty == 5 {
            ended = true;
            break;
        }
    }
    if files == 0 {
        return None;
    }
    let quality = if ended && !cut {
        Quality::Complete
    } else {
        Quality::Partial
    };
    Some(found("rar", "Arquivo RAR", Category::Archive, pos, quality))
}

/// 7z: o cabeçalho inicial diz onde está o índice, no fim do arquivo, e os dois têm CRC.
pub(crate) fn sevenz(rd: &Reader<'_>) -> Option<Found> {
    let start = rd.vec(12, 20)?;
    if rd.u8(6)? != 0 || crc32(&start) != rd.le32(8)? {
        return None;
    }
    let off = start.u64_at(0).ok()?;
    let size = start.u64_at(8).ok()?;
    let want = start.u32_at(16).ok()?;
    if size == 0 {
        return None; // vazio
    }
    let at = 32u64.checked_add(off)?;
    let end = at.checked_add(size)?;
    let mut f = found(
        "7z",
        "Arquivo 7-Zip",
        Category::Archive,
        end.min(rd.len()),
        Quality::Partial,
    );
    if rd.zero_percent(32, end) == 100 {
        return None;
    }
    if size < 256 << 20 && crc32_range(rd, at, size) == Some(want) && !hollow(rd, 32, at) {
        f.quality = Quality::Complete;
    }
    Some(f)
}

/// CAB: blocos de dados com soma própria; a assinatura digital fica depois do fim declarado.
pub(crate) fn cab(rd: &Reader<'_>) -> Option<Found> {
    let total = u64::from(rd.le32(8)?);
    let files_at = u64::from(rd.le32(16)?);
    let [minor, major] = rd.get::<2>(24)?;
    let (folders, files, flags) = (rd.le16(26)?, rd.le16(28)?, rd.le16(30)?);
    if rd.le32(4)? != 0 || major != 1 || minor > 3 || folders == 0 || files == 0 || flags > 7 {
        return None;
    }
    let mut pos = 36u64;
    let mut end = total;
    let (mut folder_extra, mut data_extra) = (0u64, 0u64);
    if flags & 4 != 0 {
        let n = u64::from(rd.le16(36)?);
        folder_extra = rd.u8(38)?.into();
        data_extra = rd.u8(39)?.into();
        // assinatura Authenticode: posição e tamanho na área reservada
        if n == 20 && rd.le32(40)? == 0x0010_0000 {
            let (at, len) = (u64::from(rd.le32(44)?), u64::from(rd.le32(48)?));
            if at >= total && at - total < 4096 && len < 16 << 20 {
                end = at + len;
            }
        }
        pos = 40 + n;
    }
    // nomes do volume anterior e do seguinte
    for bit in [1u16, 2] {
        if flags & bit != 0 {
            for _ in 0..2 {
                let v = rd.vec_upto(pos, 256);
                pos += v.iter().position(|&b| b == 0)? as u64 + 1;
            }
        }
    }
    if files_at < pos || files_at >= total || total < 60 {
        return None;
    }
    let mut ok = true;
    let mut blocks = 0u64;
    let mut used = 0u64;
    let mut last = files_at;
    'all: for i in 0..u64::from(folders) {
        let e = pos + i * (8 + folder_extra);
        let mut at = u64::from(rd.le32(e)?);
        let n = rd.le16(e + 4)?;
        if at >= total {
            return None;
        }
        for _ in 0..n {
            let (Some(want), Some(len), Some(raw)) = (
                rd.le32(at),
                rd.le16(at + 4).map(u64::from),
                rd.le16(at + 6).map(u64::from),
            ) else {
                ok = false;
                break 'all;
            };
            let next = at + 8 + data_extra + len;
            used += next - at;
            // pastas diferentes não dividem blocos: passou do total, é repetição
            if used > total
                || len == 0
                || len > 0x9800
                || raw > 0x8000
                || next > total
                || next > rd.len()
            {
                ok = false;
                break 'all;
            }
            if want != 0 {
                let body = rd.vec(at + 8 + data_extra, len)?;
                // a soma cobre os dados, a área reservada e os dois tamanhos
                let mut sum = cab_sum(&body, 0);
                let head = rd.vec(at + 4, 4 + data_extra)?;
                sum = cab_sum(&head, sum);
                if sum != want {
                    ok = false;
                    break 'all;
                }
            }
            at = next;
            last = last.max(at);
            blocks += 1;
        }
    }
    if blocks == 0 && !ok {
        return None;
    }
    let fits = end <= rd.len();
    let size = if fits { end } else { last.min(rd.len()) };
    let quality = if ok && fits && blocks > 0 {
        Quality::Complete
    } else {
        Quality::Partial
    };
    Some(found(
        "cab",
        "Arquivo CAB",
        Category::Archive,
        size,
        quality,
    ))
}

/// Soma do formato CAB: XOR de palavras de 32 bits; o resto entra de trás para a frente.
fn cab_sum(b: &[u8], seed: u32) -> u32 {
    let mut x = 0u64;
    let mut it = b.chunks_exact(8);
    for q in it.by_ref() {
        x ^= word(q);
    }
    let mut s = seed ^ x as u32 ^ (x >> 32) as u32;
    let mut it = it.remainder().chunks_exact(4);
    for q in it.by_ref() {
        s ^= <[u8; 4]>::try_from(q).map_or(0, u32::from_le_bytes);
    }
    s ^ it
        .remainder()
        .iter()
        .fold(0u32, |a, &b| a << 8 | u32::from(b))
}

/// Número octal do TAR, ou binário quando o primeiro bit está ligado.
fn octal(b: &[u8]) -> Option<u64> {
    if let Some((&f, rest)) = b.split_first() {
        if f & 0x80 != 0 {
            let mut v = u64::from(f & 0x7F);
            for &x in rest {
                v = v.checked_mul(256)?.checked_add(x.into())?;
            }
            return Some(v);
        }
    }
    let mut v = 0u64;
    let mut any = false;
    for &c in b {
        match c {
            b'0'..=b'7' => {
                v = v.checked_mul(8)?.checked_add(u64::from(c - b'0'))?;
                any = true;
            }
            b' ' | 0 if any => break,
            b' ' => {}
            0 => break,
            _ => return None,
        }
    }
    Some(v)
}

/// Cabeçalho TAR íntegro? Devolve o tamanho do conteúdo.
fn tar_header(h: &[u8]) -> Option<u64> {
    if h.get(257..262)? != b"ustar" {
        return None;
    }
    let want = octal(h.get(148..156)?)?;
    let sum: u64 = h
        .iter()
        .enumerate()
        .map(|(i, &b)| {
            if (148..156).contains(&i) {
                32
            } else {
                u64::from(b)
            }
        })
        .sum();
    (sum == want).then_some(())?;
    // atalhos, pastas e dispositivos não têm conteúdo, mesmo que o campo diga outra coisa
    match h.get(156)? {
        b'1' | b'2' | b'3' | b'4' | b'5' | b'6' => Some(0),
        _ => octal(h.get(124..136)?),
    }
}

pub(crate) fn is_tar_head(h: &[u8]) -> bool {
    h.get(257..262) == Some(b"ustar") && h.get(..512).is_some_and(|h| tar_header(h).is_some())
}

pub(crate) fn tar(rd: &Reader<'_>) -> Option<Found> {
    let mut pos = 0u64;
    let mut entries = 0u64;
    let mut when = None;
    let mut quality = Quality::Partial;
    while let Some(h) = rd.get::<512>(pos) {
        if h.iter().all(|&b| b == 0) {
            // dois blocos zerados encerram; o normal é completar 10 KiB
            if rd
                .get::<512>(pos + 512)
                .is_some_and(|h| h.iter().all(|&b| b == 0))
            {
                quality = Quality::Complete;
                pos += 1024;
                let full = pos.div_ceil(10_240) * 10_240;
                if full > pos {
                    if let Some(v) = rd.vec(pos, full - pos) {
                        if v.iter().all(|&b| b == 0) {
                            pos = full;
                        }
                    }
                }
            }
            break;
        }
        let Some(size) = tar_header(&h) else { break };
        let t = octal(h.get(136..148)?).and_then(|s| util::since(1970, s));
        if t.map(|t| t.time) > when.map(|w: util::Stamp| w.time) {
            when = t;
        }
        let end = size
            .div_ceil(512)
            .checked_mul(512)
            .and_then(|n| pos.checked_add(512)?.checked_add(n));
        match end {
            Some(e) if e <= rd.len() => pos = e,
            _ => {
                if entries > 0 || rd.len() - pos > 64 * 1024 {
                    pos = rd.len();
                }
                break;
            }
        }
        entries += 1;
    }
    if entries == 0 || pos < 1024 {
        return None;
    }
    let mut f = found("tar", "Arquivo TAR", Category::Archive, pos, quality);
    f.set_date(when);
    Some(f)
}

pub(crate) fn is_gz_head(h: &[u8]) -> bool {
    matches!(h, [0x1F, 0x8B, 8, fl, _, _, _, _, xfl, os, ..]
        if fl & 0xE0 == 0 && matches!(xfl, 0 | 2 | 4) && (*os <= 13 || *os == 255))
}

/// GZIP: um ou mais membros; cada um é descomprimido e conferido (CRC-32 e tamanho).
pub(crate) fn gzip(rd: &Reader<'_>) -> Option<Found> {
    const MAX_OUT: u64 = 1 << 38;
    let mut f = found("gz", "Arquivo GZIP", Category::Archive, 0, Quality::Partial);
    let mut pos = 0u64;
    let mut members = 0u64;
    let mut head = Vec::new();
    loop {
        let h = rd.get::<10>(pos)?;
        if !is_gz_head(&h) {
            break;
        }
        let [_, _, _, flags, t0, t1, t2, t3, ..] = h;
        let mut p = pos + 10;
        if flags & 4 != 0 {
            p += 2 + u64::from(rd.le16(p)?);
        }
        for bit in [8u8, 16] {
            if flags & bit == 0 {
                continue;
            }
            let v = rd.vec_upto(p, 4096);
            let n = v.iter().position(|&b| b == 0)?;
            if bit == 8 && members == 0 {
                f.title = util::title(&util::utf8_or_latin1(v.get(..n)?));
            }
            p += n as u64 + 1;
        }
        if flags & 2 != 0 {
            p += 2;
        }
        let mut crc = Crc32::new();
        let z = inflate(&mut rd.seq(p), MAX_OUT, &mut |b| {
            crc.update(b);
            if members == 0 && head.len() < 512 {
                let n = (512 - head.len()).min(b.len());
                head.extend_from_slice(b.get(..n).unwrap_or(&[]));
            }
        });
        let good = z.ok
            && rd.le32(z.end) == Some(crc.finish())
            && rd.le32(z.end + 4) == Some(z.out as u32);
        if !good {
            if members == 0 {
                // quebrou no caminho: vale se um bom pedaço ainda descomprime
                f.size = z.end.min(rd.len());
                if z.ok || z.end < 4096 || z.out < 4096 {
                    return None;
                }
            }
            break;
        }
        if members == 0 {
            f.set_date(util::since(
                1970,
                u32::from_le_bytes([t0, t1, t2, t3]).into(),
            ));
        }
        members += 1;
        pos = z.end + 8;
        f.size = pos;
        f.quality = Quality::Complete;
        // membros seguintes só encostados; em fronteira de setor é outro arquivo
        if pos % 512 == 0 || !rd.is(pos, &[0x1F, 0x8B, 8]) {
            break;
        }
    }
    if f.size < 18 || members > 0 && head.is_empty() {
        return None;
    }
    if is_tar_head(&head) {
        (f.ext, f.format) = ("tgz", "Arquivo TAR compactado (GZIP)");
    }
    Some(f)
}
