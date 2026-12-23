use super::*;

pub(super) fn state_color(value: Outcome) -> u32 {
    match value {
        Outcome::Ok(_) => GREEN,
        Outcome::Idle => SOFT,
        Outcome::Pending => MUTED,
        Outcome::Failed | Outcome::Core | Outcome::Tls | Outcome::Invalid => ERROR,
        _ => AMBER,
    }
}
fn tunnel(row: &Row) -> (Outcome, &'static str) {
    if let Some((i, ms)) = checks::rank(row.sites) {
        return (Outcome::Ok(ms), checks::SITES[i as usize].name);
    }
    let [a, b, _] = row.sites;
    if a == Outcome::Pending || b == Outcome::Pending {
        return (Outcome::Pending, "");
    }
    if a == Outcome::Idle {
        return (b, if b == Outcome::Idle { "" } else { "Cloudflare" });
    }
    if b == Outcome::Idle {
        return (a, if a == Outcome::Core { "" } else { "Mozilla" });
    }
    if a == b {
        (a, "Оба сайта")
    } else {
        (Outcome::Failed, "Две ошибки")
    }
}
fn result(value: Outcome) -> String {
    if value == Outcome::Idle {
        "—".into()
    } else {
        value.label()
    }
}
impl Canvas {
    unsafe fn flag(&self, idx: i32, x: i32, mid: i32) {
        if idx < 0 {
            self.globe(x, mid);
            return;
        }
        let src = CreateCompatibleDC(self.dc);
        let old = SelectObject(src, FLAGS.get());
        SetStretchBltMode(self.dc, HALFTONE);
        SetBrushOrgEx(self.dc, 0, 0, null_mut());
        let w = px(28);
        let h = px(21);
        StretchBlt(
            self.dc,
            px(x),
            px(mid - 10),
            w,
            h,
            src,
            (idx % 16) * 56,
            (idx / 16) * 42,
            56,
            42,
            SRCCOPY,
        );
        SelectObject(src, old);
        DeleteDC(src);
        let border_col = if x == 16 && mid == 33 {
            PANEL_LINE
        } else {
            EDGE
        };
        self.shapes(|g| {
            let mut path = null_mut();
            GdipCreatePath(FillModeAlternate, &mut path);
            let (fx, fy, fw, fh, d) = (x - 1, mid - 11, 30, 23, 6);
            for (a, b, t) in [
                (fx, fy, 180.),
                (fx + fw - d, fy, 270.),
                (fx + fw - d, fy + fh - d, 0.),
                (fx, fy + fh - d, 90.),
            ] {
                GdipAddPathArcI(path, a, b, d, d, t, 90.);
            }
            GdipClosePathFigure(path);
            let p = pen(border_col, 1.25);
            GdipDrawPath(g, p, path);
            GdipDeletePen(p);
            GdipDeletePath(path);
        });
    }
    unsafe fn identity(&self, row: &Row, summary: bool, live: bool) {
        let idx = row.country.index;
        let mid = if summary { 33 } else { ROW / 2 };
        self.flag(idx, 16, mid);
        let title = if idx < 0 { &row.name } else { row.country.name };
        let proto = if row.protocol == "SHADOWSOCKS" && !summary {
            "SS"
        } else {
            &row.protocol
        };
        let subtitle = if idx < 0
            || row.name.eq_ignore_ascii_case(row.country.code)
            || row.name == row.country.name
        {
            proto.to_owned()
        } else {
            format!("{}  ·  {}", row.name, proto)
        };
        let star = row.favorite && !summary;
        let w = if summary { 190 } else { 233 };
        if star {
            self.star(64, mid - 10, true, AMBER);
        }
        let pad = if star { 20 } else { 0 };
        self.text(
            title,
            57 + pad,
            mid - 23,
            w - pad,
            25,
            if summary { 17 } else { 16 },
            true,
            if summary {
                MILK
            } else if row.slow() {
                ERROR
            } else {
                INK
            },
            0,
        );
        if live {
            let end = self.measure(title, 16, true).min(w - pad - 22);
            self.shapes(|g| rect(g, 67 + pad + end, mid - 14, 8, 8, 4, GREEN, None));
        }
        self.text(
            &subtitle,
            57,
            mid + 2,
            w,
            22,
            13,
            false,
            if summary { SUBTLE } else { MUTED },
            0,
        );
    }
    pub(super) unsafe fn selected_card(&self) {
        let mut drawn = false;
        STATE.with(|cell| {
            let Result::Ok(s) = cell.try_borrow() else {
                return;
            };
            if let Some(r) = s.actual.or(s.selected).and_then(|i| s.rows.get(i)) {
                self.identity(r, true, false);
                drawn = true;
            }
        });
        if !drawn {
            self.globe(16, 33);
            self.text("Сервер не выбран", 57, 10, 190, 25, 16, true, MILK, 0);
            self.text("Добавьте подписку", 57, 35, 190, 20, 13, false, SUBTLE, 0);
        }
    }
    unsafe fn cell(&self, x: i32, w: i32, label: &str, note: &str, color: u32, bold: bool) {
        if note.is_empty() {
            self.text(
                label,
                x,
                0,
                w,
                ROW,
                if bold { 15 } else { 14 },
                bold,
                color,
                DT_CENTER,
            );
        } else {
            self.text(label, x, 9, w, 24, 15, bold, color, DT_CENTER);
            self.text(note, x, 33, w, 19, 12, false, MUTED, DT_CENTER);
        }
    }
    // Signal bars repeat the latency grade without relying on color alone.
    unsafe fn latency(&self, x: i32, w: i32, ms: u32, label: &str, note: &str, tone: u32) {
        let grade = match ms {
            800.. => 1,
            500.. => 2,
            250.. => 3,
            _ => 4,
        };
        let text = self.measure(label, 15, true);
        let left = x + (w - text - 25) / 2;
        self.shapes(|g| {
            for i in 0..4 {
                let h = 4 + i * 3;
                let shade = if i < grade { tone } else { EDGE };
                rect(g, left + i * 5, 27 - h, 3, h, 1, shade, None);
            }
        });
        self.text(label, left + 25, 9, text + 2, 24, 15, true, tone, 0);
        self.text(note, x, 33, w, 19, 12, false, MUTED, DT_CENTER);
    }
    pub(super) unsafe fn row(&self, row: &Row, selected: bool, active: bool) {
        let width = (self.width as f32 / SCALE.get()).round() as i32;
        self.shapes(|g| {
            if selected || active {
                rect(
                    g,
                    0,
                    2,
                    width - 1,
                    ROW - 4,
                    10,
                    if active || ACTIVE.get() == Status::Offline {
                        TINT
                    } else {
                        WASH
                    },
                    None,
                );
            } else {
                line(g, 14, ROW - 1, width - 14, ROW - 1, RULE, 1.);
            }
        });
        self.identity(row, false, active);
        let (via, provider) = tunnel(row);
        let tone = match via {
            Outcome::Ok(800..) => ERROR,
            Outcome::Ok(500..) => AMBER,
            _ => state_color(via),
        };
        if let Some(ms) = via.millis() {
            self.latency(300, 125, ms, &via.label(), provider, tone);
        } else {
            self.cell(300, 125, &result(via), provider, tone, false);
        }
        use checks::speed::Speed;
        let (note, color) = match row.speed {
            Speed::Idle => ("", SOFT),
            Speed::Pending => ("Cloudflare", MUTED),
            Speed::Kbps(_) => ("Cloudflare", INK),
            Speed::Error(e) => ("Cloudflare", state_color(e)),
        };
        self.cell(
            425,
            155,
            &row.speed.label(),
            note,
            color,
            row.speed.kbps().is_some(),
        );
        let chat = row.sites[checks::CHAT];
        let chat_ok = chat.millis().is_some();
        if chat_ok {
            self.shapes(|g| {
                rect(
                    g,
                    612,
                    8,
                    87,
                    25,
                    12,
                    if selected || active { TINT_EDGE } else { TINT },
                    None,
                )
            });
        }
        self.cell(
            580,
            151,
            &result(chat),
            if chat_ok { "chatgpt.com" } else { "" },
            state_color(chat),
            chat_ok,
        );
    }
}
