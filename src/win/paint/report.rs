use super::modal::{frame, place};
use super::*;
struct Sheet {
    row: Option<Row>,
    help: Cell<bool>,
}
pub(crate) fn show(ui: Ui, row: Option<&Row>, help: bool) {
    // All displayed values are a point-in-time snapshot. A modal may dispatch
    // notifications; there must be no pointer to the mutable server table.
    let data = Sheet {
        row: row.cloned(),
        help: Cell::new(help),
    };
    unsafe {
        DialogBoxParamW(
            GetModuleHandleW(null()),
            260usize as _,
            ui.0,
            Some(window),
            (&data as *const Sheet) as isize,
        );
    }
}
unsafe extern "system" fn window(h: HWND, msg: u32, wp: usize, lp: isize) -> isize {
    let ui = Ui(h);
    if msg == WM_INITDIALOG {
        SetWindowLongPtrW(h, GWLP_USERDATA, lp);
        frame(h, 660, 508);
        place(h, 261, 28, 446, 170, 41);
        place(h, IDOK, 504, 446, 128, 41);
        let data = &*(lp as *const Sheet);
        ui.show(261, data.row.is_some());
        if data.help.get() {
            ui.set(261, "К результатам");
        }
        return 1;
    }
    match msg {
        WM_PAINT => draw(h, 302),
        WM_ERASEBKGND => return 1,
        WM_CLOSE => {
            EndDialog(h, 0);
        }
        WM_COMMAND => match (wp & 0xffff) as i32 {
            IDOK | IDCANCEL => {
                EndDialog(h, 0);
            }
            261 => {
                let p = GetWindowLongPtrW(h, GWLP_USERDATA) as *const Sheet;
                if let Some(data) = p.as_ref() {
                    let info = !data.help.get();
                    data.help.set(info);
                    ui.set(
                        261,
                        if info {
                            "К результатам"
                        } else {
                            "О тестах"
                        },
                    );
                    InvalidateRect(h, null(), 0);
                }
            }
            _ => return 0,
        },
        _ => return 0,
    };
    1
}
fn age(t: Instant) -> String {
    match t.elapsed().as_secs() {
        0..=4 => "сейчас".into(),
        n @ 5..=59 => format!("{n} с назад"),
        n @ 60..=3599 => format!("{} мин назад", n / 60),
        n => format!("{} ч назад", n / 3600),
    }
}
fn reason(i: usize, answer: Outcome) -> &'static str {
    match (i, answer) {
        (checks::CHAT, Outcome::Idle) => "Запустите «Проверить ChatGPT» или «Тест сервера».",
        (1, Outcome::Idle) => "Резерв для Mozilla. Проверка задержки могла завершиться раньше.",
        (_, Outcome::Idle) => "Запустите «Задержка» или «Тест сервера».",
        (checks::CHAT, Outcome::Timeout) => "За 5 секунд не получен ответ сайта.",
        (_, Outcome::Timeout) => "За 2,5 секунды не получен ответ сайта.",
        (checks::CHAT, Outcome::Ok(_)) => "Сайт ответил. Вход и работа модели не проверялись.",
        (_, Outcome::Ok(_)) => "Сайт вернул ожидаемый ответ HTTPS.",
        _ => answer.explanation(),
    }
}
impl Canvas {
    pub(super) unsafe fn report(&self, h: HWND) {
        let p = GetWindowLongPtrW(h, GWLP_USERDATA) as *const Sheet;
        let Some(data) = p.as_ref() else {
            return;
        };
        self.shapes(|g| line(g, 28, 426, 632, 426, EDGE, 1.));
        if let Some(row) = data.row.as_ref().filter(|_| !data.help.get()) {
            self.text(row.country.name, 28, 14, 385, 42, 26, true, INK, 0);
            let addr_line = match row.ip {
                Some(ip) if !row.endpoint.starts_with(&ip.to_string()) => {
                    format!("{}   ·   {}   ·   {}", row.name, row.protocol, ip)
                }
                _ => format!("{}   ·   {}   ·   {}", row.name, row.protocol, row.endpoint),
            };
            self.text(&addr_line, 28, 56, 368, 24, 14, false, MUTED, 0);
            let method = match row.delay {
                Delay::Ms(_) | Delay::Tcp(_) | Delay::Quic(_) | Delay::Via(_) => row.delay.method(),
                Delay::Refused => "TCP",
                _ => "До сервера",
            };
            let ping_shade = match row.delay {
                Delay::Via(v) => rows::state_color(v.best()),
                Delay::Ms(n) | Delay::Tcp(n) | Delay::Quic(n) => {
                    if row.ping.lost > 0 || row.ping.jitter >= 60 || n > 180 {
                        AMBER
                    } else {
                        GREEN
                    }
                }
                Delay::Refused => ERROR,
                Delay::Failed => AMBER,
                _ => MUTED,
            };
            self.text(
                &format!("{method}   {}", row.delay.text()),
                407,
                15,
                225,
                30,
                16,
                true,
                ping_shade,
                DT_RIGHT,
            );
            let mut ping_meta = match row.delay {
                Delay::Via(v) => v.detail(),
                Delay::NoRoute => "Нет прямого IPv4. Выберите GET.".into(),
                _ => row.ping.detail(),
            };
            if let Some(t) = row.ping_at {
                if !ping_meta.is_empty() {
                    ping_meta.push_str(" · ");
                }
                ping_meta.push_str(&age(t));
            }
            if !ping_meta.is_empty() {
                self.text(&ping_meta, 400, 55, 232, 22, 13, false, MUTED, DT_RIGHT);
            }
            for (i, site) in checks::SITES.iter().enumerate() {
                let y = 96 + i as i32 * 107;
                let v = row.sites[i];
                let stamp = row.site_age[i].map(age).unwrap_or_default();
                let shade = rows::state_color(v);
                self.shapes(|g| {
                    rect(g, 27, y, 604, 94, 12, WASH, None);
                    rect(g, 44, y + 19, 8, 8, 4, shade, None);
                });
                self.text(site.name, 63, y + 7, 200, 30, 17, true, INK, 0);
                self.text(&v.label(), 418, y + 7, 196, 30, 16, true, shade, DT_RIGHT);
                self.text(
                    &format!("https://{}{}", site.host, site.path),
                    44,
                    y + 35,
                    425,
                    22,
                    14,
                    false,
                    MUTED,
                    0,
                );
                self.text(&stamp, 465, y + 35, 149, 22, 13, false, MUTED, DT_RIGHT);
                self.text(reason(i, v), 44, y + 60, 560, 25, 14, false, INK, 0);
            }
        } else {
            self.text("Как читать результаты", 28, 13, 604, 45, 26, true, INK, 0);
            for (i,(title,desc)) in [
                ("Задержка · меньше лучше","Время до ответа Mozilla или Cloudflare через VPN. От 500 мс — янтарный цвет, от 800 мс — красный. Ошибка связи показана отдельно."),
                ("Скорость · больше лучше","Выберите сервер и нажмите «Скорость». Загрузка до 10 МБ с Cloudflare через этот сервер. «—» означает, что измерения ещё нет."),
                ("ChatGPT","Проверяется доступ к chatgpt.com. Время генерации ответа моделью сюда не входит."),
                ("Диагностика · пинг","Правый клик по серверу → Диагностика. F5 проверяет все серверы. GET и HEAD идут через профиль, TCP и ICMP проверяют сам узел.")
            ].into_iter().enumerate() {
                let y=65+i as i32*88;
                self.text(title,28,y,604,28,17,true,GREEN,0);
                self.text(desc,28,y+30,604,53,15,false,INK,DT_WORDBREAK);
            }
        }
    }
}
