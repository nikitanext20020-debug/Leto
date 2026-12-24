//! Brings a working connection back after a failure. Nothing here polls: one-shot
//! timers exist only between a crash and the next attempt.
use super::*;

const RETRY: usize = 12;
const DELAYS: [u32; 3] = [2, 10, 30];
const SETTLED: u64 = 60;
const MOVE_PAUSE: Duration = Duration::from_secs(600);

#[derive(Default)]
pub(super) struct Recovery {
    /// The VPN has worked since the user connected and was not turned off.
    pub(super) wanted: bool,
    pub(super) waiting: bool,
    pub(super) lock: Option<guard::Lock>,
    attempts: usize,
    moved: Option<Instant>,
    note: Option<String>,
}
impl Recovery {
    fn next(&mut self, uptime: u64) -> Option<(usize, u32)> {
        if uptime >= SETTLED {
            self.attempts = 0;
        }
        let secs = *DELAYS.get(self.attempts)?;
        self.attempts += 1;
        Some((self.attempts, secs))
    }
    fn may_move(&self, now: Instant) -> bool {
        self.moved
            .is_none_or(|t| now.saturating_duration_since(t) >= MOVE_PAUSE)
    }
}
impl State {
    /// Offline, but waiting for a retry or still blocking the internet.
    pub(super) fn held(&self) -> bool {
        self.engine.is_none() && (self.recovery.waiting || self.recovery.lock.is_some())
    }
    pub(super) fn shown(&self) -> Status {
        match (self.held(), self.recovery.waiting) {
            (true, true) => Status::Retrying,
            (true, false) => Status::Blocked,
            _ => self.status,
        }
    }
}
impl Ui {
    pub(super) fn cancel_retry(self, s: &mut State) {
        s.recovery.waiting = false;
        unsafe {
            KillTimer(self.0, RETRY);
        }
    }
    /// The user turned the VPN off: no retries and no blocking afterwards.
    pub(super) fn stop(self, s: &mut State) {
        self.cancel_retry(s);
        s.recovery = Recovery {
            moved: s.recovery.moved,
            ..Default::default()
        };
        self.teardown(s);
    }
    /// The VPN is about to be started again, so the internet stays blocked.
    pub(super) fn pause(self, s: &mut State) {
        self.cancel_retry(s);
        s.recovery.wanted |= s.engine.is_some();
        self.teardown(s);
    }
    pub(super) fn connect_again(self, s: &mut State) {
        s.recovery.attempts = 0;
        self.connect(s, false);
    }
    pub(super) fn arm(self, s: &mut State) -> Res<()> {
        s.recovery.lock = match &s.runner {
            Some(runner) if s.opts.guard && s.opts.mode.tun() => {
                Some(guard::Lock::new(&s.opts, &runner.programs()?)?)
            }
            _ => None,
        };
        Ok(())
    }
    pub(super) fn connect_failed(self, s: &mut State, e: &str) {
        if !s.recovery.wanted {
            s.recovery.lock = None;
        }
        if s.recovery.lock.is_some() {
            self.message(&format!("{e} Интернет заблокирован."));
        } else {
            s.recovery.wanted = false;
            self.message(e);
        }
    }
    pub(super) fn recover(self, s: &mut State, uptime: u64) {
        let blocked = s.recovery.lock.is_some();
        let next = s.recovery.next(uptime);
        let timer = |secs: u32| unsafe { SetTimer(self.0, RETRY, secs * 1000, None) != 0 };
        let text = match next {
            Some((n, secs)) if timer(secs) => {
                s.recovery.waiting = true;
                s.recovery.wanted = true;
                format!(
                    "VPN прервался. Попытка {n} из {} через {secs} с. {}",
                    DELAYS.len(),
                    if blocked {
                        "Интернет заблокирован."
                    } else {
                        "Пока VPN не работает."
                    }
                )
            }
            _ if blocked => {
                "VPN не восстановлен. Интернет заблокирован. «Отключить» снимет блокировку.".into()
            }
            _ => {
                s.recovery.wanted = false;
                "VPN не восстановлен. Подключитесь вручную.".to_string()
            }
        };
        self.message(&text);
        self.refresh(s);
        self.tray_refresh(s);
        if !s.recovery.waiting || next.is_some_and(|(n, _)| n == 1) {
            self.notify(s, "Лето · нет подключения", &text);
        }
        if !s.recovery.waiting && !blocked {
            self.apply_update(s);
        }
    }
    pub(super) fn retry(self, s: &mut State) {
        self.cancel_retry(s);
        if s.engine.is_some() {
            return;
        }
        if s.pending.is_some() || s.qr.is_some() {
            unsafe {
                s.recovery.waiting = SetTimer(self.0, RETRY, 2000, None) != 0;
            }
            return;
        }
        self.connect(s, false);
        if s.engine.is_none() {
            self.recover(s, 0);
        }
    }
    pub(super) fn recovered(self, s: &mut State) {
        s.recovery.wanted = true;
        if let Some(note) = s.recovery.note.take() {
            self.set(120, &note);
        }
        if s.recovery.attempts > 0 && s.uptime.is_some_and(|t| t.elapsed().as_secs() < SETTLED) {
            self.notify(s, "Лето · VPN восстановлен", "Подключение снова работает.");
        }
    }
    /// Leaves a silent server for a reserve that has just answered.
    pub(super) fn failover(self, s: &mut State, choices: &[(usize, u32)]) -> bool {
        let now = Instant::now();
        if !s.opts.failover || s.health.last_ms.is_some() || !s.recovery.may_move(now) {
            return false;
        }
        let Some(old) = s.actual.or(s.selected) else {
            return false;
        };
        let country = s.rows[old].country.name;
        let Some(&(id, _)) = choices
            .iter()
            .min_by_key(|&&(i, ms)| (s.rows[i].country.name != country, ms))
        else {
            return false;
        };
        let text = format!(
            "«{}» не отвечает. Перехожу на «{}».",
            s.rows[old].name, s.rows[id].name
        );
        s.recovery.moved = Some(now);
        self.pause(s);
        s.selected = Some(id);
        self.show_list(s);
        self.reveal(s);
        self.connect_again(s);
        if s.engine.is_none() {
            self.recover(s, 0);
        } else {
            self.set(120, &text);
            s.recovery.note = Some(format!(
                "Сервер сменён: прежний не отвечал  ·  {}",
                s.rows[id].name
            ));
            self.notify(s, "Лето · сервер сменён", &text);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn three_growing_attempts_then_stop() {
        let mut r = Recovery::default();
        assert_eq!(r.next(500), Some((1, 2)));
        assert_eq!(r.next(4), Some((2, 10)));
        assert_eq!(r.next(0), Some((3, 30)));
        assert_eq!(r.next(12), None);
        assert_eq!(r.next(SETTLED), Some((1, 2)));
    }
    #[test]
    fn server_changes_are_rare() {
        let mut r = Recovery::default();
        let t = Instant::now();
        assert!(r.may_move(t));
        r.moved = Some(t);
        assert!(!r.may_move(t + Duration::from_secs(599)));
        assert!(r.may_move(t + MOVE_PAUSE));
    }
    #[test]
    fn waiting_is_visible_and_can_be_cancelled() {
        let mut s = State::default();
        assert!(!s.held());
        assert!(s.shown() == Status::Offline);
        s.recovery.waiting = true;
        assert!(s.held());
        assert!(s.shown() == Status::Retrying);
    }
}
