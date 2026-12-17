//! Leitura de inteiros little-endian com checagem de limites.

use std::fmt;

/// Tentativa de ler fora do buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutOfBounds {
    pub offset: usize,
    pub len: usize,
    pub size: usize,
}

impl fmt::Display for OutOfBounds {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "leitura fora dos limites: offset {} + {} bytes > {}",
            self.offset, self.len, self.size
        )
    }
}

impl std::error::Error for OutOfBounds {}

/// Acesso a inteiros little-endian que nunca entra em pânico.
pub trait LeBytes {
    fn bytes_at(&self, offset: usize, len: usize) -> Result<&[u8], OutOfBounds>;

    fn array_at<const N: usize>(&self, offset: usize) -> Result<[u8; N], OutOfBounds> {
        let s = self.bytes_at(offset, N)?;
        <[u8; N]>::try_from(s).map_err(|_| OutOfBounds {
            offset,
            len: N,
            size: s.len(),
        })
    }

    fn u8_at(&self, offset: usize) -> Result<u8, OutOfBounds> {
        Ok(u8::from_le_bytes(self.array_at::<1>(offset)?))
    }

    fn i8_at(&self, offset: usize) -> Result<i8, OutOfBounds> {
        Ok(i8::from_le_bytes(self.array_at::<1>(offset)?))
    }

    fn u16_at(&self, offset: usize) -> Result<u16, OutOfBounds> {
        Ok(u16::from_le_bytes(self.array_at::<2>(offset)?))
    }

    fn u32_at(&self, offset: usize) -> Result<u32, OutOfBounds> {
        Ok(u32::from_le_bytes(self.array_at::<4>(offset)?))
    }

    fn u64_at(&self, offset: usize) -> Result<u64, OutOfBounds> {
        Ok(u64::from_le_bytes(self.array_at::<8>(offset)?))
    }

    fn i64_at(&self, offset: usize) -> Result<i64, OutOfBounds> {
        Ok(i64::from_le_bytes(self.array_at::<8>(offset)?))
    }
}

impl LeBytes for [u8] {
    fn bytes_at(&self, offset: usize, len: usize) -> Result<&[u8], OutOfBounds> {
        offset
            .checked_add(len)
            .and_then(|end| self.get(offset..end))
            .ok_or(OutOfBounds {
                offset,
                len,
                size: self.len(),
            })
    }
}

/// Inteiro sem sinal little-endian de 0 a 8 bytes (usado nas runlists do NTFS).
pub fn uint_le(bytes: &[u8]) -> Option<u64> {
    if bytes.len() > 8 {
        return None;
    }
    let mut v: u64 = 0;
    for (i, b) in bytes.iter().enumerate() {
        v |= u64::from(*b) << (8 * i);
    }
    Some(v)
}

/// Inteiro com sinal little-endian de 1 a 8 bytes, com extensão de sinal.
pub fn int_le(bytes: &[u8]) -> Option<i64> {
    let n = bytes.len();
    if n == 0 || n > 8 {
        return None;
    }
    let raw = uint_le(bytes)?;
    if n == 8 {
        return Some(raw as i64);
    }
    let shift = 64 - 8 * n as u32;
    Some(((raw << shift) as i64) >> shift)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leitura_dentro_e_fora() {
        let b = [1u8, 2, 3, 4, 5, 6, 7, 8, 9];
        assert_eq!(b.u16_at(0).unwrap(), 0x0201);
        assert_eq!(b.u32_at(1).unwrap(), 0x05040302);
        assert_eq!(b.u64_at(1).unwrap(), 0x0908070605040302);
        assert!(b.u64_at(2).is_err());
        assert!(b.u8_at(usize::MAX).is_err());
        assert!(b.bytes_at(usize::MAX, 2).is_err());
    }

    #[test]
    fn inteiros_variaveis() {
        assert_eq!(uint_le(&[]), Some(0));
        assert_eq!(uint_le(&[0x34, 0x12]), Some(0x1234));
        assert_eq!(int_le(&[0xFF]), Some(-1));
        assert_eq!(int_le(&[0x00, 0x80]), Some(-32768));
        assert_eq!(int_le(&[0xFF, 0x7F]), Some(32767));
        assert_eq!(int_le(&[0xF0, 0xFF, 0xFF]), Some(-16));
        assert_eq!(int_le(&[]), None);
        assert_eq!(uint_le(&[0; 9]), None);
    }
}
