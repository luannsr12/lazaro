//! O único crate do Lázaro que grava em disco.
//!
//! Regras:
//! - grava apenas o que o chamador entrega (a seleção do usuário), onde ele indicou;
//! - nunca sobrescreve: nomes repetidos ganham ` (2)`, ` (3)`…;
//! - cada arquivo é gravado num temporário, sincronizado, relido do disco e comparado, e só
//!   então recebe o nome final (um arquivo com o nome final está sempre completo).

#![cfg_attr(
    not(test),
    deny(clippy::unwrap_used, clippy::expect_used, clippy::panic)
)]

pub mod crc32;
pub mod dest;
pub mod names;
pub mod zip;

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use lazaro_core::FileTime;

pub use crc32::Crc32;
pub use dest::DestCheck;
pub use zip::{ZipTimes, ZipWriter};

const TEMP_SUFFIX: &str = ".lazaro-parcial";

/// Datas a restaurar no arquivo gravado.
#[derive(Debug, Clone, Copy, Default)]
pub struct Times {
    pub created: FileTime,
    pub modified: FileTime,
    pub accessed: FileTime,
}

/// Trecho do arquivo gravado e o CRC-32 que ele deve ter ao ser relido.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub offset: u64,
    pub len: u64,
    pub crc: u32,
}

pub fn to_system_time(t: FileTime) -> Option<SystemTime> {
    if !t.plausible() {
        return None;
    }
    let secs = Duration::from_secs(t.unix_seconds().unsigned_abs());
    let nanos = Duration::from_nanos(u64::from(t.subsec_nanos()));
    let base = if t.unix_seconds() >= 0 {
        UNIX_EPOCH.checked_add(secs)?
    } else {
        UNIX_EPOCH.checked_sub(secs)?
    };
    base.checked_add(nanos)
}

fn temp_of(p: &Path) -> PathBuf {
    let mut t = p.as_os_str().to_owned();
    t.push(TEMP_SUFFIX);
    PathBuf::from(t)
}

/// Primeiro nome livre em `dir`: `a.jpg`, `a (2).jpg`…
pub fn free_path(dir: &Path, name: &str) -> io::Result<PathBuf> {
    let name = names::sanitize_component(name);
    for n in 1..100_000u32 {
        let p = match n {
            1 => dir.join(&name),
            _ => dir.join(names::with_counter(&name, n)),
        };
        if fs::symlink_metadata(&p).is_err() && fs::symlink_metadata(temp_of(&p)).is_err() {
            return Ok(p);
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "nomes esgotados",
    ))
}

pub struct PendingFile {
    file: Option<File>,
    temp: PathBuf,
    final_path: PathBuf,
    written: u64,
}

impl PendingFile {
    /// Começa a gravar `dir\name` (ou o próximo nome livre). Cria `dir` se preciso.
    pub fn create(dir: &Path, name: &str) -> io::Result<PendingFile> {
        let dir = std::path::absolute(dir)?;
        fs::create_dir_all(&dir)?;
        let final_path = free_path(&dir, name)?;
        let temp = temp_of(&final_path);
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        Ok(PendingFile {
            file: Some(file),
            temp,
            final_path,
            written: 0,
        })
    }

    pub fn final_path(&self) -> &Path {
        &self.final_path
    }

    pub fn written(&self) -> u64 {
        self.written
    }

    fn file(&mut self) -> io::Result<&mut File> {
        self.file
            .as_mut()
            .ok_or_else(|| io::Error::other("arquivo já finalizado"))
    }

    pub fn write_all(&mut self, data: &[u8]) -> io::Result<()> {
        self.file()?.write_all(data)?;
        self.written += data.len() as u64;
        Ok(())
    }

    /// Corrige bytes já gravados, sem mudar o tamanho.
    pub(crate) fn patch(&mut self, offset: u64, data: &[u8]) -> io::Result<()> {
        if offset + data.len() as u64 > self.written {
            return Err(io::Error::other("correção fora do que já foi gravado"));
        }
        let end = self.written;
        let f = self.file()?;
        f.seek(SeekFrom::Start(offset))?;
        f.write_all(data)?;
        f.seek(SeekFrom::Start(end))?;
        Ok(())
    }

    /// Descarta tudo a partir de `len`.
    pub(crate) fn truncate(&mut self, len: u64) -> io::Result<()> {
        let f = self.file()?;
        f.set_len(len)?;
        f.seek(SeekFrom::Start(len))?;
        self.written = len;
        Ok(())
    }

    /// Sincroniza, relê do disco conferindo os CRCs de `spans` (em ordem), restaura as datas e
    /// dá o nome final, sem jamais substituir um arquivo existente.
    pub fn commit(
        mut self,
        times: Option<Times>,
        spans: &[Span],
        progress: &mut dyn FnMut(u64),
    ) -> io::Result<PathBuf> {
        let f = self
            .file
            .take()
            .ok_or_else(|| io::Error::other("arquivo já finalizado"))?;
        if let Some(t) = times {
            set_times(&f, t);
        }
        let synced = f.sync_all();
        drop(f);
        let done = synced
            .and_then(|()| verify(&self.temp, self.written, spans, progress))
            .and_then(|()| self.publish());
        if done.is_err() {
            let _ = fs::remove_file(&self.temp);
        }
        done
    }

    fn publish(&self) -> io::Result<PathBuf> {
        let name = self
            .final_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        for n in 1..1000u32 {
            let target = match n {
                1 => self.final_path.clone(),
                _ => self
                    .final_path
                    .with_file_name(names::with_counter(&name, n)),
            };
            match fs::hard_link(&self.temp, &target) {
                Ok(()) => {
                    fs::remove_file(&self.temp)?;
                    return Ok(target);
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(_) => {
                    // sistema de arquivos sem hard links (FAT/exFAT): renomeia, conferindo antes
                    if fs::symlink_metadata(&target).is_err() {
                        fs::rename(&self.temp, &target)?;
                        return Ok(target);
                    }
                }
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "não foi possível escolher um nome livre",
        ))
    }
}

impl Drop for PendingFile {
    /// Sem `commit`, não sobra nada.
    fn drop(&mut self) {
        if self.file.take().is_some() {
            let _ = fs::remove_file(&self.temp);
        }
    }
}

/// Abre para reler do próprio disco, sem o cache do Windows.
fn open_uncached(path: &Path) -> io::Result<(File, bool)> {
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_FLAG_NO_BUFFERING: u32 = 0x2000_0000;
        const FILE_FLAG_SEQUENTIAL_SCAN: u32 = 0x0800_0000;
        if let Ok(f) = OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_NO_BUFFERING | FILE_FLAG_SEQUENTIAL_SCAN)
            .open(path)
        {
            return Ok((f, true));
        }
    }
    Ok((File::open(path)?, false))
}

fn verify(
    path: &Path,
    expected_len: u64,
    spans: &[Span],
    progress: &mut dyn FnMut(u64),
) -> io::Result<()> {
    const CHUNK: usize = 1 << 20;
    const ALIGN: usize = 4096;
    let bad = |m: String| io::Error::other(m);
    if fs::metadata(path)?.len() != expected_len {
        return Err(bad("o arquivo gravado ficou com o tamanho errado".into()));
    }
    let (mut f, _) = open_uncached(path)?;
    let mut raw = vec![0u8; CHUNK + ALIGN];
    let shift = raw.as_ptr().align_offset(ALIGN).min(ALIGN);
    let mut pos = 0u64;
    let mut spans = spans.iter().peekable();
    let mut crc = Crc32::new();
    while pos < expected_len {
        let buf = raw
            .get_mut(shift..shift + CHUNK)
            .ok_or_else(|| bad("memória".into()))?;
        let n = f.read(buf)?;
        if n == 0 {
            return Err(bad("o arquivo gravado terminou antes da hora".into()));
        }
        let end = pos + n as u64;
        while let Some(s) = spans.peek() {
            let (from, to) = (s.offset.max(pos), (s.offset + s.len).min(end));
            if from < to {
                let part = buf.get((from - pos) as usize..(to - pos) as usize);
                crc.update(part.unwrap_or(&[]));
            }
            if s.offset + s.len > end {
                break;
            }
            if crc.finish() != s.crc {
                return Err(bad(
                    "o que foi gravado não confere com o original: o disco de destino pode estar \
                     com defeito"
                        .into(),
                ));
            }
            crc = Crc32::new();
            spans.next();
        }
        pos = end;
        progress(pos);
    }
    Ok(())
}

fn set_times(f: &File, times: Times) {
    let mut t = fs::FileTimes::new();
    if let Some(m) = to_system_time(times.modified) {
        t = t.set_modified(m);
    }
    if let Some(a) = to_system_time(times.accessed) {
        t = t.set_accessed(a);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileTimesExt;
        if let Some(c) = to_system_time(times.created) {
            t = t.set_created(c);
        }
    }
    // datas são um extra: uma falha aqui não invalida o conteúdo recuperado
    let _ = f.set_times(t);
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Tmp(PathBuf);

    impl Tmp {
        fn new(tag: &str) -> Tmp {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let name = format!("lazaro-teste-{tag}-{}-{nanos}", std::process::id());
            Tmp(std::env::temp_dir().join(name))
        }
        fn names(&self) -> Vec<String> {
            let mut v: Vec<String> = fs::read_dir(&self.0)
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            v.sort();
            v
        }
    }

    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn crc(d: &[u8]) -> u32 {
        let mut c = Crc32::new();
        c.update(d);
        c.finish()
    }

    fn save(dir: &Path, name: &str, data: &[u8]) -> io::Result<PathBuf> {
        let t = FileTime::from_ymd(2024, 5, 6).unwrap();
        let times = Times {
            created: t,
            modified: t,
            accessed: t,
        };
        let mut p = PendingFile::create(dir, name)?;
        p.write_all(data)?;
        let span = Span {
            offset: 0,
            len: data.len() as u64,
            crc: crc(data),
        };
        p.commit(Some(times), &[span], &mut |_| {})
    }

    #[test]
    fn grava_sem_sobrescrever_e_restaura_datas() {
        let d = Tmp::new("sink");
        let a = save(&d.0, "a?.txt", b"um").unwrap();
        let b = save(&d.0, "a?.txt", b"dois").unwrap();
        assert_eq!(
            (a.clone(), b.clone()),
            (d.0.join("a_.txt"), d.0.join("a_ (2).txt"))
        );
        assert_eq!(fs::read(&a).unwrap(), b"um");
        assert_eq!(fs::read(&b).unwrap(), b"dois");
        let t = to_system_time(FileTime::from_ymd(2024, 5, 6).unwrap()).unwrap();
        assert_eq!(fs::metadata(&a).unwrap().modified().unwrap(), t);

        // abandonado não deixa rastro
        let mut p = PendingFile::create(&d.0, "c.bin").unwrap();
        p.write_all(b"x").unwrap();
        assert_eq!(d.names().len(), 3);
        drop(p);
        assert_eq!(d.names(), vec!["a_ (2).txt", "a_.txt"]);
    }

    #[test]
    fn conferencia_detecta_diferenca() {
        let d = Tmp::new("conf");
        let data: Vec<u8> = (0..3_000_001u32).map(|i| (i % 251) as u8).collect();
        assert!(save(&d.0, "grande.bin", &data).is_ok());
        let mut p = PendingFile::create(&d.0, "errado.bin").unwrap();
        p.write_all(&data).unwrap();
        let span = Span {
            offset: 10,
            len: 2_000_000,
            crc: crc(&data),
        };
        assert!(p.commit(None, &[span], &mut |_| {}).is_err());
        assert_eq!(d.names(), vec!["grande.bin"]);
    }

    #[test]
    fn zip_com_arquivo_desfeito() {
        let d = Tmp::new("zip");
        let mut z = ZipWriter::new(PendingFile::create(&d.0, "r.zip").unwrap());
        z.begin("Fotos/ação.txt", ZipTimes::default()).unwrap();
        z.write_all(b"conte").unwrap();
        z.write_all("údo".as_bytes()).unwrap();
        z.end().unwrap();
        z.begin("perdido.bin", ZipTimes::default()).unwrap();
        z.write_all(&[7; 5000]).unwrap();
        z.cancel().unwrap();
        z.begin("b.bin", ZipTimes::default()).unwrap();
        z.write_all(&[1, 2, 3]).unwrap();
        z.end().unwrap();
        let path = z.commit(&mut |_| {}).unwrap();
        let b = fs::read(&path).unwrap();
        let has = |n: &[u8]| b.windows(n.len()).any(|w| w == n);
        assert!(has("Fotos/ação.txt".as_bytes()) && has("conteúdo".as_bytes()));
        assert!(!has(b"perdido.bin"));
        assert_eq!(b.get(b.len() - 22..b.len() - 18).unwrap(), b"PK\x05\x06");
        assert_eq!(b.get(b.len() - 12), Some(&2));
    }

    #[test]
    fn conversao_de_datas() {
        assert!(to_system_time(FileTime(0)).is_none());
        let t = FileTime::from_ymd(2000, 1, 1).unwrap();
        assert_eq!(
            to_system_time(t).unwrap(),
            UNIX_EPOCH + Duration::from_secs(946_684_800)
        );
    }
}
