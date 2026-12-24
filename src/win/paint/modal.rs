//! Native modal layouts. All controls keep their normal dialog keyboard
//! semantics; only their rendering and placement are customized.
use super::*;
use windows_sys::Win32::UI::Controls::{
    DRAWITEMSTRUCT, EM_SETCUEBANNER, EM_SETLIMITTEXT, MEASUREITEMSTRUCT, ODS_SELECTED,
};
thread_local! { static PAGE:Cell<usize>=const{Cell::new(0)}; }
const TABS: [&[i32]; 7] = [
    &[211, 214, 234, 213, 215],
    &[216, 217, 218, 219],
    &[220, 221, 222, 223],
    &[224, 225, 226],
    &[227, 228, 229, 233],
    &[251, 252, 253, 254, 255, 256, 257, 258, 259, 249, 248, 250],
    &[231, 232],
];
const TITLES: [&str; 7] = [
    "Соединение",
    "Маршруты",
    "Windows",
    "Подписки",
    "Туннель",
    "Диагностика",
    "Мои сайты",
];
const CAPTIONS: [&str; 7] = [
    "Как отслеживать качество и переключать серверы",
    "Какой трафик может идти в обход VPN",
    "Внешний вид и быстрый запуск",
    "Обновление данных и совместимость с поставщиком",
    "Параметры сети для совместимых серверов",
    "Пинг по F5 · на автопроверку соединения не влияет",
    "Исключения для отдельных доменов",
];
fn hint(id: usize) -> &'static str {
    match id {
        211 => "Проверять только активный маршрут. ChatGPT не опрашивается.",
        213 => "Показывать состояние и сервер поверх остальных окон.",
        214 => "Сравнивать до шести узлов и менять маршрут без запроса.",
        234 => "Если сервер молчит, перейти на рабочий резерв.",
        233 => "Только для TUN. Без VPN сайты не откроются, пока Лето запущено.",
        215 => "Показывать приём и отправку, только пока открыто окно.",
        216 => "Например, для доступа к роутеру, принтеру или сетевому диску.",
        217 => "Все .ru, .рф, .su и списки MetaCubeX. Для отдельных адресов откройте «Мои сайты».",
        231 => "Эти адреса и их DNS-запросы пойдут в обход VPN. Сайты увидят ваш обычный IP.",
        218 => "Только для доверенного провайдера. Возможен выход вне VPN.",
        219 => "Сохранять на этом компьютере ответы DNS между запусками.",
        220 => "Затемнить список серверов и окна настроек.",
        221 => "Ctrl + Alt + L — подключиться или отключиться.",
        222 => "После входа в Windows. Успешный запуск свернёт окно в трей.",
        223 => "По сохранённой подписке. Для TUN Windows запросит разрешение.",
        224 => "Использовать интервал обновления, указанный поставщиком.",
        225 => "Отправлять совместимый User-Agent при загрузке подписки.",
        226 => "Свой ID для каждого поставщика. Может занять слот устройства.",
        227 => "Если сайты загружаются с перебоями, верните MTU 1500.",
        228 => "Пробовать более быстрое открытие TCP-соединений.",
        229 => "Объединять потоки. Включайте только с поддержкой сервера.",
        _ => "",
    }
}
pub(super) unsafe fn place(h: HWND, id: i32, x: i32, y: i32, w: i32, ht: i32) {
    let c = GetDlgItem(h, id);
    SendMessageW(c, WM_SETFONT, font(15, false) as usize, 0);
    MoveWindow(
        c,
        px(x),
        px(y),
        px(x + w) - px(x),
        if id == 203 {
            px(50) * 6
        } else {
            px(y + ht) - px(y)
        },
        0,
    );
    if !matches!(id, 203 | 208 | 212 | 232 | 250 | 259 | 271 | 272) {
        SetWindowSubclass(c, Some(draw_control), 1, id as usize);
    } else if matches!(id, 203 | 271) {
        super::apply_scrollbar_theme(c);
    } else {
        SetWindowSubclass(c, Some(super::edit_focus_hook), 3, id as usize);
    }
}
pub(crate) unsafe fn mode_changed(ui: Ui) {
    for id in [201, 202] {
        InvalidateRect(GetDlgItem(ui.0, id), null(), 0);
    }
    InvalidateRect(ui.0, null(), 0);
}
pub(crate) unsafe fn tab(ui: Ui, n: usize) {
    PAGE.set(n);
    for (i, ids) in TABS.iter().enumerate() {
        for &id in *ids {
            ui.show(id, i == n);
        }
    }
    ui.show(212, n == 0);
    RedrawWindow(
        ui.0,
        null(),
        null_mut(),
        RDW_INVALIDATE | RDW_ALLCHILDREN | RDW_ERASE,
    );
}
pub(crate) unsafe fn ping_changed(ui: Ui) {
    let via = IsDlgButtonChecked(ui.0, 251) == 1 || IsDlgButtonChecked(ui.0, 252) == 1;
    for id in 256..=259 {
        ui.enable(id, via)
    }
    InvalidateRect(ui.0, null(), 0);
    for id in 251..=259 {
        InvalidateRect(GetDlgItem(ui.0, id), null(), 0);
    }
}
pub(super) unsafe fn frame(h: HWND, width: i32, height: i32) {
    let attr = DARK.get() as i32;
    windows_sys::Win32::Graphics::Dwm::DwmSetWindowAttribute(
        h,
        20,
        (&attr as *const i32).cast(),
        4,
    );
    let mut r = RECT {
        right: px(width),
        bottom: px(height),
        ..Default::default()
    };
    AdjustWindowRectEx(
        &mut r,
        GetWindowLongW(h, GWL_STYLE) as u32,
        0,
        GetWindowLongW(h, GWL_EXSTYLE) as u32,
    );
    let mut pos = RECT::default();
    GetWindowRect(GetParent(h), &mut pos);
    let (w, ht) = (r.right - r.left, r.bottom - r.top);
    MoveWindow(
        h,
        (pos.right + pos.left - w) / 2,
        (pos.bottom + pos.top - ht) / 2,
        w,
        ht,
        0,
    );
}
pub(crate) unsafe fn init(ui: Ui, picker: bool) {
    let h = ui.0;
    frame(h, 770, if picker { 605 } else { 565 });
    if picker {
        for (id, x, y, w, ht) in [
            (201, 26, 74, 354, 42),
            (202, 390, 74, 354, 42),
            (208, 59, 171, 372, 22),
            (204, 456, 161, 122, 42),
            (205, 588, 161, 156, 42),
            (203, 26, 218, 718, 300),
            (209, 26, 218, 718, 300),
            (207, 523, 19, 221, 39),
            (206, 26, 542, 119, 42),
            (IDOK, 604, 542, 140, 42),
            (IDCANCEL, 474, 542, 120, 42),
        ] {
            place(h, id, x, y, w, ht);
        }
        ui.send(
            208,
            EM_SETCUEBANNER,
            1,
            w!("Поиск по названию программы или пути") as isize,
        );
        ui.send(208, EM_SETLIMITTEXT, 128, 0);
        ui.send(203, LB_SETITEMHEIGHT, 0, px(50) as isize);
    } else {
        for (index, group) in TABS.iter().enumerate() {
            let slot = [0, 2, 4, 5, 6, 1, 3][index];
            place(h, 241 + index as i32, 16, 83 + slot * 49, 170, 43);
            if index == 6 {
                place(h, 231, 230, 90, 512, 80);
                place(h, 232, 242, 230, 488, 173);
                continue;
            }
            if index == 5 {
                continue;
            }
            for (n, &id) in group.iter().enumerate() {
                let step = if index == 0 { 69 } else { 84 };
                place(h, id, 230, 90 + step * n as i32, 512, step - 4);
            }
        }
        for i in 0..5 {
            place(h, 251 + i, 230 + i * 104, 116, 96, 38);
        }
        for i in 0..3 {
            place(h, 256 + i, 230 + i * 174, 221, 164, 38);
        }
        place(h, 259, 243, 330, 483, 22);
        place(h, 249, 230, 368, 128, 35);
        place(h, 248, 366, 368, 135, 35);
        place(h, 250, 673, 437, 53, 22);
        place(h, 212, 437, 448, 61, 23);
        place(h, 230, 16, 503, 170, 42);
        place(h, IDOK, 604, 503, 140, 42);
        place(h, IDCANCEL, 474, 503, 120, 42);
        tab(ui, 0);
    }
}
unsafe fn app_row(d: &DRAWITEMSTRUCT) {
    if d.itemID == u32::MAX {
        return;
    }
    let n = SendMessageW(d.hwndItem, LB_GETTEXTLEN, d.itemID as usize, 0);
    if !(1..=32768).contains(&n) {
        return;
    }
    let mut buf = vec![0u16; n as usize + 1];
    let len = SendMessageW(
        d.hwndItem,
        LB_GETTEXT,
        d.itemID as usize,
        buf.as_mut_ptr() as isize,
    );
    if len < 0 {
        return;
    }
    let path = String::from_utf16_lossy(&buf[..len as usize]);
    let name = path.rsplit('\\').next().unwrap_or(&path);
    let b = d.rcItem;
    let state = SaveDC(d.hDC);
    SetViewportOrgEx(d.hDC, b.left, b.top, null_mut());
    let c = Canvas {
        graphics: Cell::new(null_mut()),
        dc: d.hDC,
        width: b.right - b.left,
        height: b.bottom - b.top,
    };
    let checked = d.itemState & ODS_SELECTED != 0;
    c.fill(0, 0, 718, 51, if checked { TINT } else { WHITE });
    c.shapes(|g| {
        rect(
            g,
            10,
            16,
            18,
            18,
            5,
            if checked { ACTION } else { WASH },
            Some(if checked { GREEN } else { SOFT }),
        );
        if checked {
            line(g, 14, 25, 18, 29, MILK, 1.8);
            line(g, 18, 29, 25, 21, MILK, 1.8);
        }
        line(g, 39, 49, 697, 49, RULE, 1.);
    });
    c.text(name, 42, 3, 643, 23, 15, true, INK, 0);
    c.text(&path, 42, 25, 644, 20, 13, false, MUTED, DT_PATH_ELLIPSIS);
    drop(c);
    RestoreDC(d.hDC, state);
}
pub(crate) unsafe fn message(h: HWND, m: u32, wp: usize, lp: isize) -> Option<isize> {
    match m {
        WM_PAINT => {
            draw(
                h,
                if GetDlgItem(h, 203).is_null() {
                    300
                } else {
                    301
                },
            );
            Some(1)
        }
        WM_ERASEBKGND => Some(1),
        WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => Some(edit(wp as _)),
        WM_DRAWITEM if wp == 203 && lp != 0 => {
            app_row(&*(lp as *const DRAWITEMSTRUCT));
            Some(1)
        }
        WM_MEASUREITEM if wp == 203 && lp != 0 => {
            (*(lp as *mut MEASUREITEMSTRUCT)).itemHeight = px(50) as u32;
            Some(1)
        }
        _ => None,
    }
}
impl Canvas {
    pub(super) unsafe fn modal(&self, h: HWND, id: usize) {
        let w = (self.width as f32 / SCALE.get()).round() as i32;
        let ht = (self.height as f32 / SCALE.get()).round() as i32;
        let tab = PAGE.get();
        if id == 300 {
            self.fill(0, 0, 202, 566, PANEL);
            self.text("Настройки", 29, 21, 164, 45, 24, true, MILK, 0);
            self.text(TITLES[tab], 230, 17, 505, 42, 25, true, INK, 0);
            self.text(CAPTIONS[tab], 230, 57, 515, 24, 15, false, MUTED, 0);
            self.shapes(|g| line(g, 230, 487, 742, 487, RULE, 1.));
            if tab == 0 {
                let f212 = GetFocus() == GetDlgItem(h, 212);
                self.shapes(|g| {
                    rect(
                        g,
                        425,
                        441,
                        84,
                        36,
                        9,
                        WHITE,
                        Some(if f212 { GREEN } else { EDGE }),
                    )
                });
                self.text("Интервал проверки", 230, 439, 191, 40, 15, true, INK, 0);
                self.text(
                    "секунд   ·   от 30 до 1800",
                    523,
                    440,
                    219,
                    38,
                    14,
                    false,
                    MUTED,
                    0,
                );
            }
            if tab == 6 {
                self.text("Ссылки или домены", 230, 177, 512, 25, 16, true, INK, 0);
                self.text(
                    "До 128 адресов. Разделяйте пробелами или переносами строк.",
                    230,
                    198,
                    512,
                    20,
                    14,
                    false,
                    MUTED,
                    0,
                );
                self.shapes(|g| {
                    rect(
                        g,
                        230,
                        220,
                        512,
                        194,
                        10,
                        WHITE,
                        Some(if GetFocus() == GetDlgItem(h, 232) {
                            GREEN
                        } else {
                            EDGE
                        }),
                    )
                });
                self.text("Сохраняется только домен. Правило действует для всех страниц этого домена. Чтобы исключить только эти сайты, выключите общий обход российских сайтов в «Маршрутах».",230,422,512,62,14,false,MUTED,DT_WORDBREAK);
            }
            if tab == 5 {
                let on = |id| IsDlgButtonChecked(h, id) == 1;
                let via = on(251) || on(252);
                let focused = GetFocus();
                let f259 = !focused.is_null() && focused == GetDlgItem(h, 259);
                let f250 = !focused.is_null() && focused == GetDlgItem(h, 250);
                self.text("Тип пинга", 230, 85, 512, 28, 16, true, INK, 0);
                let desc = if on(251) {
                    "GET · запрос к сайту через каждый профиль, включая путь до сайта."
                } else if on(252) {
                    "HEAD · только заголовки. Некоторые сайты не поддерживают HEAD."
                } else if on(253) {
                    "TCP · время открытия порта. Ответ не гарантирует работу VPN."
                } else if on(254) {
                    "ICMP · ответ узла. На некоторых серверах эхо-запросы отключены."
                } else {
                    "Авто · TCP, для Hysteria2 — ICMP или QUIC, как в версии 0.8."
                };
                self.text(desc, 230, 159, 512, 23, 14, false, MUTED, 0);
                self.text(
                    "Режим через прокси",
                    230,
                    190,
                    512,
                    27,
                    16,
                    true,
                    if via { INK } else { SOFT },
                    0,
                );
                let mode = if !via {
                    "Прямой пинг: до трёх попыток, в списке — медиана ответов."
                } else if on(256) {
                    "Лучший из двух ответов. Повторно используем TLS, если возможно."
                } else if on(257) {
                    "Лучший из двух ответов. Для каждого — новое соединение TLS."
                } else {
                    "Один ответ с учётом времени установки соединения."
                };
                self.text(mode, 230, 264, 512, 23, 14, false, MUTED, 0);
                self.text(
                    "Тестовый адрес HTTPS",
                    230,
                    294,
                    512,
                    25,
                    15,
                    true,
                    if via { INK } else { SOFT },
                    0,
                );
                self.shapes(|g| {
                    rect(
                        g,
                        230,
                        322,
                        512,
                        38,
                        9,
                        WHITE,
                        Some(if f259 { GREEN } else { EDGE }),
                    );
                    line(g, 230, 416, 742, 416, RULE, 1.);
                    rect(
                        g,
                        660,
                        429,
                        82,
                        38,
                        9,
                        WHITE,
                        Some(if f250 { GREEN } else { EDGE }),
                    );
                });
                self.text(
                    "Маршрутов одновременно",
                    230,
                    429,
                    238,
                    39,
                    16,
                    true,
                    INK,
                    0,
                );
                self.text("от 1 до 12", 470, 429, 173, 39, 14, false, MUTED, DT_RIGHT);
            }
            if tab == 3 {
                self.text(
                    "ID создаётся случайно. Серийные номера компьютера не используются.",
                    230,
                    359,
                    505,
                    49,
                    14,
                    false,
                    MUTED,
                    DT_WORDBREAK,
                );
            }
            return;
        }
        if id == 301 {
            self.text("Приложения", 26, 15, 480, 45, 26, true, INK, 0);
            let mode = if IsDlgButtonChecked(h, 202) == 1 {
                "Остальные программы пойдут через VPN."
            } else {
                "Остальные программы пойдут напрямую."
            };
            self.text(
                &format!("{mode} Для TUN нужны права администратора."),
                26,
                122,
                718,
                28,
                14,
                false,
                MUTED,
                0,
            );
            let f208 = GetFocus() == GetDlgItem(h, 208);
            self.shapes(|g| {
                rect(
                    g,
                    26,
                    161,
                    419,
                    41,
                    9,
                    WHITE,
                    Some(if f208 { GREEN } else { EDGE }),
                );
                let p = pen(if f208 { GREEN } else { MUTED }, 1.65);
                GdipDrawEllipseI(g, p, 38, 174, 12, 12);
                GdipDrawLineI(g, p, 48, 184, 53, 189);
                GdipDeletePen(p);
                line(g, 26, 528, 744, 528, EDGE, 1.);
            });
            self.text(
                "Общий DNS остаётся в туннеле.",
                157,
                542,
                308,
                42,
                14,
                false,
                MUTED,
                0,
            );
            return;
        }
        let mut buf = [0u16; 300];
        let n = GetWindowTextW(h, buf.as_mut_ptr(), 300);
        let s = String::from_utf16_lossy(&buf[..n as usize]);
        let focus = GetFocus() == h;
        let hot = HOT.get() == h && IsWindowEnabled(h) != 0;
        let checked = matches!(id, 201 | 202 | 211..=229 | 231 | 233 | 234 | 251..=258)
            && SendMessageW(h, BM_GETCHECK, 0, 0) == 1;
        match id {
            230 => {
                self.fill(0, 0, w + 2, ht + 2, PANEL);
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
                self.text(
                    &s,
                    14,
                    0,
                    w - 18,
                    ht,
                    14,
                    true,
                    if hot || focus { MINT } else { MILK },
                    0,
                );
            }
            241..=247 => {
                self.fill(0, 0, w + 2, ht + 2, PANEL);
                let active = id == tab + 241;
                if active {
                    self.shapes(|g| {
                        rect(
                            g,
                            0,
                            0,
                            w - 1,
                            ht - 1,
                            9,
                            PANEL_ACTIVE,
                            focus.then_some(MINT),
                        );
                    });
                } else if hot {
                    self.shapes(|g| rect(g, 0, 0, w - 1, ht - 1, 9, PANEL_2, None));
                } else if focus {
                    self.shapes(|g| rect(g, 0, 0, w - 1, ht - 1, 9, PANEL, Some(PANEL_LINE)));
                }
                self.text(
                    &s,
                    16,
                    0,
                    w - 20,
                    ht,
                    15,
                    true,
                    if active {
                        MINT
                    } else if hot || focus {
                        MILK
                    } else {
                        SUBTLE
                    },
                    0,
                );
            }
            211..=229 | 231 | 233 | 234 => {
                self.text(
                    &s,
                    0,
                    4,
                    w - 68,
                    28,
                    17,
                    true,
                    if hot || focus { GREEN } else { INK },
                    0,
                );
                let note = if id == 222 {
                    super::super::options::startup_hint(checked)
                } else {
                    hint(id)
                };
                self.text(note, 0, 32, w - 56, 40, 14, false, MUTED, DT_WORDBREAK);
                self.shapes(|g| {
                    let fill = if checked {
                        ACTION
                    } else if DARK.get() {
                        0x475569
                    } else {
                        0xcbd5e1
                    };
                    rect(g, w - 48, 24, 44, 25, 12, fill, focus.then_some(GREEN));
                    rect(
                        g,
                        w - if checked { 26 } else { 45 },
                        27,
                        19,
                        19,
                        9,
                        MILK,
                        None,
                    );
                    line(g, 0, ht - 1, w, ht - 1, RULE, 1.);
                });
            }
            207 => self.text(&s, 0, 0, w, ht, 15, true, GREEN, DT_RIGHT),
            209 | 281 => self.text(&s, 0, 0, w, ht, 17, true, MUTED, DT_CENTER),
            _ => {
                let primary = id == IDOK as usize;
                let checked = checked && IsWindowEnabled(h) != 0;
                self.shapes(|g| {
                    rect(
                        g,
                        0,
                        0,
                        w - 1,
                        ht - 1,
                        10,
                        if primary {
                            if IsWindowEnabled(h) == 0 {
                                WASH
                            } else if hot {
                                ACTION_HOT
                            } else {
                                ACTION
                            }
                        } else if checked || hot {
                            TINT
                        } else {
                            WHITE
                        },
                        if focus || checked {
                            Some(GREEN)
                        } else if primary {
                            None
                        } else {
                            Some(EDGE)
                        },
                    )
                });
                let fg = if IsWindowEnabled(h) == 0 {
                    SOFT
                } else if primary {
                    WHITE
                } else if id == 278 && hot {
                    ERROR
                } else if checked || hot {
                    GREEN
                } else {
                    INK
                };
                if matches!(id, 275 | 276) {
                    let (x, y) = (w / 2, ht / 2);
                    let tip = if id == 275 { y - 6 } else { y + 6 };
                    self.shapes(|g| {
                        line(g, x, y - 6, x, y + 6, fg, 1.7);
                        line(g, x - 5, (tip + y) / 2 + (y - tip) / 3, x, tip, fg, 1.7);
                        line(g, x + 5, (tip + y) / 2 + (y - tip) / 3, x, tip, fg, 1.7);
                    });
                    return;
                }
                self.text(&s, 0, 0, w, ht, 15, true, fg, DT_CENTER);
            }
        }
    }
}
