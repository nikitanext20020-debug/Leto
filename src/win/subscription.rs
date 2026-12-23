use super::*;
fn build_number() -> String {
    let mut b = [0u16; 32];
    let mut len = 64;
    let ok = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion"),
            w!("CurrentBuildNumber"),
            RRF_RT_REG_SZ,
            null_mut(),
            b.as_mut_ptr().cast(),
            &mut len,
        )
    };
    if ok == ERROR_SUCCESS {
        let n = String::from_utf16_lossy(&b[..len as usize / 2])
            .trim_end_matches('\0')
            .to_owned();
        if n.bytes().all(|c| c.is_ascii_digit()) {
            return format!("10.0.{n}");
        }
    }
    "10.0".into()
}
fn identity(p: &Settings, host: &str) -> String {
    if !p.device || p.installation.len() != 64 {
        return String::new();
    }
    let id = format!(
        "{:x}",
        Sha256::digest(
            format!(
                "Leto/0.5\0{}\0{}",
                p.installation,
                host.to_ascii_lowercase()
            )
            .as_bytes()
        )
    );
    format!(
        "x-hwid: {}\r\nx-device-os: Windows\r\nx-ver-os: {}\r\nx-device-model: PC x64\r\n",
        &id[..32],
        build_number()
    )
}
pub(super) const NEED_ID: &str =
    "Нужен ID установки. Настройки → Подписки → Сообщать ID установки.";
pub(super) const LIMIT_REACHED: &str = "Лимит устройств. Освободите место в кабинете провайдера.";
pub(super) const LIMIT_NO_ID: &str = "Провайдер сообщил о лимите. ID установки не отправлялся.";
pub(super) const ID_REJECTED: &str = "ID отправлен, но не распознан. Обратитесь к провайдеру.";

fn access(code: u32, sent: bool, header: impl Fn(&str) -> String) -> Res<()> {
    // Both Remnawave limit flags are refusals, even with HTTP 200 and a
    // nonempty service notice. x-hwid-active is not itself a refusal.
    let yes = |key| header(key).trim().eq_ignore_ascii_case("true");
    if yes("x-hwid-max-devices-reached") || yes("x-hwid-limit") {
        return Err(if sent { LIMIT_REACHED } else { LIMIT_NO_ID });
    }
    if yes("x-hwid-not-supported") {
        return Err(if sent { ID_REJECTED } else { NEED_ID });
    }
    match code {
        200 => Ok(()),
        300..=399 if sent => Err("Для ID нужна конечная HTTPS-ссылка без перенаправлений."),
        401 | 403 => Err("Нет доступа к подписке. Проверьте её срок и привязку устройства."),
        404 | 410 => Err("Подписка не найдена. Проверьте ссылку у провайдера."),
        429 => Err("Слишком много запросов. Повторите загрузку позже."),
        500..=599 => Err("Ошибка на стороне провайдера. Повторите загрузку позже."),
        _ => Err("Не удалось получить подписку. Проверьте адрес или откройте файл."),
    }
}
fn download(address: &str, prefs: &Settings) -> Res<(String, Usage, Metadata)> {
    let u = url::Url::parse(address).map_err(|_| NET)?;
    if u.scheme() != "https" || !u.username().is_empty() || u.password().is_some() {
        return Err(NET);
    }
    let host = wide(u.host_str().ok_or(NET)?);
    let path = wide(&u[url::Position::BeforePath..url::Position::AfterQuery]);
    unsafe {
        let s = Http::new(WinHttpOpen(
            if prefs.compatibility {
                w!("Happ/0.6 (compatible; Leto/0.9.4; Windows)")
            } else {
                w!("Leto/0.9.4 (Windows)")
            },
            WINHTTP_ACCESS_TYPE_NO_PROXY,
            null(),
            null(),
            0,
        ))?;
        if WinHttpSetTimeouts(s.0, 6000, 8000, 8000, 12000) == 0 {
            return Err(NET);
        }
        let c = Http::new(WinHttpConnect(
            s.0,
            host.as_ptr(),
            u.port().unwrap_or(443),
            0,
        ))?;
        let r = Http::new(WinHttpOpenRequest(
            c.0,
            w!("GET"),
            path.as_ptr(),
            null(),
            null(),
            null(),
            WINHTTP_FLAG_SECURE,
        ))?;
        let extra = identity(prefs, u.host_str().ok_or(NET)?);
        if prefs.device && extra.is_empty() {
            return Err("Не удалось прочитать ID установки. Проверьте настройки подписок.");
        }
        send_and_read(&r, &extra)
    }
}
fn send_and_read(r: &Http, extra: &str) -> Res<(String, Usage, Metadata)> {
    unsafe {
        if !extra.is_empty()
            && WinHttpAddRequestHeaders(
                r.0,
                wide(extra).as_ptr(),
                u32::MAX,
                WINHTTP_ADDREQ_FLAG_ADD | WINHTTP_ADDREQ_FLAG_REPLACE,
            ) == 0
        {
            return Err(NET);
        }
        let coding = WINHTTP_DECOMPRESSION_FLAG_GZIP | WINHTTP_DECOMPRESSION_FLAG_DEFLATE;
        // Optional on older implementations. With no support, WinHTTP requests identity.
        WinHttpSetOption(
            r.0,
            WINHTTP_OPTION_DECOMPRESSION,
            (&coding as *const u32).cast(),
            4,
        );
        let off = WINHTTP_DISABLE_COOKIES
            | WINHTTP_DISABLE_AUTHENTICATION
            | if extra.is_empty() {
                0
            } else {
                WINHTTP_DISABLE_REDIRECTS
            };
        let policy = WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP;
        if WinHttpSetOption(
            r.0,
            WINHTTP_OPTION_DISABLE_FEATURE,
            (&off as *const u32).cast(),
            4,
        ) == 0
            || WinHttpSetOption(
                r.0,
                WINHTTP_OPTION_REDIRECT_POLICY,
                (&policy as *const u32).cast(),
                4,
            ) == 0
            || WinHttpSendRequest(r.0, null(), 0, null(), 0, 0, 0) == 0
            || WinHttpReceiveResponse(r.0, null_mut()) == 0
        {
            return Err(NET);
        }
        let mut code = 0u32;
        let mut n = 4;
        if WinHttpQueryHeaders(
            r.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            null(),
            (&mut code as *mut u32).cast(),
            &mut n,
            null_mut(),
        ) == 0
        {
            return Err(NET);
        }
        let header = |name: &str| -> String {
            let mut size = 0;
            let name = wide(name);
            WinHttpQueryHeaders(
                r.0,
                WINHTTP_QUERY_CUSTOM,
                name.as_ptr(),
                null_mut(),
                &mut size,
                null_mut(),
            );
            if !(2..=65536).contains(&size) {
                return String::new();
            }
            let mut buf = vec![0u16; size as usize / 2 + 1];
            if WinHttpQueryHeaders(
                r.0,
                WINHTTP_QUERY_CUSTOM,
                name.as_ptr(),
                buf.as_mut_ptr().cast(),
                &mut size,
                null_mut(),
            ) == 0
            {
                return String::new();
            }
            String::from_utf16_lossy(&buf[..size as usize / 2])
                .trim_end_matches('\0')
                .trim()
                .to_owned()
        };
        access(code, !extra.is_empty(), header)?;
        let usage = Usage::parse(&header("Subscription-Userinfo"));
        let mut meta = Metadata::read(header);
        let mut raw = Vec::new();
        let mut buf = [0u8; 16384];
        let start = Instant::now();
        loop {
            if start.elapsed() > Duration::from_secs(30)
                || WinHttpReadData(r.0, buf.as_mut_ptr().cast(), buf.len() as u32, &mut n) == 0
            {
                return Err(NET);
            }
            if n == 0 {
                break;
            }
            if raw.len() + n as usize > LIMIT {
                return Err("Ответ сервера больше 2 МБ.");
            }
            raw.extend_from_slice(&buf[..n as usize]);
        }
        String::from_utf8(raw)
            .map(|s| {
                if meta.routing.is_empty() {
                    let decoded = if !s.contains("://") {
                        crate::policy::decode64(&s)
                    } else {
                        None
                    };
                    if let Some(line) = decoded
                        .as_deref()
                        .unwrap_or(&s)
                        .lines()
                        .map(str::trim)
                        .find(|l| l.starts_with("happ://routing/") && l.len() <= 32768)
                    {
                        meta.routing = line.to_owned()
                    }
                }
                (s, usage, meta)
            })
            .map_err(|_| "Ошибка кодировки подписки. Откройте файл в UTF-8.")
    }
}

pub(super) fn fetch(mut entry: Saved, prefs: &Settings, remember: bool) -> Res<Loaded> {
    if entry.source.starts_with("https://") {
        let (body, usage, meta) = download(&entry.source, prefs)?;
        entry.body = Some(body);
        entry.usage = usage;
        entry.meta = meta;
    }
    let list = entry.cached()?;
    entry.count = list.items.len();
    Ok(Loaded {
        list,
        entry: Some(entry),
        remember,
    })
}
impl Ui {
    pub(super) fn import_error(
        self,
        s: &mut State,
        error: &'static str,
        request: Option<(String, bool)>,
    ) {
        self.message(error);
        let Some((source, remember)) = request else {
            return;
        };
        let Some(host) = url::Url::parse(&source)
            .ok()
            .and_then(|u| u.host_str().map(str::to_owned))
        else {
            return;
        };
        if error == NEED_ID && !s.opts.device {
            let q=format!("{host} требует ID установки (x-hwid).\n\nВключить «Сообщать ID установки» для HTTPS-подписок и повторить запрос? Для каждого домена используется свой постоянный ID. Это может занять место в лимите устройств.\n\nНастройки → Подписки позволяет отключить отправку.");
            if unsafe {
                MessageBoxW(
                    self.0,
                    wide(&q).as_ptr(),
                    w!("Лето · Запрос ID"),
                    MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2,
                )
            } == IDYES
            {
                match options::enable_device(&mut s.opts) {
                    Ok(()) => self.import_source(s, source, remember),
                    Err(e) => self.message(e),
                }
            }
        } else if matches!(error, LIMIT_REACHED | LIMIT_NO_ID | ID_REJECTED) {
            let info=match error {
                LIMIT_REACHED => "ID установки отправлен. Сервер сообщил, что мест для новых устройств нет.",
                LIMIT_NO_ID => "Сервер сообщил о лимите. ID не отправлялся. Проверьте привязки в кабинете и настройку «Подписки → Сообщать ID установки».",
                _ => "Сервер не распознал переданный ID. Уточните у поддержки, принимает ли провайдер этот клиент.",
            };
            let steps = if error == ID_REJECTED {
                ""
            } else {
                "\n\nДругой клиент или ПК может занимать отдельное место. Удалите ненужную привязку у провайдера или обратитесь в поддержку, затем повторите загрузку. Удаление ссылки из «Лета» место не освобождает."
            };
            let msg = format!("{host}\n\n{info}{steps}\n\nСохранённые подписки не изменены.");
            unsafe {
                MessageBoxW(
                    self.0,
                    wide(&msg).as_ptr(),
                    w!("Лето · Подписка не загружена"),
                    MB_OK | MB_ICONINFORMATION,
                );
            }
        }
    }
    pub(super) fn subscription_details(self, s: &State) {
        let Some(e) = &s.entry else { return };
        let m = &e.meta;
        let mut text = format!("{}\n{}\n", e.title(), e.usage.brief());
        if let Some(end) = e.usage.expiry_local() {
            text.push_str(&format!("Окончание: {end} (местное время)\n"));
        }
        if m.hours > 0 {
            text.push_str(&format!(
                "\nИнтервал обновления: {} ч. · {}\n",
                m.hours,
                if !s.opts.update {
                    "выключено"
                } else if s.persisted {
                    "включено"
                } else {
                    "только для сохранённых"
                }
            ))
        }
        if !m.announce.is_empty() {
            text.push_str(&format!("\nОбъявление:\n{}\n", m.announce))
        }
        if !m.support.is_empty() {
            text.push_str(&format!("\nПоддержка: {}\n", m.support))
        }
        if !m.routing.is_empty() {
            let r = crate::policy::routing(&m.routing);
            text.push_str(&format!(
                "\nПравила провайдера: {} · пропущено: {} · {}\n",
                r.rules.len(),
                r.skipped,
                if s.opts.routes {
                    "включены"
                } else {
                    "выключены"
                }
            ));
            for rule in r.rules.iter().take(12) {
                text.push_str(&format!("\n{rule}"))
            }
        }
        unsafe {
            MessageBoxW(
                self.0,
                wide(&text).as_ptr(),
                w!("Лето · Подписка"),
                MB_OK | MB_ICONINFORMATION,
            );
        }
    }
    pub(super) fn plan_update(self, s: &State, retry: bool) {
        unsafe {
            KillTimer(self.0, 8);
        }
        if !s.opts.update || !s.persisted || s.update.is_some() || s.pending.is_some() {
            return;
        }
        let Some(entry) = s
            .entry
            .as_ref()
            .filter(|e| e.source.starts_with("https://"))
        else {
            return;
        };
        let Some(delay) = entry.meta.delay(crate::policy::now()) else {
            return;
        };
        let seconds = if retry {
            900
        } else {
            delay.clamp(5, 2_000_000)
        };
        unsafe {
            SetTimer(self.0, 8, (seconds * 1000) as u32, None);
        }
    }
    pub(super) fn update_due(self, s: &mut State) {
        unsafe {
            KillTimer(self.0, 8);
        }
        if !s.opts.update || !s.persisted || s.update.is_some() || s.pending.is_some() {
            return;
        }
        let Some(e) = s.entry.clone().filter(|e| e.source.starts_with("https://")) else {
            return;
        };
        if e.meta.delay(crate::policy::now()) != Some(0) {
            self.plan_update(s, false);
            return;
        }
        if s.pending.is_some() || s.checks.is_some() || s.chat.is_some() || s.pings.is_some() {
            self.plan_update(s, true);
            return;
        }
        let opts = s.opts.clone();
        s.update = Some(job(self, UPDATED, move || fetch(e, &opts, true)));
    }
    pub(super) fn updated(self, s: &mut State) {
        let Some(rx) = s.update.as_ref() else { return };
        let Ok(value) = rx.try_recv() else { return };
        s.update = None;
        match value {
            Ok(mut v)
                if s.pending.is_none()
                    && v.entry.as_ref().map(|e| &e.source)
                        == s.entry.as_ref().map(|e| &e.source) =>
            {
                if s.engine.is_some() {
                    // The running core keeps its original routes. Publish quota
                    // and expiry now; do not make a long session freeze the clock.
                    self.flush(s);
                    let (Some(cur), Some(fresh)) = (&s.entry, v.entry.take()) else {
                        return;
                    };
                    let merged = refreshed(cur, fresh);
                    if s.persisted {
                        let result = s.library.with_import(merged.clone(), true).and_then(|lib| {
                            save(&lib)?;
                            s.library = lib;
                            Ok(())
                        });
                        if let Err(e) = result {
                            self.message(e);
                            self.plan_update(s, true);
                            return;
                        }
                    }
                    s.entry = Some(merged.clone());
                    v.entry = Some(merged);
                    s.next_import = Some(v);
                    self.subscription_info(s);
                    self.set(120, "Срок и трафик обновлены · серверы после отключения.");
                    self.plan_update(s, false);
                } else if s.checks.is_none() && s.chat.is_none() && s.pings.is_none() {
                    s.next_import = Some(v);
                    self.apply_update(s)
                } else {
                    self.plan_update(s, true)
                }
            }
            Err(error) => {
                self.set(120, error);
                self.plan_update(s, true);
            }
            _ => self.plan_update(s, true),
        }
    }
    pub(super) fn apply_update(self, s: &mut State) {
        let Some(mut loaded) = s.next_import.take() else {
            return;
        };
        self.flush(s);
        if let (Some(new), Some(old)) = (&mut loaded.entry, &s.entry) {
            if new.source != old.source {
                return;
            }
            new.excluded = old.excluded.clone();
            new.excluded_nodes = old.excluded_nodes.clone();
            new.stars = old.stars.clone();
            new.choice = old.choice.clone();
            new.mode = old.mode;
            new.tun = old.tun;
        }
        s.entry = loaded.entry;
        self.apply_list(s, loaded.list);
        if !s.persisted {
            self.subscription_info(s);
            self.message("Подписка обновлена на время сеанса.");
        } else if let Err(e) = self.persist(s, true) {
            self.message(e)
        } else {
            self.message("Подписка обновлена.")
        }
        self.plan_update(s, false);
    }
    pub(super) fn update_all(self, s: &mut State) {
        if s.batch_update.is_some() || s.pending.is_some() {
            return;
        }
        let targets: Vec<String> = s
            .library
            .entries
            .iter()
            .filter(|e| e.source.starts_with("https://"))
            .map(|e| e.source.clone())
            .collect();
        if targets.is_empty() {
            self.message("Нет сохранённых HTTPS-подписок для обновления.");
            return;
        }
        let prefs = s.opts.clone();
        self.message(&format!("Обновляю подписки (0 из {})…", targets.len()));
        s.batch_update = Some(job(self, ALL_UPDATED, move || {
            targets
                .into_iter()
                .map(|src| {
                    let res = download(&src, &prefs).and_then(|(body, usage, meta)| {
                        let list = profile::parse(&body)?;
                        Ok((body, usage, meta, list.items.len()))
                    });
                    (src, res)
                })
                .collect()
        }));
    }
    pub(super) fn all_updated(self, s: &mut State) {
        let Some(rx) = s.batch_update.as_ref() else {
            return;
        };
        let Ok(results) = rx.try_recv() else {
            return;
        };
        s.batch_update = None;
        let total = results.len();
        let mut ok_count = 0usize;
        let mut active_body: Option<String> = None;
        let active_src = s.entry.as_ref().map(|e| e.source.clone());
        self.flush(s);
        let mut lib = s.library.clone();
        for (src, res) in results {
            if let Ok((body, usage, meta, count)) = res {
                if let Some(i) = lib.index(&src) {
                    lib.entries[i].body = Some(body.clone());
                    lib.entries[i].usage = usage.clone();
                    lib.entries[i].meta = meta.clone();
                    lib.entries[i].count = count;
                    ok_count += 1;
                    if active_src.as_deref() == Some(src.as_str()) {
                        if let Some(cur) = s.entry.as_mut() {
                            cur.body = Some(body.clone());
                            cur.usage = usage;
                            cur.meta = meta;
                            cur.count = count;
                        }
                        active_body = Some(body);
                    }
                }
            }
        }
        if ok_count > 0 {
            if let Err(e) = save(&lib) {
                self.message(e);
                return;
            }
            s.library = lib;
            if let Some(body) = active_body {
                if let Ok(list) = profile::parse(&body) {
                    if s.engine.is_none()
                        && s.checks.is_none()
                        && s.chat.is_none()
                        && s.pings.is_none()
                    {
                        self.save_session_cache(s);
                        self.apply_list(s, list);
                    } else if let Some(cur) = s.entry.clone() {
                        s.next_import = Some(Loaded {
                            list,
                            entry: Some(cur),
                            remember: true,
                        });
                    }
                }
            }
        }
        self.subscription_info(s);
        self.refresh(s);
        self.plan_update(s, false);
        self.message(&format!("Обновлено подписок: {ok_count} из {total}."));
    }
}
fn refreshed(current: &Saved, fresh: Saved) -> Saved {
    Saved {
        body: fresh.body,
        usage: fresh.usage,
        meta: fresh.meta,
        count: fresh.count,
        ..current.clone()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn winhttp_subscription_on_loopback() {
        use std::{
            io::{Read, Write},
            net::TcpListener,
        };
        let body = "socks5://127.0.0.1:12345#Test";
        for (code, flag, device, expected) in [
            (404, "x-hwid-not-supported", false, Some(NEED_ID)),
            (200, "x-hwid-limit", false, Some(LIMIT_NO_ID)),
            (200, "x-hwid-max-devices-reached", true, Some(LIMIT_REACHED)),
            (403, "x-hwid-not-supported", true, Some(ID_REJECTED)),
            (200, "x-hwid-active", true, None),
        ] {
            let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let port = listener.local_addr().unwrap().port();
            let peer = std::thread::spawn(move || {
                let (mut client, _) = listener.accept().unwrap();
                client
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut req = vec![0u8; 8192];
                let mut n = 0;
                while !req[..n].windows(4).any(|p| p == b"\r\n\r\n") {
                    let got = client.read(&mut req[n..]).unwrap();
                    assert_ne!(got, 0);
                    n += got;
                }
                let lines = String::from_utf8_lossy(&req[..n]).to_ascii_lowercase();
                assert_eq!(
                    lines.lines().filter(|l| l.starts_with("x-hwid:")).count(),
                    usize::from(device)
                );
                write!(client,"HTTP/1.1 {code} Test\r\n{flag}: TRUE\r\nSubscription-Userinfo: expire=1800000000; total=1073741824\r\nProfile-Update-Interval: 8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).unwrap();
            });
            let p = Settings {
                device,
                installation: "a".repeat(64),
                ..Default::default()
            };
            let response = unsafe {
                let session = Http::new(WinHttpOpen(
                    w!("Leto/test"),
                    WINHTTP_ACCESS_TYPE_NO_PROXY,
                    null(),
                    null(),
                    0,
                ))
                .unwrap();
                assert_ne!(WinHttpSetTimeouts(session.0, 3000, 3000, 3000, 3000), 0);
                let conn = Http::new(WinHttpConnect(session.0, w!("127.0.0.1"), port, 0)).unwrap();
                let req = Http::new(WinHttpOpenRequest(
                    conn.0,
                    w!("GET"),
                    w!("/"),
                    null(),
                    null(),
                    null(),
                    0,
                ))
                .unwrap();
                send_and_read(&req, &identity(&p, "fixture.example"))
            };
            peer.join().unwrap();
            assert_eq!(response.as_ref().err().copied(), expected, "{code} {flag}");
            if let Ok((raw, usage, meta)) = response {
                assert_eq!(profile::parse(&raw).unwrap().items.len(), 1);
                assert_eq!(meta.hours, 8);
                assert!(usage.expired_at(1800000000));
            }
            println!(
                "WinHTTP {code} {flag} sent={device} result={}",
                expected.unwrap_or("1 server")
            );
        }
    }
    #[test]
    fn live_metadata_changes_preserve_local_edits() {
        let mut old = Saved::from_source("https://example.org/".into());
        old.alias = "Моя подписка".into();
        old.excluded.push("DE".into());
        let mut fresh = Saved::from_source(old.source.clone());
        fresh.usage = Usage::parse("expire=1800000000");
        fresh.meta.hours = 12;
        fresh.body = Some("new".into());
        let updated = refreshed(&old, fresh);
        assert!(updated.usage.expired_at(1800000000));
        assert_eq!(updated.meta.hours, 12);
        assert_eq!(updated.body.as_deref(), Some("new"));
        assert_eq!(updated.alias, old.alias);
        assert_eq!(updated.excluded, old.excluded);
    }
    #[test]
    fn distinguish_access_headers_even_on_http_200_and_404() {
        for code in [200, 403, 404] {
            for name in ["x-hwid-max-devices-reached", "x-hwid-limit"] {
                for sent in [true, false] {
                    assert_eq!(
                        access(
                            code,
                            sent,
                            |k| if k == name || k == "x-hwid-not-supported" {
                                " TrUE ".into()
                            } else {
                                String::new()
                            }
                        ),
                        Err(if sent { LIMIT_REACHED } else { LIMIT_NO_ID })
                    );
                }
            }
            let need = |k: &str| {
                if k == "x-hwid-not-supported" {
                    "true".into()
                } else {
                    String::new()
                }
            };
            assert_eq!(access(code, false, need), Err(NEED_ID));
            assert_eq!(access(code, true, need), Err(ID_REJECTED));
        }
        assert!(access(200, true, |k| if k == "x-hwid-active" {
            "true".into()
        } else {
            "false".into()
        })
        .is_ok());
        assert!(access(404, false, |_| String::new()).is_err());
        assert!(access(302, true, |_| String::new()).is_err());
        assert!(access(429, false, |_| String::new()).is_err());
    }
    #[test]
    fn no_hardware_identifier() {
        let mut s = Settings::default();
        assert_eq!(identity(&s, "one.test"), "");
        s.device = true;
        s.installation = "x".repeat(64);
        let a = identity(&s, "one.test");
        let b = identity(&s, "two.test");
        assert_ne!(a, b);
        assert_eq!(a, identity(&s, "ONE.TEST"));
        assert!(!a.contains(&s.installation));
        assert_eq!(
            a.lines()
                .next()
                .unwrap()
                .strip_prefix("x-hwid: ")
                .unwrap()
                .len(),
            32
        );
    }
}
