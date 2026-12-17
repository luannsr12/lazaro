//! O que é um arquivo recuperável, independentemente de onde foi achado.

use lazaro_core::FileTime;
use lazaro_ntfs::DataStream;

use crate::kinds::Kind;

/// Identificador estável: o mesmo arquivo tem a mesma chave em análises repetidas.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Key {
    /// Registro do `$MFT`.
    Mft(u64),
    /// Registro de extensão órfão.
    Extension(u64),
    /// Só o nome, no índice da pasta (registro e sequência, ou ordem).
    Trace(u64),
    /// Entrada de diretório FAT/exFAT (posição em bytes).
    Dir(u64),
    /// Achado pelo conteúdo (posição em bytes).
    Carved(u64),
    /// Registro NTFS antigo, fora do `$MFT` (posição em bytes).
    Loose(u64),
}

impl Key {
    /// Texto curto para a linha de comando: `p0-m1234`.
    pub fn text(&self, part: u16) -> String {
        let (l, n) = match self {
            Key::Mft(n) => ('m', n),
            Key::Extension(n) => ('x', n),
            Key::Trace(n) => ('n', n),
            Key::Dir(n) => ('d', n),
            Key::Carved(n) => ('c', n),
            Key::Loose(n) => ('a', n),
        };
        format!("p{part}-{l}{n}")
    }
}

/// Como o arquivo foi encontrado.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// Registro do sistema de arquivos.
    FileSystem,
    /// Mapa remontado a partir de registros auxiliares (o principal se perdeu).
    Rebuilt,
    /// Só restou o nome na listagem da pasta.
    NameTrace,
    /// Busca profunda: reconhecido pelo conteúdo.
    Content,
    /// Registro de uma formatação anterior.
    OldFileSystem,
}

/// Trecho do conteúdo: `at` é a posição em bytes na origem; `None` são zeros.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Extent {
    pub at: Option<u64>,
    pub len: u64,
}

#[derive(Debug, Clone)]
pub enum Content {
    /// Não há o que ler.
    None,
    /// Guardado dentro do próprio registro.
    Inline(Box<[u8]>),
    Extents(Box<[Extent]>),
    /// Comprimido pelo NTFS: precisa do leitor da partição.
    Packed(Box<DataStream>),
}

/// Situação do conteúdo, já conferida no disco quando possível.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Condition {
    /// O arquivo existe (não foi apagado).
    Existing,
    /// Conteúdo no lugar e começo compatível com o tipo.
    Excellent,
    /// Conteúdo no lugar; o tipo não permite conferir o começo.
    Good,
    /// Falta um pedaço ou parte já foi reutilizada.
    Partial,
    /// Há dados, mas não parecem ser deste arquivo.
    Doubtful,
    /// Ainda não conferido.
    Unchecked,
    /// Os clusters estão livres e só têm zeros (TRIM do SSD, por exemplo).
    Erased,
    /// Outro arquivo ocupou todo o espaço.
    Overwritten,
    /// Só restou o nome.
    NameOnly,
    /// Arquivo de 0 byte.
    Empty,
}

impl Condition {
    pub const ALL: [Condition; 10] = [
        Condition::Existing,
        Condition::Excellent,
        Condition::Good,
        Condition::Partial,
        Condition::Doubtful,
        Condition::Unchecked,
        Condition::Erased,
        Condition::Overwritten,
        Condition::NameOnly,
        Condition::Empty,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Condition::Existing => "Existente",
            Condition::Excellent => "Ótima",
            Condition::Good => "Boa",
            Condition::Partial => "Parcial",
            Condition::Doubtful => "Duvidosa",
            Condition::Unchecked => "A conferir",
            Condition::Erased => "Zerado",
            Condition::Overwritten => "Sobrescrito",
            Condition::NameOnly => "Só o nome",
            Condition::Empty => "Vazio",
        }
    }

    /// Vale a pena exportar?
    pub fn recoverable(self) -> bool {
        matches!(
            self,
            Condition::Existing
                | Condition::Excellent
                | Condition::Good
                | Condition::Partial
                | Condition::Doubtful
                | Condition::Unchecked
        )
    }
}

/// Observações que mudam o que esperar do arquivo.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Notes {
    pub encrypted: bool,
    pub compressed: bool,
    /// O mapa de clusters está incompleto: faltam pedaços.
    pub map_incomplete: bool,
    /// O tamanho exato se perdeu.
    pub size_guessed: bool,
    /// A posição dos clusters depois do primeiro é uma suposição (FAT).
    pub chain_guessed: bool,
    pub name_damaged: bool,
    /// Passou pela Lixeira.
    pub recycled: bool,
    /// Nome casado com o conteúdo pelo tamanho exato.
    pub name_matched: bool,
    /// Estrutura percorrida até o fim (busca profunda).
    pub structure_ok: bool,
    /// O começo não é o do tipo esperado.
    pub header_mismatch: bool,
    pub alternate_streams: u8,
}

/// Resultado de amostrar o conteúdo no disco.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Probe {
    pub samples: u8,
    pub zeros: u8,
}

#[derive(Debug, Clone)]
pub struct Item {
    pub key: Key,
    /// Partição a que pertence (índice em `Analysis::parts`).
    pub part: u16,
    /// Pasta (índice em `Analysis::tree`).
    pub node: u32,
    pub name: String,
    pub kind: Kind,
    /// Bytes que dá para entregar.
    pub size: u64,
    /// Tamanho original conhecido por outra fonte, quando diferente.
    pub known_size: u64,
    pub created: FileTime,
    pub modified: FileTime,
    pub accessed: FileTime,
    pub deleted_at: FileTime,
    pub origin: Origin,
    pub content: Content,
    pub condition: Condition,
    /// Quanto do espaço original continua livre (0–100).
    pub free_pct: u8,
    pub notes: Notes,
    pub probe: Probe,
    pub dimensions: Option<(u32, u32)>,
}

impl Item {
    /// Tamanho para mostrar: o original, se o conteúdo se perdeu.
    pub fn shown_size(&self) -> u64 {
        self.size.max(self.known_size)
    }

    pub fn extents(&self) -> &[Extent] {
        match &self.content {
            Content::Extents(e) => e,
            _ => &[],
        }
    }

    /// Primeira posição física do conteúdo.
    pub fn first_offset(&self) -> Option<u64> {
        self.extents().first().and_then(|e| e.at)
    }
}
