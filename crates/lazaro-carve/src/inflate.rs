//! Descompressor DEFLATE que só valida e mede: a saída passa por uma janela de 32 KiB e
//! segue para quem quiser somar ou guardar um trecho. Nada é acumulado aqui.
//!
//! Serve para achar o fim exato de fluxos sem tamanho declarado (gzip, zip com descritor) e
//! para perceber cedo quando o conteúdo deixou de ser o original: código Huffman inválido,
//! distância antes do começo ou bloco desconhecido encerram a leitura.

use crate::stream::{Seq, word};

const WINDOW: usize = 32 * 1024;
const BUF: usize = 3 * WINDOW;
const FAST: u32 = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Inflated {
    /// Posição do primeiro byte depois do fluxo (ou do ponto em que ele quebrou).
    pub(crate) end: u64,
    /// Bytes descomprimidos.
    pub(crate) out: u64,
    /// O fluxo terminou como devia.
    pub(crate) ok: bool,
}

struct Huff {
    /// `símbolo << 4 | comprimento`, indexado pelos próximos `FAST` bits. Zero: código longo.
    fast: [u16; 1 << FAST],
    count: [u16; 16],
    symbols: [u16; 320],
}

impl Huff {
    fn new() -> Self {
        Huff {
            fast: [0; 1 << FAST],
            count: [0; 16],
            symbols: [0; 320],
        }
    }

    /// Monta a tabela. Recusa conjuntos de códigos impossíveis.
    fn build(&mut self, lens: &[u8], allow_single: bool) -> Option<()> {
        self.count = [0; 16];
        for &l in lens {
            *self.count.get_mut(usize::from(l))? += 1;
        }
        let used = lens.len() as u16 - self.count.first().copied()?;
        if let Some(c) = self.count.first_mut() {
            *c = 0;
        }
        let mut left = 1i32;
        for &c in self.count.get(1..)? {
            left = (left << 1) - i32::from(c);
            if left < 0 {
                return None;
            }
        }
        let single =
            allow_single && (used == 0 || (used == 1 && self.count.get(1).copied() == Some(1)));
        if left > 0 && !single {
            return None;
        }
        let mut offs = [0u16; 17];
        let mut next = [0u16; 17];
        let mut code = 0u16;
        for l in 1..=15usize {
            let c = self.count.get(l).copied()?;
            let o = offs.get(l).copied()?;
            *offs.get_mut(l + 1)? = o + c;
            *next.get_mut(l)? = code;
            code = code.wrapping_add(c) << 1;
        }
        self.fast = [0; 1 << FAST];
        for (sym, &l) in lens.iter().enumerate() {
            if l == 0 {
                continue;
            }
            let li = usize::from(l);
            let o = offs.get_mut(li)?;
            *self.symbols.get_mut(usize::from(*o))? = sym as u16;
            *o += 1;
            let n = next.get_mut(li)?;
            let c = *n;
            *n += 1;
            if u32::from(l) <= FAST {
                let mut i = usize::from(c.reverse_bits() >> (16 - u32::from(l)));
                let entry = (sym as u16) << 4 | u16::from(l);
                while let Some(f) = self.fast.get_mut(i) {
                    *f = entry;
                    i += 1 << l;
                }
            }
        }
        Some(())
    }
}

struct Bits<'q, 's> {
    q: &'q mut Seq<'s>,
    buf: u64,
    n: u32,
}

impl Bits<'_, '_> {
    /// Garante pelo menos 48 bits, se o conteúdo tiver.
    #[inline]
    fn refill(&mut self) {
        if self.n >= 48 {
            return;
        }
        if let Some(b) = self.q.chunk().get(..8) {
            let v = word(b);
            self.buf |= v << self.n;
            let take = (63 - self.n) >> 3;
            self.q.consume(take as usize);
            self.n += take * 8;
            // os bits acima de `n` voltam a ser lidos no próximo pedido
            self.buf &= if self.n >= 64 {
                u64::MAX
            } else {
                (1u64 << self.n) - 1
            };
            return;
        }
        while self.n <= 56 {
            match self.q.next() {
                Some(b) => {
                    self.buf |= u64::from(b) << self.n;
                    self.n += 8;
                }
                None => break,
            }
        }
    }

    #[inline]
    fn take(&mut self, n: u32) -> Option<u32> {
        if self.n < n {
            return None;
        }
        let v = self.buf & ((1u64 << n) - 1);
        self.buf >>= n;
        self.n -= n;
        Some(v as u32)
    }

    #[inline]
    fn symbol(&mut self, h: &Huff) -> Option<u16> {
        let e = h
            .fast
            .get((self.buf & ((1 << FAST) - 1)) as usize)
            .copied()
            .unwrap_or(0);
        let l = u32::from(e & 15);
        if l != 0 {
            if l > self.n {
                return None;
            }
            self.buf >>= l;
            self.n -= l;
            return Some(e >> 4);
        }
        self.symbol_slow(h)
    }

    fn symbol_slow(&mut self, h: &Huff) -> Option<u16> {
        let (mut code, mut first, mut index) = (0i32, 0i32, 0i32);
        for l in 1..=15u32 {
            if l > self.n {
                return None;
            }
            code |= ((self.buf >> (l - 1)) & 1) as i32;
            let c = i32::from(h.count.get(l as usize).copied()?);
            if code - c < first {
                self.buf >>= l;
                self.n -= l;
                return h
                    .symbols
                    .get(usize::try_from(index + (code - first)).ok()?)
                    .copied();
            }
            index += c;
            first = (first + c) << 1;
            code <<= 1;
        }
        None
    }

    fn position(&self) -> u64 {
        self.q.position().saturating_sub(u64::from(self.n / 8))
    }
}

struct Out<'a> {
    buf: Vec<u8>,
    pos: usize,
    flushed: usize,
    total: u64,
    max: u64,
    sink: &'a mut dyn FnMut(&[u8]),
}

impl Out<'_> {
    fn flush(&mut self) {
        if let Some(b) = self.buf.get(self.flushed..self.pos) {
            (self.sink)(b);
        }
        self.flushed = self.pos;
    }

    /// Abre espaço para pelo menos uma cópia inteira (258 bytes).
    #[inline]
    fn room(&mut self) -> Option<()> {
        if self.pos < BUF {
            return Some(());
        }
        self.flush();
        if self.total > self.max {
            return None;
        }
        let start = self.pos.checked_sub(WINDOW)?;
        if self.pos <= self.buf.len() {
            self.buf.copy_within(start..self.pos, 0);
        }
        self.pos = WINDOW;
        self.flushed = WINDOW;
        Some(())
    }

    #[inline]
    fn literal(&mut self, b: u8) {
        if let Some(d) = self.buf.get_mut(self.pos) {
            *d = b;
            self.pos += 1;
            self.total += 1;
        }
    }

    #[inline]
    fn copy(&mut self, dist: usize, len: usize) -> Option<()> {
        if dist as u64 > self.total {
            return None;
        }
        let src = self.pos.checked_sub(dist)?;
        let end = self.pos + len;
        if end > self.buf.len() {
            return None;
        }
        if dist >= len {
            self.buf.copy_within(src..src + len, self.pos);
        } else if dist == 1 {
            let b = self.buf.get(src).copied()?;
            self.buf.get_mut(self.pos..end)?.fill(b);
        } else {
            // cópia sobreposta: repete o período de `dist` bytes
            let region = self.buf.get_mut(src..end)?;
            let mut have = dist;
            while have < region.len() {
                let n = have.min(region.len() - have);
                region.copy_within(..n, have);
                have += n;
            }
        }
        self.pos = end;
        self.total += len as u64;
        Some(())
    }
}

const LEN_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LEN_EXTRA: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DIST_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DIST_EXTRA: [u8; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];
const ORDER: [u8; 19] = [
    16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
];

/// Percorre o fluxo DEFLATE que começa na posição atual de `q`. `sink` recebe a saída.
/// Para quando a saída passa de `max_out`.
pub(crate) fn inflate(q: &mut Seq<'_>, max_out: u64, sink: &mut dyn FnMut(&[u8])) -> Inflated {
    let mut b = Bits { q, buf: 0, n: 0 };
    let mut o = Out {
        buf: vec![0; BUF + 300],
        pos: 0,
        flushed: 0,
        total: 0,
        max: max_out,
        sink,
    };
    let ok = run(&mut b, &mut o).is_some() && o.total <= max_out;
    o.flush();
    Inflated {
        end: b.position(),
        out: o.total,
        ok,
    }
}

fn run(b: &mut Bits<'_, '_>, o: &mut Out<'_>) -> Option<()> {
    let mut lit = Huff::new();
    let mut dist = Huff::new();
    loop {
        b.refill();
        let last = b.take(1)? == 1;
        match b.take(2)? {
            0 => stored(b, o)?,
            1 => {
                let mut l = [8u8; 288];
                l.get_mut(144..256)?.fill(9);
                l.get_mut(256..280)?.fill(7);
                lit.build(&l, false)?;
                dist.build(&[5u8; 32], false)?;
                codes(b, o, &lit, &dist)?;
            }
            2 => {
                dynamic(b, &mut lit, &mut dist)?;
                codes(b, o, &lit, &dist)?;
            }
            _ => return None,
        }
        if last {
            return Some(());
        }
    }
}

fn stored(b: &mut Bits<'_, '_>, o: &mut Out<'_>) -> Option<()> {
    b.take(b.n % 8)?;
    b.refill();
    let len = b.take(16)?;
    let nlen = b.take(16)?;
    if len != !nlen & 0xFFFF {
        return None;
    }
    let mut left = len as usize;
    while left > 0 && b.n >= 8 {
        o.room()?;
        o.literal(b.take(8)? as u8);
        left -= 1;
    }
    while left > 0 {
        o.room()?;
        let c = b.q.chunk();
        let n = left.min(c.len()).min(BUF + 258 - o.pos);
        if n == 0 {
            return None;
        }
        o.buf
            .get_mut(o.pos..o.pos + n)?
            .copy_from_slice(c.get(..n)?);
        o.pos += n;
        o.total += n as u64;
        b.q.consume(n);
        left -= n;
    }
    Some(())
}

fn dynamic(b: &mut Bits<'_, '_>, lit: &mut Huff, dist: &mut Huff) -> Option<()> {
    b.refill();
    let hlit = b.take(5)? as usize + 257;
    let hdist = b.take(5)? as usize + 1;
    let hclen = b.take(4)? as usize + 4;
    if hlit > 286 || hdist > 30 {
        return None;
    }
    let mut cl = [0u8; 19];
    for &i in ORDER.get(..hclen)? {
        b.refill();
        *cl.get_mut(usize::from(i))? = b.take(3)? as u8;
    }
    lit.build(&cl, false)?;
    let mut lens = [0u8; 320];
    let total = hlit + hdist;
    let mut i = 0usize;
    while i < total {
        b.refill();
        let s = b.symbol(lit)?;
        let (val, rep) = match s {
            0..=15 => (s as u8, 1),
            16 => (*lens.get(i.checked_sub(1)?)?, 3 + b.take(2)? as usize),
            17 => (0, 3 + b.take(3)? as usize),
            18 => (0, 11 + b.take(7)? as usize),
            _ => return None,
        };
        if i + rep > total {
            return None;
        }
        lens.get_mut(i..i + rep)?.fill(val);
        i += rep;
    }
    if lens.get(256).copied()? == 0 {
        return None;
    }
    lit.build(lens.get(..hlit)?, false)
        .or_else(|| lit.build(lens.get(..hlit)?, true))?;
    dist.build(lens.get(hlit..total)?, true)
}

fn codes(b: &mut Bits<'_, '_>, o: &mut Out<'_>, lit: &Huff, dist: &Huff) -> Option<()> {
    loop {
        b.refill();
        o.room()?;
        // um código de literal/comprimento + distância gasta no máximo 48 bits
        let mut s = b.symbol(lit)?;
        if s < 256 {
            o.literal(s as u8);
            s = b.symbol(lit)?;
            if s < 256 {
                o.literal(s as u8);
                continue;
            }
            b.refill();
        }
        if s == 256 {
            return Some(());
        }
        let i = usize::from(s - 257);
        let len = usize::from(*LEN_BASE.get(i)?) + b.take(u32::from(*LEN_EXTRA.get(i)?))? as usize;
        let d = usize::from(b.symbol(dist)?);
        let back =
            usize::from(*DIST_BASE.get(d)?) + b.take(u32::from(*DIST_EXTRA.get(d)?))? as usize;
        o.copy(back, len)?;
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::check::{Crc32, crc32};
    use crate::stream::MemStream;

    /// Compressor mínimo para os testes: Huffman fixo com repetições simples.
    pub(crate) fn deflate(data: &[u8]) -> Vec<u8> {
        struct W(Vec<u8>, u32, u32);
        impl W {
            fn bits(&mut self, v: u32, n: u32) {
                self.1 |= v << self.2;
                self.2 += n;
                while self.2 >= 8 {
                    self.0.push(self.1 as u8);
                    self.1 >>= 8;
                    self.2 -= 8;
                }
            }
            fn code(&mut self, c: u32, n: u32) {
                self.bits(c.reverse_bits() >> (32 - n), n);
            }
            fn sym(&mut self, s: u32) {
                match s {
                    0..=143 => self.code(0x30 + s, 8),
                    144..=255 => self.code(0x190 + s - 144, 9),
                    256..=279 => self.code(s - 256, 7),
                    _ => self.code(0xC0 + s - 280, 8),
                }
            }
        }
        let mut w = W(Vec::new(), 0, 0);
        w.bits(1, 1);
        w.bits(1, 2);
        let mut i = 0;
        while i < data.len() {
            // procura repetição a distância 1, 4 ou 256 (exercita os três jeitos de copiar)
            let best = [1usize, 4, 256]
                .iter()
                .filter(|&&d| d <= i)
                .map(|&d| {
                    let n = (0..258.min(data.len() - i))
                        .take_while(|&k| data[i + k] == data[i + k - d])
                        .count();
                    (n, d)
                })
                .max()
                .unwrap_or((0, 0));
            if best.0 >= 3 {
                let li = LEN_BASE
                    .iter()
                    .rposition(|&b| usize::from(b) <= best.0)
                    .unwrap();
                w.sym(257 + li as u32);
                w.bits(
                    best.0 as u32 - u32::from(LEN_BASE[li]),
                    u32::from(LEN_EXTRA[li]),
                );
                let di = DIST_BASE
                    .iter()
                    .rposition(|&b| usize::from(b) <= best.1)
                    .unwrap();
                w.code(di as u32, 5);
                w.bits(
                    best.1 as u32 - u32::from(DIST_BASE[di]),
                    u32::from(DIST_EXTRA[di]),
                );
                i += best.0;
            } else {
                w.sym(u32::from(data[i]));
                i += 1;
            }
        }
        w.sym(256);
        if w.2 > 0 {
            w.bits(0, 8 - w.2);
        }
        w.0
    }

    fn run_all(z: &[u8]) -> (Inflated, u32, Vec<u8>) {
        let s = MemStream(z);
        let mut c = Crc32::new();
        let mut v = Vec::new();
        let r = inflate(&mut Seq::new(&s, 0), u64::MAX, &mut |b| {
            c.update(b);
            v.extend_from_slice(b);
        });
        (r, c.finish(), v)
    }

    #[test]
    fn ida_e_volta() {
        let mut data = Vec::new();
        let mut x = 1u32;
        for i in 0..200_000u32 {
            x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
            data.push(if i % 1000 < 600 {
                (i / 1000) as u8
            } else {
                (x >> 16) as u8
            });
        }
        let mut z = deflate(&data);
        let n = z.len() as u64;
        z.extend_from_slice(&[0xAA; 100]);
        let (r, c, v) = run_all(&z);
        assert!(r.ok);
        assert_eq!((r.end, r.out), (n, data.len() as u64));
        assert_eq!(c, crc32(&data));
        assert!(v == data);
    }

    #[test]
    fn bloco_sem_compressao_e_invalidos() {
        let mut z = vec![1u8, 5, 0, 0xFA, 0xFF];
        z.extend_from_slice(b"salve!");
        let (r, _, v) = run_all(&z);
        assert!(r.ok && r.end == 10 && v == b"salve");
        assert!(!run_all(&[1, 5, 0, 0, 0, 1, 2, 3, 4, 5]).0.ok);
        assert!(!run_all(&[7, 0, 0]).0.ok);
        assert!(!run_all(&[]).0.ok);
        // distância antes do começo
        assert!(!run_all(&[0x4B, 0x04, 0xFF, 0xFF, 0xFF]).0.ok);
    }
}
