//! MP3 (e MP2): etiqueta ID3v2, quadros com tamanho calculável e etiquetas no fim.

use crate::stream::Reader;
use crate::{Category, Found, Quality, flac, found, util};

#[derive(Clone, Copy, PartialEq, Eq)]
struct Frame {
    /// Bits que não mudam dentro de um arquivo: versão, camada e taxa de amostragem.
    key: u16,
    layer3: bool,
    len: u32,
    /// Tamanho da informação lateral (onde começa o `Xing`).
    side: u32,
}

const V1L3: [u16; 16] = [
    0, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 0,
];
const V1L2: [u16; 16] = [
    0, 32, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384, 0,
];
const V2: [u16; 16] = [
    0, 8, 16, 24, 32, 40, 48, 56, 64, 80, 96, 112, 128, 144, 160, 0,
];

fn frame(h: [u8; 4]) -> Option<Frame> {
    let [a, b, c, d] = h;
    if a != 0xFF || b & 0xE0 != 0xE0 {
        return None;
    }
    let version = b >> 3 & 3; // 3: MPEG-1, 2: MPEG-2, 0: MPEG-2.5
    let layer = b >> 1 & 3; // 1: camada III, 2: camada II
    if version == 1 || !matches!(layer, 1 | 2) || d & 3 == 2 {
        return None;
    }
    let base = match c >> 2 & 3 {
        0 => 44_100u32,
        1 => 48_000,
        2 => 32_000,
        _ => return None,
    };
    let rate = match version {
        3 => base,
        2 => base / 2,
        _ => base / 4,
    };
    let v1 = version == 3;
    let layer3 = layer == 1;
    let table = match (v1, layer3) {
        (true, true) => &V1L3,
        (true, false) => &V1L2,
        _ => &V2,
    };
    let kbps = u32::from(*table.get(usize::from(c >> 4))?);
    if kbps == 0 {
        return None;
    }
    let factor = if layer3 && !v1 { 72_000 } else { 144_000 };
    let len = factor * kbps / rate + u32::from(c >> 1 & 1);
    let mono = d >> 6 == 3;
    let side = match (v1, mono) {
        (true, false) => 32,
        (true, true) | (false, false) => 17,
        (false, true) => 9,
    };
    Some(Frame {
        key: u16::from(b & 0x1E) << 8 | u16::from(c & 0x0C),
        layer3,
        len,
        side,
    })
}

/// Sem ID3, o cabeçalho sozinho é fraco demais: exige os quadros seguintes que couberem.
pub(crate) fn is_head(h: &[u8]) -> bool {
    let at = |p: usize| {
        h.get(p..p + 4)
            .and_then(|b| <[u8; 4]>::try_from(b).ok())
            .and_then(frame)
    };
    let Some(first) = at(0) else { return false };
    let mut pos = first.len as usize;
    for k in 0..4 {
        if pos + 4 > h.len() {
            return k > 0 || h.len() < 1500;
        }
        match at(pos) {
            Some(f) if f.key == first.key => pos += f.len as usize,
            _ => return false,
        }
    }
    true
}

/// Tamanho da etiqueta ID3v2 em `off`, com cabeçalho e rodapé.
fn id3v2(rd: &Reader<'_>, off: u64) -> Option<u64> {
    let [b'I', b'D', b'3', v, r, fl, a, b, c, d] = rd.get::<10>(off)? else {
        return None;
    };
    if !(2..=4).contains(&v) || r == 0xFF || fl & 0x0F != 0 || (a | b | c | d) & 0x80 != 0 {
        return None;
    }
    let n = u64::from(a) << 21 | u64::from(b) << 14 | u64::from(c) << 7 | u64::from(d);
    Some(10 + n + if fl & 0x10 != 0 { 10 } else { 0 })
}

/// Título do quadro `TIT2` (ou `TT2` na versão 2.2).
fn id3_title(rd: &Reader<'_>, off: u64, size: u64) -> Option<String> {
    let v = rd.u8(off + 3)?;
    let end = off + size;
    let mut pos = off + 10;
    for _ in 0..200 {
        let (id, len, head) = if v == 2 {
            let [a, b, c, x, y, z] = rd.get::<6>(pos)?;
            ([a, b, c, 0], u32::from_be_bytes([0, x, y, z]), 6)
        } else {
            let id = rd.get::<4>(pos)?;
            let [a, b, c, d] = rd.get::<4>(pos + 4)?;
            let len = if v == 4 {
                u32::from(a & 127) << 21
                    | u32::from(b & 127) << 14
                    | u32::from(c & 127) << 7
                    | u32::from(d & 127)
            } else {
                u32::from_be_bytes([a, b, c, d])
            };
            (id, len, 10)
        };
        let len = u64::from(len);
        if id.first() == Some(&0) || len == 0 || pos + head + len > end {
            return None;
        }
        if &id == b"TIT2" || &id == b"TT2\0" {
            let b = rd.vec(pos + head, len.min(1024))?;
            let (&enc, text) = b.split_first()?;
            let s = match (enc, text) {
                (1, [0xFE, 0xFF, t @ ..]) => util::utf16(t, true),
                (1, [0xFF, 0xFE, t @ ..]) => util::utf16(t, false),
                (1, t) => util::utf16(t, false),
                (2, t) => util::utf16(t, true),
                (3, t) => util::utf8_or_latin1(t),
                (_, t) => util::latin1(t),
            };
            return util::title(&s);
        }
        pos += head + len;
    }
    None
}

/// O que o primeiro quadro (Xing/Info/VBRI) diz sobre o arquivo.
#[derive(Default)]
struct Index {
    frames: Option<u64>,
    bytes: Option<u64>,
}

fn index(rd: &Reader<'_>, start: u64, side: u32) -> Index {
    let x = start + 4 + u64::from(side);
    let mut i = Index::default();
    if rd.is(x, b"Xing") || rd.is(x, b"Info") {
        let fl = rd.be32(x + 4).unwrap_or(0);
        let mut p = x + 8;
        if fl & 1 != 0 {
            i.frames = rd.be32(p).map(u64::from);
            p += 4;
        }
        if fl & 2 != 0 {
            i.bytes = rd.be32(p).map(u64::from);
        }
    } else if rd.is(start + 36, b"VBRI") {
        i.bytes = rd.be32(start + 46).map(u64::from);
        i.frames = rd.be32(start + 50).map(u64::from);
    }
    i
}

/// Etiquetas depois do áudio: APEv2, Lyrics3 e ID3v1, nessa ordem. Devolve o novo fim.
fn trailing_tags(rd: &Reader<'_>, mut pos: u64, title: &mut Option<String>) -> u64 {
    if rd.is(pos, b"APETAGEX") {
        if let (Some(n), Some(fl)) = (rd.le32(pos + 12), rd.le32(pos + 20)) {
            // o cabeçalho (32 bytes) não entra na conta
            let n = u64::from(n) + if fl & 0x8000_0000 != 0 { 32 } else { 0 };
            if n < 16 << 20 && rd.fits(pos, n) {
                pos += n;
            }
        }
    }
    if rd.is(pos, b"LYRICSBEGIN") {
        let v = rd.vec_upto(pos, 64 * 1024);
        if let Some(i) = util::find(&v, b"LYRICS200").or_else(|| util::find(&v, b"LYRICSEND")) {
            pos += i as u64 + 9;
        }
    }
    if rd.is(pos, b"TAG") {
        if title.is_none() {
            *title = rd
                .vec(pos + 3, 30)
                .and_then(|v| util::title(&util::latin1(&v)));
        }
        pos = (pos + 128).min(rd.len());
    }
    pos
}

pub(crate) fn examine(rd: &Reader<'_>) -> Option<Found> {
    let tag = id3v2(rd, 0);
    let mut start = tag.unwrap_or(0);
    let mut title = tag.and_then(|n| id3_title(rd, 0, n));
    if tag.is_some() {
        // algumas ferramentas gravam duas etiquetas seguidas
        if let Some(n) = id3v2(rd, start) {
            title = title.or_else(|| id3_title(rd, start, n));
            start += n;
        }
        if rd.is(start, b"fLaC") {
            let mut f = flac::examine(rd, start)?;
            f.title = f.title.or(title);
            return Some(f);
        }
        // enchimento com zeros entre a etiqueta e o primeiro quadro
        let mut q = rd.seq(start);
        let limit = start + 64 * 1024;
        while q.peek() == Some(0) && q.position() < limit {
            q.consume(1);
        }
        start = q.position();
    }
    let first = frame(rd.get::<4>(start)?)?;
    let want = index(rd, start, first.side);
    let sample = rd.get::<4>(start + 4);
    let mut pos = start;
    let mut frames = 0u64;
    let mut varied = false;
    let mut cut = false;
    while let Some(f) = rd.get::<4>(pos).and_then(frame) {
        if f.key != first.key {
            break;
        }
        let next = pos + u64::from(f.len);
        if next > rd.len() {
            cut = true;
            break;
        }
        varied |= rd.get::<4>(pos + 4) != sample;
        pos = next;
        frames += 1;
    }
    let needed = if tag.is_some() { 4 } else { 32 };
    if frames < needed || !varied && frames < 200 {
        return None;
    }
    let audio_end = pos;
    pos = trailing_tags(rd, pos, &mut title);
    let total = audio_end - start;
    // o primeiro quadro (o do índice) às vezes não entra na conta
    let complete = want.bytes.is_some_and(|b| b.abs_diff(total) <= 2880)
        || want.frames.is_some_and(|n| n.abs_diff(frames) <= 1)
        || pos > audio_end;
    let short = want.frames.is_some_and(|n| frames + 1 < n);
    let quality = if cut || short {
        Quality::Partial
    } else if complete {
        Quality::Complete
    } else {
        Quality::Declared
    };
    let (ext, format) = if first.layer3 {
        ("mp3", "Áudio MP3")
    } else {
        ("mp2", "Áudio MPEG camada II")
    };
    let mut f = found(ext, format, Category::Audio, pos, quality);
    f.title = title;
    Some(f)
}
