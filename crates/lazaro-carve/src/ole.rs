//! OLE2 / Compound File: DOC, XLS, PPT, MSG, MSI, VSD, PUB, Thumbs.db...
//!
//! É um sistema de arquivos em miniatura. O tamanho sai da FAT interna: o último setor em
//! uso marca o fim. O tipo sai dos nomes no diretório.

use lazaro_core::LeBytes;

use crate::stream::Reader;
use crate::{Category, Found, Quality, found, util};

const FREE: u32 = 0xFFFF_FFFF;
const END: u32 = 0xFFFF_FFFE;
const FATSECT: u32 = 0xFFFF_FFFD;
/// Setores de FAT aceitos: cobrem 4 GiB com setor de 512 bytes e 256 GiB com 4 KiB.
const MAX_FAT: usize = 1 << 16;
const MAX_DIR: usize = 1 << 14;

pub(crate) const MAGIC: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];

pub(crate) fn is_head(h: &[u8]) -> bool {
    h.starts_with(&MAGIC)
        && h.u16_at(28) == Ok(0xFFFE)
        && matches!(
            (h.u16_at(26), h.u16_at(30)),
            (Ok(3), Ok(9)) | (Ok(4), Ok(12))
        )
}

struct Ole<'r, 'a> {
    rd: &'r Reader<'a>,
    shift: u32,
    /// Números dos setores que guardam a FAT, em ordem.
    fat: Vec<u32>,
    damaged: bool,
}

struct Dir {
    name: String,
    ty: u8,
    clsid: [u8; 16],
    start: u32,
    size: u64,
}

impl Ole<'_, '_> {
    fn offset(&self, sector: u32) -> u64 {
        (u64::from(sector) + 1) << self.shift
    }

    fn next(&self, sector: u32) -> Option<u32> {
        let per = 1u32 << (self.shift - 2);
        let f = *self.fat.get((sector / per) as usize)?;
        self.rd.le32(self.offset(f) + u64::from(sector % per) * 4)
    }

    /// Setores de uma corrente, até `max`.
    fn chain(&self, start: u32, max: usize) -> Vec<u32> {
        let mut v = Vec::new();
        let mut s = start;
        while s < 0xFFFF_FFFA && v.len() < max {
            v.push(s);
            match self.next(s) {
                Some(n) => s = n,
                None => break,
            }
        }
        v
    }

    /// Conteúdo de um fluxo pequeno (até 64 KiB), pela FAT ou pela mini FAT.
    fn small(&self, d: &Dir, root: &Dir, minifat: u32) -> Option<Vec<u8>> {
        let size = d.size.min(64 * 1024) as usize;
        let mut out = Vec::new();
        if d.size >= 4096 {
            for s in self.chain(d.start, size.div_ceil(1 << self.shift)) {
                out.extend(self.rd.vec_upto(self.offset(s), 1 << self.shift));
            }
        } else {
            let blocks = self.chain(root.start, 1 << 16);
            let table = self.chain(minifat, 1 << 14);
            let per = 1u32 << (self.shift - 2);
            let per_block = 1u32 << (self.shift - 6);
            let mut s = d.start;
            while s < 0xFFFF_FFFA && out.len() < size {
                let b = *blocks.get((s / per_block) as usize)?;
                out.extend(
                    self.rd
                        .vec(self.offset(b) + u64::from(s % per_block) * 64, 64)?,
                );
                let t = *table.get((s / per) as usize)?;
                s = self.rd.le32(self.offset(t) + u64::from(s % per) * 4)?;
            }
        }
        out.truncate(size);
        Some(out)
    }
}

/// Lista dos setores de FAT: 109 no cabeçalho, o resto encadeado.
fn fat_sectors(rd: &Reader<'_>, shift: u32) -> Option<(Vec<u32>, bool)> {
    let want = rd.le32(44)? as usize;
    if want == 0 || want > MAX_FAT {
        return None;
    }
    let mut v = Vec::new();
    for i in 0..109u64 {
        let s = rd.le32(76 + i * 4)?;
        if s >= 0xFFFF_FFFA {
            break;
        }
        v.push(s);
    }
    let mut next = rd.le32(68)?;
    let per = (1u64 << (shift - 2)) - 1;
    let mut guard = 0;
    while next < 0xFFFF_FFFA && v.len() < want && guard < MAX_FAT {
        guard += 1;
        let base = (u64::from(next) + 1) << shift;
        for i in 0..per {
            match rd.le32(base + i * 4) {
                Some(s) if s < 0xFFFF_FFFA => v.push(s),
                Some(_) => break,
                None => return Some((v, false)),
            }
        }
        next = rd.le32(base + per * 4).unwrap_or(END);
    }
    let whole = v.len() == want;
    v.truncate(want);
    Some((v, whole))
}

pub(crate) fn examine(rd: &Reader<'_>) -> Option<Found> {
    let shift = u32::from(rd.le16(30)?);
    if !matches!(shift, 9 | 12) || rd.le16(32)? != 6 {
        return None;
    }
    let (fat, whole) = fat_sectors(rd, shift)?;
    let mut ole = Ole {
        rd,
        shift,
        fat,
        damaged: !whole,
    };
    // último setor em uso
    let per = 1u64 << (shift - 2);
    let mut last: Option<u64> = None;
    let mut cut = false;
    for (i, &s) in ole.fat.iter().enumerate() {
        let table = rd.vec_upto(ole.offset(s), 1 << shift);
        if (table.len() as u64) < 1 << shift {
            ole.damaged = true;
            cut = true;
            break;
        }
        let base = i as u64 * per;
        let used = table
            .chunks_exact(4)
            .rposition(|c| <[u8; 4]>::try_from(c).map_or(FREE, u32::from_le_bytes) != FREE);
        if let Some(u) = used {
            last = Some(base + u as u64);
        }
    }
    // os próprios setores de FAT precisam estar marcados como tal
    let marks = ole
        .fat
        .iter()
        .filter(|&&s| ole.next(s) == Some(FATSECT))
        .count();
    if marks * 2 < ole.fat.len() {
        // o começo está aí, mas a FAT já foi sobrescrita
        return partial_head(rd, shift);
    }
    ole.damaged |= marks != ole.fat.len();
    let last = last?;
    let end = (last + 2) << shift;

    let tree = ole.chain(rd.le32(48)?, MAX_DIR);
    // o último setor que sabemos conferir: FAT, diretório ou mini FAT
    let anchor = ole
        .fat
        .iter()
        .chain(&tree)
        .chain(&ole.chain(rd.le32(60)?, 1 << 14))
        .copied()
        .max()
        .map_or(0, u64::from);
    let mut dirs: Vec<Dir> = Vec::new();
    let mut when: Option<util::Stamp> = None;
    for s in tree {
        let sec = rd.vec_upto(ole.offset(s), 1 << shift);
        for e in sec.chunks_exact(128) {
            let ty = e.u8_at(66).unwrap_or(0);
            let n = usize::from(e.u16_at(64).unwrap_or(0));
            if ty == 0 {
                continue;
            }
            if dirs.len() > 200_000 {
                break;
            }
            if !matches!(ty, 1 | 2 | 5) || n > 64 || n % 2 != 0 {
                ole.damaged = true;
                continue;
            }
            let name = util::utf16(e.get(..n.saturating_sub(2)).unwrap_or(&[]), false);
            let size = e.u64_at(120).unwrap_or(0);
            let size = if shift == 9 { size & 0xFFFF_FFFF } else { size };
            if ty == 5 {
                when = util::filetime(e.u64_at(108).unwrap_or(0));
            }
            dirs.push(Dir {
                name,
                ty,
                clsid: e.array_at(80).unwrap_or_default(),
                start: e.u32_at(116).unwrap_or(END),
                size,
            });
        }
    }
    let root = dirs.iter().find(|d| d.ty == 5)?;
    let (ext, format, category, main) = kind(&dirs, root);

    // fluxos grandes: o primeiro e o último setor existem dentro do arquivo
    for d in dirs.iter().filter(|d| d.ty == 2 && d.size >= 4096) {
        if u64::from(d.start) > last || d.size > end {
            ole.damaged = true;
        }
    }
    // o fluxo principal ainda começa como deveria?
    if let Some((name, magics)) = main {
        if let Some(d) = dirs
            .iter()
            .find(|d| d.ty == 2 && d.size >= 4096 && d.name == name)
        {
            let h = rd.get::<2>(ole.offset(d.start));
            if !h.is_some_and(|h| magics.contains(&h)) {
                ole.damaged = true;
            }
        }
    }
    let fits = end <= rd.len();
    let zeros = rd.zero_percent(1 << shift, end);
    if zeros > 95 {
        return None;
    }
    let quality = if !fits || cut || ole.damaged {
        Quality::Partial
    } else if last.saturating_sub(anchor) <= last / 8 + 2 {
        Quality::Complete
    } else {
        // daqui para a frente só há conteúdo, sem nada que denuncie uma troca
        Quality::Declared
    };
    let mut f = found(ext, format, category, end.min(rd.len()), quality);
    if let Some(d) = dirs.iter().find(|d| d.name == "\u{5}SummaryInformation") {
        if let Some(b) = ole.small(d, root, rd.le32(60).unwrap_or(END)) {
            let (t, c) = summary(&b).unwrap_or_default();
            f.title = t;
            when = c.or(when);
        }
    }
    f.set_date(when);
    Some(f)
}

/// Só o cabeçalho sobreviveu: aceita se o diretório estiver perto do começo e legível.
fn partial_head(rd: &Reader<'_>, shift: u32) -> Option<Found> {
    let dir = (u64::from(rd.le32(48)?) + 1) << shift;
    let root: Vec<u8> = "Root Entry"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    let v = rd.vec(dir, root.len() as u64)?;
    if v != root || dir > 64 << 20 {
        return None;
    }
    Some(found(
        "ole",
        "Documento OLE2",
        Category::Document,
        dir + (1 << shift),
        Quality::Partial,
    ))
}

type Main = Option<(&'static str, &'static [[u8; 2]])>;

fn kind(dirs: &[Dir], root: &Dir) -> (&'static str, &'static str, Category, Main) {
    use Category::{Document, Image, Other, Program};
    let has = |n: &str| dirs.iter().any(|d| d.name == n);
    const DOC: &[[u8; 2]] = &[[0xEC, 0xA5], [0xDC, 0xA5]];
    const XLS: &[[u8; 2]] = &[[0x09, 0x08], [0x09, 0x04], [0x09, 0x02], [0x09, 0x00]];
    if has("WordDocument") {
        return (
            "doc",
            "Documento do Word 97-2003",
            Document,
            Some(("WordDocument", DOC)),
        );
    }
    if has("Workbook") {
        return (
            "xls",
            "Planilha do Excel 97-2003",
            Document,
            Some(("Workbook", XLS)),
        );
    }
    if has("Book") {
        return (
            "xls",
            "Planilha do Excel 5/95",
            Document,
            Some(("Book", XLS)),
        );
    }
    if has("PowerPoint Document") {
        return ("ppt", "Apresentação do PowerPoint 97-2003", Document, None);
    }
    if has("__properties_version1.0") {
        return ("msg", "Mensagem do Outlook", Document, None);
    }
    if has("VisioDocument") {
        return ("vsd", "Desenho do Visio 2003", Document, None);
    }
    if has("Quill") {
        return ("pub", "Publicação do Publisher", Document, None);
    }
    if has("EncryptedPackage") {
        return ("ole", "Documento do Office com senha", Document, None);
    }
    if let [id, 0x10, 0x0C, 0, 0, 0, 0, 0, 0xC0, 0, 0, 0, 0, 0, 0, 0x46] = root.clsid {
        match id {
            0x84 => return ("msi", "Instalador do Windows", Program, None),
            0x86 => return ("msp", "Atualização do Windows Installer", Program, None),
            0x82 => return ("mst", "Transformação do Windows Installer", Program, None),
            _ => {}
        }
    }
    if has("Catalog") && dirs.iter().any(|d| d.name.ends_with("Catalog")) {
        return ("db", "Miniaturas do Windows (Thumbs.db)", Image, None);
    }
    ("ole", "Documento OLE2", Other, None)
}

/// Título e data de criação do conjunto de propriedades `SummaryInformation`.
fn summary(b: &[u8]) -> Option<(Option<String>, Option<util::Stamp>)> {
    let base = b.u32_at(44).ok()? as usize;
    let n = b.u32_at(base.checked_add(4)?).ok()?;
    let mut page = 1252u16;
    let mut title = None;
    let mut when = None;
    let prop = |i: u32| -> Option<(u32, usize)> {
        let p = base.checked_add(8 + i as usize * 8)?;
        let off = b.u32_at(p + 4).ok()? as usize;
        Some((b.u32_at(p).ok()?, base.checked_add(off)?))
    };
    for i in 0..n.min(64) {
        let (id, at) = prop(i)?;
        if id == 1 {
            page = b.u16_at(at.checked_add(4)?).ok()?;
        }
    }
    for i in 0..n.min(64) {
        let (id, at) = prop(i)?;
        let ty = b.u32_at(at).ok()?;
        match (id, ty) {
            (2, 30) => {
                let len = b.u32_at(at + 4).ok()? as usize;
                let s = b.bytes_at(at + 8, len).ok()?;
                let s = match page {
                    1200 => util::utf16(s, false),
                    65001 => util::utf8_or_latin1(s),
                    _ => util::latin1(s),
                };
                title = util::title(&s);
            }
            (12, 64) => when = util::filetime(b.u64_at(at + 4).ok()?),
            _ => {}
        }
    }
    Some((title, when))
}
