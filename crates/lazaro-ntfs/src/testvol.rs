//! Volume NTFS sintético em memória, para testar o motor de ponta a ponta sem tocar disco.
//!
//! Layout: clusters de 4 KiB, registros de 1 KiB, boot no LCN 0, `$MFTMirr` no 2,
//! `$Bitmap` no 3 e `$MFT` (64 registros) a partir do LCN 4.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

use lazaro_core::{FileRef, FileTime, MemSource};

use crate::attr::{
    AT_ATTRIBUTE_LIST, AT_DATA, AT_END, AT_FILE_NAME, AT_INDEX_ALLOCATION, AT_STANDARD_INFORMATION,
};
use crate::record::{FLAG_DIRECTORY, FLAG_IN_USE};
use crate::runlist;

pub const CS: usize = 4096;
pub const RS: usize = 1024;
pub const MIRR_LCN: u64 = 2;
pub const BITMAP_LCN: u64 = 3;
pub const MFT_LCN: u64 = 4;
pub const MFT_RECORDS: u64 = 64;
pub const MFT_CLUSTERS: u64 = MFT_RECORDS * RS as u64 / CS as u64;

pub fn root() -> FileRef {
    FileRef { record: 5, seq: 5 }
}

pub fn when() -> FileTime {
    FileTime::from_ymd(2026, 12, 1).unwrap()
}

fn align8(v: usize) -> usize {
    (v + 7) & !7
}

fn utf16(s: &str) -> Vec<u8> {
    s.encode_utf16().flat_map(|u| u.to_le_bytes()).collect()
}

/// Valor de um `$FILE_NAME` (registro ou entrada de índice).
pub fn file_name_bytes(parent: FileRef, name: &str, size: u64, ns: u8) -> Vec<u8> {
    let n = utf16(name);
    let mut v = vec![0u8; 0x42 + n.len()];
    v[0..8].copy_from_slice(&parent.to_raw().to_le_bytes());
    for i in 0..4 {
        v[8 + i * 8..16 + i * 8].copy_from_slice(&when().0.to_le_bytes());
    }
    v[0x28..0x30].copy_from_slice(&size.to_le_bytes());
    v[0x30..0x38].copy_from_slice(&size.to_le_bytes());
    v[0x40] = (n.len() / 2) as u8;
    v[0x41] = ns;
    v[0x42..].copy_from_slice(&n);
    v
}

/// Conteúdo determinístico e sem zeros para um cluster.
pub fn pattern(lcn: u64) -> Vec<u8> {
    (0..CS)
        .map(|i| ((lcn as usize * 31 + i) % 251 + 1) as u8)
        .collect()
}

#[derive(Clone)]
pub struct RecordBuilder {
    pub no: u64,
    seq: u16,
    flags: u16,
    base: FileRef,
    attrs: Vec<Vec<u8>>,
}

impl RecordBuilder {
    pub fn new(no: u64, seq: u16, flags: u16) -> Self {
        RecordBuilder {
            no,
            seq,
            flags,
            base: FileRef::default(),
            attrs: Vec::new(),
        }
    }

    pub fn base(mut self, b: FileRef) -> Self {
        self.base = b;
        self
    }

    pub fn attr_resident(mut self, type_code: u32, name: &str, flags: u16, value: &[u8]) -> Self {
        let n = utf16(name);
        let value_off = align8(0x18 + n.len());
        let len = align8(value_off + value.len());
        let mut a = vec![0u8; len];
        a[0..4].copy_from_slice(&type_code.to_le_bytes());
        a[4..8].copy_from_slice(&(len as u32).to_le_bytes());
        a[9] = (n.len() / 2) as u8;
        a[0x0A..0x0C].copy_from_slice(&0x18u16.to_le_bytes());
        a[0x0C..0x0E].copy_from_slice(&flags.to_le_bytes());
        a[0x0E..0x10].copy_from_slice(&(self.attrs.len() as u16).to_le_bytes());
        a[0x10..0x14].copy_from_slice(&(value.len() as u32).to_le_bytes());
        a[0x14..0x16].copy_from_slice(&(value_off as u16).to_le_bytes());
        a[0x18..0x18 + n.len()].copy_from_slice(&n);
        a[value_off..value_off + value.len()].copy_from_slice(value);
        self.attrs.push(a);
        self
    }

    #[allow(clippy::too_many_arguments)]
    pub fn attr_nonresident(
        mut self,
        type_code: u32,
        name: &str,
        flags: u16,
        start_vcn: u64,
        last_vcn: u64,
        runs: &[(Option<u64>, u64)],
        cu: u8,
        sizes: (u64, u64, u64),
    ) -> Self {
        let n = utf16(name);
        let hdr = if cu > 0 { 0x48 } else { 0x40 };
        let rl_off = align8(hdr + n.len());
        let rl = runlist::encode(runs);
        let len = align8(rl_off + rl.len());
        let mut a = vec![0u8; len];
        a[0..4].copy_from_slice(&type_code.to_le_bytes());
        a[4..8].copy_from_slice(&(len as u32).to_le_bytes());
        a[8] = 1;
        a[9] = (n.len() / 2) as u8;
        a[0x0A..0x0C].copy_from_slice(&(hdr as u16).to_le_bytes());
        a[0x0C..0x0E].copy_from_slice(&flags.to_le_bytes());
        a[0x0E..0x10].copy_from_slice(&(self.attrs.len() as u16).to_le_bytes());
        a[0x10..0x18].copy_from_slice(&start_vcn.to_le_bytes());
        a[0x18..0x20].copy_from_slice(&last_vcn.to_le_bytes());
        a[0x20..0x22].copy_from_slice(&(rl_off as u16).to_le_bytes());
        a[0x22] = cu;
        a[0x28..0x30].copy_from_slice(&sizes.0.to_le_bytes());
        a[0x30..0x38].copy_from_slice(&sizes.1.to_le_bytes());
        a[0x38..0x40].copy_from_slice(&sizes.2.to_le_bytes());
        a[hdr..hdr + n.len()].copy_from_slice(&n);
        a[rl_off..rl_off + rl.len()].copy_from_slice(&rl);
        self.attrs.push(a);
        self
    }

    pub fn std_info(self, t: FileTime) -> Self {
        let mut v = vec![0u8; 72];
        for i in 0..4 {
            v[i * 8..i * 8 + 8].copy_from_slice(&t.0.to_le_bytes());
        }
        v[32..36].copy_from_slice(&0x20u32.to_le_bytes());
        self.attr_resident(AT_STANDARD_INFORMATION, "", 0, &v)
    }

    pub fn file_name_ns(self, parent: FileRef, name: &str, size: u64, ns: u8) -> Self {
        let v = file_name_bytes(parent, name, size, ns);
        self.attr_resident(AT_FILE_NAME, "", 0, &v)
    }

    pub fn file_name(self, parent: FileRef, name: &str) -> Self {
        self.file_name_ns(parent, name, 0, 1)
    }

    pub fn resident_data(self, data: &[u8]) -> Self {
        self.attr_resident(AT_DATA, "", 0, data)
    }

    /// Índice `$I30` não residente da pasta em `clusters` a partir de `lcn`.
    pub fn index_alloc(self, lcn: u64, clusters: u64) -> Self {
        let n = clusters * CS as u64;
        self.attr_nonresident(
            AT_INDEX_ALLOCATION,
            "$I30",
            0,
            0,
            clusters - 1,
            &[(Some(lcn), clusters)],
            0,
            (n, n, n),
        )
    }

    /// `$DATA` não residente completo (VCN 0 até o fim), `init = real`.
    pub fn data_runs(self, runs: &[(Option<u64>, u64)], real: u64) -> Self {
        let clusters: u64 = runs.iter().map(|r| r.1).sum();
        let alloc = clusters * CS as u64;
        self.attr_nonresident(
            AT_DATA,
            "",
            0,
            0,
            clusters - 1,
            runs,
            0,
            (alloc, real, real),
        )
    }

    pub fn attr_list(self, entries: &[(u32, u64, FileRef)]) -> Self {
        let mut v = Vec::new();
        for (i, &(t, vcn, r)) in entries.iter().enumerate() {
            let mut e = vec![0u8; 0x20];
            e[0..4].copy_from_slice(&t.to_le_bytes());
            e[4..6].copy_from_slice(&0x20u16.to_le_bytes());
            e[7] = 0x1A;
            e[8..16].copy_from_slice(&vcn.to_le_bytes());
            e[0x10..0x18].copy_from_slice(&r.to_raw().to_le_bytes());
            e[0x18..0x1A].copy_from_slice(&(i as u16).to_le_bytes());
            v.extend_from_slice(&e);
        }
        self.attr_resident(AT_ATTRIBUTE_LIST, "", 0, &v)
    }

    fn usa_count(size: usize) -> usize {
        size / 512 + 1
    }

    /// Registro com o update sequence array preenchido, mas sem proteger os blocos
    /// (é o que fica na memória depois de aplicar os fixups).
    pub fn build_unprotected(&self, size: usize) -> Vec<u8> {
        let mut b = vec![0u8; size];
        let cnt = Self::usa_count(size);
        b[0..4].copy_from_slice(b"FILE");
        b[4..6].copy_from_slice(&0x30u16.to_le_bytes());
        b[6..8].copy_from_slice(&(cnt as u16).to_le_bytes());
        b[8..16].copy_from_slice(&(self.no * 100 + 7).to_le_bytes());
        b[0x10..0x12].copy_from_slice(&self.seq.to_le_bytes());
        b[0x12..0x14].copy_from_slice(&1u16.to_le_bytes());
        let first = align8(0x30 + 2 * cnt);
        b[0x14..0x16].copy_from_slice(&(first as u16).to_le_bytes());
        b[0x16..0x18].copy_from_slice(&self.flags.to_le_bytes());
        b[0x1C..0x20].copy_from_slice(&(size as u32).to_le_bytes());
        b[0x20..0x28].copy_from_slice(&self.base.to_raw().to_le_bytes());
        b[0x28..0x2A].copy_from_slice(&(self.attrs.len() as u16).to_le_bytes());
        b[0x2C..0x30].copy_from_slice(&(self.no as u32).to_le_bytes());
        let mut off = first;
        for a in &self.attrs {
            assert!(
                off + a.len() + 8 <= size,
                "atributos não cabem no registro de teste"
            );
            b[off..off + a.len()].copy_from_slice(a);
            off += a.len();
        }
        b[off..off + 4].copy_from_slice(&AT_END.to_le_bytes());
        off += 8;
        b[0x18..0x1C].copy_from_slice(&(off as u32).to_le_bytes());
        let usn = (self.no as u16).wrapping_mul(7).wrapping_add(3) | 1;
        b[0x30..0x32].copy_from_slice(&usn.to_le_bytes());
        for i in 1..cnt {
            let pos = i * 512 - 2;
            let orig = [b[pos], b[pos + 1]];
            b[0x30 + 2 * i..0x32 + 2 * i].copy_from_slice(&orig);
        }
        b
    }

    pub fn build(&self, size: usize) -> Vec<u8> {
        let mut b = self.build_unprotected(size);
        let usn = [b[0x30], b[0x31]];
        for i in 1..Self::usa_count(size) {
            let pos = i * 512 - 2;
            b[pos..pos + 2].copy_from_slice(&usn);
        }
        b
    }
}

pub struct VolBuilder {
    pub total_clusters: u64,
    data: Vec<u8>,
    bitmap: Vec<u8>,
    records: Vec<Option<RecordBuilder>>,
    corrupt_primary: bool,
}

impl VolBuilder {
    pub fn new(total_clusters: u64) -> Self {
        let mut v = VolBuilder {
            total_clusters,
            data: vec![0u8; total_clusters as usize * CS],
            bitmap: vec![0u8; total_clusters.div_ceil(8) as usize],
            records: vec![None; MFT_RECORDS as usize],
            corrupt_primary: false,
        };
        v.alloc(0, MFT_LCN + MFT_CLUSTERS);
        let bitmap_len = v.bitmap.len() as u64;
        v.put(
            RecordBuilder::new(0, 1, FLAG_IN_USE)
                .std_info(when())
                .file_name(root(), "$MFT")
                .data_runs(&[(Some(MFT_LCN), MFT_CLUSTERS)], MFT_RECORDS * RS as u64),
        );
        v.put(
            RecordBuilder::new(5, 5, FLAG_IN_USE | FLAG_DIRECTORY)
                .std_info(when())
                .file_name(root(), "."),
        );
        v.put(
            RecordBuilder::new(6, 6, FLAG_IN_USE)
                .std_info(when())
                .file_name(root(), "$Bitmap")
                .data_runs(&[(Some(BITMAP_LCN), 1)], bitmap_len),
        );
        v
    }

    pub fn put(&mut self, rb: RecordBuilder) {
        let no = rb.no as usize;
        self.records[no] = Some(rb);
    }

    pub fn write(&mut self, lcn: u64, bytes: &[u8]) {
        let off = lcn as usize * CS;
        self.data[off..off + bytes.len()].copy_from_slice(bytes);
    }

    /// Escreve o padrão determinístico em `len` clusters a partir de `lcn`.
    pub fn fill(&mut self, lcn: u64, len: u64) {
        for l in lcn..lcn + len {
            let p = pattern(l);
            self.write(l, &p);
        }
    }

    pub fn alloc(&mut self, lcn: u64, len: u64) {
        for l in lcn..lcn + len {
            self.bitmap[(l / 8) as usize] |= 1 << (l % 8);
        }
    }

    pub fn corrupt_primary_record0(&mut self) {
        self.corrupt_primary = true;
    }

    pub fn bitmap_bytes(&self) -> Vec<u8> {
        self.bitmap.clone()
    }

    fn boot(&self) -> Vec<u8> {
        let mut b = vec![0u8; 512];
        b[0..3].copy_from_slice(&[0xEB, 0x52, 0x90]);
        b[3..11].copy_from_slice(b"NTFS    ");
        b[0x0B..0x0D].copy_from_slice(&512u16.to_le_bytes());
        b[0x0D] = (CS / 512) as u8;
        b[0x28..0x30].copy_from_slice(&(self.total_clusters * (CS as u64 / 512)).to_le_bytes());
        b[0x30..0x38].copy_from_slice(&MFT_LCN.to_le_bytes());
        b[0x38..0x40].copy_from_slice(&MIRR_LCN.to_le_bytes());
        b[0x40] = 0xF6;
        b[0x44] = 1;
        b[0x48..0x50].copy_from_slice(&0xABCD_EF01u64.to_le_bytes());
        b[0x1FE] = 0x55;
        b[0x1FF] = 0xAA;
        b
    }

    pub fn finish(self) -> MemSource {
        MemSource::new(self.into_bytes(), 512, "volume sintético")
    }

    /// Bytes do volume (para gravar como imagem em testes de ponta a ponta).
    pub fn into_bytes(mut self) -> Vec<u8> {
        let boot = self.boot();
        self.write(0, &boot);
        let bm = self.bitmap.clone();
        self.write(BITMAP_LCN, &bm);
        let records = std::mem::take(&mut self.records);
        for (no, r) in records.iter().enumerate() {
            if let Some(r) = r {
                let raw = r.build(RS);
                let off = MFT_LCN as usize * CS + no * RS;
                self.data[off..off + RS].copy_from_slice(&raw);
                if no < 4 {
                    let moff = MIRR_LCN as usize * CS + no * RS;
                    self.data[moff..moff + RS].copy_from_slice(&raw);
                }
            }
        }
        if self.corrupt_primary {
            let off = MFT_LCN as usize * CS;
            self.data[off..off + 4].copy_from_slice(b"XXXX");
        }
        self.data
    }
}

#[cfg(test)]
mod cenarios {
    use super::*;
    use crate::attr::ATTR_FLAG_COMPRESSED;
    use crate::scan::{AllocState, BitmapSource, Catalog, DataStream, PathState};
    use crate::volume::{Ntfs, StreamReport};
    use crate::{NtfsError, Origin, ScanOptions};

    const DELETED: u16 = 0;

    fn read_all(ntfs: &Ntfs, s: &DataStream) -> (Vec<u8>, StreamReport) {
        let mut out = Vec::new();
        let rep = ntfs
            .read_stream(s, &mut |c| {
                out.extend_from_slice(c);
                Ok(())
            })
            .unwrap();
        (out, rep)
    }

    fn volume() -> VolBuilder {
        let mut v = VolBuilder::new(2048);
        let recycle = FileRef { record: 20, seq: 1 };
        let sid = FileRef { record: 21, seq: 1 };
        let docs = FileRef { record: 22, seq: 2 };

        // pastas vivas
        v.put(
            RecordBuilder::new(20, 1, FLAG_IN_USE | FLAG_DIRECTORY)
                .file_name(root(), "$Recycle.Bin"),
        );
        v.put(
            RecordBuilder::new(21, 1, FLAG_IN_USE | FLAG_DIRECTORY)
                .file_name(recycle, "S-1-5-21-1"),
        );
        v.put(RecordBuilder::new(22, 2, FLAG_IN_USE | FLAG_DIRECTORY).file_name(root(), "Docs"));
        // pasta viva que reutilizou o registro 50 (sequência 7)
        v.put(RecordBuilder::new(50, 7, FLAG_IN_USE | FLAG_DIRECTORY).file_name(root(), "Outra"));

        // 30: apagado, clusters livres
        v.fill(100, 3);
        v.put(
            RecordBuilder::new(30, 2, DELETED)
                .std_info(when())
                .file_name(root(), "foto.jpg")
                .data_runs(&[(Some(100), 3)], 3 * CS as u64 - 500),
        );
        // 31: apagado residente, em pasta viva
        v.put(
            RecordBuilder::new(31, 2, DELETED)
                .std_info(when())
                .file_name(docs, "nota.txt")
                .resident_data("olá mundo".as_bytes()),
        );
        // 32: sobrescrito pelo vivo 40
        v.fill(200, 2);
        v.alloc(200, 2);
        v.put(
            RecordBuilder::new(32, 2, DELETED)
                .file_name(root(), "velho.bin")
                .data_runs(&[(Some(200), 2)], 2 * CS as u64),
        );
        v.put(
            RecordBuilder::new(40, 1, FLAG_IN_USE)
                .file_name(root(), "novo.bin")
                .data_runs(&[(Some(200), 2)], 2 * CS as u64),
        );
        // 33: metade sobrescrita pelo vivo 41
        v.fill(300, 4);
        v.alloc(302, 2);
        v.put(
            RecordBuilder::new(33, 2, DELETED)
                .file_name(root(), "meio.bin")
                .data_runs(&[(Some(300), 4)], 4 * CS as u64),
        );
        v.put(
            RecordBuilder::new(41, 1, FLAG_IN_USE)
                .file_name(root(), "x.bin")
                .data_runs(&[(Some(302), 2)], 2 * CS as u64),
        );
        // 34: órfão (a pasta 50#3 virou outra pasta, sequência 7)
        v.put(
            RecordBuilder::new(34, 2, DELETED)
                .file_name(FileRef { record: 50, seq: 3 }, "perdido.txt")
                .resident_data(b"abc"),
        );
        // 35: pasta apagada (sequência incrementada para 4); 36: arquivo dentro dela
        v.put(RecordBuilder::new(35, 4, FLAG_DIRECTORY).file_name(root(), "Fotos"));
        v.fill(350, 1);
        v.put(
            RecordBuilder::new(36, 2, DELETED)
                .file_name(FileRef { record: 35, seq: 3 }, "praia.png")
                .data_runs(&[(Some(350), 1)], 1000),
        );
        // 37: clusters livres mas zerados (TRIM)
        v.put(
            RecordBuilder::new(37, 2, DELETED)
                .file_name(root(), "zerado.mp4")
                .data_runs(&[(Some(400), 2)], 2 * CS as u64),
        );
        // 38: fragmentado com deslocamentos negativos e positivos
        v.fill(450, 1);
        v.fill(500, 2);
        v.fill(600, 2);
        v.put(
            RecordBuilder::new(38, 2, DELETED)
                .file_name(root(), "frag.zip")
                .data_runs(
                    &[(Some(500), 2), (Some(450), 1), (Some(600), 2)],
                    5 * CS as u64,
                ),
        );
        // 39: esparso + init_size menor que o tamanho
        v.fill(700, 2);
        v.put(
            RecordBuilder::new(39, 2, DELETED)
                .file_name(root(), "esparso.vhd")
                .attr_nonresident(
                    AT_DATA,
                    "",
                    crate::attr::ATTR_FLAG_SPARSE,
                    0,
                    3,
                    &[(Some(700), 1), (None, 2), (Some(701), 1)],
                    0,
                    (4 * CS as u64, 4 * CS as u64 - 100, 2 * CS as u64 + 10),
                ),
        );
        // 42 + 43: $DATA dividido via $ATTRIBUTE_LIST
        v.fill(750, 2);
        v.fill(800, 2);
        let real42 = 4 * CS as u64 - 7;
        v.put(
            RecordBuilder::new(42, 3, DELETED)
                .file_name(root(), "grande.dat")
                .attr_list(&[
                    (AT_FILE_NAME, 0, FileRef { record: 42, seq: 2 }),
                    (AT_DATA, 0, FileRef { record: 42, seq: 2 }),
                    (AT_DATA, 2, FileRef { record: 43, seq: 1 }),
                ])
                .attr_nonresident(
                    AT_DATA,
                    "",
                    0,
                    0,
                    1,
                    &[(Some(750), 2)],
                    0,
                    (4 * CS as u64, real42, real42),
                ),
        );
        v.put(
            RecordBuilder::new(43, 2, DELETED)
                .base(FileRef { record: 42, seq: 2 })
                .attr_nonresident(AT_DATA, "", 0, 2, 3, &[(Some(800), 2)], 0, (0, 0, 0)),
        );
        // 44: comprimido (LZNT1), unidade de 16 clusters com 1 cluster físico
        let mut lz = vec![];
        let chunk = [0x08, b'a', b'b', b'c', 0x06, 0x20];
        lz.extend_from_slice(&(0xB000u16 | (chunk.len() as u16 - 1)).to_le_bytes());
        lz.extend_from_slice(&chunk);
        v.write(900, &lz);
        v.put(
            RecordBuilder::new(44, 2, DELETED)
                .file_name(root(), "comprimido.txt")
                .attr_nonresident(
                    AT_DATA,
                    "",
                    ATTR_FLAG_COMPRESSED,
                    0,
                    15,
                    &[(Some(900), 1), (None, 15)],
                    4,
                    (16 * CS as u64, 12, 12),
                ),
        );
        // 45 + 46: Lixeira esvaziada
        let info = crate::recycle::build_v2(r"C:\Users\u\Pictures\ferias.jpg", 4096, when());
        v.put(
            RecordBuilder::new(45, 2, DELETED)
                .file_name(sid, "$IAB12CD.jpg")
                .resident_data(&info),
        );
        v.fill(950, 1);
        v.put(
            RecordBuilder::new(46, 2, DELETED)
                .file_name(sid, "$RAB12CD.jpg")
                .data_runs(&[(Some(950), 1)], CS as u64),
        );
        // 47: nome DOS + nome longo
        v.put(
            RecordBuilder::new(47, 2, DELETED)
                .file_name_ns(root(), "LONGFI~1.TXT", 0, 2)
                .file_name_ns(root(), "nome longo.txt", 0, 1)
                .resident_data(b"x"),
        );
        // 48: fluxo principal + fluxo alternativo
        v.put(
            RecordBuilder::new(48, 2, DELETED)
                .file_name(root(), "baixado.exe")
                .attr_resident(AT_DATA, "Zone.Identifier", 0, b"[ZoneTransfer]")
                .resident_data(b"MZ"),
        );
        v
    }

    #[test]
    fn catalogo_completo() {
        let src = volume().finish();
        let ntfs = Ntfs::open(&src).unwrap();
        assert!(!ntfs.used_mirror);
        let mut calls = 0;
        let cat = Catalog::build(&ntfs, None, &mut |_, _| calls += 1).unwrap();
        assert!(calls >= 1);
        assert_eq!(cat.bitmap_source, BitmapSource::Volume);
        assert_eq!(cat.stats.records, MFT_RECORDS);
        assert_eq!(cat.stats.in_use, 9);
        assert_eq!(cat.stats.deleted_dirs, 1);
        assert_eq!(cat.stats.extensions, 1);
        assert!(
            cat.get(40).is_none(),
            "arquivos vivos não entram no catálogo"
        );
        assert!(
            cat.get(43).is_none(),
            "registro de extensão não é um arquivo"
        );

        // 30: livre e íntegro
        let f = cat.get(30).unwrap();
        assert_eq!(f.full_path(), r"\foto.jpg");
        assert_eq!(f.path_state, PathState::Live);
        assert_eq!(f.alloc.state, AllocState::Free);
        assert_eq!(f.extension(), "jpg");
        assert_eq!(f.modified(), when());
        let (data, rep) = read_all(&ntfs, f.main_stream().unwrap());
        let mut expect = [pattern(100), pattern(101), pattern(102)].concat();
        expect.truncate(3 * CS - 500);
        assert_eq!(data, expect);
        assert_eq!(rep.bytes_out, expect.len() as u64);

        // 31: residente em pasta viva
        let f = cat.get(31).unwrap();
        assert_eq!(f.full_path(), r"\Docs\nota.txt");
        assert_eq!(f.alloc.state, AllocState::Resident);
        assert_eq!(
            read_all(&ntfs, f.main_stream().unwrap()).0,
            "olá mundo".as_bytes()
        );

        // 32: sobrescrito pelo 40
        let f = cat.get(32).unwrap();
        assert_eq!(f.alloc.state, AllocState::Overwritten);
        assert_eq!(f.alloc.owned, 2);
        let rs = cat.run_states(f.main_stream().unwrap());
        assert_eq!(rs[0].owned[0].owner, 40);

        // 33: metade
        assert_eq!(cat.get(33).unwrap().alloc.state, AllocState::Partial(50));

        // 34: órfão
        let f = cat.get(34).unwrap();
        assert_eq!(f.path_state, PathState::Orphan);
        assert_eq!(f.full_path(), r"<?>\perdido.txt");

        // 35/36: pasta apagada
        assert!(cat.get(35).unwrap().is_dir);
        let f = cat.get(36).unwrap();
        assert_eq!(f.full_path(), r"\Fotos\praia.png");
        assert_eq!(f.path_state, PathState::ViaDeleted);

        // 38: fragmentado
        let f = cat.get(38).unwrap();
        assert_eq!(f.alloc.state, AllocState::Free);
        let expect = [
            pattern(500),
            pattern(501),
            pattern(450),
            pattern(600),
            pattern(601),
        ]
        .concat();
        assert_eq!(read_all(&ntfs, f.main_stream().unwrap()).0, expect);

        // 39: esparso e além do init_size
        let f = cat.get(39).unwrap();
        let (data, rep) = read_all(&ntfs, f.main_stream().unwrap());
        assert_eq!(data.len(), 4 * CS - 100);
        assert_eq!(&data[..CS], &pattern(700)[..]);
        assert!(
            data[CS..].iter().all(|&b| b == 0),
            "esparso e além do init_size devem ser zeros"
        );
        assert_eq!(
            rep.sparse_bytes,
            CS as u64 + 10,
            "só a parte inicializada é lida"
        );
        assert_eq!(f.alloc.sparse, 2);

        // 42: $ATTRIBUTE_LIST
        let f = cat.get(42).unwrap();
        assert!(!f.ext_missing);
        let s = f.main_stream().unwrap();
        assert!(s.runlist_complete());
        assert_eq!(s.runs().len(), 2);
        let mut expect = [pattern(750), pattern(751), pattern(800), pattern(801)].concat();
        expect.truncate(4 * CS - 7);
        assert_eq!(read_all(&ntfs, s).0, expect);

        // 44: LZNT1
        let f = cat.get(44).unwrap();
        let (data, rep) = read_all(&ntfs, f.main_stream().unwrap());
        assert_eq!(data, b"abcabcabcabc");
        assert_eq!(rep.decompress_errors, 0);

        // 45/46: Lixeira
        let f = cat.get(46).unwrap();
        assert_eq!(
            f.recycle.as_ref().unwrap().original_path,
            r"C:\Users\u\Pictures\ferias.jpg"
        );
        assert_eq!(f.recycle.as_ref().unwrap().deleted_at, when());
        assert!(cat.get(45).unwrap().recycle.is_some());

        // 47 e 48
        assert_eq!(cat.get(47).unwrap().name(), "nome longo.txt");
        assert_eq!(cat.get(47).unwrap().names.len(), 2);
        let f = cat.get(48).unwrap();
        assert_eq!(f.streams.len(), 2);
        assert_eq!(f.streams[0].name, "");
        assert_eq!(f.streams[1].name, "Zone.Identifier");
    }

    #[test]
    fn bitmap_do_sistema_e_conservador() {
        let vb = volume();
        let mut sys = vb.bitmap_bytes();
        sys[(100 / 8) as usize] |= 1 << (100 % 8); // sistema diz que o cluster 100 foi realocado
        let src = vb.finish();
        let ntfs = Ntfs::open(&src).unwrap();
        let cat = Catalog::build(&ntfs, Some(&sys), &mut |_, _| {}).unwrap();
        assert_eq!(cat.bitmap_source, BitmapSource::Merged);
        let f = cat.get(30).unwrap();
        assert_eq!(f.alloc.state, AllocState::Partial(66));
        assert_eq!(f.alloc.unknown_alloc, 1);
    }

    #[test]
    fn espelho_quando_registro_0_falha() {
        let mut vb = volume();
        vb.corrupt_primary_record0();
        let src = vb.finish();
        let ntfs = Ntfs::open(&src).unwrap();
        assert!(ntfs.used_mirror);
        let cat = Catalog::build(&ntfs, None, &mut |_, _| {}).unwrap();
        assert_eq!(cat.get(30).unwrap().alloc.state, AllocState::Free);
    }

    #[test]
    fn extensao_ausente_e_sinalizada() {
        let mut vb = volume();
        // registro 43 reaproveitado por um arquivo vivo qualquer
        vb.put(
            RecordBuilder::new(43, 9, FLAG_IN_USE)
                .file_name(root(), "outro.txt")
                .resident_data(b"z"),
        );
        let src = vb.finish();
        let ntfs = Ntfs::open(&src).unwrap();
        let cat = Catalog::build(&ntfs, None, &mut |_, _| {}).unwrap();
        let f = cat.get(42).unwrap();
        assert!(f.ext_missing);
        assert!(!f.main_stream().unwrap().runlist_complete());
    }

    /// O caso do arquivo grande que "sumiu": o registro principal ficou com 0 bytes e sem
    /// lista, mas o registro de extensão ainda tem o mapa.
    #[test]
    fn arquivo_grande_com_zero_bytes_volta_pela_extensao() {
        let mut vb = volume();
        vb.fill(900, 4);
        vb.put(
            RecordBuilder::new(51, 3, DELETED)
                .std_info(when())
                .file_name_ns(root(), "filme.mp4", 4 * CS as u64, 1)
                .attr_nonresident(AT_DATA, "", 0, 0, u64::MAX, &[], 0, (0, 0, 0)),
        );
        vb.put(
            RecordBuilder::new(52, 2, DELETED)
                .base(FileRef { record: 51, seq: 2 })
                .attr_nonresident(AT_DATA, "", 0, 0, 3, &[(Some(900), 4)], 0, (0, 0, 0)),
        );
        let src = vb.finish();
        let ntfs = Ntfs::open(&src).unwrap();
        let cat = Catalog::build(&ntfs, None, &mut |_, _| {}).unwrap();
        let f = cat.get(51).unwrap();
        assert_eq!(f.alloc.state, AllocState::Free);
        assert_eq!(f.size(), 4 * CS as u64);
        let (data, _) = read_all(&ntfs, f.main_stream().unwrap());
        assert_eq!(data[..CS], pattern(900)[..]);
        assert_eq!(data[3 * CS..], pattern(903)[..]);
    }

    /// Registro principal reaproveitado por outro arquivo: o mapa vem da extensão e o nome,
    /// do índice da pasta.
    #[test]
    fn extensao_orfa_ganha_nome_pelo_indice() {
        let mut vb = volume();
        let docs = FileRef { record: 22, seq: 2 };
        vb.fill(900, 2);
        vb.alloc(950, 1);
        vb.put(
            RecordBuilder::new(22, 2, FLAG_IN_USE | FLAG_DIRECTORY)
                .file_name(root(), "Docs")
                .index_alloc(950, 1),
        );
        let old = crate::index::build_block(
            &[],
            &[
                (
                    FileRef { record: 51, seq: 2 },
                    file_name_bytes(docs, "backup.zip", 2 * CS as u64 - 7, 1),
                ),
                (
                    FileRef { record: 53, seq: 8 },
                    file_name_bytes(docs, "sumiu.iso", 2_300_000_000, 1),
                ),
                (
                    FileRef { record: 50, seq: 7 },
                    file_name_bytes(docs, "ainda existe", 0, 1),
                ),
            ],
        );
        vb.write(950, &old);
        vb.put(
            RecordBuilder::new(51, 9, FLAG_IN_USE)
                .file_name(root(), "novo.txt")
                .resident_data(b"z"),
        );
        vb.put(
            RecordBuilder::new(52, 2, DELETED)
                .base(FileRef { record: 51, seq: 2 })
                .attr_nonresident(AT_DATA, "", 0, 0, 1, &[(Some(900), 2)], 0, (0, 0, 0)),
        );
        let src = vb.finish();
        let ntfs = Ntfs::open(&src).unwrap();
        let cat = Catalog::build(&ntfs, None, &mut |_, _| {}).unwrap();
        let f = cat
            .files
            .iter()
            .find(|f| f.origin == Origin::Extension)
            .unwrap();
        assert_eq!(f.full_path(), r"\Docs\backup.zip");
        assert_eq!(f.size(), 2 * CS as u64 - 7);
        assert_eq!(f.alloc.state, AllocState::Free);
        assert_eq!(cat.traces.len(), 1);
        assert_eq!(cat.traces[0].name.name, "sumiu.iso");
        assert_eq!(cat.traces[0].name.real_size, 2_300_000_000);
        assert_eq!(cat.traces[0].dir_path, r"\Docs");
    }

    /// Como o NTFS deixa um arquivo em centenas de pedaços depois de apagado: registro com tamanho
    /// zero, auxiliares esvaziados, e na pasta o nome com o tamanho certo, mas com o cabeçalho
    /// da entrada coberto pelo marcador de fim.
    #[test]
    fn resto_do_indice_sem_cabecalho_nao_vira_outro_arquivo() {
        let docs = FileRef { record: 22, seq: 2 };
        let build = |created: FileTime| {
            let mut vb = volume();
            vb.alloc(950, 1);
            vb.put(
                RecordBuilder::new(22, 2, FLAG_IN_USE | FLAG_DIRECTORY)
                    .file_name(root(), "Docs")
                    .index_alloc(950, 1),
            );
            let gone = FileRef { record: 51, seq: 2 };
            let key = file_name_bytes(docs, "Vídeo longo.bin", 115_343_360, 1);
            let mut block = crate::index::build_block(&[], &[(gone, key)]);
            block[0x50..0x60].fill(0);
            vb.write(950, &block);
            vb.put(
                RecordBuilder::new(51, 3, DELETED)
                    .std_info(created)
                    .file_name_ns(docs, "Vídeo longo.bin", 0, 1)
                    .attr_list(&[(AT_DATA, 0, FileRef { record: 52, seq: 2 })]),
            );
            vb.put(
                RecordBuilder::new(52, 3, DELETED)
                    .base(gone)
                    .attr_nonresident(AT_DATA, "", 0, 0, u64::MAX, &[], 0, (0, 0, 0)),
            );
            vb.put(RecordBuilder::new(53, 3, DELETED).base(gone));
            let src = vb.finish();
            let ntfs = Ntfs::open(&src).unwrap();
            Catalog::build(&ntfs, None, &mut |_, _| {}).unwrap()
        };
        let cat = build(when());
        assert!(cat.traces.is_empty(), "{:?}", cat.traces);
        let f = cat.get(51).unwrap();
        assert_eq!(f.hint_size, 115_343_360);
        assert_eq!(f.alloc.state, AllocState::NameOnly);

        // criado em outra data: é outro arquivo com o mesmo nome
        let cat = build(FileTime(when().0 + 10_000_000));
        assert_eq!(cat.traces.len(), 1);
        assert_eq!(cat.get(51).unwrap().hint_size, 0);
    }

    #[test]
    fn so_o_nome_nao_conta_como_recuperavel() {
        let mut vb = volume();
        vb.put(
            RecordBuilder::new(51, 3, DELETED)
                .file_name_ns(root(), "tinha conteudo.mp4", 5000, 1)
                .attr_nonresident(AT_DATA, "", 0, 0, u64::MAX, &[], 0, (0, 0, 0)),
        );
        let src = vb.finish();
        let ntfs = Ntfs::open(&src).unwrap();
        let cat = Catalog::build(&ntfs, None, &mut |_, _| {}).unwrap();
        let f = cat.get(51).unwrap();
        assert_eq!(f.alloc.state, AllocState::NameOnly);
        assert!(!f.alloc.state.recoverable());
    }

    #[test]
    fn vivos_so_quando_pedidos_e_livres_somam() {
        let src = volume().finish();
        let ntfs = Ntfs::open(&src).unwrap();
        let only = Catalog::build(&ntfs, None, &mut |_, _| {}).unwrap();
        assert!(only.files.iter().all(|f| !f.in_use));
        let total: u64 = only.free_ranges().iter().map(|r| r.len).sum();
        assert_eq!(total, only.free_clusters() * CS as u64);
        let opts = ScanOptions {
            include_live: true,
            index_traces: true,
        };
        let all = Catalog::build_with(&ntfs, None, opts, &mut |_, _, _| {}, &|| false).unwrap();
        let live = all.get(40).unwrap();
        assert!(live.in_use);
        assert!(all.files.len() > only.files.len());
        assert!(matches!(
            Catalog::build_with(&ntfs, None, opts, &mut |_, _, _| {}, &|| true),
            Err(NtfsError::Cancelled)
        ));
    }

    #[test]
    fn boot_danificado_usa_a_copia_do_fim() {
        let mut bytes = volume().into_bytes();
        let boot = bytes[..512].to_vec();
        let end = bytes.len();
        bytes[end - 512..].copy_from_slice(&boot);
        bytes[..512].fill(0);
        let src = MemSource::new(bytes, 512, "sem boot");
        let ntfs = Ntfs::open(&src).unwrap();
        assert!(ntfs.used_backup_boot);
        let cat = Catalog::build(&ntfs, None, &mut |_, _| {}).unwrap();
        assert_eq!(cat.get(30).unwrap().alloc.state, AllocState::Free);
    }

    #[test]
    fn registro_avulso() {
        let mut raw = RecordBuilder::new(77, 4, FLAG_IN_USE)
            .std_info(when())
            .file_name(root(), "antigo.jpg")
            .data_runs(&[(Some(300), 2)], 8000)
            .build(RS);
        raw[0x2C..0x30].copy_from_slice(&77u32.to_le_bytes());
        let f = crate::scan::parse_loose(&mut raw, 2048, CS as u64).unwrap();
        assert_eq!((f.record, f.size(), f.origin), (77, 8000, Origin::Loose));
        assert!(crate::scan::parse_loose(&mut [0u8; 1024], 2048, CS as u64).is_none());
    }

    #[test]
    fn nao_ntfs_e_recusado() {
        let src = MemSource::new(vec![0u8; 1 << 20], 512, "zeros");
        assert!(Ntfs::open(&src).is_err());
    }
}
