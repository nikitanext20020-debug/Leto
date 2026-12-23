use super::Status;
use super::*;
use windows_sys::Win32::{
    Graphics::{Gdi::*, GdiPlus::*},
    UI::{
        Input::KeyboardAndMouse::{ReleaseCapture, SetCapture},
        Shell::*,
    },
};
pub(super) const EVENT: u32 = WM_APP + 10;
fn fit<const N: usize>(dst: &mut [u16; N], s: &str) {
    let mut i = 0;
    for c in s.chars() {
        if i + c.len_utf16() >= N {
            break;
        }
        i += c.encode_utf16(&mut dst[i..]).len()
    }
    dst[i] = 0
}
// Returns (status_label, ARGB color for GDI+ status indicator)
fn status(s: &State) -> (&'static str, u32) {
    use super::paint::{GOLD, MINT, SUBTLE};
    match s.status {
        Status::Offline => ("Отключено", 0xff00_0000 | SUBTLE),
        Status::Online => ("Подключено", 0xff00_0000 | MINT),
        Status::Failed => ("Нет связи", 0xffff_8b78),
        Status::Checking => ("Проверка…", 0xff00_0000 | GOLD),
        Status::Limited => ("Медленно", 0xff00_0000 | GOLD),
        Status::Unverified => ("Без проверки", 0xff00_0000 | SUBTLE),
    }
}
fn label(s: &State) -> String {
    let (state, _) = status(s);
    if s.engine.is_none() {
        return state.into();
    }
    let name = s
        .actual
        .or(s.selected)
        .and_then(|i| s.rows.get(i))
        .map(|r| r.name.as_str())
        .unwrap_or("Сервер");
    let ms = s
        .health
        .last_ms
        .map_or(String::new(), |ms| format!(" · {ms} мс"));
    format!("{state} · {name}{ms}")
}
thread_local! {
    static DRAG:std::cell::Cell<Option<(i32,i32,bool)>>=const{std::cell::Cell::new(None)};
    static DOT:std::cell::Cell<u32>=const{std::cell::Cell::new(0xff9bb5bc)};
    static WIDGET_BG:std::cell::Cell<HBRUSH>=const{std::cell::Cell::new(null_mut())};
    static WIDGET_FONT:std::cell::Cell<(i32,HFONT)>=const{std::cell::Cell::new((0,null_mut()))};
    static WIDGET_LAST:RefCell<(String,u32)>=const{RefCell::new((String::new(),0))};
}
pub(super) unsafe fn cleanup_gdi() {
    let b = WIDGET_BG.replace(null_mut());
    if !b.is_null() {
        DeleteObject(b);
    }
    let (_, f) = WIDGET_FONT.replace((0, null_mut()));
    if !f.is_null() {
        DeleteObject(f);
    }
}
unsafe extern "system" fn widget(
    h: HWND,
    msg: u32,
    wp: usize,
    lp: isize,
    _: usize,
    parent: usize,
) -> isize {
    match msg {
        WM_ERASEBKGND => return 1,
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let win_dc = BeginPaint(h, &mut ps);
            let mut rect = RECT::default();
            GetClientRect(h, &mut rect);
            let (w, ht) = (rect.right, rect.bottom);
            if w > 0 && ht > 0 {
                let dc = CreateCompatibleDC(win_dc);
                let bm = CreateCompatibleBitmap(win_dc, w, ht);
                let old_bm = SelectObject(dc, bm);
                let mut bg_brush = WIDGET_BG.get();
                if bg_brush.is_null() {
                    bg_brush = CreateSolidBrush(super::paint::rgb(super::paint::PANEL));
                    WIDGET_BG.set(bg_brush);
                }
                FillRect(dc, &rect, bg_brush);

                let mut g = null_mut();
                if GdipCreateFromHDC(dc, &mut g) == 0 && !g.is_null() {
                    GdipSetSmoothingMode(g, SmoothingModeAntiAlias);
                    let mid = ht / 2;
                    let d = (ht / 7).max(4);
                    // Subtle outer glow + crisp inner dot
                    let dot_argb = DOT.get();
                    let mut glow_brush = null_mut();
                    if GdipCreateSolidFill((dot_argb & 0x00ff_ffff) | 0x3300_0000, &mut glow_brush)
                        == 0
                    {
                        GdipFillEllipseI(
                            g,
                            glow_brush.cast(),
                            mid - d - 3,
                            mid - d - 3,
                            (d + 3) * 2,
                            (d + 3) * 2,
                        );
                        GdipDeleteBrush(glow_brush.cast());
                    }
                    let mut dot_brush = null_mut();
                    if GdipCreateSolidFill(dot_argb, &mut dot_brush) == 0 {
                        GdipFillEllipseI(g, dot_brush.cast(), mid - d, mid - d, d * 2, d * 2);
                        GdipDeleteBrush(dot_brush.cast());
                    }
                    // Pill border matching main window PANEL_LINE
                    let mut border_pen = null_mut();
                    if GdipCreatePen1(
                        0xff00_0000 | super::paint::PANEL_LINE,
                        1.4,
                        UnitPixel,
                        &mut border_pen,
                    ) == 0
                    {
                        let r = ht / 2 - 1;
                        let mut path = null_mut();
                        if GdipCreatePath(FillModeAlternate, &mut path) == 0 {
                            let dia = (r * 2).max(4);
                            GdipAddPathArcI(path, 1, 1, dia, dia, 90., 180.);
                            GdipAddPathArcI(path, (w - dia - 2).max(1), 1, dia, dia, 270., 180.);
                            GdipClosePathFigure(path);
                            GdipDrawPath(g, border_pen, path);
                            GdipDeletePath(path);
                        }
                        GdipDeletePen(border_pen);
                    }
                    GdipDeleteGraphics(g);
                }

                let mut data = [0u16; 300];
                GetWindowTextW(h, data.as_mut_ptr(), 300);
                let f_height = -(ht * 36 / 100);
                let (cached_h, mut font) = WIDGET_FONT.get();
                if font.is_null() || cached_h != f_height {
                    if !font.is_null() {
                        DeleteObject(font);
                    }
                    font = CreateFontW(
                        f_height,
                        0,
                        0,
                        0,
                        600,
                        0,
                        0,
                        0,
                        1,
                        0,
                        0,
                        5,
                        0,
                        w!("Segoe UI Semibold"),
                    );
                    WIDGET_FONT.set((f_height, font));
                }
                let prev = SelectObject(dc, font);
                SetBkMode(dc, TRANSPARENT as i32);
                SetTextColor(dc, super::paint::rgb(super::paint::MILK));
                let mid = ht / 2;
                let d = (ht / 7).max(4);
                let mut text_rect = rect;
                text_rect.left = mid + 2 * d + 6;
                text_rect.right -= d * 2;
                DrawTextW(
                    dc,
                    data.as_ptr(),
                    -1,
                    &mut text_rect,
                    DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX | DT_VCENTER,
                );
                SelectObject(dc, prev);

                BitBlt(win_dc, 0, 0, w, ht, dc, 0, 0, SRCCOPY);
                SelectObject(dc, old_bm);
                DeleteObject(bm);
                DeleteDC(dc);
            }
            EndPaint(h, &ps);
            return 0;
        }
        WM_LBUTTONDOWN => {
            let mut p = POINT::default();
            GetCursorPos(&mut p);
            let mut r = RECT::default();
            GetWindowRect(h, &mut r);
            DRAG.set(Some((p.x - r.left, p.y - r.top, false)));
            SetCapture(h);
            return 0;
        }
        WM_MOUSEMOVE => {
            if let Some((x, y, moved)) = DRAG.get() {
                let mut p = POINT::default();
                GetCursorPos(&mut p);
                let mut r = RECT::default();
                GetWindowRect(h, &mut r);
                if moved || (p.x - r.left - x).abs() + (p.y - r.top - y).abs() > 4 {
                    DRAG.set(Some((x, y, true)));
                    SetWindowPos(
                        h,
                        HWND_TOPMOST,
                        p.x - x,
                        p.y - y,
                        0,
                        0,
                        SWP_NOSIZE | SWP_NOACTIVATE,
                    );
                }
            }
            return 0;
        }
        WM_LBUTTONUP => {
            let click = matches!(DRAG.replace(None), Some((_, _, false)));
            ReleaseCapture();
            if click {
                PostMessageW(parent as _, WIDGET_CLICK, 0, 0);
            }
            return 0;
        }
        WM_CAPTURECHANGED => {
            DRAG.set(None);
            return 0;
        }
        WM_MOUSEACTIVATE => return MA_NOACTIVATE as isize,
        WM_RBUTTONDOWN => {
            browser::down();
            return 0;
        }
        WM_RBUTTONUP => {
            PostMessageW(parent as _, EVENT, 0, WM_RBUTTONUP as isize);
            return 0;
        }
        WM_CLOSE => {
            ShowWindow(h, SW_HIDE);
            return 0;
        }
        _ => (),
    }
    DefSubclassProc(h, msg, wp, lp)
}
impl Ui {
    fn tray_data(self, s: &State) -> NOTIFYICONDATAW {
        let mut data = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.0,
            uID: 1,
            uFlags: NIF_ICON | NIF_TIP | NIF_MESSAGE,
            uCallbackMessage: EVENT,
            hIcon: unsafe { LoadIconW(GetModuleHandleW(null()), 10usize as _) },
            ..Default::default()
        };
        let mut line = format!("Лето · {}", label(s));
        if let Some(e) = &s.entry {
            line.push_str(&format!("\n{}", e.title()));
        }
        if s.engine.is_some() {
            line.push_str(&format!(" · {}", s.opts.mode.label()));
        }
        if s.opts.traffic && !s.rate.is_empty() {
            line.push_str(&format!(
                "\n{}\nВ окне: {:.1} МиБ",
                s.rate,
                s.traffic_total as f64 / 1048576.
            ))
        }
        if s.health.offer.is_some() {
            line.push_str("\nЕсть более быстрый сервер")
        }
        fit(&mut data.szTip, &line);
        data
    }
    pub(super) fn notify(self, s: &State, title: &str, text: &str) {
        if !s.tray {
            return;
        }
        let mut data = self.tray_data(s);
        data.uFlags = NIF_INFO;
        data.dwInfoFlags = NIIF_INFO | NIIF_NOSOUND;
        fit(&mut data.szInfoTitle, title);
        fit(&mut data.szInfo, text);
        unsafe {
            Shell_NotifyIconW(NIM_MODIFY, &data);
        }
    }
    fn create_widget(self, s: &State) -> Option<HWND> {
        unsafe {
            let mut work = RECT::default();
            SystemParametersInfoW(SPI_GETWORKAREA, 0, (&mut work as *mut RECT).cast(), 0);
            let dc = GetDC(self.0);
            let dpi = GetDeviceCaps(dc, LOGPIXELSY as i32).max(96);
            ReleaseDC(self.0, dc);
            let width = (324 * dpi / 96).min(work.right - work.left);
            let height = 40 * dpi / 96;
            let pos = s.widget_pos.unwrap_or(POINT {
                x: work.right - width - 18,
                y: work.bottom - height - 18,
            });
            let h = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_NOACTIVATE,
                w!("Static"),
                w!("Лето"),
                WS_POPUP | 256,
                pos.x,
                pos.y,
                width,
                height,
                null_mut(),
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            );
            if h.is_null() {
                return None;
            }
            if SetWindowSubclass(h, Some(widget), 1, self.0 as usize) == 0 {
                DestroyWindow(h);
                return None;
            }
            let region = CreateRoundRectRgn(0, 0, width + 1, height + 1, height, height);
            if SetWindowRgn(h, region, 0) == 0 {
                DeleteObject(region);
            }
            Some(h)
        }
    }
    fn drop_widget(self, s: &mut State) {
        if let Some(h) = s.widget.take() {
            unsafe {
                let mut r = RECT::default();
                GetWindowRect(h, &mut r);
                s.widget_pos = Some(POINT {
                    x: r.left,
                    y: r.top,
                });
                DestroyWindow(h);
            }
        }
    }
    pub(super) fn tray_refresh(self, s: &mut State) {
        if !s.tray {
            return;
        }
        unsafe {
            Shell_NotifyIconW(NIM_MODIFY, &self.tray_data(s));
        }
        if !s.opts.widget {
            self.drop_widget(s);
            return;
        }
        if s.widget.is_none() {
            WIDGET_LAST.replace((String::new(), 0));
            s.widget = self.create_widget(s);
        }
        if let Some(h) = s.widget {
            let mut text = if let Some(e) = &s.entry {
                if s.library.entries.len() > 1 {
                    format!("{} · {}", label(s), e.title())
                } else {
                    label(s)
                }
            } else {
                label(s)
            };
            if let Some((_, ms)) = s.health.offer {
                text = format!("Есть быстрее · {ms} мс · открыть Лето")
            }
            let dot = status(s).1;
            DOT.set(dot);
            let changed = WIDGET_LAST.with_borrow_mut(|prev| {
                if prev.0 != text || prev.1 != dot {
                    *prev = (text.clone(), dot);
                    true
                } else {
                    false
                }
            });
            unsafe {
                if changed {
                    SetWindowTextW(h, wide(&text).as_ptr());
                    InvalidateRect(h, null(), 0);
                }
                ShowWindow(h, SW_SHOWNOACTIVATE);
            }
        }
    }
    pub(super) fn minimize(self, s: &mut State) -> bool {
        unsafe {
            if !s.tray {
                s.tray = Shell_NotifyIconW(NIM_ADD, &self.tray_data(s)) != 0;
            }
            if s.tray {
                s.foreground
                    .get_or_insert_with(|| browser::Foreground::start());
                ShowWindow(self.0, SW_HIDE);
                self.visible_clock(s);
                self.tray_refresh(s);
            }
        }
        s.tray
    }
    pub(super) fn remove_icon(self, s: &mut State) {
        self.drop_widget(s);
        s.foreground = None;
        if s.tray {
            unsafe {
                Shell_NotifyIconW(NIM_DELETE, &self.tray_data(s));
            }
            s.tray = false;
        }
    }
    pub(super) fn restore_window(self, s: &mut State) {
        self.remove_icon(s);
        unsafe {
            ShowWindow(self.0, SW_RESTORE);
            SetForegroundWindow(self.0);
        }
        self.visible_clock(s);
    }
    fn tray_servers(s: &State) -> Vec<usize> {
        let mut order: Vec<usize> = (0..s.rows.len()).collect();
        let active = s.actual.or(s.selected);
        order.sort_by_key(|&i| {
            let r = &s.rows[i];
            (
                Some(i) != active,
                !r.favorite,
                checks::rank(r.sites).map_or(u32::MAX, |(_, ms)| ms),
                r.delay.millis().unwrap_or(u32::MAX),
                i,
            )
        });
        order.truncate(10);
        order
    }
    pub(super) fn tray_event(self, s: &mut State, event: u32, widget: bool) {
        match event {
            WM_LBUTTONUP | WM_LBUTTONDBLCLK | NIN_BALLOONUSERCLICK => self.restore_window(s),
            WM_RBUTTONUP if s.tray && s.site_query.is_none() => {
                let mut p = POINT::default();
                unsafe {
                    GetCursorPos(&mut p);
                }
                s.site_query = browser::Query::begin(self, p, widget);
                if s.site_query.is_none() {
                    self.tray_menu(s, p, None);
                }
            }
            _ => (),
        }
    }
    pub(super) fn site_ready(self, s: &mut State) {
        let Some(query) = &s.site_query else {
            return;
        };
        let Some(host) = query.take() else {
            return;
        };
        let p = query.point;
        s.site_query = None;
        if s.tray {
            self.tray_menu(s, p, host);
        }
    }
    fn tray_menu(self, s: &mut State, p: POINT, host: Option<String>) {
        unsafe {
            let m = CreatePopupMenu();
            if m.is_null() {
                return;
            }
            AppendMenuW(
                m,
                MF_STRING | MF_GRAYED,
                0,
                wide(&label(s).replace('&', "&&")).as_ptr(),
            );
            if let Some(e) = &s.entry {
                let sub_hdr = format!("Подписка: {}", e.title().replace('&', "&&"));
                AppendMenuW(m, MF_STRING | MF_GRAYED, 0, wide(&sub_hdr).as_ptr());
            }
            if s.opts.traffic && !s.rate.is_empty() {
                let stat = format!(
                    "{} · {:.1} МиБ при открытом окне",
                    s.rate,
                    s.traffic_total as f64 / 1048576.
                );
                AppendMenuW(m, MF_STRING | MF_GRAYED, 0, wide(&stat).as_ptr());
            }
            AppendMenuW(m, MF_SEPARATOR, 0, null());
            sites::menu(m, s, host.as_deref());
            AppendMenuW(m, MF_SEPARATOR, 0, null());
            AppendMenuW(m, MF_STRING, 1, w!("Открыть Лето"));
            if s.engine.is_some() {
                AppendMenuW(m, MF_STRING, 2, w!("Отключить VPN"));
            } else if s.selected.is_some() && s.runner.is_some() && s.pending.is_none() {
                let srv = s
                    .selected
                    .and_then(|i| s.rows.get(i))
                    .map_or("выбранный сервер", |r| r.name.as_str());
                let connect_txt = format!("Подключить · {}", srv.replace('&', "&&"));
                AppendMenuW(m, MF_STRING, 6, wide(&connect_txt).as_ptr());
            }
            if s.health.offer.is_some() {
                AppendMenuW(m, MF_STRING, 5, w!("Более быстрый сервер…"));
            }

            // Quick subscription switch submenu right in the system tray!
            if !s.library.entries.is_empty() && s.pending.is_none() {
                let sub_menu = CreatePopupMenu();
                if !sub_menu.is_null() {
                    for (i, e) in s.library.entries.iter().enumerate() {
                        let checked = if s.persisted
                            && s.entry.as_ref().is_some_and(|cur| cur.source == e.source)
                        {
                            MF_CHECKED
                        } else {
                            0
                        };
                        let pin = if e.pinned { "★ " } else { "" };
                        let item_lbl = format!(
                            "{}. {}{}   ·   {} серв.",
                            i + 1,
                            pin,
                            e.title().replace('&', "&&"),
                            e.server_count()
                        );
                        AppendMenuW(
                            sub_menu,
                            MF_STRING | checked,
                            1000 + i,
                            wide(&item_lbl).as_ptr(),
                        );
                    }
                    AppendMenuW(sub_menu, MF_SEPARATOR, 0, null());
                    AppendMenuW(sub_menu, MF_STRING, 998, w!("Управление подписками…"));
                    if s.library
                        .entries
                        .iter()
                        .any(|e| e.source.starts_with("https://"))
                    {
                        AppendMenuW(sub_menu, MF_STRING, 999, w!("Обновить все подписки"));
                    }
                    AppendMenuW(m, MF_POPUP, sub_menu as usize, w!("Подписки"));
                }
            }

            // Quick server switch submenu right in the system tray!
            let quick_servers = Self::tray_servers(s);
            if !quick_servers.is_empty() && s.runner.is_some() && s.pending.is_none() {
                let srv_menu = CreatePopupMenu();
                if !srv_menu.is_null() {
                    let active = s.actual.or(s.selected);
                    for &idx in &quick_servers {
                        let r = &s.rows[idx];
                        let checked = if active == Some(idx) { MF_CHECKED } else { 0 };
                        let star = if r.favorite { "★ " } else { "" };
                        let timing = checks::rank(r.sites)
                            .map(|(_, ms)| format!(" · {ms} мс"))
                            .or_else(|| r.delay.millis().map(|ms| format!(" · {ms} мс")))
                            .unwrap_or_default();
                        let lbl = format!(
                            "{}{} ({}){timing}",
                            star,
                            r.name.replace('&', "&&"),
                            r.country.code
                        );
                        AppendMenuW(
                            srv_menu,
                            MF_STRING | checked,
                            2000 + idx,
                            wide(&lbl).as_ptr(),
                        );
                    }
                    AppendMenuW(m, MF_POPUP, srv_menu as usize, w!("Быстрый выбор сервера"));
                }
            }

            AppendMenuW(
                m,
                MF_STRING | if s.opts.widget { MF_CHECKED } else { 0 },
                4,
                w!("Мини-окно"),
            );
            AppendMenuW(m, MF_SEPARATOR, 0, null());
            AppendMenuW(m, MF_STRING, 3, w!("Выйти"));
            SetForegroundWindow(self.0);
            let choice = TrackPopupMenu(
                m,
                TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY,
                p.x,
                p.y,
                0,
                self.0,
                null(),
            );
            DestroyMenu(m);
            PostMessageW(self.0, WM_NULL, 0, 0);
            match choice {
                7 | 8 => {
                    if let Some(host) = host {
                        self.change_site(s, &host, choice == 8);
                    }
                }
                9 => {
                    self.restore_window(s);
                    self.edit_options(s, false, 6);
                }
                1 => self.restore_window(s),
                2 if s.engine.is_some() => self.toggle(s),
                6 if s.engine.is_none() => self.toggle(s),
                3 => {
                    PostMessageW(self.0, WM_CLOSE, 0, 0);
                }
                4 => {
                    s.opts.widget = !s.opts.widget;
                    self.tray_refresh(s);
                }
                5 => {
                    self.restore_window(s);
                    self.accept(s);
                }
                998 => {
                    self.restore_window(s);
                    self.manage_subscriptions(s);
                }
                999 => self.update_all(s),
                n if (1000..1032).contains(&n) => {
                    self.hot_switch(s, (n - 1000) as usize);
                }
                n if n >= 2000 => {
                    let idx = (n - 2000) as usize;
                    if idx < s.rows.len() {
                        if s.engine.is_some() {
                            if s.actual.or(s.selected) != Some(idx) {
                                self.stop(s);
                                s.selected = Some(idx);
                                self.show_list(s);
                                self.connect(s, false);
                            }
                        } else {
                            s.selected = Some(idx);
                            self.show_list(s);
                            self.changed(s);
                            self.connect(s, false);
                        }
                        self.tray_refresh(s);
                    }
                }
                _ => (),
            }
        }
    }
}
