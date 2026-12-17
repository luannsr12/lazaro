//! Tipos-base compartilhados.

use std::fmt;

/// Referência a um registro do `$MFT`: 48 bits de número do registro + 16 bits de sequência.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord, Default)]
pub struct FileRef {
    pub record: u64,
    pub seq: u16,
}

impl FileRef {
    pub const fn from_raw(v: u64) -> Self {
        FileRef {
            record: v & 0x0000_FFFF_FFFF_FFFF,
            seq: (v >> 48) as u16,
        }
    }

    pub const fn to_raw(self) -> u64 {
        (self.record & 0x0000_FFFF_FFFF_FFFF) | ((self.seq as u64) << 48)
    }
}

impl fmt::Display for FileRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}#{}", self.record, self.seq)
    }
}

/// Faixa de bytes `[start, start + len)`.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct ByteRange {
    pub start: u64,
    pub len: u64,
}

impl ByteRange {
    pub fn end(&self) -> u64 {
        self.start.saturating_add(self.len)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fileref_ida_e_volta() {
        let r = FileRef::from_raw(0x0007_0000_0001_4925);
        assert_eq!(r.record, 0x1_4925);
        assert_eq!(r.seq, 7);
        assert_eq!(r.to_raw(), 0x0007_0000_0001_4925);
        assert_eq!(r.to_string(), "84261#7");
    }
}
