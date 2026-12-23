use crate::profile::{self, Res};
use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

pub const MAX_BYTES: usize = 12 * 1024 * 1024;
const MAX_ENTRIES: usize = 32;
pub const SAVE: &str = "Не удалось обновить сохранённые профили Windows.";
const FULL: &str = "Хранилище заполнено. Уберите ненужную подписку из сохранённых.";

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Usage {
    used: Option<u64>,
    cap: Option<u64>,
    expire: Option<u64>,
}
impl Usage {
    // Providers normally send Unix seconds. Some clients store modern
    // millisecond timestamps; keep old DPAPI entries readable as well.
    fn end(&self) -> Option<u64> {
        match self.expire? {
            n @ 1..=253_402_300_799 => Some(n),
            n @ 1_000_000_000_000..=9_999_999_999_999 => Some(n / 1000),
            _ => None,
        }
    }
    pub fn expiry_local(&self) -> Option<String> {
        use windows_sys::Win32::{
            Foundation::{FILETIME, SYSTEMTIME},
            System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTimeEx},
        };
        let ticks = (self.end()? + 11_644_473_600) * 10_000_000;
        let ft = FILETIME {
            dwLowDateTime: ticks as u32,
            dwHighDateTime: (ticks >> 32) as u32,
        };
        let mut utc = SYSTEMTIME::default();
        let mut local = SYSTEMTIME::default();
        unsafe {
            if FileTimeToSystemTime(&ft, &mut utc) == 0
                || SystemTimeToTzSpecificLocalTimeEx(std::ptr::null(), &utc, &mut local) == 0
            {
                return None;
            }
        }
        Some(format!(
            "{:02}.{:02}.{:04} {:02}:{:02}:{:02}",
            local.wDay, local.wMonth, local.wYear, local.wHour, local.wMinute, local.wSecond
        ))
    }
    pub fn next_change(&self, now: u64) -> Option<u32> {
        let left = self.end()?.checked_sub(now)?;
        let unit = match left {
            0 => return None,
            1..=59 => return Some(left as u32),
            60..=86_399 => 60,
            _ => 3600,
        };
        // Wake when the displayed whole unit or the three-day warning changes.
        let mut delay = left % unit + 1;
        if left > 3 * 86400 {
            delay = delay.min(left - 3 * 86400);
        }
        Some(delay as u32)
    }
    pub fn parse(header: &str) -> Self {
        let (mut uploaded, mut downloaded, mut cap, mut expire) = (None, None, None, None);
        for part in header.split(';') {
            let Some((key, value)) = part.split_once('=') else {
                continue;
            };
            let Ok(n) = value.trim().parse::<u64>() else {
                continue;
            };
            match key.trim().to_ascii_lowercase().as_str() {
                "upload" => uploaded = Some(n),
                "download" => downloaded = Some(n),
                "total" if n > 0 => cap = Some(n),
                "expire" if n > 0 => expire = Some(n),
                _ => (),
            }
        }
        let used = match (uploaded, downloaded) {
            (None, None) => None,
            (a, b) => a.unwrap_or(0).checked_add(b.unwrap_or(0)),
        };
        Self { used, cap, expire }
    }
    pub fn expired_at(&self, now: u64) -> bool {
        self.end().is_some_and(|t| t <= now)
    }
    pub fn exhausted(&self) -> bool {
        matches!((self.used, self.cap), (Some(u), Some(c)) if c > 0 && u >= c)
    }
    pub fn critical(&self) -> bool {
        self.expired_at(now_secs()) || self.exhausted()
    }
    pub fn warning(&self) -> bool {
        let now = now_secs();
        self.expired_at(now)
            || self.exhausted()
            || self
                .end()
                .is_some_and(|t| t > now && (t - now) <= 3 * 86400)
            || self.ratio().is_some_and(|r| r >= 0.85)
    }
    pub fn ratio(&self) -> Option<f32> {
        let (used, cap) = (self.used?, self.cap?);
        if cap == 0 {
            return None;
        }
        Some(((used as f64 / cap as f64) as f32).clamp(0.0, 1.0))
    }
    fn brief_at(&self, now: u64) -> String {
        let mut parts = vec![];
        if let Some(t) = self.end() {
            parts.push(match t.saturating_sub(now) {
                0 => "Срок истёк".into(),
                1..=59 => "Меньше минуты".into(),
                n @ 60..=3599 => format!("Осталось {} мин", n / 60),
                n @ 3600..=86399 => format!("Осталось {} ч {:02} мин", n / 3600, n % 3600 / 60),
                n if n > 3650 * 86400 => "Более 10 лет".into(),
                n if n % 86400 < 3600 => format!("Осталось {} дн.", n / 86400),
                n => format!("Осталось {} дн. {} ч", n / 86400, n % 86400 / 3600),
            });
        }
        if let Some(cap) = self.cap {
            let gib = 1073741824.;
            parts.push(if let Some(used) = self.used {
                if used >= cap {
                    format!(
                        "Трафик исчерпан ({:.1} из {:.1} ГиБ)",
                        used as f64 / gib,
                        cap as f64 / gib
                    )
                } else {
                    format!("{:.1} из {:.1} ГиБ", used as f64 / gib, cap as f64 / gib)
                }
            } else {
                format!("Лимит {:.1} ГиБ", cap as f64 / gib)
            });
        }
        parts.join("   ·   ")
    }
    pub fn brief(&self) -> String {
        self.brief_at(now_secs())
    }
}
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Saved {
    #[serde(default)]
    pub alias: String,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub count: usize,
    #[serde(default)]
    pub excluded: Vec<String>,
    #[serde(default)]
    pub excluded_nodes: std::collections::BTreeMap<String, String>,
    pub source: String,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub usage: Usage,
    #[serde(default)]
    pub choice: Option<String>,
    #[serde(default)]
    pub stars: Vec<String>,
    pub tun: bool,
    #[serde(default)]
    pub mode: Option<crate::policy::Mode>,
    #[serde(default)]
    pub meta: crate::policy::Metadata,
}
impl Saved {
    pub fn from_source(source: String) -> Self {
        Self {
            source,
            tun: true,
            ..Self::default()
        }
    }
    pub fn mode(&self) -> crate::policy::Mode {
        use crate::policy::Mode;
        self.mode
            .unwrap_or(if self.tun { Mode::All } else { Mode::Manual })
    }
    pub fn base_title(&self) -> String {
        if !self.meta.title.is_empty() {
            return self.meta.title.clone();
        }
        if self.source.starts_with("https://") {
            if let Ok(url) = url::Url::parse(&self.source) {
                if let Some(host) = url.host_str() {
                    return host.chars().take(48).collect();
                }
            }
        }
        if let Some((proto, _)) = self.source.split_once("://") {
            if matches!(
                proto,
                "vless" | "vmess" | "ss" | "hy2" | "hysteria2" | "trojan" | "socks" | "socks5"
            ) {
                return format!("Ключ {}", proto.to_uppercase());
            }
        }
        "Локальный профиль".into()
    }
    pub fn title(&self) -> String {
        let custom = self.alias.trim();
        if !custom.is_empty() {
            return custom.to_owned();
        }
        self.base_title()
    }
    pub fn server_count(&self) -> usize {
        if self.count > 0 {
            self.count
        } else {
            self.cached().map(|l| l.items.len()).unwrap_or(0)
        }
    }
    pub fn cached(&self) -> Res<profile::List> {
        if self.source.starts_with("https://") && self.body.is_none() {
            return Err("Ссылка сохранена. Нажмите «Обновить», чтобы загрузить серверы.");
        }
        profile::parse(self.body.as_deref().unwrap_or(&self.source))
    }
}
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Library {
    pub entries: Vec<Saved>,
    pub active: usize,
}
impl Library {
    pub fn sort_entries(&mut self, mode: i32) {
        let key = self.entries.get(self.active).map(|e| e.source.clone());
        if mode == 2 {
            self.entries
                .sort_by_cached_key(|e| (!e.pinned, std::cmp::Reverse(e.title().to_lowercase())));
        } else if mode == 4 {
            let now = now_secs();
            self.entries.sort_by_cached_key(|e| {
                (
                    !e.pinned,
                    e.usage.expired_at(now) || e.usage.exhausted(),
                    e.title().to_lowercase(),
                )
            });
        } else {
            self.entries.sort_by_cached_key(|e| {
                let title = e.title().to_lowercase();
                (
                    !e.pinned,
                    if mode == 3 { e.mode().label() } else { "" },
                    title,
                )
            });
        }
        self.active = key.and_then(|k| self.index(&k)).unwrap_or(0);
    }
    pub fn rename(&mut self, idx: usize, name: &str) {
        if let Some(e) = self.entries.get_mut(idx) {
            e.alias = name
                .chars()
                .filter(|c| !c.is_control())
                .take(64)
                .collect::<String>()
                .trim()
                .to_owned();
        }
    }
    pub fn toggle_pin(&mut self, idx: usize) -> Option<usize> {
        let active_src = self.entries.get(self.active).map(|e| e.source.clone());
        let target_src = self.entries.get(idx)?.source.clone();
        self.entries[idx].pinned = !self.entries[idx].pinned;
        if self.entries[idx].pinned {
            let first_unpinned = self.entries.iter().position(|e| !e.pinned).unwrap_or(idx);
            if first_unpinned < idx {
                let item = self.entries.remove(idx);
                self.entries.insert(first_unpinned, item);
            }
        }
        self.active = active_src.and_then(|k| self.index(&k)).unwrap_or(0);
        self.index(&target_src)
    }
    pub fn move_entry(&mut self, idx: usize, up: bool) -> Option<usize> {
        if idx >= self.entries.len() {
            return None;
        }
        let dst = if up {
            idx.checked_sub(1)?
        } else if idx + 1 < self.entries.len() {
            idx + 1
        } else {
            return Some(idx);
        };
        let active_src = self.entries.get(self.active).map(|e| e.source.clone());
        self.entries.swap(idx, dst);
        self.active = active_src.and_then(|k| self.index(&k)).unwrap_or(0);
        Some(dst)
    }
    pub fn decode(bytes: &[u8]) -> Res<Self> {
        let s = std::str::from_utf8(bytes).map_err(|_| SAVE)?;
        if let Some(data) = s.strip_prefix("LETO4\n") {
            let store: Library = serde_json::from_str(data).map_err(|_| SAVE)?;
            if store.entries.len() > MAX_ENTRIES
                || store.entries.iter().any(|e| {
                    e.source.is_empty()
                        || e.source.encode_utf16().count() > 65535
                        || e.alias.chars().count() > 128
                        || e.body.as_ref().is_some_and(|b| b.len() > profile::LIMIT)
                })
            {
                return Err(SAVE);
            }
            return Ok(store);
        }
        // 0.1–0.3 used a single DPAPI-protected source. Never load a URL on startup.
        let mut l = Self::default();
        if !s.is_empty() {
            l.upsert(Saved::from_source(profile::source(s)?))?;
        }
        Ok(l)
    }
    pub fn encode(&self) -> Res<Vec<u8>> {
        let mut b = b"LETO4\n".to_vec();
        serde_json::to_writer(&mut b, self).map_err(|_| SAVE)?;
        if b.len() > MAX_BYTES {
            return Err(FULL);
        }
        Ok(b)
    }
    pub fn index(&self, src: &str) -> Option<usize> {
        self.entries.iter().position(|v| v.source == src)
    }
    pub fn remove(&mut self, source: &str) {
        if let Some(i) = self.index(source) {
            self.entries.remove(i);
            if i < self.active {
                self.active -= 1;
            }
            self.active = self.active.min(self.entries.len().saturating_sub(1));
        }
    }
    pub fn with_import(&self, entry: Saved, select: bool) -> Res<Self> {
        let mut next = self.clone();
        next.upsert(entry)?;
        if !select && self.active < self.entries.len() {
            next.active = self.active;
        }
        Ok(next)
    }
    pub fn upsert(&mut self, mut entry: Saved) -> Res<()> {
        if entry.count == 0 {
            if let Ok(list) = entry.cached() {
                entry.count = list.items.len();
            }
        }
        if let Some(i) = self.index(&entry.source) {
            if entry.alias.is_empty() && !self.entries[i].alias.is_empty() {
                entry.alias = self.entries[i].alias.clone();
            }
            entry.pinned |= self.entries[i].pinned;
            self.entries[i] = entry;
            self.active = i;
        } else {
            if self.entries.len() >= MAX_ENTRIES {
                return Err(FULL);
            }
            self.active = self.entries.len();
            self.entries.push(entry);
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn adding_during_connection_keeps_choice_and_is_transactional() {
        let mut before = Library::default();
        before
            .upsert(Saved::from_source("https://a.example/".into()))
            .unwrap();
        let mut other = Saved::from_source("https://b.example/".into());
        other.alias = "Вторая".into();
        let next = before.with_import(other.clone(), false).unwrap();
        assert_eq!(before.entries.len(), 1);
        assert_eq!(next.entries.len(), 2);
        assert_eq!(next.active, 0);
        let mut full = next.with_import(other, true).unwrap();
        assert_eq!(full.entries.len(), 2);
        assert_eq!(full.active, 1);
        for i in 2..MAX_ENTRIES {
            full.upsert(Saved::from_source(format!("https://example.org/{i}")))
                .unwrap();
        }
        let bytes = full.encode().unwrap();
        assert!(full
            .with_import(Saved::from_source("https://another.example/".into()), false)
            .is_err());
        assert_eq!(bytes, full.encode().unwrap());
    }
    #[test]
    fn countdown_floors_partial_days_and_wakes_only_at_boundaries() {
        let t = 1_800_000_000;
        let usage = Usage::parse("expire=1800000000");
        for (left, label, wait) in [
            (42 * 3600 + 121, "Осталось 1 дн. 18 ч", Some(122)),
            (86401, "Осталось 1 дн.", Some(2)),
            (86400, "Осталось 1 дн.", Some(1)),
            (86399, "Осталось 23 ч 59 мин", Some(60)),
            (3600, "Осталось 1 ч 00 мин", Some(1)),
            (60, "Осталось 1 мин", Some(1)),
            (59, "Меньше минуты", Some(59)),
            (0, "Срок истёк", None),
        ] {
            assert_eq!(usage.brief_at(t - left), label);
            assert_eq!(usage.next_change(t - left), wait);
        }
        assert_eq!(usage.next_change(t - 3 * 86400 - 10), Some(10));
        assert_eq!(usage.next_change(t + 1), None);
        assert_eq!(Usage::default().next_change(t), None);
    }
    #[test]
    fn local_timestamp_matches_seconds_and_milliseconds() {
        let result = Usage::parse("expire=1800000000").expiry_local().unwrap();
        assert_eq!(
            result,
            Usage::parse("EXPIRE = 1800000000000")
                .expiry_local()
                .unwrap()
        );
        assert!(Usage::parse("expire=18446744073709551615")
            .expiry_local()
            .is_none());
        assert!(Usage::parse("expire=0").expiry_local().is_none());
    }
    #[test]
    fn order_preserves_choice_and_exclusions() {
        let mut l = Library::default();
        for title in ["Б", "А"] {
            let mut e = Saved::from_source(title.into());
            e.meta.title = title.into();
            l.upsert(e).unwrap();
        }
        l.entries[1].excluded.push("DE".into());
        for mode in [1, 2, 3] {
            l.sort_entries(mode);
            l = Library::decode(&l.encode().unwrap()).unwrap();
            assert_eq!(l.entries[l.active].source, "А");
            assert_eq!(l.entries[l.active].excluded, ["DE"]);
            assert_eq!(l.active, usize::from(mode == 2));
        }
    }
    #[test]
    fn alias_pin_reorder_and_quota_health() {
        let mut l = Library::default();
        for (src, title) in [("s1", "First"), ("s2", "Second"), ("s3", "Third")] {
            let mut e = Saved::from_source(src.into());
            e.meta.title = title.into();
            l.upsert(e).unwrap();
        }
        l.active = 0;
        l.rename(2, "  Мой резерв  ");
        assert_eq!(l.entries[2].title(), "Мой резерв");
        assert_eq!(l.entries[2].base_title(), "Third");
        let new_pos = l.toggle_pin(2).unwrap();
        assert_eq!(new_pos, 0);
        assert_eq!(l.entries[0].source, "s3");
        assert_eq!(l.entries[l.active].source, "s1");
        let moved = l.move_entry(2, true).unwrap();
        assert_eq!(moved, 1);
        assert_eq!(l.entries[1].source, "s2");

        let exhausted = Usage::parse("upload=1073741824; download=1073741824; total=2147483648");
        assert!(exhausted.exhausted());
        assert_eq!(exhausted.ratio(), Some(1.0));
        assert!(exhausted.brief().contains("исчерпан"));
    }
    #[test]
    fn usage_does_not_invent_limits() {
        let u =
            Usage::parse("upload=536870912; download=536870912; total=2147483648; expire=172800");
        assert_eq!(u.brief_at(86400), "Осталось 1 дн.   ·   1.0 из 2.0 ГиБ");
        assert!(Usage::parse("expire=0; total=0; download=broken")
            .brief()
            .is_empty());
        assert_eq!(Usage::parse("expire=1").brief(), "Срок истёк");
    }
    #[test]
    fn saved_switch_refresh_and_remove() {
        let mut lib = Library::decode(b"https://example.org/token?no=show").unwrap();
        assert_eq!(lib.entries[0].title(), "example.org");
        assert!(lib.entries[0].cached().is_err());
        let mut e = Saved::from_source("https://example.net/sub".to_string());
        e.body = Some("hy2://demo@example.org:443#US".into());
        e.stars = vec!["x".into()];
        lib.upsert(e.clone()).unwrap();
        let mut restored = Library::decode(&lib.encode().unwrap()).unwrap();
        assert_eq!(restored.active, 1);
        assert_eq!(restored.entries[1].cached().unwrap().items.len(), 1);
        assert_eq!(restored.entries[1].server_count(), 1);
        assert_eq!(restored.entries[1].stars, ["x"]);
        e.choice = Some("y".into());
        restored.upsert(e).unwrap();
        assert_eq!(restored.entries.len(), 2);
        restored.remove("https://example.org/token?no=show");
        assert_eq!(restored.active, 0);
        assert_eq!(restored.entries[0].choice.as_deref(), Some("y"));
        assert!(Library::decode(b"LETO4\ninvalid").is_err());
    }
}
