//! Tabela de alocação (FAT), cadeias de clusters e mapa de clusters livres.
//!
//! Nada aqui guarda a FAT inteira: o mapa é um conjunto de bits (1 bit por cluster) montado
//! em blocos, e as cadeias são seguidas por páginas com um cache pequeno. Um volume de 2 TB
//! com clusters de 32 KiB custa 8 MiB de mapa.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex, PoisonError};

use lazaro_core::{BlockSource, ByteRange, LeBytes};

use crate::boot::{Geometry, fat_header_ok};
use crate::io::{read_lossy, total_len};
use crate::{FatError, FatKind};

/// Sequência de clusters vizinhos.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Run {
    pub first: u32,
    pub len: u32,
}

/// Acrescenta clusters ao fim da lista, unindo com o último trecho quando são vizinhos.
pub(crate) fn push_run(runs: &mut Vec<Run>, first: u32, len: u32) {
    if len == 0 {
        return;
    }
    if let Some(last) = runs.last_mut() {
        if last.first.checked_add(last.len) == Some(first) {
            if let Some(sum) = last.len.checked_add(len) {
                last.len = sum;
                return;
            }
        }
    }
    runs.push(Run { first, len });
}

// ---------------------------------------------------------------------------------------
// Mapa de clusters
// ---------------------------------------------------------------------------------------

/// Conjunto de bits indexado por cluster. Bit 1 = em uso. O que está fora do mapa (além do
/// fim da fonte, ilegível) conta como em uso: na dúvida, nunca se afirma que está livre.
#[derive(Debug, Clone)]
pub(crate) struct ClusterMap {
    words: Vec<u64>,
    /// Clusters acompanhados: `2..2 + len`.
    len: u64,
}

impl ClusterMap {
    /// Todos em uso.
    pub fn full(len: u64) -> Self {
        ClusterMap {
            words: vec![u64::MAX; len.div_ceil(64) as usize],
            len,
        }
    }

    /// Todos livres.
    pub fn empty(len: u64) -> Self {
        let mut m = ClusterMap {
            words: vec![0; len.div_ceil(64) as usize],
            len,
        };
        m.seal_tail();
        m
    }

    /// Marca como em uso os bits que sobram na última palavra.
    fn seal_tail(&mut self) {
        let rem = self.len % 64;
        if rem != 0 {
            if let Some(w) = self.words.last_mut() {
                *w |= u64::MAX << rem;
            }
        }
    }

    fn index(&self, cluster: u32) -> Option<u64> {
        let i = u64::from(cluster).checked_sub(2)?;
        (i < self.len).then_some(i)
    }

    pub fn is_free(&self, cluster: u32) -> bool {
        self.index(cluster).is_some_and(|i| {
            self.words
                .get((i / 64) as usize)
                .is_some_and(|w| w & (1 << (i % 64)) == 0)
        })
    }

    /// Clusters acompanhados a partir de `first`.
    pub fn tracked_from(&self, first: u32) -> u64 {
        self.len.saturating_sub(u64::from(first).saturating_sub(2))
    }

    /// Une com os bits em uso de outro mapa do mesmo tamanho.
    pub fn merge_used(&mut self, other: &ClusterMap) {
        for (a, b) in self.words.iter_mut().zip(&other.words) {
            *a |= *b;
        }
    }

    pub fn set_used(&mut self, cluster: u32) {
        if let Some(i) = self.index(cluster) {
            if let Some(w) = self.words.get_mut((i / 64) as usize) {
                *w |= 1 << (i % 64);
            }
        }
    }

    fn set_free(&mut self, cluster: u32) {
        if let Some(i) = self.index(cluster) {
            if let Some(w) = self.words.get_mut((i / 64) as usize) {
                *w &= !(1 << (i % 64));
            }
        }
    }

    pub fn set_run_used(&mut self, run: Run) {
        let Some(mut i) = u64::from(run.first).checked_sub(2) else {
            return;
        };
        let end = i.saturating_add(u64::from(run.len)).min(self.len);
        while i < end {
            let bit = i % 64;
            let n = (64 - bit).min(end - i);
            let mask = if n == 64 {
                u64::MAX
            } else {
                ((1u64 << n) - 1) << bit
            };
            if let Some(w) = self.words.get_mut((i / 64) as usize) {
                *w |= mask;
            }
            i += n;
        }
    }

    /// Quantos clusters de `[first, first + n)` estão livres.
    pub fn count_free(&self, first: u32, n: u64) -> u64 {
        let Some(mut i) = u64::from(first).checked_sub(2) else {
            return 0;
        };
        let end = i.saturating_add(n).min(self.len);
        let mut free = 0u64;
        while i < end {
            let bit = i % 64;
            let take = (64 - bit).min(end - i);
            let mask = if take == 64 {
                u64::MAX
            } else {
                ((1u64 << take) - 1) << bit
            };
            let w = self
                .words
                .get((i / 64) as usize)
                .copied()
                .unwrap_or(u64::MAX);
            free += u64::from((!w & mask).count_ones());
            i += take;
        }
        free
    }

    /// Próximo índice `>= from` cujo bit tem o estado pedido.
    fn next_index(&self, from: u64, free: bool) -> Option<u64> {
        let mut i = from;
        while i < self.len {
            let w = self.words.get((i / 64) as usize).copied()?;
            let wanted = if free { !w } else { w } & (u64::MAX << (i % 64));
            if wanted != 0 {
                let hit = (i / 64) * 64 + u64::from(wanted.trailing_zeros());
                return (hit < self.len).then_some(hit);
            }
            i = (i / 64 + 1) * 64;
        }
        None
    }

    /// Próximo trecho livre a partir de `from` (inclusive).
    pub fn next_free_run(&self, from: u32) -> Option<Run> {
        let start = self.next_index(u64::from(from).saturating_sub(2), true)?;
        let end = self.next_index(start, false).unwrap_or(self.len);
        Some(Run {
            first: u32::try_from(start + 2).ok()?,
            len: u32::try_from(end - start).ok()?,
        })
    }

    /// Copia bits prontos (LSB primeiro, 1 = em uso) a partir do índice `64 * word`.
    fn load_words(&mut self, word: usize, bytes: &[u8]) {
        for (k, chunk) in bytes.chunks(8).enumerate() {
            let mut le = [0xFFu8; 8];
            for (d, s) in le.iter_mut().zip(chunk) {
                *d = *s;
            }
            if let Some(w) = self.words.get_mut(word.saturating_add(k)) {
                *w = u64::from_le_bytes(le);
            }
        }
        self.seal_tail();
    }
}

// ---------------------------------------------------------------------------------------
// FAT
// ---------------------------------------------------------------------------------------

const CHUNK: usize = 1 << 20;
const PAGE: u64 = 64 * 1024;
const MAX_PAGES: usize = 64;

/// Significado de uma entrada da FAT.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Link {
    Next(u32),
    End,
    Free,
    /// Reservado, cluster defeituoso, fora do volume ou ilegível.
    Bad,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ChainEnd {
    /// Terminou com a marca de fim.
    End,
    /// Atingiu o limite pedido, mas a cadeia continua.
    Limit,
    /// Caiu numa entrada livre ou inválida.
    Broken,
    /// Voltou a um cluster já visto.
    Cycle,
    /// Interrompida a pedido.
    Stopped,
}

#[derive(Debug, Clone)]
pub(crate) struct Chain {
    pub runs: Vec<Run>,
    pub count: u64,
    pub end: ChainEnd,
}

type Page = Arc<Vec<u8>>;

#[derive(Default)]
struct PageCache {
    map: HashMap<u64, Page>,
    order: VecDeque<u64>,
}

pub(crate) struct FatTable<'a> {
    src: &'a dyn BlockSource,
    kind: FatKind,
    /// Cópias da FAT, da preferida para as reservas.
    copies: Vec<u64>,
    len: u64,
    max_cluster: u32,
    cache: Mutex<PageCache>,
}

impl<'a> FatTable<'a> {
    pub fn new(src: &'a dyn BlockSource, geo: &Geometry) -> Result<Self, FatError> {
        let mut order: Vec<u64> = vec![geo.active_fat];
        order.extend((0..geo.fat_copies).filter(|&c| c != geo.active_fat));
        let mut good = Vec::new();
        let mut doubtful = Vec::new();
        for copy in order {
            let off = geo.fat_offset.saturating_add(copy * geo.fat_len);
            if fat_header_ok(src, geo, copy)? {
                good.push(off);
            } else {
                doubtful.push(off);
            }
        }
        // uma cópia de cabeçalho inválido só serve se nenhuma outra prestar
        let copies = if good.is_empty() { doubtful } else { good };
        Ok(FatTable {
            src,
            kind: geo.kind,
            copies,
            len: geo.fat_len,
            max_cluster: geo.max_cluster(),
            cache: Mutex::new(PageCache::default()),
        })
    }

    /// Preenche `buf` com a FAT a partir de `rel`, trocando trechos ilegíveis pela cópia
    /// seguinte. O que faltar em todas vira a entrada reservada 1 ("ilegível"), que não é
    /// livre nem leva a lugar nenhum. Devolve quantos bytes faltaram.
    fn read_range(&self, rel: u64, buf: &mut [u8]) -> Result<u64, FatError> {
        let mut missing = vec![ByteRange {
            start: rel,
            len: buf.len() as u64,
        }];
        for base in &self.copies {
            let mut still = Vec::new();
            for m in &missing {
                let a = m.start.saturating_sub(rel) as usize;
                let b = a.saturating_add(m.len as usize);
                let Some(part) = buf.get_mut(a..b) else {
                    continue;
                };
                for bad in read_lossy(self.src, base.saturating_add(m.start), part)? {
                    still.push(ByteRange {
                        start: bad.start.saturating_sub(*base),
                        len: bad.len,
                    });
                }
            }
            missing = still;
            if missing.is_empty() {
                return Ok(0);
            }
        }
        let filler: &[u8] = match self.kind {
            FatKind::Fat12 => &[0x01, 0x10, 0x00],
            FatKind::Fat16 => &[1, 0],
            FatKind::Fat32 | FatKind::ExFat => &[1, 0, 0, 0],
        };
        for m in &missing {
            let a = m.start.saturating_sub(rel) as usize;
            let b = a.saturating_add(m.len as usize);
            if let Some(part) = buf.get_mut(a..b) {
                let phase = (m.start % filler.len() as u64) as usize;
                for (d, s) in part.iter_mut().zip(filler.iter().cycle().skip(phase)) {
                    *d = *s;
                }
            }
        }
        Ok(total_len(&missing))
    }

    /// Posição em bytes da entrada de um cluster dentro da FAT.
    fn entry_offset(&self, cluster: u32) -> u64 {
        let c = u64::from(cluster);
        match self.kind {
            FatKind::Fat12 => c + c / 2,
            FatKind::Fat16 => c * 2,
            FatKind::Fat32 | FatKind::ExFat => c * 4,
        }
    }

    fn decode(&self, cluster: u32, bytes: &[u8], at: usize) -> Link {
        let (raw, eoc) = match self.kind {
            FatKind::Fat12 => {
                let Ok(v) = bytes.u16_at(at) else {
                    return Link::Bad;
                };
                let v = if cluster % 2 == 1 { v >> 4 } else { v & 0x0FFF };
                (u32::from(v), 0xFF8)
            }
            FatKind::Fat16 => match bytes.u16_at(at) {
                Ok(v) => (u32::from(v), 0xFFF8),
                Err(_) => return Link::Bad,
            },
            FatKind::Fat32 => match bytes.u32_at(at) {
                Ok(v) => (v & 0x0FFF_FFFF, 0x0FFF_FFF8),
                Err(_) => return Link::Bad,
            },
            FatKind::ExFat => match bytes.u32_at(at) {
                Ok(v) => (v, 0xFFFF_FFF8),
                Err(_) => return Link::Bad,
            },
        };
        if raw == 0 {
            Link::Free
        } else if raw >= eoc {
            Link::End
        } else if raw >= 2 && raw <= self.max_cluster {
            Link::Next(raw)
        } else {
            Link::Bad
        }
    }

    /// Mapa de clusters livres lido da FAT (FAT12/16/32). Devolve também os bytes ilegíveis.
    pub fn load_map(&self, tracked: u64) -> Result<(ClusterMap, u64), FatError> {
        let mut map = ClusterMap::full(tracked);
        let last = u32::try_from(tracked.saturating_add(1)).unwrap_or(u32::MAX);
        let total = (self.entry_offset(last).saturating_add(4)).min(self.len);
        let mut buf = vec![0u8; CHUNK.min(total as usize)];
        let mut cluster: u32 = 2;
        let mut rel = 0u64;
        let mut unreadable = 0u64;
        while rel < total && cluster <= last {
            let n = ((total - rel) as usize).min(buf.len());
            let Some(part) = buf.get_mut(..n) else { break };
            unreadable += self.read_range(rel, part)?;
            let end = rel + n as u64;
            while cluster <= last {
                let at = self.entry_offset(cluster);
                // FAT12 cabe inteira no primeiro bloco; nas outras a entrada não o atravessa
                if at >= end {
                    break;
                }
                if self.decode(cluster, part, (at - rel) as usize) == Link::Free {
                    map.set_free(cluster);
                }
                cluster = cluster.saturating_add(1);
                if cluster == u32::MAX {
                    break;
                }
            }
            rel = end;
        }
        Ok((map, unreadable))
    }

    fn page(&self, index: u64) -> Result<Page, FatError> {
        {
            let cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
            if let Some(p) = cache.map.get(&index) {
                return Ok(Arc::clone(p));
            }
        }
        let start = index.saturating_mul(PAGE);
        let mut buf = vec![0u8; self.len.saturating_sub(start).min(PAGE) as usize];
        self.read_range(start, &mut buf)?;
        let page: Page = Arc::new(buf);
        let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        if cache.map.insert(index, Arc::clone(&page)).is_none() {
            cache.order.push_back(index);
        }
        while cache.order.len() > MAX_PAGES {
            if let Some(old) = cache.order.pop_front() {
                cache.map.remove(&old);
            }
        }
        Ok(page)
    }

    fn cursor(&self) -> Cursor<'_, 'a> {
        Cursor {
            table: self,
            page: None,
        }
    }

    /// Quantos clusters, a partir de `first`, estão encadeados em sequência (no mínimo 1,
    /// no máximo `max`).
    pub fn linked_in_sequence(&self, first: u32, max: u64) -> Result<u64, FatError> {
        let mut cur = self.cursor();
        let mut cluster = first;
        let mut n = 1u64;
        while n < max && cur.link(cluster)? == Link::Next(cluster.saturating_add(1)) {
            cluster = cluster.saturating_add(1);
            n += 1;
        }
        Ok(n)
    }

    /// Segue a cadeia a partir de `first`, com no máximo `max` clusters. Cada cluster aparece
    /// uma única vez: um ciclo encerra a cadeia no ponto em que ela se repetiria.
    pub fn chain(&self, first: u32, max: u64, stop: &dyn Fn() -> bool) -> Result<Chain, FatError> {
        let mut out = Chain {
            runs: Vec::new(),
            count: 0,
            end: ChainEnd::Broken,
        };
        if first < 2 || first > self.max_cluster {
            return Ok(out);
        }
        if max == 0 {
            out.end = ChainEnd::Limit;
            return Ok(out);
        }
        let mut cur = self.cursor();
        let mut cluster = first;
        // algoritmo de Brent: a tartaruga salta para a lebre a cada potência de dois
        let mut tortoise = first;
        let mut power = 1u64;
        let mut lambda = 0u64;
        loop {
            push_run(&mut out.runs, cluster, 1);
            out.count += 1;
            if out.count % 65_536 == 0 && stop() {
                out.end = ChainEnd::Stopped;
                return Ok(out);
            }
            let next = match cur.link(cluster)? {
                Link::Next(n) => n,
                Link::End => {
                    out.end = ChainEnd::End;
                    return Ok(out);
                }
                Link::Free | Link::Bad => {
                    out.end = ChainEnd::Broken;
                    return Ok(out);
                }
            };
            lambda += 1;
            if next == tortoise {
                out.end = ChainEnd::Cycle;
                let unique = self.cycle_prefix(first, lambda)?.saturating_add(lambda);
                truncate_runs(&mut out.runs, unique);
                out.count = out.count.min(unique);
                return Ok(out);
            }
            if lambda == power {
                tortoise = next;
                power = power.saturating_mul(2);
                lambda = 0;
            }
            if out.count >= max {
                out.end = ChainEnd::Limit;
                return Ok(out);
            }
            cluster = next;
        }
    }

    /// Quantos clusters vêm antes do início do ciclo de comprimento `lambda`.
    fn cycle_prefix(&self, first: u32, lambda: u64) -> Result<u64, FatError> {
        let mut slow = self.cursor();
        let mut fast = self.cursor();
        let (mut a, mut b) = (first, first);
        for _ in 0..lambda {
            match fast.link(b)? {
                Link::Next(n) => b = n,
                _ => return Ok(0),
            }
        }
        let mut mu = 0u64;
        while a != b && mu <= u64::from(self.max_cluster) {
            match (slow.link(a)?, fast.link(b)?) {
                (Link::Next(x), Link::Next(y)) => {
                    a = x;
                    b = y;
                }
                _ => break,
            }
            mu += 1;
        }
        Ok(mu)
    }
}

/// Corta a lista de trechos para `keep` clusters.
fn truncate_runs(runs: &mut Vec<Run>, keep: u64) {
    let mut left = keep;
    runs.retain_mut(|r| {
        let n = u64::from(r.len).min(left);
        left -= n;
        r.len = n as u32;
        n > 0
    });
}

/// Leitura sequencial da FAT segurando a página atual.
struct Cursor<'t, 'a> {
    table: &'t FatTable<'a>,
    page: Option<(u64, Page)>,
}

impl Cursor<'_, '_> {
    fn link(&mut self, cluster: u32) -> Result<Link, FatError> {
        let at = self.table.entry_offset(cluster);
        let index = at / PAGE;
        if !matches!(&self.page, Some((i, _)) if *i == index) {
            self.page = Some((index, self.table.page(index)?));
        }
        let Some((_, page)) = &self.page else {
            return Ok(Link::Bad);
        };
        Ok(self.table.decode(cluster, page, (at % PAGE) as usize))
    }
}

// ---------------------------------------------------------------------------------------
// Allocation Bitmap do exFAT
// ---------------------------------------------------------------------------------------

/// Monta o mapa a partir do Allocation Bitmap (`runs` são os clusters do próprio bitmap).
pub(crate) fn load_bitmap(
    src: &dyn BlockSource,
    geo: &Geometry,
    runs: &[Run],
    size: u64,
    tracked: u64,
) -> Result<(ClusterMap, u64), FatError> {
    let mut map = ClusterMap::full(tracked);
    let need = tracked.div_ceil(8).min(size);
    let mut done = 0u64;
    let mut unreadable = 0u64;
    let mut buf = vec![0u8; CHUNK.min(need as usize)];
    for run in runs {
        let mut off = geo.offset_of(run.first);
        let mut left = u64::from(run.len).saturating_mul(geo.cluster);
        while left > 0 && done < need {
            let n = left.min(need - done).min(buf.len() as u64);
            let Some(part) = buf.get_mut(..n as usize) else {
                break;
            };
            for bad in read_lossy(src, off, part)? {
                // ilegível = em uso
                let a = bad.start.saturating_sub(off) as usize;
                if let Some(hole) = part.get_mut(a..a.saturating_add(bad.len as usize)) {
                    hole.fill(0xFF);
                }
                unreadable += bad.len;
            }
            // clusters têm ao menos 512 bytes: todo bloco começa em múltiplo de 8
            map.load_words((done / 8) as usize, part);
            done += n;
            off = off.saturating_add(n);
            left -= n;
        }
    }
    Ok((map, unreadable))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mapa_de_bits() {
        let mut m = ClusterMap::empty(200);
        assert_eq!(m.count_free(2, 200), 200);
        assert_eq!(m.count_free(2, 5000), 200);
        m.set_run_used(Run {
            first: 10,
            len: 120,
        });
        assert_eq!(m.count_free(2, 200), 80);
        assert!(m.is_free(9) && !m.is_free(10) && !m.is_free(129) && m.is_free(130));
        assert!(!m.is_free(0) && !m.is_free(1) && !m.is_free(202));
        assert_eq!(m.next_free_run(2), Some(Run { first: 2, len: 8 }));
        assert_eq!(
            m.next_free_run(10),
            Some(Run {
                first: 130,
                len: 72
            })
        );
        m.set_used(201);
        assert_eq!(
            m.next_free_run(130),
            Some(Run {
                first: 130,
                len: 71
            })
        );
        assert_eq!(m.next_free_run(201), None);
        assert_eq!(ClusterMap::full(70).count_free(2, 70), 0);
        assert_eq!(ClusterMap::empty(0).next_free_run(2), None);
    }

    #[test]
    fn trechos() {
        let mut r = Vec::new();
        push_run(&mut r, 5, 1);
        push_run(&mut r, 6, 2);
        push_run(&mut r, 9, 4);
        push_run(&mut r, 1, 0);
        assert_eq!(r, vec![Run { first: 5, len: 3 }, Run { first: 9, len: 4 }]);
        truncate_runs(&mut r, 4);
        assert_eq!(r, vec![Run { first: 5, len: 3 }, Run { first: 9, len: 1 }]);
    }
}
