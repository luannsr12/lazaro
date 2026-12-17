//! Imagens de mapa de bits: PNG, GIF, BMP, ICO/CUR e PSD.

use crate::check::{Crc32, crc32_seq};
use crate::inflate::inflate;
use crate::stream::Reader;
use crate::{Category, Found, Quality, found, tiff, util};

pub(crate) const PNG_SIG: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

/// PNG: cada bloco traz tamanho, tipo e CRC-32; termina no `IEND`.
pub(crate) fn png(rd: &Reader<'_>) -> Option<Found> {
    if !rd.is(0, &PNG_SIG) || rd.be32(8)? != 13 || !rd.is(12, b"IHDR") {
        return None;
    }
    let dims = (rd.be32(16)?, rd.be32(20)?);
    let [depth, color, comp, filter, lace] = rd.get::<5>(24)?;
    if dims.0 == 0
        || dims.1 == 0
        || !matches!(depth, 1 | 2 | 4 | 8 | 16)
        || !matches!(color, 0 | 2 | 3 | 4 | 6)
        || comp != 0
        || filter != 0
        || lace > 1
    {
        return None;
    }
    let mut f = found("png", "Imagem PNG", Category::Image, 8, Quality::Partial);
    f.dimensions = Some(dims);
    let mut pos = 8u64;
    let mut taken = false;
    let mut idat = 0u64;
    let mut bad_crc = false;
    while let (Some(len), Some(ty)) = (rd.be32(pos), rd.get::<4>(pos + 4)) {
        let len = u64::from(len);
        if len > 0x7FFF_FFFF || !ty.iter().all(u8::is_ascii_alphabetic) {
            break;
        }
        let end = pos + 12 + len;
        if end > rd.len() {
            break;
        }
        let mut q = rd.seq(pos + 4);
        let mut c = Crc32::new();
        let ok = crc32_seq(&mut q, 4 + len, &mut c).is_some()
            && q.array().map(u32::from_be_bytes) == Some(c.finish());
        if !ok {
            // Se o bloco seguinte está no lugar, o estrago é só no miolo deste.
            let next_ok = rd.get::<8>(end).is_some_and(|[a, _, _, _, t @ ..]| {
                a < 0x80 && t.iter().all(u8::is_ascii_alphabetic)
            });
            if !next_ok && &ty != b"IEND" {
                if &ty == b"IDAT" {
                    idat += len;
                    f.size = end;
                }
                break;
            }
            bad_crc = true;
        }
        match &ty {
            b"IDAT" => idat += len,
            // a data da foto (eXIf) vale mais que a da última gravação, em qualquer ordem
            b"tIME" if len == 7 && !taken => {
                if let Some([y1, y0, mo, d, h, mi, s]) = rd.get::<7>(pos + 8) {
                    let t = util::civil(
                        u32::from(u16::from_be_bytes([y1, y0])),
                        mo.into(),
                        d.into(),
                        h.into(),
                        mi.into(),
                        s.into(),
                    );
                    f.set_date(t.map(util::Stamp::utc));
                }
            }
            b"tEXt" if len < 4096 && rd.is(pos + 8, b"Title\0") => {
                f.title = rd
                    .vec(pos + 14, len - 6)
                    .and_then(|v| util::title(&util::latin1(&v)));
            }
            b"eXIf" => {
                if let Some((Some(t), _)) = tiff::exif(rd, pos + 8, len) {
                    f.set_date(Some(t));
                    taken = true;
                }
            }
            b"IEND" => {
                f.size = end;
                if len != 0 || idat == 0 {
                    return None;
                }
                if !bad_crc {
                    f.quality = Quality::Complete;
                }
                return Some(f);
            }
            _ => {}
        }
        pos = end;
        f.size = end;
    }
    (idat > 0 && f.size >= 1024).then_some(f)
}

/// GIF: blocos de extensão e imagem, cada um com sub-blocos, até o `3B`.
pub(crate) fn gif(rd: &Reader<'_>) -> Option<Found> {
    if !rd.is(0, b"GIF87a") && !rd.is(0, b"GIF89a") {
        return None;
    }
    let dims = (u32::from(rd.le16(6)?), u32::from(rd.le16(8)?));
    let flags = rd.u8(10)?;
    let mut f = found("gif", "Imagem GIF", Category::Image, 0, Quality::Partial);
    f.dimensions = (dims.0 > 0 && dims.1 > 0).then_some(dims);
    let mut pos = 13 + color_table(flags);
    let mut images = 0u32;
    let mut q = rd.seq(pos);
    while let Some(b) = q.next() {
        match b {
            0x3B => {
                if images == 0 {
                    return None;
                }
                f.size = q.position();
                f.quality = Quality::Complete;
                return Some(f);
            }
            0x21 => {
                let label = q.next()?;
                if !matches!(label, 0x01 | 0xF9 | 0xFE | 0xFF | 0xCE) {
                    break;
                }
                if sub_blocks(&mut q).is_none() {
                    break;
                }
            }
            0x2C => {
                let Some([_, _, _, _, w0, w1, h0, h1, fl]) = q.array::<9>() else {
                    break;
                };
                if (w0 | w1) == 0 || (h0 | h1) == 0 || fl & 0x18 != 0 {
                    break;
                }
                let start = q.position() + color_table(fl);
                q = rd.seq(start);
                match q.next() {
                    Some(2..=11) => {}
                    _ => break,
                }
                let ok = sub_blocks(&mut q);
                if let Some(n) = ok {
                    if n > 0 {
                        images += 1;
                    }
                } else {
                    // a imagem corrente foi cortada: ainda dá para abrir o que veio
                    images += 1;
                    pos = q.position().min(rd.len());
                    break;
                }
            }
            _ => break,
        }
        pos = q.position();
    }
    f.size = pos;
    (images > 0 && pos >= 1024 && rd.zero_percent(13, pos) < 50).then_some(f)
}

fn color_table(flags: u8) -> u64 {
    if flags & 0x80 != 0 {
        3 << ((flags & 7) + 1)
    } else {
        0
    }
}

/// Passa pelos sub-blocos até o de tamanho zero. Devolve quantos bytes de dados havia.
fn sub_blocks(q: &mut crate::stream::Seq<'_>) -> Option<u64> {
    let mut total = 0u64;
    loop {
        let n = usize::from(q.next()?);
        if n == 0 {
            return Some(total);
        }
        total += n as u64;
        let mut left = n;
        while left > 0 {
            let have = q.chunk().len().min(left);
            if have == 0 {
                return None;
            }
            q.consume(have);
            left -= have;
        }
    }
}

struct Dib {
    w: u32,
    h: u32,
    /// Cabeçalho + paleta + pixels, quando dá para calcular.
    size: u64,
    /// Cabeçalho + máscaras + paleta.
    head: u64,
    compressed: bool,
}

/// Cabeçalho DIB em `off`. `icon`: a altura conta a máscara junto.
fn dib(rd: &Reader<'_>, off: u64, icon: bool) -> Option<Dib> {
    let hs = rd.le32(off)?;
    let (w, h, planes, bpp, comp, declared, colors) = match hs {
        12 => (
            i32::from(rd.le16(off + 4)?),
            i32::from(rd.le16(off + 6)?),
            rd.le16(off + 8)?,
            rd.le16(off + 10)?,
            0,
            0,
            0,
        ),
        40 | 52 | 56 | 64 | 108 | 124 => (
            rd.le32(off + 4)? as i32,
            rd.le32(off + 8)? as i32,
            rd.le16(off + 12)?,
            rd.le16(off + 14)?,
            rd.le32(off + 16)?,
            rd.le32(off + 20)?,
            rd.le32(off + 32)?,
        ),
        _ => return None,
    };
    if planes > 1 || (planes == 0 && !icon) || w <= 0 || h == 0 || h == i32::MIN {
        return None;
    }
    if !matches!(bpp, 1 | 2 | 4 | 8 | 16 | 24 | 32) || comp > 6 || w > 1 << 20 || h.abs() > 1 << 20
    {
        return None;
    }
    let (w, mut h) = (w as u32, h.unsigned_abs());
    if colors > 256 && bpp <= 8 {
        return None;
    }
    if icon {
        h /= 2;
    }
    let pal_entry = if hs == 12 { 3 } else { 4 };
    let pal = if bpp <= 8 {
        u64::from(if colors == 0 { 1 << bpp } else { colors }) * pal_entry
    } else {
        u64::from(colors.min(256)) * pal_entry
    };
    let masks = match (hs, comp) {
        (40, 3) => 12,
        (40, 6) => 16,
        _ => 0,
    };
    let head = u64::from(hs) + masks + pal;
    let row = |bits: u64| (u64::from(w) * bits).div_ceil(32) * 4;
    let compressed = matches!(comp, 1 | 2 | 4 | 5);
    let body = if compressed {
        u64::from(declared)
    } else {
        row(u64::from(bpp)) * u64::from(h) + if icon { row(1) * u64::from(h) } else { 0 }
    };
    Some(Dib {
        w,
        h,
        size: head + body,
        head,
        compressed,
    })
}

pub(crate) fn is_bmp_head(h: &[u8]) -> bool {
    use lazaro_core::LeBytes;
    h.starts_with(b"BM")
        && h.u32_at(6) == Ok(0)
        && matches!(h.u32_at(14), Ok(12 | 40 | 52 | 56 | 64 | 108 | 124))
        && h.u32_at(10).is_ok_and(|o| (26..=4096).contains(&o))
}

pub(crate) fn bmp(rd: &Reader<'_>) -> Option<Found> {
    let declared = u64::from(rd.le32(2)?);
    let offset = u64::from(rd.le32(10)?);
    let d = dib(rd, 14, false)?;
    let pixels = d.size - d.head;
    // O cabeçalho nem sempre conta a paleta inteira; o que vale é onde os pixels começam.
    if offset < 26 || pixels == 0 || offset + 1024 < 14 + d.head.min(1024) {
        return None;
    }
    let computed = offset + pixels;
    // o cabeçalho V5 pode trazer um perfil ICC no fim
    let slack = if rd.le32(14)? == 124 { 4 << 20 } else { 4096 };
    let size = if d.compressed || (computed..=computed + slack).contains(&declared) {
        declared
    } else {
        computed
    };
    if size < 58 || size < offset || d.compressed && declared < offset + 2 {
        return None;
    }
    let fits = size <= rd.len();
    let size = size.min(rd.len());
    if rd.zero_percent(offset, size) == 100 && size > 4096 {
        return None;
    }
    let mut f = found(
        "bmp",
        "Imagem BMP",
        Category::Image,
        size,
        if fits {
            Quality::Declared
        } else {
            Quality::Partial
        },
    );
    f.dimensions = Some((d.w, d.h));
    Some(f)
}

pub(crate) fn is_ico_head(h: &[u8]) -> bool {
    use lazaro_core::LeBytes;
    if !matches!(h.get(..4), Some([0, 0, 1 | 2, 0])) {
        return false;
    }
    let Ok(n) = h.u16_at(4) else { return false };
    if n == 0 || n > 256 {
        return false;
    }
    // primeira entrada: reservado zero, tamanho e posição possíveis
    let (Ok(res), Ok(size), Ok(off)) = (h.u8_at(9), h.u32_at(14), h.u32_at(18)) else {
        return false;
    };
    matches!(res, 0 | 0xFF)
        && (40..16 << 20).contains(&size)
        && off >= 6 + 16 * u32::from(n)
        && off < 64 << 20
}

/// ICO/CUR: diretório de imagens, cada uma PNG ou DIB, que precisa existir onde é apontada.
pub(crate) fn ico(rd: &Reader<'_>) -> Option<Found> {
    let cur = rd.u8(2)? == 2;
    let n = u64::from(rd.le16(4)?);
    let mut end = 6 + 16 * n;
    let mut sum = end;
    let mut dims = (0u32, 0u32);
    let mut broken = false;
    // a última imagem é PNG, que tem marca de fim? Um bitmap não tem o que conferir
    let mut sealed = false;
    for i in 0..n {
        let e = 6 + 16 * i;
        let size = u64::from(rd.le32(e + 8)?);
        let off = u64::from(rd.le32(e + 12)?);
        if off < 6 + 16 * n || !(40..64 << 20).contains(&size) {
            return None;
        }
        let d = if rd.is(off, &PNG_SIG) {
            let d = (rd.be32(off + 16)?, rd.be32(off + 20)?);
            broken |= !rd.is(off + size - 8, b"IEND");
            Some(d)
        } else {
            dib(rd, off, true)
                .filter(|d| d.size <= size + 4096)
                .map(|d| (d.w, d.h))
        };
        match d {
            Some(d) if rd.fits(off, size) => {
                if u64::from(d.0) * u64::from(d.1) > u64::from(dims.0) * u64::from(dims.1) {
                    dims = d;
                }
                if off + size > end {
                    end = off + size;
                    sealed = rd.is(off, &PNG_SIG);
                }
                sum += size;
            }
            _ if i == 0 => return None,
            _ => broken = true,
        }
    }
    // imagens espalhadas sem explicar o arquivo: coincidência
    if sum < end / 2 || dims.0 == 0 {
        return None;
    }
    let mut f = found(
        if cur { "cur" } else { "ico" },
        if cur {
            "Cursor do Windows"
        } else {
            "Ícone do Windows"
        },
        Category::Image,
        end,
        match (broken, sealed) {
            (true, _) => Quality::Partial,
            (false, true) => Quality::Complete,
            (false, false) => Quality::Declared,
        },
    );
    f.dimensions = Some(dims);
    Some(f)
}

/// Descomprime (sem guardar) as linhas PackBits: cada uma precisa gastar exatamente os bytes
/// da tabela e render uma linha inteira. `None` se a imagem for grande demais para conferir.
fn packbits_rows(
    rd: &Reader<'_>,
    table: u64,
    width: u64,
    data: u64,
    rows: u64,
    row: u64,
) -> Option<bool> {
    const MAX: u64 = 1 << 30;
    let mut sizes = rd.seq(table);
    let mut q = rd.seq(data);
    for _ in 0..rows {
        if q.position() - data > MAX {
            return None;
        }
        let n = if width == 4 {
            sizes.array().map(u32::from_be_bytes)?
        } else {
            sizes.array().map(u16::from_be_bytes)?.into()
        };
        let end = q.position() + u64::from(n);
        let mut out = 0u64;
        while q.position() < end {
            match q.next()? {
                c @ 0..=127 => {
                    if !q.skip(u64::from(c) + 1) {
                        return Some(false);
                    }
                    out += u64::from(c) + 1;
                }
                128 => {}
                c => {
                    q.next()?;
                    out += 257 - u64::from(c);
                }
            }
        }
        if q.position() != end || out != row {
            return Some(false);
        }
    }
    Some(true)
}

/// PSD/PSB: cinco seções; as quatro primeiras declaram o tamanho e a última se calcula.
pub(crate) fn psd(rd: &Reader<'_>) -> Option<Found> {
    let big = match rd.be16(4)? {
        1 => false,
        2 => true,
        _ => return None,
    };
    if rd.get::<6>(6)? != [0; 6] {
        return None;
    }
    let (channels, h, w) = (rd.be16(12)?, rd.be32(14)?, rd.be32(18)?);
    let (depth, mode) = (rd.be16(22)?, rd.be16(24)?);
    if !(1..=56).contains(&channels)
        || w == 0
        || h == 0
        || w > 300_000
        || h > 300_000
        || !matches!(depth, 1 | 8 | 16 | 32)
        || mode > 9
    {
        return None;
    }
    let (ext, format) = if big {
        ("psb", "Documento grande do Photoshop")
    } else {
        ("psd", "Documento do Photoshop")
    };
    let mut f = found(ext, format, Category::Image, 26, Quality::Partial);
    f.dimensions = Some((w, h));
    let mut pos = 26u64;
    for section in 0..3 {
        let len = if section == 2 && big {
            pos += 8;
            rd.be64(pos - 8)
        } else {
            pos += 4;
            rd.be32(pos - 4).map(u64::from)
        };
        let Some(len) = len else {
            return (f.size >= 4096).then_some(f);
        };
        if section == 1 && len > 0 && !rd.is(pos, b"8BIM") && !rd.is(pos, b"MeSa") {
            return None;
        }
        if !rd.fits(pos, len) {
            // seção não cabe: aproveita até onde dá
            f.size = rd.len().min(pos);
            return (f.size >= 4096).then_some(f);
        }
        pos += len;
        f.size = pos;
    }
    let rows = u64::from(h) * u64::from(channels);
    let row = (u64::from(w) * u64::from(depth)).div_ceil(8);
    let comp = rd.be16(pos);
    let body = pos + 2;
    // a composição final confere? `None`: sem compressão, não há como saber
    let mut checked = None;
    let end = match comp {
        Some(0) => body.checked_add(rows * row),
        Some(1) => {
            let width = if big { 4u64 } else { 2 };
            let mut sum = 0u64;
            let mut q = rd.seq(body);
            let mut ok = true;
            for _ in 0..rows {
                let n = if big {
                    q.array().map(u32::from_be_bytes)
                } else {
                    q.array().map(|b| u32::from(u16::from_be_bytes(b)))
                };
                match n {
                    // PackBits nunca passa muito do tamanho original
                    Some(n) if u64::from(n) <= row * 2 + 16 => sum += u64::from(n),
                    _ => {
                        ok = false;
                        break;
                    }
                }
            }
            let data = body + rows * width;
            if ok && rd.fits(data, sum) {
                checked = packbits_rows(rd, body, width, data, rows, row);
            }
            ok.then_some(data + sum)
        }
        Some(2 | 3) => {
            let mut q = rd.seq(body + 2);
            let z = inflate(&mut q, rows * row + (1 << 20), &mut |_| {});
            checked = Some(z.ok);
            z.ok.then_some(z.end + 4)
        }
        _ => None,
    };
    match end {
        Some(e) if e <= rd.len() => {
            f.size = e;
            f.quality = match checked {
                _ if rd.zero_percent(26, e) >= 90 => Quality::Partial,
                Some(true) => Quality::Complete,
                Some(false) => Quality::Partial,
                None => Quality::Declared,
            };
            Some(f)
        }
        _ => (f.size >= 4096).then_some(f),
    }
}
