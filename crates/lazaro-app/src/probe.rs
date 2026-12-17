//! Conferência do conteúdo: lê amostras de cada arquivo apagado para saber se ainda há dados
//! ou só zeros, e se o começo é mesmo do tipo indicado pelo nome. É o que separa um arquivo
//! recuperável de um nome vazio.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use lazaro_core::magic::{HeaderMatch, check_header};
use lazaro_core::{BlockSource, ByteRange, read_tolerant};

use crate::kinds::ext_of;
use crate::model::{Condition, Extent, Item, Notes, Probe};

const SAMPLE: u64 = 4096;
const POINTS: u64 = 5;

/// Uma amostra a ler.
#[derive(Debug, Clone, Copy)]
pub struct Sample {
    pub item: u32,
    pub at: u64,
    pub len: u32,
    /// Começo do arquivo: serve para conferir o tipo.
    pub head: bool,
}

/// Está dentro de alguma das faixas (ordenadas)?
pub fn contains(ranges: &[ByteRange], at: u64) -> bool {
    let i = ranges.partition_point(|r| r.end() <= at);
    ranges.get(i).is_some_and(|r| r.start <= at)
}

/// Escolhe amostras espalhadas pelo arquivo, só em espaço ainda livre.
pub fn samples_for(item: u32, extents: &[Extent], free: &[ByteRange], out: &mut Vec<Sample>) {
    let total: u64 = extents.iter().map(|e| e.len).sum();
    if total == 0 {
        return;
    }
    let blocks = total.div_ceil(SAMPLE);
    let mut last = None;
    for i in 0..POINTS {
        let block = if blocks <= POINTS {
            if i >= blocks {
                break;
            }
            i
        } else {
            i * (blocks - 1) / (POINTS - 1)
        };
        if last == Some(block) {
            continue;
        }
        last = Some(block);
        let want = block * SAMPLE;
        let mut pos = 0u64;
        for e in extents {
            if want < pos + e.len {
                let inner = want - pos;
                if let Some(at) = e.at.map(|a| a + inner) {
                    if contains(free, at) {
                        out.push(Sample {
                            item,
                            at,
                            len: (e.len - inner).min(SAMPLE) as u32,
                            head: block == 0,
                        });
                    }
                }
                break;
            }
            pos += e.len;
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct Tally {
    samples: u8,
    zeros: u8,
    head: Option<HeaderMatch>,
    head_zero: bool,
}

/// Lê as amostras (em ordem de posição, juntando as vizinhas) e atualiza os itens.
pub fn run(
    src: &dyn BlockSource,
    items: &mut [Item],
    mut samples: Vec<Sample>,
    rotational: bool,
    progress: &mut dyn FnMut(u64, u64),
    stop: &(dyn Fn() -> bool + Sync),
) {
    samples.sort_unstable_by_key(|s| s.at);
    let total = samples.len() as u64;
    let exts: Vec<String> = items.iter().map(|i| ext_of(&i.name)).collect();
    let tallies = Mutex::new(vec![Tally::default(); items.len()]);
    let done = AtomicU64::new(0);
    let workers = if rotational { 1 } else { 4 };
    let gap = if rotational { 512 << 10 } else { 32 << 10 };
    let per = samples.len().div_ceil(workers).max(1);
    std::thread::scope(|scope| {
        let mut running = Vec::new();
        for part in samples.chunks(per) {
            let (tallies, done, exts) = (&tallies, &done, &exts);
            running.push(scope.spawn(move || {
                read_part(src, part, gap, exts, tallies, done, stop);
            }));
        }
        while running.iter().any(|h| !h.is_finished()) {
            progress(done.load(Ordering::Relaxed), total);
            std::thread::sleep(std::time::Duration::from_millis(40));
        }
    });
    progress(total, total);
    let tallies = tallies.into_inner().unwrap_or_else(|e| e.into_inner());
    for (item, t) in items.iter_mut().zip(tallies) {
        if item.condition == Condition::Unchecked {
            judge(item, &t);
        }
    }
}

fn read_part(
    src: &dyn BlockSource,
    part: &[Sample],
    gap: u64,
    exts: &[String],
    tallies: &Mutex<Vec<Tally>>,
    done: &AtomicU64,
    stop: &(dyn Fn() -> bool + Sync),
) {
    const MAX_READ: u64 = 1 << 20;
    let mut buf = Vec::new();
    let mut i = 0;
    while let Some(first) = part.get(i) {
        if stop() {
            return;
        }
        let mut end = first.at + u64::from(first.len);
        let mut j = i + 1;
        while let Some(s) = part.get(j) {
            let e = s.at + u64::from(s.len);
            if s.at > end + gap || e - first.at > MAX_READ {
                break;
            }
            end = end.max(e);
            j += 1;
        }
        buf.resize((end - first.at) as usize, 0);
        let ok = read_tolerant(src, first.at, &mut buf).is_ok();
        if let (true, Ok(mut t)) = (ok, tallies.lock()) {
            for s in part.get(i..j).unwrap_or(&[]) {
                let from = (s.at - first.at) as usize;
                let Some(data) = buf.get(from..from + s.len as usize) else {
                    continue;
                };
                let Some(t) = t.get_mut(s.item as usize) else {
                    continue;
                };
                let zero = data.iter().all(|&b| b == 0);
                t.samples += 1;
                t.zeros += u8::from(zero);
                if s.head {
                    t.head_zero = zero;
                    let ext = exts.get(s.item as usize).map_or("", String::as_str);
                    t.head = Some(check_header(ext, data));
                }
            }
        }
        done.fetch_add((j - i) as u64, Ordering::Relaxed);
        i = j;
    }
}

/// Tipos cujo começo é inconfundível: se não bater, o conteúdo é de outro arquivo.
fn has_firm_header(ext: &str) -> bool {
    matches!(
        ext,
        "jpg"
            | "jpeg"
            | "png"
            | "gif"
            | "pdf"
            | "zip"
            | "docx"
            | "xlsx"
            | "pptx"
            | "odt"
            | "ods"
            | "odp"
            | "epub"
            | "apk"
            | "jar"
            | "rar"
            | "7z"
            | "doc"
            | "xls"
            | "ppt"
            | "msi"
            | "sqlite"
            | "psd"
            | "mp4"
            | "m4v"
            | "m4a"
            | "mov"
            | "3gp"
            | "mkv"
            | "webm"
            | "avi"
            | "wav"
            | "flac"
            | "webp"
            | "wmv"
            | "ogg"
            | "heic"
            | "cab"
            | "exe"
            | "dll"
            | "lnk"
    )
}

/// Formatos em que grandes trechos de zeros são normais.
fn zeros_are_normal(ext: &str) -> bool {
    matches!(
        ext,
        "iso"
            | "img"
            | "vhd"
            | "vhdx"
            | "vmdk"
            | "vdi"
            | "qcow2"
            | "bak"
            | "pst"
            | "ost"
            | "db"
            | "sqlite"
            | "exe"
            | "dll"
            | "mdf"
            | "ldf"
            | "bin"
            | "dmp"
    )
}

fn judge(item: &mut Item, t: &Tally) {
    let ext = ext_of(&item.name);
    item.probe = Probe {
        samples: t.samples,
        zeros: t.zeros,
    };
    let Notes { map_incomplete, .. } = item.notes;
    let incomplete = item.free_pct < 100 || map_incomplete;
    item.condition = if t.samples == 0 {
        if item.free_pct == 0 {
            Condition::Overwritten
        } else {
            Condition::Partial
        }
    } else if t.zeros == t.samples {
        Condition::Erased
    } else {
        let mismatch =
            matches!(t.head, Some(HeaderMatch::Mismatch { .. })) && has_firm_header(&ext);
        let holes = t.head_zero || (t.zeros > 0 && !zeros_are_normal(&ext));
        if mismatch && !t.head_zero {
            item.notes.header_mismatch = true;
            Condition::Doubtful
        } else if incomplete || holes {
            Condition::Partial
        } else if matches!(t.head, Some(HeaderMatch::Matches(_))) {
            Condition::Excellent
        } else {
            Condition::Good
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn amostras_so_no_espaco_livre() {
        let ext = [
            Extent {
                at: Some(40960),
                len: 8192,
            },
            Extent {
                at: None,
                len: 4096,
            },
            Extent {
                at: Some(409_600),
                len: 40_000,
            },
        ];
        let free = [
            ByteRange {
                start: 40960,
                len: 4096,
            },
            ByteRange {
                start: 409_600,
                len: 40960,
            },
        ];
        let mut v = Vec::new();
        samples_for(7, &ext, &free, &mut v);
        assert!(v.iter().all(|s| contains(&free, s.at) && s.item == 7));
        assert!(v.first().unwrap().head);
        assert!(v.len() >= 3);
        assert!(!contains(&free, 45056));
        assert!(!contains(&[], 0));
    }
}
