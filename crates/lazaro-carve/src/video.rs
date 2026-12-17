//! Vídeo fora das famílias ISO, RIFF e Matroska: ASF (WMV/WMA), FLV, MPEG-PS e MPEG-TS.

use crate::stream::Reader;
use crate::{Category, Found, Quality, found, util};

pub(crate) const ASF_HEADER: [u8; 16] = [
    0x30, 0x26, 0xB2, 0x75, 0x8E, 0x66, 0xCF, 0x11, 0xA6, 0xD9, 0x00, 0xAA, 0x00, 0x62, 0xCE, 0x6C,
];
const ASF_DATA: [u8; 16] = [
    0x36, 0x26, 0xB2, 0x75, 0x8E, 0x66, 0xCF, 0x11, 0xA6, 0xD9, 0x00, 0xAA, 0x00, 0x62, 0xCE, 0x6C,
];
const ASF_FILE: [u8; 16] = [
    0xA1, 0xDC, 0xAB, 0x8C, 0x47, 0xA9, 0xCF, 0x11, 0x8E, 0xE4, 0x00, 0xC0, 0x0C, 0x20, 0x53, 0x65,
];
const ASF_STREAM: [u8; 16] = [
    0x91, 0x07, 0xDC, 0xB7, 0xB7, 0xA9, 0xCF, 0x11, 0x8E, 0xE6, 0x00, 0xC0, 0x0C, 0x20, 0x53, 0x65,
];
const ASF_CONTENT: [u8; 16] = [
    0x33, 0x26, 0xB2, 0x75, 0x8E, 0x66, 0xCF, 0x11, 0xA6, 0xD9, 0x00, 0xAA, 0x00, 0x62, 0xCE, 0x6C,
];
const ASF_VIDEO: [u8; 16] = [
    0xC0, 0xEF, 0x19, 0xBC, 0x4D, 0x5B, 0xCF, 0x11, 0xA8, 0xFD, 0x00, 0x80, 0x5F, 0x5C, 0x44, 0x2B,
];
/// Índices que podem vir depois dos dados (simples, por tempo, por quadro, por mídia).
const ASF_INDEXES: [[u8; 16]; 4] = [
    [
        0x90, 0x08, 0x00, 0x33, 0xB1, 0xE5, 0xCF, 0x11, 0x89, 0xF4, 0x00, 0xA0, 0xC9, 0x03, 0x49,
        0xCB,
    ],
    [
        0xD3, 0x29, 0xE2, 0xD6, 0xDA, 0x35, 0xD1, 0x11, 0x90, 0x34, 0x00, 0xA0, 0xC9, 0x03, 0x49,
        0xBE,
    ],
    [
        0xF8, 0x03, 0xB1, 0xFE, 0xAD, 0x12, 0x64, 0x4C, 0x84, 0x0F, 0x2A, 0x1D, 0x2F, 0x7A, 0xD4,
        0x8C,
    ],
    [
        0xD0, 0x3F, 0xB7, 0x3C, 0x4A, 0x0C, 0x03, 0x48, 0x95, 0x3D, 0xED, 0xF7, 0xB6, 0x22, 0x8F,
        0x0C,
    ],
];

/// ASF: objetos GUID + tamanho. O tamanho do arquivo está nas propriedades do cabeçalho.
pub(crate) fn asf(rd: &Reader<'_>) -> Option<Found> {
    let head = rd.le64(16)?;
    let objects = rd.le32(24)?;
    if !(30..=64 << 20).contains(&head) || objects == 0 || objects > 10_000 {
        return None;
    }
    let mut f = found(
        "wma",
        "Áudio Windows Media",
        Category::Audio,
        0,
        Quality::Partial,
    );
    let mut declared = 0u64;
    let mut packet = 0u64;
    let mut broadcast = false;
    let mut streams = 0;
    let mut pos = 30u64;
    for _ in 0..objects {
        let (Some(id), Some(len)) = (rd.get::<16>(pos), rd.le64(pos + 16)) else {
            break;
        };
        if len < 24 || len > head || pos + len > head {
            break;
        }
        match id {
            ASF_FILE => {
                declared = rd.le64(pos + 40)?;
                f.set_date(util::filetime(rd.le64(pos + 48)?));
                broadcast = rd.le32(pos + 88)? & 1 != 0;
                let (a, b) = (rd.le32(pos + 92)?, rd.le32(pos + 96)?);
                packet = if a == b { a.into() } else { 0 };
            }
            ASF_STREAM => {
                streams += 1;
                if rd.is(pos + 24, &ASF_VIDEO) {
                    (f.ext, f.format, f.category) = ("wmv", "Vídeo Windows Media", Category::Video);
                    let (w, h) = (rd.le32(pos + 78)?, rd.le32(pos + 82)?);
                    if w > 0 && h > 0 && w < 65536 && h < 65536 {
                        f.dimensions = Some((w, h));
                    }
                }
            }
            ASF_CONTENT => {
                let n = u64::from(rd.le16(pos + 24)?);
                f.title = rd
                    .vec(pos + 34, n)
                    .and_then(|v| util::title(&util::utf16(&v, false)));
            }
            _ => {}
        }
        pos += len;
    }
    let data = head;
    // cabeçalho sem os dados logo depois: não há o que tocar
    if streams == 0 || rd.get::<16>(data) != Some(ASF_DATA) {
        return None;
    }
    let data_len = rd.le64(data + 16)?;
    let mut end = if data_len >= 50 {
        data.checked_add(data_len)?
    } else {
        declared
    };
    if end > rd.len() || end <= data + 50 {
        let size = if declared > data && declared <= rd.len() {
            declared
        } else {
            rd.len().min(end.max(data + 50))
        };
        f.size = size;
        return (size > 4096 && rd.zero_percent(data, size) < 50).then_some(f);
    }
    let data_end = end;
    for _ in 0..256 {
        match (rd.get::<16>(end), rd.le64(end + 16)) {
            (Some(id), Some(len))
                if ASF_INDEXES.contains(&id) && len >= 24 && rd.fits(end, len) =>
            {
                end += len;
            }
            _ => break,
        }
    }
    let zeros = rd.zero_percent(data, data_end);
    if zeros > 90 {
        return None;
    }
    f.size = end;
    f.quality = if !asf_packets_ok(rd, data + 50, data_end, packet) || zeros >= 25 {
        Quality::Partial
    } else if declared == end || broadcast && end > data_end {
        Quality::Complete
    } else {
        Quality::Declared
    };
    if declared > end && declared <= rd.len() && declared - end < 64 << 20 && !broadcast {
        // objetos que não conhecemos no fim
        f.size = declared;
    }
    Some(f)
}

/// Pacotes ASF têm tamanho fixo e começam pela marca de correção de erro (`82`). Se o
/// primeiro começa assim, todos precisam começar.
fn asf_packets_ok(rd: &Reader<'_>, first: u64, end: u64, packet: u64) -> bool {
    if packet < 64 || rd.u8(first) != Some(0x82) {
        return true;
    }
    let n = end.saturating_sub(first) / packet;
    let probes = n.min(64);
    (0..probes).all(|i| {
        // do primeiro ao último, inclusive
        let k = u128::from(i) * u128::from(n - 1) / u128::from((probes - 1).max(1));
        rd.u8(first + k as u64 * packet) == Some(0x82)
    })
}

/// FLV: marcas com o próprio tamanho repetido depois de cada uma.
pub(crate) fn flv(rd: &Reader<'_>) -> Option<Found> {
    let flags = rd.u8(4)?;
    let off = u64::from(rd.be32(5)?);
    if flags & !5 != 0 || off != 9 || rd.be32(9)? != 0 {
        return None;
    }
    let mut f = found("flv", "Vídeo Flash", Category::Video, 13, Quality::Partial);
    let mut pos = 13u64;
    let mut tags = 0u64;
    let mut last_ts = 0u32;
    let (mut declared, mut duration) = (None, None);
    let mut ended = false;
    let mut cut = false;
    while let Some(ty) = rd.u8(pos) {
        if !matches!(ty, 8 | 9 | 18) || rd.be24(pos + 8) != Some(0) {
            break;
        }
        let Some(len) = rd.be24(pos + 1).map(u64::from) else {
            break;
        };
        let next = pos + 11 + len;
        if rd.be32(next).map(u64::from) != Some(11 + len) {
            cut = true;
            break;
        }
        if let (Some(t), Some(x)) = (rd.be24(pos + 4), rd.u8(pos + 7)) {
            last_ts = last_ts.max(t | u32::from(x) << 24);
        }
        if ty == 18 && tags < 4 {
            if let Some(v) = rd.vec(pos + 11, len.min(64 * 1024)) {
                declared = amf_number(&v, b"filesize");
                duration = amf_number(&v, b"duration");
                if let (Some(w), Some(h)) = (amf_number(&v, b"width"), amf_number(&v, b"height")) {
                    if (1.0..65536.0).contains(&w) && (1.0..65536.0).contains(&h) {
                        f.dimensions = Some((w as u32, h as u32));
                    }
                }
            }
        }
        // fim de sequência H.264
        ended = ty == 9 && len >= 2 && rd.u8(pos + 12) == Some(2);
        pos = next + 4;
        tags += 1;
    }
    if tags < 4 || pos < 1024 {
        return None;
    }
    f.size = pos;
    let by_size = declared.is_some_and(|d| d as u64 == pos);
    let by_time =
        duration.is_some_and(|d| d > 0.5 && (d - f64::from(last_ts) / 1000.0).abs() < 1.0);
    f.quality = if by_size || (ended || by_time) && !cut {
        Quality::Complete
    } else if cut {
        Quality::Partial
    } else {
        Quality::Declared
    };
    Some(f)
}

/// Número AMF0 associado a uma chave.
fn amf_number(v: &[u8], key: &[u8]) -> Option<f64> {
    let i = util::find(v, key)? + key.len();
    if v.get(i) != Some(&0) {
        return None;
    }
    let b: [u8; 8] = v.get(i + 1..i + 9)?.try_into().ok()?;
    Some(f64::from_be_bytes(b))
}

pub(crate) fn is_ps_head(h: &[u8]) -> bool {
    match h {
        // MPEG-2: marcadores nos lugares certos; MPEG-1: 0010 e os bits marcadores
        [0, 0, 1, 0xBA, a, _, c, _, e, f, ..] if a & 0xC4 == 0x44 => {
            c & 4 != 0 && e & 4 != 0 && f & 1 != 0
        }
        [0, 0, 1, 0xBA, a, _, c, _, e, ..] => a & 0xF1 == 0x21 && c & 1 != 0 && e & 1 != 0,
        _ => false,
    }
}

/// MPEG-PS (MPG, VOB): pacotes com código de início e tamanho.
pub(crate) fn mpeg_ps(rd: &Reader<'_>) -> Option<Found> {
    let mut f = found("mpg", "Vídeo MPEG", Category::Video, 0, Quality::Declared);
    let mut pos = 0u64;
    let (mut packs, mut pes) = (0u64, 0u64);
    while let Some([0, 0, 1, code]) = rd.get::<4>(pos) {
        let next = match code {
            0xB9 => pos + 4,
            0xBA => {
                let Some(head) = rd.get::<14>(pos) else { break };
                if !is_ps_head(&head) {
                    break;
                }
                packs += 1;
                let [.., last] = head;
                if head.get(4).is_some_and(|a| a & 0xC0 == 0x40) {
                    pos + 14 + u64::from(last & 7)
                } else {
                    pos + 12
                }
            }
            0xBB..=0xFF => {
                let Some(len) = rd.be16(pos + 4) else { break };
                pes += 1;
                if code & 0xF0 == 0xE0 && f.dimensions.is_none() && pes < 200 {
                    let v = rd.vec_upto(pos + 6, u64::from(len).min(512));
                    f.dimensions = sequence_dims(&v);
                }
                pos + 6 + u64::from(len)
            }
            _ => break,
        };
        if next > rd.len() {
            break;
        }
        pos = next;
    }
    if packs < 8 || pes < 8 || pos < 16 * 1024 {
        return None;
    }
    f.size = pos;
    Some(f)
}

/// Dimensões no cabeçalho de sequência MPEG-1/2.
fn sequence_dims(v: &[u8]) -> Option<(u32, u32)> {
    let i = util::find(v, &[0, 0, 1, 0xB3])?;
    let b = v.get(i + 4..i + 7)?;
    let x = b.iter().fold(0u32, |a, &b| a << 8 | u32::from(b));
    let d = (x >> 12, x & 0xFFF);
    (d.0 > 0 && d.1 > 0).then_some(d)
}

/// (tamanho do pacote, posição do `47`)
fn ts_shape(h: &[u8]) -> Option<(usize, usize)> {
    [(188usize, 0usize), (192, 4)]
        .into_iter()
        .find(|&(size, at)| {
            (0..5).all(|i| h.get(at + i * size) == Some(&0x47))
                // nem tudo igual: descarta padrões repetidos
                && h.get(at + 1..at + 4) != h.get(at + 5..at + 8)
        })
}

pub(crate) fn is_ts_head(h: &[u8]) -> bool {
    ts_shape(h).is_some()
}

#[derive(Default)]
struct Ts {
    packets: u64,
    /// Achou a tabela de programas.
    pat: bool,
    pids: Vec<u16>,
}

impl Ts {
    /// Confere um pacote de 188 bytes.
    fn packet(&mut self, p: &[u8]) -> bool {
        let &[0x47, a, b, c, ref rest @ ..] = p else {
            return false;
        };
        // controle de adaptação 00 é reservado; bit de erro não aparece em arquivo gravado
        if a & 0x80 != 0 || c & 0x30 == 0 {
            return false;
        }
        let pid = u16::from(a & 0x1F) << 8 | u16::from(b);
        if self.pids.len() < 8 && pid != 0x1FFF && !self.pids.contains(&pid) {
            self.pids.push(pid);
        }
        // tabela de programas: PID 0, começo de unidade, ponteiro e tabela zero
        if !self.pat && self.packets < 20_000 && pid == 0 && a & 0x40 != 0 && c & 0x30 == 0x10 {
            let ptr = rest.first().map_or(0, |&x| usize::from(x));
            self.pat = rest.get(1 + ptr) == Some(&0)
                && rest.get(2 + ptr).is_some_and(|x| x & 0xC0 == 0x80);
        }
        self.packets += 1;
        true
    }
}

/// MPEG-TS (TS, M2TS): pacotes de tamanho fixo com byte de sincronia.
pub(crate) fn mpeg_ts(rd: &Reader<'_>) -> Option<Found> {
    let (size, at) = ts_shape(&rd.vec_upto(0, 4096))?;
    let mut q = rd.seq(0);
    let mut t = Ts::default();
    loop {
        // pacotes inteiros dentro do pedaço carregado
        let c = q.chunk();
        if c.len() < size {
            // pacote partido entre dois pedaços
            let mut pk = [0u8; 192];
            let mut n = 0usize;
            for b in pk.iter_mut().take(size) {
                let Some(x) = q.next() else { break };
                *b = x;
                n += 1;
            }
            if n < size || !t.packet(pk.get(at..size).unwrap_or(&[])) {
                break;
            }
            continue;
        }
        let mut used = 0usize;
        let mut ok = true;
        for pk in c.chunks_exact(size) {
            if !t.packet(pk.get(at..).unwrap_or(&[])) {
                ok = false;
                break;
            }
            used += size;
        }
        q.consume(used);
        if !ok {
            break;
        }
    }
    if t.packets < 200 || !t.pat || t.pids.len() < 2 {
        return None;
    }
    let (ext, format) = if size == 188 {
        ("ts", "Vídeo MPEG-TS")
    } else {
        ("m2ts", "Vídeo AVCHD/Blu-ray")
    };
    Some(found(
        ext,
        format,
        Category::Video,
        t.packets * size as u64,
        Quality::Declared,
    ))
}
