//! Onde procurar: uma unidade do Windows ou um arquivo de imagem. Sempre somente leitura.

use std::path::Path;

use lazaro_core::{BlockSource, SourceError, SourceErrorKind};
use lazaro_io::{Device, DeviceRole, ImageFile};

pub struct Location {
    src: Box<dyn BlockSource>,
    /// Nome para a pessoa: "Disco Local (C:)".
    pub title: String,
    /// Caminho aberto.
    pub spec: String,
    pub device: Option<Device>,
    /// GUID do volume de origem (para reconhecer um destino no mesmo volume).
    pub volume_guid: Option<String>,
    /// Bitmap do volume montado, mais atual que o do disco.
    live: Option<LiveVolume>,
}

#[cfg(windows)]
type LiveVolume = std::sync::Arc<lazaro_io::WinDevice>;
#[cfg(not(windows))]
type LiveVolume = ();

/// Falha ao abrir a origem. `access_denied` separa o caso em que falta ser administrador.
#[derive(Debug, Clone)]
pub struct OpenError {
    pub access_denied: bool,
    pub message: String,
}

impl From<SourceError> for OpenError {
    fn from(e: SourceError) -> Self {
        OpenError {
            access_denied: e.kind == SourceErrorKind::AccessDenied,
            message: e.to_string(),
        }
    }
}

#[cfg(windows)]
struct Shared(LiveVolume);

#[cfg(windows)]
impl BlockSource for Shared {
    fn len(&self) -> u64 {
        self.0.len()
    }
    fn sector_size(&self) -> u32 {
        self.0.sector_size()
    }
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<(), SourceError> {
        self.0.read_at(offset, buf)
    }
    fn describe(&self) -> String {
        self.0.describe()
    }
}

/// Nome amigável de uma unidade.
pub fn device_title(d: &Device) -> String {
    let named = |fallback: &str| {
        if d.label.is_empty() {
            fallback.to_string()
        } else {
            d.label.clone()
        }
    };
    match d.role {
        DeviceRole::Volume(c) => {
            let fallback = match d.kind {
                lazaro_io::DriveKind::Removable => "Disco removível",
                lazaro_io::DriveKind::CdRom => "Unidade de CD/DVD",
                _ => "Disco Local",
            };
            format!("{} ({c}:)", named(fallback))
        }
        DeviceRole::HiddenVolume => named("Partição sem letra"),
        DeviceRole::Disk(n) => {
            if d.model.is_empty() {
                format!("Disco {n} inteiro")
            } else {
                format!("Disco {n} inteiro: {}", d.model)
            }
        }
        DeviceRole::Shadow(n) => format!("Cópia de sombra {n}"),
    }
}

impl Location {
    pub fn source(&self) -> &dyn BlockSource {
        self.src.as_ref()
    }

    /// Fonte já aberta (testes e imagens em memória).
    pub fn from_source(src: Box<dyn BlockSource>, title: &str) -> Location {
        Location {
            src,
            title: title.to_string(),
            spec: title.to_string(),
            device: None,
            volume_guid: None,
            live: None,
        }
    }

    pub fn open_image(path: &Path) -> Result<Location, OpenError> {
        let img = ImageFile::open(path, 512)?;
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        let mut l = Location::from_source(Box::new(img), &name);
        l.spec = path.display().to_string();
        Ok(l)
    }

    #[cfg(windows)]
    pub fn open_device(d: &Device) -> Result<Location, OpenError> {
        let dev = std::sync::Arc::new(lazaro_io::WinDevice::open(&d.path)?);
        let volume_guid = match d.role {
            DeviceRole::Volume(c) => lazaro_io::volume_guid_for_letter(c),
            DeviceRole::HiddenVolume => Some(format!("{}\\", d.path).to_ascii_lowercase()),
            _ => None,
        };
        let mounted = matches!(d.role, DeviceRole::Volume(_) | DeviceRole::HiddenVolume);
        Ok(Location {
            src: Box::new(Shared(dev.clone())),
            title: device_title(d),
            spec: d.path.clone(),
            device: Some(d.clone()),
            volume_guid,
            live: mounted.then_some(dev),
        })
    }

    /// `C:`, um caminho de dispositivo ou o caminho de uma imagem.
    pub fn open(spec: &str) -> Result<Location, OpenError> {
        let wanted = lazaro_io::parse_drive_letter(spec);
        if wanted.is_some() || spec.starts_with(r"\\.\") || spec.starts_with(r"\\?\") {
            let found = lazaro_io::list_devices().into_iter().find(|d| {
                d.path.eq_ignore_ascii_case(spec) || (wanted.is_some() && d.letter() == wanted)
            });
            return match found {
                Some(d) => Location::open_device(&d),
                None => Err(OpenError {
                    access_denied: false,
                    message: format!("a unidade {spec} não existe"),
                }),
            };
        }
        Location::open_image(Path::new(spec))
    }

    /// Clusters em uso segundo o Windows (só em volumes montados).
    pub fn system_bitmap(&self, total_clusters: u64) -> Option<Vec<u8>> {
        #[cfg(windows)]
        {
            self.live.as_ref()?.volume_bitmap(total_clusters).ok()
        }
        #[cfg(not(windows))]
        {
            let _ = total_clusters;
            None
        }
    }

    pub fn is_shadow(&self) -> bool {
        self.device
            .as_ref()
            .is_some_and(|d| matches!(d.role, DeviceRole::Shadow(_)))
    }

    /// Há um SSD que apaga o conteúdo dos arquivos excluídos?
    pub fn trims(&self) -> bool {
        self.device.as_ref().is_some_and(|d| d.trim == Some(true))
    }

    /// Disco mecânico: leituras espalhadas custam caro.
    pub fn is_rotational(&self) -> bool {
        self.device
            .as_ref()
            .is_some_and(|d| d.seek_penalty == Some(true))
    }

    /// Gravar em `path` pode destruir o que se quer recuperar? Na dúvida, sim.
    pub fn shares_storage_with(&self, dest_volume: Option<&str>) -> bool {
        let Some(d) = &self.device else {
            return false; // imagem: o arquivo de origem não é alterado
        };
        match d.role {
            DeviceRole::Shadow(_) => false,
            DeviceRole::Disk(n) => match dest_volume.and_then(lazaro_io::device_number_of_volume) {
                Some(m) => m == n,
                None => true,
            },
            _ => match (&self.volume_guid, dest_volume) {
                (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
                _ => true,
            },
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use lazaro_core::MemSource;

    fn from(d: &Device, guid: Option<String>) -> Location {
        let mut l = Location::from_source(Box::new(MemSource::new(vec![0; 512], 512, "x")), "x");
        l.device = Some(d.clone());
        l.volume_guid = guid;
        l
    }

    /// Usa as unidades reais desta máquina, sem abrir nenhuma para leitura.
    #[test]
    fn reconhece_destino_na_unidade_de_origem() {
        let here = lazaro_sink::dest::check(&std::env::temp_dir()).unwrap();
        let guid = here.volume.expect("a pasta temporária fica num volume");
        let list = lazaro_io::list_devices();
        let vol = list
            .iter()
            .find(|d| {
                d.letter()
                    .and_then(lazaro_io::volume_guid_for_letter)
                    .is_some_and(|g| g.eq_ignore_ascii_case(&guid))
            })
            .expect("a unidade da pasta temporária");
        let l = from(vol, Some(guid.clone()));
        assert!(l.shares_storage_with(Some(&guid)));
        assert!(l.shares_storage_with(None), "na dúvida, protege");
        assert!(!l.shares_storage_with(Some(r"\\?\Volume{outro}\")));
        // um disco inteiro protege todas as unidades que ficam nele
        let mut disk = vol.clone();
        disk.role = DeviceRole::Disk(vol.device_number.expect("número do disco"));
        assert!(from(&disk, None).shares_storage_with(Some(&guid)));
        disk.role = DeviceRole::Disk(9999);
        assert!(!from(&disk, None).shares_storage_with(Some(&guid)));
        // imagem: a origem não muda
        let img = Location::from_source(Box::new(MemSource::new(vec![0; 512], 512, "x")), "x");
        assert!(!img.shares_storage_with(Some(&guid)));
    }
}
