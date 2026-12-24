use super::*;

impl Canvas {
    unsafe fn pulse(&self, x: i32, y: i32, shade: u32) {
        self.shapes(|g| {
            let pts = [(0, 0), (5, 0), (8, -7), (12, 7), (15, 0), (20, 0)];
            let p = pen(shade, 1.65);
            for pair in pts.windows(2) {
                let (a, b) = pair[0];
                let (c, d) = pair[1];
                GdipDrawLineI(g, p, x + a, y + b, x + c, y + d);
            }
            GdipDeletePen(p);
        })
    }
    unsafe fn chevron(&self, x: i32, y: i32, down: bool, shade: u32) {
        self.shapes(|g| {
            if down {
                line(g, x - 4, y - 2, x, y + 2, shade, 1.5);
                line(g, x, y + 2, x + 4, y - 2, shade, 1.5);
            } else {
                line(g, x - 2, y - 5, x + 3, y, shade, 1.6);
                line(g, x + 3, y, x - 2, y + 5, shade, 1.6);
            }
        });
    }
    pub(super) unsafe fn control(&self, h: HWND, id: usize) {
        let mut buf = [0u16; 500];
        let n = GetWindowTextW(h, buf.as_mut_ptr(), 500);
        let s = String::from_utf16_lossy(&buf[..n as usize]);
        let en = IsWindowEnabled(h) != 0;
        let focus = GetFocus() == h;
        let hot = en && HOT.get() == h;
        let w = (self.width as f32 / SCALE.get()).round() as i32;
        let ht = (self.height as f32 / SCALE.get()).round() as i32;
        let mid = ht / 2;
        let button = !matches!(id, 105 | 108 | 109 | 113 | 120 | 121 | 132 | 135);
        let down = button && SendMessageW(h, BM_GETSTATE, 0, 0) & 4 != 0;
        let on = matches!(id, 103 | 129 | 130) && SendMessageW(h, BM_GETCHECK, 0, 0) == 1;
        let light = if down || hot || focus {
            MINT
        } else if !en {
            0x64748b
        } else {
            MILK
        };
        if matches!(id, 102..=104 | 107..=114 | 119 | 128 | 131..=139 | 144 | 145) {
            self.fill(0, 0, w + 2, ht + 2, PANEL);
        }
        if matches!(id, 135 | 137) {
            let mut at = POINT::default();
            MapWindowPoints(h, GetParent(h), &mut at, 1);
            self.scene(at.x, at.y);
        }
        match id {
            137 => {
                if hot || focus {
                    self.shapes(|g| rect(g, 0, 0, w - 1, ht - 1, 9, PANEL_2, None));
                }
                self.shapes(|g| {
                    for (dy, dx) in [(-6, 13), (0, 7), (6, 15)] {
                        line(g, 5, mid + dy, 22, mid + dy, light, 1.4);
                        rect(g, dx, mid + dy - 2, 4, 4, 2, light, Some(light));
                    }
                });
                self.text(&s, 31, 0, w - 32, ht, 14, true, light, 0);
            }
            135 => {
                if !s.is_empty() {
                    self.text(&s, 0, 0, w, ht, 15, true, SUBTLE, DT_RIGHT);
                }
            }
            109 => self.text(&s, 0, 0, w, ht, 14, false, SUBTLE, DT_WORDBREAK),
            119 | 128 | 133 => {
                let card_bg = if id == 119 && (hot || focus) {
                    PANEL_HOVER
                } else {
                    PANEL_2
                };
                let offset = match id {
                    119 => 0,
                    128 => -253,
                    _ => -295,
                };
                let card_border = if id == 119 && focus { MINT } else { PANEL_LINE };
                self.shapes(|g| {
                    rect(g, offset, 0, 335, 65, 13, card_bg, Some(card_border));
                    if id != 119 && (hot || focus) {
                        rect(
                            g,
                            4,
                            15,
                            w - 9,
                            ht - 30,
                            9,
                            PANEL_HOVER,
                            focus.then_some(MINT),
                        );
                    }
                });
                match id {
                    119 => self.selected_card(),
                    128 => {
                        let starred = s == "В избранном";
                        self.star(w / 2, mid, starred, if starred { GOLD } else { light });
                    }
                    _ => self.chevron(w / 2 - 2, mid, false, light),
                }
            }
            110 => {
                let live = s == "Отключить";
                let (bg, fg, border) = if !en {
                    (PANEL_LINE, 0xa8bfc5, None)
                } else if live {
                    let surface = if down {
                        0x332026
                    } else if hot {
                        0x262127
                    } else {
                        PANEL_2
                    };
                    let text_col = if hot || down { 0xffb4a6 } else { MILK };
                    let ring = if hot || down {
                        0xff9e8e
                    } else if focus {
                        MINT
                    } else {
                        match ACTIVE.get() {
                            Status::Online => 0x26756b,
                            Status::Checking | Status::Limited | Status::Retrying => 0x7c5d2e,
                            _ => PANEL_LINE,
                        }
                    };
                    (surface, text_col, Some(ring))
                } else {
                    let surface = if down {
                        SUN_DOWN
                    } else if hot {
                        SUN_HOT
                    } else {
                        SUN
                    };
                    (surface, SUN_INK, focus.then_some(MILK))
                };
                self.shapes(|g| {
                    rect(g, 0, 0, w - 1, ht - 1, 12, bg, border);
                    let mut p = null_mut();
                    GdipCreatePen1(0xff000000 | fg, 2., UnitPixel, &mut p);
                    let x = (w - self.measure(&s, 18, true)) / 2 - 7;
                    GdipDrawArcI(g, p, x - 9, mid - 9, 18, 18, -60., 300.);
                    GdipDrawLineI(g, p, x, mid - 11, x, mid);
                    GdipDeletePen(p);
                });
                self.text(&s, 28, 0, w - 28, ht, 18, true, fg, DT_CENTER);
            }
            107 | 112 | 136 => {
                let active = match id {
                    107 => MODE.get() == Mode::All,
                    112 => MODE.get().split(),
                    _ => !MODE.get().tun(),
                };
                self.fill(0, 0, w + 2, ht + 2, PANEL_DARK);
                let shade = if active {
                    MINT
                } else if hot || focus {
                    MILK
                } else {
                    SUBTLE
                };
                if active || hot || focus {
                    self.shapes(|g| {
                        rect(
                            g,
                            0,
                            0,
                            w - 1,
                            ht - 1,
                            8,
                            if active { PANEL_ACTIVE } else { PANEL_2 },
                            focus.then_some(MINT),
                        )
                    });
                }
                let space = if id == 107 { 0 } else { 14 };
                self.text(&s, 0, 0, w - space, ht, 14, true, shade, DT_CENTER);
                if id != 107 {
                    self.chevron(w - 14, mid, true, shade);
                }
            }
            108 => {
                let small = MODE.get().tun() && IsUserAnAdmin() == 0;
                self.text(
                    &s,
                    0,
                    0,
                    if small { w - 98 } else { w },
                    ht,
                    13,
                    false,
                    SUBTLE,
                    0,
                );
            }
            134 => self.text(&s, 0, 0, w, ht, 14, true, GOLD, DT_RIGHT),
            131 => {
                self.text(&s, 0, 0, w - 23, ht, 16, true, light, 0);
                self.chevron(if s.contains('·') { 127 } else { 95 }, mid, true, light);
            }
            104 | 114 | 138 => self.text(
                &s,
                0,
                0,
                w,
                ht,
                14,
                true,
                if en { MINT } else { SUBTLE },
                DT_RIGHT,
            ),
            139 => {
                self.shapes(|g| {
                    rect(
                        g,
                        0,
                        0,
                        w - 1,
                        ht - 1,
                        9,
                        if hot { PANEL_HOVER } else { PANEL_2 },
                        Some(if focus { MINT } else { PANEL_LINE }),
                    )
                });
                self.text(&s, 13, 0, w - 44, ht, 14, true, MILK, 0);
                if en {
                    self.chevron(w - 17, mid, false, SUBTLE);
                }
            }
            144 | 145 => {
                self.shapes(|g| {
                    rect(
                        g,
                        0,
                        0,
                        w - 1,
                        ht - 1,
                        9,
                        if hot { PANEL_HOVER } else { PANEL_2 },
                        Some(if focus { MINT } else { PANEL_LINE }),
                    );
                    let cx = w / 2;
                    if id == 144 {
                        line(g, cx + 2, mid - 5, cx - 3, mid, light, 1.7);
                        line(g, cx - 3, mid, cx + 2, mid + 5, light, 1.7);
                    } else {
                        line(g, cx - 2, mid - 5, cx + 3, mid, light, 1.7);
                        line(g, cx + 3, mid, cx - 2, mid + 5, light, 1.7);
                    }
                });
            }
            102 => {
                self.shapes(|g| {
                    rect(
                        g,
                        0,
                        0,
                        w - 1,
                        ht - 1,
                        9,
                        if hot { PANEL_HOVER } else { PANEL_2 },
                        Some(if focus { MINT } else { PANEL_LINE }),
                    )
                });
                self.text(&s, 0, 0, w, ht, 14, true, light, DT_CENTER);
            }
            132 => {
                let tone = match SUB_WARN.get() {
                    2 => 0xff9f8b,
                    1 => GOLD,
                    _ => SUBTLE,
                };
                self.text(&s, 0, 0, w, ht, 13, SUB_WARN.get() > 0, tone, 0);
            }
            103 => {
                self.shapes(|g| {
                    rect(
                        g,
                        1,
                        mid - 8,
                        16,
                        16,
                        4,
                        if on { MINT } else { PANEL },
                        Some(if on || focus { MINT } else { SUBTLE }),
                    );
                    if on {
                        line(g, 5, mid, 8, mid + 3, PANEL, 1.75);
                        line(g, 8, mid + 3, 14, mid - 4, PANEL, 1.75);
                    }
                });
                self.text(
                    &s,
                    27,
                    0,
                    w - 27,
                    ht,
                    14,
                    false,
                    if hot || focus { MILK } else { SUBTLE },
                    0,
                );
            }
            111 => {
                self.pulse(1, mid, if hot { MINT } else { SUBTLE });
                self.text(&s, 30, 0, w - 30, ht, 14, true, light, 0)
            }
            113 => self.text(&s, 0, 0, w, ht, 13, false, SUBTLE, DT_RIGHT),
            105 => {
                self.text("Серверы", 0, 0, 112, ht, 24, true, INK, 0);
                let count = s.trim_start_matches("Серверы").trim().replace(" / ", "/");
                let len = (count.len() as i32 * 8 + 18).clamp(34, 75);
                self.shapes(|g| rect(g, 113, mid - 13, len, 27, 13, WASH, None));
                self.text(
                    &count,
                    113,
                    0,
                    len,
                    ht,
                    if count.len() > 7 { 12 } else { 14 },
                    true,
                    MUTED,
                    DT_CENTER,
                );
            }
            115 | 122 | 123 | 127 | 129 | 130 | 140 | 141 | 143 => {
                let primary = matches!(id, 123 | 140);
                let test = matches!(id, 115 | 122 | 141);
                let bg = if !en {
                    WASH
                } else if primary {
                    if down || hot {
                        ACTION_HOT
                    } else {
                        ACTION
                    }
                } else if down {
                    TINT_EDGE
                } else if on || hot {
                    TINT
                } else if test {
                    WASH
                } else {
                    WHITE
                };
                let border = if focus || on {
                    Some(GREEN)
                } else if primary || test || !en {
                    None
                } else {
                    Some(EDGE)
                };
                let fg = if !en {
                    SOFT
                } else if primary {
                    WHITE
                } else if on || hot || id == 127 {
                    GREEN
                } else {
                    INK
                };
                self.shapes(|g| rect(g, 0, 0, w - 1, ht - 1, 10, bg, border));
                let menu = s.ends_with('▾');
                let label = s.trim_end_matches('▾').trim_end();
                let icon = match id {
                    122 => 27,
                    129 | 130 => 23,
                    _ => 0,
                };
                let tail = if menu { 16 } else { 0 };
                let text = self.measure(label, 14, true).min(w - icon - tail - 12);
                let x = (w - icon - text - tail) / 2;
                match id {
                    122 => self.pulse(x, mid, fg),
                    129 => self.star(x + 8, mid, on, if on { AMBER } else { fg }),
                    130 => self.shapes(|g| {
                        let p = pen(fg, 1.4);
                        GdipDrawEllipseI(g, p, x, mid - 8, 16, 16);
                        GdipDrawLineI(g, p, x + 4, mid, x + 7, mid + 3);
                        GdipDrawLineI(g, p, x + 7, mid + 3, x + 12, mid - 3);
                        GdipDeletePen(p);
                    }),
                    _ => (),
                }
                self.text(label, x + icon, 0, text + 2, ht, 14, true, fg, 0);
                if menu {
                    self.chevron(x + icon + text + 11, mid, true, fg);
                }
            }
            117 | 118 | 124 | 126 => {
                let stripe = s.ends_with(['↑', '↓']);
                let fg = if hot || stripe || focus { GREEN } else { MUTED };
                let x = if id == 117 { 16 } else { 0 };
                let room = if id == 126 { w - 25 } else { w - x };
                let bar_offset = match id {
                    117 => 0,
                    118 => -300,
                    124 => -425,
                    _ => -580,
                };
                self.shapes(|g| {
                    rect(g, bar_offset, 0, 756, ht, 9, WASH, None);
                    if hot || focus {
                        rect(g, 3, 3, w - 6, ht - 6, 7, TINT, None);
                    }
                    if stripe {
                        let (lx, rx) = if id == 117 {
                            (16, 86)
                        } else if id == 126 {
                            ((w - 25) / 2 - 26, (w - 25) / 2 + 26)
                        } else {
                            (w / 2 - 26, w / 2 + 26)
                        };
                        line(g, lx, ht - 3, rx, ht - 3, GREEN, 2.);
                    }
                });
                self.text(
                    &s,
                    x,
                    0,
                    room,
                    ht,
                    14,
                    true,
                    fg,
                    if id == 117 { 0 } else { DT_CENTER },
                );
            }
            120 => self.text(&s, 0, 0, w, ht, 14, false, MUTED, 0),
            121 => self.empty(&s),
            142 => {
                let shade = if hot || focus { GREEN } else { MUTED };
                self.shapes(|g| {
                    let p = pen(shade, 1.4);
                    GdipDrawEllipseI(g, p, 4, mid - 8, 16, 16);
                    GdipDeletePen(p);
                });
                self.text("?", 4, 0, 16, ht, 12, true, shade, DT_CENTER);
                self.text(&s, 28, 0, w - 28, ht, 14, true, shade, 0);
            }
            _ => (),
        }
    }
}
