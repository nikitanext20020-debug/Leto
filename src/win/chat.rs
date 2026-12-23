//! Manual, account-free ChatGPT service diagnostics. No service result is
//! allowed to influence tunnel status, automatic failover or its schedule.
use super::*;
use checks::{Notice, CHAT};
type Snapshot = (Outcome, Option<Instant>);

pub(super) struct Chat {
    batch: checks::Batch,
    aliases: Vec<Vec<usize>>,
    before: Vec<Snapshot>,
    processed: usize,
    success: usize,
}
impl Chat {
    pub(super) fn caption(&self) -> String {
        format!("Стоп  ·  {} / {}", self.processed, self.before.len())
    }
    fn restore(&self, rows: &mut [Row]) {
        for (r, &(answer, time)) in rows.iter_mut().zip(&self.before) {
            if r.sites[CHAT] == Outcome::Pending {
                r.sites[CHAT] = answer;
                r.site_age[CHAT] = time;
            }
        }
    }
}

impl Ui {
    pub(super) fn stop_chat(self, s: &mut State) {
        if let Some(chat) = s.chat.take() {
            paint::progress(self, None);
            chat.restore(&mut s.rows);
            drop(chat);
            self.set(
                120,
                "Тест ChatGPT остановлен. Готовые результаты сохранены.",
            );
            self.show_list(s);
        }
    }
    pub(super) fn test_chat(self, s: &mut State) {
        if s.chat.is_some() {
            self.stop_chat(s);
            return;
        }
        if s.rows.is_empty()
            || s.pending.is_some()
            || s.qr.is_some()
            || (s.checks.is_some() && !s.background)
        {
            return;
        }
        let Some(runner) = s.runner.clone() else {
            return;
        };
        let aliases = routes::groups(&s.rows, 0..s.rows.len());
        if aliases.len() > 48 {
            let question = format!("Проверить chatgpt.com через все серверы?\n\nРазных маршрутов: {}. Проверка выполняется по четыре маршрута одновременно. Её можно остановить в любой момент.",aliases.len());
            if unsafe {
                MessageBoxW(
                    self.0,
                    wide(&question).as_ptr(),
                    w!("Лето · Проверка ChatGPT"),
                    MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2,
                )
            } != IDYES
            {
                return;
            }
        }
        let before = s
            .rows
            .iter_mut()
            .map(|r| {
                let v = (r.sites[CHAT], r.site_age[CHAT].take());
                r.sites[CHAT] = Outcome::Pending;
                v
            })
            .collect();
        let batch = routes::launch(
            s,
            runner,
            &aliases,
            Plan::Only(CHAT),
            Wake::window(self.0, CHAT_READY),
        );
        s.chat = Some(Chat {
            batch,
            aliases,
            before,
            processed: 0,
            success: 0,
        });
        s.sort = Sort::Site(CHAT, true);
        paint::progress(self, Some((0, s.rows.len())));
        self.set(120, "Проверяю chatgpt.com через каждый сервер…");
        self.show_list(s);
    }
    pub(super) fn chat_tick(self, s: &mut State) {
        let Some(chat) = s.chat.as_mut() else {
            return;
        };
        let mut done = false;
        let mut error = None;
        for notice in chat.batch.inbox.drain() {
            match notice {
                Notice::Result { row, report } => {
                    let now = Instant::now();
                    let answer = report[CHAT];
                    for &id in &chat.aliases[row] {
                        s.rows[id].sites[CHAT] = answer;
                        s.rows[id].site_age[CHAT] = Some(now);
                        chat.processed += 1;
                        chat.success += usize::from(answer.millis().is_some());
                    }
                }
                Notice::Ping { .. } | Notice::Speed { .. } => continue,
                Notice::Error(e) => {
                    error = Some(e);
                    done = true;
                }
                Notice::Finished => done = true,
            }
        }
        if !done {
            self.set(141, &chat.caption());
            self.set(
                120,
                &format!(
                    "ChatGPT  ·  Проверено {} из {}",
                    chat.processed,
                    chat.before.len()
                ),
            );
            let progress = (chat.processed, chat.before.len());
            paint::progress(self, Some(progress));
            self.repaint_list_coalesced(s, false);
            return;
        }
        let chat = s.chat.take().unwrap();
        paint::progress(self, None);
        chat.restore(&mut s.rows);
        if let Some(e) = error {
            self.set(120, &format!("ChatGPT  ·  {e}"));
        } else {
            self.set(
                120,
                &format!(
                    "ChatGPT  ·  Сайт доступен через {} из {} серверов",
                    chat.success, chat.processed
                ),
            );
        }
        self.show_list(s);
        if matches!(s.sort, Sort::Site(CHAT, _)) {
            self.send(106, LB_SETTOPINDEX, 0, 0);
        }
    }
}
