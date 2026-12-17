//! Varredura de um disco falso.

use std::cell::Cell;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

use lazaro_core::{BlockSource, ByteRange, MemSource, SourceError, SourceErrorKind};

use super::build::{self, Rng, cat};
use crate::{Carved, Quality, ScanConfig, ScanProgress, scan};

const K: usize = 4096;

fn range(start: usize, len: usize) -> ByteRange {
    ByteRange {
        start: start as u64,
        len: len as u64,
    }
}

fn run_with(
    src: &dyn BlockSource,
    ranges: &[ByteRange],
    step: u64,
    skip: &(dyn Fn(u64) -> bool + Sync),
) -> (Vec<Carved>, ScanProgress) {
    let mut out = Vec::new();
    let p = scan(
        src,
        &ScanConfig { ranges, step, skip },
        &mut |c| out.push(c),
        &mut |_| {},
        &|| false,
    )
    .unwrap();
    assert_eq!(p.found, out.len() as u64);
    (out, p)
}

fn run(src: &dyn BlockSource, ranges: &[ByteRange]) -> (Vec<Carved>, ScanProgress) {
    run_with(src, ranges, K as u64, &|_| false)
}

/// Conteúdo recuperado pelas faixas físicas.
fn bytes(src: &dyn BlockSource, c: &Carved) -> Vec<u8> {
    let mut v = Vec::new();
    for e in &c.extents {
        let mut b = vec![0u8; e.len as usize];
        src.read_at(e.start, &mut b).unwrap();
        v.extend(b);
    }
    assert_eq!(v.len() as u64, c.found.size);
    v
}

/// Disco de `clusters` blocos preenchidos com ruído.
fn disk(clusters: usize) -> Vec<u8> {
    Rng(0x5EED_5EED_5EED_5EED).bytes(clusters * K)
}

fn place(d: &mut [u8], cluster: usize, data: &[u8]) {
    d[cluster * K..cluster * K + data.len()].copy_from_slice(data);
}

#[test]
fn several_files_between_allocated_areas() {
    let mut r = Rng(5);
    let files = [
        ("jpg", build::base_jpg()),
        ("pdf", build::pdf(&mut r, 1)),
        ("mp4", build::mp4(&mut r, 40, 300, false)),
        ("png", build::png(&mut r, 30_000)),
        ("exe", build::pe(&mut r)),
    ];
    let mut d = disk(400);
    let mut ranges = Vec::new();
    for (i, (_, f)) in files.iter().enumerate() {
        place(&mut d, 10 + i * 70, f);
        ranges.push(range((5 + i * 70) * K, 40 * K));
    }
    // um arquivo em área ocupada não pode aparecer
    place(&mut d, 50, &files[0].1);
    let src = MemSource::new(d, 512, "teste");
    let (found, p) = run(&src, &ranges);
    let exts: Vec<_> = found.iter().map(|c| c.found.ext).collect();
    assert_eq!(exts, ["jpg", "pdf", "mp4", "png", "exe"]);
    for (c, (_, f)) in found.iter().zip(&files) {
        assert_eq!(c.found.quality, Quality::Complete);
        assert_eq!(c.extents.len(), 1);
        assert_eq!(&bytes(&src, c), f);
    }
    assert_eq!((p.done, p.total), (200 * K as u64, 200 * K as u64));
    assert_eq!(p.unreadable, 0);
}

#[test]
fn fragmented_file_comes_back_identical() {
    let mut r = Rng(6);
    for (ext, f) in [
        ("png", build::png(&mut r, 60_000)),
        ("mp4", build::mp4(&mut r, 200, 400, true)),
        ("docx", build::docx(&r.bytes(50_000))),
    ] {
        let mut d = disk(64);
        // três pedaços, com áreas ocupadas no meio
        let cuts = [(4usize, 3usize), (20, 5), (40, 20)];
        let mut at = 0;
        for (c, n) in cuts {
            let part = &f[at..f.len().min(at + n * K)];
            place(&mut d, c, part);
            at += part.len();
        }
        assert_eq!(at, f.len());
        let src = MemSource::new(d, 512, "teste");
        let free: Vec<_> = cuts.iter().map(|&(c, n)| range(c * K, n * K)).collect();
        let (found, _) = run(&src, &free);
        assert_eq!(found.len(), 1, "{ext}");
        let c = &found[0];
        assert_eq!((c.found.ext, c.found.quality), (ext, Quality::Complete));
        assert_eq!(c.extents.len(), 3);
        assert_eq!(bytes(&src, c), f, "{ext}");
    }
}

#[test]
fn adjacent_ranges_are_merged_in_the_extents() {
    let f = build::base_jpg();
    let mut d = disk(16);
    place(&mut d, 2, &f);
    let src = MemSource::new(d, 512, "teste");
    let (found, _) = run(&src, &[range(2 * K, K), range(3 * K, 8 * K)]);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].extents, [range(2 * K, f.len())]);
}

#[test]
fn photo_inside_document_is_not_listed_again() {
    let mut r = Rng(7);
    // texto incompressível: a foto interna cai em vários alinhamentos
    for n in (0..4096).step_by(512) {
        let f = build::docx(&r.bytes(20_000 + n));
        let mut d = disk(40);
        place(&mut d, 3, &f);
        let src = MemSource::new(d, 512, "teste");
        let (found, _) = run_with(&src, &[range(0, 40 * K)], 512, &|_| false);
        let exts: Vec<_> = found.iter().map(|c| c.found.ext).collect();
        assert_eq!(exts, ["docx"]);
    }
}

#[test]
fn file_that_overwrote_the_middle_of_another_is_found() {
    let mut r = Rng(8);
    let big = build::png(&mut r, 200_000);
    let photo = build::base_jpg();
    let mut d = disk(80);
    place(&mut d, 2, &big);
    place(&mut d, 20, &photo);
    let src = MemSource::new(d, 512, "teste");
    let (found, _) = run(&src, &[range(0, 80 * K)]);
    let got: Vec<_> = found
        .iter()
        .map(|c| (c.found.ext, c.found.quality))
        .collect();
    assert_eq!(got, [("png", Quality::Partial), ("jpg", Quality::Complete)]);
    assert_eq!(bytes(&src, &found[1]), photo);
}

#[test]
fn stream_formats_are_listed_once() {
    let mut r = Rng(9);
    // 2 MB de TS: cada setor do meio também parece um início
    let ts = build::mpeg_ts(&mut r, 11_000);
    let mut d = disk(600);
    place(&mut d, 4, &ts);
    let src = MemSource::new(d, 512, "teste");
    let (found, _) = run_with(&src, &[range(0, 600 * K)], 512, &|_| false);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].found.size, ts.len() as u64);
}

#[test]
fn known_files_are_skipped() {
    let f = build::base_jpg();
    let mut d = disk(40);
    place(&mut d, 3, &f);
    place(&mut d, 20, &f);
    let src = MemSource::new(d, 512, "teste");
    let (found, _) = run_with(&src, &[range(0, 40 * K)], K as u64, &|p| p == 3 * K as u64);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].extents[0].start, 20 * K as u64);
}

#[test]
fn zero_clusters_are_counted() {
    let mut d = vec![0u8; 3000 * K];
    let f = build::base_jpg();
    place(&mut d, 1000, &f);
    let src = MemSource::new(d, 512, "teste");
    let (found, p) = run(&src, &[range(0, 3000 * K)]);
    assert_eq!(found.len(), 1);
    assert_eq!(p.zero, ((3000 - f.len().div_ceil(K)) * K) as u64);
}

#[test]
fn steps_follow_the_start_of_each_range() {
    // faixa que começa fora do múltiplo de 4 KiB, como em volumes com deslocamento
    let f = build::base_jpg();
    let mut d = disk(30);
    d[1536 + 5 * K..][..f.len()].copy_from_slice(&f);
    let src = MemSource::new(d, 512, "teste");
    let (found, _) = run(&src, &[range(1536, 20 * K)]);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].extents[0].start, (1536 + 5 * K) as u64);
}

#[test]
fn stop_ends_the_scan() {
    let src = MemSource::new(disk(6000), 512, "teste");
    let calls = Cell::new(0);
    let none = |_| false;
    let p = scan(
        &src,
        &ScanConfig {
            ranges: &[range(0, 6000 * K)],
            step: K as u64,
            skip: &none,
        },
        &mut |_| {},
        &mut |_| {},
        &|| {
            calls.set(calls.get() + 1);
            calls.get() > 2
        },
    )
    .unwrap();
    assert!(p.done > 0 && p.done < p.total);
}

#[test]
fn progress_only_moves_forward() {
    let src = MemSource::new(disk(12_000), 512, "teste");
    let mut seen: Vec<ScanProgress> = Vec::new();
    let none = |_| false;
    scan(
        &src,
        &ScanConfig {
            ranges: &[range(0, 12_000 * K)],
            step: K as u64,
            skip: &none,
        },
        &mut |_| {},
        &mut |p| seen.push(p),
        &|| false,
    )
    .unwrap();
    assert!(!seen.is_empty());
    assert!(seen.windows(2).all(|w| w[0].done <= w[1].done));
    let last = seen.last().unwrap();
    assert_eq!(last.done, last.total);
}

/// Fonte com setores ilegíveis ou que cai no meio do caminho.
struct Broken {
    inner: MemSource,
    bad: ByteRange,
    kind: SourceErrorKind,
}

impl BlockSource for Broken {
    fn len(&self) -> u64 {
        self.inner.len()
    }
    fn sector_size(&self) -> u32 {
        512
    }
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), SourceError> {
        if offset < self.bad.end() && offset + buf.len() as u64 > self.bad.start {
            return Err(SourceError::new(self.kind, "setor ruim"));
        }
        self.inner.read_at(offset, buf)
    }
    fn describe(&self) -> String {
        "fonte com defeito".into()
    }
}

#[test]
fn bad_sectors_do_not_stop_the_scan() {
    let f = build::base_jpg();
    let mut d = disk(100);
    place(&mut d, 10, &f);
    place(&mut d, 60, &f);
    let src = Broken {
        inner: MemSource::new(d, 512, "teste"),
        bad: range(30 * K, 3 * 512),
        kind: SourceErrorKind::Media,
    };
    let (found, p) = run(&src, &[range(0, 100 * K)]);
    assert_eq!(found.len(), 2);
    assert_eq!(p.unreadable, 3 * 512);
}

#[test]
fn unplugged_disk_is_an_error() {
    let src = Broken {
        inner: MemSource::new(disk(3000), 512, "teste"),
        bad: range(2000 * K, K),
        kind: SourceErrorKind::NotConnected,
    };
    let none = |_| false;
    let r = scan(
        &src,
        &ScanConfig {
            ranges: &[range(0, 3000 * K)],
            step: K as u64,
            skip: &none,
        },
        &mut |_| {},
        &mut |_| {},
        &|| false,
    );
    assert_eq!(r.unwrap_err().kind, SourceErrorKind::NotConnected);
}

#[test]
fn empty_or_absurd_ranges_are_harmless() {
    let src = MemSource::new(disk(4), 512, "teste");
    let (found, p) = run(&src, &[]);
    assert!(found.is_empty());
    assert_eq!(p.total, 0);
    let wild = [
        range(0, 0),
        range(K, 100 * K),
        ByteRange {
            start: u64::MAX - 5,
            len: u64::MAX,
        },
    ];
    let (_, p) = run_with(&src, &wild, 0, &|_| false);
    assert_eq!(p.done, p.total);
}

/// MP4 de mais de 4 GB, gerado na hora: `mdat` de 64 bits e o `moov` depois dele.
struct HugeVideo {
    head: Vec<u8>,
    tail: Vec<u8>,
    frame: Vec<u8>,
    frames: u64,
    /// Onde o arquivo começa e onde há um buraco ocupado (posição no arquivo, tamanho).
    start: u64,
    gap: (u64, u64),
    read: AtomicU64,
}

impl HugeVideo {
    fn new() -> Self {
        let mut r = Rng(11);
        let frame = build::frame(&mut r, 1_000_003);
        let frames = 5200u64;
        let body = frames * frame.len() as u64;
        let ftyp = build::ftyp(b"isom");
        let head = cat!(ftyp, 1u32.to_be_bytes(), b"mdat", (body + 16).to_be_bytes());
        let offs: Vec<u64> = (0..frames)
            .map(|i| head.len() as u64 + i * frame.len() as u64)
            .collect();
        HugeVideo {
            tail: build::moov(&offs, frame.len()),
            head,
            frame,
            frames,
            start: 64 * K as u64,
            gap: (3_000_000 * 1024, 1 << 20),
            read: AtomicU64::new(0),
        }
    }
    fn size(&self) -> u64 {
        (self.head.len() + self.tail.len()) as u64 + self.frames * self.frame.len() as u64
    }
    fn byte_run(&self, pos: u64) -> &[u8] {
        let h = self.head.len() as u64;
        let body = self.frames * self.frame.len() as u64;
        if pos < h {
            &self.head[pos as usize..]
        } else if pos < h + body {
            &self.frame[((pos - h) % self.frame.len() as u64) as usize..]
        } else {
            self.tail.get((pos - h - body) as usize..).unwrap_or(&[])
        }
    }
}

impl BlockSource for HugeVideo {
    fn len(&self) -> u64 {
        self.start + self.gap.1 + self.size() + (1 << 20)
    }
    fn sector_size(&self) -> u32 {
        4096
    }
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), SourceError> {
        self.read.fetch_add(buf.len() as u64, Ordering::Relaxed);
        let gap = self.start + self.gap.0;
        let mut done = 0;
        while done < buf.len() {
            let at = offset + done as u64;
            let left = buf.len() - done;
            let blank = |n: u64| vec![0xA5u8; left.min(n as usize)];
            let piece = if at < self.start {
                blank(self.start - at)
            } else if at < gap {
                let run = self.byte_run(at - self.start);
                let n = run.len().min(left).min((gap - at) as usize);
                run[..n].to_vec()
            } else if at < gap + self.gap.1 {
                blank(gap + self.gap.1 - at)
            } else {
                let run = self.byte_run(at - self.start - self.gap.1);
                if run.is_empty() {
                    blank(u64::from(u32::MAX))
                } else {
                    run[..run.len().min(left)].to_vec()
                }
            };
            buf[done..done + piece.len()].copy_from_slice(&piece);
            done += piece.len();
        }
        Ok(())
    }
    fn describe(&self) -> String {
        "vídeo enorme".into()
    }
}

#[test]
fn video_larger_than_4_gb_across_a_gap() {
    let src = HugeVideo::new();
    assert!(src.size() > 4 << 30);
    let gap = src.start + src.gap.0;
    let end = src.len();
    let free = [
        ByteRange { start: 0, len: gap },
        ByteRange {
            start: gap + src.gap.1,
            len: end - gap - src.gap.1,
        },
    ];
    let (found, _) = run(&src, &free);
    assert_eq!(found.len(), 1);
    let c = &found[0];
    assert_eq!((c.found.ext, c.found.quality), ("mp4", Quality::Complete));
    assert_eq!(c.found.size, src.size());
    assert_eq!(c.extents.len(), 2);
    assert_eq!(
        c.extents[0],
        ByteRange {
            start: src.start,
            len: src.gap.0
        }
    );
    // o miolo é amostrado, não lido inteiro
    let read = src.read.load(Ordering::Relaxed);
    assert!(read < 200 << 20, "leu {} MB", read >> 20);
}

/// Ruído gerado na hora, sem guardar o disco na memória.
struct Noise {
    block: Vec<u8>,
    len: u64,
    zero: bool,
}

impl BlockSource for Noise {
    fn len(&self) -> u64 {
        self.len
    }
    fn sector_size(&self) -> u32 {
        512
    }
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), SourceError> {
        if self.zero {
            buf.fill(0);
            return Ok(());
        }
        let n = self.block.len();
        let mut at = (offset % n as u64) as usize;
        let mut done = 0;
        while done < buf.len() {
            let k = (n - at).min(buf.len() - done);
            buf[done..done + k].copy_from_slice(&self.block[at..at + k]);
            done += k;
            at = 0;
        }
        Ok(())
    }
    fn describe(&self) -> String {
        "ruído".into()
    }
}

#[test]
fn noise_yields_nothing() {
    let len = 24 << 20;
    let src = MemSource::new(Rng(0xFEED_FACE_CAFE_BEEF).bytes(len), 512, "ruído");
    let (found, _) = run_with(&src, &[range(0, len)], 512, &|_| false);
    assert!(found.is_empty(), "{found:?}");
}

#[test]
#[ignore = "256 MB: rode em release"]
fn noise_of_256_mb_yields_nothing() {
    let len = 256 << 20;
    let src = MemSource::new(Rng(0x1357_9BDF_0246_8ACE).bytes(len), 512, "ruído");
    let (found, _) = run_with(&src, &[range(0, len)], 512, &|_| false);
    assert!(found.is_empty(), "{found:?}");
}

#[test]
#[ignore = "medida de velocidade: rode em release com --nocapture"]
fn speed() {
    for (name, zero) in [("ruído", false), ("zeros", true)] {
        let src = Noise {
            block: Rng(0x2468_ACE0_1357_9BDF).bytes(64 << 20),
            len: 4 << 30,
            zero,
        };
        for step in [512, 4096] {
            let t = Instant::now();
            let (found, _) = run_with(&src, &[range(0, 4 << 30)], step, &|_| false);
            let s = t.elapsed().as_secs_f64();
            println!(
                "{name}, passo {step}: {:.0} MB/s (com a cópia da fonte), {} achados",
                (4u64 << 30) as f64 / 1e6 / s,
                found.len()
            );
        }
    }
}
