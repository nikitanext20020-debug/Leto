use super::*;

// Prepare once at the final system DPI. Blend the panorama into the left rail
// here, not in WM_PAINT. A dark scrim keeps the status legible over the lake.
pub(super) unsafe fn panorama(h: HWND) -> HBITMAP {
    let dc = GetDC(h);
    let lake = LoadBitmapW(GetModuleHandleW(null()), 11usize as _);
    let (w, hgt) = (px(SIDE), px(120));
    let mut info = BITMAPINFO::default();
    info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    info.bmiHeader.biWidth = w;
    info.bmiHeader.biHeight = -hgt;
    info.bmiHeader.biPlanes = 1;
    info.bmiHeader.biBitCount = 32;
    let mut bits = null_mut();
    let ready = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
    if !ready.is_null() && !bits.is_null() && !lake.is_null() {
        let src = CreateCompatibleDC(dc);
        let dst = CreateCompatibleDC(dc);
        let a = SelectObject(src, lake);
        let b = SelectObject(dst, ready);
        SetStretchBltMode(dst, HALFTONE);
        SetBrushOrgEx(dst, 0, 0, null_mut());
        StretchBlt(dst, 0, 0, w, hgt, src, 0, 0, 960, 300, SRCCOPY);
        GdiFlush();
        SelectObject(src, a);
        SelectObject(dst, b);
        DeleteDC(src);
        DeleteDC(dst);
        let pixels = std::slice::from_raw_parts_mut(bits.cast::<u32>(), (w * hgt) as usize);
        let smooth = |v: f32| {
            let a = v.clamp(0., 1.);
            a * a * (3. - 2. * a)
        };
        for y in 0..hgt {
            let fy = y as f32 / hgt as f32;
            let v = smooth(fy * 4.5) * (1. - smooth((fy - 0.52) * 2.1));
            for x in 0..w {
                let fx = x as f32 / w as f32;
                let weight = (v * (0.08 + 0.88 * smooth((fx - 0.17) * 1.67)) * 255.) as u32;
                let pixel = &mut pixels[(y * w + x) as usize];
                let mix = |shift: u32| {
                    (((*pixel >> shift) & 255) * weight + ((PANEL >> shift) & 255) * (255 - weight))
                        / 255
                };
                *pixel = mix(0) | (mix(8) << 8) | (mix(16) << 16);
            }
        }
    }
    DeleteObject(lake);
    ReleaseDC(h, dc);
    ready
}

impl Canvas {
    pub(super) unsafe fn page(&self, h: HWND) {
        self.fill(0, 0, SIDE, HEIGHT, PANEL);
        let lake = LAKE.get();
        if !lake.is_null() {
            let src = CreateCompatibleDC(self.dc);
            let old = SelectObject(src, lake);
            BitBlt(self.dc, 0, px(47), px(SIDE), px(120), src, 0, 0, SRCCOPY);
            SelectObject(src, old);
            DeleteDC(src);
        }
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
        // Sunrise mark, horizon and water, with ambient halo when tunnel is active.
        self.shapes(|g| {
            rect(g, 27, 19, 21, 21, 10, GOLD, None);
            if ACTIVE.get() != Status::Offline {
                let mut glow = null_mut();
                if GdipCreateSolidFill((color(tone) & 0x00ff_ffff) | 0x3800_0000, &mut glow) == 0 {
                    GdipFillEllipseI(g, glow.cast(), 19, 105, 20, 20);
                    GdipDeleteBrush(glow.cast());
                }
            }
            rect(g, 24, 110, 10, 10, 5, tone, None);
        });
        self.fill(24, 32, 28, 12, PANEL);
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
        self.text(label, 45, 91, 251, 45, 29, true, MILK, 0);
        self.text("Режим подключения", 24, 341, 333, 26, 15, true, MILK, 0);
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
