use super::checks::{self, Outcome, Report};
use super::profile::Profile;
use sha2::{Digest, Sha256};
use std::{collections::HashMap, sync::LazyLock};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Country {
    pub index: i32,
    pub code: &'static str,
    pub name: &'static str,
}
const UNKNOWN: Country = Country {
    index: -1,
    code: "",
    name: "Страна не указана",
};
struct Places {
    countries: Vec<Country>,
    codes: HashMap<String, Country>,
    names: HashMap<String, Country>,
}
static PLACES: LazyLock<Places> = LazyLock::new(|| {
    let mut countries = Vec::new();
    let mut codes = HashMap::new();
    let mut names = HashMap::new();
    for (n, line) in include_str!("../assets/places.txt").lines().enumerate() {
        let mut parts = line.split('|');
        let code = parts.next().unwrap();
        let name = parts.next().unwrap();
        let c = Country {
            index: n as i32,
            code,
            name,
        };
        countries.push(c);
        codes.insert(code.to_lowercase(), c);
        for alias in std::iter::once(name).chain(parts) {
            let key = words(alias).join(" ");
            if !key.is_empty() {
                names.insert(key, c);
            }
        }
    }
    codes.insert("uk".into(), codes["gb"]);
    Places {
        countries,
        codes,
        names,
    }
});
fn words(s: &str) -> Vec<String> {
    s.split(|c: char| !c.is_alphabetic())
        .filter(|x| !x.is_empty())
        .map(str::to_lowercase)
        .collect()
}
fn regional(c: char) -> bool {
    ('\u{1f1e6}'..='\u{1f1ff}').contains(&c)
}

fn from_ip(ip: std::net::IpAddr) -> Country {
    match ip {
        std::net::IpAddr::V4(v) => lookup(include_bytes!("../assets/ip4.bin"), &v.octets()),
        std::net::IpAddr::V6(v) => lookup(include_bytes!("../assets/ip6.bin"), &v.octets()[..8]),
    }
}
fn lookup(data: &[u8], key: &[u8]) -> Country {
    let stride = key.len() + 1;
    let (mut lo, mut hi) = (0, data.len() / stride);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        let at = mid * stride;
        if &data[at..at + key.len()] <= key {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    if lo == 0 {
        return UNKNOWN;
    }
    PLACES
        .countries
        .get(data[lo * stride - 1] as usize)
        .copied()
        .unwrap_or(UNKNOWN)
}
fn detect(label: &str, host: &str) -> Country {
    let mut letters = String::new();
    for c in label.chars() {
        if regional(c) {
            letters.push((b'a' + (c as u32 - 0x1f1e6) as u8) as char);
            if letters.len() == 2 {
                if let Some(place) = PLACES.codes.get(&letters) {
                    return *place;
                }
                letters.clear()
            }
        } else {
            letters.clear()
        }
    }
    let name = if label == host { "" } else { label };
    let tokens = words(name);
    // Match longer names first (e.g. South Korea) before ambiguous short codes.
    for count in (1..=5).rev() {
        for slice in tokens.windows(count) {
            let lookup = slice.join(" ");
            if let Some(place) = PLACES.names.get(&lookup) {
                return *place;
            }
        }
    }
    for code in name.split(|c: char| !c.is_ascii_alphabetic()) {
        if code.len() == 2 && code.bytes().all(|c| c.is_ascii_uppercase()) {
            if let Some(place) = PLACES.codes.get(&code.to_ascii_lowercase()) {
                return *place;
            }
        }
    }
    if let Some(x) = tokens.first().and_then(|v| PLACES.codes.get(v)) {
        return *x;
    }
    // Avoid treating generic domain suffixes like .io or .me as server locations.
    if host.contains('.') {
        let first = host.split('.').next().unwrap_or_default();
        for word in words(first) {
            if let Some(c) = PLACES.codes.get(&word).or_else(|| PLACES.names.get(&word)) {
                return *c;
            }
        }
    }
    host.parse().map(from_ip).unwrap_or(UNKNOWN)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Delay {
    #[default]
    Unset,
    Waiting,
    Failed,
    Refused,
    NoRoute,
    Ms(u32),
    Tcp(u32),
    Quic(u32),
    Via(checks::ping::Sample),
}
impl Delay {
    pub fn millis(self) -> Option<u32> {
        match self {
            Self::Via(v) => v.best().millis(),
            Self::Ms(n) | Self::Tcp(n) | Self::Quic(n) => Some(n),
            _ => None,
        }
    }
    pub fn method(self) -> &'static str {
        match self {
            Self::Via(v) => v.method.label(),
            Self::Ms(_) => "ICMP",
            Self::Tcp(_) => "TCP",
            Self::Quic(_) => "QUIC",
            Self::Refused => "Порт закрыт",
            _ => "",
        }
    }
    pub fn text(self) -> String {
        match self {
            Self::Via(v) => v.best().label(),
            Self::Unset => "—".into(),
            Self::Waiting => "…".into(),
            Self::Failed => "Нет ответа".into(),
            Self::Refused => "Закрыт".into(),
            Self::NoRoute => "Нет пути".into(),
            Self::Ms(0) | Self::Tcp(0) | Self::Quic(0) => "<1 мс".into(),
            Self::Ms(n) | Self::Tcp(n) | Self::Quic(n) => format!("{n} мс"),
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct PingStats {
    pub min: u32,
    pub max: u32,
    pub jitter: u32,
    pub sent: u8,
    pub lost: u8,
}
impl PingStats {
    pub fn from_samples(samples: &[u32], sent: u8) -> (u32, Self) {
        let mut sorted = samples.to_vec();
        sorted.sort_unstable();
        let min = sorted.first().copied().unwrap_or(0);
        let max = sorted.last().copied().unwrap_or(0);
        let median = sorted.get(sorted.len() / 2).copied().unwrap_or(0);
        let lost = sent.saturating_sub(sorted.len() as u8);
        (
            median,
            Self {
                min,
                max,
                jitter: max.saturating_sub(min),
                sent,
                lost,
            },
        )
    }
    pub fn loss_pct(self) -> u8 {
        if self.sent == 0 || self.lost == 0 {
            0
        } else {
            ((u16::from(self.lost) * 100) / u16::from(self.sent)) as u8
        }
    }
    pub fn detail(self) -> String {
        if self.sent == 0 {
            return String::new();
        }
        let ok = self.sent.saturating_sub(self.lost);
        if ok == 0 {
            return format!("Без ответа: {} из {}", self.lost, self.sent);
        }
        let loss = self.loss_pct();
        if self.sent >= 2 {
            if loss > 0 {
                format!(
                    "{}–{} мс · Δ{} мс · неудач {}%",
                    self.min, self.max, self.jitter, loss
                )
            } else {
                format!("{}–{} мс · разброс {} мс", self.min, self.max, self.jitter)
            }
        } else if loss > 0 {
            format!("Неудачных попыток: {loss}%")
        } else {
            "1 замер".into()
        }
    }
}
#[derive(Clone)]
pub struct Row {
    pub position: usize,
    pub id: String,
    pub sites: Report,
    pub speed: checks::speed::Speed,
    pub checked_at: Option<std::time::Instant>,
    pub site_age: [Option<std::time::Instant>; 3],
    pub favorite: bool,
    pub country: Country,
    pub name: String,
    pub protocol: String,
    pub endpoint: String,
    pub delay: Delay,
    pub ping: PingStats,
    pub ping_at: Option<std::time::Instant>,
    pub ip: Option<std::net::IpAddr>,
    search: String,
}
impl Row {
    pub fn slow(&self) -> bool {
        checks::rank(self.sites).is_some_and(|(_, ms)| ms >= 800)
    }
    /// Display aliases get a '-N' suffix for independent favorites. The hash
    /// itself covers the complete validated outbound, not just its address.
    pub fn route_key(&self) -> &str {
        self.id.split_once('-').map_or(&self.id, |(key, _)| key)
    }
    pub fn resolve_location(&mut self, ip: std::net::IpAddr) {
        self.ip = Some(ip);
        let addr = ip.to_string();
        if !self.search.contains(&addr) {
            self.search.push(' ');
            self.search.push_str(&addr);
        }
        if self.country.index < 0 {
            self.country = from_ip(ip);
            self.search
                .push_str(&format!(" {} {}", self.country.name, self.country.code).to_lowercase());
        }
    }
    pub fn new(p: &Profile) -> Self {
        let host = p.out["server"].as_str().unwrap_or_default();
        let port = p.out["server_port"].as_u64().unwrap_or(0);
        let endpoint = if port > 0 {
            if host.contains(':') && !host.starts_with('[') {
                format!("[{host}]:{port}")
            } else {
                format!("{host}:{port}")
            }
        } else {
            host.to_string()
        };
        let transport = p.out["transport"]["type"].as_str().unwrap_or("tcp");
        let sni = p.out["tls"]["server_name"].as_str().unwrap_or_default();
        let reality = if p.out["tls"]["reality"]["enabled"] == true {
            "reality"
        } else if p.out["tls"]["enabled"] == true {
            "tls"
        } else {
            ""
        };
        let (label, protocol) = p.label.rsplit_once("   ·   ").unwrap_or((&p.label, ""));
        let country = detect(label, host);
        let name = label
            .chars()
            .filter(|&c| !regional(c) && c != '\u{fe0f}')
            .collect::<String>();
        let name = name.trim_matches(|c: char| c.is_whitespace() || "|•·–-".contains(c));
        let name = if name.is_empty() { host } else { name }.to_string();
        let search = format!(
            "{} {} {} {} {} {} {} {}",
            country.name, country.code, name, protocol, endpoint, transport, reality, sni
        )
        .to_lowercase();
        let id = format!("{:x}", Sha256::digest(p.out.to_string().as_bytes()));
        Row {
            position: 0,
            id,
            sites: [Outcome::Idle; 3],
            speed: Default::default(),
            checked_at: None,
            site_age: [None; 3],
            favorite: false,
            country,
            name,
            protocol: protocol.to_string(),
            endpoint,
            delay: Delay::Unset,
            ping: PingStats::default(),
            ping_at: None,
            ip: None,
            search,
        }
    }
}
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum Sort {
    #[default]
    Original,
    Country(bool),
    Speed(bool),
    Tunnel(bool),
    Site(usize, bool),
    Best,
}
pub fn order(rows: &[Row], query: &str, sort: Sort) -> Vec<usize> {
    filtered(rows, query, sort, false, false)
}
fn sort_ids(rows: &[Row], ids: &mut [usize], sort: Sort) {
    match sort {
        Sort::Original => (),
        Sort::Best => {
            ids.sort_by_key(|&i| checks::rank(rows[i].sites).unwrap_or((u8::MAX, u32::MAX)))
        }
        Sort::Tunnel(asc) => ids.sort_by_key(|&i| match checks::rank(rows[i].sites) {
            Some((_, ms)) => (false, if asc { ms } else { u32::MAX - ms }),
            None => (true, 0),
        }),
        Sort::Site(site, asc) => ids.sort_by_key(|&i| match rows[i].sites[site].millis() {
            Some(ms) => (false, if asc { ms } else { u32::MAX - ms }),
            None => (true, 0),
        }),
        Sort::Speed(asc) => ids.sort_by_key(|&i| match rows[i].speed.kbps() {
            Some(n) => (false, if asc { n } else { u32::MAX - n }),
            None => (true, 0),
        }),
        Sort::Country(asc) => ids.sort_by(|&a, &b| {
            let (a, b) = (rows[a].country, rows[b].country);
            (a.index < 0).cmp(&(b.index < 0)).then_with(|| {
                if asc {
                    a.name.cmp(b.name)
                } else {
                    b.name.cmp(a.name)
                }
            })
        }),
    }
}
pub fn filtered(
    rows: &[Row],
    query: &str,
    sort: Sort,
    favorites: bool,
    working: bool,
) -> Vec<usize> {
    let q = query.trim().to_lowercase();
    // Exclude hidden rows before the stable sort. The tie order is still
    // the provider's original order, including for repeated routes.
    let mut ids: Vec<usize> = if !favorites && !working && q.is_empty() {
        (0..rows.len()).collect()
    } else {
        rows.iter()
            .enumerate()
            .filter_map(|(i, r)| {
                if favorites && !r.favorite {
                    return None;
                }
                if working {
                    let ok = match sort {
                        Sort::Site(n, _) => r.sites[n].millis().is_some(),
                        Sort::Speed(_) => {
                            r.speed.kbps().is_some() || checks::rank(r.sites).is_some()
                        }
                        _ => checks::rank(r.sites).is_some(),
                    };
                    if !ok {
                        return None;
                    }
                }
                (q.is_empty() || r.search.contains(&q)).then_some(i)
            })
            .collect()
    };
    sort_ids(rows, &mut ids, sort);
    ids
}
pub fn best(rows: &[Row], ids: &[usize], sort: Sort) -> Option<usize> {
    ids.iter()
        .copied()
        .filter_map(|i| {
            let r = &rows[i];
            let report = r.sites;
            let key = match sort {
                Sort::Speed(_) => (0, u32::MAX - r.speed.kbps()?),
                Sort::Site(j, _) => (0, report[j].millis()?),
                _ => checks::rank(report)?,
            };
            let tie = (
                !r.favorite,
                r.ping.lost,
                r.delay.millis().unwrap_or(u32::MAX),
                i,
            );
            Some(((key, tie), i))
        })
        .min_by_key(|x| x.0)
        .map(|x| x.1)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn filtering_before_sort_keeps_order_and_ties() {
        let parsed=crate::profile::parse("socks5://127.0.0.1:8080#DE\nsocks5://127.0.0.1:8081#FR\nsocks5://127.0.0.1:8082#DE\nsocks5://127.0.0.1:8083#DE").unwrap();
        let mut rows: Vec<_> = parsed.items.iter().map(Row::new).collect();
        for (i, r) in rows.iter_mut().enumerate() {
            r.favorite = i != 1;
            r.delay = Delay::Tcp(if i == 1 { 3 } else { 10 });
            r.sites = if i == 3 {
                [Outcome::Timeout; 3]
            } else {
                [Outcome::Ok(45); 3]
            };
        }
        for sort in [
            Sort::Original,
            Sort::Best,
            Sort::Country(true),
            Sort::Speed(false),
            Sort::Site(2, true),
            Sort::Tunnel(false),
        ] {
            assert_eq!(filtered(&rows, " de ", sort, true, true), [0, 2]);
            assert_eq!(filtered(&rows, "", sort, true, false), [0, 2, 3]);
            assert!(filtered(&rows, "not-present", sort, false, false).is_empty());
        }
    }
    #[test]
    fn offline_country() {
        assert_eq!(from_ip("1.0.0.1".parse().unwrap()).code, "AU");
        assert_eq!(from_ip("2001:200::1".parse().unwrap()).code, "JP");
        for addr in ["127.0.0.1", "::1", "10.0.0.1", "192.168.1.1"] {
            assert_eq!(from_ip(addr.parse().unwrap()), UNKNOWN)
        }
        let mut row = Row::new(
            &crate::profile::parse("hy2://test@host.invalid:443#test")
                .unwrap()
                .items[0],
        );
        row.resolve_location("2001:200::1".parse().unwrap());
        assert_eq!(row.country.code, "JP");
        assert_eq!(Delay::Tcp(0).text(), "<1 мс");
    }
    #[test]
    fn ranking_never_picks_denied_pages() {
        let list = crate::profile::parse(
            "hy2://a@one.example:443#DE\nhy2://b@two.example:443#FR\nhy2://c@three.example:443#NL",
        )
        .unwrap();
        let mut rows: Vec<_> = list.items.iter().map(Row::new).collect();
        let ok = Outcome::Ok;
        rows[0].sites = [ok(15), ok(35), Outcome::Http(403)];
        rows[1].sites = [ok(180), ok(200), ok(300)];
        rows[2].sites = [Outcome::Timeout; 3];
        rows[0].favorite = true;
        assert_ne!(rows[0].id, rows[1].id);
        assert_eq!(filtered(&rows, "", Sort::Best, false, false), [0, 1, 2]);
        assert_eq!(filtered(&rows, "", Sort::Best, true, false), [0]);
        assert_eq!(filtered(&rows, "", Sort::Original, false, true), [0, 1]);
        assert_eq!(order(&rows, "", Sort::Site(2, false)), [1, 0, 2]);
        assert_eq!(best(&rows, &[0, 1, 2], Sort::Best), Some(0));
        assert_eq!(best(&rows, &[0, 1, 2], Sort::Site(0, true)), Some(0));
        assert_eq!(best(&rows, &[0, 2], Sort::Site(2, true)), None);
        assert_eq!(best(&rows, &[2], Sort::Best), None);
    }
    #[test]
    fn locale() {
        for (s, h, want) in [
            ("🇳🇱 NL 12", "de1.invalid", "NL"),
            ("DE-01", "host", "DE"),
            ("Франкфурт", "invalid", "DE"),
            ("New York #3", "invalid", "US"),
            ("VPN", "fi-03.example.net", "FI"),
            ("England", "invalid", "GB"),
            ("Test", "server.io", ""),
            ("🇯🇵", "host", "JP"),
            ("Варшава", "host", "PL"),
        ] {
            assert_eq!(detect(s, h).code, want, "{s}");
        }
    }
    #[test]
    fn slow_threshold() {
        let l = crate::profile::parse("socks5://127.0.0.1:91#DE").unwrap();
        let mut row = Row::new(&l.items[0]);
        assert!(!row.slow());
        row.sites[0] = Outcome::Ok(799);
        assert!(!row.slow());
        row.sites[0] = Outcome::Ok(800);
        assert!(row.slow());
        row.sites = [Outcome::Failed, Outcome::Ok(850), Outcome::Ok(3)];
        assert!(row.slow());
    }
    #[test]
    fn latency_and_filter() {
        let list=crate::profile::parse("hy2://a@example.org:443#DE\nhy2://b@example.org:443#FI\nhy2://c@example.org:443#NL\nhy2://d@example.org:443#SE").unwrap();
        let mut rows: Vec<_> = list.items.iter().map(Row::new).collect();
        for (r, d) in
            rows.iter_mut()
                .zip([Delay::Ms(110), Delay::Failed, Delay::Tcp(8), Delay::Waiting])
        {
            r.delay = d
        }
        rows[0].speed = checks::speed::Speed::Kbps(9000);
        rows[2].speed = checks::speed::Speed::Kbps(4000);
        assert_eq!(best(&rows, &[0, 1, 2], Sort::Speed(false)), Some(0));
        assert_eq!(best(&rows, &[1, 3], Sort::Speed(true)), None);
        assert_eq!(order(&rows, "", Sort::Speed(true)), [2, 0, 1, 3]);
        assert_eq!(order(&rows, "", Sort::Speed(false)), [0, 2, 1, 3]);
        assert_eq!(order(&rows, "фин", Sort::Country(true)), [1]);
        assert_eq!(order(&rows, "", Sort::Original), [0, 1, 2, 3]);
        assert_eq!(rows[0].country.code, "DE");
        assert_eq!(rows[0].name, "DE");
        assert_eq!(rows[0].protocol, "HYSTERIA2");
        assert_eq!(rows[0].delay.text(), "110 мс");
    }
}
