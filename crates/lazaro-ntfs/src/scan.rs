//! Varredura sequencial do `$MFT` e catálogo em memória dos arquivos apagados.
//!
//! Uma passada lê todos os registros. Dos vivos guarda-se só o necessário (pastas, para
//! reconstruir caminhos, e os clusters que ocupam, para saber o que sobrescreveu o quê).
//! Dos apagados guarda-se tudo o que importa para listar, avaliar e recuperar.
//! Nada é gravado em disco.

use std::collections::{HashMap, HashSet};

use lazaro_core::{ByteRange, FileRef, FileTime};

use crate::NtfsError;
use crate::attr::{
    self, AT_ATTRIBUTE_LIST, AT_DATA, AT_FILE_NAME, AT_INDEX_ALLOCATION, AT_STANDARD_INFORMATION,
    ATTR_FLAG_COMPRESSED, ATTR_FLAG_ENCRYPTED, ATTR_FLAG_SPARSE, AttrBody, AttrListEntry, FileName,
    NonResident, StdInfo,
};
use crate::bitmap::{Bitmap, Owned, OwnerIndex};
use crate::index::{self, IndexEntry};
use crate::record::{self, Record, RecordSig};
use crate::recycle::{self, RecycleInfo};
use crate::runlist::Run;
use crate::volume::{Ntfs, SegKind, segments};

pub const ROOT_RECORD: u64 = 5;
pub const BITMAP_RECORD: u64 = 6;
/// Registros 0–15 são metadados do sistema; arquivos de usuário começam depois.
const FIRST_USER_RECORD: u64 = 16;
/// Prefixo do caminho quando a cadeia de pastas se perdeu.
pub const ORPHAN_PREFIX: &str = "<?>";

// ---------------------------------------------------------------------------------------
// Fluxos de dados

#[derive(Debug, Clone)]
pub struct DataStream {
    /// Vazio = fluxo principal; senão, fluxo alternativo (ADS).
    pub name: String,
    pub size: u64,
    pub alloc_size: u64,
    pub init_size: u64,
    pub flags: u16,
    pub compression_unit: u8,
    /// O tamanho exato se perdeu: `size` é o espaço coberto pelos clusters conhecidos.
    pub size_guessed: bool,
    pub content: StreamContent,
}

#[derive(Debug, Clone)]
pub enum StreamContent {
    Resident(Vec<u8>),
    NonResident { runs: Vec<Run>, complete: bool },
}

impl DataStream {
    pub fn is_resident(&self) -> bool {
        matches!(self.content, StreamContent::Resident(_))
    }

    pub fn is_compressed(&self) -> bool {
        self.flags & ATTR_FLAG_COMPRESSED != 0 && self.compression_unit > 0
    }

    pub fn is_encrypted(&self) -> bool {
        self.flags & ATTR_FLAG_ENCRYPTED != 0
    }

    pub fn is_sparse(&self) -> bool {
        self.flags & ATTR_FLAG_SPARSE != 0
    }

    pub fn runs(&self) -> &[Run] {
        match &self.content {
            StreamContent::Resident(_) => &[],
            StreamContent::NonResident { runs, .. } => runs,
        }
    }

    /// A runlist cobre o fluxo inteiro e foi decodificada sem defeitos.
    pub fn runlist_complete(&self) -> bool {
        match &self.content {
            StreamContent::Resident(_) => true,
            StreamContent::NonResident { complete, .. } => *complete,
        }
    }
}

/// Pedaço de um atributo `$DATA` (um fluxo grande pode estar espalhado por vários registros).
#[derive(Debug, Clone)]
struct Piece {
    name: String,
    flags: u16,
    body: AttrBody,
}

fn assemble_streams(pieces: Vec<Piece>, cluster_size: u64) -> Vec<DataStream> {
    let mut order: Vec<String> = Vec::new();
    let mut groups: HashMap<String, Vec<Piece>> = HashMap::new();
    for p in pieces {
        if !groups.contains_key(&p.name) {
            order.push(p.name.clone());
        }
        groups.entry(p.name.clone()).or_default().push(p);
    }
    order.sort_by_key(|n| !n.is_empty()); // principal primeiro, resto na ordem original
    let mut out = Vec::new();
    for name in order {
        let Some(ps) = groups.remove(&name) else {
            continue;
        };
        let resident = ps.iter().find_map(|p| match &p.body {
            AttrBody::Resident(v) => Some((p.flags, v.clone())),
            AttrBody::NonResident(_) => None,
        });
        if let Some((flags, v)) = resident {
            let len = v.len() as u64;
            out.push(DataStream {
                name,
                size: len,
                alloc_size: len,
                init_size: len,
                flags,
                compression_unit: 0,
                size_guessed: false,
                content: StreamContent::Resident(v),
            });
            continue;
        }
        let mut nrs: Vec<(u16, NonResident)> = ps
            .into_iter()
            .filter_map(|p| match p.body {
                AttrBody::NonResident(nr) => Some((p.flags, nr)),
                AttrBody::Resident(_) => None,
            })
            .collect();
        // no mesmo VCN, vale o pedaço que ainda tem clusters (o outro foi esvaziado na exclusão)
        let mapped = |n: &NonResident| n.runs.iter().map(|r| r.len).sum::<u64>();
        nrs.sort_by_key(|(_, n)| (n.start_vcn, std::cmp::Reverse(mapped(n))));
        nrs.dedup_by_key(|(_, n)| n.start_vcn);
        let Some((flags, head)) = nrs.first().cloned() else {
            continue;
        };
        let has_head = head.start_vcn == 0;
        let mut complete = has_head;
        let mut expected = 0u64;
        let mut runs = Vec::new();
        for (_, n) in &nrs {
            if n.start_vcn != expected {
                complete = false;
            }
            complete &= n.runlist_complete;
            runs.extend(n.runs.iter().copied());
            expected = if n.last_vcn == u64::MAX {
                n.start_vcn
            } else {
                n.last_vcn.saturating_add(1)
            };
        }
        let mut size_guessed = !has_head;
        let (size, alloc_size, init_size) = if has_head {
            if expected < head.alloc_size.div_ceil(cluster_size) {
                complete = false;
            }
            if head.real_size == 0 && expected > 0 && runs.iter().any(|r: &Run| r.lcn.is_some()) {
                // o Windows zerou o tamanho ao apagar, mas os clusters continuam mapeados
                size_guessed = true;
                complete = false;
                let s = expected.saturating_mul(cluster_size);
                (s, s, s)
            } else {
                (head.real_size, head.alloc_size, head.init_size)
            }
        } else {
            // sem o primeiro pedaço os tamanhos são desconhecidos: cobre o que se conhece
            let s = expected.saturating_mul(cluster_size);
            (s, s, s)
        };
        out.push(DataStream {
            name,
            size,
            alloc_size,
            init_size,
            flags,
            compression_unit: head.compression_unit,
            size_guessed,
            content: StreamContent::NonResident { runs, complete },
        });
    }
    out
}

// ---------------------------------------------------------------------------------------
// Estado de alocação e verificação de conteúdo

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AllocState {
    /// Conteúdo dentro do próprio registro do `$MFT`: intacto enquanto o registro existir.
    Resident,
    /// Tamanho zero, sem sinal de que já teve conteúdo.
    Empty,
    /// Só restou o nome: o arquivo tinha conteúdo, mas o mapa dos clusters se perdeu.
    NameOnly,
    /// Sem fluxo de dados utilizável (pasta, ou runlist perdida).
    NoData,
    /// Todos os clusters estão livres no bitmap e sem dono.
    Free,
    /// Parte dos clusters foi reutilizada; o número é a porcentagem ainda livre (1–99).
    Partial(u8),
    /// Todos os clusters foram reutilizados.
    Overwritten,
}

impl AllocState {
    pub fn label(&self) -> String {
        match self {
            AllocState::Resident => "residente".into(),
            AllocState::Empty => "vazio".into(),
            AllocState::NameOnly => "só o nome".into(),
            AllocState::NoData => "sem dados".into(),
            AllocState::Free => "livre".into(),
            AllocState::Partial(p) => format!("parcial {p}%"),
            AllocState::Overwritten => "sobrescrito".into(),
        }
    }

    /// Há alguma chance de conteúdo original.
    pub fn recoverable(&self) -> bool {
        matches!(
            self,
            AllocState::Resident | AllocState::Free | AllocState::Partial(_)
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AllocSummary {
    pub state: AllocState,
    /// Clusters mapeados do fluxo principal (dentro do tamanho real).
    pub clusters: u64,
    pub free: u64,
    /// Alocados a um arquivo vivo conhecido.
    pub owned: u64,
    /// Alocados no bitmap, dono não identificado (metadados, ou alocação recente).
    pub unknown_alloc: u64,
    pub sparse: u64,
    /// VCNs sem run (runlist incompleta).
    pub missing: u64,
}

impl Default for AllocSummary {
    fn default() -> Self {
        AllocSummary {
            state: AllocState::NoData,
            clusters: 0,
            free: 0,
            owned: 0,
            unknown_alloc: 0,
            sparse: 0,
            missing: 0,
        }
    }
}

// ---------------------------------------------------------------------------------------
// Arquivos apagados

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum PathState {
    /// Todas as pastas até a raiz existem.
    Live,
    /// Alguma pasta do caminho também foi apagada (mas o caminho é coerente).
    ViaDeleted,
    /// A cadeia quebrou: a pasta-mãe foi reutilizada ou não existe mais.
    Orphan,
}

impl PathState {
    pub fn label(&self) -> &'static str {
        match self {
            PathState::Live => "íntegro",
            PathState::ViaDeleted => "via pasta apagada",
            PathState::Orphan => "órfão",
        }
    }
}

/// De onde veio a entrada.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// Registro principal no `$MFT`.
    Record,
    /// Registros de extensão órfãos: o principal foi reaproveitado, mas pedaços do mapa de
    /// clusters de um arquivo grande sobreviveram.
    Extension,
    /// Registro encontrado fora do `$MFT` atual (disco formatado, `$MFT` antigo).
    Loose,
}

/// Nome e tamanho de um arquivo apagado que só sobrevivem no índice da pasta.
#[derive(Debug, Clone)]
pub struct NameTrace {
    pub file: Option<FileRef>,
    pub name: FileName,
    pub dir_path: String,
    pub path_state: PathState,
}

impl NameTrace {
    pub fn is_dir(&self) -> bool {
        self.name.flags & index::FN_DIRECTORY != 0
    }
}

#[derive(Debug, Clone)]
pub struct DeletedFile {
    pub record: u64,
    pub origin: Origin,
    /// Arquivo existente (só aparece quando a varredura pede também os vivos).
    pub in_use: bool,
    /// Registro principal a que os pedaços pertenciam ([`Origin::Extension`]).
    pub base: Option<FileRef>,
    /// Maior tamanho original conhecido por outras fontes (`$FILE_NAME`, índice, `$I`).
    pub hint_size: u64,
    /// Sequência atual do registro (o NTFS a incrementa ao apagar).
    pub seq: u16,
    pub is_dir: bool,
    /// Todos os `$FILE_NAME`, o melhor primeiro.
    pub names: Vec<FileName>,
    pub si: Option<StdInfo>,
    pub streams: Vec<DataStream>,
    pub lsn: u64,
    pub torn_blocks: u16,
    pub attrs_truncated: bool,
    pub baad: bool,
    /// `$ATTRIBUTE_LIST` aponta registros de extensão que não foram encontrados intactos.
    pub ext_missing: bool,
    /// Caminho da pasta-mãe (começa com `\` ou com [`ORPHAN_PREFIX`]).
    pub dir_path: String,
    pub path_state: PathState,
    pub alloc: AllocSummary,
    pub recycle: Option<RecycleInfo>,
}

impl DeletedFile {
    pub fn name(&self) -> String {
        match self.names.first() {
            Some(n) => n.name.clone(),
            None => format!("[sem nome #{}]", self.record),
        }
    }

    pub fn full_path(&self) -> String {
        let name = self.name();
        if self.dir_path.is_empty() {
            format!("\\{name}")
        } else {
            format!("{}\\{name}", self.dir_path)
        }
    }

    pub fn main_stream(&self) -> Option<&DataStream> {
        self.streams.iter().find(|s| s.name.is_empty())
    }

    pub fn size(&self) -> u64 {
        self.main_stream().map_or(0, |s| s.size)
    }

    pub fn parent(&self) -> Option<FileRef> {
        self.names.first().map(|n| n.parent)
    }

    /// Extensão em minúsculas, sem o ponto.
    pub fn extension(&self) -> String {
        let n = self.name();
        match n.rsplit_once('.') {
            Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() && ext.len() <= 16 => {
                ext.to_lowercase()
            }
            _ => String::new(),
        }
    }

    pub fn modified(&self) -> FileTime {
        match self.si {
            Some(si) if !si.modified.is_zero() => si.modified,
            _ => self.names.first().map_or(FileTime(0), |n| n.modified),
        }
    }

    pub fn created(&self) -> FileTime {
        match self.si {
            Some(si) if !si.created.is_zero() => si.created,
            _ => self.names.first().map_or(FileTime(0), |n| n.created),
        }
    }

    pub fn accessed(&self) -> FileTime {
        match self.si {
            Some(si) if !si.accessed.is_zero() => si.accessed,
            _ => self.names.first().map_or(FileTime(0), |n| n.accessed),
        }
    }
}

/// Estado de um run de um arquivo apagado (para a visão detalhada).
#[derive(Debug, Clone)]
pub struct RunState {
    pub run: Run,
    pub free: u64,
    pub unknown_alloc: u64,
    pub owned: Vec<Owned>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScanStats {
    pub records: u64,
    pub in_use: u64,
    pub deleted: u64,
    pub deleted_dirs: u64,
    pub extensions: u64,
    /// Arquivos cujo registro principal se perdeu, achados pelas extensões.
    pub orphan_extensions: u64,
    pub empty: u64,
    pub other: u64,
    pub baad: u64,
    pub torn: u64,
    pub parse_errors: u64,
    pub unreadable_bytes: u64,
    pub live_dirs: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BitmapSource {
    /// `$Bitmap` lido do volume.
    Volume,
    /// `$Bitmap` do volume unido ao bitmap fornecido pelo sistema (mais atual).
    Merged,
    /// Só o bitmap do sistema.
    System,
    /// Nenhum: tudo é tratado como alocado (avaliação pessimista).
    Unknown,
}

#[derive(Debug, Clone)]
struct DirNode {
    seq: u16,
    in_use: bool,
    parent: FileRef,
    name: String,
}

/// O que a varredura deve devolver além dos registros apagados.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScanOptions {
    /// Inclui os arquivos existentes (cópias de sombra, imagens, discos com defeito).
    pub include_live: bool,
    /// Lê os índices das pastas atrás de nomes cujo registro já foi reaproveitado.
    pub index_traces: bool,
}

impl Default for ScanOptions {
    fn default() -> Self {
        ScanOptions {
            include_live: false,
            index_traces: true,
        }
    }
}

/// Etapa em andamento, para o progresso.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScanStage {
    Records,
    Indexes,
}

#[derive(Debug, Clone)]
struct ExtRec {
    used: bool,
    no: u64,
    base_seq: u16,
    pieces: Vec<Piece>,
    names: Vec<FileName>,
}

struct Extracted {
    names: Vec<FileName>,
    si: Option<StdInfo>,
    pieces: Vec<Piece>,
    attr_list: Option<AttrBody>,
    non_resident_runs: Vec<Run>,
    index_alloc: Vec<NonResident>,
}

fn extract(rec: Record, want_runs: bool) -> Extracted {
    let mut ex = Extracted {
        names: Vec::new(),
        si: None,
        pieces: Vec::new(),
        attr_list: None,
        non_resident_runs: Vec::new(),
        index_alloc: Vec::new(),
    };
    for a in rec.attrs {
        if want_runs {
            if let AttrBody::NonResident(nr) = &a.body {
                ex.non_resident_runs.extend(nr.runs.iter().copied());
            }
        }
        match a.type_code {
            AT_STANDARD_INFORMATION => {
                if let AttrBody::Resident(v) = &a.body {
                    ex.si = attr::parse_std_info(v);
                }
            }
            AT_FILE_NAME => {
                if let AttrBody::Resident(v) = &a.body {
                    if let Some(f) = attr::parse_file_name(v) {
                        ex.names.push(f);
                    }
                }
            }
            AT_DATA => ex.pieces.push(Piece {
                name: a.name,
                flags: a.flags,
                body: a.body,
            }),
            AT_ATTRIBUTE_LIST => ex.attr_list = Some(a.body),
            AT_INDEX_ALLOCATION if a.name == "$I30" => {
                if let AttrBody::NonResident(nr) = a.body {
                    ex.index_alloc.push(nr);
                }
            }
            _ => {}
        }
    }
    sort_names(&mut ex.names);
    ex
}

fn sort_names(names: &mut Vec<FileName>) {
    names.sort_by_key(|n| n.rank());
    let mut seen = HashSet::new();
    names.retain(|n| seen.insert((n.parent, n.name.clone())));
}

/// A referência `r` (feita quando o arquivo existia) ainda aponta para esta pasta?
fn seq_ok(node: &DirNode, ref_seq: u16) -> bool {
    if ref_seq == 0 {
        return true;
    }
    if node.in_use {
        node.seq == ref_seq
    } else {
        node.seq == ref_seq || node.seq == ref_seq.wrapping_add(1)
    }
}

// ---------------------------------------------------------------------------------------
// Catálogo

pub struct Catalog {
    pub files: Vec<DeletedFile>,
    /// Arquivos dos quais só restou o nome no índice da pasta.
    pub traces: Vec<NameTrace>,
    by_record: HashMap<u64, usize>,
    pub stats: ScanStats,
    pub bitmap_source: BitmapSource,
    bitmap: Bitmap,
    owners: OwnerIndex,
    cluster_size: u64,
}

struct Builder<'n, 'a> {
    ntfs: &'n Ntfs<'a>,
    opts: ScanOptions,
    /// Sequência de cada registro em uso (0 = livre).
    live_seq: Vec<u16>,
    /// Blocos de índice por pasta.
    indexes: HashMap<u64, Vec<NonResident>>,
    st: ScanStats,
    dirs: HashMap<u64, DirNode>,
    owners_raw: Vec<Owned>,
    files: Vec<DeletedFile>,
    file_pieces: Vec<Vec<Piece>>,
    pending_lists: Vec<(usize, AttrBody)>,
    ext_free: HashMap<u64, Vec<ExtRec>>,
}

impl Builder<'_, '_> {
    fn process(&mut self, rec_no: u64, rb: &mut [u8]) {
        let sig = record::signature(rb);
        match sig {
            RecordSig::Empty => {
                self.st.empty += 1;
                return;
            }
            RecordSig::Other => {
                self.st.other += 1;
                return;
            }
            RecordSig::Baad => self.st.baad += 1,
            RecordSig::File => {}
        }
        let rec = match record::parse(rb, self.ntfs.total_clusters()) {
            Ok(r) => r,
            Err(_) => {
                self.st.parse_errors += 1;
                return;
            }
        };
        let h = rec.header.clone();
        if h.torn_blocks > 0 {
            self.st.torn += 1;
        }
        if h.in_use() {
            self.st.in_use += 1;
            let owner = if h.is_extension() {
                h.base.record
            } else {
                rec_no
            };
            let live_dir = h.is_dir() && !h.is_extension();
            let attrs_truncated = rec.attrs_truncated;
            let mut ex = extract(rec, true);
            if let Some(s) = self.live_seq.get_mut(rec_no as usize) {
                *s = h.seq;
            }
            if self.opts.index_traces && !ex.index_alloc.is_empty() {
                let parts = std::mem::take(&mut ex.index_alloc);
                self.indexes.entry(owner).or_default().extend(parts);
            }
            for r in &ex.non_resident_runs {
                if let Some(lcn) = r.lcn {
                    self.owners_raw.push(Owned {
                        lcn,
                        len: r.len,
                        owner,
                    });
                }
            }
            if live_dir {
                if let Some(n) = ex.names.first() {
                    self.st.live_dirs += 1;
                    self.dirs.insert(
                        rec_no,
                        DirNode {
                            seq: h.seq,
                            in_use: true,
                            parent: n.parent,
                            name: n.name.clone(),
                        },
                    );
                }
            }
            if self.opts.include_live && rec_no >= FIRST_USER_RECORD {
                if h.is_extension() {
                    self.push_extension(rec_no, h.base, ex);
                } else {
                    self.push_file(rec_no, &h, ex, attrs_truncated);
                }
            }
            return;
        }
        if h.is_extension() {
            self.st.extensions += 1;
            let ex = extract(rec, false);
            self.push_extension(rec_no, h.base, ex);
            return;
        }
        if rec_no < FIRST_USER_RECORD {
            return;
        }
        let attrs_truncated = rec.attrs_truncated;
        let mut ex = extract(rec, false);
        if self.opts.index_traces && !ex.index_alloc.is_empty() {
            let parts = std::mem::take(&mut ex.index_alloc);
            self.indexes.entry(rec_no).or_default().extend(parts);
        }
        if ex.names.is_empty() && ex.pieces.is_empty() && ex.attr_list.is_none() {
            return; // registro liberado sem nada que identifique ou contenha um arquivo
        }
        if h.is_dir() {
            self.st.deleted_dirs += 1;
            if let Some(n) = ex.names.first() {
                self.dirs.insert(
                    rec_no,
                    DirNode {
                        seq: h.seq,
                        in_use: false,
                        parent: n.parent,
                        name: n.name.clone(),
                    },
                );
            }
        } else {
            self.st.deleted += 1;
        }
        self.push_file(rec_no, &h, ex, attrs_truncated);
    }

    fn push_extension(&mut self, no: u64, base: FileRef, ex: Extracted) {
        self.ext_free.entry(base.record).or_default().push(ExtRec {
            used: false,
            no,
            base_seq: base.seq,
            pieces: ex.pieces,
            names: ex.names,
        });
    }

    fn push_file(
        &mut self,
        rec_no: u64,
        h: &record::RecordHeader,
        ex: Extracted,
        attrs_truncated: bool,
    ) {
        let idx = self.files.len();
        if let Some(list) = ex.attr_list {
            self.pending_lists.push((idx, list));
        }
        let mut f = new_file(rec_no, h.seq, ex.names);
        f.in_use = h.in_use();
        f.is_dir = h.is_dir();
        f.si = ex.si;
        f.lsn = h.lsn;
        f.torn_blocks = h.torn_blocks;
        f.attrs_truncated = attrs_truncated;
        f.baad = h.sig == RecordSig::Baad;
        self.files.push(f);
        self.file_pieces.push(ex.pieces);
    }

    /// Junta os pedaços guardados em registros de extensão aos arquivos que os listam.
    fn merge_extensions(&mut self) {
        let pending = std::mem::take(&mut self.pending_lists);
        for (idx, list) in pending {
            let bytes = match list {
                AttrBody::Resident(v) => v,
                AttrBody::NonResident(nr) => {
                    let mut v = vec![0u8; nr.real_size.min(256 * 1024) as usize];
                    match self.ntfs.read_runs(&nr.runs, 0, &mut v) {
                        Ok(_) => v,
                        Err(_) => Vec::new(),
                    }
                }
            };
            let entries: Vec<AttrListEntry> = attr::parse_attr_list(&bytes);
            let Some(file) = self.files.get(idx) else {
                continue;
            };
            let (base_no, base_seq) = (file.record, file.seq);
            let mut wanted: Vec<u64> = entries
                .iter()
                .filter(|e| {
                    e.record.record != base_no
                        && (e.type_code == AT_DATA || e.type_code == AT_FILE_NAME)
                })
                .map(|e| e.record.record)
                .collect();
            wanted.sort_unstable();
            wanted.dedup();
            let mut missing = false;
            let mut extra_pieces = Vec::new();
            let mut extra_names = Vec::new();
            let mut candidates = self.ext_free.get_mut(&base_no);
            for no in wanted {
                let found = candidates.as_mut().and_then(|c| {
                    c.iter_mut()
                        .find(|x| x.no == no && same_generation(x.base_seq, base_seq))
                });
                match found {
                    Some(x) => {
                        x.used = true;
                        extra_pieces.extend(x.pieces.iter().cloned());
                        extra_names.extend(x.names.iter().cloned());
                    }
                    None => missing = true,
                }
            }
            if let Some(p) = self.file_pieces.get_mut(idx) {
                p.extend(extra_pieces);
            }
            if let Some(f) = self.files.get_mut(idx) {
                f.ext_missing = missing;
                if !extra_names.is_empty() {
                    f.names.extend(extra_names);
                    sort_names(&mut f.names);
                }
            }
        }
    }

    /// Aproveita os registros de extensão que nenhuma lista de atributos apontou. Se o
    /// registro principal ainda é o do arquivo apagado, os pedaços voltam para ele (é o caso
    /// do arquivo grande que aparece com 0 bytes); se foi reaproveitado, viram uma entrada
    /// própria com o que se sabe do mapa.
    fn adopt_orphan_extensions(&mut self) {
        let base_index: HashMap<u64, usize> = self
            .files
            .iter()
            .enumerate()
            .map(|(i, f)| (f.record, i))
            .collect();
        let mut bases: Vec<u64> = self.ext_free.keys().copied().collect();
        bases.sort_unstable();
        for base_no in bases {
            let recs = self.ext_free.remove(&base_no).unwrap_or_default();
            let mut groups: HashMap<u16, Vec<ExtRec>> = HashMap::new();
            for x in recs {
                let useful = x.pieces.iter().any(|p| p.name.is_empty());
                if !x.used && useful {
                    groups.entry(x.base_seq).or_default().push(x);
                }
            }
            let mut seqs: Vec<u16> = groups.keys().copied().collect();
            seqs.sort_unstable();
            for seq in seqs {
                let mut xs = groups.remove(&seq).unwrap_or_default();
                xs.sort_by_key(|x| x.no);
                let live = self.live_seq.get(base_no as usize).copied().unwrap_or(0);
                if live != 0 && live == seq {
                    continue; // sobra antiga de um arquivo que ainda existe
                }
                let owner = base_index.get(&base_no).copied().filter(|&i| {
                    self.files
                        .get(i)
                        .is_some_and(|f| !f.in_use && same_generation(seq, f.seq))
                });
                let names: Vec<FileName> =
                    xs.iter().flat_map(|x| x.names.iter().cloned()).collect();
                let first = xs.first().map_or(0, |x| x.no);
                let pieces: Vec<Piece> = xs.into_iter().flat_map(|x| x.pieces).collect();
                match owner {
                    Some(i) => {
                        if let Some(p) = self.file_pieces.get_mut(i) {
                            p.extend(pieces);
                        }
                        if let Some(f) = self.files.get_mut(i) {
                            f.names.extend(names);
                            sort_names(&mut f.names);
                        }
                    }
                    None => {
                        self.st.orphan_extensions += 1;
                        let mut f = new_file(first, seq, names);
                        sort_names(&mut f.names);
                        f.origin = Origin::Extension;
                        f.base = Some(FileRef {
                            record: base_no,
                            seq,
                        });
                        f.ext_missing = true;
                        self.files.push(f);
                        self.file_pieces.push(pieces);
                    }
                }
            }
        }
    }

    /// Lê os índices das pastas e devolve, por pasta, as entradas que não correspondem a
    /// arquivos existentes.
    fn read_indexes(
        &mut self,
        progress: &mut dyn FnMut(ScanStage, u64, u64),
        stop: &dyn Fn() -> bool,
    ) -> Vec<(u64, IndexEntry)> {
        const MAX_INDEX: u64 = 64 << 20;
        let cs = self.ntfs.cluster_size();
        let block = u64::from(self.ntfs.boot.index_size) as usize;
        let mut dirs: Vec<(u64, u64, Vec<Run>)> = std::mem::take(&mut self.indexes)
            .into_iter()
            .filter_map(|(dir, mut parts)| {
                parts.sort_by_key(|p| p.start_vcn);
                let runs: Vec<Run> = parts.iter().flat_map(|p| p.runs.iter().copied()).collect();
                let first = runs.iter().find_map(|r| r.lcn)?;
                Some((first, dir, runs))
            })
            .collect();
        dirs.sort_unstable_by_key(|d| d.0);
        let total = dirs.len() as u64;
        let mut out = Vec::new();
        let mut entries = Vec::new();
        for (n, (_, dir, runs)) in dirs.into_iter().enumerate() {
            if n % 256 == 0 {
                progress(ScanStage::Indexes, n as u64, total);
                if stop() {
                    break;
                }
            }
            let live_dir = self.live_seq.get(dir as usize).is_some_and(|&s| s != 0);
            let clusters: u64 = runs.iter().map(|r| r.len).sum();
            let bytes = clusters.saturating_mul(cs).min(MAX_INDEX);
            let mut buf = vec![0u8; bytes as usize];
            if self.ntfs.read_runs(&runs, 0, &mut buf).is_err() {
                continue;
            }
            entries.clear();
            for b in buf.chunks_exact_mut(block) {
                index::parse_block(b, Some(dir), &mut entries);
            }
            let active: HashSet<String> = if live_dir {
                entries
                    .iter()
                    .filter(|e| !e.slack)
                    .map(|e| e.name.name.to_lowercase())
                    .collect()
            } else {
                HashSet::new()
            };
            for e in entries.drain(..) {
                if live_dir && !e.slack {
                    continue;
                }
                let exists = match e.file {
                    Some(r) => {
                        let s = self.live_seq.get(r.record as usize).copied().unwrap_or(0);
                        s != 0 && s == r.seq
                    }
                    None => active.contains(&e.name.name.to_lowercase()),
                };
                if !exists {
                    out.push((dir, e));
                }
            }
        }
        progress(ScanStage::Indexes, total, total);
        out
    }
}

/// O NTFS soma 1 à sequência ao liberar o registro: `then` (quando existia) e `now` são a
/// mesma geração?
fn same_generation(then: u16, now: u16) -> bool {
    then == now || then.wrapping_add(1) == now
}

fn new_file(record: u64, seq: u16, names: Vec<FileName>) -> DeletedFile {
    DeletedFile {
        record,
        origin: Origin::Record,
        in_use: false,
        base: None,
        hint_size: names.iter().map(|n| n.real_size).max().unwrap_or(0),
        seq,
        is_dir: false,
        names,
        si: None,
        streams: Vec::new(),
        lsn: 0,
        torn_blocks: 0,
        attrs_truncated: false,
        baad: false,
        ext_missing: false,
        dir_path: String::new(),
        path_state: PathState::Orphan,
        alloc: AllocSummary::default(),
        recycle: None,
    }
}

/// Interpreta um registro `FILE` encontrado fora do `$MFT` (disco formatado, `$MFT` antigo).
/// O estado dos clusters não é avaliado aqui.
pub fn parse_loose(buf: &mut [u8], total_clusters: u64, cluster_size: u64) -> Option<DeletedFile> {
    let rec = record::parse(buf, total_clusters).ok()?;
    let h = rec.header.clone();
    if h.is_extension() || h.torn_blocks > 0 || rec.attrs_truncated {
        return None;
    }
    let number = u64::from(u32::from_le_bytes(buf.get(0x2C..0x30)?.try_into().ok()?));
    let ex = extract(rec, false);
    if ex.names.is_empty() || (!h.is_dir() && ex.pieces.is_empty()) {
        return None;
    }
    let mut f = new_file(number, h.seq, ex.names);
    f.origin = Origin::Loose;
    f.is_dir = h.is_dir();
    f.si = ex.si;
    f.lsn = h.lsn;
    f.dir_path = ORPHAN_PREFIX.to_string();
    f.streams = assemble_streams(ex.pieces, cluster_size);
    Some(f)
}

impl Catalog {
    /// Varre com as opções padrão (só apagados, com índices).
    pub fn build(
        ntfs: &Ntfs,
        system_bitmap: Option<&[u8]>,
        progress: &mut dyn FnMut(u64, u64),
    ) -> Result<Catalog, NtfsError> {
        Catalog::build_with(
            ntfs,
            system_bitmap,
            ScanOptions::default(),
            &mut |_, a, b| progress(a, b),
            &|| false,
        )
    }

    /// Varre o `$MFT` inteiro e, se pedido, os índices das pastas. `system_bitmap` é o bitmap
    /// atual do volume montado (opcional), unido ao `$Bitmap` lido do disco.
    /// `progress(etapa, feitos, total)`; `stop()` verdadeiro cancela com erro.
    pub fn build_with(
        ntfs: &Ntfs,
        system_bitmap: Option<&[u8]>,
        opts: ScanOptions,
        progress: &mut dyn FnMut(ScanStage, u64, u64),
        stop: &dyn Fn() -> bool,
    ) -> Result<Catalog, NtfsError> {
        let cs = ntfs.cluster_size();
        let rs = ntfs.record_size() as usize;
        let total = ntfs.record_count();
        let per_chunk = ((4usize << 20) / rs).max(1) as u64;
        let mut buf = vec![0u8; per_chunk as usize * rs];
        let mut b = Builder {
            ntfs,
            opts,
            live_seq: vec![0; usize::try_from(total).unwrap_or(0)],
            indexes: HashMap::new(),
            st: ScanStats {
                records: total,
                ..Default::default()
            },
            dirs: HashMap::new(),
            owners_raw: Vec::new(),
            files: Vec::new(),
            file_pieces: Vec::new(),
            pending_lists: Vec::new(),
            ext_free: HashMap::new(),
        };

        let mut start = 0u64;
        while start < total {
            let n = per_chunk.min(total - start);
            let bytes = n as usize * rs;
            let slice = buf
                .get_mut(..bytes)
                .ok_or_else(|| NtfsError::Corrupt("buffer de varredura".into()))?;
            let rep = ntfs.read_mft(start * rs as u64, slice)?;
            b.st.unreadable_bytes += rep.unreadable.iter().map(|r| r.len).sum::<u64>();
            for (i, rb) in slice.chunks_exact_mut(rs).enumerate() {
                b.process(start + i as u64, rb);
            }
            start += n;
            progress(ScanStage::Records, start, total);
            if stop() {
                return Err(NtfsError::Cancelled);
            }
        }

        b.merge_extensions();
        b.adopt_orphan_extensions();
        let traces = if opts.index_traces {
            b.read_indexes(progress, stop)
        } else {
            Vec::new()
        };
        if stop() {
            return Err(NtfsError::Cancelled);
        }
        let mut files = std::mem::take(&mut b.files);
        let pieces = std::mem::take(&mut b.file_pieces);
        for (f, p) in files.iter_mut().zip(pieces) {
            f.streams = assemble_streams(p, cs);
        }

        let owners = OwnerIndex::build(std::mem::take(&mut b.owners_raw));
        let (bitmap, bitmap_source) = load_bitmap(ntfs, system_bitmap);

        let mut resolver = PathResolver {
            dirs: &b.dirs,
            memo: HashMap::new(),
        };
        let traces = link_traces(traces, &mut files, &b.dirs, &mut resolver);
        for f in files.iter_mut() {
            let (p, s) = match f.parent() {
                Some(parent) => resolver.resolve_parent(parent),
                None => (ORPHAN_PREFIX.to_string(), PathState::Orphan),
            };
            f.dir_path = p;
            f.path_state = s;
        }

        annotate_recycle(ntfs, &mut files);

        let mut cat = Catalog {
            files: Vec::new(),
            traces,
            by_record: HashMap::new(),
            stats: b.st,
            bitmap_source,
            bitmap,
            owners,
            cluster_size: cs,
        };
        for f in files.iter_mut() {
            if let Some(r) = &f.recycle {
                if recycle::split_name(&f.name()).is_some_and(|(k, _)| k == 'R') {
                    f.hint_size = f.hint_size.max(r.size);
                }
            }
            let hint = f.hint_size;
            for s in f.streams.iter_mut().filter(|s| s.name.is_empty()) {
                if s.size_guessed && hint > 0 && hint < s.size {
                    s.size = hint; // o índice da pasta guarda o tamanho exato
                    s.init_size = hint;
                }
            }
            f.alloc = if f.in_use {
                AllocSummary {
                    state: if f.main_stream().is_some_and(|s| s.is_resident()) {
                        AllocState::Resident
                    } else {
                        AllocState::Free
                    },
                    ..Default::default()
                }
            } else {
                cat.summarize(f.main_stream(), f.hint_size)
            };
        }
        cat.by_record = files
            .iter()
            .enumerate()
            .map(|(i, f)| (f.record, i))
            .collect();
        cat.files = files;
        Ok(cat)
    }

    pub fn get(&self, record: u64) -> Option<&DeletedFile> {
        self.by_record.get(&record).and_then(|&i| self.files.get(i))
    }

    pub fn index_of(&self, record: u64) -> Option<usize> {
        self.by_record.get(&record).copied()
    }

    pub fn bitmap(&self) -> &Bitmap {
        &self.bitmap
    }

    pub fn owners(&self) -> &OwnerIndex {
        &self.owners
    }

    pub fn free_clusters(&self) -> u64 {
        let total = self.bitmap.clusters();
        total - self.bitmap.count_set(0, total)
    }

    /// Faixas físicas (bytes) dos clusters livres e sem dono, em ordem crescente.
    pub fn free_ranges(&self) -> Vec<ByteRange> {
        let cs = self.cluster_size;
        let mut out: Vec<ByteRange> = Vec::new();
        let mut push = |start: u64, end: u64| {
            if end <= start {
                return;
            }
            let (s, l) = (start * cs, (end - start) * cs);
            match out.last_mut() {
                Some(r) if r.end() == s => r.len += l,
                _ => out.push(ByteRange { start: s, len: l }),
            }
        };
        for (start, len) in self.bitmap.free_runs() {
            let mut cur = start;
            for o in self.owners.overlaps(start, len) {
                push(cur, o.lcn);
                cur = o.lcn.saturating_add(o.len);
            }
            push(cur, start + len);
        }
        out
    }

    /// Avalia um fluxo avulso (registro achado fora do `$MFT`).
    pub fn summarize(&self, s: Option<&DataStream>, hint_size: u64) -> AllocSummary {
        let mut a = AllocSummary::default();
        let Some(s) = s else {
            if hint_size > 0 {
                a.state = AllocState::NameOnly;
            }
            return a;
        };
        if s.size == 0 {
            a.state = if hint_size > 0 {
                AllocState::NameOnly
            } else {
                AllocState::Empty
            };
            return a;
        }
        let runs = match &s.content {
            StreamContent::Resident(_) => {
                a.state = AllocState::Resident;
                return a;
            }
            StreamContent::NonResident { runs, .. } => runs,
        };
        let limit = s.size.div_ceil(self.cluster_size);
        for seg in segments(runs, 0, limit) {
            match seg.kind {
                SegKind::Sparse => a.sparse += seg.len,
                SegKind::Missing => a.missing += seg.len,
                SegKind::Mapped(lcn) => {
                    let (free, unknown, owned) = self.classify(lcn, seg.len);
                    a.clusters += seg.len;
                    a.free += free;
                    a.unknown_alloc += unknown;
                    a.owned += owned.iter().map(|o| o.len).sum::<u64>();
                }
            }
        }
        let denom = a.clusters + a.missing;
        a.state = if denom == 0 {
            AllocState::Free // só esparso: conteúdo é zeros, recuperável trivialmente
        } else if a.clusters == 0 {
            AllocState::NameOnly
        } else if a.free == denom {
            AllocState::Free
        } else if a.free == 0 {
            AllocState::Overwritten
        } else {
            AllocState::Partial(((a.free * 100 / denom) as u8).clamp(1, 99))
        };
        a
    }

    /// (livres, alocados sem dono, partes com dono) de `[lcn, lcn + len)`.
    fn classify(&self, lcn: u64, len: u64) -> (u64, u64, Vec<Owned>) {
        let owned = self.owners.overlaps(lcn, len);
        let owned_len: u64 = owned.iter().map(|o| o.len).sum();
        let set_total = self.bitmap.count_set(lcn, len);
        let set_owned: u64 = owned
            .iter()
            .map(|o| self.bitmap.count_set(o.lcn, o.len))
            .sum();
        let unknown = set_total.saturating_sub(set_owned);
        let free = len.saturating_sub(owned_len).saturating_sub(unknown);
        (free, unknown, owned)
    }

    pub fn run_states(&self, s: &DataStream) -> Vec<RunState> {
        s.runs()
            .iter()
            .map(|r| match r.lcn {
                Some(lcn) => {
                    let (free, unknown_alloc, owned) = self.classify(lcn, r.len);
                    RunState {
                        run: *r,
                        free,
                        unknown_alloc,
                        owned,
                    }
                }
                None => RunState {
                    run: *r,
                    free: 0,
                    unknown_alloc: 0,
                    owned: Vec::new(),
                },
            })
            .collect()
    }
}

fn load_bitmap(ntfs: &Ntfs, system: Option<&[u8]>) -> (Bitmap, BitmapSource) {
    let clusters = ntfs.total_clusters();
    let from_volume = (|| -> Option<Vec<u8>> {
        let rec = ntfs.read_record(BITMAP_RECORD).ok()?;
        if !rec.header.in_use() {
            return None;
        }
        let ex = extract(rec, false);
        let streams = assemble_streams(ex.pieces, ntfs.cluster_size());
        let s = streams.into_iter().find(|s| s.name.is_empty())?;
        let want = clusters.div_ceil(8);
        if s.size < want || s.size > want.saturating_mul(2).saturating_add(1 << 20) {
            return None;
        }
        let mut out = Vec::with_capacity(s.size as usize);
        ntfs.read_stream(&s, &mut |chunk| {
            out.extend_from_slice(chunk);
            Ok(())
        })
        .ok()?;
        Some(out)
    })();
    match (from_volume, system) {
        (Some(v), Some(sys)) => {
            let mut b = Bitmap::new(v, clusters);
            b.merge_or(sys);
            (b, BitmapSource::Merged)
        }
        (Some(v), None) => (Bitmap::new(v, clusters), BitmapSource::Volume),
        (None, Some(sys)) => (Bitmap::new(sys.to_vec(), clusters), BitmapSource::System),
        (None, None) => (Bitmap::unknown(clusters), BitmapSource::Unknown),
    }
}

struct PathResolver<'d> {
    dirs: &'d HashMap<u64, DirNode>,
    /// Caminho completo (com o próprio nome) de cada pasta já resolvida.
    memo: HashMap<u64, (String, PathState)>,
}

impl PathResolver<'_> {
    fn resolve_parent(&mut self, parent: FileRef) -> (String, PathState) {
        if parent.record == ROOT_RECORD {
            return (String::new(), PathState::Live);
        }
        match self.dirs.get(&parent.record) {
            Some(node) if seq_ok(node, parent.seq) => self.dir_full(parent.record),
            _ => (ORPHAN_PREFIX.to_string(), PathState::Orphan),
        }
    }

    fn dir_full(&mut self, start: u64) -> (String, PathState) {
        let mut chain: Vec<u64> = Vec::new();
        let mut cur = start;
        let mut base: (String, PathState);
        loop {
            if cur == ROOT_RECORD {
                base = (String::new(), PathState::Live);
                break;
            }
            if let Some(m) = self.memo.get(&cur) {
                base = m.clone();
                break;
            }
            if chain.contains(&cur) || chain.len() > 1024 {
                base = (ORPHAN_PREFIX.to_string(), PathState::Orphan);
                break;
            }
            let Some(node) = self.dirs.get(&cur) else {
                base = (ORPHAN_PREFIX.to_string(), PathState::Orphan);
                break;
            };
            chain.push(cur);
            let p = node.parent;
            if p.record == ROOT_RECORD {
                cur = ROOT_RECORD;
                continue;
            }
            match self.dirs.get(&p.record) {
                Some(pn) if seq_ok(pn, p.seq) => cur = p.record,
                _ => {
                    base = (ORPHAN_PREFIX.to_string(), PathState::Orphan);
                    break;
                }
            }
        }
        for rec in chain.into_iter().rev() {
            let Some(node) = self.dirs.get(&rec) else {
                continue;
            };
            let state = match base.1 {
                PathState::Orphan => PathState::Orphan,
                _ if !node.in_use => PathState::ViaDeleted,
                s => s,
            };
            base = (format!("{}\\{}", base.0, node.name), state);
            self.memo.insert(rec, base.clone());
        }
        self.memo
            .get(&start)
            .cloned()
            .unwrap_or_else(|| (ORPHAN_PREFIX.to_string(), PathState::Orphan))
    }
}

/// Ao apagar o último arquivo de um bloco de índice, o NTFS grava o marcador de fim em cima do
/// cabeçalho da entrada: sobram o nome e o tamanho, sem o número do registro. Devolve os
/// arquivos conhecidos que podem ser donos dessas entradas, por (pasta, nome em minúsculas).
fn names_without_header(
    found: &[(u64, IndexEntry)],
    files: &[DeletedFile],
) -> HashMap<(u64, String), Vec<usize>> {
    let mut map: HashMap<(u64, String), Vec<usize>> = found
        .iter()
        .filter(|(_, e)| e.file.is_none())
        .map(|(dir, e)| ((*dir, e.name.name.to_lowercase()), Vec::new()))
        .collect();
    if map.is_empty() {
        return map;
    }
    for (i, f) in files.iter().enumerate() {
        for n in &f.names {
            if let Some(v) = map.get_mut(&(n.parent.record, n.name.to_lowercase())) {
                v.push(i);
            }
        }
    }
    map
}

/// Distribui os restos de índice: completam o tamanho e o nome de arquivos já conhecidos, ou
/// viram [`NameTrace`] quando não há mais nada do arquivo no `$MFT`.
fn link_traces(
    found: Vec<(u64, IndexEntry)>,
    files: &mut [DeletedFile],
    dirs: &HashMap<u64, DirNode>,
    resolver: &mut PathResolver<'_>,
) -> Vec<NameTrace> {
    const MAX_TRACES: usize = 1_000_000;
    let mut by_ref: HashMap<u64, Vec<usize>> = HashMap::new();
    for (i, f) in files.iter().enumerate() {
        let rec = f.base.map_or(f.record, |b| b.record);
        by_ref.entry(rec).or_default().push(i);
    }
    let by_name = names_without_header(&found, files);
    let mut seen: HashMap<(u64, u16, u64, String), usize> = HashMap::new();
    let mut out: Vec<NameTrace> = Vec::new();
    for (dir, e) in found {
        let owner = match e.file {
            Some(r) => by_ref.get(&r.record).and_then(|v| {
                v.iter().copied().find(|&i| {
                    files.get(i).is_some_and(|f| match f.base {
                        Some(b) => b.seq == r.seq,
                        None => same_generation(r.seq, f.seq),
                    })
                })
            }),
            // a data de criação separa dois arquivos que tiveram o mesmo nome
            None => by_name
                .get(&(dir, e.name.name.to_lowercase()))
                .and_then(|v| {
                    v.iter().copied().find(|&i| {
                        files
                            .get(i)
                            .is_some_and(|f| !f.in_use && f.created() == e.name.created)
                    })
                }),
        };
        if let Some(f) = owner.and_then(|i| files.get_mut(i)) {
            f.hint_size = f.hint_size.max(e.name.real_size);
            if f.names.is_empty() {
                f.names.push(e.name);
            }
            continue;
        }
        if e.name.namespace == 2 || out.len() >= MAX_TRACES {
            continue; // só o nome curto 8.3: o longo aparece em outra entrada
        }
        let (rec, seq) = e.file.map_or((0, 0), |r| (r.record, r.seq));
        let key = (rec, seq, dir, e.name.name.to_lowercase());
        if let Some(t) = seen.get(&key).and_then(|&i| out.get_mut(i)) {
            if e.name.modified > t.name.modified {
                t.name = e.name;
            }
            continue;
        }
        let (dir_path, path_state) = if dir == ROOT_RECORD {
            (String::new(), PathState::Live)
        } else if dirs.contains_key(&dir) {
            resolver.dir_full(dir)
        } else {
            (ORPHAN_PREFIX.to_string(), PathState::Orphan)
        };
        seen.insert(key, out.len());
        out.push(NameTrace {
            file: e.file,
            name: e.name,
            dir_path,
            path_state,
        });
    }
    // a mesma entrada pode ter sobrado com e sem o cabeçalho: fica a que tem a referência
    let with_ref: HashSet<(String, String)> = out
        .iter()
        .filter(|t| t.file.is_some())
        .map(|t| (t.dir_path.clone(), t.name.name.to_lowercase()))
        .collect();
    out.retain(|t| {
        t.file.is_some() || !with_ref.contains(&(t.dir_path.clone(), t.name.name.to_lowercase()))
    });
    out
}

/// Liga os `$R` apagados ao caminho original guardado no `$I` correspondente.
fn annotate_recycle(ntfs: &Ntfs, files: &mut [DeletedFile]) {
    let mut infos: HashMap<(String, String), RecycleInfo> = HashMap::new();
    for f in files.iter() {
        if !recycle::is_recycle_dir(&f.dir_path) {
            continue;
        }
        let Some(('I', key)) = recycle::split_name(&f.name()) else {
            continue;
        };
        let Some(s) = f.main_stream() else { continue };
        if s.size > 64 * 1024 {
            continue;
        }
        let bytes = match &s.content {
            StreamContent::Resident(v) => v.clone(),
            StreamContent::NonResident { .. } => {
                let mut v = Vec::new();
                let ok = ntfs
                    .read_stream(s, &mut |c| {
                        v.extend_from_slice(c);
                        Ok(())
                    })
                    .is_ok();
                if !ok {
                    continue;
                }
                v
            }
        };
        if let Some(info) = recycle::parse(&bytes) {
            infos.insert((f.dir_path.to_lowercase(), key), info);
        }
    }
    if infos.is_empty() {
        return;
    }
    for f in files.iter_mut() {
        if !recycle::is_recycle_dir(&f.dir_path) {
            continue;
        }
        let Some((_, key)) = recycle::split_name(&f.name()) else {
            continue;
        };
        if let Some(info) = infos.get(&(f.dir_path.to_lowercase(), key)) {
            f.recycle = Some(info.clone());
        }
    }
}
