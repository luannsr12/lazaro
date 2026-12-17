//! FAT12/16/32 e exFAT: pastas, arquivos apagados e mapa de clusters livres.
//!
//! Abre o volume pelo setor de boot (ou pela cópia de segurança), monta o mapa de clusters
//! livres, percorre todas as pastas, vivas e apagadas, e devolve cada entrada com a melhor
//! dedução de onde está o conteúdo.
//!
//! Datas: a FAT guarda a hora local de quem gravou, sem fuso, e o `FileTime` devolvido repete
//! esses campos como se fossem UTC (exibir sem converter). No exFAT o fuso costuma vir
//! gravado; nesse caso o `FileTime` é UTC de verdade.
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

mod boot;
mod dir;
mod exfat_dir;
mod fat_dir;
mod io;
mod table;
mod volume;
mod walk;

#[cfg(any(test, feature = "testvol"))]
pub mod testvol;

#[cfg(test)]
mod tests;

use std::fmt;

use lazaro_core::{ByteRange, FileTime, SourceError};

pub use volume::FatVolume;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FatKind {
    Fat12,
    Fat16,
    Fat32,
    ExFat,
}

impl fmt::Display for FatKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            FatKind::Fat12 => "FAT12",
            FatKind::Fat16 => "FAT16",
            FatKind::Fat32 => "FAT32",
            FatKind::ExFat => "exFAT",
        })
    }
}

#[derive(Debug)]
pub enum FatError {
    Source(SourceError),
    NotFat(String),
    Corrupt(String),
}

impl fmt::Display for FatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FatError::Source(e) => write!(f, "{e}"),
            FatError::NotFat(m) => write!(f, "não é FAT nem exFAT: {m}"),
            FatError::Corrupt(m) => write!(f, "estrutura corrompida: {m}"),
        }
    }
}

impl std::error::Error for FatError {}

impl From<SourceError> for FatError {
    fn from(e: SourceError) -> Self {
        FatError::Source(e)
    }
}

/// Como os clusters de um arquivo apagado foram deduzidos.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChainGuess {
    /// Cadeia lida da FAT (arquivo existente, ou exFAT cuja cadeia sobreviveu).
    Exact,
    /// O próprio volume garante que é contíguo (exFAT `NoFatChain`).
    NoFatChain,
    /// A cadeia se perdeu: assume clusters seguidos a partir do primeiro.
    Contiguous,
    /// Como `Contiguous`, pulando clusters hoje ocupados por outros arquivos. O primeiro
    /// cluster é mantido mesmo quando ocupado, para não deslocar o resto.
    SkippedAllocated,
    /// Não há primeiro cluster utilizável.
    Lost,
}

/// Arquivo ou pasta. Pastas têm `size` 0 e `extents` vazio; nelas, `clusters` é quantos
/// clusters foram lidos como diretório e `Lost` significa que o conteúdo não pôde ser listado.
#[derive(Debug, Clone)]
pub struct FatEntry {
    /// Posição em bytes da entrada de diretório no volume: identificador estável.
    pub id: u64,
    /// Índice da pasta-mãe em `FatScan::entries`; `None` = raiz.
    pub parent: Option<usize>,
    pub name: String,
    /// O primeiro caractere do nome se perdeu (FAT sem nome longo, com `_` no lugar) ou o fim
    /// de um nome longo foi sobrescrito.
    pub name_damaged: bool,
    pub is_dir: bool,
    pub deleted: bool,
    pub size: u64,
    /// Bytes realmente gravados (exFAT `ValidDataLength`); o resto é zero.
    pub valid_len: u64,
    pub created: FileTime,
    pub modified: FileTime,
    pub accessed: FileTime,
    /// Conteúdo em faixas físicas (bytes no volume), em ordem, cobrindo no máximo `size`.
    pub extents: Vec<ByteRange>,
    pub clusters: u64,
    /// Destes, quantos estão livres hoje.
    pub free: u64,
    /// Num arquivo vazio é `Exact`: não há o que deduzir.
    pub guess: ChainGuess,
}

#[derive(Debug, Default, Clone)]
pub struct FatScan {
    /// Contém todas as entradas pedidas e toda pasta (viva ou apagada) necessária como mãe.
    pub entries: Vec<FatEntry>,
    pub dirs_read: u64,
    pub unreadable_bytes: u64,
}
