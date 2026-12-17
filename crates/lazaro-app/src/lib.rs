//! Motor do Lázaro. Reúne os leitores (NTFS, FAT/exFAT, busca por conteúdo) num modelo só:
//! uma [`Analysis`] com pastas navegáveis e arquivos cuja condição foi conferida lendo o
//! disco. A janela e a linha de comando são clientes finos deste crate.

pub mod analyze;
pub mod deep;
pub mod explain;
pub mod export;
pub mod fmt;
pub mod kinds;
pub mod location;
pub mod model;
pub mod partition;
pub mod probe;
pub mod read;
pub mod tree;
pub mod view;

pub use analyze::{Analysis, AnalyzeOptions, Stage, analyze};
pub use kinds::Kind;
pub use location::{Location, OpenError};
pub use model::{Condition, Content, Extent, Item, Key, Origin};
pub use view::{Filter, Row, Show, SortKey, View};
