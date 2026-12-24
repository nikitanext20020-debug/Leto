use super::*;

const TIMER: usize = 11;
const RISE_MS: f32 = 1800.;
const SET_MS: f32 = 1000.;
const SUN_X: f32 = 212.;
const SUN_R: f32 = 25.;
// Height, top colour and bottom colour of the sun at dusk and after sunrise.
const DUSK: (f32, u32, u32) = (88., 0xd98d5c, 0xc9704f);
const DAWN: (f32, u32, u32) = (64., 0xffc46b, 0xff8a55);

thread_local! {
    static LAKE: RefCell<Option<Lake>> = const { RefCell::new(None) };
    static SUN: Cell<Motion> = const { Cell::new(Motion { from: 0., now: 0., goal: 0., start: None }) };
}

#[derive(Clone, Copy)]
struct Motion {
    from: f32,
    now: f32,
    goal: f32,
    start: Option<Instant>,
}

// The artwork (tools/lake.py) at the final system DPI. Both scenes come without
// a sun; `sky` tells how much of it the ridges, pines and fade leave visible.
struct Lake {
    dusk: Vec<u32>,
    dawn: Vec<u32>,
    sky: Vec<u32>,
    frame: HBITMAP,
    bits: *mut u32,
    width: i32,
}

impl Drop for Lake {
    fn drop(&mut self) {
        unsafe {
            DeleteObject(self.frame);
        }
    }
}

fn mix(a: u32, b: u32, t: u32) -> u32 {
    let part = |mask: u32| (((a & mask) * (256 - t) + (b & mask) * t) >> 8) & mask;
    part(0x00ff_00ff) | part(0x0000_ff00)
}
fn weight(t: f32) -> u32 {
    (t.clamp(0., 1.) * 256.).round() as u32
}

impl Lake {
    unsafe fn load(h: HWND) -> Option<Self> {
        let (width, height) = (px(SIDE), px(SCENE));
        let mut info = BITMAPINFO::default();
        info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = width;
        info.bmiHeader.biHeight = -height;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        let dc = GetDC(h);
        let mut bits = null_mut();
        let frame = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if frame.is_null() || bits.is_null() {
            ReleaseDC(h, dc);
            return None;
        }
        let bits = bits.cast::<u32>();
        let src = CreateCompatibleDC(dc);
        let dst = CreateCompatibleDC(dc);
        let old = SelectObject(dst, frame);
        SetStretchBltMode(dst, HALFTONE);
        SetBrushOrgEx(dst, 0, 0, null_mut());
        let [dusk, dawn, sky] = [(11usize, 0), (11, 320), (13, 0)].map(|(id, top)| {
            let art = LoadBitmapW(GetModuleHandleW(null()), id as _);
            let prev = SelectObject(src, art);
            StretchBlt(dst, 0, 0, width, height, src, 0, top, 768, 320, SRCCOPY);
            GdiFlush();
            SelectObject(src, prev);
            DeleteObject(art);
            std::slice::from_raw_parts(bits, (width * height) as usize).to_vec()
        });
        SelectObject(dst, old);
        DeleteDC(src);
        DeleteDC(dst);
        ReleaseDC(h, dc);
        Some(Self {
            dusk,
            dawn,
            sky,
            frame,
            bits,
            width,
        })
    }
    // 0 is dusk, 1 is full sunrise.
    fn compose(&mut self, rise: f32) {
        let scale = SCALE.get();
        let light = weight(rise);
        let radius = SUN_R * scale;
        let sun_x = SUN_X * scale;
        let sun_y = (DUSK.0 + (DAWN.0 - DUSK.0) * rise) * scale;
        let (top, bottom) = (mix(DUSK.1, DAWN.1, light), mix(DUSK.2, DAWN.2, light));
        unsafe {
            GdiFlush();
        }
        let out = unsafe { std::slice::from_raw_parts_mut(self.bits, self.dusk.len()) };
        for (i, pixel) in out.iter_mut().enumerate() {
            *pixel = mix(self.dusk[i], self.dawn[i], light);
        }
        let width = self.width as usize;
        let left = (sun_x - radius - 1.).max(0.) as usize;
        let right = ((sun_x + radius + 2.) as usize).min(width);
        let first = (sun_y - radius - 1.).max(0.) as usize;
        let last = ((sun_y + radius + 2.) as usize).min(out.len() / width);
        for y in first..last {
            let dy = y as f32 + 0.5 - sun_y;
            let shade = mix(top, bottom, weight((dy + radius) / (radius * 2.)));
            for x in left..right {
                let dx = x as f32 + 0.5 - sun_x;
                let cover = (radius + 0.5 - dx.hypot(dy)).clamp(0., 1.);
                let i = y * width + x;
                let open = (self.sky[i] & 0xff) as f32 / 255.;
                out[i] = mix(out[i], shade, weight(cover * open));
            }
        }
    }
}

pub(super) unsafe fn init(h: HWND) {
    let mut lake = Lake::load(h);
    if let Some(lake) = &mut lake {
        lake.compose(SUN.get().now);
    }
    LAKE.set(lake);
}
pub(super) fn cleanup() {
    LAKE.set(None);
}

// A check on a live connection keeps the sun where it is.
fn goal(status: Status, current: f32) -> f32 {
    match status {
        Status::Online | Status::Limited | Status::Unverified => 1.,
        Status::Offline | Status::Failed | Status::Retrying | Status::Blocked => 0.,
        Status::Checking => current,
    }
}
unsafe fn animated(h: HWND) -> bool {
    let mut enabled = 1i32;
    SystemParametersInfoW(
        SPI_GETCLIENTAREAANIMATION,
        0,
        (&mut enabled as *mut i32).cast(),
        0,
    );
    enabled != 0 && (IsWindowVisible(h) != 0 && IsIconic(h) == 0 || badge::visible())
}
fn compose(rise: f32) {
    LAKE.with_borrow_mut(|lake| {
        if let Some(lake) = lake {
            lake.compose(rise);
        }
    });
}
pub(super) fn ease(t: f32) -> f32 {
    t * t * (3. - 2. * t)
}

pub(super) unsafe fn status(h: HWND, status: Status) {
    let mut sun = SUN.get();
    let next = goal(status, sun.goal);
    if next == sun.goal {
        return;
    }
    sun.goal = next;
    sun.from = sun.now;
    sun.start = Some(Instant::now());
    // A timer procedure keeps running while a modal dialog holds the app state.
    if !animated(h) || SetTimer(h, TIMER, 15, Some(step)) == 0 {
        KillTimer(h, TIMER);
        sun.now = next;
        sun.start = None;
        compose(next);
    }
    SUN.set(sun);
}
unsafe extern "system" fn step(h: HWND, _: u32, id: usize, _: u32) {
    let mut sun = SUN.get();
    let way = sun.goal - sun.from;
    let time = if way > 0. { RISE_MS } else { SET_MS } * way.abs();
    let done = match sun.start {
        Some(start) if time > 0. && animated(h) => start.elapsed().as_secs_f32() * 1000. / time,
        _ => 1.,
    };
    if done >= 1. {
        KillTimer(h, id);
        sun.now = sun.goal;
        sun.start = None;
    } else {
        sun.now = sun.from + way * ease(done);
    }
    SUN.set(sun);
    compose(sun.now);
    let area = RECT {
        left: 0,
        top: 0,
        right: px(SIDE),
        bottom: px(SCENE),
    };
    RedrawWindow(
        h,
        &area,
        null_mut(),
        RDW_INVALIDATE | RDW_UPDATENOW | RDW_ALLCHILDREN,
    );
    badge::redraw_scene();
}

impl Canvas {
    // `x` and `y` are the device-pixel origin of this canvas inside the page.
    pub(super) unsafe fn scene(&self, x: i32, y: i32) {
        let height = px(SCENE);
        if y >= height {
            return;
        }
        LAKE.with_borrow(|lake| {
            let Some(lake) = lake else { return };
            let src = CreateCompatibleDC(self.dc);
            let old = SelectObject(src, lake.frame);
            BitBlt(
                self.dc,
                0,
                0,
                self.width.min(lake.width - x),
                self.height.min(height - y),
                src,
                x,
                y,
                SRCCOPY,
            );
            SelectObject(src, old);
            DeleteDC(src);
        });
    }
    // The part of the scene around the sun, reduced to fit a small tile.
    pub(super) unsafe fn sunrise_tile(&self, w: i32, h: i32) {
        let (crop_w, crop_h) = (w * 4 / 3, h * 4 / 3);
        LAKE.with_borrow(|lake| {
            let Some(lake) = lake else { return };
            let src = CreateCompatibleDC(self.dc);
            let old = SelectObject(src, lake.frame);
            SetStretchBltMode(self.dc, HALFTONE);
            SetBrushOrgEx(self.dc, 0, 0, null_mut());
            StretchBlt(
                self.dc,
                0,
                0,
                px(w),
                px(h),
                src,
                px(SUN_X as i32 - crop_w * 2 / 5),
                px(30),
                px(crop_w),
                px(crop_h),
                SRCCOPY,
            );
            SelectObject(src, old);
            DeleteDC(src);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sun_follows_the_connection() {
        assert_eq!(goal(Status::Checking, 0.), 0.);
        assert_eq!(goal(Status::Online, 0.), 1.);
        assert_eq!(goal(Status::Checking, 1.), 1.);
        assert_eq!(goal(Status::Failed, 1.), 0.);
        assert_eq!(goal(Status::Offline, 1.), 0.);
    }
    #[test]
    fn blending_keeps_both_ends_exact() {
        assert_eq!(mix(0x0d2228, 0xffc46b, 0), 0x0d2228);
        assert_eq!(mix(0x0d2228, 0xffc46b, 256), 0xffc46b);
        assert_eq!((ease(0.), ease(1.)), (0., 1.));
    }
}
