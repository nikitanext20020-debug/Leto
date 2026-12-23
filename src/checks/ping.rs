//! Manual, per-profile HTTPS latency. Deliberately separate from the health
//! monitor: a fast, warm request must not be ranked against a cold TLS check.
use super::*;
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader};
use url::{Host, Url};

pub const DEFAULT_URL: &str = "https://app.notion.com/";
const MAX_BODY: usize = 96 * 1024;
const INVALID_URL: &str =
    "Нужен адрес вида https://example.com/ без логина, пароля, нестандартного порта или фрагмента.";
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Method {
    #[default]
    Get,
    Head,
    Tcp,
    Icmp,
    Auto,
}
impl Method {
    pub fn via(self) -> bool {
        matches!(self, Self::Get | Self::Head)
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Head => "HEAD",
            Self::Tcp => "TCP",
            Self::Icmp => "ICMP",
            Self::Auto => "Авто",
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Mode {
    #[default]
    Keepalive,
    Double,
    Single,
}
#[derive(Clone, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Options {
    pub method: Method,
    pub mode: Mode,
    pub url: String,
    pub workers: usize,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            method: Method::Get,
            mode: Mode::Keepalive,
            url: DEFAULT_URL.into(),
            workers: 6,
        }
    }
}
impl Options {
    pub fn validate(&self) -> Result<(), &'static str> {
        if !(1..=12).contains(&self.workers) {
            return Err("Одновременно можно проверять от 1 до 12 серверов.");
        }
        if self.method.via() {
            self.target()?;
        }
        Ok(())
    }
    pub fn target(&self) -> Result<Target, &'static str> {
        if !self.method.via()
            || self.url.len() > 1024
            || self
                .url
                .chars()
                .any(|c| c.is_control() || c.is_whitespace() || c == '\\')
        {
            return Err(INVALID_URL);
        }
        let url = Url::parse(&self.url).map_err(|_| INVALID_URL)?;
        if url.scheme() != "https"
            || url.port().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
            || url.fragment().is_some()
            || !self
                .url
                .get(..8)
                .is_some_and(|s| s.eq_ignore_ascii_case("https://"))
        {
            return Err(INVALID_URL);
        }
        // Use the proxy's domain-address request only, never perform local
        // DNS resolution or silently follow a redirect to another origin.
        let Some(Host::Domain(host)) = url.host() else {
            return Err(INVALID_URL);
        };
        if host.len() > 253
            || !host.contains('.')
            || host.ends_with('.')
            || host.ends_with(".local")
            || host.ends_with(".localhost")
            || host.ends_with(".internal")
            || !matches!(ServerName::try_from(host), Ok(ServerName::DnsName(_)))
        {
            return Err(INVALID_URL);
        }
        Ok(Target {
            host: host.to_owned(),
            path: url[url::Position::BeforePath..].to_string(),
            method: self.method,
            mode: self.mode,
            workers: self.workers.clamp(1, 12),
        })
    }
}
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Target {
    pub(super) host: String,
    path: String,
    pub(super) method: Method,
    mode: Mode,
    pub(super) workers: usize,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Sample {
    pub method: Method,
    pub first: Outcome,
    pub second: Option<Outcome>,
    pub reused: bool,
}
impl Target {
    pub fn hostname(&self) -> &str {
        &self.host
    }
}
impl Sample {
    pub(super) fn failed(method: Method, first: Outcome) -> Self {
        Self {
            method,
            first,
            second: None,
            reused: false,
        }
    }
    pub fn best(self) -> Outcome {
        match (self.first.millis(), self.second.and_then(Outcome::millis)) {
            (Some(a), Some(b)) => Outcome::Ok(a.min(b)),
            (None, Some(b)) => Outcome::Ok(b),
            _ => self.first,
        }
    }
    pub fn detail(self) -> String {
        match self.second {
            Some(second) => format!(
                "{} → {} · {}",
                self.first.label(),
                second.label(),
                if self.reused {
                    "тот же TLS"
                } else {
                    "новый TLS"
                }
            ),
            None if self.first.millis().is_none() => self.first.explanation().to_string(),
            None => "Один запрос через профиль".into(),
        }
    }
}

type Session<'a> = BufReader<StreamOwned<ClientConnection, Socket<'a>>>;
fn open<'a>(
    g: &Gateway,
    slot: usize,
    target: &Target,
    cancel: &'a AtomicBool,
    tls: &Arc<ClientConfig>,
    end: Instant,
) -> Result<Session<'a>, Outcome> {
    let mut socket = auth(g, slot, cancel, end).map_err(|_| Outcome::Core)?;
    request_path(&mut socket, &target.host).map_err(io_error)?;
    let name = ServerName::try_from(target.host.clone()).map_err(|_| Outcome::Invalid)?;
    let conn = ClientConnection::new(tls.clone(), name).map_err(|_| Outcome::Tls)?;
    Ok(BufReader::new(StreamOwned::new(conn, socket)))
}

#[derive(PartialEq, Eq, Debug)]
enum Framing {
    Close,
    Length(usize),
    Chunked,
}
fn line(reader: &mut impl BufRead, budget: &mut usize) -> Result<Vec<u8>, Outcome> {
    let mut buf = Vec::new();
    let n = reader
        .take(*budget as u64)
        .read_until(b'\n', &mut buf)
        .map_err(io_error)?;
    if n == 0 {
        return Err(Outcome::Failed);
    }
    if !buf.ends_with(b"\r\n") {
        return Err(Outcome::Invalid);
    }
    *budget -= n;
    buf.truncate(n - 2);
    Ok(buf)
}
fn response(reader: &mut impl BufRead, head: bool) -> Result<Framing, Outcome> {
    let mut budget = MAX_RESPONSE;
    // Some CDNs send 103 Early Hints before the actual response.
    loop {
        let raw = line(reader, &mut budget)?;
        let status = std::str::from_utf8(&raw).map_err(|_| Outcome::Invalid)?;
        let mut words = status.split_ascii_whitespace();
        let http = words.next().ok_or(Outcome::Invalid)?;
        if !matches!(http, "HTTP/1.1" | "HTTP/1.0") {
            return Err(Outcome::Invalid);
        }
        let code = words
            .next()
            .filter(|v| v.len() == 3 && v.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|v| v.parse::<u16>().ok())
            .filter(|v| (100..=599).contains(v))
            .ok_or(Outcome::Invalid)?;
        let mut length = None;
        let mut transfer = None;
        let mut close = http != "HTTP/1.1";
        let mut challenged = false;
        loop {
            let raw = line(reader, &mut budget)?;
            if raw.is_empty() {
                break;
            }
            let h = String::from_utf8_lossy(&raw);
            let (key, value) = h.split_once(':').ok_or(Outcome::Invalid)?;
            let v = value.trim();
            match key.to_ascii_lowercase().as_str() {
                "connection" if v.split(',').any(|s| s.trim().eq_ignore_ascii_case("close")) => {
                    close = true
                }
                "content-length" => {
                    if length.is_some() || !v.bytes().all(|b| b.is_ascii_digit()) {
                        return Err(Outcome::Invalid);
                    }
                    length = Some(v.parse::<usize>().map_err(|_| Outcome::Invalid)?);
                }
                "transfer-encoding" => {
                    if transfer.is_some() {
                        return Err(Outcome::Invalid);
                    }
                    transfer = Some(v.eq_ignore_ascii_case("chunked"));
                }
                "cf-mitigated" if v.eq_ignore_ascii_case("challenge") => challenged = true,
                _ => (),
            }
        }
        if (100..200).contains(&code) && code != 101 {
            continue;
        }
        if challenged {
            return Err(Outcome::Challenge);
        }
        if !(200..300).contains(&code) {
            return Err(Outcome::Http(code));
        }
        if close || (length.is_some() && transfer.is_some()) {
            return Ok(Framing::Close);
        }
        if head || code == 204 {
            return Ok(Framing::Length(0));
        }
        return Ok(match (length, transfer) {
            (Some(n), None) if n <= MAX_BODY => Framing::Length(n),
            (None, Some(true)) => Framing::Chunked,
            _ => Framing::Close,
        });
    }
}
fn discard(reader: &mut impl BufRead, n: usize) -> bool {
    if n > MAX_BODY {
        return false;
    }
    matches!(io::copy(&mut reader.take(n as u64),&mut io::sink()), Ok(k) if k==n as u64)
}
fn drain_body(reader: &mut impl BufRead, frame: Framing) -> bool {
    match frame {
        Framing::Close => false,
        Framing::Length(n) => discard(reader, n),
        Framing::Chunked => {
            let mut remaining = MAX_BODY;
            let mut overhead = 8192;
            loop {
                let Ok(raw) = line(reader, &mut overhead) else {
                    return false;
                };
                let digits = raw.split(|&v| v == b';').next().unwrap_or_default();
                if !digits.iter().all(u8::is_ascii_hexdigit) {
                    return false;
                }
                let Ok(n) =
                    usize::from_str_radix(std::str::from_utf8(digits).unwrap_or_default(), 16)
                else {
                    return false;
                };
                if n == 0 {
                    while let Ok(trailer) = line(reader, &mut overhead) {
                        if trailer.is_empty() {
                            return true;
                        }
                    }
                    return false;
                }
                if n > remaining
                    || !discard(reader, n)
                    || !matches!(line(reader,&mut overhead), Ok(v) if v.is_empty())
                {
                    return false;
                }
                remaining -= n;
            }
        }
    }
}
fn request(
    conn: &mut Session<'_>,
    target: &Target,
    keep: bool,
    start: Instant,
) -> Result<(Outcome, Framing), Outcome> {
    let req=format!("{} {} HTTP/1.1\r\nHost: {}\r\nUser-Agent: Leto/0.9.4\r\nAccept: */*\r\nAccept-Encoding: identity\r\nConnection: {}\r\n\r\n",
        target.method.label(),target.path,target.host,if keep {"keep-alive"}else{"close"});
    let stream = conn.get_mut();
    stream
        .write_all(req.as_bytes())
        .and_then(|_| stream.flush())
        .map_err(io_error)?;
    let framing = response(conn, target.method == Method::Head)?;
    Ok((Outcome::Ok(start.elapsed().as_millis() as u32), framing))
}
pub(super) fn measure(
    g: &Gateway,
    slot: usize,
    target: &Target,
    cancel: &AtomicBool,
    tls: &Arc<ClientConfig>,
) -> Sample {
    let first_start = Instant::now();
    let fail = |e| Sample::failed(target.method, e);
    let mut conn = match open(g, slot, target, cancel, tls, first_start + TIMEOUT) {
        Ok(c) => c,
        Err(e) => return fail(e),
    };
    let keep = target.mode == Mode::Keepalive;
    let (first, frame) = match request(&mut conn, target, keep, first_start) {
        Ok(v) => v,
        // A refusal, challenge or timeout is not a usable warm-up. Do not
        // double traffic to an unresponsive or rate-limiting site.
        Err(e) => return fail(e),
    };
    let mut sample = Sample {
        method: target.method,
        first,
        second: None,
        reused: false,
    };
    if target.mode == Mode::Single || cancel.load(Ordering::Relaxed) {
        return sample;
    }
    // Reading the first body is not part of either header timing. Only reuse
    // a connection when the framing was unambiguous and fully consumed.
    let reuse = keep && drain_body(&mut conn, frame) && conn.buffer().is_empty();
    if cancel.load(Ordering::Relaxed) {
        return sample;
    }
    let start = Instant::now();
    let end = start + TIMEOUT;
    if reuse {
        conn.get_mut().sock.end = end;
        let result = request(&mut conn, target, false, start);
        // A server can close an otherwise reusable socket without warning.
        // Retry only transport EOF, never an HTTP rejection, within this budget.
        if !matches!(result, Err(Outcome::Failed)) || cancel.load(Ordering::Relaxed) {
            sample.reused = true;
            sample.second = Some(result.map(|v| v.0).unwrap_or_else(|e| e));
            return sample;
        }
    }
    drop(conn);
    if !cancel.load(Ordering::Relaxed) && Instant::now() < end {
        let v = open(g, slot, target, cancel, tls, end)
            .and_then(|mut c| request(&mut c, target, false, start));
        sample.second = Some(v.map(|v| v.0).unwrap_or_else(|e| e));
    }
    sample
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn old_prefs_and_custom_target() {
        let s: crate::policy::Settings =
            serde_json::from_str(r#"{"startup":true,"connect":false}"#).unwrap();
        assert!(s.startup && !s.connect);
        assert_eq!(s.ping, Options::default());
        let target = s.ping.target().unwrap();
        assert_eq!(
            (target.method, target.mode, target.workers),
            (Method::Get, Mode::Keepalive, 6)
        );
        assert_eq!(target.host, "app.notion.com");
        let mut opts = Options {
            url: "https://example.org/a?b=1".into(),
            ..Default::default()
        };
        assert_eq!(opts.target().unwrap().path, "/a?b=1");
        for bad in [
            "http://example.org/",
            "https://u:p@example.org/",
            "https://example.org:8080/",
            "https://[::1]/",
            "https://127.0.0.1/",
            "https://localhost/",
            "https://bad.local/",
            "https://host.test/#foo",
            "https://example.org/\r\nX: a",
        ] {
            opts.url = bad.into();
            assert!(opts.validate().is_err(), "{bad}");
        }
        opts.url = DEFAULT_URL.into();
        for n in [0, 13, usize::MAX] {
            opts.workers = n;
            assert!(opts.validate().is_err());
        }
        opts.workers = 12;
        opts.mode = Mode::Double;
        opts.method = Method::Head;
        let json = serde_json::to_string(&opts).unwrap();
        assert_eq!(serde_json::from_str::<Options>(&json).unwrap(), opts);
    }
    #[test]
    fn http_body_boundary_and_errors() {
        let mut r=&b"HTTP/1.1 103 Early Hints\r\nLink: <x>\r\n\r\nHTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3;x=y\r\nabc\r\n1\r\nd\r\n0\r\nFoo: x\r\n\r\nHTTP/1.1 204 OK\r\n\r\n"[..];
        let f = response(&mut r, false).unwrap();
        assert_eq!(f, Framing::Chunked);
        assert!(drain_body(&mut r, f));
        assert_eq!(response(&mut r, false), Ok(Framing::Length(0)));
        for (msg, expected) in [
            (
                "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 3\r\n\r\n",
                Ok(Framing::Close),
            ),
            (
                "HTTP/1.1 200 OK\r\nContent-Length: 123456789\r\n\r\n",
                Ok(Framing::Close),
            ),
            (
                "HTTP/1.1 200 OK\r\nContent-Length: 1\r\nTransfer-Encoding: chunked\r\n\r\n",
                Ok(Framing::Close),
            ),
            ("HTTP/1.1 429 Rate\r\n\r\n", Err(Outcome::Http(429))),
            (
                "HTTP/1.1 302 Moved\r\nLocation: http://localhost\r\n\r\n",
                Err(Outcome::Http(302)),
            ),
            (
                "HTTP/1.1 403 Denied\r\nCF-Mitigated: challenge\r\n\r\n",
                Err(Outcome::Challenge),
            ),
            ("garbage\r\n\r\n", Err(Outcome::Invalid)),
        ] {
            assert_eq!(response(&mut msg.as_bytes(), false), expected)
        }
        assert_eq!(
            response(
                &mut &b"HTTP/1.1 200 OK\r\nContent-Length: 500\r\n\r\n"[..],
                true
            ),
            Ok(Framing::Length(0))
        );
        assert!(!drain_body(&mut &b"FFFFFFF\r\n"[..], Framing::Chunked));
        assert!(!drain_body(&mut &b"3\r\nabc"[..], Framing::Chunked));
        assert!(!drain_body(&mut &b"ab"[..], Framing::Length(3)));
    }
    #[test]
    fn fastest_success_only() {
        let mut s = Sample {
            method: Method::Get,
            first: Outcome::Ok(170),
            second: Some(Outcome::Ok(45)),
            reused: true,
        };
        assert_eq!(s.best(), Outcome::Ok(45));
        s.second = Some(Outcome::Timeout);
        assert_eq!(s.best(), Outcome::Ok(170));
        s.second = Some(Outcome::Ok(250));
        assert_eq!(s.best(), Outcome::Ok(170));
        s.first = Outcome::Http(403);
        s.second = None;
        assert_eq!(s.best(), Outcome::Http(403));
    }
}
