//! Optional local-only API. No external UI, no remote access or unauthenticated
//! listener. Close the continuous HTTP stream as soon as the window is hidden.
use super::*;
use crate::mail::{self, Inbox};
use serde_json::{json, Value};
use std::{
    io::{self, BufRead, BufReader, Read},
    net::{Shutdown, SocketAddr, TcpListener, TcpStream},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};
#[derive(Clone)]
pub(super) struct Api {
    addr: SocketAddr,
    secret: String,
}
impl Api {
    pub(super) fn attach(cfg: &mut Value) -> Res<Self> {
        let err = "Нет свободного порта для статистики.";
        let socket = TcpListener::bind(("127.0.0.1", 0)).map_err(|_| err)?;
        let addr = socket.local_addr().map_err(|_| err)?;
        let mut key = [0u8; 32];
        getrandom::fill(&mut key).map_err(|_| err)?;
        let secret = format!("{:x}", Sha256::digest(key));
        cfg["experimental"]["clash_api"] = json!({"external_controller":addr.to_string(),"secret":secret,"access_control_allow_origin":["http://127.0.0.1"]});
        Ok(Self { addr, secret })
    }
    fn request(&self, path: &str) -> io::Result<TcpStream> {
        let mut sock = TcpStream::connect_timeout(&self.addr, Duration::from_millis(450))?;
        sock.set_read_timeout(Some(Duration::from_secs(4)))?;
        sock.set_write_timeout(Some(Duration::from_secs(1)))?;
        write!(sock,"GET {path} HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {}\r\nConnection: close\r\n\r\n",self.addr,self.secret)?;
        Ok(sock)
    }
    pub(super) fn active(&self) -> Option<usize> {
        let stream = self.request("/proxies/proxy").ok()?;
        let mut reply = String::new();
        stream.take(65536).read_to_string(&mut reply).ok()?;
        let (header, body) = reply.split_once("\r\n\r\n")?;
        if !header.starts_with("HTTP/1.1 200 ") {
            return None;
        }
        let v: Value =
            serde_json::from_str(body.lines().find(|line| line.starts_with('{'))?).ok()?;
        v["now"].as_str()?.strip_prefix("node-")?.parse().ok()
    }
}
pub(super) struct Session {
    inbox: Inbox<(u64, u64)>,
    stop: Arc<AtomicBool>,
    socket: Arc<Mutex<Option<TcpStream>>>,
}
impl Session {
    pub(super) fn start(api: Api, wake: Wake) -> Self {
        let (tx, inbox) = mail::channel(wake);
        let stop = Arc::new(AtomicBool::new(false));
        let cancelled = stop.clone();
        let socket = Arc::new(Mutex::new(None));
        let shared = socket.clone();
        thread::spawn(move || {
            for _ in 0..15 {
                if cancelled.load(Ordering::Acquire) {
                    return;
                }
                let Ok(stream) = api.request("/traffic") else {
                    thread::park_timeout(Duration::from_millis(250));
                    continue;
                };
                if let Ok(mut lock) = shared.lock() {
                    if cancelled.load(Ordering::Acquire) {
                        return;
                    }
                    *lock = stream.try_clone().ok();
                }
                let mut reader = BufReader::new(stream);
                let mut line = String::new();
                while !cancelled.load(Ordering::Acquire) {
                    line.clear();
                    if !matches!(
                        reader.by_ref().take(8192).read_line(&mut line),
                        Ok(1..=8191)
                    ) {
                        break;
                    }
                    if !line.starts_with('{') {
                        continue;
                    }
                    if let Ok(v) = serde_json::from_str::<Value>(&line) {
                        if let (Some(up), Some(down)) = (v["up"].as_u64(), v["down"].as_u64()) {
                            if tx.send((up, down)).is_err() {
                                return;
                            }
                        }
                    }
                }
                if let Ok(mut lock) = shared.lock() {
                    *lock = None;
                }
                if !cancelled.load(Ordering::Acquire) {
                    thread::park_timeout(Duration::from_millis(750));
                }
            }
        });
        Self {
            inbox,
            stop,
            socket,
        }
    }
}
impl Drop for Session {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Ok(mut s) = self.socket.lock() {
            if let Some(stream) = s.take() {
                let _ = stream.shutdown(Shutdown::Both);
            }
        }
    }
}
fn speed(v: u64) -> String {
    if v >= 1048576 {
        format!("{:.1} МиБ/с", v as f64 / 1048576.)
    } else {
        format!("{:.0} КиБ/с", v as f64 / 1024.)
    }
}
impl Ui {
    pub(super) fn traffic(self, s: &mut State) {
        let mut current = None;
        if let Some(session) = s.stats.as_ref() {
            for (up, down) in session.inbox.drain() {
                s.traffic_total = s.traffic_total.saturating_add(up.saturating_add(down));
                current = Some((up, down));
            }
        }
        if let Some((up, down)) = current {
            s.rate = format!("↓ {}   ↑ {}", speed(down), speed(up));
            if s.sample.is_none() {
                self.set(113, &s.rate);
            }
        }
    }
    pub(super) fn query_active(self, s: &mut State) {
        if !s.opts.auto || s.candidates.is_empty() || s.path_job.is_some() {
            return;
        }
        if let Some(api) = s.api.clone() {
            s.path_job = Some(job(self, ACTIVE_PATH, move || api.active()));
        }
    }
    pub(super) fn path_ready(self, s: &mut State) {
        let Some(rx) = &s.path_job else { return };
        let Ok(value) = rx.try_recv() else { return };
        s.path_job = None;
        apply_active(s, value);
        if let Some(i) = s.actual {
            self.message(&format!(
                "Автовыбор · {} · {}",
                s.rows[i].name,
                s.health
                    .last_ms
                    .map_or("Нет ответа".to_string(), |ms| format!("{ms} мс"))
            ));
            self.show_list(s);
        }
        self.tray_refresh(s);
    }
}

fn apply_active(s: &mut State, slot: Option<usize>) {
    let previous = s.actual;
    s.actual = slot.and_then(|slot| {
        if slot == 0 {
            s.selected
        } else {
            s.candidates.get(slot - 1).copied()
        }
    });
    let Some((report, stamp)) = s.pending_auto.take() else {
        return;
    };
    let Some(id) = s.actual else { return };
    // A selector change cannot be attributed reliably to either row.
    // Keep that sample in the live status only. A newer manual result wins.
    if previous.is_some_and(|old| old != id) || s.checks.is_some() {
        return;
    }
    let Some(row) = s.rows.get_mut(id) else {
        return;
    };
    if row.site_age[..2].iter().flatten().any(|&v| v > stamp) {
        return;
    }
    for (i, &v) in report[..2].iter().enumerate() {
        row.sites[i] = v;
        row.site_age[i] = (v != Outcome::Idle).then_some(stamp);
    }
    row.checked_at = Some(stamp);
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn auto_health_is_not_copied_to_the_wrong_server() {
        let list = profile::parse("socks5://127.0.0.1:91#DE\nsocks5://127.0.0.1:92#NL").unwrap();
        let reply = (
            [Outcome::Ok(91), Outcome::Idle, Outcome::Idle],
            Instant::now(),
        );
        let mut s = State {
            selected: Some(0),
            candidates: vec![1],
            rows: list.items.iter().map(Row::new).collect(),
            pending_auto: Some(reply),
            ..Default::default()
        };
        s.rows[1].sites[2] = Outcome::Http(403);
        apply_active(&mut s, Some(1));
        assert_eq!(s.rows[0].sites[0], Outcome::Idle);
        assert_eq!(
            s.rows[1].sites,
            [Outcome::Ok(91), Outcome::Idle, Outcome::Http(403)]
        );
        s.pending_auto = Some(reply);
        apply_active(&mut s, Some(0));
        assert_eq!(s.actual, Some(0));
        assert_eq!(s.rows[0].sites[0], Outcome::Idle);
        s.pending_auto = Some(reply);
        apply_active(&mut s, None);
        assert!(s.pending_auto.is_none());
        assert_eq!(s.rows[0].sites[0], Outcome::Idle);
    }
}
