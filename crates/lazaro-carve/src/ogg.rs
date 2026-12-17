//! Ogg (Vorbis, Opus, Theora, Speex, FLAC) e MIDI.

use crate::check::crc_ogg;
use crate::flac::vorbis_title;
use crate::stream::Reader;
use crate::{Category, Found, Quality, found, util};

type Kind = (&'static str, &'static str, Category);

fn le32(b: Option<&[u8]>) -> u32 {
    b.and_then(|b| <[u8; 4]>::try_from(b).ok())
        .map_or(0, u32::from_le_bytes)
}

/// Páginas com CRC próprio; cada fluxo termina numa página marcada como última.
pub(crate) fn examine(rd: &Reader<'_>) -> Option<Found> {
    let mut pos = 0u64;
    let mut pages = 0u64;
    let mut open: Vec<u32> = Vec::new();
    let mut kind: Option<Kind> = None;
    let mut title = None;
    let mut dims = None;
    let mut cut = false;
    let mut page = Vec::new();
    while let Some(h) = rd.get::<27>(pos) {
        let [b'O', b'g', b'g', b'S', 0, flags, .., nsegs] = h else {
            break;
        };
        let nsegs = usize::from(nsegs);
        let Some(lace) = rd.vec(pos + 27, nsegs as u64) else {
            cut = true;
            break;
        };
        let body: usize = lace.iter().map(|&x| usize::from(x)).sum();
        let size = 27 + nsegs + body;
        page.clear();
        page.resize(size, 0);
        if rd.read_direct(pos, &mut page) != size {
            cut = true;
            break;
        }
        let want = le32(page.get(22..26));
        if let Some(c) = page.get_mut(22..26) {
            c.fill(0);
        }
        if crc_ogg(0, &page) != want {
            cut = true;
            break;
        }
        let serial = le32(h.get(14..18));
        let data = page.get(27 + nsegs..).unwrap_or(&[]);
        if flags & 2 != 0 {
            if open.is_empty() && pages > 0 && pos % 512 == 0 {
                break; // outro arquivo encostado neste
            }
            if open.len() < 64 {
                open.push(serial);
            }
            let k = codec(data);
            // vídeo manda na extensão
            if k.is_some_and(|k| k.2 == Category::Video) {
                dims = theora_dims(data);
                kind = k;
            } else if kind.is_none() {
                kind = k;
            }
        } else if pages == 0 {
            return None;
        }
        if pages < 4 && title.is_none() {
            title = match data {
                [3, b'v', b'o', b'r', b'b', b'i', b's', t @ ..] => vorbis_title(t),
                [b'O', b'p', b'u', b's', b'T', b'a', b'g', b's', t @ ..] => vorbis_title(t),
                _ => None,
            };
        }
        if flags & 4 != 0 {
            open.retain(|s| *s != serial);
        }
        pos += size as u64;
        pages += 1;
    }
    if pages < 3 {
        return None;
    }
    let (ext, format, category) = kind.unwrap_or(("ogg", "Áudio Ogg", Category::Audio));
    let quality = if open.is_empty() && !cut {
        Quality::Complete
    } else {
        Quality::Partial
    };
    let mut f = found(ext, format, category, pos, quality);
    f.title = title;
    f.dimensions = dims;
    Some(f)
}

fn codec(d: &[u8]) -> Option<Kind> {
    Some(match d {
        [1, b'v', b'o', b'r', b'b', b'i', b's', ..] => ("ogg", "Áudio Ogg Vorbis", Category::Audio),
        [b'O', b'p', b'u', b's', b'H', b'e', b'a', b'd', ..] => {
            ("opus", "Áudio Opus", Category::Audio)
        }
        [0x80, b't', b'h', b'e', b'o', b'r', b'a', ..] => {
            ("ogv", "Vídeo Ogg Theora", Category::Video)
        }
        [0x7F, b'F', b'L', b'A', b'C', ..] => ("oga", "Áudio Ogg FLAC", Category::Audio),
        [b'S', b'p', b'e', b'e', b'x', ..] => ("spx", "Áudio Speex", Category::Audio),
        _ => return None,
    })
}

fn theora_dims(d: &[u8]) -> Option<(u32, u32)> {
    let b = d.get(14..20)?;
    let n = |r: &[u8]| r.iter().fold(0u32, |a, &x| a << 8 | u32::from(x));
    let (w, h) = (n(b.get(..3)?), n(b.get(3..)?));
    (w > 0 && h > 0).then_some((w, h))
}

/// MIDI: cabeçalho com a quantidade de trilhas; cada trilha tem tamanho e evento de fim.
pub(crate) fn midi(rd: &Reader<'_>) -> Option<Found> {
    let (format, tracks, division) = (rd.be16(8)?, rd.be16(10)?, rd.be16(12)?);
    if format > 2 || tracks == 0 || division == 0 || format == 0 && tracks != 1 {
        return None;
    }
    let mut pos = 14u64;
    let mut n = 0u16;
    while n < tracks && rd.is(pos, b"MTrk") {
        let Some(len) = rd.be32(pos + 4).map(u64::from) else {
            break;
        };
        let end = pos + 8 + len;
        // toda trilha termina com o metaevento de fim
        if len < 4 || !rd.is(end - 3, &[0xFF, 0x2F, 0]) {
            break;
        }
        pos = end;
        n += 1;
    }
    if n == 0 {
        return None;
    }
    let quality = if n == tracks {
        Quality::Complete
    } else {
        Quality::Partial
    };
    let mut f = found("mid", "Música MIDI", Category::Audio, pos, quality);
    // nome da primeira trilha, quando é o primeiro evento
    if rd.is(22, &[0, 0xFF, 3]) {
        let len = u64::from(rd.u8(25)?);
        f.title = rd.vec(26, len).and_then(|v| util::title(&util::latin1(&v)));
    }
    Some(f)
}
