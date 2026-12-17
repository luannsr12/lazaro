//! JPEG: caminhada pelos marcadores e decodificação Huffman de verdade (sequencial e
//! progressiva), sem reconstruir pixels.
//!
//! Decodificar é o que separa "parece um JPEG" de "este JPEG está inteiro": quando um
//! pedaço foi sobrescrito, o código deixa de fazer sentido poucas centenas de bytes depois.

use crate::stream::{Reader, Seq, SubStream, all_zero, word};
use crate::{Category, Found, Quality, found, isobmff, tiff, util};

/// Blocos 8x8 por componente aceitos na decodificação progressiva (256 megapixels).
const MAX_BLOCKS: u64 = 4_000_000;
const MAX_SCANS: u32 = 200;
const MAX_SEGMENTS: u32 = 4000;

pub(crate) fn is_head(h: &[u8]) -> bool {
    matches!(h, [0xFF, 0xD8, 0xFF, m, ..]
        if matches!(m, 0xC0..=0xC4 | 0xDB | 0xDD | 0xE0..=0xEF | 0xFE))
}

const FAST: u32 = 9;

struct Huff {
    /// `comprimento << 8 | símbolo`; zero quando o código é mais longo que `FAST`.
    fast: [u16; 1 << FAST],
    /// Primeiro código de 16 bits (alinhado à esquerda) que já não cabe no comprimento.
    limit: [u32; 17],
    /// Soma que leva do código ao índice do símbolo.
    delta: [i32; 17],
    vals: [u8; 256],
}

impl Huff {
    fn new(counts: &[u8; 16], values: &[u8]) -> Option<Box<Huff>> {
        let mut h = Box::new(Huff {
            fast: [0; 1 << FAST],
            limit: [0; 17],
            delta: [0; 17],
            vals: [0; 256],
        });
        h.vals.get_mut(..values.len())?.copy_from_slice(values);
        let mut code = 0u32;
        let mut k = 0usize;
        for (i, &c) in counts.iter().enumerate() {
            let len = i as u32 + 1;
            *h.delta.get_mut(i + 1)? = k as i32 - code as i32;
            for _ in 0..c {
                if code >= 1 << len {
                    return None;
                }
                if len <= FAST {
                    let first = (code << (FAST - len)) as usize;
                    let entry = (len as u16) << 8 | u16::from(*values.get(k)?);
                    h.fast
                        .get_mut(first..first + (1usize << (FAST - len)))?
                        .fill(entry);
                }
                code += 1;
                k += 1;
            }
            *h.limit.get_mut(i + 1)? = code << (16 - len);
            code <<= 1;
        }
        Some(h)
    }
}

struct Comp {
    id: u8,
    h: u32,
    v: u32,
    tq: u8,
    /// Blocos reais (varredura só deste componente).
    bw: u64,
    bh: u64,
    /// Blocos com preenchimento (varredura intercalada).
    stride: u64,
    rows: u64,
    /// Coeficientes já diferentes de zero, um bit por coeficiente (progressivo).
    nz: Vec<u64>,
}

struct Frame {
    progressive: bool,
    /// Formato que sabemos decodificar.
    decodable: bool,
    wide: bool,
    width: u32,
    height: u32,
    mcux: u64,
    mcuy: u64,
    comps: Vec<Comp>,
}

/// Leitor de bits do trecho comprimido: desfaz o `FF 00` e para no primeiro marcador.
struct Bits<'s> {
    q: Seq<'s>,
    buf: u64,
    n: u32,
    /// Posição do `FF` do marcador que interrompeu a leitura (ou do fim do conteúdo).
    stop: Option<u64>,
}

impl<'s> Bits<'s> {
    fn new(q: Seq<'s>) -> Self {
        Bits {
            q,
            buf: 0,
            n: 0,
            stop: None,
        }
    }

    #[inline]
    fn fill(&mut self) {
        if self.stop.is_some() {
            return;
        }
        if let Some(b) = self.q.chunk().get(..8) {
            let w = word(b);
            let inv = !w;
            // nenhum byte FF entre os oito?
            if inv.wrapping_sub(0x0101_0101_0101_0101) & !inv & 0x8080_8080_8080_8080 == 0 {
                let take = (64 - self.n) / 8;
                if take == 0 {
                    return;
                }
                let v = w.swap_bytes();
                let bits = take * 8;
                let keep = if bits == 64 {
                    v
                } else {
                    v & !(u64::MAX >> bits)
                };
                self.buf |= keep >> self.n;
                self.n += bits;
                self.q.consume(take as usize);
                return;
            }
        }
        while self.n <= 56 {
            let Some(b) = self.q.next() else {
                self.stop = Some(self.q.position());
                return;
            };
            if b == 0xFF {
                match self.q.peek() {
                    Some(0) => self.q.consume(1),
                    Some(0xFF) => continue,
                    _ => {
                        self.stop = Some(self.q.position() - 1);
                        return;
                    }
                }
            }
            self.buf |= u64::from(b) << (56 - self.n);
            self.n += 8;
        }
    }

    #[inline]
    fn need(&mut self, k: u32) -> Option<()> {
        if self.n < k {
            self.fill();
            if self.n < k {
                return None;
            }
        }
        Some(())
    }

    #[inline]
    fn take(&mut self, k: u32) -> Option<u32> {
        if k == 0 {
            return Some(0);
        }
        self.need(k)?;
        let v = (self.buf >> (64 - k)) as u32;
        self.buf <<= k;
        self.n -= k;
        Some(v)
    }

    #[inline]
    fn symbol(&mut self, h: &Huff) -> Option<u8> {
        if self.n < 32 {
            self.fill();
        }
        let e = h
            .fast
            .get((self.buf >> (64 - FAST)) as usize)
            .copied()
            .unwrap_or(0);
        if e != 0 {
            let l = u32::from(e >> 8);
            if l > self.n {
                return None;
            }
            self.buf <<= l;
            self.n -= l;
            return Some(e as u8);
        }
        let top = (self.buf >> 48) as u32;
        for l in (FAST + 1)..=16 {
            if top < h.limit.get(l as usize).copied()? {
                if l > self.n {
                    return None;
                }
                let code = (top >> (16 - l)) as i32;
                let i = usize::try_from(code + h.delta.get(l as usize).copied()?).ok()?;
                self.buf <<= l;
                self.n -= l;
                return h.vals.get(i).copied();
            }
        }
        None
    }

    /// Valor com sinal de `s` bits (extensão do JPEG).
    #[inline]
    fn signed(&mut self, s: u32) -> Option<i32> {
        if s == 0 {
            return Some(0);
        }
        let v = self.take(s)? as i32;
        Some(if v < 1 << (s - 1) {
            v - (1 << s) + 1
        } else {
            v
        })
    }

    fn position(&self) -> u64 {
        match self.stop {
            Some(p) => p,
            None => self.q.position().saturating_sub(u64::from(self.n / 8)),
        }
    }

    /// O trecho comprimido acabou: só restam bits de preenchimento e o próximo byte é um
    /// marcador. Deixa a leitura no código do marcador.
    fn at_marker(&mut self) -> bool {
        if self.n < 8 && self.stop.is_none() {
            self.fill();
        }
        self.n < 8 && self.stop.is_some()
    }

    /// Exige o marcador de reinício esperado e recomeça a leitura de bits.
    fn restart(&mut self, expect: u8) -> Option<()> {
        if !self.at_marker() || self.q.next()? != 0xD0 + (expect & 7) {
            return None;
        }
        self.stop = None;
        self.n = 0;
        self.buf = 0;
        Some(())
    }
}

struct ScanComp {
    idx: usize,
    dc: usize,
    ac: usize,
}

struct Dec<'a> {
    stream: &'a dyn crate::Stream,
    dc: [Option<Box<Huff>>; 4],
    ac: [Option<Box<Huff>>; 4],
    q0: [u16; 4],
    interval: u64,
}

struct Params {
    ss: u32,
    se: u32,
    ah: u32,
    al: u32,
}

/// Como terminou a leitura de uma varredura.
enum ScanEnd {
    /// Posição do marcador seguinte.
    Marker(u64),
    /// O código quebrou; até aqui estava bom.
    Broken(u64),
}

impl Dec<'_> {
    /// Decodifica a varredura que começa em `start`.
    fn scan(&self, f: &mut Frame, sel: &[ScanComp], p: &Params, start: u64) -> ScanEnd {
        let mut b = Bits::new(Seq::new(self.stream, start));
        let mut good = start;
        if self.run(f, sel, p, &mut b, &mut good).is_none() {
            return ScanEnd::Broken(good);
        }
        good = b.position();
        if b.at_marker() {
            return match b.stop {
                Some(m) if b.q.peek().is_some() => ScanEnd::Marker(m),
                _ => ScanEnd::Broken(good),
            };
        }
        // Alguns codificadores deixam sobras antes do marcador.
        match skip_entropy(self.stream, good, 1024) {
            Some(m) => ScanEnd::Marker(m),
            None => ScanEnd::Broken(good),
        }
    }

    fn run(
        &self,
        f: &mut Frame,
        sel: &[ScanComp],
        p: &Params,
        b: &mut Bits<'_>,
        good: &mut u64,
    ) -> Option<()> {
        let mut pred = [0i32; 4];
        let mut eob = 0u32;
        let mut rst = 0u8;
        let single = match sel {
            [one] => Some(one),
            _ => None,
        };
        let (cols, units) = match single {
            Some(s) => {
                let c = f.comps.get(s.idx)?;
                (c.bw, c.bw * c.bh)
            }
            None => (f.mcux, f.mcux * f.mcuy),
        };
        let dc_lim = if f.wide { 15 } else { 11 };
        let ac_lim = if f.wide { 14 } else { 10 };
        let progressive = f.progressive;
        let (mut x, mut y) = (0u64, 0u64);
        for u in 0..units {
            if self.interval > 0 && u > 0 && u % self.interval == 0 {
                if eob != 0 {
                    return None;
                }
                b.restart(rst)?;
                rst = (rst + 1) & 7;
                pred = [0; 4];
                *good = b.position();
            }
            if u % 32 == 0 {
                *good = b.position();
            }
            match single {
                Some(s) => {
                    let c = f.comps.get_mut(s.idx)?;
                    if progressive {
                        let i = (y * c.stride + x) as usize;
                        self.progressive(b, s, c, i, p, pred.first_mut()?, &mut eob, dc_lim)?;
                    } else {
                        self.sequential(b, s, c.tq, pred.first_mut()?, dc_lim, ac_lim)?;
                    }
                }
                None => {
                    for (s, pr) in sel.iter().zip(pred.iter_mut()) {
                        let c = f.comps.get_mut(s.idx)?;
                        for _ in 0..c.h * c.v {
                            if progressive {
                                // varredura intercalada só existe para o coeficiente DC
                                self.progressive(b, s, c, 0, p, pr, &mut eob, dc_lim)?;
                            } else {
                                self.sequential(b, s, c.tq, pr, dc_lim, ac_lim)?;
                            }
                        }
                    }
                }
            }
            x += 1;
            if x == cols {
                x = 0;
                y += 1;
            }
        }
        Some(())
    }

    /// Soma a diferença DC e confere se o valor ainda é possível para amostras de 8 bits.
    #[inline]
    fn dc(&self, pred: &mut i32, diff: i32, shift: u32, tq: u8, wide: bool) -> Option<()> {
        *pred = pred.checked_add(diff)?;
        let q = i64::from(self.q0.get(usize::from(tq & 3)).copied()?.max(1));
        let v = (i64::from(*pred) << shift) * q;
        let max = if wide { 1 << 18 } else { 1 << 14 };
        (v.abs() <= max).then_some(())
    }

    #[inline]
    fn sequential(
        &self,
        b: &mut Bits<'_>,
        s: &ScanComp,
        tq: u8,
        pred: &mut i32,
        dc_lim: u8,
        ac_lim: u8,
    ) -> Option<()> {
        let dc = self.dc.get(s.dc)?.as_deref()?;
        let ac = self.ac.get(s.ac)?.as_deref()?;
        let t = b.symbol(dc)?;
        if t > dc_lim {
            return None;
        }
        let d = b.signed(u32::from(t))?;
        self.dc(pred, d, 0, tq, dc_lim > 11)?;
        let mut k = 1u32;
        while k < 64 {
            let rs = b.symbol(ac)?;
            let (r, s) = (u32::from(rs >> 4), rs & 15);
            if s == 0 {
                if r != 15 {
                    break;
                }
                k += 16;
            } else {
                k += r + 1;
                if s > ac_lim || k > 64 {
                    return None;
                }
                b.take(u32::from(s))?;
            }
        }
        (k <= 64).then_some(())
    }

    #[allow(clippy::too_many_arguments)]
    fn progressive(
        &self,
        b: &mut Bits<'_>,
        s: &ScanComp,
        c: &mut Comp,
        i: usize,
        p: &Params,
        pred: &mut i32,
        eob: &mut u32,
        dc_lim: u8,
    ) -> Option<()> {
        if p.ss == 0 {
            if p.ah != 0 {
                return b.take(1).map(|_| ());
            }
            let t = b.symbol(self.dc.get(s.dc)?.as_deref()?)?;
            if t > dc_lim {
                return None;
            }
            let d = b.signed(u32::from(t))?;
            return self.dc(pred, d, p.al, c.tq, dc_lim > 11);
        }
        let ac = self.ac.get(s.ac)?.as_deref()?;
        let nz = c.nz.get_mut(i)?;
        if p.ah == 0 {
            if *eob > 0 {
                *eob -= 1;
                return Some(());
            }
            let mut k = p.ss;
            while k <= p.se {
                let rs = b.symbol(ac)?;
                let (r, s) = (u32::from(rs >> 4), u32::from(rs & 15));
                if s != 0 {
                    k += r;
                    if k > p.se || s > 14 {
                        return None;
                    }
                    b.take(s)?;
                    *nz |= 1 << k;
                    k += 1;
                } else if r == 15 {
                    k += 16;
                } else {
                    *eob = (1 << r) - 1 + b.take(r)?;
                    break;
                }
            }
            return Some(());
        }
        // refinamento: cada coeficiente já conhecido ganha um bit
        let mut k = p.ss;
        if *eob == 0 {
            while k <= p.se {
                let rs = b.symbol(ac)?;
                let (mut r, s) = (u32::from(rs >> 4), u32::from(rs & 15));
                if s > 1 {
                    return None;
                }
                if s == 1 {
                    b.take(1)?;
                } else if r != 15 {
                    *eob = (1 << r) + b.take(r)?;
                    break;
                }
                while k <= p.se {
                    if *nz >> k & 1 != 0 {
                        b.take(1)?;
                    } else {
                        if r == 0 {
                            break;
                        }
                        r -= 1;
                    }
                    k += 1;
                }
                if s == 1 {
                    if k > p.se {
                        return None;
                    }
                    *nz |= 1 << k;
                }
                k += 1;
            }
        }
        if *eob > 0 {
            while k <= p.se {
                if *nz >> k & 1 != 0 {
                    b.take(1)?;
                }
                k += 1;
            }
            *eob -= 1;
        }
        Some(())
    }
}

/// Pula o trecho comprimido só pelas regras de marcador: depois de `FF` só vale `00`,
/// reinício ou um marcador conhecido. Devolve a posição do marcador seguinte, ou `None` se
/// algo fora da regra aparecer antes, depois de `max` bytes, ou se passarem 64 KiB sem
/// nenhum `FF` (dado comprimido tem um a cada poucas centenas de bytes).
fn skip_entropy(stream: &dyn crate::Stream, start: u64, max: u64) -> Option<u64> {
    let mut q = Seq::new(stream, start);
    let mut last = start;
    loop {
        if q.position() - start > max || q.position() - last > 64 * 1024 {
            return None;
        }
        let c = q.chunk();
        if c.is_empty() {
            return None;
        }
        match c.iter().position(|&b| b == 0xFF) {
            None => {
                let n = c.len();
                q.consume(n);
            }
            Some(i) => {
                q.consume(i + 1);
                last = q.position();
                loop {
                    let at = q.position() - 1;
                    match q.next()? {
                        0xFF => continue,
                        0 | 0xD0..=0xD7 => break,
                        0xC0..=0xCF | 0xD9..=0xDF | 0xE0..=0xEF | 0xFE => return Some(at),
                        _ => return None,
                    }
                }
            }
        }
    }
}

/// Recua `end` sobre blocos zerados: zeros decodificam como área lisa, mas são buraco.
fn trim_zeros(rd: &Reader<'_>, start: u64, mut end: u64) -> u64 {
    while end > start {
        let n = (end - start).min(1024);
        let b = rd.vec_upto(end - n, n);
        if b.is_empty() {
            break;
        }
        if !all_zero(&b) {
            let keep = b.iter().rposition(|&x| x != 0).map_or(0, |i| i + 1);
            return end - n + keep as u64;
        }
        end -= n;
    }
    end
}

fn frame(rd: &Reader<'_>, marker: u8, body: u64, len: u64) -> Option<Frame> {
    let [prec, h1, h0, w1, w0, n] = rd.get::<6>(body)?;
    let height = u32::from(u16::from_be_bytes([h1, h0]));
    let width = u32::from(u16::from_be_bytes([w1, w0]));
    if width == 0 || height == 0 || n == 0 || n > 4 || len != 6 + 3 * u64::from(n) {
        return None;
    }
    if !matches!(prec, 2..=16) {
        return None;
    }
    let mut comps = Vec::new();
    for i in 0..u64::from(n) {
        let [id, hv, tq] = rd.get::<3>(body + 6 + 3 * i)?;
        let (h, v) = (u32::from(hv >> 4), u32::from(hv & 15));
        if !(1..=4).contains(&h) || !(1..=4).contains(&v) || tq > 3 {
            return None;
        }
        comps.push(Comp {
            id,
            h,
            v,
            tq,
            bw: 0,
            bh: 0,
            stride: 0,
            rows: 0,
            nz: Vec::new(),
        });
    }
    let hmax = comps.iter().map(|c| c.h).max()?;
    let vmax = comps.iter().map(|c| c.v).max()?;
    let mcux = u64::from(width.div_ceil(8 * hmax));
    let mcuy = u64::from(height.div_ceil(8 * vmax));
    for c in &mut comps {
        c.bw = u64::from((width * c.h).div_ceil(hmax).div_ceil(8));
        c.bh = u64::from((height * c.v).div_ceil(vmax).div_ceil(8));
        c.stride = mcux * u64::from(c.h);
        c.rows = mcuy * u64::from(c.v);
    }
    let progressive = marker == 0xC2;
    let small = comps.iter().all(|c| c.stride * c.rows <= MAX_BLOCKS);
    Some(Frame {
        progressive,
        decodable: matches!(marker, 0xC0..=0xC2)
            && matches!(prec, 8 | 12)
            && (small || !progressive),
        wide: prec > 8,
        width,
        height,
        mcux,
        mcuy,
        comps,
    })
}

struct Walk {
    size: u64,
    quality: Quality,
    dims: Option<(u32, u32)>,
    when: Option<util::Stamp>,
    /// Fim declarado pelo índice de várias imagens (MPF).
    mpf_end: u64,
}

/// Caminha pelos marcadores de `rd` a partir do começo.
fn walk(rd: &Reader<'_>) -> Option<Walk> {
    if !rd.is(0, &[0xFF, 0xD8, 0xFF]) {
        return None;
    }
    let mut d = Dec {
        stream: rd.stream(),
        dc: [None, None, None, None],
        ac: [None, None, None, None],
        q0: [1; 4],
        interval: 0,
    };
    let mut f: Option<Frame> = None;
    let mut w = Walk {
        size: 2,
        quality: Quality::Partial,
        dims: None,
        when: None,
        mpf_end: 0,
    };
    let mut pos = 2u64;
    let mut scans = 0u32;
    let mut scan_bytes = 0u64;
    let mut damaged = false;
    let mut unverified = false;
    for _ in 0..MAX_SEGMENTS {
        // preenchimento com FF antes do código é permitido
        if rd.u8(pos) != Some(0xFF) {
            break;
        }
        let mut code = rd.u8(pos + 1);
        let fill_end = pos + 4096;
        while code == Some(0xFF) && pos < fill_end {
            pos += 1;
            code = rd.u8(pos + 1);
        }
        let Some(m) = code else { break };
        if m == 0xD9 {
            if scans == 0 {
                return None;
            }
            w.size = pos + 2;
            w.quality = if damaged {
                Quality::Partial
            } else if unverified {
                Quality::Declared
            } else {
                Quality::Complete
            };
            return Some(w);
        }
        if !matches!(m, 0xC0..=0xCF | 0xDA..=0xDF | 0xE0..=0xEF | 0xF0..=0xFE) {
            break;
        }
        let Some(seg) = rd.be16(pos + 2).map(u64::from) else {
            break;
        };
        let body = pos + 4;
        if seg < 2 || !rd.fits(pos + 2, seg) {
            break;
        }
        let len = seg - 2;
        let next = body + len;
        match m {
            0xC4 => {
                if tables(rd, body, len, &mut d).is_none() {
                    break;
                }
            }
            0xDB => {
                if quant(rd, body, len, &mut d).is_none() {
                    break;
                }
            }
            0xDD => d.interval = u64::from(rd.be16(body).unwrap_or(0)),
            0xC0..=0xCF if m != 0xC8 && m != 0xCC => {
                if f.is_some() {
                    break;
                }
                match frame(rd, m, body, len) {
                    Some(x) => {
                        w.dims = Some((x.width, x.height));
                        f = Some(x);
                    }
                    None => break,
                }
            }
            0xE1 if rd.is(body, b"Exif\0") && len > 14 && w.when.is_none() => {
                if let Some((t, _)) = tiff::exif(rd, body + 6, len - 6) {
                    w.when = t;
                }
            }
            0xE2 if rd.is(body, b"MPF\0") => {
                w.mpf_end = mpf(rd, body + 4, len - 4).unwrap_or(0);
            }
            0xDA => {
                let Some(fr) = f.as_mut() else { break };
                scans += 1;
                if scans > MAX_SCANS {
                    break;
                }
                let Some((sel, p)) = scan_header(rd, body, len, fr) else {
                    break;
                };
                let end = if fr.decodable && !damaged {
                    if fr.progressive && p.ss > 0 {
                        for s in &sel {
                            if let Some(c) = fr.comps.get_mut(s.idx) {
                                if c.nz.is_empty() {
                                    c.nz = vec![0; (c.stride * c.rows) as usize];
                                }
                            }
                        }
                    }
                    d.scan(fr, &sel, &p, next)
                } else {
                    unverified = true;
                    ScanEnd::Broken(next)
                };
                match end {
                    ScanEnd::Marker(m) => {
                        scan_bytes += m - next;
                        w.size = m;
                        pos = m;
                        continue;
                    }
                    ScanEnd::Broken(good) => {
                        damaged |= fr.decodable;
                        let good = trim_zeros(rd, next, good);
                        scan_bytes += good - next;
                        w.size = w.size.max(good);
                        // o código quebrou, mas os marcadores podem continuar em ordem
                        match skip_entropy(rd.stream(), next, u64::MAX) {
                            Some(m) => {
                                if !fr.decodable {
                                    scan_bytes += m - next;
                                    w.size = m;
                                }
                                pos = m;
                                continue;
                            }
                            None => break,
                        }
                    }
                }
            }
            _ => {}
        }
        pos = next;
        if !damaged {
            w.size = pos;
        }
    }
    // quebrou antes do fim: só vale a pena se sobrou imagem de verdade
    (w.dims.is_some() && scan_bytes >= 1024 && w.size >= 2048).then_some(w)
}

fn tables(rd: &Reader<'_>, body: u64, len: u64, d: &mut Dec<'_>) -> Option<()> {
    let v = rd.vec(body, len)?;
    let mut b = v.as_slice();
    while !b.is_empty() {
        let (&tc, rest) = b.split_first()?;
        let counts: [u8; 16] = rest.get(..16)?.try_into().ok()?;
        let n: usize = counts.iter().map(|&c| usize::from(c)).sum();
        if n > 256 || tc & 15 > 3 || tc >> 4 > 1 {
            return None;
        }
        let vals = rest.get(16..16 + n)?;
        let h = Huff::new(&counts, vals)?;
        let slot = if tc >> 4 == 0 { &mut d.dc } else { &mut d.ac };
        *slot.get_mut(usize::from(tc & 15))? = Some(h);
        b = rest.get(16 + n..)?;
    }
    Some(())
}

fn quant(rd: &Reader<'_>, body: u64, len: u64, d: &mut Dec<'_>) -> Option<()> {
    let mut off = 0u64;
    while off < len {
        let pq = rd.u8(body + off)?;
        let wide = pq >> 4;
        if wide > 1 || pq & 15 > 3 {
            return None;
        }
        let first = if wide == 1 {
            rd.be16(body + off + 1)?
        } else {
            u16::from(rd.u8(body + off + 1)?)
        };
        *d.q0.get_mut(usize::from(pq & 15))? = first;
        off += 1 + 64 * (1 + u64::from(wide));
    }
    (off == len).then_some(())
}

fn scan_header(rd: &Reader<'_>, body: u64, len: u64, f: &Frame) -> Option<(Vec<ScanComp>, Params)> {
    let n = u64::from(rd.u8(body)?);
    if n == 0 || n > 4 || len != 4 + 2 * n {
        return None;
    }
    let mut sel = Vec::new();
    for i in 0..n {
        let [id, t] = rd.get::<2>(body + 1 + 2 * i)?;
        let idx = f.comps.iter().position(|c| c.id == id)?;
        sel.push(ScanComp {
            idx,
            dc: usize::from(t >> 4),
            ac: usize::from(t & 15),
        });
    }
    let [ss, se, a] = rd.get::<3>(body + 1 + 2 * n)?;
    let p = Params {
        ss: u32::from(ss),
        se: u32::from(se),
        ah: u32::from(a >> 4),
        al: u32::from(a & 15),
    };
    if f.progressive {
        let ok = p.se < 64
            && p.al <= 13
            && if p.ss == 0 {
                p.se == 0
            } else {
                p.se >= p.ss && n == 1
            };
        if !ok {
            return None;
        }
    }
    Some((sel, p))
}

/// Índice de várias imagens (MPF, CIPA DC-007): devolve o fim da última, relativo ao começo
/// do arquivo, se todas começarem por um JPEG de verdade.
fn mpf(rd: &Reader<'_>, base: u64, len: u64) -> Option<u64> {
    let be = match &rd.get::<2>(base)? {
        b"II" => false,
        b"MM" => true,
        _ => return None,
    };
    let u16 = |o: u64| if be { rd.be16(o) } else { rd.le16(o) };
    let u32 = |o: u64| if be { rd.be32(o) } else { rd.le32(o) };
    let ifd = base + u64::from(u32(base + 4)?);
    let n = u64::from(u16(ifd)?);
    let mut end = 0u64;
    for i in 0..n.min(32) {
        let e = ifd + 2 + 12 * i;
        if u16(e)? != 0xB002 {
            continue;
        }
        let count = u64::from(u32(e + 4)?) / 16;
        let at = base + u64::from(u32(e + 8)?);
        if at + count * 16 > base + len {
            return None;
        }
        for k in 0..count.min(64) {
            let size = u64::from(u32(at + 16 * k + 4)?);
            let off = u64::from(u32(at + 16 * k + 8)?);
            let start = if off == 0 { 0 } else { base + off };
            if off != 0 && !rd.is(start, &[0xFF, 0xD8, 0xFF]) {
                continue;
            }
            end = end.max(start + size);
        }
    }
    (end > 0 && end <= rd.len()).then_some(end)
}

pub(crate) fn examine(rd: &Reader<'_>) -> Option<Found> {
    let w = walk(rd)?;
    let mut size = w.size;
    if w.quality == Quality::Complete {
        // Celulares guardam outras imagens (MPF) ou um vídeo curto depois da foto, sem
        // alinhamento com setores: é continuação do mesmo arquivo.
        if w.mpf_end > size && w.mpf_end - size < 64 << 20 && rd.is(w.mpf_end - 2, &[0xFF, 0xD9]) {
            size = w.mpf_end;
        }
        for _ in 0..4 {
            if size % 512 == 0 {
                break;
            }
            let sub = SubStream::new(rd.stream(), size);
            let r = Reader::new(&sub);
            if r.is(0, &[0xFF, 0xD8, 0xFF]) {
                match walk(&r) {
                    Some(x) if x.quality == Quality::Complete => size += x.size,
                    _ => break,
                }
            } else if r.is(4, b"ftyp") {
                match isobmff::examine(&r) {
                    Some(x) if x.quality != Quality::Partial => size += x.size,
                    _ => break,
                }
            } else {
                break;
            }
        }
    }
    let mut f = found("jpg", "Imagem JPEG", Category::Image, size, w.quality);
    f.dimensions = w.dims;
    f.set_date(w.when);
    Some(f)
}
