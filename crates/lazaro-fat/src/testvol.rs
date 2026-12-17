//! Volumes FAT12/16/32 e exFAT sintéticos em memória, para testes e imagens de demonstração.
//!
//! O volume é esparso: só as páginas escritas ocupam memória, e arquivos enormes podem ter
//! conteúdo calculado na hora ([`VolumeBuilder::write_synthetic`]). Apagar imita o Windows:
//! em FAT, `0xE5` no primeiro byte de cada entrada e cadeia zerada nas duas cópias da FAT; em
//! exFAT, bit `InUse` desligado nas entradas e bits do Allocation Bitmap zerados, com a FAT
//! intacta.
//!
//! ```
//! use lazaro_fat::{FatKind, FatVolume, testvol::VolumeBuilder};
//!
//! let mut v = VolumeBuilder::new(FatKind::Fat16, 16 << 20, 512, 2048);
//! let root = v.root();
//! let dir = v.mkdir(root, "Férias");
//! let photo = v.write_file(dir, "Pôr do sol.jpg", &[0xFF, 0xD8, 0xFF, 0xE0]);
//! v.delete(photo);
//! let disk = v.finish();
//! let vol = FatVolume::open(&disk).unwrap();
//! let scan = vol.scan(false, &mut |_, _| {}, &|| false).unwrap();
//! assert!(scan.entries.iter().any(|e| e.deleted && e.name == "Pôr do sol.jpg"));
//! ```

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use std::collections::{HashMap, HashSet};
use std::io::{self, Seek, SeekFrom, Write};

use lazaro_core::{BlockSource, ByteRange, SourceError, SourceErrorKind};

use crate::FatKind;
use crate::boot::exfat_boot_checksum;
use crate::dir::{SLOT, oem_byte};
use crate::exfat_dir::set_checksum;
use crate::fat_dir::short_checksum;

const PAGE: usize = 4096;

/// Conteúdo calculado: o mesmo `seed` sempre gera os mesmos bytes.
pub fn synth_fill(seed: u64, offset: u64, buf: &mut [u8]) {
    for (i, b) in buf.iter_mut().enumerate() {
        let at = offset + i as u64;
        let mut z = seed ^ (at / 8).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        *b = (z ^ (z >> 31)).to_le_bytes()[(at % 8) as usize];
    }
}

#[derive(Clone)]
struct Synth {
    range: ByteRange,
    seed: u64,
    /// Posição no arquivo do primeiro byte da faixa.
    base: u64,
}

/// Fonte esparsa em memória; o que nunca foi escrito lê como zero.
#[derive(Clone)]
pub struct SparseSource {
    len: u64,
    sector: u32,
    pages: HashMap<u64, Box<[u8; PAGE]>>,
    synth: Vec<Synth>,
    bad: Vec<ByteRange>,
    name: String,
}

impl SparseSource {
    pub fn new(len: u64, sector: u32, name: impl Into<String>) -> Self {
        SparseSource {
            len,
            sector,
            pages: HashMap::new(),
            synth: Vec::new(),
            bad: Vec::new(),
            name: name.into(),
        }
    }

    /// Conteúdo de uma página que ainda não foi escrita.
    fn base_page(&self, index: u64) -> Box<[u8; PAGE]> {
        let mut page = Box::new([0u8; PAGE]);
        let start = index * PAGE as u64;
        let end = start + PAGE as u64;
        for s in &self.synth {
            let a = s.range.start.max(start);
            let b = s.range.end().min(end);
            if a < b {
                let off = s.base + (a - s.range.start);
                synth_fill(
                    s.seed,
                    off,
                    &mut page[(a - start) as usize..(b - start) as usize],
                );
            }
        }
        page
    }

    pub fn write(&mut self, offset: u64, data: &[u8]) {
        assert!(
            offset + data.len() as u64 <= self.len,
            "escrita além do fim"
        );
        let mut done = 0usize;
        while done < data.len() {
            let at = offset + done as u64;
            let index = at / PAGE as u64;
            let inside = (at % PAGE as u64) as usize;
            let n = (PAGE - inside).min(data.len() - done);
            if !self.pages.contains_key(&index) {
                let page = self.base_page(index);
                self.pages.insert(index, page);
            }
            self.pages.get_mut(&index).unwrap()[inside..inside + n]
                .copy_from_slice(&data[done..done + n]);
            done += n;
        }
    }

    /// Associa uma faixa a conteúdo calculado, no lugar do que houvesse nela.
    pub fn write_synth(&mut self, range: ByteRange, seed: u64, base: u64) {
        let first = range.start / PAGE as u64;
        let last = (range.end() - 1) / PAGE as u64;
        let touched: Vec<u64> = self
            .pages
            .keys()
            .copied()
            .filter(|p| (first..=last).contains(p))
            .collect();
        for p in touched {
            let start = (p * PAGE as u64).max(range.start);
            let end = ((p + 1) * PAGE as u64).min(range.end());
            let mut buf = vec![0u8; (end - start) as usize];
            synth_fill(seed, base + (start - range.start), &mut buf);
            self.write(start, &buf);
        }
        // a faixa mais recente vence dentro de uma página ainda não escrita
        self.synth.push(Synth { range, seed, base });
    }

    pub fn read_vec(&self, offset: u64, len: usize) -> Vec<u8> {
        let mut v = vec![0u8; len];
        self.read_at(offset, &mut v).unwrap();
        v
    }

    /// Faz a leitura de uma faixa falhar como setor ruim.
    pub fn mark_bad(&mut self, range: ByteRange) {
        self.bad.push(range);
    }

    /// Simula uma imagem cortada antes do fim.
    pub fn truncate(&mut self, len: u64) {
        self.len = self.len.min(len);
    }

    /// Volume inteiro em memória (só para imagens pequenas).
    pub fn into_vec(self) -> Vec<u8> {
        self.read_vec(0, self.len as usize)
    }

    /// Grava a imagem em um arquivo, pulando as páginas que são só zeros.
    pub fn save(&self, path: &std::path::Path) -> io::Result<()> {
        let mut out = io::BufWriter::new(std::fs::File::create(path)?);
        let mut at = 0u64;
        while at < self.len {
            let n = (self.len - at).min(1 << 20) as usize;
            let mut buf = vec![0u8; n];
            self.read_at(at, &mut buf).map_err(io::Error::other)?;
            if buf.iter().any(|&b| b != 0) {
                out.seek(SeekFrom::Start(at))?;
                out.write_all(&buf)?;
            }
            at += n as u64;
        }
        out.flush()?;
        out.get_ref().set_len(self.len)
    }
}

impl BlockSource for SparseSource {
    fn len(&self) -> u64 {
        self.len
    }

    fn sector_size(&self) -> u32 {
        self.sector
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), SourceError> {
        let end = offset
            .checked_add(buf.len() as u64)
            .filter(|&e| e <= self.len)
            .ok_or_else(|| SourceError::new(SourceErrorKind::OutOfRange, "leitura além do fim"))?;
        if self.bad.iter().any(|b| b.start < end && offset < b.end()) {
            return Err(SourceError::new(SourceErrorKind::Media, "setor ruim"));
        }
        let mut done = 0usize;
        while done < buf.len() {
            let at = offset + done as u64;
            let index = at / PAGE as u64;
            let inside = (at % PAGE as u64) as usize;
            let n = (PAGE - inside).min(buf.len() - done);
            let part = &mut buf[done..done + n];
            match self.pages.get(&index) {
                Some(p) => part.copy_from_slice(&p[inside..inside + n]),
                None if self.synth.is_empty() => part.fill(0),
                None => part.copy_from_slice(&self.base_page(index)[inside..inside + n]),
            }
            done += n;
        }
        Ok(())
    }

    fn describe(&self) -> String {
        self.name.clone()
    }
}

/// Arquivo ou pasta criado pelo construtor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Node(usize);

struct Info {
    parent: usize,
    is_dir: bool,
    deleted: bool,
    size: u64,
    clusters: Vec<u32>,
    no_fat_chain: bool,
    /// Posição no volume de cada entrada de diretório deste nó.
    slots: Vec<u64>,
    /// Entradas já ocupadas, quando é pasta.
    next_slot: usize,
    short_names: HashSet<[u8; 11]>,
}

/// Formata e povoa um volume.
pub struct VolumeBuilder {
    disk: SparseSource,
    kind: FatKind,
    sector: u64,
    cluster: u64,
    fat_offset: u64,
    fat_len: u64,
    fat_copies: u64,
    /// Raiz fixa (FAT12/16): posição e número de entradas.
    fixed_root: Option<(u64, usize)>,
    data_offset: u64,
    clusters: u32,
    used: Vec<bool>,
    bitmap_first: u32,
    nodes: Vec<Info>,
    /// De onde começa a busca por clusters livres.
    from: u32,
    date: u16,
    time: u16,
}

impl VolumeBuilder {
    /// Formata um volume de `total` bytes. `cluster` é o tamanho do cluster em bytes. Entra em
    /// pânico se os parâmetros não derem o tipo pedido (FAT12/16 dependem da quantidade de
    /// clusters; FAT32 aceita volumes pequenos, como os formatadores que deixam forçá-lo).
    pub fn new(kind: FatKind, total: u64, sector: u32, cluster: u32) -> Self {
        let bps = u64::from(sector);
        let cs = u64::from(cluster);
        let sectors = total / bps;
        let spc = cs / bps;
        assert!(spc.is_power_of_two() && bps.is_power_of_two());
        let (reserved, copies, root_entries) = match kind {
            FatKind::Fat12 => (1u64, 2u64, 224u64),
            FatKind::Fat16 => (1, 2, 512),
            FatKind::Fat32 => (32, 2, 0),
            FatKind::ExFat => (24, 1, 0),
        };
        let root_sectors = (root_entries * 32).div_ceil(bps);
        // o tamanho da FAT depende dos clusters, que dependem do tamanho da FAT
        let mut fat_sectors = 1u64;
        let mut clusters = 0u64;
        for _ in 0..16 {
            clusters = (sectors - reserved - copies * fat_sectors - root_sectors) / spc;
            let bytes = match kind {
                FatKind::Fat12 => ((clusters + 2) * 3).div_ceil(2),
                FatKind::Fat16 => (clusters + 2) * 2,
                FatKind::Fat32 | FatKind::ExFat => (clusters + 2) * 4,
            };
            let need = bytes.div_ceil(bps);
            if need <= fat_sectors {
                break;
            }
            fat_sectors = need;
        }
        match kind {
            FatKind::Fat12 => assert!(clusters < 4085, "{clusters} clusters não é FAT12"),
            FatKind::Fat16 => assert!(
                (4085..65_525).contains(&clusters),
                "{clusters} clusters não é FAT16"
            ),
            FatKind::Fat32 | FatKind::ExFat => assert!(clusters > 4),
        }
        let fat_offset = reserved * bps;
        let fat_len = fat_sectors * bps;
        let root_offset = fat_offset + copies * fat_len;
        let mut b = VolumeBuilder {
            disk: SparseSource::new(total, sector, format!("volume {kind} de teste")),
            kind,
            sector: bps,
            cluster: cs,
            fat_offset,
            fat_len,
            fat_copies: copies,
            fixed_root: (root_entries > 0).then_some((root_offset, root_entries as usize)),
            data_offset: root_offset + root_sectors * bps,
            clusters: clusters as u32,
            used: vec![false; clusters as usize],
            bitmap_first: 0,
            nodes: Vec::new(),
            from: 2,
            date: 0,
            time: 0,
        };
        b.set_time(2026, 11, 20, 14, 30, 22);
        b.nodes.push(Info {
            parent: 0,
            is_dir: true,
            deleted: false,
            size: 0,
            clusters: Vec::new(),
            no_fat_chain: false,
            slots: Vec::new(),
            next_slot: 0,
            short_names: HashSet::new(),
        });
        if kind == FatKind::ExFat {
            b.format_exfat(sectors, spc, fat_sectors);
        } else {
            b.format_fat(sectors, spc, reserved, root_entries, fat_sectors);
        }
        b
    }

    fn format_fat(&mut self, sectors: u64, spc: u64, reserved: u64, roots: u64, fat: u64) {
        let is32 = self.kind == FatKind::Fat32;
        self.write_link_raw(0, 0x0FFF_FFF8);
        self.write_link_raw(1, 0x0FFF_FFFF);
        if is32 {
            self.grow_dir(0);
        }
        let mut h = vec![0u8; 512];
        h[0..3].copy_from_slice(&[0xEB, if is32 { 0x58 } else { 0x3C }, 0x90]);
        h[3..11].copy_from_slice(b"MSDOS5.0");
        h[11..13].copy_from_slice(&(self.sector as u16).to_le_bytes());
        h[13] = spc as u8;
        h[14..16].copy_from_slice(&(reserved as u16).to_le_bytes());
        h[16] = self.fat_copies as u8;
        h[17..19].copy_from_slice(&(roots as u16).to_le_bytes());
        if sectors < 65_536 && !is32 {
            h[19..21].copy_from_slice(&(sectors as u16).to_le_bytes());
        } else {
            h[32..36].copy_from_slice(&(sectors as u32).to_le_bytes());
        }
        h[21] = 0xF8;
        h[24..26].copy_from_slice(&63u16.to_le_bytes());
        h[26..28].copy_from_slice(&255u16.to_le_bytes());
        let ext = if is32 {
            h[36..40].copy_from_slice(&(fat as u32).to_le_bytes());
            h[44..48].copy_from_slice(&self.nodes[0].clusters[0].to_le_bytes());
            h[48..50].copy_from_slice(&1u16.to_le_bytes());
            h[50..52].copy_from_slice(&6u16.to_le_bytes());
            64
        } else {
            h[22..24].copy_from_slice(&(fat as u16).to_le_bytes());
            36
        };
        h[ext] = 0x80;
        h[ext + 2] = 0x29;
        h[ext + 3..ext + 7].copy_from_slice(&0x1A2A_3A4Au32.to_le_bytes());
        h[ext + 7..ext + 18].copy_from_slice(b"NO NAME    ");
        h[ext + 18..ext + 26].copy_from_slice(match self.kind {
            FatKind::Fat12 => b"FAT12   ",
            FatKind::Fat16 => b"FAT16   ",
            _ => b"FAT32   ",
        });
        h[510..512].copy_from_slice(&[0x55, 0xAA]);
        self.disk.write(0, &h);
        if is32 {
            let mut info = vec![0u8; 512];
            info[0..4].copy_from_slice(b"RRaA");
            info[484..488].copy_from_slice(b"rrAa");
            info[488..496].fill(0xFF);
            info[510..512].copy_from_slice(&[0x55, 0xAA]);
            self.disk.write(self.sector, &info);
            self.disk.write(6 * self.sector, &h);
            self.disk.write(7 * self.sector, &info);
        }
    }

    fn format_exfat(&mut self, sectors: u64, spc: u64, fat: u64) {
        self.write_link_raw(0, 0xFFFF_FFF8);
        self.write_link_raw(1, 0xFFFF_FFFF);
        // Allocation Bitmap nos primeiros clusters; marcar uso depende de ele já existir
        let bitmap_len = u64::from(self.clusters).div_ceil(8);
        self.bitmap_first = 2;
        let bitmap = self.take_clusters(bitmap_len.div_ceil(self.cluster));
        self.link_chain(&bitmap);
        let upcase = upcase_table();
        let table = self.take_clusters((upcase.len() as u64).div_ceil(self.cluster));
        self.link_chain(&table);
        self.write_to_clusters(&table, &upcase);
        self.grow_dir(0);

        let mut entry = [0u8; SLOT];
        entry[0] = 0x81;
        entry[20..24].copy_from_slice(&bitmap[0].to_le_bytes());
        entry[24..32].copy_from_slice(&bitmap_len.to_le_bytes());
        self.append_slots(0, &entry);
        let mut entry = [0u8; SLOT];
        entry[0] = 0x82;
        let sum = upcase
            .iter()
            .fold(0u32, |s, &b| s.rotate_right(1).wrapping_add(u32::from(b)));
        entry[4..8].copy_from_slice(&sum.to_le_bytes());
        entry[20..24].copy_from_slice(&table[0].to_le_bytes());
        entry[24..32].copy_from_slice(&(upcase.len() as u64).to_le_bytes());
        self.append_slots(0, &entry);

        let bps = self.sector as usize;
        let mut region = vec![0u8; bps * 12];
        region[0..3].copy_from_slice(&[0xEB, 0x76, 0x90]);
        region[3..11].copy_from_slice(b"EXFAT   ");
        region[72..80].copy_from_slice(&sectors.to_le_bytes());
        region[80..84].copy_from_slice(&((self.fat_offset / self.sector) as u32).to_le_bytes());
        region[84..88].copy_from_slice(&(fat as u32).to_le_bytes());
        region[88..92].copy_from_slice(&((self.data_offset / self.sector) as u32).to_le_bytes());
        region[92..96].copy_from_slice(&self.clusters.to_le_bytes());
        region[96..100].copy_from_slice(&self.nodes[0].clusters[0].to_le_bytes());
        region[100..104].copy_from_slice(&0x1A2A_3A4Au32.to_le_bytes());
        region[104..106].copy_from_slice(&0x0100u16.to_le_bytes());
        region[108] = self.sector.trailing_zeros() as u8;
        region[109] = spc.trailing_zeros() as u8;
        region[110] = 1;
        region[111] = 0x80;
        region[112] = 0xFF;
        for s in 0..9 {
            // o setor de boot termina em 55 AA no byte 510; os estendidos, no fim do setor
            let end = if s == 0 { 512 } else { (s + 1) * bps };
            region[end - 2..end].copy_from_slice(&[0x55, 0xAA]);
        }
        let sum = exfat_boot_checksum(&region[..bps * 11]);
        for c in region[bps * 11..].chunks_exact_mut(4) {
            c.copy_from_slice(&sum.to_le_bytes());
        }
        self.disk.write(0, &region);
        self.disk.write(12 * self.sector, &region);
    }

    // -----------------------------------------------------------------------------------
    // Interface
    // -----------------------------------------------------------------------------------

    pub fn root(&self) -> Node {
        Node(0)
    }

    /// Data e hora (locais) usadas nas próximas criações.
    pub fn set_time(&mut self, year: u16, month: u16, day: u16, hour: u16, min: u16, sec: u16) {
        self.date = ((year - 1980) << 9) | (month << 5) | day;
        self.time = (hour << 11) | (min << 5) | (sec / 2);
    }

    /// Grava o rótulo do volume na raiz (até 11 caracteres).
    pub fn set_label(&mut self, label: &str) {
        let mut e = [0u8; SLOT];
        if self.kind == FatKind::ExFat {
            e[0] = 0x83;
            let units: Vec<u16> = label.encode_utf16().take(11).collect();
            e[1] = units.len() as u8;
            for (i, u) in units.iter().enumerate() {
                e[2 + i * 2..4 + i * 2].copy_from_slice(&u.to_le_bytes());
            }
        } else {
            e[..11].fill(b' ');
            for (d, c) in e.iter_mut().zip(label.chars().take(11)) {
                *d = oem_byte(c).unwrap_or(b'_');
            }
            e[11] = 0x08;
            e[22..24].copy_from_slice(&self.time.to_le_bytes());
            e[24..26].copy_from_slice(&self.date.to_le_bytes());
        }
        self.append_slots(0, &e);
    }

    pub fn mkdir(&mut self, parent: Node, name: &str) -> Node {
        self.make_room(parent.0, name);
        let first = self.take_clusters(1);
        self.zero_cluster(first[0]);
        if self.kind == FatKind::ExFat {
            let node = self.add_node(parent, name, true, self.cluster, first, true);
            self.nodes[node.0].next_slot = 0;
            return node;
        }
        self.link_chain(&first);
        let cluster = first[0];
        let up = match parent.0 {
            0 => 0,
            p => self.nodes[p].clusters[0],
        };
        let mut dots = [0u8; SLOT * 2];
        self.fill_short(&mut dots[..SLOT], b".          ", 0, 0x10, cluster, 0);
        self.fill_short(&mut dots[SLOT..], b"..         ", 0, 0x10, up, 0);
        self.disk.write(self.cluster_offset(cluster), &dots);
        let node = self.add_node(parent, name, true, 0, first, false);
        self.nodes[node.0].next_slot = 2;
        node
    }

    /// Cria um arquivo com conteúdo. Os clusters saem dos primeiros livres, e por isso um
    /// arquivo pode nascer fragmentado se houver buracos.
    pub fn write_file(&mut self, parent: Node, name: &str, data: &[u8]) -> Node {
        self.make_room(parent.0, name);
        let clusters = self.take_clusters((data.len() as u64).div_ceil(self.cluster));
        self.write_to_clusters(&clusters, data);
        self.finish_file(parent, name, data.len() as u64, clusters)
    }

    /// Cria um arquivo de qualquer tamanho sem gastar memória: começa com `header` e segue com
    /// os bytes de [`synth_fill`] (`seed`, posição no arquivo).
    pub fn write_synthetic(
        &mut self,
        parent: Node,
        name: &str,
        header: &[u8],
        size: u64,
        seed: u64,
    ) -> Node {
        self.make_room(parent.0, name);
        let clusters = self.take_clusters(size.div_ceil(self.cluster));
        let mut base = 0u64;
        for (first, len) in runs_of(&clusters) {
            let bytes = (u64::from(len) * self.cluster).min(size - base);
            let start = self.cluster_offset(first);
            self.disk
                .write_synth(ByteRange { start, len: bytes }, seed, base);
            base += bytes;
        }
        let head = &header[..header.len().min(size as usize)];
        self.write_to_clusters(&clusters, head);
        self.finish_file(parent, name, size, clusters)
    }

    /// Apaga como o Windows. Uma pasta leva junto tudo o que há nela.
    pub fn delete(&mut self, node: Node) {
        self.remove(node.0, false);
    }

    /// Como [`delete`](Self::delete), zerando também a metade alta do primeiro cluster, como
    /// alguns sistemas fazem em FAT32.
    pub fn delete_zeroing_high(&mut self, node: Node) {
        assert_eq!(self.kind, FatKind::Fat32);
        self.remove(node.0, true);
    }

    /// As próximas alocações só usam clusters a partir deste.
    pub fn allocate_from(&mut self, cluster: u32) {
        self.from = cluster.max(2);
    }

    /// Tamanho realmente gravado de um arquivo exFAT (`ValidDataLength`).
    pub fn set_valid_len(&mut self, node: Node, valid: u64) {
        assert_eq!(self.kind, FatKind::ExFat);
        let stream = self.nodes[node.0].slots[1];
        self.disk.write(stream + 8, &valid.to_le_bytes());
        self.refresh_checksum(node.0);
    }

    /// Clusters de um arquivo ou pasta, em ordem.
    pub fn clusters(&self, node: Node) -> &[u32] {
        &self.nodes[node.0].clusters
    }

    /// Posições no volume das entradas de diretório do nó. Em FAT a última é a curta; em
    /// exFAT a primeira é a de arquivo. É essa que vira o `id` em `FatEntry`.
    pub fn entry_offsets(&self, node: Node) -> &[u64] {
        &self.nodes[node.0].slots
    }

    /// Posição em bytes de um cluster.
    pub fn cluster_offset(&self, cluster: u32) -> u64 {
        self.data_offset + u64::from(cluster - 2) * self.cluster
    }

    pub fn total_clusters(&self) -> u32 {
        self.clusters
    }

    /// Posição e tamanho de uma cópia da FAT.
    pub fn fat_range(&self, copy: u64) -> ByteRange {
        ByteRange {
            start: self.fat_offset + copy * self.fat_len,
            len: self.fat_len,
        }
    }

    /// Grava uma entrada da FAT à mão, em todas as cópias.
    pub fn set_link(&mut self, cluster: u32, value: u32) {
        self.write_link_raw(cluster, value);
    }

    /// Estraga o setor de boot principal (a cópia de segurança fica intacta).
    pub fn damage_boot(&mut self) {
        self.disk.write(0, &[0xA5; 512]);
    }

    /// Acesso direto aos bytes do volume.
    pub fn disk_mut(&mut self) -> &mut SparseSource {
        &mut self.disk
    }

    /// Cópia do volume como está agora, para continuar a construção depois.
    pub fn snapshot(&self) -> SparseSource {
        self.disk.clone()
    }

    pub fn finish(self) -> SparseSource {
        self.disk
    }

    // -----------------------------------------------------------------------------------
    // Alocação
    // -----------------------------------------------------------------------------------

    fn take_clusters(&mut self, n: u64) -> Vec<u32> {
        let mut out = Vec::with_capacity(n as usize);
        let mut i = self.from as usize - 2;
        while (out.len() as u64) < n {
            assert!(i < self.used.len(), "volume de teste cheio");
            if !self.used[i] {
                out.push(i as u32 + 2);
            }
            i += 1;
        }
        self.mark(&out, true);
        out
    }

    fn mark(&mut self, clusters: &[u32], used: bool) {
        for &c in clusters {
            self.used[c as usize - 2] = used;
        }
        if self.kind != FatKind::ExFat {
            return;
        }
        let base = self.cluster_offset(self.bitmap_first);
        let mut touched: Vec<u32> = clusters.iter().map(|c| (c - 2) / 8).collect();
        touched.dedup();
        for byte in touched {
            let at = byte as usize * 8;
            let mut v = 0u8;
            for (bit, &u) in self.used[at..(at + 8).min(self.used.len())]
                .iter()
                .enumerate()
            {
                v |= u8::from(u) << bit;
            }
            self.disk.write(base + u64::from(byte), &[v]);
        }
    }

    fn write_link_raw(&mut self, cluster: u32, value: u32) {
        let c = u64::from(cluster);
        for copy in 0..self.fat_copies {
            let base = self.fat_offset + copy * self.fat_len;
            match self.kind {
                FatKind::Fat12 => {
                    let at = base + c + c / 2;
                    let old = self.disk.read_vec(at, 2);
                    let old = u16::from_le_bytes([old[0], old[1]]);
                    let v = (value & 0xFFF) as u16;
                    let new = if cluster % 2 == 1 {
                        (old & 0x000F) | (v << 4)
                    } else {
                        (old & 0xF000) | v
                    };
                    self.disk.write(at, &new.to_le_bytes());
                }
                FatKind::Fat16 => self.disk.write(base + c * 2, &(value as u16).to_le_bytes()),
                FatKind::Fat32 | FatKind::ExFat => {
                    self.disk.write(base + c * 4, &value.to_le_bytes());
                }
            }
        }
    }

    fn link_chain(&mut self, clusters: &[u32]) {
        for pair in clusters.windows(2) {
            self.write_link_raw(pair[0], pair[1]);
        }
        if let Some(&last) = clusters.last() {
            let end = if self.kind == FatKind::ExFat {
                0xFFFF_FFFF
            } else {
                0x0FFF_FFFF
            };
            self.write_link_raw(last, end);
        }
    }

    fn zero_cluster(&mut self, cluster: u32) {
        let at = self.cluster_offset(cluster);
        self.disk.write(at, &vec![0u8; self.cluster as usize]);
    }

    /// Escreve os dados e completa o último cluster com zeros, como o Windows.
    fn write_to_clusters(&mut self, clusters: &[u32], data: &[u8]) {
        for (c, part) in clusters.iter().zip(data.chunks(self.cluster as usize)) {
            self.disk.write(self.cluster_offset(*c), part);
        }
    }

    fn finish_file(&mut self, parent: Node, name: &str, size: u64, clusters: Vec<u32>) -> Node {
        let contiguous = runs_of(&clusters).len() <= 1;
        let no_fat_chain = self.kind == FatKind::ExFat && contiguous && !clusters.is_empty();
        if !no_fat_chain {
            self.link_chain(&clusters);
        }
        self.add_node(parent, name, false, size, clusters, no_fat_chain)
    }

    // -----------------------------------------------------------------------------------
    // Entradas de diretório
    // -----------------------------------------------------------------------------------

    fn add_node(
        &mut self,
        parent: Node,
        name: &str,
        is_dir: bool,
        size: u64,
        clusters: Vec<u32>,
        no_fat_chain: bool,
    ) -> Node {
        let first = clusters.first().copied().unwrap_or(0);
        let entries = if self.kind == FatKind::ExFat {
            self.exfat_set(name, is_dir, size, first, no_fat_chain)
        } else {
            self.fat_set(parent.0, name, is_dir, size, first)
        };
        let slots = self.append_slots(parent.0, &entries);
        self.nodes.push(Info {
            parent: parent.0,
            is_dir,
            deleted: false,
            size,
            clusters,
            no_fat_chain,
            slots,
            next_slot: 0,
            short_names: HashSet::new(),
        });
        Node(self.nodes.len() - 1)
    }

    /// Garante espaço para as entradas de `name` antes de alocar o conteúdo: o Windows cria a
    /// entrada primeiro, então o cluster novo da pasta vem antes dos dados do arquivo.
    fn make_room(&mut self, dir: usize, name: &str) {
        if dir == 0 && self.fixed_root.is_some() {
            return;
        }
        let units = name.encode_utf16().count();
        let count = match self.kind {
            FatKind::ExFat => 2 + units.div_ceil(15),
            _ if short_name(name, &self.nodes[dir].short_names).2 => 1 + units.div_ceil(13),
            _ => 1,
        };
        let per = self.cluster as usize / SLOT;
        while self.nodes[dir].clusters.len() * per < self.nodes[dir].next_slot + count {
            self.grow_dir(dir);
        }
    }

    /// Grava entradas seguidas no fim da pasta, aumentando-a se preciso.
    fn append_slots(&mut self, dir: usize, entries: &[u8]) -> Vec<u64> {
        let mut out = Vec::new();
        for e in entries.chunks_exact(SLOT) {
            let i = self.nodes[dir].next_slot;
            let at = match (dir, self.fixed_root) {
                (0, Some((offset, max))) => {
                    assert!(i < max, "raiz fixa cheia");
                    offset + (i * SLOT) as u64
                }
                _ => {
                    let per = self.cluster as usize / SLOT;
                    if i / per >= self.nodes[dir].clusters.len() {
                        self.grow_dir(dir);
                    }
                    let c = self.nodes[dir].clusters[i / per];
                    self.cluster_offset(c) + ((i % per) * SLOT) as u64
                }
            };
            self.disk.write(at, e);
            self.nodes[dir].next_slot += 1;
            out.push(at);
        }
        out
    }

    fn grow_dir(&mut self, dir: usize) {
        let new = self.take_clusters(1)[0];
        self.zero_cluster(new);
        self.nodes[dir].clusters.push(new);
        let clusters = self.nodes[dir].clusters.clone();
        if self.kind != FatKind::ExFat || dir == 0 {
            self.link_chain(&clusters);
            return;
        }
        // exFAT: o tamanho e a contiguidade da pasta moram na entrada dela
        let size = clusters.len() as u64 * self.cluster;
        let contiguous = self.nodes[dir].no_fat_chain && runs_of(&clusters).len() == 1;
        if !contiguous {
            self.link_chain(&clusters);
        }
        let stream = self.nodes[dir].slots[1];
        self.disk
            .write(stream + 1, &[if contiguous { 3 } else { 1 }]);
        self.disk.write(stream + 8, &size.to_le_bytes());
        self.disk.write(stream + 24, &size.to_le_bytes());
        self.nodes[dir].size = size;
        self.nodes[dir].no_fat_chain = contiguous;
        self.refresh_checksum(dir);
    }

    fn refresh_checksum(&mut self, node: usize) {
        let slots = self.nodes[node].slots.clone();
        let set: Vec<u8> = slots
            .iter()
            .flat_map(|&s| self.disk.read_vec(s, SLOT))
            .collect();
        self.disk
            .write(slots[0] + 2, &set_checksum(&set).to_le_bytes());
    }

    fn fill_short(&self, e: &mut [u8], name: &[u8; 11], case: u8, attr: u8, first: u32, size: u32) {
        e[..11].copy_from_slice(name);
        e[11] = attr;
        e[12] = case;
        e[14..16].copy_from_slice(&self.time.to_le_bytes());
        e[16..18].copy_from_slice(&self.date.to_le_bytes());
        e[18..20].copy_from_slice(&self.date.to_le_bytes());
        if self.kind == FatKind::Fat32 {
            e[20..22].copy_from_slice(&((first >> 16) as u16).to_le_bytes());
        }
        e[22..24].copy_from_slice(&self.time.to_le_bytes());
        e[24..26].copy_from_slice(&self.date.to_le_bytes());
        e[26..28].copy_from_slice(&(first as u16).to_le_bytes());
        e[28..32].copy_from_slice(&size.to_le_bytes());
    }

    fn fat_set(&mut self, dir: usize, name: &str, is_dir: bool, size: u64, first: u32) -> Vec<u8> {
        let (short, case, long) = short_name(name, &self.nodes[dir].short_names);
        self.nodes[dir].short_names.insert(short);
        let mut out = Vec::new();
        if long {
            let units: Vec<u16> = name.encode_utf16().collect();
            let sum = short_checksum(&short);
            let pieces: Vec<&[u16]> = units.chunks(13).collect();
            for (i, p) in pieces.iter().enumerate().rev() {
                let mut e = [0u8; SLOT];
                e[0] = i as u8 + 1;
                if i + 1 == pieces.len() {
                    e[0] |= 0x40;
                }
                e[11] = 0x0F;
                e[13] = sum;
                for k in 0..13 {
                    let unit = match k.cmp(&p.len()) {
                        std::cmp::Ordering::Less => p[k],
                        std::cmp::Ordering::Equal => 0,
                        std::cmp::Ordering::Greater => 0xFFFF,
                    };
                    let at = match k {
                        0..=4 => 1 + k * 2,
                        5..=10 => 14 + (k - 5) * 2,
                        _ => 28 + (k - 11) * 2,
                    };
                    e[at..at + 2].copy_from_slice(&unit.to_le_bytes());
                }
                out.extend_from_slice(&e);
            }
        }
        let mut e = [0u8; SLOT];
        let attr = if is_dir { 0x10 } else { 0x20 };
        self.fill_short(&mut e, &short, case, attr, first, size as u32);
        out.extend_from_slice(&e);
        out
    }

    fn exfat_set(
        &self,
        name: &str,
        is_dir: bool,
        size: u64,
        first: u32,
        no_fat_chain: bool,
    ) -> Vec<u8> {
        let units: Vec<u16> = name.encode_utf16().collect();
        let names = units.len().div_ceil(15);
        let mut v = vec![0u8; SLOT * (2 + names)];
        v[0] = 0x85;
        v[1] = 1 + names as u8;
        v[4] = if is_dir { 0x10 } else { 0x20 };
        let stamp = (u32::from(self.date) << 16) | u32::from(self.time);
        for at in [8, 12, 16] {
            v[at..at + 4].copy_from_slice(&stamp.to_le_bytes());
        }
        v[20] = 150; // criado 1,5 s depois do segundo par
        // UTC-3, em passos de 15 minutos
        v[22..25].fill(0x80 | (-12i8 as u8 & 0x7F));
        v[32] = 0xC0;
        v[33] = match (first, no_fat_chain) {
            (0, _) => 1,
            (_, true) => 3,
            (_, false) => 1,
        };
        v[35] = units.len() as u8;
        v[36..38].copy_from_slice(&name_hash(&units).to_le_bytes());
        v[40..48].copy_from_slice(&size.to_le_bytes());
        v[52..56].copy_from_slice(&first.to_le_bytes());
        v[56..64].copy_from_slice(&size.to_le_bytes());
        for (i, part) in units.chunks(15).enumerate() {
            let at = SLOT * (2 + i);
            v[at] = 0xC1;
            for (k, u) in part.iter().enumerate() {
                v[at + 2 + k * 2..at + 4 + k * 2].copy_from_slice(&u.to_le_bytes());
            }
        }
        let sum = set_checksum(&v);
        v[2..4].copy_from_slice(&sum.to_le_bytes());
        v
    }

    fn remove(&mut self, node: usize, zero_high: bool) {
        assert!(node != 0, "a raiz não pode ser apagada");
        if self.nodes[node].deleted {
            return;
        }
        if self.nodes[node].is_dir {
            for child in 1..self.nodes.len() {
                if child != node && self.nodes[child].parent == node {
                    self.remove(child, zero_high);
                }
            }
        }
        self.nodes[node].deleted = true;
        let slots = self.nodes[node].slots.clone();
        let exfat = self.kind == FatKind::ExFat;
        for &s in &slots {
            let first = if exfat {
                self.disk.read_vec(s, 1)[0] & 0x7F
            } else {
                0xE5
            };
            self.disk.write(s, &[first]);
        }
        if zero_high {
            self.disk.write(slots[slots.len() - 1] + 20, &[0, 0]);
        }
        let clusters = self.nodes[node].clusters.clone();
        self.mark(&clusters, false);
        if !exfat {
            for c in clusters {
                self.write_link_raw(c, 0);
            }
        }
    }
}

/// Trechos contíguos `(primeiro, quantidade)`.
fn runs_of(clusters: &[u32]) -> Vec<(u32, u32)> {
    let mut out: Vec<(u32, u32)> = Vec::new();
    for &c in clusters {
        match out.last_mut() {
            Some((f, n)) if *f + *n == c => *n += 1,
            _ => out.push((c, 1)),
        }
    }
    out
}

/// Nome curto no estilo do Windows: `(nome, bits de minúsculas, precisa de nome longo)`.
fn short_name(name: &str, taken: &HashSet<[u8; 11]>) -> ([u8; 11], u8, bool) {
    let legal = |c: char| {
        oem_byte(c).is_some_and(|b| b > b' ' && b != 0x7F && !b"\"*+,./:;<=>?[\\]|".contains(&b))
    };
    let (base, ext) = match name.rsplit_once('.') {
        Some((b, e)) if !b.is_empty() => (b, e),
        _ => (name, ""),
    };
    let pack = |base: &str, ext: &str| {
        let mut out = [b' '; 11];
        for (d, c) in out.iter_mut().zip(base.chars()) {
            *d = oem_byte(c).unwrap_or(b'_');
        }
        for (d, c) in out[8..].iter_mut().zip(ext.chars()) {
            *d = oem_byte(c).unwrap_or(b'_');
        }
        out
    };
    let upper = |s: &str| s.chars().flat_map(char::to_uppercase).collect::<String>();
    let all_upper = |s: &str| s == upper(s);
    // só letras ASCII minúsculas cabem nos bits de caixa
    let all_lower = |s: &str| s.is_ascii() && s == s.to_ascii_lowercase();
    let fits = base.chars().count() <= 8
        && ext.chars().count() <= 3
        && base.chars().chain(ext.chars()).all(legal)
        && (all_upper(base) || all_lower(base))
        && (all_upper(ext) || all_lower(ext));
    if fits {
        let packed = pack(&upper(base), &upper(ext));
        if !taken.contains(&packed) {
            let case =
                if all_upper(base) { 0 } else { 0x08 } | if all_upper(ext) { 0 } else { 0x10 };
            return (packed, case, false);
        }
    }
    let clean = |s: &str| -> String {
        s.chars()
            .filter(|c| !matches!(c, ' ' | '.'))
            .flat_map(char::to_uppercase)
            .map(|c| if legal(c) { c } else { '_' })
            .collect()
    };
    let (base, ext) = (clean(base), clean(ext));
    for n in 1..1_000_000u32 {
        let tail = format!("~{n}");
        let stem: String = base.chars().take((8 - tail.len()).min(6)).collect();
        let packed = pack(&format!("{stem}{tail}"), &ext);
        if !taken.contains(&packed) {
            return (packed, 0, true);
        }
    }
    panic!("sem nomes curtos disponíveis");
}

/// Maiúscula segundo a tabela gravada no volume: ASCII e Latin-1.
fn upcase(u: u16) -> u16 {
    match u {
        0x61..=0x7A | 0xE0..=0xF6 | 0xF8..=0xFE => u - 0x20,
        _ => u,
    }
}

fn name_hash(units: &[u16]) -> u16 {
    units
        .iter()
        .flat_map(|&u| upcase(u).to_le_bytes())
        .fold(0u16, |h, b| h.rotate_right(1).wrapping_add(u16::from(b)))
}

/// Tabela de maiúsculas comprimida: 256 entradas explícitas e o resto como identidade.
fn upcase_table() -> Vec<u8> {
    let mut v: Vec<u8> = (0..256u16).flat_map(|u| upcase(u).to_le_bytes()).collect();
    v.extend_from_slice(&0xFFFFu16.to_le_bytes());
    v.extend_from_slice(&(0u16.wrapping_sub(256)).to_le_bytes());
    v
}
