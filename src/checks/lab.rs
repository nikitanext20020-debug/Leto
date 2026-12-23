//! An in-process, test-only SOCKS5 + HTTPS peer. No external traffic or device
//! routing. The fixture CA is trusted only in the explicitly supplied test config.
use super::*;
use rustls::{
    pki_types::{CertificateDer, PrivatePkcs8KeyDer},
    ServerConfig, ServerConnection,
};
use std::{
    path::PathBuf,
    process::{Child, Command, Stdio},
};

fn fixture(name: &str) -> Vec<u8> {
    let dir = std::env::var_os("LETO_TLS")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("target/test-tls"));
    std::fs::read(dir.join(name)).expect("Run sh tools/test-tls.sh before integration tests")
}
fn client() -> Arc<ClientConfig> {
    let mut store = RootCertStore::empty();
    store.add(CertificateDer::from(fixture("ca.der"))).unwrap();
    tls_config(store)
}
fn local_peer(
    mut s: TcpStream,
    config: Arc<ServerConfig>,
    blocked: bool,
    warm: Duration,
) -> io::Result<String> {
    s.set_read_timeout(Some(Duration::from_secs(8)))?;
    s.set_write_timeout(Some(Duration::from_secs(8)))?;
    let mut hello = [0; 2];
    s.read_exact(&mut hello)?;
    assert_eq!(hello[0], 5);
    let mut methods = vec![0; hello[1] as usize];
    s.read_exact(&mut methods)?;
    assert!(methods.contains(&0));
    s.write_all(&[5, 0])?;
    let mut head = [0; 5];
    s.read_exact(&mut head)?;
    assert_eq!(
        &head[..4],
        &[5, 1, 0, 3],
        "test destinations must use SOCKS domain addressing"
    );
    let mut name = vec![0; head[4] as usize];
    s.read_exact(&mut name)?;
    let domain = String::from_utf8(name).unwrap();
    let mut port = [0; 2];
    s.read_exact(&mut port)?;
    assert_eq!(u16::from_be_bytes(port), 443);
    s.write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 0])?;
    let mut tls = StreamOwned::new(ServerConnection::new(config).unwrap(), s);
    let mut header = Vec::new();
    while !header.ends_with(b"\r\n\r\n") {
        let mut b = [0];
        tls.read_exact(&mut b)?;
        header.push(b[0]);
        assert!(header.len() < 4096);
    }
    let text = std::str::from_utf8(&header).unwrap();
    if domain == "speed.cloudflare.com" {
        assert_eq!(tls.conn.server_name(), Some(domain.as_str()));
        assert!(text
            .starts_with("GET /__down?bytes=10000000 HTTP/1.1\r\nHost: speed.cloudflare.com\r\n"));
        assert!(text.contains("Accept-Encoding: identity"));
        if blocked {
            tls.write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n")?;
        } else {
            tls.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 10000000\r\nContent-Type: application/octet-stream\r\n\r\n")?;
            for _ in 0..1000 {
                tls.write_all(&[0; 10000])?;
            }
        }
        tls.flush()?;
        return Ok(domain);
    }
    if domain == "app.notion.com" {
        assert_eq!(tls.conn.server_name(), Some(domain.as_str()));
        let method = if text.starts_with("HEAD ") {
            "HEAD"
        } else {
            "GET"
        };
        let expected = format!("{method} / HTTP/1.1\r\nHost: app.notion.com\r\n");
        assert!(text.starts_with(&expected));
        assert!(
            !text.to_lowercase().contains("cookie:")
                && !text.to_lowercase().contains("authorization:")
        );
        let keep = text.contains("Connection: keep-alive\r\n");
        if blocked {
            tls.write_all(
                b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )?;
            tls.flush()?;
            return Ok(format!("{method}:denied"));
        }
        // Delay cold headers so the best-of-two decision is observable.
        thread::sleep(Duration::from_millis(28));
        if keep {
            if method == "HEAD" {
                tls.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 25700\r\nConnection: keep-alive\r\n\r\n",
                )?;
            } else {
                tls.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nConnection: keep-alive\r\n\r\n3\r\nabc\r\n1\r\nd\r\n0\r\nTest-Trailer: yes\r\n\r\n")?;
            }
            tls.flush()?;
            let mut next = Vec::new();
            while !next.ends_with(b"\r\n\r\n") {
                let mut b = [0];
                tls.read_exact(&mut b)?;
                next.push(b[0]);
                assert!(next.len() < 4096);
            }
            let second = std::str::from_utf8(&next).unwrap();
            assert!(second.starts_with(&expected) && second.contains("Connection: close\r\n"));
            thread::sleep(warm);
        }
        tls.write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")?;
        tls.flush()?;
        return Ok(format!("{method}:{}", if keep { 2 } else { 1 }));
    }
    let site = SITES
        .iter()
        .find(|it| it.host == domain)
        .expect("only check known services");
    assert!(text.starts_with(&format!(
        "GET {} HTTP/1.1\r\nHost: {}\r\n",
        site.path, site.host
    )));
    assert!(!text.to_lowercase().contains("authorization:"));
    assert!(!text.to_lowercase().contains("cookie:"));
    assert_eq!(tls.conn.server_name(), Some(site.host));
    let code = if blocked { 403 } else { site.good };
    write!(
        tls,
        "HTTP/1.1 {code} Test\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    )?;
    tls.flush()?;
    Ok(domain)
}
struct Local(Child);
impl Drop for Local {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
impl ChildCore for Local {
    fn running(&mut self) -> bool {
        matches!(self.0.try_wait(), Ok(None))
    }
}
struct Launcher;
impl Core for Launcher {
    type Child = Local;
    fn launch(&mut self, bytes: &[u8]) -> Result<Self::Child, &'static str> {
        let mut child = Command::new(std::env::var_os("LETO_CORE").expect("LETO_CORE"))
            .args(["run", "-c", "stdin"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(bytes).unwrap();
        Ok(Local(child))
    }
}
fn local_server(blocked: bool, connections: usize) -> (Value, thread::JoinHandle<Vec<String>>) {
    let cfg = Arc::new(
        ServerConfig::builder_with_provider(super::tls_provider())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![CertificateDer::from(fixture("peer.der"))],
                PrivatePkcs8KeyDer::from(fixture("key.der")).into(),
            )
            .unwrap(),
    );
    let l = TcpListener::bind((LOOPBACK, 0)).unwrap();
    let port = l.local_addr().unwrap().port();
    l.set_nonblocking(true).unwrap();
    let h = thread::spawn(move || {
        let timer = Instant::now();
        let mut w = vec![];
        while w.len() < connections && timer.elapsed() < Duration::from_secs(12) {
            match l.accept() {
                Ok((c, _)) => {
                    c.set_nonblocking(false).unwrap();
                    let cfg = cfg.clone();
                    w.push(thread::spawn(move || {
                        local_peer(c, cfg, blocked, Duration::ZERO)
                    }));
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    thread::park_timeout(Duration::from_millis(10))
                }
                Err(e) => panic!("{e}"),
            }
        }
        w.into_iter()
            .filter_map(|t| t.join().unwrap().ok())
            .collect::<Vec<_>>()
    });
    let profile = crate::profile::parse(&format!("socks5://127.0.0.1:{port}#Local"))
        .unwrap()
        .items
        .remove(0);
    (profile.out, h)
}
fn launch(gate: &Gateway, cfg: Value) -> Local {
    let mut child = Launcher.launch(cfg.to_string().as_bytes()).unwrap();
    assert!(ready(
        gate,
        &AtomicBool::new(false),
        || child.running(),
        Duration::from_secs(5)
    ));
    child
}
#[test]
#[ignore = "LETO_CORE and tools/test-tls.sh"]
fn speed_pinned_route() {
    let (a, t) = local_server(false, 4);
    let (b, u) = local_server(true, 4);
    let g = Gateway::new().unwrap();
    let _c = launch(&g, g.test_config(&[(2, a), (5, b)]));
    let (tx, inbox) = mail::channel(Wake::default());
    run_sites(
        &g,
        &[(5, 1), (2, 0)],
        &AtomicBool::new(false),
        &tx,
        &client(),
        Plan::Speed,
    );
    assert!(matches!(
        inbox.rx.recv().unwrap(),
        Notice::Speed {
            row: 5,
            value: speed::Speed::Error(Outcome::Http(403))
        }
    ));
    assert!(matches!(
        inbox.rx.recv().unwrap(),
        Notice::Speed {
            row: 2,
            value: speed::Speed::Kbps(1..)
        }
    ));
    for server in [t, u] {
        // A slow machine may reach the time limit and cut some streams short.
        let hosts = server.join().unwrap();
        assert!(hosts.len() <= 4 && hosts.iter().all(|h| h == "speed.cloudflare.com"));
    }
}
#[test]
#[ignore = "LETO_CORE and tools/test-tls.sh"]
fn distinct_https_routes() {
    let (a, t1) = local_server(false, 3);
    let (b, t2) = local_server(true, 3);
    let g = Gateway::new().unwrap();
    let child = launch(&g, g.test_config(&[(9, a), (2, b)]));
    let (tx, rx) = mail::channel(Wake::default());
    run_sites(
        &g,
        &[(9, 0), (2, 1)],
        &AtomicBool::new(false),
        &tx,
        &client(),
        Plan::Full,
    );
    drop(tx);
    let mut done = 0;
    for msg in rx.rx {
        if let Notice::Result { row, report } = msg {
            for (site, outcome) in report.into_iter().enumerate() {
                if row == 9 {
                    assert!(
                        matches!(outcome, Outcome::Ok(_)),
                        "{} {outcome:?}",
                        SITES[site].name
                    )
                } else {
                    assert_eq!(row, 2);
                    assert_eq!(outcome, Outcome::Http(403))
                }
                done += 1;
            }
        }
    }
    assert_eq!(done, 6);
    drop(child);
    for t in [t1, t2] {
        let names = t.join().unwrap();
        for s in SITES {
            assert!(names.iter().any(|n| n == s.host))
        }
    }
}
#[test]
#[ignore = "LETO_CORE and tools/test-tls.sh"]
fn live_check_and_untrusted_certificate() {
    let (out, t) = local_server(false, 2);
    let gate = Gateway::new().unwrap();
    let mut cfg = crate::profile::fixture_config(&out, false, &gate);
    cfg["inbounds"][0]["listen_port"] = json!(TcpListener::bind((LOOPBACK, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port());
    let _child = launch(&gate, cfg);
    let flag = AtomicBool::new(false);
    assert_eq!(probe(&gate, 0, SITES[0], &flag, TLS.clone()), Outcome::Tls);
    assert!(matches!(
        probe(&gate, 0, SITES[0], &flag, client()),
        Outcome::Ok(_)
    ));
    assert_eq!(t.join().unwrap(), [SITES[0].host]);
}
#[test]
#[ignore = "LETO_CORE"]
fn invalid_profile_isolated() {
    let bad =
        json!({"type":"not-a-real-protocol","uuid":"bad","server":"127.0.0.1","server_port":80});
    let good = json!({"type":"socks","server":"127.0.0.1","server_port":1,"version":"5"});
    let b = Batch::all(
        vec![(0, bad), (1, good)],
        Launcher,
        Plan::Full,
        Wake::default(),
    );
    let mut reports = [[Outcome::Idle; 3]; 2];
    loop {
        match b.inbox.rx.recv_timeout(Duration::from_secs(12)).unwrap() {
            Notice::Ping { .. } | Notice::Speed { .. } => panic!("unexpected ping"),
            Notice::Error(e) => panic!("{e}"),
            Notice::Result { row, report } => reports[row] = report,
            Notice::Finished => break,
        }
    }
    assert_eq!(reports[0], [Outcome::Core; 3]);
    assert!(reports[1]
        .iter()
        .all(|r| matches!(r, Outcome::Failed | Outcome::Timeout)));
}

#[test]
#[ignore = "LETO_CORE + LETO_TLS"]
fn fast_stops_at_first_success() {
    let (a, t) = local_server(false, 1);
    let g = Gateway::new().unwrap();
    let _c = launch(&g, g.test_config(&[(0, a)]));
    let (tx, inbox) = mail::channel(Wake::default());
    run_sites(
        &g,
        &[(0, 0)],
        &AtomicBool::new(false),
        &tx,
        &client(),
        Plan::Fast,
    );
    let Notice::Result { report, .. } = inbox.rx.recv().unwrap() else {
        panic!()
    };
    assert!(matches!(
        report,
        [Outcome::Ok(_), Outcome::Idle, Outcome::Idle]
    ));
    assert_eq!(t.join().unwrap(), [SITES[0].host]);
}
#[test]
#[ignore = "LETO_CORE + LETO_TLS"]
fn fallback_and_service_are_bounded() {
    let (a, t) = local_server(true, 2);
    let (b, u) = local_server(false, 1);
    let g = Gateway::new().unwrap();
    let _c = launch(&g, g.test_config(&[(2, a), (5, b)]));
    let (tx, inbox) = mail::channel(Wake::default());
    let cancel = AtomicBool::new(false);
    run_sites(&g, &[(2, 0)], &cancel, &tx, &client(), Plan::Fast);
    run_sites(&g, &[(5, 1)], &cancel, &tx, &client(), Plan::Only(2));
    let Notice::Result { report, .. } = inbox.rx.recv().unwrap() else {
        panic!()
    };
    assert_eq!(
        report,
        [Outcome::Http(403), Outcome::Http(403), Outcome::Idle]
    );
    let Notice::Result { report, .. } = inbox.rx.recv().unwrap() else {
        panic!()
    };
    assert!(matches!(
        report,
        [Outcome::Idle, Outcome::Idle, Outcome::Ok(_)]
    ));
    let names = t.join().unwrap();
    assert_eq!(names, [SITES[0].host, SITES[1].host]);
    assert_eq!(u.join().unwrap(), [SITES[2].host]);
}
#[test]
#[ignore = "LETO_CORE + LETO_TLS"]
fn connected_and_reserve_never_use_direct() {
    use crate::policy::{Metadata, Mode, Settings};
    let (a, t) = local_server(false, 1);
    let (b, u) = local_server(true, 2);
    let g = Gateway::new().unwrap();
    let mut cfg = crate::profile::config(
        &a,
        &[b],
        &Settings {
            mode: Mode::Manual,
            ru: true,
            ..Default::default()
        },
        &Metadata::default(),
        &g,
    )
    .unwrap();
    cfg["inbounds"][0]["listen_port"] = json!(TcpListener::bind((LOOPBACK, 0))
        .unwrap()
        .local_addr()
        .unwrap()
        .port());
    let _c = launch(&g, cfg);
    let (tx, inbox) = mail::channel(Wake::default());
    run_sites(
        &g,
        &[(2, 0), (5, 1)],
        &AtomicBool::new(false),
        &tx,
        &client(),
        Plan::Fast,
    );
    drop(tx);
    let mut count = 0;
    for msg in inbox.rx {
        let Notice::Result { row, report } = msg else {
            panic!()
        };
        if row == 2 {
            assert!(matches!(report[0], Outcome::Ok(_)))
        } else {
            assert_eq!(row, 5);
            assert_eq!(report[0], Outcome::Http(403));
        }
        count += 1;
    }
    assert_eq!(count, 2);
    assert_eq!(t.join().unwrap().len(), 1);
    assert_eq!(u.join().unwrap().len(), 2);
}
include!("timing.rs");

// The desktop fixture is compiled into a dedicated test executable only.
// The real packaged app, even with --isolated, always uses public TLS roots.
#[cfg(all(windows, feature = "ui-lab"))]
#[test]
#[ignore = "Run tools/ui-lab.ps1 with the Windows UI smoke driver"]
fn desktop_fixture() {
    let path = std::env::var_os("LETO_UI_PORTS").expect("Use tools/ui-lab.ps1");
    assert!(std::env::args().any(|a| a == "--exact"));
    UI_CLIENT.set(client()).unwrap();
    let config = Arc::new(
        ServerConfig::builder_with_provider(super::tls_provider())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![CertificateDer::from(fixture("peer.der"))],
                PrivatePkcs8KeyDer::from(fixture("key.der")).into(),
            )
            .unwrap(),
    );
    let mut ports = Vec::new();
    for (i, delay) in [36u64, 73, 102, 148, 174, 223, 248].into_iter().enumerate() {
        let l = TcpListener::bind((LOOPBACK, 0)).unwrap();
        ports.push(l.local_addr().unwrap().port().to_string());
        let tls = config.clone();
        thread::spawn(move || {
            for s in l.incoming().flatten() {
                let t = tls.clone();
                thread::spawn(move || {
                    thread::sleep(Duration::from_millis(delay));
                    let _ = local_peer(s, t, i == 6, Duration::from_millis(delay / 2));
                });
            }
        });
    }
    if std::env::var_os("LETO_LAB_LOGIN").is_some() {
        crate::win::LOGIN_FIXTURE
            .set(ports[0].parse().unwrap())
            .unwrap();
    }
    std::fs::write(path, ports.join("\n")).unwrap();
    crate::win::run();
}

#[test]
#[ignore = "LETO_CORE + LETO_TLS: only loopback fixtures"]
fn manual_ping_real_socks_and_tls() {
    use ping::{Method, Mode, Options};
    for (method, mode, blocked, n, expected) in [
        (Method::Get, Mode::Keepalive, false, 1, "GET:2"),
        (Method::Head, Mode::Keepalive, false, 1, "HEAD:2"),
        (Method::Get, Mode::Double, false, 2, "GET:1"),
        (Method::Head, Mode::Single, false, 1, "HEAD:1"),
        (Method::Get, Mode::Keepalive, true, 1, "GET:denied"),
    ] {
        let g = Gateway::new().unwrap();
        let (out, server) = local_server(blocked, n);
        let _child = launch(&g, g.test_config(&[(0, out)]));
        let target = Options {
            method,
            mode,
            ..Options::default()
        }
        .target()
        .unwrap();
        let sample = ping::measure(&g, 0, &target, &AtomicBool::new(false), &client());
        println!(
            "manual {method:?}/{mode:?} sessions={n}, first={:?}, second={:?}, reused={}",
            sample.first, sample.second, sample.reused
        );
        assert_eq!(server.join().unwrap(), vec![expected; n]);
        assert_eq!(sample.reused, mode == Mode::Keepalive && !blocked);
        if blocked {
            assert_eq!(sample.best(), Outcome::Http(403));
            assert_eq!(sample.second, None);
        } else {
            assert!(sample.first.millis().is_some());
            if mode == Mode::Single {
                assert!(sample.second.is_none())
            } else {
                let b = sample.second.unwrap().millis().unwrap();
                assert_eq!(
                    sample.best(),
                    Outcome::Ok(b.min(sample.first.millis().unwrap()))
                );
            }
        }
    }
    // A server announcing Connection: close must never receive a second
    // request on a dead session, or be labelled as keepalive.
    let g = Gateway::new().unwrap();
    let (out, server) = local_server(false, 2);
    let _child = launch(&g, g.test_config(&[(0, out)]));
    let target = Options {
        url: "https://detectportal.firefox.com/success.txt".into(),
        ..Options::default()
    }
    .target()
    .unwrap();
    let sample = ping::measure(&g, 0, &target, &AtomicBool::new(false), &client());
    assert!(!sample.reused && sample.second.unwrap().millis().is_some());
    assert_eq!(server.join().unwrap(), vec![SITES[0].host; 2]);
}

#[test]
#[ignore = "LETO_CORE: local blocked SOCKS requests, no external traffic"]
fn manual_parallel_cap_cancel_and_timeout() {
    let server = TcpListener::bind((LOOPBACK, 0)).unwrap();
    server.set_nonblocking(true).unwrap();
    let profile = crate::profile::parse(&format!(
        "socks5://127.0.0.1:{}#lab",
        server.local_addr().unwrap().port()
    ))
    .unwrap()
    .items
    .remove(0);
    let g = Gateway::new().unwrap();
    let profiles = (0..7)
        .map(|id| (id, profile.out.clone()))
        .collect::<Vec<_>>();
    let _child = launch(&g, g.test_config(&profiles));
    let target = Arc::new(
        ping::Options {
            workers: 2,
            ..Default::default()
        }
        .target()
        .unwrap(),
    );
    let paths = (0..7).map(|i| (i, i)).collect::<Vec<_>>();
    let cancel = AtomicBool::new(false);
    let (tx, inbox) = mail::channel(Wake::default());
    thread::scope(|scope| {
        let job =
            scope.spawn(|| run_sites(&g, &paths, &cancel, &tx, &TLS, Plan::Ping(target.clone())));
        let started = Instant::now();
        let mut held = Vec::new();
        while held.len() < 2 && started.elapsed() < Duration::from_secs(2) {
            if let Ok((c, _)) = server.accept() {
                held.push(c)
            } else {
                thread::park_timeout(Duration::from_millis(10))
            }
        }
        assert_eq!(held.len(), 2, "two workers should reach the stalled peer");
        thread::park_timeout(Duration::from_millis(100));
        assert!(server.accept().is_err(), "third concurrent profile");
        let t = Instant::now();
        cancel.store(true, Ordering::Relaxed);
        job.join().unwrap();
        assert!(t.elapsed() < Duration::from_secs(2));
        assert!(
            inbox.rx.try_recv().is_err(),
            "queued profiles must not send results after cancellation"
        );
        println!(
            "manual profiles=7 limit=2 active={} cancel_ms={}",
            held.len(),
            t.elapsed().as_millis()
        );
    });
    let t = Instant::now();
    let v = ping::measure(&g, 0, &target, &AtomicBool::new(false), &TLS);
    assert_eq!(v.first, Outcome::Timeout);
    assert_eq!(v.second, None, "no second timeout on a dead route");
    assert!(t.elapsed() < Duration::from_secs(5));
    println!(
        "manual timeout_ms={} redundant_retry=false",
        t.elapsed().as_millis()
    );
}
