//! HTTPS checks use authenticated SOCKS5 connections to a loopback-only inbound.
//! There is intentionally no direct, system-proxy, or plaintext fallback.
pub mod ping;
pub mod speed;
use crate::mail::{self, Inbox, Sender, Wake};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use rustls::{pki_types::ServerName, ClientConfig, ClientConnection, RootCertStore, StreamOwned};
use serde_json::{json, Value};
use std::{
    io::{self, Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, LazyLock,
    },
    thread,
    time::{Duration, Instant},
};

#[derive(Debug, Clone, Copy)]
pub struct Site {
    pub name: &'static str,
    pub host: &'static str,
    pub path: &'static str,
    good: u16,
}
pub const SITES: [Site; 3] = [
    Site {
        name: "Mozilla",
        host: "detectportal.firefox.com",
        path: "/success.txt",
        good: 200,
    },
    Site {
        name: "Cloudflare",
        host: "www.cloudflare.com",
        path: "/cdn-cgi/trace",
        good: 200,
    },
    Site {
        name: "ChatGPT",
        host: "chatgpt.com",
        path: "/",
        good: 200,
    },
];
const MAX_RESPONSE: usize = 32 * 1024;
const MAX_GROUP: usize = 48;
const CLIENTS: usize = 8;
pub const CHAT: usize = 2;
const CHAT_TIMEOUT: Duration = Duration::from_secs(5);
const TIMEOUT: Duration = Duration::from_millis(2500);
const LOOPBACK: Ipv4Addr = Ipv4Addr::LOCALHOST;
pub const INBOUND: &str = "leto-check";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Outcome {
    #[default]
    Idle,
    Pending,
    Ok(u32),
    Http(u16),
    Timeout,
    Tls,
    Failed,
    Invalid,
    Challenge,
    Core,
}
pub type Report = [Outcome; 3];
impl Outcome {
    pub fn millis(self) -> Option<u32> {
        if let Self::Ok(t) = self {
            Some(t)
        } else {
            None
        }
    }
    pub fn label(self) -> String {
        match self {
            Self::Idle => "Не проверен".into(),
            Self::Pending => "Проверяю…".into(),
            Self::Ok(0) => "<1 мс".into(),
            Self::Ok(n) => format!("{n} мс"),
            Self::Http(code) => format!("HTTP {code}"),
            Self::Timeout => "Таймаут".into(),
            Self::Tls => "Ошибка TLS".into(),
            Self::Failed => "Нет связи".into(),
            Self::Invalid => "Ошибка ответа".into(),
            Self::Challenge => "Нужен браузер".into(),
            Self::Core => "Ошибка профиля".into(),
        }
    }
    pub fn explanation(self) -> &'static str {
        match self {
            Self::Idle => "ещё не проверен",
            Self::Pending => "идёт проверка",
            Self::Ok(_) => "получен ожидаемый ответ HTTPS",
            Self::Http(401) => "сайт требует авторизацию",
            Self::Http(403) => "сайт отказал в доступе",
            Self::Http(429) => "сайт ограничил частоту запросов",
            Self::Http(300..=399) => "сайт предложил перенаправление",
            Self::Http(500..=599) => "ошибка на стороне сайта",
            Self::Http(_) => "сайт вернул неожиданный статус",
            Self::Challenge => "сайт запрашивает проверку браузера",
            Self::Timeout => "истекло время ожидания ответа",
            Self::Tls => "проверка сертификата или TLS не удалась",
            Self::Failed => "не удалось открыть соединение через профиль",
            Self::Invalid => "неожиданный ответ HTTPS",
            Self::Core => "ядро не смогло запустить профиль",
        }
    }
}
/// Only neutral connectivity endpoints determine tunnel health. A service
/// denial (e.g. ChatGPT's bot challenge) must not mark a working path down.
pub fn rank(report: Report) -> Option<(u8, u32)> {
    report[..2]
        .iter()
        .enumerate()
        .find_map(|(i, x)| x.millis().map(|ms| (i as u8, ms)))
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Plan {
    Ping(Arc<ping::Target>),
    Speed,
    Fast,
    Full,
    Only(usize),
}
impl Plan {
    pub fn pending(&self) -> Report {
        let mut r = [Outcome::Idle; 3];
        match self {
            Self::Fast => r[0] = Outcome::Pending,
            Self::Full => r.fill(Outcome::Pending),
            Self::Only(i) => r[*i] = Outcome::Pending,
            Self::Ping(_) | Self::Speed => (), // Manual timings never occupy a health slot.
        }
        r
    }
}
#[derive(Clone)]
pub struct Gateway {
    addr: SocketAddr,
    password: String,
}
impl Gateway {
    pub fn new() -> Result<Self, &'static str> {
        let mut listener = TcpListener::bind((LOOPBACK, 0))
            .map_err(|_| "Не удалось выделить порт для проверки.")?;
        if listener.local_addr().map(|addr| addr.port()).ok() == Some(20808) {
            // Keep the first socket reserved until a different port has been assigned.
            listener = TcpListener::bind((LOOPBACK, 0))
                .map_err(|_| "Не удалось выделить порт для проверки.")?;
        }
        let addr = listener
            .local_addr()
            .map_err(|_| "Порт проверки недоступен.")?;
        let mut random = [0u8; 24];
        getrandom::fill(&mut random).map_err(|_| "Не удалось создать временный ключ проверки.")?;
        Ok(Self {
            addr,
            password: URL_SAFE_NO_PAD.encode(random),
        })
    }
    fn inbound(&self, n: usize) -> Value {
        let users = (0..n)
            .map(|i| json!({"username":username(i),"password":self.password}))
            .collect::<Vec<_>>();
        json!({"tag":INBOUND,"type":"socks","listen":"127.0.0.1","listen_port":self.addr.port(),"users":users})
    }
    /// Route probes *before* sniff, direct/LAN, RU and split-tunnel rules.
    /// Slot zero always measures the actual selected output (including urltest).
    pub fn attach_paths(&self, cfg: &mut Value, alternates: &[String]) {
        cfg["inbounds"]
            .as_array_mut()
            .unwrap()
            .push(self.inbound(alternates.len() + 1));
        let mut rules = vec![];
        for (i, tag) in std::iter::once("proxy")
            .chain(alternates.iter().map(String::as_str))
            .enumerate()
        {
            rules.push(
                json!({"inbound":INBOUND,"auth_user":username(i),"action":"route","outbound":tag}),
            );
        }
        rules.push(json!({"inbound":INBOUND,"action":"reject"}));
        if let Some(old) = cfg["route"]["rules"].as_array_mut() {
            rules.append(old);
        }
        cfg["route"]["rules"] = json!(rules);
    }
    pub fn test_config(&self, profiles: &[(usize, Value)]) -> Value {
        let mut outbounds = Vec::new();
        let mut rules = Vec::new();
        for (i, (_, out)) in profiles.iter().enumerate() {
            let name = username(i);
            let mut out = out.clone();
            out["tag"] = json!(name);
            outbounds.push(out);
            rules
                .push(json!({"inbound":INBOUND,"auth_user":name,"action":"route","outbound":name}));
        }
        rules.push(json!({"action":"reject"}));
        json!({"log":{"disabled":true},
            "dns":{"servers":[{"type":"local","tag":"local"}]},
            "inbounds":[self.inbound(profiles.len())],
            "outbounds":outbounds,"route":{"default_domain_resolver":"local","rules":rules}})
    }
}
fn username(i: usize) -> String {
    format!("path-{i}")
}

// Only fixed HTTPS health checks use this provider. The bundled core owns tunnel TLS.
// ring builds for Win64 with a minimal toolchain and supports TLS 1.2/1.3, without hybrid PQ.
#[allow(deprecated)]
fn tls_provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}
fn tls_config(roots: RootCertStore) -> Arc<ClientConfig> {
    let mut config = ClientConfig::builder_with_provider(tls_provider())
        .with_safe_default_protocol_versions()
        .expect("ring supports TLS 1.2/1.3")
        .with_root_certificates(roots)
        .with_no_client_auth();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    // Measure complete TLS handshakes equally, without cross-profile resumption.
    config.resumption = rustls::client::Resumption::disabled();
    Arc::new(config)
}
#[cfg(all(test, windows, feature = "ui-lab"))]
static UI_CLIENT: std::sync::OnceLock<Arc<ClientConfig>> = std::sync::OnceLock::new();
static TLS: LazyLock<Arc<ClientConfig>> = LazyLock::new(|| {
    #[cfg(all(test, windows, feature = "ui-lab"))]
    if let Some(local) = UI_CLIENT.get() {
        return local.clone();
    }
    tls_config(RootCertStore::from_iter(
        webpki_roots::TLS_SERVER_ROOTS.iter().cloned(),
    ))
});

struct Socket<'a> {
    stream: TcpStream,
    cancel: &'a AtomicBool,
    end: Instant,
}
impl Socket<'_> {
    fn check(&self) -> io::Result<()> {
        if self.cancel.load(Ordering::Relaxed) || Instant::now() >= self.end {
            Err(io::Error::from(io::ErrorKind::TimedOut))
        } else {
            Ok(())
        }
    }
}
impl Read for Socket<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            self.check()?;
            match self.stream.read(buf) {
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
                    ) =>
                {
                    continue
                }
                other => return other,
            }
        }
    }
}
impl Write for Socket<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.check()?;
        self.stream.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}
fn auth<'a>(g: &Gateway, i: usize, cancel: &'a AtomicBool, end: Instant) -> io::Result<Socket<'a>> {
    let stream = TcpStream::connect_timeout(&g.addr, Duration::from_millis(400))?;
    stream.set_read_timeout(Some(Duration::from_millis(200)))?;
    stream.set_write_timeout(Some(Duration::from_millis(700)))?;
    stream.set_nodelay(true)?;
    let mut sock = Socket {
        stream,
        cancel,
        end,
    };
    sock.write_all(&[5, 1, 2])?;
    let mut pair = [0; 2];
    sock.read_exact(&mut pair)?;
    if pair != [5, 2] {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let name = username(i);
    let mut payload = vec![1, name.len() as u8];
    payload.extend_from_slice(name.as_bytes());
    payload.push(g.password.len() as u8);
    payload.extend_from_slice(g.password.as_bytes());
    sock.write_all(&payload)?;
    sock.read_exact(&mut pair)?;
    if pair != [1, 0] {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(sock)
}
fn request_path(sock: &mut Socket<'_>, host: &str) -> io::Result<()> {
    // ATYP=3 keeps resolution of the destination inside the proxy chain.
    let mut req = vec![5, 1, 0, 3, host.len() as u8];
    req.extend_from_slice(host.as_bytes());
    req.extend_from_slice(&443u16.to_be_bytes());
    sock.write_all(&req)?;
    let mut reply = [0; 4];
    sock.read_exact(&mut reply)?;
    if reply[..3] != [5, 0, 0] {
        return Err(io::ErrorKind::ConnectionRefused.into());
    }
    let mut rest = [0; 257];
    let len = match reply[3] {
        1 => 4,
        4 => 16,
        3 => {
            sock.read_exact(&mut rest[..1])?;
            rest[0] as usize
        }
        _ => return Err(io::ErrorKind::InvalidData.into()),
    };
    sock.read_exact(&mut rest[..len + 2])
}
fn response_code(header: &[u8], site: Site, millis: u32) -> Outcome {
    let text = String::from_utf8_lossy(header);
    let mut lines = text.lines();
    let mut tokens = lines.next().unwrap_or("").split_ascii_whitespace();
    if !matches!(tokens.next(), Some("HTTP/1.0" | "HTTP/1.1")) {
        return Outcome::Invalid;
    }
    let Some(status) = tokens
        .next()
        .and_then(|v| v.parse::<u16>().ok())
        .filter(|x| (100..=599).contains(x))
    else {
        return Outcome::Invalid;
    };
    if lines.any(|line| {
        line.split_once(':').is_some_and(|(k, v)| {
            k.eq_ignore_ascii_case("cf-mitigated") && v.trim().eq_ignore_ascii_case("challenge")
        })
    }) {
        return Outcome::Challenge;
    }
    if status == site.good {
        Outcome::Ok(millis)
    } else {
        Outcome::Http(status)
    }
}
fn io_error(e: io::Error) -> Outcome {
    match e.kind() {
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => Outcome::Timeout,
        io::ErrorKind::InvalidData => Outcome::Tls,
        _ => Outcome::Failed,
    }
}
fn probe(
    g: &Gateway,
    slot: usize,
    site: Site,
    cancel: &AtomicBool,
    tls: Arc<ClientConfig>,
) -> Outcome {
    let start = Instant::now();
    let end = start
        + if site.host == SITES[CHAT].host {
            CHAT_TIMEOUT
        } else {
            TIMEOUT
        };
    let mut tcp = match auth(g, slot, cancel, end) {
        Ok(s) => s,
        Err(_) => return Outcome::Core,
    };
    if let Err(e) = request_path(&mut tcp, site.host) {
        return io_error(e);
    }
    let Ok(name) = ServerName::try_from(site.host) else {
        return Outcome::Invalid;
    };
    let Ok(conn) = ClientConnection::new(tls, name) else {
        return Outcome::Tls;
    };
    let mut secure = StreamOwned::new(conn, tcp);
    let req=format!("GET {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: Leto/0.9.4\r\nAccept: */*\r\nConnection: close\r\n\r\n",site.path,site.host);
    if let Err(e) = secure
        .write_all(req.as_bytes())
        .and_then(|_| secure.flush())
    {
        return io_error(e);
    }
    let mut buf = [0u8; 2048];
    let mut header = Vec::new();
    while header.len() < MAX_RESPONSE {
        let n = match secure.read(&mut buf) {
            Ok(0) => return Outcome::Invalid,
            Err(e) => return io_error(e),
            Ok(n) => n,
        };
        let boundary = header.len().saturating_sub(3);
        header.extend_from_slice(&buf[..n]);
        if let Some(pos) = header[boundary..].windows(4).position(|w| w == b"\r\n\r\n") {
            return response_code(
                &header[..boundary + pos],
                site,
                start.elapsed().as_millis() as u32,
            );
        }
    }
    Outcome::Invalid
}

pub enum Notice {
    Speed { row: usize, value: speed::Speed },
    Ping { row: usize, sample: ping::Sample },
    Result { row: usize, report: Report },
    Error(&'static str),
    Finished,
}
fn pause_wave(cancel: &AtomicBool) {
    for _ in 0..3 {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        thread::sleep(Duration::from_millis(15));
    }
}
pub type ActiveRoutes = Option<(Gateway, Vec<(usize, usize)>)>;
pub struct Batch {
    pub inbox: Inbox<Notice>,
    cancel: Arc<AtomicBool>,
    pub total: usize,
    pub received: usize,
    pub live: bool,
    pub plan: Plan,
}
impl Drop for Batch {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}
impl Batch {
    fn spawn<F>(total: usize, live: bool, plan: Plan, wake: Wake, f: F) -> Self
    where
        F: FnOnce(&AtomicBool, &Sender<Notice>) -> Result<(), &'static str> + Send + 'static,
    {
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let (tx, inbox) = mail::channel(wake);
        thread::spawn(move || {
            if let Err(e) = f(&flag, &tx) {
                let _ = tx.send(Notice::Error(e));
            }
            let _ = tx.send(Notice::Finished);
        });
        Self {
            inbox,
            cancel,
            total,
            received: 0,
            live,
            plan,
        }
    }
    pub fn all<T: Core + Send>(
        profiles: Vec<(usize, Value)>,
        runner: T,
        plan: Plan,
        wake: Wake,
    ) -> Self {
        Self::routed(None, profiles, runner, plan, wake)
    }
    /// Reuse existing authenticated paths; only missing ones need a temporary core.
    /// The caller treats this as a manual batch, not a tunnel health sample.
    pub fn routed<T: Core + Send>(
        active: ActiveRoutes,
        profiles: Vec<(usize, Value)>,
        mut runner: T,
        plan: Plan,
        wake: Wake,
    ) -> Self {
        let total = profiles.len() + active.as_ref().map_or(0, |(_, paths)| paths.len());
        let group_size = match plan {
            Plan::Ping(ref t) => {
                let w = t.workers.clamp(1, 12);
                w * (24 / w).max(2)
            }
            _ => MAX_GROUP,
        };
        let is_ping = matches!(plan, Plan::Ping(_));
        Self::spawn(total, false, plan.clone(), wake, move |cancel, tx| {
            let mut had_active = false;
            if let Some((gate, paths)) = active {
                had_active = !paths.is_empty();
                run_sites(&gate, &paths, cancel, tx, &TLS, plan.clone());
            }
            for (idx, chunk) in profiles.chunks(group_size).enumerate() {
                if cancel.load(Ordering::Relaxed) {
                    break;
                }
                if is_ping && (idx > 0 || had_active) {
                    pause_wave(cancel);
                }
                test_group(&mut runner, chunk, cancel, tx, &plan)?;
            }
            Ok(())
        })
    }
    pub fn connected(
        paths: Vec<(usize, usize)>,
        gate: Gateway,
        plan: Plan,
        wake: Wake,
        starting: bool,
    ) -> Self {
        Self::spawn(paths.len(), true, plan.clone(), wake, move |cancel, tx| {
            if starting && !ready(&gate, cancel, || true, Duration::from_secs(10)) {
                return Err("Ядро не готово к проверке. Проверьте запуск или повторите тест.");
            }
            run_sites(&gate, &paths, cancel, tx, &TLS, plan);
            Ok(())
        })
    }
}
/// Only one temporary instance is alive at a time. It owns no TUN and never
/// changes system proxy settings, DNS or routing.
pub trait ChildCore {
    fn running(&mut self) -> bool;
}
pub trait Core: 'static {
    type Child: ChildCore;
    fn launch(&mut self, config: &[u8]) -> Result<Self::Child, &'static str>;
}
fn ready(
    g: &Gateway,
    cancel: &AtomicBool,
    mut running: impl FnMut() -> bool,
    wait: Duration,
) -> bool {
    let end = Instant::now() + wait;
    while !cancel.load(Ordering::Relaxed) && Instant::now() < end && running() {
        if auth(g, 0, cancel, end).is_ok() {
            return true;
        }
        thread::park_timeout(Duration::from_millis(45));
    }
    false
}
fn test_group<C: Core>(
    runner: &mut C,
    profiles: &[(usize, Value)],
    cancel: &AtomicBool,
    tx: &Sender<Notice>,
    plan: &Plan,
) -> Result<(), &'static str> {
    if profiles.is_empty() || cancel.load(Ordering::Relaxed) {
        return Ok(());
    }
    let gate = Gateway::new()?;
    let config = gate.test_config(profiles);
    let mut child = runner.launch(config.to_string().as_bytes())?;
    if ready(&gate, cancel, || child.running(), Duration::from_secs(5)) {
        let ids = profiles
            .iter()
            .enumerate()
            .map(|(slot, (i, _))| (*i, slot))
            .collect::<Vec<_>>();
        run_sites(&gate, &ids, cancel, tx, &TLS, plan.clone());
        drop(child);
        return Ok(());
    }
    let stalled = child.running();
    drop(child);
    if cancel.load(Ordering::Relaxed) {
        return Ok(());
    }
    if stalled {
        return Err("Ядро не ответило. Проверьте файлы сборки и повторите тест.");
    }
    // One invalid profile must not prevent tests of the other servers.
    if profiles.len() > 1 {
        let (left, right) = profiles.split_at(profiles.len() / 2);
        test_group(runner, left, cancel, tx, plan)?;
        test_group(runner, right, cancel, tx, plan)?;
    } else if *plan == Plan::Speed {
        let _ = tx.send(Notice::Speed {
            row: profiles[0].0,
            value: speed::Speed::Error(Outcome::Core),
        });
    } else if let Plan::Ping(t) = plan {
        let _ = tx.send(Notice::Ping {
            row: profiles[0].0,
            sample: ping::Sample::failed(t.method, Outcome::Core),
        });
    } else {
        let mut report = [Outcome::Core; 3];
        if let Plan::Only(i) = plan {
            report.fill(Outcome::Idle);
            report[*i] = Outcome::Core;
        }
        let _ = tx.send(Notice::Result {
            row: profiles[0].0,
            report,
        });
    }
    Ok(())
}
fn run_sites(
    g: &Gateway,
    paths: &[(usize, usize)],
    cancel: &AtomicBool,
    tx: &Sender<Notice>,
    tls: &Arc<ClientConfig>,
    plan: Plan,
) {
    if plan == Plan::Speed {
        for &(row, slot) in paths {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            let value = speed::measure(g, slot, cancel, tls.clone());
            if !cancel.load(Ordering::Relaxed) {
                let _ = tx.send(Notice::Speed { row, value });
            }
        }
        return;
    }
    if let Plan::Ping(ref target) = plan {
        let batch_size = target.workers.clamp(1, 12);
        let total_waves = paths.len().div_ceil(batch_size);
        for (wave_idx, chunk) in paths.chunks(batch_size).enumerate() {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            let probe_one = |&(row, slot): &(usize, usize)| {
                if cancel.load(Ordering::Relaxed) {
                    return;
                }
                let sample = ping::measure(g, slot, target, cancel, tls);
                if !cancel.load(Ordering::Relaxed) {
                    let _ = tx.send(Notice::Ping { row, sample });
                }
            };
            if let Some((first, rest)) = chunk.split_first() {
                thread::scope(|s| {
                    for item in rest {
                        s.spawn(move || probe_one(item));
                    }
                    probe_one(first);
                });
            }
            if wave_idx + 1 < total_waves && !cancel.load(Ordering::Relaxed) {
                pause_wave(cancel);
            }
        }
        return;
    }
    let next = AtomicUsize::new(0);
    let work = || {
        while !cancel.load(Ordering::Relaxed) {
            let Some(&(row, slot)) = paths.get(next.fetch_add(1, Ordering::Relaxed)) else {
                break;
            };
            let mut report = [Outcome::Idle; 3];
            let run = |i: usize| probe(g, slot, SITES[i], cancel, tls.clone());
            match plan {
                Plan::Ping(_) | Plan::Speed => unreachable!(),
                Plan::Only(i) => report[i] = run(i),
                Plan::Fast => {
                    report[0] = run(0);
                    if !matches!(report[0], Outcome::Ok(_) | Outcome::Core)
                        && !cancel.load(Ordering::Relaxed)
                    {
                        report[1] = run(1);
                    }
                }
                Plan::Full => {
                    // Only a manually requested single-profile diagnostic uses all three.
                    thread::scope(|s| {
                        for (i, answer) in report.iter_mut().enumerate() {
                            let run = &run;
                            s.spawn(move || *answer = run(i));
                        }
                    });
                }
            }
            if cancel.load(Ordering::Relaxed) || tx.send(Notice::Result { row, report }).is_err() {
                break;
            }
        }
    };
    thread::scope(|s| {
        let workers = match plan {
            Plan::Ping(ref target) => target.workers,
            Plan::Full => 2,
            Plan::Only(CHAT) => 4,
            _ => CLIENTS,
        };
        for _ in 1..workers.min(paths.len()) {
            s.spawn(work);
        }
        work();
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn http_errors_are_not_good() {
        let ok = b"HTTP/1.1 200 OK\r\n";
        assert_eq!(response_code(ok, SITES[0], 1), Outcome::Ok(1));
        assert_eq!(response_code(ok, SITES[1], 1), Outcome::Ok(1));
        assert_eq!(
            response_code(b"HTTP/1.1 204 No Content", SITES[0], 32),
            Outcome::Http(204)
        );
        assert_eq!(
            response_code(b"HTTP/1.1 200 OK\r\nCf-Mitigated: challenge", SITES[2], 33),
            Outcome::Challenge
        );
        assert_eq!(
            response_code(
                b"HTTP/1.1 403 Forbidden\r\ncf-mitigated: challenge",
                SITES[CHAT],
                1
            ),
            Outcome::Challenge
        );
        for code in [301, 302, 403, 429, 503] {
            let result = response_code(format!("HTTP/1.1 {code} text").as_bytes(), SITES[2], 2);
            assert_eq!(result, Outcome::Http(code));
            assert_eq!(result.millis(), None);
        }
        assert_eq!(response_code(b"not http", SITES[1], 10), Outcome::Invalid);
    }
    #[test]
    fn best_is_usable_first() {
        use Outcome::*;
        assert_eq!(rank([Timeout; 3]), None);
        assert_eq!(rank([Ok(70), Ok(90), Ok(110)]), Some((0, 70)));
        assert_eq!(rank([Timeout, Ok(121), Idle]), Some((1, 121)));
        assert_eq!(rank([Idle, Idle, Ok(3)]), None);
    }
    #[test]
    fn local_config_is_private() {
        let gate = Gateway::new().unwrap();
        let cfg = gate.test_config(&[(77, json!({"type":"socks"})), (5, json!({"type":"socks"}))]);
        assert_eq!(cfg["inbounds"][0]["listen"], "127.0.0.1");
        assert_ne!(gate.password, Gateway::new().unwrap().password);
        for i in [0, 1] {
            assert_eq!(
                cfg["inbounds"][0]["users"][i]["username"],
                cfg["route"]["rules"][i]["auth_user"]
            );
            assert_eq!(
                cfg["outbounds"][i]["tag"],
                cfg["route"]["rules"][i]["outbound"]
            );
        }
        assert_eq!(cfg["route"]["rules"][2]["action"], "reject");
    }
}

#[cfg(test)]
mod lab;
