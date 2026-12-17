//! Pastas navegáveis, como no Explorer.

use std::collections::HashMap;

use crate::kinds::fold;

pub const ROOT: u32 = 0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeKind {
    /// A unidade ou uma partição dela.
    Drive,
    Folder,
    /// A pasta também foi apagada.
    DeletedFolder,
    /// Pasta criada pelo Lázaro para o que não tem lugar original.
    Virtual,
}

#[derive(Debug, Clone)]
pub struct Node {
    pub name: String,
    pub parent: u32,
    pub kind: NodeKind,
    pub children: Vec<u32>,
    pub items: Vec<u32>,
}

#[derive(Debug, Clone)]
pub struct Tree {
    nodes: Vec<Node>,
    index: HashMap<(u32, String), u32>,
}

impl Tree {
    pub fn new(title: &str) -> Tree {
        Tree {
            nodes: vec![Node {
                name: title.to_string(),
                parent: ROOT,
                kind: NodeKind::Drive,
                children: Vec::new(),
                items: Vec::new(),
            }],
            index: HashMap::new(),
        }
    }

    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    pub fn is_empty(&self) -> bool {
        false // sempre existe a raiz
    }

    pub fn node(&self, id: u32) -> Option<&Node> {
        self.nodes.get(id as usize)
    }

    pub fn nodes(&self) -> &[Node] {
        &self.nodes
    }

    pub fn child(&self, parent: u32, name: &str) -> Option<u32> {
        self.index.get(&(parent, name.to_lowercase())).copied()
    }

    /// Filho com este nome, criado se preciso.
    pub fn ensure(&mut self, parent: u32, name: &str, kind: NodeKind) -> u32 {
        let key = (parent, name.to_lowercase());
        if let Some(&id) = self.index.get(&key) {
            return id;
        }
        let id = self.nodes.len() as u32;
        self.nodes.push(Node {
            name: name.to_string(),
            parent,
            kind,
            children: Vec::new(),
            items: Vec::new(),
        });
        if let Some(p) = self.nodes.get_mut(parent as usize) {
            p.children.push(id);
        }
        self.index.insert(key, id);
        id
    }

    /// Troca o nome mostrado de uma pasta.
    pub fn rename(&mut self, id: u32, name: String) {
        if let Some(n) = self.nodes.get_mut(id as usize) {
            n.name = name;
        }
    }

    /// Pasta de um caminho `\A\B\C` abaixo de `base`.
    pub fn ensure_path(&mut self, base: u32, path: &str) -> u32 {
        path.split('\\')
            .filter(|c| !c.is_empty())
            .fold(base, |at, c| self.ensure(at, c, NodeKind::Folder))
    }

    pub fn find_path(&self, base: u32, path: &str) -> Option<u32> {
        path.split('\\')
            .filter(|c| !c.is_empty())
            .try_fold(base, |at, c| self.child(at, c))
    }

    pub fn mark_deleted(&mut self, id: u32) {
        if let Some(n) = self.nodes.get_mut(id as usize) {
            if n.kind == NodeKind::Folder {
                n.kind = NodeKind::DeletedFolder;
            }
        }
    }

    pub fn attach(&mut self, node: u32, item: u32) {
        if let Some(n) = self.nodes.get_mut(node as usize) {
            n.items.push(item);
        }
    }

    /// Da raiz até `id`, inclusive.
    pub fn chain(&self, id: u32) -> Vec<u32> {
        let mut v = vec![id];
        let mut cur = id;
        while cur != ROOT && v.len() < 4096 {
            match self.node(cur) {
                Some(n) => cur = n.parent,
                None => break,
            }
            v.push(cur);
        }
        v.reverse();
        v
    }

    /// `C:\Users\Ana\Fotos` (a raiz entra com o nome dado).
    pub fn path(&self, id: u32, root: &str) -> String {
        let mut out = root.to_string();
        for n in self.chain(id).into_iter().skip(1) {
            if let Some(n) = self.node(n) {
                if !out.ends_with('\\') {
                    out.push('\\');
                }
                out.push_str(&n.name);
            }
        }
        out
    }

    pub fn is_inside(&self, id: u32, ancestor: u32) -> bool {
        ancestor == ROOT || self.chain(id).contains(&ancestor)
    }

    /// Marca `id` e todos os descendentes.
    pub fn descendants(&self, id: u32) -> Vec<bool> {
        let mut mark = vec![false; self.nodes.len()];
        let mut stack = vec![id];
        while let Some(n) = stack.pop() {
            match mark.get_mut(n as usize) {
                Some(m) if !*m => *m = true,
                _ => continue,
            }
            if let Some(n) = self.node(n) {
                stack.extend(&n.children);
            }
        }
        mark
    }
}

/// Ordem natural, como a do Explorer: "foto 2" vem antes de "foto 10".
pub fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    natural_folded(&fold(a), &fold(b))
}

/// Tira de `s` os algarismos do começo e os devolve sem zeros à esquerda.
fn digits<'a>(s: &mut &'a str) -> &'a str {
    let n = s.bytes().take_while(u8::is_ascii_digit).count();
    let (d, rest) = s.split_at(n);
    *s = rest;
    d.trim_start_matches('0')
}

/// [`natural_cmp`] para textos que já passaram por [`fold`].
pub fn natural_folded(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let (mut x, mut y) = (a, b);
    loop {
        match (x.chars().next(), y.chars().next()) {
            (None, None) => return Ordering::Equal,
            (None, _) => return Ordering::Less,
            (_, None) => return Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                // lê o número inteiro, sem os zeros da frente
                let (m, n) = (digits(&mut x), digits(&mut y));
                let o = m.len().cmp(&n.len()).then_with(|| m.cmp(n));
                if o != Ordering::Equal {
                    return o;
                }
            }
            (Some(c), Some(d)) => {
                if c != d {
                    return c.cmp(&d);
                }
                x = x.get(c.len_utf8()..).unwrap_or("");
                y = y.get(d.len_utf8()..).unwrap_or("");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caminhos() {
        let mut t = Tree::new("Disco Local (C:)");
        let a = t.ensure_path(ROOT, r"\Users\Ana\Fotos");
        let b = t.ensure_path(ROOT, r"\users\ANA\Vídeos");
        assert_eq!(t.path(a, "C:"), r"C:\Users\Ana\Fotos");
        assert_eq!(t.path(b, "C:"), r"C:\Users\Ana\Vídeos");
        assert_eq!(t.len(), 5);
        assert_eq!(t.find_path(ROOT, r"\Users\ana\fotos"), Some(a));
        let users = t.find_path(ROOT, r"\Users").unwrap();
        assert!(t.is_inside(a, users) && !t.is_inside(users, a));
        assert_eq!(t.descendants(users).iter().filter(|m| **m).count(), 4);
    }

    #[test]
    fn ordem_natural() {
        let mut v = vec!["foto 10", "Foto 2", "ação", "foto 02b", "arvore"];
        v.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(v, vec!["ação", "arvore", "Foto 2", "foto 02b", "foto 10"]);
    }
}
