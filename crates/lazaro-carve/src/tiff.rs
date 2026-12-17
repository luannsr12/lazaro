//! TIFF, RAW baseado em TIFF (CR2, NEF, ARW, DNG...) e EXIF.
//!
//! O formato não declara o tamanho: ele é o maior fim entre diretórios, valores fora da
//! entrada, tiras e blocos apontados. O mesmo percurso lê a data e as dimensões do EXIF
//! embutido em JPEG, PNG, WEBP, HEIC e CR3.

use crate::stream::Reader;
use crate::{Category, Found, Quality, found, util};

const MAX_IFDS: usize = 256;
const MAX_ENTRIES: u64 = 4096;
/// Teto de tiras somando o arquivo inteiro (diretórios hostis podem repetir a mesma lista).
const MAX_STRIPS: u64 = 4_000_000;

#[derive(Default)]
struct Info {
    /// Maior fim visto, relativo ao início do TIFF.
    end: u64,
    /// Maior fim de dados de imagem.
    data_end: u64,
    /// Soma dos bytes explicados (sem descontar sobreposição).
    sum: u64,
    /// Início do diretório mais distante.
    last_ifd: u64,
    /// Primeira faixa que não cabe no conteúdo.
    overflow: bool,
    /// Estrutura inválida em algum ponto.
    broken: bool,
    dims: Option<(u32, u32)>,
    when: Option<util::Stamp>,
    when_rank: u8,
    make: String,
    dng: bool,
    raw: bool,
    ifds: usize,
    images: usize,
    strips: u64,
}

struct Tiff<'r, 'a> {
    rd: &'r Reader<'a>,
    base: u64,
    limit: u64,
    be: bool,
    big: bool,
    info: Info,
}

/// Entrada de diretório: tipo, quantidade e posição do valor (relativa ao início).
#[derive(Clone, Copy)]
struct Entry {
    tag: u16,
    ty: u16,
    count: u64,
    pos: u64,
}

fn type_size(ty: u16) -> Option<u64> {
    Some(match ty {
        1 | 2 | 6 | 7 => 1,
        3 | 8 => 2,
        4 | 9 | 11 | 13 => 4,
        5 | 10 | 12 | 16 | 17 | 18 => 8,
        _ => return None,
    })
}

impl Tiff<'_, '_> {
    fn u16(&self, off: u64) -> Option<u16> {
        let v = self.rd.get::<2>(self.base.checked_add(off)?)?;
        Some(if self.be {
            u16::from_be_bytes(v)
        } else {
            u16::from_le_bytes(v)
        })
    }
    fn u32(&self, off: u64) -> Option<u32> {
        let v = self.rd.get::<4>(self.base.checked_add(off)?)?;
        Some(if self.be {
            u32::from_be_bytes(v)
        } else {
            u32::from_le_bytes(v)
        })
    }
    fn u64(&self, off: u64) -> Option<u64> {
        let v = self.rd.get::<8>(self.base.checked_add(off)?)?;
        Some(if self.be {
            u64::from_be_bytes(v)
        } else {
            u64::from_le_bytes(v)
        })
    }
    /// Deslocamento: 4 bytes no TIFF comum, 8 no BigTIFF.
    fn word(&self, off: u64) -> Option<u64> {
        if self.big {
            self.u64(off)
        } else {
            self.u32(off).map(u64::from)
        }
    }

    /// Elemento `i` de uma entrada inteira.
    fn int(&self, e: &Entry, i: u64) -> Option<u64> {
        if i >= e.count {
            return None;
        }
        let at = |n: u64| e.pos.checked_add(i.checked_mul(n)?);
        match e.ty {
            1 | 7 => self.rd.u8(self.base.checked_add(at(1)?)?).map(u64::from),
            3 => self.u16(at(2)?).map(u64::from),
            4 | 9 | 13 => self.u32(at(4)?).map(u64::from),
            16..=18 => self.u64(at(8)?),
            _ => None,
        }
    }

    /// Registra `[off, off + len)` como parte do arquivo.
    fn cover(&mut self, off: u64, len: u64, image: bool) {
        let Some(end) = off.checked_add(len) else {
            self.info.broken = true;
            return;
        };
        if len == 0 {
            return;
        }
        if end > self.limit {
            self.info.overflow = true;
            return;
        }
        self.info.end = self.info.end.max(end);
        self.info.sum = self.info.sum.saturating_add(len);
        if image {
            self.info.data_end = self.info.data_end.max(end);
            self.info.images += 1;
        }
    }

    fn ascii(&self, e: &Entry) -> Vec<u8> {
        let n = e.count.min(64);
        self.rd.vec_upto(self.base.saturating_add(e.pos), n)
    }

    fn header(&mut self) -> Option<u64> {
        let first = match self.u16(2)? {
            42 | 85 => u64::from(self.u32(4)?),
            43 => {
                self.big = true;
                if self.u16(4)? != 8 || self.u16(6)? != 0 {
                    return None;
                }
                self.u64(8)?
            }
            _ => return None,
        };
        (first >= 8).then_some(first)
    }

    fn walk(&mut self, first: u64) {
        let mut queue = vec![(first, false)];
        let mut seen: Vec<u64> = Vec::new();
        while let Some((off, private)) = queue.pop() {
            if seen.len() >= MAX_IFDS || seen.contains(&off) {
                continue;
            }
            seen.push(off);
            let before = seen.len();
            if self.ifd(off, private, &mut queue).is_none() && before == 1 {
                self.info.broken = true;
                return;
            }
        }
    }

    fn ifd(&mut self, off: u64, private: bool, queue: &mut Vec<(u64, bool)>) -> Option<()> {
        let (head, esize, inline) = if self.big {
            (8u64, 20u64, 8u64)
        } else {
            (2, 12, 4)
        };
        let n = if self.big {
            self.u64(off)
        } else {
            self.u16(off).map(u64::from)
        };
        let Some(n) = n else {
            self.info.overflow |= off >= self.limit;
            self.info.broken |= off < self.limit;
            return None;
        };
        if n == 0 || n > MAX_ENTRIES {
            self.info.broken = true;
            return None;
        }
        let table = off.checked_add(head)?;
        let after = table.checked_add(n * esize)?;
        let mut entries: Vec<Entry> = Vec::new();
        let mut unknown = 0u64;
        for i in 0..n {
            let p = table + i * esize;
            let (Some(tag), Some(ty)) = (self.u16(p), self.u16(p + 2)) else {
                self.info.overflow = true;
                return None;
            };
            let count = self.word(p + 4)?;
            let vpos = p + 4 + inline;
            let Some(ts) = type_size(ty) else {
                unknown += 1;
                continue;
            };
            let bytes = match count.checked_mul(ts) {
                Some(b) => b,
                None => {
                    unknown += 1;
                    continue;
                }
            };
            let pos = if bytes <= inline {
                vpos
            } else {
                self.word(vpos)?
            };
            entries.push(Entry {
                tag,
                ty,
                count,
                pos,
            });
            if bytes > inline {
                // MakerNote e afins podem apontar para fora sem invalidar o arquivo
                if pos.checked_add(bytes).is_some_and(|e| e <= self.limit) {
                    self.cover(pos, bytes, false);
                } else if matches!(tag, 273 | 279 | 324 | 325) {
                    self.info.overflow = true;
                }
            }
        }
        // diretório com metade dos tipos desconhecidos é lixo
        if unknown * 2 > n {
            self.info.broken = true;
            return None;
        }
        self.cover(off, head + n * esize + inline, false);
        self.info.last_ifd = self.info.last_ifd.max(off);
        self.info.ifds += 1;
        if !private {
            self.images(&entries);
        }
        self.metadata(&entries, queue);
        if let Some(next) = self.word(after) {
            if next != 0 && !private {
                if next >= self.limit {
                    self.info.overflow = true;
                } else {
                    queue.push((next, false));
                }
            }
        }
        Some(())
    }

    fn images(&mut self, entries: &[Entry]) {
        let get = |t: u16| entries.iter().find(|e| e.tag == t).copied();
        let int = |s: &Self, t: u16| get(t).and_then(|e| s.int(&e, 0));
        if let (Some(w), Some(h)) = (int(self, 256), int(self, 257)) {
            if let (Ok(w), Ok(h)) = (u32::try_from(w), u32::try_from(h)) {
                let area = |d: (u32, u32)| u64::from(d.0) * u64::from(d.1);
                if area((w, h)) > self.info.dims.map_or(0, area) {
                    self.info.dims = Some((w, h));
                }
            }
        }
        if matches!(int(self, 262), Some(32803 | 34892))
            || matches!(int(self, 259), Some(34713 | 32767 | 65535))
        {
            self.info.raw = true;
        }
        for (o, c) in [(273u16, 279u16), (324, 325)] {
            let Some(offs) = get(o) else { continue };
            match get(c) {
                Some(cnts) => {
                    let n = offs
                        .count
                        .min(cnts.count)
                        .min(MAX_STRIPS.saturating_sub(self.info.strips));
                    self.info.strips += n;
                    for i in 0..n {
                        let (Some(a), Some(b)) = (self.int(&offs, i), self.int(&cnts, i)) else {
                            self.info.overflow = true;
                            break;
                        };
                        self.cover(a, b, true);
                        if self.info.broken {
                            break;
                        }
                    }
                }
                // sem contagem: só dá para calcular sem compressão
                None if o == 273 && int(self, 259).unwrap_or(1) == 1 => {
                    let bits = int(self, 258).unwrap_or(1);
                    let spp = int(self, 277).unwrap_or(1);
                    let (w, h) = (int(self, 256).unwrap_or(0), int(self, 257).unwrap_or(0));
                    let size = w
                        .checked_mul(bits)
                        .and_then(|x| x.checked_mul(spp))
                        .map(|x| x.div_ceil(8))
                        .and_then(|x| x.checked_mul(h));
                    if let (Some(first), Some(size)) = (self.int(&offs, 0), size) {
                        self.cover(first, size, true);
                    }
                }
                None => {}
            }
        }
        if let (Some(a), Some(b)) = (int(self, 513), int(self, 514)) {
            self.cover(a, b, true);
        }
    }

    fn metadata(&mut self, entries: &[Entry], queue: &mut Vec<(u64, bool)>) {
        let mut private_block = (None, None);
        for e in entries {
            match e.tag {
                // SubIFD, EXIF, GPS, interoperabilidade
                330 | 34665 | 34853 | 40965 => {
                    for i in 0..e.count.min(64) {
                        if let Some(o) = self.int(e, i) {
                            if o >= 8 && o < self.limit {
                                queue.push((o, false));
                            } else if o != 0 && e.tag == 330 {
                                self.info.overflow = true;
                            }
                        }
                    }
                }
                271 if e.ty == 2 && self.info.make.is_empty() => {
                    self.info.make = util::latin1(&self.ascii(e)).to_ascii_uppercase();
                }
                50706 => self.info.dng = true,
                // DNGPrivateData da Sony: diretório privado com o bloco SR2
                50740 if e.count == 4 && e.ty == 1 => {
                    if let Some(o) = self.u32(e.pos) {
                        if u64::from(o) >= 8 && u64::from(o) < self.limit {
                            queue.push((u64::from(o), true));
                        }
                    }
                }
                0x7200 => private_block.0 = self.int(e, 0),
                0x7201 => private_block.1 = self.int(e, 0),
                306 | 36867 | 36868 if e.ty == 2 => {
                    let rank = match e.tag {
                        36867 => 3,
                        36868 => 2,
                        _ => 1,
                    };
                    if rank > self.info.when_rank {
                        if let Some(t) = util::parse_date(&self.ascii(e)) {
                            self.info.when = Some(t);
                            self.info.when_rank = rank;
                        }
                    }
                }
                _ => {}
            }
        }
        if let (Some(a), Some(b)) = private_block {
            self.cover(a, b, false);
        }
    }
}

fn open<'r, 'a>(rd: &'r Reader<'a>, base: u64, len: u64) -> Option<(Tiff<'r, 'a>, u64)> {
    let be = match &rd.get::<2>(base)? {
        b"II" => false,
        b"MM" => true,
        _ => return None,
    };
    let limit = len.min(rd.len().saturating_sub(base));
    let mut t = Tiff {
        rd,
        base,
        limit,
        be,
        big: false,
        info: Info::default(),
    };
    let first = t.header()?;
    Some((t, first))
}

/// Data da foto e dimensões.
pub(crate) type Exif = (Option<util::Stamp>, Option<(u32, u32)>);

/// Data e dimensões de um bloco EXIF (TIFF embutido) em `[base, base + len)`.
pub(crate) fn exif(rd: &Reader<'_>, base: u64, len: u64) -> Option<Exif> {
    let (mut t, first) = open(rd, base, len)?;
    t.walk(first);
    Some((t.info.when, t.info.dims))
}

pub(crate) fn is_head(h: &[u8]) -> bool {
    matches!(
        h.get(..4),
        Some(b"II\x2A\0" | b"MM\0\x2A" | b"II\x2B\0" | b"MM\0\x2B")
    )
}

pub(crate) fn examine(rd: &Reader<'_>) -> Option<Found> {
    let (mut t, first) = open(rd, 0, rd.len())?;
    let cr2 = rd.is(8, b"CR\x02");
    t.walk(first);
    let i = &t.info;
    if i.ifds == 0 || i.dims.is_none() && i.images == 0 {
        return None;
    }
    let (w, h) = i.dims?;
    if w == 0 || h == 0 || i.images == 0 && !i.overflow {
        return None;
    }
    let make = i.make.as_str();
    let (ext, format) = if i.dng {
        ("dng", "Foto RAW DNG")
    } else if cr2 {
        ("cr2", "Foto RAW Canon CR2")
    } else if i.raw && make.starts_with("NIKON") {
        ("nef", "Foto RAW Nikon NEF")
    } else if i.raw && make.starts_with("SONY") {
        ("arw", "Foto RAW Sony ARW")
    } else if i.raw && make.starts_with("PENTAX") {
        ("pef", "Foto RAW Pentax PEF")
    } else if i.raw && make.starts_with("SAMSUNG") {
        ("srw", "Foto RAW Samsung SRW")
    } else {
        ("tif", "Imagem TIFF")
    };
    let size = i.end;
    if size < 64 {
        return None;
    }
    let zeros = rd.zero_percent(i.end.min(512), size);
    if zeros == 100 {
        return None;
    }
    // O diretório gravado depois dos dados (o mais comum) prova que o fim ainda é do arquivo.
    let tail_proof = i.data_end > 0 && i.last_ifd >= i.data_end / 2 && i.sum >= size / 2;
    let quality = if i.overflow || i.broken {
        Quality::Partial
    } else if tail_proof && zeros < 50 {
        Quality::Complete
    } else {
        Quality::Declared
    };
    let mut f = found(ext, format, Category::Image, size, quality);
    f.dimensions = Some((w, h));
    f.set_date(i.when);
    Some(f)
}
