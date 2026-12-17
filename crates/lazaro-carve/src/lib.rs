//! Busca profunda: reconhece arquivos pelo conteúdo e descobre onde eles terminam.
//!
//! O sistema de arquivos não participa: a varredura passa pelo espaço livre, testa cada
//! possível início e percorre a estrutura do formato até o fim. O tamanho nunca é um chute
//! do tipo "até o próximo cabeçalho": sai do próprio arquivo.
//!
//! * [`is_candidate`]: teste barato do início;
//! * [`examine`]: percorre um candidato e devolve formato, tamanho e integridade;
//! * [`scan`]: varre as faixas livres de uma fonte e entrega os arquivos achados.
//!
//! Tudo que vem do disco é entrada hostil: nenhum parser entra em pânico, aloca sem teto ou
//! deixa de avançar por causa de um byte corrompido.

#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::indexing_slicing,
        clippy::panic
    )
)]

mod archive;
mod check;
mod disk;
mod flac;
mod inflate;
mod isobmff;
mod jpeg;
mod matroska;
mod mp3;
mod ogg;
mod ole;
mod pdf;
mod program;
mod raster;
mod riff;
mod scan;
mod stream;
mod tiff;
mod util;
mod video;
mod zip;

#[cfg(test)]
mod tests;

use lazaro_core::{BlockSource, ByteRange, FileTime, SourceError};

pub use stream::MemStream;

use stream::Reader;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Category {
    Image,
    Video,
    Audio,
    Document,
    Archive,
    Program,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Quality {
    /// Estrutura percorrida do começo ao fim: tamanho e integridade conferidos.
    Complete,
    /// Início válido e tamanho declarado pelo formato, sem como conferir o miolo.
    Declared,
    /// Início válido, mas a estrutura quebra antes do fim (fragmentado ou sobrescrito).
    Partial,
}

/// Conteúdo lógico a examinar: começa no primeiro byte do candidato.
pub trait Stream {
    /// Bytes disponíveis a partir do início.
    fn len(&self) -> u64;
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// Lê até `buf.len()` bytes; devolve quantos leu (menos só no fim).
    fn read_at(&self, off: u64, buf: &mut [u8]) -> Result<usize, SourceError>;
}

/// O que se descobriu sobre um candidato.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub ext: &'static str,
    /// Nome do formato para o usuário (ex.: "Imagem JPEG").
    pub format: &'static str,
    pub category: Category,
    pub size: u64,
    pub quality: Quality,
    /// Título, se o arquivo trouxer um nos metadados.
    pub title: Option<String>,
    /// Data interna (EXIF, criação do MP4...), se houver.
    pub when: Option<FileTime>,
    /// `when` é hora local, sem fuso.
    pub when_local: bool,
    pub dimensions: Option<(u32, u32)>,
}

fn found(
    ext: &'static str,
    format: &'static str,
    category: Category,
    size: u64,
    quality: Quality,
) -> Found {
    Found {
        ext,
        format,
        category,
        size,
        quality,
        title: None,
        when: None,
        when_local: false,
        dimensions: None,
    }
}

impl Found {
    /// Único ponto que preenche a data: a marca de hora local vem junto com o valor.
    fn set_date(&mut self, s: Option<util::Stamp>) {
        self.when = s.map(|s| s.time);
        self.when_local = s.is_some_and(|s| s.local);
    }
}

/// Arquivo achado pela busca profunda.
#[derive(Debug, Clone)]
pub struct Carved {
    pub found: Found,
    /// Faixas físicas na fonte, em ordem, somando `found.size`.
    pub extents: Vec<ByteRange>,
}

type Parser = fn(&Reader<'_>) -> Option<Found>;

/// Escolhe quem examina, pelo início do conteúdo. Assinaturas fracas (dois ou três bytes) só
/// passam com mais provas no mesmo cabeçalho.
fn parser(h: &[u8]) -> Option<Parser> {
    let first = *h.first()?;
    let at = |m: &[u8]| h.starts_with(m);
    let p: Option<Parser> = match first {
        0xFF if jpeg::is_head(h) => Some(jpeg::examine),
        0xFF if mp3::is_head(h) => Some(mp3::examine),
        0x89 if at(&raster::PNG_SIG) => Some(raster::png),
        b'G' if at(b"GIF87a") || at(b"GIF89a") => Some(raster::gif),
        b'B' if raster::is_bmp_head(h) => Some(raster::bmp),
        b'8' if at(b"8BPS\0") => Some(raster::psd),
        b'I' | b'M' if tiff::is_head(h) => Some(tiff::examine),
        b'I' if at(b"ID3") => Some(mp3::examine),
        b'M' if program::is_pe_head(h) => Some(program::pe),
        b'M' if at(b"MThd\0\0\0\x06") => Some(ogg::midi),
        b'M' if at(b"MSCF\0\0\0\0") => Some(archive::cab),
        b'M' if at(b"MSWIM\0\0\0") => Some(disk::wim),
        b'R' | b'B' if riff::is_head(h) => Some(riff::examine),
        b'R' if at(&archive::RAR5) => Some(archive::rar5),
        b'R' if at(&archive::RAR4) => Some(archive::rar4),
        0x1A if at(&[0x1A, 0x45, 0xDF, 0xA3]) => Some(matroska::examine),
        0x30 if at(&video::ASF_HEADER) => Some(video::asf),
        b'F' if at(b"FLV\x01") => Some(video::flv),
        b'f' if at(b"fLaC\0\0\0\x22") || at(b"fLaC\x80\0\0\x22") => Some(|rd| flac::examine(rd, 0)),
        b'O' if at(b"OggS\0\x02") => Some(ogg::examine),
        b'%' if at(b"%PDF-") => Some(pdf::pdf),
        b'{' if at(b"{\\rtf") => Some(pdf::rtf),
        0xD0 if ole::is_head(h) => Some(ole::examine),
        b'P' if zip::is_head(h) => Some(zip::examine),
        b'7' if at(&archive::SEVENZ) => Some(archive::sevenz),
        0x1F if archive::is_gz_head(h) => Some(archive::gzip),
        b'c' if at(b"conectix") => Some(disk::vhd),
        b'v' if at(b"vhdxfile") => Some(disk::vhdx),
        b'S' if at(b"SQLite format 3\0") => Some(program::sqlite),
        0x4C if at(&program::LNK) => Some(program::lnk),
        b'!' if at(b"!BDN") => Some(disk::pst),
        0 if video::is_ps_head(h) => Some(video::mpeg_ps),
        0 if raster::is_ico_head(h) => Some(raster::ico),
        0 | b'O' | b't' if program::is_font_head(h) => Some(program::font),
        _ => None,
    };
    p.or_else(|| {
        if isobmff::is_head(h) {
            Some(isobmff::examine)
        } else if (first == 0x47 || h.get(4) == Some(&0x47)) && video::is_ts_head(h) {
            Some(video::mpeg_ts)
        } else if archive::is_tar_head(h) {
            Some(archive::tar)
        } else {
            None
        }
    })
}

/// Posição do descritor de volume de uma imagem ISO.
const ISO_AT: usize = 0x8000;

/// Teste rápido do início (até 4 KiB): vale a pena examinar?
///
/// Imagens ISO só se identificam 32 KiB depois do início: são reconhecidas aqui se `head`
/// chegar até lá, e [`scan`] e [`examine`] sempre as procuram.
pub fn is_candidate(head: &[u8]) -> bool {
    parser(head).is_some() || head.get(ISO_AT..).is_some_and(disk::is_iso_descriptor)
}

/// Examina um candidato e descobre formato, tamanho e integridade.
pub fn examine(s: &dyn Stream) -> Option<Found> {
    let rd = Reader::new(s);
    let head = rd.vec_upto(0, 4096);
    let f = parser(&head)
        .and_then(|p| p(&rd))
        // só zeros depois do cabeçalho: o conteúdo não está mais aqui
        .filter(|f| f.size <= 64 || rd.zero_percent(64, f.size) < 100)
        .or_else(|| disk::iso(&rd))?;
    (f.size > 0 && f.size <= rd.len()).then_some(f)
}

pub struct ScanConfig<'a> {
    /// Faixas físicas a varrer, em ordem crescente e sem sobreposição.
    pub ranges: &'a [ByteRange],
    /// Passo entre possíveis inícios (tamanho do cluster, ou setor em discos sem formato).
    pub step: u64,
    /// Inícios já conhecidos (arquivos achados pelo sistema de arquivos): não repetir.
    pub skip: &'a (dyn Fn(u64) -> bool + Sync),
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ScanProgress {
    pub done: u64,
    pub total: u64,
    pub found: u64,
    pub unreadable: u64,
    pub zero: u64,
}

/// Varre as faixas e chama `on_found` para cada arquivo, em ordem de posição.
///
/// Um arquivo que atravessa o fim de uma faixa continua na seguinte: é assim que voltam
/// inteiros os que estavam fragmentados em volta de áreas ocupadas. Depois de um arquivo
/// [`Quality::Complete`] a varredura salta para o fim dele.
pub fn scan(
    src: &dyn BlockSource,
    cfg: &ScanConfig<'_>,
    on_found: &mut dyn FnMut(Carved),
    progress: &mut dyn FnMut(ScanProgress),
    stop: &dyn Fn() -> bool,
) -> Result<ScanProgress, SourceError> {
    scan::run(src, cfg, on_found, progress, stop)
}
