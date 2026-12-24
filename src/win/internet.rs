use super::*;
use crate::health::Action;
use checks::{speed::Speed, Notice, SITES};
impl Ui {
    pub(super) fn details(self, s: &State) {
        let Some(row) = s.actual.or(s.selected).and_then(|i| s.rows.get(i)) else {
            return;
        };
        paint::report::show(self, Some(row), false);
    }
    pub(super) fn context_details(self, s: &mut State, lp: isize) {
        let id = if lp == -1 {
            s.preview.or(s.actual).or(s.selected)
        } else {
            let mut p = POINT {
                x: lp as i16 as i32,
                y: (lp >> 16) as i16 as i32,
            };
            unsafe {
                windows_sys::Win32::Graphics::Gdi::ScreenToClient(GetDlgItem(self.0, 106), &mut p);
            }
            let pos = (p.y as isize) << 16 | (p.x as isize & 0xffff);
            let hit = self.send(106, LB_ITEMFROMPOINT, 0, pos);
            if hit >> 16 != 0 {
                return;
            }
            let mut bounds = RECT::default();
            self.send(
                106,
                LB_GETITEMRECT,
                hit as usize,
                (&mut bounds as *mut RECT) as isize,
            );
            if p.y < bounds.top || p.y >= bounds.bottom {
                return;
            }
            let idx = s.ids.get(hit as usize).copied();
            if let Some(target) = idx {
                self.send(106, LB_SETCURSEL, hit as usize, 0);
                if s.engine.is_some() {
                    s.preview = Some(target).filter(|v| Some(*v) != s.actual.or(s.selected));
                } else {
                    s.selected = Some(target);
                }
                self.summary_refresh(s);
            }
            idx
        };
        let Some(target) = id else {
            return;
        };
        let Some(row) = s.rows.get(target).cloned() else {
            return;
        };
        let live = s.engine.is_some();
        let is_current_live = live && s.actual.or(s.selected) == Some(target);
        let can_test = s.runner.is_some()
            && s.pending.is_none()
            && s.qr.is_none()
            && s.checks.is_none()
            && s.chat.is_none()
            && s.pings.is_none();
        unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return;
            }
            let connect_label = if is_current_live {
                format!("Отключить «{}»", row.name.replace('&', "&&"))
            } else if live {
                format!("Переключиться на «{}»", row.name.replace('&', "&&"))
            } else {
                format!("Подключить «{}»", row.name.replace('&', "&&"))
            };
            let conn_flags = if s.runner.is_some() && s.pending.is_none() {
                MF_STRING
            } else {
                MF_STRING | MF_GRAYED
            };
            AppendMenuW(menu, conn_flags, 1, wide(&connect_label).as_ptr());
            let flags = if can_test {
                MF_STRING
            } else {
                MF_STRING | MF_GRAYED
            };
            AppendMenuW(menu, flags, 9, w!("Измерить скорость · до 10 МБ"));
            let diag = CreatePopupMenu();
            if !diag.is_null() {
                AppendMenuW(diag, MF_STRING, 5, w!("Результаты проверок…"));
                AppendMenuW(diag, MF_STRING, 10, w!("Настройки пинга…"));
                AppendMenuW(diag, flags, 11, w!("Пинг всех серверов    F5"));
                AppendMenuW(
                    diag,
                    flags,
                    2,
                    wide(&format!(
                        "Пинг этого сервера · {}",
                        s.opts.ping.method.label()
                    ))
                    .as_ptr(),
                );
                AppendMenuW(menu, MF_POPUP, diag as usize, w!("Диагностика"));
            }
            AppendMenuW(
                menu,
                if can_test {
                    MF_STRING
                } else {
                    MF_STRING | MF_GRAYED
                },
                3,
                w!("Тест сервера (Mozilla · Cloudflare · ChatGPT)"),
            );
            AppendMenuW(
                menu,
                MF_STRING,
                4,
                if row.favorite {
                    w!("Убрать из избранного")
                } else {
                    w!("В избранное")
                },
            );

            AppendMenuW(menu, MF_SEPARATOR, 0, null());
            let copy_ep = format!("Копировать адрес ({})", row.endpoint);
            AppendMenuW(menu, MF_STRING, 6, wide(&copy_ep).as_ptr());
            AppendMenuW(menu, MF_STRING, 7, w!("Копировать профиль (JSON)"));
            if !live && row.country.index >= 0 {
                let hide_c = format!("Скрыть страну «{}»", row.country.name);
                AppendMenuW(menu, MF_STRING, 8, wide(&hide_c).as_ptr());
            }

            let (x, y) = if lp == -1 {
                let mut r = RECT::default();
                GetWindowRect(GetDlgItem(self.0, 106), &mut r);
                (r.left + 32, r.top + 32)
            } else {
                (lp as i16 as i32, (lp >> 16) as i16 as i32)
            };
            let cmd = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY,
                x,
                y,
                0,
                self.0,
                null(),
            );
            DestroyMenu(menu);
            match cmd {
                1 => {
                    if is_current_live {
                        self.toggle(s);
                    } else if live {
                        self.switch_prompt(s, target);
                    } else {
                        s.selected = Some(target);
                        self.connect_again(s);
                    }
                }
                9 if can_test => self.speed(s, target),
                10 => self.edit_options(s, false, 5),
                11 if can_test => self.ping_start(s),
                2 => self.ping_subset(s, Some(vec![target])),
                3 if can_test => {
                    if live && !is_current_live {
                        self.start_single_check(s, target, Plan::Full);
                    } else {
                        if !live {
                            s.selected = Some(target);
                        }
                        self.start_check(s, Plan::Full, false, false, false, false);
                    }
                }
                4 => {
                    if let Some(r) = s.rows.get_mut(target) {
                        r.favorite = !r.favorite;
                        self.changed(s);
                        self.show_list(s);
                    }
                }
                5 => paint::report::show(self, s.rows.get(target), false),
                6 => {
                    if import::copy_text(self.0, &row.endpoint) {
                        self.message(&format!("Скопировано: {}", row.endpoint));
                    }
                }
                7 => {
                    if let Some(item) = s.items.get(target) {
                        if let Ok(pretty) = serde_json::to_string_pretty(&item.out) {
                            if import::copy_text(self.0, &pretty) {
                                self.message("JSON-профиль сервера скопирован в буфер обмена.");
                            }
                        }
                    }
                }
                8 if !live && row.country.index >= 0 => {
                    let cname = row.country.name.to_owned();
                    if !s.excluded.contains(&cname) {
                        self.stop_chat(s);
                        self.web_cancel(s);
                        self.ping_stop(s);
                        s.excluded.push(cname.clone());
                        if let Some(e) = &mut s.entry {
                            e.excluded = s.excluded.clone();
                            for r in s.rows.iter().chain(s.hidden.iter().map(|(_, r)| r)) {
                                if r.country.name == cname {
                                    e.excluded_nodes.insert(r.id.clone(), cname.clone());
                                }
                            }
                        }
                        self.partition(s);
                        self.show_list(s);
                        self.reveal(s);
                        self.changed(s);
                        self.flush(s);
                        self.message(&format!("Страна «{cname}» скрыта из списка и проверок."));
                    }
                }
                _ => (),
            }
        }
    }
    pub(super) fn speed(self, s: &mut State, target: usize) {
        if s.checks.is_some()
            || s.pings.is_some()
            || s.chat.is_some()
            || s.pending.is_some()
            || s.qr.is_some()
        {
            return;
        }
        self.start_single_check(s, target, Plan::Speed);
    }
    fn start_single_check(self, s: &mut State, target: usize, plan: Plan) {
        let Some(runner) = s.runner.clone() else {
            return;
        };
        let ids = vec![target];
        let wake = Wake::window(self.0, WEB_READY);
        self.end_measure(s, false);
        s.web_groups = routes::groups(&s.rows, ids.iter().copied());
        let batch = routes::launch(s, runner, &s.web_groups, plan.clone(), wake);
        let r = &mut s.rows[target];
        for (k, v) in plan.pending().into_iter().enumerate() {
            if v == Outcome::Pending {
                r.sites[k] = v;
                r.site_age[k] = None;
            }
        }
        if plan == Plan::Speed {
            r.speed = Speed::Pending;
        } else {
            r.checked_at = None;
        }
        s.check_scope = ids;
        s.choose_after = false;
        s.checks = Some(batch);
        s.background = false;
        s.comparing = false;
        if plan == Plan::Speed {
            self.set(120, &format!("Загрузка до 40 МБ с Cloudflare · {}", r.name));
        } else {
            self.set(120, &format!("Проверяю «{}» по 3 сайтам…", r.name));
        }
        self.repaint_list(s);
        self.refresh(s);
    }
    pub(super) fn best(self, s: &mut State) {
        if s.chat.is_some() || s.checks.is_some() || s.ids.is_empty() {
            return;
        }
        if matches!(s.sort, Sort::Speed(_)) {
            return self.pick_best(s);
        }
        let plan = if let Sort::Site(i, _) = s.sort {
            Plan::Only(i)
        } else {
            Plan::Fast
        };
        if s.ids.iter().any(|&i| stale(&s.rows[i], &plan)) {
            self.start_check(s, plan, true, true, false, false)
        } else {
            self.pick_best(s)
        }
    }
    pub(super) fn pick_best(self, s: &mut State) {
        let speed = matches!(s.sort, Sort::Speed(_));
        let Some(id) = servers::best(&s.rows, &s.ids, s.sort) else {
            return self.message(if speed {
                "Выберите сервер и нажмите «Скорость»."
            } else {
                "Нет успешных ответов. Нажмите на карточку сервера для деталей."
            });
        };
        if s.engine.is_some() {
            if Some(id) == s.actual.or(s.selected) {
                self.set(120, "Уже подключён лучший из проверенных серверов.");
            } else {
                self.switch_prompt(s, id);
            }
            return;
        }
        s.selected = Some(id);
        let desc = if speed {
            s.rows[id].speed.label()
        } else if let Sort::Site(i, _) = s.sort {
            format!("{} · {}", SITES[i].name, s.rows[id].sites[i].label())
        } else {
            s.sort = Sort::Best;
            let (i, ms) = checks::rank(s.rows[id].sites).unwrap_or_default();
            format!("{} · {ms} мс", SITES[i as usize].name)
        };
        self.show_list(s);
        self.reveal(s);
        self.changed(s);
        self.message(&format!("Лучший ответ: {desc}. Нажмите «Подключить»."));
    }
    pub(super) fn switch_prompt(self, s: &mut State, id: usize) {
        let Some(row) = s.rows.get(id) else {
            return;
        };
        let msg = format!("Подключиться к «{}» ({})?\n\nПри смене сервера соединение прервётся на несколько секунд.",row.name,row.country.name);
        if unsafe {
            MessageBoxW(
                self.0,
                wide(&msg).as_ptr(),
                w!("Лето · Смена сервера"),
                MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2,
            )
        } == IDYES
        {
            self.pause(s);
            s.selected = Some(id);
            self.show_list(s);
            self.reveal(s);
            self.connect_again(s);
        }
    }
    pub(super) fn start_check(
        self,
        s: &mut State,
        plan: Plan,
        all: bool,
        choose: bool,
        background: bool,
        starting: bool,
    ) {
        if s.checks.is_some() || s.pending.is_some() || s.rows.is_empty() {
            return;
        }
        let Some(id) = s.actual.or(s.selected) else {
            return;
        };
        let live = s.engine.is_some();
        if s.chat.is_some() && !background {
            return;
        }
        let automatic = live && !all && s.opts.auto && !s.candidates.is_empty();
        if automatic && matches!(plan, Plan::Full) {
            // Diagnostics must be pinned to the displayed profile, not to
            // the moving urltest selector. The normal health timer stays on.
            return self.start_single_check(s, id, plan);
        }
        let ids = if !all {
            vec![id]
        } else if choose {
            s.ids
                .iter()
                .copied()
                .filter(|&i| stale(&s.rows[i], &plan))
                .collect()
        } else {
            (0..s.items.len()).collect()
        };
        if ids.is_empty() {
            return;
        }
        let wake = Wake::window(self.0, WEB_READY);
        let batch = if live && !all {
            let Some(gate) = s.gateway.clone() else {
                return;
            };
            unsafe {
                KillTimer(self.0, 7);
            }
            if !background {
                s.status = Status::Checking;
                self.message("Проверяю соединение через туннель…");
            }
            checks::Batch::connected(vec![(id, 0)], gate, plan.clone(), wake, starting)
        } else {
            let Some(runner) = s.runner.clone() else {
                return;
            };
            self.end_measure(s, false);
            s.web_groups = routes::groups(&s.rows, ids.iter().copied());
            routes::launch(s, runner, &s.web_groups, plan.clone(), wake)
        };
        if automatic {
            s.pending_auto = None;
        }
        if !background && !automatic {
            for &i in &ids {
                let r = &mut s.rows[i];
                for (k, v) in plan.pending().into_iter().enumerate() {
                    if v == Outcome::Pending {
                        r.sites[k] = v;
                        r.site_age[k] = None
                    }
                }
                if !matches!(plan, Plan::Only(_)) {
                    r.checked_at = None;
                    r.sites[1] = plan.pending()[1];
                    r.site_age[1] = None
                }
            }
        }
        s.check_scope = ids;
        s.choose_after = choose;
        s.checks = Some(batch);
        s.background = background;
        s.comparing = false;
        if !background {
            if !live && s.web_groups.len() > 1 {
                paint::progress(self, Some((0, s.web_groups.len())));
            }
            self.set(120, "Проверяю доступ к сайтам через VPN…");
            self.repaint_list(s);
            self.refresh(s);
        }
    }
    pub(super) fn clear_web(self, s: &mut State) {
        paint::progress(self, None);
        s.checks = None;
        s.web_groups.clear();
        for i in s.check_scope.drain(..) {
            if s.rows[i].speed == Speed::Pending {
                s.rows[i].speed = Speed::Idle;
            }
            for x in &mut s.rows[i].sites {
                if *x == Outcome::Pending {
                    *x = Outcome::Idle
                }
            }
        }
        s.choose_after = false;
        s.comparing = false;
        s.background = false;
    }
    pub(super) fn web_cancel(self, s: &mut State) {
        let Some(b) = s.checks.as_ref() else { return };
        if b.live {
            s.status = Status::Unverified;
            self.message("Ядро запущено. Проверка остановлена.");
            self.schedule(s, false);
        }
        self.clear_web(s);
        self.set(120, "Проверка остановлена.");
        self.show_list(s);
        self.tray_refresh(s)
    }
    pub(super) fn schedule(self, s: &State, soon: bool) {
        unsafe {
            KillTimer(self.0, 7);
            if s.engine.is_some() && s.opts.monitor {
                let secs = if soon {
                    15
                } else {
                    s.health.interval(s.opts.interval)
                };
                SetTimer(self.0, 7, secs * 1000, None);
            }
        }
    }
    pub(super) fn monitor(self, s: &mut State) {
        unsafe {
            KillTimer(self.0, 7);
        }
        if s.engine.is_none() || !s.opts.monitor {
            return;
        }
        if s.checks.is_some() || s.pings.is_some() || s.chat.is_some() {
            self.schedule(s, true);
            return;
        }
        self.start_check(s, Plan::Fast, false, false, true, false);
    }
    fn alternatives(self, s: &mut State) {
        let Some(gate) = s.gateway.clone() else {
            return;
        };
        let paths = s
            .candidates
            .iter()
            .enumerate()
            .map(|(slot, &id)| (id, slot + 1))
            .collect();
        s.check_scope = s.candidates.clone();
        s.checks = Some(checks::Batch::connected(
            paths,
            gate,
            Plan::Fast,
            Wake::window(self.0, WEB_READY),
            false,
        ));
        s.comparing = true;
        s.background = true;
        self.set(120, "Соединение замедлилось · проверяю резервные серверы…");
    }
    pub(super) fn accept(self, s: &mut State) {
        let Some((id, ms)) = s.health.offer else {
            return;
        };
        let Some(row) = s.rows.get(id) else { return };
        if row
            .checked_at
            .is_none_or(|t| t.elapsed() > Duration::from_secs(300))
        {
            s.health.offer = None;
            self.alternatives(s);
            self.refresh(s);
            return;
        }
        let text = format!(
            "Перейти на «{}» ({ms} мс)?\n\nПри переподключении туннель ненадолго отключится.",
            row.name
        );
        if unsafe {
            MessageBoxW(
                self.0,
                wide(&text).as_ptr(),
                w!("Лето · Сменить сервер"),
                MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2,
            )
        } == IDYES
        {
            self.pause(s);
            s.selected = Some(id);
            self.show_list(s);
            self.reveal(s);
            self.connect_again(s);
        } else {
            s.health.offer = None;
            self.refresh(s);
            self.tray_refresh(s);
            self.set(120, "Текущее подключение сохранено.");
        }
    }
    pub(super) fn web_tick(self, s: &mut State) {
        let Some(b) = s.checks.as_mut() else { return };
        let automatic = b.live && !s.comparing && s.opts.auto && !s.candidates.is_empty();
        let mut done = false;
        let mut error = None;
        for msg in b.inbox.drain() {
            match msg {
                Notice::Speed { row, value } => {
                    if let Some(ids) = s.web_groups.get(row) {
                        for &id in ids {
                            s.rows[id].speed = value;
                        }
                    }
                    b.received += 1;
                }
                Notice::Result { row, report } => {
                    let now = Instant::now();
                    if automatic {
                        // Slot zero follows urltest; the UI's previously
                        // selected row can already be a different server.
                        s.pending_auto = Some((report, now));
                        b.received += 1;
                        continue;
                    }
                    let ids = s
                        .web_groups
                        .get(row)
                        .map(Vec::as_slice)
                        .unwrap_or_else(|| std::slice::from_ref(&row));
                    for &id in ids {
                        let r = &mut s.rows[id];
                        for (i, x) in report.into_iter().enumerate() {
                            let requested = match b.plan {
                                Plan::Fast => i < 2,
                                Plan::Full => true,
                                Plan::Ping(_) | Plan::Speed => false,
                                Plan::Only(k) => i == k,
                            };
                            if requested {
                                r.sites[i] = x;
                                r.site_age[i] = (x != Outcome::Idle).then_some(now);
                            }
                        }
                        if !matches!(b.plan, Plan::Only(_)) {
                            r.checked_at = Some(now);
                        }
                    }
                    b.received += 1;
                }
                Notice::Ping { .. } => continue,
                Notice::Error(e) => {
                    error = Some(e);
                    done = true;
                }
                Notice::Finished => done = true,
            }
        }
        if !done {
            if !s.background && b.plan != Plan::Speed {
                let progress = (!b.live && b.total > 1).then_some((b.received, b.total));
                self.set(
                    120,
                    &format!(
                        "Проверено маршрутов: {} из {}  ·  HTTPS",
                        b.received, b.total
                    ),
                );
                if let Some(p) = progress {
                    paint::progress(self, Some(p));
                }
                self.repaint_list_coalesced(s, false)
            }
            return;
        }
        if b.plan == Plan::Speed {
            let id = s.check_scope[0];
            if error.is_some() || s.rows[id].speed == Speed::Pending {
                s.rows[id].speed = Speed::Error(Outcome::Core);
            }
            self.clear_web(s);
            self.set(
                120,
                &format!(
                    "{}  ·  Cloudflare  ·  {}",
                    s.rows[id].speed.label(),
                    s.rows[id].name
                ),
            );
            if let Some(e) = error {
                self.message(e);
            }
            self.show_list(s);
            self.reveal(s);
            return;
        }
        let plan = b.plan.clone();
        let live = b.live;
        let login = live && std::mem::take(&mut s.minimize_after_connect);
        let choose = s.choose_after;
        let comparing = s.comparing;
        let scope = std::mem::take(&mut s.check_scope);
        let id = scope[0];
        let count = scope.len();
        let working = scope
            .iter()
            .filter(|&&i| {
                if let Plan::Only(k) = plan {
                    s.rows[i].sites[k].millis().is_some()
                } else {
                    checks::rank(s.rows[i].sites).is_some()
                }
            })
            .count();
        let timing = if automatic {
            s.pending_auto.and_then(|(v, _)| checks::rank(v))
        } else {
            checks::rank(s.rows[id].sites)
        }
        .map(|(_, ms)| ms);
        if error.is_some() {
            s.check_scope = scope.clone()
        }
        self.clear_web(s);
        if let Some(e) = error {
            if live {
                s.status = Status::Unverified;
                self.schedule(s, true)
            }
            self.message(e);
            self.set(120, "Проверка не завершена.");
        } else if comparing {
            let choices = scope
                .iter()
                .filter_map(|&i| checks::rank(s.rows[i].sites).map(|(_, ms)| (i, ms)))
                .collect::<Vec<_>>();
            if self.failover(s, &choices) {
                return;
            }
            if s.health.suggest(&choices) {
                let (i, ms) = s.health.offer.unwrap();
                let text = format!("Быстрее: {} · {ms} мс", s.rows[i].name);
                self.set(120, &text);
                self.notify(s, "Лето · сменить сервер?", &text);
            } else {
                self.set(120, "Резерв проверен · заметно более быстрого сервера нет.")
            }
            self.schedule(s, false);
        } else if live {
            let action = s.health.record(timing, Instant::now());
            s.status = match (timing, &action) {
                (None, _) => Status::Failed,
                (_, Action::Stable) => Status::Online,
                _ => Status::Limited,
            };
            let desc =
                timing.map_or_else(|| "Нет ответа".to_string(), |ms| format!("HTTPS {ms} мс"));
            let mode = if s.opts.auto && !s.candidates.is_empty() {
                "Автовыбор"
            } else {
                s.opts.mode.label()
            };
            self.message(&format!("{mode} · {desc}"));
            self.set(
                120,
                &if let Some((i, ms)) = s.health.offer {
                    format!("Быстрее: {} · {ms} мс", s.rows[i].name)
                } else if !s.opts.monitor {
                    "Автопроверка отключена".into()
                } else if action == Action::Recheck {
                    "Повторная проверка через 15 с".into()
                } else {
                    format!(
                        "Автопроверка каждые {} с  ·  ChatGPT по запросу",
                        s.health.interval(s.opts.interval)
                    )
                },
            );
            if timing.is_some() {
                self.recovered(s);
            }
            self.query_active(s);
            if action == Action::Search
                && s.opts.monitor
                && !s.opts.auto
                && !s.candidates.is_empty()
            {
                self.alternatives(s);
            } else {
                if action == Action::Search && timing.is_none() {
                    self.notify(
                        s,
                        "Лето · нет ответа",
                        "Проверьте сервер или подключение к сети.",
                    );
                }
                self.schedule(s, action == Action::Recheck);
            }
        } else {
            self.set(
                120,
                &format!("Доступно: {working} из {count}  ·  Для деталей нажмите на карточку"),
            );
            if count > 1 && matches!(s.sort, Sort::Original | Sort::Site(..)) && plan == Plan::Fast
            {
                s.sort = Sort::Best;
            }
        }
        if !live || s.working || matches!(s.sort, Sort::Site(..) | Sort::Tunnel(..) | Sort::Best) {
            self.show_list(s)
        } else {
            self.repaint_list(s);
            self.refresh(s)
        }
        self.tray_refresh(s);
        if login && error.is_none() && timing.is_some() && self.minimize(s) {
            self.notify(
                s,
                "Лето · VPN подключён",
                "Окно свёрнуто в трей: значок рядом с часами.",
            );
        }
        if choose && error.is_none() {
            self.pick_best(s)
        }
    }
}
fn stale(r: &Row, plan: &Plan) -> bool {
    let t = if let Plan::Only(i) = plan {
        r.site_age[*i]
    } else {
        r.checked_at
    };
    t.is_none_or(|t| t.elapsed() > Duration::from_secs(300))
}
