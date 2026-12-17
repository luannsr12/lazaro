//! Contrato de fonte de blocos, somente leitura.
//!
//! Não existe operação de escrita neste trait. Quem precisa gravar usa `lazaro-sink`, que
//! não tem acesso às fontes.

use std::fmt;

use crate::types::ByteRange;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceErrorKind {
    /// Leitura além do fim da fonte.
    OutOfRange,
    /// Dispositivo desconectado ou não pronto (ex.: HD USB que caiu).
    NotConnected,
    /// Erro de mídia (CRC, setor ruim).
    Media,
    /// Sem permissão (ex.: falta elevação).
    AccessDenied,
    /// Recusa de segurança (ex.: handle com direito de escrita).
    Unsafe,
    /// Outro erro de E/S.
    Io,
}

#[derive(Debug, Clone)]
pub struct SourceError {
    pub kind: SourceErrorKind,
    /// Código Win32, quando houver.
    pub code: Option<u32>,
    pub message: String,
}

impl SourceError {
    pub fn new(kind: SourceErrorKind, message: impl Into<String>) -> Self {
        SourceError {
            kind,
            code: None,
            message: message.into(),
        }
    }

    pub fn with_code(kind: SourceErrorKind, code: u32, message: impl Into<String>) -> Self {
        SourceError {
            kind,
            code: Some(code),
            message: message.into(),
        }
    }
}

impl fmt::Display for SourceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.code {
            Some(c) => write!(f, "{} (código {c})", self.message),
            None => write!(f, "{}", self.message),
        }
    }
}

impl std::error::Error for SourceError {}

/// Fonte de blocos somente leitura: volume, disco, snapshot ou imagem.
pub trait BlockSource: Send + Sync {
    /// Bytes endereçáveis.
    fn len(&self) -> u64;

    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Setor lógico (512 ou 4096).
    fn sector_size(&self) -> u32;

    /// Lê exatamente `buf.len()` bytes a partir de `offset`. Implementações lidam com
    /// alinhamento internamente; quem chama pode pedir qualquer faixa.
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), SourceError>;

    /// Descrição curta para mensagens.
    fn describe(&self) -> String;
}

impl<T: BlockSource + ?Sized> BlockSource for Box<T> {
    fn len(&self) -> u64 {
        (**self).len()
    }
    fn sector_size(&self) -> u32 {
        (**self).sector_size()
    }
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), SourceError> {
        (**self).read_at(offset, buf)
    }
    fn describe(&self) -> String {
        (**self).describe()
    }
}

/// Leitura tolerante a setores ruins: tenta a faixa inteira (com uma nova tentativa); se a
/// mídia falhar, lê setor a setor, preenche com zero os setores ilegíveis e devolve essas
/// faixas. Desconexão, falta de permissão e leitura fora do limite são propagadas.
pub fn read_tolerant(
    src: &dyn BlockSource,
    offset: u64,
    buf: &mut [u8],
) -> Result<Vec<ByteRange>, SourceError> {
    let first = src.read_at(offset, buf);
    let err = match first {
        Ok(()) => return Ok(Vec::new()),
        Err(e) => e,
    };
    if !matches!(err.kind, SourceErrorKind::Media | SourceErrorKind::Io) {
        return Err(err);
    }
    if src.read_at(offset, buf).is_ok() {
        return Ok(Vec::new());
    }
    let sector = u64::from(src.sector_size().max(512));
    let mut bad: Vec<ByteRange> = Vec::new();
    let mut pos: usize = 0;
    while pos < buf.len() {
        let abs = offset + pos as u64;
        // alinha o fim deste pedaço à próxima fronteira de setor
        let to_boundary = (sector - (abs % sector)) as usize;
        let n = to_boundary.min(buf.len() - pos);
        let chunk = match buf.get_mut(pos..pos + n) {
            Some(c) => c,
            None => break,
        };
        match src.read_at(abs, chunk) {
            Ok(()) => {}
            Err(e) if matches!(e.kind, SourceErrorKind::Media | SourceErrorKind::Io) => {
                chunk.fill(0);
                match bad.last_mut() {
                    Some(last) if last.end() == abs => last.len += n as u64,
                    _ => bad.push(ByteRange {
                        start: abs,
                        len: n as u64,
                    }),
                }
            }
            Err(e) => return Err(e),
        }
        pos += n;
    }
    Ok(bad)
}

/// Fonte em memória (testes e dados já carregados).
pub struct MemSource {
    data: Vec<u8>,
    sector: u32,
    name: String,
}

impl MemSource {
    pub fn new(data: Vec<u8>, sector: u32, name: impl Into<String>) -> Self {
        MemSource {
            data,
            sector,
            name: name.into(),
        }
    }
}

impl BlockSource for MemSource {
    fn len(&self) -> u64 {
        self.data.len() as u64
    }
    fn sector_size(&self) -> u32 {
        self.sector
    }
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), SourceError> {
        let start = usize::try_from(offset)
            .map_err(|_| SourceError::new(SourceErrorKind::OutOfRange, "offset além do fim"))?;
        let src = start
            .checked_add(buf.len())
            .and_then(|end| self.data.get(start..end))
            .ok_or_else(|| SourceError::new(SourceErrorKind::OutOfRange, "leitura além do fim"))?;
        buf.copy_from_slice(src);
        Ok(())
    }
    fn describe(&self) -> String {
        self.name.clone()
    }
}

/// Janela `[offset, offset + len)` de outra fonte (ex.: uma partição dentro de um disco).
pub struct OffsetSource {
    inner: Box<dyn BlockSource>,
    offset: u64,
    len: u64,
}

impl OffsetSource {
    pub fn new(
        inner: Box<dyn BlockSource>,
        offset: u64,
        len: Option<u64>,
    ) -> Result<Self, SourceError> {
        let total = inner.len();
        if offset > total {
            return Err(SourceError::new(
                SourceErrorKind::OutOfRange,
                "offset além do fim da fonte",
            ));
        }
        let max = total - offset;
        let len = len.unwrap_or(max).min(max);
        Ok(OffsetSource { inner, offset, len })
    }
}

impl BlockSource for OffsetSource {
    fn len(&self) -> u64 {
        self.len
    }
    fn sector_size(&self) -> u32 {
        self.inner.sector_size()
    }
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), SourceError> {
        let end = offset
            .checked_add(buf.len() as u64)
            .ok_or_else(|| SourceError::new(SourceErrorKind::OutOfRange, "overflow de offset"))?;
        if end > self.len {
            return Err(SourceError::new(
                SourceErrorKind::OutOfRange,
                "leitura além do fim da janela",
            ));
        }
        self.inner.read_at(self.offset + offset, buf)
    }
    fn describe(&self) -> String {
        format!("{} (+{} bytes)", self.inner.describe(), self.offset)
    }
}

/// Janela `[offset, offset + len)` de uma fonte emprestada (uma partição, por exemplo).
#[derive(Clone, Copy)]
pub struct View<'a> {
    inner: &'a dyn BlockSource,
    offset: u64,
    len: u64,
}

impl<'a> View<'a> {
    /// Recorta a janela ao tamanho da fonte.
    pub fn new(inner: &'a dyn BlockSource, offset: u64, len: u64) -> View<'a> {
        let offset = offset.min(inner.len());
        View {
            inner,
            offset,
            len: len.min(inner.len() - offset),
        }
    }
}

impl BlockSource for View<'_> {
    fn len(&self) -> u64 {
        self.len
    }

    fn sector_size(&self) -> u32 {
        self.inner.sector_size()
    }

    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), SourceError> {
        offset
            .checked_add(buf.len() as u64)
            .filter(|&e| e <= self.len)
            .ok_or_else(|| {
                SourceError::new(SourceErrorKind::OutOfRange, "leitura além do fim da janela")
            })?;
        self.inner.read_at(self.offset + offset, buf)
    }

    fn describe(&self) -> String {
        format!("{} (+{} bytes)", self.inner.describe(), self.offset)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Fonte com setores ruins simulados.
    struct Flaky {
        inner: MemSource,
        bad_sectors: Vec<u64>,
        calls: Mutex<u32>,
    }

    impl BlockSource for Flaky {
        fn len(&self) -> u64 {
            self.inner.len()
        }
        fn sector_size(&self) -> u32 {
            512
        }
        fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), SourceError> {
            *self.calls.lock().unwrap() += 1;
            let first = offset / 512;
            let last = (offset + buf.len() as u64 - 1) / 512;
            if self.bad_sectors.iter().any(|s| (first..=last).contains(s)) {
                return Err(SourceError::new(SourceErrorKind::Media, "setor ruim"));
            }
            self.inner.read_at(offset, buf)
        }
        fn describe(&self) -> String {
            "flaky".into()
        }
    }

    #[test]
    fn memsource_limites() {
        let m = MemSource::new(vec![7u8; 1024], 512, "m");
        let mut b = [0u8; 16];
        m.read_at(1008, &mut b).unwrap();
        assert!(m.read_at(1009, &mut b).is_err());
        assert!(m.read_at(u64::MAX, &mut b).is_err());
    }

    #[test]
    fn tolerante_isola_setores_ruins() {
        let data: Vec<u8> = (0..4096u32).map(|i| (i % 251) as u8).collect();
        let f = Flaky {
            inner: MemSource::new(data.clone(), 512, "x"),
            bad_sectors: vec![2, 3, 6],
            calls: Mutex::new(0),
        };
        let mut buf = vec![0xAAu8; 4096];
        let bad = read_tolerant(&f, 0, &mut buf).unwrap();
        assert_eq!(
            bad,
            vec![
                ByteRange {
                    start: 1024,
                    len: 1024
                },
                ByteRange {
                    start: 3072,
                    len: 512
                }
            ]
        );
        assert_eq!(&buf[..1024], &data[..1024]);
        assert!(buf[1024..2048].iter().all(|&b| b == 0));
        assert_eq!(&buf[2048..3072], &data[2048..3072]);
    }

    #[test]
    fn offset_source() {
        let m = MemSource::new((0..=255u8).collect(), 1, "m");
        let o = OffsetSource::new(Box::new(m), 100, Some(10)).unwrap();
        let mut b = [0u8; 10];
        o.read_at(0, &mut b).unwrap();
        assert_eq!(b[0], 100);
        assert!(o.read_at(1, &mut b).is_err());
    }
}
