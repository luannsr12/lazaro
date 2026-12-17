//! Pesquisa, filtros, ordenação e o que aparece em cada pasta.

use std::cmp::Ordering;
use std::collections::HashMap;

use lazaro_core::FileTime;

use crate::analyze::Analysis;
use crate::kinds::{Kind, ext_of, fold, fold_char};
use crate::model::{Condition, Item, Origin};
use crate::tree::{NodeKind, ROOT, natural_cmp, natural_folded};

/// Nomes já sem acentos e em minúsculas, num bloco só: pesquisar em centenas de milhares de
/// nomes leva poucos milissegundos.
#[derive(Debug, Clone, Default)]
pub struct SearchIndex {
    text: String,
    ends: Vec<u32>,
}

impl SearchIndex {
    pub fn push(&mut self, name: &str) {
        for c in name.chars() {
            fold_char(c, &mut self.text);
        }
        self.ends.push(self.text.len() as u32);
    }

    /// Refaz o índice inteiro (depois de renomear itens).
    pub fn rebuild<'a>(&mut self, names: impl Iterator<Item = &'a str>) {
        self.text.clear();
        self.ends.clear();
        for n in names {
            self.push(n);
        }
    }

    pub fn get(&self, i: usize) -> &str {
        let end = self.ends.get(i).copied().unwrap_or(0) as usize;
        let start = i
            .checked_sub(1)
            .and_then(|p| self.ends.get(p))
            .copied()
            .unwrap_or(0) as usize;
        self.text.get(start..end).unwrap_or("")
    }
}

/// O que mostrar quanto à condição.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Show {
    /// O que ainda tem conteúdo.
    #[default]
    Recoverable,
    /// Só condição ótima ou boa.
    Best,
    /// Só o que não tem mais conteúdo (para saber que existiu).
    Lost,
    All,
}

/// De onde veio.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Source {
    #[default]
    Any,
    /// Passou pela Lixeira.
    Recycled,
    /// Achado pelo conteúdo (busca profunda).
    Content,
    /// Com o nome original.
    Named,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Filter {
    /// Palavras do nome (todas), `*.ext`, `"frase"`, `-excluir`.
    pub text: String,
    /// Soma de [`Kind::bit`]; 0 = todos.
    pub kinds: u8,
    /// Extensão exata, em minúsculas.
    pub ext: Option<String>,
    pub min_size: Option<u64>,
    pub max_size: Option<u64>,
    /// Modificado a partir de / antes de.
    pub after: Option<FileTime>,
    pub before: Option<FileTime>,
    pub show: Show,
    pub source: Source,
}

impl Filter {
    /// Há algo além da condição padrão?
    pub fn is_narrowing(&self) -> bool {
        let plain = Filter {
            show: self.show,
            ..Filter::default()
        };
        *self != plain
    }

    fn accepts(&self, it: &Item) -> bool {
        let shown = match self.show {
            Show::Recoverable => it.condition.recoverable(),
            Show::Best => matches!(
                it.condition,
                Condition::Excellent | Condition::Good | Condition::Existing
            ),
            Show::Lost => !it.condition.recoverable() && it.condition != Condition::Empty,
            Show::All => true,
        };
        let from = match self.source {
            Source::Any => true,
            Source::Recycled => it.notes.recycled,
            Source::Content => it.origin == Origin::Content,
            Source::Named => it.origin != Origin::Content || it.notes.name_matched,
        };
        let size = it.shown_size();
        let dated = |ok: bool| !it.modified.is_zero() && ok;
        shown
            && from
            && self.min_size.is_none_or(|m| size >= m)
            && self.max_size.is_none_or(|m| size <= m)
            && self.after.is_none_or(|t| dated(it.modified >= t))
            && self.before.is_none_or(|t| dated(it.modified < t))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Term {
    Has(String),
    Glob(Vec<char>),
    Not(Box<Term>),
}

impl Term {
    fn matches(&self, name: &str) -> bool {
        match self {
            Term::Has(s) => name.contains(s.as_str()),
            Term::Glob(g) => glob(g, name),
            Term::Not(t) => !t.matches(name),
        }
    }
}

/// `*` = qualquer sequência, `?` = um caractere.
fn glob(p: &[char], s: &str) -> bool {
    let s: Vec<char> = s.chars().collect();
    let (mut i, mut j) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while j < s.len() {
        match p.get(i) {
            Some('*') => {
                star = Some((i, j));
                i += 1;
            }
            Some(&c) if c == '?' || Some(&c) == s.get(j) => {
                i += 1;
                j += 1;
            }
            _ => match star {
                Some((a, b)) => {
                    i = a + 1;
                    j = b + 1;
                    star = Some((a, b + 1));
                }
                None => return false,
            },
        }
    }
    p.get(i..).unwrap_or(&[]).iter().all(|&c| c == '*')
}

fn parse_terms(text: &str) -> Vec<Term> {
    let mut out = Vec::new();
    let mut rest = text.trim();
    while !rest.is_empty() {
        let (neg, r) = match rest.strip_prefix('-') {
            Some(r) if !r.is_empty() && !r.starts_with(char::is_whitespace) => (true, r),
            _ => (false, rest),
        };
        let (word, next) = match r.strip_prefix('"') {
            Some(q) => q.split_once('"').unwrap_or((q, "")),
            None => r.split_once(char::is_whitespace).unwrap_or((r, "")),
        };
        rest = next.trim_start();
        let w = fold(word);
        if w.is_empty() {
            continue;
        }
        let term = if w.contains(['*', '?']) {
            Term::Glob(w.chars().collect())
        } else {
            Term::Has(w)
        };
        out.push(if neg { Term::Not(Box::new(term)) } else { term });
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Row {
    Folder(u32),
    Item(u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortKey {
    Name,
    Folder,
    Size,
    Modified,
    Kind,
    Condition,
}

/// Resultado de aplicar um filtro: o que passa e quanto há em cada pasta.
#[derive(Debug, Clone, Default)]
pub struct View {
    pass: Vec<bool>,
    count: Vec<u32>,
    bytes: Vec<u64>,
    pub total: u32,
    pub total_bytes: u64,
    /// Contagem por tipo, sem considerar o próprio filtro de tipo.
    pub kinds: Vec<KindCount>,
}

#[derive(Debug, Clone)]
pub struct KindCount {
    pub kind: Kind,
    pub count: u32,
    /// Extensões mais comuns primeiro.
    pub exts: Vec<(String, u32)>,
}

impl View {
    pub fn build(a: &Analysis, f: &Filter) -> View {
        let terms = parse_terms(&f.text);
        let mut v = View {
            pass: vec![false; a.items.len()],
            count: vec![0; a.tree.len()],
            bytes: vec![0; a.tree.len()],
            ..View::default()
        };
        let mut exts: HashMap<(Kind, String), u32> = HashMap::new();
        for (i, it) in a.items.iter().enumerate() {
            let name = a.search.get(i);
            if !f.accepts(it) || !terms.iter().all(|t| t.matches(name)) {
                continue;
            }
            let ext = ext_of(&it.name);
            let wanted = (f.kinds == 0 || f.kinds & it.kind.bit() != 0)
                && f.ext.as_ref().is_none_or(|e| ext == *e);
            *exts.entry((it.kind, ext)).or_default() += 1;
            if !wanted {
                continue;
            }
            if let Some(p) = v.pass.get_mut(i) {
                *p = true;
            }
            v.total += 1;
            v.total_bytes += it.size;
            v.add(it.node, 1, it.size);
        }
        // a pasta-mãe tem sempre índice menor: somar de trás para a frente acumula tudo
        for i in (1..a.tree.len() as u32).rev() {
            if let Some(p) = a.tree.node(i).map(|n| n.parent) {
                let (c, s) = (v.node_count(i), v.node_bytes(i));
                v.add(p, c, s);
            }
        }
        for kind in Kind::ALL {
            let mut e: Vec<(String, u32)> = exts
                .iter()
                .filter(|((k, _), _)| *k == kind)
                .map(|((_, e), n)| (e.clone(), *n))
                .collect();
            e.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
            let count = e.iter().map(|x| x.1).sum();
            if count > 0 {
                v.kinds.push(KindCount {
                    kind,
                    count,
                    exts: e,
                });
            }
        }
        v
    }

    fn add(&mut self, node: u32, count: u32, bytes: u64) {
        if let Some(c) = self.count.get_mut(node as usize) {
            *c += count;
        }
        if let Some(b) = self.bytes.get_mut(node as usize) {
            *b += bytes;
        }
    }

    pub fn passes(&self, item: u32) -> bool {
        self.pass.get(item as usize).copied().unwrap_or(false)
    }

    /// Arquivos que passam no filtro, somando as subpastas.
    pub fn node_count(&self, node: u32) -> u32 {
        self.count.get(node as usize).copied().unwrap_or(0)
    }

    pub fn node_bytes(&self, node: u32) -> u64 {
        self.bytes.get(node as usize).copied().unwrap_or(0)
    }

    /// Conteúdo de uma pasta, como no Explorer: subpastas e arquivos dela.
    pub fn folder(&self, a: &Analysis, node: u32) -> Vec<Row> {
        let Some(n) = a.tree.node(node) else {
            return Vec::new();
        };
        let folders = n.children.iter().filter(|&&c| self.node_count(c) > 0);
        let files = n.items.iter().filter(|&&i| self.passes(i));
        folders
            .map(|&c| Row::Folder(c))
            .chain(files.map(|&i| Row::Item(i)))
            .collect()
    }

    /// Todos os arquivos abaixo de uma pasta (pesquisa e visão por tipo).
    pub fn flat(&self, a: &Analysis, node: u32) -> Vec<Row> {
        let inside = (node != ROOT).then(|| a.tree.descendants(node));
        a.items
            .iter()
            .enumerate()
            .filter(|(i, it)| {
                self.passes(*i as u32)
                    && inside
                        .as_ref()
                        .is_none_or(|m| m.get(it.node as usize) == Some(&true))
            })
            .map(|(i, _)| Row::Item(i as u32))
            .collect()
    }
}

/// Ordena mantendo as pastas primeiro (e, entre elas, as criadas pelo Lázaro por último).
pub fn sort_rows(a: &Analysis, v: &View, rows: &mut [Row], key: SortKey, desc: bool) {
    let turn = |o: Ordering| if desc { o.reverse() } else { o };
    rows.sort_by_key(|r| matches!(r, Row::Item(_)));
    let cut = rows.partition_point(|r| matches!(r, Row::Folder(_)));
    let (folders, items) = rows.split_at_mut(cut);

    let node = |r: &Row| match *r {
        Row::Folder(n) | Row::Item(n) => n,
    };
    let own = |n: u32| a.tree.node(n).is_some_and(|n| n.kind == NodeKind::Virtual);
    let name = |n: u32| a.tree.node(n).map_or("", |n| n.name.as_str());
    folders.sort_by(|x, y| {
        let (x, y) = (node(x), node(y));
        let o = match key {
            SortKey::Size => v.node_bytes(x).cmp(&v.node_bytes(y)),
            _ => natural_cmp(name(x), name(y)),
        };
        own(x).cmp(&own(y)).then(turn(o))
    });

    // nomes já sem acento nem maiúsculas: ordenar só compara
    let folded = |r: &Row| a.search.get(node(r) as usize);
    match key {
        SortKey::Name => items.sort_by(|x, y| turn(natural_folded(folded(x), folded(y)))),
        SortKey::Folder => {
            let mut nodes: Vec<u32> = items
                .iter()
                .filter_map(|r| a.item(node(r)).map(|i| i.node))
                .collect();
            nodes.sort_unstable();
            nodes.dedup();
            let mut paths: Vec<(String, u32)> = nodes
                .into_iter()
                .map(|n| (fold(&a.tree.path(n, "")), n))
                .collect();
            paths.sort_by(|x, y| natural_folded(&x.0, &y.0));
            let rank: HashMap<u32, usize> =
                paths.iter().enumerate().map(|(i, p)| (p.1, i)).collect();
            let of = |r: &Row| a.item(node(r)).and_then(|i| rank.get(&i.node)).copied();
            items.sort_by(|x, y| {
                turn(
                    of(x)
                        .cmp(&of(y))
                        .then_with(|| natural_folded(folded(x), folded(y))),
                )
            });
        }
        SortKey::Kind => items.sort_by_cached_key(|r| {
            let it = a.item(node(r));
            it.map(|i| (i.kind, ext_of(&i.name)))
        }),
        _ => items.sort_by(|x, y| {
            let (Some(p), Some(q)) = (a.item(node(x)), a.item(node(y))) else {
                return Ordering::Equal;
            };
            turn(match key {
                SortKey::Size => p.shown_size().cmp(&q.shown_size()),
                SortKey::Modified => p.modified.cmp(&q.modified),
                _ => p.condition.cmp(&q.condition),
            })
        }),
    }
    if key == SortKey::Kind && desc {
        items.reverse();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(q: &str, name: &str) -> bool {
        let n = fold(name);
        parse_terms(q).iter().all(|t| t.matches(&n))
    }

    #[test]
    fn pesquisa() {
        assert!(hit("ferias praia", "Praia nas FÉRIAS.jpg"));
        assert!(!hit("ferias neve", "Praia nas FÉRIAS.jpg"));
        assert!(hit("*.mp4", "Filme.MP4"));
        assert!(!hit("*.mp4", "Filme.mp4.part"));
        assert!(hit("img_00?? -copia", "IMG_0012.jpg") || hit("img_00* -copia", "IMG_0012.jpg"));
        assert!(!hit("img -copia", "IMG_0012 - Cópia.jpg"));
        assert!(hit("\"minha foto\"", "a minha foto.png"));
        assert!(!hit("\"foto minha\"", "a minha foto.png"));
        assert!(hit("", "qualquer"));
    }

    #[test]
    fn indice_de_nomes() {
        let mut s = SearchIndex::default();
        for n in ["Ação.txt", "", "B"] {
            s.push(n);
        }
        let got = (s.get(0), s.get(1), s.get(2), s.get(3));
        assert_eq!(got, ("acao.txt", "", "b", ""));
    }
}
