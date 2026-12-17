//! Análise rápida: lê os registros do sistema de arquivos, monta as pastas e confere no disco
//! quais arquivos ainda têm conteúdo. Funciona em volumes, imagens e discos inteiros.

use std::collections::{HashMap, HashSet};

use lazaro_core::{BlockSource, ByteRange, FileTime, View};
use lazaro_fat::{ChainGuess, FatKind, FatVolume};
use lazaro_ntfs::{
    AllocState, Catalog, DataStream, DeletedFile, NameTrace, Ntfs, NtfsError, ScanOptions,
    ScanStage, StreamContent, recycle, volume::SegKind, volume::segments,
};

use crate::kinds::{Kind, ext_of, kind_of_ext};
use crate::location::Location;
use crate::model::{Condition, Content, Extent, Item, Key, Notes, Origin, Probe};
use crate::partition;
use crate::probe::{self, Sample};
use crate::tree::{NodeKind, ROOT, Tree};
use crate::view::SearchIndex;

pub const ORPHANS: &str = "Pasta de origem perdida";
pub const RECYCLE: &str = "Lixeira (pasta original perdida)";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fs {
    Ntfs,
    Fat(FatKind),
    /// Sem sistema de arquivos reconhecido: só a busca profunda encontra algo.
    Unknown,
}

impl Fs {
    pub fn label(self) -> &'static str {
        match self {
            Fs::Ntfs => "NTFS",
            Fs::Fat(FatKind::Fat12) => "FAT12",
            Fs::Fat(FatKind::Fat16) => "FAT16",
            Fs::Fat(FatKind::Fat32) => "FAT32",
            Fs::Fat(FatKind::ExFat) => "exFAT",
            Fs::Unknown => "não reconhecido",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Part {
    pub offset: u64,
    pub len: u64,
    pub fs: Fs,
    pub cluster_size: u64,
    /// Pasta da partição na árvore.
    pub root: u32,
    /// Nome dado ao volume; vazio se não houver.
    pub label: String,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct AnalyzeOptions {
    /// Lista também os arquivos existentes (cópias de sombra, discos com defeito).
    pub include_live: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    Opening,
    Records,
    Indexes,
    Folders,
    Probing,
}

impl Stage {
    pub fn label(self) -> &'static str {
        match self {
            Stage::Opening => "Abrindo a unidade",
            Stage::Records => "Lendo os registros de arquivos",
            Stage::Indexes => "Procurando nomes nas listagens das pastas",
            Stage::Folders => "Remontando as pastas",
            Stage::Probing => "Conferindo quais ainda têm conteúdo",
        }
    }
}

/// Números e avisos da análise.
#[derive(Debug, Clone, Default)]
pub struct Report {
    pub records: u64,
    pub unreadable: u64,
    pub free_bytes: u64,
    pub rebuilt: u64,
    pub notes: Vec<String>,
}

pub struct Analysis {
    pub title: String,
    pub parts: Vec<Part>,
    pub tree: Tree,
    pub items: Vec<Item>,
    pub report: Report,
    /// Faixas livres, para a busca profunda: (passo, faixas).
    pub free: Vec<(u64, Vec<ByteRange>)>,
    pub trims: bool,
    pub search: SearchIndex,
}

type Progress<'p> = &'p mut dyn FnMut(Stage, u64, u64);
type Stop<'s> = &'s (dyn Fn() -> bool + Sync);

struct Build {
    tree: Tree,
    items: Vec<Item>,
    samples: Vec<Sample>,
    report: Report,
}

impl Build {
    fn note(&mut self, s: &str) {
        self.report.notes.push(s.to_string());
    }
}

const USED_BACKUP: &str = "O início da unidade está danificado; foi usada a cópia de segurança.";

/// Executa a análise rápida.
pub fn analyze(
    loc: &Location,
    opts: AnalyzeOptions,
    progress: Progress<'_>,
    stop: Stop<'_>,
) -> Result<Analysis, String> {
    progress(Stage::Opening, 0, 0);
    let src = loc.source();
    let mut b = Build {
        tree: Tree::new(&loc.title),
        items: Vec::new(),
        samples: Vec::new(),
        report: Report::default(),
    };
    let mut parts: Vec<Part> = Vec::new();
    let mut free: Vec<(u64, Vec<ByteRange>)> = Vec::new();

    let whole = analyze_part(loc, opts, &mut b, (0, src.len()), ROOT, 0, progress, stop)?;
    if let Some((part, ranges)) = whole {
        free.push((part.cluster_size, ranges));
        parts.push(part);
    } else {
        let table = partition::list(src);
        let mut outside = 0u64;
        for (i, p) in table.iter().enumerate() {
            let index = parts.len() as u16;
            let title = |label: &str| {
                let sep = if label.is_empty() { "" } else { ": " };
                format!(
                    "Partição {}{sep}{label} ({})",
                    i + 1,
                    crate::fmt::size(p.len)
                )
            };
            let node = b.tree.ensure(ROOT, &title(&p.name), NodeKind::Drive);
            let at = (p.start, p.len);
            let got = analyze_part(loc, opts, &mut b, at, node, index, progress, stop)?;
            if let Some((part, _)) = got.as_ref().filter(|(p, _)| !p.label.is_empty()) {
                b.tree.rename(node, title(&part.label));
            }
            if p.start > outside {
                free.push((4096, vec![span(outside, p.start - outside)]));
            }
            outside = outside.max(p.start + p.len);
            let (part, ranges) = got.unwrap_or_else(|| {
                let part = Part {
                    offset: p.start,
                    len: p.len,
                    fs: Fs::Unknown,
                    cluster_size: 4096,
                    root: node,
                    label: String::new(),
                };
                (part, vec![span(p.start, p.len)])
            });
            free.push((part.cluster_size, ranges));
            parts.push(part);
        }
        if table.is_empty() {
            parts.push(Part {
                offset: 0,
                len: src.len(),
                fs: Fs::Unknown,
                cluster_size: 512,
                root: ROOT,
                label: String::new(),
            });
            free.push((512, vec![span(0, src.len())]));
            b.note(
                "O sistema de arquivos não foi reconhecido (RAW, formatado ou de outro sistema). \
                 A análise profunda procura os arquivos pelo conteúdo.",
            );
        } else if outside < src.len() {
            free.push((4096, vec![span(outside, src.len() - outside)]));
        }
    }
    if stop() {
        return Err("cancelado".into());
    }
    let samples = std::mem::take(&mut b.samples);
    probe::run(
        src,
        &mut b.items,
        samples,
        loc.is_rotational(),
        &mut |a, n| progress(Stage::Probing, a, n),
        stop,
    );
    if stop() {
        return Err("cancelado".into());
    }
    b.report.free_bytes = free.iter().flat_map(|(_, r)| r).map(|r| r.len).sum();
    let mut search = SearchIndex::default();
    for (i, it) in b.items.iter().enumerate() {
        b.tree.attach(it.node, i as u32);
        search.push(&it.name);
    }
    Ok(Analysis {
        title: loc.title.clone(),
        parts,
        tree: b.tree,
        items: b.items,
        report: b.report,
        free,
        trims: loc.trims(),
        search,
    })
}

fn span(start: u64, len: u64) -> ByteRange {
    ByteRange { start, len }
}

/// Analisa uma partição. `None` se o sistema de arquivos não for reconhecido.
#[allow(clippy::too_many_arguments)] // contexto da análise, só usado aqui
fn analyze_part(
    loc: &Location,
    opts: AnalyzeOptions,
    b: &mut Build,
    (offset, len): (u64, u64),
    root: u32,
    index: u16,
    progress: Progress<'_>,
    stop: Stop<'_>,
) -> Result<Option<(Part, Vec<ByteRange>)>, String> {
    let view = View::new(loc.source(), offset, len);
    let mut part = Part {
        offset,
        len,
        fs: Fs::Unknown,
        cluster_size: 4096,
        root,
        label: String::new(),
    };
    if let Ok(ntfs) = Ntfs::open(&view) {
        part.fs = Fs::Ntfs;
        part.cluster_size = ntfs.cluster_size();
        part.label = clean_label(&ntfs.label());
        if ntfs.used_backup_boot {
            b.note(USED_BACKUP);
        }
        if ntfs.used_mirror {
            b.note("A tabela de arquivos foi localizada pela cópia de segurança.");
        }
        let sys = if offset == 0 {
            loc.system_bitmap(ntfs.total_clusters())
        } else {
            None
        };
        let so = ScanOptions {
            include_live: opts.include_live,
            index_traces: true,
        };
        let cat = Catalog::build_with(
            &ntfs,
            sys.as_deref(),
            so,
            &mut |s, a, n| {
                let stage = match s {
                    ScanStage::Records => Stage::Records,
                    ScanStage::Indexes => Stage::Indexes,
                };
                progress(stage, a, n);
            },
            &|| stop(),
        )
        .map_err(|e| match e {
            NtfsError::Cancelled => "cancelado".to_string(),
            e => e.to_string(),
        })?;
        progress(Stage::Folders, 0, 0);
        let free = shift(cat.free_ranges(), offset);
        ntfs_items(b, &cat, &part, index, &free);
        return Ok(Some((part, free)));
    }
    if let Ok(fat) = FatVolume::open(&view) {
        part.fs = Fs::Fat(fat.kind());
        part.cluster_size = fat.cluster_size();
        part.label = clean_label(&fat.label());
        if fat.used_backup_boot() {
            b.note(USED_BACKUP);
        }
        let scan = fat
            .scan(
                opts.include_live,
                &mut |a, n| progress(Stage::Records, a, n),
                &|| stop(),
            )
            .map_err(|e| e.to_string())?;
        progress(Stage::Folders, 0, 0);
        let free = shift(fat.free_ranges(), offset);
        fat_items(b, &scan, &part, index, &free);
        return Ok(Some((part, free)));
    }
    Ok(None)
}

fn clean_label(s: &str) -> String {
    let s: String = s.chars().filter(|c| !c.is_control()).collect();
    match s.trim() {
        "NO NAME" => String::new(),
        t => t.to_string(),
    }
}

fn shift(mut v: Vec<ByteRange>, by: u64) -> Vec<ByteRange> {
    for r in &mut v {
        r.start += by;
    }
    v
}

/// Acrescenta um trecho, unindo ao anterior quando for contínuo.
fn push_extent(out: &mut Vec<Extent>, at: Option<u64>, len: u64) {
    if len == 0 {
        return;
    }
    if let Some(l) = out.last_mut() {
        let joins = match (l.at, at) {
            (Some(a), Some(b)) => a + l.len == b,
            (None, None) => true,
            _ => false,
        };
        if joins {
            l.len += len;
            return;
        }
    }
    out.push(Extent { at, len });
}

/// Trechos de um fluxo não residente, cortados no tamanho e com zeros depois do que o NTFS
/// considera gravado.
pub(crate) fn stream_extents(s: &DataStream, cs: u64, base: u64) -> Vec<Extent> {
    let mut out = Vec::new();
    let init = s.init_size.min(s.size);
    let mut pos = 0u64;
    for seg in segments(s.runs(), 0, s.size.div_ceil(cs)) {
        let len = seg.len.saturating_mul(cs).min(s.size - pos);
        let valid = init.saturating_sub(pos).min(len);
        let at = match seg.kind {
            SegKind::Mapped(lcn) => Some(base + lcn * cs),
            SegKind::Sparse | SegKind::Missing => None,
        };
        push_extent(&mut out, at, valid);
        push_extent(&mut out, None, len - valid);
        pos += len;
        if pos >= s.size {
            break;
        }
    }
    out
}

/// Item ainda sem conteúdo.
pub(crate) fn new_item(key: Key, part: u16, node: u32, name: String) -> Item {
    let kind: Kind = kind_of_ext(&ext_of(&name));
    Item {
        key,
        part,
        node,
        name,
        kind,
        size: 0,
        known_size: 0,
        created: FileTime(0),
        modified: FileTime(0),
        accessed: FileTime(0),
        deleted_at: FileTime(0),
        origin: Origin::FileSystem,
        content: Content::None,
        condition: Condition::NameOnly,
        free_pct: 0,
        notes: Notes::default(),
        probe: Probe::default(),
        dimensions: None,
    }
}

/// `C:\Users\Ana\a.jpg` → (`\Users\Ana`, `a.jpg`).
fn split_original(path: &str) -> (String, String) {
    let p = match path.as_bytes().get(1) {
        Some(b':') => path.get(2..).unwrap_or(""),
        _ => path,
    };
    match p.rsplit_once('\\') {
        Some((d, n)) => (d.to_string(), n.to_string()),
        None => (String::new(), p.to_string()),
    }
}

/// Traduz caminhos do sistema para os que a pessoa conhece (Lixeira, órfãos).
struct Paths {
    /// Pasta na Lixeira (minúsculas) → caminho original.
    recycled_dirs: HashMap<String, String>,
    nodes: HashMap<String, u32>,
    root: u32,
}

impl Paths {
    fn node(&mut self, tree: &mut Tree, dir: &str) -> u32 {
        if let Some(&n) = self.nodes.get(dir) {
            return n;
        }
        let node = self.resolve(tree, dir);
        self.nodes.insert(dir.to_string(), node);
        node
    }

    fn resolve(&self, tree: &mut Tree, dir: &str) -> u32 {
        if let Some(rest) = dir.strip_prefix(lazaro_ntfs::ORPHAN_PREFIX) {
            let base = tree.ensure(self.root, ORPHANS, NodeKind::Virtual);
            return tree.ensure_path(base, rest);
        }
        if !recycle::is_recycle_dir(dir) {
            return tree.ensure_path(self.root, dir);
        }
        // procura a pasta da Lixeira mais funda que tenha caminho original conhecido
        let comps: Vec<&str> = dir.split('\\').filter(|c| !c.is_empty()).collect();
        for n in (1..=comps.len()).rev() {
            let (head, tail) = comps.split_at(n);
            let head = format!("\\{}", head.join("\\")).to_lowercase();
            if let Some(orig) = self.recycled_dirs.get(&head) {
                let base = tree.ensure_path(self.root, orig);
                return tree.ensure_path(base, &tail.join("\\"));
            }
        }
        // sem `$Recycle.Bin` nem o identificador do usuário
        let base = tree.ensure(self.root, RECYCLE, NodeKind::Virtual);
        tree.ensure_path(base, &comps.get(2..).unwrap_or(&[]).join("\\"))
    }
}

fn ntfs_items(b: &mut Build, cat: &Catalog, part: &Part, index: u16, free: &[ByteRange]) {
    b.report.records += cat.stats.records;
    b.report.unreadable += cat.stats.unreadable_bytes;
    b.report.rebuilt += cat.stats.orphan_extensions;
    let mut paths = Paths {
        recycled_dirs: HashMap::new(),
        nodes: HashMap::new(),
        root: part.root,
    };
    for f in cat.files.iter().filter(|f| f.is_dir) {
        if let Some(r) = &f.recycle {
            let (d, n) = split_original(&r.original_path);
            paths
                .recycled_dirs
                .insert(f.full_path().to_lowercase(), format!("{d}\\{n}"));
        }
    }
    for f in cat.files.iter().filter(|f| !f.is_dir) {
        if let Some(it) = ntfs_item(b, f, part, index, &mut paths, free) {
            b.items.push(it);
        }
    }
    let mut seen: HashSet<(u32, String)> = HashSet::new();
    for t in &cat.traces {
        trace_item(b, t, index, &mut paths, &mut seen);
    }
    for f in cat.files.iter().filter(|f| f.is_dir && !f.in_use) {
        let path = f.full_path();
        let shown = if recycle::is_recycle_dir(&f.dir_path) {
            paths.recycled_dirs.get(&path.to_lowercase())
        } else {
            Some(&path)
        };
        if let Some(n) = shown.and_then(|p| b.tree.find_path(part.root, p)) {
            b.tree.mark_deleted(n);
        }
    }
}

fn ntfs_item(
    b: &mut Build,
    f: &DeletedFile,
    part: &Part,
    index: u16,
    paths: &mut Paths,
    free: &[ByteRange],
) -> Option<Item> {
    let raw_name = f.name();
    let in_bin = recycle::is_recycle_dir(&f.dir_path);
    let bin_kind = if in_bin {
        recycle::split_name(&raw_name).map(|(k, _)| k)
    } else {
        None
    };
    if bin_kind == Some('I') || (f.in_use && raw_name.starts_with('$') && f.dir_path.is_empty()) {
        return None; // índice da Lixeira ou metadado do sistema
    }
    let (dir, mut name) = match (&f.recycle, bin_kind) {
        (Some(r), Some('R')) => split_original(&r.original_path),
        _ => (f.dir_path.clone(), raw_name),
    };
    if f.names.is_empty() {
        name = format!("sem nome {}", f.record);
    }
    let node = paths.node(&mut b.tree, &dir);
    let rebuilt = f.origin == lazaro_ntfs::Origin::Extension;
    let key = if rebuilt {
        Key::Extension(f.record)
    } else {
        Key::Mft(f.record)
    };
    let mut it = new_item(key, index, node, name);
    if rebuilt {
        it.origin = Origin::Rebuilt;
    }
    it.created = f.created();
    it.modified = f.modified();
    it.accessed = f.accessed();
    it.notes.recycled = in_bin;
    if let Some(r) = &f.recycle {
        it.deleted_at = r.deleted_at;
    }
    let extra = f.streams.iter().filter(|s| !s.name.is_empty()).count();
    it.notes.alternate_streams = extra.min(255) as u8;
    let main = f.main_stream();
    if let Some(s) = main {
        fill_stream(&mut it, s, part);
        it.notes.map_incomplete |= f.ext_missing && !s.is_resident() && !rebuilt;
    }
    it.known_size = f.hint_size.max(it.size);
    let a = &f.alloc;
    it.free_pct = (a.free * 100)
        .checked_div(a.clusters + a.missing)
        .map_or(100, |p| p.min(100)) as u8;
    it.condition = match a.state {
        _ if f.in_use && it.size > 0 => Condition::Existing,
        _ if f.in_use => Condition::Empty,
        AllocState::Resident if it.size == 0 && f.hint_size > 0 => Condition::NameOnly,
        AllocState::Resident if it.size == 0 => Condition::Empty,
        AllocState::Resident => Condition::Excellent,
        AllocState::Empty => Condition::Empty,
        AllocState::NameOnly | AllocState::NoData => Condition::NameOnly,
        AllocState::Overwritten => Condition::Overwritten,
        AllocState::Free | AllocState::Partial(_) => Condition::Unchecked,
    };
    if it.condition != Condition::Unchecked {
        return Some(it);
    }
    let n = b.items.len() as u32;
    if let (Content::Packed(_), Some(s)) = (&it.content, main) {
        // comprimido: confere os clusters, mas o começo não dá para comparar com o tipo
        let cs = part.cluster_size;
        let raw: Vec<Extent> = s
            .runs()
            .iter()
            .filter_map(|r| {
                Some(Extent {
                    at: Some(part.offset + r.lcn? * cs),
                    len: r.len * cs,
                })
            })
            .collect();
        let from = b.samples.len();
        probe::samples_for(n, &raw, free, &mut b.samples);
        for s in b.samples.get_mut(from..).unwrap_or(&mut []) {
            s.head = false;
        }
    } else if it.extents().iter().all(|e| e.at.is_none()) {
        it.condition = Condition::Good; // só trechos esparsos: o conteúdo é zeros mesmo
    } else {
        probe::samples_for(n, it.extents(), free, &mut b.samples);
    }
    Some(it)
}

/// Copia tamanho, conteúdo e observações de um fluxo NTFS.
pub(crate) fn fill_stream(it: &mut Item, s: &DataStream, part: &Part) {
    it.size = s.size;
    it.notes.encrypted = s.is_encrypted();
    it.notes.compressed = s.is_compressed();
    it.notes.size_guessed = s.size_guessed;
    it.notes.map_incomplete = !s.runlist_complete() && !s.size_guessed;
    it.content = match &s.content {
        StreamContent::Resident(v) => Content::Inline(v.clone().into_boxed_slice()),
        StreamContent::NonResident { .. } if s.size == 0 => Content::None,
        StreamContent::NonResident { .. } if s.is_compressed() => {
            Content::Packed(Box::new(s.clone()))
        }
        StreamContent::NonResident { .. } => {
            let ext = stream_extents(s, part.cluster_size, part.offset);
            if s.size_guessed && ext.iter().any(|e| e.at.is_none()) {
                it.notes.map_incomplete = true; // falta o começo ou um pedaço do meio
            }
            Content::Extents(ext.into_boxed_slice())
        }
    };
}

fn trace_item(
    b: &mut Build,
    t: &NameTrace,
    index: u16,
    paths: &mut Paths,
    seen: &mut HashSet<(u32, String)>,
) {
    if t.is_dir() || t.name.real_size == 0 || recycle::is_recycle_dir(&t.dir_path) {
        return;
    }
    let node = paths.node(&mut b.tree, &t.dir_path);
    if !seen.insert((node, t.name.name.to_lowercase())) {
        return;
    }
    let key = match t.file {
        Some(r) => Key::Trace(r.to_raw()),
        None => Key::Trace((1 << 63) | b.items.len() as u64),
    };
    let mut it = new_item(key, index, node, t.name.name.clone());
    it.origin = Origin::NameTrace;
    it.known_size = t.name.real_size;
    it.created = t.name.created;
    it.modified = t.name.modified;
    it.accessed = t.name.accessed;
    b.items.push(it);
}

pub(crate) fn to_utc(t: FileTime) -> FileTime {
    #[cfg(windows)]
    {
        lazaro_io::from_local(t)
    }
    #[cfg(not(windows))]
    {
        t
    }
}

/// Pasta de cada entrada FAT na árvore (para arquivos, a pasta-mãe).
fn fat_nodes(tree: &mut Tree, scan: &lazaro_fat::FatScan, root: u32) -> Vec<u32> {
    let mut nodes: Vec<Option<u32>> = vec![None; scan.entries.len()];
    for i in 0..scan.entries.len() {
        // sobe até achar uma pasta já resolvida e desce criando as que faltam
        let mut chain = Vec::new();
        let mut cur = Some(i);
        while let Some(c) = cur {
            if chain.len() > 1024 || nodes.get(c).copied().flatten().is_some() {
                break;
            }
            let Some(e) = scan.entries.get(c) else { break };
            chain.push(c);
            cur = e.parent.filter(|p| *p != c);
        }
        for c in chain.into_iter().rev() {
            let Some(e) = scan.entries.get(c) else {
                continue;
            };
            let mut node = e
                .parent
                .and_then(|p| nodes.get(p).copied().flatten())
                .unwrap_or(root);
            if e.is_dir {
                node = tree.ensure(node, &e.name, NodeKind::Folder);
                if e.deleted {
                    tree.mark_deleted(node);
                }
            }
            if let Some(s) = nodes.get_mut(c) {
                *s = Some(node);
            }
        }
    }
    nodes.into_iter().map(|n| n.unwrap_or(root)).collect()
}

fn fat_items(
    b: &mut Build,
    scan: &lazaro_fat::FatScan,
    part: &Part,
    index: u16,
    free: &[ByteRange],
) {
    b.report.records += scan.entries.len() as u64;
    b.report.unreadable += scan.unreadable_bytes;
    let nodes = fat_nodes(&mut b.tree, scan, part.root);
    for (e, node) in scan.entries.iter().zip(nodes) {
        if e.is_dir {
            continue;
        }
        let mut it = new_item(Key::Dir(e.id), index, node, e.name.clone());
        // o FAT guarda a hora local, sem fuso
        let utc = |t: FileTime| match part.fs {
            Fs::Fat(FatKind::ExFat) => t,
            _ if t.is_zero() => t,
            _ => to_utc(t),
        };
        it.created = utc(e.created);
        it.modified = utc(e.modified);
        it.accessed = utc(e.accessed);
        it.known_size = e.size;
        it.notes.name_damaged = e.name_damaged;
        it.notes.chain_guessed = e.deleted
            && e.clusters > 1
            && matches!(
                e.guess,
                ChainGuess::Contiguous | ChainGuess::SkippedAllocated
            );
        let mut ext = Vec::new();
        let mut pos = 0u64;
        for r in &e.extents {
            let len = r.len.min(e.size.saturating_sub(pos));
            let valid = e.valid_len.saturating_sub(pos).min(len);
            push_extent(&mut ext, Some(part.offset + r.start), valid);
            push_extent(&mut ext, None, len - valid);
            pos += len;
        }
        it.size = pos;
        it.notes.map_incomplete = pos < e.size;
        it.free_pct = (e.free * 100)
            .checked_div(e.clusters)
            .map_or(0, |p| p.min(100)) as u8;
        if e.guess == ChainGuess::SkippedAllocated && pos == e.size {
            it.free_pct = 100; // o que será lido está todo livre
        }
        it.condition = if e.size == 0 {
            Condition::Empty
        } else if !e.deleted {
            Condition::Existing
        } else if ext.iter().all(|x| x.at.is_none()) {
            Condition::NameOnly
        } else if it.free_pct == 0 && e.free == 0 {
            Condition::Overwritten
        } else {
            Condition::Unchecked
        };
        if !ext.is_empty() {
            it.content = Content::Extents(ext.into_boxed_slice());
        }
        if it.condition == Condition::Unchecked {
            probe::samples_for(b.items.len() as u32, it.extents(), free, &mut b.samples);
        }
        b.items.push(it);
    }
}

impl Analysis {
    /// Acrescenta um item achado depois (busca profunda) na pasta indicada.
    pub fn add(&mut self, mut it: Item, node: u32) -> u32 {
        let id = self.items.len() as u32;
        it.node = node;
        self.tree.attach(node, id);
        self.search.push(&it.name);
        self.items.push(it);
        id
    }

    pub fn item(&self, id: u32) -> Option<&Item> {
        self.items.get(id as usize)
    }

    pub fn find_key(&self, key: &str) -> Option<u32> {
        self.items
            .iter()
            .position(|i| i.key.text(i.part) == key)
            .map(|i| i as u32)
    }

    /// Quantos itens (e bytes) em cada condição.
    pub fn by_condition(&self) -> Vec<(Condition, u64, u64)> {
        let mut m: HashMap<Condition, (u64, u64)> = HashMap::new();
        for i in &self.items {
            let e = m.entry(i.condition).or_default();
            e.0 += 1;
            e.1 += i.shown_size();
        }
        Condition::ALL
            .iter()
            .filter_map(|c| m.get(c).map(|(n, s)| (*c, *n, *s)))
            .collect()
    }

    /// Os maiores arquivos apagados, recuperáveis ou não.
    pub fn largest(&self, n: usize) -> Vec<u32> {
        let mut v: Vec<(u64, u32)> = self
            .items
            .iter()
            .enumerate()
            .filter(|(_, i)| i.condition != Condition::Existing)
            .map(|(k, i)| (i.shown_size(), k as u32))
            .collect();
        v.sort_by_key(|x| std::cmp::Reverse(x.0));
        v.truncate(n);
        v.into_iter().map(|x| x.1).collect()
    }

    pub fn source_is_unknown(&self) -> bool {
        self.parts.iter().all(|p| p.fs == Fs::Unknown)
    }

    pub fn reader<'a>(&'a self, src: &'a dyn BlockSource) -> crate::read::Reader<'a> {
        crate::read::Reader::new(src, &self.parts)
    }
}
