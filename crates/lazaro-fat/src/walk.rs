//! Caminhada pelas pastas, vivas e apagadas, e dedução de onde está o conteúdo.
//!
//! As pastas vivas vêm primeiro: todo cluster de pasta lido é anotado, e uma pasta apagada
//! nunca relê o que hoje pertence a uma viva. Isso também quebra ciclos, porque cada cluster
//! é interpretado como pasta uma única vez.

use std::collections::{HashMap, HashSet, VecDeque};

use lazaro_core::magic::{HeaderMatch, check_header, expected_for_ext};
use lazaro_core::{BlockSource, ByteRange};

use crate::boot::{Geometry, RootDir};
use crate::dir::{DirData, ParseCtx, RawItem, SLOT};
use crate::io::{read_lossy, total_len};
use crate::table::{ChainEnd, ClusterMap, FatTable, Run, push_run};
use crate::{ChainGuess, FatEntry, FatError, FatKind, FatScan, exfat_dir, fat_dir};

/// Uma pasta de FAT tem no máximo 65.536 entradas; a especificação do exFAT limita a 256 MiB.
const MAX_FAT_DIR: u64 = 65_536 * SLOT as u64;
const MAX_EXFAT_DIR: u64 = 256 << 20;
/// Teto de entradas devolvidas, para um volume hostil não esgotar a memória.
const MAX_ENTRIES: usize = 10_000_000;
/// Teto de trechos guardados para arquivos apagados (16 bytes cada).
const MAX_GUESSED_RUNS: usize = 16_000_000;
/// Leituras gastas procurando a metade alta perdida do primeiro cluster (FAT32).
const MAX_PROBES: u32 = 200_000;
const MAX_PROBES_PER_FILE: u32 = 2_048;

/// O que a caminhada precisa do volume.
#[derive(Clone, Copy)]
pub(crate) struct Env<'v, 'a> {
    pub src: &'a dyn BlockSource,
    pub geo: &'v Geometry,
    pub table: &'v FatTable<'a>,
    pub map: &'v ClusterMap,
}

/// Onde começa o conteúdo de uma entrada, segundo o diretório.
#[derive(Debug, Clone, Copy)]
struct Place {
    first: u32,
    size: u64,
    high_zero: bool,
    /// A metade alta foi recuperada por prova no conteúdo.
    high_found: bool,
    no_fat_chain: bool,
}

/// Resultado da dedução.
struct Layout {
    runs: Vec<Run>,
    clusters: u64,
    free: u64,
    guess: ChainGuess,
}

impl Layout {
    fn lost(clusters: u64) -> Self {
        Layout {
            runs: Vec::new(),
            clusters,
            free: 0,
            guess: ChainGuess::Lost,
        }
    }

    /// Nada a deduzir num arquivo vazio.
    fn empty() -> Self {
        Layout {
            runs: Vec::new(),
            clusters: 0,
            free: 0,
            guess: ChainGuess::Exact,
        }
    }
}

pub(crate) struct Walker<'v, 'a> {
    env: Env<'v, 'a>,
    include_live: bool,
    entries: Vec<FatEntry>,
    /// Em paralelo com `entries`.
    places: Vec<Place>,
    /// Clusters já lidos como pasta ("em uso" = visitado).
    visited: ClusterMap,
    /// Índices de pastas por ler; `None` = raiz.
    live: VecDeque<Option<usize>>,
    dead: VecDeque<usize>,
    /// Só para reconstruir o mapa do exFAT: anota os clusters dos arquivos vivos.
    used: Option<ClusterMap>,
    guessed_runs_left: usize,
    live_runs_left: u64,
    probes_left: u32,
    dirs_read: u64,
    unreadable: u64,
    stopped: bool,
}

/// Extensões cujo conteúdo é texto: sem assinatura, mas reconhecível.
const TEXT_EXTENSIONS: &[&str] = &[
    "txt", "csv", "tsv", "log", "md", "json", "xml", "html", "htm", "svg", "css", "js", "ts",
    "jsx", "tsx", "ini", "cfg", "conf", "inf", "yml", "yaml", "toml", "py", "java", "c", "h",
    "cpp", "hpp", "cs", "go", "rs", "php", "rb", "sh", "bat", "cmd", "ps1", "sql", "srt", "vtt",
    "tex", "vcf", "ics", "eml", "reg",
];

/// O conteúdo de um arquivo com esta extensão pode ser conferido pelo começo?
fn verifiable(ext: &str) -> bool {
    expected_for_ext(ext).is_some() || TEXT_EXTENSIONS.contains(&ext)
}

/// O começo dos dados combina com a extensão?
fn content_fits(ext: &str, size: u64, head: &[u8]) -> bool {
    let data = head
        .get(..size.min(head.len() as u64) as usize)
        .unwrap_or(head);
    if matches!(check_header(ext, data), HeaderMatch::Matches(_)) {
        return true;
    }
    let utf16 = data.starts_with(&[0xFF, 0xFE]) || data.starts_with(&[0xFE, 0xFF]);
    TEXT_EXTENSIONS.contains(&ext)
        && !data.is_empty()
        && (utf16
            || data
                .iter()
                .all(|&b| matches!(b, b'\t' | b'\n' | b'\r' | 0x0C | 0x20..=0x7E | 0x80..)))
}

fn cluster_iter(runs: &[Run]) -> impl Iterator<Item = u32> + '_ {
    runs.iter()
        .flat_map(|r| (0..r.len).map(move |i| r.first.saturating_add(i)))
}

impl<'v, 'a> Walker<'v, 'a> {
    pub fn new(env: Env<'v, 'a>, tracked: u64, include_live: bool) -> Self {
        Walker {
            env,
            include_live,
            entries: Vec::new(),
            places: Vec::new(),
            visited: ClusterMap::empty(tracked),
            live: VecDeque::from([None]),
            dead: VecDeque::new(),
            used: None,
            guessed_runs_left: MAX_GUESSED_RUNS,
            // num volume são, nenhum cluster pertence a dois arquivos
            live_runs_left: u64::from(env.geo.clusters).saturating_add(1024),
            probes_left: MAX_PROBES,
            dirs_read: 0,
            unreadable: 0,
            stopped: false,
        }
    }

    fn ctx(&self, strict: bool) -> ParseCtx {
        ParseCtx {
            kind: self.env.geo.kind,
            max_cluster: self.env.geo.max_cluster(),
            data_len: self.env.geo.data_len(),
            strict,
        }
    }

    fn is_exfat(&self) -> bool {
        self.env.geo.kind == FatKind::ExFat
    }

    /// Limite de clusters de uma pasta.
    fn dir_limit(&self) -> u64 {
        let max = if self.is_exfat() {
            MAX_EXFAT_DIR
        } else {
            MAX_FAT_DIR
        };
        max.div_ceil(self.env.geo.cluster.max(1)).max(1)
    }

    /// Lê tudo e devolve o resultado já filtrado.
    pub fn run(
        mut self,
        progress: &mut dyn FnMut(u64, u64),
        stop: &dyn Fn() -> bool,
    ) -> Result<FatScan, FatError> {
        let done = self.walk(true, progress, stop)?;
        if !self.stopped {
            self.resolve_high_words(done, progress, stop)?;
        }
        Ok(self.finish())
    }

    /// Reconstrói o mapa de clusters em uso a partir da árvore viva (exFAT cujo Allocation
    /// Bitmap se perdeu). Devolve também os bytes ilegíveis.
    pub fn rebuild_map(mut self, tracked: u64) -> Result<(ClusterMap, u64), FatError> {
        self.include_live = true;
        self.used = Some(ClusterMap::empty(tracked));
        self.walk(false, &mut |_, _| {}, &|| false)?;
        let mut map = self
            .used
            .take()
            .unwrap_or_else(|| ClusterMap::full(tracked));
        map.merge_used(&self.visited);
        Ok((map, self.unreadable))
    }

    fn walk(
        &mut self,
        with_dead: bool,
        progress: &mut dyn FnMut(u64, u64),
        stop: &dyn Fn() -> bool,
    ) -> Result<u64, FatError> {
        let mut done = 0u64;
        loop {
            if self.stopped || stop() {
                self.stopped = true;
                break;
            }
            if let Some(job) = self.live.pop_front() {
                self.read_live_dir(job, stop)?;
            } else if let Some(index) = self.dead.pop_front().filter(|_| with_dead) {
                self.read_dead_dir(index, stop)?;
            } else {
                break;
            }
            done += 1;
            let queued = self.live.len() + self.dead.len();
            progress(done, done + queued as u64);
        }
        Ok(done)
    }

    // -----------------------------------------------------------------------------------
    // Pastas
    // -----------------------------------------------------------------------------------

    fn read_cluster(&mut self, cluster: u32) -> Result<Vec<u8>, FatError> {
        let mut buf = vec![0u8; self.env.geo.cluster as usize];
        let bad = read_lossy(self.env.src, self.env.geo.offset_of(cluster), &mut buf)?;
        self.unreadable += total_len(&bad);
        Ok(buf)
    }

    /// Acrescenta um cluster aos dados da pasta e o marca como visitado.
    fn accept_cluster(&mut self, data: &mut DirData, cluster: u32, bytes: &[u8]) {
        self.visited.set_used(cluster);
        data.push(self.env.geo.offset_of(cluster), bytes);
    }

    fn read_live_dir(
        &mut self,
        job: Option<usize>,
        stop: &dyn Fn() -> bool,
    ) -> Result<(), FatError> {
        let limit = self.dir_limit();
        let place = job.and_then(|i| self.places.get(i).copied());
        let (first, want, contiguous) = match (place, self.env.geo.root) {
            (Some(p), _) if self.is_exfat() && p.size > 0 => {
                let n = self.env.geo.clusters_for(p.size).min(limit);
                (p.first, n, p.no_fat_chain)
            }
            (Some(p), _) => (p.first, limit, false),
            (None, RootDir::Chain(c)) => (c, limit, false),
            (None, RootDir::Fixed { offset, len }) => {
                let mut buf = vec![0u8; len as usize];
                self.unreadable += total_len(&read_lossy(self.env.src, offset, &mut buf)?);
                let mut data = DirData::new(buf.len());
                data.push(offset, &buf);
                self.dirs_read += 1;
                return self.parse_into(job, &data, false, false, stop);
            }
        };
        let (runs, guess) = if contiguous {
            (self.contiguous_run(first, want), ChainGuess::NoFatChain)
        } else {
            let chain = self.env.table.chain(first, want, stop)?;
            (chain.runs, ChainGuess::Exact)
        };
        let mut data = DirData::new(self.env.geo.cluster as usize);
        let mut count = 0u64;
        let mut free = 0u64;
        for cluster in cluster_iter(&runs) {
            if !self.visited.is_free(cluster) {
                break;
            }
            if stop() {
                self.stopped = true;
                break;
            }
            let bytes = self.read_cluster(cluster)?;
            self.accept_cluster(&mut data, cluster, &bytes);
            count += 1;
            free += u64::from(self.env.map.is_free(cluster));
        }
        if let Some(e) = job.and_then(|i| self.entries.get_mut(i)) {
            e.clusters = count;
            e.free = free;
            e.guess = if count > 0 { guess } else { ChainGuess::Lost };
        }
        if count == 0 {
            return Ok(());
        }
        self.dirs_read += 1;
        // a raiz não tem como ser conferida; numa subpasta, o conteúdo precisa se identificar
        let strict = job.is_some() && !self.live_dir_identified(&data.bytes, first);
        self.parse_into(job, &data, false, strict, stop)
    }

    fn live_dir_identified(&self, bytes: &[u8], first: u32) -> bool {
        let kind = self.env.geo.kind;
        if kind == FatKind::ExFat {
            let head = bytes.get(..self.env.geo.cluster as usize).unwrap_or(bytes);
            exfat_dir::looks_like_dir(head, false, &self.ctx(false))
        } else {
            fat_dir::dot_targets(bytes, kind).is_some_and(|(own, _)| own == self.masked(first))
        }
    }

    /// Cluster como aparece num campo de diretório deste volume.
    fn masked(&self, cluster: u32) -> u32 {
        if self.env.geo.kind == FatKind::Fat32 {
            cluster
        } else {
            cluster & 0xFFFF
        }
    }

    /// `.` aponta para o próprio cluster e `..` para a mãe da pasta `index`.
    fn dots_match(&self, bytes: &[u8], cluster: u32, index: usize) -> bool {
        let Some((own, up)) = fat_dir::dot_targets(bytes, self.env.geo.kind) else {
            return false;
        };
        let parent = self
            .entries
            .get(index)
            .and_then(|e| e.parent)
            .and_then(|p| self.places.get(p))
            .map(|p| self.masked(p.first));
        let up_ok = match (parent, self.env.geo.root) {
            (Some(p), _) => up == p,
            (None, RootDir::Chain(root)) => up == 0 || up == root,
            (None, RootDir::Fixed { .. }) => up == 0,
        };
        own == self.masked(cluster) && up_ok
    }

    fn read_dead_dir(&mut self, index: usize, stop: &dyn Fn() -> bool) -> Result<(), FatError> {
        let Some(place) = self.places.get(index).copied() else {
            return Ok(());
        };
        let mut data = DirData::new(self.env.geo.cluster as usize);
        let (guess, free) = if self.is_exfat() {
            self.read_dead_exfat(place, &mut data, stop)?
        } else {
            self.read_dead_fat(index, place, &mut data, stop)?
        };
        let count = (data.bytes.len() as u64) / self.env.geo.cluster.max(1);
        let known = self.env.geo.is_valid(place.first);
        let first_free = self.env.map.is_free(place.first);
        if let Some(e) = self.entries.get_mut(index) {
            if count > 0 {
                e.clusters = count;
                e.free = free;
                e.guess = guess;
            } else {
                // reaproveitada, zerada ou renomeada: o que havia nela não pode ser listado
                e.clusters = u64::from(known);
                e.free = u64::from(first_free);
                e.guess = ChainGuess::Lost;
            }
        }
        if count == 0 {
            return Ok(());
        }
        self.dirs_read += 1;
        self.parse_into(Some(index), &data, true, false, stop)
    }

    /// Primeiro cluster conferido por `.` e `..`; os seguintes só se estiverem livres, se
    /// continuarem parecendo pasta e se o anterior estava cheio. Procura no vizinho e, se a
    /// pasta cresceu enquanto recebia arquivos, logo depois do conteúdo dos últimos dela.
    fn read_dead_fat(
        &mut self,
        index: usize,
        place: Place,
        data: &mut DirData,
        stop: &dyn Fn() -> bool,
    ) -> Result<(ChainGuess, u64), FatError> {
        let mut first = place.first;
        let mut head = None;
        if self.env.geo.is_valid(first) && self.visited.is_free(first) {
            let bytes = self.read_cluster(first)?;
            if self.dots_match(&bytes, first, index) {
                head = Some(bytes);
            }
        }
        if head.is_none() && place.high_zero {
            if let Some(c) = self.probe_dir_high(index, first & 0xFFFF, stop)? {
                first = c;
                head = Some(self.read_cluster(c)?);
                if let Some(p) = self.places.get_mut(index) {
                    p.first = c;
                    p.high_zero = false;
                    p.high_found = true;
                }
            }
        }
        let Some(mut current) = head else {
            return Ok((ChainGuess::Lost, 0));
        };
        let ctx = self.ctx(false);
        let mut free = 0u64;
        let mut cluster = first;
        for _ in 0..self.dir_limit() {
            self.accept_cluster(data, cluster, &current);
            free += u64::from(self.env.map.is_free(cluster));
            let last_slot = current.len().saturating_sub(SLOT);
            if current.get(last_slot).is_none_or(|&b| b == 0) {
                break;
            }
            let mut found = None;
            for c in self.growth_candidates(cluster, &current, &ctx) {
                if !self.env.map.is_free(c) || !self.visited.is_free(c) {
                    continue;
                }
                let bytes = self.read_cluster(c)?;
                if fat_dir::looks_like_continuation(&bytes, &ctx) {
                    found = Some((c, bytes));
                    break;
                }
            }
            match found {
                Some((c, bytes)) => {
                    cluster = c;
                    current = bytes;
                }
                None => break,
            }
        }
        Ok((ChainGuess::Contiguous, free))
    }

    /// Onde a pasta pode ter continuado depois de encher `cluster`: no vizinho, ou no primeiro
    /// cluster depois do conteúdo dos últimos arquivos gravados nela.
    fn growth_candidates(&self, cluster: u32, bytes: &[u8], ctx: &ParseCtx) -> Vec<u32> {
        let mut data = DirData::new(bytes.len());
        data.push(0, bytes);
        let mut items = Vec::new();
        fat_dir::parse(&data, ctx, &mut items);
        let mut out = vec![cluster.saturating_add(1)];
        for item in items.iter().rev().take(4) {
            let first = if item.high_zero {
                // a metade alta some ao apagar; a da própria pasta é a melhor aposta
                (cluster & 0xFFFF_0000) | item.first
            } else {
                item.first
            };
            let len = if item.is_dir {
                1
            } else {
                self.env.geo.clusters_for(item.size)
            };
            let end = u64::from(first).saturating_add(len);
            for c in [end, end.saturating_add(1)] {
                if let Ok(c) = u32::try_from(c) {
                    if self.env.geo.is_valid(c) && !out.contains(&c) {
                        out.push(c);
                    }
                }
            }
        }
        out
    }

    fn read_dead_exfat(
        &mut self,
        place: Place,
        data: &mut DirData,
        stop: &dyn Fn() -> bool,
    ) -> Result<(ChainGuess, u64), FatError> {
        let want = self
            .env
            .geo
            .clusters_for(place.size)
            .clamp(1, self.dir_limit());
        let (runs, guess) = if place.no_fat_chain {
            let runs = self.contiguous_run(place.first, want);
            (runs, ChainGuess::NoFatChain)
        } else {
            let chain = self.env.table.chain(place.first, want, stop)?;
            if chain.end == ChainEnd::End && chain.count == want {
                (chain.runs, ChainGuess::Exact)
            } else {
                let runs = self.contiguous_run(place.first, want);
                (runs, ChainGuess::Contiguous)
            }
        };
        let ctx = self.ctx(false);
        let mut free = 0u64;
        for (i, cluster) in cluster_iter(&runs).enumerate() {
            if !self.visited.is_free(cluster) || stop() {
                break;
            }
            let bytes = self.read_cluster(cluster)?;
            if !exfat_dir::looks_like_dir(&bytes, i == 0, &ctx) {
                break;
            }
            self.accept_cluster(data, cluster, &bytes);
            free += u64::from(self.env.map.is_free(cluster));
        }
        Ok((guess, free))
    }

    /// Decodifica a pasta e registra o que ela contém.
    fn parse_into(
        &mut self,
        parent: Option<usize>,
        data: &DirData,
        dead: bool,
        strict: bool,
        stop: &dyn Fn() -> bool,
    ) -> Result<(), FatError> {
        let mut items = Vec::new();
        let ctx = self.ctx(strict);
        if self.is_exfat() {
            exfat_dir::parse(data, &ctx, &mut items);
        } else {
            fat_dir::parse(data, &ctx, &mut items);
        }
        for item in items {
            if self.entries.len() >= MAX_ENTRIES {
                self.stopped = true;
            }
            if self.stopped {
                break;
            }
            self.add_item(parent, item, dead, stop)?;
        }
        Ok(())
    }

    fn add_item(
        &mut self,
        parent: Option<usize>,
        item: RawItem,
        dead: bool,
        stop: &dyn Fn() -> bool,
    ) -> Result<(), FatError> {
        let deleted = item.deleted || dead;
        if !deleted && !item.is_dir && !self.include_live {
            return Ok(());
        }
        let place = Place {
            first: item.first,
            size: item.size,
            high_zero: item.high_zero && deleted,
            high_found: false,
            no_fat_chain: item.no_fat_chain,
        };
        let layout = if item.is_dir {
            // preenchido quando a pasta for lida
            Layout::lost(0)
        } else if deleted {
            self.dead_layout(place, stop)?
        } else {
            self.live_layout(place, stop)?
        };
        if self.stopped {
            return Ok(());
        }
        let index = self.entries.len();
        let (size, valid_len) = if item.is_dir {
            (0, 0)
        } else {
            (item.size, item.valid_len)
        };
        self.entries.push(FatEntry {
            id: item.id,
            parent,
            name: item.name,
            name_damaged: item.name_damaged,
            is_dir: item.is_dir,
            deleted,
            size,
            valid_len,
            created: item.created,
            modified: item.modified,
            accessed: item.accessed,
            extents: self.extents(&layout.runs, size),
            clusters: layout.clusters,
            free: layout.free,
            guess: layout.guess,
        });
        self.places.push(place);
        if item.is_dir {
            if deleted {
                self.dead.push_back(index);
            } else {
                self.live.push_back(Some(index));
            }
        }
        Ok(())
    }

    // -----------------------------------------------------------------------------------
    // Conteúdo
    // -----------------------------------------------------------------------------------

    /// `n` clusters seguidos a partir de `first`, sem passar do fim do volume.
    fn contiguous_run(&self, first: u32, n: u64) -> Vec<Run> {
        if !self.env.geo.is_valid(first) {
            return Vec::new();
        }
        let room = u64::from(self.env.geo.max_cluster().saturating_sub(first)) + 1;
        let len = u32::try_from(n.min(room)).unwrap_or(u32::MAX);
        let mut runs = Vec::new();
        push_run(&mut runs, first, len);
        runs
    }

    fn count_free(&self, runs: &[Run]) -> u64 {
        runs.iter()
            .map(|r| self.env.map.count_free(r.first, u64::from(r.len)))
            .sum()
    }

    fn live_layout(&mut self, place: Place, stop: &dyn Fn() -> bool) -> Result<Layout, FatError> {
        let want = self.env.geo.clusters_for(place.size);
        if want == 0 {
            return Ok(Layout::empty());
        }
        if !self.env.geo.is_valid(place.first) {
            return Ok(Layout::lost(want));
        }
        let layout = if place.no_fat_chain {
            let runs = self.contiguous_run(place.first, want);
            Layout {
                clusters: want,
                free: self.count_free(&runs),
                runs,
                guess: ChainGuess::NoFatChain,
            }
        } else {
            let chain = self.env.table.chain(place.first, want, stop)?;
            if chain.end == ChainEnd::Stopped {
                self.stopped = true;
                return Ok(Layout::lost(want));
            }
            if chain.count == 1 && want > 1 && chain.end == ChainEnd::Broken {
                // a FAT não conhece este arquivo (tabela danificada): resta supor
                self.guess_layout(place.first, place.size)?
            } else {
                Layout {
                    clusters: want,
                    free: self.count_free(&chain.runs),
                    runs: chain.runs,
                    guess: ChainGuess::Exact,
                }
            }
        };
        if let Some(used) = &mut self.used {
            for run in &layout.runs {
                used.set_run_used(*run);
            }
        }
        let n = layout.runs.len() as u64;
        if n > self.live_runs_left {
            return Ok(Layout::lost(want));
        }
        self.live_runs_left -= n;
        Ok(layout)
    }

    fn dead_layout(&mut self, place: Place, stop: &dyn Fn() -> bool) -> Result<Layout, FatError> {
        let want = self.env.geo.clusters_for(place.size);
        if want == 0 {
            return Ok(Layout::empty());
        }
        if !self.env.geo.is_valid(place.first) {
            return Ok(Layout::lost(want));
        }
        if self.is_exfat() {
            let sure = if place.no_fat_chain {
                let runs = self.contiguous_run(place.first, want);
                Some((runs, ChainGuess::NoFatChain))
            } else {
                // o Windows não apaga a cadeia do exFAT: se ela ainda fecha com o tamanho, vale
                let chain = self.env.table.chain(place.first, want, stop)?;
                (chain.end == ChainEnd::End
                    && chain.count == want
                    && chain.runs.len() <= self.guessed_runs_left)
                    .then_some((chain.runs, ChainGuess::Exact))
            };
            if let Some((runs, guess)) = sure {
                self.guessed_runs_left = self.guessed_runs_left.saturating_sub(runs.len());
                return Ok(Layout {
                    clusters: want,
                    free: self.count_free(&runs),
                    runs,
                    guess,
                });
            }
        }
        self.guess_layout(place.first, place.size)
    }

    /// Sem cadeia: clusters seguidos a partir do primeiro ou, se algum está ocupado hoje,
    /// pulando os ocupados.
    ///
    /// O primeiro cluster nunca é pulado, mesmo ocupado: a entrada garante que o arquivo
    /// começava ali, e tirá-lo deslocaria todo o resto. Pelo mesmo motivo ficam os clusters
    /// seguintes que o novo dono encadeou a partir dele: foram tomados depois.
    fn guess_layout(&mut self, first: u32, size: u64) -> Result<Layout, FatError> {
        let map = self.env.map;
        let want = self.env.geo.clusters_for(size);
        let whole = self.contiguous_run(first, want);
        let in_volume = whole.first().map_or(0, |r| u64::from(r.len));
        let readable = in_volume.min(map.tracked_from(first));
        if readable == 0 {
            return Ok(Layout::lost(want));
        }
        let free = map.count_free(first, readable);
        let contiguous = Layout {
            runs: whole,
            clusters: want,
            free,
            guess: ChainGuess::Contiguous,
        };
        if free == readable {
            return Ok(contiguous);
        }
        let mut runs = Vec::new();
        let mut left = want;
        let mut next = first;
        if !map.is_free(first) {
            let taken = self.env.table.linked_in_sequence(first, readable)?;
            let n = u32::try_from(taken).unwrap_or(u32::MAX);
            push_run(&mut runs, first, n);
            left = left.saturating_sub(u64::from(n));
            next = first.saturating_add(n);
        }
        while left > 0 {
            let Some(run) = map.next_free_run(next) else {
                break;
            };
            let n = u64::from(run.len).min(left);
            push_run(&mut runs, run.first, n as u32);
            left -= n;
            next = run.first.saturating_add(run.len);
            if runs.len() > self.guessed_runs_left {
                return Ok(contiguous);
            }
        }
        self.guessed_runs_left = self.guessed_runs_left.saturating_sub(runs.len());
        Ok(Layout {
            runs,
            clusters: want,
            free,
            guess: ChainGuess::SkippedAllocated,
        })
    }

    /// Converte clusters em faixas de bytes, sem passar de `size` nem do fim da fonte.
    fn extents(&self, runs: &[Run], size: u64) -> Vec<ByteRange> {
        let limit = self.env.src.len();
        let mut left = size;
        let mut out = Vec::with_capacity(runs.len());
        for run in runs {
            let start = self.env.geo.offset_of(run.first);
            let want = u64::from(run.len)
                .saturating_mul(self.env.geo.cluster)
                .min(left);
            let len = want.min(limit.saturating_sub(start));
            if len > 0 {
                out.push(ByteRange { start, len });
            }
            left -= len;
            // o que falta desta faixa está além da fonte: seguir adiante desalinharia o resto
            if len < want || left == 0 {
                break;
            }
        }
        out
    }

    // -----------------------------------------------------------------------------------
    // Metade alta do primeiro cluster (FAT32)
    // -----------------------------------------------------------------------------------

    /// Valores possíveis para a metade alta, do mais próximo ao mais distante de `hint`.
    fn high_words(&self, hint: u32) -> impl Iterator<Item = u32> + use<> {
        let max = self.env.geo.max_cluster() >> 16;
        let hint = hint.min(max);
        (0..=max)
            .flat_map(move |d| {
                let below = hint.checked_sub(d);
                let above = hint.checked_add(d).filter(|&h| h <= max && d > 0);
                [below, above].into_iter().flatten()
            })
            .filter(|&h| h > 0)
            .take(MAX_PROBES_PER_FILE as usize)
    }

    /// Lê o começo de um cluster, descontando do limite de sondagens.
    fn probe(&mut self, cluster: u32) -> Result<Option<[u8; 512]>, FatError> {
        if self.probes_left == 0 {
            return Ok(None);
        }
        self.probes_left -= 1;
        let mut head = [0u8; 512];
        let bad = read_lossy(self.env.src, self.env.geo.offset_of(cluster), &mut head)?;
        Ok(bad.is_empty().then_some(head))
    }

    fn parent_high(&self, index: usize) -> u32 {
        self.entries
            .get(index)
            .and_then(|e| e.parent)
            .and_then(|p| self.places.get(p))
            .map_or(0, |p| p.first >> 16)
    }

    /// Pasta apagada cujo primeiro cluster perdeu a metade alta: procura o cluster cujo `.`
    /// aponta para ele mesmo e cujo `..` aponta para a mãe certa.
    fn probe_dir_high(
        &mut self,
        index: usize,
        low: u32,
        stop: &dyn Fn() -> bool,
    ) -> Result<Option<u32>, FatError> {
        for high in self.high_words(self.parent_high(index)) {
            let cluster = (high << 16) | low;
            if !self.env.geo.is_valid(cluster)
                || !self.env.map.is_free(cluster)
                || !self.visited.is_free(cluster)
            {
                continue;
            }
            if stop() || self.probes_left == 0 {
                break;
            }
            if let Some(head) = self.probe(cluster)? {
                if self.dots_match(&head, cluster, index) {
                    return Ok(Some(cluster));
                }
            }
        }
        Ok(None)
    }

    /// Alguns sistemas zeram a metade alta do primeiro cluster ao apagar. Quando o endereço
    /// que sobrou não pode ser do arquivo, procura outro livre cujo conteúdo combine com a
    /// extensão. Tipos que não dá para conferir seguem a metade alta já provada na mesma
    /// pasta; sem prova nenhuma, a entrada fica como está no disco.
    fn resolve_high_words(
        &mut self,
        done: u64,
        progress: &mut dyn FnMut(u64, u64),
        stop: &dyn Fn() -> bool,
    ) -> Result<(), FatError> {
        if self.env.geo.kind != FatKind::Fat32 || self.env.geo.max_cluster() >> 16 == 0 {
            return Ok(());
        }
        let mut suspects: Vec<(usize, String)> = Vec::new();
        let mut blind: Vec<usize> = Vec::new();
        // começos de outros arquivos apagados não são candidatos
        let mut taken: HashSet<u32> = HashSet::new();
        for (i, (e, p)) in self.entries.iter().zip(&self.places).enumerate() {
            if !e.deleted {
                continue;
            }
            if !p.high_zero {
                taken.insert(p.first);
            } else if !e.is_dir && e.size > 0 {
                let ext = e.name.rsplit_once('.').map(|(_, x)| x.to_lowercase());
                match ext.filter(|x| verifiable(x)) {
                    Some(x) => suspects.push((i, x)),
                    None => blind.push(i),
                }
            }
        }
        let total = done.saturating_add(suspects.len() as u64);
        // última metade alta provada em cada pasta
        let mut proven: HashMap<Option<usize>, u32> = HashMap::new();
        for (n, (index, ext)) in suspects.into_iter().enumerate() {
            if stop() || self.probes_left == 0 {
                break;
            }
            if n % 64 == 0 {
                progress(done.saturating_add(n as u64), total);
            }
            let Some((parent, size)) = self.entries.get(index).map(|e| (e.parent, e.size)) else {
                continue;
            };
            let low = self.places.get(index).map_or(0, |p| p.first & 0xFFFF);
            if self.env.geo.is_valid(low)
                && self.env.map.is_free(low)
                && self.probe_fits(low, &ext, size)?
            {
                taken.insert(low);
                continue;
            }
            let hint = proven
                .get(&parent)
                .copied()
                .unwrap_or_else(|| self.parent_high(index));
            for high in self.high_words(hint) {
                let cluster = (high << 16) | low;
                if !self.env.geo.is_valid(cluster)
                    || !self.env.map.is_free(cluster)
                    || taken.contains(&cluster)
                {
                    continue;
                }
                if self.probes_left == 0 {
                    break;
                }
                if self.probe_fits(cluster, &ext, size)? {
                    self.relocate(index, cluster, size)?;
                    taken.insert(cluster);
                    proven.insert(parent, high);
                    break;
                }
            }
        }
        for index in blind {
            let Some((parent, size)) = self.entries.get(index).map(|e| (e.parent, e.size)) else {
                continue;
            };
            let of_parent = parent
                .and_then(|p| self.places.get(p))
                .filter(|p| p.high_found)
                .map(|p| p.first >> 16);
            let Some(high) = proven.get(&parent).copied().or(of_parent) else {
                continue;
            };
            let low = self.places.get(index).map_or(0, |p| p.first & 0xFFFF);
            let cluster = (high << 16) | low;
            if self.env.geo.is_valid(cluster)
                && self.env.map.is_free(cluster)
                && taken.insert(cluster)
            {
                self.relocate(index, cluster, size)?;
            }
        }
        progress(total, total);
        Ok(())
    }

    /// Refaz a dedução de um arquivo apagado a partir de outro primeiro cluster.
    fn relocate(&mut self, index: usize, cluster: u32, size: u64) -> Result<(), FatError> {
        let layout = self.guess_layout(cluster, size)?;
        let extents = self.extents(&layout.runs, size);
        if let Some(e) = self.entries.get_mut(index) {
            e.extents = extents;
            e.clusters = layout.clusters;
            e.free = layout.free;
            e.guess = layout.guess;
        }
        if let Some(p) = self.places.get_mut(index) {
            p.first = cluster;
            p.high_found = true;
        }
        Ok(())
    }

    fn probe_fits(&mut self, cluster: u32, ext: &str, size: u64) -> Result<bool, FatError> {
        Ok(self
            .probe(cluster)?
            .is_some_and(|h| content_fits(ext, size, &h)))
    }

    // -----------------------------------------------------------------------------------
    // Resultado
    // -----------------------------------------------------------------------------------

    /// Sem `include_live`, tira as pastas vivas que não levam a nada apagado e refaz os
    /// índices das mães. Uma mãe sempre vem antes das filhas.
    fn finish(self) -> FatScan {
        let mut entries = self.entries;
        if !self.include_live {
            let mut keep: Vec<bool> = entries.iter().map(|e| e.deleted).collect();
            for (i, e) in entries.iter().enumerate().rev() {
                if keep.get(i) == Some(&true) {
                    if let Some(k) = e.parent.and_then(|p| keep.get_mut(p)) {
                        *k = true;
                    }
                }
            }
            let mut next = 0usize;
            let remap: Vec<usize> = keep
                .iter()
                .map(|&k| {
                    let at = next;
                    next += usize::from(k);
                    at
                })
                .collect();
            let mut flags = keep.into_iter();
            entries.retain(|_| flags.next().unwrap_or(false));
            for e in &mut entries {
                e.parent = e.parent.and_then(|p| remap.get(p).copied());
            }
        }
        FatScan {
            entries,
            dirs_read: self.dirs_read,
            unreadable_bytes: self.unreadable,
        }
    }
}
