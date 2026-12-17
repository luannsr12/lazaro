//! Runlists ("mapping pairs") do NTFS.

use lazaro_core::bytes::{int_le, uint_le};

/// Um trecho contíguo de clusters virtuais. `lcn = None` é um trecho esparso (lê zeros).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Run {
    pub vcn: u64,
    pub lcn: Option<u64>,
    pub len: u64,
}

/// Decodifica uma runlist. Devolve os runs válidos e se a lista foi decodificada por
/// completo e sem anomalias. Uma runlist corrompida é truncada no primeiro defeito: os runs
/// anteriores continuam utilizáveis.
///
/// `total_clusters = 0` desliga a checagem de limites do volume.
pub fn decode(
    data: &[u8],
    start_vcn: u64,
    last_vcn: Option<u64>,
    total_clusters: u64,
) -> (Vec<Run>, bool) {
    let mut runs = Vec::new();
    let mut pos = 0usize;
    let mut lcn: i64 = 0;
    let mut vcn = start_vcn;
    let mut complete = false;
    // cada run ocupa no mínimo 2 bytes, então isto limita o laço
    while runs.len() <= data.len() / 2 {
        let Some(&h) = data.get(pos) else { break };
        if h == 0 {
            complete = true;
            break;
        }
        let tl = usize::from(h & 0x0F);
        let to = usize::from(h >> 4);
        if tl == 0 || tl > 8 || to > 8 {
            break;
        }
        let Some(len_bytes) = data.get(pos + 1..pos + 1 + tl) else {
            break;
        };
        let Some(len) = uint_le(len_bytes).filter(|&l| l > 0) else {
            break;
        };
        let run_lcn = if to == 0 {
            None
        } else {
            let Some(off_bytes) = data.get(pos + 1 + tl..pos + 1 + tl + to) else {
                break;
            };
            let Some(delta) = int_le(off_bytes) else {
                break;
            };
            let Some(next) = lcn.checked_add(delta) else {
                break;
            };
            lcn = next;
            if lcn < 0 {
                break;
            }
            let l = lcn as u64;
            if total_clusters != 0 && l.checked_add(len).is_none_or(|end| end > total_clusters) {
                break;
            }
            Some(l)
        };
        runs.push(Run {
            vcn,
            lcn: run_lcn,
            len,
        });
        let Some(next_vcn) = vcn.checked_add(len) else {
            break;
        };
        vcn = next_vcn;
        pos += 1 + tl + to;
        if let Some(last) = last_vcn {
            if vcn > last.saturating_add(1) {
                complete = false;
                return (runs, complete);
            }
        }
    }
    if complete {
        if let Some(last) = last_vcn {
            // runlist vazia com last_vcn = u64::MAX (-1) é válida para atributos de tamanho 0
            if !(runs.is_empty() || vcn == last.saturating_add(1)) {
                complete = false;
            }
        }
    }
    (runs, complete)
}

/// Codifica runs `(lcn, len)` (usado em testes e ferramentas).
pub fn encode(runs: &[(Option<u64>, u64)]) -> Vec<u8> {
    fn min_unsigned(v: u64) -> usize {
        let mut n = 1;
        while n < 8 && (v >> (8 * n)) != 0 {
            n += 1;
        }
        n
    }
    fn min_signed(v: i64) -> usize {
        let mut n = 1;
        while n < 8 {
            let shift = 64 - 8 * n as u32;
            if ((v << shift) >> shift) == v {
                break;
            }
            n += 1;
        }
        n
    }
    let mut out = Vec::new();
    let mut prev: i64 = 0;
    for &(lcn, len) in runs {
        let tl = min_unsigned(len);
        let (to, delta) = match lcn {
            Some(l) => {
                let d = l as i64 - prev;
                prev = l as i64;
                (min_signed(d), d)
            }
            None => (0, 0),
        };
        out.push(((to as u8) << 4) | tl as u8);
        out.extend_from_slice(len.to_le_bytes().get(..tl).unwrap_or(&[]));
        out.extend_from_slice(delta.to_le_bytes().get(..to).unwrap_or(&[]));
    }
    out.push(0);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ida_e_volta() {
        let src = [
            (Some(100u64), 3u64),
            (None, 5),
            (Some(50), 2),
            (Some(70_000), 1000),
            (Some(10), 1),
        ];
        let enc = encode(&src);
        let (runs, ok) = decode(&enc, 0, Some(3 + 5 + 2 + 1000 + 1 - 1), 1_000_000);
        assert!(ok);
        let back: Vec<(Option<u64>, u64)> = runs.iter().map(|r| (r.lcn, r.len)).collect();
        assert_eq!(back, src);
        assert_eq!(runs[2].vcn, 8);
    }

    #[test]
    fn exemplo_classico() {
        // 0x21 0x18 0x34 0x56 0x00 → 0x18 clusters a partir do LCN 0x5634
        let (runs, ok) = decode(&[0x21, 0x18, 0x34, 0x56, 0x00], 0, None, 0);
        assert!(ok);
        assert_eq!(
            runs,
            vec![Run {
                vcn: 0,
                lcn: Some(0x5634),
                len: 0x18
            }]
        );
    }

    #[test]
    fn corrompida_trunca() {
        // segundo run com cabeçalho inválido (nibble de tamanho 9)
        let mut enc = encode(&[(Some(10), 2)]);
        enc.pop();
        enc.push(0x19);
        enc.extend_from_slice(&[0; 9]);
        let (runs, ok) = decode(&enc, 0, None, 0);
        assert!(!ok);
        assert_eq!(runs.len(), 1);
    }

    #[test]
    fn fora_do_volume_trunca() {
        let enc = encode(&[(Some(10), 2), (Some(5000), 10)]);
        let (runs, ok) = decode(&enc, 0, None, 1000);
        assert!(!ok);
        assert_eq!(runs.len(), 1);
    }

    #[test]
    fn lcn_negativo_trunca() {
        // delta -20 a partir de 0
        let (runs, ok) = decode(&[0x11, 0x01, 0xEC, 0x00], 0, None, 0);
        assert!(!ok);
        assert!(runs.is_empty());
    }

    #[test]
    fn nunca_entra_em_panico() {
        let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
        for _ in 0..20_000 {
            let mut buf = vec![0u8; (x % 64) as usize];
            for b in buf.iter_mut() {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                *b = x as u8;
            }
            let _ = decode(&buf, x % 1000, Some(x % 5000), x % 100_000);
        }
    }
}
