//! Base do Lázaro: tipos compartilhados, leitura de bytes com checagem de limites e o
//! contrato [`BlockSource`] que separa os parsers (puros) das fontes concretas (Win32,
//! imagens, memória).
//!
//! Regra deste crate e dos parsers: dado lido do disco é entrada hostil. Nada aqui pode
//! entrar em pânico por causa de um byte corrompido.

#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::indexing_slicing,
        clippy::panic
    )
)]

pub mod bytes;
pub mod magic;
pub mod source;
pub mod text;
pub mod time;
pub mod types;

pub use bytes::{LeBytes, OutOfBounds};
pub use source::{
    BlockSource, MemSource, OffsetSource, SourceError, SourceErrorKind, View, read_tolerant,
};
pub use time::{DateTimeUtc, FileTime};
pub use types::{ByteRange, FileRef};
