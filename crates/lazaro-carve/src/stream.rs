//! Leitura do conteúdo lógico de um candidato.
//!
//! Três peças:
//! * [`Reader`]: acesso aleatório barato (linhas de cache) para percorrer estruturas;
//! * [`Seq`]: leitura sequencial para quem precisa passar por todos os bytes;
//! * [`Stitched`]: o espaço livre costurado, usado pela varredura.
//!
//! Nenhuma leitura aqui entra em pânico: fora do fim, as funções devolvem `None`.

use std::cell::{Cell, RefCell};

use lazaro_core::{BlockSource, ByteRange, SourceError, SourceErrorKind, read_tolerant};

use crate::Stream;

/// Conteúdo em memória (prévia de arquivos pequenos e testes).
pub struct MemStream<'a>(pub &'a [u8]);

impl Stream for MemStream<'_> {
    fn len(&self) -> u64 {
        self.0.len() as u64
    }

    fn read_at(&self, off: u64, buf: &mut [u8]) -> Result<usize, SourceError> {
        let Ok(off) = usize::try_from(off) else {
            return Ok(0);
        };
        let Some(src) = self.0.get(off..) else {
            return Ok(0);
        };
        let n = src.len().min(buf.len());
        if let (Some(d), Some(s)) = (buf.get_mut(..n), src.get(..n)) {
            d.copy_from_slice(s);
        }
        Ok(n)
    }
}

/// Janela de outro conteúdo (arquivo dentro de arquivo).
pub(crate) struct SubStream<'a> {
    inner: &'a dyn Stream,
    off: u64,
    len: u64,
}

impl<'a> SubStream<'a> {
    pub(crate) fn new(inner: &'a dyn Stream, off: u64) -> Self {
        SubStream {
            inner,
            off,
            len: inner.len().saturating_sub(off),
        }
    }
}

impl Stream for SubStream<'_> {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_at(&self, off: u64, buf: &mut [u8]) -> Result<usize, SourceError> {
        let left = usize::try_from(self.len.saturating_sub(off)).unwrap_or(usize::MAX);
        let n = left.min(buf.len());
        match (self.off.checked_add(off), buf.get_mut(..n)) {
            (Some(abs), Some(b)) if !b.is_empty() => self.inner.read_at(abs, b),
            _ => Ok(0),
        }
    }
}

const LINE: usize = 16 * 1024;
const LINES: usize = 8;

#[derive(Default)]
struct Line {
    /// Posição do primeiro byte da linha.
    base: u64,
    data: Vec<u8>,
    used: u64,
}

/// Acesso aleatório com cache pequeno. Erro de leitura conta como fim do conteúdo.
pub(crate) struct Reader<'a> {
    stream: &'a dyn Stream,
    len: u64,
    lines: RefCell<Vec<Line>>,
    tick: Cell<u64>,
}

impl<'a> Reader<'a> {
    pub(crate) fn new(stream: &'a dyn Stream) -> Self {
        Reader {
            stream,
            len: stream.len(),
            lines: RefCell::new(Vec::new()),
            tick: Cell::new(0),
        }
    }

    pub(crate) fn stream(&self) -> &'a dyn Stream {
        self.stream
    }

    pub(crate) fn len(&self) -> u64 {
        self.len
    }

    /// `true` se `[off, off + n)` cabe no conteúdo.
    pub(crate) fn fits(&self, off: u64, n: u64) -> bool {
        off.checked_add(n).is_some_and(|e| e <= self.len)
    }

    /// Lê direto do conteúdo, sem cache. Devolve quantos bytes vieram.
    pub(crate) fn read_direct(&self, off: u64, buf: &mut [u8]) -> usize {
        if off >= self.len {
            return 0;
        }
        self.stream.read_at(off, buf).unwrap_or(0).min(buf.len())
    }

    /// Copia até `buf.len()` bytes a partir de `off`, pelo cache.
    fn copy(&self, off: u64, buf: &mut [u8]) -> usize {
        let mut done = 0usize;
        while done < buf.len() {
            let pos = match off.checked_add(done as u64) {
                Some(p) if p < self.len => p,
                _ => break,
            };
            let base = pos - pos % LINE as u64;
            let inner = (pos - base) as usize;
            let Ok(mut lines) = self.lines.try_borrow_mut() else {
                break;
            };
            let tick = self.tick.get().wrapping_add(1);
            self.tick.set(tick);
            let mut slot = lines
                .iter()
                .position(|l| l.base == base && !l.data.is_empty());
            if slot.is_none() {
                let idx = if lines.len() < LINES {
                    lines.push(Line::default());
                    lines.len() - 1
                } else {
                    lines
                        .iter()
                        .enumerate()
                        .min_by_key(|(_, l)| l.used)
                        .map_or(0, |(i, _)| i)
                };
                if let Some(l) = lines.get_mut(idx) {
                    l.base = base;
                    l.data.resize(LINE, 0);
                    let want = usize::try_from(self.len - base)
                        .unwrap_or(usize::MAX)
                        .min(LINE);
                    let n = match l.data.get_mut(..want) {
                        Some(b) => self.stream.read_at(base, b).unwrap_or(0),
                        None => 0,
                    };
                    l.data.truncate(n);
                }
                slot = Some(idx);
            }
            let Some(l) = slot.and_then(|i| lines.get_mut(i)) else {
                break;
            };
            l.used = tick;
            let Some(avail) = l.data.get(inner..) else {
                break;
            };
            let n = avail.len().min(buf.len() - done);
            if n == 0 {
                break;
            }
            if let (Some(d), Some(s)) = (buf.get_mut(done..done + n), avail.get(..n)) {
                d.copy_from_slice(s);
            }
            done += n;
        }
        done
    }

    pub(crate) fn get<const N: usize>(&self, off: u64) -> Option<[u8; N]> {
        let mut b = [0u8; N];
        (self.copy(off, &mut b) == N).then_some(b)
    }

    pub(crate) fn u8(&self, off: u64) -> Option<u8> {
        self.get::<1>(off).map(|[b]| b)
    }
    pub(crate) fn be16(&self, off: u64) -> Option<u16> {
        self.get(off).map(u16::from_be_bytes)
    }
    pub(crate) fn be24(&self, off: u64) -> Option<u32> {
        self.get(off)
            .map(|[a, b, c]| u32::from_be_bytes([0, a, b, c]))
    }
    pub(crate) fn be32(&self, off: u64) -> Option<u32> {
        self.get(off).map(u32::from_be_bytes)
    }
    pub(crate) fn be64(&self, off: u64) -> Option<u64> {
        self.get(off).map(u64::from_be_bytes)
    }
    pub(crate) fn le16(&self, off: u64) -> Option<u16> {
        self.get(off).map(u16::from_le_bytes)
    }
    pub(crate) fn le32(&self, off: u64) -> Option<u32> {
        self.get(off).map(u32::from_le_bytes)
    }
    pub(crate) fn le64(&self, off: u64) -> Option<u64> {
        self.get(off).map(u64::from_le_bytes)
    }

    /// `true` se os bytes em `off` são exatamente `m`.
    pub(crate) fn is(&self, off: u64, m: &[u8]) -> bool {
        let mut b = [0u8; 32];
        match b.get_mut(..m.len()) {
            Some(b) => self.copy(off, b) == m.len() && b == m,
            None => false,
        }
    }

    /// Exatamente `n` bytes a partir de `off`. Não aloca além do que existe no conteúdo.
    pub(crate) fn vec(&self, off: u64, n: u64) -> Option<Vec<u8>> {
        if !self.fits(off, n) {
            return None;
        }
        let v = self.vec_upto(off, n);
        (v.len() as u64 == n).then_some(v)
    }

    /// Até `n` bytes a partir de `off`.
    pub(crate) fn vec_upto(&self, off: u64, n: u64) -> Vec<u8> {
        let n = n.min(self.len.saturating_sub(off));
        let Ok(n) = usize::try_from(n) else {
            return Vec::new();
        };
        let mut v = vec![0u8; n];
        let got = if n <= LINE {
            self.copy(off, &mut v)
        } else {
            self.read_direct(off, &mut v)
        };
        v.truncate(got);
        v
    }

    pub(crate) fn seq(&self, off: u64) -> Seq<'a> {
        Seq::new(self.stream, off)
    }

    /// Proporção (0 a 100) de blocos de 4 KiB inteiramente zerados em `[start, end)`,
    /// medida em até 64 amostras espalhadas por igual.
    pub(crate) fn zero_percent(&self, start: u64, end: u64) -> u32 {
        const B: u64 = 4096;
        let end = end.min(self.len);
        if start >= end {
            return 0;
        }
        let span = end - start;
        let samples = (span / B).clamp(1, 64);
        let step = (span / samples).max(1);
        let mut buf = [0u8; B as usize];
        let (mut zero, mut seen) = (0u32, 0u32);
        for i in 0..samples {
            let off = start + i * step;
            let want = (end - off).min(B) as usize;
            let Some(b) = buf.get_mut(..want) else {
                continue;
            };
            let n = if want <= LINE {
                self.copy(off, b)
            } else {
                self.read_direct(off, b)
            };
            if n == 0 {
                continue;
            }
            seen += 1;
            if b.get(..n).is_some_and(all_zero) {
                zero += 1;
            }
        }
        (zero * 100).checked_div(seen).unwrap_or(0)
    }
}

/// Só zeros? Sai no primeiro bloco que não for.
pub(crate) fn all_zero(b: &[u8]) -> bool {
    let mut blocks = b.chunks_exact(64);
    for w in blocks.by_ref() {
        let acc = w.chunks_exact(8).fold(0u64, |acc, q| acc | word(q));
        if acc != 0 {
            return false;
        }
    }
    blocks.remainder().iter().all(|&x| x == 0)
}

/// Oito bytes como inteiro little-endian (zero se a fatia não tiver oito).
#[inline(always)]
pub(crate) fn word(q: &[u8]) -> u64 {
    <[u8; 8]>::try_from(q).map_or(0, u64::from_le_bytes)
}

const SEQ_MIN: usize = 4 * 1024;
const SEQ_MAX: usize = 256 * 1024;

/// Leitura sequencial: começa com pedidos pequenos (candidato falso custa pouco) e cresce.
pub(crate) struct Seq<'a> {
    stream: &'a dyn Stream,
    /// Posição do primeiro byte do buffer.
    base: u64,
    buf: Vec<u8>,
    pos: usize,
    want: usize,
    done: bool,
}

impl<'a> Seq<'a> {
    pub(crate) fn new(stream: &'a dyn Stream, off: u64) -> Self {
        Seq {
            stream,
            base: off,
            buf: Vec::new(),
            pos: 0,
            want: SEQ_MIN,
            done: false,
        }
    }

    /// Posição do próximo byte a ler.
    #[inline]
    pub(crate) fn position(&self) -> u64 {
        self.base + self.pos as u64
    }

    /// Recarrega quando o buffer acabou. `false` no fim do conteúdo.
    #[cold]
    fn refill(&mut self) -> bool {
        if self.done {
            return false;
        }
        self.base += self.buf.len() as u64;
        self.pos = 0;
        self.buf.resize(self.want, 0);
        let n = match self.stream.read_at(self.base, &mut self.buf) {
            Ok(n) => n.min(self.buf.len()),
            Err(_) => 0,
        };
        self.buf.truncate(n);
        self.want = (self.want * 4).min(SEQ_MAX);
        if n == 0 {
            self.done = true;
        }
        n != 0
    }

    #[inline]
    pub(crate) fn next(&mut self) -> Option<u8> {
        if let Some(&b) = self.buf.get(self.pos) {
            self.pos += 1;
            return Some(b);
        }
        if !self.refill() {
            return None;
        }
        let b = self.buf.first().copied();
        self.pos = 1;
        b
    }

    #[inline]
    pub(crate) fn peek(&mut self) -> Option<u8> {
        if self.pos >= self.buf.len() && !self.refill() {
            return None;
        }
        self.buf.get(self.pos).copied()
    }

    /// Pula `n` bytes; `false` se o conteúdo acabar antes.
    pub(crate) fn skip(&mut self, mut n: u64) -> bool {
        while n > 0 {
            let have = self.chunk().len() as u64;
            if have == 0 {
                return false;
            }
            let k = have.min(n);
            self.consume(k as usize);
            n -= k;
        }
        true
    }

    /// Bytes já carregados e ainda não consumidos (recarrega se não houver nenhum).
    #[inline]
    pub(crate) fn chunk(&mut self) -> &[u8] {
        if self.pos >= self.buf.len() && !self.refill() {
            return &[];
        }
        self.buf.get(self.pos..).unwrap_or(&[])
    }

    #[inline]
    pub(crate) fn consume(&mut self, n: usize) {
        self.pos = (self.pos + n).min(self.buf.len());
    }

    pub(crate) fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        let mut out = [0u8; N];
        for b in &mut out {
            *b = self.next()?;
        }
        Some(out)
    }
}

/// Espaço livre visto como uma sequência contínua: o endereço lógico é a soma das faixas
/// anteriores. Faixas fora da fonte, vazias ou sobrepostas são aparadas na construção.
pub(crate) struct Layout {
    /// (posição lógica do início, faixa física)
    parts: Vec<(u64, ByteRange)>,
    total: u64,
}

impl Layout {
    pub(crate) fn new(ranges: &[ByteRange], source_len: u64) -> Self {
        let mut parts = Vec::with_capacity(ranges.len());
        let mut total = 0u64;
        let mut last_end = 0u64;
        for r in ranges {
            let start = r.start.max(last_end);
            let end = r.end().min(source_len);
            if start >= end {
                continue;
            }
            let len = end - start;
            parts.push((total, ByteRange { start, len }));
            total += len;
            last_end = end;
        }
        Layout { parts, total }
    }

    pub(crate) fn total(&self) -> u64 {
        self.total
    }

    /// Índice da faixa que contém a posição lógica.
    pub(crate) fn part_at(&self, logical: u64) -> Option<usize> {
        if logical >= self.total {
            return None;
        }
        self.parts
            .partition_point(|(l, _)| *l <= logical)
            .checked_sub(1)
    }

    /// (início lógico, faixa física)
    pub(crate) fn part(&self, i: usize) -> Option<(u64, ByteRange)> {
        self.parts.get(i).copied()
    }

    pub(crate) fn physical(&self, logical: u64) -> Option<u64> {
        let (l, r) = self.part(self.part_at(logical)?)?;
        Some(r.start + (logical - l))
    }

    /// Faixas físicas de `[logical, logical + len)`, já unidas quando encostam.
    pub(crate) fn extents(&self, logical: u64, len: u64) -> Vec<ByteRange> {
        let mut out: Vec<ByteRange> = Vec::new();
        let mut left = len;
        let mut pos = logical;
        let mut idx = self.part_at(logical);
        while let Some(i) = idx {
            let Some((l, r)) = self.part(i) else { break };
            if left == 0 {
                break;
            }
            let inner = pos - l;
            let n = (r.len - inner).min(left);
            let start = r.start + inner;
            match out.last_mut() {
                Some(e) if e.end() == start => e.len += n,
                _ => out.push(ByteRange { start, len: n }),
            }
            left -= n;
            pos += n;
            idx = Some(i + 1);
        }
        out
    }

    /// Lê `[logical, logical + buf.len())`, atravessando faixas. Devolve quantos bytes leu e
    /// quantos deles eram ilegíveis (vieram zerados).
    pub(crate) fn read(
        &self,
        src: &dyn BlockSource,
        logical: u64,
        buf: &mut [u8],
    ) -> Result<(usize, u64), SourceError> {
        let mut done = 0usize;
        let mut bad = 0u64;
        let Some(mut idx) = self.part_at(logical) else {
            return Ok((0, 0));
        };
        while done < buf.len() {
            let Some((l, r)) = self.part(idx) else { break };
            let inner = logical + done as u64 - l;
            let n = usize::try_from(r.len - inner)
                .unwrap_or(usize::MAX)
                .min(buf.len() - done);
            let Some(b) = buf.get_mut(done..done + n) else {
                break;
            };
            for e in read_tolerant(src, r.start + inner, b)? {
                bad += e.len;
            }
            done += n;
            idx += 1;
        }
        Ok((done, bad))
    }
}

const BLOCK: u64 = 64 * 1024;
const BLOCKS: usize = 48;

/// Estado comum às leituras de exame: cache de blocos, limite de gasto e interrupção.
pub(crate) struct Shared<'a> {
    pub(crate) src: &'a dyn BlockSource,
    pub(crate) layout: &'a Layout,
    /// Chamado a cada ida ao disco; `true` interrompe.
    pub(crate) pulse: &'a dyn Fn() -> bool,
    /// Pedaço que a varredura já tem na memória: (posição lógica, bytes).
    pub(crate) window: RefCell<(u64, Vec<u8>)>,
    cache: RefCell<Vec<(u64, u64, Vec<u8>)>>,
    tick: Cell<u64>,
    /// Bytes lidos do disco no exame atual.
    pub(crate) spent: Cell<u64>,
    /// Teto de leitura do exame atual.
    pub(crate) limit: Cell<u64>,
    /// Erro que encerra a varredura (desconexão, por exemplo).
    pub(crate) fatal: RefCell<Option<SourceError>>,
    pub(crate) interrupted: Cell<bool>,
}

impl<'a> Shared<'a> {
    pub(crate) fn new(
        src: &'a dyn BlockSource,
        layout: &'a Layout,
        pulse: &'a dyn Fn() -> bool,
    ) -> Self {
        Shared {
            src,
            layout,
            pulse,
            window: RefCell::new((0, Vec::new())),
            cache: RefCell::new(Vec::new()),
            tick: Cell::new(0),
            spent: Cell::new(0),
            limit: Cell::new(u64::MAX),
            fatal: RefCell::new(None),
            interrupted: Cell::new(false),
        }
    }

    fn fetch(&self, logical: u64, buf: &mut [u8]) -> Result<usize, SourceError> {
        if self.interrupted.get() || (self.pulse)() {
            self.interrupted.set(true);
            return Err(SourceError::new(
                SourceErrorKind::Io,
                "varredura interrompida",
            ));
        }
        if self.spent.get() > self.limit.get() {
            return Err(SourceError::new(
                SourceErrorKind::Io,
                "limite de leitura do exame atingido",
            ));
        }
        match self.layout.read(self.src, logical, buf) {
            Ok((n, _)) => {
                self.spent.set(self.spent.get().saturating_add(n as u64));
                Ok(n)
            }
            Err(e) => {
                if let Ok(mut f) = self.fatal.try_borrow_mut() {
                    f.get_or_insert_with(|| e.clone());
                }
                Err(e)
            }
        }
    }

    fn read_window(&self, logical: u64, buf: &mut [u8]) -> usize {
        let Ok(w) = self.window.try_borrow() else {
            return 0;
        };
        let Some(inner) = logical
            .checked_sub(w.0)
            .and_then(|d| usize::try_from(d).ok())
        else {
            return 0;
        };
        let Some(have) = w.1.get(inner..) else {
            return 0;
        };
        let n = have.len().min(buf.len());
        if let (Some(d), Some(s)) = (buf.get_mut(..n), have.get(..n)) {
            d.copy_from_slice(s);
        }
        n
    }

    fn read(&self, logical: u64, buf: &mut [u8]) -> Result<usize, SourceError> {
        let mut done = 0usize;
        let total = self.layout.total();
        while done < buf.len() {
            let pos = logical + done as u64;
            if pos >= total {
                break;
            }
            let Some(rest) = buf.get_mut(done..) else {
                break;
            };
            let n = self.read_window(pos, rest);
            if n > 0 {
                done += n;
                continue;
            }
            // leitura grande vai direto; pequena passa pelo cache de blocos
            if rest.len() as u64 >= BLOCK {
                let n = self.fetch(pos, rest)?;
                if n == 0 {
                    break;
                }
                done += n;
                continue;
            }
            let base = pos - pos % BLOCK;
            let inner = (pos - base) as usize;
            let tick = self.tick.get().wrapping_add(1);
            self.tick.set(tick);
            let Ok(mut cache) = self.cache.try_borrow_mut() else {
                break;
            };
            let mut slot = cache
                .iter()
                .position(|(b, _, d)| *b == base && !d.is_empty());
            if slot.is_none() {
                let mut data = if cache.len() < BLOCKS {
                    vec![0u8; BLOCK as usize]
                } else {
                    let i = cache
                        .iter()
                        .enumerate()
                        .min_by_key(|(_, (_, used, _))| *used)
                        .map_or(0, |(i, _)| i);
                    let (_, _, mut d) = cache.swap_remove(i);
                    d.resize(BLOCK as usize, 0);
                    d
                };
                let n = self.fetch(base, &mut data)?;
                data.truncate(n);
                cache.push((base, tick, data));
                slot = Some(cache.len() - 1);
            }
            let Some((_, used, data)) = slot.and_then(|i| cache.get_mut(i)) else {
                break;
            };
            *used = tick;
            let Some(have) = data.get(inner..) else { break };
            let n = have.len().min(rest.len());
            if n == 0 {
                break;
            }
            if let (Some(d), Some(s)) = (rest.get_mut(..n), have.get(..n)) {
                d.copy_from_slice(s);
            }
            done += n;
        }
        Ok(done)
    }
}

/// Espaço livre costurado, do candidato em diante.
pub(crate) struct Stitched<'a> {
    pub(crate) shared: &'a Shared<'a>,
    pub(crate) start: u64,
}

impl Stream for Stitched<'_> {
    fn len(&self) -> u64 {
        self.shared.layout.total().saturating_sub(self.start)
    }

    fn read_at(&self, off: u64, buf: &mut [u8]) -> Result<usize, SourceError> {
        match self.start.checked_add(off) {
            Some(l) => self.shared.read(l, buf),
            None => Ok(0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reader_atravessa_linhas_e_respeita_o_fim() {
        let data: Vec<u8> = (0..100_000u32).map(|i| (i * 7 % 251) as u8).collect();
        let s = MemStream(&data);
        let r = Reader::new(&s);
        for off in [0usize, 1, LINE - 3, LINE - 1, LINE, 99_992] {
            assert_eq!(
                r.get::<8>(off as u64).unwrap().as_slice(),
                &data[off..off + 8]
            );
        }
        assert!(r.get::<8>(99_993).is_none());
        assert!(r.u8(u64::MAX).is_none());
        assert_eq!(r.vec(10, 50_000).unwrap(), &data[10..50_010]);
        assert!(r.vec(10, u64::MAX).is_none());
        assert_eq!(r.vec_upto(99_999, 500).len(), 1);
        assert!(!r.fits(u64::MAX, 2));
    }

    #[test]
    fn seq_le_tudo() {
        let data: Vec<u8> = (0..1_000_000u32).map(|i| (i % 253) as u8).collect();
        let s = MemStream(&data);
        let mut q = Seq::new(&s, 5);
        let mut out = Vec::new();
        assert_eq!(q.peek(), Some(5));
        while let Some(b) = q.next() {
            out.push(b);
        }
        assert_eq!(out, &data[5..]);
        assert_eq!(q.position(), 1_000_000);
        assert!(q.chunk().is_empty());
    }

    #[test]
    fn layout_mapeia_e_une() {
        let l = Layout::new(
            &[
                ByteRange { start: 0, len: 100 },
                ByteRange { start: 50, len: 60 }, // sobreposta: só 100..110
                ByteRange { start: 500, len: 0 },
                ByteRange {
                    start: 900,
                    len: 500,
                }, // passa do fim
            ],
            1000,
        );
        assert_eq!(l.total(), 210);
        assert_eq!(l.physical(105), Some(105));
        assert_eq!(l.physical(110), Some(900));
        assert_eq!(l.physical(210), None);
        assert_eq!(
            l.extents(90, 60),
            vec![
                ByteRange { start: 90, len: 20 },
                ByteRange {
                    start: 900,
                    len: 40
                }
            ]
        );
    }

    #[test]
    fn zeros() {
        assert!(all_zero(&[0; 1000]));
        let mut v = vec![0u8; 1000];
        v[999] = 1;
        assert!(!all_zero(&v));
        v[999] = 0;
        v[3] = 1;
        assert!(!all_zero(&v));
    }
}
