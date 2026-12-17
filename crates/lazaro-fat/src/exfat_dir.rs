//! Pastas do exFAT: conjuntos de entradas (arquivo, fluxo e nome), vivos ou apagados.
//!
//! Apagar só desliga o bit `InUse` (0x80) do tipo de cada entrada: nome inteiro, datas,
//! tamanho, primeiro cluster e a garantia de contiguidade continuam lá.

use lazaro_core::text::utf16le_lossy;
use lazaro_core::{FileTime, LeBytes};

use crate::dir::{DirData, ParseCtx, RawItem, SLOT, dos_time, name_is_clean, sanitize};

const IN_USE: u8 = 0x80;
/// Tipos sem o bit `InUse`.
const T_FILE: u8 = 0x05;
const T_STREAM: u8 = 0x40;
const T_NAME: u8 = 0x41;
const T_BITMAP: u8 = 0x81;
const T_LABEL: u8 = 0x83;
const NAME_UNITS: usize = 15;
/// Uma entrada de fluxo e até 17 de nome.
const MAX_SECONDARY: usize = 18;

/// Entrada secundária que pode fazer parte do conjunto de um arquivo (sem `InUse`).
fn is_secondary(kind: u8) -> bool {
    matches!(kind & !IN_USE, 0x40 | 0x41 | 0x60 | 0x61)
}

/// Soma de verificação do conjunto, calculada como se todas as entradas estivessem em uso.
pub(crate) fn set_checksum(set: &[u8]) -> u16 {
    let mut sum: u16 = 0;
    for (i, &b) in set.iter().enumerate() {
        if i == 2 || i == 3 {
            continue;
        }
        let b = if i % SLOT == 0 { b | IN_USE } else { b };
        sum = sum.rotate_right(1).wrapping_add(u16::from(b));
    }
    sum
}

/// Data do exFAT em `FileTime`. Com deslocamento de fuso gravado, o resultado é UTC de
/// verdade; sem ele, fica a hora local de quem gravou. `None` para campos impossíveis.
pub(crate) fn exfat_time(stamp: u32, tenths: u8, offset: u8) -> Option<FileTime> {
    let t = dos_time((stamp >> 16) as u16, (stamp & 0xFFFF) as u16, tenths)?;
    if t.is_zero() || offset & 0x80 == 0 {
        return Some(t);
    }
    // 7 bits com sinal, em passos de 15 minutos
    let quarters = i64::from(((offset << 1) as i8) >> 1);
    let shift = quarters * 15 * 60 * 10_000_000;
    i64::try_from(t.0)
        .ok()?
        .checked_sub(shift)
        .and_then(|v| u64::try_from(v).ok())
        .map(FileTime)
}

struct Stream {
    flags: u8,
    name_len: usize,
    valid_len: u64,
    first: u32,
    data_len: u64,
}

impl Stream {
    fn parse(slot: &[u8]) -> Option<Stream> {
        Some(Stream {
            flags: slot.u8_at(1).ok()?,
            name_len: usize::from(slot.u8_at(3).ok()?),
            valid_len: slot.u64_at(8).ok()?,
            first: slot.u32_at(20).ok()?,
            data_len: slot.u64_at(24).ok()?,
        })
    }

    fn plausible(&self, ctx: &ParseCtx) -> bool {
        let place_ok = if self.data_len == 0 {
            self.first == 0 || ctx.cluster_ok(self.first)
        } else {
            self.flags & 1 != 0 && ctx.cluster_ok(self.first)
        };
        self.flags & !3 == 0
            && self.name_len > 0
            && self.valid_len <= self.data_len
            && self.data_len <= ctx.data_len
            && place_ok
    }
}

/// Junta os pedaços de nome consecutivos a partir de `slots`. Devolve o nome e se faltou.
fn collect_name<'s>(
    slots: impl Iterator<Item = &'s [u8]>,
    kind: u8,
    name_len: usize,
) -> (String, bool) {
    let mut units: Vec<u8> = Vec::with_capacity(name_len * 2);
    for slot in slots.take(name_len.div_ceil(NAME_UNITS)) {
        if slot.first() != Some(&kind) {
            break;
        }
        units.extend_from_slice(slot.get(2..SLOT).unwrap_or(&[]));
    }
    let partial = units.len() < name_len * 2;
    units.truncate(name_len * 2);
    (utf16le_lossy(&units), partial)
}

/// Conjunto que começa numa entrada de arquivo. Devolve o item e quantas entradas ocupou.
fn parse_set(
    bytes: &[u8],
    at: usize,
    id: u64,
    after_end: bool,
    ctx: &ParseCtx,
) -> Option<(RawItem, usize)> {
    let rest = bytes.get(at..)?;
    let head = rest.get(..SLOT)?;
    let in_use = head.u8_at(0).ok()? & IN_USE;
    let secondary = usize::from(head.u8_at(1).ok()?);
    if !(2..=MAX_SECONDARY).contains(&secondary) {
        return None;
    }
    // entradas que ainda pertencem ao conjunto (as do fim podem ter sido sobrescritas)
    let present = rest
        .chunks_exact(SLOT)
        .skip(1)
        .take(secondary)
        .take_while(|s| {
            s.first()
                .is_some_and(|&t| t & IN_USE == in_use && is_secondary(t))
        })
        .count();
    let set = rest.get(..(present + 1) * SLOT)?;
    let stream_slot = set.get(SLOT..2 * SLOT)?;
    if stream_slot.u8_at(0).ok()? != T_STREAM | in_use {
        return None;
    }
    let stream = Stream::parse(stream_slot)?;
    let intact = present == secondary && set_checksum(set) == head.u16_at(2).ok()?;
    let (name, partial) = collect_name(
        set.chunks_exact(SLOT).skip(2),
        T_NAME | in_use,
        stream.name_len,
    );
    let attrs = head.u16_at(4).ok()?;
    let is_dir = attrs & 0x10 != 0;
    let time = |at: usize, tenths: Option<usize>, offset: usize| {
        exfat_time(
            head.u32_at(at).unwrap_or(0),
            tenths.map_or(0, |t| head.u8_at(t).unwrap_or(0)),
            head.u8_at(offset).unwrap_or(0),
        )
    };
    let created = time(8, Some(20), 22);
    let modified = time(12, Some(21), 23);
    let accessed = time(16, None, 24);
    let plausible = stream.plausible(ctx)
        && name_is_clean(&name)
        && attrs & !0x37 == 0
        && created.is_some_and(|t| !t.is_zero())
        && modified.is_some_and(|t| !t.is_zero());
    let accepted = if after_end || ctx.strict {
        intact && plausible && !partial
    } else if intact {
        !name.is_empty() && stream.data_len <= ctx.data_len
    } else {
        // Soma errada: um conjunto apagado pode ter sido meio sobrescrito. Num conjunto "vivo"
        // o Windows o ignora, e quem usa o volume já não enxerga o arquivo: vale como perdido.
        plausible
    };
    if !accepted {
        return None;
    }
    let item = RawItem {
        id,
        name: sanitize(&name),
        name_damaged: partial,
        is_dir,
        deleted: in_use == 0 || after_end || !intact,
        size: stream.data_len,
        valid_len: stream.valid_len.min(stream.data_len),
        created: created.unwrap_or_default(),
        modified: modified.unwrap_or_default(),
        accessed: accessed.unwrap_or_default(),
        first: stream.first,
        high_zero: false,
        no_fat_chain: stream.flags & 2 != 0,
    };
    Some((item, present + 1))
}

/// Fluxo apagado cuja entrada de arquivo foi sobrescrita: restam nome, tamanho e lugar.
fn parse_orphan_stream(
    bytes: &[u8],
    at: usize,
    id: u64,
    ctx: &ParseCtx,
) -> Option<(RawItem, usize)> {
    let rest = bytes.get(at..)?;
    let stream = Stream::parse(rest.get(..SLOT)?)?;
    let names = stream.name_len.div_ceil(NAME_UNITS);
    let (name, partial) = collect_name(rest.chunks_exact(SLOT).skip(1), T_NAME, stream.name_len);
    if partial || stream.data_len == 0 || !stream.plausible(ctx) || !name_is_clean(&name) {
        return None;
    }
    let item = RawItem {
        id,
        name,
        name_damaged: false,
        // sem os atributos não dá para saber; tratar como arquivo não perde nada
        is_dir: false,
        deleted: true,
        size: stream.data_len,
        valid_len: stream.valid_len,
        created: FileTime(0),
        modified: FileTime(0),
        accessed: FileTime(0),
        first: stream.first,
        high_zero: false,
        no_fat_chain: stream.flags & 2 != 0,
    };
    Some((item, names + 1))
}

/// Percorre uma pasta inteira, inclusive depois da marca de fim.
pub(crate) fn parse(dir: &DirData, ctx: &ParseCtx, out: &mut Vec<RawItem>) {
    let slots = dir.bytes.len() / SLOT;
    let mut i = 0usize;
    let mut ended = false;
    while i < slots {
        let at = i * SLOT;
        let kind = dir.bytes.get(at).copied().unwrap_or(0);
        let found = match kind {
            0 => {
                ended = true;
                None
            }
            k if k & !IN_USE == T_FILE => parse_set(&dir.bytes, at, dir.phys(at), ended, ctx),
            T_STREAM if !ended => parse_orphan_stream(&dir.bytes, at, dir.phys(at), ctx),
            _ => None,
        };
        i += match found {
            Some((item, used)) => {
                out.push(item);
                used.max(1)
            }
            None => 1,
        };
    }
}

/// Entradas do sistema encontradas na raiz.
#[derive(Debug, Default)]
pub(crate) struct RootInfo {
    pub label: Option<String>,
    /// Primeiro cluster e tamanho do Allocation Bitmap.
    pub bitmap: Option<(u32, u64)>,
}

pub(crate) fn root_info(bytes: &[u8], active_fat: u64, ctx: &ParseCtx) -> RootInfo {
    let mut info = RootInfo::default();
    for slot in bytes.chunks_exact(SLOT) {
        match slot.first() {
            Some(&T_BITMAP) => {
                let first = slot.u32_at(20).unwrap_or(0);
                let size = slot.u64_at(24).unwrap_or(0);
                let which = u64::from(slot.u8_at(1).unwrap_or(0) & 1);
                if ctx.cluster_ok(first)
                    && size > 0
                    && (info.bitmap.is_none() || which == active_fat)
                {
                    info.bitmap = Some((first, size));
                }
            }
            Some(&T_LABEL) if info.label.is_none() => {
                let n = usize::from(slot.u8_at(1).unwrap_or(0)).min(11);
                let text = utf16le_lossy(slot.get(2..2 + n * 2).unwrap_or(&[]));
                if !text.is_empty() && !text.chars().any(char::is_control) {
                    info.label = Some(text);
                }
            }
            _ => {}
        }
    }
    info
}

/// O cluster só tem entradas de tipos possíveis numa subpasta? `first` exige também um
/// conjunto decodificável, para não confundir a pasta com dados quaisquer.
pub(crate) fn looks_like_dir(bytes: &[u8], first: bool, ctx: &ParseCtx) -> bool {
    let mut used = 0usize;
    for slot in bytes.chunks_exact(SLOT) {
        match slot.first() {
            Some(0) => {}
            Some(&t) if t & !IN_USE == T_FILE || is_secondary(t) => used += 1,
            _ => return false,
        }
    }
    if used == 0 {
        return false;
    }
    if !first {
        return true;
    }
    let mut items = Vec::new();
    let mut data = DirData::new(bytes.len());
    data.push(0, bytes);
    parse(&data, ctx, &mut items);
    !items.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fuso_horario() {
        // 2026-06-10 12:00:00 gravado em UTC-3 = 15:00 UTC
        let stamp: u32 = (((46 << 9) | (6 << 5) | 10) << 16) | (12 << 11);
        let off = |q: i8| 0x80 | (q as u8 & 0x7F);
        let show = |t: Option<FileTime>| t.unwrap().to_string();
        assert_eq!(show(exfat_time(stamp, 0, off(-12))), "2026-06-10 15:00:00");
        assert_eq!(show(exfat_time(stamp, 0, off(22))), "2026-06-10 06:30:00");
        assert_eq!(show(exfat_time(stamp, 0, 0)), "2026-06-10 12:00:00");
        assert_eq!(show(exfat_time(stamp, 100, 0)), "2026-06-10 12:00:01");
        assert_eq!(exfat_time(0xFFFF_FFFF, 0, 0), None);
    }
}
