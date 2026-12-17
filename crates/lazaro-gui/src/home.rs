//! Tela inicial: escolher a unidade e o tipo de análise.

use std::cell::{Cell, RefCell};

use lazaro_app::fmt;
use lazaro_app::location::device_title;
use lazaro_io::{Device, DeviceRole};

use crate::buttons::{self, Card, Style};
use crate::ffi::*;
use crate::gfx::{Align, Canvas, Color, Font, glyph, paint, pal, px, theme_control};
use crate::icons;
use crate::state::{edit, read, wins};

pub const CLASS: &str = "LazaroInicio";
/// Identificador do primeiro cartão.
pub const ID_DRIVE: usize = 1000;

thread_local! {
    static CARDS: RefCell<Vec<usize>> = const { RefCell::new(Vec::new()) };
    static WIDTH: Cell<i32> = const { Cell::new(0) };
    static SCROLL: Cell<(i32, i32)> = const { Cell::new((0, 0)) };
    /// Títulos dos grupos: (y, texto).
    static HEADS: RefCell<Vec<(i32, &'static str)>> = const { RefCell::new(Vec::new()) };
}

fn background() -> Color {
    pal().bg
}

/// Grupo em que a unidade aparece (e a ordem dele).
pub fn group_of(d: &Device) -> usize {
    match d.role {
        DeviceRole::Volume(_) => 0,
        DeviceRole::Shadow(_) => 1,
        _ => 2,
    }
}

const GROUPS: [&str; 3] = [
    "Unidades",
    "Cópias de sombra (versões anteriores guardadas pelo Windows)",
    "Discos inteiros e partições sem letra (para partições perdidas ou formatadas)",
];

fn card(d: &Device) -> Card {
    let media = match (d.seek_penalty, d.bus) {
        (Some(false), _) => "SSD",
        (Some(true), _) => "HD",
        (None, "USB") => "USB",
        _ => "",
    };
    let bus = if d.bus == "USB" && media != "USB" {
        "USB"
    } else {
        ""
    };
    let mut detail: Vec<&str> = [d.filesystem.as_str(), media, bus]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect();
    if d.filesystem.is_empty() && matches!(d.role, DeviceRole::Volume(_)) {
        detail.insert(0, "sem formato reconhecido");
    }
    let used = match (d.total_bytes, d.free_bytes) {
        (Some(t), Some(f)) if t > 0 => Some(1.0 - f as f32 / t as f32),
        _ => None,
    };
    let free = match (d.total_bytes, d.free_bytes) {
        (Some(t), Some(f)) => format!("{} livres de {}", fmt::size(f), fmt::size(t)),
        (Some(t), None) => fmt::size(t),
        _ => String::new(),
    };
    Card {
        icon: icons::drive(d),
        detail: detail.join(" · "),
        free,
        used,
    }
}

/// Refaz os cartões depois de listar as unidades.
pub fn rebuild() {
    let panel = wins().panel;
    for h in CARDS.with(|c| std::mem::take(&mut *c.borrow_mut())) {
        // SAFETY: janelas criadas por nós nesta thread.
        unsafe {
            DestroyWindow(h as HWND);
        }
    }
    edit(|s| {
        if s.chosen.is_some_and(|i| i >= s.devices.len()) {
            s.chosen = None;
        }
    });
    let devices = read(|s| s.devices.clone());
    let cards: Vec<usize> = devices
        .iter()
        .enumerate()
        .map(|(i, d)| {
            let h = buttons::make(
                panel,
                ID_DRIVE + i,
                Style::Drive(card(d)),
                "",
                &device_title(d),
                background,
            );
            h as usize
        })
        .collect();
    CARDS.with(|c| *c.borrow_mut() = cards.clone());
    layout();
    for h in cards {
        show(h as HWND, true);
    }
    mark();
}

/// Acende a escolha atual.
pub fn mark() {
    let (chosen, deep) = read(|s| (s.chosen, s.deep_wanted));
    let cards = CARDS.with(|c| c.borrow().clone());
    for (i, h) in cards.iter().enumerate() {
        buttons::set_on(*h as HWND, chosen == Some(i));
    }
    let w = wins();
    buttons::set_on(w.quick, !deep);
    buttons::set_on(w.deep_mode, deep);
    let title = read(|s| chosen.and_then(|i| s.devices.get(i)).map(device_title));
    let admin = title.is_some() && !is_elevated();
    buttons::set_glyph(w.go, if admin { glyph::SHIELD } else { "" });
    buttons::set(
        w.go,
        &title.map_or("Escolha uma unidade".into(), |t| format!("Analisar {t}")),
        false,
    );
    enable(w.go, chosen.is_some());
}

pub fn layout() {
    let panel = wins().panel;
    let r = client_rect(panel);
    let cards = CARDS.with(|c| c.borrow().clone());
    let groups: Vec<usize> = read(|s| s.devices.iter().map(group_of).collect());
    let (gap, min) = (px(12), px(290));
    let width = r.w() - px(4);
    let cols = ((width + gap) / (min + gap)).clamp(1, 4);
    let cw = (width - gap * (cols - 1)) / cols;
    let ch = px(88);
    let mut heads = Vec::new();
    let mut y = 0;
    let mut col = 0;
    let mut last = None;
    let mut places = Vec::new();
    for g in &groups {
        if last != Some(*g) {
            if last.is_some() {
                y += if col > 0 { ch + gap } else { 0 } + px(10);
            }
            heads.push((y, GROUPS.get(*g).copied().unwrap_or("")));
            y += px(30);
            col = 0;
            last = Some(*g);
        } else if col == cols {
            col = 0;
            y += ch + gap;
        }
        places.push(RECT::at(px(2) + col * (cw + gap), y, cw, ch));
        col += 1;
    }
    let total = y + ch + px(8);
    HEADS.with(|h| *h.borrow_mut() = heads);
    let pos = SCROLL.with(Cell::get).0.clamp(0, (total - r.h()).max(0));
    SCROLL.with(|s| s.set((pos, total)));
    for (h, p) in cards.iter().zip(places) {
        place(*h as HWND, p.moved(0, -pos));
    }
    let si = SCROLLINFO {
        cbSize: size_of::<SCROLLINFO>() as u32,
        fMask: SIF_ALL,
        nMin: 0,
        nMax: total.max(1) - 1,
        nPage: r.h().max(0) as u32,
        nPos: pos,
        nTrackPos: 0,
    };
    // SAFETY: estrutura válida.
    unsafe {
        SetScrollInfo(panel, SB_VERT, &si, 1);
    }
    invalidate(panel);
}

fn scroll_to(pos: i32) {
    let (old, total) = SCROLL.with(Cell::get);
    let view = client_rect(wins().panel).h();
    let pos = pos.clamp(0, (total - view).max(0));
    if pos != old {
        SCROLL.with(|s| s.set((pos, total)));
        layout();
    }
}

pub fn restyle() {
    theme_control(wins().panel);
}

fn draw(c: &Canvas, r: RECT) {
    let p = pal();
    let pos = SCROLL.with(Cell::get).0;
    let heads = HEADS.with(|h| h.borrow().clone());
    for (y, t) in heads {
        let line = RECT::at(px(4), y - pos, r.w() - px(8), px(24));
        c.text(t, line, Font::Strong, p.text, Align::Left);
    }
    if read(|s| s.devices.is_empty()) {
        let t = if read(|s| s.listing) {
            "Procurando unidades…"
        } else {
            "Nenhuma unidade encontrada. Conecte um disco ou abra uma imagem."
        };
        c.text(t, r, Font::Body, p.dim, Align::Center);
    }
}

pub unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match m {
        WM_PAINT => {
            paint(h, |c, area| {
                c.fill(area, pal().bg);
                draw(c, client_rect(h));
            });
            0
        }
        WM_ERASEBKGND => 1,
        WM_SIZE => {
            // a barra de rolagem que aparece ou some muda a largura dos cartões
            let w = client_rect(h).w();
            if WIDTH.with(|c| c.replace(w)) != w {
                layout();
            }
            0
        }
        WM_DRAWITEM => {
            // SAFETY: em WM_DRAWITEM, `l` aponta para um DRAWITEMSTRUCT.
            buttons::draw(unsafe { &*(l as *const DRAWITEMSTRUCT) });
            1
        }
        WM_COMMAND => send(wins().main, m, w, l),
        WM_MOUSEWHEEL => {
            let d = ((w >> 16) & 0xFFFF) as i16 as i32;
            scroll_to(SCROLL.with(Cell::get).0 - d * px(80) / 120);
            0
        }
        WM_VSCROLL => {
            // SAFETY: estrutura com tamanho e máscara preenchidos.
            let track = unsafe {
                let mut si: SCROLLINFO = std::mem::zeroed();
                si.cbSize = size_of::<SCROLLINFO>() as u32;
                si.fMask = SIF_ALL;
                GetScrollInfo(h, SB_VERT, &mut si);
                si.nTrackPos
            };
            let pos = SCROLL.with(Cell::get).0;
            let page = client_rect(h).h() / 2;
            scroll_to(match w & 0xFFFF {
                0 => pos - px(40),
                1 => pos + px(40),
                2 => pos - page,
                3 => pos + page,
                4 | 5 => track,
                _ => pos,
            });
            0
        }
        // SAFETY: repassa a mensagem recebida.
        _ => unsafe { DefWindowProcW(h, m, w, l) },
    }
}
