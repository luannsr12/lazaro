//! FFI Win32 declarada à mão: SOMENTE funções de leitura e consulta.
//!
//! Regras (verificadas pelo teste `superficie_ffi` em `lib.rs`):
//! - nenhuma função de escrita é declarada aqui;
//! - os únicos códigos IOCTL/FSCTL presentes são os da lista travada pelo teste
//!   (`docs/02-arquitetura.md`, regra 1).

#![allow(
    non_snake_case,
    non_camel_case_types,
    clippy::upper_case_acronyms,
    dead_code
)]

use std::ffi::c_void;

pub type HANDLE = isize;
pub type BOOL = i32;
pub const INVALID_HANDLE_VALUE: HANDLE = -1;

// --- direitos, compartilhamento e flags de abertura ---------------------------------------
pub const GENERIC_READ: u32 = 0x8000_0000;
pub const FILE_SHARE_READ: u32 = 0x0000_0001;
pub const FILE_SHARE_WRITE: u32 = 0x0000_0002;
pub const OPEN_EXISTING: u32 = 3;
pub const FILE_FLAG_NO_BUFFERING: u32 = 0x2000_0000;

/// Qualquer um destes bits em `GrantedAccess` torna o handle inaceitável como origem.
pub const WRITE_RIGHTS_MASK: u32 = 0x0000_0002 // FILE_WRITE_DATA
    | 0x0000_0004 // FILE_APPEND_DATA
    | 0x0000_0010 // FILE_WRITE_EA
    | 0x0000_0040 // FILE_DELETE_CHILD
    | 0x0000_0100 // FILE_WRITE_ATTRIBUTES
    | 0x0001_0000 // DELETE
    | 0x0004_0000 // WRITE_DAC
    | 0x0008_0000 // WRITE_OWNER
    | 0x1000_0000 // GENERIC_ALL
    | 0x4000_0000; // GENERIC_WRITE

// --- lista branca de IOCTL/FSCTL (todos só consultam ou leem) ---------------------------------
pub const IOCTL_DISK_GET_DRIVE_GEOMETRY: u32 = 0x0007_0000;
pub const IOCTL_DISK_GET_DRIVE_GEOMETRY_EX: u32 = 0x0007_00A0;
pub const IOCTL_DISK_GET_LENGTH_INFO: u32 = 0x0007_405C;
pub const IOCTL_STORAGE_QUERY_PROPERTY: u32 = 0x002D_1400;
pub const IOCTL_STORAGE_GET_DEVICE_NUMBER: u32 = 0x002D_1080;
pub const FSCTL_ALLOW_EXTENDED_DASD_IO: u32 = 0x0009_0083;
pub const FSCTL_GET_VOLUME_BITMAP: u32 = 0x0009_006F;

// --- STORAGE_PROPERTY_ID --------------------------------------------------------------------
pub const STORAGE_DEVICE_PROPERTY: u32 = 0;
pub const STORAGE_DEVICE_SEEK_PENALTY_PROPERTY: u32 = 7;
pub const STORAGE_DEVICE_TRIM_PROPERTY: u32 = 8;
pub const PROPERTY_STANDARD_QUERY: u32 = 0;

// --- tipos de unidade (GetDriveTypeW) ---------------------------------------------------------
pub const DRIVE_REMOVABLE: u32 = 2;
pub const DRIVE_FIXED: u32 = 3;
pub const DRIVE_REMOTE: u32 = 4;
pub const DRIVE_CDROM: u32 = 5;
pub const DRIVE_RAMDISK: u32 = 6;

// --- códigos de erro ---------------------------------------------------------------------------
pub const ERROR_FILE_NOT_FOUND: u32 = 2;
pub const ERROR_PATH_NOT_FOUND: u32 = 3;
pub const ERROR_ACCESS_DENIED: u32 = 5;
pub const ERROR_NOT_READY: u32 = 21;
pub const ERROR_CRC: u32 = 23;
pub const ERROR_SECTOR_NOT_FOUND: u32 = 27;
pub const ERROR_HANDLE_EOF: u32 = 38;
pub const ERROR_INVALID_PARAMETER: u32 = 87;
pub const ERROR_MORE_DATA: u32 = 234;
pub const ERROR_NO_SUCH_DEVICE: u32 = 433;
pub const ERROR_DEVICE_HARDWARE_ERROR: u32 = 483;
pub const ERROR_IO_DEVICE: u32 = 1117;
pub const ERROR_DEVICE_NOT_CONNECTED: u32 = 1167;

#[repr(C)]
pub struct OVERLAPPED {
    pub Internal: usize,
    pub InternalHigh: usize,
    pub Offset: u32,
    pub OffsetHigh: u32,
    pub hEvent: HANDLE,
}

#[repr(C)]
#[derive(Default)]
pub struct DISK_GEOMETRY {
    pub Cylinders: i64,
    pub MediaType: u32,
    pub TracksPerCylinder: u32,
    pub SectorsPerTrack: u32,
    pub BytesPerSector: u32,
}

#[repr(C)]
pub struct DISK_GEOMETRY_EX {
    pub Geometry: DISK_GEOMETRY,
    pub DiskSize: i64,
    pub Data: [u8; 256],
}

/// Cabeçalho de STORAGE_DEVICE_DESCRIPTOR seguido das cadeias de texto.
#[repr(C)]
pub struct STORAGE_DEVICE_DESCRIPTOR {
    pub Version: u32,
    pub Size: u32,
    pub DeviceType: u8,
    pub DeviceTypeModifier: u8,
    pub RemovableMedia: u8,
    pub CommandQueueing: u8,
    pub VendorIdOffset: u32,
    pub ProductIdOffset: u32,
    pub ProductRevisionOffset: u32,
    pub SerialNumberOffset: u32,
    pub BusType: u32,
    pub RawPropertiesLength: u32,
    pub Raw: [u8; 1024],
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct SYSTEMTIME {
    pub wYear: u16,
    pub wMonth: u16,
    pub wDayOfWeek: u16,
    pub wDay: u16,
    pub wHour: u16,
    pub wMinute: u16,
    pub wSecond: u16,
    pub wMilliseconds: u16,
}

#[repr(C)]
#[derive(Default)]
pub struct GET_LENGTH_INFORMATION {
    pub Length: i64,
}

#[repr(C)]
pub struct STORAGE_PROPERTY_QUERY {
    pub PropertyId: u32,
    pub QueryType: u32,
    pub AdditionalParameters: [u8; 4],
}

/// Formato comum de DEVICE_TRIM_DESCRIPTOR e DEVICE_SEEK_PENALTY_DESCRIPTOR.
#[repr(C)]
#[derive(Default)]
pub struct DEVICE_BOOL_DESCRIPTOR {
    pub Version: u32,
    pub Size: u32,
    pub Value: u8,
    pub _pad: [u8; 3],
}

#[repr(C)]
#[derive(Default)]
pub struct STORAGE_DEVICE_NUMBER {
    pub DeviceType: u32,
    pub DeviceNumber: u32,
    pub PartitionNumber: u32,
}

#[repr(C)]
#[derive(Default)]
pub struct PUBLIC_OBJECT_BASIC_INFORMATION {
    pub Attributes: u32,
    pub GrantedAccess: u32,
    pub HandleCount: u32,
    pub PointerCount: u32,
    pub Reserved: [u32; 10],
}

pub const OBJECT_BASIC_INFORMATION_CLASS: u32 = 0;

#[link(name = "kernel32")]
unsafe extern "system" {
    pub fn CreateFileW(
        lpFileName: *const u16,
        dwDesiredAccess: u32,
        dwShareMode: u32,
        lpSecurityAttributes: *mut c_void,
        dwCreationDisposition: u32,
        dwFlagsAndAttributes: u32,
        hTemplateFile: HANDLE,
    ) -> HANDLE;

    pub fn ReadFile(
        hFile: HANDLE,
        lpBuffer: *mut u8,
        nNumberOfBytesToRead: u32,
        lpNumberOfBytesRead: *mut u32,
        lpOverlapped: *mut OVERLAPPED,
    ) -> BOOL;

    pub fn DeviceIoControl(
        hDevice: HANDLE,
        dwIoControlCode: u32,
        lpInBuffer: *const c_void,
        nInBufferSize: u32,
        lpOutBuffer: *mut c_void,
        nOutBufferSize: u32,
        lpBytesReturned: *mut u32,
        lpOverlapped: *mut OVERLAPPED,
    ) -> BOOL;

    pub fn CloseHandle(hObject: HANDLE) -> BOOL;

    pub fn GetLastError() -> u32;

    pub fn GetLogicalDrives() -> u32;

    pub fn GetDriveTypeW(lpRootPathName: *const u16) -> u32;

    pub fn GetVolumeInformationW(
        lpRootPathName: *const u16,
        lpVolumeNameBuffer: *mut u16,
        nVolumeNameSize: u32,
        lpVolumeSerialNumber: *mut u32,
        lpMaximumComponentLength: *mut u32,
        lpFileSystemFlags: *mut u32,
        lpFileSystemNameBuffer: *mut u16,
        nFileSystemNameSize: u32,
    ) -> BOOL;

    pub fn GetDiskFreeSpaceExW(
        lpDirectoryName: *const u16,
        lpFreeBytesAvailableToCaller: *mut u64,
        lpTotalNumberOfBytes: *mut u64,
        lpTotalNumberOfFreeBytes: *mut u64,
    ) -> BOOL;

    pub fn GetVolumePathNameW(
        lpszFileName: *const u16,
        lpszVolumePathName: *mut u16,
        cchBufferLength: u32,
    ) -> BOOL;

    pub fn GetVolumeNameForVolumeMountPointW(
        lpszVolumeMountPoint: *const u16,
        lpszVolumeName: *mut u16,
        cchBufferLength: u32,
    ) -> BOOL;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    pub fn QueryDosDeviceW(lpDeviceName: *const u16, lpTargetPath: *mut u16, ucchMax: u32) -> u32;
    pub fn FindFirstVolumeW(lpszVolumeName: *mut u16, cchBufferLength: u32) -> HANDLE;
    pub fn FindNextVolumeW(
        hFindVolume: HANDLE,
        lpszVolumeName: *mut u16,
        cchBufferLength: u32,
    ) -> BOOL;
    pub fn FindVolumeClose(hFindVolume: HANDLE) -> BOOL;
    pub fn FileTimeToSystemTime(lpFileTime: *const u64, lpSystemTime: *mut SYSTEMTIME) -> BOOL;
    pub fn SystemTimeToTzSpecificLocalTime(
        lpTimeZoneInformation: *const c_void,
        lpUniversalTime: *const SYSTEMTIME,
        lpLocalTime: *mut SYSTEMTIME,
    ) -> BOOL;
    pub fn TzSpecificLocalTimeToSystemTime(
        lpTimeZoneInformation: *const c_void,
        lpLocalTime: *const SYSTEMTIME,
        lpUniversalTime: *mut SYSTEMTIME,
    ) -> BOOL;
    pub fn SystemTimeToFileTime(lpSystemTime: *const SYSTEMTIME, lpFileTime: *mut u64) -> BOOL;
    pub fn GetSystemTimeAsFileTime(lpSystemTimeAsFileTime: *mut u64);
    pub fn GlobalMemoryStatusEx(lpBuffer: *mut MEMORYSTATUSEX) -> BOOL;
}

#[repr(C)]
#[derive(Default)]
pub struct MEMORYSTATUSEX {
    pub dwLength: u32,
    pub dwMemoryLoad: u32,
    pub ullTotalPhys: u64,
    pub ullAvailPhys: u64,
    pub ullTotalPageFile: u64,
    pub ullAvailPageFile: u64,
    pub ullTotalVirtual: u64,
    pub ullAvailVirtual: u64,
    pub ullAvailExtendedVirtual: u64,
}

#[link(name = "ntdll")]
unsafe extern "system" {
    pub fn NtQueryObject(
        Handle: HANDLE,
        ObjectInformationClass: u32,
        ObjectInformation: *mut c_void,
        ObjectInformationLength: u32,
        ReturnLength: *mut u32,
    ) -> i32;
}

/// Converte para UTF-16 terminado em zero.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// UTF-16 até o primeiro zero.
pub fn from_wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(buf.get(..end).unwrap_or(&[]))
}
