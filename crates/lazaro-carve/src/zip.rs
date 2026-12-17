//! ZIP e tudo que é ZIP por dentro: DOCX, XLSX, PPTX, ODF, EPUB, JAR, APK...
//!
//! Percorre os cabeçalhos locais até o diretório central e o registro final. O conteúdo das
//! entradas é descomprimido (sem gravar) e o CRC-32 conferido, até um orçamento por arquivo:
//! documentos de escritório são sempre conferidos por inteiro.

use lazaro_core::LeBytes;

use crate::check::{Crc32, crc32_range};
use crate::inflate::inflate;
use crate::stream::Reader;
use crate::{Category, Found, Quality, found, util};

const LOCAL: u32 = 0x0403_4B50;
const CENTRAL: u32 = 0x0201_4B50;
const EOCD: u32 = 0x0605_4B50;
const EOCD64: u32 = 0x0606_4B50;
const LOCATOR64: u32 = 0x0706_4B50;
const SIGNATURE: u32 = 0x0505_4B50;
const EXTRA_DATA: u32 = 0x0806_4B50;
const DESCRIPTOR: u32 = 0x0807_4B50;

/// Bytes (comprimidos + descomprimidos) conferidos por CRC em cada arquivo.
const CHECK_BUDGET: u64 = 512 << 20;
/// Até onde procurar o descritor de uma entrada sem compressão e sem tamanho.
const SEARCH_MAX: u64 = 512 << 20;

pub(crate) fn is_head(h: &[u8]) -> bool {
    h.starts_with(b"PK\x03\x04")
        && h.u16_at(4).is_ok_and(|v| v & 0xFF <= 63)
        && h.u16_at(8).is_ok_and(|m| m <= 20 || (93..=99).contains(&m))
        && h.u16_at(26).is_ok_and(|n| (1..=2048).contains(&n))
        && h.u8_at(30).is_ok_and(|c| c >= 0x20)
}

#[derive(Clone, Copy)]
struct Place {
    data: u64,
    size: u64,
    method: u16,
}

/// Pistas do tipo do documento, pelos nomes das entradas.
#[derive(Default)]
struct Names {
    content_types: bool,
    word: bool,
    excel: bool,
    slides: bool,
    visio: bool,
    model3d: bool,
    macros: bool,
    manifest: bool,
    android: bool,
    appx: bool,
    nuspec: bool,
    vsix: bool,
    kml: bool,
    mime: Option<Vec<u8>>,
    /// Onde está o XML com título e data.
    props: Option<Place>,
}

impl Names {
    fn see(&mut self, rd: &Reader<'_>, name: &[u8], first: bool, p: Place) {
        match name {
            b"[Content_Types].xml" => self.content_types = true,
            b"META-INF/MANIFEST.MF" => self.manifest = true,
            b"AndroidManifest.xml" => self.android = true,
            b"AppxManifest.xml" => self.appx = true,
            b"extension.vsixmanifest" => self.vsix = true,
            b"doc.kml" => self.kml = true,
            b"docProps/core.xml" | b"meta.xml" => self.props = Some(p),
            b"mimetype" if first && p.method == 0 => self.mime = rd.vec(p.data, p.size.min(80)),
            _ => {
                if name.starts_with(b"word/") {
                    self.word = true;
                } else if name.starts_with(b"xl/") {
                    self.excel = true;
                } else if name.starts_with(b"ppt/") {
                    self.slides = true;
                } else if name.starts_with(b"visio/") {
                    self.visio = true;
                } else if name.starts_with(b"3D/") {
                    self.model3d = true;
                } else if name.ends_with(b".nuspec") {
                    self.nuspec = true;
                } else if name.ends_with(b".opf") && self.props.is_none() {
                    self.props = Some(p);
                }
                self.macros |= name.ends_with(b"/vbaProject.bin");
            }
        }
    }

    fn kind(&self) -> (&'static str, &'static str, Category) {
        use Category::{Archive, Document, Other, Program};
        if let Some(m) = &self.mime {
            let m = m.as_slice();
            let is = |s: &[u8]| m.starts_with(s);
            if is(b"application/epub+zip") {
                return ("epub", "Livro EPUB", Document);
            }
            if is(b"application/vnd.oasis.opendocument.text") {
                return ("odt", "Documento de texto ODF", Document);
            }
            if is(b"application/vnd.oasis.opendocument.spreadsheet") {
                return ("ods", "Planilha ODF", Document);
            }
            if is(b"application/vnd.oasis.opendocument.presentation") {
                return ("odp", "Apresentação ODF", Document);
            }
            if is(b"application/vnd.oasis.opendocument.graphics") {
                return ("odg", "Desenho ODF", Document);
            }
        }
        match self {
            Names {
                content_types: true,
                word: true,
                ..
            } => {
                if self.macros {
                    ("docm", "Documento do Word com macros", Document)
                } else {
                    ("docx", "Documento do Word", Document)
                }
            }
            Names {
                content_types: true,
                excel: true,
                ..
            } => {
                if self.macros {
                    ("xlsm", "Planilha do Excel com macros", Document)
                } else {
                    ("xlsx", "Planilha do Excel", Document)
                }
            }
            Names {
                content_types: true,
                slides: true,
                ..
            } => {
                if self.macros {
                    ("pptm", "Apresentação do PowerPoint com macros", Document)
                } else {
                    ("pptx", "Apresentação do PowerPoint", Document)
                }
            }
            Names { visio: true, .. } => ("vsdx", "Desenho do Visio", Document),
            Names {
                model3d: true,
                content_types: true,
                ..
            } => ("3mf", "Modelo 3D", Other),
            Names { vsix: true, .. } => ("vsix", "Extensão do Visual Studio", Program),
            Names { nuspec: true, .. } => ("nupkg", "Pacote NuGet", Program),
            Names { appx: true, .. } => ("appx", "Pacote de aplicativo do Windows", Program),
            Names { android: true, .. } => ("apk", "Aplicativo Android", Program),
            Names { manifest: true, .. } => ("jar", "Aplicativo Java", Program),
            Names { kml: true, .. } => ("kmz", "Mapa do Google Earth", Other),
            _ => ("zip", "Arquivo ZIP", Archive),
        }
    }
}

/// Lê até 64 KiB descomprimidos de uma entrada.
fn extract(rd: &Reader<'_>, p: Place) -> Option<Vec<u8>> {
    match p.method {
        0 => rd.vec(p.data, p.size.min(64 * 1024)),
        8 => {
            let mut v = Vec::new();
            inflate(&mut rd.seq(p.data), 64 * 1024, &mut |b| {
                let room = (64 * 1024usize).saturating_sub(v.len());
                v.extend_from_slice(b.get(..b.len().min(room)).unwrap_or(&[]));
            });
            Some(v)
        }
        _ => None,
    }
}

/// Tamanhos de 64 bits no campo extra `0001`.
fn zip64(extra: &[u8], csize: &mut u64, usize_: &mut u64) {
    let mut p = 0usize;
    while let (Ok(id), Ok(len)) = (extra.u16_at(p), extra.u16_at(p + 2)) {
        if id == 1 {
            let mut q = p + 4;
            for v in [usize_, csize] {
                if *v == 0xFFFF_FFFF {
                    if let Ok(x) = extra.u64_at(q) {
                        *v = x;
                        q += 8;
                    }
                }
            }
            return;
        }
        p += 4 + usize::from(len);
    }
}

/// Data do DOS: hora local de quem compactou.
fn dos_time(date: u16, time: u16) -> Option<util::Stamp> {
    let (d, t) = (u32::from(date), u32::from(time));
    util::civil(
        1980 + (d >> 9),
        d >> 5 & 15,
        d & 31,
        t >> 11,
        t >> 5 & 63,
        (t & 31) * 2,
    )
    .map(util::Stamp::local)
}

/// Descritor depois dos dados: com ou sem assinatura, com tamanhos de 32 ou 64 bits.
/// Devolve o fim dele se o tamanho comprimido conferir.
fn descriptor(rd: &Reader<'_>, at: u64, csize: u64) -> Option<(u64, u32)> {
    let base = at
        + if rd.le32(at) == Some(DESCRIPTOR) {
            4
        } else {
            0
        };
    let crc = rd.le32(base)?;
    let next_ok = |p: u64| {
        rd.get::<2>(p) == Some(*b"PK") || rd.le64(p + 8).is_some_and(|_| rd.is(p + 24, b"PK"))
    };
    if rd.le64(base + 4) == Some(csize) && next_ok(base + 20) {
        return Some((base + 20, crc));
    }
    (rd.le32(base + 4).map(u64::from) == Some(csize & 0xFFFF_FFFF)).then_some((base + 12, crc))
}

/// Entrada vazia: o descritor (zerado) vem logo depois do cabeçalho.
fn empty_stream(rd: &Reader<'_>, data: u64) -> bool {
    let base = data
        + if rd.le32(data) == Some(DESCRIPTOR) {
            4
        } else {
            0
        };
    rd.get::<12>(base) == Some([0; 12])
}

/// Procura o fim de uma entrada sem tamanho conhecido e sem compressão que se possa seguir.
fn search_descriptor(rd: &Reader<'_>, data: u64) -> Option<u64> {
    let mut pos = data;
    let mut buf = vec![0u8; 256 * 1024];
    while pos - data < SEARCH_MAX {
        let n = rd.read_direct(pos, &mut buf);
        let b = buf.get(..n)?;
        let mut from = 0usize;
        while let Some(i) = util::find(b.get(from..)?, b"PK\x07\x08") {
            let at = pos + (from + i) as u64;
            if descriptor(rd, at, at - data).is_some() {
                return Some(at);
            }
            from += i + 4;
        }
        if n < buf.len() {
            return None;
        }
        pos += n as u64 - 3;
    }
    None
}

struct Walk {
    /// Fim do último trecho bom.
    good: u64,
    entries: u64,
    damaged: bool,
    names: Names,
    when: Option<util::Stamp>,
    budget: u64,
}

impl Walk {
    /// Percorre uma entrada local. Devolve o início da próxima.
    fn entry(&mut self, rd: &Reader<'_>, pos: u64) -> Option<u64> {
        let h = rd.get::<30>(pos)?;
        let h = h.as_slice();
        let flags = h.u16_at(6).ok()?;
        let method = h.u16_at(8).ok()?;
        let crc = h.u32_at(14).ok()?;
        let mut csize = u64::from(h.u32_at(18).ok()?);
        let mut full = u64::from(h.u32_at(22).ok()?);
        let (nlen, xlen) = (u64::from(h.u16_at(26).ok()?), u64::from(h.u16_at(28).ok()?));
        if nlen == 0 {
            return None;
        }
        let name = rd.vec(pos + 30, nlen)?;
        if name.contains(&0) {
            return None;
        }
        let extra = rd.vec(pos + 30 + nlen, xlen)?;
        zip64(&extra, &mut csize, &mut full);
        let data = pos + 30 + nlen + xlen;
        let encrypted = flags & 1 != 0;
        let streamed = flags & 8 != 0;
        // com descritor e sem tamanho: ou a entrada é vazia, ou é preciso achar o fim dela
        let unknown = streamed && csize == 0 && !empty_stream(rd, data);
        let (end, next) = if unknown {
            if method == 8 && !encrypted {
                let mut c = Crc32::new();
                let z = inflate(&mut rd.seq(data), 1 << 38, &mut |b| c.update(b));
                if !z.ok {
                    self.good = self.good.max(z.end.min(rd.len()));
                    return None;
                }
                self.budget = self.budget.saturating_sub(z.out);
                let (next, crc) = descriptor(rd, z.end, z.end - data)?;
                self.damaged |= crc != c.finish();
                (z.end, next)
            } else {
                let end = search_descriptor(rd, data)?;
                let (next, crc) = descriptor(rd, end, end - data)?;
                let n = end - data;
                self.verify(rd, data, n, n, crc, method, encrypted);
                (end, next)
            }
        } else {
            let end = data.checked_add(csize)?;
            if end > rd.len() {
                self.good = rd.len();
                return None;
            }
            let (next, crc) = if streamed {
                descriptor(rd, end, csize).unwrap_or((end, crc))
            } else {
                (end, crc)
            };
            self.verify(rd, data, csize, full, crc, method, encrypted);
            (end, next)
        };
        self.names.see(
            rd,
            &name,
            self.entries == 0,
            Place {
                data,
                size: end - data,
                method,
            },
        );
        if let Some(t) = dos_time(h.u16_at(12).ok()?, h.u16_at(10).ok()?) {
            if self.when.is_none_or(|w| t.time > w.time) {
                self.when = Some(t);
            }
        }
        self.entries += 1;
        self.good = next;
        Some(next)
    }

    #[allow(clippy::too_many_arguments)]
    fn verify(
        &mut self,
        rd: &Reader<'_>,
        data: u64,
        csize: u64,
        full: u64,
        crc: u32,
        method: u16,
        opaque: bool,
    ) {
        if csize == 0 {
            return;
        }
        let cost = csize.saturating_add(full);
        if opaque || !matches!(method, 0 | 8) || cost > self.budget {
            // sem conferência: pelo menos não pode ser um buraco de zeros
            if method != 0 && csize > 64 * 1024 && rd.zero_percent(data, data + csize) >= 25 {
                self.damaged = true;
            }
            return;
        }
        self.budget -= cost;
        let ok = if method == 0 {
            csize == full && crc32_range(rd, data, csize) == Some(crc)
        } else {
            let mut c = Crc32::new();
            let z = inflate(&mut rd.seq(data), full, &mut |b| c.update(b));
            z.ok && z.out == full && z.end == data + csize && c.finish() == crc
        };
        self.damaged |= !ok;
    }
}

/// Bloco de assinatura do APK, entre as entradas e o diretório central.
fn apk_block(rd: &Reader<'_>, pos: u64) -> Option<u64> {
    let n = rd.le64(pos)?;
    let end = pos.checked_add(8)?.checked_add(n)?;
    (n >= 24 && end <= rd.len() && rd.is(end - 16, b"APK Sig Block 42")).then_some(end)
}

/// Diretório central e registro final. Devolve (fim, tudo confere).
fn directory(rd: &Reader<'_>, start: u64, entries: u64) -> Option<(u64, bool)> {
    let mut pos = start;
    let mut n = 0u64;
    while rd.le32(pos) == Some(CENTRAL) {
        let [a, b, c, d, e, f] = rd.get::<6>(pos + 28)?;
        let var = u64::from(u16::from_le_bytes([a, b]))
            + u64::from(u16::from_le_bytes([c, d]))
            + u64::from(u16::from_le_bytes([e, f]));
        pos += 46 + var;
        n += 1;
    }
    let size = pos - start;
    if rd.le32(pos) == Some(SIGNATURE) {
        pos += 6 + u64::from(rd.le16(pos + 4)?);
    }
    if rd.le32(pos) == Some(EOCD64) {
        pos = pos.checked_add(12)?.checked_add(rd.le64(pos + 4)?)?;
    }
    if rd.le32(pos) == Some(LOCATOR64) {
        pos += 20;
    }
    if rd.le32(pos)? != EOCD {
        return None;
    }
    let total = u64::from(rd.le16(pos + 10)?);
    let csize = u64::from(rd.le32(pos + 12)?);
    let off = u64::from(rd.le32(pos + 16)?);
    let end = pos + 22 + u64::from(rd.le16(pos + 20)?);
    let ok = (total == n & 0xFFFF || total == 0xFFFF)
        && (csize == size || csize == 0xFFFF_FFFF)
        && (off == start || off == 0xFFFF_FFFF)
        && n <= entries
        && n > 0;
    (end <= rd.len()).then_some((end, ok))
}

pub(crate) fn examine(rd: &Reader<'_>) -> Option<Found> {
    let mut w = Walk {
        good: 0,
        entries: 0,
        damaged: false,
        names: Names::default(),
        when: None,
        budget: CHECK_BUDGET,
    };
    let mut pos = 0u64;
    let mut end = None;
    loop {
        match rd.le32(pos) {
            Some(LOCAL) => match w.entry(rd, pos) {
                Some(next) => pos = next,
                None => break,
            },
            Some(CENTRAL) => {
                end = directory(rd, pos, w.entries);
                break;
            }
            Some(EXTRA_DATA) => match rd.le32(pos + 4) {
                Some(n) => pos += 8 + u64::from(n),
                None => break,
            },
            _ => match apk_block(rd, pos) {
                Some(next) => {
                    w.names.android = true;
                    pos = next;
                }
                None => break,
            },
        }
    }
    let (size, quality) = match end {
        Some((e, true)) if !w.damaged => (e, Quality::Complete),
        Some((e, _)) => (e, Quality::Partial),
        None => (w.good, Quality::Partial),
    };
    if w.entries == 0 && size < 64 * 1024 || quality == Quality::Partial && size < 512 {
        return None;
    }
    let (ext, format, category) = w.names.kind();
    let mut f = found(ext, format, category, size, quality);
    f.set_date(w.when);
    if let Some(xml) = w.names.props.and_then(|p| extract(rd, p)) {
        f.title = util::xml_text(&xml, "dc:title").and_then(|t| util::title(&t));
        let date = util::xml_text(&xml, "dcterms:created")
            .or_else(|| util::xml_text(&xml, "meta:creation-date"));
        if let Some(t) = date.and_then(|d| util::parse_date(d.as_bytes())) {
            f.set_date(Some(t));
        }
    }
    Some(f)
}
