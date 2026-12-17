//! Análise profunda de ponta a ponta: conteúdo sem registro, nomes sem conteúdo, formatação
//! anterior, disco sem formato e arquivos de vários gigabytes.

use lazaro_app::read::ReadStats;
use lazaro_app::{
    Analysis, AnalyzeOptions, Condition, Filter, Item, Kind, Location, Origin, View, analyze, deep,
};
use lazaro_core::{BlockSource, ByteRange, FileRef, MemSource};
use lazaro_fat::FatKind;
use lazaro_fat::testvol::{SparseSource, VolumeBuilder, synth_fill};
use lazaro_ntfs::testvol::{CS, RecordBuilder, VolBuilder, root, when};

const DIR: u16 = 2;
const USED: u16 = 1;

/// WAV PCM de 16 bits com `len` bytes no total.
fn wav(len: usize, tone: u32) -> Vec<u8> {
    let data = (len - 44) as u32;
    let mut v = b"RIFF".to_vec();
    v.extend((data + 36).to_le_bytes());
    v.extend(b"WAVEfmt ");
    v.extend(16u32.to_le_bytes());
    v.extend([1, 0, 1, 0]);
    v.extend(22_050u32.to_le_bytes());
    v.extend(44_100u32.to_le_bytes());
    v.extend([2, 0, 16, 0]);
    v.extend(b"data");
    v.extend(data.to_le_bytes());
    v.extend((v.len()..len).map(|i| ((i as u32).wrapping_mul(tone) >> 5) as u8 | 1));
    v
}

fn quick(src: impl BlockSource + 'static) -> (Location, Analysis) {
    let loc = Location::from_source(Box::new(src), "Teste");
    let a = analyze(&loc, AnalyzeOptions::default(), &mut |_, _, _| {}, &|| {
        false
    })
    .unwrap();
    (loc, a)
}

fn full(src: impl BlockSource + 'static) -> (Location, Analysis) {
    let (loc, mut a) = quick(src);
    let end = deep::run_into(&mut a, &loc, &mut |_| {}, &|| false).unwrap();
    assert_eq!(end.done, end.total, "varreu tudo");
    (loc, a)
}

fn by_name<'a>(a: &'a Analysis, name: &str) -> &'a Item {
    a.items
        .iter()
        .find(|i| i.name == name)
        .unwrap_or_else(|| panic!("falta {name}"))
}

fn content(loc: &Location, a: &Analysis, it: &Item) -> Vec<u8> {
    a.reader(loc.source()).head(it, it.size as usize).unwrap().0
}

#[test]
fn conteudo_sem_registro_e_nome_sem_conteudo() {
    let mut v = VolBuilder::new(2000);
    let rec = |no, seq, flags| RecordBuilder::new(no, seq, flags).std_info(when());
    v.put(rec(30, 1, USED | DIR).file_name(root(), "Músicas"));
    let music = FileRef { record: 30, seq: 1 };
    // só o nome e o tamanho sobraram; o conteúdo está solto no espaço livre
    v.put(rec(40, 2, 0).file_name_ns(music, "entrevista.wav", 50_001, 1));
    let named = wav(50_001, 77);
    v.write(300, &named);
    // nem o nome sobrou
    let nameless = wav(30_000, 131);
    v.write(400, &nameless);
    // registro bom: não pode aparecer duas vezes
    let known = wav(20_000, 211);
    v.write(500, &known);
    v.put(
        rec(41, 2, 0)
            .file_name(music, "conhecido.wav")
            .data_runs(&[(Some(500), 5)], 20_000),
    );
    // arquivo que existe: fora da varredura
    v.write(600, &wav(9_000, 5));
    v.alloc(600, 3);

    let (loc, a) = full(v.finish());
    let it = by_name(&a, "entrevista.wav");
    assert!(it.condition <= Condition::Good, "{:?}", it.condition);
    assert!(it.notes.name_matched);
    assert_eq!(content(&loc, &a, it), named);
    let found: Vec<&Item> = a
        .items
        .iter()
        .filter(|i| i.origin == Origin::Content)
        .collect();
    assert_eq!(found.len(), 1, "{found:?}");
    let it = found.first().unwrap();
    assert_eq!((it.kind, it.size), (Kind::Audio, 30_000));
    assert_eq!(content(&loc, &a, it), nameless);
    assert!(
        a.tree
            .path(it.node, "")
            .contains("Encontrados pelo conteúdo")
    );
    assert_eq!(content(&loc, &a, by_name(&a, "conhecido.wav")), known);
}

#[test]
fn disco_formatado_volta_com_nomes_e_pastas() {
    let mut v = VolBuilder::new(2000);
    let rec = |no, seq, flags| RecordBuilder::new(no, seq, flags).std_info(when());
    // registros do NTFS de antes, agora em espaço livre
    let photos = rec(50, 1, USED | DIR).file_name(root(), "Aniversário");
    let song = wav(40_000, 99);
    v.write(900, &song);
    let file = rec(51, 1, USED)
        .file_name(FileRef { record: 50, seq: 1 }, "parabéns.wav")
        .data_runs(&[(Some(900), 10)], 40_000);
    let gone = rec(52, 1, USED)
        .file_name(root(), "sumiu.wav")
        .data_runs(&[(Some(1200), 10)], 40_000);
    let mut old = photos.build(1024);
    old.extend(file.build(1024));
    old.extend(gone.build(1024));
    v.write(700, &old);

    let (loc, a) = full(v.finish());
    let it = by_name(&a, "parabéns.wav");
    assert_eq!(it.origin, Origin::OldFileSystem);
    assert_eq!(content(&loc, &a, it), song);
    let at = a.tree.path(it.node, "");
    assert!(
        at.ends_with(r"De uma formatação anterior\Aniversário"),
        "{at}"
    );
    assert!(a.items.iter().all(|i| i.name != "sumiu.wav"), "só zeros");
}

#[test]
fn disco_sem_formato() {
    let mut d = vec![0u8; 4 << 20];
    let w = wav(70_000, 41);
    d[512 * 777..512 * 777 + w.len()].copy_from_slice(&w);
    let (loc, a) = full(MemSource::new(d, 512, "sem formato"));
    assert!(a.source_is_unknown());
    let it = a.items.first().expect("um arquivo");
    assert_eq!(content(&loc, &a, it), w);
    assert_eq!(View::build(&a, &Filter::default()).total, 1);
}

/// Um ZIP guarda a hora local: o nome dado ao achado e a data mostrada têm de ser a mesma.
#[test]
fn data_local_de_um_zip() {
    let (time, date) = (
        10u16 << 11 | 20 << 5 | 15,
        (2026u16 - 1980) << 9 | 5 << 5 | 4,
    );
    let body = b"conteudo";
    let crc = {
        let mut c = lazaro_sink::Crc32::new();
        c.update(body);
        c.finish()
    };
    let common = |v: &mut Vec<u8>| {
        v.extend([20, 0, 0, 0, 0, 0]);
        v.extend(time.to_le_bytes());
        v.extend(date.to_le_bytes());
        v.extend(crc.to_le_bytes());
        v.extend([8, 0, 0, 0, 8, 0, 0, 0, 5, 0, 0, 0]);
    };
    let mut z = b"PK\x03\x04".to_vec();
    common(&mut z);
    z.extend(b"a.txt");
    z.extend(body);
    let start = z.len() as u32;
    z.extend(b"PK\x01\x02\x14\0");
    common(&mut z);
    z.extend([0u8; 14]);
    z.extend(b"a.txt");
    let len = z.len() as u32 - start;
    z.extend(b"PK\x05\x06\0\0\0\0\x01\0\x01\0");
    z.extend(len.to_le_bytes());
    z.extend(start.to_le_bytes());
    z.extend([0, 0]);
    let mut d = vec![0u8; 1 << 20];
    d[4096..4096 + z.len()].copy_from_slice(&z);
    let (_, a) = full(MemSource::new(d, 512, "zip"));
    let it = a.items.first().expect("o ZIP");
    assert_eq!(it.name, "Compactado 2026-05-04 10h20m30.zip");
    assert_eq!(lazaro_app::fmt::date_time(it.modified), "04/05/2026 10:20");
}

fn atom(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut v = (body.len() as u32 + 8).to_be_bytes().to_vec();
    v.extend(kind);
    v.extend(body);
    v
}

fn words(w: &[u32]) -> Vec<u8> {
    w.iter().flat_map(|x| x.to_be_bytes()).collect()
}

/// `moov` mínimo: uma trilha de vídeo com duas amostras dentro do `mdat`.
fn moov(first: u64, second: u64) -> Vec<u8> {
    let mut mvhd = words(&[0, 0, 0, 1000, 5000, 0x10000]);
    mvhd.extend([0u8; 76]);
    let mut tkhd = words(&[3, 0, 0, 1, 0, 5000]);
    tkhd.extend([0u8; 52]);
    tkhd.extend(words(&[1920 << 16, 1080 << 16]));
    let mut hdlr = words(&[0, 0]);
    hdlr.extend(b"vide");
    hdlr.extend([0u8; 13]);
    let mut avc1 = vec![0, 0, 0, 0, 0, 0, 0, 1];
    avc1.extend([0u8; 16]);
    avc1.extend([7, 128, 4, 56]);
    avc1.extend([0u8; 50]);
    let mut stsd = words(&[0, 1]);
    stsd.extend(atom(b"avc1", &avc1));
    let mut co64 = words(&[0, 2]);
    co64.extend(first.to_be_bytes());
    co64.extend(second.to_be_bytes());
    let stbl = [
        atom(b"stsd", &stsd),
        atom(b"stts", &words(&[0, 1, 2, 2500])),
        atom(b"stsc", &words(&[0, 1, 1, 1, 1])),
        atom(b"stsz", &words(&[0, 0, 2, 4000, 4000])),
        atom(b"co64", &co64),
    ]
    .concat();
    let minf = [atom(b"vmhd", &words(&[1, 0, 0])), atom(b"stbl", &stbl)].concat();
    let mdia = [
        atom(b"mdhd", &words(&[0, 0, 0, 1000, 5000, 0])),
        atom(b"hdlr", &hdlr),
        atom(b"minf", &minf),
    ]
    .concat();
    let trak = [atom(b"tkhd", &tkhd), atom(b"mdia", &mdia)].concat();
    atom(
        b"moov",
        &[atom(b"mvhd", &mvhd), atom(b"trak", &trak)].concat(),
    )
}

/// Início e fim de um MP4 de `size` bytes, com o índice no fim.
fn big_mp4(size: u64) -> (Vec<u8>, Vec<u8>) {
    let mut head = atom(b"ftyp", b"isom\0\0\x02\0isomiso2avc1mp41");
    let start = head.len() as u64;
    let tail = moov(start + 16, size - 9_000);
    let mdat = size - start - tail.len() as u64;
    head.extend(1u32.to_be_bytes());
    head.extend(b"mdat");
    head.extend(mdat.to_be_bytes());
    (head, tail)
}

/// Compara trechos espalhados, inclusive depois de 2 e de 4 GB.
fn check_big(loc: &Location, a: &Analysis, it: &Item, seed: u64, head: &[u8], tail: &[u8]) {
    let r = a.reader(loc.source());
    let mut st = ReadStats::default();
    for at in [
        head.len() as u64,
        1 << 30,
        (2 << 30) - 100,
        (3 << 30) + 7,
        (4 << 30) - 33,
    ] {
        let (mut got, mut want) = (vec![0u8; 5000], vec![0u8; 5000]);
        assert_eq!(r.read_at(it, at, &mut got, &mut st).unwrap(), 5000);
        synth_fill(seed, at, &mut want);
        assert_eq!(got, want, "em {at}");
    }
    let mut end = vec![0u8; tail.len()];
    r.read_at(it, it.size - tail.len() as u64, &mut end, &mut st)
        .unwrap();
    assert_eq!(end, tail);
}

const BIG: u64 = (4 << 30) + 123_456_789;

#[test]
fn video_de_4_gb_apagado_no_exfat() {
    let (head, tail) = big_mp4(BIG);
    let mut b = VolumeBuilder::new(FatKind::ExFat, 16 << 30, 512, 128 << 10);
    let root = b.root();
    let f = b.write_synthetic(root, "Casamento.mp4", &head, BIG, 9);
    let first = b.cluster_offset(*b.clusters(f).first().unwrap());
    b.disk_mut().write(first + BIG - tail.len() as u64, &tail);
    b.delete(f);
    let (loc, a) = quick(b.finish());
    let it = by_name(&a, "Casamento.mp4");
    assert_eq!((it.size, it.condition), (BIG, Condition::Excellent));
    check_big(&loc, &a, it, 9, &head, &tail);
}

#[test]
fn video_de_4_gb_sem_nenhum_registro() {
    let (head, tail) = big_mp4(BIG);
    let mut d = SparseSource::new(6 << 30, 512, "sem formato");
    let start = 512 * 4_099;
    d.write_synth(ByteRange { start, len: BIG }, 5, 0);
    d.write(start, &head);
    d.write(start + BIG - tail.len() as u64, &tail);
    let (loc, a) = full(d);
    let it = a
        .items
        .iter()
        .find(|i| i.kind == Kind::Video)
        .expect("o vídeo");
    assert_eq!(it.size, BIG);
    assert!(it.condition <= Condition::Good, "{:?}", it.condition);
    check_big(&loc, &a, it, 5, &head, &tail);
    assert!(a.items.len() < 40, "falsos positivos: {}", a.items.len());
    const _: () = assert!(CS == 4096);
}
