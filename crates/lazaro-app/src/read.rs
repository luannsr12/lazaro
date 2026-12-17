//! Leitura do conteúdo de um item, para prévia, conferência e exportação.

use lazaro_core::{BlockSource, View, read_tolerant};
use lazaro_ntfs::{Ntfs, NtfsError};

use crate::analyze::Part;
use crate::model::{Content, Item};

const CHUNK: usize = 1 << 20;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ReadStats {
    pub bytes: u64,
    /// Bytes que vieram mesmo do disco.
    pub from_disk: u64,
    /// Destes, blocos de 4 KiB só com zeros.
    pub zero: u64,
    /// Bytes que o disco não conseguiu ler (viram zeros).
    pub unreadable: u64,
}

impl ReadStats {
    fn count(&mut self, data: &[u8]) {
        self.from_disk += data.len() as u64;
        for c in data.chunks(4096) {
            if c.iter().all(|&b| b == 0) {
                self.zero += c.len() as u64;
            }
        }
    }

    /// Tudo o que foi lido do disco era zero?
    pub fn all_zero(&self) -> bool {
        self.from_disk > 0 && self.zero == self.from_disk
    }
}

#[derive(Clone, Copy)]
pub struct Reader<'a> {
    src: &'a dyn BlockSource,
    parts: &'a [Part],
}

impl<'a> Reader<'a> {
    pub fn new(src: &'a dyn BlockSource, parts: &'a [Part]) -> Reader<'a> {
        Reader { src, parts }
    }

    /// Lê até `buf.len()` bytes a partir de `off`. Devolve quantos existiam. Não serve para
    /// arquivos comprimidos pelo NTFS (use [`Reader::head`] ou [`Reader::stream`]).
    pub fn read_at(
        &self,
        item: &Item,
        off: u64,
        buf: &mut [u8],
        stats: &mut ReadStats,
    ) -> Result<usize, String> {
        let want = (buf.len() as u64).min(item.size.saturating_sub(off)) as usize;
        let Some(buf) = buf.get_mut(..want) else {
            return Ok(0);
        };
        buf.fill(0);
        match &item.content {
            Content::None => return Ok(0),
            Content::Inline(v) => {
                let from = v.get(off as usize..).unwrap_or(&[]);
                for (d, s) in buf.iter_mut().zip(from) {
                    *d = *s;
                }
            }
            Content::Packed(_) => return Err("conteúdo comprimido: leitura sequencial".into()),
            Content::Extents(ext) => {
                let end = off + want as u64;
                let mut pos = 0u64;
                for e in ext.iter() {
                    let (s, t) = (pos.max(off), (pos + e.len).min(end));
                    if pos >= end {
                        break;
                    }
                    if let (true, Some(at)) = (t > s, e.at) {
                        if let Some(dst) = buf.get_mut((s - off) as usize..(t - off) as usize) {
                            let bad = read_tolerant(self.src, at + (s - pos), dst)
                                .map_err(|e| e.to_string())?;
                            stats.unreadable += bad.iter().map(|r| r.len).sum::<u64>();
                            stats.count(dst);
                        }
                    }
                    pos += e.len;
                }
            }
        }
        stats.bytes += want as u64;
        Ok(want)
    }

    /// Entrega o conteúdo inteiro, em ordem, a `sink`. `stop()` verdadeiro interrompe.
    pub fn stream(
        &self,
        item: &Item,
        sink: &mut dyn FnMut(&[u8]) -> Result<(), String>,
        stop: &dyn Fn() -> bool,
    ) -> Result<ReadStats, String> {
        let mut st = ReadStats::default();
        if let Content::Packed(s) = &item.content {
            let part = self
                .parts
                .get(usize::from(item.part))
                .ok_or("partição desconhecida")?;
            let view = View::new(self.src, part.offset, part.len);
            let ntfs = Ntfs::open(&view).map_err(|e| e.to_string())?;
            let rep = ntfs
                .read_stream(s, &mut |c| {
                    if stop() {
                        return Err(NtfsError::Cancelled);
                    }
                    sink(c).map_err(NtfsError::Sink)
                })
                .map_err(|e| e.to_string())?;
            let cs = ntfs.cluster_size();
            st.bytes = rep.bytes_out;
            st.from_disk = (rep.data_clusters + rep.zero_clusters) * cs;
            st.zero = rep.zero_clusters * cs;
            st.unreadable = rep.unreadable.iter().map(|r| r.len).sum();
            return Ok(st);
        }
        let mut buf = vec![0u8; CHUNK];
        let mut off = 0u64;
        while off < item.size {
            if stop() {
                return Err("cancelado".into());
            }
            let n = self.read_at(item, off, &mut buf, &mut st)?;
            if n == 0 {
                break;
            }
            sink(buf.get(..n).unwrap_or(&[]))?;
            off += n as u64;
        }
        Ok(st)
    }

    /// Os primeiros `max` bytes.
    pub fn head(&self, item: &Item, max: usize) -> Result<(Vec<u8>, ReadStats), String> {
        let mut out = Vec::new();
        let mut st = ReadStats::default();
        if matches!(item.content, Content::Packed(_)) {
            let full = std::cell::Cell::new(false);
            let r = self.stream(
                item,
                &mut |c| {
                    let left = max.saturating_sub(out.len());
                    out.extend_from_slice(c.get(..left.min(c.len())).unwrap_or(&[]));
                    full.set(out.len() >= max);
                    Ok(())
                },
                &|| full.get(),
            );
            return match r {
                Ok(s) => Ok((out, s)),
                Err(_) if full.get() => Ok((out, st)),
                Err(e) => Err(e),
            };
        }
        out.resize(max.min(item.size as usize), 0);
        let n = self.read_at(item, 0, &mut out, &mut st)?;
        out.truncate(n);
        Ok((out, st))
    }
}
