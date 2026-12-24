use super::*;

pub(super) unsafe fn menu(m: HMENU, s: &State, host: Option<&str>) {
    let busy = s.pending.is_some() || s.prefs_error;
    let flags = MF_STRING | if busy { MF_GRAYED } else { 0 };
    let label = |text: &str| {
        AppendMenuW(m, MF_STRING | MF_GRAYED, 0, wide(text).as_ptr());
    };
    if let Some(host) = host {
        label(&format!("Текущий сайт: {host}"));
        if s.opts.ru
            && [".ru", ".su", ".xn--p1ai"]
                .iter()
                .any(|v| host.ends_with(v))
        {
            label("Домен входит в общие правила обхода RU");
        }
        if s.opts.direct_hosts.iter().any(|v| v == host) {
            label("✓ Сайт добавлен в исключения");
            if !s.opts.personal {
                label("«Мои сайты напрямую» отключено");
            }
            AppendMenuW(m, flags, 8, w!("− Убрать сайт из обхода VPN"));
        } else {
            AppendMenuW(m, flags, 7, w!("＋ Добавить сайт в обход VPN"));
        }
    } else {
        label("Не удалось определить текущий сайт");
    }
    if s.prefs_error {
        label("Не удалось прочитать настройки");
    }
    AppendMenuW(m, flags, 9, w!("Управление сайтами"));
}

// This modal loop handles paint and close while the existing asynchronous
// tunnel check runs. No new settings have been committed at this point.
struct Probe {
    gate: Gateway,
    batch: Option<checks::Batch>,
}
unsafe extern "system" fn progress(h: HWND, msg: u32, wp: usize, lp: isize) -> isize {
    match msg {
        WM_INITDIALOG => {
            SetWindowLongPtrW(h, GWLP_USERDATA, lp);
            let probe = &mut *(lp as *mut Probe);
            probe.batch = Some(checks::Batch::connected(
                vec![(0, 0)],
                probe.gate.clone(),
                Plan::Fast,
                Wake::window(h, WEB_READY),
                true,
            ));
            if SetTimer(h, 1, 18000, None) == 0 {
                EndDialog(h, 0);
            }
        }
        WEB_READY => {
            let ptr = GetWindowLongPtrW(h, GWLP_USERDATA) as *const Probe;
            if ptr.is_null() {
                return 0;
            }
            let Some(batch) = &(*ptr).batch else {
                return 0;
            };
            for msg in batch.inbox.drain() {
                let success = match msg {
                    checks::Notice::Result { report, .. } => checks::rank(report).is_some(),
                    checks::Notice::Error(_) | checks::Notice::Finished => false,
                    _ => continue,
                };
                EndDialog(h, success as isize);
                break;
            }
        }
        WM_TIMER | WM_CLOSE => {
            EndDialog(h, 0);
        }
        WM_COMMAND if wp as i32 == IDCANCEL => {
            EndDialog(h, 0);
        }
        _ => return 0,
    }
    1
}
fn checked(ui: Ui, gate: &Gateway) -> bool {
    let mut probe = Probe {
        gate: gate.clone(),
        batch: None,
    };
    unsafe {
        DialogBoxParamW(
            GetModuleHandleW(null()),
            310usize as _,
            ui.0,
            Some(progress),
            (&mut probe as *mut Probe) as isize,
        ) == 1
    }
}

impl Ui {
    fn site_prompt(self, text: &str, flags: u32) -> i32 {
        unsafe {
            MessageBoxW(
                self.0,
                wide(text).as_ptr(),
                w!("Лето · Мои сайты"),
                flags | MB_SETFOREGROUND,
            )
        }
    }
    pub(super) fn change_site(self, s: &mut State, host: &str, remove: bool) {
        if s.prefs_error || s.pending.is_some() {
            return;
        }
        let enable = if !remove && !s.opts.personal {
            match self.site_prompt("Включить «Мои сайты напрямую»? Напрямую пойдут все ранее сохранённые сайты.\n\n«Нет» сохранит домен без включения обхода.",MB_YESNOCANCEL|MB_DEFBUTTON2|MB_ICONQUESTION) {
                IDYES => true,
                IDNO => false,
                _ => return,
            }
        } else {
            false
        };
        match s.opts.edit_host(host, remove, enable) {
            Ok(next) => {
                let note = if remove {
                    "Сайт удалён из личных исключений."
                } else if next.personal {
                    "Сайт добавлен в исключения."
                } else {
                    "Сайт сохранён. Личный обход отключён."
                };
                self.apply_sites(s, next, note);
            }
            Err(e) => {
                self.site_prompt(e, MB_ICONWARNING);
            }
        }
    }
    pub(super) fn apply_sites(self, s: &mut State, next: Settings, note: &str) {
        let live = s.engine.is_some() && (next.personal || s.opts.personal);
        let result = if live {
            let text = if s.opts.auto && !s.candidates.is_empty() {
                "Применить изменения и переподключиться? VPN ненадолго отключится. Текущий сервер будет закреплён до следующего ручного подключения. Настройка автовыбора сохранится."
            } else {
                "Применить изменения и переподключиться к тому же серверу? На время смены правил VPN будет отключён."
            };
            if self.site_prompt(text, MB_YESNO | MB_DEFBUTTON2 | MB_ICONQUESTION) != IDYES {
                return;
            }
            self.reconnect_sites(s, &next)
        } else {
            options::save_sites(&s.opts, &next)
        };
        match result {
            Ok(()) => {
                s.opts = next;
                self.message(note);
                self.notify(s, "Лето · Мои сайты", note);
            }
            Err(e) => {
                self.site_prompt(e, MB_ICONWARNING);
            }
        }
        self.tray_refresh(s);
    }

    fn reconnect_sites(self, s: &mut State, next: &Settings) -> Res<()> {
        const UNKNOWN: &str = "Не удалось подтвердить текущий сервер. Настройки не изменены.";
        let runner = s.runner.clone().ok_or(UNKNOWN)?;
        let selected = s.selected.ok_or(UNKNOWN)?;
        let candidates = s.candidates.clone();
        let automatic = s.opts.auto && !candidates.is_empty();
        let active = if automatic {
            match s
                .api
                .as_ref()
                .and_then(telemetry::Api::active)
                .ok_or(UNKNOWN)?
            {
                0 => selected,
                n => *candidates.get(n - 1).ok_or(UNKNOWN)?,
            }
        } else {
            s.actual.unwrap_or(selected)
        };
        next.validate()?;
        options::read_settings()?;
        let old = s.opts.clone();
        let start =
            |state: &mut State, opts: &Settings, primary: usize, ids: &[usize]| -> Res<()> {
                let (mut engine, gate, api) =
                    self.open_route(state, &runner, primary, ids, opts)?;
                if !checked(self, &gate) || !engine.alive() {
                    return Err("Не удалось проверить подключение с новыми правилами.");
                }
                state.engine = Some(engine);
                state.gateway = Some(gate);
                state.api = api;
                state.actual = Some(primary);
                state.candidates = ids.to_vec();
                state.retry_solo = false;
                state.uptime = Some(Instant::now());
                state.status = Status::Online;
                self.visible_clock(state);
                self.schedule(state, false);
                self.show_list(state);
                self.refresh(state);
                Ok(())
            };
        // Do not call connect(): it may choose new reserves, retry a different
        // route, or write a new selection to Source. Keep the saved choice intact.
        self.pause(s);
        let keep = if automatic {
            &[][..]
        } else {
            candidates.as_slice()
        };
        let result = start(s, next, active, keep).and_then(|_| options::save_sites(&old, next));
        if result.is_err() {
            self.pause(s);
            if start(
                s,
                &old,
                if automatic { selected } else { active },
                &candidates,
            )
            .is_err()
            {
                self.refresh(s);
                if s.recovery.lock.is_some() {
                    return Err("Прежние настройки сохранены. Восстановить соединение не удалось. Интернет заблокирован до подключения или нажатия «Отключить».");
                }
                return Err("Прежние настройки сохранены. Восстановить соединение не удалось, VPN отключён.");
            }
            if automatic {
                s.actual = None;
                self.query_active(s);
            }
            return Err("Изменения отменены. Восстановлены прежние настройки и подключение.");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_menu_never_offers_blind_edits() {
        let mut s = State::default();
        for i in 0..1000 {
            let (host, action) = match i % 3 {
                0 => (None, 0),
                1 => (Some("vverh-app.er.ru"), 8),
                _ => (Some("new.example.org"), 7),
            };
            s.opts.ru = i % 2 == 0;
            unsafe {
                let m = CreatePopupMenu();
                assert!(!m.is_null());
                menu(m, &s, host);
                let ids: Vec<_> = (0..GetMenuItemCount(m))
                    .map(|k| GetMenuItemID(m, k))
                    .collect();
                assert_eq!(ids.contains(&7), action == 7);
                assert_eq!(ids.contains(&8), action == 8);
                assert!(ids.contains(&9));
                assert_ne!(DestroyMenu(m), 0);
            }
        }
    }
}
