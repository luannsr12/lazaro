//! Ícones do próprio Windows para arquivos, pastas e unidades.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ptr::null_mut;

use lazaro_app::Kind;
use lazaro_io::{Device, DeviceRole, DriveKind};

use crate::ffi::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Size {
    Small,
    /// 48 px a 100%.
    Extra,
}

thread_local! {
    static LISTS: RefCell<HashMap<Size, HANDLE>> = RefCell::new(HashMap::new());
    static INDEX: RefCell<HashMap<String, i32>> = RefCell::new(HashMap::new());
    static STOCK: RefCell<HashMap<u32, usize>> = RefCell::new(HashMap::new());
}

/// Lista de imagens do sistema (não deve ser destruída).
pub fn list(size: Size) -> HANDLE {
    const IID_IIMAGELIST: GUID = GUID(
        0x46eb5926,
        0x582e,
        0x4017,
        [0x9f, 0xdf, 0xe8, 0x99, 0x8d, 0xaa, 0x09, 0x50],
    );
    LISTS.with(|l| {
        *l.borrow_mut().entry(size).or_insert_with(|| {
            let n = match size {
                Size::Small => 1,
                Size::Extra => 2,
            };
            let mut h = null_mut();
            // SAFETY: GUID e ponteiro de saída válidos.
            unsafe {
                SHGetImageList(n, &IID_IIMAGELIST, &mut h);
            }
            h
        })
    })
}

pub fn list_size(size: Size) -> i32 {
    let (mut w, mut h) = (0, 0);
    // SAFETY: ponteiros de saída válidos.
    unsafe {
        ImageList_GetIconSize(list(size), &mut w, &mut h);
    }
    w
}

fn index(name: &str, attributes: u32) -> i32 {
    if let Some(i) = INDEX.with(|m| m.borrow().get(name).copied()) {
        return i;
    }
    let w = wide(name);
    // SAFETY: com SHGFI_USEFILEATTRIBUTES o arquivo não precisa existir nem é lido.
    let i = unsafe {
        let mut fi: SHFILEINFOW = std::mem::zeroed();
        SHGetFileInfoW(
            w.as_ptr(),
            attributes,
            &mut fi,
            size_of::<SHFILEINFOW>() as u32,
            SHGFI_SYSICONINDEX | SHGFI_USEFILEATTRIBUTES,
        );
        fi.iIcon
    };
    INDEX.with(|m| m.borrow_mut().insert(name.to_string(), i));
    i
}

pub fn of_ext(ext: &str) -> i32 {
    if ext.is_empty() {
        index("arquivo", FILE_ATTRIBUTE_NORMAL)
    } else {
        index(&format!("x.{ext}"), FILE_ATTRIBUTE_NORMAL)
    }
}

pub fn folder() -> i32 {
    index("pasta", FILE_ATTRIBUTE_DIRECTORY)
}

/// Ícone do sistema (`SHSTOCKICONID`).
fn stock(id: u32) -> (HANDLE, i32) {
    const SHGSI_SYSICONINDEX: u32 = 0x4000;
    // SAFETY: estrutura com o tamanho preenchido.
    unsafe {
        let mut s: SHSTOCKICONINFO = std::mem::zeroed();
        s.cbSize = size_of::<SHSTOCKICONINFO>() as u32;
        SHGetStockIconInfo(id, SHGSI_ICON | SHGSI_SYSICONINDEX, &mut s);
        (s.hIcon, s.iSysImageIndex)
    }
}

const SIID_DRIVEREMOVE: u32 = 7;
const SIID_DRIVEFIXED: u32 = 8;

/// Índice do ícone de disco nas listas do sistema.
pub fn drive_index() -> i32 {
    stock(SIID_DRIVEFIXED).1
}

/// Ícone grande para o cartão de uma unidade.
pub fn drive(d: &Device) -> usize {
    const SIID_DRIVECD: u32 = 11;
    const SIID_RECENTFILES: u32 = 98;
    let id = match (d.role, d.kind) {
        (DeviceRole::Shadow(_), _) => SIID_RECENTFILES,
        (_, DriveKind::CdRom) => SIID_DRIVECD,
        (_, DriveKind::Removable) => SIID_DRIVEREMOVE,
        _ => SIID_DRIVEFIXED,
    };
    STOCK.with(|s| {
        *s.borrow_mut().entry(id).or_insert_with(|| {
            let (h, i) = stock(id);
            // prefere a versão de 48 px, mais nítida
            const ILD_TRANSPARENT: u32 = 1;
            // SAFETY: lista do sistema e índice informado por ele.
            let big = unsafe { ImageList_GetIcon(list(Size::Extra), i, ILD_TRANSPARENT) };
            if big.is_null() {
                h as usize
            } else {
                big as usize
            }
        })
    })
}

#[link(name = "comctl32")]
unsafe extern "system" {
    fn ImageList_GetIcon(l: HANDLE, i: i32, f: u32) -> HANDLE;
}

/// Extensão que representa um tipo.
pub fn of_kind(k: Kind) -> i32 {
    of_ext(match k {
        Kind::Image => "jpg",
        Kind::Video => "mp4",
        Kind::Audio => "mp3",
        Kind::Document => "txt",
        Kind::Archive => "zip",
        Kind::Program => "exe",
        Kind::Other => "",
    })
}
