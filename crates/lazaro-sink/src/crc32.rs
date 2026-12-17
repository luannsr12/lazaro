//! CRC-32 (IEEE), oito bytes por vez.

const fn tables() -> [[u32; 256]; 8] {
    let mut t = [[0u32; 256]; 8];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
            k += 1;
        }
        t[0][i] = c;
        i += 1;
    }
    let mut n = 1;
    while n < 8 {
        let mut i = 0;
        while i < 256 {
            let p = t[n - 1][i];
            t[n][i] = t[0][(p & 0xFF) as usize] ^ (p >> 8);
            i += 1;
        }
        n += 1;
    }
    t
}

static T: [[u32; 256]; 8] = tables();

#[derive(Debug, Clone, Copy)]
pub struct Crc32(u32);

impl Default for Crc32 {
    fn default() -> Self {
        Crc32::new()
    }
}

impl Crc32 {
    pub fn new() -> Crc32 {
        Crc32(!0)
    }

    // Os índices são bytes (0–255) em tabelas de 256 posições: sempre válidos.
    #[allow(clippy::indexing_slicing)]
    pub fn update(&mut self, data: &[u8]) {
        let mut c = self.0;
        let mut it = data.chunks_exact(8);
        for b in &mut it {
            let lo = c ^ u32::from_le_bytes([b[0], b[1], b[2], b[3]]);
            c = T[7][(lo & 0xFF) as usize]
                ^ T[6][(lo >> 8 & 0xFF) as usize]
                ^ T[5][(lo >> 16 & 0xFF) as usize]
                ^ T[4][(lo >> 24) as usize]
                ^ T[3][b[4] as usize]
                ^ T[2][b[5] as usize]
                ^ T[1][b[6] as usize]
                ^ T[0][b[7] as usize];
        }
        for &b in it.remainder() {
            c = T[0][((c ^ u32::from(b)) & 0xFF) as usize] ^ (c >> 8);
        }
        self.0 = c;
    }

    pub fn finish(self) -> u32 {
        !self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valor_conhecido() {
        let mut c = Crc32::new();
        c.update(b"1234");
        c.update(b"56789");
        assert_eq!(c.finish(), 0xCBF4_3926);
        let mut a = Crc32::new();
        let mut b = Crc32::new();
        let data: Vec<u8> = (0..1000u32).map(|i| (i * 7) as u8).collect();
        a.update(&data);
        for x in &data {
            b.update(&[*x]);
        }
        assert_eq!(a.finish(), b.finish());
    }
}
