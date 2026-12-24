use super::Status;
use super::*;
use std::cell::Cell;
use windows_sys::Win32::{
    Graphics::{Gdi::*, GdiPlus::*},
    UI::{
        Input::KeyboardAndMouse::{GetFocus, IsWindowEnabled},
        Shell::{DefSubclassProc, SetWindowSubclass},
    },
};
pub(super) mod badge;
mod controls;
mod dashboard;
mod lake;
pub(super) mod modal;
pub(super) mod report;
mod rows;
pub(super) mod subs;

const INK: u32 = 0x0f1f24;
const GREEN: u32 = 0x0c8a7b;
const MUTED: u32 = 0x5c727a;
const SOFT: u32 = 0x71868f;
const EDGE: u32 = 0xdbe5e8;
const RULE: u32 = 0xe9f0f2;
const WHITE: u32 = 0xffffff;
const WASH: u32 = 0xf2f6f7;
const TINT: u32 = 0xe4f7f4;
const TINT_EDGE: u32 = 0x9adfd3;
const AMBER: u32 = 0xa15c07;
const ERROR: u32 = 0xc24136;
const ACTION: u32 = 0x0b7d72;
const ACTION_HOT: u32 = 0x096a61;
const SUN: u32 = 0xffb454;
const SUN_HOT: u32 = 0xffc983;
const SUN_DOWN: u32 = 0xf09c3a;
const SUN_INK: u32 = 0x241804;
pub(super) const PANEL: u32 = 0x0d2228;
const PANEL_DARK: u32 = 0x08171b;
const PANEL_2: u32 = 0x153139;
const PANEL_HOVER: u32 = 0x1d404a;
const PANEL_ACTIVE: u32 = 0x134e48;
pub(super) const PANEL_LINE: u32 = 0x274c56;
pub(super) const SUBTLE: u32 = 0x9bb5bc;
pub(super) const MILK: u32 = 0xf4faf9;
pub(super) const MINT: u32 = 0x5eead4;
pub(super) const GOLD: u32 = 0xffc470;
const WIDTH: i32 = 1196;
const HEIGHT: i32 = 690;
const SIDE: i32 = 384;
const SCENE: i32 = 160;
const ROW: i32 = 62;
thread_local! {
 static HAS_SOURCE:Cell<bool>=const{Cell::new(false)};
 static HOT: Cell<HWND>=const{Cell::new(null_mut())};
 static FLAGS:Cell<HBITMAP>=const{Cell::new(null_mut())};
 static FONTS:RefCell<std::collections::BTreeMap<(i32,bool),HFONT>>=const{RefCell::new(std::collections::BTreeMap::new())};
 static DARK:Cell<bool>=const{Cell::new(false)};
 static PAPER:Cell<HBRUSH>=const{Cell::new(null_mut())};
 static SCALE:Cell<f32>=const{Cell::new(1.)};
 static ACTIVE:Cell<Status>=const{Cell::new(Status::Offline)};
 static MODE:Cell<Mode>=const{Cell::new(Mode::All)};
 static SUB_WARN:Cell<u8>=const{Cell::new(0)};
 static SUB_MULTI:Cell<bool>=const{Cell::new(false)};
 static PROGRESS:Cell<Option<(u32,u32)>>=const{Cell::new(None)};
}
fn px(n: i32) -> i32 {
    (n as f32 * SCALE.get()).round() as i32
}
pub(super) fn rgb(c: u32) -> u32 {
    c.swap_bytes() >> 8
}
fn color(c: u32) -> u32 {
    if !DARK.get() {
        return c;
    }
    match c {
        WHITE => 0x0e191d,
        INK => 0xe6f0f2,
        GREEN => 0x5eead4,
        MUTED => 0x9ab0b8,
        SOFT => 0x7d959e,
        EDGE => 0x243b43,
        RULE => 0x192b32,
        WASH => 0x15252b,
        TINT => 0x123836,
        TINT_EDGE => 0x1e5954,
        AMBER => 0xffca80,
        ERROR => 0xff9e8e,
        _ => c,
    }
}
pub(super) unsafe fn apply_scrollbar_theme(h: HWND) {
    use std::sync::OnceLock;
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    type SetThemeFn = unsafe extern "system" fn(HWND, *const u16, *const u16) -> i32;
    static FN: OnceLock<Option<SetThemeFn>> = OnceLock::new();
    if h.is_null() {
        return;
    }
    let func = FN.get_or_init(|| {
        let lib = LoadLibraryW(w!("uxtheme.dll"));
        if lib.is_null() {
            return None;
        }
        GetProcAddress(lib, c"SetWindowTheme".as_ptr().cast())
            .map(|p| std::mem::transmute::<_, SetThemeFn>(p))
    });
    if let Some(set_theme) = func {
        let theme_name = if DARK.get() {
            w!("DarkMode_Explorer")
        } else {
            w!("Explorer")
        };
        let _ = set_theme(h, theme_name, null());
        SetWindowPos(
            h,
            null_mut(),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
    }
}
pub fn progress(ui: Ui, value: Option<(usize, usize)>) {
    let next = value
        .and_then(|(done, total)| (total > 0).then(|| ((done.min(total)) as u32, total as u32)));
    if PROGRESS.replace(next) != next {
        let strip = RECT {
            left: px(412),
            top: px(176),
            right: px(1168),
            bottom: px(183),
        };
        unsafe {
            InvalidateRect(ui.0, &strip, 0);
        }
    }
}
pub fn source(ui: Ui, has: bool) {
    if HAS_SOURCE.replace(has) != has {
        unsafe {
            InvalidateRect(ui.0, null(), 0);
        }
    }
}
pub fn theme(ui: Ui, dark: bool) {
    DARK.set(dark);
    unsafe {
        let old = PAPER.replace(CreateSolidBrush(rgb(color(WHITE))));
        if !old.is_null() {
            DeleteObject(old);
        }
        let attr = dark as i32;
        windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute(
            ui.0,
            20,
            (&attr as *const i32).cast(),
            4,
        );
        apply_scrollbar_theme(GetDlgItem(ui.0, 106));
        RedrawWindow(
            ui.0,
            null(),
            null_mut(),
            RDW_INVALIDATE | RDW_ALLCHILDREN | RDW_ERASE,
        );
    }
}
pub fn tun() -> bool {
    MODE.get().tun()
}
pub fn mode(ui: Ui, mode: Mode) {
    MODE.set(mode);
    unsafe {
        for id in [107, 112, 136] {
            InvalidateRect(GetDlgItem(ui.0, id), null(), 0);
        }
    }
}
pub(super) fn phase(status: Status) -> (&'static str, u32) {
    match status {
        Status::Offline => ("Отключено", SUBTLE),
        Status::Checking => ("Проверяю…", GOLD),
        Status::Online => ("Подключено", MINT),
        Status::Limited => ("Медленно", GOLD),
        Status::Failed => ("Нет связи", 0xff9f8b),
        Status::Unverified => ("Без проверки", SUBTLE),
        Status::Retrying => ("Повтор…", GOLD),
        Status::Blocked => ("Блокировка", 0xff9f8b),
    }
}
pub fn status(ui: Ui, active: Status) {
    if ACTIVE.replace(active) != active {
        unsafe {
            lake::status(ui.0, active);
            InvalidateRect(ui.0, null(), 0);
            for id in [135, 137] {
                InvalidateRect(GetDlgItem(ui.0, id), null(), 0);
            }
        }
    }
}
pub fn sub_tone(ui: Ui, warn: u8) {
    if SUB_WARN.replace(warn) != warn {
        unsafe {
            InvalidateRect(GetDlgItem(ui.0, 132), null(), 0);
        }
    }
}
pub fn sub_switcher(ui: Ui, show_nav: bool) {
    if SUB_MULTI.replace(show_nav) != show_nav {
        let w = if show_nav { 152 } else { 222 };
        unsafe {
            MoveWindow(
                GetDlgItem(ui.0, 139),
                px(24),
                px(518),
                px(24 + w) - px(24),
                px(518 + 42) - px(518),
                1,
            );
        }
    }
}
unsafe fn font(size: i32, bold: bool) -> HFONT {
    FONTS.with_borrow_mut(|cache| {
        *cache.entry((size, bold)).or_insert_with(|| {
            CreateFontW(
                -px(size),
                0,
                0,
                0,
                if bold { 600 } else { 400 },
                0,
                0,
                0,
                1,
                0,
                0,
                5,
                0,
                if bold {
                    w!("Segoe UI Semibold")
                } else {
                    w!("Segoe UI")
                },
            )
        })
    })
}
pub unsafe fn init(ui: Ui) {
    let h = ui.0;
    FLAGS.set(LoadBitmapW(GetModuleHandleW(null()), 12usize as _));
    let dc = GetDC(h);
    let mut area = RECT::default();
    SystemParametersInfoW(SPI_GETWORKAREA, 0, (&mut area as *mut RECT).cast(), 0);
    let scale = GetDeviceCaps(dc, LOGPIXELSY as i32) as f32 / 96.;
    ReleaseDC(h, dc);
    SCALE.set(
        scale
            .min((area.right - area.left - 26) as f32 / WIDTH as f32)
            .min((area.bottom - area.top - 72) as f32 / HEIGHT as f32)
            .max(0.65),
    );
    let mut r = RECT {
        right: px(WIDTH),
        bottom: px(HEIGHT),
        ..Default::default()
    };
    AdjustWindowRectEx(
        &mut r,
        GetWindowLongW(h, GWL_STYLE) as u32,
        0,
        GetWindowLongW(h, GWL_EXSTYLE) as u32,
    );
    let (width, height) = (r.right - r.left, r.bottom - r.top);
    MoveWindow(
        h,
        (area.right + area.left - width) / 2,
        (area.bottom + area.top - height) / 2,
        width,
        height,
        0,
    );
    lake::init(h);
    theme(ui, false);
    let f = font(15, false);
    for (id, x, y, w, hgt) in [
        // Sidebar: connection, mode, subscription, resource meter.
        (137, 244, 13, 116, 35),
        (135, 262, 128, 98, 30),
        (109, 24, 165, 336, 38),
        (119, 24, 208, 253, 66),
        (128, 277, 208, 42, 66),
        (133, 319, 208, 41, 66),
        (110, 24, 285, 336, 52),
        (107, 27, 375, 93, 38),
        (112, 120, 375, 138, 38),
        (136, 258, 375, 99, 38),
        (108, 24, 421, 336, 30),
        (134, 263, 421, 97, 30),
        (131, 24, 476, 164, 32),
        (104, 239, 476, 121, 32),
        (138, 189, 476, 82, 32),
        (114, 272, 476, 88, 32),
        (101, 36, 528, 198, 22),
        (102, 254, 518, 106, 42),
        (139, 24, 518, 222, 42),
        (144, 180, 518, 33, 42),
        (145, 215, 518, 33, 42),
        (132, 24, 563, 336, 26),
        (103, 24, 590, 330, 29),
        (111, 24, 642, 121, 34),
        (113, 145, 642, 215, 34),
        // Workspace. Allow for the standard vertical scrollbar on the right.
        (105, 412, 18, 191, 48),
        (115, 722, 22, 108, 40),
        (122, 607, 22, 107, 40),
        (141, 838, 22, 165, 40),
        (123, 1011, 22, 157, 40),
        (116, 451, 93, 324, 22),
        (143, 796, 83, 114, 42),
        (129, 918, 83, 130, 42),
        (130, 1056, 83, 112, 42),
        (117, 412, 141, 300, 36),
        (118, 712, 141, 125, 36),
        (124, 837, 141, 155, 36),
        (126, 992, 141, 176, 36),
        (106, 412, 182, 756, ROW * 7),
        (121, 412, 182, 756, ROW * 7),
        (120, 412, 638, 492, 40),
        (142, 905, 638, 100, 40),
        (127, 1018, 638, 150, 40),
        (140, 1018, 638, 150, 40),
    ] {
        let c = GetDlgItem(h, id);
        SendMessageW(c, WM_SETFONT, f as usize, 0);
        if id == 106 {
            SendMessageW(c, LB_SETITEMHEIGHT, 0, px(ROW) as isize);
        }
        MoveWindow(
            c,
            px(x),
            px(y),
            px(x + w) - px(x),
            if id == 106 {
                px(ROW) * 7
            } else {
                px(y + hgt) - px(y)
            },
            0,
        );
        if !matches!(id, 101 | 106 | 116) {
            SetWindowSubclass(c, Some(draw_control), 1, id as usize);
        } else if matches!(id, 101 | 116) {
            SetWindowSubclass(c, Some(edit_focus_hook), 3, id as usize);
        }
        SetWindowSubclass(c, Some(shortcut_hook), 2, id as usize);
    }
    SetWindowSubclass(h, Some(shortcut_hook), 2, 0);
    ui.send(
        116,
        windows_sys::Win32::UI::Controls::EM_SETCUEBANNER,
        1,
        w!("Поиск по стране, городу или протоколу") as isize,
    );
    ui.send(
        116,
        windows_sys::Win32::UI::Controls::EM_SETLIMITTEXT,
        128,
        0,
    );
    ui.send(
        101,
        windows_sys::Win32::UI::Controls::EM_SETCUEBANNER,
        1,
        w!("Ссылка или ключ") as isize,
    );
}
pub unsafe fn cleanup() {
    FONTS.with_borrow_mut(|cache| {
        for (_, font) in std::mem::take(cache) {
            DeleteObject(font);
        }
    });
    DeleteObject(PAPER.replace(null_mut()));
    lake::cleanup();
    DeleteObject(FLAGS.replace(null_mut()));
}
struct Canvas {
    graphics: Cell<*mut GpGraphics>,
    dc: HDC,
    width: i32,
    height: i32,
}
impl Drop for Canvas {
    fn drop(&mut self) {
        let g = self.graphics.get();
        if !g.is_null() {
            unsafe {
                GdipDeleteGraphics(g);
            }
        }
    }
}
impl Canvas {
    #[allow(clippy::too_many_arguments)]
    unsafe fn text(
        &self,
        s: &str,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        size: i32,
        bold: bool,
        color: u32,
        align: u32,
    ) {
        let f = font(size, bold);
        let prev = SelectObject(self.dc, f);
        SetBkMode(self.dc, TRANSPARENT as i32);
        SetTextColor(
            self.dc,
            rgb(if color == WHITE {
                WHITE
            } else {
                self::color(color)
            }),
        );
        let mut r = RECT {
            left: px(x),
            top: px(y),
            right: px(x + w),
            bottom: px(y + h),
        };
        let flags = if align == DT_WORDBREAK {
            DT_WORDBREAK | DT_END_ELLIPSIS
        } else {
            align | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS
        };
        DrawTextW(self.dc, wide(s).as_ptr(), -1, &mut r, flags | DT_NOPREFIX);
        SelectObject(self.dc, prev);
    }
    unsafe fn measure(&self, s: &str, size: i32, bold: bool) -> i32 {
        let prev = SelectObject(self.dc, font(size, bold));
        let text: Vec<u16> = s.encode_utf16().collect();
        let mut area = SIZE::default();
        GetTextExtentPoint32W(self.dc, text.as_ptr(), text.len() as i32, &mut area);
        SelectObject(self.dc, prev);
        (area.cx as f32 / SCALE.get()).ceil() as i32
    }
    unsafe fn shapes(&self, draw: impl FnOnce(*mut GpGraphics)) {
        let mut g = self.graphics.get();
        if g.is_null() {
            GdipCreateFromHDC(self.dc, &mut g);
            if g.is_null() {
                return;
            }
            GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
            GdipScaleWorldTransform(g, SCALE.get(), SCALE.get(), MatrixOrderPrepend);
            self.graphics.set(g);
        }
        draw(g);
        GdipFlush(g, FlushIntentionFlush);
    }
    // The light and dark themes share the same high contrast control surface.
    unsafe fn fill(&self, x: i32, y: i32, w: i32, h: i32, c: u32) {
        let r = RECT {
            left: px(x),
            top: px(y),
            right: px(x + w),
            bottom: px(y + h),
        };
        SetDCBrushColor(self.dc, rgb(color(c)));
        FillRect(self.dc, &r, GetStockObject(DC_BRUSH));
    }
    unsafe fn globe(&self, x: i32, y: i32) {
        self.shapes(|g| {
            let p = pen(MUTED, 1.4);
            GdipDrawEllipseI(g, p, x + 4, y - 10, 20, 20);
            GdipDrawEllipseI(g, p, x + 10, y - 10, 8, 20);
            GdipDrawLineI(g, p, x + 4, y, x + 24, y);
            GdipDeletePen(p);
        });
    }
    unsafe fn star(&self, x: i32, y: i32, filled: bool, shade: u32) {
        self.shapes(|g| {
            let points = [
                (0, -8),
                (2, -3),
                (8, -2),
                (4, 2),
                (5, 8),
                (0, 5),
                (-5, 8),
                (-4, 2),
                (-8, -2),
                (-2, -3),
            ]
            .map(|(a, b)| Point { X: x + a, Y: y + b });
            if filled {
                let mut brush = null_mut();
                GdipCreateSolidFill(0xff000000 | color(shade), &mut brush);
                GdipFillPolygonI(g, brush.cast(), points.as_ptr(), 10, FillModeAlternate);
                GdipDeleteBrush(brush.cast());
            }
            let p = pen(shade, 1.3);
            GdipDrawPolygonI(g, p, points.as_ptr(), 10);
            GdipDeletePen(p);
        });
    }
}
unsafe fn pen(c: u32, size: f32) -> *mut GpPen {
    let mut p = null_mut();
    GdipCreatePen1(0xff000000 | color(c), size, UnitPixel, &mut p);
    p
}
unsafe fn line(g: *mut GpGraphics, x: i32, y: i32, a: i32, b: i32, c: u32, width: f32) {
    let p = pen(c, width);
    GdipDrawLineI(g, p, x, y, a, b);
    GdipDeletePen(p);
}
unsafe fn round_path(x: i32, y: i32, w: i32, h: i32, r: i32) -> *mut GpPath {
    let mut path = null_mut();
    GdipCreatePath(FillModeAlternate, &mut path);
    let d = r * 2;
    for (a, b, t) in [
        (x, y, 180.),
        (x + w - d, y, 270.),
        (x + w - d, y + h - d, 0.),
        (x, y + h - d, 90.),
    ] {
        GdipAddPathArcI(path, a, b, d, d, t, 90.);
    }
    GdipClosePathFigure(path);
    path
}
#[allow(clippy::too_many_arguments)]
unsafe fn rect(
    g: *mut GpGraphics,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    r: i32,
    c: u32,
    border: Option<u32>,
) {
    let path = round_path(x, y, w, h, r);
    let mut brush = null_mut();
    GdipCreateSolidFill(0xff000000 | color(c), &mut brush);
    GdipFillPath(g, brush.cast(), path);
    GdipDeleteBrush(brush.cast());
    if let Some(b) = border {
        let p = pen(b, 1.25);
        GdipDrawPath(g, p, path);
        GdipDeletePen(p);
    }
    GdipDeletePath(path);
}
unsafe fn draw(h: HWND, id: usize) {
    let mut ps = PAINTSTRUCT::default();
    let dc = BeginPaint(h, &mut ps);
    let mut r = RECT::default();
    GetClientRect(h, &mut r);
    let back = CreateCompatibleDC(dc);
    let bm = CreateCompatibleBitmap(dc, r.right, r.bottom);
    let old = SelectObject(back, bm);
    IntersectClipRect(
        back,
        ps.rcPaint.left,
        ps.rcPaint.top,
        ps.rcPaint.right,
        ps.rcPaint.bottom,
    );
    FillRect(back, &r, PAPER.get());
    let c = Canvas {
        graphics: Cell::new(null_mut()),
        dc: back,
        width: r.right,
        height: r.bottom,
    };
    if id == 0 {
        c.page(h)
    } else if id == 302 {
        c.report(h)
    } else if id == 303 {
        c.subs_page(h)
    } else if id == badge::ID {
        c.badge(h)
    } else if id >= 200 || id <= 2 {
        c.modal(h, id)
    } else {
        c.control(h, id)
    }
    drop(c);
    BitBlt(dc, 0, 0, r.right, r.bottom, back, 0, 0, SRCCOPY);
    SelectObject(back, old);
    DeleteObject(bm);
    DeleteDC(back);
    EndPaint(h, &ps);
}
pub(super) unsafe fn hover(h: HWND) {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT,
    };
    if HOT.get() != h && IsWindowEnabled(h) != 0 {
        HOT.set(h);
        let mut t = TRACKMOUSEEVENT {
            cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
            dwFlags: TME_LEAVE,
            hwndTrack: h,
            dwHoverTime: 0,
        };
        TrackMouseEvent(&mut t);
        InvalidateRect(h, null(), 0);
    }
}
pub(super) unsafe fn leave(h: HWND) {
    if HOT.get() == h {
        HOT.set(null_mut());
    }
    InvalidateRect(h, null(), 0);
}
unsafe extern "system" fn draw_control(
    h: HWND,
    m: u32,
    wp: usize,
    lp: isize,
    _: usize,
    id: usize,
) -> isize {
    match m {
        WM_MOUSEMOVE => {
            hover(h);
            DefSubclassProc(h, m, wp, lp)
        }
        windows_sys::Win32::UI::Controls::WM_MOUSELEAVE => {
            leave(h);
            DefSubclassProc(h, m, wp, lp)
        }
        WM_SETCURSOR
            if IsWindowEnabled(h) != 0
                && !matches!(
                    id,
                    105 | 108 | 109 | 113 | 120 | 121 | 132 | 135 | 207 | 209 | 281
                ) =>
        {
            SetCursor(LoadCursorW(null_mut(), IDC_HAND));
            1
        }
        WM_PAINT => {
            draw(h, id);
            0
        }
        WM_ERASEBKGND => 1,
        _ => {
            let result = DefSubclassProc(h, m, wp, lp);
            if matches!(
                m,
                WM_SETTEXT
                    | WM_SETFOCUS
                    | WM_KILLFOCUS
                    | WM_ENABLE
                    | BM_SETCHECK
                    | BM_SETSTATE
                    | CB_SETCURSEL
                    | CB_RESETCONTENT
                    | WM_LBUTTONUP
                    | WM_LBUTTONDOWN
                    | WM_KEYUP
            ) {
                InvalidateRect(h, null(), 0);
            }
            result
        }
    }
}
pub unsafe fn page(h: HWND) {
    draw(h, 0)
}

pub(super) unsafe extern "system" fn edit_focus_hook(
    h: HWND,
    m: u32,
    wp: usize,
    lp: isize,
    _: usize,
    _: usize,
) -> isize {
    let res = DefSubclassProc(h, m, wp, lp);
    if matches!(m, WM_SETFOCUS | WM_KILLFOCUS) {
        let parent = GetParent(h);
        if !parent.is_null() {
            InvalidateRect(parent, null(), 0);
        }
    }
    res
}

unsafe extern "system" fn shortcut_hook(
    h: HWND,
    m: u32,
    wp: usize,
    lp: isize,
    _: usize,
    id: usize,
) -> isize {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetKeyState, VK_CONTROL, VK_F5, VK_MENU, VK_RETURN, VK_SHIFT, VK_TAB,
    };
    if m == WM_KEYDOWN {
        let key = wp as u16;
        let ctrl = GetKeyState(i32::from(VK_CONTROL)) < 0;
        let shift = GetKeyState(i32::from(VK_SHIFT)) < 0;
        let alt = GetKeyState(i32::from(VK_MENU)) < 0;
        let target = if id == 0 { h } else { GetParent(h) };
        let action = if key == VK_F5 && !ctrl && !shift && !alt {
            Some(15usize)
        } else if ctrl && !alt {
            match key {
                k if (0x31..=0x39).contains(&k) && !shift => Some((k - 0x30) as usize),
                k if k == VK_TAB => Some(if shift { 11 } else { 10 }),
                0x4D if !shift => Some(12), // Ctrl+M -> Subscription Manager
                0x46 if !shift => Some(13), // Ctrl+F -> Search servers
                0x55 if !shift => Some(14), // Ctrl+U -> Refresh subscription
                _ => None,
            }
        } else if id == 106 && key == VK_RETURN && !ctrl && !shift && !alt {
            Some(16)
        } else {
            None
        };
        if let Some(code) = action {
            if !target.is_null() {
                PostMessageW(target, SHORTCUT, code, 0);
                return 0;
            }
        }
    }
    DefSubclassProc(h, m, wp, lp)
}
pub unsafe fn edit(dc: HDC) -> isize {
    SetTextColor(dc, rgb(color(INK)));
    SetBkColor(dc, rgb(color(WHITE)));
    PAPER.get() as isize
}

pub unsafe fn draw_row(d: &windows_sys::Win32::UI::Controls::DRAWITEMSTRUCT) {
    use windows_sys::Win32::UI::Controls::ODS_SELECTED;
    STATE.with(|cell| {
        let Result::Ok(s) = cell.try_borrow() else {
            return;
        };
        let Some(row) = s.ids.get(d.itemID as usize).and_then(|&i| s.rows.get(i)) else {
            return;
        };
        let w = d.rcItem.right - d.rcItem.left;
        let h = d.rcItem.bottom - d.rcItem.top;
        if w <= 0 || h <= 0 {
            return;
        }
        let dc = CreateCompatibleDC(d.hDC);
        let bm = CreateCompatibleBitmap(d.hDC, w, h);
        let old = SelectObject(dc, bm);
        FillRect(
            dc,
            &RECT {
                left: 0,
                top: 0,
                right: w,
                bottom: h,
            },
            PAPER.get(),
        );
        Canvas {
            graphics: Cell::new(null_mut()),
            dc,
            width: w,
            height: h,
        }
        .row(
            row,
            d.itemState & ODS_SELECTED != 0,
            s.engine.is_some() && s.ids.get(d.itemID as usize).copied() == s.actual.or(s.selected),
        );
        BitBlt(d.hDC, d.rcItem.left, d.rcItem.top, w, h, dc, 0, 0, SRCCOPY);
        SelectObject(dc, old);
        DeleteObject(bm);
        DeleteDC(dc);
    })
}
