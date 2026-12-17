//! Pastas de FAT12/16/32: entradas curtas (8.3), nomes longos e entradas apagadas.
//!
//! Apagar um arquivo troca por `0xE5` o primeiro byte da entrada curta e de cada peça do nome
//! longo. Na curta, isso destrói a primeira letra do nome; nas longas, o número de ordem. A
//! ordem física resolve as longas, e a soma de verificação que elas guardam permite calcular
//! a letra perdida.

use lazaro_core::LeBytes;
use lazaro_core::text::utf16le_lossy;

use crate::FatKind;
use crate::dir::{
    DirData, ParseCtx, RawItem, SLOT, dos_time, name_is_clean, oem_char, oem_text, sanitize,
};

const DELETED: u8 = 0xE5;
const ATTR_VOLUME: u8 = 0x08;
const ATTR_DIR: u8 = 0x10;
const ATTR_LONG: u8 = 0x0F;
/// Um nome longo tem no máximo 255 unidades, em peças de 13.
const MAX_PIECES: usize = 20;
const PIECE_UNITS: usize = 13;

/// Peça de nome longo.
#[derive(Debug, Clone)]
struct Piece {
    order: u8,
    checksum: u8,
    /// Unidades UTF-16LE antes do terminador.
    text: Vec<u8>,
    /// Tinha terminador ou preenchimento: só a última peça do nome tem.
    terminated: bool,
}

impl Piece {
    /// `None` se os campos fixos ou o preenchimento não forem os de uma peça verdadeira.
    fn parse(slot: &[u8]) -> Option<Piece> {
        if slot.u8_at(12).ok()? != 0 || slot.u16_at(26).ok()? != 0 {
            return None;
        }
        let mut text = Vec::with_capacity(PIECE_UNITS * 2);
        let mut terminated = false;
        for (at, len) in [(1usize, 10usize), (14, 12), (28, 4)] {
            for unit in slot.bytes_at(at, len).ok()?.chunks_exact(2) {
                if terminated {
                    if unit != [0xFF, 0xFF] {
                        return None;
                    }
                } else if unit == [0, 0] {
                    terminated = true;
                } else {
                    text.extend_from_slice(unit);
                }
            }
        }
        if text.is_empty() {
            return None;
        }
        Some(Piece {
            order: slot.u8_at(0).ok()?,
            checksum: slot.u8_at(13).ok()?,
            text,
            terminated,
        })
    }

    fn deleted(&self) -> bool {
        self.order == DELETED
    }
}

/// Soma de verificação do nome curto guardada em cada peça do nome longo.
pub(crate) fn short_checksum(raw: &[u8]) -> u8 {
    raw.iter()
        .take(11)
        .fold(0u8, |s, &b| s.rotate_right(1).wrapping_add(b))
}

/// Primeiro byte do nome curto que produz `checksum` com os outros dez. A soma é inversível,
/// então sempre existe exatamente um.
fn infer_first_byte(raw: &[u8], checksum: u8) -> u8 {
    raw.iter()
        .take(11)
        .skip(1)
        .rev()
        .fold(checksum, |s, &b| s.wrapping_sub(b).rotate_left(1))
}

/// Byte permitido num nome curto.
fn short_byte_ok(b: u8) -> bool {
    b >= 0x20
        && b != 0x7F
        && !matches!(
            b,
            b'"' | b'*'
                | b'+'
                | b','
                | b'.'
                | b'/'
                | b':'
                | b';'
                | b'<'
                | b'='
                | b'>'
                | b'?'
                | b'['
                | b'\\'
                | b']'
                | b'|'
        )
}

/// Nome curto legível. `first` substitui o primeiro caractere quando ele se perdeu.
fn short_name(raw: &[u8], case: u8, first: Option<char>) -> String {
    let part = |from: usize, to: usize, lower: bool| -> String {
        let bytes = raw.get(from..to).unwrap_or(&[]);
        let end = bytes.iter().rposition(|&b| b != b' ').map_or(0, |p| p + 1);
        let text = oem_text(bytes.get(..end).unwrap_or(&[]));
        if lower { text.to_lowercase() } else { text }
    };
    // bits 3 e 4: nome e extensão em minúsculas (Windows NT, sem gravar nome longo)
    let lower_base = case & 0x08 != 0;
    let mut name = match first {
        Some(c) => {
            let mut s = String::from(c);
            s.push_str(&part(1, 8, lower_base));
            s
        }
        None => part(0, 8, lower_base),
    };
    let ext = part(8, 11, case & 0x10 != 0);
    if !ext.is_empty() {
        name.push('.');
        name.push_str(&ext);
    }
    name
}

/// A primeira letra do nome curto, calculada pela soma, combina com o nome longo?
fn first_byte_fits(b0: u8, long: &str) -> bool {
    if b0 == b' ' || !short_byte_ok(b0) || b0.is_ascii_lowercase() {
        return false;
    }
    let Some(c) = long.chars().find(|c| !matches!(c, '.' | ' ')) else {
        return false;
    };
    if !c.is_ascii() {
        // a conversão depende da página de código de quem gravou: basta ser um byte válido
        return true;
    }
    let up = c.to_ascii_uppercase() as u8;
    if short_byte_ok(up) {
        b0 == up
    } else {
        b0 == b'_'
    }
}

/// Nome longo de uma entrada viva: numeração 1, 2, 3… subindo até a peça marcada como última.
fn live_long_name(pieces: &[Piece], checksum: u8) -> Option<String> {
    let mut text = Vec::new();
    for (i, p) in pieces.iter().rev().enumerate() {
        let order = usize::from(p.order & 0x3F);
        if p.deleted() || p.checksum != checksum || order != i + 1 || i >= MAX_PIECES {
            return None;
        }
        text.extend_from_slice(&p.text);
        if p.order & 0x40 != 0 {
            return Some(utf16le_lossy(&text));
        }
        if p.terminated {
            return None;
        }
    }
    None
}

/// Nome longo de uma entrada apagada. Devolve o nome e se ele ficou incompleto.
fn deleted_long_name(pieces: &[Piece], raw: &[u8]) -> Option<(String, bool)> {
    let checksum = pieces.last()?.checksum;
    let mut text = Vec::new();
    let mut complete = false;
    for (i, p) in pieces.iter().rev().take(MAX_PIECES).enumerate() {
        if p.checksum != checksum {
            break;
        }
        // há quem marque só a entrada curta: nesse caso a numeração ainda vale
        if !p.deleted() && usize::from(p.order & 0x3F) != i + 1 {
            break;
        }
        text.extend_from_slice(&p.text);
        if p.terminated || (!p.deleted() && p.order & 0x40 != 0) {
            complete = true;
            break;
        }
    }
    let name = utf16le_lossy(&text);
    if !name_is_clean(&name) || !first_byte_fits(infer_first_byte(raw, checksum), &name) {
        return None;
    }
    if complete {
        return Some((name, false));
    }
    // Sem terminador: ou o nome tem múltiplo exato de 13 letras, ou as últimas peças foram
    // sobrescritas. A extensão do nome curto desempata.
    let short_ext = short_name(raw, 0x10, Some('_'))
        .split_once('.')
        .map(|(_, e)| e.to_string());
    if extension_fits(short_ext.as_deref().unwrap_or(""), &name) {
        return Some((name, false));
    }
    Some(match short_ext {
        Some(e) => (format!("{name}.{e}"), true),
        None => (name, true),
    })
}

/// A extensão curta é a que o Windows tiraria do nome longo?
fn extension_fits(short: &str, long: &str) -> bool {
    let ext = match long.trim_start_matches(['.', ' ']).rsplit_once('.') {
        Some((_, e)) => e,
        None => "",
    };
    let mut want = ext.chars().filter(|&c| c != ' ').take(3);
    let mut have = short.chars();
    loop {
        match (want.next(), have.next()) {
            (None, None) => return true,
            (Some(w), Some(h)) => {
                // fora do ASCII a letra curta depende da página de código: qualquer uma serve
                let same = !w.is_ascii()
                    || h.eq_ignore_ascii_case(&w)
                    || (h == '_' && !short_byte_ok(w as u8));
                if !same {
                    return false;
                }
            }
            _ => return false,
        }
    }
}

/// `.` e `..`, inclusive marcados como apagados.
fn is_dot(slot: &[u8]) -> bool {
    if slot.u8_at(11).unwrap_or(0) & ATTR_DIR == 0 {
        return false;
    }
    let name = slot.get(..11).unwrap_or(&[]);
    let rest_blank = |from: usize| {
        name.get(from..)
            .is_some_and(|r| !r.is_empty() && r.iter().all(|&b| b == b' '))
    };
    match (name.first(), name.get(1)) {
        (Some(b'.' | &DELETED), Some(b'.')) => rest_blank(2),
        (Some(b'.'), Some(b' ')) => rest_blank(1),
        _ => false,
    }
}

/// Campos numéricos da entrada curta.
struct Fields {
    attr: u8,
    size: u32,
    first: u32,
    high: u16,
    date: u16,
}

fn fields(slot: &[u8], kind: FatKind) -> Option<Fields> {
    // fora do FAT32 este campo guarda outra coisa (atributos estendidos)
    let high = if kind == FatKind::Fat32 {
        slot.u16_at(20).ok()?
    } else {
        0
    };
    let low = slot.u16_at(26).ok()?;
    Some(Fields {
        attr: slot.u8_at(11).ok()?,
        size: slot.u32_at(28).ok()?,
        first: ((u32::from(high) << 16) | u32::from(low)) & 0x0FFF_FFFF,
        high,
        date: slot.u16_at(24).ok()?,
    })
}

/// Entrada curta impecável, como só uma gravada de verdade seria.
fn strictly_plausible(slot: &[u8], f: &Fields, ctx: &ParseCtx) -> bool {
    let is_dir = f.attr & ATTR_DIR != 0;
    let date_ok = f.date != 0
        && dos_time(f.date, slot.u16_at(22).unwrap_or(u16::MAX), 0).is_some()
        && dos_time(
            slot.u16_at(16).unwrap_or(0),
            slot.u16_at(14).unwrap_or(0),
            slot.u8_at(13).unwrap_or(0),
        )
        .is_some()
        && dos_time(slot.u16_at(18).unwrap_or(0), 0, 0).is_some();
    let place_ok = if is_dir {
        f.size == 0 && ctx.cluster_ok(f.first)
    } else if f.size == 0 {
        f.first == 0 || ctx.cluster_ok(f.first)
    } else {
        // a metade alta pode ter sido zerada ao apagar
        ctx.cluster_ok(f.first) || (ctx.kind == FatKind::Fat32 && f.high == 0 && f.first < 2)
    };
    date_ok && place_ok && slot.u8_at(12).unwrap_or(0xFF) & !0x18 == 0
}

/// Decodifica uma entrada curta com as peças que vieram logo antes dela.
fn short_entry(
    slot: &[u8],
    pieces: &[Piece],
    id: u64,
    after_end: bool,
    ctx: &ParseCtx,
) -> Option<RawItem> {
    let b0 = slot.u8_at(0).ok()?;
    let f = fields(slot, ctx.kind)?;
    let marked = b0 == DELETED;
    let deleted = marked || after_end;
    let strict = ctx.strict || after_end;
    if f.attr & ATTR_VOLUME != 0 || is_dot(slot) {
        return None;
    }
    let mut raw: [u8; 11] = slot.array_at(0).ok()?;
    let size = u64::from(f.size);
    let tail_ok = raw.iter().skip(1).all(|&b| short_byte_ok(b));
    let head_ok = marked || b0 == 0x05 || (b0 != b' ' && short_byte_ok(b0));
    if deleted || strict {
        if !tail_ok || !head_ok || f.attr & 0xC0 != 0 || size > ctx.data_len {
            return None;
        }
        if strict && !strictly_plausible(slot, &f, ctx) {
            return None;
        }
    } else if raw.iter().all(|&b| b == b' ') {
        return None;
    }
    let case = slot.u8_at(12).ok()?;
    let (name, damaged) = if marked {
        match deleted_long_name(pieces, &raw) {
            Some(n) => n,
            None => (short_name(&raw, case, Some('_')), true),
        }
    } else {
        if b0 == 0x05 {
            // 0x05 representa um 0xE5 verdadeiro, que se confundiria com "apagado"
            if let Some(b) = raw.first_mut() {
                *b = DELETED;
            }
        }
        // a soma é feita sobre os bytes gravados, com o 0x05
        let sum = short_checksum(slot.get(..11)?);
        match live_long_name(pieces, sum) {
            Some(n) => (n, false),
            None => (short_name(&raw, case, None), false),
        }
    };
    let name = sanitize(&name);
    let is_dir = f.attr & ATTR_DIR != 0;
    let time = |date: usize, time: usize, tenths: usize| {
        let d = slot.u16_at(date).unwrap_or(0);
        let t = if time == 0 {
            0
        } else {
            slot.u16_at(time).unwrap_or(0)
        };
        let c = if tenths == 0 {
            0
        } else {
            slot.u8_at(tenths).unwrap_or(0)
        };
        dos_time(d, t, c)
            .or_else(|| dos_time(d, t, 0))
            .unwrap_or_default()
    };
    Some(RawItem {
        id,
        name,
        name_damaged: damaged,
        is_dir,
        deleted,
        size: if is_dir { 0 } else { size },
        valid_len: if is_dir { 0 } else { size },
        created: time(16, 14, 13),
        modified: time(24, 22, 0),
        accessed: time(18, 0, 0),
        first: f.first,
        high_zero: ctx.kind == FatKind::Fat32 && f.high == 0,
        no_fat_chain: false,
    })
}

/// Percorre uma pasta inteira, inclusive depois da marca de fim.
pub(crate) fn parse(dir: &DirData, ctx: &ParseCtx, out: &mut Vec<RawItem>) {
    let mut pieces: Vec<Piece> = Vec::new();
    let mut ended = false;
    // antes de um `..` só pode vir o `.`, mesmo que a marca de apagado o tenha encoberto
    let skip_first = dir.bytes.get(SLOT..2 * SLOT).is_some_and(is_dot);
    for (i, slot) in dir.bytes.chunks_exact(SLOT).enumerate() {
        if i == 0 && skip_first {
            continue;
        }
        if slot.first() == Some(&0) {
            ended = true;
            pieces.clear();
            continue;
        }
        if slot.u8_at(11).unwrap_or(0) & 0x3F == ATTR_LONG {
            match Piece::parse(slot) {
                Some(p) => {
                    if pieces.len() >= MAX_PIECES {
                        pieces.remove(0);
                    }
                    pieces.push(p);
                }
                None => pieces.clear(),
            }
            continue;
        }
        if let Some(item) = short_entry(slot, &pieces, dir.phys(i * SLOT), ended, ctx) {
            out.push(item);
        }
        pieces.clear();
    }
}

/// Rótulo do volume guardado na raiz.
pub(crate) fn volume_label(bytes: &[u8]) -> Option<String> {
    for slot in bytes.chunks_exact(SLOT) {
        match slot.first() {
            Some(0) | None => return None,
            Some(&DELETED) => continue,
            _ => {}
        }
        let attr = slot.u8_at(11).unwrap_or(0);
        if attr & 0x3F != ATTR_LONG && attr & ATTR_VOLUME != 0 && attr & ATTR_DIR == 0 {
            return label_text(slot.get(..11)?);
        }
    }
    None
}

/// Rótulo de 11 bytes OEM, sem os espaços do fim; vazio ou "NO NAME" não contam.
pub(crate) fn label_text(raw: &[u8]) -> Option<String> {
    let mut text: String = raw.iter().map(|&b| oem_char(b)).collect();
    text.truncate(text.trim_end_matches([' ', '\0']).len());
    if text.is_empty() || text == "NO NAME" || text.chars().any(char::is_control) {
        return None;
    }
    Some(text)
}

/// Alvos do `.` e do `..` que abrem toda subpasta; `None` se os bytes não começam com eles.
/// Fora do FAT32 só os 16 bits baixos significam alguma coisa.
pub(crate) fn dot_targets(bytes: &[u8], kind: FatKind) -> Option<(u32, u32)> {
    let dot = |at: usize, name: &[u8; 11]| -> Option<u32> {
        let slot = bytes.get(at..at + SLOT)?;
        let f = fields(slot, kind)?;
        // o primeiro byte pode ter virado 0xE5
        let same = slot
            .iter()
            .zip(name)
            .enumerate()
            .all(|(i, (a, b))| a == b || (i == 0 && *a == DELETED));
        (same && f.attr & ATTR_DIR != 0 && f.attr & ATTR_VOLUME == 0).then_some(f.first)
    };
    Some((dot(0, b".          ")?, dot(SLOT, b"..         ")?))
}

/// O cluster parece a continuação de uma pasta? Toda entrada não vazia precisa ser uma peça
/// de nome ou uma entrada curta impecável, e não pode começar outra pasta.
pub(crate) fn looks_like_continuation(bytes: &[u8], ctx: &ParseCtx) -> bool {
    let strict = ParseCtx {
        strict: true,
        ..*ctx
    };
    let mut found = false;
    for (i, slot) in bytes.chunks_exact(SLOT).enumerate() {
        if slot.first() == Some(&0) {
            if i == 0 || slot.iter().any(|&b| b != 0) {
                return false;
            }
            continue;
        }
        if is_dot(slot) {
            return false;
        }
        let ok = if slot.u8_at(11).unwrap_or(0) & 0x3F == ATTR_LONG {
            Piece::parse(slot).is_some()
        } else {
            short_entry(slot, &[], 0, false, &strict).is_some()
        };
        if !ok {
            return false;
        }
        found = true;
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn soma_e_letra_perdida() {
        for name in [
            b"FOTO    JPG",
            b"RELAT~1 PDF",
            b"\x90PICOS~1TXT",
            b"A          ",
        ] {
            let sum = short_checksum(name);
            assert_eq!(infer_first_byte(name, sum), name[0]);
        }
        // exemplo conhecido da especificação da Microsoft
        assert_eq!(short_checksum(b"THEQUI~1FOX"), {
            let mut s = 0u8;
            for &b in b"THEQUI~1FOX" {
                s = ((s & 1) << 7).wrapping_add(s >> 1).wrapping_add(b);
            }
            s
        });
    }

    #[test]
    fn nomes_curtos() {
        assert_eq!(short_name(b"FOTO    JPG", 0, None), "FOTO.JPG");
        assert_eq!(short_name(b"FOTO    JPG", 0x18, None), "foto.jpg");
        assert_eq!(short_name(b"FOTO    JPG", 0x10, None), "FOTO.jpg");
        assert_eq!(short_name(b"\xE5OTO    JPG", 0, Some('_')), "_OTO.JPG");
        assert_eq!(short_name(b"LEIAME     ", 0, None), "LEIAME");
        assert_eq!(short_name(b"A\x80\xC7O    TXT", 0x08, None), "ação.TXT");
        assert_eq!(short_name(b"\xE5       TXT", 0, Some('_')), "_.TXT");
    }

    #[test]
    fn primeira_letra() {
        assert!(first_byte_fits(b'F', "foto.jpg"));
        assert!(!first_byte_fits(b'G', "foto.jpg"));
        assert!(first_byte_fits(b'G', ".gitignore"));
        assert!(first_byte_fits(b'_', "[x].txt"));
        assert!(first_byte_fits(0x90, "épico.txt"));
        assert!(!first_byte_fits(0x01, "épico.txt"));
    }

    #[test]
    fn extensoes() {
        assert!(extension_fits("jpe", "foto.jpeg"));
        assert!(extension_fits("c__", "fonte.c++"));
        assert!(extension_fits("", ".configuração"));
        assert!(extension_fits("", "sem nada"));
        assert!(extension_fits("_bc", "x.ábc"));
        assert!(!extension_fits("xls", "relatório anual de"));
        assert!(!extension_fits("", "a.b"));
    }
}
