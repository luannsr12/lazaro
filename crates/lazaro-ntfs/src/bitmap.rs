//! Mapa de alocação de clusters e índice de "quem é dono de cada cluster".

/// Bitmap de clusters (bit 1 = alocado). Fora do intervalo conhecido, tudo conta como
/// alocado: na dúvida, o Lázaro nunca afirma que um cluster está livre.
#[derive(Debug, Clone)]
pub struct Bitmap {
    bits: Vec<u8>,
    clusters: u64,
}

impl Bitmap {
    pub fn new(mut bits: Vec<u8>, clusters: u64) -> Self {
        let need = clusters.div_ceil(8) as usize;
        if bits.len() < need {
            // bytes ausentes = desconhecido = alocado
            bits.resize(need, 0xFF);
        }
        Bitmap { bits, clusters }
    }

    /// Bitmap desconhecido: tudo alocado.
    pub fn unknown(clusters: u64) -> Self {
        Bitmap::new(Vec::new(), clusters)
    }

    pub fn clusters(&self) -> u64 {
        self.clusters
    }

    pub fn is_set(&self, lcn: u64) -> bool {
        if lcn >= self.clusters {
            return true;
        }
        self.bits
            .get((lcn / 8) as usize)
            .is_none_or(|b| b & (1 << (lcn % 8)) != 0)
    }

    /// Quantos clusters de `[lcn, lcn + len)` estão alocados.
    pub fn count_set(&self, lcn: u64, len: u64) -> u64 {
        let want_end = lcn.saturating_add(len);
        let end = want_end.min(self.clusters);
        let mut n = 0u64;
        let mut i = lcn;
        while i < end && i % 8 != 0 {
            n += u64::from(self.is_set(i));
            i += 1;
        }
        while i + 8 <= end {
            n += u64::from(
                self.bits
                    .get((i / 8) as usize)
                    .map_or(8, |b| b.count_ones()),
            );
            i += 8;
        }
        while i < end {
            n += u64::from(self.is_set(i));
            i += 1;
        }
        n + want_end.saturating_sub(end.max(lcn))
    }

    /// Sequências de clusters livres `(primeiro, quantidade)`.
    pub fn free_runs(&self) -> Vec<(u64, u64)> {
        let mut out = Vec::new();
        let mut start: Option<u64> = None;
        let mut i = 0u64;
        while i < self.clusters {
            let byte = self.bits.get((i / 8) as usize).copied().unwrap_or(0xFF);
            if i % 8 == 0 && i + 8 <= self.clusters && (byte == 0 || byte == 0xFF) {
                match (byte, start) {
                    (0, None) => start = Some(i),
                    (0xFF, Some(s)) => {
                        out.push((s, i - s));
                        start = None;
                    }
                    _ => {}
                }
                i += 8;
                continue;
            }
            match (self.is_set(i), start) {
                (false, None) => start = Some(i),
                (true, Some(s)) => {
                    out.push((s, i - s));
                    start = None;
                }
                _ => {}
            }
            i += 1;
        }
        if let Some(s) = start {
            out.push((s, self.clusters - s));
        }
        out
    }

    /// União com outro bitmap (ex.: o do sistema de arquivos montado). Conservador.
    pub fn merge_or(&mut self, other: &[u8]) {
        for (a, b) in self.bits.iter_mut().zip(other.iter()) {
            *a |= *b;
        }
    }
}

/// Intervalo de clusters com dono (registro MFT de um arquivo vivo).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Owned {
    pub lcn: u64,
    pub len: u64,
    pub owner: u64,
}

/// Intervalos ordenados e sem sobreposição.
#[derive(Debug, Clone, Default)]
pub struct OwnerIndex {
    ivs: Vec<Owned>,
}

impl OwnerIndex {
    pub fn build(mut raw: Vec<Owned>) -> Self {
        raw.retain(|o| o.len > 0);
        raw.sort_by_key(|o| (o.lcn, o.owner));
        let mut ivs: Vec<Owned> = Vec::with_capacity(raw.len());
        for o in raw {
            let mut o = o;
            if let Some(last) = ivs.last() {
                let last_end = last.lcn.saturating_add(last.len);
                if o.lcn < last_end {
                    // sobreposição (corrupção ou dupla alocação): mantém o primeiro dono
                    let o_end = o.lcn.saturating_add(o.len);
                    if o_end <= last_end {
                        continue;
                    }
                    o.len = o_end - last_end;
                    o.lcn = last_end;
                }
            }
            ivs.push(o);
        }
        OwnerIndex { ivs }
    }

    pub fn len(&self) -> usize {
        self.ivs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ivs.is_empty()
    }

    /// Partes de `[lcn, lcn + len)` que têm dono, recortadas à faixa pedida.
    pub fn overlaps(&self, lcn: u64, len: u64) -> Vec<Owned> {
        let end = lcn.saturating_add(len);
        let first = self
            .ivs
            .partition_point(|o| o.lcn.saturating_add(o.len) <= lcn);
        let mut out = Vec::new();
        for o in self.ivs.get(first..).unwrap_or(&[]) {
            if o.lcn >= end {
                break;
            }
            let s = o.lcn.max(lcn);
            let e = o.lcn.saturating_add(o.len).min(end);
            if e > s {
                out.push(Owned {
                    lcn: s,
                    len: e - s,
                    owner: o.owner,
                });
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sequencias_livres() {
        let mut bits = vec![0u8; 4];
        bits[0] = 0b1010_0001; // 0, 5, 7 ocupados
        bits[2] = 0xFF; // 16..24 ocupados
        let b = Bitmap::new(bits, 30);
        assert_eq!(b.free_runs(), vec![(1, 4), (6, 1), (8, 8), (24, 6)]);
        let livres: u64 = b.free_runs().iter().map(|r| r.1).sum();
        assert_eq!(livres, 30 - b.count_set(0, 30));
        assert!(Bitmap::unknown(100).free_runs().is_empty());
    }

    #[test]
    fn contagem() {
        let mut bits = vec![0u8; 4];
        bits[0] = 0b1010_0001; // clusters 0, 5, 7
        bits[1] = 0xFF; // 8..16
        let b = Bitmap::new(bits, 32);
        assert!(b.is_set(0) && !b.is_set(1) && b.is_set(5));
        assert_eq!(b.count_set(0, 8), 3);
        assert_eq!(b.count_set(1, 4), 0);
        assert_eq!(b.count_set(0, 32), 11);
        assert_eq!(b.count_set(30, 10), 8); // 8 clusters além do fim contam como alocados
        assert_eq!(Bitmap::unknown(100).count_set(0, 100), 100);
    }

    #[test]
    fn donos() {
        let idx = OwnerIndex::build(vec![
            Owned {
                lcn: 10,
                len: 5,
                owner: 1,
            },
            Owned {
                lcn: 30,
                len: 2,
                owner: 2,
            },
            Owned {
                lcn: 12,
                len: 5,
                owner: 3,
            }, // sobrepõe 12..15
        ]);
        assert_eq!(idx.len(), 3);
        let o = idx.overlaps(0, 100);
        assert_eq!(
            o[0],
            Owned {
                lcn: 10,
                len: 5,
                owner: 1
            }
        );
        assert_eq!(
            o[1],
            Owned {
                lcn: 15,
                len: 2,
                owner: 3
            }
        );
        assert_eq!(
            idx.overlaps(14, 2),
            vec![
                Owned {
                    lcn: 14,
                    len: 1,
                    owner: 1
                },
                Owned {
                    lcn: 15,
                    len: 1,
                    owner: 3
                }
            ]
        );
        assert!(idx.overlaps(20, 10).is_empty());
    }
}
