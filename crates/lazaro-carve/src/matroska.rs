//! Matroska (MKV, MKA) e WEBM: elementos EBML com tamanho conhecido ou não.

use crate::stream::Reader;
use crate::{Category, Found, Quality, found, util};

const MAX_ELEMENTS: u64 = 200_000_000;

const SEGMENT: u32 = 0x1853_8067;
const CLUSTER: u32 = 0x1F43_B675;
const CUES: u32 = 0x1C53_BB6B;
const INFO: u32 = 0x1549_A966;
const TRACKS: u32 = 0x1654_AE6B;
const VOID: u32 = 0xEC;
const CRC: u32 = 0xBF;

fn level1(id: u32) -> bool {
    matches!(
        id,
        CLUSTER | CUES | INFO | TRACKS | VOID | CRC
            | 0x114D_9B74 // SeekHead
            | 0x1941_A469 // Attachments
            | 0x1043_A770 // Chapters
            | 0x1254_C367 // Tags
    )
}

fn in_cluster(id: u32) -> bool {
    matches!(
        id,
        0xE7 | 0xA3 | 0xA0 | 0xAB | 0xA7 | 0x5854 | 0xAF | VOID | CRC
    )
}

struct El {
    id: u32,
    body: u64,
    /// `None`: tamanho desconhecido.
    len: Option<u64>,
}

fn element(rd: &Reader<'_>, pos: u64) -> Option<El> {
    let first = rd.u8(pos)?;
    let n = first.leading_zeros() as u64 + 1;
    if n > 4 {
        return None;
    }
    let mut id = 0u32;
    for i in 0..n {
        id = id << 8 | u32::from(rd.u8(pos + i)?);
    }
    let (len, w) = vint(rd, pos + n)?;
    Some(El {
        id,
        body: pos + n + w,
        len,
    })
}

/// Inteiro de tamanho variável sem o bit marcador. Tudo um: desconhecido.
fn vint(rd: &Reader<'_>, pos: u64) -> Option<(Option<u64>, u64)> {
    let first = rd.u8(pos)?;
    let n = u64::from(first.leading_zeros()) + 1;
    if n > 8 {
        return None;
    }
    let mut v = u64::from(first) & (0xFFu64 >> n);
    for i in 1..n {
        v = v << 8 | u64::from(rd.u8(pos + i)?);
    }
    let all = (1u64 << (7 * n)) - 1;
    Some(((v != all).then_some(v), n))
}

fn uint(rd: &Reader<'_>, e: &El) -> Option<u64> {
    let n = e.len.filter(|n| (1..=8).contains(n))?;
    let mut v = 0u64;
    for i in 0..n {
        v = v << 8 | u64::from(rd.u8(e.body + i)?);
    }
    Some(v)
}

/// Filhos de um elemento de tamanho conhecido.
fn each(rd: &Reader<'_>, body: u64, end: u64, f: &mut dyn FnMut(&El)) {
    let mut pos = body;
    for _ in 0..100_000 {
        if pos >= end {
            return;
        }
        let Some(e) = element(rd, pos) else { return };
        let Some(next) = e.len.and_then(|n| e.body.checked_add(n)) else {
            return;
        };
        if next > end {
            return;
        }
        f(&e);
        pos = next;
    }
}

/// Os blocos de um agrupamento precisam preenchê-lo exatamente.
fn cluster_ok(rd: &Reader<'_>, body: u64, end: u64) -> bool {
    let mut pos = body;
    for _ in 0..20_000 {
        if pos == end {
            return true;
        }
        let next = element(rd, pos)
            .filter(|e| in_cluster(e.id))
            .and_then(|e| e.body.checked_add(e.len?));
        match next {
            Some(n) if n <= end => pos = n,
            _ => return false,
        }
    }
    true
}

#[derive(Default)]
struct Meta {
    title: Option<String>,
    when: Option<util::Stamp>,
    dims: Option<(u32, u32)>,
    video: bool,
    audio: bool,
}

impl Meta {
    fn info(&mut self, rd: &Reader<'_>, body: u64, end: u64) {
        each(rd, body, end, &mut |e| match e.id {
            0x7BA9 => {
                if let Some(v) = e.len.and_then(|n| rd.vec(e.body, n.min(1024))) {
                    self.title = util::title(&util::utf8_or_latin1(&v));
                }
            }
            // nanossegundos desde 2001
            0x4461 => {
                if let Some(v) = uint(rd, e) {
                    self.when = util::since(2001, v / 1_000_000_000);
                }
            }
            _ => {}
        });
    }

    fn tracks(&mut self, rd: &Reader<'_>, body: u64, end: u64) {
        each(rd, body, end, &mut |t| {
            let (0xAE, Some(n)) = (t.id, t.len) else {
                return;
            };
            each(rd, t.body, t.body + n, &mut |e| match e.id {
                0x83 => match uint(rd, e) {
                    Some(1) => self.video = true,
                    Some(2) => self.audio = true,
                    _ => {}
                },
                0xE0 => {
                    let (mut w, mut h) = (0, 0);
                    each(
                        rd,
                        e.body,
                        e.body + e.len.unwrap_or(0),
                        &mut |v| match v.id {
                            0xB0 => w = uint(rd, v).unwrap_or(0),
                            0xBA => h = uint(rd, v).unwrap_or(0),
                            _ => {}
                        },
                    );
                    if let (Ok(w), Ok(h)) = (u32::try_from(w), u32::try_from(h)) {
                        if w > 0 && h > 0 && self.dims.is_none() {
                            self.dims = Some((w, h));
                        }
                    }
                }
                _ => {}
            });
        });
    }
}

pub(crate) fn examine(rd: &Reader<'_>) -> Option<Found> {
    let head = element(rd, 0)?;
    let head_end = head.body.checked_add(head.len?)?;
    if head.id != 0x1A45_DFA3 || head_end > 4096 {
        return None;
    }
    let mut webm = false;
    let mut known = false;
    each(rd, head.body, head_end, &mut |e| {
        if e.id == 0x4282 {
            webm = rd.is(e.body, b"webm");
            known = webm || rd.is(e.body, b"matroska");
        }
    });
    if !known {
        return None;
    }
    // um Void entre o cabeçalho e o Segment é permitido
    let mut pos = head_end;
    let mut seg = element(rd, pos)?;
    if seg.id == VOID {
        pos = seg.body.checked_add(seg.len?)?;
        seg = element(rd, pos)?;
    }
    if seg.id != SEGMENT {
        return None;
    }
    let declared = seg.len.and_then(|n| seg.body.checked_add(n));
    let limit = declared.unwrap_or(u64::MAX).min(rd.len());

    let mut m = Meta::default();
    let mut pos = seg.body;
    let mut clusters = 0u64;
    let mut bodies: Vec<(u64, u64)> = Vec::new();
    let mut cues_after = false;
    let mut broken = false;
    let mut steps = 0u64;
    'walk: while pos < limit && steps < MAX_ELEMENTS {
        steps += 1;
        let Some(e) = element(rd, pos) else {
            broken = declared.is_some();
            break;
        };
        if !level1(e.id) {
            broken = declared.is_some();
            break;
        }
        let Some(len) = e.len else {
            if e.id != CLUSTER {
                broken = true;
                break;
            }
            // agrupamento sem tamanho: percorre os blocos até aparecer outro elemento
            clusters += 1;
            let mut p = e.body;
            while p < limit && steps < MAX_ELEMENTS {
                steps += 1;
                match element(rd, p) {
                    Some(b) if in_cluster(b.id) => {
                        match b.len.and_then(|n| b.body.checked_add(n)) {
                            Some(next) if next <= limit => p = next,
                            _ => {
                                broken = true;
                                pos = p;
                                break 'walk;
                            }
                        }
                    }
                    _ => break,
                }
            }
            pos = p;
            continue;
        };
        let Some(end) = e.body.checked_add(len) else {
            broken = true;
            break;
        };
        if end > limit {
            broken = true;
            break;
        }
        match e.id {
            INFO => m.info(rd, e.body, end),
            TRACKS => m.tracks(rd, e.body, end),
            CLUSTER => {
                clusters += 1;
                // o primeiro filho tem de ser algo que existe em agrupamento
                if len > 0 && !element(rd, e.body).is_some_and(|b| in_cluster(b.id)) {
                    broken = true;
                    break;
                }
                if bodies.len() < 1 << 20 {
                    bodies.push((e.body, end));
                }
            }
            CUES => cues_after = clusters > 0,
            _ => {}
        }
        pos = end;
    }
    // por dentro, só uma amostra espalhada por igual, do primeiro ao último
    let n = bodies.len();
    let probes = n.min(16);
    broken |= (0..probes)
        .filter_map(|i| bodies.get(i * (n - 1) / (probes - 1).max(1)))
        .any(|&(a, b)| !cluster_ok(rd, a, b));
    let (ext, format, category) = match (webm, m.video || !m.audio) {
        (true, true) => ("webm", "Vídeo WEBM", Category::Video),
        (true, false) => ("weba", "Áudio WEBM", Category::Audio),
        (false, true) => ("mkv", "Vídeo Matroska", Category::Video),
        (false, false) => ("mka", "Áudio Matroska", Category::Audio),
    };
    if clusters == 0 || !(m.video || m.audio) {
        return None;
    }
    let (size, quality) = match declared {
        Some(d) if d > rd.len() => (rd.len(), Quality::Partial),
        Some(d) if !broken && pos == d => (d, Quality::Complete),
        // caixas fora do lugar: o tamanho declarado ainda é a melhor informação
        Some(d) => (d, Quality::Partial),
        None if broken => (pos, Quality::Partial),
        None if cues_after => (pos, Quality::Complete),
        None => (pos, Quality::Declared),
    };
    let zeros = rd.zero_percent(seg.body, size);
    if size < 256 || zeros > 90 {
        return None;
    }
    let quality = if zeros >= 25 {
        Quality::Partial
    } else {
        quality
    };
    let mut f = found(ext, format, category, size, quality);
    f.title = m.title;
    f.set_date(m.when);
    f.dimensions = m.dims;
    Some(f)
}
