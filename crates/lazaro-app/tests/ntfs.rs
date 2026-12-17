//! Do volume NTFS ao arquivo exportado, sem tocar em disco de verdade.

use std::path::PathBuf;

use lazaro_app::export::{self, Target};
use lazaro_app::{
    Analysis, AnalyzeOptions, Condition, Filter, Kind, Location, Origin, Row, Show, SortKey, View,
    analyze, explain, view,
};
use lazaro_core::FileRef;
use lazaro_ntfs::testvol::{RecordBuilder, VolBuilder, pattern, root, when};

const DIR: u16 = 2;
const USED: u16 = 1;

fn png(len: usize) -> Vec<u8> {
    let mut v = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    v.extend((v.len()..len).map(|i| (i % 255 + 1) as u8));
    v
}

fn at(record: u64, seq: u16) -> FileRef {
    FileRef { record, seq }
}

/// Pasta viva `Docs`, pasta apagada `Fotos` e um arquivo de cada situação.
fn volume() -> VolBuilder {
    let mut v = VolBuilder::new(400);
    let std = |no, seq, flags| RecordBuilder::new(no, seq, flags).std_info(when());
    let label: Vec<u8> = "Sistema"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    v.put(std(3, 3, USED).attr_resident(0x60, "", 0, &label));
    v.put(std(30, 1, USED | DIR).file_name(root(), "Docs"));
    v.put(std(31, 2, DIR).file_name(root(), "Fotos"));
    let (docs, fotos) = (at(30, 1), at(31, 1));
    v.put(
        std(40, 2, 0)
            .file_name(docs, "nota.txt")
            .resident_data("Olá, mundo".as_bytes()),
    );
    v.put(
        std(41, 2, 0)
            .file_name(fotos, "praia 10.png")
            .data_runs(&[(Some(100), 3), (Some(120), 2)], 5 * 4096 - 100),
    );
    v.write(100, &png(3 * 4096));
    v.fill(120, 2);
    v.put(
        std(42, 2, 0)
            .file_name(fotos, "praia 2.png")
            .data_runs(&[(Some(130), 4)], 4 * 4096),
    ); // clusters com zeros: TRIM
    v.put(
        std(43, 2, 0)
            .file_name(docs, "tomado.docx")
            .data_runs(&[(Some(140), 2)], 8000),
    );
    v.alloc(140, 2);
    v.put(
        std(44, 2, 0)
            .file_name(docs, "trocado.jpg")
            .data_runs(&[(Some(150), 2)], 8000),
    );
    v.fill(150, 2);
    v.put(
        std(45, 2, 0)
            .file_name(docs, "dados.bin")
            .data_runs(&[(Some(160), 2)], 8000),
    );
    v.fill(160, 2);
    v.put(
        std(46, 2, 0)
            .file_name(docs, "vazio.txt")
            .resident_data(b""),
    );
    v
}

fn run(v: VolBuilder) -> (Location, Analysis) {
    let loc = Location::from_source(Box::new(v.finish()), "Teste");
    let a = analyze(&loc, AnalyzeOptions::default(), &mut |_, _, _| {}, &|| {
        false
    })
    .unwrap();
    (loc, a)
}

fn id(a: &Analysis, name: &str) -> u32 {
    a.items.iter().position(|i| i.name == name).unwrap() as u32
}

fn condition(a: &Analysis, name: &str) -> Condition {
    a.item(id(a, name)).unwrap().condition
}

fn tmp(tag: &str) -> PathBuf {
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!("lazaro-app-{tag}-{}-{t}", std::process::id()))
}

#[test]
fn condicao_vem_do_que_esta_no_disco() {
    let (_, a) = run(volume());
    assert_eq!(condition(&a, "nota.txt"), Condition::Excellent);
    assert_eq!(a.parts.first().map(|p| p.label.as_str()), Some("Sistema"));
    assert_eq!(condition(&a, "praia 10.png"), Condition::Excellent);
    assert_eq!(condition(&a, "praia 2.png"), Condition::Erased);
    assert_eq!(condition(&a, "tomado.docx"), Condition::Overwritten);
    assert_eq!(condition(&a, "trocado.jpg"), Condition::Doubtful);
    assert_eq!(condition(&a, "dados.bin"), Condition::Good);
    assert_eq!(condition(&a, "vazio.txt"), Condition::Empty);
    for it in &a.items {
        assert!(explain::reason(it, true).ends_with('.'), "{}", it.name);
        assert!(explain::facts(&a, it).len() >= 5);
    }
    assert!(explain::summary(&a).len() >= 3);
}

#[test]
fn pastas_filtros_e_pesquisa() {
    let (_, a) = run(volume());
    let all = Filter {
        show: Show::All,
        ..Filter::default()
    };
    let v = View::build(&a, &all);
    let mut rows = v.folder(&a, 0);
    view::sort_rows(&a, &v, &mut rows, SortKey::Name, false);
    let names: Vec<&str> = rows
        .iter()
        .map(|r| match r {
            Row::Folder(n) => a.tree.node(*n).unwrap().name.as_str(),
            Row::Item(i) => a.item(*i).unwrap().name.as_str(),
        })
        .collect();
    assert_eq!(names, vec!["Docs", "Fotos"]);
    let Some(Row::Folder(fotos)) = rows.get(1).copied() else {
        panic!("esperava uma pasta");
    };
    assert_eq!(v.node_count(fotos), 2);
    let mut inside = v.folder(&a, fotos);
    view::sort_rows(&a, &v, &mut inside, SortKey::Name, false);
    let order = vec![
        Row::Item(id(&a, "praia 2.png")),
        Row::Item(id(&a, "praia 10.png")),
    ];
    assert_eq!(inside, order);

    // por padrão, o que não tem conteúdo não aparece
    let v = View::build(&a, &Filter::default());
    assert_eq!(v.total, 4);
    assert_eq!(v.node_count(fotos), 1);
    let f = Filter {
        text: "praia".into(),
        kinds: Kind::Image.bit(),
        min_size: Some(10_000),
        ..Filter::default()
    };
    let v = View::build(&a, &f);
    assert_eq!(v.flat(&a, 0), vec![Row::Item(id(&a, "praia 10.png"))]);
    let f = Filter {
        show: Show::Lost,
        ..Filter::default()
    };
    assert_eq!(View::build(&a, &f).total, 2);
}

#[test]
fn exporta_arquivo_unico_identico() {
    let (loc, a) = run(volume());
    let v = View::build(&a, &Filter::default());
    let (entries, skipped) = a.selection(&[Row::Item(id(&a, "praia 10.png"))], &v);
    assert_eq!((entries.len(), skipped), (1, 0));
    let dir = tmp("um");
    let target = Target::File(dir.clone(), "praia.png".into());
    let out = export::run(
        &loc,
        &a.parts,
        &entries,
        &target,
        false,
        &mut |_, _, _| {},
        &|| false,
    )
    .unwrap();
    assert_eq!(out.path, dir.join("praia.png"));
    let mut want = png(3 * 4096);
    want.extend(pattern(120));
    want.extend(pattern(121));
    want.truncate(5 * 4096 - 100);
    assert_eq!(std::fs::read(&out.path).unwrap(), want);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn exporta_varios_num_zip() {
    let (loc, a) = run(volume());
    let all = Filter {
        show: Show::All,
        ..Filter::default()
    };
    let v = View::build(&a, &all);
    let rows = v.folder(&a, 0);
    let (entries, skipped) = a.selection(&rows, &v);
    let mut paths: Vec<&str> = entries.iter().map(|e| e.path.as_str()).collect();
    paths.sort_unstable();
    assert_eq!(
        paths,
        vec![
            "Docs/dados.bin",
            "Docs/nota.txt",
            "Docs/trocado.jpg",
            "Fotos/praia 10.png"
        ]
    );
    assert_eq!(skipped, 3);
    for to_memory in [false, true] {
        let dir = tmp("zip");
        let target = Target::Zip(dir.clone(), a.zip_name(&rows));
        let out = export::run(
            &loc,
            &a.parts,
            &entries,
            &target,
            to_memory,
            &mut |_, _, _| {},
            &|| false,
        )
        .unwrap();
        assert_eq!(out.saved, 4);
        assert_eq!(out.warnings.len(), 1, "o duvidoso leva aviso");
        let z = std::fs::read(&out.path).unwrap();
        assert!(z.windows(10).any(|w| w == "Docs/nota.".as_bytes()));
        assert!(z.windows(11).any(|w| w == "Olá, mundo".as_bytes()));
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

#[test]
fn mapa_de_arquivo_grande_sobrevive_sem_o_registro_principal() {
    let mut v = volume();
    // o registro principal (50) foi reaproveitado; só a extensão (51) guarda o mapa
    v.put(
        RecordBuilder::new(50, 9, USED)
            .std_info(when())
            .file_name(root(), "novo.txt")
            .resident_data(b"x"),
    );
    v.put(
        RecordBuilder::new(51, 2, 0)
            .base(at(50, 3))
            .data_runs(&[(Some(200), 100)], 100 * 4096),
    );
    v.fill(200, 100);
    let (loc, a) = run(v);
    let it = a
        .items
        .iter()
        .find(|i| i.origin == Origin::Rebuilt)
        .expect("o mapa órfão precisa aparecer");
    assert_eq!(it.size, 100 * 4096);
    assert!(it.condition.recoverable());
    let (data, _) = a.reader(loc.source()).head(it, 4096).unwrap();
    assert_eq!(data, pattern(200));
}

#[test]
fn cancelar_interrompe() {
    let loc = Location::from_source(Box::new(volume().finish()), "Teste");
    let r = analyze(&loc, AnalyzeOptions::default(), &mut |_, _, _| {}, &|| true);
    assert!(r.is_err());
}
