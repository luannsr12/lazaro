//! Buffer com endereço alinhado, exigido por leituras com `FILE_FLAG_NO_BUFFERING`.

use std::alloc::{Layout, alloc_zeroed, dealloc};
use std::ptr::NonNull;

pub struct AlignedBuf {
    ptr: NonNull<u8>,
    len: usize,
    layout: Layout,
}

// SAFETY: o buffer é dono exclusivo da memória; não há aliasing.
unsafe impl Send for AlignedBuf {}

impl AlignedBuf {
    /// Buffer zerado de `len` bytes (mínimo 1) alinhado a `align` (potência de 2).
    pub fn new(len: usize, align: usize) -> Option<Self> {
        let len = len.max(1);
        let layout = Layout::from_size_align(len, align).ok()?;
        // SAFETY: layout tem tamanho > 0.
        let raw = unsafe { alloc_zeroed(layout) };
        let ptr = NonNull::new(raw)?;
        Some(AlignedBuf { ptr, len, layout })
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn as_slice(&self) -> &[u8] {
        // SAFETY: ptr válido para len bytes, inicializados (zerados) na alocação.
        unsafe { std::slice::from_raw_parts(self.ptr.as_ptr(), self.len) }
    }

    pub fn as_mut_slice(&mut self) -> &mut [u8] {
        // SAFETY: idem, e &mut self garante exclusividade.
        unsafe { std::slice::from_raw_parts_mut(self.ptr.as_ptr(), self.len) }
    }
}

impl Drop for AlignedBuf {
    fn drop(&mut self) {
        // SAFETY: alocado com este mesmo layout.
        unsafe { dealloc(self.ptr.as_ptr(), self.layout) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alinhamento() {
        let mut b = AlignedBuf::new(10_000, 4096).unwrap();
        assert_eq!(b.as_slice().as_ptr() as usize % 4096, 0);
        assert!(b.as_slice().iter().all(|&x| x == 0));
        b.as_mut_slice()[9_999] = 1;
        assert_eq!(b.len(), 10_000);
        assert!(AlignedBuf::new(16, 3).is_none());
    }
}
