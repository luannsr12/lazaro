//! Cartões e pendrives: FAT16, FAT32 e exFAT, soltos ou dentro de um disco com partições.

use lazaro_app::analyze::Fs;
use lazaro_app::{Analysis, AnalyzeOptions, Condition, Filter, Location, View, analyze};
use lazaro_core::{BlockSource, SourceError};
use lazaro_fat::FatKind;
use lazaro_fat::testvol::{SparseSource, VolumeBuilder};

fn jpeg(n: usize) -> Vec<u8> {
    let mut v = vec![0xFF, 0xD8, 0xFF, 0xE0, 0, 16, b'J', b'F', b'I', b'F', 0];
    v.extend((v.len()..n).map(|i| (i % 250 + 1) as u8));
    v
}

fn card(kind: FatKind, total: u64, cluster: u32) -> SparseSource {
    let mut b = VolumeBuilder::new(kind, total, 512, cluster);
    b.set_label("CARTAO");
    let root = b.root();
    let dcim = b.mkdir(root, "DCIM");
    let a = b.write_file(dcim, "Foto da praia.jpg", &jpeg(50_000));
    b.write_file(dcim, "fica.jpg", &jpeg(20_000));
    b.delete(a);
    b.finish()
}

fn run(src: Box<dyn BlockSource>) -> (Location, Analysis) {
    let loc = Location::from_source(src, "Cartão");
    let a = analyze(&loc, AnalyzeOptions::default(), &mut |_, _, _| {}, &|| {
        false
    })
    .unwrap();
    (loc, a)
}

#[test]
fn todos_os_formatos() {
    for (kind, total, cluster) in [
        (FatKind::Fat16, 64 << 20, 4096),
        (FatKind::Fat32, 600 << 20, 4096),
        (FatKind::ExFat, 256 << 20, 32768),
    ] {
        let (loc, a) = run(Box::new(card(kind, total, cluster)));
        assert_eq!(a.parts.first().unwrap().fs, Fs::Fat(kind));
        let v = View::build(&a, &Filter::default());
        assert_eq!(v.total, 1, "{kind:?}: só o apagado aparece");
        let it = a
            .items
            .iter()
            .find(|i| i.name == "Foto da praia.jpg")
            .unwrap();
        assert_eq!(it.condition, Condition::Excellent, "{kind:?}");
        assert!(a.tree.path(it.node, "").ends_with("DCIM"));
        let (data, _) = a.reader(loc.source()).head(it, 60_000).unwrap();
        assert_eq!(data, jpeg(50_000), "{kind:?}");
    }
}

/// Disco com MBR: uma partição FAT32 a partir de 1 MiB.
struct Disk {
    mbr: Vec<u8>,
    inner: SparseSource,
}

const START: u64 = 1 << 20;

impl BlockSource for Disk {
    fn len(&self) -> u64 {
        START + self.inner.len() + (4 << 20)
    }
    fn sector_size(&self) -> u32 {
        512
    }
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), SourceError> {
        for (i, c) in buf.chunks_mut(512).enumerate() {
            let at = offset + i as u64 * 512;
            if at == 0 {
                c.copy_from_slice(&self.mbr[..c.len()]);
            } else if at >= START && at < START + self.inner.len() {
                self.inner.read_at(at - START, c)?;
            } else {
                c.fill(0);
            }
        }
        Ok(())
    }
    fn describe(&self) -> String {
        "disco".into()
    }
}

#[test]
fn disco_inteiro_com_particao() {
    let inner = card(FatKind::Fat32, 600 << 20, 4096);
    let mut mbr = vec![0u8; 512];
    mbr[446 + 4] = 0x0C;
    mbr[446 + 8..446 + 12].copy_from_slice(&((START / 512) as u32).to_le_bytes());
    mbr[446 + 12..446 + 16].copy_from_slice(&((inner.len() / 512) as u32).to_le_bytes());
    mbr[510] = 0x55;
    mbr[511] = 0xAA;
    let (loc, a) = run(Box::new(Disk { mbr, inner }));
    assert_eq!(a.parts.len(), 1);
    let it = a
        .items
        .iter()
        .find(|i| i.name == "Foto da praia.jpg")
        .unwrap();
    assert_eq!(it.condition, Condition::Excellent);
    assert!(a.tree.path(it.node, "").contains("Partição 1"));
    assert!(a.parts.iter().all(|p| p.label == "CARTAO"));
    assert!(a.tree.path(it.node, "").contains(": CARTAO ("));
    let (data, _) = a.reader(loc.source()).head(it, 60_000).unwrap();
    assert_eq!(data, jpeg(50_000));
}

#[test]
fn fonte_sem_formato_fica_para_a_busca_profunda() {
    let (_, a) = run(Box::new(lazaro_core::MemSource::new(
        vec![7u8; 1 << 20],
        512,
        "raw",
    )));
    assert!(a.source_is_unknown() && a.items.is_empty());
    assert_eq!(a.report.free_bytes, 1 << 20);
    assert!(!a.report.notes.is_empty());
}
