use super::*;
use std::collections::BTreeMap;
fn country<'a>(s: &'a State, r: &'a Row) -> &'a str {
    if r.country.index < 0 {
        if let Some(name) = s.entry.as_ref().and_then(|e| e.excluded_nodes.get(&r.id)) {
            return name;
        }
    }
    r.country.name
}
pub(super) fn separate(s: &mut State) {
    // No exclusions is the common case. Don't rebuild both vectors when
    // nothing was previously hidden and there is nothing to hide.
    if s.excluded.is_empty() && s.hidden.is_empty() {
        s.selected = s
            .selected
            .filter(|&i| i < s.rows.len())
            .or_else(|| (!s.rows.is_empty()).then_some(0));
        return;
    }
    let choice = s.selected.and_then(|i| s.rows.get(i)).map(|r| r.id.clone());
    let mut all = std::mem::take(&mut s.items)
        .into_iter()
        .zip(std::mem::take(&mut s.rows))
        .collect::<Vec<_>>();
    all.append(&mut s.hidden);
    all.sort_by_key(|(_, r)| r.position);
    for (p, r) in all {
        let c = country(s, &r);
        if s.excluded.iter().any(|x| x == c) {
            s.hidden.push((p, r));
        } else {
            s.items.push(p);
            s.rows.push(r);
        }
    }
    s.selected = s
        .rows
        .iter()
        .position(|r| Some(&r.id) == choice.as_ref())
        .or_else(|| (!s.rows.is_empty()).then_some(0));
}
impl Ui {
    pub(super) fn partition(self, s: &mut State) {
        separate(s);
        self.set(
            143,
            &if s.hidden.is_empty() {
                "Страны ▾".into()
            } else {
                format!("Скрыто: {} ▾", s.hidden.len())
            },
        );
    }
    pub(super) fn countries(self, s: &mut State) {
        if s.engine.is_some() || s.pending.is_some() {
            return;
        }
        let mut counts = BTreeMap::<String, usize>::new();
        for row in s.rows.iter().chain(s.hidden.iter().map(|(_, r)| r)) {
            *counts.entry(country(s, row).to_owned()).or_default() += 1;
        }
        for c in &s.excluded {
            counts.entry(c.clone()).or_default();
        }
        let mut draft = s.excluded.clone();
        unsafe {
            loop {
                let menu = CreatePopupMenu();
                if menu.is_null() {
                    return;
                }
                AppendMenuW(menu, MF_GRAYED, 0, w!("✓  Участвуют в проверках"));
                AppendMenuW(menu, MF_STRING, 1, w!("Применить"));
                AppendMenuW(menu, MF_STRING, 2, w!("Вернуть все страны"));
                AppendMenuW(menu, MF_SEPARATOR, 0, null());
                for (i, (name, n)) in counts.iter().enumerate() {
                    let flag = if draft.contains(name) { 0 } else { MF_CHECKED };
                    AppendMenuW(
                        menu,
                        MF_STRING | flag,
                        i + 3,
                        wide(&format!("{name}    ·    {n}")).as_ptr(),
                    );
                }
                let mut rect = RECT::default();
                GetWindowRect(GetDlgItem(self.0, 143), &mut rect);
                let cmd = TrackPopupMenu(
                    menu,
                    TPM_RETURNCMD | TPM_NONOTIFY,
                    rect.left,
                    rect.bottom,
                    0,
                    self.0,
                    null(),
                );
                DestroyMenu(menu);
                match cmd {
                    0 => return,
                    1 => break,
                    2 => draft.clear(),
                    n => {
                        if let Some(c) = counts.keys().nth((n - 3) as usize) {
                            if draft.contains(c) {
                                draft.retain(|v| v != c)
                            } else {
                                draft.push(c.clone());
                            }
                        }
                    }
                }
            }
        }
        if draft == s.excluded {
            return;
        }
        self.stop_chat(s);
        self.web_cancel(s);
        self.ping_stop(s);
        s.excluded = draft;
        if let Some(e) = &mut s.entry {
            e.excluded = s.excluded.clone();
            e.excluded_nodes.retain(|_, name| e.excluded.contains(name));
            for r in s.rows.iter().chain(s.hidden.iter().map(|(_, r)| r)) {
                if e.excluded.iter().any(|x| x == r.country.name) {
                    e.excluded_nodes.insert(r.id.clone(), r.country.name.into());
                }
            }
        }
        self.partition(s);
        self.show_list(s);
        self.reveal(s);
        self.changed(s);
        self.flush(s);
        self.set(
            120,
            &format!(
                "В проверках: {}   ·   Исключено серверов: {}",
                s.items.len(),
                s.hidden.len()
            ),
        );
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_exclusions_reuses_rows_and_keeps_favorite_alias() {
        let mut s = State {
            items: profile::parse("socks5://127.0.0.1:91#DE\nsocks5://127.0.0.1:91#NL")
                .unwrap()
                .items,
            ..Default::default()
        };
        table::init_rows(&mut s);
        let mut e = Saved::default();
        e.stars.push(s.rows[1].id.clone());
        e.choice = Some(s.rows[1].id.clone());
        s.entry = Some(e);
        table::init_rows(&mut s);
        let before = (s.items.as_ptr(), s.rows.as_ptr());
        separate(&mut s);
        assert_eq!(before, (s.items.as_ptr(), s.rows.as_ptr()));
        assert!(s.rows[1].favorite && !s.rows[0].favorite);
        assert_eq!(s.selected, Some(1));
        s.selected = Some(99);
        separate(&mut s);
        assert_eq!(s.selected, Some(0));
    }
    #[test]
    fn excluded_never_enter_probe_or_reserve_inputs() {
        let items = profile::parse(
            "socks5://127.0.0.1:91#DE\nsocks5://127.0.0.1:92#NL\nsocks5://127.0.0.1:93#DE",
        )
        .unwrap()
        .items;
        let mut s = State {
            items,
            ..Default::default()
        };
        s.rows = s.items.iter().map(Row::new).collect();
        for (i, r) in s.rows.iter_mut().enumerate() {
            r.position = i;
        }
        s.excluded.push("Германия".into());
        separate(&mut s);
        assert_eq!(s.items.len(), 1);
        assert_eq!(s.rows[0].country.code, "NL");
        assert_eq!(routes::groups(&s.rows, 0..s.rows.len()).len(), 1);
        s.excluded.push("Нидерланды".into());
        separate(&mut s);
        assert!(s.items.is_empty() && s.selected.is_none());
        s.excluded.clear();
        separate(&mut s);
        assert_eq!(s.rows.len(), 3);
        assert_eq!(s.rows[1].country.code, "NL");
    }
}
