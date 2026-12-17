//! Fontes e consultas Win32. Tudo aqui é somente leitura.

pub mod diag;
pub(crate) mod ffi;
pub mod volume;

use std::ffi::c_void;
use std::path::Path;

use lazaro_core::{SourceError, SourceErrorKind};

use ffi::*;

/// Handle Win32 fechado no `Drop`.
pub(crate) struct Handle(pub(crate) HANDLE);

// SAFETY: handles de arquivo/dispositivo podem ser usados de várias threads; as leituras
// usam OVERLAPPED com offset explícito (não dependem do ponteiro de arquivo compartilhado).
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: handle válido obtido de CreateFileW.
        unsafe {
            CloseHandle(self.0);
        }
    }
}

pub(crate) fn last_error() -> u32 {
    // SAFETY: sem pré-condições.
    unsafe { GetLastError() }
}

pub(crate) fn map_error(code: u32, context: &str) -> SourceError {
    let (kind, what) = match code {
        ERROR_ACCESS_DENIED => (
            SourceErrorKind::AccessDenied,
            "acesso negado (a leitura bruta de volume exige executar como administrador)",
        ),
        ERROR_NOT_READY | ERROR_NO_SUCH_DEVICE | ERROR_DEVICE_NOT_CONNECTED => (
            SourceErrorKind::NotConnected,
            "dispositivo desconectado ou não pronto",
        ),
        ERROR_CRC | ERROR_SECTOR_NOT_FOUND | ERROR_DEVICE_HARDWARE_ERROR | ERROR_IO_DEVICE => {
            (SourceErrorKind::Media, "erro de mídia")
        }
        ERROR_HANDLE_EOF => (SourceErrorKind::OutOfRange, "leitura além do fim"),
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => (SourceErrorKind::Io, "não encontrado"),
        _ => (SourceErrorKind::Io, "erro de E/S"),
    };
    SourceError::with_code(kind, code, format!("{context}: {what}"))
}

/// Abre um caminho com `GENERIC_READ` (ou sem nenhum direito, se `query_only`) e confere,
/// pelos direitos efetivamente concedidos, que o handle não pode escrever.
pub(crate) fn open_read_only(
    path: &str,
    flags: u32,
    query_only: bool,
) -> Result<Handle, SourceError> {
    let w = wide(path);
    let access = if query_only { 0 } else { GENERIC_READ };
    // SAFETY: w é terminado em zero; demais parâmetros são valores simples.
    let h = unsafe {
        CreateFileW(
            w.as_ptr(),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            std::ptr::null_mut(),
            OPEN_EXISTING,
            flags,
            0,
        )
    };
    if h == INVALID_HANDLE_VALUE {
        return Err(map_error(last_error(), &format!("abrindo {path}")));
    }
    let handle = Handle(h);
    verify_no_write_rights(handle.0)?;
    Ok(handle)
}

/// Invariante I1: aborta se o handle tiver qualquer direito de modificação. Falha fechada:
/// se não for possível consultar, também recusa.
pub(crate) fn verify_no_write_rights(h: HANDLE) -> Result<(), SourceError> {
    let mut info = PUBLIC_OBJECT_BASIC_INFORMATION::default();
    let mut ret = 0u32;
    // SAFETY: buffer do tamanho da estrutura; handle válido.
    let status = unsafe {
        NtQueryObject(
            h,
            OBJECT_BASIC_INFORMATION_CLASS,
            (&mut info as *mut PUBLIC_OBJECT_BASIC_INFORMATION).cast::<c_void>(),
            std::mem::size_of::<PUBLIC_OBJECT_BASIC_INFORMATION>() as u32,
            &mut ret,
        )
    };
    if status < 0 {
        return Err(SourceError::new(
            SourceErrorKind::Unsafe,
            format!(
                "não foi possível verificar os direitos do handle (NTSTATUS 0x{:08X}); recusando",
                status as u32
            ),
        ));
    }
    if info.GrantedAccess & WRITE_RIGHTS_MASK != 0 {
        return Err(SourceError::new(
            SourceErrorKind::Unsafe,
            format!(
                "handle da origem tem direito de escrita (0x{:08X}); recusando por segurança",
                info.GrantedAccess
            ),
        ));
    }
    Ok(())
}

/// DeviceIoControl com entrada e saída tipadas.
pub(crate) fn ioctl<I, O>(
    h: &Handle,
    code: u32,
    input: Option<&I>,
    output: &mut O,
) -> Result<u32, u32> {
    let (in_ptr, in_len) = match input {
        Some(i) => (
            (i as *const I).cast::<c_void>(),
            std::mem::size_of::<I>() as u32,
        ),
        None => (std::ptr::null(), 0),
    };
    let mut ret = 0u32;
    // SAFETY: ponteiros válidos com os tamanhos informados.
    let ok = unsafe {
        DeviceIoControl(
            h.0,
            code,
            in_ptr,
            in_len,
            (output as *mut O).cast::<c_void>(),
            std::mem::size_of::<O>() as u32,
            &mut ret,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 { Err(last_error()) } else { Ok(ret) }
}

/// Consulta booleana de STORAGE_PROPERTY (TRIM, penalidade de busca).
pub(crate) fn query_bool_property(h: &Handle, property: u32) -> Option<bool> {
    let q = STORAGE_PROPERTY_QUERY {
        PropertyId: property,
        QueryType: PROPERTY_STANDARD_QUERY,
        AdditionalParameters: [0; 4],
    };
    let mut d = DEVICE_BOOL_DESCRIPTOR::default();
    match ioctl(h, IOCTL_STORAGE_QUERY_PROPERTY, Some(&q), &mut d) {
        Ok(n) if n >= 9 => Some(d.Value != 0),
        _ => None,
    }
}

pub(crate) fn query_device_number(h: &Handle) -> Option<u32> {
    let mut d = STORAGE_DEVICE_NUMBER::default();
    ioctl::<(), _>(h, IOCTL_STORAGE_GET_DEVICE_NUMBER, None, &mut d)
        .ok()
        .map(|_| d.DeviceNumber)
}

/// GUID do volume que contém `path` (ex.: `\\?\Volume{...}\`). Funciona sem elevação.
pub fn volume_guid_for_path(path: &Path) -> Option<String> {
    let p = path.to_string_lossy();
    let w = wide(&p);
    let mut mount = vec![0u16; 1024];
    // SAFETY: buffers com tamanho informado.
    let ok = unsafe { GetVolumePathNameW(w.as_ptr(), mount.as_mut_ptr(), mount.len() as u32) };
    if ok == 0 {
        return None;
    }
    let mut guid = vec![0u16; 128];
    // SAFETY: mount terminado em zero pela API.
    let ok = unsafe {
        GetVolumeNameForVolumeMountPointW(mount.as_ptr(), guid.as_mut_ptr(), guid.len() as u32)
    };
    if ok == 0 {
        return None;
    }
    Some(from_wide(&guid).to_ascii_lowercase())
}

/// Número do disco físico em que fica o volume `\\?\Volume{...}\`.
pub fn device_number_of_volume(guid: &str) -> Option<u32> {
    let h = open_read_only(guid.trim_end_matches('\\'), 0, true).ok()?;
    query_device_number(&h)
}

/// Bytes livres disponíveis para o usuário no volume que contém `path` (que deve existir).
pub fn free_space_for_path(path: &Path) -> Option<u64> {
    let w = wide(&path.to_string_lossy());
    let (mut avail, mut total, mut free) = (0u64, 0u64, 0u64);
    // SAFETY: caminho terminado em zero e ponteiros para u64 válidos.
    let ok = unsafe { GetDiskFreeSpaceExW(w.as_ptr(), &mut avail, &mut total, &mut free) };
    if ok == 0 { None } else { Some(avail) }
}

/// Sistema de arquivos ("NTFS", "FAT32"…) do volume que contém `path`.
pub fn filesystem_of_path(path: &Path) -> Option<String> {
    let w = wide(&path.to_string_lossy());
    let mut mount = vec![0u16; 1024];
    let mut name = [0u16; 64];
    // SAFETY: buffers com tamanho informado; os parâmetros opcionais podem ser nulos.
    let ok = unsafe {
        GetVolumePathNameW(w.as_ptr(), mount.as_mut_ptr(), mount.len() as u32) != 0
            && GetVolumeInformationW(
                mount.as_ptr(),
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                name.as_mut_ptr(),
                name.len() as u32,
            ) != 0
    };
    ok.then(|| from_wide(&name))
}

/// Memória física disponível, em bytes.
pub fn available_memory() -> Option<u64> {
    let mut m = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: estrutura com dwLength preenchido.
    let ok = unsafe { GlobalMemoryStatusEx(&mut m) } != 0;
    ok.then_some(m.ullAvailPhys)
}

/// Converte para a hora local do computador (com horário de verão da época).
pub fn to_local(t: lazaro_core::FileTime) -> lazaro_core::FileTime {
    let mut utc = SYSTEMTIME::default();
    let mut local = SYSTEMTIME::default();
    let mut out = 0u64;
    // SAFETY: ponteiros para estruturas válidas; fuso nulo = o atual.
    let ok = unsafe {
        FileTimeToSystemTime(&t.0, &mut utc) != 0
            && SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) != 0
            && SystemTimeToFileTime(&local, &mut out) != 0
    };
    if ok { lazaro_core::FileTime(out) } else { t }
}

/// Converte uma hora local sem fuso (como as do FAT) para UTC.
pub fn from_local(t: lazaro_core::FileTime) -> lazaro_core::FileTime {
    let mut local = SYSTEMTIME::default();
    let mut utc = SYSTEMTIME::default();
    let mut out = 0u64;
    // SAFETY: ponteiros para estruturas válidas; fuso nulo = o atual.
    let ok = unsafe {
        FileTimeToSystemTime(&t.0, &mut local) != 0
            && TzSpecificLocalTimeToSystemTime(std::ptr::null(), &local, &mut utc) != 0
            && SystemTimeToFileTime(&utc, &mut out) != 0
    };
    if ok { lazaro_core::FileTime(out) } else { t }
}

/// Agora, em UTC.
pub fn now() -> lazaro_core::FileTime {
    let mut t = 0u64;
    // SAFETY: ponteiro válido.
    unsafe { GetSystemTimeAsFileTime(&mut t) };
    lazaro_core::FileTime(t)
}

/// GUID do volume montado na letra informada.
pub fn volume_guid_for_letter(letter: char) -> Option<String> {
    volume_guid_for_path(Path::new(&format!("{}:\\", letter.to_ascii_uppercase())))
}
