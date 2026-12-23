use super::*;

pub(super) const ID: usize = 400;
const WIDE: i32 = 316;
const TALL: i32 = 72;
const TILE: i32 = 100;
const FADE: i32 = 56;
const ROUND: i32 = 14;

#[derive(Clone, PartialEq)]
pub struct Badge {
    pub status: Status,
    pub title: String,
    pub note: String,
    pub ping: String,
}

thread_local! {
    static WINDOW: Cell<HWND> = const { Cell::new(null_mut()) };
    static BADGE: RefCell<Option<Badge>> = const { RefCell::new(None) };
}

pub fn size() -> (i32, i32) {
    (px(WIDE), px(TALL))
}
pub unsafe fn attach(h: HWND) {
    let (width, height) = size();
    let round = px(ROUND * 2);
    let region = CreateRoundRectRgn(0, 0, width + 1, height + 1, round, round);
    if SetWindowRgn(h, region, 0) == 0 {
        DeleteObject(region);
    }
    WINDOW.set(h);
}
pub fn detach() {
    let h = WINDOW.replace(null_mut());
    if HOT.get() == h {
        HOT.set(null_mut());
    }
    BADGE.set(None);
}
pub unsafe fn show(h: HWND, badge: Badge) {
    if BADGE.with_borrow(|old| old.as_ref() == Some(&badge)) {
        return;
    }
    let text = [&badge.title, &badge.ping, &badge.note]
        .into_iter()
        .filter(|part| !part.is_empty())
        .map(String::as_str)
        .collect::<Vec<_>>()
        .join(" · ");
    BADGE.set(Some(badge));
    SetWindowTextW(h, wide(&text).as_ptr());
    InvalidateRect(h, null(), 0);
}
pub unsafe fn paint(h: HWND) {
    draw(h, ID)
}
pub(super) unsafe fn visible() -> bool {
    let h = WINDOW.get();
    !h.is_null() && IsWindowVisible(h) != 0
}
pub(super) unsafe fn redraw_scene() {
    let h = WINDOW.get();
    if h.is_null() {
        return;
    }
    let area = RECT {
        left: 0,
        top: 0,
        right: px(TILE),
        bottom: px(TALL),
    };
    RedrawWindow(h, &area, null_mut(), RDW_INVALIDATE | RDW_UPDATENOW);
}

impl Canvas {
    pub(super) unsafe fn badge(&self, h: HWND) {
        self.fill(0, 0, WIDE + 1, TALL + 1, PANEL);
        self.sunrise_tile(TILE, TALL);
        let hot = HOT.get() == h;
        BADGE.with_borrow(|badge| {
            let Some(badge) = badge else { return };
            let (_, tone) = phase(badge.status);
            self.shapes(|g| {
                let (from, to) = (
                    Point {
                        X: TILE - FADE - 1,
                        Y: 0,
                    },
                    Point { X: TILE + 1, Y: 0 },
                );
                let mut fade = null_mut();
                if GdipCreateLineBrushI(
                    &from,
                    &to,
                    PANEL,
                    0xff00_0000 | PANEL,
                    WrapModeTileFlipXY,
                    &mut fade,
                ) == 0
                {
                    let steps = [0., 0.125, 0.25, 0.375, 0.5, 0.625, 0.75, 0.875, 1.];
                    let blend = steps.map(lake::ease);
                    GdipSetLineBlend(fade, blend.as_ptr(), steps.as_ptr(), steps.len() as i32);
                    GdipFillRectangleI(g, fade.cast(), TILE - FADE, 0, FADE + 1, TALL + 1);
                    GdipDeleteBrush(fade.cast());
                }
                if badge.status != Status::Offline {
                    let mut glow = null_mut();
                    if GdipCreateSolidFill((tone & 0x00ff_ffff) | 0x3800_0000, &mut glow) == 0 {
                        GdipFillEllipseI(g, glow.cast(), TILE + 1, 17, 16, 16);
                        GdipDeleteBrush(glow.cast());
                    }
                }
                rect(g, TILE + 5, 21, 8, 8, 4, tone, None);
                let path = round_path(0, 0, WIDE - 1, TALL - 1, ROUND);
                let p = pen(if hot { MINT } else { PANEL_LINE }, 1.25);
                GdipDrawPath(g, p, path);
                GdipDeletePen(p);
                GdipDeletePath(path);
            });
            let left = TILE + 23;
            let right = WIDE - 16;
            let ping = if badge.ping.is_empty() {
                0
            } else {
                self.measure(&badge.ping, 14, true) + 2
            };
            self.text(
                &badge.title,
                left,
                12,
                right - left - if ping > 0 { ping + 8 } else { 0 },
                26,
                17,
                true,
                MILK,
                0,
            );
            if ping > 0 {
                self.text(
                    &badge.ping,
                    right - ping,
                    12,
                    ping,
                    26,
                    14,
                    true,
                    tone,
                    DT_RIGHT,
                );
            }
            self.text(
                &badge.note,
                TILE + 5,
                38,
                right - TILE - 5,
                22,
                14,
                false,
                SUBTLE,
                0,
            );
        });
    }
}
