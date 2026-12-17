//! Motor NTFS tolerante do Lázaro.
//!
//! Lê o `$MFT` inteiro (registros vivos e apagados), decodifica atributos e runlists,
//! reconstrói caminhos, avalia o estado de cada cluster de um arquivo apagado e lê o
//! conteúdo de qualquer fluxo (residente, não residente, esparso, comprimido LZNT1).
//!
//! Não depende de nenhuma API do sistema: só do contrato `BlockSource`.

#![cfg_attr(
    not(test),
    deny(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::indexing_slicing,
        clippy::panic
    )
)]

pub mod attr;
pub mod bitmap;
pub mod boot;
pub mod index;
pub mod lznt1;
pub mod record;
pub mod recycle;
pub mod runlist;
pub mod scan;
pub mod volume;

#[cfg(any(test, feature = "testvol"))]
pub mod testvol;

use std::fmt;

use lazaro_core::{OutOfBounds, SourceError};

pub use attr::{FileName, StdInfo};
pub use boot::BootSector;
pub use recycle::RecycleInfo;
pub use runlist::Run;
pub use scan::{
    AllocState, AllocSummary, BitmapSource, Catalog, DataStream, DeletedFile, NameTrace,
    ORPHAN_PREFIX, Origin, PathState, RunState, ScanOptions, ScanStage, ScanStats, StreamContent,
    parse_loose,
};
pub use volume::{Ntfs, StreamReport};

#[derive(Debug)]
pub enum NtfsError {
    Source(SourceError),
    NotNtfs(String),
    Corrupt(String),
    Bounds(OutOfBounds),
    /// Erro devolvido pelo consumidor de um fluxo (ex.: falha ao gravar).
    Sink(String),
    /// A varredura foi interrompida a pedido.
    Cancelled,
}

impl fmt::Display for NtfsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NtfsError::Source(e) => write!(f, "{e}"),
            NtfsError::NotNtfs(m) => write!(f, "não é NTFS: {m}"),
            NtfsError::Corrupt(m) => write!(f, "estrutura corrompida: {m}"),
            NtfsError::Bounds(e) => write!(f, "{e}"),
            NtfsError::Sink(m) => write!(f, "{m}"),
            NtfsError::Cancelled => write!(f, "cancelado"),
        }
    }
}

impl std::error::Error for NtfsError {}

impl From<SourceError> for NtfsError {
    fn from(e: SourceError) -> Self {
        NtfsError::Source(e)
    }
}

impl From<OutOfBounds> for NtfsError {
    fn from(e: OutOfBounds) -> Self {
        NtfsError::Bounds(e)
    }
}
