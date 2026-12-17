//! Botões: controles BUTTON do Windows (teclado, foco e leitores de tela funcionam) com
//! desenho próprio.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ptr::null_mut;

use crate::ffi::*;
use crate::gfx::{Align, Canvas, Color, Font, buffered, glyph, measure, pal, px};

#[derive(Debug, Clone)]
pub enum Style {
    Primary,
    Normal,
    /// Só o símbolo; o texto vira dica e nome para leitores de tela.
    Icon,
    /// Filtro com seta; aceso quando está filtrando.
    Chip,
    Tab,
    Link,
    /// Opção grande com explicação.
    Choice {
        detail: String,
    },
    Drive(Card),
}

/// Cartão de unidade na tela inicial.
#[derive(Debug, Clone)]
pub struct Card {
    pub icon: usize,
    pub detail: String,
    pub free: String,
    /// Parte ocupada (0–1), se conhecida.
    pub used: Option<f32>,
}

#[derive(Debug, Clone)]
pub struct Look {
    pub style: Style,
    pub glyph: &'static str,
    pub text: String,
    pub on: bool,
    /// Cor do que está atrás do botão.
    pub behind: fn() -> Color,
}

thread_local! {
    static LOOKS: RefCell<HashMap<usize, Look>> = RefCell::new(HashMap::new());
    static HOT: Cell<usize> = const { Cell::new(0) };
    static TIPS: Cell<usize> = const { Cell::new(0) };
}

#[repr(C)]
#[allow(clippy::upper_case_acronyms)] // nome do Windows
struct TOOLINFOW {
    size: u32,
    flags: u32,
    hwnd: HWND,
    id: usize,
    rect: RECT,
    inst: HANDLE,
    text: *const u16,
    param: LPARAM,
    reserved: *mut std::ffi::c_void,
}

fn set_tip(h: HWND, text: &str, add: bool) {
    const TTS_ALWAYSTIP: u32 = 1;
    const TTS_NOPREFIX: u32 = 2;
    const WS_POPUP: u32 = 0x8000_0000;
    const TTF_IDISHWND: u32 = 1;
    const TTF_SUBCLASS: u32 = 0x10;
    const TTM_ADDTOOLW: u32 = 0x432;
    const TTM_UPDATETIPTEXTW: u32 = 0x439;
    let mut tips = TIPS.with(Cell::get) as HWND;
    if tips.is_null() {
        tips = create(
            0,
            "tooltips_class32",
            "",
            WS_POPUP | TTS_ALWAYSTIP | TTS_NOPREFIX,
            null_mut(),
            0,
        );
        TIPS.with(|t| t.set(tips as usize));
    }
    let w = wide(text);
    let ti = TOOLINFOW {
        size: size_of::<TOOLINFOW>() as u32,
        flags: TTF_IDISHWND | TTF_SUBCLASS,
        hwnd: h,
        id: h as usize,
        rect: RECT::default(),
        inst: null_mut(),
        text: w.as_ptr(),
        param: 0,
        reserved: null_mut(),
    };
    let m = if add {
        TTM_ADDTOOLW
    } else {
        TTM_UPDATETIPTEXTW
    };
    send(tips, m, 0, &raw const ti as LPARAM);
}

pub fn make(
    parent: HWND,
    id: usize,
    style: Style,
    glyph: &'static str,
    text: &str,
    behind: fn() -> Color,
) -> HWND {
    let h = create(
        0,
        "BUTTON",
        text,
        WS_CHILD | WS_TABSTOP | WS_CLIPSIBLINGS | BS_OWNERDRAW,
        parent,
        id,
    );
    let tip = matches!(style, Style::Icon);
    LOOKS.with(|l| {
        l.borrow_mut().insert(
            h as usize,
            Look {
                style,
                glyph,
                text: text.to_string(),
                on: false,
                behind,
            },
        )
    });
    // SAFETY: subclasse removida pelo próprio Windows quando a janela é destruída.
    unsafe {
        SetWindowSubclass(h, track, 1, 0);
    }
    if tip {
        set_tip(h, text, true);
    }
    h
}

/// Muda texto e estado; só redesenha se algo mudou.
pub fn set(h: HWND, text: &str, on: bool) {
    let (changed, text_changed, tip) = LOOKS.with(|l| {
        let mut l = l.borrow_mut();
        let Some(k) = l.get_mut(&(h as usize)) else {
            return (false, false, false);
        };
        let t = k.text != text;
        let c = t || k.on != on;
        if t {
            k.text = text.to_string();
        }
        k.on = on;
        (c, t, matches!(k.style, Style::Icon))
    });
    if text_changed {
        set_text(h, text);
        if tip {
            set_tip(h, text, false);
        }
    }
    if changed {
        invalidate(h);
    }
}

pub fn set_on(h: HWND, on: bool) {
    let text = LOOKS.with(|l| l.borrow().get(&(h as usize)).map(|k| k.text.clone()));
    if let Some(t) = text {
        set(h, &t, on);
    }
}

pub fn set_glyph(h: HWND, glyph: &'static str) {
    LOOKS.with(|l| {
        if let Some(k) = l.borrow_mut().get_mut(&(h as usize)) {
            k.glyph = glyph;
        }
    });
    invalidate(h);
}

/// Largura natural.
pub fn width(h: HWND) -> i32 {
    let Some(k) = LOOKS.with(|l| l.borrow().get(&(h as usize)).cloned()) else {
        return 0;
    };
    let (f, pad, arrow) = match k.style {
        Style::Icon => return px(36),
        Style::Primary => (Font::Strong, 18, 0),
        Style::Chip => (Font::Body, 12, 16),
        Style::Link => (Font::Body, 4, 0),
        _ => (Font::Body, 14, 0),
    };
    let text = measure(h, |c| c.text_width(&k.text, f));
    let g = if k.glyph.is_empty() { 0 } else { px(24) };
    text + g + px(pad) * 2 + px(arrow)
}

unsafe extern "system" fn track(
    h: HWND,
    m: u32,
    w: WPARAM,
    l: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    // SAFETY: repassa a mensagem recebida.
    let pass = || unsafe { DefSubclassProc(h, m, w, l) };
    shield(|| react(h, m, w, l).unwrap_or_else(pass), pass)
}

/// `None` = seguir com o tratamento padrão do botão.
fn react(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> Option<LRESULT> {
    match m {
        WM_MOUSEMOVE if HOT.with(Cell::get) != h as usize => {
            HOT.with(|c| c.set(h as usize));
            let mut t = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: h,
                dwHoverTime: 0,
            };
            // SAFETY: estrutura válida.
            unsafe {
                TrackMouseEvent(&mut t);
            }
            invalidate(h);
        }
        WM_MOUSELEAVE => {
            if HOT.with(Cell::get) == h as usize {
                HOT.with(|c| c.set(0));
            }
            invalidate(h);
        }
        WM_GETDLGCODE => {
            // Enter aciona o botão com foco
            const DLGC_WANTALLKEYS: LRESULT = 4;
            // SAFETY: se houver mensagem, `l` aponta para uma MSG válida.
            let key = unsafe { (l as *const MSG).as_ref() }.map(|m| m.wParam);
            if key == Some(VK_RETURN) {
                return Some(DLGC_WANTALLKEYS);
            }
        }
        WM_KEYDOWN if w == VK_RETURN => {
            const BM_CLICK: u32 = 0xF5;
            send(h, BM_CLICK, 0, 0);
            return Some(0);
        }
        WM_ERASEBKGND => return Some(1),
        WM_NCDESTROY => {
            LOOKS.with(|k| k.borrow_mut().remove(&(h as usize)));
        }
        _ => {}
    }
    None
}

/// Responde a WM_DRAWITEM.
pub fn draw(d: &DRAWITEMSTRUCT) {
    let Some(k) = LOOKS.with(|l| l.borrow().get(&(d.hwndItem as usize)).cloned()) else {
        return;
    };
    let hot = HOT.with(Cell::get) == d.hwndItem as usize;
    let state = State {
        hot,
        down: d.itemState & ODS_SELECTED != 0,
        off: d.itemState & ODS_DISABLED != 0,
        focus: d.itemState & ODS_FOCUS != 0 && d.itemState & ODS_NOFOCUSRECT == 0,
    };
    buffered(d.hDC, d.rcItem, |c| {
        c.fill(d.rcItem, (k.behind)());
        face(c, d.rcItem, &k, state);
    });
}

#[derive(Clone, Copy)]
struct State {
    hot: bool,
    down: bool,
    off: bool,
    focus: bool,
}

fn face(c: &Canvas, r: RECT, k: &Look, s: State) {
    let p = pal();
    let radius = px(6);
    let hover = |base: Option<Color>| {
        if s.off {
            base
        } else if s.down {
            Some(p.press)
        } else if s.hot {
            Some(p.hover)
        } else {
            base
        }
    };
    let ink = if s.off { p.off } else { p.text };
    match &k.style {
        Style::Primary => {
            let (fill, text) = if s.off {
                (p.card, p.off)
            } else if s.hot || s.down {
                (p.accent_hover, p.on_accent)
            } else {
                (p.accent, p.on_accent)
            };
            c.round(r, radius, Some(fill), None);
            label(c, r, k, Font::Strong, text, text, true);
        }
        Style::Normal => {
            c.round(r, radius, hover(Some(p.card)), Some(p.line));
            label(c, r, k, Font::Body, ink, ink, true);
        }
        Style::Icon => {
            let base = k.on.then_some(p.select);
            if let Some(f) = hover(base) {
                c.round(r, radius, Some(f), None);
            }
            let ink = if k.on { p.accent } else { ink };
            c.text(k.glyph, r, Font::Icon, ink, Align::Center);
        }
        Style::Chip => {
            let base = if k.on { p.select } else { p.card };
            let edge = if k.on { p.accent } else { p.line };
            c.round(r, r.h() / 2, hover(Some(base)), Some(edge));
            let inner = RECT::new(r.left + px(12), r.top, r.right - px(26), r.bottom);
            c.text(&k.text, inner, Font::Body, ink, Align::Left);
            let arrow = RECT::new(r.right - px(26), r.top, r.right - px(8), r.bottom);
            c.text(
                glyph::DOWN_SMALL,
                arrow,
                Font::IconSmall,
                p.dim,
                Align::Center,
            );
        }
        Style::Tab => {
            let ink = if k.on { p.text } else { p.dim };
            if let Some(f) = hover(None) {
                c.round(r.inset(px(2), px(4)), radius, Some(f), None);
            }
            let f = if k.on { Font::Strong } else { Font::Body };
            c.text(&k.text, r, f, ink, Align::Center);
            if k.on {
                let w = c.text_width(&k.text, f);
                let x = r.left + (r.w() - w) / 2;
                let line = RECT::new(x, r.bottom - px(3), x + w, r.bottom);
                c.round(line, px(1), Some(p.accent), None);
            }
        }
        Style::Link => {
            let ink = if s.off { p.dim } else { p.accent };
            label(c, r, k, Font::Body, ink, ink, false);
            if s.hot && !s.off {
                let w = c.text_width(&k.text, Font::Body);
                let g = if k.glyph.is_empty() { 0 } else { px(24) };
                let y = r.top + r.h() / 2 + px(9);
                c.fill(RECT::at(r.left + px(4) + g, y, w, 1), ink);
            }
        }
        Style::Choice { detail } => {
            let edge = if k.on { p.accent } else { p.line };
            let base = if k.on { p.select } else { p.card };
            c.round(r, px(8), hover(Some(base)), Some(edge));
            let icon = RECT::at(r.left + px(12), r.top, px(28), r.h());
            let ink = if k.on { p.accent } else { p.dim };
            c.text(k.glyph, icon, Font::Icon, ink, Align::Center);
            let x = r.left + px(50);
            let top = RECT::new(x, r.top + px(9), r.right - px(10), r.top + px(29));
            c.text(&k.text, top, Font::Strong, p.text, Align::Left);
            let body = RECT::new(x, r.top + px(29), r.right - px(10), r.bottom - px(6));
            c.wrapped(detail, body, Font::Small, p.dim);
        }
        Style::Drive(card) => drive(c, r, k, card, hover(None)),
    }
    if s.focus {
        let ring = if matches!(k.style, Style::Primary) {
            p.text
        } else {
            p.accent
        };
        c.round(r, radius, None, Some(ring));
        c.round(r.inset(1, 1), radius, None, Some(ring));
    }
}

fn label(c: &Canvas, r: RECT, k: &Look, f: Font, ink: Color, icon: Color, center: bool) {
    let w = c.text_width(&k.text, f);
    let g = if k.glyph.is_empty() { 0 } else { px(24) };
    let x = if center {
        r.left + ((r.w() - w - g) / 2).max(px(4))
    } else {
        r.left + px(4)
    };
    if g > 0 {
        let b = RECT::at(x, r.top, px(18), r.h());
        c.text(k.glyph, b, Font::Icon, icon, Align::Center);
    }
    let t = RECT::new(x + g, r.top, r.right - px(2), r.bottom);
    c.text(&k.text, t, f, ink, Align::Left);
}

fn drive(c: &Canvas, r: RECT, k: &Look, card: &Card, over: Option<Color>) {
    let p = pal();
    let base = if k.on { p.select } else { p.card };
    let edge = if k.on { p.accent } else { p.line };
    let fill = if k.on { base } else { over.unwrap_or(base) };
    c.round(r, px(8), Some(fill), Some(edge));
    let size = px(40);
    c.icon(
        card.icon as HANDLE,
        r.left + px(14),
        r.top + (r.h() - size) / 2,
        size,
    );
    let x = r.left + px(68);
    let right = r.right - px(14);
    let line = |y: i32, h: i32| RECT::new(x, r.top + px(y), right, r.top + px(y + h));
    c.text(&k.text, line(12, 20), Font::Strong, p.text, Align::Left);
    c.text(&card.detail, line(32, 17), Font::Small, p.dim, Align::Left);
    if let Some(u) = card.used {
        let bar = line(54, 5);
        c.round(bar, px(2), Some(p.line), None);
        let mut full = bar;
        full.right = bar.left + ((bar.w() as f32) * u.clamp(0.0, 1.0)) as i32;
        c.round(full, px(2), Some(p.accent), None);
        c.text(&card.free, line(62, 17), Font::Small, p.dim, Align::Left);
    } else {
        c.text(&card.free, line(52, 17), Font::Small, p.dim, Align::Left);
    }
}
