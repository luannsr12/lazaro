//! Tipos de arquivo como a pessoa pensa neles: imagens, vídeos, documentos…

use lazaro_carve::Category;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    Image,
    Video,
    Audio,
    Document,
    Archive,
    Program,
    Other,
}

impl Kind {
    pub const ALL: [Kind; 7] = [
        Kind::Image,
        Kind::Video,
        Kind::Audio,
        Kind::Document,
        Kind::Archive,
        Kind::Program,
        Kind::Other,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Kind::Image => "Imagens",
            Kind::Video => "Vídeos",
            Kind::Audio => "Áudio",
            Kind::Document => "Documentos",
            Kind::Archive => "Compactados",
            Kind::Program => "Programas",
            Kind::Other => "Outros",
        }
    }

    pub fn singular(self) -> &'static str {
        match self {
            Kind::Image => "Imagem",
            Kind::Video => "Vídeo",
            Kind::Audio => "Áudio",
            Kind::Document => "Documento",
            Kind::Archive => "Arquivo compactado",
            Kind::Program => "Programa",
            Kind::Other => "Arquivo",
        }
    }

    pub fn bit(self) -> u8 {
        1 << (self as u8)
    }

    /// Nome aceito na linha de comando.
    pub fn from_word(s: &str) -> Option<Kind> {
        Some(match fold(s).as_str() {
            "imagem" | "imagens" | "foto" | "fotos" => Kind::Image,
            "video" | "videos" => Kind::Video,
            "audio" | "musica" | "musicas" => Kind::Audio,
            "documento" | "documentos" => Kind::Document,
            "compactado" | "compactados" | "zip" => Kind::Archive,
            "programa" | "programas" => Kind::Program,
            "outro" | "outros" => Kind::Other,
            _ => return None,
        })
    }
}

impl From<Category> for Kind {
    fn from(c: Category) -> Kind {
        match c {
            Category::Image => Kind::Image,
            Category::Video => Kind::Video,
            Category::Audio => Kind::Audio,
            Category::Document => Kind::Document,
            Category::Archive => Kind::Archive,
            Category::Program => Kind::Program,
            Category::Other => Kind::Other,
        }
    }
}

pub fn kind_of_ext(ext: &str) -> Kind {
    match ext {
        "jpg" | "jpeg" | "jpe" | "jfif" | "png" | "gif" | "bmp" | "dib" | "webp" | "tif"
        | "tiff" | "heic" | "heif" | "avif" | "svg" | "ico" | "psd" | "psb" | "raw" | "cr2"
        | "cr3" | "nef" | "arw" | "dng" | "orf" | "rw2" | "raf" | "ai" | "eps" | "xcf" | "kra"
        | "cdr" | "tga" | "jxl" | "jp2" | "indd" | "clip" => Kind::Image,
        "mp4" | "m4v" | "mov" | "avi" | "mkv" | "webm" | "wmv" | "flv" | "mpg" | "mpeg" | "3gp"
        | "3g2" | "mts" | "m2ts" | "vob" | "ogv" | "asf" | "rmvb" | "rm" | "divx" | "f4v"
        | "mxf" | "braw" | "prproj" | "aep" | "veg" => Kind::Video,
        "mp3" | "wav" | "flac" | "ogg" | "oga" | "opus" | "m4a" | "aac" | "wma" | "aiff"
        | "aif" | "mid" | "midi" | "amr" | "ape" | "flp" | "als" => Kind::Audio,
        "doc" | "docx" | "docm" | "dot" | "dotx" | "odt" | "rtf" | "txt" | "md" | "pdf" | "xls"
        | "xlsx" | "xlsm" | "xlsb" | "csv" | "ods" | "ppt" | "pptx" | "pps" | "ppsx" | "odp"
        | "epub" | "mobi" | "azw3" | "djvu" | "xps" | "one" | "pub" | "vsd" | "vsdx" | "msg"
        | "eml" | "pst" | "ost" | "tex" | "pages" | "numbers" | "key" | "dwg" | "dxf" | "skp" => {
            Kind::Document
        }
        "zip" | "rar" | "7z" | "tar" | "gz" | "tgz" | "bz2" | "xz" | "zst" | "cab" | "iso"
        | "img" | "vhd" | "vhdx" | "vmdk" | "vdi" | "ova" | "wim" | "esd" | "dmg" | "bak"
        | "qcow2" | "arj" | "lz4" => Kind::Archive,
        "exe" | "msi" | "msix" | "appx" | "apk" | "jar" | "bat" | "cmd" | "ps1" | "com" | "scr"
        | "dll" | "sys" => Kind::Program,
        _ => Kind::Other,
    }
}

/// Extensão em minúsculas, sem ponto (vazia se não houver).
pub fn ext_of(name: &str) -> String {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() && ext.chars().count() <= 12 => {
            ext.to_lowercase()
        }
        _ => String::new(),
    }
}

/// "Imagem JPG", "Arquivo".
pub fn type_label(name: &str, kind: Kind) -> String {
    let ext = ext_of(name);
    if ext.is_empty() {
        kind.singular().to_string()
    } else {
        format!("{} {}", kind.singular(), ext.to_uppercase())
    }
}

/// Extensões que são o mesmo formato (para casar um nome perdido com um conteúdo achado).
pub fn same_format(a: &str, b: &str) -> bool {
    fn family(e: &str) -> &str {
        match e {
            "jpeg" | "jpe" | "jfif" => "jpg",
            "tiff" => "tif",
            "m4v" | "mov" | "3gp" | "m4a" => "mp4",
            "htm" => "html",
            "oga" | "opus" => "ogg",
            "jar" | "apk" | "xpi" => "zip",
            "dll" | "sys" | "scr" | "ocx" => "exe",
            e => e,
        }
    }
    family(a) == family(b)
}

/// Minúsculas e sem acentos, para pesquisa.
pub fn fold(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        fold_char(c, &mut out);
    }
    out
}

pub fn fold_char(c: char, out: &mut String) {
    if c.is_ascii() {
        out.push(c.to_ascii_lowercase());
        return;
    }
    for l in c.to_lowercase() {
        out.push(match l {
            'á' | 'à' | 'â' | 'ã' | 'ä' | 'å' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o',
            'ú' | 'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            'ñ' => 'n',
            // acentos combinantes (nomes vindos de macOS)
            '\u{0300}'..='\u{036F}' => continue,
            l => l,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tipos() {
        assert_eq!(kind_of_ext(&ext_of("Foto.JPG")), Kind::Image);
        assert_eq!(kind_of_ext(&ext_of("a.b.mkv")), Kind::Video);
        assert_eq!(ext_of(".gitignore"), "");
        assert_eq!(type_label("Foto.JPG", Kind::Image), "Imagem JPG");
        assert_eq!(Kind::from_word("Vídeos"), Some(Kind::Video));
        assert!(same_format("jpeg", "jpg"));
        assert!(!same_format("jpg", "png"));
    }

    #[test]
    fn sem_acentos() {
        assert_eq!(fold("Aniversário da AÇÃO"), "aniversario da acao");
        assert_eq!(fold("a\u{0301}"), "a");
    }
}
