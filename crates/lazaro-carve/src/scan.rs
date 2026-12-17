//! Varredura sequencial do espaço livre.

use std::cell::{Cell, RefCell};
use std::time::{Duration, Instant};

use lazaro_core::{BlockSource, SourceError};

use crate::stream::{Layout, Shared, Stitched, all_zero, word};
use crate::{
    Carved, ISO_AT, Quality, ScanConfig, ScanProgress, Stream, disk, examine, mp3, parser, video,
};

/// Bytes lidos por vez.
const CHUNK: u64 = 4 << 20;
/// Sobra lida além do pedaço, para ver o início inteiro do último candidato e o descritor das
/// imagens ISO, que fica 32 KiB adiante.
const LOOK: u64 = 36 * 1024;
const HEAD: usize = 4096;
/// Leitura sem resultado tolerada antes de apertar o limite por exame.
const WASTE_BASE: u64 = 4 << 30;
const TIGHT_LIMIT: u64 = 32 << 20;

/// Entrega o progresso no máximo a cada 50 ms ou 16 MB.
struct Pulse<'a> {
    report: RefCell<&'a mut dyn FnMut(ScanProgress)>,
    now: Cell<ScanProgress>,
    last: Cell<(Instant, u64)>,
}

impl Pulse<'_> {
    fn tick(&self, force: bool) {
        let p = self.now.get();
        let (t, done) = self.last.get();
        if !force
            && p.done.saturating_sub(done) < 16 << 20
            && t.elapsed() < Duration::from_millis(50)
        {
            return;
        }
        if let Ok(mut f) = self.report.try_borrow_mut() {
            f(p);
        }
        self.last.set((Instant::now(), p.done));
    }

    fn update(&self, f: impl FnOnce(&mut ScanProgress)) {
        let mut p = self.now.get();
        f(&mut p);
        self.now.set(p);
    }
}

/// Próximo candidato dentro da janela.
struct Hit {
    at: u64,
    /// Início do cluster seguinte.
    next: u64,
}

/// Procura o próximo candidato em `[cur, end)`. Devolve também onde parou e quantos bytes
/// zerados passou.
fn next_hit(
    layout: &Layout,
    window: &(u64, Vec<u8>),
    mut cur: u64,
    end: u64,
    step: u64,
) -> (Option<Hit>, u64, u64) {
    let (base, data) = (window.0, window.1.as_slice());
    let mut zero = 0u64;
    let Some(mut part) = layout.part_at(cur) else {
        return (None, end, 0);
    };
    let tail = |from: usize, n: usize| {
        data.get(from..data.len().min(from.saturating_add(n)))
            .unwrap_or(&[])
    };
    while cur < end {
        let Some((start, range)) = layout.part(part) else {
            break;
        };
        let limit = start + range.len;
        if cur >= limit {
            part += 1;
            continue;
        }
        let next = (cur + step).min(limit);
        let i = (cur - base) as usize;
        let head = tail(i, HEAD);
        let iso = || disk::is_iso_descriptor(tail(i + ISO_AT, 7));
        let blank = head.get(..8).is_some_and(|b| word(b) == 0);
        if blank {
            // nenhum formato além do ISO começa com oito zeros
            if iso() {
                return (Some(Hit { at: cur, next }), cur, zero);
            }
            if all_zero(tail(i, (next - cur) as usize)) {
                zero += next - cur;
            }
        } else if parser(head).is_some() || iso() {
            return (Some(Hit { at: cur, next }), cur, zero);
        }
        cur = next;
    }
    (None, cur, zero)
}

/// Candidato que só parece início porque caiu no meio de um fluxo sincronizado já achado.
fn resync(ext: &str, head: &[u8]) -> bool {
    match ext {
        "ts" | "m2ts" => video::is_ts_head(head),
        "mpg" => video::is_ps_head(head),
        "mp3" | "mp2" => mp3::is_head(head),
        _ => false,
    }
}

pub(crate) fn run(
    src: &dyn BlockSource,
    cfg: &ScanConfig<'_>,
    on_found: &mut dyn FnMut(Carved),
    progress: &mut dyn FnMut(ScanProgress),
    stop: &dyn Fn() -> bool,
) -> Result<ScanProgress, SourceError> {
    let layout = Layout::new(cfg.ranges, src.len());
    let total = layout.total();
    let step = if cfg.step == 0 { 512 } else { cfg.step };
    let pulse = Pulse {
        report: RefCell::new(progress),
        now: Cell::new(ScanProgress {
            total,
            ..ScanProgress::default()
        }),
        last: Cell::new((Instant::now(), 0)),
    };
    let beat = || {
        pulse.tick(false);
        stop()
    };
    let shared = Shared::new(src, &layout, &beat);
    let mut cur = 0u64;
    // trechos já atribuídos a arquivos que não pudemos conferir: (extensão, fim)
    let mut covers: Vec<(&'static str, u64)> = Vec::new();
    let mut waste = 0u64;

    'scan: while cur < total {
        if stop() {
            break;
        }
        let end = (cur + CHUNK).min(total);
        let bad = load(&shared, cur)?;
        pulse.update(|p| p.unreadable += bad);
        while cur < end {
            let (hit, at, zero) = match shared.window.try_borrow() {
                Ok(w) => next_hit(&layout, &w, cur, end, step),
                Err(_) => (None, end, 0),
            };
            cur = at;
            pulse.update(|p| {
                p.done = at;
                p.zero += zero;
            });
            let Some(hit) = hit else { break };
            cur = hit.next;
            if layout.physical(hit.at).is_none_or(|p| (cfg.skip)(p)) {
                continue;
            }
            covers.retain(|(_, e)| *e > hit.at);
            let s = Stitched {
                shared: &shared,
                start: hit.at,
            };
            if !covers.is_empty() {
                let mut head = [0u8; HEAD];
                let n = s.read_at(0, &mut head).unwrap_or(0);
                let head = head.get(..n).unwrap_or(&[]);
                if covers.iter().any(|(e, _)| resync(e, head)) {
                    continue;
                }
            }
            shared.spent.set(0);
            shared
                .limit
                .set(if waste > WASTE_BASE.saturating_add(hit.at * 2) {
                    TIGHT_LIMIT
                } else {
                    u64::MAX
                });
            let found = examine(&s);
            if let Ok(mut f) = shared.fatal.try_borrow_mut() {
                if let Some(e) = f.take() {
                    return Err(e);
                }
            }
            if shared.interrupted.get() {
                cur = hit.at;
                break 'scan;
            }
            let Some(found) = found else {
                waste = waste.saturating_add(shared.spent.get());
                continue;
            };
            waste = waste.saturating_add(shared.spent.get().saturating_sub(found.size));
            let file_end = hit.at + found.size;
            // mesmo formato e mesmo fim: é a cauda do arquivo anterior
            if covers
                .iter()
                .any(|&(e, end)| e == found.ext && end == file_end)
            {
                continue;
            }
            let quality = found.quality;
            if quality == Quality::Complete {
                cur = round_up(&layout, file_end, step).max(hit.next);
            } else {
                covers.push((found.ext, file_end));
            }
            let carved = Carved {
                extents: layout.extents(hit.at, found.size),
                found,
            };
            on_found(carved);
            pulse.update(|p| {
                p.found += 1;
                p.done = cur.min(total);
            });
            pulse.tick(false);
        }
        pulse.tick(false);
    }
    pulse.update(|p| p.done = cur.min(total));
    pulse.tick(true);
    Ok(pulse.now.get())
}

/// Próximo início possível a partir de `at`, alinhado ao começo da faixa.
fn round_up(layout: &Layout, at: u64, step: u64) -> u64 {
    match layout.part_at(at).and_then(|i| layout.part(i)) {
        Some((start, range)) => {
            let k = (at - start).div_ceil(step);
            (start + k * step).min(start + range.len)
        }
        None => layout.total(),
    }
}

/// Traz `[at, at + CHUNK + LOOK)` para a janela, aproveitando o que já estava nela. Devolve
/// quantos bytes novos eram ilegíveis.
fn load(shared: &Shared<'_>, at: u64) -> Result<u64, SourceError> {
    let Ok(mut w) = shared.window.try_borrow_mut() else {
        return Ok(0);
    };
    let want = (CHUNK + LOOK).min(shared.layout.total() - at) as usize;
    let old = w.1.len();
    let keep = match at.checked_sub(w.0).and_then(|d| usize::try_from(d).ok()) {
        Some(d) if d < old => {
            w.1.copy_within(d.., 0);
            old - d
        }
        _ => 0,
    };
    let keep = keep.min(want);
    w.0 = at;
    w.1.resize(want, 0);
    let Some(buf) = w.1.get_mut(keep..) else {
        return Ok(0);
    };
    if buf.is_empty() {
        return Ok(0);
    }
    let r = shared.layout.read(shared.src, at + keep as u64, buf);
    match r {
        Ok((n, bad)) => {
            w.1.truncate(keep + n);
            Ok(bad)
        }
        Err(e) => {
            w.1.clear();
            Err(e)
        }
    }
}
