//! Embute no executável o ícone, a versão e o manifesto que ativa os Common Controls 6
//! (visual atual do Windows). O nível de execução continua `asInvoker`: a permissão de
//! administrador é pedida só quando o usuário manda analisar uma unidade.

include!("../../recursos/recursos.rs");

fn main() {
    link_resources("lazaro-gui.exe", "Lázaro: recuperação de arquivos");
    let msvc = std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc");
    if msvc {
        println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-bins=/MANIFESTDEPENDENCY:type='win32' \
             name='Microsoft.Windows.Common-Controls' version='6.0.0.0' \
             processorArchitecture='*' publicKeyToken='6595b64144ccf1df' language='*'"
        );
        println!("cargo:rustc-link-arg-bins=/MANIFESTUAC:level='asInvoker' uiAccess='false'");
    }
}
