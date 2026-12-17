//! O que os dois formatos de pasta (FAT e exFAT) têm em comum: bytes com a posição física de
//! cada entrada, contexto de validação, nomes e datas.

use lazaro_core::FileTime;

use crate::FatKind;

/// Tamanho de uma entrada de diretório, em FAT e em exFAT.
pub(crate) const SLOT: usize = 32;

/// Conteúdo de uma pasta: pedaços do mesmo tamanho (clusters), cada um com sua posição.
#[derive(Debug, Default)]
pub(crate) struct DirData {
    pub bytes: Vec<u8>,
    piece: usize,
    phys: Vec<u64>,
}

impl DirData {
    pub fn new(piece: usize) -> Self {
        DirData {
            bytes: Vec::new(),
            piece: piece.max(1),
            phys: Vec::new(),
        }
    }

    pub fn push(&mut self, phys: u64, data: &[u8]) {
        self.phys.push(phys);
        self.bytes.extend_from_slice(data);
    }

    /// Posição no volume do byte `offset` da pasta.
    pub fn phys(&self, offset: usize) -> u64 {
        let base = self.phys.get(offset / self.piece).copied().unwrap_or(0);
        base.saturating_add((offset % self.piece) as u64)
    }
}

/// Limites do volume usados para recusar lixo.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ParseCtx {
    pub kind: FatKind,
    pub max_cluster: u32,
    /// Bytes da área de dados: nenhum arquivo passa disso.
    pub data_len: u64,
    /// A pasta não passou na conferência (ou foi reaproveitada): só entra entrada impecável.
    pub strict: bool,
}

impl ParseCtx {
    pub fn cluster_ok(&self, cluster: u32) -> bool {
        cluster >= 2 && cluster <= self.max_cluster
    }
}

/// Entrada de diretório decodificada, antes de deduzir onde está o conteúdo.
#[derive(Debug, Clone)]
pub(crate) struct RawItem {
    pub id: u64,
    pub name: String,
    pub name_damaged: bool,
    pub is_dir: bool,
    pub deleted: bool,
    pub size: u64,
    pub valid_len: u64,
    pub created: FileTime,
    pub modified: FileTime,
    pub accessed: FileTime,
    pub first: u32,
    /// FAT32: a metade alta do primeiro cluster está zerada (pode ter sido apagada).
    pub high_zero: bool,
    /// exFAT: conteúdo contíguo, sem cadeia na FAT.
    pub no_fat_chain: bool,
}

const ILLEGAL: &[char] = &['"', '*', '/', ':', '<', '>', '?', '\\', '|'];

/// Nome longo aceitável tal como está.
pub(crate) fn name_is_clean(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name
            .chars()
            .any(|c| c.is_control() || ILLEGAL.contains(&c) || c == char::REPLACEMENT_CHARACTER)
}

/// Troca por `_` o que não pode existir num nome do Windows (o nome vira caminho no destino).
pub(crate) fn sanitize(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| {
            if c.is_control() || ILLEGAL.contains(&c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    match s.as_str() {
        "" | "." | ".." => "_".repeat(s.len().max(1)),
        _ => s,
    }
}

fn days_in_month(year: i64, month: u32) -> u32 {
    match month {
        4 | 6 | 9 | 11 => 30,
        2 if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        2 => 28,
        _ => 31,
    }
}

/// Data e hora do DOS em `FileTime`, sem conversão de fuso: os campos são a hora local de
/// quem gravou, e o resultado os repete como se fossem UTC. `tenths` acrescenta unidades de
/// 10 ms. `None` para campos impossíveis; data zerada ("não informada") vira `FileTime(0)`.
pub(crate) fn dos_time(date: u16, time: u16, tenths: u8) -> Option<FileTime> {
    if date == 0 {
        return Some(FileTime(0));
    }
    let year = i64::from(date >> 9) + 1980;
    let month = u32::from(date >> 5) & 0x0F;
    let day = u32::from(date) & 0x1F;
    let hour = u64::from(time >> 11);
    let minute = u64::from(time >> 5) & 0x3F;
    let second = (u64::from(time) & 0x1F) * 2;
    if hour > 23 || minute > 59 || second > 59 || tenths > 199 {
        return None;
    }
    if day > days_in_month(year, month) {
        return None;
    }
    let midnight = FileTime::from_ymd(year, month, day)?;
    let ms10 = (hour * 3600 + minute * 60 + second) * 100 + u64::from(tenths);
    midnight.0.checked_add(ms10 * 100_000).map(FileTime)
}

/// Metade superior da página de código 850, a OEM do Windows em português.
const CP850: [char; 128] = [
    'Ç', 'ü', 'é', 'â', 'ä', 'à', 'å', 'ç', 'ê', 'ë', 'è', 'ï', 'î', 'ì', 'Ä', 'Å', //
    'É', 'æ', 'Æ', 'ô', 'ö', 'ò', 'û', 'ù', 'ÿ', 'Ö', 'Ü', 'ø', '£', 'Ø', '×', 'ƒ', //
    'á', 'í', 'ó', 'ú', 'ñ', 'Ñ', 'ª', 'º', '¿', '®', '¬', '½', '¼', '¡', '«', '»', //
    '░', '▒', '▓', '│', '┤', 'Á', 'Â', 'À', '©', '╣', '║', '╗', '╝', '¢', '¥', '┐', //
    '└', '┴', '┬', '├', '─', '┼', 'ã', 'Ã', '╚', '╔', '╩', '╦', '╠', '═', '╬', '¤', //
    'ð', 'Ð', 'Ê', 'Ë', 'È', 'ı', 'Í', 'Î', 'Ï', '┘', '┌', '█', '▄', '¦', 'Ì', '▀', //
    'Ó', 'ß', 'Ô', 'Ò', 'õ', 'Õ', 'µ', 'þ', 'Þ', 'Ú', 'Û', 'Ù', 'ý', 'Ý', '¯', '´', //
    '\u{AD}', '±', '‗', '¾', '¶', '§', '÷', '¸', '°', '¨', '·', '¹', '³', '²', '■', '\u{A0}',
];

pub(crate) fn oem_char(b: u8) -> char {
    match b.checked_sub(0x80) {
        None => char::from(b),
        Some(i) => CP850.get(usize::from(i)).copied().unwrap_or('_'),
    }
}

/// Byte OEM de um caractere, se existir na página 850.
#[cfg(any(test, feature = "testvol"))]
pub(crate) fn oem_byte(c: char) -> Option<u8> {
    if c.is_ascii() {
        return u8::try_from(c).ok();
    }
    let i = CP850.iter().position(|&x| x == c)?;
    u8::try_from(i + 0x80).ok()
}

pub(crate) fn oem_text(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| oem_char(b)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn datas_do_dos() {
        // 2026-12-16 20:10:42 + 1,5 s
        let date = ((2026 - 1980) << 9) | (12 << 5) | 16;
        let time = (20 << 11) | (10 << 5) | 21;
        let t = dos_time(date, time, 150).unwrap();
        assert_eq!(t.to_string(), "2026-12-16 20:10:43");
        assert_eq!(t.subsec_nanos(), 500_000_000);
        assert_eq!(dos_time(0, 0, 0), Some(FileTime(0)));
        assert_eq!(dos_time((1 << 9) | (2 << 5) | 30, 0, 0), None); // 30 de fevereiro
        assert_eq!(dos_time(date, 24 << 11, 0), None);
        assert_eq!(dos_time(date, 60 << 5, 0), None);
        assert_eq!(dos_time((1 << 9) | (13 << 5) | 1, 0, 0), None);
        assert_eq!(dos_time((1 << 9) | (1 << 5), 0, 0), None);
    }

    #[test]
    fn pagina_850() {
        assert_eq!(oem_text(b"A\x80\xC7O"), "AÇÃO");
        assert_eq!(oem_byte('Ã'), Some(0xC7));
        assert_eq!(oem_byte('Õ'), Some(0xE5));
        assert_eq!(oem_byte('■'), Some(0xFE));
        assert_eq!(oem_byte('漢'), None);
    }

    #[test]
    fn nomes() {
        assert!(name_is_clean("férias 2024.jpg"));
        assert!(!name_is_clean("a/b"));
        assert!(!name_is_clean(".."));
        assert_eq!(sanitize("..\\x:y"), ".._x_y");
        assert_eq!(sanitize(".."), "__");
        assert_eq!(sanitize(""), "_");
    }
}
