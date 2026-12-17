//! Confere os parsers contra arquivos reais, só lendo.
//!
//! Cada arquivo é examinado como se estivesse no espaço livre: o conteúdo seguido de 1 MB de
//! ruído. O fim precisa sair da estrutura, não do fim do fluxo. O tamanho achado é comparado
//! com o verdadeiro.
//!
//! Uso: `validar [-n] [-v] [-e ext] [-d MB] PASTA...`
//! * `-n`: não desce às subpastas;
//! * `-v`: lista cada diferença;
//! * `-e`: só arquivos com essa extensão;
//! * `-d`: em vez de examinar um a um, monta na memória um disco de até `MB` com os arquivos
//!   (um em cada seis partido em dois por uma área ocupada), passa a varredura nele e compara
//!   o conteúdo byte a byte.

use std::collections::BTreeMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use lazaro_carve::{Quality, ScanConfig, Stream, examine, is_candidate, scan};
use lazaro_core::{BlockSource, ByteRange, MemSource, SourceError, SourceErrorKind};

const NOISE: u64 = 1 << 20;

/// O arquivo e, depois dele, ruído reprodutível.
struct FileThenNoise {
    file: File,
    len: u64,
}

#[cfg(windows)]
fn pread(f: &File, buf: &mut [u8], off: u64) -> std::io::Result<usize> {
    std::os::windows::fs::FileExt::seek_read(f, buf, off)
}
#[cfg(not(windows))]
fn pread(f: &File, buf: &mut [u8], off: u64) -> std::io::Result<usize> {
    std::os::unix::fs::FileExt::read_at(f, buf, off)
}

fn noise(off: u64) -> u8 {
    let mut z = (off / 8).wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    (z ^ (z >> 31)).to_le_bytes()[(off % 8) as usize]
}

impl Stream for FileThenNoise {
    fn len(&self) -> u64 {
        self.len + NOISE
    }
    fn read_at(&self, off: u64, buf: &mut [u8]) -> Result<usize, SourceError> {
        let mut done = 0usize;
        while done < buf.len() && off + (done as u64) < self.len {
            let want = ((self.len - off - done as u64) as usize).min(buf.len() - done);
            let n = pread(&self.file, &mut buf[done..done + want], off + done as u64)
                .map_err(|e| SourceError::new(SourceErrorKind::Io, e.to_string()))?;
            if n == 0 {
                return Err(SourceError::new(SourceErrorKind::Io, "arquivo encolheu"));
            }
            done += n;
        }
        while done < buf.len() && off + (done as u64) < self.len() {
            buf[done] = noise(off + done as u64);
            done += 1;
        }
        Ok(done)
    }
}

/// Formatos que se espera reconhecer para uma extensão. O primeiro dá nome à linha da tabela.
fn expected(ext: &str) -> Option<&'static [&'static str]> {
    Some(match ext {
        "jpg" | "jpeg" | "jfif" => &["jpg"],
        "png" => &["png"],
        "gif" => &["gif"],
        "bmp" | "dib" => &["bmp"],
        "webp" => &["webp"],
        "tif" | "tiff" => &["tif"],
        "dng" => &["dng"],
        "heic" | "heif" => &["heic"],
        "avif" => &["avif"],
        "psd" => &["psd", "psb"],
        "ico" => &["ico"],
        "cur" => &["cur", "ico"],
        "ani" => &["ani"],
        "mp4" | "m4v" | "mov" | "3gp" => &["mp4", "m4v", "mov", "3gp", "m4a"],
        "m4a" => &["m4a", "mp4"],
        "mkv" | "webm" | "mka" => &["webm", "mkv", "weba", "mka"],
        "avi" => &["avi"],
        "wmv" | "wma" | "asf" => &["wmv", "wma"],
        "flv" => &["flv"],
        "mpg" | "mpeg" | "vob" => &["mpg"],
        "mp3" => &["mp3", "mp2"],
        "wav" => &["wav"],
        "flac" => &["flac"],
        "ogg" | "oga" | "ogv" | "opus" => &["ogg", "opus", "ogv", "oga"],
        "mid" | "midi" => &["mid"],
        "rmi" => &["rmi"],
        "pdf" => &["pdf"],
        "doc" | "dot" => &["doc"],
        "xls" | "xlt" => &["xls"],
        "ppt" | "pot" => &["ppt"],
        "msi" => &["msi"],
        "msp" => &["msp"],
        "mst" => &["mst"],
        "docx" | "dotx" => &["docx"],
        "docm" | "dotm" => &["docm"],
        "xlsx" | "xltx" => &["xlsx"],
        "pptx" | "potx" => &["pptx"],
        "odt" => &["odt"],
        "ods" => &["ods"],
        "odp" => &["odp"],
        "epub" => &["epub"],
        "zip" => &["zip", "nupkg", "vsix", "jar"],
        "jar" | "war" => &["jar", "zip"],
        "apk" => &["apk"],
        "vsix" => &["vsix", "zip"],
        "nupkg" | "snupkg" => &["nupkg", "zip"],
        "appx" | "msix" => &["appx"],
        "rtf" => &["rtf"],
        "rar" => &["rar"],
        "7z" => &["7z"],
        "cab" => &["cab"],
        "tar" => &["tar"],
        "gz" | "tgz" => &["gz", "tgz"],
        "iso" => &["iso"],
        "vhdx" | "avhdx" => &["vhdx"],
        "vhd" => &["vhd"],
        "wim" | "esd" | "swm" => &["wim", "esd"],
        "exe" | "com" | "scr" => &["exe", "dll", "sys", "efi"],
        "dll" | "ocx" | "cpl" | "mui" | "ax" | "acm" | "tsp" | "drv" | "pyd" | "node" => {
            &["dll", "exe", "sys"]
        }
        "sys" => &["sys", "dll", "exe"],
        "efi" => &["efi", "exe"],
        "sqlite" | "sqlite3" => &["sqlite"],
        "lnk" => &["lnk"],
        "ttf" => &["ttf", "otf", "ttc"],
        "otf" => &["otf", "ttf"],
        "ttc" => &["ttc"],
        "pst" => &["pst"],
        "ost" => &["ost"],
        _ => return None,
    })
}

#[derive(Default, Clone)]
struct Row {
    exact: u64,
    mismatch: u64,
    wrong_ext: u64,
    missed: u64,
    complete: u64,
    declared: u64,
    partial: u64,
    bytes: u64,
}

fn walk(dir: &Path, deep: bool, only: Option<&str>, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        // `file_type` não segue atalhos nem junções
        let Ok(t) = e.file_type() else { continue };
        let p = e.path();
        if t.is_dir() && deep {
            walk(&p, deep, only, out);
        } else if t.is_file() {
            let ext = ext_of(&p);
            if only.is_none_or(|o| o == ext) {
                out.push(p);
            }
        }
    }
}

fn ext_of(p: &Path) -> String {
    p.extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}

fn main() {
    let mut dirs = Vec::new();
    let (mut deep, mut verbose, mut only) = (true, false, None);
    let mut disk_mb = None;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "-n" => deep = false,
            "-v" => verbose = true,
            "-e" => only = args.next(),
            "-d" => disk_mb = args.next().and_then(|n| n.parse::<usize>().ok()),
            _ => dirs.push(PathBuf::from(a)),
        }
    }
    let mut files = Vec::new();
    for d in &dirs {
        walk(d, deep, only.as_deref(), &mut files);
    }
    if let Some(mb) = disk_mb {
        return disk(&files, mb << 20, verbose);
    }
    let start = Instant::now();
    let table: Mutex<BTreeMap<String, Row>> = Mutex::default();
    let notes: Mutex<Vec<String>> = Mutex::default();
    let next = AtomicUsize::new(0);
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                while let Some(p) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
                    one(p, &table, &notes);
                }
            });
        }
    });
    let table = table.into_inner().unwrap();
    if verbose {
        let mut n = notes.into_inner().unwrap();
        n.sort();
        for l in n {
            println!("{l}");
        }
    }
    println!(
        "{:<7}{:>8}{:>8}{:>8}{:>8} |{:>8}{:>8}{:>8}{:>9}",
        "ext", "exatos", "difer.", "outro", "não rec", "compl.", "decl.", "parc.", "MB"
    );
    let mut sum = Row::default();
    for (k, r) in &table {
        print_row(k, r);
        sum.exact += r.exact;
        sum.mismatch += r.mismatch;
        sum.wrong_ext += r.wrong_ext;
        sum.missed += r.missed;
        sum.complete += r.complete;
        sum.declared += r.declared;
        sum.partial += r.partial;
        sum.bytes += r.bytes;
    }
    print_row("TOTAL", &sum);
    println!(
        "{} arquivos olhados em {:.1} s",
        files.len(),
        start.elapsed().as_secs_f64()
    );
}

/// Monta o disco, varre e compara com o que foi posto lá.
fn disk(files: &[PathBuf], max: usize, verbose: bool) {
    const K: usize = 4096;
    let mut data: Vec<u8> = Vec::with_capacity(max);
    let mut free: Vec<ByteRange> = Vec::new();
    // início físico -> (caminho, tamanho, partido)
    let mut placed: BTreeMap<u64, (&Path, usize, bool)> = BTreeMap::new();
    let mut seed = 0x1234_5678u64;
    let mut dice = |n: u64| {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (seed >> 33) % n
    };
    let range = |a: usize, b: usize| ByteRange {
        start: a as u64,
        len: (b - a) as u64,
    };
    let fill = |v: &mut Vec<u8>, n: usize| {
        let at = v.len() as u64;
        v.extend((0..n as u64).map(|i| noise(at + i)));
    };
    // ordem embaralhada, para misturar os tipos
    let mut order: Vec<usize> = (0..files.len()).collect();
    for i in (1..order.len()).rev() {
        order.swap(i, dice(i as u64 + 1) as usize);
    }
    for i in order {
        let p = files[i].as_path();
        let size = p.metadata().map_or(0, |m| m.len()) as usize;
        if size == 0 || data.len() + size + 64 * K > max {
            continue;
        }
        let Ok(body) = std::fs::read(p) else { continue };
        if body.len() != size {
            continue;
        }
        let start = data.len();
        let clusters = body.len().div_ceil(K);
        let split = clusters > 1 && dice(6) == 0;
        if split {
            let cut = (1 + dice(clusters as u64 - 1) as usize) * K;
            data.extend_from_slice(&body[..cut]);
            free.push(range(start, data.len()));
            fill(&mut data, (1 + dice(20) as usize) * K); // área ocupada
            let again = data.len();
            data.extend_from_slice(&body[cut..]);
            data.resize(data.len().div_ceil(K) * K, 0);
            free.push(range(again, data.len()));
        } else {
            data.extend_from_slice(&body);
            data.resize(data.len().div_ceil(K) * K, 0);
            free.push(range(start, data.len()));
        }
        placed.insert(start as u64, (p, body.len(), split));
        if dice(3) == 0 {
            fill(&mut data, K);
        }
    }
    let src = MemSource::new(data, 512, "disco montado");
    let mut found = Vec::new();
    let t = Instant::now();
    let total = scan(
        &src,
        &ScanConfig {
            ranges: &free,
            step: K as u64,
            skip: &|_| false,
        },
        &mut |c| found.push(c),
        &mut |_| {},
        &|| false,
    )
    .unwrap();
    let secs = t.elapsed().as_secs_f64();
    let mut table: BTreeMap<String, [u64; 5]> = BTreeMap::new();
    let mut seen = std::collections::BTreeSet::new();
    let mut notes = Vec::new();
    for c in &found {
        let at = c.extents[0].start;
        let f = &c.found;
        let row = table.entry(f.ext.to_string()).or_default();
        match placed.get(&at) {
            Some(&(p, len, split)) => {
                seen.insert(at);
                if f.size == len as u64 && !same_bytes(&src, &c.extents, p) {
                    row[2] += 1;
                    notes.push(format!("CONTEÚDO {:?} {len} {}", f.quality, p.display()));
                } else if f.size == len as u64 {
                    row[if split { 1 } else { 0 }] += 1;
                } else {
                    row[2] += 1;
                    let q = f.quality;
                    notes.push(format!(
                        "DIFERE   {q:?} achou {} real {len} {}",
                        f.size,
                        p.display()
                    ));
                }
            }
            None => {
                row[3] += 1;
                let (s, (p, ..)) = placed.range(..at).next_back().unwrap();
                let q = f.quality;
                notes.push(format!(
                    "DENTRO   {} {q:?} {} em +{} de {}",
                    f.ext,
                    f.size,
                    at - s,
                    p.display()
                ));
            }
        }
    }
    for (at, (p, len, split)) in &placed {
        if let Some(w) = expected(&ext_of(p)) {
            if !seen.contains(at) {
                table.entry(w[0].to_string()).or_default()[4] += 1;
                notes.push(format!("PERDIDO  {len} partido={split} {}", p.display()));
            }
        }
    }
    if verbose {
        notes.sort();
        notes.iter().for_each(|n| println!("{n}"));
    }
    println!(
        "{:<8}{:>9}{:>9}{:>9}{:>9}{:>9}",
        "ext", "inteiros", "partidos", "difer.", "dentro", "perdidos"
    );
    let mut sum = [0u64; 5];
    for (k, r) in &table {
        println!(
            "{k:<8}{:>9}{:>9}{:>9}{:>9}{:>9}",
            r[0], r[1], r[2], r[3], r[4]
        );
        sum.iter_mut().zip(r).for_each(|(a, b)| *a += b);
    }
    println!(
        "{:<8}{:>9}{:>9}{:>9}{:>9}{:>9}",
        "TOTAL", sum[0], sum[1], sum[2], sum[3], sum[4]
    );
    println!(
        "{} arquivos postos, {:.0} MB varridos em {secs:.1} s ({:.0} MB/s)",
        placed.len(),
        total.done as f64 / 1e6,
        total.done as f64 / 1e6 / secs
    );
}

/// O que se lê das faixas achadas é, byte a byte, o arquivo original?
fn same_bytes(src: &MemSource, extents: &[ByteRange], original: &Path) -> bool {
    let mut got = Vec::new();
    for r in extents {
        let at = got.len();
        got.resize(at + r.len as usize, 0);
        if src.read_at(r.start, &mut got[at..]).is_err() {
            return false;
        }
    }
    std::fs::read(original).is_ok_and(|b| b == got)
}

fn print_row(k: &str, r: &Row) {
    println!(
        "{:<7}{:>8}{:>8}{:>8}{:>8} |{:>8}{:>8}{:>8}{:>9.1}",
        k,
        r.exact,
        r.mismatch,
        r.wrong_ext,
        r.missed,
        r.complete,
        r.declared,
        r.partial,
        r.bytes as f64 / 1e6
    );
}

fn one(p: &Path, table: &Mutex<BTreeMap<String, Row>>, notes: &Mutex<Vec<String>>) {
    let Ok(file) = File::open(p) else { return };
    let Ok(len) = file.metadata().map(|m| m.len()) else {
        return;
    };
    if len == 0 {
        return;
    }
    let s = FileThenNoise { file, len };
    // 36 KiB de início: o bastante para as imagens ISO se mostrarem
    let mut head = vec![0u8; 36 * 1024];
    let Ok(n) = s.read_at(0, &mut head) else {
        return; // sem permissão ou em uso
    };
    head.truncate(n);
    let ext = ext_of(p);
    let want = expected(&ext);
    let t = Instant::now();
    let found = is_candidate(&head).then(|| examine(&s)).flatten();
    let took = t.elapsed().as_secs_f64();
    let note = |kind: &str, detail: String| {
        notes
            .lock()
            .unwrap()
            .push(format!("{kind:<8} {detail:<46} {}", p.display()));
    };
    if took > 2.0 + len as f64 / 50e6 {
        note("LENTO", format!("{took:.1} s"));
    }
    let key = match (&found, want) {
        (Some(f), _) => f.ext.to_string(),
        (None, Some(w)) => w[0].to_string(),
        (None, None) => return,
    };
    let mut table = table.lock().unwrap();
    let row = table.entry(key).or_default();
    let Some(f) = found else {
        row.missed += 1;
        let h: Vec<String> = head.iter().take(12).map(|b| format!("{b:02X}")).collect();
        note("NAO_REC", format!("{len} {}", h.join(" ")));
        return;
    };
    row.bytes += len;
    match f.quality {
        Quality::Complete => row.complete += 1,
        Quality::Declared => row.declared += 1,
        Quality::Partial => row.partial += 1,
    }
    if f.size == len {
        row.exact += 1;
        if f.quality == Quality::Partial {
            note("PARCIAL", format!("{} {len}", f.ext));
        }
    } else {
        row.mismatch += 1;
        note(
            "DIFERE",
            format!(
                "{} {:?} achou {} real {len} ({:+})",
                f.ext,
                f.quality,
                f.size,
                f.size as i64 - len as i64
            ),
        );
    }
    if let Some(w) = want {
        if !w.contains(&f.ext) {
            row.wrong_ext += 1;
            note("OUTRO", format!("{} em vez de {}", f.ext, w[0]));
        }
    }
}
