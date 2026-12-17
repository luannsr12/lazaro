//! Leitura tolerante, limitada ao tamanho da fonte.

use lazaro_core::{BlockSource, ByteRange, SourceError, SourceErrorKind, read_tolerant};

/// Lê `buf.len()` bytes a partir de `offset`. O que estiver além do fim da fonte (imagem
/// truncada) ou em setor ruim vira zero e volta na lista de faixas ilegíveis. Só erros que
/// impedem continuar (desconexão, permissão) são propagados.
pub(crate) fn read_lossy(
    src: &dyn BlockSource,
    offset: u64,
    buf: &mut [u8],
) -> Result<Vec<ByteRange>, SourceError> {
    let want = buf.len() as u64;
    let avail = src.len().saturating_sub(offset).min(want);
    let split = avail as usize;
    let mut bad = Vec::new();
    if let Some(head) = buf.get_mut(..split).filter(|h| !h.is_empty()) {
        match read_tolerant(src, offset, head) {
            Ok(b) => bad = b,
            Err(e) if e.kind == SourceErrorKind::OutOfRange => {
                head.fill(0);
                bad.push(ByteRange {
                    start: offset,
                    len: avail,
                });
            }
            Err(e) => return Err(e),
        }
    }
    if avail < want {
        if let Some(tail) = buf.get_mut(split..) {
            tail.fill(0);
        }
        bad.push(ByteRange {
            start: offset.saturating_add(avail),
            len: want - avail,
        });
    }
    Ok(bad)
}

/// Soma dos bytes de uma lista de faixas.
pub(crate) fn total_len(ranges: &[ByteRange]) -> u64 {
    ranges.iter().map(|r| r.len).sum()
}
