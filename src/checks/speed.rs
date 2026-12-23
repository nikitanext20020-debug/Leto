//! One bounded HTTP/1.1 download on a pinned route. No redirects or direct fallback.
use super::*;
use std::io::{BufRead, BufReader};
const HOST: &str = "speed.cloudflare.com";
const LIMIT: usize = 10_000_000;
const WINDOW: Duration = Duration::from_secs(8);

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
    let mut tcp = auth(g, slot, cancel, Instant::now() + Duration::from_secs(10))
        .map_err(|_| Outcome::Core)?;
    request_path(&mut tcp, HOST).map_err(io_error)?;
    let name = ServerName::try_from(HOST).map_err(|_| Outcome::Invalid)?;
    let conn = ClientConnection::new(tls, name).map_err(|_| Outcome::Tls)?;
    let mut stream = StreamOwned::new(conn, tcp);
    write!(stream, "GET /__down?bytes={LIMIT} HTTP/1.1\r\nHost: {HOST}\r\nUser-Agent: Leto/{}\r\nAccept-Encoding: identity\r\nConnection: close\r\n\r\n",env!("CARGO_PKG_VERSION")).map_err(io_error)?;
    stream.flush().map_err(io_error)?;
    let mut reader = BufReader::with_capacity(32 * 1024, stream);
    validate(&mut reader, LIMIT)?;
    // Start the clock when the first body bytes arrive, excluding setup and TTFB.
    if reader.fill_buf().map_err(io_error)?.is_empty() {
        return Err(Outcome::Invalid);
    }
    let start = Instant::now();
    reader.get_mut().sock.end = start + WINDOW;
    body_rate(&mut reader, LIMIT, start)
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
fn body_rate(reader: &mut impl Read, expected: usize, start: Instant) -> Result<u32, Outcome> {
    let mut bytes = 0;
    let mut buf = [0; 32768];
    while bytes < expected && start.elapsed() < WINDOW {
        let n = buf.len().min(expected - bytes);
        match reader.read(&mut buf[..n]) {
            Ok(0) => return Err(Outcome::Invalid),
            Ok(n) => bytes += n,
            Err(e) if e.kind() == io::ErrorKind::TimedOut && start.elapsed() >= WINDOW => break,
            Err(e) => return Err(io_error(e)),
        }
    }
    if bytes < 32768 {
        return Err(Outcome::Timeout);
    }
    Ok(rate(bytes, start.elapsed()))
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
        assert_eq!(
            body_rate(&mut r, 50000, Instant::now()),
            Err(Outcome::Invalid)
        );
        assert!(body_rate(&mut &[1u8; 50000][..], 50000, Instant::now()).is_ok());
    }
    #[test]
    fn reject_error_pages() {
        for h in ["HTTP/1.1 302 Found\r\n\r\n","HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: 50000\r\n\r\n","HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: 15\r\n\r\n"] {
            assert!(validate(&mut h.as_bytes(),50000).is_err());
        }
    }
}
