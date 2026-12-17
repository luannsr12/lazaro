//! Abertura do volume: geometria, mapa de clusters e rótulo.

use lazaro_core::{BlockSource, ByteRange};

use crate::boot::{self, Geometry, RootDir};
use crate::dir::ParseCtx;
use crate::io::read_lossy;
use crate::table::{ChainEnd, ClusterMap, FatTable, Run, load_bitmap};
use crate::walk::{Env, Walker};
use crate::{FatError, FatKind, FatScan, exfat_dir, fat_dir};

pub struct FatVolume<'a> {
    src: &'a dyn BlockSource,
    geo: Geometry,
    table: FatTable<'a>,
    map: ClusterMap,
    /// Clusters que existem na fonte (menos que o total numa imagem truncada).
    tracked: u64,
    label: String,
    /// Bytes ilegíveis na FAT e no bitmap, encontrados ao abrir.
    unreadable: u64,
}

impl<'a> FatVolume<'a> {
    /// Abre pelo setor de boot; se estiver danificado, usa a cópia de segurança.
    pub fn open(src: &'a dyn BlockSource) -> Result<Self, FatError> {
        let geo = boot::open(src)?;
        let table = FatTable::new(src, &geo)?;
        let on_source = src
            .len()
            .saturating_sub(geo.data_offset)
            .div_ceil(geo.cluster.max(1));
        let tracked = on_source.min(u64::from(geo.clusters));
        let mut vol = FatVolume {
            src,
            geo,
            table,
            map: ClusterMap::full(0),
            tracked,
            label: String::new(),
            unreadable: 0,
        };
        if vol.geo.kind == FatKind::ExFat {
            vol.open_exfat()?;
        } else {
            let (map, bad) = vol.table.load_map(tracked)?;
            vol.map = map;
            vol.unreadable = bad;
            let root = vol.root_bytes(2 << 20)?;
            vol.label = fat_dir::volume_label(&root)
                .or_else(|| fat_dir::label_text(&vol.geo.label))
                .unwrap_or_default();
        }
        Ok(vol)
    }

    /// Lê as entradas de sistema da raiz e monta o mapa pelo Allocation Bitmap.
    fn open_exfat(&mut self) -> Result<(), FatError> {
        let root = self.root_bytes(16 << 20)?;
        let ctx = ParseCtx {
            kind: self.geo.kind,
            max_cluster: self.geo.max_cluster(),
            data_len: self.geo.data_len(),
            strict: false,
        };
        let info = exfat_dir::root_info(&root, self.geo.active_fat, &ctx);
        self.label = info.label.unwrap_or_default();
        let needed = u64::from(self.geo.clusters).div_ceil(8);
        let (map, bad) = match info.bitmap {
            Some((first, size)) if size >= needed => {
                let want = self.geo.clusters_for(needed);
                let chain = self.table.chain(first, want, &|| false)?;
                let complete = matches!(chain.end, ChainEnd::End | ChainEnd::Limit);
                let runs = if complete && chain.count == want {
                    chain.runs
                } else {
                    // formatadores gravam o bitmap contíguo no começo do volume
                    let room = u64::from(self.geo.max_cluster().saturating_sub(first)) + 1;
                    vec![Run {
                        first,
                        len: u32::try_from(want.min(room)).unwrap_or(u32::MAX),
                    }]
                };
                load_bitmap(self.src, &self.geo, &runs, size, self.tracked)?
            }
            // sem bitmap, o que está em uso é o que a árvore viva alcança
            _ => Walker::new(self.env(), self.tracked, true).rebuild_map(self.tracked)?,
        };
        self.map = map;
        self.unreadable = bad;
        Ok(())
    }

    /// Começo da pasta raiz (até `max` bytes), sem registrar nada.
    fn root_bytes(&self, max: u64) -> Result<Vec<u8>, FatError> {
        let mut out = Vec::new();
        match self.geo.root {
            RootDir::Fixed { offset, len } => {
                out.resize(len.min(max) as usize, 0);
                read_lossy(self.src, offset, &mut out)?;
            }
            RootDir::Chain(first) => {
                let want = max.div_ceil(self.geo.cluster.max(1)).max(1);
                let chain = self.table.chain(first, want, &|| false)?;
                for run in chain.runs {
                    for i in 0..run.len {
                        let mut buf = vec![0u8; self.geo.cluster as usize];
                        let at = self.geo.offset_of(run.first.saturating_add(i));
                        read_lossy(self.src, at, &mut buf)?;
                        out.extend_from_slice(&buf);
                    }
                }
            }
        }
        Ok(out)
    }

    fn env(&self) -> Env<'_, 'a> {
        Env {
            src: self.src,
            geo: &self.geo,
            table: &self.table,
            map: &self.map,
        }
    }

    pub fn kind(&self) -> FatKind {
        self.geo.kind
    }

    pub fn label(&self) -> String {
        self.label.clone()
    }

    pub fn cluster_size(&self) -> u64 {
        self.geo.cluster
    }

    pub fn total_clusters(&self) -> u64 {
        u64::from(self.geo.clusters)
    }

    pub fn used_backup_boot(&self) -> bool {
        self.geo.used_backup
    }

    /// Faixas físicas (bytes) dos clusters livres, unidas e em ordem crescente.
    pub fn free_ranges(&self) -> Vec<ByteRange> {
        let limit = self.src.len();
        let mut out = Vec::new();
        let mut from = 2u32;
        while let Some(run) = self.map.next_free_run(from) {
            let start = self.geo.offset_of(run.first);
            let len = u64::from(run.len)
                .saturating_mul(self.geo.cluster)
                .min(limit.saturating_sub(start));
            if len > 0 {
                out.push(ByteRange { start, len });
            }
            match run.first.checked_add(run.len) {
                Some(next) => from = next,
                None => break,
            }
        }
        out
    }

    /// Percorre todas as pastas. Com `include_live`, devolve também os arquivos existentes.
    /// `progress(feito, total_estimado)`; `stop()` verdadeiro interrompe e devolve o que achou.
    ///
    /// A unidade do progresso é a pasta lida; o total cresce à medida que subpastas aparecem.
    pub fn scan(
        &self,
        include_live: bool,
        progress: &mut dyn FnMut(u64, u64),
        stop: &dyn Fn() -> bool,
    ) -> Result<FatScan, FatError> {
        let walker = Walker::new(self.env(), self.tracked, include_live);
        let mut scan = walker.run(progress, stop)?;
        scan.unreadable_bytes = scan.unreadable_bytes.saturating_add(self.unreadable);
        Ok(scan)
    }
}
