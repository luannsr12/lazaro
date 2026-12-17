//! Testes de ponta a ponta sobre volumes sintéticos, imagens reais da Microsoft e lixo.

use std::cell::Cell;

use lazaro_core::{BlockSource, ByteRange, MemSource, SourceError, SourceErrorKind};

use crate::testvol::{Node, SparseSource, VolumeBuilder, synth_fill};
use crate::{ChainGuess, FatEntry, FatError, FatKind, FatScan, FatVolume};

const KINDS: [FatKind; 4] = [
    FatKind::Fat12,
    FatKind::Fat16,
    FatKind::Fat32,
    FatKind::ExFat,
];

/// Volume pequeno de cada tipo, com clusters de 1 KiB.
fn small(kind: FatKind) -> VolumeBuilder {
    let total = match kind {
        FatKind::Fat12 => 2 << 20,
        _ => 8 << 20,
    };
    VolumeBuilder::new(kind, total, 512, 1024)
}

/// Conteúdo reproduzível, diferente para cada `seed`.
fn content(seed: u64, len: usize) -> Vec<u8> {
    let mut v = vec![0u8; len];
    synth_fill(seed, 0, &mut v);
    v
}

fn jpeg(seed: u64, len: usize) -> Vec<u8> {
    let mut v = content(seed, len);
    v[..4].copy_from_slice(&[0xFF, 0xD8, 0xFF, 0xE0]);
    v
}

fn scan_with(src: &dyn BlockSource, live: bool) -> FatScan {
    let vol = FatVolume::open(src).unwrap();
    let scan = vol.scan(live, &mut |_, _| {}, &|| false).unwrap();
    check_invariants(src, &vol, &scan, live);
    scan
}

/// O que vale para qualquer volume, são ou destruído.
fn check_invariants(src: &dyn BlockSource, vol: &FatVolume, scan: &FatScan, live: bool) {
    for (i, e) in scan.entries.iter().enumerate() {
        assert!(e.parent.is_none_or(|p| p < i));
        if let Some(p) = e.parent {
            assert!(scan.entries[p].is_dir);
        }
        assert!(e.extents.iter().map(|x| x.len).sum::<u64>() <= e.size);
        assert!(e.extents.iter().all(|x| x.len > 0 && x.end() <= src.len()));
        assert!(e.extents.windows(2).all(|w| w[0].end() != w[1].start));
        assert!(e.free <= e.clusters);
        assert!(e.valid_len <= e.size);
        assert!(!e.name.is_empty() && !e.name.contains(['/', '\\', '\0']));
        assert!(e.name != "." && e.name != "..");
        if !live {
            assert!(e.deleted || scan.entries.iter().any(|c| c.parent == Some(i)));
        }
    }
    let free = vol.free_ranges();
    assert!(free.windows(2).all(|w| w[0].end() < w[1].start));
    assert!(free.iter().all(|r| r.len > 0 && r.end() <= src.len()));
}

fn path(scan: &FatScan, e: &FatEntry) -> String {
    match e.parent {
        Some(p) => format!("{}/{}", path(scan, &scan.entries[p]), e.name),
        None => e.name.clone(),
    }
}

#[track_caller]
fn find<'s>(scan: &'s FatScan, wanted: &str) -> &'s FatEntry {
    let mut hits = scan.entries.iter().filter(|e| path(scan, e) == wanted);
    let Some(hit) = hits.next() else {
        let all: Vec<String> = scan.entries.iter().map(|e| path(scan, e)).collect();
        panic!("{wanted:?} não está em {all:?}");
    };
    assert!(hits.next().is_none(), "{wanted:?} repetido");
    hit
}

fn bytes_of(src: &dyn BlockSource, e: &FatEntry) -> Vec<u8> {
    let mut out = Vec::new();
    for x in &e.extents {
        let mut b = vec![0u8; x.len as usize];
        src.read_at(x.start, &mut b).unwrap();
        out.extend_from_slice(&b);
    }
    out
}

#[track_caller]
fn assert_recovers(src: &dyn BlockSource, scan: &FatScan, wanted: &str, data: &[u8]) {
    let e = find(scan, wanted);
    assert!(e.deleted && !e.is_dir);
    assert_eq!(e.size, data.len() as u64);
    assert!(bytes_of(src, e) == data, "conteúdo de {wanted:?} diferente");
}

// ---------------------------------------------------------------------------------------
// Uso comum
// ---------------------------------------------------------------------------------------

#[test]
fn nomes_longos_com_acento() {
    for kind in KINDS {
        let mut v = small(kind);
        v.set_label("PENDRIVE");
        let root = v.root();
        v.write_file(root, "Fica aqui.txt", b"vivo");
        let names = [
            "Ação de graças — versão final (cópia).docx",
            "férias.jpg",
            "exatos13.jpeg", // 13 letras: a peça não tem terminador
            "vinte e seis letras ao.txt",
            "coração 日本語 😀.png",
            ".configuração",
            "sem extensão alguma neste nome",
        ];
        let data: Vec<Vec<u8>> = (0..names.len())
            .map(|i| content(i as u64, 900 * (i + 1)))
            .collect();
        let nodes: Vec<Node> = names
            .iter()
            .zip(&data)
            .map(|(n, d)| v.write_file(root, n, d))
            .collect();
        let ids: Vec<u64> = nodes
            .iter()
            .map(|&n| {
                let slots = v.entry_offsets(n);
                if kind == FatKind::ExFat {
                    slots[0]
                } else {
                    slots[slots.len() - 1]
                }
            })
            .collect();
        nodes.iter().for_each(|&n| v.delete(n));
        let disk = v.finish();
        let vol = FatVolume::open(&disk).unwrap();
        assert_eq!(vol.kind(), kind);
        assert_eq!(vol.label(), "PENDRIVE");
        assert_eq!(vol.cluster_size(), 1024);
        assert!(!vol.used_backup_boot());
        let scan = scan_with(&disk, false);
        assert_eq!(scan.entries.len(), names.len(), "{kind:?}");
        for ((name, data), id) in names.iter().zip(&data).zip(ids) {
            assert_recovers(&disk, &scan, name, data);
            let e = find(&scan, name);
            assert!(!e.name_damaged);
            assert_eq!(e.id, id);
            assert_eq!(e.free, e.clusters);
            let expected = if kind == FatKind::ExFat {
                ChainGuess::NoFatChain
            } else {
                ChainGuess::Contiguous
            };
            assert_eq!(e.guess, expected);
            // FAT repete a hora local; o exFAT sabe que 14:30 em UTC-3 é 17:30 UTC
            let hour = if kind == FatKind::ExFat { 17 } else { 14 };
            assert_eq!(e.modified.to_string(), format!("2026-11-20 {hour}:30:22"));
        }
        let live = scan_with(&disk, true);
        assert_eq!(live.entries.len(), names.len() + 1);
        let kept = find(&live, "Fica aqui.txt");
        assert!(!kept.deleted && kept.guess != ChainGuess::Lost && kept.free == 0);
        assert_eq!(bytes_of(&disk, kept), b"vivo");
    }
}

#[test]
fn nome_curto_perde_a_primeira_letra() {
    let mut v = small(FatKind::Fat16);
    let root = v.root();
    let nodes = ["FOTO.JPG", "leiame.txt", "Dados.BIN", "AÇÃO.TXT", "X"]
        .map(|name| v.write_file(root, name, name.as_bytes()));
    nodes.into_iter().for_each(|n| v.delete(n));
    let disk = v.finish();
    let scan = scan_with(&disk, false);
    let names: Vec<(&str, bool)> = scan
        .entries
        .iter()
        .map(|e| (e.name.as_str(), e.name_damaged))
        .collect();
    assert_eq!(
        names,
        [
            ("_OTO.JPG", true),
            ("_eiame.txt", true), // só minúsculas: cabe nos bits de caixa, sem nome longo
            ("Dados.BIN", false), // caixa mista: tem nome longo, que devolve a letra
            ("_ÇÃO.TXT", true),
            ("_", true),
        ]
    );
    assert_recovers(&disk, &scan, "_OTO.JPG", b"FOTO.JPG");
}

#[test]
fn nome_curto_vivo_mantem_acento_e_caixa() {
    let mut v = small(FatKind::Fat12);
    let root = v.root();
    for name in ["AÇÃO.TXT", "leiame.TXT", "MAIS.txt"] {
        v.write_file(root, name, b"x");
    }
    let disk = v.finish();
    let scan = scan_with(&disk, true);
    for name in ["AÇÃO.TXT", "leiame.TXT", "MAIS.txt"] {
        assert!(!find(&scan, name).name_damaged);
    }
}

#[test]
fn nome_longo_parcialmente_sobrescrito() {
    let mut v = small(FatKind::Fat32);
    let root = v.root();
    let n = v.write_file(root, "relatório anual de vendas 2026.xlsx", b"PK\x03\x04");
    let slots = v.entry_offsets(n).to_vec();
    v.delete(n);
    // a última peça (primeira na ordem física) vira outra entrada qualquer
    v.disk_mut().write(slots[0], &[0xE5; 32]);
    let disk = v.finish();
    let scan = scan_with(&disk, false);
    let e = find(&scan, "relatório anual de vendas .xls");
    assert!(e.name_damaged && e.deleted);
}

#[test]
fn peca_de_outro_arquivo_nao_vira_nome() {
    let mut v = small(FatKind::Fat16);
    let root = v.root();
    let a = v.write_file(root, "Documento confidencial.pdf", b"a");
    let b = v.write_file(root, "ZEBRA.DAT", b"b");
    v.delete(a);
    v.delete(b);
    // a entrada curta do primeiro some; as peças dele ficam coladas na do segundo
    let short_a = *v.entry_offsets(a).last().unwrap();
    let short_b = *v.entry_offsets(b).last().unwrap();
    let moved = v.disk_mut().read_vec(short_b, 32);
    v.disk_mut().write(short_a, &moved);
    let disk = v.finish();
    let scan = scan_with(&disk, false);
    let names: Vec<&str> = scan.entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, ["_EBRA.DAT", "_EBRA.DAT"]);
}

#[test]
fn arquivo_vivo_fragmentado() {
    for kind in KINDS {
        let mut v = small(kind);
        let root = v.root();
        let mut holes = Vec::new();
        for i in 0..6 {
            let n = v.write_file(root, &format!("p{i}.bin"), &content(i, 2000));
            if i % 2 == 0 {
                holes.push(n);
            }
        }
        holes.iter().for_each(|&n| v.delete(n));
        let data = content(99, 9 * 1024 + 17);
        let n = v.write_file(root, "fragmentado vivo.bin", &data);
        assert!(v.clusters(n).windows(2).any(|w| w[0] + 1 != w[1]));
        let disk = v.finish();
        let scan = scan_with(&disk, true);
        let e = find(&scan, "fragmentado vivo.bin");
        assert_eq!((e.guess, e.clusters, e.free), (ChainGuess::Exact, 10, 0));
        assert!(e.extents.len() >= 4);
        assert!(bytes_of(&disk, e) == data);
    }
}

#[test]
fn apagado_atravessa_um_trecho_ocupado() {
    for kind in [FatKind::Fat12, FatKind::Fat16, FatKind::Fat32] {
        let mut v = small(kind);
        let root = v.root();
        let hole = v.write_file(root, "BURACO.TMP", &content(1, 2048));
        v.write_file(root, "MURO.DAT", &content(2, 3 * 1024));
        v.delete(hole);
        // nasce nos 2 clusters do buraco e continua depois do muro
        let data = jpeg(3, 5 * 1024 + 100);
        let n = v.write_file(root, "Foto dividida.jpg", &data);
        assert_eq!(v.clusters(n)[2], v.clusters(n)[1] + 4);
        v.delete(n);
        let disk = v.finish();
        let scan = scan_with(&disk, false);
        assert_recovers(&disk, &scan, "Foto dividida.jpg", &data);
        let e = find(&scan, "Foto dividida.jpg");
        assert_eq!(e.guess, ChainGuess::SkippedAllocated);
        assert_eq!((e.clusters, e.free), (6, 3));
        assert_eq!(e.extents.len(), 2);
    }
}

#[test]
fn primeiro_cluster_reaproveitado() {
    for kind in KINDS {
        let mut v = small(kind);
        let root = v.root();
        let data = content(5, 6 * 1024);
        let old = v.write_file(root, "antigo, com nome longo.bin", &data);
        v.delete(old);
        let new = v.write_file(root, "novo, com nome longo.bin", &content(6, 2 * 1024));
        assert_eq!(v.clusters(old)[..2], *v.clusters(new));
        let disk = v.finish();
        let scan = scan_with(&disk, false);
        let e = find(&scan, "antigo, com nome longo.bin");
        assert_eq!((e.clusters, e.free), (6, 4));
        // o começo se perdeu, mas o resto fica no lugar certo
        let got = bytes_of(&disk, e);
        assert_eq!(got.len(), data.len());
        assert!(got[..2048] != data[..2048] && got[2048..] == data[2048..]);
    }
}

#[test]
fn pasta_apagada_com_filhos() {
    for kind in KINDS {
        let mut v = small(kind);
        let root = v.root();
        let docs = v.mkdir(root, "Documentos");
        let trip = v.mkdir(docs, "Viagem à praia");
        let deep = v.mkdir(trip, "Seleção");
        let a = jpeg(1, 5000);
        let b = content(2, 1024);
        let c = content(3, 7);
        v.write_file(trip, "por do sol.jpg", &a);
        v.write_file(deep, "melhor de todas.raw", &b);
        v.write_file(docs, "continua vivo.txt", b"vivo");
        v.write_file(deep, "CURTO.TXT", &c);
        v.delete(trip);
        let disk = v.finish();
        let scan = scan_with(&disk, false);
        assert_recovers(&disk, &scan, "Documentos/Viagem à praia/por do sol.jpg", &a);
        assert_recovers(
            &disk,
            &scan,
            "Documentos/Viagem à praia/Seleção/melhor de todas.raw",
            &b,
        );
        let short = if kind == FatKind::ExFat {
            "Documentos/Viagem à praia/Seleção/CURTO.TXT"
        } else {
            "Documentos/Viagem à praia/Seleção/_URTO.TXT"
        };
        assert_recovers(&disk, &scan, short, &c);
        assert!(!find(&scan, "Documentos").deleted);
        let dir = find(&scan, "Documentos/Viagem à praia");
        assert!(dir.deleted && dir.is_dir && dir.guess != ChainGuess::Lost);
        assert_eq!((dir.clusters, dir.free, dir.size), (1, 1, 0));
        assert_eq!(scan.entries.len(), 6);
        assert_eq!(scan.dirs_read, 4);
    }
}

#[test]
fn pasta_apagada_de_varios_clusters() {
    for kind in KINDS {
        let mut v = small(kind);
        let root = v.root();
        let dir = v.mkdir(root, "Muitas fotos");
        // a pasta cresce antes de os arquivos receberem clusters: fica contígua
        for i in 0..60 {
            v.write_file(dir, &format!("imagem número {i:03}.jpg"), b"");
        }
        let data = jpeg(8, 3000);
        v.write_file(dir, "a última de todas.jpg", &data);
        let n = v.clusters(dir).len();
        assert!(n >= 4);
        v.delete(dir);
        let disk = v.finish();
        let scan = scan_with(&disk, false);
        assert_eq!(scan.entries.len(), 62, "{kind:?}");
        assert_eq!(find(&scan, "Muitas fotos").clusters, n as u64);
        assert_recovers(&disk, &scan, "Muitas fotos/a última de todas.jpg", &data);
    }
}

#[test]
fn pasta_apagada_que_cresceu_entre_os_arquivos() {
    // o caso comum de uma pasta com muitos arquivos: cada cluster novo dela nasce depois do
    // conteúdo já gravado, longe do anterior
    for kind in KINDS {
        let mut v = small(kind);
        let root = v.root();
        let dir = v.mkdir(root, "Backup do celular");
        let data: Vec<Vec<u8>> = (0..50)
            .map(|i| jpeg(i, 1500 + 900 * (i as usize % 4)))
            .collect();
        for (i, d) in data.iter().enumerate() {
            v.write_file(dir, &format!("IMG_2026_{i:04}.jpg"), d);
        }
        let clusters = v.clusters(dir).to_vec();
        assert!(clusters.len() >= 5 && clusters.windows(2).all(|w| w[1] > w[0] + 1));
        v.delete(dir);
        let disk = v.finish();
        let scan = scan_with(&disk, false);
        assert_eq!(scan.entries.len(), 51, "{kind:?}");
        for (i, d) in data.iter().enumerate() {
            let name = format!("Backup do celular/IMG_2026_{i:04}.jpg");
            assert_recovers(&disk, &scan, &name, d);
        }
    }
}

#[test]
fn filho_sem_marca_dentro_de_pasta_apagada() {
    // há sistemas que só marcam a pasta; o filho com cara de vivo também se perdeu
    for kind in KINDS {
        let mut v = small(kind);
        let root = v.root();
        let dir = v.mkdir(root, "Pasta");
        let data = content(4, 1500);
        let f = v.write_file(dir, "INTACTO.DAT", &data);
        let slots = v.entry_offsets(f).to_vec();
        let before: Vec<Vec<u8>> = slots.iter().map(|&s| v.disk_mut().read_vec(s, 1)).collect();
        v.delete(dir);
        for (s, b) in slots.iter().zip(&before) {
            v.disk_mut().write(*s, b);
        }
        let disk = v.finish();
        let scan = scan_with(&disk, false);
        assert_recovers(&disk, &scan, "Pasta/INTACTO.DAT", &data);
    }
}

#[test]
fn pasta_renomeada_nao_duplica_o_conteudo() {
    for kind in KINDS {
        let mut v = small(kind);
        let root = v.root();
        let dir = v.mkdir(root, "Nova pasta");
        let f = v.write_file(dir, "dentro dela.txt", b"conteudo");
        // renomear = apagar a entrada e gravar outra apontando para o mesmo cluster
        let slots = v.entry_offsets(dir).to_vec();
        let live: Vec<Vec<u8>> = slots
            .iter()
            .map(|&s| v.disk_mut().read_vec(s, 32))
            .collect();
        let extra = v.write_file(root, "Fotos 2026", b"");
        let target = v.entry_offsets(extra).to_vec();
        let (at, from) = if kind == FatKind::ExFat {
            (target[1], &live[1])
        } else {
            (target[target.len() - 1], &live[live.len() - 1])
        };
        if kind == FatKind::ExFat {
            let disk = v.disk_mut();
            disk.write(target[0] + 4, &[0x10]);
            disk.write(at + 1, &from[1..2]);
            disk.write(at + 8, &from[8..32]);
            let set = [0, 1, 2].map(|i| disk.read_vec(target[i], 32)).concat();
            let sum = crate::exfat_dir::set_checksum(&set);
            disk.write(target[0] + 2, &sum.to_le_bytes());
        } else {
            let disk = v.disk_mut();
            disk.write(at + 11, &[0x10]);
            disk.write(at + 20, &from[20..22]);
            disk.write(at + 26, &from[26..28]);
        }
        for s in &slots {
            let b = v.disk_mut().read_vec(*s, 1)[0];
            let gone = if kind == FatKind::ExFat {
                b & 0x7F
            } else {
                0xE5
            };
            v.disk_mut().write(*s, &[gone]);
        }
        let _ = f;
        let disk = v.finish();
        let scan = scan_with(&disk, true);
        assert!(!find(&scan, "Fotos 2026/dentro dela.txt").deleted);
        let old = find(&scan, "Nova pasta");
        assert!(old.deleted && old.guess == ChainGuess::Lost && old.free == 0);
        assert_eq!(scan.entries.len(), 3);
    }
}

#[test]
fn arquivos_vazios() {
    for kind in KINDS {
        let mut v = small(kind);
        let root = v.root();
        let n = v.write_file(root, "vazio por dentro.txt", b"");
        v.delete(n);
        let disk = v.finish();
        let scan = scan_with(&disk, false);
        let e = find(&scan, "vazio por dentro.txt");
        assert_eq!((e.size, e.clusters, e.guess), (0, 0, ChainGuess::Exact));
        assert!(e.extents.is_empty());
    }
}

// ---------------------------------------------------------------------------------------
// Depois da marca de fim
// ---------------------------------------------------------------------------------------

#[test]
fn entradas_depois_da_marca_de_fim() {
    for kind in KINDS {
        let mut v = small(kind);
        let root = v.root();
        let dir = v.mkdir(root, "Sub");
        let gap = v.write_file(dir, "a.b", b"");
        let data = jpeg(7, 2500);
        let old = v.write_file(dir, "sobrevivente antigo.jpg", &data);
        let slots = v.entry_offsets(old).to_vec();
        v.delete(old);
        let gap_slots = v.entry_offsets(gap).to_vec();
        let disk = v.disk_mut();
        for s in gap_slots {
            disk.write(s, &[0u8; 32]);
        }
        // lixo depois do fim não pode virar arquivo
        let after = slots[slots.len() - 1] + 32;
        disk.write(after, &[0x41; 32]);
        disk.write(after + 32, &content(1234, 64));
        let disk = v.finish();
        let scan = scan_with(&disk, false);
        assert_recovers(&disk, &scan, "Sub/sobrevivente antigo.jpg", &data);
        assert_eq!(scan.entries.len(), 2, "{kind:?}");
    }
}

#[test]
fn lixo_depois_do_fim_da_raiz_fixa() {
    let mut v = small(FatKind::Fat16);
    let root = v.root();
    let n = v.write_file(root, "UNICO.TXT", b"1");
    let at = v.entry_offsets(n)[0];
    v.disk_mut().write(at + 64, &content(77, 400 * 32));
    let disk = v.finish();
    assert_eq!(scan_with(&disk, true).entries.len(), 1);
    assert!(scan_with(&disk, false).entries.is_empty());
}

// ---------------------------------------------------------------------------------------
// exFAT
// ---------------------------------------------------------------------------------------

#[test]
fn exfat_maior_que_4_gib() {
    let mut v = VolumeBuilder::new(FatKind::ExFat, 16 << 30, 512, 128 << 10);
    let root = v.root();
    let size = (6u64 << 30) + 12_345;
    let header = b"\0\0\0\x18ftypmp42";
    let n = v.write_synthetic(root, "Filme da família.mp4", header, size, 42);
    v.set_valid_len(n, size - 5000);
    v.delete(n);
    let disk = v.finish();
    let vol = FatVolume::open(&disk).unwrap();
    assert_eq!(vol.cluster_size(), 128 << 10);
    let scan = scan_with(&disk, false);
    let e = find(&scan, "Filme da família.mp4");
    assert_eq!((e.size, e.valid_len), (size, size - 5000));
    assert_eq!(e.guess, ChainGuess::NoFatChain);
    assert_eq!((e.clusters, e.free), (49_153, 49_153));
    assert_eq!(e.extents.len(), 1);
    assert_eq!(e.extents[0].len, size);
    let start = e.extents[0].start;
    assert_eq!(disk.read_vec(start, 12), header);
    for at in [1 << 20, (4u64 << 30) + 7, size - 64] {
        let mut want = vec![0u8; 64];
        synth_fill(42, at, &mut want);
        assert_eq!(disk.read_vec(start + at, 64), want);
    }
}

/// exFAT com um arquivo em dois trechos, já apagado. Devolve o volume, o nó e os dados.
fn exfat_fragmented() -> (VolumeBuilder, Node, Vec<u8>) {
    let mut v = small(FatKind::ExFat);
    let root = v.root();
    let hole = v.write_file(root, "buraco", &content(1, 2048));
    v.write_file(root, "muro", &content(2, 3072));
    v.delete(hole);
    let data = content(3, 5000);
    let n = v.write_file(root, "em dois trechos.bin", &data);
    v.delete(n);
    (v, n, data)
}

#[test]
fn exfat_fragmentado_segue_a_cadeia_que_sobrou() {
    let (v, _, data) = exfat_fragmented();
    let disk = v.finish();
    let scan = scan_with(&disk, false);
    assert_recovers(&disk, &scan, "em dois trechos.bin", &data);
    let e = find(&scan, "em dois trechos.bin");
    assert_eq!((e.guess, e.clusters, e.free), (ChainGuess::Exact, 5, 5));
}

#[test]
fn exfat_cadeia_incoerente_vira_deducao() {
    for broken in [0u32, 1, 0xFFFF_FFFF, 0xFFFF_FFF7] {
        let (mut v, n, data) = exfat_fragmented();
        let second = v.clusters(n)[1];
        v.set_link(second, broken);
        let disk = v.finish();
        let scan = scan_with(&disk, false);
        assert_recovers(&disk, &scan, "em dois trechos.bin", &data);
        let e = find(&scan, "em dois trechos.bin");
        assert_eq!(e.guess, ChainGuess::SkippedAllocated);
        assert_eq!((e.clusters, e.free), (5, 2));
    }
}

#[test]
fn exfat_soma_errada_so_com_campos_plausiveis() {
    let mut v = small(FatKind::ExFat);
    let root = v.root();
    let data = content(1, 100);
    let a = v.write_file(root, "soma ruim.bin", &data);
    let b = v.write_file(root, "soma ruim e tamanho absurdo.bin", &data);
    let c = v.write_file(root, "viva de soma ruim.bin", &data);
    let (slot_a, slot_b, slot_c) = (
        v.entry_offsets(a)[0],
        v.entry_offsets(b).to_vec(),
        v.entry_offsets(c)[0],
    );
    v.delete(a);
    v.delete(b);
    let disk = v.disk_mut();
    disk.write(slot_a + 2, &[1, 2]);
    disk.write(slot_b[1] + 24, &u64::MAX.to_le_bytes());
    disk.write(slot_c + 2, &[1, 2]);
    let disk = v.finish();
    let scan = scan_with(&disk, false);
    assert_recovers(&disk, &scan, "soma ruim.bin", &data);
    // o Windows não mostra um conjunto de soma errada: para quem usa, o arquivo sumiu
    assert_recovers(&disk, &scan, "viva de soma ruim.bin", &data);
    assert_eq!(scan.entries.len(), 2);
}

#[test]
fn exfat_conjunto_meio_sobrescrito() {
    let mut v = small(FatKind::ExFat);
    let root = v.root();
    let data = content(1, 100);
    let long = "um nome bem comprido que ocupa três entradas.bin";
    let a = v.write_file(root, long, &data);
    let b = v.write_file(root, "só restou o fluxo.bin", &data);
    let (slots_a, slots_b) = (v.entry_offsets(a).to_vec(), v.entry_offsets(b).to_vec());
    v.delete(a);
    v.delete(b);
    // o fim do primeiro e o começo do segundo viram entradas de outro arquivo
    let disk = v.disk_mut();
    disk.write(slots_a[slots_a.len() - 1], &[0xC1; 32]);
    disk.write(slots_b[0], &[0xC1; 32]);
    let disk = v.finish();
    let scan = scan_with(&disk, false);
    let cut: String = long.chars().take(45).collect();
    let e = find(&scan, &cut);
    assert!(e.name_damaged && bytes_of(&disk, e) == data);
    let e = find(&scan, "só restou o fluxo.bin");
    assert!(e.modified.is_zero() && bytes_of(&disk, e) == data);
}

#[test]
fn exfat_sem_bitmap_usa_a_arvore() {
    let mut v = small(FatKind::ExFat);
    let root = v.root();
    let dir = v.mkdir(root, "viva");
    let keep = v.write_file(dir, "fica.bin", &content(1, 4096));
    let gone = v.write_file(dir, "vai.bin", &content(2, 4096));
    v.delete(gone);
    let root_dir = v.clusters(root)[0];
    let at = v.cluster_offset(root_dir);
    assert_eq!(v.disk_mut().read_vec(at, 1), [0x81]);
    v.disk_mut().write(at, &[0x01]);
    let kept = v.cluster_offset(v.clusters(keep)[0]);
    let disk = v.finish();
    let scan = scan_with(&disk, false);
    let e = find(&scan, "viva/vai.bin");
    assert_eq!((e.clusters, e.free), (4, 4));
    let vol = FatVolume::open(&disk).unwrap();
    assert!(
        vol.free_ranges()
            .iter()
            .all(|r| r.end() <= kept || r.start >= kept + 4096)
    );
}

// ---------------------------------------------------------------------------------------
// Estruturas danificadas
// ---------------------------------------------------------------------------------------

#[test]
fn boot_danificado_usa_a_copia() {
    for (kind, sector) in [
        (FatKind::Fat32, 512),
        (FatKind::Fat32, 4096),
        (FatKind::ExFat, 512),
        (FatKind::ExFat, 4096),
    ] {
        let mut v = VolumeBuilder::new(kind, 8 << 20, sector, 4096);
        let root = v.root();
        let data = content(1, 5000);
        let n = v.write_file(root, "recuperável.bin", &data);
        v.delete(n);
        v.damage_boot();
        let disk = v.finish();
        let vol = FatVolume::open(&disk).unwrap();
        assert!(vol.used_backup_boot());
        assert_eq!((vol.kind(), vol.cluster_size()), (kind, 4096));
        assert_recovers(&disk, &scan_with(&disk, false), "recuperável.bin", &data);

        // setor ilegível em vez de lixo
        let mut disk = disk;
        disk.mark_bad(ByteRange {
            start: 0,
            len: u64::from(sector),
        });
        assert!(FatVolume::open(&disk).unwrap().used_backup_boot());
    }
}

#[test]
fn boot_sutilmente_errado_perde_para_a_copia() {
    // FAT32 com setores por cluster trocado: continua "válido", mas não explica a FAT
    let mut v = VolumeBuilder::new(FatKind::Fat32, 64 << 20, 512, 1024);
    v.disk_mut().write(13, &[8]);
    let disk = v.finish();
    let vol = FatVolume::open(&disk).unwrap();
    assert!(vol.used_backup_boot());
    assert_eq!(vol.cluster_size(), 1024);

    // exFAT com tamanho de cluster trocado: a soma denuncia
    let mut v = small(FatKind::ExFat);
    v.disk_mut().write(109, &[3]);
    let disk = v.finish();
    let vol = FatVolume::open(&disk).unwrap();
    assert!(vol.used_backup_boot());
    assert_eq!(vol.cluster_size(), 1024);
}

#[test]
fn recusa_o_que_nao_e_fat() {
    let reject = |data: Vec<u8>| {
        let src = MemSource::new(data, 512, "x");
        assert!(matches!(FatVolume::open(&src), Err(FatError::NotFat(_))));
    };
    reject(Vec::new());
    reject(vec![0; 100]);
    reject(vec![0; 1 << 16]);
    reject(vec![0xFF; 1 << 16]);
    for seed in 0..2000 {
        let mut data = content(seed, 16 << 10);
        data[510..512].copy_from_slice(&[0x55, 0xAA]);
        data[..3].copy_from_slice(&[0xEB, 0x58, 0x90]);
        reject(data);
    }
    // NTFS por cima de um FAT32 antigo, cuja cópia do boot sobrou no setor 6
    let mut v = small(FatKind::Fat32);
    v.disk_mut().write(3, b"NTFS    ");
    reject(v.finish().into_vec());
    // a cópia sozinha, sem FAT nenhuma, não ressuscita o volume
    let mut v = small(FatKind::Fat32);
    v.damage_boot();
    for copy in 0..2 {
        let r = v.fat_range(copy);
        v.disk_mut().write(r.start, &[0u8; 512]);
    }
    reject(v.finish().into_vec());
}

#[test]
fn primeira_fat_estragada_usa_a_segunda() {
    for kind in [FatKind::Fat12, FatKind::Fat16, FatKind::Fat32] {
        let build = || {
            let mut v = small(kind);
            let root = v.root();
            let hole = v.write_file(root, "H", &content(1, 1024));
            v.write_file(root, "M", &content(2, 1024));
            v.delete(hole);
            v.write_file(root, "VIVO.BIN", &content(3, 4000));
            v
        };
        let good = build().finish();
        let free = FatVolume::open(&good).unwrap().free_ranges();
        let check = |disk: SparseSource| {
            let scan = scan_with(&disk, true);
            let e = find(&scan, "VIVO.BIN");
            assert!(bytes_of(&disk, e) == content(3, 4000));
            assert_eq!(FatVolume::open(&disk).unwrap().free_ranges(), free);
            scan.unreadable_bytes
        };
        // zerada
        let mut v = build();
        let r = v.fat_range(0);
        v.disk_mut().write(r.start, &vec![0u8; r.len as usize]);
        assert_eq!(check(v.finish()), 0);
        // ilegível
        let mut disk = build().finish();
        disk.mark_bad(ByteRange {
            start: r.start,
            len: 512,
        });
        assert_eq!(check(disk), 0);
        // as duas ilegíveis no mesmo ponto: conta como em uso e é informado
        let mut v = build();
        let second = v.fat_range(1);
        let disk = v.disk_mut();
        for start in [r.start + 512, second.start + 512] {
            disk.mark_bad(ByteRange { start, len: 512 });
        }
        let disk = v.finish();
        let vol = FatVolume::open(&disk).unwrap();
        let sum = |r: &[ByteRange]| r.iter().map(|x| x.len).sum::<u64>();
        assert!(sum(&vol.free_ranges()) < sum(&free));
        assert_eq!(scan_with(&disk, true).unreadable_bytes, 512);
    }
}

#[test]
fn imagem_truncada() {
    for kind in KINDS {
        let mut v = small(kind);
        let root = v.root();
        let data = content(1, 10 << 10);
        let a = v.write_file(root, "cortado ao meio.bin", &data);
        let b = v.write_file(root, "fora da imagem.bin", &data);
        v.delete(a);
        v.delete(b);
        let cut = v.cluster_offset(v.clusters(a)[4]) + 100;
        let mut disk = v.finish();
        disk.truncate(cut);
        let vol = FatVolume::open(&disk).unwrap();
        assert!(vol.free_ranges().last().unwrap().end() == cut);
        let scan = scan_with(&disk, false);
        let e = find(&scan, "cortado ao meio.bin");
        assert_eq!(e.size, data.len() as u64);
        assert!(bytes_of(&disk, e) == data[..4 * 1024 + 100]);
        assert_eq!((e.clusters, e.free), (10, 5));
        assert!(find(&scan, "fora da imagem.bin").extents.is_empty());
    }
}

#[test]
fn ciclos_de_pastas_e_de_cadeias() {
    for kind in [FatKind::Fat12, FatKind::Fat16, FatKind::Fat32] {
        let mut v = small(kind);
        let root = v.root();
        let a = v.mkdir(root, "A1");
        let b = v.mkdir(a, "B1");
        let f = v.write_file(b, "LONGO.BIN", &content(1, 20 * 1024));
        let gone = v.mkdir(b, "C1");
        v.delete(gone);
        let a_first = v.clusters(a)[0];
        let b_first = v.clusters(b)[0];
        let chain = v.clusters(f).to_vec();
        // B1 passa a conter a própria mãe, viva e apagada
        let loops = [v.entry_offsets(f)[0] + 64, v.entry_offsets(f)[0] + 96];
        let entry = v.entry_offsets(a)[0];
        let mut slot = v.disk_mut().read_vec(entry, 32);
        v.disk_mut().write(loops[0], &slot);
        slot[0] = 0xE5;
        v.disk_mut().write(loops[1], &slot);
        // e as cadeias voltam sobre si mesmas
        v.set_link(b_first, a_first);
        v.set_link(a_first, a_first);
        v.set_link(chain[9], chain[4]);
        let disk = v.finish();
        let scan = scan_with(&disk, true);
        let e = find(&scan, "A1/B1/LONGO.BIN");
        assert_eq!(e.extents.iter().map(|x| x.len).sum::<u64>(), 10 * 1024);
        assert!(scan.entries.len() < 12);
    }
    // exFAT: subpasta que aponta para a raiz
    let mut v = small(FatKind::ExFat);
    let root = v.root();
    let a = v.mkdir(root, "volta");
    v.write_file(root, "x", b"1");
    let stream = v.entry_offsets(a)[1];
    let first = v.clusters(root)[0];
    let disk = v.disk_mut();
    disk.write(stream + 20, &first.to_le_bytes());
    let disk = v.finish();
    assert_eq!(scan_with(&disk, true).entries.len(), 2);
}

#[test]
fn pasta_viva_com_conteudo_alheio() {
    // o cluster da pasta foi sobrescrito por dados: nada de inventar arquivos
    for kind in KINDS {
        let mut v = small(kind);
        let root = v.root();
        let d = v.mkdir(root, "Destruída");
        let at = v.cluster_offset(v.clusters(d)[0]);
        v.disk_mut().write(at, &content(5, 1024));
        let disk = v.finish();
        assert_eq!(scan_with(&disk, true).entries.len(), 1);
    }
}

// ---------------------------------------------------------------------------------------
// FAT32: metade alta do primeiro cluster
// ---------------------------------------------------------------------------------------

#[test]
fn fat32_metade_alta_zerada() {
    let mut v = VolumeBuilder::new(FatKind::Fat32, 200 << 20, 512, 512);
    assert!(v.total_clusters() > 5 << 16);
    let root = v.root();
    // ocupa o que sobraria como endereço depois de zerar a metade alta
    v.allocate_from(0x0120);
    v.write_file(root, "OCUPANTE.DAT", &content(9, 64 << 10));
    v.allocate_from((3 << 16) | 0x0130);
    let dir = v.mkdir(root, "Álbum de família");
    let photo = jpeg(1, 9000);
    let text = "sem assinatura, mas é texto\r\n".as_bytes().to_vec();
    let blob = content(50, 4000);
    v.write_file(dir, "retrato na serra.jpg", &photo);
    v.write_file(dir, "anotações.txt", &text);
    v.write_file(dir, "formato próprio.xyz", &blob);
    let other = jpeg(2, 700);
    v.allocate_from((4 << 16) | 0x0140);
    let alone = v.write_file(root, "sozinha na raiz.jpg", &other);
    // isca: outro JPEG apagado, de endereço conhecido, no mesmo cluster baixo
    v.allocate_from((2 << 16) | 0x0140);
    let decoy = v.write_file(root, "isca.jpg", &jpeg(3, 700));
    v.delete(decoy);
    v.delete_zeroing_high(alone);
    v.delete_zeroing_high(dir);
    let disk = v.finish();
    let scan = scan_with(&disk, false);
    assert_recovers(
        &disk,
        &scan,
        "Álbum de família/retrato na serra.jpg",
        &photo,
    );
    assert_recovers(&disk, &scan, "sozinha na raiz.jpg", &other);
    let d = find(&scan, "Álbum de família");
    assert_eq!((d.clusters, d.free), (1, 1));
    assert_recovers(&disk, &scan, "Álbum de família/anotações.txt", &text);
    // sem assinatura, vale a metade alta provada pela pasta
    assert_recovers(&disk, &scan, "Álbum de família/formato próprio.xyz", &blob);
}

#[test]
fn fat32_metade_alta_sem_prova_fica_como_esta() {
    let mut v = VolumeBuilder::new(FatKind::Fat32, 100 << 20, 512, 512);
    let root = v.root();
    v.allocate_from(0x0120);
    v.write_file(root, "OCUPANTE.DAT", &content(9, 64 << 10));
    v.allocate_from((1 << 16) | 0x0130);
    let n = v.write_file(root, "formato próprio.xyz", &content(50, 400));
    v.delete_zeroing_high(n);
    let low = v.cluster_offset(0x0130);
    let disk = v.finish();
    let scan = scan_with(&disk, false);
    let e = find(&scan, "formato próprio.xyz");
    assert_eq!((e.clusters, e.free, e.extents[0].start), (1, 0, low));
}

#[test]
fn fat32_endereco_baixo_verdadeiro_nao_muda() {
    let mut v = VolumeBuilder::new(FatKind::Fat32, 100 << 20, 512, 512);
    let root = v.root();
    let data = jpeg(1, 3000);
    let n = v.write_file(root, "no começo do disco.jpg", &data);
    let low = v.clusters(n)[0];
    v.allocate_from((1 << 16) | low);
    let twin = v.write_file(root, "SOSIA", &jpeg(2, 3000));
    v.delete(twin);
    v.delete(n);
    let disk = v.finish();
    let scan = scan_with(&disk, false);
    assert_recovers(&disk, &scan, "no começo do disco.jpg", &data);
}

// ---------------------------------------------------------------------------------------
// Mapa livre, progresso, interrupção e tamanho
// ---------------------------------------------------------------------------------------

#[test]
fn mapa_livre_confere_com_o_alocado() {
    for kind in KINDS {
        let mut v = small(kind);
        let root = v.root();
        let nodes: Vec<Node> = (0..20)
            .map(|i| v.write_file(root, &format!("f{i}"), &content(i, 1024 * (i as usize % 5))))
            .collect();
        let before = FatVolumeFree::of(&v);
        nodes.iter().step_by(3).for_each(|&n| v.delete(n));
        let freed: u64 = nodes
            .iter()
            .step_by(3)
            .map(|&n| v.clusters(n).len() as u64)
            .sum();
        let after = FatVolumeFree::of(&v);
        assert_eq!(after.0, before.0 + freed * 1024);
    }
}

/// Total de bytes livres segundo `FatVolume`.
struct FatVolumeFree(u64);

impl FatVolumeFree {
    fn of(v: &VolumeBuilder) -> Self {
        let image = v.snapshot();
        let vol = FatVolume::open(&image).unwrap();
        FatVolumeFree(vol.free_ranges().iter().map(|r| r.len).sum())
    }
}

#[test]
fn progresso_e_interrupcao() {
    for kind in KINDS {
        let mut v = small(kind);
        let root = v.root();
        for d in 0..10 {
            let dir = v.mkdir(root, &format!("dir{d}"));
            let n = v.write_file(dir, "apagado aqui.txt", b"x");
            v.delete(n);
        }
        let disk = v.finish();
        let vol = FatVolume::open(&disk).unwrap();
        let mut calls = Vec::new();
        let full = vol
            .scan(false, &mut |a, b| calls.push((a, b)), &|| false)
            .unwrap();
        assert_eq!(full.entries.len(), 20);
        assert!(calls.iter().all(|(a, b)| a <= b));
        assert_eq!(calls.last(), Some(&(11, 11)));
        let left = Cell::new(12);
        let part = vol
            .scan(false, &mut |_, _| {}, &|| {
                left.set(left.get() - 1);
                left.get() < 0
            })
            .unwrap();
        assert!(!part.entries.is_empty() && part.entries.len() < 20);
        check_invariants(&disk, &vol, &part, false);
        let none = vol.scan(true, &mut |_, _| {}, &|| true).unwrap();
        assert!(none.entries.is_empty());
    }
}

#[test]
fn volumes_grandes() {
    for (kind, total, cluster) in [
        (FatKind::ExFat, 2u64 << 40, 128 << 10),
        (FatKind::Fat32, 512 << 30, 64 << 10),
    ] {
        let mut v = VolumeBuilder::new(kind, total, 512, cluster);
        let root = v.root();
        v.allocate_from(v.total_clusters() - 7000);
        let n = v.write_synthetic(
            root,
            "no fim do disco.mov",
            b"\0\0\0\x14ftypqt  ",
            3 << 27,
            1,
        );
        v.delete(n);
        let disk = v.finish();
        let scan = scan_with(&disk, false);
        let e = find(&scan, "no fim do disco.mov");
        assert_eq!(e.clusters, e.free);
        assert_eq!(e.extents.len(), 1);
        assert_eq!(disk.read_vec(e.extents[0].start, 12), b"\0\0\0\x14ftypqt  ");
    }
}

#[test]
fn desconexao_vira_erro() {
    struct Gone;
    impl BlockSource for Gone {
        fn len(&self) -> u64 {
            1 << 30
        }
        fn sector_size(&self) -> u32 {
            512
        }
        fn read_at(&self, _: u64, _: &mut [u8]) -> Result<(), SourceError> {
            Err(SourceError::new(SourceErrorKind::NotConnected, "caiu"))
        }
        fn describe(&self) -> String {
            "x".into()
        }
    }
    assert!(matches!(FatVolume::open(&Gone), Err(FatError::Source(_))));
}

// ---------------------------------------------------------------------------------------
// Imagens reais
// ---------------------------------------------------------------------------------------

/// Imagens FAT12 feitas pela Microsoft que acompanham o Windows (só leitura).
#[test]
fn imagens_reais_da_microsoft() {
    for file in ["efisys.bin", "efisys_noprompt.bin"] {
        let path_on_disk = format!(r"C:\Windows\Boot\DVD\EFI\en-US\{file}");
        let Ok(data) = std::fs::read(&path_on_disk) else {
            continue;
        };
        let src = MemSource::new(data, 512, file);
        let vol = FatVolume::open(&src).unwrap();
        assert_eq!(vol.kind(), FatKind::Fat12);
        assert_eq!(vol.label(), "EFISECTOR");
        assert_eq!(vol.cluster_size(), 512);
        assert_eq!(vol.total_clusters(), 2847);
        let scan = scan_with(&src, true);
        assert!(find(&scan, "EFI").is_dir);
        assert!(find(&scan, "EFI/BOOT").is_dir);
        let exe = find(&scan, "EFI/BOOT/BOOTX64.EFI");
        assert!(!exe.deleted && exe.guess == ChainGuess::Exact && exe.free == 0);
        let bytes = bytes_of(&src, exe);
        assert_eq!(bytes.len() as u64, exe.size);
        assert!(bytes.starts_with(b"MZ"));
        // cabeçalho PE no lugar indicado, e as seções cabem no arquivo
        let pe = u32::from_le_bytes(bytes[0x3C..0x40].try_into().unwrap()) as usize;
        assert_eq!(&bytes[pe..pe + 4], b"PE\0\0");
        let sections = u16::from_le_bytes([bytes[pe + 6], bytes[pe + 7]]) as usize;
        let optional = u16::from_le_bytes([bytes[pe + 20], bytes[pe + 21]]) as usize;
        let end = (0..sections)
            .map(|i| {
                let s = pe + 24 + optional + i * 40;
                let word = |at: usize| {
                    u32::from_le_bytes(bytes[s + at..s + at + 4].try_into().unwrap()) as usize
                };
                word(16) + word(20)
            })
            .max()
            .unwrap();
        assert!(end <= bytes.len() && end > bytes.len() / 2);
        // o que sobra livre é exatamente o que os arquivos e pastas não usam
        let used: u64 = scan.entries.iter().map(|e| e.clusters).sum();
        let free: u64 = vol.free_ranges().iter().map(|r| r.len).sum();
        assert_eq!(free / 512 + used, vol.total_clusters());
    }
}

// ---------------------------------------------------------------------------------------
// Entrada hostil
// ---------------------------------------------------------------------------------------

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

/// Fonte emprestada, para mutar e desfazer sem copiar a imagem a cada rodada.
struct Borrowed<'d>(&'d [u8]);

impl BlockSource for Borrowed<'_> {
    fn len(&self) -> u64 {
        self.0.len() as u64
    }
    fn sector_size(&self) -> u32 {
        512
    }
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), SourceError> {
        let a = offset as usize;
        let src = self
            .0
            .get(a..a + buf.len())
            .ok_or_else(|| SourceError::new(SourceErrorKind::OutOfRange, "fim"))?;
        buf.copy_from_slice(src);
        Ok(())
    }
    fn describe(&self) -> String {
        "mutante".into()
    }
}

/// Rodadas por tipo; `LAZARO_FUZZ=n` multiplica e muda as sementes, para uma bateria longa.
fn fuzz_factor() -> u64 {
    std::env::var("LAZARO_FUZZ")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1)
}

/// Imagem pequena e cheia de casos, com as faixas de metadados que valem a pena mutar.
fn fuzz_image(kind: FatKind) -> (Vec<u8>, Vec<(u64, u64)>) {
    let total = if kind == FatKind::Fat16 {
        2_200 << 10
    } else {
        256 << 10
    };
    let mut v = VolumeBuilder::new(kind, total, 512, 512);
    v.set_label("FUZZ");
    let root = v.root();
    let mut dirs = vec![root];
    let mut doomed = Vec::new();
    for i in 0..24u64 {
        let parent = dirs[i as usize % dirs.len()];
        if i % 4 == 0 {
            let d = v.mkdir(parent, &format!("Pasta número {i}"));
            if i % 8 == 0 {
                doomed.push(d);
            }
            dirs.push(d);
        } else {
            let f = v.write_file(
                parent,
                &format!("arquivo {i}.jpg"),
                &jpeg(i, 700 * i as usize),
            );
            if i % 3 == 0 {
                v.delete(f);
            }
        }
    }
    let fat = v.fat_range(0);
    let mut hot = vec![(0, 128), (0, 24 * 512), (fat.start, 600)];
    if kind != FatKind::ExFat {
        hot.push((v.fat_range(1).start, 600));
        hot.push((v.fat_range(1).end(), 64 * 32));
    }
    for d in &dirs {
        for &c in v.clusters(*d) {
            hot.push((v.cluster_offset(c), 512));
        }
    }
    doomed.into_iter().for_each(|d| v.delete(d));
    (v.finish().into_vec(), hot)
}

#[test]
fn mutacoes_nunca_derrubam() {
    let factor = fuzz_factor();
    let mut rng = Rng(0x1234_5678_9ABC_DEF0 + factor);
    for kind in KINDS {
        let (mut image, hot) = fuzz_image(kind);
        let mut opened = 0u64;
        for round in 0..3000 * factor {
            let mut undo: Vec<(usize, u8)> = Vec::new();
            for _ in 0..1 + rng.below(12) {
                let (start, len) = hot[rng.below(hot.len() as u64) as usize];
                let at = if rng.below(10) == 0 {
                    rng.below(image.len() as u64)
                } else {
                    start + rng.below(len)
                } as usize;
                let value = match rng.below(5) {
                    0 => 0,
                    1 => 0xFF,
                    2 => 0xE5,
                    3 => image[at] ^ (1 << rng.below(8)),
                    _ => rng.next() as u8,
                };
                undo.push((at, image[at]));
                image[at] = value;
            }
            let cut = if round % 16 == 0 {
                rng.below(image.len() as u64) as usize
            } else {
                image.len()
            };
            let src = Borrowed(&image[..cut]);
            if let Ok(vol) = FatVolume::open(&src) {
                opened += 1;
                for live in [false, true] {
                    let scan = vol.scan(live, &mut |_, _| {}, &|| false).unwrap();
                    check_invariants(&src, &vol, &scan, live);
                }
            }
            for (at, b) in undo.into_iter().rev() {
                image[at] = b;
            }
        }
        // se quase nada abrisse, o teste não estaria testando as pastas
        assert!(opened > 1500 * factor, "{kind:?}: só {opened} abriram");
    }
}

/// O caminho da metade alta perdida só existe acima de 65.536 clusters.
#[test]
fn mutacoes_em_fat32_grande() {
    let factor = fuzz_factor();
    let mut rng = Rng(0x0BAD_F00D_1234_0000 + factor);
    let mut v = VolumeBuilder::new(FatKind::Fat32, 72 << 20, 512, 512);
    let root = v.root();
    v.allocate_from((1 << 16) | 0x0100);
    let mut dirs = vec![root];
    for i in 0..6 {
        let d = v.mkdir(dirs[i / 2], &format!("Pasta alta {i}"));
        for k in 0..4 {
            let name = format!("foto {i} {k}.{}", ["jpg", "txt", "xyz", "JPG"][k]);
            v.write_file(d, &name, &jpeg(i as u64, 900 * (k + 1)));
        }
        dirs.push(d);
    }
    let hot: Vec<u64> = dirs
        .iter()
        .map(|&d| v.cluster_offset(v.clusters(d)[0]))
        .collect();
    v.delete_zeroing_high(dirs[1]);
    v.delete_zeroing_high(dirs[2]);
    for _ in 0..60 * factor {
        let mut disk = v.snapshot();
        for _ in 0..rng.below(10) {
            let at = hot[rng.below(hot.len() as u64) as usize] + rng.below(512);
            disk.write(at, &[rng.next() as u8]);
        }
        scan_with(&disk, rng.below(2) == 0);
    }
}

#[test]
fn blocos_de_lixo_sobre_os_metadados() {
    let factor = fuzz_factor();
    let mut rng = Rng(0xDEAD_BEEF_CAFE_F00C + factor);
    for kind in KINDS {
        let (clean, hot) = fuzz_image(kind);
        for _ in 0..400 * factor {
            let mut image = clean.clone();
            for _ in 0..1 + rng.below(3) {
                // nunca o setor de boot: o alvo são FAT e pastas
                let (start, len) = hot[2 + rng.below(hot.len() as u64 - 2) as usize];
                let from = (start + rng.below(len)) as usize & !31;
                let n = (32 << rng.below(5)) as usize;
                let junk = content(rng.next(), n);
                let end = (from + n).min(image.len());
                match rng.below(3) {
                    0 => image[from..end].copy_from_slice(&junk[..end - from]),
                    1 => image[from..end].fill(junk[0]),
                    // troca pedaços de lugar: entradas válidas em contexto errado
                    _ => {
                        let (other, _) = hot[2 + rng.below(hot.len() as u64 - 2) as usize];
                        let a = other as usize;
                        let part = image[a..(a + end - from).min(clean.len())].to_vec();
                        image[from..from + part.len()].copy_from_slice(&part);
                    }
                }
            }
            let src = Borrowed(&image);
            if let Ok(vol) = FatVolume::open(&src) {
                let scan = vol.scan(true, &mut |_, _| {}, &|| false).unwrap();
                check_invariants(&src, &vol, &scan, true);
            }
        }
    }
}
