//! Índices de pastas (`$I30`): entradas ativas e, principalmente, restos de entradas antigas.
//!
//! Cada pasta guarda, para cada arquivo, uma cópia do `$FILE_NAME` com nome, datas e
//! **tamanho atualizado**. Ao apagar um arquivo o NTFS só desloca as entradas seguintes: a
//! cópia antiga costuma continuar no espaço que sobra no fim do bloco `INDX`. É o que permite
//! dizer "existiu um arquivo X de 2,3 GB aqui" mesmo depois de o registro dele no `$MFT` ter
//! sido reaproveitado.

use lazaro_core::{FileRef, LeBytes};

use crate::attr::{FileName, parse_file_name};
use crate::record::apply_fixups;

/// Bit de `FileName::flags` que marca pasta.
pub const FN_DIRECTORY: u32 = 0x1000_0000;
const FN_FIXED: usize = 0x42;
const ENTRY_HEADER: usize = 0x10;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexEntry {
    /// Registro do arquivo; `None` quando o cabeçalho da entrada já foi sobrescrito.
    pub file: Option<FileRef>,
    pub name: FileName,
    /// Veio do espaço residual (a entrada não vale mais para o NTFS).
    pub slack: bool,
}

fn name_is_sane(n: &FileName) -> bool {
    !n.name.is_empty()
        && n.name != "."
        && !n
            .name
            .chars()
            .any(|c| c < ' ' || c == '\u{FFFD}' || "<>:\"/\\|?*".contains(c))
        && n.modified.plausible()
        && n.created.plausible()
        && n.real_size < 1 << 44
        && n.alloc_size < 1 << 44
        && (n.real_size == 0
            || n.alloc_size == 0
            || n.alloc_size.saturating_add(64 << 10) >= n.real_size)
}

/// `$FILE_NAME` plausível em `off`, pertencente à pasta `dir` (se informada).
fn name_at(buf: &[u8], off: usize, dir: Option<u64>) -> Option<(FileName, usize)> {
    let parent = FileRef::from_raw(buf.u64_at(off).ok()?);
    match dir {
        Some(d) if parent.record != d => return None,
        None if parent.record < 5 || parent.record > 1 << 40 || parent.seq == 0 => return None,
        _ => {}
    }
    let chars = usize::from(buf.u8_at(off + 0x40).ok()?);
    let len = FN_FIXED + chars * 2;
    let name = parse_file_name(buf.bytes_at(off, len).ok()?)?;
    name_is_sane(&name).then_some((name, len))
}

/// Cabeçalho de entrada coerente com um nome de `key_len` bytes?
fn header_at(buf: &[u8], off: usize, key_len: usize) -> Option<FileRef> {
    let file = FileRef::from_raw(buf.u64_at(off).ok()?);
    let entry_len = usize::from(buf.u16_at(off + 8).ok()?);
    let key = usize::from(buf.u16_at(off + 10).ok()?);
    let min = ENTRY_HEADER + key_len;
    (key == key_len && file.record != 0 && entry_len >= min && entry_len <= min + 16)
        .then_some(file)
}

/// Lê um bloco `INDX` e acrescenta as entradas ativas e as residuais a `out`.
/// Devolve `false` se o bloco não for um índice.
pub fn parse_block(buf: &mut [u8], dir: Option<u64>, out: &mut Vec<IndexEntry>) -> bool {
    if buf.get(0..4) != Some(b"INDX") || apply_fixups(buf).is_err() {
        return false;
    }
    let b: &[u8] = buf;
    let (Ok(first), Ok(used)) = (b.u32_at(0x18), b.u32_at(0x1C)) else {
        return false;
    };
    let active_end = 0x18usize.saturating_add(used as usize).clamp(0x28, b.len());
    let mut off = 0x18usize.saturating_add(first as usize);
    let mut slack_from = 0x28;
    while off + ENTRY_HEADER <= active_end {
        let (Ok(len), Ok(flags)) = (b.u16_at(off + 8), b.u16_at(off + 12)) else {
            break;
        };
        let len = usize::from(len);
        if len < ENTRY_HEADER || len % 8 != 0 {
            break;
        }
        if flags & 2 == 0 {
            if let Some((name, _)) = name_at(b, off + ENTRY_HEADER, dir) {
                let file = b.u64_at(off).ok().map(FileRef::from_raw);
                out.push(IndexEntry {
                    file,
                    name,
                    slack: false,
                });
            }
        }
        off += len;
        slack_from = off;
        if flags & 2 != 0 {
            break;
        }
    }
    scan_slack(b, slack_from.max(0x28) & !7, dir, out);
    true
}

/// Procura nomes residuais a partir de `from`, de 8 em 8 bytes.
fn scan_slack(b: &[u8], from: usize, dir: Option<u64>, out: &mut Vec<IndexEntry>) {
    let mut off = from;
    while off + FN_FIXED < b.len() {
        match name_at(b, off, dir) {
            Some((name, len)) => {
                let file = off
                    .checked_sub(ENTRY_HEADER)
                    .and_then(|h| header_at(b, h, len));
                out.push(IndexEntry {
                    file,
                    name,
                    slack: true,
                });
                off += (len + 7) & !7;
            }
            None => off += 8,
        }
    }
}

/// Monta um bloco `INDX` de 4096 bytes (testes e imagens de demonstração): `active` ficam
/// válidas; `old` ficam no espaço residual.
#[cfg(any(test, feature = "testvol"))]
#[allow(clippy::indexing_slicing)]
pub fn build_block(active: &[(FileRef, Vec<u8>)], old: &[(FileRef, Vec<u8>)]) -> Vec<u8> {
    fn entry(file: FileRef, key: &[u8], flags: u16) -> Vec<u8> {
        let len = (ENTRY_HEADER + key.len() + 7) & !7;
        let mut e = vec![0u8; len];
        e[0..8].copy_from_slice(&file.to_raw().to_le_bytes());
        e[8..10].copy_from_slice(&(len as u16).to_le_bytes());
        e[10..12].copy_from_slice(&(key.len() as u16).to_le_bytes());
        e[12..14].copy_from_slice(&flags.to_le_bytes());
        e[16..16 + key.len()].copy_from_slice(key);
        e
    }
    let mut b = vec![0u8; 4096];
    b[0..4].copy_from_slice(b"INDX");
    b[4..6].copy_from_slice(&0x28u16.to_le_bytes());
    b[6..8].copy_from_slice(&9u16.to_le_bytes());
    let first = 0x40usize - 0x18;
    b[0x18..0x1C].copy_from_slice(&(first as u32).to_le_bytes());
    let mut off = 0x40;
    for (f, k) in active {
        let e = entry(*f, k, 0);
        b[off..off + e.len()].copy_from_slice(&e);
        off += e.len();
    }
    let end = entry(FileRef::default(), &[], 2);
    b[off..off + end.len()].copy_from_slice(&end);
    off += end.len();
    b[0x1C..0x20].copy_from_slice(&((off - 0x18) as u32).to_le_bytes());
    b[0x20..0x24].copy_from_slice(&(4096u32 - 0x18).to_le_bytes());
    for (f, k) in old {
        let e = entry(*f, k, 0);
        b[off..off + e.len()].copy_from_slice(&e);
        off += e.len();
    }
    let usn = 0x0101u16.to_le_bytes();
    b[0x28..0x2A].copy_from_slice(&usn);
    for i in 1..9usize {
        let p = i * 512 - 2;
        let orig = [b[p], b[p + 1]];
        b[0x28 + 2 * i..0x2A + 2 * i].copy_from_slice(&orig);
        b[p..p + 2].copy_from_slice(&usn);
    }
    b
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testvol::{file_name_bytes, when};

    fn fr(record: u64, seq: u16) -> FileRef {
        FileRef { record, seq }
    }

    #[test]
    fn ativas_e_residuais() {
        let dir = fr(40, 3);
        let mut b = build_block(
            &[(fr(50, 1), file_name_bytes(dir, "vivo.txt", 10, 1))],
            &[
                (
                    fr(60, 2),
                    file_name_bytes(dir, "filme da viagem.mp4", 2_500_000_000, 1),
                ),
                (
                    fr(61, 4),
                    file_name_bytes(fr(99, 1), "de outra pasta.txt", 5, 1),
                ),
            ],
        );
        let mut out = Vec::new();
        assert!(parse_block(&mut b, Some(40), &mut out));
        assert_eq!(out.len(), 2);
        assert_eq!(
            (out[0].name.name.as_str(), out[0].slack),
            ("vivo.txt", false)
        );
        assert_eq!(out[1].name.name, "filme da viagem.mp4");
        assert_eq!(out[1].name.real_size, 2_500_000_000);
        assert_eq!(out[1].file, Some(fr(60, 2)));
        assert!(out[1].slack);
        assert_eq!(out[1].name.modified, when());
    }

    #[test]
    fn cabecalho_sobrescrito_ainda_da_o_nome() {
        let dir = fr(40, 3);
        let mut raw = build_block(&[], &[(fr(60, 2), file_name_bytes(dir, "foto.jpg", 9, 1))]);
        // a entrada de fim cobre o cabeçalho da antiga: apaga a referência
        raw[0x50..0x60].fill(0);
        let mut out = Vec::new();
        assert!(parse_block(&mut raw, Some(40), &mut out));
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].file, None);
        assert_eq!(out[0].name.name, "foto.jpg");
    }

    #[test]
    fn lixo_nao_vira_entrada() {
        let mut x = 0x1234_5678_9ABC_DEF1u64;
        for _ in 0..2000 {
            let mut b = vec![0u8; 4096];
            for c in b.chunks_mut(8) {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                c.copy_from_slice(&x.to_le_bytes());
            }
            b[0..4].copy_from_slice(b"INDX");
            b[4..8].copy_from_slice(&[0x28, 0, 9, 0]);
            let mut out = Vec::new();
            parse_block(&mut b, None, &mut out);
            assert!(out.is_empty());
        }
    }
}
