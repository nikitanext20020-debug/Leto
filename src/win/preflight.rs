//! Optional local acceptance check, deliberately absent from release builds.
//! Only runs by exact name and explicit opt-in. Never logs subscription data,
//! never writes preferences or creates a TUN, DNS rule or system proxy.
use super::*;
#[test]
#[ignore = "Explicit local user profile preflight; see BUILD.md"]
fn saved_profile() {
    assert!(std::env::args().any(|a| a == "--exact"));
    let action = std::env::var("LETO_PREFLIGHT").unwrap_or_default();
    assert!(matches!(action.as_str(), "read" | "ping" | "compare"));
    let dir = std::env::var_os("LETO_STAGE").expect("LETO_STAGE");
    let runner = Runner::verify_dir(std::path::Path::new(&dir)).expect("core integrity");
    let lib = load_library().expect("library not readable");
    let entry = lib
        .entries
        .get(lib.active)
        .expect("no active subscription")
        .clone();
    let list = entry.cached().expect("no cached profiles");
    let mut opts = options::load_settings().expect("settings not readable");
    if action == "read" {
        println!(
            "Saved entries: {}. Send ID: {}",
            lib.entries.len(),
            opts.device
        );
        for (i, e) in lib.entries.iter().enumerate() {
            println!(
                "active={} remaining={} local_end={}",
                i == lib.active,
                e.usage.brief().split('·').next().unwrap_or("").trim(),
                e.usage.expiry_local().as_deref().unwrap_or("unknown")
            );
        }
    }
    opts.mode = entry.mode();
    opts.validate().expect("invalid options for saved mode");
    let mut s = State {
        items: list.items,
        excluded: entry.excluded.clone(),
        entry: Some(entry),
        opts,
        persisted: true,
        ..Default::default()
    };
    table::init_rows(&mut s);
    countries::separate(&mut s);
    let id = s.selected.expect("no enabled servers");
    let selected = s.entry.as_ref().and_then(|e| e.choice.as_ref());
    let saved_selected = selected == Some(&s.rows[id].id);
    println!("existing_leto_tun={}", ping::leto_tun_active());
    let login = boot_action(&s, true, false, false);
    let elevated = boot_action(&s, true, true, true);
    println!("saved: readable=true selected_available=true choice_match={saved_selected} mode={:?} startup={} connect={} login={login:?} elevated={elevated:?}",s.opts.mode,s.opts.startup,s.opts.connect);
    let _cfg = profile::config(
        &s.items[id].out,
        &[],
        &s.opts,
        &s.entry.as_ref().unwrap().meta,
        &Gateway::new().unwrap(),
    )
    .expect("generate config");
    if action == "read" {
        return;
    }
    // No subscription-provided URL is contacted. Only the screenshot preset
    // and existing proxy paths from the active, non-excluded list are used.
    let groups = routes::groups(
        &s.rows,
        std::iter::once(id).chain((0..s.rows.len()).filter(|&i| i != id)),
    );
    if action == "compare" {
        let direct = checks::ping::Options {
            method: checks::ping::Method::Auto,
            ..Default::default()
        };
        let scope = groups.iter().take(3).map(|g| g[0]).collect::<Vec<_>>();
        let probe = ping::begin(
            &s.items,
            &scope,
            &direct,
            ping::leto_tun_active(),
            Wake::default(),
        );
        let mut count = 0;
        while let Some(reply) = probe
            .inbox
            .rx
            .recv_timeout(Duration::from_secs(30))
            .expect("direct deadline")
        {
            for id in reply.ids {
                let i = scope.iter().position(|&v| v == id).unwrap();
                println!(
                    "profile {}: direct={:?} attempts={} unsuccessful={}",
                    i + 1,
                    reply.delay,
                    reply.stats.sent,
                    reply.stats.lost
                );
                count += 1;
            }
        }
        assert_eq!(count, scope.len());
    }
    let ids = groups
        .iter()
        .take(3)
        .enumerate()
        .map(|(i, g)| (i, crate::policy::tuned(s.items[g[0]].out.clone(), &s.opts)))
        .collect::<Vec<_>>();
    let n = ids.len();
    let target = checks::ping::Options::default().target().unwrap();
    let batch = checks::Batch::all(
        ids,
        runner.diagnostics(true),
        Plan::Ping(std::sync::Arc::new(target)),
        Wake::default(),
    );
    let mut successes = 0;
    let mut total = 0;
    loop {
        match batch
            .inbox
            .rx
            .recv_timeout(Duration::from_secs(30))
            .expect("probe deadline")
        {
            checks::Notice::Ping { row, sample } => {
                total += 1;
                if sample.best().millis().is_some() {
                    successes += 1
                }
                println!(
                    "profile {}: first={:?} second={:?} same_tls={} best={:?}",
                    row + 1,
                    sample.first,
                    sample.second,
                    sample.reused,
                    sample.best()
                )
            }
            checks::Notice::Finished => break,
            checks::Notice::Error(e) => panic!("{e}"),
            checks::Notice::Result { .. } | checks::Notice::Speed { .. } => panic!("not a manual check"),
        }
    }
    assert_eq!(total, n);
    println!("profiles tested={total}, successful={successes}; no desktop inbound");
    assert!(successes > 0, "no verified HTTP response")
}
