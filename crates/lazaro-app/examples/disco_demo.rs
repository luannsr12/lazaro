//! Cria um disco NTFS de demonstração a partir de arquivos reais, todos "apagados".
//!
//! `cargo run -p lazaro-app --example disco_demo -- PASTA_COM_ARQUIVOS SAIDA.img`
//!
//! Serve para experimentar a janela e o comando sem tocar em nenhum disco de verdade. Inclui
//! um vídeo de 3 GB cujo conteúdo o SSD já zerou, arquivos sobrescritos e fotos sem registro
//! (só a análise profunda acha).

use lazaro_core::FileRef;
use lazaro_ntfs::testvol::{CS, RecordBuilder, VolBuilder, root, when};

const DIR: u16 = 2;
const USED: u16 = 1;

fn at(record: u64, seq: u16) -> FileRef {
    FileRef { record, seq }
}

fn main() -> std::io::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [from, to] = args.as_slice() else {
        eprintln!("uso: disco_demo PASTA SAIDA.img");
        std::process::exit(2);
    };
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    for e in std::fs::read_dir(from)? {
        let e = e?;
        let name = e.file_name().to_string_lossy().into_owned();
        files.push((name, std::fs::read(e.path())?));
    }
    files.sort();

    let mut v = VolBuilder::new(16_000);
    let rec = |no, seq, flags| RecordBuilder::new(no, seq, flags).std_info(when());
    v.put(rec(20, 1, USED | DIR).file_name(root(), "Usuários"));
    v.put(rec(21, 1, USED | DIR).file_name(at(20, 1), "Ana"));
    v.put(rec(22, 1, USED | DIR).file_name(at(21, 1), "Documentos"));
    v.put(rec(23, 1, USED | DIR).file_name(at(21, 1), "Imagens"));
    v.put(rec(24, 2, DIR).file_name(at(23, 1), "Férias na praia"));
    let (docs, pics, trip) = (at(22, 1), at(23, 1), at(24, 1));

    let mut lcn = 400u64;
    let mut no = 30u64;
    for (name, data) in &files {
        let n = (data.len() as u64).div_ceil(CS as u64);
        if n > 0 && lcn + n < 15_000 {
            v.write(lcn, data);
        }
        // fotos da câmera: só o conteúdo ficou no disco, sem registro
        if name.starts_with("IMG_") && name > &"IMG_2004.jpg".to_string() {
            lcn += n + 3;
            continue;
        }
        let parent = if name.starts_with("praia") || name.starts_with("IMG_") {
            trip
        } else if [".png", ".bmp", ".gif"].iter().any(|e| name.ends_with(e)) {
            pics
        } else {
            docs
        };
        let r = rec(no, 2, 0).file_name(parent, name);
        v.put(if data.len() < 400 {
            r.resident_data(data)
        } else {
            r.data_runs(&[(Some(lcn), n)], data.len() as u64)
        });
        no += 1;
        lcn += n + 3;
    }
    // grande demais para o disco: o mapa aponta para clusters que o SSD já zerou
    v.put(
        rec(no, 2, 0)
            .file_name(docs, "Casamento completo.mp4")
            .data_runs(&[(Some(15_100), 800)], 800 * CS as u64),
    );
    v.put(
        rec(no + 1, 2, 0)
            .file_name(docs, "planilha antiga.xlsx")
            .data_runs(&[(Some(350), 4)], 4 * CS as u64 - 90),
    );
    v.alloc(350, 4);
    v.put(
        rec(no + 2, 2, 0)
            .file_name(docs, "rascunho.txt")
            .resident_data(b""),
    );
    std::fs::write(to, v.into_bytes())?;
    println!("{to}: {} arquivos, {} registros", files.len(), no + 3);
    Ok(())
}
