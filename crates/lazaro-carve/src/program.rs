//! Programas e formatos do sistema: EXE/DLL/SYS, SQLite, atalhos e fontes.

use lazaro_core::LeBytes;

use crate::stream::Reader;
use crate::{Category, Found, Quality, archive, found, util};

// ---------------------------------------------------------------- PE

pub(crate) fn is_pe_head(h: &[u8]) -> bool {
    if !h.starts_with(b"MZ") {
        return false;
    }
    let Ok(pe) = h.u32_at(0x3C).map(|v| v as usize) else {
        return false;
    };
    if (3801..1 << 20).contains(&pe) {
        // cabeçalho fora do alcance: vale o aviso padrão do DOS, e `pe` confere o resto
        return util::find(h.get(..256).unwrap_or(&[]), b"This program ").is_some();
    }
    (0x40..=3800).contains(&pe)
        && h.get(pe..pe + 4) == Some(b"PE\0\0")
        && h.u16_at(pe + 6).is_ok_and(|n| (1..=96).contains(&n))
        && h.u16_at(pe + 20).is_ok_and(|n| (96..=1024).contains(&n))
        && matches!(h.u16_at(pe + 24), Ok(0x10B | 0x20B))
}

struct Section {
    va: u32,
    vsize: u32,
    raw: u32,
    len: u32,
}

fn rva(sections: &[Section], v: u32) -> Option<u64> {
    let s = sections
        .iter()
        .find(|s| v >= s.va && v - s.va < s.len.max(s.vsize))?;
    Some(u64::from(s.raw) + u64::from(v - s.va))
}

pub(crate) fn pe(rd: &Reader<'_>) -> Option<Found> {
    let pe = u64::from(rd.le32(0x3C)?);
    let count = u64::from(rd.le16(pe + 6)?);
    if !rd.is(pe, b"PE\0\0") || !(1..=96).contains(&count) {
        return None;
    }
    let (sym, syms) = (u64::from(rd.le32(pe + 12)?), u64::from(rd.le32(pe + 16)?));
    let opt = pe + 24;
    let opt_size = u64::from(rd.le16(pe + 20)?);
    let traits = rd.le16(pe + 22)?;
    let dirs = match rd.le16(opt)? {
        0x10B => opt + 96,
        0x20B => opt + 112,
        _ => return None,
    };
    let ndirs = rd.le32(dirs - 4)?;
    let headers = u64::from(rd.le32(opt + 60)?);
    let checksum = rd.le32(opt + 64)?;
    let subsystem = rd.le16(opt + 68)?;

    let mut end = headers.max(opt + opt_size + count * 40);
    let mut sections = Vec::new();
    for i in 0..count {
        let s = opt + opt_size + i * 40;
        let (vsize, va) = (rd.le32(s + 8)?, rd.le32(s + 12)?);
        let (len, raw) = (rd.le32(s + 16)?, rd.le32(s + 20)?);
        if raw != 0 && len != 0 {
            end = end.max(u64::from(raw) + u64::from(len));
        }
        sections.push(Section {
            va,
            vsize,
            raw,
            len,
        });
    }
    if !(512..=1 << 32).contains(&end) {
        return None;
    }
    let dir = |i: u32| -> Option<(u32, u32)> {
        if i >= ndirs || dirs + u64::from(i) * 8 + 8 > opt + opt_size {
            return None;
        }
        let d = dirs + u64::from(i) * 8;
        Some((rd.le32(d)?, rd.le32(d + 4)?))
    };
    if end <= rd.len() {
        end = overlay(rd, end, dir(4), sym, syms);
    }

    let driver = subsystem == 1 && traits & 0x2000 == 0;
    let (ext, format) = if driver {
        ("sys", "Driver do Windows")
    } else if traits & 0x2000 != 0 {
        ("dll", "Biblioteca do Windows (DLL)")
    } else if matches!(subsystem, 10..=13) {
        ("efi", "Programa EFI")
    } else {
        ("exe", "Programa do Windows")
    };
    let fits = end <= rd.len();
    let mut size = end.min(rd.len());
    if rd.zero_percent(headers.min(4096), size) > 95 {
        return None;
    }
    let mut quality = if fits {
        Quality::Declared
    } else {
        Quality::Partial
    };
    if fits && checksum != 0 {
        if let Some(sum) = pe_sum(rd, opt + 64, size) {
            // a soma guarda também o tamanho do arquivo: zeros a mais no fim aparecem aqui
            let real = u64::from(checksum).saturating_sub(sum.into());
            if real >= size
                && real - size <= 64 * 1024
                && rd
                    .vec(size, real - size)
                    .is_some_and(|v| v.iter().all(|&b| b == 0))
            {
                size = real;
                quality = Quality::Complete;
            }
        }
    }
    let mut f = found(ext, format, Category::Program, size, quality);
    f.title = dir(2)
        .filter(|d| d.0 != 0)
        .and_then(|(v, _)| version_name(rd, &sections, rva(&sections, v)?));
    Some(f)
}

/// O que vem depois das seções: assinatura digital, símbolos ou um pacote de instalador.
fn overlay(rd: &Reader<'_>, end: u64, cert: Option<(u32, u32)>, sym: u64, syms: u64) -> u64 {
    if let Some((off, len)) = cert {
        let (off, len) = (u64::from(off), u64::from(len));
        // a assinatura fica sempre no fim, depois de qualquer pacote
        let sane = off >= end
            && len >= 8
            && rd.fits(off, len)
            && matches!(rd.le16(off + 4), Some(0x0100 | 0x0200))
            && rd
                .le32(off)
                .is_some_and(|n| n >= 8 && u64::from(n) <= len + 8);
        if sane {
            return off + len;
        }
    }
    let mut end = end;
    // tabela de símbolos COFF (MinGW, Go) e a de textos logo depois
    if syms > 0 && sym > 0 {
        let strings = sym + syms * 18;
        if strings + 4 >= end && strings < end + (256 << 20) {
            if let Some(n) = rd.le32(strings).map(u64::from) {
                if (4..256 << 20).contains(&n) && rd.fits(strings, n) {
                    end = end.max(strings + n);
                }
            }
        }
    }
    package(rd, end).unwrap_or(end)
}

/// Pacote grudado no fim do executável (NSIS, RAR, 7z, ZIP, CAB).
fn package(rd: &Reader<'_>, end: u64) -> Option<u64> {
    // NSIS: marca, e o tamanho de tudo que vem depois
    for at in [end, end.div_ceil(512) * 512] {
        if rd.is(at + 4, b"\xEF\xBE\xAD\xDENullsoftInst") {
            let n = u64::from(rd.le32(at + 24)?);
            return (n > 28 && rd.fits(at, n)).then_some(at + n);
        }
    }
    // PyInstaller: a marca final guarda o tamanho do pacote
    if matches!(rd.get::<2>(end)?, [0x78, 0x01 | 0x5E | 0x9C | 0xDA]) {
        if let Some(e) = pyinstaller(rd, end) {
            return Some(e);
        }
    }
    let sub = crate::stream::SubStream::new(rd.stream(), end);
    let r = Reader::new(&sub);
    let h = r.get::<8>(0)?;
    let f = if h.starts_with(&archive::RAR5) {
        archive::rar5(&r)
    } else if h.starts_with(&archive::RAR4) {
        archive::rar4(&r)
    } else if h.starts_with(&archive::SEVENZ) {
        archive::sevenz(&r)
    } else if h.starts_with(b"PK\x03\x04") {
        crate::zip::examine(&r)
    } else if h.starts_with(b"MSCF") {
        archive::cab(&r)
    } else {
        None
    }?;
    Some(end + f.size)
}

fn pyinstaller(rd: &Reader<'_>, start: u64) -> Option<u64> {
    const MARK: &[u8] = b"MEI\x0C\x0B\x0A\x0B\x0E";
    const MAX: u64 = 512 << 20;
    let mut buf = vec![0u8; 256 * 1024];
    let mut pos = start;
    while pos - start < MAX {
        let n = rd.read_direct(pos, &mut buf);
        let b = buf.get(..n)?;
        let mut from = 0usize;
        while let Some(i) = util::find(b.get(from..)?, MARK) {
            let at = pos + (from + i) as u64;
            let end = start + u64::from(rd.be32(at + 8)?);
            // a marca tem 24 ou 88 bytes, conforme a versão
            if end > at && end - at <= 96 && end <= rd.len() {
                return Some(end);
            }
            from += i + MARK.len();
        }
        if n < buf.len() {
            return None;
        }
        pos += n as u64 - 7;
    }
    None
}

/// Soma do PE: palavras de 16 bits com vai-um. O campo do cabeçalho é ela mais o tamanho.
fn pe_sum(rd: &Reader<'_>, field: u64, size: u64) -> Option<u32> {
    if size > 2 << 30 {
        return None;
    }
    let mut buf = vec![0u8; 64 * 1024];
    let mut sum = 0u64;
    let mut pos = 0u64;
    while pos < size {
        let want = usize::try_from(size - pos).ok()?.min(buf.len());
        let b = buf.get_mut(..want)?;
        if rd.read_direct(pos, b) != want {
            return None;
        }
        // o próprio campo conta como zero
        for k in 0..4 {
            if let Some(x) = (field + k)
                .checked_sub(pos)
                .and_then(|i| usize::try_from(i).ok())
                .and_then(|i| b.get_mut(i))
            {
                *x = 0;
            }
        }
        let mut it = b.chunks_exact(2);
        for w in it.by_ref() {
            sum += <[u8; 2]>::try_from(w).map_or(0, |w| u64::from(u16::from_le_bytes(w)));
        }
        if let [x] = it.remainder() {
            sum += u64::from(*x);
        }
        pos += want as u64;
    }
    while sum >> 16 != 0 {
        sum = (sum & 0xFFFF) + (sum >> 16);
    }
    u32::try_from(sum).ok()
}

/// Nome original do arquivo no recurso de versão.
fn version_name(rd: &Reader<'_>, sections: &[Section], root: u64) -> Option<String> {
    let entry = |dir: u64, id: Option<u32>| -> Option<u32> {
        let n = u64::from(rd.le16(dir + 12)?) + u64::from(rd.le16(dir + 14)?);
        (0..n.min(512))
            .map(|i| dir + 16 + i * 8)
            .find(|&e| id.is_none() || rd.le32(e) == id)
            .and_then(|e| rd.le32(e + 4))
    };
    let sub = |v: u32| (v & 0x8000_0000 != 0).then(|| root + u64::from(v & 0x7FFF_FFFF));
    let a = sub(entry(root, Some(16))?)?;
    let b = sub(entry(a, None)?)?;
    let leaf = root + u64::from(entry(b, None)?);
    let at = rva(sections, rd.le32(leaf)?)?;
    let v = rd.vec(at, u64::from(rd.le32(leaf + 4)?).min(16 * 1024))?;
    let value = |key: &str| -> Option<String> {
        let k: Vec<u8> = key.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let i = util::find(&v, &k)? + k.len();
        // o valor começa depois do terminador, alinhado em 4
        let start = (i + 2).div_ceil(4) * 4;
        let s = util::utf16(v.get(start..(start + 400).min(v.len()))?, false);
        util::title(&s)
    };
    let name = value("OriginalFilename").or_else(|| value("FileDescription"))?;
    let cut = name
        .len()
        .checked_sub(4)
        .filter(|&n| name.is_char_boundary(n));
    match cut.and_then(|n| name.split_at_checked(n)) {
        Some((base, ext)) if ext.eq_ignore_ascii_case(".mui") => util::title(base),
        _ => Some(name),
    }
}

// ---------------------------------------------------------------- SQLite

pub(crate) fn sqlite(rd: &Reader<'_>) -> Option<Found> {
    if !rd.is(0, b"SQLite format 3\0") {
        return None;
    }
    let page = match rd.be16(16)? {
        1 => 65_536u64,
        n if n >= 512 && n.is_power_of_two() => n.into(),
        _ => return None,
    };
    // frações fixas e tipo da página raiz
    if rd.get::<3>(21)? != [64, 32, 32] || !matches!(rd.u8(100)?, 5 | 13) {
        return None;
    }
    let pages = u64::from(rd.be32(28)?);
    if pages == 0 {
        return None; // versões antigas não gravavam a contagem
    }
    let size = pages * page;
    if rd.zero_percent(page, size) > 95 && pages > 4 {
        return None;
    }
    let fits = size <= rd.len();
    let quality = if fits {
        Quality::Declared
    } else {
        Quality::Partial
    };
    Some(found(
        "sqlite",
        "Banco de dados SQLite",
        Category::Other,
        size.min(rd.len()),
        quality,
    ))
}

// ---------------------------------------------------------------- LNK

pub(crate) const LNK: [u8; 20] = [
    0x4C, 0, 0, 0, 0x01, 0x14, 0x02, 0, 0, 0, 0, 0, 0xC0, 0, 0, 0, 0, 0, 0, 0x46,
];

/// Atalho do Windows: cada parte opcional traz o próprio tamanho.
pub(crate) fn lnk(rd: &Reader<'_>) -> Option<Found> {
    let flags = rd.le32(20)?;
    let mut pos = 76u64;
    if flags & 1 != 0 {
        pos += 2 + u64::from(rd.le16(pos)?);
    }
    if flags & 2 != 0 {
        let n = u64::from(rd.le32(pos)?);
        if !(28..1 << 20).contains(&n) {
            return None;
        }
        pos += n;
    }
    let width = if flags & 0x80 != 0 { 2 } else { 1 };
    for bit in [4u32, 8, 0x10, 0x20, 0x40] {
        if flags & bit != 0 {
            pos += 2 + u64::from(rd.le16(pos)?) * width;
        }
    }
    let mut closed = false;
    for _ in 0..64 {
        let Some(n) = rd.le32(pos).map(u64::from) else {
            break;
        };
        if n < 4 {
            pos += 4;
            closed = true;
            break;
        }
        // todo bloco extra tem assinatura A00000xx
        if !(8..1 << 20).contains(&n) || rd.le32(pos + 4).is_none_or(|s| s >> 8 != 0xA0_0000) {
            break;
        }
        pos += n;
    }
    if pos > rd.len() {
        return None;
    }
    let quality = if closed {
        Quality::Complete
    } else {
        Quality::Partial
    };
    Some(found(
        "lnk",
        "Atalho do Windows",
        Category::Other,
        pos,
        quality,
    ))
}

// ---------------------------------------------------------------- Fontes

pub(crate) fn is_font_head(h: &[u8]) -> bool {
    match h.get(..4) {
        Some(b"ttcf") => {
            matches!(h.get(4..8), Some([0, 1 | 2, 0, 0]))
                && matches!(h.get(8..11), Some([0, 0, 0]))
                && h.get(11).is_some_and(|n| (1..=128).contains(n))
        }
        Some(b"\0\x01\0\0" | b"OTTO" | b"true") => {
            // quantidade de tabelas e a faixa de busca, que depende só dela
            let Some(&[a, b, c, d]) = h.get(4..8).and_then(|s| s.first_chunk::<4>()) else {
                return false;
            };
            let n = u16::from_be_bytes([a, b]);
            let range = u16::from_be_bytes([c, d]);
            (4..=64).contains(&n)
                && (range == 16 << n.ilog2() || h.get(12..16).is_some_and(tag_ok))
                && h.get(12..16).is_some_and(tag_ok)
                && h.get(28..32).is_some_and(tag_ok)
        }
        _ => false,
    }
}

fn tag_ok(t: &[u8]) -> bool {
    t.iter().all(|c| (0x20..0x7F).contains(c))
}

#[derive(Default)]
struct Font {
    end: u64,
    tables: u32,
    bad: u32,
    missing: bool,
    /// Bytes já somados: diretórios hostis podem apontar mil vezes para o mesmo lugar.
    summed: u64,
    title: Option<String>,
}

const MAX_SUMMED: u64 = 512 << 20;

fn font_dir(rd: &Reader<'_>, at: u64, f: &mut Font, done: &mut Vec<u64>) -> Option<()> {
    let n = u64::from(rd.be16(at + 4)?);
    if n == 0 || n > 64 {
        return None;
    }
    f.end = f.end.max(at + 12 + n * 16);
    for i in 0..n {
        let e = at + 12 + i * 16;
        let tag = rd.get::<4>(e)?;
        if !tag_ok(&tag) {
            return None;
        }
        let (want, off, len) = (
            rd.be32(e + 4)?,
            u64::from(rd.be32(e + 8)?),
            u64::from(rd.be32(e + 12)?),
        );
        if off < 12 && len > 0 {
            return None;
        }
        if !rd.fits(off, len) {
            f.missing = true;
            continue;
        }
        f.end = f.end.max(off + len);
        // coleções repetem tabelas entre as fontes
        if done.contains(&off) {
            continue;
        }
        done.push(off);
        f.tables += 1;
        f.summed = f.summed.saturating_add(len);
        if f.summed > MAX_SUMMED {
            f.missing = true;
            return Some(());
        }
        if table_sum(rd, off, len, &tag == b"head") != Some(want) {
            f.bad += 1;
        }
        if &tag == b"name" && f.title.is_none() {
            f.title = font_name(rd, off, len);
        }
    }
    Some(())
}

/// Soma de palavras big-endian; em `head`, o campo de ajuste conta como zero.
fn table_sum(rd: &Reader<'_>, off: u64, len: u64, head: bool) -> Option<u32> {
    let mut q = rd.seq(off);
    let mut sum = 0u32;
    let mut left = len;
    while left > 0 {
        let mut w = [0u8; 4];
        for b in w.iter_mut().take(left.min(4) as usize) {
            *b = q.next()?;
        }
        if !(head && len - left == 8) {
            sum = sum.wrapping_add(u32::from_be_bytes(w));
        }
        left = left.saturating_sub(4);
    }
    Some(sum)
}

fn font_name(rd: &Reader<'_>, off: u64, len: u64) -> Option<String> {
    let n = u64::from(rd.be16(off + 2)?);
    let base = off + u64::from(rd.be16(off + 4)?);
    let mut best = None;
    for i in 0..n.min(512) {
        let r = off + 6 + i * 12;
        if r + 12 > off + len || rd.be16(r + 6)? != 4 {
            continue;
        }
        let (plat, lang) = (rd.be16(r)?, rd.be16(r + 4)?);
        let size = u64::from(rd.be16(r + 8)?).min(256);
        let text = rd.vec(base + u64::from(rd.be16(r + 10)?), size)?;
        let t = if plat == 1 {
            util::title(&util::latin1(&text))
        } else {
            util::title(&util::utf16(&text, true))
        };
        if best.is_none() || plat == 3 && lang == 0x409 {
            best = t.or(best);
        }
    }
    best
}

pub(crate) fn font(rd: &Reader<'_>) -> Option<Found> {
    let mut f = Font::default();
    let mut done = Vec::new();
    let kind = rd.get::<4>(0)?;
    if &kind == b"ttcf" {
        let n = u64::from(rd.be32(8)?);
        f.end = 12 + n * 4;
        for i in 0..n.min(128) {
            font_dir(rd, rd.be32(12 + i * 4)?.into(), &mut f, &mut done)?;
        }
        if rd.be16(4)? == 2 && rd.is(12 + n * 4, b"DSIG") {
            let len = u64::from(rd.be32(16 + n * 4)?);
            let off = u64::from(rd.be32(20 + n * 4)?);
            if rd.fits(off, len) {
                f.end = f.end.max(off + len);
            }
        }
    } else {
        font_dir(rd, 0, &mut f, &mut done)?;
    }
    if f.tables < 4 || f.end < 512 || f.bad == f.tables {
        return None;
    }
    // as tabelas são completadas até múltiplo de 4
    let pad = f.end.div_ceil(4) * 4;
    if rd
        .vec(f.end, pad - f.end)
        .is_some_and(|v| v.iter().all(|&b| b == 0))
    {
        f.end = pad;
    }
    let (ext, format) = match &kind {
        b"ttcf" => ("ttc", "Coleção de fontes TrueType"),
        b"OTTO" => ("otf", "Fonte OpenType"),
        _ => ("ttf", "Fonte TrueType"),
    };
    let quality = if f.missing || f.bad * 2 > f.tables {
        Quality::Partial
    } else if f.bad == 0 {
        Quality::Complete
    } else {
        Quality::Declared
    };
    let mut r = found(ext, format, Category::Other, f.end, quality);
    r.title = f.title;
    Some(r)
}
