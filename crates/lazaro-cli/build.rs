//! Embute no executável o ícone e a versão.

include!("../../recursos/recursos.rs");

fn main() {
    link_resources(
        "lazaro.exe",
        "Lázaro: recuperação de arquivos (linha de comando)",
    );
}
