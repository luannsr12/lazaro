//! Família ISO-BMFF: MP4, MOV, M4V, M4A, 3GP, HEIC, AVIF e CR3.
//!
//! O arquivo é uma corrente de caixas (tamanho + tipo). O fim é o fim da última caixa da
//! corrente. O `mdat` (os quadros) é pulado, qualquer que seja o tamanho, e depois conferido
//! por amostragem: o índice em `moov` diz onde cada quadro começa, e em H.264/H.265 cada
//! quadro traz os próprios comprimentos, que precisam bater.

use crate::stream::Reader;
use crate::{Category, Found, Quality, found, tiff, util};

/// Quadros conferidos contra o conteúdo, espalhados por igual pelo arquivo.
const PROBES: u64 = 128;
const MAX_TOP: u32 = 2_000_000;
const MAX_CHILDREN: usize = 20_000;

#[derive(Debug, Clone, Copy)]
struct Bx {
    ty: [u8; 4],
    start: u64,
    body: u64,
    /// Fim declarado; pode passar do conteúdo.
    end: u64,
    /// Tamanho zero: vai até o fim do arquivo.
    open: bool,
}

fn bx(rd: &Reader<'_>, pos: u64) -> Option<Bx> {
    let size = u64::from(rd.be32(pos)?);
    let ty = rd.get::<4>(pos + 4)?;
    let (body, size) = match size {
        0 => (pos + 8, 0),
        1 => (pos + 16, rd.be64(pos + 8)?),
        s => (pos + 8, s),
    };
    let open = size == 0 && body == pos + 8;
    let end = if open {
        u64::MAX
    } else {
        pos.checked_add(size)?
    };
    (end >= body).then_some(Bx {
        ty,
        start: pos,
        body,
        end,
        open,
    })
}

/// Caixas filhas de `[start, end)`. Para na primeira que não encaixar.
fn children(rd: &Reader<'_>, start: u64, end: u64) -> Vec<Bx> {
    let mut v = Vec::new();
    let mut pos = start;
    while pos + 8 <= end && v.len() < MAX_CHILDREN {
        match bx(rd, pos) {
            Some(b) if !b.open && b.end <= end => {
                pos = b.end;
                v.push(b);
            }
            _ => break,
        }
    }
    v
}

/// As filhas preenchem a mãe inteira? O QuickTime pode fechar a lista com quatro zeros.
fn tiled(kids: &[Bx], parent: &Bx) -> bool {
    let end = kids.last().map_or(parent.body, |b| b.end);
    parent.end - end < 8
}

fn child(rd: &Reader<'_>, parent: &Bx, ty: &[u8; 4]) -> Option<Bx> {
    children(rd, parent.body, parent.end)
        .into_iter()
        .find(|b| &b.ty == ty)
}

const TOP: [&[u8; 4]; 24] = [
    b"ftyp", b"moov", b"mdat", b"free", b"skip", b"wide", b"uuid", b"moof", b"mfra", b"sidx",
    b"styp", b"meta", b"pnot", b"udta", b"PICT", b"emsg", b"prft", b"ssix", b"pdin", b"meco",
    b"sefd", b"mpvd", b"imda", b"jumb",
];

pub(crate) fn is_head(h: &[u8]) -> bool {
    use lazaro_core::LeBytes;
    let (Some(ty), Some(size)) = (h.get(4..8), h.get(..4)) else {
        return false;
    };
    let size = <[u8; 4]>::try_from(size).map_or(0, u32::from_be_bytes);
    match ty {
        b"ftyp" => {
            (12..=1024).contains(&size)
                && h.get(8..12)
                    .is_some_and(|b| b.iter().all(|c| (0x20..0x7F).contains(c)))
        }
        // QuickTime antigo, sem ftyp
        b"moov" => matches!(h.get(12..16), Some(b"mvhd" | b"cmov")),
        b"wide" => size == 8 && h.get(12..16) == Some(b"mdat"),
        b"mdat" => size == 1 && h.u32_at(8) == Ok(0) || size >= 1024,
        b"pnot" => size == 20,
        b"free" | b"skip" => {
            size >= 8
                && h.get(size as usize + 4..size as usize + 8)
                    .is_some_and(|t| matches!(t, b"moov" | b"mdat" | b"wide" | b"ftyp"))
        }
        _ => false,
    }
}

#[derive(Default)]
struct Track {
    id: u32,
    /// Tamanho padrão das amostras nos fragmentos (`trex`).
    default_size: u32,
    handler: [u8; 4],
    codec: [u8; 4],
    /// Bytes do comprimento de cada NAL (H.264/H.265); zero para outros codecs.
    nal: u8,
    dims: Option<(u32, u32)>,
    stsz: Option<(u64, u64, u64)>,
    stsc: Option<(u64, u64)>,
    stco: Option<(u64, u64, bool)>,
}

#[derive(Default)]
struct Movie {
    tracks: Vec<Track>,
    /// Data do `mvhd` (UTC).
    when: Option<util::Stamp>,
    /// Data do EXIF das fotos CR3: vale mais que a do `mvhd`, venha antes ou depois.
    taken: Option<util::Stamp>,
    title: Option<String>,
    fragmented: bool,
    compressed: bool,
    /// Alguma caixa do índice foi sobrescrita.
    broken: bool,
    exif_dims: Option<(u32, u32)>,
}

fn movie(rd: &Reader<'_>, moov: &Bx) -> Option<Movie> {
    let mut m = Movie::default();
    let mut header = false;
    let mut defaults = Vec::new();
    let kids = children(rd, moov.body, moov.end);
    m.broken = !tiled(&kids, moov);
    for b in kids {
        match &b.ty {
            b"mvhd" => {
                header = true;
                let secs = match rd.u8(b.body)? {
                    0 => u64::from(rd.be32(b.body + 4)?),
                    _ => rd.be64(b.body + 4)?,
                };
                // alguns gravadores usam a época Unix em vez de 1904
                m.when = util::since(1904, secs).or_else(|| util::since(1970, secs));
            }
            b"trak" if m.tracks.len() < 256 => match track(rd, &b) {
                Some(t) => m.tracks.push(t),
                None => m.broken = true,
            },
            b"mvex" => {
                m.fragmented = true;
                for t in children(rd, b.body, b.end) {
                    if &t.ty == b"trex" {
                        defaults.push((rd.be32(t.body + 4)?, rd.be32(t.body + 16)?));
                    }
                }
            }
            b"cmov" => m.compressed = true,
            b"udta" => m.title = user_title(rd, &b).or(m.title),
            b"meta" => m.title = meta_title(rd, &b).or(m.title),
            b"uuid" if rd.is(b.body, &CANON_UUID) => {
                for c in children(rd, b.body + 16, b.end) {
                    if matches!(&c.ty, b"CMT1" | b"CMT2") {
                        if let Some((t, d)) = tiff::exif(rd, c.body, c.end - c.body) {
                            if &c.ty == b"CMT2" || m.taken.is_none() {
                                m.taken = t.or(m.taken);
                            }
                            m.exif_dims = m.exif_dims.or(d);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    for t in &mut m.tracks {
        let d = defaults.iter().find(|(id, _)| *id == t.id);
        t.default_size = d.map_or(0, |d| d.1);
    }
    (header || m.compressed).then_some(m)
}

const CANON_UUID: [u8; 16] = [
    0x85, 0xC0, 0xB6, 0x87, 0x82, 0x0F, 0x11, 0xE0, 0x81, 0x11, 0xF4, 0xCE, 0x46, 0x2B, 0x6A, 0x48,
];

fn user_title(rd: &Reader<'_>, udta: &Bx) -> Option<String> {
    for b in children(rd, udta.body, udta.end) {
        match &b.ty {
            b"meta" => {
                if let Some(t) = meta_title(rd, &b) {
                    return Some(t);
                }
            }
            [0xA9, b'n', b'a', b'm'] => {
                let n = u64::from(rd.be16(b.body)?).min(1024);
                if b.body + 4 + n <= b.end {
                    return util::title(&util::utf8_or_latin1(&rd.vec(b.body + 4, n)?));
                }
            }
            _ => {}
        }
    }
    None
}

fn meta_title(rd: &Reader<'_>, meta: &Bx) -> Option<String> {
    let body = if rd.be32(meta.body)? == 0 {
        meta.body + 4
    } else {
        meta.body
    };
    let ilst = children(rd, body, meta.end)
        .into_iter()
        .find(|b| &b.ty == b"ilst")?;
    let name = child(rd, &ilst, &[0xA9, b'n', b'a', b'm'])?;
    let data = child(rd, &name, b"data")?;
    let n = (data.end - data.body).checked_sub(8)?.min(1024);
    let text = rd.vec(data.body + 8, n)?;
    match rd.be32(data.body)? {
        2 => util::title(&util::utf16(&text, true)),
        _ => util::title(&util::utf8_or_latin1(&text)),
    }
}

fn track(rd: &Reader<'_>, trak: &Bx) -> Option<Track> {
    let mut t = Track::default();
    if let Some(h) = child(rd, trak, b"tkhd") {
        let (at, off) = if rd.u8(h.body)? == 0 {
            (12, 76)
        } else {
            (20, 88)
        };
        t.id = rd.be32(h.body + at)?;
        let (w, hh) = (
            rd.be32(h.body + off)? >> 16,
            rd.be32(h.body + off + 4)? >> 16,
        );
        t.dims = (w > 0 && hh > 0).then_some((w, hh));
    }
    let mdia = child(rd, trak, b"mdia")?;
    t.handler = rd.get(child(rd, &mdia, b"hdlr")?.body + 8)?;
    let stbl = child(rd, &child(rd, &mdia, b"minf")?, b"stbl")?;
    let kids = children(rd, stbl.body, stbl.end);
    if !tiled(&kids, &stbl) {
        return None;
    }
    for b in kids {
        let room = b.end - b.body;
        match &b.ty {
            b"stsd" => {
                let Some(e) = bx(rd, b.body + 8).filter(|e| e.end <= b.end) else {
                    continue;
                };
                t.codec = e.ty;
                let visual = children(rd, e.body + 78, e.end);
                if matches!(
                    &e.ty,
                    b"avc1" | b"avc3" | b"hvc1" | b"hev1" | b"dvh1" | b"dvhe"
                ) {
                    for c in visual {
                        match &c.ty {
                            b"avcC" => t.nal = (rd.u8(c.body + 4)? & 3) + 1,
                            b"hvcC" => t.nal = (rd.u8(c.body + 21)? & 3) + 1,
                            _ => {}
                        }
                    }
                }
                if &t.handler == b"vide" && t.dims.is_none() {
                    let (w, h) = (rd.be16(e.body + 24)?, rd.be16(e.body + 26)?);
                    t.dims = (w > 0 && h > 0).then_some((w.into(), h.into()));
                }
            }
            b"stsz" => {
                let (fixed, n) = (rd.be32(b.body + 4)?, u64::from(rd.be32(b.body + 8)?));
                if fixed != 0 || 12 + n * 4 <= room {
                    t.stsz = Some((b.body + 12, n, fixed.into()));
                }
            }
            b"stsc" => {
                let n = u64::from(rd.be32(b.body + 4)?);
                if 8 + n * 12 <= room {
                    t.stsc = Some((b.body + 8, n));
                }
            }
            b"stco" | b"co64" => {
                let n = u64::from(rd.be32(b.body + 4)?);
                let wide = &b.ty == b"co64";
                if 8 + n * if wide { 8 } else { 4 } <= room {
                    t.stco = Some((b.body + 8, n, wide));
                }
            }
            _ => {}
        }
    }
    Some(t)
}

#[derive(Default)]
struct Samples {
    /// Maior fim de pedaço segundo o índice.
    end: u64,
    /// Pedaços fora de qualquer `mdat`.
    outside: u64,
    /// Quadros conferidos e quadros que não batem.
    checked: u64,
    failed: u64,
    /// Início do último quadro que conferiu.
    proven: u64,
}

impl Samples {
    fn check(&mut self, rd: &Reader<'_>, start: u64, end: u64, nal: u64) {
        self.checked += 1;
        if nal_chain(rd, start, end, nal) {
            self.proven = self.proven.max(start);
        } else {
            self.failed += 1;
        }
    }
}

/// Percorre o índice de uma trilha: todo pedaço precisa cair dentro de um `mdat`, e até 128
/// quadros espalhados por igual são conferidos contra o conteúdo.
fn samples(rd: &Reader<'_>, t: &Track, inside: &dyn Fn(u64, u64) -> bool) -> Option<Samples> {
    const MAX_SAMPLES: u64 = 50_000_000;
    let (sizes, count, fixed) = t.stsz?;
    let (map, entries) = t.stsc?;
    let (offs, chunks, wide) = t.stco?;
    let mut out = Samples::default();
    if chunks == 0 || entries == 0 || count == 0 {
        return Some(out);
    }
    let every = count.div_ceil(PROBES);
    let mut q_sizes = rd.seq(sizes);
    let mut q_offs = rd.seq(offs);
    let mut done = 0u64; // amostras já percorridas
    let mut chunk = 0u64;
    for e in 0..entries {
        let first = u64::from(rd.be32(map + e * 12)?).checked_sub(1)?;
        let per = u64::from(rd.be32(map + e * 12 + 4)?);
        let until = if e + 1 < entries {
            u64::from(rd.be32(map + (e + 1) * 12)?).checked_sub(1)?
        } else {
            chunks
        };
        if until < first || first != chunk {
            return None;
        }
        while chunk < until.min(chunks) && done < count {
            chunk += 1;
            let start = if wide {
                u64::from_be_bytes(q_offs.array()?)
            } else {
                u32::from_be_bytes(q_offs.array()?).into()
            };
            let n = per.min(count - done);
            let mut pos = start;
            if fixed != 0 {
                pos = start.checked_add(fixed.checked_mul(n)?)?;
                done += n;
            } else {
                for _ in 0..n {
                    let size = u64::from(u32::from_be_bytes(q_sizes.array()?));
                    let end = pos.checked_add(size)?;
                    if t.nal > 0 && size > 0 && done % every == 0 {
                        out.check(rd, pos, end, t.nal.into());
                    }
                    pos = end;
                    done += 1;
                }
            }
            out.end = out.end.max(pos);
            if !inside(start, pos) {
                out.outside += 1;
            }
        }
        if done > MAX_SAMPLES {
            return None;
        }
    }
    Some(out)
}

/// Confere os quadros de um fragmento: as amostras de cada `trun` precisam cair num `mdat` e,
/// em H.264/H.265, a primeira e a última precisam ter comprimentos que batem.
fn fragment(
    rd: &Reader<'_>,
    m: &Movie,
    moof: (u64, u64),
    inside: &dyn Fn(u64, u64) -> bool,
    out: &mut Samples,
) -> Option<()> {
    let mut implied = moof.0;
    for traf in children(rd, moof.0 + 8, moof.1) {
        if &traf.ty != b"traf" {
            continue;
        }
        let h = child(rd, &traf, b"tfhd")?;
        let flags = rd.be32(h.body)?;
        let id = rd.be32(h.body + 4)?;
        let track = m.tracks.iter().find(|t| t.id == id);
        let mut p = h.body + 8;
        let mut base = if flags & 0x2_0000 != 0 {
            moof.0
        } else {
            implied
        };
        if flags & 1 != 0 {
            base = rd.be64(p)?;
            p += 8;
        }
        p += if flags & 2 != 0 { 4 } else { 0 } + if flags & 8 != 0 { 4 } else { 0 };
        let usual = if flags & 0x10 != 0 {
            rd.be32(p)?
        } else {
            track.map_or(0, |t| t.default_size)
        };
        let nal = track.map_or(0, |t| u64::from(t.nal));
        let mut next = base;
        for run in children(rd, traf.body, traf.end) {
            if &run.ty != b"trun" {
                continue;
            }
            let flags = rd.be32(run.body)?;
            let count = u64::from(rd.be32(run.body + 4)?);
            let mut p = run.body + 8;
            if flags & 1 != 0 {
                next = base.checked_add_signed(i64::from(rd.be32(p)? as i32))?;
                p += 4;
            }
            p += if flags & 4 != 0 { 4 } else { 0 };
            let width = u64::from((flags >> 8 & 15).count_ones()) * 4;
            let size_at = if flags & 0x100 != 0 { 4 } else { 0 };
            let sized = flags & 0x200 != 0;
            if count * width > run.end.checked_sub(p)? || count > 1 << 24 {
                return None;
            }
            let start = next;
            let mut probe = |at: u64, size: u32| {
                let end = at.saturating_add(size.into());
                if nal > 0 && size > 0 {
                    out.check(rd, at, end, nal);
                }
                end
            };
            if sized {
                for i in 0..count {
                    let size = rd.be32(p + i * width + size_at)?;
                    next = if i == 0 || i + 1 == count {
                        probe(next, size)
                    } else {
                        next.checked_add(size.into())?
                    };
                }
            } else if count > 0 {
                // todas do mesmo tamanho: não há lista para percorrer
                probe(next, usual);
                let last = next.checked_add(u64::from(usual) * (count - 1))?;
                next = probe(last, usual);
            }
            out.outside += u64::from(!inside(start, next));
        }
        implied = next;
    }
    Some(())
}

/// Os comprimentos das unidades NAL precisam somar exatamente o tamanho da amostra.
fn nal_chain(rd: &Reader<'_>, mut pos: u64, end: u64, width: u64) -> bool {
    for _ in 0..4096 {
        if pos == end {
            return true;
        }
        let len = match width {
            1 => rd.u8(pos).map(u64::from),
            2 => rd.be16(pos).map(u64::from),
            3 => rd.be24(pos).map(u64::from),
            _ => rd.be32(pos).map(u64::from),
        };
        let Some(len) = len else { return false };
        let body = pos + width;
        if len == 0 || rd.u8(body).is_none_or(|b| b & 0x80 != 0) {
            return false;
        }
        pos = body + len;
        if pos > end {
            return false;
        }
    }
    true
}

/// HEIC/AVIF: itens declarados em `meta`.
struct Items {
    end: u64,
    /// Último ponto conferido contra o conteúdo.
    proven: u64,
    failed: bool,
    dims: Option<(u32, u32)>,
    when: Option<util::Stamp>,
    count: u64,
}

fn items(rd: &Reader<'_>, meta: &Bx) -> Option<Items> {
    let kids = children(rd, meta.body + 4, meta.end);
    let find = |t: &[u8; 4]| kids.iter().find(|b| &b.ty == t);
    let iloc = find(b"iloc")?;
    let mut out = Items {
        end: 0,
        proven: 0,
        failed: false,
        dims: None,
        when: None,
        count: 0,
    };
    let mut nal = 4u64;
    if let Some(ipco) = find(b"iprp").and_then(|p| child(rd, p, b"ipco")) {
        for p in children(rd, ipco.body, ipco.end) {
            match &p.ty {
                b"hvcC" => nal = u64::from(rd.u8(p.body + 21)? & 3) + 1,
                b"avcC" => nal = u64::from(rd.u8(p.body + 4)? & 3) + 1,
                _ => {}
            }
            if &p.ty == b"ispe" {
                let d = (rd.be32(p.body + 4)?, rd.be32(p.body + 8)?);
                let area = |d: (u32, u32)| u64::from(d.0) * u64::from(d.1);
                if area(d) > out.dims.map_or(0, area) {
                    out.dims = Some(d);
                }
            }
        }
    }
    let mut types: Vec<(u32, [u8; 4])> = Vec::new();
    if let Some(iinf) = find(b"iinf") {
        let skip = if rd.u8(iinf.body)? == 0 { 6 } else { 8 };
        for e in children(rd, iinf.body + skip, iinf.end) {
            if &e.ty != b"infe" {
                continue;
            }
            let (id, ty) = match rd.u8(e.body)? {
                2 => (u32::from(rd.be16(e.body + 4)?), rd.get::<4>(e.body + 8)?),
                3 => (rd.be32(e.body + 4)?, rd.get::<4>(e.body + 10)?),
                _ => continue,
            };
            types.push((id, ty));
        }
    }
    types.sort_unstable();
    let version = rd.u8(iloc.body)?;
    if version > 2 {
        return None;
    }
    let [a, b] = rd.get::<2>(iloc.body + 4)?;
    let (off_w, len_w, base_w) = (a >> 4, a & 15, b >> 4);
    let idx_w = if version > 0 { b & 15 } else { 0 };
    if [off_w, len_w, base_w, idx_w]
        .iter()
        .any(|w| !matches!(w, 0 | 4 | 8))
    {
        return None;
    }
    let mut pos = iloc.body + 6;
    let int = |pos: &mut u64, w: u8| -> Option<u64> {
        let v = match w {
            0 => 0,
            4 => u64::from(rd.be32(*pos)?),
            _ => rd.be64(*pos)?,
        };
        *pos += u64::from(w);
        Some(v)
    };
    let n = if version < 2 {
        pos += 2;
        u64::from(rd.be16(pos - 2)?)
    } else {
        pos += 4;
        u64::from(rd.be32(pos - 4)?)
    };
    let mut steps = 0u64;
    for _ in 0..n {
        if pos >= iloc.end || steps > 1_000_000 {
            return None;
        }
        let id = if version < 2 {
            pos += 2;
            u32::from(rd.be16(pos - 2)?)
        } else {
            pos += 4;
            rd.be32(pos - 4)?
        };
        let method = if version > 0 {
            pos += 2;
            rd.be16(pos - 2)? & 15
        } else {
            0
        };
        pos += 2; // data_reference_index
        let ty = types
            .binary_search_by_key(&id, |t| t.0)
            .ok()
            .and_then(|i| types.get(i))
            .map_or([0; 4], |t| t.1);
        let base = int(&mut pos, base_w)?;
        let extents = rd.be16(pos)?;
        pos += 2;
        for k in 0..extents {
            steps += 1;
            int(&mut pos, idx_w)?;
            let off = int(&mut pos, off_w)?;
            let len = int(&mut pos, len_w)?;
            if method != 0 {
                continue;
            }
            let start = base.checked_add(off)?;
            let end = start.checked_add(len)?;
            out.end = out.end.max(end);
            out.count += 1;
            if k != 0 || extents != 1 || len == 0 {
                continue;
            }
            // numa imagem, os comprimentos só provam o começo dela
            let mut proven = start;
            let good = match &ty {
                b"hvc1" | b"hev1" | b"avc1" => nal_chain(rd, start, end, nal),
                b"av01" => obu_chain(rd, start, end),
                b"jpeg" => rd.is(start, &[0xFF, 0xD8, 0xFF]),
                b"Exif" => {
                    let t = start + 4 + u64::from(rd.be32(start).unwrap_or(0));
                    let e = (t < end).then(|| tiff::exif(rd, t, end - t)).flatten();
                    out.when = e.as_ref().and_then(|(w, _)| *w).or(out.when);
                    proven = end;
                    e.is_some()
                }
                _ => continue,
            };
            if good {
                out.proven = out.proven.max(proven);
            } else {
                out.failed = true;
            }
        }
    }
    Some(out)
}

/// AV1: unidades com o próprio comprimento, uma atrás da outra até o fim exato do item.
fn obu_chain(rd: &Reader<'_>, mut pos: u64, end: u64) -> bool {
    for _ in 0..4096 {
        if pos == end {
            return true;
        }
        let Some(h) = rd.u8(pos) else { return false };
        // bits proibido e reservado zerados, tipo conhecido
        if h & 0x81 != 0 || !matches!(h >> 3 & 15, 1..=8 | 15) {
            return false;
        }
        pos += if h & 4 != 0 { 2 } else { 1 };
        if h & 2 == 0 {
            return pos <= end; // sem comprimento: vai até o fim
        }
        let mut len = 0u64;
        for i in 0..8 {
            let Some(b) = rd.u8(pos) else { return false };
            pos += 1;
            len |= u64::from(b & 127) << (7 * i);
            if b & 128 == 0 {
                break;
            }
        }
        pos = pos.saturating_add(len);
        if pos > end {
            return false;
        }
    }
    true
}

struct Chain {
    brand: [u8; 4],
    compat: Vec<[u8; 4]>,
    ftyp: bool,
    moov: Option<Bx>,
    meta: Option<Bx>,
    mdats: Vec<(u64, u64)>,
    /// Início do corpo do `mdat` sem tamanho.
    open_mdat: Option<u64>,
    moofs: Vec<(u64, u64)>,
    mfra: bool,
    /// Fim previsto pelo índice de segmentos.
    sidx_end: u64,
    /// Fim da última caixa inteira.
    end: u64,
    /// Último ponto conferido pela própria corrente: o fim, ou o início de um `mdat` final.
    proven: u64,
    /// Uma caixa passa do fim do conteúdo.
    overflow: bool,
}

fn chain(rd: &Reader<'_>) -> Chain {
    let mut c = Chain {
        brand: [0; 4],
        compat: Vec::new(),
        ftyp: false,
        moov: None,
        meta: None,
        mdats: Vec::new(),
        open_mdat: None,
        moofs: Vec::new(),
        mfra: false,
        sidx_end: 0,
        end: 0,
        proven: 0,
        overflow: false,
    };
    let mut pos = 0u64;
    for _ in 0..MAX_TOP {
        let Some(b) = bx(rd, pos) else { break };
        let known = TOP.contains(&&b.ty);
        if !known {
            // caixa de fabricante: aceita só se for pequena e legível
            let sane = b.ty.iter().all(u8::is_ascii_alphanumeric)
                && !b.open
                && b.end - b.start <= 64 << 20
                && rd.fits(b.start, b.end - b.start);
            if !sane || pos == 0 {
                break;
            }
        }
        if b.open {
            if &b.ty == b"mdat" {
                c.open_mdat = Some(b.body);
            }
            break;
        }
        if b.ty == *b"ftyp" && pos > 0 && c.ftyp {
            break; // começa outro arquivo
        }
        if b.end > rd.len() {
            if matches!(&b.ty, b"mdat" | b"moov") {
                c.overflow = true;
                if &b.ty == b"mdat" {
                    c.mdats.push((b.body, rd.len()));
                }
                c.end = rd.len();
            }
            break;
        }
        match &b.ty {
            b"ftyp" => {
                if b.end - b.start > 4096 {
                    break;
                }
                c.ftyp = true;
                c.brand = rd.get(b.body).unwrap_or_default();
                let mut p = b.body + 8;
                while p + 4 <= b.end && c.compat.len() < 64 {
                    c.compat.extend(rd.get(p));
                    p += 4;
                }
            }
            b"moov" if c.moov.is_none() => {
                if children(rd, b.body, b.end).is_empty() {
                    break;
                }
                c.moov = Some(b);
            }
            // um segundo moov só aparece se for outro arquivo
            b"moov" => break,
            b"meta" if c.meta.is_none() => c.meta = Some(b),
            b"mdat" => {
                if c.mdats.len() < 100_000 {
                    c.mdats.push((b.body, b.end));
                }
            }
            b"moof" => c.moofs.push((b.start, b.end)),
            b"mfra" => c.mfra = true,
            b"sidx" if c.sidx_end == 0 => c.sidx_end = segment_index(rd, &b).unwrap_or(0),
            _ => {}
        }
        pos = b.end;
        c.end = pos;
        c.proven = if &b.ty == b"mdat" { b.start } else { pos };
    }
    c
}

/// Soma dos segmentos apontados por um `sidx`.
fn segment_index(rd: &Reader<'_>, b: &Bx) -> Option<u64> {
    let v = rd.u8(b.body)?;
    let mut p = b.body + 12;
    let first = if v == 0 {
        p += 8;
        u64::from(rd.be32(p - 4)?)
    } else {
        p += 16;
        rd.be64(p - 8)?
    };
    let n = u64::from(rd.be16(p + 2)?);
    p += 4;
    let mut sum = b.end.checked_add(first)?;
    for i in 0..n {
        sum = sum.checked_add(u64::from(rd.be32(p + i * 12)? & 0x7FFF_FFFF))?;
    }
    Some(sum)
}

pub(crate) fn examine(rd: &Reader<'_>) -> Option<Found> {
    let mut c = chain(rd);
    let has = |b: &[&[u8; 4]]| b.contains(&&c.brand) || c.compat.iter().any(|x| b.contains(&x));
    let still = c.ftyp
        && c.meta.is_some()
        && c.moov.is_none()
        && has(&[
            b"heic", b"heix", b"hevc", b"heim", b"heis", b"mif1", b"msf1", b"avif", b"avis",
            b"mif2",
        ]);
    if still {
        return image(rd, &c, has(&[b"avif", b"avis"]));
    }
    let movie = c.moov.as_ref().and_then(|m| movie(rd, m));
    if c.mdats.is_empty() && c.open_mdat.is_none() {
        // sem mídia nenhuma: só um começo com moov íntegro interessa
        movie.as_ref()?;
    }
    if !c.ftyp && movie.is_none() {
        return None;
    }
    let media = |start: u64, end: u64| {
        end >= start && c.mdats.iter().any(|&(a, b)| start >= a && end <= b)
            || c.open_mdat.is_some_and(|a| start >= a && end <= rd.len())
    };
    let mut probe = Samples::default();
    let mut tables_ok = true;
    if let Some(m) = &movie {
        tables_ok = !m.broken;
        for t in &m.tracks {
            match t.stco {
                Some((_, 0, _)) => continue,
                None => {
                    tables_ok = false;
                    continue;
                }
                _ => {}
            }
            match samples(rd, t, &media) {
                Some(s) => {
                    probe.end = probe.end.max(s.end);
                    probe.outside += s.outside;
                    probe.checked += s.checked;
                    probe.failed += s.failed;
                    probe.proven = probe.proven.max(s.proven);
                }
                None => tables_ok = false,
            }
        }
    }
    if let Some(m) = &movie {
        let n = c.moofs.len() as u64;
        for i in 0..n.min(PROBES) {
            let k = i * (n - 1) / (n.min(PROBES) - 1).max(1);
            if let Some(&moof) = c.moofs.get(k as usize) {
                tables_ok &= fragment(rd, m, moof, &media, &mut probe).is_some();
            }
        }
    }
    if c.open_mdat.is_some() {
        // `mdat` até o fim: o índice diz onde termina o último quadro
        if movie.is_some() && probe.end > c.end && probe.end <= rd.len() {
            c.end = probe.end;
        } else {
            c.overflow = true;
        }
    }
    let size = c.end;
    let tracks = movie.as_ref().map(|m| m.tracks.as_slice()).unwrap_or(&[]);
    let video = tracks.iter().any(|t| &t.handler == b"vide");
    let audio = tracks.iter().any(|t| &t.handler == b"soun");
    let (ext, format, category) = match &c.brand {
        b"crx " => ("cr3", "Foto RAW Canon CR3", Category::Image),
        b"qt  " => ("mov", "Vídeo QuickTime", Category::Video),
        b"M4B " | b"m4b " => ("m4b", "Audiolivro MPEG-4", Category::Audio),
        b"M4A " => ("m4a", "Áudio MPEG-4", Category::Audio),
        _ if audio && !video => ("m4a", "Áudio MPEG-4", Category::Audio),
        b"M4V " | b"M4VH" | b"M4VP" => ("m4v", "Vídeo MPEG-4", Category::Video),
        [b'3', b'g', b'2', _] => ("3g2", "Vídeo 3GPP2", Category::Video),
        [b'3', b'g', ..] => ("3gp", "Vídeo 3GPP", Category::Video),
        _ if !c.ftyp => ("mov", "Vídeo QuickTime", Category::Video),
        _ => ("mp4", "Vídeo MP4", Category::Video),
    };
    let zeros = c
        .mdats
        .iter()
        .max_by_key(|(a, b)| b - a)
        .map_or(0, |&(a, b)| rd.zero_percent(a, b));
    if zeros == 100 && size > 64 * 1024 {
        return None;
    }
    let usable = movie
        .as_ref()
        .is_some_and(|m| !m.tracks.is_empty() || m.compressed);
    let whole = usable
        && !c.overflow
        && (!c.mdats.is_empty() || c.open_mdat.is_some())
        && tables_ok
        && probe.outside == 0
        && probe.failed == 0
        // sem quadros que se possam conferir, muito zero indica buraco; com eles, não:
        // codificadores de taxa fixa preenchem com zeros
        && (probe.checked > 0 || zeros < 25);
    // o índice de segmentos promete mais do que há
    let short = !c.moofs.is_empty() && !c.mfra && c.sidx_end > size;
    let quality = if !whole || short {
        Quality::Partial
    } else if c.ftyp
        && (c.moofs.is_empty() || c.mfra || c.sidx_end == size)
        && size - c.proven.max(probe.proven).min(size) <= size / 8
    {
        Quality::Complete
    } else {
        // QuickTime sem ftyp, fragmentos em que nada diz que o último era mesmo o último, ou
        // índice no começo e mídia que não temos como conferir até o fim
        Quality::Declared
    };
    if size < 256 || quality == Quality::Partial && size < 4096 {
        return None;
    }
    let mut f = found(ext, format, category, size, quality);
    if let Some(m) = movie {
        f.dimensions = m
            .exif_dims
            .filter(|_| ext == "cr3")
            .or_else(|| {
                m.tracks
                    .iter()
                    .filter(|t| &t.handler == b"vide" && &t.codec != b"jpeg")
                    .find_map(|t| t.dims)
            })
            .filter(|_| category != Category::Audio);
        f.title = m.title;
        f.set_date(m.taken.or(m.when));
    }
    Some(f)
}

fn image(rd: &Reader<'_>, c: &Chain, avif: bool) -> Option<Found> {
    let it = items(rd, c.meta.as_ref()?)?;
    if it.count == 0 {
        return None;
    }
    let (ext, format) = if avif {
        ("avif", "Imagem AVIF")
    } else {
        ("heic", "Imagem HEIC")
    };
    let mut size = c.end;
    let mut quality = Quality::Complete;
    if c.open_mdat.is_some() && it.end > size && it.end <= rd.len() {
        size = it.end;
    }
    if c.overflow || it.failed || it.end > size || c.mdats.is_empty() && c.open_mdat.is_none() {
        quality = Quality::Partial;
    } else if it.end - it.proven > size / 8 {
        quality = Quality::Declared;
    }
    if let Some(&(a, b)) = c.mdats.iter().max_by_key(|(a, b)| b - a) {
        match rd.zero_percent(a, b) {
            100 => return None,
            25.. => quality = Quality::Partial,
            _ => {}
        }
    }
    if size < 128 || quality == Quality::Partial && size < 2048 {
        return None;
    }
    let mut f = found(ext, format, Category::Image, size, quality);
    f.dimensions = it.dims;
    f.set_date(it.when);
    Some(f)
}
