//! O executável `lazaro` de ponta a ponta: imagem NTFS sintética → lista → recuperação só do
//! que foi pedido. Confere também que a imagem de origem não muda.

use std::path::{Path, PathBuf};
use std::process::Command;

use lazaro_core::FileRef;
use lazaro_ntfs::record::{FLAG_DIRECTORY, FLAG_IN_USE};
use lazaro_ntfs::testvol::{CS, RecordBuilder, VolBuilder, pattern, root, when};

fn tmpdir(tag: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let d = std::env::temp_dir().join(format!("lazaro-e2e-{tag}-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn image() -> (Vec<u8>, Vec<u8>) {
    let mut v = VolBuilder::new(2048);
    let docs = FileRef { record: 22, seq: 2 };
    v.put(RecordBuilder::new(22, 2, FLAG_IN_USE | FLAG_DIRECTORY).file_name(root(), "Docs"));

    // 30: JPEG apagado, clusters livres e com dados
    let mut c0 = pattern(100);
    c0[..4].copy_from_slice(&[0xFF, 0xD8, 0xFF, 0xE0]);
    let c1 = pattern(101);
    v.write(100, &c0);
    v.write(101, &c1);
    let size30 = 2 * CS - 10;
    v.put(
        RecordBuilder::new(30, 2, 0)
            .std_info(when())
            .file_name(root(), "foto.jpg")
            .data_runs(&[(Some(100), 2)], size30 as u64),
    );
    // 31: texto residente dentro de Docs
    v.put(
        RecordBuilder::new(31, 2, 0)
            .std_info(when())
            .file_name(docs, "nota.txt")
            .resident_data("conteúdo da nota".as_bytes()),
    );
    // 32: JPEG cujos clusters foram zerados (TRIM)
    v.put(
        RecordBuilder::new(32, 2, 0)
            .file_name(root(), "zerado.jpg")
            .data_runs(&[(Some(400), 1)], CS as u64),
    );
    let mut want = c0;
    want.extend(c1);
    want.truncate(size30);
    (v.into_bytes(), want)
}

fn lazaro(args: &[&str]) -> (bool, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_lazaro"))
        .args(args)
        .output()
        .unwrap();
    let text = [o.stdout, o.stderr].concat();
    (
        o.status.success(),
        String::from_utf8_lossy(&text).into_owned(),
    )
}

fn files(d: &Path) -> Vec<String> {
    let Ok(r) = std::fs::read_dir(d) else {
        return Vec::new();
    };
    r.map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect()
}

#[test]
fn lista_e_recupera_so_o_pedido() {
    let d = tmpdir("cli");
    let (img, want) = image();
    let path = d.join("disco.img");
    std::fs::write(&path, &img).unwrap();
    let src = path.to_str().unwrap();
    let out = d.join("saida");
    let dest = out.to_str().unwrap();

    let (ok, text) = lazaro(&["analisar", src]);
    assert!(ok, "{text}");
    assert!(
        text.contains("foto.jpg") && text.contains("nota.txt"),
        "{text}"
    );
    assert!(
        !text.contains("zerado.jpg"),
        "sem conteúdo não entra na lista: {text}"
    );
    let (_, text) = lazaro(&["analisar", src, "--perdidos"]);
    assert!(
        text.contains("zerado.jpg") && text.contains("Zerado"),
        "{text}"
    );
    let (_, text) = lazaro(&["ver", src, "--id", "p0-m30"]);
    assert!(
        text.contains("Ótima") && text.contains("Dimensões") || text.contains("Posição"),
        "{text}"
    );

    // sem dizer o quê, nada é recuperado
    let (ok, _) = lazaro(&["recuperar", src, "--para", dest, "--sim"]);
    assert!(!ok && files(&out).is_empty());
    // sem confirmação possível, também não
    let (ok, _) = lazaro(&["recuperar", src, "--para", dest, "--id", "p0-m30"]);
    assert!(!ok && files(&out).is_empty());

    let (ok, text) = lazaro(&["recuperar", src, "--para", dest, "--id", "p0-m30", "--sim"]);
    assert!(ok, "{text}");
    assert_eq!(files(&out), vec!["foto.jpg"]);
    assert_eq!(std::fs::read(out.join("foto.jpg")).unwrap(), want);

    let (ok, text) = lazaro(&[
        "recuperar",
        src,
        "--para",
        dest,
        "--id",
        "p0-m30,p0-m31,p0-m32",
        "--sim",
    ]);
    assert!(ok && text.contains("2 de 2"), "{text}");
    assert!(files(&out).contains(&"Arquivos recuperados.zip".to_string()));

    assert_eq!(
        std::fs::read(&path).unwrap(),
        img,
        "a origem não pode mudar"
    );
    std::fs::remove_dir_all(&d).unwrap();
}
