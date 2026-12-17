//! Painel da direita: prévia do conteúdo, situação e dados do que está selecionado.

use std::cell::Cell;

use lazaro_app::kinds::ext_of;
use lazaro_app::{Kind, Row, explain, fmt};

use crate::buttons;
use crate::ffi::*;
use crate::gfx::{Align, Bitmap, Font, font, measure, paint, pal, px, theme_control};
use crate::icons::{self, Size};
use crate::jobs::Preview;
use crate::list::{self, center, condition_color};
use crate::state::{edit, read, wins, with_loader};

pub const CLASS: &str = "LazaroDetalhes";

thread_local! {
    static SCROLL: Cell<i32> = const { Cell::new(0) };
}

pub fn restyle() {
    let w = wins();
    theme_control(w.details);
    theme_control(w.text);
    send(w.text, WM_SETFONT, font(Font::Mono) as usize, 1);
}

/// Área da prévia, no topo do painel.
fn preview_area(r: RECT) -> RECT {
    let h = (r.w() * 3 / 4).min(r.h() * 2 / 5).max(px(120));
    RECT::new(r.left + px(14), r.top + px(14), r.right - px(14), r.top + h)
}

/// Posiciona os controles; a largura muda quando a barra de rolagem aparece.
fn arrange() {
    let w = wins();
    let a = preview_area(client_rect(w.details));
    place(w.text, a.inset(px(6), px(6)));
    let bw = buttons::width(w.hex);
    place(w.hex, RECT::at(a.right - bw, a.bottom + px(4), bw, px(24)));
}

pub fn layout() {
    arrange();
    set_scroll(0);
    update_controls();
}

/// Mostra texto, bytes ou imagem conforme o que foi lido.
fn update_controls() {
    let w = wins();
    let (text, hex_on, has_hex) = read(|s| {
        let d = &s.shown;
        let t = if d.hex_on {
            Some(d.hex.clone())
        } else {
            d.text.clone()
        };
        (t, d.hex_on, !d.hex.is_empty())
    });
    buttons::set(
        w.hex,
        if hex_on { "Ver prévia" } else { "Ver bytes" },
        false,
    );
    show(w.hex, has_hex);
    arrange();
    if let Some(t) = &text {
        if get_text(w.text) != *t {
            set_text(w.text, t);
        }
    }
    show(w.text, text.is_some());
    invalidate(w.details);
}

pub fn toggle_hex() {
    edit(|s| s.shown.hex_on = !s.shown.hex_on);
    update_controls();
}

/// A seleção mudou: mostra os dados e pede a prévia.
pub fn refresh() {
    let rows = list::selected_rows();
    let focus = list::focused_row();
    let w = wins();
    let visible = read(|s| !s.pane_off);
    let area = preview_area(client_rect(w.details));
    let ask = edit(|s| {
        let row = match (rows.as_slice(), focus.and_then(|f| s.rows.get(f).copied())) {
            ([one], _) => Some(*one),
            (_, Some(f)) if rows.contains(&f) => Some(f),
            _ => rows.first().copied(),
        };
        let bytes = rows
            .iter()
            .map(|r| match r {
                Row::Item(_) => s.item(*r).map_or(0, |i| i.size),
                Row::Folder(n) => s.view.node_bytes(*n),
            })
            .sum();
        let same = row == s.shown.row && row.is_some();
        s.shown.count = rows.len();
        s.shown.bytes = bytes;
        if same {
            return None;
        }
        let ticket = s.shown.ticket + 1;
        s.shown = crate::state::Shown {
            row,
            count: rows.len(),
            bytes,
            ticket,
            ..Default::default()
        };
        let it = s.item(row?)?.clone();
        let Row::Item(id) = row? else { return None };
        s.shown.loading = it.condition.recoverable() && it.size > 0;
        if !visible || !s.shown.loading {
            return None;
        }
        Some((ticket, id, it, s.loc.clone()?, s.parts.clone()?))
    });
    if let Some((ticket, id, it, loc, parts)) = ask {
        let size = (area.w().max(16) as u32, area.h().max(16) as u32);
        with_loader(|l| l.ask(false, ticket, id, it, size, loc, parts));
    }
    set_scroll(0);
    update_controls();
}

/// Chegou a prévia pedida.
pub fn ready(ticket: u64, p: Preview) {
    let image = p
        .image
        .as_ref()
        .and_then(|i| Bitmap::new(i.w, i.h, &i.data));
    let full = p.image.as_ref().map(|i| i.full);
    let ok = edit(|s| {
        if s.shown.ticket != ticket {
            return false;
        }
        s.shown.loading = false;
        s.shown.image = image;
        s.shown.text = p.text;
        s.shown.hex = p.hex;
        s.shown.note = p.note;
        if let (Some(Row::Item(i)), Some(d), Some(a)) = (s.shown.row, full, s.an.as_mut()) {
            if let Some(it) = a.items.get_mut(i as usize) {
                it.dimensions = Some(d);
            }
        }
        true
    });
    if ok {
        update_controls();
        set_scroll(SCROLL.with(Cell::get));
    }
}

fn set_scroll(pos: i32) {
    let h = wins().details;
    let r = client_rect(h);
    let total = measure(h, |c| draw(c, r, true));
    let view = r.h();
    let pos = pos.clamp(0, (total - view).max(0));
    SCROLL.with(|s| s.set(pos));
    let si = SCROLLINFO {
        cbSize: size_of::<SCROLLINFO>() as u32,
        fMask: SIF_ALL,
        nMin: 0,
        nMax: total.max(1) - 1,
        nPage: view.max(0) as u32,
        nPos: pos,
        nTrackPos: 0,
    };
    // SAFETY: estrutura válida.
    unsafe {
        SetScrollInfo(h, SB_VERT, &si, 1);
    }
    invalidate(h);
}

/// Desenha (ou só mede, com `dry`) e devolve a altura total.
fn draw(c: &crate::gfx::Canvas, r: RECT, dry: bool) -> i32 {
    let p = pal();
    let top = preview_area(r);
    let start = top.bottom + px(30);
    let shift = if dry { 0 } else { SCROLL.with(Cell::get) };
    let mut y = start - shift;
    let x = r.left + px(16);
    let w = r.w() - px(32);
    let facts = read(|s| {
        let d = &s.shown;
        let Some(a) = &s.an else { return Vec::new() };
        let mut v: Vec<Line> = Vec::new();
        if d.count > 1 {
            v.push(Line::Title(format!(
                "{} itens selecionados",
                fmt::count(d.count as u64)
            )));
            v.push(Line::Text(format!("{} no total.", fmt::size(d.bytes))));
            v.push(Line::Text(
                "Recuperar grava todos eles num único arquivo ZIP.".into(),
            ));
            return v;
        }
        match d.row {
            Some(Row::Folder(n)) => {
                let name = a.tree.node(n).map_or(String::new(), |x| x.name.clone());
                v.push(Line::Title(name));
                v.push(Line::Text(format!(
                    "{} arquivos, {}.",
                    fmt::count(u64::from(s.view.node_count(n))),
                    fmt::size(s.view.node_bytes(n))
                )));
                v.push(Line::Fact("Caminho", a.tree.path(n, &a.title)));
                v.push(Line::Text(
                    "Recuperar grava a pasta inteira num único arquivo ZIP.".into(),
                ));
            }
            Some(Row::Item(i)) => {
                if let Some(it) = a.item(i) {
                    v.push(Line::Title(it.name.clone()));
                    v.push(Line::State(it.condition));
                    v.push(Line::Text(explain::reason(it, a.trims)));
                    for (k, t) in explain::facts(a, it) {
                        v.push(Line::Fact(k, t));
                    }
                }
            }
            None => {}
        }
        v
    });
    let body = RECT::new(r.left, start - px(2), r.right, r.bottom);
    let mut paint_lines = |c: &crate::gfx::Canvas| {
        for l in &facts {
            match l {
                Line::Title(t) => {
                    let h = c.wrapped_height(t, w, Font::Title);
                    if !dry {
                        c.wrapped(t, RECT::at(x, y, w, h), Font::Title, p.text);
                    }
                    y += h + px(6);
                }
                Line::State(s) => {
                    if !dry {
                        let d = px(9);
                        let dot = RECT::at(x, y + px(6), d, d);
                        c.round(dot, d / 2, Some(condition_color(*s)), None);
                        let t = RECT::at(x + d + px(8), y, w, px(21));
                        let text = format!("Condição: {}", s.label().to_lowercase());
                        c.text(&text, t, Font::Strong, p.text, Align::Left);
                    }
                    y += px(26);
                }
                Line::Text(t) => {
                    let h = c.wrapped_height(t, w, Font::Body);
                    if !dry {
                        c.wrapped(t, RECT::at(x, y, w, h), Font::Body, p.dim);
                    }
                    y += h + px(10);
                }
                Line::Fact(k, t) => {
                    let h = c.wrapped_height(t, w, Font::Body);
                    if !dry {
                        c.text(
                            k,
                            RECT::at(x, y, w, px(16)),
                            Font::Small,
                            p.dim,
                            Align::Left,
                        );
                        c.wrapped(t, RECT::at(x, y + px(16), w, h), Font::Body, p.text);
                    }
                    y += px(16) + h + px(8);
                }
            }
        }
    };
    if dry {
        paint_lines(c);
    } else {
        c.clipped(body, paint_lines);
    }
    y + shift + px(12)
}

enum Line {
    Title(String),
    State(lazaro_app::Condition),
    Text(String),
    Fact(&'static str, String),
}

fn draw_preview(c: &crate::gfx::Canvas, r: RECT) {
    let p = pal();
    let a = preview_area(r);
    let over = RECT::new(r.left, r.top, r.right, a.bottom + px(28));
    c.fill(over, p.bar);
    c.round(a, px(8), Some(p.bg), Some(p.line));
    let inner = a.inset(px(8), px(8));
    read(|s| {
        let d = &s.shown;
        let note = |t: &str| {
            let h = c.wrapped_height(t, inner.w(), Font::Small);
            let b = RECT::new(inner.left, inner.bottom - h, inner.right, inner.bottom);
            c.wrapped(t, b, Font::Small, p.dim);
        };
        if d.row.is_none() {
            let t = "Selecione um arquivo para ver a prévia e os detalhes.";
            let h = c.wrapped_height(t, inner.w(), Font::Body);
            let y = inner.top + (inner.h() - h) / 2;
            c.wrapped(t, RECT::at(inner.left, y, inner.w(), h), Font::Body, p.dim);
            return;
        }
        if d.hex_on || (d.text.is_some() && d.image.is_none()) {
            return; // o campo de texto cobre a área
        }
        if let Some(b) = &d.image {
            c.clipped(a.inset(1, 1), |c| center(c, b, a));
            let left = RECT::at(a.left, a.bottom + px(5), a.w() - px(90), px(20));
            c.text(&d.note, left, Font::Small, p.dim, Align::Left);
            return;
        }
        let icon = match d.row.and_then(|r| s.item(r)) {
            Some(it) => icons::of_ext(&ext_of(&it.name)),
            None => icons::folder(),
        };
        let size = icons::list_size(Size::Extra);
        c.system_icon(
            icons::list(Size::Extra),
            icon,
            a.left + (a.w() - size) / 2,
            a.top + (a.h() - size) / 2 - px(8),
        );
        if d.loading {
            let t = RECT::new(inner.left, inner.bottom - px(18), inner.right, inner.bottom);
            c.text("Lendo…", t, Font::Small, p.dim, Align::Center);
        } else if !d.note.is_empty() {
            note(&d.note);
        } else if let Some(it) = d.row.and_then(|r| s.item(r)) {
            let t = if !it.condition.recoverable() {
                "Sem conteúdo para mostrar."
            } else if it.kind == Kind::Image {
                ""
            } else {
                "Este tipo não tem prévia."
            };
            note(t);
        }
    });
}

pub unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match m {
        WM_PAINT => {
            paint(h, |c, area| {
                let p = pal();
                let r = client_rect(h);
                c.fill(area, p.bar);
                draw(c, r, false);
                draw_preview(c, r);
            });
            0
        }
        WM_ERASEBKGND => 1,
        WM_SIZE => {
            arrange();
            invalidate(h);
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
            let pos = SCROLL.with(Cell::get);
            let page = client_rect(h).h() / 2;
            set_scroll(match w & 0xFFFF {
                0 => pos - px(30),
                1 => pos + px(30),
                2 => pos - page,
                3 => pos + page,
                4 | 5 => track,
                _ => pos,
            });
            0
        }
        WM_MOUSEWHEEL => {
            let d = ((w >> 16) & 0xFFFF) as i16 as i32;
            set_scroll(SCROLL.with(Cell::get) - d * px(60) / 120);
            0
        }
        // filhos: cores do campo de texto, desenho e clique do botão
        WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_DRAWITEM | WM_COMMAND => {
            send(wins().main, m, w, l)
        }
        // SAFETY: repassa a mensagem recebida.
        _ => unsafe { DefWindowProcW(h, m, w, l) },
    }
}
