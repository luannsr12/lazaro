// Incluído pelos build.rs: grava um arquivo .res com o ícone e as informações de versão e o
// passa ao linker. Dispensa o compilador de recursos (rc.exe).

fn pad4(v: &mut Vec<u8>) {
    while v.len() % 4 != 0 {
        v.push(0);
    }
}

fn utf16(s: &str) -> Vec<u8> {
    s.encode_utf16()
        .chain(Some(0))
        .flat_map(u16::to_le_bytes)
        .collect()
}

/// Um recurso no formato .res (tipo e nome numéricos).
fn resource(out: &mut Vec<u8>, kind: u16, name: u16, data: &[u8]) {
    pad4(out);
    out.extend((data.len() as u32).to_le_bytes());
    out.extend(32u32.to_le_bytes());
    for id in [kind, name] {
        out.extend(0xFFFFu16.to_le_bytes());
        out.extend(id.to_le_bytes());
    }
    out.extend(0u32.to_le_bytes()); // versão dos dados
    out.extend(0x1030u16.to_le_bytes()); // MOVEABLE | PURE | DISCARDABLE
    out.extend(0x0416u16.to_le_bytes()); // português do Brasil
    out.extend([0u8; 8]);
    out.extend(data);
    pad4(out);
}

/// Bloco de VERSIONINFO: tamanho, chave, valor e filhos.
fn block(key: &str, text: bool, value: &[u8], children: &[Vec<u8>]) -> Vec<u8> {
    let count = if text { value.len() / 2 } else { value.len() };
    let mut b = vec![0u8; 2];
    b.extend((count as u16).to_le_bytes());
    b.extend(u16::from(text).to_le_bytes());
    b.extend(utf16(key));
    pad4(&mut b);
    b.extend(value);
    for c in children {
        pad4(&mut b);
        b.extend(c);
    }
    let len = (b.len() as u16).to_le_bytes();
    b.splice(0..2, len);
    b
}

fn version_info(file: &str, about: &str) -> Vec<u8> {
    let v = std::env::var("CARGO_PKG_VERSION").unwrap_or_default();
    let n: Vec<u32> = v.split('.').filter_map(|p| p.parse().ok()).collect();
    let at = |i: usize| n.get(i).copied().unwrap_or(0);
    let (hi, lo) = (at(0) << 16 | at(1), at(2) << 16);
    let fixed: Vec<u8> = [
        0xFEEF_04BDu32, 0x1_0000, hi, lo, hi, lo, 0x3F, 0, 0x4_0004, 1, 0, 0, 0,
    ]
    .iter()
    .flat_map(|x| x.to_le_bytes())
    .collect();
    let strings: Vec<Vec<u8>> = [
        ("FileDescription", about),
        ("FileVersion", v.as_str()),
        ("InternalName", file),
        ("OriginalFilename", file),
        ("ProductName", "Lázaro"),
        ("ProductVersion", v.as_str()),
    ]
    .iter()
    .map(|(k, t)| block(k, true, &utf16(t), &[]))
    .collect();
    let table = block("041604B0", true, &[], &strings);
    let names = block("StringFileInfo", true, &[], &[table]);
    let lang = block("Translation", false, &[0x16, 0x04, 0xB0, 0x04], &[]);
    let vars = block("VarFileInfo", true, &[], &[lang]);
    block("VS_VERSION_INFO", false, &fixed, &[names, vars])
}

/// Recursos de ícone a partir do .ico: um por tamanho, mais o grupo de número 1.
fn icons(out: &mut Vec<u8>, ico: &[u8]) {
    let count = usize::from(u16::from_le_bytes([ico[4], ico[5]]));
    let mut group = ico[..6].to_vec();
    for i in 0..count {
        let e = &ico[6 + i * 16..22 + i * 16];
        let word = |p: usize| u32::from_le_bytes([e[p], e[p + 1], e[p + 2], e[p + 3]]) as usize;
        let (len, at) = (word(8), word(12));
        let id = i as u16 + 1;
        resource(out, 3, id, &ico[at..at + len]);
        group.extend(&e[..12]);
        group.extend(id.to_le_bytes());
    }
    resource(out, 14, 1, &group);
}

/// Gera e liga os recursos do executável `file`.
fn link_resources(file: &str, about: &str) {
    const ICO: &str = "../../recursos/lazaro.ico";
    println!("cargo:rerun-if-changed={ICO}");
    println!("cargo:rerun-if-changed=../../recursos/recursos.rs");
    println!("cargo:rerun-if-changed=build.rs");
    let windows = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows");
    let msvc = std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc");
    if !(windows && msvc) {
        return;
    }
    let mut out = Vec::new();
    out.extend(0u32.to_le_bytes());
    out.extend(32u32.to_le_bytes());
    out.extend([0xFF, 0xFF, 0, 0, 0xFF, 0xFF, 0, 0]);
    out.extend([0u8; 16]);
    icons(&mut out, &std::fs::read(ICO).expect("recursos/lazaro.ico"));
    resource(&mut out, 16, 1, &version_info(file, about));
    let dir = std::env::var("OUT_DIR").expect("OUT_DIR");
    let to = std::path::Path::new(&dir).join("lazaro.res");
    std::fs::write(&to, out).expect("gravar lazaro.res");
    println!("cargo:rustc-link-arg-bins={}", to.display());
}
