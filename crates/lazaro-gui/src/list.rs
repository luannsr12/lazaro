//! Lista de arquivos e pastas: detalhes ou miniaturas. Controle nativo virtual (aguenta
//! centenas de milhares de linhas), com desenho próprio.

use std::cell::Cell;
use std::collections::HashSet;

use lazaro_app::kinds::{ext_of, fold, type_label};
use lazaro_app::tree::NodeKind;
use lazaro_app::{Condition, Kind, Row, SortKey, fmt};

use crate::ffi::*;
use crate::frame;
use crate::gfx::{
    Align, Bitmap, Canvas, Color, Font, buffered, cref, font, glyph, pal, px, theme_control,
};
use crate::icons::{self, Size};
use crate::state::{State, edit, read, try_read, wins, with_loader};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Column {
    key: SortKey,
    title: &'static str,
    width: i32,
    align: Align,
}

const NAME: Column = Column {
    key: SortKey::Name,
    title: "Nome",
    width: 0, // divide o que sobrar com a pasta
    align: Align::Left,
};
const FOLDER: Column = Column {
    key: SortKey::Folder,
    title: "Pasta",
    width: 0,
    align: Align::Left,
};
const SIZE: Column = Column {
    key: SortKey::Size,
    title: "Tamanho",
    width: 80,
    align: Align::Right,
};
const MODIFIED: Column = Column {
    key: SortKey::Modified,
    title: "Modificado",
    width: 132,
    align: Align::Left,
};
const KIND: Column = Column {
    key: SortKey::Kind,
    title: "Tipo",
    width: 122,
    align: Align::Left,
};
const STATE: Column = Column {
    key: SortKey::Condition,
    title: "Condição",
    width: 112,
    align: Align::Left,
};

// sem o tipo: a extensão já aparece no nome e a lateral agrupa por tipo
const FLAT: &[Column] = &[NAME, FOLDER, SIZE, MODIFIED, STATE];
const NESTED: &[Column] = &[NAME, SIZE, MODIFIED, KIND, STATE];

thread_local! {
    static COLUMNS: Cell<&'static [Column]> = const { Cell::new(&[]) };
    static SPACERS: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
}

/// Tamanho da área da miniatura e da célula.
fn tile() -> (i32, i32, i32, i32) {
    (px(148), px(112), px(164), px(168))
}

pub fn create_list(parent: HWND, id: usize) -> HWND {
    let h = create(
        0,
        "SysListView32",
        "Arquivos",
        WS_CHILD
            | WS_TABSTOP
            | WS_CLIPSIBLINGS
            | LVS_REPORT
            | LVS_SHOWSELALWAYS
            | LVS_OWNERDATA
            | LVS_SHAREIMAGELISTS
            | LVS_AUTOARRANGE,
        parent,
        id,
    );
    let ex = LVS_EX_FULLROWSELECT | LVS_EX_DOUBLEBUFFER;
    send(h, LVM_SETEXTENDEDLISTVIEWSTYLE, ex, ex as isize);
    // SAFETY: subclasse removida quando a janela é destruída.
    unsafe {
        SetWindowSubclass(h, around, 1, 0);
    }
    h
}

pub fn restyle(h: HWND) {
    let p = pal();
    theme_control(h);
    theme_control(send(h, LVM_GETHEADER, 0, 0) as HWND);
    send(h, LVM_SETBKCOLOR, 0, cref(p.bg) as isize);
    send(h, LVM_SETTEXTBKCOLOR, 0, cref(p.bg) as isize);
    send(h, LVM_SETTEXTCOLOR, 0, cref(p.text) as isize);
    send(h, WM_SETFONT, font(Font::Body) as usize, 1);
    // a altura da linha e o tamanho da miniatura vêm de listas de imagens vazias
    let (tw, th, cw, ch) = tile();
    // SAFETY: listas nossas; as antigas são destruídas depois de trocadas.
    unsafe {
        let small = ImageList_Create(1, px(30), 0x20, 1, 0);
        let large = ImageList_Create(tw, th, 0x20, 1, 0);
        send(h, LVM_SETIMAGELIST, LVSIL_SMALL, small as isize);
        send(h, LVM_SETIMAGELIST, LVSIL_NORMAL, large as isize);
        let old = SPACERS.with(|s| s.replace((small as usize, large as usize)));
        for o in [old.0, old.1] {
            if o != 0 {
                ImageList_Destroy(o as HANDLE);
            }
        }
    }
    let spacing = (ch as isize) << 16 | (cw as isize & 0xFFFF);
    send(h, LVM_SETICONSPACING, 0, spacing);
}

/// Troca entre detalhes e miniaturas.
pub fn set_mode(tiles: bool) {
    let h = wins().list;
    // SAFETY: estilo da própria janela.
    unsafe {
        let s = GetWindowLongPtrW(h, GWL_STYLE) as u32;
        let kind = if tiles { LVS_ICON } else { LVS_REPORT };
        SetWindowLongPtrW(h, GWL_STYLE, ((s & !LVS_TYPEMASK) | kind) as isize);
    }
    restyle(h);
    if !tiles {
        COLUMNS.with(|c| c.set(&[]));
        columns();
    }
    reload(true);
}

/// Cria as colunas do modo atual e ajusta as larguras.
pub fn columns() {
    let h = wins().list;
    let want = if read(|s| s.flat) { FLAT } else { NESTED };
    let old = COLUMNS.with(Cell::get);
    if old != want {
        for _ in 0..NESTED.len() {
            send(h, LVM_DELETECOLUMN, 0, 0);
        }
        for (i, c) in want.iter().enumerate() {
            let mut t = wide(c.title);
            let col = LVCOLUMNW {
                mask: LVCF_FMT | LVCF_WIDTH | LVCF_TEXT | LVCF_SUBITEM,
                fmt: i32::from(c.align == Align::Right),
                cx: px(c.width.max(80)),
                pszText: t.as_mut_ptr(),
                cchTextMax: 0,
                iSubItem: i as i32,
                iImage: 0,
                iOrder: 0,
                cxMin: 0,
                cxDefault: 0,
                cxIdeal: 0,
            };
            send(h, LVM_INSERTCOLUMNW, i, &raw const col as isize);
        }
        COLUMNS.with(|c| c.set(want));
        fit();
    }
}

/// As colunas do nome e da pasta ocupam o espaço que sobra.
pub fn fit() {
    let h = wins().list;
    let cols = COLUMNS.with(Cell::get);
    if cols.is_empty() || read(|s| s.tiles) {
        return;
    }
    const SM_CXVSCROLL: i32 = 2;
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetSystemMetrics(i: i32) -> i32;
    }
    let mut r = RECT::default();
    // SAFETY: estrutura válida; largura total, com ou sem barra de rolagem.
    let bar = unsafe {
        GetWindowRect(h, &mut r);
        GetSystemMetrics(SM_CXVSCROLL)
    };
    let fixed: i32 = (0..cols.len())
        .filter(|i| cols.get(*i).is_some_and(|c| c.width > 0))
        .map(|i| send(h, LVM_GETCOLUMNWIDTH, i, 0) as i32)
        .sum();
    let free = (r.w() - bar - fixed - px(2)).max(px(180));
    if cols.contains(&FOLDER) {
        let name = (free * 11 / 20).max(px(150));
        send(h, LVM_SETCOLUMNWIDTH, 0, name as isize);
        send(
            h,
            LVM_SETCOLUMNWIDTH,
            1,
            (free - name).max(px(110)) as isize,
        );
    } else {
        send(h, LVM_SETCOLUMNWIDTH, 0, free as isize);
    }
}

/// Mostra as linhas do estado. `top` volta ao começo; senão mantém seleção e posição.
pub fn reload(top: bool) {
    const LVSICF_NOSCROLL: isize = 2;
    let h = wins().list;
    let n = read(|s| s.rows.len());
    if top {
        clear_selection();
        send(h, LVM_SETITEMCOUNT, n, 0);
        if n > 0 {
            send(h, LVM_ENSUREVISIBLE, 0, 0);
        }
    } else {
        send(h, LVM_SETITEMCOUNT, n, LVSICF_NOSCROLL);
    }
    invalidate(h);
}

fn set_state(i: isize, state: u32, mask: u32) {
    // SAFETY: estrutura só de números; zeros são válidos.
    let mut it: LVITEMW = unsafe { std::mem::zeroed() };
    it.state = state;
    it.stateMask = mask;
    send(
        wins().list,
        LVM_SETITEMSTATE,
        i as usize,
        &raw const it as isize,
    );
}

fn clear_selection() {
    set_state(-1, 0, LVIS_SELECTED | LVIS_FOCUSED);
}

pub fn select_all() {
    set_state(-1, LVIS_SELECTED, LVIS_SELECTED);
}

/// Posições selecionadas.
pub fn selected() -> Vec<usize> {
    let h = wins().list;
    let n = send(h, LVM_GETSELECTEDCOUNT, 0, 0).max(0) as usize;
    let mut v = Vec::with_capacity(n);
    let mut at = -1isize;
    while v.len() < n {
        at = send(h, LVM_GETNEXTITEM, at as usize, LVNI_SELECTED as isize);
        if at < 0 {
            break;
        }
        v.push(at as usize);
    }
    v
}

pub fn selected_rows() -> Vec<Row> {
    let at = selected();
    read(|s| at.iter().filter_map(|&i| s.rows.get(i).copied()).collect())
}

pub fn focused_row() -> Option<usize> {
    usize::try_from(send(
        wins().list,
        LVM_GETNEXTITEM,
        usize::MAX,
        LVNI_FOCUSED as isize,
    ))
    .ok()
}

/// Seleciona estas linhas, onde quer que tenham ido parar.
pub fn restore(rows: &HashSet<Row2>, focus: Option<Row>) {
    let at: Vec<(usize, bool)> = read(|s| {
        s.rows
            .iter()
            .enumerate()
            .filter(|(_, r)| rows.contains(&Row2::from(**r)))
            .map(|(i, r)| (i, Some(*r) == focus))
            .collect()
    });
    clear_selection();
    for (i, f) in at {
        let s = LVIS_SELECTED | if f { LVIS_FOCUSED } else { 0 };
        set_state(i as isize, s, LVIS_SELECTED | LVIS_FOCUSED);
    }
}

/// Seleciona uma linha e a deixa visível.
pub fn select_row(row: Row) {
    if let Some(i) = read(|s| s.rows.iter().position(|r| *r == row)) {
        clear_selection();
        let all = LVIS_SELECTED | LVIS_FOCUSED;
        set_state(i as isize, all, all);
        send(wins().list, LVM_ENSUREVISIBLE, i, 0);
    }
}

/// [`Row`] usável em conjuntos.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Row2(bool, u32);

impl From<Row> for Row2 {
    fn from(r: Row) -> Row2 {
        match r {
            Row::Folder(n) => Row2(true, n),
            Row::Item(n) => Row2(false, n),
        }
    }
}

pub fn condition_color(c: Condition) -> Color {
    let p = pal();
    match c {
        Condition::Existing | Condition::Excellent => p.good,
        Condition::Good => p.fair,
        Condition::Partial | Condition::Doubtful | Condition::Unchecked => p.warn,
        Condition::Erased | Condition::Overwritten | Condition::NameOnly => p.bad,
        Condition::Empty => p.dim,
    }
}

/// O que uma linha mostra.
struct Cells {
    name: String,
    folder: String,
    size: String,
    modified: String,
    kind: String,
    state: String,
    color: Color,
    icon: i32,
    /// Nome riscado de leve: não há conteúdo.
    lost: bool,
    thumb: Option<u32>,
}

fn cells(s: &State, i: usize) -> Option<Cells> {
    let a = s.an.as_ref()?;
    let p = pal();
    match *s.rows.get(i)? {
        Row::Folder(n) => {
            let node = a.tree.node(n)?;
            let count = u64::from(s.view.node_count(n));
            Some(Cells {
                name: node.name.clone(),
                folder: String::new(),
                size: fmt::size(s.view.node_bytes(n)),
                modified: String::new(),
                kind: match node.kind {
                    NodeKind::Drive => "Partição",
                    NodeKind::DeletedFolder => "Pasta apagada",
                    NodeKind::Folder | NodeKind::Virtual => "Pasta",
                }
                .into(),
                state: if count == 1 {
                    "1 arquivo".into()
                } else {
                    format!("{} arquivos", fmt::count(count))
                },
                color: p.dim,
                icon: if node.kind == NodeKind::Drive {
                    icons::drive_index()
                } else {
                    icons::folder()
                },
                lost: false,
                thumb: None,
            })
        }
        Row::Item(id) => {
            let it = a.item(id)?;
            Some(Cells {
                name: it.name.clone(),
                folder: if s.flat {
                    a.tree.path(it.node, "")
                } else {
                    String::new()
                },
                size: fmt::size(it.shown_size()),
                modified: fmt::date_time(it.modified),
                kind: type_label(&it.name, it.kind),
                state: it.condition.label().into(),
                color: condition_color(it.condition),
                icon: icons::of_ext(&ext_of(&it.name)),
                lost: !it.condition.recoverable(),
                thumb: (it.kind == Kind::Image).then_some(id),
            })
        }
    }
}

fn cell_text(c: &Cells, k: SortKey) -> &str {
    match k {
        SortKey::Name => &c.name,
        SortKey::Folder => &c.folder,
        SortKey::Size => &c.size,
        SortKey::Modified => &c.modified,
        SortKey::Kind => &c.kind,
        SortKey::Condition => &c.state,
    }
}

/// Intercepta o cabeçalho (que avisa a lista, não a janela) para desenhá-lo.
unsafe extern "system" fn around(
    h: HWND,
    m: u32,
    w: WPARAM,
    l: LPARAM,
    _id: usize,
    _data: usize,
) -> LRESULT {
    if m == WM_NOTIFY {
        // SAFETY: em WM_NOTIFY, `l` aponta para um NMHDR.
        let hdr = unsafe { &*(l as *const NMHDR) };
        if hdr.code == NM_CUSTOMDRAW {
            // SAFETY: este código traz um NMCUSTOMDRAW.
            let cd = unsafe { &*(l as *const NMCUSTOMDRAW) };
            return shield(|| header(cd), || CDRF_DODEFAULT);
        }
    }
    // SAFETY: repassa a mensagem recebida.
    unsafe { DefSubclassProc(h, m, w, l) }
}

fn header(cd: &NMCUSTOMDRAW) -> LRESULT {
    let p = pal();
    match cd.dwDrawStage {
        CDDS_PREPAINT => CDRF_NOTIFYITEMDRAW | CDRF_NOTIFYPOSTPAINT,
        CDDS_ITEMPREPAINT => {
            let cols = COLUMNS.with(Cell::get);
            let Some(col) = cols.get(cd.dwItemSpec) else {
                return CDRF_DODEFAULT;
            };
            let sort = try_read(|s| s.sort).flatten();
            let hot = cd.uItemState & (CDIS_HOT | CDIS_SELECTED) != 0;
            buffered(cd.hdc, cd.rc, |c| {
                c.fill(cd.rc, if hot { p.hover } else { p.bg });
                let mut r = cd.rc.inset(px(8), 0);
                if let Some((key, desc)) = sort {
                    if key == col.key {
                        let g = if desc {
                            glyph::DOWN_SMALL
                        } else {
                            glyph::UP_SMALL
                        };
                        let a = RECT::new(r.right - px(12), r.top, r.right, r.bottom);
                        c.text(g, a, Font::IconSmall, p.accent, Align::Center);
                        r.right -= px(16);
                    }
                }
                c.text(col.title, r, Font::Small, p.dim, col.align);
                bottom_line(c, cd.rc);
                let x = cd.rc.right - 1;
                let sep = RECT::new(x, cd.rc.top + px(6), x + 1, cd.rc.bottom - px(6));
                c.fill(sep, p.line);
            });
            CDRF_SKIPDEFAULT
        }
        CDDS_POSTPAINT => {
            let mut last = RECT::default();
            let h = cd.hdr.hwndFrom;
            let n = send(h, HDM_GETITEMCOUNT, 0, 0);
            if n > 0 {
                send(h, HDM_GETITEMRECT, (n - 1) as usize, &raw mut last as isize);
            }
            let all = client_rect(h);
            let rest = RECT::new(last.right, all.top, all.right, all.bottom);
            buffered(cd.hdc, rest, |c| {
                c.fill(rest, p.bg);
                bottom_line(c, rest);
            });
            CDRF_DODEFAULT
        }
        _ => CDRF_DODEFAULT,
    }
}

fn bottom_line(c: &Canvas, r: RECT) {
    c.fill(
        RECT::new(r.left, r.bottom - 1, r.right, r.bottom),
        pal().line,
    );
}

fn state_of(i: usize) -> (bool, bool) {
    let s = send(
        wins().list,
        LVM_GETITEMSTATE,
        i,
        (LVIS_SELECTED | LVIS_FOCUSED) as isize,
    ) as u32;
    (s & LVIS_SELECTED != 0, s & LVIS_FOCUSED != 0)
}

fn draw_row(cd: &NMCUSTOMDRAW) {
    let h = wins().list;
    let i = cd.dwItemSpec;
    let Some(Some(cell)) = try_read(|s| cells(s, i)) else {
        return;
    };
    let mut r = RECT::default();
    send(h, LVM_GETITEMRECT, i, &raw mut r as isize);
    let cols = COLUMNS.with(Cell::get);
    let widths: Vec<i32> = (0..cols.len())
        .map(|k| send(h, LVM_GETCOLUMNWIDTH, k, 0) as i32)
        .collect();
    let (sel, focus) = state_of(i);
    let active = focused() == h;
    let hot = cd.uItemState & CDIS_HOT != 0;
    let full = RECT::new(
        r.left.min(0),
        r.top,
        client_rect(h).right.max(r.right),
        r.bottom,
    );
    let p = pal();
    buffered(cd.hdc, full, |c| {
        c.fill(full, p.bg);
        let body = RECT::new(r.left + px(3), r.top + 1, r.right - px(3), r.bottom - 1);
        if sel {
            let f = if active { p.select } else { p.hover };
            c.round(body, px(4), Some(f), None);
        } else if hot {
            c.round(body, px(4), Some(p.hover), None);
        }
        if focus && active {
            c.round(body, px(4), None, Some(p.accent));
        }
        let mut x = r.left;
        for (col, w) in cols.iter().zip(&widths) {
            let area = RECT::new(x, r.top, x + w, r.bottom);
            x += w;
            let mut t = area.inset(px(8), 0);
            let ink = match col.key {
                SortKey::Name if cell.lost => p.dim,
                SortKey::Name => p.text,
                _ => p.dim,
            };
            match col.key {
                SortKey::Name => {
                    let s = icons::list_size(Size::Small);
                    let y = r.top + (r.h() - s) / 2;
                    c.clipped(area, |c| {
                        c.system_icon(icons::list(Size::Small), cell.icon, t.left + px(2), y);
                    });
                    t.left += s + px(10);
                }
                SortKey::Condition if cell.color != p.dim => {
                    let d = px(8);
                    let y = r.top + (r.h() - d) / 2;
                    c.round(RECT::at(t.left, y, d, d), d / 2, Some(cell.color), None);
                    t.left += d + px(8);
                }
                _ => {}
            }
            c.text(cell_text(&cell, col.key), t, Font::Body, ink, col.align);
        }
    });
}

fn draw_tile(cd: &NMCUSTOMDRAW) {
    const LVIR_ICON: i32 = 1;
    let h = wins().list;
    let i = cd.dwItemSpec;
    let Some(Some(cell)) = try_read(|s| cells(s, i)) else {
        return;
    };
    let (tw, th, cw, ch) = tile();
    let mut at = RECT {
        left: LVIR_ICON,
        ..RECT::default()
    };
    send(h, LVM_GETITEMRECT, i, &raw mut at as isize);
    let at = POINT {
        x: at.left + (at.w() - tw) / 2,
        y: at.top + (at.h() - th) / 2,
    };
    let r = RECT::at(at.x - (cw - tw) / 2, at.y - px(6), cw, ch).inset(px(2), px(1));
    let (sel, focus) = state_of(i);
    let active = focused() == h;
    let hot = cd.uItemState & CDIS_HOT != 0;
    let p = pal();
    let pending = cell.thumb.is_some_and(|id| {
        let (has, asked) = read(|s| (s.thumbs.contains_key(&id), s.asked.contains_key(&id)));
        if !has && !asked {
            ask_thumb(id);
        }
        !has
    });
    buffered(cd.hdc, r, |c| {
        c.fill(r, p.bg);
        if sel {
            let f = if active { p.select } else { p.hover };
            c.round(r, px(6), Some(f), None);
        } else if hot {
            c.round(r, px(6), Some(p.hover), None);
        }
        if focus && active {
            c.round(r, px(6), None, Some(p.accent));
        }
        let pic = RECT::at(at.x, at.y, tw, th);
        let drawn = cell.thumb.is_some_and(|id| {
            try_read(|s| match s.thumbs.get(&id) {
                Some(Some(b)) => {
                    center(c, b, pic);
                    true
                }
                _ => false,
            })
            .unwrap_or(false)
        });
        if !drawn {
            let s = icons::list_size(Size::Extra);
            let (x, y) = (pic.left + (tw - s) / 2, pic.top + (th - s) / 2);
            c.system_icon(icons::list(Size::Extra), cell.icon, x, y);
            if pending {
                let t = RECT::new(pic.left, y + s, pic.right, pic.bottom);
                c.text("lendo…", t, Font::Small, p.dim, Align::Center);
            }
        }
        let y = pic.bottom + px(4);
        let name = RECT::new(r.left + px(6), y, r.right - px(6), y + px(20));
        let ink = if cell.lost { p.dim } else { p.text };
        c.text(&cell.name, name, Font::Body, ink, Align::Center);
        let under = name.moved(0, px(19));
        let d = px(7);
        let line = format!("{} · {}", cell.size, cell.state);
        let w = c.text_width(&line, Font::Small).min(under.w() - d - px(6));
        let x = under.left + (under.w() - w - d - px(5)) / 2;
        let dot = RECT::at(x, under.top + (under.h() - d) / 2, d, d);
        c.round(dot, d / 2, Some(cell.color), None);
        let t = RECT::new(x + d + px(5), under.top, under.right, under.bottom);
        c.text(&line, t, Font::Small, p.dim, Align::Left);
    });
}

pub fn center(c: &Canvas, b: &Bitmap, r: RECT) {
    c.image(b, r.left + (r.w() - b.w) / 2, r.top + (r.h() - b.h) / 2);
}

fn ask_thumb(id: u32) {
    let (tw, th, _, _) = tile();
    let want = edit(|s| {
        s.asked.insert(id, ());
        let it = s.an.as_ref()?.item(id)?.clone();
        Some((s.thumb_ticket, it, s.loc.clone()?, s.parts.clone()?))
    });
    if let Some((ticket, it, loc, parts)) = want {
        with_loader(|l| l.ask(true, ticket, id, it, (tw as u32, th as u32), loc, parts));
    }
}

/// Uma miniatura ficou pronta.
pub fn thumb_ready(id: u32) {
    if let Some(i) = read(|s| s.rows.iter().position(|r| *r == Row::Item(id))) {
        send(wins().list, LVM_REDRAWITEMS, i, i as isize);
    }
}

/// O tema claro do Windows risca as colunas abaixo da última linha; aqui fica liso.
fn clear_below(dc: HDC) {
    let h = wins().list;
    let n = read(|s| s.rows.len());
    let mut last = RECT::default();
    send(
        h,
        LVM_GETITEMRECT,
        n.saturating_sub(1),
        &raw mut last as isize,
    );
    let r = client_rect(h);
    let rest = RECT::new(r.left, last.bottom, r.right, r.bottom);
    if rest.h() > 0 {
        buffered(dc, rest, |c| c.fill(rest, pal().bg));
    }
}

/// Texto no lugar da lista vazia.
fn draw_empty(dc: HDC) {
    let h = wins().list;
    let r = client_rect(h);
    let top = r.top + if read(|s| s.tiles) { 0 } else { px(30) };
    let area = RECT::new(r.left, top, r.right, r.bottom);
    let filtered = read(|s| s.filter.is_narrowing());
    let (a, b) = if filtered {
        (
            "Nenhum arquivo com estes filtros",
            "Mude a pesquisa ou clique em Limpar filtros.",
        )
    } else {
        (
            "Nenhum arquivo com conteúdo aqui",
            "Em Condição, escolha Tudo para ver também o que se perdeu, ou use a análise profunda.",
        )
    };
    buffered(dc, area, |c| {
        let p = pal();
        c.fill(area, p.bg);
        let y = area.top + area.h() / 3;
        let line = |y: i32, h: i32| RECT::at(area.left, y, area.w(), h);
        c.text(
            glyph::SEARCH,
            line(y - px(44), px(40)),
            Font::Icon,
            p.dim,
            Align::Center,
        );
        c.text(a, line(y, px(26)), Font::Title, p.text, Align::Center);
        c.text(
            b,
            line(y + px(28), px(20)),
            Font::Body,
            p.dim,
            Align::Center,
        );
    });
}

/// Notificações do controle.
pub fn notify(l: LPARAM) -> LRESULT {
    // SAFETY: `l` vem de um WM_NOTIFY da própria lista; cada código define a estrutura.
    unsafe {
        match (*(l as *const NMHDR)).code {
            NM_CUSTOMDRAW => {
                let cd = &*(l as *const NMCUSTOMDRAW);
                match cd.dwDrawStage {
                    CDDS_PREPAINT => CDRF_NOTIFYITEMDRAW | CDRF_NOTIFYPOSTPAINT,
                    CDDS_POSTPAINT => {
                        let (none, tiles) =
                            read(|s| (s.rows.is_empty() && s.an.is_some(), s.tiles));
                        if none {
                            draw_empty(cd.hdc);
                        } else if !tiles {
                            clear_below(cd.hdc);
                        }
                        CDRF_DODEFAULT
                    }
                    CDDS_ITEMPREPAINT => {
                        if read(|s| s.tiles) {
                            draw_tile(cd);
                        } else {
                            draw_row(cd);
                        }
                        CDRF_SKIPDEFAULT
                    }
                    _ => CDRF_DODEFAULT,
                }
            }
            // textos para leitores de tela e para a pesquisa por digitação
            LVN_GETDISPINFOW => {
                let d = &mut *(l as *mut NMLVDISPINFOW);
                if d.item.mask & LVIF_TEXT != 0 {
                    let cols = COLUMNS.with(Cell::get);
                    let key = cols
                        .get(d.item.iSubItem.max(0) as usize)
                        .map_or(SortKey::Name, |c| c.key);
                    let t = try_read(|s| {
                        cells(s, d.item.iItem.max(0) as usize)
                            .map(|c| cell_text(&c, key).to_owned())
                    })
                    .flatten()
                    .unwrap_or_default();
                    copy_to_buffer(d.item.pszText, d.item.cchTextMax, &t);
                }
                0
            }
            LVN_ODFINDITEMW => {
                let d = &*(l as *const NMLVFINDITEMW);
                if d.lvfi.flags & (LVFI_STRING | LVFI_PARTIAL) == 0 || d.lvfi.psz.is_null() {
                    return -1;
                }
                let mut n = 0;
                while *d.lvfi.psz.add(n) != 0 {
                    n += 1;
                }
                let t = String::from_utf16_lossy(std::slice::from_raw_parts(d.lvfi.psz, n));
                find(&fold(&t), d.iStart.max(0) as usize)
            }
            LVN_COLUMNCLICK => {
                let d = &*(l as *const NMLISTVIEW);
                let cols = COLUMNS.with(Cell::get);
                if let Some(c) = cols.get(d.iSubItem.max(0) as usize) {
                    frame::sort_by(c.key);
                }
                0
            }
            LVN_ITEMCHANGED | LVN_ODSTATECHANGED => {
                frame::selection_changed();
                0
            }
            LVN_ITEMACTIVATE => {
                frame::open_focused();
                0
            }
            _ => 0,
        }
    }
}

/// Próxima linha cujo nome começa com `t`, a partir de `from`.
fn find(t: &str, from: usize) -> LRESULT {
    read(|s| {
        let Some(a) = &s.an else { return -1 };
        let n = s.rows.len();
        (0..n)
            .map(|k| (from + k) % n)
            .find(|&i| match s.rows.get(i) {
                Some(Row::Folder(f)) => a
                    .tree
                    .node(*f)
                    .is_some_and(|x| fold(&x.name).starts_with(t)),
                Some(Row::Item(i)) => a.search.get(*i as usize).starts_with(t),
                None => false,
            })
            .map_or(-1, |i| i as isize)
    })
}
