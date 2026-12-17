//! Imagens de disco e de instalação: ISO 9660/UDF, VHD, VHDX e WIM; e caixas do Outlook (PST).

use crate::check::crc32c;
use crate::stream::Reader;
use crate::{Category, Found, Quality, found, util};

const SECTOR: u64 = 2048;

/// Descritor de volume ISO em `h`, que deve começar em 0x8000 a partir do início da imagem.
pub(crate) fn is_iso_descriptor(h: &[u8]) -> bool {
    matches!(h.get(..7), Some(b"\x01CD001\x01"))
}

pub(crate) fn iso(rd: &Reader<'_>) -> Option<Found> {
    let pvd = 16 * SECTOR;
    if !is_iso_descriptor(&rd.get::<7>(pvd)?) {
        return None;
    }
    let blocks = u64::from(rd.le32(pvd + 80)?);
    let (block, block_be) = (rd.le16(pvd + 128)?, rd.be16(pvd + 130)?);
    // os dois formatos de número precisam concordar
    if blocks == 0
        || rd.be32(pvd + 84)? as u64 != blocks
        || block != block_be
        || !matches!(block, 512 | 1024 | 2048)
    {
        return None;
    }
    let mut end = blocks * u64::from(block);
    // sequência de descritores termina com o tipo 255
    let mut quality = Quality::Declared;
    // imagem UDF (discos de instalação do Windows): a âncora aparece também no fim
    if let Some((udf, anchored)) = udf_end(rd) {
        end = end.max(udf);
        if anchored && udf == end {
            quality = Quality::Complete;
        }
    }
    let size = end.min(rd.len());
    if end > rd.len() || size < 17 * SECTOR {
        quality = Quality::Partial;
    }
    if size < 17 * SECTOR || rd.zero_percent(18 * SECTOR, size) == 100 {
        return None;
    }
    let mut f = found(
        "iso",
        "Imagem de disco ISO",
        Category::Archive,
        size,
        quality,
    );
    f.title = rd
        .vec(pvd + 40, 32)
        .and_then(|v| util::title(&util::latin1(&v)));
    // a hora é a do lugar, seguida da diferença para UTC em quartos de hora
    f.set_date(rd.get::<17>(pvd + 813).and_then(|v| {
        let (digits, zone) = v.split_at(16);
        let t = util::parse_date(digits)?.time;
        match i8::from_le_bytes(zone.try_into().ok()?) {
            q @ -48..=56 => util::Stamp::at_offset(t, i64::from(q) * 15),
            _ => Some(util::Stamp::local(t)),
        }
    }));
    Some(f)
}

/// Fim do volume UDF: âncora no setor 256 → sequência de descritores → partição. `true`
/// quando a segunda âncora foi achada depois da partição.
fn udf_end(rd: &Reader<'_>) -> Option<(u64, bool)> {
    let anchor = 256 * SECTOR;
    let tag = |pos: u64, id: u16, loc: u64| {
        rd.le16(pos) == Some(id) && rd.le32(pos + 12).map(u64::from) == Some(loc)
    };
    if !tag(anchor, 2, 256) {
        return None;
    }
    let len = u64::from(rd.le32(anchor + 16)?) / SECTOR;
    let at = u64::from(rd.le32(anchor + 20)?);
    for i in 0..len.min(64) {
        let d = (at + i) * SECTOR;
        if tag(d, 5, at + i) {
            let start = u64::from(rd.le32(d + 188)?);
            let count = u64::from(rd.le32(d + 192)?);
            let end = start + count;
            // a âncora final fica no último setor (ou 256 antes dele)
            for s in end.saturating_sub(1)..end + 512 {
                if tag(s * SECTOR, 2, s) {
                    return Some(((s + 1) * SECTOR, true));
                }
            }
            return Some((end * SECTOR, false));
        }
    }
    None
}

fn vhd_footer(rd: &Reader<'_>, off: u64) -> Option<Vec<u8>> {
    let v = rd.vec(off, 512)?;
    if !v.starts_with(b"conectix") {
        return None;
    }
    let want = rd.be32(off + 64)?;
    let sum = v
        .iter()
        .enumerate()
        .filter(|(i, _)| !(64..68).contains(i))
        .fold(0u32, |a, (_, &b)| a.wrapping_add(b.into()));
    (!sum == want).then_some(v)
}

/// VHD dinâmico ou diferencial: cópia do rodapé no início e tabela de blocos. O VHD fixo não
/// tem nada no começo e por isso não é reconhecível.
pub(crate) fn vhd(rd: &Reader<'_>) -> Option<Found> {
    vhd_footer(rd, 0)?;
    if !matches!(rd.be32(60)?, 3 | 4) {
        return None;
    }
    let dynamic = rd.be64(16)?;
    if !rd.is(dynamic, b"cxsparse") {
        return None;
    }
    let table = rd.be64(dynamic + 16)?;
    let entries = u64::from(rd.be32(dynamic + 28)?);
    let block = u64::from(rd.be32(dynamic + 32)?);
    if !block.is_power_of_two() || !(1 << 16..=1 << 28).contains(&block) || entries > 1 << 24 {
        return None;
    }
    let bitmap = (block / 512).div_ceil(8).div_ceil(512) * 512;
    let mut end = table.checked_add((entries * 4).div_ceil(512) * 512)?;
    let mut q = rd.seq(table);
    for _ in 0..entries {
        let e = u32::from_be_bytes(q.array()?);
        if e != u32::MAX {
            end = end.max(u64::from(e) * 512 + bitmap + block);
        }
    }
    // o rodapé fecha o arquivo
    let closed = vhd_footer(rd, end).is_some();
    let size = end + 512;
    let quality = if closed {
        Quality::Complete
    } else if size <= rd.len() {
        Quality::Declared
    } else {
        Quality::Partial
    };
    Some(found(
        "vhd",
        "Disco virtual VHD",
        Category::Archive,
        size.min(rd.len()),
        quality,
    ))
}

/// VHDX: duas tabelas de regiões (com CRC-32C) apontam a BAT e os metadados; o fim é o do
/// último bloco alocado.
pub(crate) fn vhdx(rd: &Reader<'_>) -> Option<Found> {
    const MB: u64 = 1 << 20;
    let mut regions = None;
    for at in [192 * 1024u64, 256 * 1024] {
        let Some(mut v) = rd.vec(at, 64 * 1024) else {
            continue;
        };
        if !v.starts_with(b"regi") {
            continue;
        }
        let want = rd.le32(at + 4)?;
        v.get_mut(4..8)?.fill(0);
        if crc32c(&v) == want {
            regions = Some((at, u64::from(rd.le32(at + 8)?)));
            break;
        }
    }
    let (at, count) = regions?;
    let mut end = MB;
    let (mut bat, mut meta) = (None, None);
    for i in 0..count.min(2047) {
        let e = at + 16 + i * 32;
        let guid = rd.le32(e)?;
        let (off, len) = (rd.le64(e + 16)?, u64::from(rd.le32(e + 24)?));
        end = end.max(off.checked_add(len)?);
        match guid {
            0x2DC2_7766 => bat = Some((off, len)),
            0x8B7C_A206 => meta = Some(off),
            _ => {}
        }
    }
    let (bat, meta) = (bat?, meta?);
    // diário: posição e tamanho no cabeçalho ativo
    for h in [64 * 1024u64, 128 * 1024] {
        if rd.is(h, b"head") {
            let (len, off) = (u64::from(rd.le32(h + 68)?), rd.le64(h + 72)?);
            end = end.max(off.checked_add(len)?);
        }
    }
    let mut block = 0u64;
    let mut disk = 0u64;
    let mut sector = 512u64;
    if rd.is(meta, b"metadata") {
        for i in 0..u64::from(rd.le16(meta + 10)?).min(1024) {
            let e = meta + 32 + i * 32;
            let val = meta + u64::from(rd.le32(e + 16)?);
            match rd.le32(e)? {
                0xCAA1_6737 => block = rd.le32(val)?.into(),
                0x2FA5_4224 => disk = rd.le64(val)?,
                0x8141_BF1D => sector = rd.le32(val)?.into(),
                _ => {}
            }
        }
    }
    if !(MB..=256 * MB).contains(&block) || !block.is_power_of_two() || sector == 0 {
        return None;
    }
    // a cada `ratio` blocos de dados vem um de mapa de setores (1 MB)
    let ratio = ((1u64 << 23) * sector / block).max(1);
    let data = disk.div_ceil(block);
    let entries = (data + data / ratio + 1).min(bat.1 / 8).min(1 << 26);
    let mut q = rd.seq(bat.0);
    for i in 0..entries {
        let e = u64::from_le_bytes(q.array()?);
        let (state, off) = (e & 7, (e >> 20) * MB);
        let len = if (i + 1) % (ratio + 1) == 0 {
            MB
        } else {
            block
        };
        if matches!(state, 6 | 7) && off > 0 {
            end = end.max(off.checked_add(len)?);
        }
    }
    let quality = if end <= rd.len() {
        Quality::Declared
    } else {
        Quality::Partial
    };
    Some(found(
        "vhdx",
        "Disco virtual VHDX",
        Category::Archive,
        end.min(rd.len()),
        quality,
    ))
}

/// WIM/ESD: o cabeçalho aponta a tabela de recursos, o XML e a tabela de integridade.
pub(crate) fn wim(rd: &Reader<'_>) -> Option<Found> {
    let head = u64::from(rd.le32(8)?);
    if !matches!(head, 148 | 208) || head == 148 && rd.le32(12)? < 0xD00 {
        return None;
    }
    let resource = |at: u64| -> Option<(u64, u64)> {
        let size = rd.le64(at)? & 0x00FF_FFFF_FFFF_FFFF;
        Some((rd.le64(at + 8)?, size))
    };
    let table = resource(48)?;
    let xml = resource(72)?;
    let mut end = head;
    for (off, size) in [table, xml, resource(96)?, resource(124)?] {
        if size > 0 {
            end = end.max(off.checked_add(size)?);
        }
    }
    if xml.1 == 0 || table.1 == 0 || end <= head {
        return None;
    }
    // o XML (UTF-16 com marca) fica no fim e confirma que a imagem chegou até lá
    let confirmed = rd.is(xml.0, &[0xFF, 0xFE, b'<', 0, b'W', 0, b'I', 0, b'M', 0]);
    let quality = if confirmed && end <= rd.len() && rd.zero_percent(head, end) < 25 {
        Quality::Complete
    } else {
        Quality::Partial
    };
    // recursos sólidos (ESD) usam LZMS
    let esd = rd.le32(12)? == 0xE00;
    Some(found(
        if esd { "esd" } else { "wim" },
        "Imagem de instalação do Windows",
        Category::Archive,
        end.min(rd.len()),
        quality,
    ))
}

/// PST/OST: o tamanho do arquivo está no cabeçalho (`ibFileEof`).
pub(crate) fn pst(rd: &Reader<'_>) -> Option<Found> {
    let client = rd.get::<2>(8)?;
    let version = rd.le16(10)?;
    let (ext, format) = match &client {
        b"SM" => ("pst", "Arquivo de dados do Outlook"),
        b"SO" => ("ost", "Arquivo offline do Outlook"),
        _ => return None,
    };
    let (eof, map) = match version {
        14 | 15 => (u64::from(rd.le32(168)?), u64::from(rd.le32(172)?)),
        20..=40 => (rd.le64(184)?, rd.le64(192)?),
        _ => return None,
    };
    if eof < 1024 || map >= eof || eof > 1 << 44 {
        return None;
    }
    if rd.zero_percent(1024, eof) > 95 {
        return None;
    }
    // a última página de mapa (tipo 0x84 repetido) confirma o lugar do fim
    let trailer = if version >= 20 { 496 } else { 500 };
    let quality = if eof > rd.len() {
        Quality::Partial
    } else if rd.is(map + trailer, &[0x84, 0x84]) {
        Quality::Complete
    } else {
        Quality::Declared
    };
    Some(found(
        ext,
        format,
        Category::Document,
        eof.min(rd.len()),
        quality,
    ))
}
