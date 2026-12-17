//! Aparência: cores (claro/escuro), fontes, escala e desenho sem cintilação.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::ffi::c_void;
use std::ptr::{null, null_mut};

use crate::ffi::*;

/// Cor 0xRRGGBB.
pub type Color = u32;

#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    /// Fundo das listas e painéis.
    pub bg: Color,
    /// Barras e laterais.
    pub bar: Color,
    /// Cartões, campos e botões.
    pub card: Color,
    pub hover: Color,
    pub press: Color,
    pub line: Color,
    pub text: Color,
    pub dim: Color,
    /// Texto de controle desativado: fraco, mas legível.
    pub off: Color,
    pub accent: Color,
    pub accent_hover: Color,
    pub on_accent: Color,
    pub select: Color,
    pub good: Color,
    pub fair: Color,
    pub warn: Color,
    pub bad: Color,
}

const LIGHT: Palette = Palette {
    dark: false,
    bg: 0xFFFFFF,
    bar: 0xF4F6F6,
    card: 0xFFFFFF,
    hover: 0xE9EEEE,
    press: 0xDCE4E4,
    line: 0xDDE3E3,
    text: 0x1B2223,
    dim: 0x5E6B6D,
    off: 0x98A3A4,
    accent: 0x0B7A6F,
    accent_hover: 0x096A60,
    on_accent: 0xFFFFFF,
    select: 0xD3ECE8,
    good: 0x1E7F4F,
    fair: 0x5A7A12,
    warn: 0xA65F00,
    bad: 0xB3372C,
};

const DARK: Palette = Palette {
    dark: true,
    bg: 0x191D1E,
    bar: 0x212627,
    card: 0x2A3031,
    hover: 0x333B3C,
    press: 0x3D4748,
    line: 0x343C3D,
    text: 0xEDF1F1,
    dim: 0x9DABAC,
    off: 0x6B7778,
    accent: 0x3DBFAF,
    accent_hover: 0x55CDBE,
    on_accent: 0x06201D,
    select: 0x1F4A45,
    good: 0x62C992,
    fair: 0xA9C65A,
    warn: 0xE6AA4C,
    bad: 0xEE8175,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Font {
    Body,
    Small,
    Strong,
    Title,
    Big,
    Mono,
    /// Símbolos (Segoe MDL2 Assets).
    Icon,
    IconSmall,
}

impl Font {
    fn spec(self) -> (&'static str, i32, i32) {
        match self {
            Font::Body => ("Segoe UI", 14, 400),
            Font::Small => ("Segoe UI", 12, 400),
            Font::Strong => ("Segoe UI Semibold", 14, 600),
            Font::Title => ("Segoe UI Semibold", 18, 600),
            Font::Big => ("Segoe UI Semibold", 26, 600),
            Font::Mono => ("Consolas", 11, 400),
            Font::Icon => ("Segoe MDL2 Assets", 16, 400),
            Font::IconSmall => ("Segoe MDL2 Assets", 11, 400),
        }
    }
}

/// Símbolos da fonte Segoe MDL2 Assets.
pub mod glyph {
    pub const HOME: &str = "\u{E80F}";
    pub const BACK: &str = "\u{E72B}";
    pub const FORWARD: &str = "\u{E72A}";
    pub const UP: &str = "\u{E74A}";
    pub const SEARCH: &str = "\u{E721}";
    pub const CLOSE: &str = "\u{E711}";
    pub const DOWN_SMALL: &str = "\u{E70D}";
    pub const UP_SMALL: &str = "\u{E70E}";
    pub const CHEVRON: &str = "\u{E76C}";
    pub const DETAILS: &str = "\u{E8FD}";
    pub const TILES: &str = "\u{E80A}";
    pub const PANE: &str = "\u{E89F}";
    pub const SAVE: &str = "\u{E74E}";
    pub const SHIELD: &str = "\u{EA18}";
    pub const FILE: &str = "\u{E7C3}";
    pub const REFRESH: &str = "\u{E72C}";
    pub const FLASH: &str = "\u{E945}";
    pub const DEEP: &str = "\u{E9D9}";
    pub const STOP: &str = "\u{E71A}";
    pub const CHECK: &str = "\u{E73E}";
}

thread_local! {
    static DPI: Cell<i32> = const { Cell::new(96) };
    static PAL: Cell<Palette> = const { Cell::new(DARK) };
    static FORCED: Cell<Option<bool>> = const { Cell::new(None) };
    static FONTS: RefCell<HashMap<Font, HANDLE>> = RefCell::new(HashMap::new());
    static BRUSHES: RefCell<HashMap<Color, HANDLE>> = RefCell::new(HashMap::new());
}

pub fn pal() -> Palette {
    PAL.with(Cell::get)
}

/// Pixels de 96 dpi → pixels da tela.
pub fn px(n: i32) -> i32 {
    (n * DPI.with(Cell::get) + 48) / 96
}

pub fn dpi() -> i32 {
    DPI.with(Cell::get)
}

pub fn set_dpi(d: i32) {
    if DPI.with(|c| c.replace(d.max(72))) == d {
        return;
    }
    FONTS.with(|f| {
        for (_, h) in f.borrow_mut().drain() {
            // SAFETY: fonte criada por nós; os controles recebem as novas em seguida.
            unsafe {
                DeleteObject(h);
            }
        }
    });
}

pub fn font(f: Font) -> HANDLE {
    FONTS.with(|m| {
        *m.borrow_mut().entry(f).or_insert_with(|| {
            let (face, size, weight) = f.spec();
            let face = wide(face);
            const CLEARTYPE: u32 = 5;
            // SAFETY: nome terminado em zero, vivo durante a chamada.
            unsafe {
                CreateFontW(
                    -px(size),
                    0,
                    0,
                    0,
                    weight,
                    0,
                    0,
                    0,
                    1,
                    0,
                    0,
                    CLEARTYPE,
                    0,
                    face.as_ptr(),
                )
            }
        })
    })
}

/// COLORREF do Windows (0x00BBGGRR).
pub fn cref(c: Color) -> u32 {
    (c & 0xFF) << 16 | (c & 0xFF00) | (c >> 16 & 0xFF)
}

pub fn brush(c: Color) -> HANDLE {
    BRUSHES.with(|m| {
        *m.borrow_mut()
            .entry(c)
            // SAFETY: sem ponteiros; os pincéis duram o programa inteiro.
            .or_insert_with(|| unsafe { CreateSolidBrush(cref(c)) })
    })
}

/// O Windows está no modo escuro?
/// Usa um tema fixo em vez do que está no Windows.
pub fn force_theme(dark: bool) {
    FORCED.with(|f| f.set(Some(dark)));
}

fn system_is_dark() -> bool {
    if let Some(d) = FORCED.with(Cell::get) {
        return d;
    }
    const HKCU: isize = 0x8000_0001_u32 as i32 as isize;
    const RRF_RT_REG_DWORD: u32 = 0x10;
    let key = wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
    let name = wide("AppsUseLightTheme");
    let (mut v, mut n) = (1u32, 4u32);
    // SAFETY: buffer de 4 bytes com o tamanho informado.
    let r = unsafe {
        RegGetValueW(
            HKCU,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_DWORD,
            null_mut(),
            (&raw mut v).cast(),
            &mut n,
        )
    };
    r == 0 && v == 0
}

/// Funções do uxtheme sem nome público, usadas pelo próprio Explorer para o modo escuro.
fn uxtheme_ordinal(n: usize) -> *const c_void {
    let lib = wide("uxtheme.dll");
    // SAFETY: um número baixo no lugar do nome pede a função pelo ordinal.
    unsafe {
        let m = LoadLibraryW(lib.as_ptr());
        if m.is_null() {
            return null();
        }
        GetProcAddress(m, n as *const u8)
    }
}

/// Lê o tema do Windows. Devolve se mudou.
pub fn load_theme() -> bool {
    let p = if system_is_dark() { DARK } else { LIGHT };
    let old = PAL.with(|c| c.replace(p));
    // SAFETY: assinaturas dos ordinais 135 (SetPreferredAppMode) e 136 (FlushMenuThemes),
    // estáveis desde o Windows 10 1903; se não existirem, o ponteiro é nulo.
    unsafe {
        let set = uxtheme_ordinal(135);
        if !set.is_null() {
            let f: extern "system" fn(i32) -> i32 = std::mem::transmute(set);
            f(if p.dark { 2 } else { 3 });
        }
        let flush = uxtheme_ordinal(136);
        if !flush.is_null() {
            let f: extern "system" fn() = std::mem::transmute(flush);
            f();
        }
    }
    old.dark != p.dark
}

/// Moldura da janela no tema atual.
pub fn theme_frame(h: HWND) {
    let on = i32::from(pal().dark);
    // SAFETY: atributo DWMWA_USE_IMMERSIVE_DARK_MODE recebe um BOOL.
    unsafe {
        DwmSetWindowAttribute(h, 20, (&raw const on).cast(), 4);
    }
}

/// Barras de rolagem e partes nativas de um controle no tema atual.
pub fn theme_control(h: HWND) {
    let name = wide(if pal().dark {
        "DarkMode_Explorer"
    } else {
        "Explorer"
    });
    // SAFETY: ordinal 133 = AllowDarkModeForWindow(HWND, bool); texto vive na chamada.
    unsafe {
        let allow = uxtheme_ordinal(133);
        if !allow.is_null() {
            let f: extern "system" fn(HWND, bool) -> bool = std::mem::transmute(allow);
            f(h, pal().dark);
        }
        SetWindowTheme(h, name.as_ptr(), null());
    }
}

pub fn start_gdiplus() {
    let i = GdiplusStartupInput {
        version: 1,
        callback: null(),
        no_thread: 0,
        no_codecs: 0,
    };
    let mut token = 0usize;
    // SAFETY: estruturas válidas; o GDI+ fica ativo até o fim do processo.
    unsafe {
        GdiplusStartup(&mut token, &i, null_mut());
    }
}

/// Imagem de 32 bits (BGRA pré-multiplicado) pronta para desenhar.
pub struct Bitmap {
    handle: HANDLE,
    pub w: i32,
    pub h: i32,
}

impl Bitmap {
    pub fn new(w: i32, h: i32, pixels: &[u8]) -> Option<Bitmap> {
        let need = (w.max(0) as usize)
            .checked_mul(h.max(0) as usize)?
            .checked_mul(4)?;
        if need == 0 || pixels.len() < need {
            return None;
        }
        let bi = BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        };
        let mut bits = null_mut();
        // SAFETY: cabeçalho válido; `bits` recebe uma área de exatamente w*h*4 bytes.
        unsafe {
            let handle = CreateDIBSection(null_mut(), &bi, 0, &mut bits, null_mut(), 0);
            if handle.is_null() || bits.is_null() {
                return None;
            }
            std::ptr::copy_nonoverlapping(pixels.as_ptr(), bits.cast::<u8>(), need);
            Some(Bitmap { handle, w, h })
        }
    }
}

impl Drop for Bitmap {
    fn drop(&mut self) {
        // SAFETY: bitmap nosso, fora de qualquer DC.
        unsafe {
            DeleteObject(self.handle);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Align {
    Left,
    Center,
    Right,
}

/// Superfície de desenho em memória.
pub struct Canvas {
    pub dc: HDC,
}

impl Canvas {
    pub fn fill(&self, r: RECT, c: Color) {
        // SAFETY: DC e pincel válidos.
        unsafe {
            FillRect(self.dc, &r, brush(c));
        }
    }

    /// Retângulo de cantos arredondados, com preenchimento e/ou contorno.
    pub fn round(&self, r: RECT, radius: i32, fill: Option<Color>, stroke: Option<Color>) {
        if r.w() <= 0 || r.h() <= 0 {
            return;
        }
        let d = (radius * 2).min(r.w()).min(r.h()).max(1) as f32;
        let half = if stroke.is_some() { 0.5 } else { 0.0 };
        let (x, y) = (r.left as f32 + half, r.top as f32 + half);
        let (w, h) = (r.w() as f32 - half * 2.0, r.h() as f32 - half * 2.0);
        let argb = |c: Color| 0xFF00_0000 | c;
        // SAFETY: objetos GDI+ criados e liberados aqui; ponteiros de saída válidos.
        unsafe {
            // o GDI+ deixa recorte e origem alterados no DC: isola cada desenho
            let saved = SaveDC(self.dc);
            let (mut gp, mut p) = (null_mut(), null_mut());
            GdipCreateFromHDC(self.dc, &mut gp);
            GdipSetSmoothingMode(gp, 4);
            GdipCreatePath(0, &mut p);
            GdipAddPathArc(p, x, y, d, d, 180.0, 90.0);
            GdipAddPathArc(p, x + w - d, y, d, d, 270.0, 90.0);
            GdipAddPathArc(p, x + w - d, y + h - d, d, d, 0.0, 90.0);
            GdipAddPathArc(p, x, y + h - d, d, d, 90.0, 90.0);
            GdipClosePathFigure(p);
            if let Some(c) = fill {
                let mut b = null_mut();
                if GdipCreateSolidFill(argb(c), &mut b) == 0 {
                    GdipFillPath(gp, b, p);
                    GdipDeleteBrush(b);
                }
            }
            if let Some(c) = stroke {
                let mut pen = null_mut();
                if GdipCreatePen1(argb(c), 1.0, 2, &mut pen) == 0 {
                    GdipDrawPath(gp, pen, p);
                    GdipDeletePen(pen);
                }
            }
            GdipDeletePath(p);
            GdipDeleteGraphics(gp);
            RestoreDC(self.dc, saved);
        }
    }

    fn draw_text(&self, s: &str, r: &mut RECT, f: Font, c: Color, flags: u32) -> i32 {
        let w: Vec<u16> = s.encode_utf16().collect();
        if w.is_empty() {
            return 0;
        }
        // SAFETY: texto com tamanho informado; fonte válida; DC restaurado.
        unsafe {
            let old = SelectObject(self.dc, font(f));
            SetBkMode(self.dc, TRANSPARENT);
            SetTextColor(self.dc, cref(c));
            let h = DrawTextW(self.dc, w.as_ptr(), w.len() as i32, r, flags | DT_NOPREFIX);
            SelectObject(self.dc, old);
            h
        }
    }

    /// Uma linha, centralizada na vertical, com reticências se não couber.
    pub fn text(&self, s: &str, r: RECT, f: Font, c: Color, a: Align) {
        let side = match a {
            Align::Left => 0,
            Align::Center => DT_CENTER,
            Align::Right => DT_RIGHT,
        };
        let flags = DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | side;
        self.draw_text(s, &mut r.clone(), f, c, flags);
    }

    /// Texto em várias linhas. Devolve a altura usada.
    pub fn wrapped(&self, s: &str, r: RECT, f: Font, c: Color) -> i32 {
        self.draw_text(s, &mut r.clone(), f, c, DT_WORDBREAK | DT_EDITCONTROL)
    }

    pub fn wrapped_height(&self, s: &str, width: i32, f: Font) -> i32 {
        let mut r = RECT::at(0, 0, width, 0);
        self.draw_text(s, &mut r, f, 0, DT_WORDBREAK | DT_EDITCONTROL | DT_CALCRECT);
        r.h()
    }

    pub fn text_width(&self, s: &str, f: Font) -> i32 {
        let mut r = RECT::default();
        self.draw_text(s, &mut r, f, 0, DT_SINGLELINE | DT_CALCRECT);
        r.w()
    }

    pub fn image(&self, b: &Bitmap, x: i32, y: i32) {
        const AC_SRC_ALPHA: u8 = 1;
        let f = BLENDFUNCTION {
            BlendOp: 0,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA,
        };
        // SAFETY: o bitmap fica selecionado só durante a cópia.
        unsafe {
            let dc = CreateCompatibleDC(self.dc);
            let old = SelectObject(dc, b.handle);
            AlphaBlend(self.dc, x, y, b.w, b.h, dc, 0, 0, b.w, b.h, f);
            SelectObject(dc, old);
            DeleteDC(dc);
        }
    }

    /// Ícone da lista de imagens do sistema.
    pub fn system_icon(&self, list: HANDLE, index: i32, x: i32, y: i32) {
        const ILD_TRANSPARENT: u32 = 1;
        // SAFETY: lista do sistema, válida durante o processo.
        unsafe {
            ImageList_Draw(list, index, self.dc, x, y, ILD_TRANSPARENT);
        }
    }

    pub fn icon(&self, icon: HANDLE, x: i32, y: i32, size: i32) {
        const DI_NORMAL: u32 = 3;
        // SAFETY: ícone válido ou nulo (a chamada só falha).
        unsafe {
            DrawIconEx(self.dc, x, y, icon, size, size, 0, null_mut(), DI_NORMAL);
        }
    }

    /// Restringe o desenho a `r` durante `f`.
    pub fn clipped(&self, r: RECT, f: impl FnOnce(&Canvas)) {
        // SAFETY: estado do DC salvo e restaurado.
        unsafe {
            let n = SaveDC(self.dc);
            IntersectClipRect(self.dc, r.left, r.top, r.right, r.bottom);
            f(self);
            RestoreDC(self.dc, n);
        }
    }
}

/// Desenha `area` em memória e copia de uma vez para `dc`. As coordenadas são as da janela.
pub fn buffered(dc: HDC, area: RECT, draw: impl FnOnce(&Canvas)) {
    if area.w() <= 0 || area.h() <= 0 {
        return;
    }
    // SAFETY: todos os objetos são criados, desfeitos e liberados aqui.
    unsafe {
        let mem = CreateCompatibleDC(dc);
        let bmp = CreateCompatibleBitmap(dc, area.w(), area.h());
        let old = SelectObject(mem, bmp);
        SetWindowOrgEx(mem, area.left, area.top, null_mut());
        draw(&Canvas { dc: mem });
        BitBlt(
            dc,
            area.left,
            area.top,
            area.w(),
            area.h(),
            mem,
            area.left,
            area.top,
            SRCCOPY,
        );
        SelectObject(mem, old);
        DeleteObject(bmp);
        DeleteDC(mem);
    }
}

/// Responde a WM_PAINT.
pub fn paint(h: HWND, draw: impl FnOnce(&Canvas, RECT)) {
    // SAFETY: par BeginPaint/EndPaint com estrutura zerada.
    unsafe {
        let mut ps: PAINTSTRUCT = std::mem::zeroed();
        let dc = BeginPaint(h, &mut ps);
        if !dc.is_null() {
            let r = ps.rcPaint;
            buffered(dc, r, |c| draw(c, r));
        }
        EndPaint(h, &ps);
    }
}

/// Mede fora da pintura.
pub fn measure<R>(h: HWND, f: impl FnOnce(&Canvas) -> R) -> R {
    // SAFETY: DC devolvido logo depois; nenhum desenho GDI+ é feito ao medir.
    unsafe {
        let dc = GetDC(h);
        let r = f(&Canvas { dc });
        ReleaseDC(h, dc);
        r
    }
}
