use super::*;
use windows_sys::Win32::Graphics::Gdi::InvalidateRect;

thread_local! {
    static REPAINT_ARMED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn ordered_ping_scope(total: usize, visible: &[usize], scope: Option<Vec<usize>>) -> Vec<usize> {
    if let Some(ids) = scope {
        return ids;
    }
    let mut out = Vec::with_capacity(total);
    let mut seen = vec![false; total];
    for &i in visible {
        if i < total && !seen[i] {
            seen[i] = true;
            out.push(i);
        }
    }
    for (i, &already) in seen.iter().enumerate() {
        if !already {
            out.push(i);
        }
    }
    out
}
pub(super) fn init_rows(s: &mut State) {
    s.rows = s.items.iter().map(Row::new).collect();
    // Keep different named aliases selectable when the subscription repeats an endpoint.
    let mut seen = std::collections::BTreeMap::new();
    for (position, r) in s.rows.iter_mut().enumerate() {
        r.position = position;
        let n = seen.entry(r.id.clone()).or_insert(0);
        *n += 1;
        if *n > 1 {
            r.id.push_str(&format!("-{n}"))
        }
    }
    let mut choice = None;
    if let Some(entry) = s.entry.as_ref() {
        let stars: std::collections::HashSet<&str> =
            entry.stars.iter().map(String::as_str).collect();
        for (i, r) in s.rows.iter_mut().enumerate() {
            r.favorite = !stars.is_empty() && stars.contains(r.id.as_str());
            if entry.choice.as_ref() == Some(&r.id) {
                choice = Some(i);
            }
        }
        if let Some(&(sort, fav, work)) = s.sub_view.get(&entry.source) {
            s.sort = sort;
            s.favorites = fav;
            s.working = work;
        }
    }
    for r in &mut s.rows {
        if let Some(cached) = s.cache.get(&r.id) {
            r.speed = cached.speed;
            r.delay = cached.delay;
            r.ping = cached.ping;
            r.ping_at = cached.ping_at;
            r.sites = cached.sites;
            r.checked_at = cached.checked_at;
            r.site_age = cached.site_age;
            if let Some(ip) = cached.ip {
                r.resolve_location(ip);
            }
        }
    }
    s.selected = choice.or_else(|| (!s.rows.is_empty()).then_some(0));
}
impl Ui {
    pub(super) fn populate(self, s: &mut State) {
        init_rows(s);
        self.checked(129, s.favorites);
        self.checked(130, s.working);
        self.partition(s);
        self.show_list(s);
        self.reveal(s);
    }
    pub(super) fn summary_refresh(self, s: &State) {
        self.summary(s);
        self.refresh(s);
    }
    fn summary(self, s: &State) {
        let row = s.actual.or(s.selected).and_then(|i| s.rows.get(i));
        self.set(
            128,
            if row.is_some_and(|r| r.favorite) {
                "В избранном"
            } else {
                "В избранное"
            },
        );
        unsafe {
            InvalidateRect(GetDlgItem(self.0, 119), null(), 0);
        }
    }
    pub(super) fn star(self, s: &mut State) {
        if let Some(row) = s.actual.or(s.selected).and_then(|i| s.rows.get_mut(i)) {
            row.favorite = !row.favorite;
            self.changed(s);
            self.show_list(s);
        }
    }
    pub(super) fn select(self, s: &mut State) {
        if let Some(&id) = s.ids.get(self.send(106, LB_GETCURSEL, 0, 0) as usize) {
            if s.engine.is_some() {
                s.preview = Some(id).filter(|v| Some(*v) != s.actual.or(s.selected));
                if let Some(i) = s.preview {
                    self.set(
                        120,
                        &format!("Выбран: {}  ·  VPN пока не переключён", s.rows[i].name),
                    );
                } else {
                    self.set(120, "Выбран текущий сервер.");
                }
                self.refresh(s);
                return;
            }
            s.selected = Some(id);
            self.summary(s);
            self.changed(s);
        }
    }
    pub(super) fn reveal(self, s: &State) {
        let Some(pos) = s
            .ids
            .iter()
            .position(|&i| Some(i) == s.preview.or(s.actual).or(s.selected))
        else {
            return;
        };
        self.send(106, LB_SETTOPINDEX, pos.saturating_sub(3), 0);
    }
    pub(super) fn repaint_list(self, s: &State) {
        REPAINT_ARMED.set(false);
        unsafe {
            KillTimer(self.0, 9);
        }
        if s.tray {
            return;
        }
        self.summary(s);
        unsafe {
            InvalidateRect(GetDlgItem(self.0, 106), null(), 0);
        }
    }
    pub(super) fn repaint_list_coalesced(self, s: &State, immediate: bool) {
        if s.tray {
            return;
        }
        if immediate {
            self.repaint_list(s);
        } else if !REPAINT_ARMED.replace(true) {
            unsafe {
                SetTimer(self.0, 9, 28, None);
            }
        }
    }
    pub(super) fn show_list(self, s: &mut State) {
        let mut q = [0u16; 130];
        let n = unsafe { GetDlgItemTextW(self.0, 116, q.as_mut_ptr(), 130) };
        let query = String::from_utf16_lossy(&q[..n as usize]);
        s.ids = servers::filtered(&s.rows, &query, s.sort, s.favorites, s.working);
        let total = s.rows.len();
        let count = s.ids.len();
        self.set(
            105,
            &if count == total {
                format!("Серверы   {total}")
            } else {
                format!("Серверы   {count} / {total}")
            },
        );
        for (id, label, sort) in [
            (117, "Сервер", Sort::Country(true)),
            (118, "Задержка", Sort::Tunnel(true)),
            (124, "Скорость", Sort::Speed(true)),
            (126, "ChatGPT", Sort::Site(2, true)),
        ] {
            let arrow = if s.sort == sort || (s.sort == Sort::Best && id == 118) {
                "↑"
            } else if s.sort == reverse(sort) {
                "↓"
            } else {
                ""
            };
            self.set(id, format!("{label}  {arrow}").trim_end());
        }
        let top = self.send(106, LB_GETTOPINDEX, 0, 0).max(0) as usize;
        self.send(106, WM_SETREDRAW, 0, 0);
        if self.send(106, LB_GETCOUNT, 0, 0) != count as isize {
            self.send(106, LB_SETCOUNT, count, 0);
        }
        if s.preview
            .is_some_and(|id| !s.ids.contains(&id) || Some(id) == s.actual.or(s.selected))
        {
            s.preview = None;
        }
        let pos = s
            .ids
            .iter()
            .position(|&id| s.preview.or(s.actual).or(s.selected) == Some(id))
            .unwrap_or(usize::MAX);
        self.send(106, LB_SETCURSEL, pos, 0);
        self.send(106, LB_SETTOPINDEX, top.min(count.saturating_sub(1)), 0);
        self.send(106, WM_SETREDRAW, 1, 0);
        self.set(
            121,
            if total == 0 && !s.hidden.is_empty() {
                "Все страны скрыты"
            } else if total == 0 {
                "Добавьте подписку"
            } else if s.working {
                "Нет доступных серверов"
            } else {
                "Нет совпадений"
            },
        );
        unsafe {
            ShowWindow(
                GetDlgItem(self.0, 121),
                if count == 0 { SW_SHOWNA } else { SW_HIDE },
            );
            let list = GetDlgItem(self.0, 106);
            ShowWindow(list, if count > 0 { SW_SHOWNA } else { SW_HIDE });
            InvalidateRect(list, null(), 1);
        }
        self.summary(s);
        self.refresh(s);
    }
    pub(super) fn sort(self, s: &mut State, id: i32) {
        let base = match id {
            117 => Sort::Country(true),
            118 => Sort::Tunnel(true),
            124 => Sort::Speed(false),
            _ => Sort::Site(checks::CHAT, true),
        };
        s.sort = if s.sort == base || (id == 118 && s.sort == Sort::Best) {
            reverse(base)
        } else {
            base
        };
        self.show_list(s);
        if id == 124 {
            self.set(120, "«Выбрать лучший» сравнит измеренные скорости.");
        }
        if matches!(s.sort, Sort::Site(..)) && s.checks.is_none() && s.chat.is_none() {
            self.set(120, "«Выбрать лучший» сравнит ответы chatgpt.com.");
        }
    }
    pub(super) fn ping_start(self, s: &mut State) {
        self.ping_subset(s, None);
    }
    pub(super) fn ping_subset(self, s: &mut State, scope: Option<Vec<usize>>) {
        if s.pings.is_some() {
            self.ping_stop(s);
            if scope.is_none() {
                return;
            }
        }
        if s.rows.is_empty()
            || s.checks.is_some()
            || s.chat.is_some()
            || s.pending.is_some()
            || s.qr.is_some()
        {
            return;
        }
        let ids = ordered_ping_scope(s.items.len(), &s.ids, scope);
        if ids.is_empty() || ids.iter().any(|&i| i >= s.rows.len()) {
            return;
        }
        let opts = &s.opts.ping;
        let batch_size = opts.workers.clamp(1, 12);
        let wake = Wake::window(self.0, PING_READY);
        let (source, waves, label) = if opts.method.via() {
            let Some(runner) = s.runner.clone() else {
                return self.message("Дождитесь проверки файлов ядра.");
            };
            let target = match opts.target() {
                Ok(t) => t,
                Err(e) => return self.message(e),
            };
            let label = format!("{} · {}", opts.method.label(), target.hostname());
            let aliases = routes::groups(&s.rows, ids.iter().copied());
            let waves = routes::proxy_waves(s, &aliases, batch_size);
            let batch = routes::launch(
                s,
                runner,
                &aliases,
                Plan::Ping(std::sync::Arc::new(target)),
                wake,
            );
            (ping::Source::Proxy { batch, aliases }, waves, label)
        } else {
            let bypass = (s.engine.is_some() && s.opts.mode.tun()) || ping::leto_tun_active();
            let batch = ping::begin(&s.items, &ids, opts, bypass, wake);
            let waves = batch.waves.clone();
            (
                ping::Source::Direct(batch),
                waves,
                format!("{} · до узла", opts.method.label()),
            )
        };
        let before = ids
            .iter()
            .map(|&i| {
                let r = &s.rows[i];
                (r.delay, r.ping, r.ping_at)
            })
            .collect::<Vec<_>>();
        let mut pos_by_row = vec![usize::MAX; s.rows.len()];
        for (slot, &i) in ids.iter().enumerate() {
            pos_by_row[i] = slot;
        }
        if let Some(first_wave) = waves.first() {
            for &i in first_wave {
                let r = &mut s.rows[i];
                r.delay = Delay::Waiting;
                r.ping = Default::default();
                r.ping_at = None;
            }
        }
        let wave_total = waves.len().max(1);
        let status_line = if wave_total > 1 {
            format!(
                "Пачка 1/{wave_total} · проверено 0 из {}  ·  {label}",
                ids.len()
            )
        } else {
            format!("Проверяю {} серверов  ·  {label}", ids.len())
        };
        self.set(120, &status_line);
        paint::progress(self, Some((0, ids.len())));
        let len = ids.len();
        s.pings = Some(ping::Job {
            source,
            scope: ids,
            pos_by_row,
            before,
            answered: vec![false; len],
            waves,
            wave_cursor: 0,
            processed: 0,

            label,
            started_paint: false,
        });
        self.repaint_list(s);
        self.refresh(s);
    }
    pub(super) fn ping_stop(self, s: &mut State) {
        self.ping_finish(s, true, None);
    }
    fn ping_finish(self, s: &mut State, stopped: bool, error: Option<&str>) {
        let Some(batch) = s.pings.take() else { return };
        paint::progress(self, None);
        let total = batch.scope.len();
        let samples = finish_batched_scope(
            &mut s.rows,
            &batch.scope,
            &batch.before,
            Some(&batch.answered),
        );
        let complete = !stopped && error.is_none() && batch.processed == total;

        let label = if let Some(e) = error {
            format!("Пинг · {e}")
        } else if !complete {
            format!(
                "Остановлено · проверено {} из {total} · остальные без изменений",
                batch.processed
            )
        } else {
            let best = samples
                .iter()
                .min()
                .map(|&v| format!("  ·  лучший {}", Outcome::Ok(v).label()))
                .unwrap_or_default();
            format!(
                "Ответили {} из {total}{best}  ·  {}",
                samples.len(),
                batch.label
            )
        };
        drop(batch);
        self.set(120, &label);
        self.show_list(s);
    }
    pub(super) fn ping_tick(self, s: &mut State) {
        let Some(b) = s.pings.as_mut() else { return };
        let (replies, done, error) = b.drain();
        let now = Instant::now();
        for reply in replies {
            for i in reply.ids {
                let r = &mut s.rows[i];
                if let Some(ip) = reply.ip {
                    r.resolve_location(ip)
                }
                r.delay = reply.delay;
                r.ping = reply.stats;
                r.ping_at = Some(now);
                let slot = b.pos_by_row.get(i).copied().unwrap_or(usize::MAX);
                if slot < b.answered.len() && !b.answered[slot] {
                    b.answered[slot] = true;
                    b.processed += 1;
                }
            }
        }
        if done {
            self.ping_finish(s, false, error)
        } else {
            let mut wave_advanced = false;
            while b.wave_cursor + 1 < b.waves.len()
                && b.waves[b.wave_cursor].iter().all(|&id| {
                    let slot = b.pos_by_row.get(id).copied().unwrap_or(usize::MAX);
                    slot >= b.answered.len() || b.answered[slot]
                })
            {
                b.wave_cursor += 1;
                wave_advanced = true;
                for &id in &b.waves[b.wave_cursor] {
                    let slot = b.pos_by_row.get(id).copied().unwrap_or(usize::MAX);
                    if slot < b.answered.len() && !b.answered[slot] {
                        let r = &mut s.rows[id];
                        r.delay = Delay::Waiting;
                        r.ping = Default::default();
                        r.ping_at = None;
                    }
                }
            }
            let wave_total = b.waves.len().max(1);
            let status_line = if wave_total > 1 {
                format!(
                    "Пачка {}/{wave_total} · проверено {} из {}  ·  {}",
                    b.wave_cursor + 1,
                    b.processed,
                    b.scope.len(),
                    b.label
                )
            } else {
                format!(
                    "Проверено {} из {}  ·  {}",
                    b.processed,
                    b.scope.len(),
                    b.label
                )
            };
            self.set(120, &status_line);
            let immediate = !b.started_paint || wave_advanced;
            b.started_paint = true;
            let progress = (b.processed, b.scope.len());
            paint::progress(self, Some(progress));
            self.repaint_list_coalesced(s, immediate);
        }
    }
}
// Only answers from this invocation count. Do not lose the old times for
// profiles which were still queued or untouched when the user stopped the batch.
fn finish_batched_scope(
    rows: &mut [Row],
    ids: &[usize],
    before: &[(Delay, PingStats, Option<Instant>)],
    answered: Option<&[bool]>,
) -> Vec<u32> {
    ids.iter()
        .zip(before)
        .enumerate()
        .filter_map(|(slot, (&i, &old))| {
            let r = &mut rows[i];
            let done = answered.is_none_or(|mask| mask.get(slot).copied().unwrap_or(false));
            if !done || r.delay == Delay::Waiting {
                (r.delay, r.ping, r.ping_at) = old;
                None
            } else {
                r.delay.millis()
            }
        })
        .collect()
}
#[cfg(test)]
fn finish_scope(
    rows: &mut [Row],
    ids: &[usize],
    before: &[(Delay, PingStats, Option<Instant>)],
) -> Vec<u32> {
    finish_batched_scope(rows, ids, before, None)
}
fn reverse(sort: Sort) -> Sort {
    match sort {
        Sort::Country(v) => Sort::Country(!v),
        Sort::Speed(v) => Sort::Speed(!v),
        Sort::Tunnel(v) => Sort::Tunnel(!v),
        Sort::Site(i, v) => Sort::Site(i, !v),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn subset_excludes_cached_answers_and_restores_cancelled() {
        let l = profile::parse("socks5://127.0.0.1:91#DE\nsocks5://127.0.0.1:92#NL").unwrap();
        let mut rows: Vec<_> = l.items.iter().map(Row::new).collect();
        rows[0].delay = Delay::Tcp(5);
        rows[1].delay = Delay::Failed;
        let old = (Delay::Tcp(47), PingStats::default(), Some(Instant::now()));
        assert!(finish_scope(&mut rows, &[1], &[old]).is_empty());
        rows[1].delay = Delay::Waiting;
        assert!(finish_scope(&mut rows, &[1], &[old]).is_empty());
        assert_eq!((rows[1].delay, rows[1].ping, rows[1].ping_at), old);
        rows[1].delay = Delay::Tcp(99);
        assert_eq!(finish_scope(&mut rows, &[1], &[old]), [99]);

        // Unstarted future batch rows keep cached delays untouched and are excluded on stop.
        let t0 = Some(Instant::now());
        let old0 = (Delay::Tcp(18), PingStats::default(), t0);
        let old1 = (Delay::Tcp(47), PingStats::default(), t0);
        rows[0].delay = Delay::Tcp(12); // finished in Wave 1
        rows[1].delay = Delay::Tcp(47); // never started (Wave 2)
        let got = finish_batched_scope(&mut rows, &[0, 1], &[old0, old1], Some(&[true, false]));
        assert_eq!(got, [12]);
        assert_eq!(rows[0].delay, Delay::Tcp(12));
        assert_eq!((rows[1].delay, rows[1].ping, rows[1].ping_at), old1);

        // Visible rows are prioritized ahead of filtered-out rows in full-list ping scope.
        assert_eq!(ordered_ping_scope(5, &[3, 1], None), vec![3, 1, 0, 2, 4]);
    }
}
