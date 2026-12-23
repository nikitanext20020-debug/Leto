// Same loopback peer for performance checks in both builds. A chosen domain
// stalls at the SOCKS CONNECT handshake; no DNS queries leave the machine.
fn timing_peer(
    connections: usize,
    stall: Option<&'static str>,
) -> (Value, thread::JoinHandle<usize>) {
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
    let t = thread::spawn(move || {
        let start = Instant::now();
        let mut jobs = vec![];
        while jobs.len() < connections && start.elapsed() < Duration::from_secs(40) {
            let Ok((mut s, _)) = l.accept() else {
                thread::park_timeout(Duration::from_millis(2));
                continue;
            };
            s.set_nonblocking(false).unwrap();
            let tls = cfg.clone();
            jobs.push(thread::spawn(move || -> io::Result<()> {
                s.set_read_timeout(Some(Duration::from_secs(12)))?;
                let mut hello = [0; 2];
                s.read_exact(&mut hello)?;
                let mut methods = vec![0; hello[1] as usize];
                s.read_exact(&mut methods)?;
                s.write_all(&[5, 0])?;
                let mut header = [0; 5];
                s.read_exact(&mut header)?;
                let mut host = vec![0; header[4] as usize];
                s.read_exact(&mut host)?;
                let mut port = [0; 2];
                s.read_exact(&mut port)?;
                let domain = std::str::from_utf8(&host).unwrap();
                if Some(domain) == stall {
                    let mut b = [0; 8];
                    let _ = s.read(&mut b);
                    return Ok(());
                }
                let site = SITES.iter().find(|it| it.host == domain).unwrap();
                thread::park_timeout(Duration::from_millis(50));
                s.write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 0])?;
                let mut conn = StreamOwned::new(ServerConnection::new(tls).unwrap(), s);
                let mut req = vec![];
                while !req.ends_with(b"\r\n\r\n") {
                    let mut c = [0];
                    conn.read_exact(&mut c)?;
                    req.push(c[0]);
                    assert!(req.len() < 4096);
                }
                write!(
                    conn,
                    "HTTP/1.1 {} OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    site.good
                )?;
                conn.flush()
            }));
        }
        let count = jobs.len();
        for j in jobs {
            j.join().unwrap().unwrap();
        }
        count
    });
    let profile = crate::profile::parse(&format!("socks5://127.0.0.1:{port}#Test"))
        .unwrap()
        .items
        .remove(0);
    (profile.out, t)
}
#[test]
#[ignore = "LETO_CORE + LETO_TLS timing fixture"]
fn seven_profile_bench() {
    let expected = 7;
    let (a, t) = timing_peer(expected, Some("www.gstatic.com"));
    let profiles = (0..7).map(|id| (id, a.clone())).collect::<Vec<_>>();
    let g = Gateway::new().unwrap();
    let child = launch(&g, g.test_config(&profiles));
    let tls = client();
    let cancel = AtomicBool::new(false);
    let begin = Instant::now();
    let (tx, rx) = mail::channel(Wake::default());
    run_sites(
        &g,
        &(0..7).map(|i| (i, i)).collect::<Vec<_>>(),
        &cancel,
        &tx,
        &tls,
        Plan::Fast,
    );
    drop(tx);
    let mut ok = [false; 7];
    for msg in rx.rx {
        if let Notice::Result { row, report } = msg {
            ok[row] = rank(report).is_some()
        }
    }
    assert!(ok.iter().all(|v| *v));
    let ms = begin.elapsed().as_millis();
    drop(child);
    assert_eq!(t.join().unwrap(), expected);
    println!("BENCH profiles=7 connections={expected} successful_profiles=7 time_ms={ms}");
}
