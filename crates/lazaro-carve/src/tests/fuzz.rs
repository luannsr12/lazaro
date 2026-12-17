//! Entrada hostil: milhares de variações de cada formato, sem pânico e sem travar.

use std::time::{Duration, Instant};

use super::build::{self, Rng};
use crate::{MemStream, examine};

/// Valores que costumam quebrar contas de tamanho.
const EDGES: [u64; 10] = [
    0,
    1,
    0x7F,
    0xFF,
    0x7FFF_FFFF,
    0xFFFF_FFFF,
    0x8000_0000,
    u64::MAX,
    i64::MAX as u64,
    0xFFFF_FFF0,
];

/// Altera alguns bytes e guarda os originais, para desfazer sem copiar o arquivo inteiro.
fn mutate(d: &mut [u8], r: &mut Rng, undo: &mut Vec<(usize, u8)>) {
    let n = d.len();
    for _ in 0..1 + r.below(6) {
        // metade dos golpes no cabeçalho, onde ficam os tamanhos
        let at = match r.below(4) {
            0 | 1 => r.below(n.min(512)),
            2 => n - 1 - r.below(n.min(512)),
            _ => r.below(n),
        };
        let bytes: Vec<u8> = match r.below(5) {
            0 => vec![r.next() as u8],
            1 => vec![d[at] ^ 1 << r.below(8)],
            2 => EDGES[r.below(EDGES.len())].to_le_bytes()[..1 << r.below(4)].to_vec(),
            3 => EDGES[r.below(EDGES.len())].to_be_bytes()[8 - (1 << r.below(4))..].to_vec(),
            _ => {
                // repete um trecho de outro ponto: estruturas que apontam para si mesmas
                let from = r.below(n);
                let len = 1 + r.below(40);
                d[from..n.min(from + len)].to_vec()
            }
        };
        for (k, b) in bytes.into_iter().enumerate() {
            if let Some(x) = d.get_mut(at + k) {
                undo.push((at + k, *x));
                *x = b;
            }
        }
    }
}

#[test]
fn mutated_files_never_panic_or_hang() {
    const ROUNDS: usize = 2500;
    let samples = build::all();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let workers = std::thread::available_parallelism().map_or(4, |n| n.get());
    std::thread::scope(|sc| {
        for _ in 0..workers {
            sc.spawn(|| {
                while let Some((i, s)) = {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    samples.get(i).map(|s| (i, s))
                } {
                    let mut r = Rng(0x9E37_79B9_7F4A_7C15 ^ (i as u64 + 1) << 7);
                    let mut d = s.data.clone();
                    let mut undo = Vec::new();
                    let mut worst = Duration::ZERO;
                    for round in 0..ROUNDS {
                        mutate(&mut d, &mut r, &mut undo);
                        let len = if r.below(4) == 0 {
                            1 + r.below(d.len())
                        } else {
                            d.len()
                        };
                        let t = Instant::now();
                        if let Some(f) = examine(&MemStream(&d[..len])) {
                            assert!(
                                f.size > 0 && f.size <= len as u64,
                                "{} rodada {round}: {f:?}",
                                s.ext
                            );
                        }
                        worst = worst.max(t.elapsed());
                        while let Some((at, b)) = undo.pop() {
                            d[at] = b;
                        }
                    }
                    assert!(worst < Duration::from_secs(5), "{}: {worst:?}", s.ext);
                }
            });
        }
    });
}

#[test]
fn random_bytes_after_every_header_never_panic() {
    let mut r = Rng(0x0BAD_CAFE_0BAD_CAFE);
    let mut d = r.bytes(40_000);
    for s in build::all() {
        for _ in 0..300 {
            let keep = (1usize << r.below(10)).min(s.data.len());
            let fresh = r.bytes(1200);
            d[..1200].copy_from_slice(&fresh);
            d[..keep].copy_from_slice(&s.data[..keep]);
            if let Some(f) = examine(&MemStream(&d)) {
                assert!(f.size <= d.len() as u64);
            }
        }
    }
}
