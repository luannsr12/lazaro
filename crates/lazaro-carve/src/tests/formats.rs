//! Cada formato inteiro, cortado e corrompido.

use super::build::{self, Rng, Sample, cat};
use crate::{Category, Found, MemStream, Quality, examine, is_candidate};

fn run(data: &[u8]) -> Option<Found> {
    examine(&MemStream(data))
}

fn with_noise(data: &[u8], n: usize) -> Vec<u8> {
    cat!(data, Rng(0xDEAD_BEEF_1234_5678).bytes(n))
}

fn label(i: usize, s: &Sample) -> String {
    format!("{i}: {} ({} bytes)", s.ext, s.data.len())
}

/// Reúne todas as divergências antes de falhar: uma mudança costuma atingir vários formatos.
#[derive(Default)]
struct Report(Vec<String>);

impl Report {
    fn check(&mut self, ok: bool, text: impl FnOnce() -> String) {
        if !ok {
            self.0.push(text());
        }
    }
}

impl Drop for Report {
    fn drop(&mut self) {
        if !std::thread::panicking() {
            assert!(self.0.is_empty(), "\n{}", self.0.join("\n"));
        }
    }
}

#[test]
fn exact_size_whatever_comes_after() {
    let mut rep = Report::default();
    for (i, s) in build::all().iter().enumerate() {
        let name = label(i, s);
        let head = &s.data[..s.data.len().min(4096)];
        rep.check(s.ext == "iso" || is_candidate(head), || {
            format!("{name}: nem foi candidato")
        });
        let tails = [
            ("nada", s.data.clone()),
            ("zeros", cat!(s.data, vec![0u8; 70_000])),
            ("ruído", with_noise(&s.data, 70_000)),
        ];
        let want = (s.ext, s.data.len() as u64, s.quality);
        for (tail, data) in tails {
            let got = run(&data).map(|f| (f.ext, f.size, f.quality));
            rep.check(got == Some(want), || {
                format!("{name} + {tail}: {got:?}, esperado {:?}", s.quality)
            });
        }
    }
}

#[test]
fn cut_file_is_never_complete() {
    let mut rep = Report::default();
    for (i, s) in build::all().iter().enumerate() {
        for pct in [15, 40, 70, 95] {
            let cut = (s.data.len() * pct / 100).min(s.data.len() - s.blind - 1);
            // o disco acaba ali, ou outro conteúdo tomou o lugar do resto
            for noise in [0, s.data.len() + 5000] {
                let Some(f) = run(&with_noise(&s.data[..cut], noise)) else {
                    continue;
                };
                rep.check(f.quality != Quality::Complete, || {
                    format!(
                        "{} cortado em {cut}, ruído {noise}: {}",
                        label(i, s),
                        f.size
                    )
                });
            }
        }
    }
}

#[test]
fn hole_in_the_body_is_noticed() {
    let mut rep = Report::default();
    for (i, s) in build::all()
        .iter()
        .enumerate()
        .filter(|(_, s)| s.detects_hole)
    {
        let mid = s.data.len() / 2;
        let n = 1024.min(s.data.len() / 4);
        for (fill, patch) in [("zeros", vec![0u8; n]), ("ruído", Rng(99).bytes(n))] {
            let mut d = s.data.clone();
            d[mid..mid + n].copy_from_slice(&patch);
            let full = run(&d).is_some_and(|f| f.quality == Quality::Complete);
            rep.check(!full, || {
                format!("{}: {n} bytes de {fill} no meio", label(i, s))
            });
        }
    }
}

#[test]
fn header_followed_by_zeros_is_nothing() {
    let mut rep = Report::default();
    for (i, s) in build::all().iter().enumerate() {
        for keep in [4usize, 8, 16, 32] {
            let mut d = vec![0u8; 200_000];
            d[..keep].copy_from_slice(&s.data[..keep]);
            let f = run(&d);
            rep.check(f.is_none(), || {
                format!("{} com {keep} bytes virou {f:?}", label(i, s))
            });
        }
    }
}

fn find<'a>(all: &'a [Sample], ext: &str) -> &'a Sample {
    all.iter().find(|s| s.ext == ext).unwrap()
}

#[test]
fn titles_and_dimensions() {
    let all = build::all();
    let get = |ext: &str| run(&find(&all, ext).data).unwrap();
    for (ext, title) in [
        ("docx", "Relatório"),
        ("mp4", "Férias"),
        ("mkv", "Episódio 1"),
        ("mp3", "Canção"),
        ("pdf", "Contrato (final)"),
        ("doc", "Proposta"),
        ("rtf", "Ata da reuniao"),
        ("opus", "Sinal."),
        ("wav", "Gravacao 1"),
        ("iso", "MEU_DISCO"),
        ("mid", "Solo"),
    ] {
        assert_eq!(get(ext).title.as_deref(), Some(title), "{ext}");
    }
    for (ext, dim) in [
        ("jpg", (200, 150)),
        ("png", (640, 480)),
        ("gif", (100, 75)),
        ("bmp", (61, 40)),
        ("psd", (50, 40)),
        ("tif", (60, 50)),
        ("heic", (4032, 3024)),
        ("mp4", (1920, 1080)),
        ("mkv", (1280, 720)),
        ("avi", (640, 360)),
        ("webp", (64, 48)),
    ] {
        assert_eq!(get(ext).dimensions, Some(dim), "{ext}");
    }
    assert_eq!(get("jpg").category, Category::Image);
    assert_eq!(get("mp4").category, Category::Video);
    assert_eq!(get("mp3").category, Category::Audio);
    assert_eq!(get("docx").category, Category::Document);
    assert_eq!(get("zip").category, Category::Archive);
    assert_eq!(get("exe").category, Category::Program);
    assert_eq!(get("sqlite").category, Category::Other);
}

/// Data por extenso e se é hora local.
fn date(data: &[u8]) -> Option<(String, bool)> {
    let f = run(data).unwrap();
    assert!(f.when.is_some() || !f.when_local, "marca sem data");
    f.when.map(|w| (w.to_string(), f.when_local))
}

const LOCAL: bool = true;
const UTC: bool = false;

#[test]
fn each_date_says_if_it_is_local_or_utc() {
    let all = build::all();
    for (ext, text, local) in [
        // hora do relógio de quem gravou
        ("jpg", "2021-03-04 05:06:07", LOCAL),
        ("tif", "2019-12-31 23:59:58", LOCAL),
        ("heic", "2022-02-03 04:05:06", LOCAL),
        ("zip", "2025-03-04 12:00:00", LOCAL),
        ("wav", "2020-05-06 00:00:00", LOCAL),
        // UTC por definição do formato
        ("mp4", "2021-03-31 01:46:40", UTC),
        ("mkv", "2020-01-06 10:40:00", UTC),
        ("wmv", "2019-04-17 18:40:00", UTC),
        ("png", "2022-05-06 07:08:09", UTC),
        ("gz", "2020-09-13 12:26:40", UTC),
        // fuso escrito no arquivo: convertida
        ("pdf", "2021-02-03 07:05:06", UTC),
        ("iso", "2020-01-02 06:04:05", UTC),
    ] {
        let got = date(&find(&all, ext).data);
        assert_eq!(got, Some((text.to_string(), local)), "{ext}");
    }
    // sem data nenhuma, a marca fica desligada
    assert_eq!(date(&find(&all, "bmp").data), None);
}

#[test]
fn the_mark_follows_the_date_that_won() {
    let mut r = Rng(21);
    let at = |t: &str, local: bool| Some((t.to_string(), local));
    // DOCX: a data do documento (UTC) vence a das entradas do ZIP (local)
    assert_eq!(date(&build::docx(b"texto")), at("2024-01-02 03:04:05", UTC));
    assert_eq!(
        date(&build::docx_dated(b"texto", "2024-01-02T03:04:05-03:00")),
        at("2024-01-02 06:04:05", UTC)
    );
    // sem data no documento, sobra a do ZIP, com a marca dela
    assert_eq!(
        date(&build::docx_dated(b"texto", "")),
        at("2025-03-04 12:00:00", LOCAL)
    );
    // PNG: o EXIF (local) vence o tIME (UTC) em qualquer ordem
    for exif_first in [false, true] {
        assert_eq!(
            date(&build::png_dates(&mut r, exif_first)),
            at("2018-07-08 09:10:11", LOCAL)
        );
    }
    // CR3: o EXIF (local) vence o mvhd (UTC), que vem depois dele
    assert_eq!(
        date(&find(&build::all(), "cr3").data),
        at("2023-08-09 10:11:12", LOCAL)
    );
    // PDF com e sem fuso
    for (text, want) in [
        ("D:20210203040506", at("2021-02-03 04:05:06", LOCAL)),
        ("D:20210203040506Z", at("2021-02-03 04:05:06", UTC)),
        ("D:20210203040506+05'30'", at("2021-02-02 22:35:06", UTC)),
    ] {
        assert_eq!(date(&build::pdf_dated(&mut r, 0, text)), want, "{text}");
    }
}

#[test]
fn two_pdfs_in_a_row_are_two_files() {
    let mut r = Rng(77);
    let (a, b) = (build::pdf(&mut r, 1), build::pdf(&mut r, 0));
    let f = run(&cat!(a, b)).unwrap();
    assert_eq!(f.size, a.len() as u64);
    assert_eq!(f.quality, Quality::Complete);
    // alinhados ao cluster, como no disco
    let mut d = a.clone();
    d.resize(a.len().div_ceil(4096) * 4096, 0);
    assert_eq!(run(&cat!(d, b)).unwrap().size, a.len() as u64);
}

#[test]
fn thumbnail_does_not_end_the_photo() {
    let d = build::jpg_with_thumb();
    let f = run(&with_noise(&d, 3000)).unwrap();
    assert_eq!((f.size, f.quality), (d.len() as u64, Quality::Complete));
}

#[test]
fn plain_text_is_not_a_result() {
    for t in [
        "BM é a sigla de Banco Mundial. ",
        "MZ e PK são iniciais de programadores. ",
        "<!DOCTYPE html><html><body>olá</body></html>",
        "ID3 é uma etiqueta. GIF87 não. ",
    ] {
        let d = t.repeat(4000).into_bytes();
        assert!(run(&d).is_none(), "{t}");
    }
}

#[test]
fn noise_after_each_short_magic_is_nothing() {
    // duas ou três letras coincidem o tempo todo em dados comprimidos
    let mut r = Rng(0xABCD_EF01_2345_6789);
    let magics: [&[u8]; 10] = [
        b"BM",
        b"MZ",
        b"PK\x03\x04",
        b"\xFF\xD8\xFF",
        b"\xFF\xFB",
        b"\x1F\x8B\x08",
        b"II*\0",
        b"ID3",
        b"\0\0\x01\0",
        b"\0\0\x01\xBA",
    ];
    let mut d = r.bytes(300_000);
    for m in magics {
        for _ in 0..1500 {
            let body = r.bytes(64);
            d[..64].copy_from_slice(&body);
            d[..m.len()].copy_from_slice(m);
            let f = run(&d);
            assert!(f.is_none(), "{m:02X?} + {body:02X?} virou {f:?}");
        }
    }
}
