//! Cria um disco de demonstração com duas partições, exFAT (câmera) e FAT32 (pendrive), a
//! partir de arquivos reais, todos apagados.
//!
//! `cargo run -p lazaro-app --example cartao_demo -- PASTA_COM_ARQUIVOS SAIDA.img`

use lazaro_core::BlockSource;
use lazaro_fat::FatKind;
use lazaro_fat::testvol::{SparseSource, VolumeBuilder};

const EXFAT_AT: u64 = 1 << 20;
const EXFAT_LEN: u64 = 24 << 20;
const FAT32_AT: u64 = EXFAT_AT + EXFAT_LEN;
const FAT32_LEN: u64 = 40 << 20;

fn entry(kind: u8, start: u64, len: u64) -> [u8; 16] {
    let mut e = [0u8; 16];
    e[4] = kind;
    e[8..12].copy_from_slice(&((start / 512) as u32).to_le_bytes());
    e[12..16].copy_from_slice(&((len / 512) as u32).to_le_bytes());
    e
}

fn main() -> std::io::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [from, to] = args.as_slice() else {
        eprintln!("uso: cartao_demo PASTA SAIDA.img");
        std::process::exit(2);
    };
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    for e in std::fs::read_dir(from)? {
        let e = e?;
        let name = e.file_name().to_string_lossy().into_owned();
        files.push((name, std::fs::read(e.path())?));
    }
    files.sort();

    let mut cam = VolumeBuilder::new(FatKind::ExFat, EXFAT_LEN, 512, 4096);
    cam.set_label("CAMERA");
    let root = cam.root();
    let dcim = cam.mkdir(root, "DCIM");
    let trip = cam.mkdir(dcim, "100CANON");
    let mut gone = Vec::new();
    for (name, data) in files.iter().filter(|(n, _)| n.ends_with(".jpg")) {
        gone.push(cam.write_file(trip, name, data));
    }
    for f in gone {
        cam.delete(f);
    }

    let mut pen = VolumeBuilder::new(FatKind::Fat32, FAT32_LEN, 512, 512);
    pen.set_label("PENDRIVE");
    let root = pen.root();
    let work = pen.mkdir(root, "Trabalho");
    for (name, data) in files.iter().filter(|(n, _)| !n.ends_with(".jpg")) {
        pen.write_file(work, name, data);
    }
    // a pasta inteira foi apagada
    pen.delete(work);

    let mut disk = SparseSource::new(FAT32_AT + FAT32_LEN, 512, "disco");
    let mut mbr = vec![0u8; 512];
    mbr[446..462].copy_from_slice(&entry(7, EXFAT_AT, EXFAT_LEN));
    mbr[462..478].copy_from_slice(&entry(0x0C, FAT32_AT, FAT32_LEN));
    mbr[510..].copy_from_slice(&[0x55, 0xAA]);
    disk.write(0, &mbr);
    for (at, part) in [(EXFAT_AT, cam.finish()), (FAT32_AT, pen.finish())] {
        let mut pos = 0;
        while pos < part.len() {
            let n = (part.len() - pos).min(1 << 20) as usize;
            let chunk = part.read_vec(pos, n);
            if chunk.iter().any(|&b| b != 0) {
                disk.write(at + pos, &chunk);
            }
            pos += n as u64;
        }
    }
    disk.save(to.as_ref())?;
    println!("{to}: {} arquivos apagados em duas partições", files.len());
    Ok(())
}
