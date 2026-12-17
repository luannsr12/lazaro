//! Lázaro com janela. Win32 nativo, sem dependências externas.
//!
//! `lazaro-gui [--abrir C:|IMAGEM] [--profunda] [--tema claro|escuro]`
//!
//! Com `--abrir`, já começa analisando. O tema, se não for dado, é o do Windows.

#![cfg_attr(not(test), windows_subsystem = "windows")]
#![cfg_attr(
    not(test),
    deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)
)]

#[cfg(windows)]
mod buttons;
#[cfg(windows)]
mod com;
#[cfg(windows)]
mod details;
#[cfg(windows)]
mod ffi;
#[cfg(windows)]
mod frame;
#[cfg(windows)]
mod gfx;
#[cfg(windows)]
mod home;
#[cfg(windows)]
mod icons;
#[cfg(windows)]
mod jobs;
#[cfg(windows)]
mod list;
#[cfg(windows)]
mod saving;
#[cfg(windows)]
mod side;
#[cfg(windows)]
mod state;

#[cfg(windows)]
fn main() {
    let mut open = None;
    let mut deep = false;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--abrir" => open = args.next(),
            "--profunda" => deep = true,
            "--tema" => gfx::force_theme(args.next().as_deref() != Some("claro")),
            _ => {}
        }
    }
    frame::run(open, deep);
}

#[cfg(not(windows))]
fn main() {
    eprintln!("A janela do Lázaro só existe no Windows. Use o comando `lazaro`.");
}
