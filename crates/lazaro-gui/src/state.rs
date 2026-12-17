//! Estado da janela. Regra única: nenhum empréstimo do estado atravessa uma chamada ao
//! Windows que possa voltar para cá (SendMessage, diálogos, menus).

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::sync::Arc;
use std::sync::mpsc::Receiver;
use std::time::Instant;

use lazaro_app::analyze::Part;
use lazaro_app::deep::{DeepIndex, DeepProgress};
use lazaro_app::export::Phase;
use lazaro_app::{Analysis, Filter, Item, Kind, Location, Row, SortKey, Stage, View, view};
use lazaro_io::Device;

use crate::ffi::{HWND, RECT};
use crate::gfx::Bitmap;
use crate::jobs::{Loader, Msg, Post, Source, Stop};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Screen {
    #[default]
    Home,
    Busy,
    Results,
}

/// O que a lista mostra.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Scope {
    Folder(u32),
    AllKinds,
    Kind(Kind),
    Ext(Kind, String),
}

impl Scope {
    pub fn is_folder(&self) -> bool {
        matches!(self, Scope::Folder(_))
    }
}

pub struct Saving {
    pub phase: Phase,
    pub done: u64,
    pub total: u64,
    pub stop: Stop,
}

pub struct DeepRun {
    pub progress: DeepProgress,
    pub started: Instant,
    pub stop: Stop,
    pub index: DeepIndex,
    /// Última vez que a lista foi refeita com os achados.
    pub shown: Instant,
    pub dirty: bool,
}

#[derive(Default)]
pub struct Shown {
    /// Linha a que a prévia pertence.
    pub row: Option<Row>,
    /// Quantas linhas estão selecionadas.
    pub count: usize,
    pub bytes: u64,
    pub ticket: u64,
    pub loading: bool,
    pub image: Option<Bitmap>,
    pub text: Option<String>,
    pub hex: String,
    pub note: String,
    pub hex_on: bool,
}

#[derive(Default)]
pub struct State {
    pub screen: Screen,
    pub devices: Vec<Device>,
    pub listing: bool,
    /// Posição em `devices` da unidade escolhida.
    pub chosen: Option<usize>,
    pub deep_wanted: bool,

    pub source: Option<Source>,
    pub source_name: String,
    pub stage: Option<Stage>,
    pub done: u64,
    pub total: u64,
    pub started: Option<Instant>,
    pub stop: Stop,

    pub loc: Option<Arc<Location>>,
    pub parts: Option<Arc<[Part]>>,
    pub an: Option<Analysis>,
    pub filter: Filter,
    pub view: View,
    pub scope: Option<Scope>,
    pub back: Vec<Scope>,
    pub forward: Vec<Scope>,
    pub rows: Vec<Row>,
    pub flat: bool,
    pub sort: Option<(SortKey, bool)>,
    pub tiles: bool,
    pub pane_off: bool,
    pub kinds_tab: bool,
    pub left: i32,
    pub right: i32,

    pub deep: Option<DeepRun>,
    pub deep_done: bool,
    pub saving: Option<Saving>,
    pub shown: Shown,
    pub thumbs: HashMap<u32, Option<Bitmap>>,
    pub asked: HashMap<u32, ()>,
    pub thumb_ticket: u64,

    /// Áreas clicáveis do caminho, refeitas a cada desenho.
    pub crumbs: Vec<(RECT, Scope)>,
    pub hot_crumb: Option<usize>,
}

#[derive(Clone, Copy)]
pub struct Wins {
    pub main: HWND,
    pub panel: HWND,
    pub quick: HWND,
    pub deep_mode: HWND,
    pub go: HWND,
    pub image: HWND,
    pub reload: HWND,
    pub cancel: HWND,
    pub home: HWND,
    pub back: HWND,
    pub fwd: HWND,
    pub up: HWND,
    pub search: HWND,
    pub clear: HWND,
    pub f_kind: HWND,
    pub f_size: HWND,
    pub f_date: HWND,
    pub f_state: HWND,
    pub f_source: HWND,
    pub f_reset: HWND,
    pub v_list: HWND,
    pub v_tiles: HWND,
    pub pane: HWND,
    pub t_folders: HWND,
    pub t_kinds: HWND,
    pub tree: HWND,
    pub list: HWND,
    pub details: HWND,
    pub text: HWND,
    pub hex: HWND,
    pub why: HWND,
    pub deep: HWND,
    pub save: HWND,
    pub more: HWND,
    pub halt: HWND,
}

impl Default for Wins {
    fn default() -> Wins {
        // SAFETY: a estrutura só tem ponteiros; todos nulos é um valor válido.
        unsafe { std::mem::zeroed() }
    }
}

thread_local! {
    static WINS: Cell<Wins> = Cell::new(Wins::default());
    static STATE: RefCell<State> = RefCell::new(State {
        left: 260,
        right: 310,
        ..State::default()
    });
    static POST: RefCell<Option<(Post, Receiver<Msg>, Loader)>> = const { RefCell::new(None) };
}

pub fn wins() -> Wins {
    WINS.with(Cell::get)
}

pub fn set_wins(w: Wins) {
    WINS.with(|c| c.set(w));
}

/// Consulta o estado. Dentro de `f`, nada de chamadas ao Windows que enviem mensagens.
pub fn read<R>(f: impl FnOnce(&State) -> R) -> R {
    STATE.with(|s| f(&s.borrow()))
}

/// Altera o estado, com a mesma regra.
pub fn edit<R>(f: impl FnOnce(&mut State) -> R) -> R {
    STATE.with(|s| f(&mut s.borrow_mut()))
}

/// Para respostas a notificações que podem chegar a qualquer momento.
pub fn try_read<R>(f: impl FnOnce(&State) -> R) -> Option<R> {
    STATE.with(|s| s.try_borrow().ok().map(|s| f(&s)))
}

pub fn start_jobs(main: HWND) {
    let (post, rx) = Post::new(main);
    let loader = Loader::new(&post);
    POST.with(|p| *p.borrow_mut() = Some((post, rx, loader)));
}

pub fn post() -> Option<Post> {
    POST.with(|p| p.borrow().as_ref().map(|x| x.0.clone()))
}

pub fn messages() -> Vec<Msg> {
    POST.with(|p| {
        p.borrow().as_ref().map_or(Vec::new(), |(post, rx, _)| {
            post.taken();
            rx.try_iter().collect()
        })
    })
}

pub fn with_loader(f: impl FnOnce(&Loader)) {
    POST.with(|p| {
        if let Some((_, _, l)) = p.borrow().as_ref() {
            f(l);
        }
    });
}

impl State {
    pub fn item(&self, row: Row) -> Option<&Item> {
        match row {
            Row::Item(i) => self.an.as_ref()?.item(i),
            Row::Folder(_) => None,
        }
    }

    pub fn folder(&self) -> u32 {
        match self.scope {
            Some(Scope::Folder(n)) => n,
            _ => 0,
        }
    }

    /// Filtro com o tipo escolhido na lateral.
    fn effective(&self) -> Filter {
        let mut f = self.filter.clone();
        match &self.scope {
            Some(Scope::Kind(k)) => f.kinds = k.bit(),
            Some(Scope::Ext(k, e)) => {
                f.kinds = k.bit();
                f.ext = Some(e.clone());
            }
            Some(Scope::AllKinds) => f.kinds = 0,
            _ => {}
        }
        f
    }

    /// Refaz contagens e linhas a partir do filtro e do lugar atual.
    pub fn refresh(&mut self) {
        let Some(a) = &self.an else { return };
        self.view = View::build(a, &self.effective());
        self.list_rows();
    }

    /// Refaz só as linhas (mudança de pasta ou de ordem).
    pub fn list_rows(&mut self) {
        let Some(a) = &self.an else { return };
        let folder = matches!(self.scope, Some(Scope::Folder(_)));
        self.flat = !folder || !self.filter.text.trim().is_empty();
        let node = self.folder();
        self.rows = if self.flat {
            self.view.flat(a, node)
        } else {
            self.view.folder(a, node)
        };
        let (key, desc) = self.sort.unwrap_or((SortKey::Name, false));
        view::sort_rows(a, &self.view, &mut self.rows, key, desc);
    }

    /// Esquece a análise atual.
    pub fn reset(&mut self) {
        self.stop.set();
        if let Some(d) = &self.deep {
            d.stop.set();
        }
        let keep = State {
            devices: std::mem::take(&mut self.devices),
            listing: self.listing,
            chosen: self.chosen,
            deep_wanted: self.deep_wanted,
            tiles: self.tiles,
            pane_off: self.pane_off,
            left: self.left,
            right: self.right,
            thumb_ticket: self.thumb_ticket + 1,
            ..State::default()
        };
        *self = keep;
    }
}
