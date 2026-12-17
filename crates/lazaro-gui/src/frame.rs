//! Janela principal: telas, navegação, filtros e comandos.

use std::cell::Cell;
use std::collections::HashSet;
use std::path::PathBuf;
use std::ptr::{null, null_mut};
use std::time::{Duration, Instant};

use lazaro_app::deep::{DeepEvent, DeepIndex, DeepProgress};
use lazaro_app::location::device_title;
use lazaro_app::view::Source as From;
use lazaro_app::{Condition, Filter, Kind, OpenError, Row, Show, SortKey, Stage, explain, fmt};
use lazaro_core::FileTime;

use crate::buttons::{self, Style};
use crate::com::{self, Dialog, Pick, alert, dialog, pick};
use crate::ffi::*;
use crate::gfx::{self, Align, Canvas, Color, Font, font, glyph, paint, pal, px};
use crate::jobs::{self, Msg, Source, Stop, WM_JOBS};
use crate::list::{self, Row2};
use crate::saving::{self, How};
use crate::state::{DeepRun, Scope, Screen, State, Wins, edit, post, read, set_wins, wins};
use crate::{details, home, side};

const CLASS: &str = "LazaroJanela";

// controles
const ID_QUICK: usize = 1;
const ID_DEEP_MODE: usize = 3;
const ID_GO: usize = 4;
const ID_IMAGE: usize = 5;
const ID_RELOAD: usize = 6;
const ID_CANCEL: usize = 7;
const ID_HOME: usize = 8;
const ID_BACK: usize = 9;
const ID_FWD: usize = 10;
const ID_UP: usize = 11;
const ID_SEARCH: usize = 12;
const ID_CLEAR: usize = 13;
const ID_F_KIND: usize = 14;
const ID_F_SIZE: usize = 15;
const ID_F_DATE: usize = 16;
const ID_F_STATE: usize = 17;
const ID_F_SOURCE: usize = 18;
const ID_F_RESET: usize = 19;
const ID_V_LIST: usize = 20;
const ID_V_TILES: usize = 21;
const ID_PANE: usize = 22;
const ID_T_FOLDERS: usize = 23;
const ID_T_KINDS: usize = 24;
const ID_TREE: usize = 25;
const ID_LIST: usize = 26;
const ID_HEX: usize = 27;
const ID_WHY: usize = 28;
const ID_DEEP: usize = 29;
const ID_SAVE: usize = 30;
const ID_MORE: usize = 31;
const ID_HALT: usize = 32;
const ID_TEXT: usize = 33;
const ID_PANEL: usize = 34;
const ID_DETAILS: usize = 35;

// temporizadores
const T_SEARCH: usize = 1;
const T_SELECT: usize = 2;
const T_CLOCK: usize = 3;

/// Navegar só depois que a árvore terminar de tratar o clique.
const WM_REFRESH_SIDE: u32 = WM_APP + 2;

thread_local! {
    /// Divisória sendo arrastada (1 = esquerda, 2 = direita).
    static DRAG: Cell<u8> = const { Cell::new(0) };
}

fn on_bg() -> Color {
    pal().bg
}

fn on_bar() -> Color {
    pal().bar
}

// ---------- início ----------

fn register(name: &str, f: WNDPROC, icon: bool) {
    let class = wide(name);
    // SAFETY: nome vive durante a chamada; ícone 1 é o recurso embutido no executável.
    unsafe {
        const IMAGE_ICON: u32 = 1;
        const LR_SHARED: u32 = 0x8000;
        let load = |s: i32| {
            if icon {
                LoadImageW(
                    instance(),
                    std::ptr::without_provenance(1),
                    IMAGE_ICON,
                    s,
                    s,
                    LR_SHARED,
                )
            } else {
                null_mut()
            }
        };
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(f),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: instance(),
            hIcon: load(px(32)),
            hCursor: LoadCursorW(null_mut(), IDC_ARROW as *const u16),
            hbrBackground: null_mut(),
            lpszMenuName: null(),
            lpszClassName: class.as_ptr(),
            hIconSm: load(px(16)),
        };
        RegisterClassExW(&wc);
    }
}

pub fn run(open: Option<String>, deep: bool) {
    const PER_MONITOR_V2: isize = -4;
    // SAFETY: chamadas de inicialização, antes de qualquer janela.
    unsafe {
        SetProcessDpiAwarenessContext(PER_MONITOR_V2);
        gfx::set_dpi(GetDpiForSystem() as i32);
        let icc = INITCOMMONCONTROLSEX {
            dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_LISTVIEW_CLASSES | ICC_TREEVIEW_CLASSES | ICC_STANDARD_CLASSES,
        };
        InitCommonControlsEx(&icc);
    }
    com::init_ui_thread();
    gfx::start_gdiplus();
    gfx::load_theme();
    register(CLASS, guarded::<MainProc>, true);
    register(home::CLASS, guarded::<HomeProc>, false);
    register(details::CLASS, guarded::<DetailsProc>, false);

    let main = create(
        WS_EX_CONTROLPARENT,
        CLASS,
        "Lázaro",
        WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
        null_mut(),
        0,
    );
    if main.is_null() {
        return;
    }
    // SAFETY: janela recém-criada.
    unsafe {
        gfx::set_dpi(GetDpiForWindow(main) as i32);
    }
    place_on_screen(main);
    crate::state::start_jobs(main);
    set_wins(build(main));
    restyle();
    show_screen(Screen::Home);
    edit(|s| s.deep_wanted = deep);
    reload_devices();
    // SAFETY: janela válida.
    unsafe {
        ShowWindow(main, SW_SHOWNORMAL);
        UpdateWindow(main);
    }
    if let Some(spec) = open {
        open_spec(&spec);
    }
    pump(main);
}

/// Tamanho inicial: confortável, sem passar da área de trabalho.
fn place_on_screen(main: HWND) {
    const SPI_GETWORKAREA: u32 = 0x30;
    let mut wa = RECT::default();
    // SAFETY: estrutura de saída válida.
    unsafe {
        SystemParametersInfoW(SPI_GETWORKAREA, 0, (&raw mut wa).cast(), 0);
        let (w, h) = (px(1240).min(wa.w()), px(780).min(wa.h()));
        let (x, y) = (wa.left + (wa.w() - w) / 2, wa.top + (wa.h() - h) / 2);
        SetWindowPos(main, null_mut(), x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
    }
}

fn build(main: HWND) -> Wins {
    let b = |id, style, g, text: &str, bg| buttons::make(main, id, style, g, text, bg);
    let choice = |d: &str| Style::Choice { detail: d.into() };
    let panel = create(
        WS_EX_CONTROLPARENT,
        home::CLASS,
        "",
        WS_CHILD | WS_CLIPCHILDREN | WS_CLIPSIBLINGS | WS_VSCROLL,
        main,
        ID_PANEL,
    );
    let quick = b(
        ID_QUICK,
        choice("Lê os registros do disco e confere o que sobrou. Leva poucos minutos."),
        glyph::FLASH,
        "Análise rápida",
        on_bg,
    );
    let deep_mode = b(
        ID_DEEP_MODE,
        choice("Procura também pelo conteúdo, no espaço livre inteiro. Pode levar horas."),
        glyph::DEEP,
        "Análise profunda",
        on_bg,
    );
    let edit_style = WS_CHILD | WS_TABSTOP | WS_CLIPSIBLINGS | ES_AUTOHSCROLL;
    let search = create(0, "EDIT", "", edit_style, main, ID_SEARCH);
    let cue = wide("Pesquisar: nome, *.jpg, \"frase\", -excluir");
    send(search, EM_SETCUEBANNER, 1, cue.as_ptr() as isize);
    send(search, EM_SETLIMITTEXT, 200, 0);
    let details = create(
        WS_EX_CONTROLPARENT,
        details::CLASS,
        "",
        WS_CHILD | WS_CLIPCHILDREN | WS_CLIPSIBLINGS | WS_VSCROLL,
        main,
        ID_DETAILS,
    );
    let text = create(
        0,
        "EDIT",
        "",
        WS_CHILD | WS_TABSTOP | WS_VSCROLL | WS_CLIPSIBLINGS | ES_MULTILINE | ES_READONLY,
        details,
        ID_TEXT,
    );
    let hex = buttons::make(details, ID_HEX, Style::Link, "", "Ver bytes", on_bar);
    Wins {
        main,
        panel,
        quick,
        deep_mode,
        go: b(ID_GO, Style::Primary, "", "Escolha uma unidade", on_bar),
        image: b(
            ID_IMAGE,
            Style::Normal,
            glyph::FILE,
            "Abrir imagem de disco…",
            on_bg,
        ),
        reload: b(ID_RELOAD, Style::Icon, glyph::REFRESH, "Atualizar", on_bg),
        cancel: b(ID_CANCEL, Style::Normal, "", "Cancelar", on_bg),
        home: b(
            ID_HOME,
            Style::Icon,
            glyph::HOME,
            "Escolher unidade",
            on_bar,
        ),
        back: b(ID_BACK, Style::Icon, glyph::BACK, "Voltar", on_bar),
        fwd: b(ID_FWD, Style::Icon, glyph::FORWARD, "Avançar", on_bar),
        up: b(ID_UP, Style::Icon, glyph::UP, "Pasta acima", on_bar),
        search,
        clear: b(ID_CLEAR, Style::Icon, glyph::CLOSE, "Limpar pesquisa", card),
        f_kind: b(ID_F_KIND, Style::Chip, "", "Tipo", on_bar),
        f_size: b(ID_F_SIZE, Style::Chip, "", "Tamanho", on_bar),
        f_date: b(ID_F_DATE, Style::Chip, "", "Data", on_bar),
        f_state: b(ID_F_STATE, Style::Chip, "", "Condição", on_bar),
        f_source: b(ID_F_SOURCE, Style::Chip, "", "Origem", on_bar),
        f_reset: b(ID_F_RESET, Style::Link, "", "Limpar filtros", on_bar),
        v_list: b(ID_V_LIST, Style::Icon, glyph::DETAILS, "Detalhes", on_bar),
        v_tiles: b(ID_V_TILES, Style::Icon, glyph::TILES, "Miniaturas", on_bar),
        pane: b(
            ID_PANE,
            Style::Icon,
            glyph::PANE,
            "Painel de prévia",
            on_bar,
        ),
        t_folders: b(ID_T_FOLDERS, Style::Tab, "", "Pastas", on_bar),
        t_kinds: b(ID_T_KINDS, Style::Tab, "", "Tipos", on_bar),
        tree: side::create_tree(main, ID_TREE),
        list: list::create_list(main, ID_LIST),
        details,
        text,
        hex,
        why: b(ID_WHY, Style::Link, "", "Entenda o resultado", on_bg),
        deep: b(
            ID_DEEP,
            Style::Normal,
            glyph::DEEP,
            "Análise profunda",
            on_bg,
        ),
        save: b(ID_SAVE, Style::Primary, glyph::SAVE, "Recuperar…", on_bar),
        more: b(
            ID_MORE,
            Style::Icon,
            glyph::DOWN_SMALL,
            "Outras formas de recuperar",
            on_bar,
        ),
        halt: b(ID_HALT, Style::Normal, glyph::STOP, "Interromper", on_bar),
    }
}

fn card() -> Color {
    pal().card
}

/// Aplica cores e fontes do tema e da escala atuais.
fn restyle() {
    let w = wins();
    gfx::theme_frame(w.main);
    home::restyle();
    side::restyle(w.tree);
    list::restyle(w.list);
    details::restyle();
    send(w.search, WM_SETFONT, font(Font::Body) as usize, 1);
    invalidate(w.main);
}

fn pump(main: HWND) {
    // SAFETY: laço de mensagens padrão.
    unsafe {
        let mut m: MSG = std::mem::zeroed();
        while GetMessageW(&mut m, null_mut(), 0, 0) > 0 {
            if (m.message == WM_KEYDOWN || m.message == WM_SYSKEYDOWN)
                && (m.hwnd == main || IsChild(main, m.hwnd) != 0)
                && shortcut(m.wParam)
            {
                continue;
            }
            if IsDialogMessageW(main, &mut m) == 0 {
                TranslateMessage(&m);
                DispatchMessageW(&m);
            }
        }
    }
}

// ---------- geometria ----------

struct Geo {
    header: RECT,
    crumbs: RECT,
    search: RECT,
    filters: RECT,
    info: RECT,
    tabs: RECT,
    tree: RECT,
    split_l: RECT,
    list: RECT,
    split_r: RECT,
    details: RECT,
    bottom: RECT,
}

fn geometry() -> Geo {
    let r = client_rect(wins().main);
    let (left, right, off) = read(|s| (px(s.left), px(s.right), s.pane_off));
    let header = RECT::at(0, 0, r.w(), px(52));
    let filters = RECT::at(0, header.bottom, r.w(), px(44));
    let bottom = RECT::new(0, r.bottom - px(56), r.w(), r.bottom);
    let left = left.clamp(px(170), (r.w() / 3).max(px(170)));
    let right = if off {
        0
    } else {
        right.clamp(px(240), (r.w() * 2 / 5).max(px(240)))
    };
    let top = filters.bottom + 1;
    let gap = px(5);
    let tabs = RECT::at(0, top, left, px(38));
    let tree = RECT::new(px(6), tabs.bottom, left, bottom.top - 1);
    let split_l = RECT::new(left, top, left + gap, bottom.top - 1);
    let details = RECT::new(r.w() - right, top, r.w(), bottom.top - 1);
    let split_r = RECT::new(
        details.left - if off { 0 } else { gap },
        top,
        details.left,
        details.bottom,
    );
    let info = RECT::new(split_l.right, top, split_r.left, top + px(44));
    let list = RECT::new(split_l.right, info.bottom, split_r.left, bottom.top - 1);
    let sw = px(330).min(r.w() / 3);
    let search = RECT::at(r.w() - sw - px(12), px(9), sw, px(34));
    let crumbs = RECT::new(px(172), px(9), search.left - px(12), px(43));
    Geo {
        header,
        crumbs,
        search,
        filters,
        info,
        tabs,
        tree,
        split_l,
        list,
        split_r,
        details,
        bottom,
    }
}

pub fn layout() {
    match read(|s| s.screen) {
        Screen::Home => layout_home(),
        Screen::Busy => layout_busy(),
        Screen::Results => layout_results(),
    }
    invalidate(wins().main);
}

fn layout_home() {
    let w = wins();
    let r = client_rect(w.main);
    let m = px(32);
    let iw = buttons::width(w.image);
    place(w.image, RECT::at(r.w() - m - iw, px(34), iw, px(36)));
    place(
        w.reload,
        RECT::at(r.w() - m - iw - px(44), px(34), px(36), px(36)),
    );
    let foot = r.bottom - px(150);
    place(w.panel, RECT::new(m, px(104), r.w() - m, foot));
    home::layout();
    let gw = buttons::width(w.go).clamp(px(200), px(340));
    let cw = ((r.w() - m * 2 - gw - px(24)) / 2).clamp(px(180), px(420));
    let y = foot + px(40);
    let ch = px(76);
    place(w.quick, RECT::at(m, y, cw, ch));
    place(w.deep_mode, RECT::at(m + cw + px(12), y, cw, ch));
    place(
        w.go,
        RECT::at(r.w() - m - gw, y + (ch - px(44)) / 2, gw, px(44)),
    );
}

fn layout_busy() {
    let w = wins();
    let r = client_rect(w.main);
    let bw = px(120);
    let y = r.h() / 2 + px(110);
    place(w.cancel, RECT::at((r.w() - bw) / 2, y, bw, px(36)));
}

fn layout_results() {
    let w = wins();
    let g = geometry();
    let y = px(8);
    let mut x = px(10);
    for h in [w.home, w.back, w.fwd, w.up] {
        place(h, RECT::at(x, y, px(36), px(36)));
        x += px(40);
    }
    let s = g.search;
    let th = px(20);
    place(
        w.search,
        RECT::new(
            s.left + px(36),
            s.top + (s.h() - th) / 2,
            s.right - px(36),
            s.top + (s.h() - th) / 2 + th,
        ),
    );
    place(
        w.clear,
        RECT::new(
            s.right - px(32),
            s.top + px(3),
            s.right - px(4),
            s.bottom - px(3),
        ),
    );
    layout_filters(&g);
    let t = g.tabs;
    let half = t.w() / 2;
    place(w.t_folders, RECT::at(t.left, t.top, half, t.h()));
    place(w.t_kinds, RECT::at(t.left + half, t.top, half, t.h()));
    place(w.tree, g.tree);
    place(w.list, g.list);
    place(w.details, g.details);
    details::layout();
    list::fit();
    let b = g.bottom;
    let sw = buttons::width(w.save).max(px(170));
    let (by, bh) = (b.top + px(9), px(38));
    let more = RECT::at(b.right - px(46), by, px(34), bh);
    place(w.more, more);
    place(w.save, RECT::at(more.left - sw - px(4), by, sw, bh));
    let hw = buttons::width(w.halt);
    place(w.halt, RECT::at(b.right - hw - px(12), by, hw, bh));
    layout_info(&g);
}

fn layout_filters(g: &Geo) {
    let w = wins();
    let (y, h) = (g.filters.top + px(6), px(32));
    let by_kind = read(|s| s.kinds_tab);
    let mut x = px(12);
    for c in [
        w.f_kind, w.f_size, w.f_date, w.f_state, w.f_source, w.f_reset,
    ] {
        if c == w.f_kind && by_kind {
            continue; // a lateral já escolhe o tipo
        }
        let cw = buttons::width(c);
        place(c, RECT::at(x, y, cw, h));
        x += cw + px(8);
    }
    let mut x = g.filters.right - px(12);
    for c in [w.pane, w.v_tiles, w.v_list] {
        x -= px(36);
        place(c, RECT::at(x, y - px(2), px(36), px(36)));
        x -= px(4);
    }
}

fn layout_info(g: &Geo) {
    let w = wins();
    let r = g.info;
    let (dw, ww) = (buttons::width(w.deep), buttons::width(w.why));
    let y = r.top + px(6);
    place(w.deep, RECT::at(r.right - dw - px(10), y, dw, px(32)));
    let x = r.right - dw - ww - px(22);
    place(w.why, RECT::at(x, y, ww, px(32)));
    // sem espaço, some (o resumo também está no menu de contexto)
    show(
        w.why,
        read(|s| s.screen == Screen::Results) && x > r.left + px(8),
    );
}

/// Mostra os controles da tela pedida e esconde os das outras.
fn show_screen(screen: Screen) {
    edit(|s| s.screen = screen);
    let w = wins();
    let all = [
        (
            Screen::Home,
            vec![w.panel, w.quick, w.deep_mode, w.go, w.image, w.reload],
        ),
        (Screen::Busy, vec![w.cancel]),
        (
            Screen::Results,
            vec![
                w.home,
                w.back,
                w.fwd,
                w.up,
                w.search,
                w.clear,
                w.f_kind,
                w.f_size,
                w.f_date,
                w.f_state,
                w.f_source,
                w.f_reset,
                w.v_list,
                w.v_tiles,
                w.pane,
                w.t_folders,
                w.t_kinds,
                w.tree,
                w.list,
                w.details,
                w.why,
                w.deep,
                w.save,
                w.more,
                w.halt,
            ],
        ),
    ];
    layout();
    for (s, hs) in &all {
        for h in hs {
            show(*h, *s == screen);
        }
    }
    if screen == Screen::Results {
        show(w.details, read(|s| !s.pane_off));
        sync_bars();
        refresh_bottom();
    }
    let title = read(|s| match (&s.an, screen) {
        (Some(a), Screen::Results) => format!("{} - Lázaro", a.title),
        _ => "Lázaro".into(),
    });
    set_text(w.main, &title);
    focus(match screen {
        Screen::Home => w.panel,
        Screen::Busy => w.cancel,
        Screen::Results => w.list,
    });
    layout();
}

// ---------- análise ----------

fn reload_devices() {
    let busy = edit(|s| std::mem::replace(&mut s.listing, true));
    if busy {
        return;
    }
    if let Some(p) = post() {
        jobs::list_devices(&p);
    }
    invalidate(wins().panel);
}

/// Abre o que veio na linha de comando.
fn open_spec(spec: &str) {
    let device = lazaro_io::parse_drive_letter(spec).is_some()
        || spec.starts_with(r"\\.\")
        || spec.starts_with(r"\\?\");
    if !device {
        begin(Source::Image(PathBuf::from(spec)));
        return;
    }
    let letter = lazaro_io::parse_drive_letter(spec);
    let found = lazaro_io::list_devices()
        .into_iter()
        .find(|d| d.path.eq_ignore_ascii_case(spec) || (letter.is_some() && d.letter() == letter));
    if let Some(d) = found {
        begin(Source::Device(d));
    }
}

/// Começa a analisar; pede administrador ao Windows quando for preciso.
fn begin(source: Source) {
    let main = wins().main;
    if let Source::Device(d) = &source {
        if !is_elevated() {
            let deep = read(|s| s.deep_wanted);
            let args = format!(
                "--abrir \"{}\"{}",
                d.letter().map_or(d.path.clone(), |c| format!("{c}:")),
                if deep { " --profunda" } else { "" }
            );
            let exe = std::env::current_exe().unwrap_or_default();
            if shell_execute(main, "runas", &exe.display().to_string(), &args) {
                // SAFETY: a nova janela, com permissão, assume daqui.
                unsafe {
                    DestroyWindow(main);
                }
            } else {
                alert(
                    main,
                    "Sem permissão para ler a unidade",
                    "Ler arquivos apagados exige permissão de administrador. Clique em Analisar \
                     de novo e responda Sim à pergunta do Windows.",
                );
            }
            return;
        }
    }
    let name = match &source {
        Source::Device(d) => device_title(d),
        Source::Image(p) => p
            .file_name()
            .map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into()),
    };
    let stop = Stop::default();
    edit(|s| {
        s.reset();
        s.source = Some(source.clone());
        s.source_name = name;
        s.stop = stop.clone();
        s.stage = Some(Stage::Opening);
        s.started = Some(Instant::now());
        s.filter = Filter::default();
    });
    set_text(wins().search, "");
    show_screen(Screen::Busy);
    set_timer(main, T_CLOCK, 1000);
    if let Some(p) = post() {
        jobs::run_analysis(&p, source, stop);
    }
}

fn analyzed(r: Result<(std::sync::Arc<lazaro_app::Location>, lazaro_app::Analysis), OpenError>) {
    let main = wins().main;
    kill_timer(main, T_CLOCK);
    if read(|s| s.screen != Screen::Busy) {
        return; // cancelada
    }
    let (loc, an) = match r {
        Ok(x) => x,
        Err(e) => {
            edit(State::reset);
            show_screen(Screen::Home);
            home::mark();
            if e.message != "cancelado" {
                alert(main, "Não foi possível analisar", &e.message);
            }
            return;
        }
    };
    let unknown = an.source_is_unknown();
    let live = loc.is_shadow();
    let deep = edit(|s| {
        s.parts = Some(an.parts.clone().into());
        s.loc = Some(loc);
        s.an = Some(an);
        s.scope = Some(Scope::Folder(0));
        s.sort = Some((SortKey::Name, false));
        if live {
            s.filter.show = Show::All;
        }
        s.refresh();
        s.deep_wanted
    });
    list::set_mode(read(|s| s.tiles));
    show_screen(Screen::Results);
    side::rebuild();
    list::columns();
    list::reload(true);
    details::refresh();
    if deep || unknown {
        start_deep();
    }
}

fn go_home() {
    if read(|s| s.saving.is_some()) {
        alert(
            wins().main,
            "Há uma gravação em andamento",
            "Espere terminar ou interrompa antes de sair desta análise.",
        );
        return;
    }
    crate::state::with_loader(|l| l.clear_thumbs());
    edit(State::reset);
    show_screen(Screen::Home);
    home::mark();
    reload_devices();
}

// ---------- análise profunda ----------

fn start_deep() {
    let stop = Stop::default();
    let job = edit(|s| {
        if s.deep.is_some() {
            return None;
        }
        let a = s.an.as_ref()?;
        let plan = a.deep_plan();
        s.deep = Some(DeepRun {
            progress: DeepProgress {
                total: plan.total,
                ..Default::default()
            },
            started: Instant::now(),
            stop: stop.clone(),
            index: DeepIndex::new(a),
            shown: Instant::now(),
            dirty: false,
        });
        Some((s.loc.clone()?, plan))
    });
    if let (Some((loc, plan)), Some(p)) = (job, post()) {
        jobs::run_deep(&p, loc, plan, stop);
    }
    sync_bars();
    layout();
}

fn deep_event(e: DeepEvent) {
    let refresh = edit(|s| {
        let State { deep, an, .. } = s;
        let (Some(d), Some(a)) = (deep.as_mut(), an.as_mut()) else {
            return false;
        };
        match e {
            DeepEvent::Progress(p) => d.progress = p,
            DeepEvent::Found(v) => d.dirty |= a.add_deep(v, &mut d.index) > 0,
            DeepEvent::Old(v) => d.dirty |= a.add_old(v) > 0,
        }
        let due = d.dirty && d.shown.elapsed() > Duration::from_millis(1500);
        if due {
            d.dirty = false;
            d.shown = Instant::now();
        }
        due
    });
    if refresh {
        refresh_data();
    }
    invalidate_rect(wins().main, geometry().info);
}

fn deep_ended(r: Result<DeepProgress, String>) {
    let stopped = edit(|s| {
        let stopped = s.deep.take().is_some_and(|d| d.stop.is_set());
        s.deep_done = !stopped && r.is_ok();
        stopped
    });
    if read(|s| s.an.is_none()) {
        return;
    }
    refresh_data();
    sync_bars();
    layout();
    if let (Err(m), false) = (r, stopped) {
        alert(wins().main, "A análise profunda parou", &m);
    }
}

/// Chegaram dados novos: refaz tudo sem perder o lugar nem a seleção.
fn refresh_data() {
    let keep: HashSet<Row2> = list::selected_rows().into_iter().map(Row2::from).collect();
    let focus = list::focused_row().and_then(|i| read(|s| s.rows.get(i).copied()));
    let changed = edit(|s| {
        let old = std::mem::take(&mut s.rows);
        s.refresh();
        old != s.rows
    });
    side::update();
    if changed {
        list::reload(false);
        list::restore(&keep, focus);
    } else {
        invalidate(wins().list);
    }
    refresh_bottom();
    invalidate(wins().main);
}

// ---------- navegação ----------

/// Vai para uma pasta ou tipo. `remember` guarda o lugar atual para o botão Voltar.
pub fn go(to: Scope, remember: bool) {
    let moved = edit(|s| {
        if s.scope.as_ref() == Some(&to) {
            return false;
        }
        if let (Some(old), true) = (s.scope.take(), remember) {
            s.back.push(old);
            s.forward.clear();
        }
        s.kinds_tab = !to.is_folder();
        s.scope = Some(to);
        s.refresh();
        true
    });
    if moved {
        crate::state::with_loader(|l| l.clear_thumbs());
        list::columns();
        list::reload(true);
        sync_bars();
        layout_filters(&geometry());
        // SAFETY: mensagem para a própria janela, sem ponteiros.
        unsafe {
            PostMessageW(wins().main, WM_REFRESH_SIDE, 0, 0);
        }
        selection_changed();
        invalidate(wins().main);
    }
}

fn go_back(forward: bool) {
    let to = edit(|s| {
        let to = if forward {
            s.forward.pop()
        } else {
            s.back.pop()
        }?;
        let here = s.scope.clone();
        if let Some(h) = here {
            if forward {
                s.back.push(h);
            } else {
                s.forward.push(h);
            }
        }
        Some(to)
    });
    if let Some(to) = to {
        let tab = read(|s| s.kinds_tab);
        go(to, false);
        if tab != read(|s| s.kinds_tab) {
            side::rebuild();
        }
    }
}

fn go_up() {
    let here = read(|s| s.folder());
    let up = read(|s| match &s.scope {
        Some(Scope::Folder(0)) | Some(Scope::AllKinds) | None => None,
        Some(Scope::Folder(n)) => {
            let a = s.an.as_ref()?;
            Some(Scope::Folder(a.tree.node(*n)?.parent))
        }
        Some(Scope::Kind(_)) => Some(Scope::AllKinds),
        Some(Scope::Ext(k, _)) => Some(Scope::Kind(*k)),
    });
    if let Some(u) = up {
        let folder = u.is_folder();
        go(u, true);
        if folder {
            list::select_row(Row::Folder(here));
        }
    }
}

/// Enter ou clique duplo.
pub fn open_focused() {
    let rows = list::selected_rows();
    match rows.as_slice() {
        [Row::Folder(n)] => go(Scope::Folder(*n), true),
        [Row::Item(_)] if read(|s| s.pane_off) => toggle_pane(),
        _ => {}
    }
}

fn set_tab(kinds: bool) {
    if read(|s| s.kinds_tab) == kinds {
        return;
    }
    let to = if kinds {
        Scope::AllKinds
    } else {
        // volta à última pasta visitada
        read(|s| s.back.iter().rev().find(|x| x.is_folder()).cloned()).unwrap_or(Scope::Folder(0))
    };
    go(to, true);
    side::rebuild();
}

pub fn sort_by(key: SortKey) {
    let keep: HashSet<Row2> = list::selected_rows().into_iter().map(Row2::from).collect();
    edit(|s| {
        let desc = match s.sort {
            Some((k, d)) if k == key => !d,
            _ => matches!(key, SortKey::Size | SortKey::Modified),
        };
        s.sort = Some((key, desc));
        s.list_rows();
    });
    list::reload(false);
    list::restore(&keep, None);
    // SAFETY: cabeçalho da própria lista.
    invalidate(send(wins().list, LVM_GETHEADER, 0, 0) as HWND);
}

pub fn selection_changed() {
    set_timer(wins().main, T_SELECT, 60);
}

// ---------- filtros ----------

fn set_filter(f: impl FnOnce(&mut Filter)) {
    edit(|s| {
        f(&mut s.filter);
        s.refresh();
    });
    list::columns();
    list::reload(true);
    side::update();
    sync_bars();
    selection_changed();
    layout();
}

const KB: u64 = 1024;
const MB: u64 = 1024 * KB;
const GB: u64 = 1024 * MB;

const SIZES: [(&str, Option<u64>, Option<u64>); 8] = [
    ("Qualquer tamanho", None, None),
    ("Até 100 KB", None, Some(100 * KB)),
    ("De 100 KB a 1 MB", Some(100 * KB), Some(MB)),
    ("De 1 a 10 MB", Some(MB), Some(10 * MB)),
    ("De 10 a 100 MB", Some(10 * MB), Some(100 * MB)),
    ("De 100 MB a 1 GB", Some(100 * MB), Some(GB)),
    ("Mais de 1 GB", Some(GB), None),
    ("Mais de 2 GB", Some(2 * GB), None),
];

/// Dias atrás: (texto, a partir de, antes de).
const DATES: [(&str, Option<u64>, Option<u64>); 7] = [
    ("Qualquer data", None, None),
    ("Últimas 24 horas", Some(1), None),
    ("Últimos 7 dias", Some(7), None),
    ("Últimos 30 dias", Some(30), None),
    ("Últimos 12 meses", Some(365), None),
    ("Há mais de 1 ano", None, Some(365)),
    ("Há mais de 3 anos", None, Some(3 * 365)),
];

const STATES: [(&str, Show); 4] = [
    ("Com conteúdo para recuperar", Show::Recoverable),
    ("Só condição ótima ou boa", Show::Best),
    ("Perdidos (só o nome restou)", Show::Lost),
    ("Tudo", Show::All),
];

const SOURCES: [(&str, From); 4] = [
    ("Qualquer origem", From::Any),
    ("Passaram pela Lixeira", From::Recycled),
    ("Com o nome original", From::Named),
    ("Encontrados pelo conteúdo", From::Content),
];

fn days_ago(d: u64) -> FileTime {
    const DAY: u64 = 86_400 * 10_000_000;
    // arredonda para o dia, para o filtro escolhido ser reconhecido depois
    let now = lazaro_io::now().0;
    FileTime((now / DAY).saturating_sub(d) * DAY)
}

fn size_choice(f: &Filter) -> usize {
    SIZES
        .iter()
        .position(|x| x.1 == f.min_size && x.2 == f.max_size)
        .unwrap_or(0)
}

fn date_choice(f: &Filter) -> usize {
    DATES
        .iter()
        .position(|x| x.1.map(days_ago) == f.after && x.2.map(days_ago) == f.before)
        .unwrap_or(0)
}

/// Menu logo abaixo de um botão. Devolve a posição escolhida.
fn menu(below: HWND, items: &[(String, bool)]) -> Option<usize> {
    let mut r = RECT::default();
    // SAFETY: menu criado, usado e destruído aqui; textos copiados pelo Windows.
    unsafe {
        GetWindowRect(below, &mut r);
        let m = CreatePopupMenu();
        for (i, (t, on)) in items.iter().enumerate() {
            if t.is_empty() {
                AppendMenuW(m, MF_SEPARATOR, 0, null());
                continue;
            }
            let w = wide(t);
            let flags = MF_STRING | if *on { MF_CHECKED } else { 0 };
            AppendMenuW(m, flags, i + 1, w.as_ptr());
        }
        let n = TrackPopupMenu(
            m,
            TPM_RETURNCMD | TPM_NONOTIFY,
            r.left,
            r.bottom + px(2),
            0,
            wins().main,
            null(),
        );
        DestroyMenu(m);
        usize::try_from(n - 1).ok()
    }
}

fn filter_kind() {
    let w = wins();
    let (kinds, now) = read(|s| (s.view.kinds.clone(), s.filter.kinds));
    let mut items = vec![("Todos os tipos".to_string(), now == 0)];
    for k in &kinds {
        items.push((
            format!("{}  ({})", k.kind.label(), fmt::count(u64::from(k.count))),
            now & k.kind.bit() != 0,
        ));
    }
    if let Some(i) = menu(w.f_kind, &items) {
        let bit = i
            .checked_sub(1)
            .and_then(|i| kinds.get(i))
            .map_or(0, |k| k.kind.bit());
        set_filter(|f| f.kinds = if bit == 0 { 0 } else { f.kinds ^ bit });
    }
}

fn filter_size() {
    let now = read(|s| size_choice(&s.filter));
    let items: Vec<_> = SIZES
        .iter()
        .enumerate()
        .map(|(i, x)| (x.0.to_string(), i == now))
        .collect();
    if let Some((_, min, max)) = menu(wins().f_size, &items).and_then(|i| SIZES.get(i)) {
        set_filter(|f| {
            f.min_size = *min;
            f.max_size = *max;
        });
    }
}

fn filter_date() {
    let now = read(|s| date_choice(&s.filter));
    let items: Vec<_> = DATES
        .iter()
        .enumerate()
        .map(|(i, x)| (x.0.to_string(), i == now))
        .collect();
    if let Some((_, from, to)) = menu(wins().f_date, &items).and_then(|i| DATES.get(i)) {
        set_filter(|f| {
            f.after = from.map(days_ago);
            f.before = to.map(days_ago);
        });
    }
}

fn filter_state() {
    let now = read(|s| s.filter.show);
    let items: Vec<_> = STATES
        .iter()
        .map(|x| (x.0.to_string(), x.1 == now))
        .collect();
    if let Some((_, v)) = menu(wins().f_state, &items).and_then(|i| STATES.get(i)) {
        set_filter(|f| f.show = *v);
    }
}

fn filter_source() {
    let now = read(|s| s.filter.source);
    let items: Vec<_> = SOURCES
        .iter()
        .map(|x| (x.0.to_string(), x.1 == now))
        .collect();
    if let Some((_, v)) = menu(wins().f_source, &items).and_then(|i| SOURCES.get(i)) {
        set_filter(|f| f.source = *v);
    }
}

fn reset_filters() {
    let show = read(|s| {
        if s.loc.as_ref().is_some_and(|l| l.is_shadow()) {
            Show::All
        } else {
            Show::Recoverable
        }
    });
    set_text(wins().search, "");
    kill_timer(wins().main, T_SEARCH);
    set_filter(|f| {
        *f = Filter {
            show,
            ..Filter::default()
        }
    });
}

/// Textos e luzes dos botões conforme o estado.
fn sync_bars() {
    let w = wins();
    let f = read(|s| s.filter.clone());
    let kinds: Vec<&str> = Kind::ALL
        .iter()
        .filter(|k| f.kinds & k.bit() != 0)
        .map(|k| k.label())
        .collect();
    let kind = match kinds.as_slice() {
        [] => "Tipo".to_string(),
        [one] => (*one).to_string(),
        v => format!("{} tipos", v.len()),
    };
    buttons::set(w.f_kind, &kind, f.kinds != 0);
    let i = size_choice(&f);
    let t = SIZES.get(i).filter(|_| i > 0).map_or("Tamanho", |x| x.0);
    buttons::set(w.f_size, t, i > 0);
    let i = date_choice(&f);
    let t = DATES.get(i).filter(|_| i > 0).map_or("Data", |x| x.0);
    buttons::set(w.f_date, t, i > 0);
    let (t, on) = match f.show {
        Show::Recoverable => ("Com conteúdo", false),
        Show::Best => ("Ótima ou boa", true),
        Show::Lost => ("Perdidos", true),
        Show::All => ("Com e sem conteúdo", true),
    };
    buttons::set(w.f_state, t, on);
    let t = SOURCES
        .iter()
        .find(|x| x.1 == f.source && f.source != From::Any)
        .map_or("Origem", |x| x.0);
    buttons::set(w.f_source, t, f.source != From::Any);
    let (screen, kinds_scope) = read(|s| (s.screen, s.kinds_tab));
    if screen != Screen::Results {
        return;
    }
    show(w.f_reset, f.is_narrowing() || f.show != Show::Recoverable);
    show(w.f_kind, !kinds_scope);
    show(w.clear, !f.text.is_empty());
    let (back, fwd, up) = read(|s| {
        let top = matches!(
            s.scope,
            Some(Scope::Folder(0)) | Some(Scope::AllKinds) | None
        );
        (!s.back.is_empty(), !s.forward.is_empty(), !top)
    });
    enable(w.back, back);
    enable(w.fwd, fwd);
    enable(w.up, up);
    let (tiles, off, tab) = read(|s| (s.tiles, s.pane_off, s.kinds_tab));
    buttons::set_on(w.v_list, !tiles);
    buttons::set_on(w.v_tiles, tiles);
    buttons::set_on(w.pane, !off);
    buttons::set_on(w.t_folders, !tab);
    buttons::set_on(w.t_kinds, tab);
    let (running, done) = read(|s| (s.deep.is_some(), s.deep_done));
    let (t, g) = if running {
        ("Parar", glyph::STOP)
    } else if done {
        ("Profunda concluída", glyph::CHECK)
    } else {
        ("Análise profunda", glyph::DEEP)
    };
    buttons::set(w.deep, t, false);
    buttons::set_glyph(w.deep, g);
    enable(w.deep, running || !done);
}

/// Resumo da seleção e botões de gravação.
pub fn refresh_bottom() {
    let w = wins();
    let (saving, n) = read(|s| (s.saving.is_some(), s.shown.count));
    let results = read(|s| s.screen == Screen::Results);
    show(w.save, results && !saving);
    show(w.more, results && !saving);
    show(w.halt, results && saving);
    let t = match n {
        0 | 1 => "Recuperar…".to_string(),
        n => format!("Recuperar {} itens…", fmt::count(n as u64)),
    };
    buttons::set(w.save, &t, false);
    enable(w.save, n > 0);
    enable(w.more, n > 0);
    layout_results_bottom();
}

fn layout_results_bottom() {
    let w = wins();
    let b = geometry().bottom;
    let sw = buttons::width(w.save).max(px(170));
    let (by, bh) = (b.top + px(9), px(38));
    place(w.save, RECT::at(b.right - px(46) - sw - px(4), by, sw, bh));
    invalidate_rect(w.main, b);
}

fn toggle_pane() {
    let off = edit(|s| {
        s.pane_off = !s.pane_off;
        // a prévia é pedida de novo quando o painel volta
        s.shown.row = None;
        s.pane_off
    });
    show(wins().details, !off);
    layout();
    sync_bars();
    details::refresh();
}

fn set_tiles(tiles: bool) {
    if read(|s| s.tiles) == tiles {
        return;
    }
    let keep: HashSet<Row2> = list::selected_rows().into_iter().map(Row2::from).collect();
    edit(|s| s.tiles = tiles);
    list::set_mode(tiles);
    list::restore(&keep, None);
    sync_bars();
}

// ---------- outras ações ----------

fn explain_result() {
    let Some((lines, biggest, notes)) = read(|s| {
        let a = s.an.as_ref()?;
        let big: Vec<String> = a
            .largest(8)
            .into_iter()
            .filter_map(|i| a.item(i))
            .map(|it| {
                format!(
                    "{}  {}  ({})",
                    fmt::size(it.shown_size()),
                    it.name,
                    it.condition.label().to_lowercase()
                )
            })
            .collect();
        let names = a
            .by_condition()
            .iter()
            .any(|(c, n, _)| *c == Condition::NameOnly && *n > 0);
        Some((explain::summary(a), big, names))
    }) else {
        return;
    };
    let mut text = lines.join("\n");
    if !biggest.is_empty() {
        text.push_str("\n\nMaiores arquivos apagados encontrados:\n");
        text.push_str(&biggest.join("\n"));
    }
    if notes {
        text.push_str(
            "\n\nUm arquivo grande que você lembra e não está aqui provavelmente teve o registro \
             reaproveitado pelo Windows. A análise profunda procura pelo conteúdo.",
        );
    }
    let d = Dialog {
        icon: IDI_INFO,
        title: "O que esta análise encontrou",
        text: &text,
        more: "",
        buttons: &["Mostrar os perdidos", "Fechar"],
        default: 1,
    };
    if dialog(wins().main, &d) == Some(0) {
        set_filter(|f| {
            *f = Filter {
                show: Show::Lost,
                ..Filter::default()
            }
        });
        set_text(wins().search, "");
    }
}

fn save_menu() {
    let items = [
        ("Recuperar num ZIP ou arquivo único…".to_string(), false),
        ("Recuperar soltos numa pasta…".to_string(), false),
    ];
    match menu(wins().more, &items) {
        Some(0) => saving::start(How::Auto),
        Some(1) => saving::start(How::Loose),
        _ => {}
    }
}

/// Menu do botão direito na lista.
fn context_menu(x: i32, y: i32) {
    let main = wins().main;
    let rows = list::selected_rows();
    let one_item = matches!(rows.as_slice(), [Row::Item(_)]);
    let one_folder = matches!(rows.as_slice(), [Row::Folder(_)]);
    let flat = read(|s| s.flat);
    let any = !rows.is_empty();
    let items: [(&str, bool); 9] = [
        ("Recuperar…", any),
        ("Recuperar soltos numa pasta…", any),
        ("", true),
        ("Abrir", one_folder),
        ("Ir para a pasta do arquivo", one_item && flat),
        ("Copiar nome e caminho", any),
        ("Selecionar tudo", true),
        ("", true),
        ("Entenda o resultado", true),
    ];
    // SAFETY: menu criado, usado e destruído aqui.
    let n = unsafe {
        let mut p = POINT { x, y };
        if (x, y) == (-1, -1) {
            GetCursorPos(&mut p);
        }
        let m = CreatePopupMenu();
        for (i, (t, on)) in items.iter().enumerate() {
            let w = wide(t);
            let f = match (t.is_empty(), on) {
                (true, _) => MF_SEPARATOR,
                (_, true) => MF_STRING,
                _ => MF_STRING | MF_GRAYED,
            };
            AppendMenuW(m, f, i + 1, w.as_ptr());
        }
        let n = TrackPopupMenu(m, TPM_RETURNCMD | TPM_NONOTIFY, p.x, p.y, 0, main, null());
        DestroyMenu(m);
        n
    };
    match n {
        1 => saving::start(How::Auto),
        2 => saving::start(How::Loose),
        4 => open_focused(),
        5 => {
            if let Some(r) = rows.first().copied() {
                if let Some(n) = read(|s| s.item(r).map(|i| i.node)) {
                    set_text(wins().search, "");
                    kill_timer(main, T_SEARCH);
                    edit(|s| s.filter.text.clear());
                    go(Scope::Folder(n), true);
                    edit(State::refresh);
                    list::columns();
                    list::reload(true);
                    side::rebuild();
                    sync_bars();
                    list::select_row(r);
                }
            }
        }
        6 => {
            let t = read(|s| {
                let Some(a) = &s.an else {
                    return String::new();
                };
                let v: Vec<String> = rows
                    .iter()
                    .map(|r| match r {
                        Row::Folder(n) => a.tree.path(*n, &a.title),
                        Row::Item(_) => s.item(*r).map_or(String::new(), |i| {
                            format!("{}\\{}", a.tree.path(i.node, &a.title), i.name)
                        }),
                    })
                    .collect();
                v.join("\r\n")
            });
            copy_text(main, &t);
        }
        7 => list::select_all(),
        9 => explain_result(),
        _ => {}
    }
}

fn command(id: usize, code: u16) {
    let w = wins();
    if id >= home::ID_DRIVE {
        let i = id - home::ID_DRIVE;
        let again = edit(|s| s.chosen.replace(i) == Some(i));
        home::mark();
        layout();
        if again {
            focus(w.go);
        }
        return;
    }
    match id {
        ID_QUICK | ID_DEEP_MODE => {
            edit(|s| s.deep_wanted = id == ID_DEEP_MODE);
            home::mark();
        }
        ID_GO => {
            let d = read(|s| s.chosen.and_then(|i| s.devices.get(i).cloned()));
            if let Some(d) = d {
                begin(Source::Device(d));
            }
        }
        ID_IMAGE => {
            let filters = [
                (
                    "Imagens de disco",
                    "*.img;*.dd;*.raw;*.bin;*.iso;*.001;*.vhd",
                ),
                ("Todos os arquivos", "*.*"),
            ];
            let t = "Abrir imagem de disco";
            if let Some(p) = pick(w.main, Pick::Open, t, "", &filters) {
                begin(Source::Image(p));
            }
        }
        ID_RELOAD => reload_devices(),
        ID_CANCEL => {
            read(|s| s.stop.set());
            edit(State::reset);
            kill_timer(w.main, T_CLOCK);
            show_screen(Screen::Home);
            home::mark();
        }
        ID_HOME => go_home(),
        ID_BACK => go_back(false),
        ID_FWD => go_back(true),
        ID_UP => go_up(),
        ID_SEARCH if code == EN_CHANGE => {
            if read(|s| s.screen == Screen::Results) {
                set_timer(w.main, T_SEARCH, 180);
            }
        }
        ID_SEARCH if code == EN_SETFOCUS || code == EN_KILLFOCUS => {
            invalidate_rect(w.main, geometry().search);
        }
        ID_CLEAR => {
            set_text(w.search, "");
            focus(w.search);
        }
        ID_F_KIND => filter_kind(),
        ID_F_SIZE => filter_size(),
        ID_F_DATE => filter_date(),
        ID_F_STATE => filter_state(),
        ID_F_SOURCE => filter_source(),
        ID_F_RESET => reset_filters(),
        ID_V_LIST => set_tiles(false),
        ID_V_TILES => set_tiles(true),
        ID_PANE => toggle_pane(),
        ID_T_FOLDERS => set_tab(false),
        ID_T_KINDS => set_tab(true),
        ID_HEX => details::toggle_hex(),
        ID_WHY => explain_result(),
        ID_DEEP => {
            let running = read(|s| {
                if let Some(d) = &s.deep {
                    d.stop.set();
                }
                s.deep.is_some()
            });
            if !running {
                start_deep();
            }
        }
        ID_SAVE => saving::start(How::Auto),
        ID_MORE => save_menu(),
        ID_HALT => read(|s| {
            if let Some(v) = &s.saving {
                v.stop.set();
            }
        }),
        _ => {}
    }
}

/// Atalhos de teclado. `true` = tratado.
fn shortcut(key: usize) -> bool {
    if read(|s| s.screen != Screen::Results) {
        return false;
    }
    let w = wins();
    let (ctrl, alt) = (key_down(VK_CONTROL), key_down(VK_MENU));
    let at = focused();
    let in_text = at == w.search || at == w.text;
    match key {
        0x46 if ctrl => {
            focus(w.search);
            send(w.search, EM_SETSEL, 0, -1);
        }
        0x41 if ctrl && !in_text => {
            focus(w.list);
            list::select_all();
        }
        0x53 | 0x45 if ctrl => saving::start(How::Auto),
        VK_LEFT if alt => go_back(false),
        VK_RIGHT if alt => go_back(true),
        VK_UP if alt => go_up(),
        VK_BACK if at == w.list || at == w.tree => go_up(),
        VK_F5 => {
            if let Some(s) = read(|s| s.source.clone()) {
                if read(|s| s.saving.is_none()) {
                    begin(s);
                }
            }
        }
        VK_RETURN if at == w.list => open_focused(),
        VK_RETURN if at == w.search => focus(w.list),
        VK_DOWN if at == w.search => focus(w.list),
        VK_ESCAPE if at == w.search => {
            set_text(w.search, "");
        }
        VK_ESCAPE => {}
        _ => return false,
    }
    true
}

// ---------- desenho ----------

fn draw(c: &Canvas, area: RECT) {
    match read(|s| s.screen) {
        Screen::Home => draw_home(c, area),
        Screen::Busy => draw_busy(c, area),
        Screen::Results => draw_results(c, area),
    }
}

fn draw_home(c: &Canvas, area: RECT) {
    let p = pal();
    let r = client_rect(wins().main);
    c.fill(area, p.bg);
    let m = px(32);
    let line = |y: i32, h: i32| RECT::new(m, px(y), r.w() - px(260), px(y + h));
    c.text("Lázaro", line(24, 40), Font::Big, p.text, Align::Left);
    c.text(
        "Em qual unidade estavam os arquivos apagados?",
        line(62, 24),
        Font::Body,
        p.dim,
        Align::Left,
    );
    let foot = RECT::new(0, r.bottom - px(150), r.w(), r.bottom);
    c.fill(foot, p.bg);
    c.fill(RECT::at(m, foot.top, r.w() - m * 2, 1), p.line);
    let t = RECT::at(m, foot.top + px(10), r.w() - m * 2, px(24));
    c.text("Tipo de análise", t, Font::Strong, p.text, Align::Left);
    let safe = "O Lázaro só lê a unidade. Nada é gravado até você mandar recuperar.";
    c.text(safe, t, Font::Small, p.dim, Align::Right);
}

fn draw_bar(c: &Canvas, r: RECT, done: u64, total: u64) {
    let p = pal();
    c.round(r, r.h() / 2, Some(p.line), None);
    if total == 0 {
        return;
    }
    let k = (done as f64 / total as f64).clamp(0.0, 1.0);
    let w = ((f64::from(r.w()) * k) as i32).max(r.h());
    c.round(
        RECT::at(r.left, r.top, w, r.h()),
        r.h() / 2,
        Some(p.accent),
        None,
    );
}

fn draw_busy(c: &Canvas, area: RECT) {
    let p = pal();
    let r = client_rect(wins().main);
    c.fill(area, p.bg);
    let w = px(520).min(r.w() - px(40));
    let x = (r.w() - w) / 2;
    let top = r.h() / 2 - px(150);
    let (name, stage, done, total, started) =
        read(|s| (s.source_name.clone(), s.stage, s.done, s.total, s.started));
    let line = |y: i32, h: i32| RECT::at(x, top + px(y), w, px(h));
    c.text(
        &format!("Analisando {name}"),
        line(0, 34),
        Font::Big,
        p.text,
        Align::Center,
    );
    let stages = [
        Stage::Records,
        Stage::Indexes,
        Stage::Folders,
        Stage::Probing,
    ];
    let order = |s: Stage| stages.iter().position(|x| *x == s);
    let now = stage.and_then(order);
    for (i, s) in stages.iter().enumerate() {
        let y = 62 + i as i32 * 30;
        let state = now.map_or(std::cmp::Ordering::Less, |n| n.cmp(&i));
        let (g, gc, tc, f) = match state {
            std::cmp::Ordering::Greater => (glyph::CHECK, p.good, p.dim, Font::Body),
            std::cmp::Ordering::Equal => (glyph::CHEVRON, p.accent, p.text, Font::Strong),
            std::cmp::Ordering::Less => ("", p.dim, p.dim, Font::Body),
        };
        let row = line(y, 26);
        let left = row.left + px(60);
        let icon = RECT::new(left, row.top, left + px(24), row.bottom);
        c.text(g, icon, Font::Icon, gc, Align::Center);
        let t = RECT::new(left + px(34), row.top, row.right, row.bottom);
        c.text(s.label(), t, f, tc, Align::Left);
    }
    let bar = line(204, 8);
    draw_bar(c, bar, done, total);
    let secs = started.map_or(0, |t| t.elapsed().as_secs());
    let pct = (done * 100)
        .checked_div(total)
        .map_or(String::new(), |p| format!("{p}% · "));
    let t = format!("{pct}{}:{:02}", secs / 60, secs % 60);
    c.text(&t, line(220, 22), Font::Small, p.dim, Align::Center);
}

fn draw_results(c: &Canvas, area: RECT) {
    let p = pal();
    let g = geometry();
    c.fill(area, p.bar);
    // cabeçalho
    c.fill(
        RECT::new(0, g.header.bottom, g.header.right, g.header.bottom + 1),
        p.line,
    );
    draw_crumbs(c, g.crumbs);
    let focus_here = focused() == wins().search;
    let edge = if focus_here { p.accent } else { p.line };
    c.round(g.search, px(6), Some(p.card), Some(edge));
    let icon = RECT::at(g.search.left + px(6), g.search.top, px(26), g.search.h());
    c.text(glyph::SEARCH, icon, Font::Icon, p.dim, Align::Center);
    c.fill(
        RECT::new(0, g.filters.bottom, g.filters.right, g.filters.bottom + 1),
        p.line,
    );
    // meio
    let mid = RECT::new(g.split_l.right, g.info.top, g.split_r.left, g.bottom.top);
    c.fill(mid, p.bg);
    for s in [&g.split_l, &g.split_r] {
        c.fill(RECT::new(s.left, s.top, s.right, s.bottom + 1), p.bar);
    }
    c.fill(
        RECT::new(
            g.split_l.right - 1,
            g.info.top,
            g.split_l.right,
            g.bottom.top,
        ),
        p.line,
    );
    c.fill(
        RECT::new(g.split_r.left, g.info.top, g.split_r.left + 1, g.bottom.top),
        p.line,
    );
    draw_info(c, g.info);
    // rodapé
    c.fill(
        RECT::new(0, g.bottom.top - 1, g.bottom.right, g.bottom.top),
        p.line,
    );
    c.fill(g.bottom, p.bar);
    draw_bottom(c, g.bottom);
}

fn draw_crumbs(c: &Canvas, r: RECT) {
    let p = pal();
    let (parts, hot) = read(|s| {
        let v: Vec<(String, Scope)> = match (&s.scope, &s.an) {
            (Some(Scope::Folder(n)), Some(a)) => a
                .tree
                .chain(*n)
                .into_iter()
                .filter_map(|n| Some((a.tree.node(n)?.name.clone(), Scope::Folder(n))))
                .collect(),
            (Some(Scope::Kind(k)), _) => vec![
                ("Todos os tipos".into(), Scope::AllKinds),
                (k.label().into(), Scope::Kind(*k)),
            ],
            (Some(Scope::Ext(k, e)), _) => vec![
                ("Todos os tipos".into(), Scope::AllKinds),
                (k.label().into(), Scope::Kind(*k)),
                (format!(".{e}"), Scope::Ext(*k, e.clone())),
            ],
            (Some(Scope::AllKinds), _) => vec![("Todos os tipos".into(), Scope::AllKinds)],
            _ => Vec::new(),
        };
        (v, s.hot_crumb)
    });
    let arrow = px(18);
    let widths: Vec<i32> = parts
        .iter()
        .map(|(t, _)| (c.text_width(t, Font::Body) + px(14)).min(px(240)))
        .collect();
    // sem espaço, some o começo do caminho
    let mut first = 0;
    let need = |from: usize| -> i32 {
        widths.iter().skip(from).map(|w| w + arrow).sum::<i32>() + if from > 0 { px(24) } else { 0 }
    };
    while first + 1 < parts.len() && need(first) > r.w() {
        first += 1;
    }
    let mut x = r.left;
    if first > 0 {
        c.text(
            "…",
            RECT::at(x, r.top, px(20), r.h()),
            Font::Body,
            p.dim,
            Align::Center,
        );
        x += px(24);
    }
    let mut hits = Vec::new();
    let last = parts.len().saturating_sub(1);
    for (i, ((t, s), w)) in parts.iter().zip(&widths).enumerate().skip(first) {
        let b = RECT::new(x, r.top, (x + w).min(r.right), r.bottom);
        if hot == Some(hits.len()) && i != last {
            c.round(b.inset(0, px(3)), px(5), Some(p.hover), None);
        }
        let ink = if i == last { p.text } else { p.dim };
        let f = if i == last { Font::Strong } else { Font::Body };
        c.text(t, b.inset(px(5), 0), f, ink, Align::Left);
        hits.push((b, s.clone()));
        x += w;
        if i != last {
            let a = RECT::at(x, r.top, arrow, r.h());
            c.text(glyph::CHEVRON, a, Font::IconSmall, p.dim, Align::Center);
            x += arrow;
        }
    }
    edit(|s| s.crumbs = hits);
}

fn draw_info(c: &Canvas, r: RECT) {
    let p = pal();
    let w = wins();
    let left = r.left + px(14);
    let right = r.right - buttons::width(w.deep) - buttons::width(w.why) - px(34);
    let deep = read(|s| {
        s.deep
            .as_ref()
            .map(|d| (d.progress, d.started.elapsed().as_secs()))
    });
    if let Some((d, secs)) = deep {
        let pct = (d.done * 100).checked_div(d.total).unwrap_or(0);
        let eta = if d.done > 0 && secs > 5 {
            let left =
                u128::from(secs) * u128::from(d.total.saturating_sub(d.done)) / u128::from(d.done);
            format!(" · {}", fmt::eta(left as u64))
        } else {
            String::new()
        };
        let t = format!(
            "Análise profunda: {pct}% · {} encontrados{eta}",
            fmt::count(d.found)
        );
        let line = RECT::new(left, r.top + px(4), right, r.top + px(26));
        c.text(&t, line, Font::Body, p.text, Align::Left);
        let bar = RECT::new(
            left,
            r.top + px(30),
            right.min(left + px(420)),
            r.top + px(35),
        );
        draw_bar(c, bar, d.done, d.total);
        return;
    }
    let t = read(|s| s.an.as_ref().map(explain::headline).unwrap_or_default());
    let line = RECT::new(left, r.top, right, r.bottom);
    if line.w() > px(90) {
        c.text(&t, line, Font::Body, p.dim, Align::Left);
    }
}

fn draw_bottom(c: &Canvas, r: RECT) {
    let p = pal();
    let x = r.left + px(16);
    let saving = read(|s| s.saving.as_ref().map(|v| (v.phase, v.done, v.total)));
    if let Some((ph, done, total)) = saving {
        let pct = (done * 100)
            .checked_div(total)
            .map_or(String::new(), |p| format!(": {p}%"));
        let t = format!("{}{pct}", ph.label());
        let line = RECT::at(x, r.top + px(8), px(460), px(20));
        c.text(&t, line, Font::Body, p.text, Align::Left);
        draw_bar(c, RECT::at(x, r.top + px(34), px(420), px(6)), done, total);
        return;
    }
    let (rows, total, bytes, n, sel) = read(|s| {
        (
            s.rows.len(),
            s.view.total,
            s.view.total_bytes,
            s.shown.count,
            s.shown.bytes,
        )
    });
    let mut t = match rows {
        1 => "1 item aqui".to_string(),
        n => format!("{} itens aqui", fmt::count(n as u64)),
    };
    if n > 0 {
        let word = if n == 1 {
            "selecionado"
        } else {
            "selecionados"
        };
        t = format!("{} {word} · {}", fmt::count(n as u64), fmt::size(sel));
    }
    let up = RECT::new(x, r.top + px(8), r.right - px(260), r.top + px(28));
    c.text(&t, up, Font::Strong, p.text, Align::Left);
    let all = format!(
        "{} arquivos ({}) passam nos filtros atuais",
        fmt::count(u64::from(total)),
        fmt::size(bytes)
    );
    let down = up.moved(0, px(20));
    c.text(&all, down, Font::Small, p.dim, Align::Left);
}

// ---------- mensagens ----------

fn handle_jobs() {
    for m in crate::state::messages() {
        match m {
            Msg::Devices(v) => {
                edit(|s| {
                    // mantém a escolha mesmo se a ordem mudar
                    let old = s
                        .chosen
                        .and_then(|i| s.devices.get(i))
                        .map(|d| d.path.clone());
                    s.devices = v;
                    s.listing = false;
                    s.devices.sort_by_key(home::group_of);
                    s.chosen = old.and_then(|p| s.devices.iter().position(|d| d.path == p));
                });
                home::rebuild();
            }
            Msg::Stage(stage, d, t) => {
                edit(|s| {
                    s.stage = Some(stage);
                    s.done = d;
                    s.total = t;
                });
                if read(|s| s.screen == Screen::Busy) {
                    invalidate(wins().main);
                }
            }
            Msg::Analyzed(r) => analyzed(*r),
            Msg::Deep(e) => deep_event(e),
            Msg::DeepEnd(r) => deep_ended(r),
            Msg::Preview(ticket, p) => details::ready(ticket, *p),
            Msg::Thumb(ticket, id, px) => {
                let ok = edit(|s| {
                    if s.thumb_ticket != ticket {
                        return false;
                    }
                    if s.thumbs.len() > 1500 {
                        s.thumbs.clear();
                        s.asked.clear();
                    }
                    let b = px.and_then(|p| gfx::Bitmap::new(p.w, p.h, &p.data));
                    s.thumbs.insert(id, b);
                    true
                });
                if ok {
                    list::thumb_ready(id);
                }
            }
            Msg::Saving(ph, d, t) => {
                edit(|s| {
                    if let Some(v) = &mut s.saving {
                        (v.phase, v.done, v.total) = (ph, d, t);
                    }
                });
                invalidate_rect(wins().main, geometry().bottom);
            }
            Msg::Saved(r) => saving::finished(r),
        }
    }
}

fn mouse(m: u32, x: i32, y: i32) {
    if read(|s| s.screen != Screen::Results) {
        return;
    }
    let w = wins();
    let g = geometry();
    match m {
        WM_LBUTTONDOWN => {
            let d = if g.split_l.has(x, y) {
                1
            } else if g.split_r.has(x, y) {
                2
            } else {
                0
            };
            if d > 0 {
                DRAG.with(|c| c.set(d));
                // SAFETY: janela própria.
                unsafe {
                    SetCapture(w.main);
                }
                return;
            }
            let hit = read(|s| {
                s.crumbs
                    .iter()
                    .find(|(r, _)| r.has(x, y))
                    .map(|(_, s)| s.clone())
            });
            if let Some(to) = hit {
                go(to, true);
            } else if g.search.has(x, y) {
                focus(w.search);
            }
        }
        WM_MOUSEMOVE => {
            let d = DRAG.with(Cell::get);
            if d > 0 {
                let full = client_rect(w.main).w();
                edit(|s| {
                    let scale = |v: i32| v * 96 / gfx::dpi();
                    if d == 1 {
                        s.left = scale(x).clamp(170, 700);
                    } else {
                        s.right = scale(full - x).clamp(240, 900);
                    }
                });
                layout();
                return;
            }
            let hot = read(|s| s.crumbs.iter().position(|(r, _)| r.has(x, y)));
            if edit(|s| std::mem::replace(&mut s.hot_crumb, hot)) != hot {
                invalidate_rect(w.main, g.crumbs);
            }
        }
        _ => {
            if DRAG.with(|c| c.replace(0)) > 0 {
                // SAFETY: sem parâmetros.
                unsafe {
                    ReleaseCapture();
                }
                edit(|s| s.shown.row = None);
                details::refresh();
            }
        }
    }
}

trait Proc {
    /// # Safety
    /// Parâmetros vindos do Windows.
    unsafe fn call(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT;
}

struct MainProc;
struct HomeProc;
struct DetailsProc;

impl Proc for MainProc {
    unsafe fn call(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        // SAFETY: repasse direto.
        unsafe { main_proc(h, m, w, l) }
    }
}

impl Proc for HomeProc {
    unsafe fn call(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        // SAFETY: repasse direto.
        unsafe { home::proc(h, m, w, l) }
    }
}

impl Proc for DetailsProc {
    unsafe fn call(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        // SAFETY: repasse direto.
        unsafe { details::proc(h, m, w, l) }
    }
}

/// Um defeito interno não pode atravessar o Windows nem derrubar a janela.
unsafe extern "system" fn guarded<P: Proc>(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: parâmetros vindos do Windows; em caso de defeito, tratamento padrão.
    shield(
        || unsafe { P::call(h, m, w, l) },
        || unsafe { DefWindowProcW(h, m, w, l) },
    )
}

unsafe fn main_proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: cada mensagem define o que `w` e `l` carregam.
    unsafe {
        if wins().main.is_null() {
            return DefWindowProcW(h, m, w, l); // ainda em criação
        }
        match m {
            WM_PAINT => paint(h, draw),
            WM_ERASEBKGND => return 1,
            WM_SIZE => layout(),
            WM_GETMINMAXINFO => {
                let i = &mut *(l as *mut MINMAXINFO);
                i.ptMinTrackSize = POINT {
                    x: px(980),
                    y: px(600),
                };
            }
            WM_DRAWITEM => {
                buttons::draw(&*(l as *const DRAWITEMSTRUCT));
                return 1;
            }
            WM_COMMAND => command(w & 0xFFFF, (w >> 16 & 0xFFFF) as u16),
            WM_NOTIFY => {
                let from = (*(l as *const NMHDR)).hwndFrom;
                let k = wins();
                if from == k.list {
                    return list::notify(l);
                }
                if from == k.tree {
                    return side::notify(l);
                }
            }
            WM_CONTEXTMENU if w as HWND == wins().list => {
                let (x, y) = point_of(l);
                context_menu(x, y);
            }
            WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC => {
                let p = pal();
                let (dc, ctl) = (w as HDC, l as HWND);
                let back = if ctl == wins().text { p.bg } else { p.card };
                SetTextColor(dc, gfx::cref(p.text));
                SetBkColor(dc, gfx::cref(back));
                return gfx::brush(back) as LRESULT;
            }
            WM_TIMER => match w {
                T_SEARCH => {
                    kill_timer(h, T_SEARCH);
                    let t = get_text(wins().search);
                    if read(|s| s.filter.text != t) {
                        set_filter(|f| f.text = t);
                    }
                }
                T_SELECT => {
                    kill_timer(h, T_SELECT);
                    if read(|s| s.screen == Screen::Results) {
                        details::refresh();
                        refresh_bottom();
                    }
                }
                T_CLOCK => invalidate(h),
                _ => {}
            },
            WM_JOBS => handle_jobs(),
            WM_REFRESH_SIDE => side::select_current(),
            WM_LBUTTONDOWN | WM_MOUSEMOVE | WM_LBUTTONUP | WM_CAPTURECHANGED => {
                let (x, y) = point_of(l);
                mouse(m, x, y);
            }
            WM_XBUTTONUP => {
                go_back(w >> 16 & 0xFFFF == 2);
                return 1;
            }
            WM_SETCURSOR if w as HWND == h && l & 0xFFFF == 1 => {
                let mut p = POINT::default();
                GetCursorPos(&mut p);
                ScreenToClient(h, &mut p);
                if read(|s| s.screen == Screen::Results) {
                    let g = geometry();
                    if g.split_l.has(p.x, p.y) || g.split_r.has(p.x, p.y) {
                        set_cursor(IDC_SIZEWE);
                        return 1;
                    }
                }
                return DefWindowProcW(h, m, w, l);
            }
            WM_SETTINGCHANGE => {
                if gfx::load_theme() {
                    restyle();
                    layout();
                }
            }
            WM_DPICHANGED => {
                gfx::set_dpi((w & 0xFFFF) as i32);
                restyle();
                let r = &*(l as *const RECT);
                let f = SWP_NOZORDER | SWP_NOACTIVATE;
                SetWindowPos(h, null_mut(), r.left, r.top, r.w(), r.h(), f);
                layout();
            }
            WM_DEVICECHANGE => {
                if read(|s| s.screen == Screen::Home) {
                    reload_devices();
                }
                return 1;
            }
            WM_CLOSE => {
                if read(|s| s.saving.is_some()) {
                    let d = Dialog {
                        icon: IDI_WARN,
                        title: "Há uma gravação em andamento",
                        text: "Se fechar agora, ela é interrompida e o arquivo incompleto é \
                               apagado.",
                        more: "",
                        buttons: &["Continuar gravando", "Fechar assim mesmo"],
                        default: 0,
                    };
                    if dialog(h, &d) != Some(1) {
                        return 0;
                    }
                }
                DestroyWindow(h);
            }
            WM_DESTROY => {
                read(|s| {
                    s.stop.set();
                    if let Some(d) = &s.deep {
                        d.stop.set();
                    }
                    if let Some(v) = &s.saving {
                        v.stop.set();
                    }
                });
                PostQuitMessage(0);
            }
            _ => return DefWindowProcW(h, m, w, l),
        }
        0
    }
}
