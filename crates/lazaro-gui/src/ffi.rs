//! Declarações Win32 usadas pela janela e invólucros pequenos. Só x64/MSVC.

#![allow(
    non_snake_case,
    non_camel_case_types,
    clippy::upper_case_acronyms,
    dead_code
)]

use std::ffi::c_void;
use std::ptr::{null, null_mut};

pub type HANDLE = *mut c_void;
pub type HWND = HANDLE;
pub type HDC = HANDLE;
pub type WPARAM = usize;
pub type LPARAM = isize;
pub type LRESULT = isize;
pub type BOOL = i32;
pub type WNDPROC = unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT;
pub type SUBCLASSPROC =
    unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM, usize, usize) -> LRESULT;

#[repr(C)]
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct POINT {
    pub x: i32,
    pub y: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct RECT {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

#[repr(C)]
pub struct MSG {
    pub hwnd: HWND,
    pub message: u32,
    pub wParam: WPARAM,
    pub lParam: LPARAM,
    pub time: u32,
    pub pt: POINT,
}

#[repr(C)]
pub struct WNDCLASSEXW {
    pub cbSize: u32,
    pub style: u32,
    pub lpfnWndProc: Option<WNDPROC>,
    pub cbClsExtra: i32,
    pub cbWndExtra: i32,
    pub hInstance: HANDLE,
    pub hIcon: HANDLE,
    pub hCursor: HANDLE,
    pub hbrBackground: HANDLE,
    pub lpszMenuName: *const u16,
    pub lpszClassName: *const u16,
    pub hIconSm: HANDLE,
}

#[repr(C)]
pub struct PAINTSTRUCT {
    pub hdc: HDC,
    pub fErase: BOOL,
    pub rcPaint: RECT,
    pub fRestore: BOOL,
    pub fIncUpdate: BOOL,
    pub rgbReserved: [u8; 32],
}

#[repr(C)]
pub struct DRAWITEMSTRUCT {
    pub CtlType: u32,
    pub CtlID: u32,
    pub itemID: u32,
    pub itemAction: u32,
    pub itemState: u32,
    pub hwndItem: HWND,
    pub hDC: HDC,
    pub rcItem: RECT,
    pub itemData: usize,
}

#[repr(C)]
pub struct NMHDR {
    pub hwndFrom: HWND,
    pub idFrom: usize,
    pub code: u32,
}

#[repr(C)]
pub struct NMCUSTOMDRAW {
    pub hdr: NMHDR,
    pub dwDrawStage: u32,
    pub hdc: HDC,
    pub rc: RECT,
    pub dwItemSpec: usize,
    pub uItemState: u32,
    pub lItemlParam: LPARAM,
}

#[repr(C)]
pub struct LVITEMW {
    pub mask: u32,
    pub iItem: i32,
    pub iSubItem: i32,
    pub state: u32,
    pub stateMask: u32,
    pub pszText: *mut u16,
    pub cchTextMax: i32,
    pub iImage: i32,
    pub lParam: LPARAM,
    pub iIndent: i32,
    pub iGroupId: i32,
    pub cColumns: u32,
    pub puColumns: *mut u32,
    pub piColFmt: *mut i32,
    pub iGroup: i32,
}

#[repr(C)]
pub struct NMLVDISPINFOW {
    pub hdr: NMHDR,
    pub item: LVITEMW,
}

#[repr(C)]
pub struct NMLISTVIEW {
    pub hdr: NMHDR,
    pub iItem: i32,
    pub iSubItem: i32,
    pub uNewState: u32,
    pub uOldState: u32,
    pub uChanged: u32,
    pub ptAction: POINT,
    pub lParam: LPARAM,
}

#[repr(C)]
pub struct LVFINDINFOW {
    pub flags: u32,
    pub psz: *const u16,
    pub lParam: LPARAM,
    pub pt: POINT,
    pub vkDirection: u32,
}

#[repr(C)]
pub struct NMLVFINDITEMW {
    pub hdr: NMHDR,
    pub iStart: i32,
    pub lvfi: LVFINDINFOW,
}

#[repr(C)]
pub struct LVCOLUMNW {
    pub mask: u32,
    pub fmt: i32,
    pub cx: i32,
    pub pszText: *mut u16,
    pub cchTextMax: i32,
    pub iSubItem: i32,
    pub iImage: i32,
    pub iOrder: i32,
    pub cxMin: i32,
    pub cxDefault: i32,
    pub cxIdeal: i32,
}

#[repr(C)]
pub struct TVITEMW {
    pub mask: u32,
    pub hItem: HANDLE,
    pub state: u32,
    pub stateMask: u32,
    pub pszText: *mut u16,
    pub cchTextMax: i32,
    pub iImage: i32,
    pub iSelectedImage: i32,
    pub cChildren: i32,
    pub lParam: LPARAM,
}

#[repr(C)]
pub struct TVINSERTSTRUCTW {
    pub hParent: HANDLE,
    pub hInsertAfter: HANDLE,
    pub item: TVITEMW,
    /// O Windows declara uma união com a versão estendida do item.
    pub extra: [u64; 4],
}

#[repr(C)]
pub struct NMTREEVIEWW {
    pub hdr: NMHDR,
    pub action: u32,
    pub itemOld: TVITEMW,
    pub itemNew: TVITEMW,
    pub ptDrag: POINT,
}

#[repr(C)]
pub struct NMTVDISPINFOW {
    pub hdr: NMHDR,
    pub item: TVITEMW,
}

#[repr(C)]
pub struct INITCOMMONCONTROLSEX {
    pub dwSize: u32,
    pub dwICC: u32,
}

#[repr(C)]
pub struct MINMAXINFO {
    pub ptReserved: POINT,
    pub ptMaxSize: POINT,
    pub ptMaxPosition: POINT,
    pub ptMinTrackSize: POINT,
    pub ptMaxTrackSize: POINT,
}

#[repr(C)]
pub struct SCROLLINFO {
    pub cbSize: u32,
    pub fMask: u32,
    pub nMin: i32,
    pub nMax: i32,
    pub nPage: u32,
    pub nPos: i32,
    pub nTrackPos: i32,
}

#[repr(C)]
pub struct TRACKMOUSEEVENT {
    pub cbSize: u32,
    pub dwFlags: u32,
    pub hwndTrack: HWND,
    pub dwHoverTime: u32,
}

#[repr(C)]
#[derive(Default)]
pub struct BITMAPINFOHEADER {
    pub biSize: u32,
    pub biWidth: i32,
    pub biHeight: i32,
    pub biPlanes: u16,
    pub biBitCount: u16,
    pub biCompression: u32,
    pub biSizeImage: u32,
    pub biXPelsPerMeter: i32,
    pub biYPelsPerMeter: i32,
    pub biClrUsed: u32,
    pub biClrImportant: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct BLENDFUNCTION {
    pub BlendOp: u8,
    pub BlendFlags: u8,
    pub SourceConstantAlpha: u8,
    pub AlphaFormat: u8,
}

#[repr(C)]
pub struct SHFILEINFOW {
    pub hIcon: HANDLE,
    pub iIcon: i32,
    pub dwAttributes: u32,
    pub szDisplayName: [u16; 260],
    pub szTypeName: [u16; 80],
}

#[repr(C)]
pub struct SHSTOCKICONINFO {
    pub cbSize: u32,
    pub hIcon: HANDLE,
    pub iSysImageIndex: i32,
    pub iIcon: i32,
    pub szPath: [u16; 260],
}

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct GUID(pub u32, pub u16, pub u16, pub [u8; 8]);

#[repr(C, packed)]
pub struct TASKDIALOG_BUTTON {
    pub nButtonID: i32,
    pub pszButtonText: *const u16,
}

#[repr(C, packed)]
pub struct TASKDIALOGCONFIG {
    pub cbSize: u32,
    pub hwndParent: HWND,
    pub hInstance: HANDLE,
    pub dwFlags: i32,
    pub dwCommonButtons: i32,
    pub pszWindowTitle: *const u16,
    pub pszMainIcon: *const u16,
    pub pszMainInstruction: *const u16,
    pub pszContent: *const u16,
    pub cButtons: u32,
    pub pButtons: *const TASKDIALOG_BUTTON,
    pub nDefaultButton: i32,
    pub cRadioButtons: u32,
    pub pRadioButtons: *const TASKDIALOG_BUTTON,
    pub nDefaultRadioButton: i32,
    pub pszVerificationText: *const u16,
    pub pszExpandedInformation: *const u16,
    pub pszExpandedControlText: *const u16,
    pub pszCollapsedControlText: *const u16,
    pub pszFooterIcon: *const u16,
    pub pszFooter: *const u16,
    pub pfCallback: *const c_void,
    pub lpCallbackData: isize,
    pub cxWidth: u32,
}

// ---------- mensagens e estilos ----------

pub const WM_DESTROY: u32 = 0x0002;
pub const WM_SIZE: u32 = 0x0005;
pub const WM_SETFOCUS: u32 = 0x0007;
pub const WM_KILLFOCUS: u32 = 0x0008;
pub const WM_SETREDRAW: u32 = 0x000B;
pub const WM_PAINT: u32 = 0x000F;
pub const WM_CLOSE: u32 = 0x0010;
pub const WM_ERASEBKGND: u32 = 0x0014;
pub const WM_SETTINGCHANGE: u32 = 0x001A;
pub const WM_SETCURSOR: u32 = 0x0020;
pub const WM_GETMINMAXINFO: u32 = 0x0024;
pub const WM_DRAWITEM: u32 = 0x002B;
pub const WM_SETFONT: u32 = 0x0030;
pub const WM_NOTIFY: u32 = 0x004E;
pub const WM_CONTEXTMENU: u32 = 0x007B;
pub const WM_SETICON: u32 = 0x0080;
pub const WM_GETDLGCODE: u32 = 0x0087;
pub const WM_NCDESTROY: u32 = 0x0082;
pub const WM_KEYDOWN: u32 = 0x0100;
pub const WM_SYSKEYDOWN: u32 = 0x0104;
pub const WM_COMMAND: u32 = 0x0111;
pub const WM_TIMER: u32 = 0x0113;
pub const WM_VSCROLL: u32 = 0x0115;
pub const WM_CTLCOLOREDIT: u32 = 0x0133;
pub const WM_CTLCOLORBTN: u32 = 0x0135;
pub const WM_CTLCOLORSTATIC: u32 = 0x0138;
pub const WM_MOUSEMOVE: u32 = 0x0200;
pub const WM_LBUTTONDOWN: u32 = 0x0201;
pub const WM_LBUTTONUP: u32 = 0x0202;
pub const WM_MOUSEWHEEL: u32 = 0x020A;
pub const WM_XBUTTONUP: u32 = 0x020C;
pub const WM_CAPTURECHANGED: u32 = 0x0215;
pub const WM_DEVICECHANGE: u32 = 0x0219;
pub const WM_MOUSELEAVE: u32 = 0x02A3;
pub const WM_DPICHANGED: u32 = 0x02E0;
pub const WM_APP: u32 = 0x8000;

pub const WS_CHILD: u32 = 0x4000_0000;
pub const WS_VISIBLE: u32 = 0x1000_0000;
pub const WS_CLIPCHILDREN: u32 = 0x0200_0000;
pub const WS_CLIPSIBLINGS: u32 = 0x0400_0000;
pub const WS_VSCROLL: u32 = 0x0020_0000;
pub const WS_TABSTOP: u32 = 0x0001_0000;
pub const WS_OVERLAPPEDWINDOW: u32 = 0x00CF_0000;
pub const WS_EX_CONTROLPARENT: u32 = 0x0001_0000;
pub const CW_USEDEFAULT: i32 = 0x8000_0000_u32 as i32;
pub const CS_VREDRAW: u32 = 0x1;
pub const CS_HREDRAW: u32 = 0x2;
pub const CS_DBLCLKS: u32 = 0x8;
pub const SW_HIDE: i32 = 0;
pub const SW_SHOWNORMAL: i32 = 1;
pub const SW_SHOWMAXIMIZED: i32 = 3;
pub const SW_SHOWNA: i32 = 8;
pub const IDC_ARROW: usize = 32512;
pub const IDC_HAND: usize = 32649;
pub const IDC_SIZEWE: usize = 32644;
pub const GWL_STYLE: i32 = -16;
pub const SWP_NOZORDER: u32 = 0x4;
pub const SWP_NOACTIVATE: u32 = 0x10;

pub const BS_OWNERDRAW: u32 = 0xB;
pub const ODS_SELECTED: u32 = 0x1;
pub const ODS_DISABLED: u32 = 0x4;
pub const ODS_FOCUS: u32 = 0x10;
pub const ODS_NOFOCUSRECT: u32 = 0x200;

pub const ES_MULTILINE: u32 = 0x0004;
pub const ES_AUTOHSCROLL: u32 = 0x0080;
pub const ES_READONLY: u32 = 0x0800;
pub const EM_SETSEL: u32 = 0x00B1;
pub const EM_SETLIMITTEXT: u32 = 0x00C5;
pub const EM_SETCUEBANNER: u32 = 0x1501;
pub const EN_CHANGE: u16 = 0x0300;
pub const EN_SETFOCUS: u16 = 0x0100;
pub const EN_KILLFOCUS: u16 = 0x0200;

pub const LVS_REPORT: u32 = 0x0001;
pub const LVS_TYPEMASK: u32 = 0x0003;
pub const LVS_ICON: u32 = 0x0000;
pub const LVS_SHOWSELALWAYS: u32 = 0x0008;
pub const LVS_SHAREIMAGELISTS: u32 = 0x0040;
pub const LVS_AUTOARRANGE: u32 = 0x0100;
pub const LVS_OWNERDATA: u32 = 0x1000;
pub const LVS_EX_FULLROWSELECT: usize = 0x0020;
pub const LVS_EX_DOUBLEBUFFER: usize = 0x0001_0000;
pub const LVM_SETBKCOLOR: u32 = 0x1001;
pub const LVM_SETIMAGELIST: u32 = 0x1003;
pub const LVM_GETITEMCOUNT: u32 = 0x1004;
pub const LVM_GETNEXTITEM: u32 = 0x100C;
pub const LVM_GETITEMRECT: u32 = 0x100E;
pub const LVM_ENSUREVISIBLE: u32 = 0x1013;
pub const LVM_REDRAWITEMS: u32 = 0x1015;
pub const LVM_DELETECOLUMN: u32 = 0x101C;
pub const LVM_GETCOLUMNWIDTH: u32 = 0x101D;
pub const LVM_SETCOLUMNWIDTH: u32 = 0x101E;
pub const LVM_GETHEADER: u32 = 0x101F;
pub const LVM_SETTEXTCOLOR: u32 = 0x1024;
pub const LVM_SETTEXTBKCOLOR: u32 = 0x1026;
pub const LVM_GETTOPINDEX: u32 = 0x1027;
pub const LVM_GETCOUNTPERPAGE: u32 = 0x1028;
pub const LVM_SETITEMSTATE: u32 = 0x102B;
pub const LVM_GETITEMSTATE: u32 = 0x102C;
pub const LVM_SETITEMCOUNT: u32 = 0x102F;
pub const LVM_GETSELECTEDCOUNT: u32 = 0x1032;
pub const LVM_SETICONSPACING: u32 = 0x1035;
pub const LVM_SETEXTENDEDLISTVIEWSTYLE: u32 = 0x1036;
pub const LVM_INSERTCOLUMNW: u32 = 0x1061;
pub const LVM_ARRANGE: u32 = 0x1016;
pub const LVCF_FMT: u32 = 0x1;
pub const LVCF_WIDTH: u32 = 0x2;
pub const LVCF_TEXT: u32 = 0x4;
pub const LVCF_SUBITEM: u32 = 0x8;
pub const LVIF_TEXT: u32 = 0x1;
pub const LVIS_FOCUSED: u32 = 0x1;
pub const LVIS_SELECTED: u32 = 0x2;
pub const LVNI_FOCUSED: usize = 0x1;
pub const LVNI_SELECTED: usize = 0x2;
pub const LVSIL_NORMAL: usize = 0;
pub const LVSIL_SMALL: usize = 1;
pub const LVN_ITEMCHANGED: u32 = (-101i32) as u32;
pub const LVN_COLUMNCLICK: u32 = (-108i32) as u32;
pub const LVN_ITEMACTIVATE: u32 = (-114i32) as u32;
pub const LVN_ODSTATECHANGED: u32 = (-115i32) as u32;
pub const LVN_GETDISPINFOW: u32 = (-177i32) as u32;
pub const LVN_ODFINDITEMW: u32 = (-179i32) as u32;
pub const LVFI_STRING: u32 = 0x2;
pub const LVFI_PARTIAL: u32 = 0x8;
pub const LVFI_WRAP: u32 = 0x20;

pub const NM_CUSTOMDRAW: u32 = (-12i32) as u32;
pub const CDDS_PREPAINT: u32 = 0x1;
pub const CDDS_POSTPAINT: u32 = 0x2;
pub const CDDS_ITEMPREPAINT: u32 = 0x0001_0001;
pub const CDRF_DODEFAULT: LRESULT = 0x0;
pub const CDRF_SKIPDEFAULT: LRESULT = 0x4;
pub const CDRF_NOTIFYPOSTPAINT: LRESULT = 0x10;
pub const CDRF_NOTIFYITEMDRAW: LRESULT = 0x20;
pub const CDIS_SELECTED: u32 = 0x1;
pub const CDIS_FOCUS: u32 = 0x10;
pub const CDIS_HOT: u32 = 0x40;

pub const HDM_GETITEMCOUNT: u32 = 0x1200;
pub const HDM_GETITEMRECT: u32 = 0x1207;

pub const TVS_HASBUTTONS: u32 = 0x1;
pub const TVS_LINESATROOT: u32 = 0x4;
pub const TVS_SHOWSELALWAYS: u32 = 0x20;
pub const TVS_FULLROWSELECT: u32 = 0x1000;
pub const TVS_NOHSCROLL: u32 = 0x8000;
pub const TVS_EX_DOUBLEBUFFER: usize = 0x4;
pub const TVS_EX_FADEINOUTEXPANDOS: usize = 0x40;
pub const TVM_DELETEITEM: u32 = 0x1101;
pub const TVM_EXPAND: u32 = 0x1102;
pub const TVM_SETIMAGELIST: u32 = 0x1109;
pub const TVM_GETNEXTITEM: u32 = 0x110A;
pub const TVM_SELECTITEM: u32 = 0x110B;
pub const TVM_ENSUREVISIBLE: u32 = 0x1114;
pub const TVM_SETITEMHEIGHT: u32 = 0x111B;
pub const TVM_SETBKCOLOR: u32 = 0x111D;
pub const TVM_SETTEXTCOLOR: u32 = 0x111E;
pub const TVM_SETEXTENDEDSTYLE: u32 = 0x112C;
pub const TVM_INSERTITEMW: u32 = 0x1132;
pub const TVM_GETITEMW: u32 = 0x113E;
pub const TVGN_CARET: usize = 0x9;
pub const TVE_COLLAPSE: usize = 0x1;
pub const TVE_EXPAND: usize = 0x2;
pub const TVI_ROOT: isize = -0x10000;
pub const TVI_LAST: isize = -0xFFFE;
pub const TVIF_TEXT: u32 = 0x1;
pub const TVIF_IMAGE: u32 = 0x2;
pub const TVIF_PARAM: u32 = 0x4;
pub const TVIF_HANDLE: u32 = 0x10;
pub const TVIF_SELECTEDIMAGE: u32 = 0x20;
pub const TVIF_CHILDREN: u32 = 0x40;
pub const TVN_SELCHANGEDW: u32 = (-451i32) as u32;
pub const TVN_GETDISPINFOW: u32 = (-452i32) as u32;
pub const TVN_ITEMEXPANDINGW: u32 = (-454i32) as u32;
pub const TVN_ITEMEXPANDEDW: u32 = (-455i32) as u32;
pub const TVC_BYMOUSE: u32 = 1;
pub const TVC_BYKEYBOARD: u32 = 2;

pub const ICC_LISTVIEW_CLASSES: u32 = 0x0001;
pub const ICC_TREEVIEW_CLASSES: u32 = 0x0002;
pub const ICC_STANDARD_CLASSES: u32 = 0x4000;

pub const VK_BACK: usize = 0x08;
pub const VK_TAB: usize = 0x09;
pub const VK_RETURN: usize = 0x0D;
pub const VK_SHIFT: i32 = 0x10;
pub const VK_CONTROL: i32 = 0x11;
pub const VK_MENU: i32 = 0x12;
pub const VK_ESCAPE: usize = 0x1B;
pub const VK_SPACE: usize = 0x20;
pub const VK_PRIOR: usize = 0x21;
pub const VK_NEXT: usize = 0x22;
pub const VK_LEFT: usize = 0x25;
pub const VK_UP: usize = 0x26;
pub const VK_RIGHT: usize = 0x27;
pub const VK_DOWN: usize = 0x28;
pub const VK_F5: usize = 0x74;

pub const SB_VERT: i32 = 1;
pub const SIF_ALL: u32 = 0x17;
pub const TME_LEAVE: u32 = 0x2;

pub const MF_STRING: u32 = 0x0;
pub const MF_GRAYED: u32 = 0x1;
pub const MF_CHECKED: u32 = 0x8;
pub const MF_SEPARATOR: u32 = 0x800;
pub const TPM_RETURNCMD: u32 = 0x100;
pub const TPM_NONOTIFY: u32 = 0x80;

pub const DT_CENTER: u32 = 0x1;
pub const DT_RIGHT: u32 = 0x2;
pub const DT_VCENTER: u32 = 0x4;
pub const DT_WORDBREAK: u32 = 0x10;
pub const DT_SINGLELINE: u32 = 0x20;
pub const DT_CALCRECT: u32 = 0x400;
pub const DT_NOPREFIX: u32 = 0x800;
pub const DT_PATH_ELLIPSIS: u32 = 0x4000;
pub const DT_END_ELLIPSIS: u32 = 0x8000;
pub const DT_EDITCONTROL: u32 = 0x2000;
pub const SRCCOPY: u32 = 0x00CC_0020;
pub const TRANSPARENT: i32 = 1;
pub const HALFTONE: i32 = 4;

pub const SHGFI_ICON: u32 = 0x100;
pub const SHGFI_SYSICONINDEX: u32 = 0x4000;
pub const SHGFI_SMALLICON: u32 = 0x1;
pub const SHGFI_USEFILEATTRIBUTES: u32 = 0x10;
pub const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
pub const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;
pub const SHGSI_ICON: u32 = 0x100;

pub const IDI_ERROR: *const u16 = 65534 as *const u16;
pub const IDI_WARN: *const u16 = 65535 as *const u16;
pub const IDI_INFO: *const u16 = 65533 as *const u16;

#[link(name = "user32")]
unsafe extern "system" {
    pub fn RegisterClassExW(wc: *const WNDCLASSEXW) -> u16;
    pub fn CreateWindowExW(
        ex: u32,
        class: *const u16,
        title: *const u16,
        style: u32,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        parent: HWND,
        menu: HANDLE,
        inst: HANDLE,
        param: *mut c_void,
    ) -> HWND;
    pub fn DefWindowProcW(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT;
    pub fn GetMessageW(msg: *mut MSG, h: HWND, min: u32, max: u32) -> BOOL;
    pub fn TranslateMessage(msg: *const MSG) -> BOOL;
    pub fn DispatchMessageW(msg: *const MSG) -> LRESULT;
    pub fn IsDialogMessageW(h: HWND, msg: *mut MSG) -> BOOL;
    pub fn PostMessageW(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> BOOL;
    pub fn SendMessageW(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT;
    pub fn PostQuitMessage(code: i32);
    pub fn MoveWindow(h: HWND, x: i32, y: i32, w: i32, hgt: i32, repaint: BOOL) -> BOOL;
    pub fn SetWindowPos(h: HWND, a: HWND, x: i32, y: i32, w: i32, hg: i32, f: u32) -> BOOL;
    pub fn GetClientRect(h: HWND, r: *mut RECT) -> BOOL;
    pub fn GetWindowRect(h: HWND, r: *mut RECT) -> BOOL;
    pub fn SetWindowTextW(h: HWND, s: *const u16) -> BOOL;
    pub fn GetWindowTextW(h: HWND, s: *mut u16, n: i32) -> i32;
    pub fn GetWindowTextLengthW(h: HWND) -> i32;
    pub fn EnableWindow(h: HWND, on: BOOL) -> BOOL;
    pub fn IsWindowEnabled(h: HWND) -> BOOL;
    pub fn IsWindowVisible(h: HWND) -> BOOL;
    pub fn IsChild(parent: HWND, h: HWND) -> BOOL;
    pub fn ShowWindow(h: HWND, cmd: i32) -> BOOL;
    pub fn UpdateWindow(h: HWND) -> BOOL;
    pub fn DestroyWindow(h: HWND) -> BOOL;
    pub fn LoadCursorW(inst: HANDLE, name: *const u16) -> HANDLE;
    pub fn LoadImageW(i: HANDLE, n: *const u16, t: u32, w: i32, h: i32, f: u32) -> HANDLE;
    pub fn SetCursor(c: HANDLE) -> HANDLE;
    pub fn DestroyIcon(i: HANDLE) -> BOOL;
    pub fn DrawIconEx(
        dc: HDC,
        x: i32,
        y: i32,
        icon: HANDLE,
        w: i32,
        h: i32,
        step: u32,
        br: HANDLE,
        flags: u32,
    ) -> BOOL;
    pub fn SetTimer(h: HWND, id: usize, ms: u32, f: *const c_void) -> usize;
    pub fn KillTimer(h: HWND, id: usize) -> BOOL;
    pub fn SetProcessDpiAwarenessContext(v: isize) -> BOOL;
    pub fn GetDpiForWindow(h: HWND) -> u32;
    pub fn GetDpiForSystem() -> u32;
    pub fn SystemParametersInfoW(a: u32, p: u32, v: *mut c_void, f: u32) -> BOOL;
    pub fn SetFocus(h: HWND) -> HWND;
    pub fn GetFocus() -> HWND;
    pub fn SetCapture(h: HWND) -> HWND;
    pub fn ReleaseCapture() -> BOOL;
    pub fn InvalidateRect(h: HWND, r: *const RECT, erase: BOOL) -> BOOL;
    pub fn GetKeyState(vk: i32) -> i16;
    pub fn BeginPaint(h: HWND, ps: *mut PAINTSTRUCT) -> HDC;
    pub fn EndPaint(h: HWND, ps: *const PAINTSTRUCT) -> BOOL;
    pub fn GetDC(h: HWND) -> HDC;
    pub fn ReleaseDC(h: HWND, dc: HDC) -> i32;
    pub fn FillRect(dc: HDC, r: *const RECT, br: HANDLE) -> i32;
    pub fn DrawTextW(dc: HDC, s: *const u16, n: i32, r: *mut RECT, f: u32) -> i32;
    pub fn TrackMouseEvent(t: *mut TRACKMOUSEEVENT) -> BOOL;
    pub fn GetCursorPos(p: *mut POINT) -> BOOL;
    pub fn ScreenToClient(h: HWND, p: *mut POINT) -> BOOL;
    pub fn ClientToScreen(h: HWND, p: *mut POINT) -> BOOL;
    pub fn SetScrollInfo(h: HWND, bar: i32, si: *const SCROLLINFO, redraw: BOOL) -> i32;
    pub fn GetScrollInfo(h: HWND, bar: i32, si: *mut SCROLLINFO) -> BOOL;
    pub fn CreatePopupMenu() -> HANDLE;
    pub fn AppendMenuW(m: HANDLE, f: u32, id: usize, s: *const u16) -> BOOL;
    pub fn DestroyMenu(m: HANDLE) -> BOOL;
    pub fn TrackPopupMenu(
        m: HANDLE,
        f: u32,
        x: i32,
        y: i32,
        r: i32,
        h: HWND,
        rc: *const RECT,
    ) -> BOOL;
    pub fn GetWindowLongPtrW(h: HWND, i: i32) -> isize;
    pub fn SetWindowLongPtrW(h: HWND, i: i32, v: isize) -> isize;
    pub fn GetDlgCtrlID(h: HWND) -> i32;
    pub fn OpenClipboard(h: HWND) -> BOOL;
    pub fn EmptyClipboard() -> BOOL;
    pub fn SetClipboardData(f: u32, h: HANDLE) -> HANDLE;
    pub fn CloseClipboard() -> BOOL;
    pub fn NotifyWinEvent(event: u32, h: HWND, obj: i32, child: i32);
}

#[link(name = "gdi32")]
unsafe extern "system" {
    pub fn CreateFontW(
        h: i32,
        w: i32,
        esc: i32,
        orient: i32,
        weight: i32,
        italic: u32,
        underline: u32,
        strike: u32,
        charset: u32,
        out_prec: u32,
        clip_prec: u32,
        quality: u32,
        pitch: u32,
        face: *const u16,
    ) -> HANDLE;
    pub fn CreateSolidBrush(c: u32) -> HANDLE;
    pub fn DeleteObject(o: HANDLE) -> BOOL;
    pub fn SelectObject(dc: HDC, o: HANDLE) -> HANDLE;
    pub fn SetTextColor(dc: HDC, c: u32) -> u32;
    pub fn SetBkColor(dc: HDC, c: u32) -> u32;
    pub fn SetBkMode(dc: HDC, m: i32) -> i32;
    pub fn CreateCompatibleDC(dc: HDC) -> HDC;
    pub fn CreateCompatibleBitmap(dc: HDC, w: i32, h: i32) -> HANDLE;
    pub fn DeleteDC(dc: HDC) -> BOOL;
    pub fn BitBlt(
        d: HDC,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        s: HDC,
        sx: i32,
        sy: i32,
        op: u32,
    ) -> BOOL;
    pub fn CreateDIBSection(
        dc: HDC,
        bi: *const BITMAPINFOHEADER,
        usage: u32,
        bits: *mut *mut c_void,
        section: HANDLE,
        offset: u32,
    ) -> HANDLE;
    pub fn SetWindowOrgEx(dc: HDC, x: i32, y: i32, old: *mut POINT) -> BOOL;
    pub fn IntersectClipRect(dc: HDC, l: i32, t: i32, r: i32, b: i32) -> i32;
    pub fn SaveDC(dc: HDC) -> i32;
    pub fn RestoreDC(dc: HDC, n: i32) -> BOOL;
}

#[link(name = "msimg32")]
unsafe extern "system" {
    pub fn AlphaBlend(
        d: HDC,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        s: HDC,
        sx: i32,
        sy: i32,
        sw: i32,
        sh: i32,
        f: BLENDFUNCTION,
    ) -> BOOL;
}

#[repr(C)]
pub struct GdiplusStartupInput {
    pub version: u32,
    pub callback: *const c_void,
    pub no_thread: BOOL,
    pub no_codecs: BOOL,
}

#[link(name = "gdiplus")]
unsafe extern "system" {
    pub fn GdiplusStartup(t: *mut usize, i: *const GdiplusStartupInput, o: *mut c_void) -> i32;
    pub fn GdipCreateFromHDC(dc: HDC, g: *mut HANDLE) -> i32;
    pub fn GdipDeleteGraphics(g: HANDLE) -> i32;
    pub fn GdipSetSmoothingMode(g: HANDLE, m: i32) -> i32;
    pub fn GdipSetPixelOffsetMode(g: HANDLE, m: i32) -> i32;
    pub fn GdipCreatePath(mode: i32, p: *mut HANDLE) -> i32;
    pub fn GdipDeletePath(p: HANDLE) -> i32;
    pub fn GdipAddPathArc(p: HANDLE, x: f32, y: f32, w: f32, h: f32, s: f32, a: f32) -> i32;
    pub fn GdipClosePathFigure(p: HANDLE) -> i32;
    pub fn GdipCreateSolidFill(c: u32, b: *mut HANDLE) -> i32;
    pub fn GdipDeleteBrush(b: HANDLE) -> i32;
    pub fn GdipCreatePen1(c: u32, w: f32, unit: i32, p: *mut HANDLE) -> i32;
    pub fn GdipDeletePen(p: HANDLE) -> i32;
    pub fn GdipFillPath(g: HANDLE, b: HANDLE, p: HANDLE) -> i32;
    pub fn GdipDrawPath(g: HANDLE, pen: HANDLE, p: HANDLE) -> i32;
}

#[link(name = "comctl32")]
unsafe extern "system" {
    pub fn InitCommonControlsEx(icc: *const INITCOMMONCONTROLSEX) -> BOOL;
    pub fn SetWindowSubclass(h: HWND, f: SUBCLASSPROC, id: usize, data: usize) -> BOOL;
    pub fn DefSubclassProc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT;
    pub fn ImageList_Create(w: i32, h: i32, f: u32, n: i32, grow: i32) -> HANDLE;
    pub fn ImageList_Destroy(l: HANDLE) -> BOOL;
    pub fn ImageList_Draw(l: HANDLE, i: i32, dc: HDC, x: i32, y: i32, f: u32) -> BOOL;
    pub fn ImageList_GetIconSize(l: HANDLE, w: *mut i32, h: *mut i32) -> BOOL;
    pub fn TaskDialogIndirect(
        c: *const TASKDIALOGCONFIG,
        button: *mut i32,
        radio: *mut i32,
        check: *mut BOOL,
    ) -> i32;
}

#[link(name = "shell32")]
unsafe extern "system" {
    pub fn ShellExecuteW(
        h: HWND,
        verb: *const u16,
        file: *const u16,
        params: *const u16,
        dir: *const u16,
        show: i32,
    ) -> HANDLE;
    pub fn IsUserAnAdmin() -> BOOL;
    pub fn SHGetFileInfoW(p: *const u16, a: u32, i: *mut SHFILEINFOW, n: u32, f: u32) -> usize;
    pub fn SHGetStockIconInfo(id: u32, f: u32, i: *mut SHSTOCKICONINFO) -> i32;
    pub fn SHGetImageList(which: i32, iid: *const GUID, out: *mut HANDLE) -> i32;
}

#[link(name = "ole32")]
unsafe extern "system" {
    pub fn CoInitializeEx(reserved: *mut c_void, flags: u32) -> i32;
    pub fn CoCreateInstance(
        clsid: *const GUID,
        outer: *mut c_void,
        ctx: u32,
        iid: *const GUID,
        out: *mut HANDLE,
    ) -> i32;
    pub fn CoTaskMemFree(p: *mut c_void);
}

#[link(name = "uxtheme")]
unsafe extern "system" {
    pub fn SetWindowTheme(h: HWND, app: *const u16, ids: *const u16) -> i32;
}

#[link(name = "dwmapi")]
unsafe extern "system" {
    pub fn DwmSetWindowAttribute(h: HWND, a: u32, v: *const c_void, n: u32) -> i32;
}

#[link(name = "advapi32")]
unsafe extern "system" {
    pub fn RegGetValueW(
        key: isize,
        sub: *const u16,
        name: *const u16,
        flags: u32,
        kind: *mut u32,
        data: *mut c_void,
        size: *mut u32,
    ) -> i32;
}

#[link(name = "kernel32")]
unsafe extern "system" {
    pub fn GetModuleHandleW(name: *const u16) -> HANDLE;
    pub fn LoadLibraryW(name: *const u16) -> HANDLE;
    pub fn GetProcAddress(m: HANDLE, name: *const u8) -> *const c_void;
    pub fn GlobalAlloc(f: u32, n: usize) -> HANDLE;
    pub fn GlobalLock(h: HANDLE) -> *mut c_void;
    pub fn GlobalUnlock(h: HANDLE) -> BOOL;
}

// ---------- invólucros ----------

impl RECT {
    pub fn new(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT {
            left,
            top,
            right,
            bottom,
        }
    }
    pub fn at(x: i32, y: i32, w: i32, h: i32) -> RECT {
        RECT::new(x, y, x + w, y + h)
    }
    pub fn w(&self) -> i32 {
        self.right - self.left
    }
    pub fn h(&self) -> i32 {
        self.bottom - self.top
    }
    pub fn has(&self, x: i32, y: i32) -> bool {
        x >= self.left && x < self.right && y >= self.top && y < self.bottom
    }
    pub fn inset(&self, dx: i32, dy: i32) -> RECT {
        RECT::new(
            self.left + dx,
            self.top + dy,
            self.right - dx,
            self.bottom - dy,
        )
    }
    pub fn moved(&self, dx: i32, dy: i32) -> RECT {
        RECT::new(
            self.left + dx,
            self.top + dy,
            self.right + dx,
            self.bottom + dy,
        )
    }
}

/// Texto UTF-16 terminado em zero.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

pub fn send(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: SendMessageW aceita qualquer handle; parâmetros que são ponteiros são montados
    // pelos chamadores e vivem durante a chamada.
    unsafe { SendMessageW(h, m, w, l) }
}

pub fn get_text(h: HWND) -> String {
    // SAFETY: buffer com o tamanho informado ao Windows.
    unsafe {
        let n = GetWindowTextLengthW(h).max(0) as usize;
        let mut buf = vec![0u16; n + 1];
        let got = GetWindowTextW(h, buf.as_mut_ptr(), (n + 1) as i32).max(0) as usize;
        String::from_utf16_lossy(buf.get(..got).unwrap_or(&[]))
    }
}

pub fn set_text(h: HWND, s: &str) {
    let w = wide(s);
    // SAFETY: `w` vive durante a chamada.
    unsafe {
        SetWindowTextW(h, w.as_ptr());
    }
}

pub fn enable(h: HWND, on: bool) {
    // SAFETY: sem ponteiros.
    unsafe {
        if (IsWindowEnabled(h) != 0) != on {
            EnableWindow(h, i32::from(on));
            InvalidateRect(h, null(), 0);
        }
    }
}

pub fn show(h: HWND, on: bool) {
    // SAFETY: sem ponteiros.
    unsafe {
        ShowWindow(h, if on { SW_SHOWNA } else { SW_HIDE });
    }
}

pub fn invalidate(h: HWND) {
    // SAFETY: retângulo nulo = janela toda.
    unsafe {
        InvalidateRect(h, null(), 0);
    }
}

pub fn invalidate_rect(h: HWND, r: RECT) {
    // SAFETY: `r` vive durante a chamada.
    unsafe {
        InvalidateRect(h, &r, 0);
    }
}

pub fn place(h: HWND, r: RECT) {
    // SAFETY: sem ponteiros.
    unsafe {
        MoveWindow(h, r.left, r.top, r.w().max(0), r.h().max(0), 1);
    }
}

pub fn client_rect(h: HWND) -> RECT {
    let mut r = RECT::default();
    // SAFETY: `r` é um RECT válido.
    unsafe {
        GetClientRect(h, &mut r);
    }
    r
}

pub fn focus(h: HWND) {
    // SAFETY: sem ponteiros.
    unsafe {
        SetFocus(h);
    }
}

pub fn focused() -> HWND {
    // SAFETY: sem parâmetros.
    unsafe { GetFocus() }
}

pub fn key_down(vk: i32) -> bool {
    // SAFETY: sem ponteiros.
    unsafe { GetKeyState(vk) < 0 }
}

pub fn set_timer(h: HWND, id: usize, ms: u32) {
    // SAFETY: sem callback, o Windows envia WM_TIMER.
    unsafe {
        SetTimer(h, id, ms, null());
    }
}

pub fn kill_timer(h: HWND, id: usize) {
    // SAFETY: sem ponteiros.
    unsafe {
        KillTimer(h, id);
    }
}

pub fn instance() -> HANDLE {
    // SAFETY: nome nulo = este executável.
    unsafe { GetModuleHandleW(null()) }
}

pub fn create(ex: u32, class: &str, text: &str, style: u32, parent: HWND, id: usize) -> HWND {
    let (c, t) = (wide(class), wide(text));
    // SAFETY: textos vivem durante a chamada.
    unsafe {
        CreateWindowExW(
            ex,
            c.as_ptr(),
            t.as_ptr(),
            style,
            0,
            0,
            0,
            0,
            parent,
            id as HANDLE,
            instance(),
            null_mut(),
        )
    }
}

pub fn set_cursor(id: usize) {
    // SAFETY: cursores do sistema, por número.
    unsafe {
        SetCursor(LoadCursorW(null_mut(), id as *const u16));
    }
}

/// Coordenadas com sinal guardadas num LPARAM.
pub fn point_of(l: LPARAM) -> (i32, i32) {
    (
        (l & 0xFFFF) as i16 as i32,
        ((l >> 16) & 0xFFFF) as i16 as i32,
    )
}

/// Copia `s` para um buffer do Windows de `cap` posições, truncando e terminando em zero.
/// # Safety
/// `buf` deve apontar para `cap` posições graváveis (ou ser nulo).
pub unsafe fn copy_to_buffer(buf: *mut u16, cap: i32, s: &str) {
    if buf.is_null() || cap <= 0 {
        return;
    }
    let cap = cap as usize;
    let text: Vec<u16> = s.encode_utf16().take(cap - 1).chain(Some(0)).collect();
    // SAFETY: `text` tem no máximo `cap` posições.
    unsafe {
        std::ptr::copy_nonoverlapping(text.as_ptr(), buf, text.len());
    }
}

pub fn is_elevated() -> bool {
    // SAFETY: sem parâmetros.
    unsafe { IsUserAnAdmin() != 0 }
}

/// `ShellExecuteW`; devolve `true` em sucesso (valor > 32).
pub fn shell_execute(owner: HWND, verb: &str, file: &str, params: &str) -> bool {
    let (v, f, p) = (wide(verb), wide(file), wide(params));
    // SAFETY: textos vivem durante a chamada.
    let r = unsafe {
        ShellExecuteW(
            owner,
            v.as_ptr(),
            f.as_ptr(),
            p.as_ptr(),
            null(),
            SW_SHOWNORMAL,
        )
    };
    r as usize > 32
}

pub fn copy_text(owner: HWND, s: &str) {
    const CF_UNICODETEXT: u32 = 13;
    const GMEM_MOVEABLE: u32 = 2;
    let w = wide(s);
    // SAFETY: o bloco tem o tamanho do texto; depois de SetClipboardData ele é do sistema.
    unsafe {
        if OpenClipboard(owner) == 0 {
            return;
        }
        EmptyClipboard();
        let h = GlobalAlloc(GMEM_MOVEABLE, w.len() * 2);
        let p = GlobalLock(h).cast::<u16>();
        if !p.is_null() {
            std::ptr::copy_nonoverlapping(w.as_ptr(), p, w.len());
            GlobalUnlock(h);
            SetClipboardData(CF_UNICODETEXT, h);
        }
        CloseClipboard();
    }
}

/// Executa uma resposta ao Windows. Um defeito interno não pode atravessar a chamada (o
/// programa seria encerrado): vira o valor de `otherwise`.
pub fn shield(f: impl FnOnce() -> LRESULT, otherwise: impl FnOnce() -> LRESULT) -> LRESULT {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or_else(|_| otherwise())
}
