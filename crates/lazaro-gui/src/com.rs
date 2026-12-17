//! COM: decodificação de imagens (WIC), escolha de arquivos e pastas, caixas de diálogo.

use std::ffi::c_void;
use std::path::PathBuf;
use std::ptr::{null, null_mut};

use crate::ffi::*;

const COINIT_APARTMENTTHREADED: u32 = 2;
const CLSCTX_INPROC: u32 = 1;

pub fn init_ui_thread() {
    // SAFETY: parâmetro reservado nulo.
    unsafe {
        CoInitializeEx(null_mut(), COINIT_APARTMENTTHREADED);
    }
}

pub fn init_worker() {
    // SAFETY: parâmetro reservado nulo; 0 = multithread.
    unsafe {
        CoInitializeEx(null_mut(), 0);
    }
}

/// Ponteiro COM com `Release` automático. Os métodos são chamados pela posição na vtable.
struct Com(*mut c_void);

impl Com {
    fn create(clsid: &GUID, iid: &GUID) -> Option<Com> {
        let mut p = null_mut();
        // SAFETY: GUIDs e ponteiro de saída válidos.
        let r = unsafe { CoCreateInstance(clsid, null_mut(), CLSCTX_INPROC, iid, &mut p) };
        obj(r, p)
    }

    /// Endereço do método `n`.
    /// # Safety
    /// O objeto precisa ter ao menos `n + 1` métodos, e o tipo `F` precisa ser a assinatura dele.
    unsafe fn method<F: Copy>(&self, n: usize) -> F {
        // SAFETY: garantido pelo chamador; todo objeto COM começa com o ponteiro da vtable.
        unsafe {
            let vtable = *self.0.cast::<*const *const c_void>();
            std::mem::transmute_copy(&*vtable.add(n))
        }
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        // SAFETY: Release é o método 2 de todo objeto COM.
        unsafe {
            let f: unsafe extern "system" fn(*mut c_void) -> u32 = self.method(2);
            f(self.0);
        }
    }
}

type Out = *mut *mut c_void;
type P = *mut c_void;

/// Chama um método que devolve um objeto no último parâmetro.
fn obj(r: i32, p: *mut c_void) -> Option<Com> {
    // só cria o `Com` se for válido: o `Drop` dele usa o ponteiro
    (r >= 0 && !p.is_null()).then(|| Com(p))
}

// ---------- imagens ----------

const CLSID_WIC: GUID = GUID(
    0xcacaf262,
    0x9370,
    0x4615,
    [0xa1, 0x3b, 0x9f, 0x55, 0x39, 0xda, 0x4c, 0x0a],
);
const IID_WIC: GUID = GUID(
    0xec5ec8a9,
    0xc395,
    0x4314,
    [0x9c, 0x77, 0x54, 0xd7, 0xa9, 0x35, 0xff, 0x70],
);
const PBGRA: GUID = GUID(
    0x6fddc324,
    0x4e03,
    0x4bfe,
    [0xb1, 0x85, 0x3d, 0x77, 0x76, 0x8d, 0xc9, 0x10],
);

/// Imagem decodificada, em BGRA pré-multiplicado.
pub struct Pixels {
    pub w: i32,
    pub h: i32,
    pub data: Vec<u8>,
    /// Dimensões originais.
    pub full: (u32, u32),
    /// Só parte das linhas pôde ser decodificada.
    pub damaged: bool,
}

/// Decodifica `bytes` reduzindo para caber em `max_w` × `max_h`.
pub fn decode_image(bytes: &[u8], max_w: u32, max_h: u32) -> Option<Pixels> {
    if bytes.is_empty() || bytes.len() > u32::MAX as usize {
        return None;
    }
    let wic = Com::create(&CLSID_WIC, &IID_WIC)?;
    // SAFETY: posições e assinaturas conforme wincodec.h; `bytes` vive mais que os objetos, que
    // são liberados no fim desta função.
    unsafe {
        let mut p: P = null_mut();
        let create_stream: unsafe extern "system" fn(P, Out) -> i32 = wic.method(14);
        let stream = obj(create_stream(wic.0, &mut p), p)?;
        let from_memory: unsafe extern "system" fn(P, *const u8, u32) -> i32 = stream.method(16);
        if from_memory(stream.0, bytes.as_ptr(), bytes.len() as u32) < 0 {
            return None;
        }
        let mut p: P = null_mut();
        let decoder: unsafe extern "system" fn(P, P, *const GUID, u32, Out) -> i32 = wic.method(4);
        let dec = obj(decoder(wic.0, stream.0, null(), 0, &mut p), p)?;
        let mut p: P = null_mut();
        let get_frame: unsafe extern "system" fn(P, u32, Out) -> i32 = dec.method(13);
        let frame = obj(get_frame(dec.0, 0, &mut p), p)?;
        let (mut w, mut h) = (0u32, 0u32);
        let get_size: unsafe extern "system" fn(P, *mut u32, *mut u32) -> i32 = frame.method(3);
        if get_size(frame.0, &mut w, &mut h) < 0 || w == 0 || h == 0 {
            return None;
        }
        let turn = orientation(&frame);
        let swap = matches!(turn, 5..=8);
        let (fit_w, fit_h) = if swap { (max_h, max_w) } else { (max_w, max_h) };
        let k = (f64::from(fit_w) / f64::from(w))
            .min(f64::from(fit_h) / f64::from(h))
            .min(1.0);
        let (tw, th) = (
            ((f64::from(w) * k) as u32).max(1),
            ((f64::from(h) * k) as u32).max(1),
        );

        let mut p: P = null_mut();
        let make_scaler: unsafe extern "system" fn(P, Out) -> i32 = wic.method(11);
        let scaler = obj(make_scaler(wic.0, &mut p), p)?;
        let init: unsafe extern "system" fn(P, P, u32, u32, u32) -> i32 = scaler.method(8);
        if init(scaler.0, frame.0, tw, th, 3) < 0 {
            return None;
        }
        let mut p: P = null_mut();
        let make_conv: unsafe extern "system" fn(P, Out) -> i32 = wic.method(10);
        let conv = obj(make_conv(wic.0, &mut p), p)?;
        type Init = unsafe extern "system" fn(P, P, *const GUID, u32, P, f64, u32) -> i32;
        let init: Init = conv.method(8);
        if init(conv.0, scaler.0, &PBGRA, 0, null_mut(), 0.0, 0) < 0 {
            return None;
        }
        let stride = tw * 4;
        let mut data = vec![0u8; (stride * th) as usize];
        type Copy = unsafe extern "system" fn(P, *const [i32; 4], u32, u32, *mut u8) -> i32;
        let copy: Copy = conv.method(7);
        let mut damaged = false;
        if copy(conv.0, null(), stride, data.len() as u32, data.as_mut_ptr()) < 0 {
            // arquivo cortado: aproveita as linhas que existirem
            damaged = true;
            let mut rows = 0;
            for (y, row) in data.chunks_exact_mut(stride as usize).enumerate() {
                let r = [0, y as i32, tw as i32, 1];
                if copy(conv.0, &r, stride, stride, row.as_mut_ptr()) < 0 {
                    row.fill(0);
                    break;
                }
                rows += 1;
            }
            if rows == 0 {
                return None;
            }
        }
        let mut px = Pixels {
            w: tw as i32,
            h: th as i32,
            data,
            full: if swap { (h, w) } else { (w, h) },
            damaged,
        };
        turn_pixels(&mut px, turn);
        Some(px)
    }
}

/// Orientação EXIF (1 = normal).
fn orientation(frame: &Com) -> u16 {
    /// PROPVARIANT: tipo, reservas e valor.
    #[repr(C)]
    struct Variant {
        vt: u16,
        r: [u16; 3],
        v: [u64; 2],
    }
    const VT_UI2: u16 = 18;
    // SAFETY: métodos 8 (leitor de metadados do quadro) e 5 (valor pelo nome); um VT_UI2 não
    // guarda memória a liberar.
    unsafe {
        let mut p: P = null_mut();
        let reader: unsafe extern "system" fn(P, Out) -> i32 = frame.method(8);
        let Some(m) = obj(reader(frame.0, &mut p), p) else {
            return 1;
        };
        let get: unsafe extern "system" fn(P, *const u16, *mut Variant) -> i32 = m.method(5);
        for q in ["/app1/ifd/{ushort=274}", "/ifd/{ushort=274}"] {
            let mut v = Variant {
                vt: 0,
                r: [0; 3],
                v: [0; 2],
            };
            let q = wide(q);
            if get(m.0, q.as_ptr(), &mut v) >= 0 && v.vt == VT_UI2 {
                return v.v.first().map_or(1, |x| *x as u16);
            }
        }
        1
    }
}

fn turn_pixels(p: &mut Pixels, turn: u16) {
    if !(2..=8).contains(&turn) {
        return;
    }
    let (w, h) = (p.w as usize, p.h as usize);
    let (nw, nh) = if turn >= 5 { (h, w) } else { (w, h) };
    let mut out = vec![0u8; p.data.len()];
    for y in 0..nh {
        for x in 0..nw {
            let (sx, sy) = match turn {
                2 => (w - 1 - x, y),
                3 => (w - 1 - x, h - 1 - y),
                4 => (x, h - 1 - y),
                5 => (y, x),
                6 => (y, h - 1 - x),
                7 => (w - 1 - y, h - 1 - x),
                _ => (w - 1 - y, x),
            };
            let (d, s) = ((y * nw + x) * 4, (sy * w + sx) * 4);
            if let (Some(d), Some(s)) = (out.get_mut(d..d + 4), p.data.get(s..s + 4)) {
                d.copy_from_slice(s);
            }
        }
    }
    p.data = out;
    p.w = nw as i32;
    p.h = nh as i32;
}

// ---------- escolha de arquivos e pastas ----------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    Open,
    Save,
    Folder,
}

const IID_FILE_OPEN: GUID = GUID(
    0xd57c7288,
    0xd4ad,
    0x4768,
    [0xbe, 0x02, 0x9d, 0x96, 0x95, 0x32, 0xd9, 0x60],
);
const CLSID_FILE_OPEN: GUID = GUID(
    0xdc1c5a9c,
    0xe88a,
    0x4dde,
    [0xa5, 0xa1, 0x60, 0xf8, 0x2a, 0x20, 0xae, 0xf7],
);
const IID_FILE_SAVE: GUID = GUID(
    0x84bccd23,
    0x5fde,
    0x4cdb,
    [0xae, 0xa4, 0xaf, 0x64, 0xb8, 0x3d, 0x78, 0xab],
);
const CLSID_FILE_SAVE: GUID = GUID(
    0xc0b4e2f3,
    0xba21,
    0x4773,
    [0x8d, 0xba, 0x33, 0x5e, 0xc9, 0x46, 0xeb, 0x8b],
);

/// Diálogo padrão do Windows. `filters` são pares (nome, padrão).
pub fn pick(
    owner: HWND,
    kind: Pick,
    title: &str,
    name: &str,
    filters: &[(&str, &str)],
) -> Option<PathBuf> {
    const FOS_OVERWRITEPROMPT: u32 = 0x2;
    const FOS_NOCHANGEDIR: u32 = 0x8;
    const FOS_PICKFOLDERS: u32 = 0x20;
    const FOS_FORCEFILESYSTEM: u32 = 0x40;
    const FOS_PATHMUSTEXIST: u32 = 0x800;
    const SIGDN_FILESYSPATH: u32 = 0x8005_8000;
    let (clsid, iid) = match kind {
        Pick::Save => (&CLSID_FILE_SAVE, &IID_FILE_SAVE),
        _ => (&CLSID_FILE_OPEN, &IID_FILE_OPEN),
    };
    let d = Com::create(clsid, iid)?;
    let texts: Vec<(Vec<u16>, Vec<u16>)> =
        filters.iter().map(|(n, p)| (wide(n), wide(p))).collect();
    let specs: Vec<[*const u16; 2]> = texts
        .iter()
        .map(|(n, p)| [n.as_ptr(), p.as_ptr()])
        .collect();
    let (title, name) = (wide(title), wide(name));
    // SAFETY: posições e assinaturas conforme IFileDialog/IShellItem (shobjidl_core.h); textos
    // vivem durante as chamadas; o caminho devolvido é liberado com CoTaskMemFree.
    unsafe {
        let mut opt = 0u32;
        let get_options: unsafe extern "system" fn(P, *mut u32) -> i32 = d.method(10);
        get_options(d.0, &mut opt);
        // o Lázaro nunca substitui arquivos: escolhe outro nome sozinho
        opt &= !FOS_OVERWRITEPROMPT;
        opt |= FOS_NOCHANGEDIR | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST;
        if kind == Pick::Folder {
            opt |= FOS_PICKFOLDERS;
        }
        let set_options: unsafe extern "system" fn(P, u32) -> i32 = d.method(9);
        set_options(d.0, opt);
        let set_text: unsafe extern "system" fn(P, *const u16) -> i32 = d.method(17);
        set_text(d.0, title.as_ptr());
        if name.len() > 1 {
            let set_name: unsafe extern "system" fn(P, *const u16) -> i32 = d.method(15);
            set_name(d.0, name.as_ptr());
        }
        if !specs.is_empty() {
            type Types = unsafe extern "system" fn(P, u32, *const [*const u16; 2]) -> i32;
            let set_types: Types = d.method(4);
            set_types(d.0, specs.len() as u32, specs.as_ptr());
        }
        let show: unsafe extern "system" fn(P, HWND) -> i32 = d.method(3);
        if show(d.0, owner) < 0 {
            return None;
        }
        let mut p: P = null_mut();
        let get_result: unsafe extern "system" fn(P, Out) -> i32 = d.method(20);
        let item = obj(get_result(d.0, &mut p), p)?;
        let mut s: *mut u16 = null_mut();
        let display: unsafe extern "system" fn(P, u32, *mut *mut u16) -> i32 = item.method(5);
        if display(item.0, SIGDN_FILESYSPATH, &mut s) < 0 || s.is_null() {
            return None;
        }
        let mut n = 0;
        while *s.add(n) != 0 {
            n += 1;
        }
        let path = String::from_utf16_lossy(std::slice::from_raw_parts(s, n));
        CoTaskMemFree(s.cast());
        Some(PathBuf::from(path))
    }
}

// ---------- perguntas e avisos ----------

pub struct Dialog<'a> {
    pub icon: *const u16,
    pub title: &'a str,
    pub text: &'a str,
    /// Detalhes recolhidos.
    pub more: &'a str,
    /// Botões próprios: o resultado é a posição.
    pub buttons: &'a [&'a str],
    pub default: usize,
}

/// Mostra um diálogo. `None` se a pessoa fechar sem escolher.
pub fn dialog(owner: HWND, d: &Dialog) -> Option<usize> {
    const TDF_ALLOW_DIALOG_CANCELLATION: i32 = 0x8;
    const TDF_POSITION_RELATIVE_TO_WINDOW: i32 = 0x1000;
    const TDF_SIZE_TO_CONTENT: i32 = 0x0100_0000;
    const FIRST: i32 = 100;
    let opt = |s: &str| (!s.is_empty()).then(|| wide(s));
    let ptr = |v: &Option<Vec<u16>>| v.as_ref().map_or(null(), |v| v.as_ptr());
    let window = wide("Lázaro");
    let (title, text, more) = (wide(d.title), opt(d.text), opt(d.more));
    let (open, close) = (wide("Ocultar detalhes"), wide("Mostrar detalhes"));
    let labels: Vec<Vec<u16>> = d.buttons.iter().map(|b| wide(b)).collect();
    let buttons: Vec<TASKDIALOG_BUTTON> = labels
        .iter()
        .enumerate()
        .map(|(i, l)| TASKDIALOG_BUTTON {
            nButtonID: FIRST + i as i32,
            pszButtonText: l.as_ptr(),
        })
        .collect();
    let c = TASKDIALOGCONFIG {
        cbSize: size_of::<TASKDIALOGCONFIG>() as u32,
        hwndParent: owner,
        hInstance: null_mut(),
        dwFlags: TDF_ALLOW_DIALOG_CANCELLATION
            | TDF_POSITION_RELATIVE_TO_WINDOW
            | TDF_SIZE_TO_CONTENT,
        dwCommonButtons: 0,
        pszWindowTitle: window.as_ptr(),
        pszMainIcon: d.icon,
        pszMainInstruction: title.as_ptr(),
        pszContent: ptr(&text),
        cButtons: buttons.len() as u32,
        pButtons: buttons.as_ptr(),
        nDefaultButton: FIRST + d.default as i32,
        cRadioButtons: 0,
        pRadioButtons: null(),
        nDefaultRadioButton: 0,
        pszVerificationText: null(),
        pszExpandedInformation: ptr(&more),
        pszExpandedControlText: if more.is_some() {
            open.as_ptr()
        } else {
            null()
        },
        pszCollapsedControlText: if more.is_some() {
            close.as_ptr()
        } else {
            null()
        },
        pszFooterIcon: null(),
        pszFooter: null(),
        pfCallback: null(),
        lpCallbackData: 0,
        cxWidth: 0,
    };
    let mut chosen = 0;
    // SAFETY: estrutura e textos vivem durante a chamada (modal).
    unsafe {
        TaskDialogIndirect(&c, &mut chosen, null_mut(), null_mut());
    }
    usize::try_from(chosen - FIRST).ok()
}

pub fn alert(owner: HWND, title: &str, text: &str) {
    dialog(
        owner,
        &Dialog {
            icon: IDI_WARN,
            title,
            text,
            more: "",
            buttons: &["OK"],
            default: 0,
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// BMP de 2×2, 24 bits.
    fn bmp() -> Vec<u8> {
        let mut v = b"BM".to_vec();
        for n in [70u32, 0, 54, 40, 2, 2] {
            v.extend(n.to_le_bytes());
        }
        v.extend([1, 0, 24, 0]);
        v.extend([0u8; 24]);
        v.extend([0, 0, 255, 0, 255, 0, 0, 0, 255, 0, 0, 255, 255, 255, 0, 0]);
        v
    }

    #[test]
    fn conteudo_estragado_nao_derruba() {
        init_worker();
        let good = bmp();
        let p = decode_image(&good, 100, 100).expect("BMP válido");
        assert_eq!((p.w, p.h, p.full), (2, 2, (2, 2)));
        assert!(decode_image(b"", 10, 10).is_none());
        assert!(decode_image(b"conteudo qualquer", 10, 10).is_none());
        for n in 0..good.len() {
            let _ = decode_image(good.get(..n).unwrap_or(&[]), 10, 10);
        }
        // cabeçalhos certos com o resto trocado
        for head in [
            &b"\xFF\xD8\xFF\xE0\0\x10JFIF\0"[..],
            b"\x89PNG\r\n\x1a\n",
            b"GIF89a",
            b"II*\0",
        ] {
            let mut v = head.to_vec();
            v.extend((0..5000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8));
            let _ = decode_image(&v, 10, 10);
        }
    }
}
