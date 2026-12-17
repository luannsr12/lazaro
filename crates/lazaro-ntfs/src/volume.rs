//! Volume NTFS aberto sobre uma fonte de blocos: localização do `$MFT`, leitura de
//! registros e leitura de fluxos de dados.

use lazaro_core::{BlockSource, ByteRange, read_tolerant};

use crate::NtfsError;
use crate::attr::{
    AT_ATTRIBUTE_LIST, AT_DATA, AT_VOLUME_NAME, ATTR_FLAG_COMPRESSED, ATTR_FLAG_ENCRYPTED,
    AttrBody, NonResident, parse_attr_list,
};
use crate::boot::{self, BootSector};
use crate::lznt1;
use crate::record::{self, Record};
use crate::runlist::Run;
use crate::scan::{DataStream, StreamContent};

/// Trecho de um intervalo de VCNs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SegKind {
    Mapped(u64),
    Sparse,
    /// Não coberto por nenhum run (runlist incompleta).
    Missing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Segment {
    pub vcn: u64,
    pub len: u64,
    pub kind: SegKind,
}

/// Divide `[vcn, vcn + count)` conforme os runs (ordenados por VCN).
pub fn segments(runs: &[Run], vcn: u64, count: u64) -> Vec<Segment> {
    let end = vcn.saturating_add(count);
    let mut out = Vec::new();
    let mut cur = vcn;
    let start_idx = runs.partition_point(|r| r.vcn.saturating_add(r.len) <= vcn);
    for r in runs.get(start_idx..).unwrap_or(&[]) {
        if cur >= end {
            break;
        }
        let r_end = r.vcn.saturating_add(r.len);
        if r_end <= cur {
            continue;
        }
        if r.vcn > cur {
            let gap_end = r.vcn.min(end);
            out.push(Segment {
                vcn: cur,
                len: gap_end - cur,
                kind: SegKind::Missing,
            });
            cur = gap_end;
            if cur >= end {
                break;
            }
        }
        let s = cur.max(r.vcn);
        let e = r_end.min(end);
        if e > s {
            let kind = match r.lcn {
                Some(l) => SegKind::Mapped(l + (s - r.vcn)),
                None => SegKind::Sparse,
            };
            out.push(Segment {
                vcn: s,
                len: e - s,
                kind,
            });
            cur = e;
        }
    }
    if cur < end {
        out.push(Segment {
            vcn: cur,
            len: end - cur,
            kind: SegKind::Missing,
        });
    }
    out
}

/// O que aconteceu ao ler um fluxo.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StreamReport {
    pub bytes_out: u64,
    pub sparse_bytes: u64,
    pub missing_bytes: u64,
    /// Faixas físicas ilegíveis (preenchidas com zero na saída).
    pub unreadable: Vec<ByteRange>,
    /// Clusters lidos do disco que eram só zeros.
    pub zero_clusters: u64,
    /// Clusters lidos do disco com algum byte diferente de zero.
    pub data_clusters: u64,
    pub decompress_errors: u32,
    pub encrypted: bool,
}

impl StreamReport {
    fn absorb(&mut self, other: StreamReport) {
        self.sparse_bytes += other.sparse_bytes;
        self.missing_bytes += other.missing_bytes;
        self.unreadable.extend(other.unreadable);
        self.zero_clusters += other.zero_clusters;
        self.data_clusters += other.data_clusters;
        self.decompress_errors += other.decompress_errors;
    }
}

pub struct Ntfs<'a> {
    src: &'a dyn BlockSource,
    pub boot: BootSector,
    total_clusters: u64,
    mft_runs: Vec<Run>,
    mft_bytes: u64,
    /// O `$MFT` foi localizado pela cópia `$MFTMirr` (registro 0 principal ilegível).
    pub used_mirror: bool,
    /// O setor de boot principal estava danificado; foi usada a cópia do fim do volume.
    pub used_backup_boot: bool,
}

const CHUNK: usize = 1 << 20;

/// Setor de boot principal ou, se ele não servir, a cópia no último setor do volume.
fn read_boot(src: &dyn BlockSource) -> Result<(BootSector, bool), NtfsError> {
    let mut b = vec![0u8; 512];
    let first = match src.read_at(0, &mut b) {
        Ok(()) => boot::parse(&b),
        Err(e) => Err(e.into()),
    };
    let err = match first {
        Ok(boot) => return Ok((boot, false)),
        Err(e) => e,
    };
    let sector = u64::from(src.sector_size().max(512));
    for back in [sector, 512] {
        let Some(off) = src.len().checked_sub(back) else {
            continue;
        };
        if src.read_at(off, &mut b).is_ok() {
            if let Ok(boot) = boot::parse(&b) {
                return Ok((boot, true));
            }
        }
    }
    Err(err)
}

impl<'a> Ntfs<'a> {
    pub fn open(src: &'a dyn BlockSource) -> Result<Self, NtfsError> {
        let (boot, used_backup_boot) = read_boot(src)?;
        let cs = u64::from(boot.cluster_size);
        let total_clusters = boot.total_clusters().min(src.len() / cs);
        let mut ntfs = Ntfs {
            src,
            boot,
            total_clusters,
            mft_runs: Vec::new(),
            mft_bytes: 0,
            used_mirror: false,
            used_backup_boot,
        };
        let primary = ntfs.boot.mft_lcn;
        if let Err(e) = ntfs.load_mft(primary) {
            let mirror = ntfs.boot.mftmirr_lcn;
            ntfs.load_mft(mirror).map_err(|_| e)?;
            ntfs.used_mirror = true;
        }
        Ok(ntfs)
    }

    pub fn source(&self) -> &dyn BlockSource {
        self.src
    }

    pub fn cluster_size(&self) -> u64 {
        u64::from(self.boot.cluster_size)
    }

    pub fn total_clusters(&self) -> u64 {
        self.total_clusters
    }

    pub fn record_size(&self) -> u64 {
        u64::from(self.boot.record_size)
    }

    pub fn record_count(&self) -> u64 {
        self.mft_bytes / self.record_size()
    }

    fn load_mft(&mut self, lcn: u64) -> Result<(), NtfsError> {
        let rs = self.boot.record_size as usize;
        let mut buf = vec![0u8; rs];
        self.src.read_at(lcn * self.cluster_size(), &mut buf)?;
        let rec = record::parse(&mut buf, self.total_clusters)?;
        if !rec.header.in_use() {
            return Err(NtfsError::Corrupt(
                "registro 0 do $MFT não está em uso".into(),
            ));
        }
        let mut pieces: Vec<NonResident> = data_pieces(&rec);
        let first = pieces
            .iter()
            .find(|p| p.start_vcn == 0)
            .ok_or_else(|| NtfsError::Corrupt("registro 0 sem $DATA do $MFT".into()))?;
        self.mft_bytes = first.real_size;
        self.mft_runs = first.runs.clone();

        // $MFT muito fragmentado: o restante da runlist fica em registros de extensão.
        if let Some(list) = rec.attrs.iter().find(|a| a.type_code == AT_ATTRIBUTE_LIST) {
            let bytes = match &list.body {
                AttrBody::Resident(v) => v.clone(),
                AttrBody::NonResident(nr) => {
                    let mut v = vec![0u8; nr.real_size.min(1 << 20) as usize];
                    self.read_runs(&nr.runs, 0, &mut v)?;
                    v
                }
            };
            for e in parse_attr_list(&bytes) {
                if e.type_code != AT_DATA || !e.name.is_empty() || e.record.record == 0 {
                    continue;
                }
                let ext = self.read_record(e.record.record)?;
                if ext.header.base.record != 0 {
                    pieces.extend(data_pieces(&ext));
                }
            }
            pieces.sort_by_key(|p| p.start_vcn);
            pieces.dedup_by_key(|p| p.start_vcn);
            self.mft_runs = pieces.iter().flat_map(|p| p.runs.iter().copied()).collect();
        }

        let need_clusters = self.mft_bytes.div_ceil(self.cluster_size());
        let mapped: u64 = self
            .mft_runs
            .iter()
            .filter(|r| r.lcn.is_some())
            .map(|r| r.len)
            .sum();
        if self.mft_bytes < self.record_size() * 16 || mapped == 0 {
            return Err(NtfsError::Corrupt(
                "$MFT pequeno demais ou sem clusters".into(),
            ));
        }
        if mapped < need_clusters {
            // usa só a parte coberta pela runlist
            self.mft_bytes = mapped * self.cluster_size();
        }
        Ok(())
    }

    /// Lê `out.len()` bytes a partir do byte lógico `off` de um fluxo descrito por `runs`.
    /// Esparso e não mapeado viram zeros (contabilizados no relatório).
    pub fn read_runs(
        &self,
        runs: &[Run],
        off: u64,
        out: &mut [u8],
    ) -> Result<StreamReport, NtfsError> {
        let cs = self.cluster_size();
        let mut rep = StreamReport::default();
        if out.is_empty() {
            return Ok(rep);
        }
        let end = off + out.len() as u64;
        let vcn0 = off / cs;
        let vcn1 = end.div_ceil(cs);
        for seg in segments(runs, vcn0, vcn1 - vcn0) {
            let seg_start = (seg.vcn * cs).max(off);
            let seg_end = ((seg.vcn + seg.len) * cs).min(end);
            if seg_end <= seg_start {
                continue;
            }
            let dst = out
                .get_mut((seg_start - off) as usize..(seg_end - off) as usize)
                .ok_or_else(|| NtfsError::Corrupt("faixa interna inválida".into()))?;
            match seg.kind {
                SegKind::Sparse => {
                    dst.fill(0);
                    rep.sparse_bytes += dst.len() as u64;
                }
                SegKind::Missing => {
                    dst.fill(0);
                    rep.missing_bytes += dst.len() as u64;
                }
                SegKind::Mapped(lcn) => {
                    let phys = lcn * cs + (seg_start - seg.vcn * cs);
                    rep.unreadable.extend(read_tolerant(self.src, phys, dst)?);
                    for c in dst.chunks(cs as usize) {
                        if c.iter().all(|&b| b == 0) {
                            rep.zero_clusters += 1;
                        } else {
                            rep.data_clusters += 1;
                        }
                    }
                }
            }
        }
        Ok(rep)
    }

    pub fn read_record_raw(&self, n: u64) -> Result<Vec<u8>, NtfsError> {
        let rs = self.record_size();
        if n >= self.record_count() {
            return Err(NtfsError::Corrupt(format!(
                "registro {n} além do fim do $MFT"
            )));
        }
        let mut buf = vec![0u8; rs as usize];
        self.read_runs(&self.mft_runs, n * rs, &mut buf)?;
        Ok(buf)
    }

    pub fn read_record(&self, n: u64) -> Result<Record, NtfsError> {
        let mut buf = self.read_record_raw(n)?;
        record::parse(&mut buf, self.total_clusters)
    }

    /// Nome dado ao volume, guardado no registro `$Volume`. Vazio se não houver.
    pub fn label(&self) -> String {
        let Ok(rec) = self.read_record(3) else {
            return String::new();
        };
        rec.attrs
            .iter()
            .find_map(|a| match &a.body {
                AttrBody::Resident(v) if a.type_code == AT_VOLUME_NAME => {
                    Some(lazaro_core::text::utf16le_lossy(v))
                }
                _ => None,
            })
            .unwrap_or_default()
    }

    /// Lê bytes contíguos do `$MFT` (usado na varredura sequencial).
    pub fn read_mft(&self, off: u64, out: &mut [u8]) -> Result<StreamReport, NtfsError> {
        self.read_runs(&self.mft_runs, off, out)
    }

    /// Lê um fluxo inteiro, entregando pedaços ao consumidor `sink`.
    pub fn read_stream(
        &self,
        s: &DataStream,
        sink: &mut dyn FnMut(&[u8]) -> Result<(), NtfsError>,
    ) -> Result<StreamReport, NtfsError> {
        let mut rep = StreamReport {
            encrypted: s.flags & ATTR_FLAG_ENCRYPTED != 0,
            ..Default::default()
        };
        match &s.content {
            StreamContent::Resident(v) => {
                let n = (s.size as usize).min(v.len());
                let data = v.get(..n).unwrap_or(&[]);
                sink(data)?;
                rep.bytes_out = data.len() as u64;
            }
            StreamContent::NonResident { runs, .. } => {
                if s.flags & ATTR_FLAG_COMPRESSED != 0 && s.compression_unit > 0 {
                    self.read_compressed(s, runs, &mut rep, sink)?;
                } else {
                    self.read_plain(s, runs, &mut rep, sink)?;
                }
            }
        }
        Ok(rep)
    }

    fn read_plain(
        &self,
        s: &DataStream,
        runs: &[Run],
        rep: &mut StreamReport,
        sink: &mut dyn FnMut(&[u8]) -> Result<(), NtfsError>,
    ) -> Result<(), NtfsError> {
        let size = s.size;
        let init = s.init_size.min(size);
        let mut pos = 0u64;
        while pos < size {
            let n = (CHUNK as u64).min(size - pos) as usize;
            let mut buf = vec![0u8; n];
            if pos < init {
                let readable = ((init - pos) as usize).min(n);
                if let Some(part) = buf.get_mut(..readable) {
                    let r = self.read_runs(runs, pos, part)?;
                    rep.absorb(r);
                }
            }
            sink(&buf)?;
            rep.bytes_out += n as u64;
            pos += n as u64;
        }
        Ok(())
    }

    fn read_compressed(
        &self,
        s: &DataStream,
        runs: &[Run],
        rep: &mut StreamReport,
        sink: &mut dyn FnMut(&[u8]) -> Result<(), NtfsError>,
    ) -> Result<(), NtfsError> {
        let cs = self.cluster_size();
        let cu = 1u64 << s.compression_unit;
        let unit_bytes = cu * cs;
        let size = s.size;
        let init = s.init_size.min(size);
        let units = size.div_ceil(unit_bytes);
        for u in 0..units {
            let vcn0 = u * cu;
            let segs = segments(runs, vcn0, cu);
            let present: u64 = segs
                .iter()
                .filter(|g| matches!(g.kind, SegKind::Mapped(_)))
                .map(|g| g.len)
                .sum();
            let missing: u64 = segs
                .iter()
                .filter(|g| g.kind == SegKind::Missing)
                .map(|g| g.len)
                .sum();
            let mut unit = vec![0u8; unit_bytes as usize];
            if present == cu {
                let r = self.read_runs(runs, vcn0 * cs, &mut unit)?;
                rep.absorb(r);
            } else if present > 0 {
                let mut packed = vec![0u8; (present * cs) as usize];
                let r = self.read_runs(runs, vcn0 * cs, &mut packed)?;
                rep.absorb(r);
                let (out, err) = lznt1::decompress(&packed, unit_bytes as usize);
                if err.is_some() {
                    rep.decompress_errors += 1;
                }
                unit = out;
            } else if missing > 0 {
                rep.missing_bytes += missing * cs;
            } else {
                rep.sparse_bytes += unit_bytes;
            }
            let unit_start = u * unit_bytes;
            let take = unit_bytes.min(size - unit_start) as usize;
            let mut piece = unit.get(..take).unwrap_or(&[]).to_vec();
            if unit_start + take as u64 > init {
                let keep = init.saturating_sub(unit_start) as usize;
                if let Some(tail) = piece.get_mut(keep.min(take)..) {
                    tail.fill(0);
                }
            }
            sink(&piece)?;
            rep.bytes_out += piece.len() as u64;
        }
        Ok(())
    }
}

/// Partes não residentes do `$DATA` principal de um registro.
fn data_pieces(rec: &Record) -> Vec<NonResident> {
    rec.attrs
        .iter()
        .filter(|a| a.type_code == AT_DATA && a.name.is_empty())
        .filter_map(|a| match &a.body {
            AttrBody::NonResident(nr) => Some(nr.clone()),
            AttrBody::Resident(_) => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segmentos() {
        let runs = vec![
            Run {
                vcn: 0,
                lcn: Some(100),
                len: 2,
            },
            Run {
                vcn: 2,
                lcn: None,
                len: 2,
            },
            Run {
                vcn: 6,
                lcn: Some(50),
                len: 2,
            },
        ];
        let s = segments(&runs, 1, 8);
        assert_eq!(
            s,
            vec![
                Segment {
                    vcn: 1,
                    len: 1,
                    kind: SegKind::Mapped(101)
                },
                Segment {
                    vcn: 2,
                    len: 2,
                    kind: SegKind::Sparse
                },
                Segment {
                    vcn: 4,
                    len: 2,
                    kind: SegKind::Missing
                },
                Segment {
                    vcn: 6,
                    len: 2,
                    kind: SegKind::Mapped(50)
                },
                Segment {
                    vcn: 8,
                    len: 1,
                    kind: SegKind::Missing
                },
            ]
        );
        assert_eq!(
            segments(&[], 0, 3),
            vec![Segment {
                vcn: 0,
                len: 3,
                kind: SegKind::Missing
            }]
        );
    }
}
