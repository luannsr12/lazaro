//! PDF e RTF.
//!
//! O PDF termina em `startxref N %%EOF`, mas pode ter vários: um por atualização incremental,
//! um no começo quando é linearizado e os dos anexos. `N` aponta para a tabela de referências
//! a partir do início do arquivo, e é isso que confirma que nada se deslocou no meio.

use crate::stream::{Reader, all_zero};
use crate::{Category, Found, Quality, found, util};

/// Sem nenhum sinal de estrutura por tanto tempo, já não é mais o PDF.
const MAX_SILENCE: u64 = 64 << 20;
const CHUNK: usize = 128 * 1024;
const OVERLAP: usize = 64;

struct Scan {
    title: Option<String>,
    xmp_title: Option<String>,
    when: Option<util::Stamp>,
    encrypted: bool,
    objects: u64,
    /// Fim do último `endobj`/`endstream`.
    last: u64,
}

pub(crate) fn pdf(rd: &Reader<'_>) -> Option<Found> {
    let head = rd.vec_upto(0, 1024);
    if !matches!(
        head.as_slice(),
        [
            b'%',
            b'P',
            b'D',
            b'F',
            b'-',
            b'0'..=b'9',
            b'.',
            b'0'..=b'9',
            ..
        ]
    ) {
        return None;
    }
    let linear = util::find(&head, b"/Linearized")
        .and_then(|i| {
            let rest = head.get(i..)?;
            let j = util::find(rest, b"/L ").or_else(|| util::find(rest, b"/L\t"))?;
            number(rest.get(j + 2..)?)
        })
        .filter(|&l| l > 1024 && l <= rd.len());
    let mut s = Scan {
        title: None,
        xmp_title: None,
        when: None,
        encrypted: false,
        objects: 0,
        last: 0,
    };
    let (size, quality) = match scan(rd, linear, &mut s) {
        Some((end, true)) => (end, Quality::Complete),
        Some((end, false)) => (end, Quality::Partial),
        None => (s.last, Quality::Partial),
    };
    if s.objects == 0 || size < 200 || quality == Quality::Partial && size < 1024 {
        return None;
    }
    let mut f = found("pdf", "Documento PDF", Category::Document, size, quality);
    f.set_date(s.when);
    f.title = s
        .title
        .filter(|_| !s.encrypted)
        .or(s.xmp_title)
        .filter(|t| !t.eq_ignore_ascii_case("untitled"));
    Some(f)
}

fn scan(rd: &Reader<'_>, linear: Option<u64>, s: &mut Scan) -> Option<(u64, bool)> {
    let mut buf = vec![0u8; CHUNK];
    let mut base = 0u64;
    let mut zeros = 0u64;
    let mut sign = 0u64;
    loop {
        let n = rd.read_direct(base, &mut buf);
        let b = buf.get(..n)?;
        // a sobra fica para o próximo pedaço, para nenhuma palavra ficar partida
        let stop = if n == buf.len() { n - OVERLAP } else { n };
        if stop == 0 {
            return None;
        }
        zeros = if all_zero(b) { zeros + stop as u64 } else { 0 };
        if zeros > 1 << 20 || base.saturating_sub(sign) > MAX_SILENCE {
            return None;
        }
        for (i, &c) in b.get(..stop)?.iter().enumerate() {
            if !matches!(c, b'%' | b'e' | b'/' | b'<') {
                continue;
            }
            let w = b.get(i..)?;
            let at = base + i as u64;
            match c {
                b'e' => {
                    let k = if w.starts_with(b"endobj") {
                        s.objects += 1;
                        6
                    } else if w.starts_with(b"endstream") {
                        9
                    } else {
                        continue;
                    };
                    s.last = at + k;
                    sign = at;
                }
                b'%' if w.starts_with(b"%%EOF") => {
                    sign = at;
                    if let Some(r) = eof(rd, at, linear) {
                        return Some(r);
                    }
                }
                // outro PDF começando em fronteira de setor
                b'%' if at > 0 && at % 512 == 0 && w.starts_with(b"%PDF-") => return None,
                b'/' if w.starts_with(b"/CreationDate") => info(rd, at, s),
                b'/' if w.starts_with(b"/Encrypt") => s.encrypted = true,
                b'<' if w.starts_with(b"<dc:title>") => s.xmp_title = xmp(rd, at),
                _ => {}
            }
        }
        base += stop as u64;
        if n < buf.len() {
            return None;
        }
    }
}

/// Avalia um `%%EOF`. `Some((fim, confere))` se o arquivo acaba aqui.
fn eof(rd: &Reader<'_>, at: u64, linear: Option<u64>) -> Option<(u64, bool)> {
    let before = rd.vec_upto(at.saturating_sub(64), at.min(64));
    let target = util::rfind(&before, b"startxref")
        .and_then(|i| number(before.get(i + 9..)?))
        .filter(|&t| t > 0 && t < at);
    let valid = target.is_some_and(|t| xref_ok(rd, t));
    let after = rd.vec_upto(at + 5, 64);
    let space = after
        .iter()
        .take_while(|b| matches!(b, b' ' | b'\t' | b'\r' | b'\n'))
        .count();
    let next = after.get(space..).unwrap_or(&[]);
    // mais objetos: atualização incremental (ou a primeira parte de um linearizado)
    if is_obj(next) || next.starts_with(b"xref") || next.starts_with(b"endstream") {
        return None;
    }
    if let Some(l) = linear {
        if at + 5 < l && l - at > 64 {
            return None;
        }
    }
    let eol = after
        .iter()
        .take_while(|b| matches!(b, b'\r' | b'\n'))
        .count()
        .min(2);
    let end = at + 5 + eol as u64;
    match linear {
        // o tamanho exato está gravado no começo do arquivo
        Some(l) if l >= at + 5 => Some((l, valid)),
        _ => Some((end, valid)),
    }
}

fn digits(b: &[u8]) -> usize {
    b.iter().take_while(|c| c.is_ascii_digit()).count()
}

/// Primeiro número inteiro, pulando espaços.
fn number(b: &[u8]) -> Option<u64> {
    let skip = b.iter().take_while(|c| c.is_ascii_whitespace()).count();
    let b = b.get(skip..)?;
    let n = digits(b);
    if n == 0 || n > 19 {
        return None;
    }
    std::str::from_utf8(b.get(..n)?).ok()?.parse().ok()
}

/// `12 0 obj`
fn is_obj(b: &[u8]) -> bool {
    obj_number(b).is_some()
}

fn obj_number(b: &[u8]) -> Option<u64> {
    let a = digits(b);
    if a == 0 || a > 10 {
        return None;
    }
    let rest = b.get(a..)?;
    let sp = rest.iter().take_while(|c| **c == b' ').count();
    let rest = rest.get(sp..)?;
    let g = digits(rest);
    if sp == 0 || g == 0 || g > 5 {
        return None;
    }
    let rest = rest.get(g..)?;
    let sp = rest.iter().take_while(|c| c.is_ascii_whitespace()).count();
    if sp == 0 || !rest.get(sp..)?.starts_with(b"obj") {
        return None;
    }
    number(b)
}

/// `startxref` aponta para uma tabela `xref` ou para um objeto de referências. Na tabela
/// clássica, confere até 64 objetos nos lugares anotados.
fn xref_ok(rd: &Reader<'_>, at: u64) -> bool {
    let h = rd.vec_upto(at, 64);
    let skip = h.iter().take_while(|c| c.is_ascii_whitespace()).count();
    let body = h.get(skip..).unwrap_or(&[]);
    if is_obj(body) {
        return true;
    }
    if !body.starts_with(b"xref") {
        return false;
    }
    let mut pos = at + skip as u64 + 4;
    let (mut seen, mut bad) = (0u32, 0u32);
    for _ in 0..64 {
        let h = rd.vec_upto(pos, 64);
        let ws = h.iter().take_while(|c| c.is_ascii_whitespace()).count();
        let line = h.get(ws..).unwrap_or(&[]);
        let Some(first) = number(line) else { break };
        let d = digits(line);
        let Some(count) = number(line.get(d..).unwrap_or(&[])).filter(|c| *c < 1 << 24) else {
            break;
        };
        let sp = line
            .get(d..)
            .unwrap_or(&[])
            .iter()
            .take_while(|c| **c == b' ')
            .count();
        let d2 = digits(line.get(d + sp..).unwrap_or(&[]));
        let tail = line.get(d + sp + d2..).unwrap_or(&[]);
        let eol = tail.iter().take_while(|c| c.is_ascii_whitespace()).count();
        let table = pos + (ws + d + sp + d2 + eol) as u64;
        let step = (count / 64).max(1);
        let mut i = 0u64;
        while i < count && seen < 128 {
            let e = rd.vec_upto(table + i * 20, 20);
            if let (Some(b'n'), Some(off)) = (e.get(17), number(&e)) {
                if off > 0 {
                    seen += 1;
                    let o = rd.vec_upto(off, 32);
                    let ws = o.iter().take_while(|c| c.is_ascii_whitespace()).count();
                    if obj_number(o.get(ws..).unwrap_or(&[])) != Some(first + i) {
                        bad += 1;
                    }
                }
            }
            i += step;
        }
        pos = table + count * 20;
    }
    bad * 4 <= seen
}

/// Dicionário de informações em volta de um `/CreationDate`.
fn info(rd: &Reader<'_>, at: u64, s: &mut Scan) {
    let start = at.saturating_sub(2048);
    let v = rd.vec_upto(start, 4096);
    let mid = (at - start) as usize;
    let from = v
        .get(..mid)
        .and_then(|b| util::rfind(b, b" obj"))
        .unwrap_or(0);
    let to = v
        .get(mid..)
        .and_then(|b| util::find(b, b"endobj"))
        .map_or(v.len(), |i| mid + i);
    let dict = v.get(from..to).unwrap_or(&[]);
    let value = |key: &[u8]| {
        let i = util::find(dict, key)? + key.len();
        string(dict.get(i..)?)
    };
    if let Some(t) = value(b"/CreationDate").and_then(|d| util::parse_date(&d)) {
        s.when = Some(t);
    }
    if let Some(t) = value(b"/Title").and_then(|b| text(&b)) {
        s.title = Some(t);
    }
}

/// Cadeia PDF: `(texto)` com escapes ou `<hexadecimal>`.
fn string(b: &[u8]) -> Option<Vec<u8>> {
    let skip = b.iter().take_while(|c| c.is_ascii_whitespace()).count();
    let b = b.get(skip..)?;
    let mut out = Vec::new();
    match b.first()? {
        b'(' => {
            let mut depth = 1u32;
            let mut it = b.get(1..)?.iter().copied().peekable();
            while let Some(c) = it.next() {
                match c {
                    b'(' => depth += 1,
                    b')' => {
                        depth -= 1;
                        if depth == 0 {
                            return Some(out);
                        }
                    }
                    b'\\' => {
                        match it.next()? {
                            b'n' | b'r' | b't' | b'b' | b'f' => out.push(b' '),
                            b'\r' | b'\n' => {}
                            d @ b'0'..=b'7' => {
                                let mut v = u32::from(d - b'0');
                                for _ in 0..2 {
                                    match it.peek() {
                                        Some(d @ b'0'..=b'7') => {
                                            v = v * 8 + u32::from(d - b'0');
                                            it.next();
                                        }
                                        _ => break,
                                    }
                                }
                                out.push(v as u8);
                            }
                            other => out.push(other),
                        }
                        continue;
                    }
                    _ => {}
                }
                out.push(c);
            }
            None
        }
        b'<' => {
            let mut hi: Option<u8> = None;
            for &c in b.get(1..)? {
                if c == b'>' {
                    return Some(out);
                }
                let Some(d) = char::from(c).to_digit(16) else {
                    if c.is_ascii_whitespace() {
                        continue;
                    }
                    return None;
                };
                match hi.take() {
                    Some(h) => out.push(h << 4 | d as u8),
                    None => hi = Some(d as u8),
                }
            }
            None
        }
        _ => None,
    }
}

fn text(b: &[u8]) -> Option<String> {
    let s = match b {
        [0xFE, 0xFF, t @ ..] => util::utf16(t, true),
        [0xFF, 0xFE, t @ ..] => util::utf16(t, false),
        [0xEF, 0xBB, 0xBF, t @ ..] => util::utf8_or_latin1(t),
        // bytes de controle: cadeia cifrada ou lixo
        t if t.iter().any(|&c| c < 0x20 && !c.is_ascii_whitespace()) => return None,
        t => util::latin1(t),
    };
    util::title(&s)
}

/// `<dc:title><rdf:Alt><rdf:li xml:lang="x-default">Título</rdf:li>`
fn xmp(rd: &Reader<'_>, at: u64) -> Option<String> {
    let v = rd.vec_upto(at, 1024);
    let end = util::find(&v, b"</dc:title>").unwrap_or(v.len());
    util::xml_text(v.get(..end)?, "rdf:li").and_then(|t| util::title(&t))
}

/// RTF: texto com chaves balanceadas; `\binN` traz N bytes crus.
pub(crate) fn rtf(rd: &Reader<'_>) -> Option<Found> {
    if !rd.is(0, b"{\\rtf") {
        return None;
    }
    let mut q = rd.seq(0);
    let mut depth = 0u32;
    let mut end = 0u64;
    let mut closed = false;
    let mut spaces = 0u32;
    while let Some(c) = q.next() {
        match c {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1; // nunca passa de zero: sai do laço antes
                if depth == 0 {
                    closed = true;
                    break;
                }
            }
            b'\\' => {
                let Some(mut n) = q.next() else { break };
                if n != b'b' {
                    if n == 0 {
                        break;
                    }
                    continue;
                }
                // \binN
                let mut word = vec![n];
                let mut num = 0u64;
                let mut has = false;
                while let Some(x) = q.peek() {
                    n = x;
                    if n.is_ascii_alphabetic() && !has && word.len() < 8 {
                        word.push(n);
                    } else if n.is_ascii_digit() && num < 1 << 32 {
                        has = true;
                        num = num * 10 + u64::from(n - b'0');
                    } else {
                        break;
                    }
                    q.consume(1);
                }
                if word == b"bin" && has {
                    if q.peek() == Some(b' ') {
                        q.consume(1);
                    }
                    let to = q.position() + num;
                    if to > rd.len() {
                        break;
                    }
                    q = rd.seq(to);
                }
            }
            0..=8 | 0x0B | 0x0E..=0x1F => break,
            _ => {}
        }
        // um trecho enorme de espaços não é RTF
        spaces = if c == b' ' { spaces + 1 } else { 0 };
        if spaces > 1 << 20 {
            break;
        }
        end = q.position();
    }
    let mut size = end;
    if closed {
        size = q.position();
        // quebra de linha e, depois dela, o zero final que o WordPad grava
        for _ in 0..2 {
            match q.peek() {
                Some(b'\r' | b'\n') => {
                    q.consume(1);
                    size += 1;
                }
                _ => break,
            }
        }
        if size > end && rd.is(size - 1, b"\n\0") {
            size += 1;
        }
    }
    if size < 64 || !closed && size < 1024 {
        return None;
    }
    let quality = if closed {
        Quality::Complete
    } else {
        Quality::Partial
    };
    let mut f = found("rtf", "Documento RTF", Category::Document, size, quality);
    let head = rd.vec_upto(0, 16 * 1024);
    f.title = util::find(&head, b"{\\title ").and_then(|i| {
        let t = head.get(i + 8..)?;
        let e = t.iter().position(|b| matches!(b, b'}' | b'\\'))?;
        util::title(&util::latin1(t.get(..e)?))
    });
    Some(f)
}
