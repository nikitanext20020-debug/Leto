use super::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;

// Keep the main window (and its active route) intact until the new
// subscription is validated. The modal only returns the masked input.
unsafe extern "system" fn add_dialog(h: HWND, msg: u32, wp: usize, lp: isize) -> isize {
    match msg {
        WM_INITDIALOG => {
            SetWindowLongPtrW(h, GWLP_USERDATA, lp);
            Ui(h).send(
                301,
                windows_sys::Win32::UI::Controls::EM_SETLIMITTEXT,
                65535,
                0,
            );
            Ui(h).enable(IDOK, false);
        }
        WM_COMMAND => match ((wp & 0xffff) as i32, (wp >> 16) as u32) {
            (301, EN_CHANGE) => Ui(h).enable(IDOK, GetWindowTextLengthW(GetDlgItem(h, 301)) > 0),
            (IDOK, 0) => {
                let mut buf = vec![0u16; 65536];
                let n = GetDlgItemTextW(h, 301, buf.as_mut_ptr(), buf.len() as i32);
                let dest = GetWindowLongPtrW(h, GWLP_USERDATA) as *mut String;
                if n > 0 && !dest.is_null() {
                    match profile::source(&String::from_utf16_lossy(&buf[..n as usize])) {
                        Ok(source) => {
                            *dest = source;
                            EndDialog(h, IDOK as isize);
                        }
                        Err(error) => {
                            Ui(h).set(302, error);
                            SetFocus(GetDlgItem(h, 301));
                        }
                    }
                }
            }
            (IDCANCEL, 0) => {
                EndDialog(h, IDCANCEL as isize);
            }
            _ => return 0,
        },
        _ => return 0,
    }
    1
}

impl Ui {
    pub(super) fn save_session_cache(self, s: &mut State) {
        if let Some(entry) = s.entry.as_ref() {
            s.sub_view
                .insert(entry.source.clone(), (s.sort, s.favorites, s.working));
        }
        for r in s.rows.iter().chain(s.hidden.iter().map(|(_, r)| r)) {
            let has_ping = !matches!(r.delay, Delay::Unset | Delay::Waiting);
            let has_web = r.checked_at.is_some()
                || r.sites
                    .iter()
                    .any(|v| !matches!(*v, Outcome::Idle | Outcome::Pending));
            if has_ping || has_web || r.ip.is_some() || r.speed.kbps().is_some() {
                if s.cache.len() >= 8192 && !s.cache.contains_key(&r.id) {
                    s.cache.clear();
                }
                s.cache.insert(
                    r.id.clone(),
                    CachedRow {
                        speed: if r.speed.kbps().is_some() {
                            r.speed
                        } else {
                            Default::default()
                        },
                        delay: if has_ping { r.delay } else { Delay::Unset },
                        ping: if has_ping { r.ping } else { Default::default() },
                        ping_at: r.ping_at,
                        sites: r.sites.map(|v| {
                            if v == Outcome::Pending {
                                Outcome::Idle
                            } else {
                                v
                            }
                        }),
                        checked_at: r.checked_at,
                        site_age: r.site_age,
                        ip: r.ip,
                    },
                );
            }
        }
    }
    pub(super) fn subscription_info(self, s: &State) {
        unsafe {
            KillTimer(self.0, 10);
            if !s.tray {
                if let Some(wait) = s
                    .entry
                    .as_ref()
                    .and_then(|e| e.usage.next_change(crate::policy::now()))
                {
                    SetTimer(self.0, 10, wait * 1000, None);
                }
            }
        }
        let n = s.library.entries.len();
        self.set(
            131,
            &if n == 0 {
                "Подписки".into()
            } else {
                format!("Подписки   ·   {n}")
            },
        );
        self.set(
            103,
            if !s.persisted && s.entry.is_some() {
                "Запомнить на ПК · пока только на сеанс"
            } else {
                "Запомнить на ПК"
            },
        );
        let title = s
            .entry
            .as_ref()
            .map_or_else(|| "Локальный файл".into(), Saved::title);
        self.set(139, &title);
        self.set(
            102,
            if s.pending.is_some() {
                "Загрузка…"
            } else if s
                .entry
                .as_ref()
                .is_some_and(|e| e.source.starts_with("https://"))
            {
                "Обновить"
            } else {
                "Загрузить"
            },
        );
        let mut warn = 0u8;
        let mut line = if s.local_file {
            "Файл   ·   только на этот сеанс".into()
        } else if let Some(e) = &s.entry {
            if e.usage.critical() {
                warn = 2;
            } else if e.usage.warning() {
                warn = 1;
            }
            let usage = e.usage.brief();
            if usage.is_empty() {
                if s.persisted {
                    if n > 1 {
                        let pos = s.library.index(&e.source).map_or(0, |idx| idx + 1);
                        format!("Подписка {pos} из {n}   ·   сохранено на ПК")
                    } else {
                        "Сохранено в Windows".into()
                    }
                } else {
                    "Доступно до закрытия приложения".into()
                }
            } else {
                usage
            }
        } else {
            "Поддерживаются ссылки, ключи, файлы и QR".into()
        };
        if !s.store_readable {
            line = "Хранилище Windows недоступно".into();
            warn = 1;
        }
        paint::sub_tone(self, warn);
        self.set(132, &line);
    }
    pub(super) fn changed(self, s: &mut State) {
        if s.persisted {
            s.dirty = true;
            unsafe {
                SetTimer(self.0, 6, 550, None);
            }
        }
    }
    pub(super) fn persist(self, s: &mut State, want: bool) -> Res<()> {
        if !s.store_readable {
            return Err(SAVE);
        }
        let Some(entry) = s.entry.as_mut() else {
            return Ok(());
        };
        let mut lib = s.library.clone();
        if want {
            let total = s.rows.len() + s.hidden.len();
            if total > 0 {
                entry.count = total;
            }
            if !s.rows.is_empty() {
                entry.choice = s
                    .selected
                    .and_then(|id| s.rows.get(id))
                    .map(|r| r.id.clone());
                entry.stars = s
                    .rows
                    .iter()
                    .chain(s.hidden.iter().map(|(_, r)| r))
                    .filter(|r| r.favorite)
                    .map(|r| r.id.clone())
                    .collect();
            }
            entry.tun = self.tun();
            entry.mode = Some(s.opts.mode);
            lib.upsert(entry.clone())?;
            if let Some(saved) = lib.entries.get(lib.active) {
                entry.alias = saved.alias.clone();
                entry.pinned = saved.pinned;
            }
        } else {
            lib.remove(&entry.source);
        }
        save(&lib)?;
        s.library = lib;
        s.persisted = want;
        if !want {
            s.update = None;
            s.next_import = None;
        }
        self.plan_update(s, false);
        s.dirty = false;
        self.checked(103, want);
        self.subscription_info(s);
        Ok(())
    }
    pub(super) fn flush(self, s: &mut State) {
        unsafe {
            KillTimer(self.0, 6);
        }
        if s.persisted && s.dirty {
            if let Err(e) = self.persist(s, true) {
                self.message(e);
            }
        }
    }
    pub(super) fn remember_click(self, s: &mut State) {
        let want = self.remember();
        if s.entry.is_none() {
            self.message(if want {
                "Сохраню после успешной загрузки."
            } else {
                "Профиль останется только на время сеанса."
            });
            return;
        }
        if !want && s.persisted {
            let title = s.entry.as_ref().map_or_else(String::new, Saved::title);
            let q = format!(
                "Удалить подписку «{title}» из сохранённых на этом ПК?\n\nТекущий список серверов останется открытым до выхода."
            );
            if unsafe {
                MessageBoxW(
                    self.0,
                    wide(&q).as_ptr(),
                    w!("Лето · Удаление подписки"),
                    MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2,
                )
            } != IDYES
            {
                self.checked(103, true);
                return;
            }
        }
        if let Err(e) = self.persist(s, want) {
            self.checked(103, s.persisted);
            self.message(e);
        } else {
            self.message(if want {
                "Подписка сохранена для вашей учётной записи Windows."
            } else {
                "Удалено из сохранённых. Список доступен до закрытия."
            });
        }
        self.refresh(s);
    }
    pub(super) fn reset(self, s: &mut State) {
        self.ping_stop(s);
        self.save_session_cache(s);
        self.flush(s);
        s.update = None;
        s.next_import = None;
        unsafe {
            KillTimer(self.0, 8);
        }
        self.stop_chat(s);
        self.web_cancel(s);
        s.hidden.clear();
        s.excluded.clear();
        s.items.clear();
        s.rows.clear();
        s.selected = None;
        s.entry = None;
        s.persisted = false;
        s.dirty = false;
        s.local_file = false;
        s.status = Status::Offline;
        self.reset_filters(s);
        self.set(120, "Для начала добавьте подписку слева.");
        self.subscription_info(s);
        self.show_list(s);
        self.refresh(s);
    }
    fn reset_filters(self, s: &mut State) {
        s.sort = Sort::Original;
        s.favorites = false;
        s.working = false;
        self.checked(129, false);
        self.checked(130, false);
        self.set(116, "");
    }
    pub(super) fn clear(self, s: &mut State) {
        if s.engine.is_some() {
            if !s.store_readable {
                return self.message(SAVE);
            }
            let mut raw = String::new();
            let ok = unsafe {
                DialogBoxParamW(
                    GetModuleHandleW(null()),
                    300usize as _,
                    self.0,
                    Some(add_dialog),
                    (&mut raw as *mut String) as isize,
                )
            };
            if ok == IDOK as isize {
                self.import_source(s, raw, true);
            } else if ok == -1 {
                self.message("Не удалось открыть окно добавления подписки.");
            }
            return;
        }
        self.set(101, "");
        self.checked(103, false);
        self.reset(s);
        self.message("Вставьте новую ссылку или выберите сохранённую подписку.");
        unsafe {
            SetFocus(GetDlgItem(self.0, 101));
        }
    }
    pub(super) fn edit_source(self, s: &mut State) {
        if s.entry.is_some() || s.local_file {
            self.checked(103, false);
            self.reset(s);
        }
        self.message("Нажмите «Загрузить» для проверки ключа.");
    }
    pub(super) fn switch(self, s: &mut State, id: usize) {
        self.flush(s);
        let Some(entry) = s.library.entries.get(id).cloned() else {
            return;
        };
        self.reset(s);
        self.checked(103, true);
        self.set(101, &entry.source);
        s.persisted = true;
        s.opts.mode = entry.mode();
        paint::mode(self, s.opts.mode);
        self.hint(s);
        let data = entry.cached();
        s.entry = Some(entry);
        match data {
            Ok(list) => {
                self.apply_list(s, list);
                self.message(
                    if s.entry
                        .as_ref()
                        .is_some_and(|e| e.source.starts_with("https://"))
                    {
                        "Подписка переключена."
                    } else {
                        "Выберите сервер из списка."
                    },
                );
            }
            Err(e) => self.message(e),
        }
        self.plan_update(s, false);
        if s.library.active != id {
            s.library.active = id;
            self.changed(s);
        }
        self.subscription_info(s);
        self.refresh(s);
    }
    /// Seamlessly switch to saved subscription `id`. If VPN is currently
    /// connected, disconnects the previous core, activates subscription `id`,
    /// and immediately reconnects using its remembered (or first) server.
    pub(super) fn hot_switch(self, s: &mut State, id: usize) {
        if s.pending.is_some() || s.qr.is_some() {
            return;
        }
        let Some(target) = s.library.entries.get(id) else {
            return;
        };
        if s.persisted && s.entry.as_ref().is_some_and(|e| e.source == target.source) {
            self.message(&format!("Подписка «{}» уже открыта.", target.title()));
            return;
        }
        let was_live = s.engine.is_some();
        let prev_mode = s.opts.mode;
        let admin = unsafe { IsUserAnAdmin() != 0 };
        if was_live {
            self.pause(s);
        }
        self.switch(s, id);
        if was_live {
            if s.opts.mode.tun() && !admin && !prev_mode.tun() {
                self.mode(s, prev_mode);
            }
            if !s.rows.is_empty() && s.selected.is_some() && s.runner.is_some() {
                self.connect(s, false);
            } else if s
                .entry
                .as_ref()
                .is_some_and(|e| e.source.starts_with("https://") && e.body.is_none())
            {
                s.connect_after_load = true;
                self.load(s);
            }
        }
        self.tray_refresh(s);
    }
    pub(super) fn cycle_subscription(self, s: &mut State, next: bool) {
        let len = s.library.entries.len();
        if len < 2 || s.pending.is_some() || s.qr.is_some() {
            return;
        }
        let cur = s
            .entry
            .as_ref()
            .and_then(|e| s.library.index(&e.source))
            .unwrap_or(s.library.active)
            .min(len - 1);
        let dst = if next {
            (cur + 1) % len
        } else {
            (cur + len - 1) % len
        };
        self.hot_switch(s, dst);
    }
    pub(super) fn manage_subscriptions(self, s: &mut State) {
        if s.pending.is_some() || s.qr.is_some() {
            return;
        }
        self.flush(s);
        if s.library.entries.is_empty() && s.entry.is_some() && !s.persisted {
            self.subscription_details(s);
            return;
        }
        let active_src = s
            .entry
            .as_ref()
            .filter(|_| s.persisted)
            .map(|e| e.source.clone());
        let (action, dirty_lib, removed_active) =
            paint::subs::show(self, &mut s.library, active_src, &s.opts);
        if removed_active {
            s.persisted = false;
            s.dirty = false;
            self.checked(103, false);
        } else if dirty_lib {
            if let Some(cur) = s.entry.as_mut() {
                if let Some(idx) = s.library.index(&cur.source) {
                    cur.alias = s.library.entries[idx].alias.clone();
                    cur.pinned = s.library.entries[idx].pinned;
                }
            }
        }
        self.subscription_info(s);
        self.refresh(s);
        self.tray_refresh(s);
        match action {
            paint::subs::Outcome::None => (),
            paint::subs::Outcome::Switch(ix) => self.hot_switch(s, ix),
            paint::subs::Outcome::PasteAndLoad => self.paste_and_load(s),
            paint::subs::Outcome::UpdateAll => self.update_all(s),
        }
    }
    pub(super) fn subscription_card_menu(self, s: &mut State, lp: isize) {
        if s.pending.is_some() || s.qr.is_some() {
            return;
        }
        unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return;
            }
            AppendMenuW(menu, MF_STRING, 1, w!("Управление подписками…"));
            if s.entry.is_some() {
                AppendMenuW(menu, MF_STRING, 2, w!("Сведения и правила провайдера…"));
                if s.entry
                    .as_ref()
                    .is_some_and(|e| e.source.starts_with("https://"))
                {
                    AppendMenuW(menu, MF_STRING, 3, w!("Обновить текущую подписку"));
                }
                AppendMenuW(menu, MF_STRING, 5, w!("Копировать ссылку подписки"));
            }
            if s.library
                .entries
                .iter()
                .any(|e| e.source.starts_with("https://"))
            {
                AppendMenuW(menu, MF_STRING, 4, w!("Обновить все HTTPS-подписки"));
            }
            AppendMenuW(menu, MF_SEPARATOR, 0, null());
            AppendMenuW(menu, MF_STRING, 6, w!("Вставить из буфера и загрузить"));
            AppendMenuW(menu, MF_STRING, 7, w!("+ Новая подписка…"));

            let (x, y) = if lp == -1 {
                let mut r = RECT::default();
                GetWindowRect(GetDlgItem(self.0, 139), &mut r);
                (r.left, r.bottom)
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
                1 => self.manage_subscriptions(s),
                2 => self.subscription_details(s),
                3 => self.load_current(s),
                4 => self.update_all(s),
                5 => {
                    if let Some(e) = &s.entry {
                        if import::copy_text(self.0, &e.source) {
                            self.message("Ссылка подписки скопирована в буфер обмена.");
                        }
                    }
                }
                6 => self.paste_and_load(s),
                7 => self.clear(s),
                _ => (),
            }
        }
    }
    pub(super) fn subscriptions(self, s: &mut State) {
        if s.pending.is_some() || s.qr.is_some() {
            return;
        }
        loop {
            unsafe {
                let menu = CreatePopupMenu();
                if menu.is_null() {
                    return;
                }
                AppendMenuW(menu, MF_STRING, 1, w!("+ Добавить ключ или ссылку"));
                AppendMenuW(menu, MF_STRING, 2, w!("Вставить из буфера и загрузить"));
                if !s.library.entries.is_empty() {
                    AppendMenuW(menu, MF_STRING, 3, w!("Управление подписками…"));
                    if s.library
                        .entries
                        .iter()
                        .any(|e| e.source.starts_with("https://"))
                    {
                        AppendMenuW(menu, MF_STRING, 4, w!("Обновить все HTTPS-подписки"));
                    }
                    AppendMenuW(menu, MF_SEPARATOR, 0, null());
                }
                if s.library.entries.len() > 1 {
                    let sort_menu = CreatePopupMenu();
                    if !sort_menu.is_null() {
                        for (id, name) in [
                            (101, "По названию: А → Я"),
                            (102, "По названию: Я → А"),
                            (103, "По режиму подключения"),
                            (104, "Сначала активные по лимиту / сроку"),
                        ] {
                            AppendMenuW(sort_menu, MF_STRING, id, wide(name).as_ptr());
                        }
                        AppendMenuW(menu, MF_POPUP, sort_menu as usize, w!("Сортировать список"));
                        AppendMenuW(menu, MF_SEPARATOR, 0, null());
                    }
                }
                for (i, e) in s.library.entries.iter().enumerate() {
                    let mark =
                        if s.persisted && s.entry.as_ref().is_some_and(|v| e.source == v.source) {
                            MF_CHECKED
                        } else {
                            0
                        };
                    let pin = if e.pinned { "★ " } else { "" };
                    let warn = if e.usage.critical() { "⚠ " } else { "" };
                    let brief = e.usage.brief();
                    let meta = if !brief.is_empty() {
                        format!("{} серв.   ·   {}", e.server_count(), brief)
                    } else {
                        format!("{} серв.   ·   {}", e.server_count(), e.mode().label())
                    };
                    let label = format!(
                        "{}\t{}{}{}   ·   {}",
                        i + 1,
                        pin,
                        warn,
                        e.title().replace('&', "&&"),
                        meta
                    );
                    AppendMenuW(menu, MF_STRING | mark, i + 200, wide(&label).as_ptr());
                }
                let mut r = RECT::default();
                GetWindowRect(GetDlgItem(self.0, 131), &mut r);
                let cmd = TrackPopupMenu(
                    menu,
                    TPM_RETURNCMD | TPM_LEFTALIGN | TPM_NONOTIFY,
                    r.left,
                    r.bottom,
                    0,
                    self.0,
                    null(),
                );
                DestroyMenu(menu);
                match cmd {
                    1 => self.clear(s),
                    2 => self.paste_and_load(s),
                    3 => self.manage_subscriptions(s),
                    4 => self.update_all(s),
                    101..=104 => {
                        self.flush(s);
                        let mut lib = s.library.clone();
                        lib.sort_entries(cmd - 100);
                        if let Err(e) = save(&lib) {
                            self.message(e)
                        } else {
                            s.library = lib;
                            continue;
                        }
                    }
                    n if n >= 200 => self.hot_switch(s, (n - 200) as usize),
                    _ => (),
                }
                break;
            }
        }
    }
    pub(super) fn load_current(self, s: &mut State) {
        if s.engine.is_some() {
            // Refreshing the active HTTPS subscription while connected runs via background updater
            if let Some(e) = s.entry.clone().filter(|e| e.source.starts_with("https://")) {
                if s.update.is_none() {
                    let opts = s.opts.clone();
                    let rem = s.persisted;
                    self.message("Обновляю подписку в фоне…");
                    s.update = Some(job(self, UPDATED, move || {
                        subscription::fetch(e, &opts, rem)
                    }));
                }
            }
            return;
        }
        self.load(s);
    }
    pub(super) fn load(self, s: &mut State) {
        let source = match profile::source(&self.input()) {
            Ok(v) => v,
            Err(e) => {
                s.connect_after_load = false;
                return self.message(e);
            }
        };
        let remember = self.remember() || s.library.index(&source).is_some();
        self.import_source(s, source, remember);
    }
    pub(super) fn import_source(self, s: &mut State, source: String, remember: bool) {
        if s.pending.is_some() {
            return;
        }
        self.flush(s);
        let current = s.entry.as_ref().is_some_and(|e| e.source == source);
        let old = s
            .entry
            .as_ref()
            .filter(|e| e.source == source)
            .or_else(|| s.library.entries.iter().find(|e| e.source == source))
            .cloned();
        let new = old.is_none();
        let mut entry = old.unwrap_or_else(|| Saved::from_source(source));
        if new || current {
            entry.tun = self.tun();
            entry.mode = Some(s.opts.mode);
        }
        if current && !s.rows.is_empty() {
            entry.choice = s.selected.and_then(|i| s.rows.get(i)).map(|r| r.id.clone());
            entry.stars = s
                .rows
                .iter()
                .chain(s.hidden.iter().map(|(_, r)| r))
                .filter(|r| r.favorite)
                .map(|r| r.id.clone())
                .collect();
        }
        let request = entry
            .source
            .starts_with("https://")
            .then(|| (entry.source.clone(), remember));
        let prefs = s.opts.clone();
        self.begin_import(s, move || subscription::fetch(entry, &prefs, remember));
        s.import_request = request;
    }
    pub(super) fn file(self, s: &mut State) {
        match pick_file(self.0) {
            Ok(Some(path)) => self.import_path(s, path),
            Ok(None) => (),
            Err(e) => self.message(e),
        }
    }
    pub(super) fn import_path(self, s: &mut State, path: std::path::PathBuf) {
        if import::image_file(&path) {
            self.qr_file(s, path);
        } else {
            self.begin_import(s, move || {
                Ok(Loaded {
                    list: read_file(&path)?,
                    entry: None,
                    remember: false,
                })
            });
        }
    }
    pub(super) fn begin_import(
        self,
        s: &mut State,
        read: impl FnOnce() -> Res<Loaded> + Send + 'static,
    ) {
        s.import_request = None;
        self.message("Загружаю список серверов…");
        unsafe {
            KillTimer(self.0, 8);
        }
        s.pending = Some(job(self, LOADED, read));
        self.subscription_info(s);
        self.refresh(s);
    }
    pub(super) fn apply_list(self, s: &mut State, list: List) {
        s.hidden.clear();
        s.excluded = s
            .entry
            .as_ref()
            .map(|e| e.excluded.clone())
            .unwrap_or_default();
        s.items = list.items;
        if let Some(entry) = s.entry.as_mut() {
            entry.count = s.items.len();
        }
        self.reset_filters(s);
        self.populate(s);
        self.set(
            120,
            &if list.skipped > 0 {
                format!(
                    "Пропущено записей — {}   ·   Доступные серверы в списке",
                    list.skipped
                )
            } else {
                "Красный цвет — задержка от 800 мс  ·  F5 — диагностика".into()
            },
        );
    }
    pub(super) fn loaded(self, s: &mut State) {
        let Some(rx) = s.pending.as_ref() else { return };
        let result = match rx.try_recv() {
            Ok(v) => v,
            Err(TryRecvError::Empty) => return,
            Err(_) => Err(NET),
        };
        s.pending = None;
        let request = s.import_request.take();
        let auto_connect = std::mem::replace(&mut s.connect_after_load, false);

        match result {
            Ok(Loaded {
                list,
                entry,
                remember,
            }) => {
                self.flush(s);
                if s.engine.is_some() && remember {
                    if let Some(new) = entry {
                        let label = if s.library.index(&new.source).is_some() {
                            "Подписка обновлена"
                        } else {
                            "Подписка добавлена"
                        };
                        let result = self.save_while_connected(s, new, list);
                        match result {
                            Ok(()) => self.message(&format!("{label}. VPN не переключался.")),
                            Err(e) => self.message(e),
                        }
                        self.plan_update(s, false);
                        self.subscription_info(s);
                        self.refresh(s);
                        return;
                    }
                }
                if s.engine.is_some() {
                    self.stop(s);
                }
                self.save_session_cache(s);
                self.stop_chat(s);
                self.web_cancel(s);
                self.ping_stop(s);
                s.update = None;
                s.next_import = None;
                s.local_file = entry.is_none();
                s.persisted = entry
                    .as_ref()
                    .is_some_and(|e| s.library.index(&e.source).is_some());
                s.entry = entry;
                s.dirty = false;
                if let Some(e) = &s.entry {
                    self.set(101, &e.source)
                } else {
                    self.set(101, "")
                }
                self.checked(103, remember);
                self.apply_list(s, list);
                self.message(if s.local_file {
                    "Файл загружен. Выберите сервер."
                } else if !remember {
                    "Только на сеанс. Для сохранения отметьте «Запомнить на ПК»."
                } else {
                    "Выберите сервер или запустите быстрый тест."
                });
                if remember {
                    if let Err(e) = self.persist(s, true) {
                        self.checked(103, s.persisted);
                        self.message(e);
                    }
                }
                if auto_connect && !s.rows.is_empty() && s.selected.is_some() && s.runner.is_some()
                {
                    self.connect(s, false);
                }
            }
            Err(e) => {
                if !s.items.is_empty() {
                    self.set(120, "Загрузка не удалась. Оставлен предыдущий список.");
                }
                self.import_error(s, e, request);
                if s.pending.is_some() {
                    return;
                }
            }
        }
        self.plan_update(s, false);
        self.subscription_info(s);
        self.refresh(s);
    }
    fn save_while_connected(self, s: &mut State, new: Saved, list: List) -> Res<()> {
        if !s.store_readable {
            return Err(SAVE);
        }
        let same = s.entry.as_ref().is_some_and(|e| e.source == new.source);
        let lib = s.library.with_import(new.clone(), same)?;
        save(&lib)?;
        s.library = lib;
        if same {
            s.persisted = true;
            self.checked(103, true);
            s.update = None;
            s.entry = Some(new.clone());
            s.next_import = Some(Loaded {
                entry: Some(new),
                list,
                remember: true,
            });
        }
        Ok(())
    }
}
