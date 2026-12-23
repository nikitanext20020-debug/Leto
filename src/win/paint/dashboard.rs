use super::*;

// Prepare both scenes once at the final system DPI: dusk above, sunrise below.
// The fade into the left rail is part of the artwork (tools/lake.py).
pub(super) unsafe fn panorama(h: HWND) -> HBITMAP {
    let dc = GetDC(h);
    let lake = LoadBitmapW(GetModuleHandleW(null()), 11usize as _);
    let (w, frame) = (px(SIDE), px(SCENE));
    let ready = CreateCompatibleBitmap(dc, w, frame * 2);
    if !ready.is_null() && !lake.is_null() {
        let src = CreateCompatibleDC(dc);
        let dst = CreateCompatibleDC(dc);
        let a = SelectObject(src, lake);
        let b = SelectObject(dst, ready);
        SetStretchBltMode(dst, HALFTONE);
        SetBrushOrgEx(dst, 0, 0, null_mut());
        for i in 0..2 {
            StretchBlt(
                dst,
                0,
                frame * i,
                w,
                frame,
                src,
                0,
                320 * i,
                768,
                320,
                SRCCOPY,
            );
        }
        SelectObject(src, a);
        SelectObject(dst, b);
        DeleteDC(src);
        DeleteDC(dst);
    }
    DeleteObject(lake);
    ReleaseDC(h, dc);
    ready
}

impl Canvas {
    // The sun rises once the connection is up and sets again if it fails.
    // `x` and `y` are the device-pixel origin of this canvas inside the page.
    pub(super) unsafe fn scene(&self, x: i32, y: i32) {
        let lake = LAKE.get();
        let frame = px(SCENE);
        if lake.is_null() || y >= frame {
            return;
        }
        let sunrise = matches!(
            ACTIVE.get(),
            Status::Online | Status::Limited | Status::Unverified
        );
        let src = CreateCompatibleDC(self.dc);
        let old = SelectObject(src, lake);
        BitBlt(
            self.dc,
            0,
            0,
            self.width.min(px(SIDE) - x),
            self.height.min(frame - y),
            src,
            x,
            y + if sunrise { frame } else { 0 },
            SRCCOPY,
        );
        SelectObject(src, old);
        DeleteDC(src);
    }
    pub(super) unsafe fn page(&self, h: HWND) {
        self.fill(0, 0, SIDE, HEIGHT, PANEL);
        self.scene(0, 0);
        let (label, tone) = match ACTIVE.get() {
            Status::Offline => ("Отключено", SUBTLE),
            Status::Checking => ("Проверяю…", GOLD),
            Status::Online => ("Подключено", MINT),
            Status::Limited => ("Медленно", GOLD),
            Status::Failed => ("Нет связи", 0xff9f8b),
            Status::Unverified => ("Без проверки", SUBTLE),
        };
        let focused = GetFocus();
        let focus_101 = !focused.is_null() && focused == GetDlgItem(h, 101);
        let focus_116 = !focused.is_null() && focused == GetDlgItem(h, 116);
        self.shapes(|g| {
            let mut sun = null_mut();
            if GdipCreateSolidFill(0xff00_0000 | GOLD, &mut sun) == 0 {
                GdipFillPieI(g, sun.cast(), 27, 20, 21, 21, 180., 180.);
                GdipDeleteBrush(sun.cast());
            }
            if ACTIVE.get() != Status::Offline {
                let mut glow = null_mut();
                if GdipCreateSolidFill((color(tone) & 0x00ff_ffff) | 0x3800_0000, &mut glow) == 0 {
                    GdipFillEllipseI(g, glow.cast(), 19, 134, 20, 20);
                    GdipDeleteBrush(glow.cast());
                }
            }
            rect(g, 24, 139, 10, 10, 5, tone, None);
        });
        self.shapes(|g| {
            line(g, 24, 34, 51, 34, MINT, 2.);
            line(g, 29, 39, 46, 39, MINT, 2.);
            line(g, 24, 464, 360, 464, PANEL_LINE, 1.);
            line(g, 24, 629, 360, 629, PANEL_LINE, 1.);
            line(g, 412, 629, 1168, 629, EDGE, 1.);
            rect(g, 24, 372, 335, 43, 11, PANEL_DARK, Some(PANEL_LINE));
            if !HAS_SOURCE.get() {
                rect(
                    g,
                    24,
                    518,
                    221,
                    41,
                    9,
                    WHITE,
                    Some(if focus_101 { MINT } else { PANEL_LINE }),
                );
            }
            rect(
                g,
                412,
                83,
                374,
                41,
                10,
                WHITE,
                Some(if focus_116 { GREEN } else { EDGE }),
            );
            let p = pen(if focus_116 { GREEN } else { MUTED }, 1.7);
            GdipDrawEllipseI(g, p, 427, 96, 13, 13);
            GdipDrawLineI(g, p, 438, 107, 443, 112);
            GdipDeletePen(p);
            rect(g, 412, 141, 756, 36, 9, WASH, None);
            if let Some((done, total)) = PROGRESS.get() {
                rect(g, 412, 178, 756, 3, 1, RULE, None);
                let fill_w = ((756u64 * u64::from(done)) / u64::from(total.max(1))) as i32;
                rect(g, 412, 178, fill_w.clamp(24, 756), 3, 1, GREEN, None);
            }
        });
        self.text("Лето", 61, 10, 88, 40, 23, true, MILK, 0);
        self.text(label, 45, 121, 217, 44, 28, true, MILK, 0);
        self.text("Режим подключения", 24, 345, 333, 24, 15, true, MILK, 0);
    }
    pub(super) unsafe fn empty(&self, title: &str) {
        let mid = (self.width as f32 / SCALE.get() / 2.).round() as i32;
        let new = !HAS_SOURCE.get();
        self.shapes(|g| {
            rect(g, mid - 38, 129, 76, 76, 25, TINT, None);
            if new {
                rect(g, mid - 18, 151, 36, 32, 6, WHITE, Some(GREEN));
                line(g, mid - 18, 161, mid + 18, 161, GREEN, 1.5);
                line(g, mid, 167, mid, 177, GREEN, 1.8);
                line(g, mid - 5, 172, mid + 5, 172, GREEN, 1.8);
            } else {
                let p = pen(GREEN, 2.4);
                GdipDrawEllipseI(g, p, mid - 16, 150, 26, 26);
                GdipDrawLineI(g, p, mid + 6, 172, mid + 17, 183);
                GdipDeletePen(p);
            }
        });
        self.text(title, 0, 217, mid * 2, 36, 22, true, INK, DT_CENTER);
        let hint = if title == "Все страны скрыты" {
            "Откройте список скрытых стран и нажмите «Вернуть все страны»."
        } else if new {
            "Вставьте ссылку или выберите файл в разделе «Подписки»."
        } else {
            "Измените поисковый запрос или отключите фильтры."
        };
        self.text(hint, 0, 259, mid * 2, 24, 15, false, MUTED, DT_CENTER);
    }
}
