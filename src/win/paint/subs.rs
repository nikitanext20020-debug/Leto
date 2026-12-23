//! Native custom-drawn Subscription Manager dialog (resource 270).
use super::modal::{frame, place};
use super::*;
use windows_sys::Win32::UI::Controls::{
    DRAWITEMSTRUCT, EM_SETCUEBANNER, EM_SETLIMITTEXT, MEASUREITEMSTRUCT, ODS_SELECTED,
};

pub(crate) enum Outcome {
    None,
    Switch(usize),
    PasteAndLoad,
    UpdateAll,
}

struct SubCtx {
    library: Library,
    active_source: Option<String>,
    dirty_library: bool,
    removed_active: bool,
    action: Outcome,
    opts_update: bool,
    opts_routes: bool,
}

pub(crate) fn show(
    ui: Ui,
    library: &mut Library,
    active_source: Option<String>,
    opts: &Settings,
) -> (Outcome, bool, bool) {
    let cell = RefCell::new(SubCtx {
        library: library.clone(),
        active_source,
        dirty_library: false,
        removed_active: false,
        action: Outcome::None,
        opts_update: opts.update,
        opts_routes: opts.routes,
    });
    unsafe {
        DialogBoxParamW(
            GetModuleHandleW(null()),
            270usize as _,
            ui.0,
            Some(proc),
            (&cell as *const RefCell<SubCtx>) as isize,
        );
    }
    let ctx = cell.into_inner();
    if ctx.dirty_library {
        *library = ctx.library;
    }
    (ctx.action, ctx.dirty_library, ctx.removed_active)
}

fn cur_sel(ui: Ui, len: usize) -> Option<usize> {
    let ix = ui.send(271, LB_GETCURSEL, 0, 0);
    (ix >= 0 && (ix as usize) < len).then_some(ix as usize)
}

fn sync_controls(ui: Ui, ctx: &SubCtx) {
    let len = ctx.library.entries.len();
    let sel = cur_sel(ui, len);
    ui.show(271, len > 0);
    ui.show(281, len == 0);
    let has_https = ctx
        .library
        .entries
        .iter()
        .any(|e| e.source.starts_with("https://"));
    ui.enable(280, has_https);
    for id in [272, 273, 274, 277, 278, IDOK] {
        ui.enable(id, sel.is_some());
    }
    ui.enable(275, sel.is_some_and(|i| i > 0));
    ui.enable(276, sel.is_some_and(|i| i + 1 < len));
    if let Some(i) = sel {
        let e = &ctx.library.entries[i];
        ui.set(272, &e.alias);
        let cue = format!("Своё имя (по умолчанию: {})", e.base_title());
        ui.send(272, EM_SETCUEBANNER, 1, wide(&cue).as_ptr() as isize);
        ui.set(
            274,
            if e.pinned {
                "Открепить"
            } else {
                "Закрепить"
            },
        );
        let is_cur = ctx.active_source.as_deref() == Some(e.source.as_str());
        ui.set(
            IDOK,
            if is_cur {
                "Открыта"
            } else {
                "Переключить"
            },
        );
    } else {
        ui.set(272, "");
        ui.set(274, "Закрепить");
        ui.set(IDOK, "Переключить");
    }
}

fn refill(ui: Ui, ctx: &SubCtx, select: Option<usize>) {
    let len = ctx.library.entries.len();
    ui.send(271, WM_SETREDRAW, 0, 0);
    ui.send(271, LB_RESETCONTENT, 0, 0);
    for i in 0..len {
        let tag = format!("{i}");
        ui.send(271, LB_ADDSTRING, 0, wide(&tag).as_ptr() as isize);
    }
    if len > 0 {
        let ix = select
            .unwrap_or_else(|| {
                ctx.active_source
                    .as_deref()
                    .and_then(|src| ctx.library.index(src))
                    .unwrap_or(ctx.library.active.min(len - 1))
            })
            .min(len - 1);
        ui.send(271, LB_SETCURSEL, ix, 0);
    }
    ui.send(271, WM_SETREDRAW, 1, 0);
    unsafe {
        InvalidateRect(GetDlgItem(ui.0, 271), null(), 1);
        InvalidateRect(ui.0, null(), 0);
    }
    sync_controls(ui, ctx);
}

fn show_entry_details(h: HWND, e: &Saved, opts_update: bool, opts_routes: bool) {
    let m = &e.meta;
    let mut text = format!(
        "Название: {}\nИсточник: {}\nСерверов в кэше: {}   ·   Режим: {}\n",
        e.title(),
        e.base_title(),
        e.server_count(),
        e.mode().label()
    );
    let usage = e.usage.brief();
    if !usage.is_empty() {
        text.push_str(&format!("Лимиты: {usage}\n"));
    }
    if let Some(end) = e.usage.expiry_local() {
        text.push_str(&format!("Окончание: {end} (местное время)\n"));
    }
    if m.hours > 0 {
        text.push_str(&format!(
            "Автообновление: каждые {} ч. ({})\n",
            m.hours,
            if opts_update {
                "включено"
            } else {
                "выключено в настройках"
            }
        ));
    }
    if !m.announce.is_empty() {
        text.push_str(&format!("\nОбъявление провайдера:\n{}\n", m.announce));
    }
    if !m.support.is_empty() {
        text.push_str(&format!("\nПоддержка: {}\n", m.support));
    }
    if !m.routing.is_empty() {
        let r = crate::policy::routing(&m.routing);
        text.push_str(&format!(
            "\nПравила провайдера: {} (пропущено: {}, {})\n",
            r.rules.len(),
            r.skipped,
            if opts_routes {
                "включены"
            } else {
                "выключены"
            }
        ));
    }
    text.push_str("\nСкопировать ссылку подписки в буфер обмена?");
    let ans = unsafe {
        MessageBoxW(
            h,
            wide(&text).as_ptr(),
            w!("Лето · Сведения о подписке"),
            MB_YESNO | MB_ICONINFORMATION | MB_DEFBUTTON2,
        )
    };
    if ans == IDYES {
        let _ = super::super::import::copy_text(h, &e.source);
    }
}

unsafe fn draw_sub_row(d: &DRAWITEMSTRUCT, ctx: &SubCtx) {
    if d.itemID == u32::MAX {
        return;
    }
    let Some(e) = ctx.library.entries.get(d.itemID as usize) else {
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
    let c = Canvas {
        graphics: Cell::new(null_mut()),
        dc,
        width: w,
        height: h,
    };
    let width = (w as f32 / SCALE.get()).round() as i32;
    let selected = d.itemState & ODS_SELECTED != 0;
    let is_active = ctx.active_source.as_deref() == Some(e.source.as_str());
    c.shapes(|g| {
        if selected || is_active {
            rect(
                g,
                0,
                2,
                width - 1,
                58,
                10,
                if selected { TINT } else { WASH },
                selected.then_some(GREEN),
            );
            if is_active {
                rect(g, 2, 14, 4, 34, 2, GREEN, None);
            }
        } else {
            line(g, 14, 61, width - 14, 61, RULE, 1.);
        }
    });
    let mut left_x = 16;
    if e.pinned {
        c.star(24, 21, true, AMBER);
        left_x = 40;
    } else if is_active {
        c.shapes(|g| rect(g, 18, 17, 8, 8, 4, GREEN, None));
        left_x = 34;
    }
    let title = format!("{}. {}", d.itemID + 1, e.title());
    c.text(&title, left_x, 7, 360, 24, 16, true, INK, 0);

    let count = e.server_count();
    let base = e.base_title();
    let sub = if !e.alias.trim().is_empty() && base != e.title() {
        format!(
            "{}   ·   {}   ·   {} серв.{}",
            base,
            e.mode().label(),
            count,
            if is_active {
                "   ·   Активна"
            } else {
                ""
            }
        )
    } else {
        format!(
            "{}   ·   {} серв.{}",
            e.mode().label(),
            count,
            if is_active {
                "   ·   Активна"
            } else {
                ""
            }
        )
    };
    c.text(&sub, 16, 33, 415, 21, 13, false, MUTED, 0);

    let brief = e.usage.brief();
    let tone = if e.usage.critical() {
        ERROR
    } else if e.usage.warning() {
        AMBER
    } else if !brief.is_empty() {
        GREEN
    } else {
        SOFT
    };
    let quota_label = if !brief.is_empty() {
        brief
    } else if e.source.starts_with("https://") {
        "HTTPS-подписка".into()
    } else {
        "Локальный ключ".into()
    };
    let has_bar = e.usage.ratio().is_some();
    c.text(
        &quota_label,
        width - 285,
        if has_bar { 8 } else { 19 },
        269,
        22,
        13,
        e.usage.warning(),
        tone,
        DT_RIGHT,
    );
    if let Some(ratio) = e.usage.ratio() {
        let bar_w = 176;
        let bar_x = width - 16 - bar_w;
        let fill_w = ((bar_w as f32 * ratio).round() as i32).clamp(4, bar_w);
        let bar_color = if e.usage.critical() || ratio >= 0.95 {
            ERROR
        } else if ratio >= 0.80 {
            AMBER
        } else {
            GREEN
        };
        c.shapes(|g| {
            rect(g, bar_x, 37, bar_w, 8, 4, EDGE, None);
            rect(g, bar_x, 37, fill_w, 8, 4, bar_color, None);
        });
    }
    drop(c);
    BitBlt(d.hDC, d.rcItem.left, d.rcItem.top, w, h, dc, 0, 0, SRCCOPY);
    SelectObject(dc, old);
    DeleteObject(bm);
    DeleteDC(dc);
}

unsafe extern "system" fn proc(h: HWND, m: u32, wp: usize, lp: isize) -> isize {
    if m == WM_CLOSE {
        EndDialog(h, IDCANCEL as isize);
        return 1;
    }
    match m {
        WM_PAINT => {
            draw(h, 303);
            return 1;
        }
        WM_ERASEBKGND => return 1,
        WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => return edit(wp as _),
        WM_MEASUREITEM if wp == 271 && lp != 0 => {
            (*(lp as *mut MEASUREITEMSTRUCT)).itemHeight = px(62) as u32;
            return 1;
        }
        WM_DRAWITEM if wp == 271 && lp != 0 => {
            let ptr = GetWindowLongPtrW(h, GWLP_USERDATA) as *const RefCell<SubCtx>;
            if !ptr.is_null() {
                if let Result::Ok(ctx) = (*ptr).try_borrow() {
                    draw_sub_row(&*(lp as *const DRAWITEMSTRUCT), &ctx);
                }
            }
            return 1;
        }
        _ => (),
    }
    if !matches!(m, WM_INITDIALOG | WM_COMMAND | WM_TIMECHANGE | WM_TIMER) {
        return 0;
    }
    if m == WM_INITDIALOG {
        SetWindowLongPtrW(h, GWLP_USERDATA, lp);
    }
    let ptr = GetWindowLongPtrW(h, GWLP_USERDATA) as *const RefCell<SubCtx>;
    if ptr.is_null() {
        return 0;
    }
    let Result::Ok(mut ctx) = (*ptr).try_borrow_mut() else {
        return 0;
    };
    let ui = Ui(h);
    if matches!(m, WM_INITDIALOG | WM_TIMECHANGE | WM_TIMER) {
        let now = crate::policy::now();
        KillTimer(h, 10);
        if let Some(wait) = ctx
            .library
            .entries
            .iter()
            .filter_map(|e| e.usage.next_change(now))
            .min()
        {
            SetTimer(h, 10, wait * 1000, None);
        }
        if m != WM_INITDIALOG {
            InvalidateRect(GetDlgItem(h, 271), null(), 0);
            return 1;
        }
    }
    if m == WM_INITDIALOG {
        frame(h, 770, 560);
        for (id, x, y, w, ht) in [
            (279, 452, 13, 138, 38),
            (280, 598, 13, 146, 38),
            (271, 26, 86, 718, 310),
            (281, 26, 86, 718, 310),
            (272, 38, 418, 404, 23),
            (273, 464, 409, 142, 41),
            (274, 614, 409, 130, 41),
            (275, 26, 496, 46, 42),
            (276, 78, 496, 46, 42),
            (277, 134, 496, 118, 42),
            (278, 260, 496, 112, 42),
            (IDCANCEL, 474, 496, 120, 42),
            (IDOK, 604, 496, 140, 42),
        ] {
            if id == 271 {
                let c = GetDlgItem(h, id);
                SendMessageW(c, WM_SETFONT, font(15, false) as usize, 0);
                SendMessageW(c, LB_SETITEMHEIGHT, 0, px(62) as isize);
                MoveWindow(c, px(x), px(y), px(x + w) - px(x), px(62) * 5, 0);
                super::apply_scrollbar_theme(c);
            } else if id == 272 {
                let c = GetDlgItem(h, id);
                SendMessageW(c, WM_SETFONT, font(15, false) as usize, 0);
                MoveWindow(c, px(x), px(y), px(x + w) - px(x), px(y + ht) - px(y), 0);
                SetWindowSubclass(c, Some(super::edit_focus_hook), 3, id as usize);
            } else {
                place(h, id, x, y, w, ht);
            }
        }
        ui.send(272, EM_SETLIMITTEXT, 64, 0);
        refill(ui, &ctx, None);
        return 1;
    }

    let id = (wp & 0xffff) as i32;
    let code = (wp >> 16) as u32;
    match (id, code) {
        (271, LBN_SELCHANGE) => sync_controls(ui, &ctx),
        (271, LBN_DBLCLK) => {
            if let Some(ix) = cur_sel(ui, ctx.library.entries.len()) {
                ctx.action = Outcome::Switch(ix);
                EndDialog(h, IDOK as isize);
            }
        }
        (273, 0) => {
            if let Some(ix) = cur_sel(ui, ctx.library.entries.len()) {
                let mut buf = [0u16; 96];
                let n = GetDlgItemTextW(h, 272, buf.as_mut_ptr(), 96);
                let name = String::from_utf16_lossy(&buf[..n as usize]);
                let mut next = ctx.library.clone();
                next.rename(ix, &name);
                if let Err(e) = save(&next) {
                    MessageBoxW(h, wide(e).as_ptr(), w!("Лето"), MB_ICONWARNING);
                } else {
                    ctx.library = next;
                    ctx.dirty_library = true;
                    refill(ui, &ctx, Some(ix));
                }
            }
        }
        (274, 0) => {
            if let Some(ix) = cur_sel(ui, ctx.library.entries.len()) {
                let mut next = ctx.library.clone();
                let new_ix = next.toggle_pin(ix);
                if let Err(e) = save(&next) {
                    MessageBoxW(h, wide(e).as_ptr(), w!("Лето"), MB_ICONWARNING);
                } else {
                    ctx.library = next;
                    ctx.dirty_library = true;
                    refill(ui, &ctx, new_ix);
                }
            }
        }
        (275 | 276, 0) => {
            if let Some(ix) = cur_sel(ui, ctx.library.entries.len()) {
                let mut next = ctx.library.clone();
                let new_ix = next.move_entry(ix, id == 275);
                if let Err(e) = save(&next) {
                    MessageBoxW(h, wide(e).as_ptr(), w!("Лето"), MB_ICONWARNING);
                } else {
                    ctx.library = next;
                    ctx.dirty_library = true;
                    refill(ui, &ctx, new_ix);
                }
            }
        }
        (277, 0) => {
            if let Some(ix) = cur_sel(ui, ctx.library.entries.len()) {
                let entry = ctx.library.entries[ix].clone();
                let (u, r) = (ctx.opts_update, ctx.opts_routes);
                drop(ctx);
                show_entry_details(h, &entry, u, r);
                return 1;
            }
        }
        (278, 0) => {
            if let Some(ix) = cur_sel(ui, ctx.library.entries.len()) {
                let title = ctx.library.entries[ix].title();
                let src = ctx.library.entries[ix].source.clone();
                let q = format!(
                    "Удалить подписку «{title}» из сохранённых?\n\nЭту запись можно будет добавить снова по ссылке или ключу."
                );
                if MessageBoxW(
                    h,
                    wide(&q).as_ptr(),
                    w!("Лето · Удаление подписки"),
                    MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2,
                ) == IDYES
                {
                    let mut next = ctx.library.clone();
                    next.remove(&src);
                    if let Err(e) = save(&next) {
                        MessageBoxW(h, wide(e).as_ptr(), w!("Лето"), MB_ICONWARNING);
                    } else {
                        if ctx.active_source.as_deref() == Some(src.as_str()) {
                            ctx.removed_active = true;
                            ctx.active_source = None;
                        }
                        ctx.library = next;
                        ctx.dirty_library = true;
                        refill(ui, &ctx, Some(ix.saturating_sub(1)));
                    }
                }
            }
        }
        (279, 0) => {
            ctx.action = Outcome::PasteAndLoad;
            EndDialog(h, IDOK as isize);
        }
        (280, 0) => {
            ctx.action = Outcome::UpdateAll;
            EndDialog(h, IDOK as isize);
        }
        (IDOK, 0) => {
            if let Some(ix) = cur_sel(ui, ctx.library.entries.len()) {
                ctx.action = Outcome::Switch(ix);
                EndDialog(h, IDOK as isize);
            }
        }
        (IDCANCEL, 0) => {
            EndDialog(h, IDCANCEL as isize);
        }
        _ => return 0,
    }
    1
}

impl Canvas {
    pub(super) unsafe fn subs_page(&self, h: HWND) {
        let ptr = GetWindowLongPtrW(h, GWLP_USERDATA) as *const RefCell<SubCtx>;
        let count = ptr
            .as_ref()
            .and_then(|c| c.try_borrow().ok())
            .map_or(0, |c| c.library.entries.len());
        self.text(
            &if count > 0 {
                format!("Подписки  ·  {count}")
            } else {
                "Подписки".into()
            },
            26,
            13,
            410,
            38,
            25,
            true,
            INK,
            0,
        );
        self.text(
            "Двойной щелчок или «Переключить» сразу меняет подписку (даже при активном VPN).",
            26,
            55,
            718,
            24,
            14,
            false,
            MUTED,
            0,
        );
        let f272 = GetFocus() == GetDlgItem(h, 272);
        self.shapes(|g| {
            rect(
                g,
                26,
                409,
                428,
                41,
                9,
                WHITE,
                Some(if f272 { GREEN } else { EDGE }),
            );
            line(g, 26, 474, 744, 474, EDGE, 1.);
        });
    }
}
