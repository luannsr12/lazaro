//! Análise profunda: varre o espaço livre, reconhece arquivos pelo conteúdo e aproveita
//! registros de um NTFS anterior (disco formatado). O que for achado se junta ao que a
//! análise rápida já sabe: um conteúdo no começo de um arquivo conhecido confirma esse
//! arquivo, e um conteúdo com o tamanho exato de um nome perdido recupera o nome.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use lazaro_carve::{Carved, Found, Quality, ScanConfig, ScanProgress};
use lazaro_core::{BlockSource, ByteRange, FileTime, SourceError, read_tolerant};
use lazaro_ntfs::{DeletedFile, parse_loose};

use crate::analyze::{Analysis, Fs, Part, fill_stream, new_item, to_utc};
use crate::kinds::{Kind, ext_of, same_format};
use crate::location::Location;
use crate::model::{Condition, Content, Extent, Item, Key, Origin, Probe};
use crate::probe;
use crate::tree::{NodeKind, ROOT};

pub const FOUND: &str = "Encontrados pelo conteúdo";
pub const OLD: &str = "De uma formatação anterior";
/// Menor tamanho para confiar no casamento "mesmo tamanho exato, mesmo formato".
const MIN_NAME_MATCH: u64 = 4096;

/// O que varrer; independente da [`Analysis`], para rodar em outra thread.
pub struct DeepPlan {
    regions: Vec<(u64, Vec<ByteRange>)>,
    skip: HashSet<u64>,
    known: HashSet<u64>,
    parts: Vec<Part>,
    pub total: u64,
}

/// Arquivo achado pelo conteúdo, com a amostra do miolo.
#[derive(Debug, Clone)]
pub struct DeepFound {
    pub carved: Carved,
    pub probe: Probe,
}

/// Arquivo descrito por um registro de formatação anterior, com o caminho de então.
#[derive(Debug, Clone)]
pub struct OldFile {
    pub dir: String,
    pub item: Item,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct DeepProgress {
    pub done: u64,
    pub total: u64,
    pub found: u64,
    /// Bytes só com zeros.
    pub zero: u64,
    pub unreadable: u64,
}

pub enum DeepEvent {
    Progress(DeepProgress),
    Found(Vec<DeepFound>),
    Old(Vec<OldFile>),
}

/// Observa as leituras grandes da varredura e guarda registros NTFS antigos que passarem.
struct Tap<'a> {
    src: &'a dyn BlockSource,
    parts: &'a [Part],
    seen: Mutex<HashMap<u64, (usize, DeletedFile)>>,
}

impl Tap<'_> {
    const MAX: usize = 400_000;

    fn inspect(&self, offset: u64, buf: &[u8]) {
        let Some((i, part)) = self
            .parts
            .iter()
            .enumerate()
            .find(|(_, p)| offset >= p.offset && offset < p.offset + p.len)
        else {
            return;
        };
        if matches!(part.fs, Fs::Fat(_)) {
            return;
        }
        let cs = part.cluster_size.max(4096);
        for (n, rec) in buf.chunks_exact(1024).enumerate() {
            if rec.get(0..4) != Some(b"FILE") {
                continue;
            }
            let at = offset + n as u64 * 1024;
            let mut copy = rec.to_vec();
            if let Some(f) = parse_loose(&mut copy, part.len / cs, cs) {
                if let Ok(mut s) = self.seen.lock() {
                    if s.len() < Self::MAX {
                        s.insert(at, (i, f));
                    }
                }
            }
        }
    }
}

impl BlockSource for Tap<'_> {
    fn len(&self) -> u64 {
        self.src.len()
    }
    fn sector_size(&self) -> u32 {
        self.src.sector_size()
    }
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), SourceError> {
        self.src.read_at(offset, buf)?;
        if buf.len() >= 64 << 10 {
            self.inspect(offset, buf);
        }
        Ok(())
    }
    fn describe(&self) -> String {
        self.src.describe()
    }
}

fn to_extents(r: &[ByteRange]) -> Vec<Extent> {
    r.iter()
        .map(|r| Extent {
            at: Some(r.start),
            len: r.len,
        })
        .collect()
}

/// Amostra o miolo: o começo pode ter sobrevivido a um TRIM que apagou o resto.
fn sample(src: &dyn BlockSource, c: &Carved) -> Probe {
    let mut v = Vec::new();
    probe::samples_for(0, &to_extents(&c.extents), &c_sorted(&c.extents), &mut v);
    let mut p = Probe::default();
    let mut buf = vec![0u8; 4096];
    for s in v {
        let Some(b) = buf.get_mut(..s.len as usize) else {
            continue;
        };
        if read_tolerant(src, s.at, b).is_ok() {
            p.samples += 1;
            p.zeros += u8::from(b.iter().all(|&x| x == 0));
        }
    }
    p
}

fn c_sorted(r: &[ByteRange]) -> Vec<ByteRange> {
    let mut v = r.to_vec();
    v.sort_by_key(|r| r.start);
    v
}

/// Varre. `on` recebe progresso e achados em lotes.
pub fn run(
    src: &dyn BlockSource,
    plan: &DeepPlan,
    rotational: bool,
    on: &mut dyn FnMut(DeepEvent),
    stop: &(dyn Fn() -> bool + Sync),
) -> Result<DeepProgress, String> {
    let tap = Tap {
        src,
        parts: &plan.parts,
        seen: Mutex::new(HashMap::new()),
    };
    let on = RefCell::new(on);
    let batch: RefCell<Vec<DeepFound>> = RefCell::new(Vec::new());
    let mut total = DeepProgress {
        total: plan.total,
        ..Default::default()
    };
    let flush = || {
        let v = std::mem::take(&mut *batch.borrow_mut());
        if !v.is_empty() {
            (on.borrow_mut())(DeepEvent::Found(v));
        }
    };
    for (step, ranges) in &plan.regions {
        if stop() {
            break;
        }
        let cfg = ScanConfig {
            ranges,
            step: *step,
            skip: &|at| plan.skip.contains(&at),
        };
        let base = total;
        let join = |p: ScanProgress| DeepProgress {
            done: base.done + p.done,
            total: plan.total,
            found: base.found + p.found,
            zero: base.zero + p.zero,
            unreadable: base.unreadable + p.unreadable,
        };
        let end = lazaro_carve::scan(
            &tap,
            &cfg,
            &mut |c| {
                let probe = sample(src, &c);
                batch.borrow_mut().push(DeepFound { carved: c, probe });
            },
            &mut |p| {
                flush();
                (on.borrow_mut())(DeepEvent::Progress(join(p)));
            },
            &|| stop(),
        )
        .map_err(|e| e.to_string())?;
        total = join(end);
        flush();
    }
    let seen = tap.seen.into_inner().unwrap_or_else(|e| e.into_inner());
    if !seen.is_empty() {
        let old = old_files(src, plan, seen, rotational, stop);
        if !old.is_empty() {
            (on.borrow_mut())(DeepEvent::Old(old));
        }
    }
    (on.borrow_mut())(DeepEvent::Progress(total));
    Ok(total)
}

/// Varre e junta tudo à análise, sem outra thread (linha de comando).
pub fn run_into(
    a: &mut Analysis,
    loc: &Location,
    progress: &mut dyn FnMut(DeepProgress),
    stop: &(dyn Fn() -> bool + Sync),
) -> Result<DeepProgress, String> {
    let plan = a.deep_plan();
    let mut index = DeepIndex::new(a);
    let mut on = |e: DeepEvent| match e {
        DeepEvent::Progress(p) => progress(p),
        DeepEvent::Found(v) => {
            a.add_deep(v, &mut index);
        }
        DeepEvent::Old(v) => {
            a.add_old(v);
        }
    };
    run(loc.source(), &plan, loc.is_rotational(), &mut on, stop)
}

/// Monta caminhos e confere o conteúdo dos registros antigos; só fica o que tem dados.
fn old_files(
    src: &dyn BlockSource,
    plan: &DeepPlan,
    seen: HashMap<u64, (usize, DeletedFile)>,
    rotational: bool,
    stop: &(dyn Fn() -> bool + Sync),
) -> Vec<OldFile> {
    let mut all_free: Vec<ByteRange> = plan.regions.iter().flat_map(|(_, r)| r.clone()).collect();
    all_free.sort_by_key(|r| r.start);
    let mut dirs: HashMap<(usize, u64), (u64, String, u16)> = HashMap::new();
    for (part, f) in seen.values().filter(|(_, f)| f.is_dir) {
        if let Some(p) = f.parent() {
            dirs.insert((*part, f.record), (p.record, f.name(), p.seq));
        }
    }
    let path = |part: usize, f: &DeletedFile| -> String {
        let mut names = Vec::new();
        let mut cur = f.parent().map_or(0, |p| p.record);
        while cur != lazaro_ntfs::scan::ROOT_RECORD && names.len() < 64 {
            let Some((parent, name, _)) = dirs.get(&(part, cur)) else {
                names.push("pasta perdida".to_string());
                break;
            };
            names.push(name.clone());
            cur = *parent;
        }
        names.reverse();
        names.join("\\")
    };
    let mut keys: Vec<u64> = seen.keys().copied().collect();
    keys.sort_unstable();
    let mut items = Vec::new();
    let mut paths = Vec::new();
    let mut samples = Vec::new();
    for at in keys {
        let Some((pi, f)) = seen.get(&at) else {
            continue;
        };
        let (Some(part), Some(s), false) = (plan.parts.get(*pi), f.main_stream(), f.is_dir) else {
            continue;
        };
        if s.size == 0 || f.name().starts_with('$') {
            continue;
        }
        let mut it = new_item(Key::Loose(at), *pi as u16, ROOT, f.name());
        fill_stream(&mut it, s, part);
        if matches!(it.content, Content::Packed(_)) {
            continue; // sem o NTFS de origem não há como descomprimir com segurança
        }
        let first = it.first_offset();
        if first.is_some_and(|o| plan.known.contains(&o)) {
            continue;
        }
        it.origin = Origin::OldFileSystem;
        it.created = f.created();
        it.modified = f.modified();
        it.accessed = f.accessed();
        it.known_size = it.size;
        it.condition = if matches!(it.content, Content::Inline(_)) {
            Condition::Excellent
        } else {
            let in_free: u64 = it
                .extents()
                .iter()
                .filter(|e| e.at.is_some_and(|a| probe::contains(&all_free, a)))
                .map(|e| e.len)
                .sum();
            it.free_pct = (in_free * 100).checked_div(it.size).unwrap_or(0).min(100) as u8;
            let n = items.len() as u32;
            probe::samples_for(n, it.extents(), &all_free, &mut samples);
            Condition::Unchecked
        };
        paths.push(path(*pi, f));
        items.push(it);
    }
    probe::run(src, &mut items, samples, rotational, &mut |_, _| {}, stop);
    items
        .into_iter()
        .zip(paths)
        .filter(|(i, _)| {
            matches!(
                i.condition,
                Condition::Excellent | Condition::Good | Condition::Partial
            )
        })
        .map(|(item, dir)| OldFile { dir, item })
        .collect()
}

/// Data guardada dentro do arquivo, em UTC e na hora local.
fn inner_time(f: &Found) -> Option<(FileTime, FileTime)> {
    let w = f.when.filter(|w| w.plausible())?;
    Some(if f.when_local {
        (to_utc(w), w)
    } else {
        (w, crate::fmt::local(w))
    })
}

/// Nome para um arquivo que só tem conteúdo.
fn found_name(c: &Carved, kind: Kind) -> String {
    let at = c.extents.first().map_or(0, |r| r.start) / 512;
    if let Some(t) = &c.found.title {
        let t: String = t
            .chars()
            .map(|c| {
                if c < ' ' || "<>:\"/\\|?*".contains(c) {
                    ' '
                } else {
                    c
                }
            })
            .take(80)
            .collect();
        let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
        if t.chars().filter(|c| c.is_alphanumeric()).count() >= 3 {
            return format!("{t}.{}", c.found.ext);
        }
    }
    let word = match kind {
        Kind::Archive => "Compactado",
        k => k.singular(),
    };
    match inner_time(&c.found) {
        Some((_, local)) => {
            let d = local.to_utc();
            format!(
                "{word} {:04}-{:02}-{:02} {:02}h{:02}m{:02}.{}",
                d.year, d.month, d.day, d.hour, d.minute, d.second, c.found.ext
            )
        }
        None => format!("{word} {at:09}.{}", c.found.ext),
    }
}

impl Analysis {
    /// Prepara a varredura profunda do que está livre.
    pub fn deep_plan(&self) -> DeepPlan {
        let mut skip = HashSet::new();
        let mut known = HashSet::new();
        for it in &self.items {
            let Some(at) = it.first_offset() else {
                continue;
            };
            known.insert(at);
            let settled = matches!(it.condition, Condition::Excellent | Condition::Existing);
            if settled && !it.notes.chain_guessed {
                skip.insert(at);
            }
        }
        DeepPlan {
            total: self.free.iter().flat_map(|(_, r)| r).map(|r| r.len).sum(),
            regions: self.free.clone(),
            skip,
            known,
            parts: self.parts.clone(),
        }
    }

    fn part_at(&self, at: u64) -> u16 {
        self.parts
            .iter()
            .position(|p| at >= p.offset && at < p.offset + p.len)
            .unwrap_or(0) as u16
    }

    /// Junta um lote da busca profunda. Devolve quantos itens novos ou confirmados.
    pub fn add_deep(&mut self, batch: Vec<DeepFound>, index: &mut DeepIndex) -> usize {
        let mut n = 0;
        for d in batch {
            let (c, p) = (d.carved, d.probe);
            let Some(at) = c.extents.first().map(|r| r.start) else {
                continue;
            };
            let holes = p.zeros > 0 && c.found.quality != Quality::Complete;
            let condition = match c.found.quality {
                _ if holes => Condition::Partial,
                Quality::Complete => Condition::Excellent,
                Quality::Declared => Condition::Good,
                Quality::Partial => Condition::Partial,
            };
            let extents = to_extents(&c.extents);
            // 1) conteúdo no começo de um arquivo que já conhecemos; 2) tamanho exato de um
            // nome perdido do mesmo formato
            let by_start = index.by_start.get(&at).copied().filter(|&i| {
                self.item(i)
                    .is_some_and(|it| same_format(&ext_of(&it.name), c.found.ext))
            });
            let exact = condition != Condition::Partial && c.found.size >= MIN_NAME_MATCH;
            let by_size = || -> Option<u32> {
                let v = index.by_size.get(&c.found.size).filter(|_| exact)?;
                let mut fit = v.iter().copied().filter(|&i| {
                    self.item(i).is_some_and(|it| {
                        it.condition == Condition::NameOnly
                            && same_format(&ext_of(&it.name), c.found.ext)
                    })
                });
                let one = fit.next()?;
                fit.next().is_none().then_some(one)
            };
            let matched = by_start.is_none().then(by_size).flatten();
            if let Some(i) = by_start.or(matched) {
                let Some(it) = self.items.get_mut(i as usize) else {
                    continue;
                };
                if condition == Condition::Partial && it.condition <= Condition::Partial {
                    continue; // o sistema de arquivos sabe mais sobre este
                }
                it.size = c.found.size;
                it.known_size = it.known_size.max(it.size);
                it.content = Content::Extents(extents.into_boxed_slice());
                it.condition = condition;
                it.free_pct = 100;
                it.probe = p;
                it.notes.structure_ok = c.found.quality == Quality::Complete;
                it.notes.header_mismatch = false;
                it.notes.map_incomplete = false;
                it.notes.chain_guessed = false;
                it.notes.name_matched = matched.is_some();
                it.dimensions = c.found.dimensions;
                n += 1;
                continue;
            }
            let kind = Kind::from(c.found.category);
            let mut it = new_item(
                Key::Carved(at),
                self.part_at(at),
                ROOT,
                found_name(&c, kind),
            );
            it.kind = kind;
            it.origin = Origin::Content;
            it.size = c.found.size;
            it.known_size = it.size;
            it.content = Content::Extents(extents.into_boxed_slice());
            it.condition = condition;
            it.free_pct = 100;
            it.probe = p;
            it.notes.structure_ok = c.found.quality == Quality::Complete;
            it.dimensions = c.found.dimensions;
            if let Some((utc, _)) = inner_time(&c.found) {
                it.modified = utc;
            }
            let base = self.tree.ensure(ROOT, FOUND, NodeKind::Virtual);
            let node = self.tree.ensure(base, kind.label(), NodeKind::Virtual);
            self.add(it, node);
            n += 1;
        }
        n
    }

    /// Junta os arquivos descritos por registros de uma formatação anterior.
    pub fn add_old(&mut self, old: Vec<OldFile>) -> usize {
        let n = old.len();
        for o in old {
            let base = self.tree.ensure(ROOT, OLD, NodeKind::Virtual);
            let node = self.tree.ensure_path(base, &o.dir);
            self.add(o.item, node);
        }
        n
    }
}

/// Consultas rápidas para casar achados com o que já se conhece.
pub struct DeepIndex {
    by_start: HashMap<u64, u32>,
    by_size: HashMap<u64, Vec<u32>>,
}

impl DeepIndex {
    pub fn new(a: &Analysis) -> DeepIndex {
        let mut by_start = HashMap::new();
        let mut by_size: HashMap<u64, Vec<u32>> = HashMap::new();
        for (i, it) in a.items.iter().enumerate() {
            let i = i as u32;
            if it.condition == Condition::NameOnly && it.known_size >= MIN_NAME_MATCH {
                by_size.entry(it.known_size).or_default().push(i);
            } else if let Some(at) = it.first_offset() {
                by_start.entry(at).or_insert(i);
            }
        }
        DeepIndex { by_start, by_size }
    }
}
