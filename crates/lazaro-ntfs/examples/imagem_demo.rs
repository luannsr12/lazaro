//! Grava uma imagem NTFS sintética com vários casos de recuperação, para testar o shell e a
//! interface sem tocar em nenhum disco real.
//!
//! `cargo run -p lazaro-ntfs --features testvol --example imagem_demo -- <arquivo.img>`

use lazaro_core::FileRef;
use lazaro_ntfs::record::{FLAG_DIRECTORY, FLAG_IN_USE};
use lazaro_ntfs::recycle::build_v2;
use lazaro_ntfs::testvol::{CS, RecordBuilder, VolBuilder, pattern, root, when};

const DELETED: u16 = 0;

fn with_magic(lcn: u64, magic: &[u8]) -> Vec<u8> {
    let mut c = pattern(lcn);
    if let Some(head) = c.get_mut(..magic.len()) {
        head.copy_from_slice(magic);
    }
    c
}

fn main() {
    let Some(out) = std::env::args().nth(1) else {
        eprintln!("uso: imagem_demo <arquivo.img>");
        std::process::exit(2);
    };
    let jpg = [0xFF, 0xD8, 0xFF, 0xE0];
    let png = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    let mut v = VolBuilder::new(4096);

    let recycle = FileRef { record: 20, seq: 1 };
    let sid = FileRef { record: 21, seq: 1 };
    let docs = FileRef { record: 22, seq: 2 };
    let fotos = FileRef { record: 23, seq: 1 };
    let viagem = FileRef { record: 24, seq: 1 };

    // pastas vivas
    v.put(
        RecordBuilder::new(20, 1, FLAG_IN_USE | FLAG_DIRECTORY).file_name(root(), "$Recycle.Bin"),
    );
    v.put(RecordBuilder::new(21, 1, FLAG_IN_USE | FLAG_DIRECTORY).file_name(recycle, "S-1-5-21-1"));
    v.put(RecordBuilder::new(22, 2, FLAG_IN_USE | FLAG_DIRECTORY).file_name(root(), "Documentos"));
    v.put(RecordBuilder::new(23, 1, FLAG_IN_USE | FLAG_DIRECTORY).file_name(root(), "Fotos"));
    // pasta apagada "Viagem" dentro de Fotos, com dois arquivos
    v.put(
        RecordBuilder::new(24, 2, FLAG_DIRECTORY)
            .std_info(when())
            .file_name(fotos, "Viagem"),
    );
    v.write(300, &with_magic(300, &jpg));
    v.write(301, &pattern(301));
    v.write(302, &pattern(302));
    v.put(
        RecordBuilder::new(25, 2, DELETED)
            .std_info(when())
            .file_name(viagem, "praia.jpg")
            .data_runs(&[(Some(300), 3)], 3 * CS as u64 - 100),
    );
    v.write(320, &with_magic(320, &png));
    v.put(
        RecordBuilder::new(26, 2, DELETED)
            .std_info(when())
            .file_name(viagem, "mapa.png")
            .data_runs(&[(Some(320), 1)], CS as u64 - 7),
    );

    // 30: foto apagada na raiz, livre e com dados
    v.write(100, &with_magic(100, &jpg));
    v.write(101, &pattern(101));
    v.put(
        RecordBuilder::new(30, 2, DELETED)
            .std_info(when())
            .file_name(root(), "foto.jpg")
            .data_runs(&[(Some(100), 2)], 2 * CS as u64 - 10),
    );
    // 31: texto residente em Documentos
    v.put(
        RecordBuilder::new(31, 2, DELETED)
            .std_info(when())
            .file_name(docs, "nota.txt")
            .resident_data("conteúdo da nota".as_bytes()),
    );
    // 32: JPEG cujos clusters o SSD zerou (TRIM)
    v.put(
        RecordBuilder::new(32, 2, DELETED)
            .std_info(when())
            .file_name(fotos, "zerado.jpg")
            .data_runs(&[(Some(400), 1)], CS as u64),
    );
    // 33: sobrescrito pelo arquivo vivo 40
    v.fill(200, 1);
    v.alloc(200, 1);
    v.put(
        RecordBuilder::new(33, 2, DELETED)
            .std_info(when())
            .file_name(root(), "velho.bin")
            .data_runs(&[(Some(200), 1)], CS as u64),
    );
    v.put(
        RecordBuilder::new(40, 1, FLAG_IN_USE)
            .file_name(root(), "novo.bin")
            .data_runs(&[(Some(200), 1)], CS as u64),
    );
    // 34: relatório parcialmente reutilizado (1 de 2 clusters é do vivo 41)
    v.write(500, &with_magic(500, b"PK\x03\x04"));
    v.fill(501, 1);
    v.alloc(501, 1);
    v.put(
        RecordBuilder::new(34, 2, DELETED)
            .std_info(when())
            .file_name(docs, "relatorio.docx")
            .data_runs(&[(Some(500), 2)], 2 * CS as u64 - 300),
    );
    v.put(
        RecordBuilder::new(41, 1, FLAG_IN_USE)
            .file_name(docs, "planilha.xlsx")
            .data_runs(&[(Some(501), 1)], CS as u64),
    );
    // 35: órfão (a pasta de origem, registro 50, foi reutilizada)
    v.put(RecordBuilder::new(50, 7, FLAG_IN_USE | FLAG_DIRECTORY).file_name(root(), "Outra"));
    v.write(600, &with_magic(600, &jpg));
    v.put(
        RecordBuilder::new(35, 2, DELETED)
            .std_info(when())
            .file_name(FileRef { record: 50, seq: 3 }, "IMG_0001.jpg")
            .data_runs(&[(Some(600), 1)], CS as u64),
    );
    // 45 + 46: item da Lixeira esvaziada
    let info = build_v2(r"C:\Users\voce\Pictures\aniversario.jpg", CS as u64, when());
    v.put(
        RecordBuilder::new(45, 2, DELETED)
            .file_name(sid, "$IAB12CD.jpg")
            .resident_data(&info),
    );
    v.write(950, &with_magic(950, &jpg));
    v.put(
        RecordBuilder::new(46, 2, DELETED)
            .std_info(when())
            .file_name(sid, "$RAB12CD.jpg")
            .data_runs(&[(Some(950), 1)], CS as u64),
    );

    let bytes = v.into_bytes();
    if let Err(e) = std::fs::write(&out, &bytes) {
        eprintln!("não foi possível gravar {out}: {e}");
        std::process::exit(1);
    }
    println!("{out}: {} bytes", bytes.len());
}
