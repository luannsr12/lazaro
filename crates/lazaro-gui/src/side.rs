//! Lateral: pastas (como no Explorer) ou tipos de arquivo, com contagem em cada uma.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};

use lazaro_app::tree::{NodeKind, ROOT, natural_cmp};
use lazaro_app::{Kind, fmt};

use crate::ffi::*;
use crate::frame;
use crate::gfx::{Font, cref, font, pal, px, theme_control};
use crate::icons::{self, Size};
use crate::state::{Scope, State, read, try_read, wins};

const FIRST: HANDLE = -0xFFFFisize as HANDLE;

#[derive(Default)]
struct Nodes {
    scopes: Vec<Scope>,
    index: HashMap<Scope, usize>,
    handles: HashMap<usize, usize>,
    /// Filhos já inseridos no controle.
    kids: HashMap<usize, Vec<usize>>,
}

impl Nodes {
    fn intern(&mut self, s: &Scope) -> usize {
        if let Some(&i) = self.index.get(s) {
            return i;
        }
        let i = self.scopes.len();
        self.scopes.push(s.clone());
        self.index.insert(s.clone(), i);
        i
    }

    fn forget(&mut self, i: usize) {
        self.handles.remove(&i);
        for k in self.kids.remove(&i).unwrap_or_default() {
            self.forget(k);
        }
    }
}

thread_local! {
    static NODES: RefCell<Nodes> = RefCell::new(Nodes::default());
    /// A seleção está sendo mudada por nós.
    static SYNC: Cell<bool> = const { Cell::new(false) };
}

pub fn create_tree(parent: HWND, id: usize) -> HWND {
    let h = create(
        0,
        "SysTreeView32",
        "Pastas",
        WS_CHILD
            | WS_TABSTOP
            | WS_CLIPSIBLINGS
            | TVS_HASBUTTONS
            | TVS_LINESATROOT
            | TVS_SHOWSELALWAYS
            | TVS_FULLROWSELECT
            | TVS_NOHSCROLL,
        parent,
        id,
    );
    let ex = TVS_EX_DOUBLEBUFFER;
    send(h, TVM_SETEXTENDEDSTYLE, ex, ex as isize);
    send(h, TVM_SETIMAGELIST, 0, icons::list(Size::Small) as isize);
    h
}

pub fn restyle(h: HWND) {
    let p = pal();
    theme_control(h);
    send(h, TVM_SETBKCOLOR, 0, cref(p.bar) as isize);
    send(h, TVM_SETTEXTCOLOR, 0, cref(p.text) as isize);
    send(h, TVM_SETITEMHEIGHT, px(28) as usize, 0);
    send(h, WM_SETFONT, font(Font::Body) as usize, 1);
}

fn children(s: &State, at: &Scope) -> Vec<Scope> {
    let Some(a) = &s.an else { return Vec::new() };
    match at {
        Scope::Folder(n) => {
            let mut v: Vec<u32> = a
                .tree
                .node(*n)
                .map(|x| x.children.clone())
                .unwrap_or_default();
            v.retain(|&c| s.view.node_count(c) > 0);
            let key = |n: u32| {
                a.tree.node(n).map_or((true, ""), |n| {
                    // pastas criadas pelo Lázaro ficam no fim
                    (n.kind == NodeKind::Virtual, n.name.as_str())
                })
            };
            v.sort_by(|&x, &y| {
                let (x, y) = (key(x), key(y));
                x.0.cmp(&y.0).then_with(|| natural_cmp(x.1, y.1))
            });
            v.into_iter().map(Scope::Folder).collect()
        }
        Scope::AllKinds => s.view.kinds.iter().map(|k| Scope::Kind(k.kind)).collect(),
        Scope::Kind(k) => s
            .view
            .kinds
            .iter()
            .find(|c| c.kind == *k)
            .map(|c| {
                c.exts
                    .iter()
                    .filter(|(e, _)| !e.is_empty())
                    .take(40)
                    .map(|(e, _)| Scope::Ext(*k, e.clone()))
                    .collect()
            })
            .unwrap_or_default(),
        Scope::Ext(..) => Vec::new(),
    }
}

fn has_children(s: &State, at: &Scope) -> bool {
    match (at, &s.an) {
        (Scope::Folder(n), Some(a)) => a
            .tree
            .node(*n)
            .is_some_and(|x| x.children.iter().any(|&c| s.view.node_count(c) > 0)),
        (Scope::Ext(..), _) => false,
        _ => !children(s, at).is_empty(),
    }
}

fn kind_count(s: &State, k: Kind) -> u32 {
    s.view
        .kinds
        .iter()
        .find(|c| c.kind == k)
        .map_or(0, |c| c.count)
}

fn caption(s: &State, at: &Scope) -> String {
    let (name, n) = match at {
        Scope::Folder(n) => {
            let name =
                s.an.as_ref()
                    .and_then(|a| a.tree.node(*n))
                    .map_or(String::new(), |x| x.name.clone());
            (name, s.view.node_count(*n))
        }
        Scope::AllKinds => (
            "Todos os tipos".into(),
            s.view.kinds.iter().map(|k| k.count).sum(),
        ),
        Scope::Kind(k) => (k.label().to_string(), kind_count(s, *k)),
        Scope::Ext(k, e) => {
            let n = s
                .view
                .kinds
                .iter()
                .find(|c| c.kind == *k)
                .and_then(|c| c.exts.iter().find(|x| x.0 == *e))
                .map_or(0, |x| x.1);
            (format!(".{e}"), n)
        }
    };
    format!("{name}  ({})", fmt::count(u64::from(n)))
}

fn icon(s: &State, at: &Scope) -> i32 {
    match at {
        Scope::Folder(n) => {
            let kind =
                s.an.as_ref()
                    .and_then(|a| a.tree.node(*n))
                    .map_or(NodeKind::Folder, |x| x.kind);
            if kind == NodeKind::Drive {
                icons::drive_index()
            } else {
                icons::folder()
            }
        }
        Scope::AllKinds => icons::folder(),
        Scope::Kind(k) => icons::of_kind(*k),
        Scope::Ext(_, e) => icons::of_ext(e),
    }
}

fn insert(parent: HANDLE, after: HANDLE, i: usize, image: i32) -> HANDLE {
    const CALLBACK_TEXT: *mut u16 = -1isize as *mut u16;
    const CALLBACK_CHILDREN: i32 = -1;
    let t = TVINSERTSTRUCTW {
        hParent: parent,
        hInsertAfter: after,
        item: TVITEMW {
            mask: TVIF_TEXT | TVIF_PARAM | TVIF_IMAGE | TVIF_SELECTEDIMAGE | TVIF_CHILDREN,
            hItem: std::ptr::null_mut(),
            state: 0,
            stateMask: 0,
            pszText: CALLBACK_TEXT,
            cchTextMax: 0,
            iImage: image,
            iSelectedImage: image,
            cChildren: CALLBACK_CHILDREN,
            lParam: i as isize,
        },
        extra: [0; 4],
    };
    send(wins().tree, TVM_INSERTITEMW, 0, &raw const t as isize) as HANDLE
}

/// Deixa os filhos de `i` no controle iguais aos que deveriam estar lá.
fn sync_children(i: usize) {
    let Some(scope) = NODES.with(|n| n.borrow().scopes.get(i).cloned()) else {
        return;
    };
    let wanted: Vec<(Scope, i32)> = read(|s| {
        children(s, &scope)
            .into_iter()
            .map(|c| {
                let ic = icon(s, &c);
                (c, ic)
            })
            .collect()
    });
    let (parent, ids, old) = NODES.with(|n| {
        let mut n = n.borrow_mut();
        let ids: Vec<(usize, i32)> = wanted.iter().map(|(c, ic)| (n.intern(c), *ic)).collect();
        let old = n.kids.get(&i).cloned().unwrap_or_default();
        (n.handles.get(&i).copied(), ids, old)
    });
    let Some(parent) = parent else { return };
    let new: Vec<usize> = ids.iter().map(|x| x.0).collect();
    if new == old {
        return;
    }
    let keep: HashSet<usize> = new.iter().copied().collect();
    for k in old.iter().filter(|k| !keep.contains(k)) {
        let h = NODES.with(|n| {
            let mut n = n.borrow_mut();
            let h = n.handles.get(k).copied();
            n.forget(*k);
            h
        });
        if let Some(h) = h {
            send(wins().tree, TVM_DELETEITEM, 0, h as isize);
        }
    }
    let mut after = FIRST;
    for (k, ic) in ids {
        let h = NODES.with(|n| n.borrow().handles.get(&k).copied());
        after = match h {
            Some(h) => h as HANDLE,
            None => {
                let h = insert(parent as HANDLE, after, k, ic);
                NODES.with(|n| n.borrow_mut().handles.insert(k, h as usize));
                h
            }
        };
    }
    NODES.with(|n| n.borrow_mut().kids.insert(i, new));
}

fn quietly(f: impl FnOnce()) {
    let h = wins().tree;
    let was = SYNC.with(|s| s.replace(true));
    send(h, WM_SETREDRAW, 0, 0);
    f();
    send(h, WM_SETREDRAW, 1, 0);
    SYNC.with(|s| s.set(was));
    invalidate(h);
}

/// Recomeça a árvore na aba atual.
pub fn rebuild() {
    let root = read(|s| {
        if s.kinds_tab {
            Scope::AllKinds
        } else {
            Scope::Folder(ROOT)
        }
    });
    let image = read(|s| icon(s, &root));
    quietly(|| {
        send(wins().tree, TVM_DELETEITEM, 0, TVI_ROOT);
        let i = NODES.with(|n| {
            let mut n = n.borrow_mut();
            *n = Nodes::default();
            n.intern(&root)
        });
        let h = insert(TVI_ROOT as HANDLE, FIRST, i, image);
        NODES.with(|n| n.borrow_mut().handles.insert(i, h as usize));
        sync_children(i);
        send(wins().tree, TVM_EXPAND, TVE_EXPAND, h as isize);
    });
    select_current();
}

/// Atualiza contagens e pastas depois de mudar o filtro ou de chegarem achados.
pub fn update() {
    quietly(|| {
        // de cima para baixo: uma pasta removida leva os filhos junto
        let mut known: Vec<usize> = NODES.with(|n| n.borrow().kids.keys().copied().collect());
        known.sort_unstable();
        for i in known {
            if NODES.with(|n| n.borrow().handles.contains_key(&i)) {
                sync_children(i);
            }
        }
    });
    select_current();
}

/// Mostra na árvore o lugar em que a lista está.
pub fn select_current() {
    let path: Vec<Scope> = read(|s| match &s.scope {
        Some(Scope::Folder(n)) if !s.kinds_tab => s.an.as_ref().map_or(Vec::new(), |a| {
            a.tree.chain(*n).into_iter().map(Scope::Folder).collect()
        }),
        Some(Scope::Ext(k, e)) if s.kinds_tab => {
            vec![Scope::AllKinds, Scope::Kind(*k), Scope::Ext(*k, e.clone())]
        }
        Some(Scope::Kind(k)) if s.kinds_tab => vec![Scope::AllKinds, Scope::Kind(*k)],
        Some(Scope::AllKinds) if s.kinds_tab => vec![Scope::AllKinds],
        _ => Vec::new(),
    });
    let Some((last, parents)) = path.split_last() else {
        return;
    };
    let tree = wins().tree;
    let was = SYNC.with(|s| s.replace(true));
    for p in parents {
        let i = NODES.with(|n| n.borrow_mut().intern(p));
        sync_children(i);
        if let Some(h) = NODES.with(|n| n.borrow().handles.get(&i).copied()) {
            send(tree, TVM_EXPAND, TVE_EXPAND, h as isize);
        }
    }
    let h = NODES.with(|n| {
        let mut n = n.borrow_mut();
        let i = n.intern(last);
        n.handles.get(&i).copied()
    });
    if let Some(h) = h {
        if send(tree, TVM_GETNEXTITEM, TVGN_CARET, 0) as usize != h {
            send(tree, TVM_SELECTITEM, TVGN_CARET, h as isize);
        }
        send(tree, TVM_ENSUREVISIBLE, 0, h as isize);
    }
    SYNC.with(|s| s.set(was));
}

/// Notificações do controle.
pub fn notify(l: LPARAM) -> LRESULT {
    // SAFETY: `l` vem de um WM_NOTIFY da própria árvore; cada código define a estrutura.
    unsafe {
        let code = (*(l as *const NMHDR)).code;
        match code {
            TVN_GETDISPINFOW => {
                let d = &mut *(l as *mut NMTVDISPINFOW);
                let i = d.item.lParam as usize;
                let Some(Some(scope)) =
                    NODES.with(|n| n.try_borrow().ok().map(|n| n.scopes.get(i).cloned()))
                else {
                    return 0;
                };
                if d.item.mask & TVIF_TEXT != 0 {
                    let t = try_read(|s| caption(s, &scope)).unwrap_or_default();
                    copy_to_buffer(d.item.pszText, d.item.cchTextMax, &t);
                }
                if d.item.mask & TVIF_CHILDREN != 0 {
                    let has = try_read(|s| has_children(s, &scope)).unwrap_or(false);
                    d.item.cChildren = i32::from(has);
                }
                0
            }
            TVN_ITEMEXPANDINGW => {
                let d = &*(l as *const NMTREEVIEWW);
                if d.action as usize & TVE_EXPAND != 0 {
                    sync_children(d.itemNew.lParam as usize);
                }
                0
            }
            TVN_SELCHANGEDW => {
                let d = &*(l as *const NMTREEVIEWW);
                if SYNC.with(Cell::get) {
                    return 0;
                }
                let i = d.itemNew.lParam as usize;
                let s = NODES.with(|n| n.borrow().scopes.get(i).cloned());
                if let Some(s) = s {
                    frame::go(s, true);
                }
                0
            }
            _ => 0,
        }
    }
}
