//! Parallel bounded HTTP/1.1 downloads on a pinned route. No redirects or direct fallback.
use super::*;
use std::{
    io::{BufRead, BufReader},
    sync::Mutex,
};
const HOST: &str = "speed.cloudflare.com";
const STREAMS: usize = 4;
const PER_STREAM: usize = 10_000_000;
/// Hard traffic cap: the server never sends more than this per test.
const LIMIT: usize = STREAMS * PER_STREAM;
const WINDOW: Duration = Duration::from_secs(4);
/// TCP slow start is excluded: whichever of these comes first ends the warm-up.
const WARM_TIME: Duration = Duration::from_secs(1);
const WARM_BYTES: usize = LIMIT / 4;
const SETUP: Duration = Duration::from_secs(10);
const MIN_BYTES: usize = 32768;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Speed {
    #[default]
    Idle,
    Pending,
    Kbps(u32),
    Error(Outcome),
}
impl Speed {
    pub fn kbps(self) -> Option<u32> {
        if let Self::Kbps(n) = self {
            Some(n)
        } else {
            None
        }
    }
    pub fn label(self) -> String {
        match self {
            Self::Idle => "—".into(),
            Self::Pending => "Измеряю…".into(),
            Self::Error(e) => e.label(),
            Self::Kbps(n) if n < 100 => "<0,1 Мбит/с".into(),
            Self::Kbps(n) => format!("{:.1} Мбит/с", n as f64 / 1000.).replace('.', ","),
        }
    }
}
pub(super) fn measure(
    g: &Gateway,
    slot: usize,
    cancel: &AtomicBool,
    tls: Arc<ClientConfig>,
) -> Speed {
    download(g, slot, cancel, tls).map_or_else(Speed::Error, Speed::Kbps)
}
fn download(
    g: &Gateway,
    slot: usize,
    cancel: &AtomicBool,
    tls: Arc<ClientConfig>,
) -> Result<u32, Outcome> {
    let meter = Mutex::new(Meter::default());
    let stop = AtomicBool::new(false);
    thread::scope(|s| {
        let jobs = (0..STREAMS)
            .map(|_| s.spawn(|| stream(g, slot, &stop, tls.clone(), &meter)))
            .collect::<Vec<_>>();
        while !jobs.iter().all(|j| j.is_finished()) {
            if cancel.load(Ordering::Relaxed) || meter.lock().unwrap().expired(Instant::now()) {
                break;
            }
            thread::park_timeout(Duration::from_millis(20));
        }
        let now = Instant::now();
        stop.store(true, Ordering::Relaxed);
        let result = meter.lock().unwrap().finish(now);
        let errors = jobs
            .into_iter()
            .filter_map(|j| j.join().unwrap_or(Err(Outcome::Failed)).err())
            .collect::<Vec<_>>();
        // A lost connection is tolerated while the others still give a usable sample.
        match result {
            Some(kbps) if errors.len() < STREAMS || meter.lock().unwrap().expired(now) => Ok(kbps),
            _ => Err(errors.first().copied().unwrap_or(Outcome::Timeout)),
        }
    })
}
fn stream(
    g: &Gateway,
    slot: usize,
    stop: &AtomicBool,
    tls: Arc<ClientConfig>,
    meter: &Mutex<Meter>,
) -> Result<(), Outcome> {
    let mut tcp = auth(g, slot, stop, Instant::now() + SETUP).map_err(|_| Outcome::Core)?;
    request_path(&mut tcp, HOST).map_err(io_error)?;
    let name = ServerName::try_from(HOST).map_err(|_| Outcome::Invalid)?;
    let conn = ClientConnection::new(tls, name).map_err(|_| Outcome::Tls)?;
    let mut stream = StreamOwned::new(conn, tcp);
    write!(stream, "GET /__down?bytes={PER_STREAM} HTTP/1.1\r\nHost: {HOST}\r\nUser-Agent: Leto/{}\r\nAccept-Encoding: identity\r\nConnection: close\r\n\r\n",env!("CARGO_PKG_VERSION")).map_err(io_error)?;
    stream.flush().map_err(io_error)?;
    let mut reader = BufReader::with_capacity(32 * 1024, stream);
    validate(&mut reader, PER_STREAM)?;
    reader.get_mut().sock.end = Instant::now() + SETUP;
    body(&mut reader, PER_STREAM, stop, meter)
}
/// Shared by all streams. The clock starts at the first body bytes, so setup
/// and TTFB are never counted.
#[derive(Default)]
struct Meter {
    first: Option<Instant>,
    warm: Option<(Instant, usize)>,
    last: Option<Instant>,
    bytes: usize,
}
impl Meter {
    fn add(&mut self, n: usize, now: Instant) {
        let first = *self.first.get_or_insert(now);
        self.bytes += n;
        self.last = Some(now);
        if self.warm.is_none()
            && (self.bytes >= WARM_BYTES || now.saturating_duration_since(first) >= WARM_TIME)
        {
            self.warm = Some((now, self.bytes));
        }
    }
    fn expired(&self, now: Instant) -> bool {
        self.first
            .is_some_and(|t| now.saturating_duration_since(t) >= WINDOW)
    }
    fn finish(&self, now: Instant) -> Option<u32> {
        let (first, last) = (self.first?, self.last?);
        if self.bytes < MIN_BYTES {
            return None;
        }
        // A stall before the deadline is part of the result; time after the
        // last stream has completed is not.
        let end = if self.expired(now) {
            first + WINDOW
        } else {
            last
        };
        let (start, skipped) = self
            .warm
            .filter(|&(t, n)| self.bytes > n && end > t)
            .unwrap_or((first, 0));
        Some(rate(
            self.bytes - skipped,
            end.saturating_duration_since(start),
        ))
    }
}
fn validate(reader: &mut impl BufRead, expected: usize) -> Result<(), Outcome> {
    let mut headers = reader.take(MAX_RESPONSE as u64);
    let mut line = Vec::new();
    let mut length = None;
    let mut binary = false;
    let mut status = true;
    loop {
        line.clear();
        headers.read_until(b'\n', &mut line).map_err(io_error)?;
        let text = std::str::from_utf8(&line)
            .ok()
            .and_then(|s| s.strip_suffix("\r\n"))
            .ok_or(Outcome::Invalid)?;
        if status {
            let code = text
                .split_whitespace()
                .nth(1)
                .and_then(|s| s.parse::<u16>().ok())
                .ok_or(Outcome::Invalid)?;
            if code != 200 {
                return Err(Outcome::Http(code));
            }
            status = false;
        } else if text.is_empty() {
            return if binary && length == Some(expected) {
                Ok(())
            } else {
                Err(Outcome::Invalid)
            };
        } else {
            let (key, value) = text.split_once(':').ok_or(Outcome::Invalid)?;
            let value = value.trim();
            match key.to_ascii_lowercase().as_str() {
                "content-length" if length.is_none() => {
                    length = Some(value.parse::<usize>().map_err(|_| Outcome::Invalid)?)
                }
                "content-length" | "transfer-encoding" => return Err(Outcome::Invalid),
                "content-type" => {
                    binary = value
                        .split(';')
                        .next()
                        .is_some_and(|s| s.trim().eq_ignore_ascii_case("application/octet-stream"))
                }
                "content-encoding" if !value.eq_ignore_ascii_case("identity") => {
                    return Err(Outcome::Invalid)
                }
                _ => (),
            }
        }
    }
}
fn body(
    reader: &mut impl Read,
    expected: usize,
    stop: &AtomicBool,
    meter: &Mutex<Meter>,
) -> Result<(), Outcome> {
    let mut left = expected;
    let mut buf = [0; 32768];
    while left > 0 && !stop.load(Ordering::Relaxed) {
        let n = buf.len().min(left);
        match reader.read(&mut buf[..n]) {
            Ok(0) => return Err(Outcome::Invalid),
            Ok(n) => {
                left -= n;
                meter.lock().unwrap().add(n, Instant::now());
            }
            Err(_) if stop.load(Ordering::Relaxed) => break,
            Err(e) => return Err(io_error(e)),
        }
    }
    Ok(())
}
fn rate(bytes: usize, elapsed: Duration) -> u32 {
    (bytes as f64 * 8. / 1000. / elapsed.as_secs_f64().max(0.001)).round() as u32
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn decimal_megabits() {
        assert_eq!(rate(10_000_000, Duration::from_secs(2)), 40_000);
        assert_eq!(Speed::Kbps(12_300).label(), "12,3 Мбит/с");
    }
    #[test]
    fn body_only() {
        let mut r = b"HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\ncontent-length: 50000\r\n\r\nabc".as_slice();
        assert_eq!(validate(&mut r, 50000), Ok(()));
        assert_eq!(r, b"abc");
        let stop = AtomicBool::new(false);
        let meter = Mutex::new(Meter::default());
        assert_eq!(body(&mut r, 50000, &stop, &meter), Err(Outcome::Invalid));
        assert_eq!(body(&mut &[1u8; 50000][..], 50000, &stop, &meter), Ok(()));
        assert_eq!(meter.lock().unwrap().bytes, 50003);
    }
    #[test]
    fn slow_start_is_excluded() {
        let t = Instant::now();
        let at = |ms| t + Duration::from_millis(ms);
        let mut m = Meter::default();
        m.add(10_000, t);
        m.add(90_000, at(1000));
        m.add(1_000_000, at(2000));
        m.add(1_000_000, at(3000));
        assert!(!m.expired(at(3999)));
        assert_eq!(m.finish(at(3000)), Some(8000));
        // No data in the last second: the stall lowers the result.
        assert!(m.expired(at(4000)));
        assert_eq!(m.finish(at(4150)), Some(5333));
    }
    #[test]
    fn fast_link_warms_up_by_bytes() {
        let t = Instant::now();
        let mut m = Meter::default();
        m.add(1, t);
        m.add(WARM_BYTES - 1, t + Duration::from_millis(200));
        m.add(LIMIT - WARM_BYTES, t + Duration::from_millis(440));
        assert_eq!(m.finish(t + Duration::from_millis(460)), Some(1_000_000));
    }
    #[test]
    fn short_or_stalled_samples() {
        let t = Instant::now();
        let mut m = Meter::default();
        assert_eq!(m.finish(t), None);
        m.add(MIN_BYTES - 1, t);
        assert_eq!(m.finish(t + WINDOW), None);
        m.add(500_001, t + WARM_TIME);
        assert!(m.finish(t + WINDOW).unwrap() > 1000);
    }
    #[test]
    fn reject_error_pages() {
        for h in ["HTTP/1.1 302 Found\r\n\r\n","HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: 50000\r\n\r\n","HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: 15\r\n\r\n"] {
            assert!(validate(&mut h.as_bytes(),50000).is_err());
        }
    }
}
