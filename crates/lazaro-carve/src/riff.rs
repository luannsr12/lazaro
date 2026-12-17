//! Família RIFF: WAV (inclusive RF64/BW64), AVI (inclusive OpenDML), WEBP, ANI e parentes.

use crate::stream::Reader;
use crate::{Category, Found, Quality, found, tiff, util};

const MAX_CHUNKS: u32 = 50_000_000;

fn fourcc_ok(id: &[u8; 4]) -> bool {
    id.iter().all(|c| (0x20..0x7F).contains(c)) && id.first().is_some_and(u8::is_ascii_alphanumeric)
}

pub(crate) fn is_head(h: &[u8]) -> bool {
    matches!(h.get(..4), Some(b"RIFF" | b"RF64" | b"BW64"))
        && h.get(8..12)
            .and_then(|f| <[u8; 4]>::try_from(f).ok())
            .is_some_and(|f| kind(&f).is_some())
}

type Kind = (&'static str, &'static str, Category);

fn kind(form: &[u8; 4]) -> Option<Kind> {
    Some(match form {
        b"WAVE" => ("wav", "Áudio WAV", Category::Audio),
        b"AVI " => ("avi", "Vídeo AVI", Category::Video),
        b"WEBP" => ("webp", "Imagem WEBP", Category::Image),
        b"ACON" => ("ani", "Cursor animado do Windows", Category::Image),
        b"sfbk" => ("sf2", "Banco de sons SoundFont", Category::Audio),
        b"RMID" => ("rmi", "Música MIDI (RIFF)", Category::Audio),
        b"DLS " => ("dls", "Banco de sons DLS", Category::Audio),
        [b'C', b'D', b'R', _] => ("cdr", "Desenho do CorelDRAW", Category::Image),
        _ => return None,
    })
}

#[derive(Default)]
struct Meta {
    title: Option<String>,
    when: Option<util::Stamp>,
    dims: Option<(u32, u32)>,
}

pub(crate) fn examine(rd: &Reader<'_>) -> Option<Found> {
    let form = rd.get::<4>(8)?;
    let (ext, format, category) = kind(&form)?;
    let mut m = Meta::default();
    let (size, quality) = match &form {
        b"AVI " => avi(rd, &mut m)?,
        b"WAVE" => wav(rd, &mut m)?,
        b"WEBP" => webp(rd, &mut m)?,
        _ => plain(rd)?,
    };
    let mut f = found(ext, format, category, size, quality);
    f.title = m.title;
    f.set_date(m.when);
    f.dimensions = m.dims;
    Some(f)
}

/// Corrente simples de blocos que precisa terminar exatamente no tamanho declarado.
fn plain(rd: &Reader<'_>) -> Option<(u64, Quality)> {
    let end = 8 + u64::from(rd.le32(4)?);
    let mut pos = 12u64;
    let mut n = 0u32;
    while pos + 8 <= end {
        let (Some(id), Some(len)) = (rd.get::<4>(pos), rd.le32(pos + 4)) else {
            break;
        };
        if !fourcc_ok(&id) {
            break;
        }
        pos += 8 + u64::from(len) + u64::from(len & 1);
        n += 1;
    }
    if n == 0 || rd.zero_percent(64, end) == 100 {
        return None;
    }
    if end <= rd.len() && (pos == end || pos == end + 1) && n > 1 {
        Some((end, Quality::Complete))
    } else if n > 1 {
        Some((end.min(rd.len()), Quality::Partial))
    } else {
        None
    }
}

fn wav(rd: &Reader<'_>, m: &mut Meta) -> Option<(u64, Quality)> {
    let wide = !rd.is(0, b"RIFF");
    let mut riff = 8 + u64::from(rd.le32(4)?);
    let mut data64 = None;
    let mut pos = 12u64;
    let mut fmt = false;
    let mut data: Option<(u64, u64)> = None;
    let mut after = 0u32;
    for _ in 0..10_000 {
        let (Some(id), Some(len)) = (rd.get::<4>(pos), rd.le32(pos + 4)) else {
            break;
        };
        let body = pos + 8;
        let mut len = u64::from(len);
        // depois dos dados, só interessam blocos dentro do RIFF
        if !fourcc_ok(&id) || data.is_some() && pos >= riff {
            break;
        }
        match &id {
            b"ds64" if wide => {
                riff = rd.le64(body)?.checked_add(8)?;
                data64 = rd.le64(body + 8);
            }
            b"fmt " => {
                let (ch, rate, align) =
                    (rd.le16(body + 2)?, rd.le32(body + 4)?, rd.le16(body + 12)?);
                if len < 14
                    || ch == 0
                    || ch > 256
                    || !(100..=1_600_000).contains(&rate)
                    || align == 0
                {
                    return None;
                }
                fmt = true;
            }
            b"data" => {
                if !fmt {
                    return None;
                }
                if len == 0xFFFF_FFFF {
                    if let Some(d) = data64 {
                        len = d;
                    }
                }
                let end = body.checked_add(len)?;
                data = Some((body, end));
                if end > rd.len() {
                    break;
                }
            }
            b"LIST" if len < 1 << 20 && rd.is(body, b"INFO") => {
                info(rd, body + 4, body + len, m);
            }
            b"bext" if len >= 602 => {
                m.when = rd.vec(body + 320, 18).and_then(|v| util::parse_date(&v));
                m.title = m
                    .title
                    .take()
                    .or_else(|| util::title(&util::latin1(&rd.vec(body, 256)?)));
            }
            _ => {}
        }
        if data.is_some() && &id != b"data" {
            if pos + 8 + len > riff + 1 {
                break;
            }
            after += 1;
        }
        pos = body.checked_add(len)?.checked_add(len & 1)?;
    }
    let (a, b) = data?;
    if a == b {
        return None;
    }
    if b > rd.len() {
        // gravação em fluxo (tamanho desconhecido) ou cortada
        let size = rd.len().min(b);
        return (b - a < 0xFFFF_FF00 && rd.zero_percent(a, size) < 50)
            .then_some((size, Quality::Partial));
    }
    if rd.zero_percent(a, b) == 100 && b - a > 4096 {
        return None;
    }
    if riff >= b && riff - b <= 1 || after > 0 && pos >= riff && pos - riff <= 1 {
        let q = if after > 0 {
            Quality::Complete
        } else {
            Quality::Declared
        };
        return Some((riff.min(rd.len()), q));
    }
    if riff > b && riff <= rd.len() && riff - b < 1 << 20 {
        // sobra declarada no RIFF que não é bloco: alguns editores deixam
        return Some((riff, Quality::Declared));
    }
    Some((b, Quality::Declared))
}

/// `LIST INFO`: título em `INAM`, data em `ICRD`.
fn info(rd: &Reader<'_>, mut pos: u64, end: u64, m: &mut Meta) {
    for _ in 0..64 {
        if pos + 8 > end {
            return;
        }
        let (Some(id), Some(len)) = (rd.get::<4>(pos), rd.le32(pos + 4)) else {
            return;
        };
        let len = u64::from(len);
        if &id == b"INAM" || &id == b"ICRD" {
            if let Some(v) = rd.vec(pos + 8, len.min(512)) {
                if &id == b"INAM" {
                    m.title = util::title(&util::utf8_or_latin1(&v)).or(m.title.take());
                } else {
                    m.when = util::parse_date(&v).or(m.when);
                }
            }
        }
        pos += 8 + len + (len & 1);
    }
}

fn webp(rd: &Reader<'_>, m: &mut Meta) -> Option<(u64, Quality)> {
    let end = 8 + u64::from(rd.le32(4)?);
    let mut pos = 12u64;
    let mut n = 0u32;
    let mut pixels = false;
    while pos + 8 <= end && n < 1_000_000 {
        let (Some(id), Some(len)) = (rd.get::<4>(pos), rd.le32(pos + 4).map(u64::from)) else {
            break;
        };
        let body = pos + 8;
        if n == 0 {
            m.dims = Some(match &id {
                b"VP8X" => (1 + le24(rd, body + 4)?, 1 + le24(rd, body + 7)?),
                b"VP8 " => {
                    if !rd.is(body + 3, &[0x9D, 0x01, 0x2A]) || rd.u8(body)? & 1 != 0 {
                        return None;
                    }
                    if u64::from(le24(rd, body)? >> 5) > len {
                        return None;
                    }
                    (
                        u32::from(rd.le16(body + 6)? & 0x3FFF),
                        u32::from(rd.le16(body + 8)? & 0x3FFF),
                    )
                }
                b"VP8L" => {
                    let v = rd.le32(body + 1)?;
                    if rd.u8(body)? != 0x2F || v >> 29 != 0 {
                        return None;
                    }
                    ((v & 0x3FFF) + 1, (v >> 14 & 0x3FFF) + 1)
                }
                _ => return None,
            });
        }
        match &id {
            b"VP8 " | b"VP8L" | b"ANMF" => pixels = true,
            b"EXIF" => {
                let skip = if rd.is(body, b"Exif\0\0") { 6 } else { 0 };
                if let Some((t, _)) = tiff::exif(rd, body + skip, len.saturating_sub(skip)) {
                    m.when = t;
                }
            }
            b"VP8X" | b"ALPH" | b"ANIM" | b"ICCP" | b"XMP " => {}
            _ if fourcc_ok(&id) => {}
            _ => break,
        }
        pos = body + len + (len & 1);
        n += 1;
    }
    if end < 20 || !pixels || rd.zero_percent(64, end) == 100 {
        return None;
    }
    if end > rd.len() {
        return Some((rd.len(), Quality::Partial));
    }
    let exact = pos == end || pos == end + 1;
    let quality = match (exact, n) {
        (true, 2..) => Quality::Complete,
        // um bloco só: o tamanho bate, mas nada no fim confirma o conteúdo
        (true, _) => Quality::Declared,
        _ => Quality::Partial,
    };
    Some((end, quality))
}

fn le24(rd: &Reader<'_>, off: u64) -> Option<u32> {
    rd.get::<3>(off)
        .map(|[a, b, c]| u32::from_le_bytes([a, b, c, 0]))
}

/// AVI: um ou mais `RIFF` seguidos (o primeiro `AVI `, os demais `AVIX`).
fn avi(rd: &Reader<'_>, m: &mut Meta) -> Option<(u64, Quality)> {
    let mut start = 0u64;
    let mut size = 0u64;
    let mut quality = Quality::Complete;
    let mut movi = false;
    let mut frames = 0u64;
    for seg in 0..100_000u32 {
        if !rd.is(start, b"RIFF") || !rd.is(start + 8, if seg == 0 { b"AVI " } else { b"AVIX" }) {
            break;
        }
        let declared = start + 8 + u64::from(rd.le32(start + 4)?);
        let mut pos = start + 12;
        let mut ok = true;
        while pos + 8 <= declared {
            let (Some(id), Some(len)) = (rd.get::<4>(pos), rd.le32(pos + 4).map(u64::from)) else {
                ok = false;
                break;
            };
            let next = pos + 8 + len + (len & 1);
            if &id == b"LIST" {
                let ty = rd.get::<4>(pos + 8)?;
                match &ty {
                    b"hdrl" => {
                        if seg == 0 && rd.is(pos + 12, b"avih") {
                            let (w, h) = (rd.le32(pos + 52)?, rd.le32(pos + 56)?);
                            m.dims = (w > 0 && h > 0 && w < 65536 && h < 65536).then_some((w, h));
                        }
                    }
                    b"INFO" => info(rd, pos + 12, pos + 8 + len, m),
                    b"movi" => {
                        movi = true;
                        let end = (pos + 8 + len).min(rd.len());
                        let (last, n) = movi_chunks(rd, pos + 12, end);
                        frames += n;
                        if last + 1 < pos + 8 + len {
                            ok = false;
                            size = size.max(last);
                        }
                    }
                    _ if fourcc_ok(&ty) => {}
                    _ => ok = false,
                }
            } else if !fourcc_ok(&id) {
                ok = false;
            }
            if !ok || next > rd.len() + 1 {
                ok = false;
                break;
            }
            pos = next;
            size = size.max(pos.min(rd.len()));
        }
        if !ok {
            quality = Quality::Partial;
            if declared <= rd.len() && declared > size {
                size = declared;
            }
            if declared > rd.len() && movi {
                size = rd.len();
            }
            break;
        }
        size = size.max(declared.min(rd.len()));
        start = declared + (declared & 1);
    }
    if !movi || frames == 0 || m.dims.is_none() {
        return None;
    }
    Some((size, quality))
}

/// Percorre os quadros de `movi`. Devolve onde a corrente parou e quantos blocos passou.
fn movi_chunks(rd: &Reader<'_>, mut pos: u64, end: u64) -> (u64, u64) {
    let mut n = 0u64;
    for _ in 0..MAX_CHUNKS {
        if pos + 8 > end {
            break;
        }
        let (Some(id), Some(len)) = (rd.get::<4>(pos), rd.le32(pos + 4)) else {
            break;
        };
        let stream = matches!(&id, [a, b, _, _] if a.is_ascii_hexdigit() && b.is_ascii_hexdigit());
        if &id == b"LIST" {
            pos += 12; // `rec `: os quadros continuam logo dentro
            continue;
        }
        if !stream && !matches!(&id, b"JUNK" | b"JUNQ" | b"idx1" | [b'i', b'x', _, _]) {
            break;
        }
        let next = pos + 8 + u64::from(len) + u64::from(len & 1);
        if next > end + 1 {
            break;
        }
        pos = next;
        n += 1;
    }
    (pos, n)
}
