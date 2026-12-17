//! Gravação de ZIP em fluxo, sem compressão (o conteúdo recuperado sai byte a byte igual) e
//! com ZIP64 para arquivos e totais acima de 4 GB.
//!
//! O tamanho e o CRC de cada arquivo só são conhecidos no fim, então o cabeçalho local é
//! gravado provisório e corrigido depois. Um arquivo que falha no meio é desfeito: o ZIP
//! volta ao ponto em que ele começou.

use std::io;
use std::path::PathBuf;

use crate::crc32::Crc32;
use crate::{PendingFile, Span};

const LOCAL: u32 = 0x0403_4B50;
const CENTRAL: u32 = 0x0201_4B50;
const END: u32 = 0x0605_4B50;
const END64: u32 = 0x0606_4B50;
const END64_LOCATOR: u32 = 0x0706_4B50;
const MAX32: u64 = 0xFFFF_FFFF;
/// Nomes em UTF-8.
const FLAG_UTF8: u16 = 0x0800;

/// Datas de um arquivo: (data, hora) do DOS e, se houver, modificação/acesso/criação em FILETIME.
#[derive(Debug, Clone, Copy, Default)]
pub struct ZipTimes {
    pub dos: (u16, u16),
    pub ntfs: Option<(u64, u64, u64)>,
}

struct Entry {
    name: String,
    times: ZipTimes,
    crc: u32,
    size: u64,
    offset: u64,
}

struct Current {
    entry: Entry,
    crc: Crc32,
}

pub struct ZipWriter {
    out: PendingFile,
    entries: Vec<Entry>,
    current: Option<Current>,
}

fn put16(v: &mut Vec<u8>, n: u16) {
    v.extend_from_slice(&n.to_le_bytes());
}

fn put32(v: &mut Vec<u8>, n: u32) {
    v.extend_from_slice(&n.to_le_bytes());
}

fn put64(v: &mut Vec<u8>, n: u64) {
    v.extend_from_slice(&n.to_le_bytes());
}

fn clamp32(n: u64) -> u32 {
    n.min(MAX32) as u32
}

impl Entry {
    /// Cabeçalho local. Sempre leva o campo ZIP64, para caber qualquer tamanho final.
    fn local(&self) -> Vec<u8> {
        let mut v = Vec::with_capacity(64 + self.name.len());
        put32(&mut v, LOCAL);
        put16(&mut v, 45);
        put16(&mut v, FLAG_UTF8);
        put16(&mut v, 0);
        put16(&mut v, self.times.dos.1);
        put16(&mut v, self.times.dos.0);
        put32(&mut v, self.crc);
        put32(&mut v, MAX32 as u32);
        put32(&mut v, MAX32 as u32);
        put16(&mut v, self.name.len() as u16);
        put16(&mut v, 20);
        v.extend_from_slice(self.name.as_bytes());
        put16(&mut v, 0x0001);
        put16(&mut v, 16);
        put64(&mut v, self.size);
        put64(&mut v, self.size);
        v
    }

    fn central(&self) -> Vec<u8> {
        let mut extra = Vec::new();
        if self.size >= MAX32 || self.offset >= MAX32 {
            let mut z = Vec::new();
            if self.size >= MAX32 {
                put64(&mut z, self.size);
                put64(&mut z, self.size);
            }
            if self.offset >= MAX32 {
                put64(&mut z, self.offset);
            }
            put16(&mut extra, 0x0001);
            put16(&mut extra, z.len() as u16);
            extra.extend_from_slice(&z);
        }
        if let Some((m, a, c)) = self.times.ntfs {
            put16(&mut extra, 0x000A);
            put16(&mut extra, 32);
            put32(&mut extra, 0);
            put16(&mut extra, 1);
            put16(&mut extra, 24);
            put64(&mut extra, m);
            put64(&mut extra, a);
            put64(&mut extra, c);
        }
        let mut v = Vec::with_capacity(46 + self.name.len() + extra.len());
        put32(&mut v, CENTRAL);
        put16(&mut v, 45);
        put16(&mut v, 45);
        put16(&mut v, FLAG_UTF8);
        put16(&mut v, 0);
        put16(&mut v, self.times.dos.1);
        put16(&mut v, self.times.dos.0);
        put32(&mut v, self.crc);
        put32(&mut v, clamp32(self.size));
        put32(&mut v, clamp32(self.size));
        put16(&mut v, self.name.len() as u16);
        put16(&mut v, extra.len() as u16);
        put16(&mut v, 0);
        put16(&mut v, 0);
        put16(&mut v, 0);
        put32(&mut v, 0x20);
        put32(&mut v, clamp32(self.offset));
        v.extend_from_slice(self.name.as_bytes());
        v.extend_from_slice(&extra);
        v
    }
}

impl ZipWriter {
    pub fn new(out: PendingFile) -> ZipWriter {
        ZipWriter {
            out,
            entries: Vec::new(),
            current: None,
        }
    }

    /// Começa um arquivo. `path` usa `/` e já deve estar saneado e sem repetição.
    pub fn begin(&mut self, path: &str, times: ZipTimes) -> io::Result<()> {
        if self.current.is_some() {
            return Err(io::Error::other("arquivo anterior não terminou"));
        }
        if path.is_empty() || path.len() > 0xFFFF {
            return Err(io::Error::other("nome inválido para o ZIP"));
        }
        let entry = Entry {
            name: path.to_string(),
            times,
            crc: 0,
            size: 0,
            offset: self.out.written(),
        };
        self.out.write_all(&entry.local())?;
        self.current = Some(Current {
            entry,
            crc: Crc32::new(),
        });
        Ok(())
    }

    pub fn write_all(&mut self, data: &[u8]) -> io::Result<()> {
        let c = self
            .current
            .as_mut()
            .ok_or_else(|| io::Error::other("nenhum arquivo aberto no ZIP"))?;
        self.out.write_all(data)?;
        c.crc.update(data);
        c.entry.size += data.len() as u64;
        Ok(())
    }

    /// Termina o arquivo atual e devolve o CRC-32.
    pub fn end(&mut self) -> io::Result<u32> {
        let Some(mut c) = self.current.take() else {
            return Err(io::Error::other("nenhum arquivo aberto no ZIP"));
        };
        c.entry.crc = c.crc.finish();
        self.out.patch(c.entry.offset, &c.entry.local())?;
        let crc = c.entry.crc;
        self.entries.push(c.entry);
        Ok(crc)
    }

    /// Desfaz o arquivo atual.
    pub fn cancel(&mut self) -> io::Result<()> {
        match self.current.take() {
            Some(c) => self.out.truncate(c.entry.offset),
            None => Ok(()),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn written(&self) -> u64 {
        self.out.written()
    }

    /// Grava o índice, relê o arquivo conferindo cada conteúdo e dá o nome final.
    pub fn commit(mut self, progress: &mut dyn FnMut(u64)) -> io::Result<PathBuf> {
        self.cancel()?;
        let start = self.out.written();
        for e in &self.entries {
            self.out.write_all(&e.central())?;
        }
        let size = self.out.written() - start;
        let count = self.entries.len() as u64;
        let mut v = Vec::new();
        if count >= 0xFFFF || start >= MAX32 || size >= MAX32 {
            let at = self.out.written();
            put32(&mut v, END64);
            put64(&mut v, 44);
            put16(&mut v, 45);
            put16(&mut v, 45);
            put32(&mut v, 0);
            put32(&mut v, 0);
            put64(&mut v, count);
            put64(&mut v, count);
            put64(&mut v, size);
            put64(&mut v, start);
            put32(&mut v, END64_LOCATOR);
            put32(&mut v, 0);
            put64(&mut v, at);
            put32(&mut v, 1);
        }
        put32(&mut v, END);
        put16(&mut v, 0);
        put16(&mut v, 0);
        put16(&mut v, count.min(0xFFFF) as u16);
        put16(&mut v, count.min(0xFFFF) as u16);
        put32(&mut v, clamp32(size));
        put32(&mut v, clamp32(start));
        put16(&mut v, 0);
        self.out.write_all(&v)?;
        let spans: Vec<Span> = self
            .entries
            .iter()
            .map(|e| Span {
                offset: e.offset + e.local().len() as u64,
                len: e.size,
                crc: e.crc,
            })
            .collect();
        self.out.commit(None, &spans, progress)
    }
}
