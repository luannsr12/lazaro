//! Descompressão LZNT1 (compressão nativa do NTFS).
//!
//! Uma unidade de compressão (tipicamente 16 clusters) é uma sequência de sub-blocos.
//! Cada sub-bloco descomprime para até 4096 bytes e começa com um cabeçalho u16:
//! bits 0–11 = tamanho dos dados − 1, bit 15 = comprimido. Cabeçalho 0 encerra.

use lazaro_core::LeBytes;

const SUB_BLOCK: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lznt1Error(pub String);

impl std::fmt::Display for Lznt1Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "LZNT1: {}", self.0)
    }
}

/// Descomprime uma unidade. O resultado tem sempre `out_len` bytes; em caso de erro,
/// devolve o que foi possível descomprimir (com zeros no restante) junto do erro.
pub fn decompress(input: &[u8], out_len: usize) -> (Vec<u8>, Option<Lznt1Error>) {
    let mut out: Vec<u8> = Vec::with_capacity(out_len);
    let mut ip = 0usize;
    let mut error = None;
    while out.len() < out_len {
        let Ok(h) = input.u16_at(ip) else { break };
        if h == 0 {
            break;
        }
        let size = usize::from(h & 0x0FFF) + 1;
        let Ok(data) = input.bytes_at(ip + 2, size) else {
            error = Some(Lznt1Error(format!("sub-bloco truncado em {ip}")));
            break;
        };
        ip += 2 + size;
        let sb_start = out.len();
        if h & 0x8000 == 0 {
            let take = size.min(SUB_BLOCK).min(out_len - out.len());
            out.extend_from_slice(data.get(..take).unwrap_or(&[]));
        } else if let Err(e) = sub_block(data, &mut out, sb_start, out_len) {
            error = Some(e);
            break;
        }
        let target = (sb_start + SUB_BLOCK).min(out_len);
        if out.len() < target {
            out.resize(target, 0);
        }
    }
    out.resize(out_len, 0);
    (out, error)
}

fn sub_block(
    data: &[u8],
    out: &mut Vec<u8>,
    sb_start: usize,
    out_len: usize,
) -> Result<(), Lznt1Error> {
    let mut dp = 0usize;
    while dp < data.len() {
        let flags = data
            .u8_at(dp)
            .map_err(|_| Lznt1Error("fim inesperado".into()))?;
        dp += 1;
        for bit in 0..8 {
            if dp >= data.len() {
                return Ok(());
            }
            let pos = out.len() - sb_start;
            if pos >= SUB_BLOCK || out.len() >= out_len {
                return Ok(());
            }
            if flags & (1 << bit) == 0 {
                let b = data
                    .u8_at(dp)
                    .map_err(|_| Lznt1Error("literal truncado".into()))?;
                out.push(b);
                dp += 1;
            } else {
                let tok = data
                    .u16_at(dp)
                    .map_err(|_| Lznt1Error("token truncado".into()))?;
                dp += 2;
                if pos == 0 {
                    return Err(Lznt1Error("referência no início do sub-bloco".into()));
                }
                let mut lg = 0u32;
                let mut i = pos - 1;
                while i >= 0x10 {
                    lg += 1;
                    i >>= 1;
                }
                let off = usize::from(tok >> (12 - lg)) + 1;
                let len = usize::from(tok & (0x0FFF >> lg)) + 3;
                if off > pos {
                    return Err(Lznt1Error(format!(
                        "deslocamento {off} além da posição {pos}"
                    )));
                }
                for _ in 0..len {
                    if out.len() - sb_start >= SUB_BLOCK || out.len() >= out_len {
                        break;
                    }
                    let src = out.len() - off;
                    let b = out
                        .get(src)
                        .copied()
                        .ok_or_else(|| Lznt1Error("cópia fora dos limites".into()))?;
                    out.push(b);
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn referencia_simples() {
        // "abc" + referência (offset 3, comprimento 9) = "abcabcabcabc"
        let data = [0x08, b'a', b'b', b'c', 0x06, 0x20];
        let mut input = vec![];
        input.extend_from_slice(&(0xB000u16 | (data.len() as u16 - 1)).to_le_bytes());
        input.extend_from_slice(&data);
        input.extend_from_slice(&[0, 0]);
        let (out, err) = decompress(&input, 8192);
        assert!(err.is_none());
        assert_eq!(&out[..12], b"abcabcabcabc");
        assert!(out[12..].iter().all(|&b| b == 0));
        assert_eq!(out.len(), 8192);
    }

    #[test]
    fn sub_bloco_cru() {
        let mut input = vec![];
        input.extend_from_slice(&(0x3000u16 | 0x0FFF).to_le_bytes());
        input.extend((0..4096u32).map(|i| (i % 7) as u8));
        let (out, err) = decompress(&input, 4096);
        assert!(err.is_none());
        assert_eq!(out[6], 6);
        assert_eq!(out[7], 0);
    }

    #[test]
    fn dois_sub_blocos_com_preenchimento() {
        // 1º sub-bloco comprimido curto (3 bytes) é completado com zeros até 4096
        let mut input = vec![];
        input.extend_from_slice(&(0xB000u16 | 3).to_le_bytes());
        input.extend_from_slice(&[0x00, b'x', b'y', b'z']);
        input.extend_from_slice(&(0xB000u16 | 1).to_le_bytes());
        input.extend_from_slice(&[0x00, b'q']);
        let (out, err) = decompress(&input, 8192);
        assert!(err.is_none());
        assert_eq!(&out[..3], b"xyz");
        assert_eq!(out[4096], b'q');
    }

    #[test]
    fn referencia_invalida() {
        let data = [0x01, 0x00, 0x00];
        let mut input = vec![];
        input.extend_from_slice(&(0xB000u16 | (data.len() as u16 - 1)).to_le_bytes());
        input.extend_from_slice(&data);
        let (out, err) = decompress(&input, 4096);
        assert!(err.is_some());
        assert_eq!(out.len(), 4096);
    }

    #[test]
    fn nunca_entra_em_panico() {
        let mut x: u64 = 0xDEAD_BEEF_CAFE_F00D;
        for _ in 0..5_000 {
            let mut buf = vec![0u8; (x % 300) as usize];
            for b in buf.iter_mut() {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                *b = x as u8;
            }
            if buf.len() >= 2 {
                buf[1] |= 0x80;
            }
            let (out, _) = decompress(&buf, 65536);
            assert_eq!(out.len(), 65536);
        }
    }
}
