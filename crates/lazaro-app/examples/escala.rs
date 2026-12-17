//! Mede o motor com muitos arquivos apagados.
//!
//! `cargo run --release -p lazaro-app --example escala -- 250000 [SAIDA.img]`

use std::time::Instant;

use lazaro_app::{AnalyzeOptions, Filter, Location, SortKey, View, analyze, view};
use lazaro_fat::FatKind;
use lazaro_fat::testvol::VolumeBuilder;

fn main() {
    let mut args = std::env::args().skip(1);
    let n: u32 = args.next().and_then(|s| s.parse().ok()).unwrap_or(250_000);
    let mut b = VolumeBuilder::new(FatKind::ExFat, u64::from(n) * 1024 + (16 << 20), 512, 512);
    let root = b.root();
    let words = ["Relatório", "foto", "Ata", "nota fiscal", "vídeo", "música"];
    let exts = ["jpg", "docx", "mp3", "txt", "zip", "mp4"];
    let t = Instant::now();
    let mut dir = root;
    let mut all = Vec::new();
    for i in 0..n {
        if i % 500 == 0 {
            dir = b.mkdir(root, &format!("Pasta {}", i / 500));
        }
        let k = (i as usize).wrapping_mul(7);
        let w = words.get(k % words.len()).copied().unwrap_or("");
        let e = exts.get(k / 3 % exts.len()).copied().unwrap_or("");
        let f = b.write_file(dir, &format!("{w} {}.{e}", i % 500), b"conteudo qualquer");
        all.push(f);
    }
    for f in all {
        b.delete(f);
    }
    let src = b.finish();
    println!("disco montado em {:?}", t.elapsed());
    if let Some(p) = args.next() {
        if let Err(e) = src.save(p.as_ref()) {
            eprintln!("{e}");
        }
    }
    let loc = Location::from_source(Box::new(src), "Escala");
    let t = Instant::now();
    let Ok(a) = analyze(&loc, AnalyzeOptions::default(), &mut |_, _, _| {}, &|| {
        false
    }) else {
        return;
    };
    println!("análise de {} itens: {:?}", a.items.len(), t.elapsed());
    let t = Instant::now();
    let v = View::build(&a, &Filter::default());
    println!("visão completa ({}): {:?}", v.total, t.elapsed());
    let mut rows = v.flat(&a, 0);
    for k in [
        SortKey::Name,
        SortKey::Folder,
        SortKey::Size,
        SortKey::Modified,
        SortKey::Kind,
    ] {
        let t = Instant::now();
        view::sort_rows(&a, &v, &mut rows, k, false);
        println!("ordenar por {k:?}: {:?}", t.elapsed());
    }
    for q in ["foto 49", "*.mp4", "relatorio -1"] {
        let t = Instant::now();
        let f = Filter {
            text: q.into(),
            ..Filter::default()
        };
        let v = View::build(&a, &f);
        println!("pesquisar {q:?} ({}): {:?}", v.total, t.elapsed());
    }
}
