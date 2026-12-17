//! Inventário de unidades, sem elevação e sem ler nenhum dado delas.

use super::ffi::*;
use super::{
    Handle, ioctl, open_read_only, query_bool_property, query_device_number, volume_guid_for_letter,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriveKind {
    Removable,
    Fixed,
    Remote,
    CdRom,
    RamDisk,
    Unknown,
}

/// O que a unidade é para quem vai escolhê-la.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceRole {
    /// Volume com letra.
    Volume(char),
    /// Volume do Windows sem letra (recuperação, EFI, partição escondida).
    HiddenVolume,
    /// Disco inteiro: serve para procurar partições perdidas.
    Disk(u32),
    /// Cópia de sombra (ponto de restauração).
    Shadow(u32),
}

#[derive(Debug, Clone)]
pub struct Device {
    /// Caminho de dispositivo a abrir.
    pub path: String,
    pub role: DeviceRole,
    pub kind: DriveKind,
    pub label: String,
    pub filesystem: String,
    /// Fabricante e modelo informados pelo aparelho.
    pub model: String,
    /// USB, SATA, NVMe, SD…
    pub bus: &'static str,
    pub total_bytes: Option<u64>,
    pub free_bytes: Option<u64>,
    pub trim: Option<bool>,
    /// `Some(true)` = disco mecânico.
    pub seek_penalty: Option<bool>,
    pub device_number: Option<u32>,
}

impl Device {
    pub fn letter(&self) -> Option<char> {
        match self.role {
            DeviceRole::Volume(c) => Some(c),
            _ => None,
        }
    }

    pub fn is_ssd(&self) -> bool {
        self.seek_penalty == Some(false)
    }
}

fn bus_name(b: u32) -> &'static str {
    match b {
        1 | 10 => "SAS/SCSI",
        3 => "IDE",
        7 => "USB",
        8 => "RAID",
        9 => "iSCSI",
        11 => "SATA",
        12 => "cartão SD",
        13 => "cartão MMC",
        14 | 15 => "virtual",
        17 => "NVMe",
        _ => "",
    }
}

/// Tamanho do disco pela geometria (funciona sem direito de leitura).
pub(crate) fn disk_size(h: &Handle) -> Option<u64> {
    let mut g = DISK_GEOMETRY_EX {
        Geometry: DISK_GEOMETRY::default(),
        DiskSize: 0,
        Data: [0; 256],
    };
    ioctl::<(), _>(h, IOCTL_DISK_GET_DRIVE_GEOMETRY_EX, None, &mut g).ok()?;
    u64::try_from(g.DiskSize).ok().filter(|&n| n > 0)
}

/// (modelo, barramento)
fn identity(h: &Handle) -> (String, &'static str) {
    let q = STORAGE_PROPERTY_QUERY {
        PropertyId: STORAGE_DEVICE_PROPERTY,
        QueryType: PROPERTY_STANDARD_QUERY,
        AdditionalParameters: [0; 4],
    };
    let mut d = STORAGE_DEVICE_DESCRIPTOR {
        Version: 0,
        Size: 0,
        DeviceType: 0,
        DeviceTypeModifier: 0,
        RemovableMedia: 0,
        CommandQueueing: 0,
        VendorIdOffset: 0,
        ProductIdOffset: 0,
        ProductRevisionOffset: 0,
        SerialNumberOffset: 0,
        BusType: 0,
        RawPropertiesLength: 0,
        Raw: [0; 1024],
    };
    if ioctl(h, IOCTL_STORAGE_QUERY_PROPERTY, Some(&q), &mut d).is_err() {
        return (String::new(), "");
    }
    let head = std::mem::offset_of!(STORAGE_DEVICE_DESCRIPTOR, Raw);
    let text = |off: u32| -> String {
        let Some(start) = (off as usize).checked_sub(head) else {
            return String::new();
        };
        let raw = d.Raw.get(start..).unwrap_or(&[]);
        let end = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
        String::from_utf8_lossy(raw.get(..end).unwrap_or(&[]))
            .trim()
            .to_string()
    };
    let vendor = text(d.VendorIdOffset);
    let product = text(d.ProductIdOffset);
    let model = if vendor.is_empty() || product.starts_with(&vendor) {
        product
    } else {
        format!("{vendor} {product}")
    };
    (model, bus_name(d.BusType))
}

fn blank(path: String, role: DeviceRole) -> Device {
    Device {
        path,
        role,
        kind: DriveKind::Unknown,
        label: String::new(),
        filesystem: String::new(),
        model: String::new(),
        bus: "",
        total_bytes: None,
        free_bytes: None,
        trim: None,
        seek_penalty: None,
        device_number: None,
    }
}

/// Completa com o que o aparelho informa, usando um handle sem direito de leitura.
fn fill_hardware(d: &mut Device) {
    let Ok(h) = open_read_only(&d.path, 0, true) else {
        return;
    };
    d.trim = query_bool_property(&h, STORAGE_DEVICE_TRIM_PROPERTY);
    d.seek_penalty = query_bool_property(&h, STORAGE_DEVICE_SEEK_PENALTY_PROPERTY);
    d.device_number = query_device_number(&h);
    let (model, bus) = identity(&h);
    d.model = model;
    d.bus = bus;
    if d.total_bytes.is_none() {
        d.total_bytes = disk_size(&h);
    }
}

/// Rótulo, sistema de arquivos e espaço, a partir da raiz (`C:\` ou `\\?\Volume{...}\`).
fn fill_volume(d: &mut Device, root: &str) {
    let w = wide(root);
    // SAFETY: w terminado em zero.
    d.kind = match unsafe { GetDriveTypeW(w.as_ptr()) } {
        DRIVE_REMOVABLE => DriveKind::Removable,
        DRIVE_FIXED => DriveKind::Fixed,
        DRIVE_REMOTE => DriveKind::Remote,
        DRIVE_CDROM => DriveKind::CdRom,
        DRIVE_RAMDISK => DriveKind::RamDisk,
        _ => DriveKind::Unknown,
    };
    if d.kind == DriveKind::Remote {
        return;
    }
    let mut label = vec![0u16; 261];
    let mut fs = vec![0u16; 261];
    let (mut serial, mut maxc, mut flags) = (0u32, 0u32, 0u32);
    // SAFETY: buffers com os tamanhos informados.
    let ok = unsafe {
        GetVolumeInformationW(
            w.as_ptr(),
            label.as_mut_ptr(),
            label.len() as u32,
            &mut serial,
            &mut maxc,
            &mut flags,
            fs.as_mut_ptr(),
            fs.len() as u32,
        )
    };
    if ok != 0 {
        d.label = from_wide(&label);
        d.filesystem = from_wide(&fs);
    }
    let (mut avail, mut total, mut free) = (0u64, 0u64, 0u64);
    // SAFETY: ponteiros válidos.
    if unsafe { GetDiskFreeSpaceExW(w.as_ptr(), &mut avail, &mut total, &mut free) } != 0 {
        d.total_bytes = Some(total);
        d.free_bytes = Some(free);
    }
}

/// Todos os volumes (`\\?\Volume{...}`), com ou sem letra.
fn volume_guids() -> Vec<String> {
    let mut out = Vec::new();
    let mut buf = vec![0u16; 260];
    // SAFETY: buffer com o tamanho informado.
    let h = unsafe { FindFirstVolumeW(buf.as_mut_ptr(), buf.len() as u32) };
    if h == INVALID_HANDLE_VALUE {
        return out;
    }
    loop {
        out.push(from_wide(&buf));
        // SAFETY: handle de enumeração válido.
        if unsafe { FindNextVolumeW(h, buf.as_mut_ptr(), buf.len() as u32) } == 0 {
            break;
        }
    }
    // SAFETY: idem.
    unsafe { FindVolumeClose(h) };
    out
}

/// Nomes de dispositivo do Windows (para achar discos e cópias de sombra).
fn dos_devices() -> Vec<String> {
    let mut size = 1usize << 16;
    while size <= 1 << 22 {
        let mut buf = vec![0u16; size];
        // SAFETY: nome nulo lista tudo; buffer com o tamanho informado.
        let n = unsafe { QueryDosDeviceW(std::ptr::null(), buf.as_mut_ptr(), buf.len() as u32) };
        if n > 0 {
            return buf
                .get(..n as usize)
                .unwrap_or(&[])
                .split(|&c| c == 0)
                .filter(|s| !s.is_empty())
                .map(String::from_utf16_lossy)
                .collect();
        }
        size *= 4;
    }
    Vec::new()
}

/// Lista tudo o que dá para analisar, com letra primeiro. Não exige elevação.
pub fn list_devices() -> Vec<Device> {
    // SAFETY: sem pré-condições.
    let mask = unsafe { GetLogicalDrives() };
    let mut out = Vec::new();
    let mut with_letter = Vec::new();
    for i in 0..26u32 {
        if mask & (1 << i) == 0 {
            continue;
        }
        let letter = char::from(b'A' + i as u8);
        let mut d = blank(format!(r"\\.\{letter}:"), DeviceRole::Volume(letter));
        fill_volume(&mut d, &format!("{letter}:\\"));
        if d.kind == DriveKind::Remote {
            continue; // unidade de rede não dá acesso aos setores
        }
        fill_hardware(&mut d);
        if let Some(g) = volume_guid_for_letter(letter) {
            with_letter.push(g);
        }
        out.push(d);
    }
    for guid in volume_guids() {
        if with_letter.iter().any(|g| g.eq_ignore_ascii_case(&guid)) {
            continue;
        }
        let path = guid.trim_end_matches('\\').to_string();
        let mut d = blank(path, DeviceRole::HiddenVolume);
        fill_volume(&mut d, &guid);
        fill_hardware(&mut d);
        if d.total_bytes.is_some_and(|n| n > 0) {
            out.push(d);
        }
    }
    let names = dos_devices();
    let numbered = |prefix: &str| -> Vec<u32> {
        let mut v: Vec<u32> = names
            .iter()
            .filter_map(|n| n.strip_prefix(prefix)?.parse().ok())
            .collect();
        v.sort_unstable();
        v
    };
    for n in numbered("HarddiskVolumeShadowCopy") {
        let path = format!(r"\\?\GLOBALROOT\Device\HarddiskVolumeShadowCopy{n}");
        let mut d = blank(path, DeviceRole::Shadow(n));
        d.filesystem = "NTFS".into();
        d.kind = DriveKind::Fixed;
        out.push(d);
    }
    for n in numbered("PhysicalDrive") {
        let mut d = blank(format!(r"\\.\PhysicalDrive{n}"), DeviceRole::Disk(n));
        fill_hardware(&mut d);
        d.kind = DriveKind::Fixed;
        if d.total_bytes.is_some_and(|n| n > 0) {
            out.push(d);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inventario_sem_elevacao() {
        let v = list_devices();
        assert!(v.iter().any(|d| matches!(d.role, DeviceRole::Volume(_))));
        for d in &v {
            assert!(d.path.starts_with(r"\\"));
        }
    }
}
