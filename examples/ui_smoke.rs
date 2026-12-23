//! Windows-only end-to-end smoke check. Builds no TUN and never touches a
//! user's library. Run with the path to the packaged executable as argument.
#[cfg(windows)]
fn main() {
    unsafe { windows::run() }
}
#[cfg(not(windows))]
fn main() {
    eprintln!("Windows only")
}
#[cfg(windows)]
mod windows {
    use std::{
        process::{Child, Command},
        ptr::{null, null_mut},
        thread,
        time::{Duration, Instant},
    };
    use windows_sys::{
        core::w,
        Win32::{
            Foundation::*,
            Graphics::Gdi::*,
            Storage::Xps::PrintWindow,
            UI::{Input::KeyboardAndMouse::IsWindowEnabled, WindowsAndMessaging::*},
        },
    };
    struct App(Child);
    impl Drop for App {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain([0]).collect()
    }
    fn wait(mut done: impl FnMut() -> bool, which: &str) {
        let start = Instant::now();
        loop {
            if done() {
                return;
            }
            assert!(
                start.elapsed() < Duration::from_secs(30),
                "timeout: {which}"
            );
            thread::sleep(Duration::from_millis(60));
        }
    }
    unsafe fn find(pid: u32, class: *const u16, control: i32) -> HWND {
        let mut h = null_mut();
        loop {
            h = FindWindowExW(null_mut(), h, class, null());
            if h.is_null() {
                return h;
            }
            let mut p = 0;
            GetWindowThreadProcessId(h, &mut p);
            if p == pid && (control == 0 || !GetDlgItem(h, control).is_null()) {
                return h;
            }
        }
    }
    unsafe fn control(h: HWND, id: i32) -> HWND {
        let c = GetDlgItem(h, id);
        assert!(!c.is_null(), "missing control {id}");
        c
    }
    unsafe fn text(h: HWND, id: i32) -> String {
        let mut b = [0u16; 512];
        let n = SendMessageW(control(h, id), WM_GETTEXT, b.len(), b.as_mut_ptr() as isize);
        String::from_utf16_lossy(&b[..n as usize])
    }
    unsafe fn click(h: HWND, id: i32) {
        let c = control(h, id);
        assert!(IsWindowEnabled(c) != 0, "disabled button {id}");
        assert_ne!(PostMessageW(h, WM_COMMAND, id as usize, c as isize), 0);
    }
    unsafe fn ping_page(h: HWND, pid: u32) -> HWND {
        assert_ne!(
            PostMessageW(h, WM_CONTEXTMENU, control(h, 142) as usize, -1),
            0
        );
        let mut pane = null_mut();
        wait(
            || {
                pane = find(pid, w!("#32770"), 259);
                !pane.is_null() && IsWindowVisible(control(pane, 259)) != 0
            },
            "right click ping settings",
        );
        pane
    }
    unsafe fn capture(h: HWND, file: &str) {
        let Some(dir) = std::env::var_os("LETO_SHOTS") else {
            return;
        };
        thread::sleep(Duration::from_millis(300));
        let mut r = RECT::default();
        GetWindowRect(h, &mut r);
        let (width, height) = (r.right - r.left, r.bottom - r.top);
        assert!(width > 0 && height > 0);
        let dc = GetWindowDC(h);
        let back = CreateCompatibleDC(dc);
        let bm = CreateCompatibleBitmap(dc, width, height);
        let prev = SelectObject(back, bm);
        assert_ne!(PrintWindow(h, back, 2), 0);
        SelectObject(back, prev);
        let mut data = vec![0u8; (width * height * 4) as usize];
        let mut info = BITMAPINFO::default();
        info.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        info.bmiHeader.biWidth = width;
        info.bmiHeader.biHeight = -height;
        info.bmiHeader.biPlanes = 1;
        info.bmiHeader.biBitCount = 32;
        let rows = GetDIBits(
            dc,
            bm,
            0,
            height as u32,
            data.as_mut_ptr().cast(),
            &mut info,
            DIB_RGB_COLORS,
        );
        DeleteObject(bm);
        DeleteDC(back);
        ReleaseDC(h, dc);
        assert_eq!(rows, height);
        for px in data.as_chunks_mut::<4>().0 {
            px.swap(0, 2);
            px[3] = 255;
        }
        image::save_buffer(
            std::path::Path::new(&dir).join(file),
            &data,
            width as u32,
            height as u32,
            image::ColorType::Rgba8,
        )
        .unwrap();
    }
    fn cpu(child: &Child) -> u64 {
        use std::os::windows::io::AsRawHandle;
        let mut a = FILETIME::default();
        let mut b = a;
        let mut k = a;
        let mut u = a;
        assert_ne!(
            unsafe {
                windows_sys::Win32::System::Threading::GetProcessTimes(
                    child.as_raw_handle(),
                    &mut a,
                    &mut b,
                    &mut k,
                    &mut u,
                )
            },
            0
        );
        let ticks = |x: FILETIME| ((x.dwHighDateTime as u64) << 32) + x.dwLowDateTime as u64;
        ticks(k) + ticks(u)
    }
    pub unsafe fn run() {
        let path = std::env::args_os().nth(1).expect("path to Leto.exe");
        let lab = std::env::args_os().nth(2).is_some_and(|v| v == "--lab");
        let login = lab && std::env::args_os().nth(3).is_some_and(|v| v == "--login");
        let ports_file = std::env::temp_dir().join(format!(
            "leto-test-{}-{}.txt",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let mut command = Command::new(path);
        command.env_remove("LETO_LAB_LOGIN");
        if login {
            command.env("LETO_LAB_LOGIN", "1");
        }
        if lab {
            command
                .args([
                    "--ignored",
                    "--exact",
                    "checks::lab::desktop_fixture",
                    "--test-threads=1",
                ])
                .env("LETO_UI_PORTS", &ports_file);
        } else {
            command.arg("--isolated");
        }
        let mut app = App(command.spawn().unwrap());
        let pid = app.0.id();
        let mut main = null_mut();
        if login {
            wait(
                || {
                    main = find(pid, w!("#32770"), 110);
                    !main.is_null()
                        && text(main, 110) == "Отключить"
                        && text(main, 109).contains("HTTPS")
                        && IsWindowVisible(main) == 0
                        && !find(pid, w!("Static"), 0).is_null()
                },
                "saved profile login -> HTTPS -> tray",
            );
            std::fs::remove_file(&ports_file).unwrap();
            println!(
                "UI login: saved profile -> {} -> tray (no TUN, no UAC)",
                text(main, 109)
            );
            PostMessageW(main, WM_APP + 10, 1, WM_LBUTTONUP as isize);
            wait(|| IsWindowVisible(main) != 0, "restore login window");
            assert_eq!(text(main, 110), "Отключить");
            PostMessageW(main, WM_CLOSE, 0, 0);
            wait(|| app.0.try_wait().unwrap().is_some(), "login window exit");
            assert!(app.0.wait().unwrap().success());
            println!("UI login: restored and closed");
            return;
        }
        wait(
            || {
                main = find(pid, w!("#32770"), 110);
                !main.is_null() && IsWindowVisible(main) != 0
            },
            "window",
        );
        assert!(
            text(main, 108).contains("20808"),
            "smoke expects manual mode"
        );
        assert_eq!(text(main, 101), "");
        assert!(
            IsWindowVisible(control(main, 102)) != 0,
            "show import action on first launch"
        );
        capture(main, "leto-start.png");
        let ports = if lab {
            let raw = std::fs::read_to_string(&ports_file).unwrap();
            std::fs::remove_file(&ports_file).unwrap();
            raw.lines()
                .map(|s| s.parse::<u16>().unwrap())
                .collect::<Vec<_>>()
        } else {
            vec![]
        };
        // Fresh loopback fixtures, never a user's proxy or a remote server.
        let labels = [
            "DE Frankfurt",
            "NL Amsterdam",
            "FI Helsinki",
            "KZ Almaty",
            "US Seattle",
            "FR Paris",
            "CH Zurich",
        ];
        let src = labels
            .iter()
            .enumerate()
            .map(|(i, name)| {
                if lab {
                    return format!(
                        "socks5://127.0.0.1:{}#{}",
                        ports[i],
                        name.replace(' ', "%20")
                    );
                }
                let socket = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
                let port = socket.local_addr().unwrap().port();
                thread::spawn(move || {
                    for conn in socket.incoming().flatten() {
                        let _ = conn.shutdown(std::net::Shutdown::Both);
                    }
                });
                format!("socks5://127.0.0.1:{port}#{}", name.replace(' ', "%20"))
            })
            .collect::<Vec<_>>()
            .join("\r\n");
        let input = wide(&src);
        SendMessageW(control(main, 101), WM_SETTEXT, 0, input.as_ptr() as isize);
        click(main, 102);
        wait(
            || SendMessageW(control(main, 106), LB_GETCOUNT, 0, 0) == 7,
            "seven rows",
        );
        wait(|| IsWindowEnabled(control(main, 122)) != 0, "verified core");
        println!("UI import=7, core verified, app pid={pid}");
        PostMessageW(main, WM_APP + 14, 15, 0);
        wait(|| text(main, 120).contains("Ответили"), "ping messages");
        println!("UI ping: {}", text(main, 120));
        assert!(text(main, 120).contains("GET · app.notion.com"));
        assert!(text(main, 120).contains(if lab { "6 из 7" } else { "0 из 7" }));
        capture(main, "leto-light.png");
        let p = ping_page(main, pid);
        assert_eq!(text(p, 259), "https://app.notion.com/");
        assert_eq!(text(p, 250), "6");
        for id in [251, 256] {
            assert_eq!(SendMessageW(control(p, id), BM_GETCHECK, 0, 0), 1)
        }
        capture(p, "leto-ping.png");
        click(p, 248);
        wait(|| text(p, 259).contains("firefox.com"), "small preset");
        assert_eq!(SendMessageW(control(p, 258), BM_GETCHECK, 0, 0), 1);
        click(p, 249);
        wait(|| text(p, 259).contains("notion.com"), "reset to Happ");
        SendMessageW(control(p, 253), BM_CLICK, 0, 0);
        assert_eq!(
            IsWindowEnabled(control(p, 259)),
            0,
            "direct mode hides URL options"
        );
        click(p, IDOK);
        wait(
            || IsWindow(p) == 0 && text(main, 118).starts_with("Задержка"),
            "apply TCP",
        );
        PostMessageW(main, WM_APP + 14, 15, 0);
        wait(
            || text(main, 120).contains("Ответили 7 из 7") && text(main, 120).contains("TCP"),
            "TCP loopback",
        );
        println!("UI TCP: {}", text(main, 120));
        let p = ping_page(main, pid);
        SendMessageW(control(p, 252), BM_CLICK, 0, 0);
        SendMessageW(control(p, 257), BM_CLICK, 0, 0);
        SendMessageW(control(p, 250), WM_SETTEXT, 0, w!("2") as isize);
        assert_ne!(IsWindowEnabled(control(p, 259)), 0);
        click(p, IDOK);
        wait(
            || IsWindow(p) == 0 && text(main, 124).starts_with("Скорость"),
            "apply HEAD",
        );
        PostMessageW(main, WM_APP + 14, 15, 0);
        wait(
            || text(main, 120).contains("Ответили") && text(main, 120).contains("HEAD"),
            "HEAD completion",
        );
        println!("UI HEAD: {}", text(main, 120));
        assert!(text(main, 120).contains(if lab { "6 из 7" } else { "0 из 7" }));
        let p = ping_page(main, pid);
        assert_eq!(text(p, 250), "2");
        assert_eq!(SendMessageW(control(p, 257), BM_GETCHECK, 0, 0), 1);
        click(p, 249);
        click(p, IDOK);
        wait(|| IsWindow(p) == 0, "reset after HEAD");
        PostMessageW(main, WM_APP + 14, 15, 0);
        wait(
            || text(main, 120).contains("Ответили") && text(main, 120).contains("GET"),
            "GET after HEAD",
        );
        println!("UI ping settings: presets, method, workers, keepalive and double ok");
        click(main, 122);
        wait(
            || text(main, 120).starts_with("Доступно:"),
            "HTTPS completion",
        );
        println!("UI web: {}", text(main, 120));
        assert_eq!(
            IsWindowVisible(control(main, 101)),
            0,
            "masked URL should be collapsed"
        );
        click(main, 141);
        wait(
            || text(main, 120).starts_with("ChatGPT  ·  Сайт"),
            "ChatGPT all routes",
        );
        println!("UI ChatGPT: {}", text(main, 120));
        assert!(text(main, 120).contains(if lab { "6 из 7" } else { "0 из 7" }));
        capture(main, "leto-after.png");
        let mut pref = null_mut();
        click(main, 137);
        wait(
            || {
                pref = find(pid, w!("#32770"), 215);
                !pref.is_null() && IsWindowVisible(pref) != 0
            },
            "stats prefs",
        );
        SendMessageW(control(pref, 215), BM_SETCHECK, 1, 0);
        click(pref, IDOK);
        wait(|| IsWindow(pref) == 0, "stats applied");
        click(main, 110);
        wait(|| text(main, 110) == "Отключить", "start core");
        wait(
            || text(main, 109).contains(if lab { "HTTPS" } else { "Нет ответа" }),
            "live health on loopback",
        );
        println!("UI live: {}", text(main, 109));
        if lab {
            assert_ne!(IsWindowEnabled(control(main, 104)), 0);
            assert_ne!(IsWindowEnabled(control(main, 103)), 0);
        }
        wait(|| text(main, 113).contains('↓'), "authenticated /traffic");
        println!("UI stats: {}", text(main, 113));
        assert_ne!(
            IsWindowEnabled(control(main, 112)),
            0,
            "app settings while connected"
        );
        let live = text(main, 109);
        click(main, 141);
        wait(
            || text(main, 120).starts_with("ChatGPT  ·  Сайт"),
            "ChatGPT when connected",
        );
        assert_eq!(text(main, 109), live, "ChatGPT must not change live health");
        println!("UI ChatGPT while connected: {}", text(main, 120));
        assert!(text(main, 120).contains(if lab { "6 из 7" } else { "0 из 7" }));
        // Verify ping works while VPN core is actively connected
        PostMessageW(main, WM_APP + 14, 15, 0);
        wait(
            || text(main, 120).contains("Ответили"),
            "ping while connected",
        );
        assert_eq!(
            text(main, 110),
            "Отключить",
            "core stayed connected during ping"
        );
        println!("UI ping while connected: {}", text(main, 120));
        assert_eq!(
            text(main, 109),
            live,
            "ping must not replace the live tunnel check"
        );
        assert!(text(main, 120).contains(if lab { "6 из 7" } else { "0 из 7" }));
        capture(main, "leto-live.png");
        click(main, 119);
        let mut report = null_mut();
        wait(
            || {
                report = find(pid, w!("#32770"), 261);
                !report.is_null() && IsWindowVisible(report) != 0
            },
            "server detail times",
        );
        capture(report, "leto-details.png");
        click(report, IDOK);
        wait(|| IsWindow(report) == 0, "close details");
        click(main, 111);
        wait(|| text(main, 113).contains("CPU"), "resource snapshot");
        println!("UI meter: {}", text(main, 113));
        PostMessageW(main, WM_SYSCOMMAND, SC_MINIMIZE as usize, 0);
        let mut badge = null_mut();
        wait(
            || {
                badge = find(pid, w!("Static"), 0);
                IsWindowVisible(main) == 0 && !badge.is_null() && IsWindowVisible(badge) != 0
            },
            "minimized + badge",
        );
        capture(badge, "leto-widget.png");
        let before = text(main, 135);
        let a = cpu(&app.0);
        thread::sleep(Duration::from_secs(3));
        println!(
            "UI hidden_cpu_ms={:.3} over 3 s",
            cpu(&app.0).saturating_sub(a) as f64 / 10000.
        );
        assert_eq!(text(main, 135), before, "hidden clock woke up");
        println!("UI tray=ok, badge=ok, hidden uptime frozen");
        PostMessageW(main, WM_APP + 10, 1, WM_LBUTTONUP as isize);
        wait(|| IsWindowVisible(main) != 0, "restore");
        click(main, 110);
        wait(|| text(main, 110) == "Подключить", "stop core");
        // Save first subscription in Manual mode, add a second Manual-mode subscription,
        // verify Subscription Manager rename, ‹/› quick switch, and live hot-switch while connected!
        SendMessageW(control(main, 103), BM_SETCHECK, 1, 0);
        click(main, 103);
        wait(
            || text(main, 131).contains("1"),
            "first subscription saved in manual mode",
        );
        click(main, 104);
        wait(
            || IsWindowVisible(control(main, 101)) != 0,
            "add second source",
        );
        let sub2 = wide(&src.lines().take(3).collect::<Vec<_>>().join("\r\n"));
        SendMessageW(control(main, 101), WM_SETTEXT, 0, sub2.as_ptr() as isize);
        click(main, 102);
        wait(
            || SendMessageW(control(main, 106), LB_GETCOUNT, 0, 0) == 3,
            "three rows in second sub",
        );
        SendMessageW(control(main, 103), BM_SETCHECK, 1, 0);
        click(main, 103);
        wait(
            || text(main, 131).contains("2") && IsWindowVisible(control(main, 144)) != 0,
            "two saved subscriptions + ‹/› nav visible",
        );
        let mut sub_modal = null_mut();
        click(main, 139);
        wait(
            || {
                sub_modal = find(pid, w!("#32770"), 271);
                !sub_modal.is_null() && IsWindowVisible(sub_modal) != 0
            },
            "subscription manager dialog",
        );
        SendMessageW(
            control(sub_modal, 272),
            WM_SETTEXT,
            0,
            w!("Резерв ЕС") as isize,
        );
        click(sub_modal, 273);
        capture(sub_modal, "leto-subs.png");
        click(sub_modal, IDCANCEL);
        wait(|| IsWindow(sub_modal) == 0, "close subscription manager");
        assert_eq!(text(main, 139), "Резерв ЕС");
        // Connect on sub 2, then hot-switch to sub 1 via ‹ (144) WHILE CONNECTED!
        click(main, 110);
        wait(
            || text(main, 110) == "Отключить",
            "connect sub 2 before hot-switch",
        );
        click(main, 144);
        wait(
            || {
                SendMessageW(control(main, 106), LB_GETCOUNT, 0, 0) == 7
                    && text(main, 110) == "Отключить"
            },
            "live hot-switch to sub 1 with auto-reconnect",
        );
        if lab {
            for value in ["https://broken input", src.lines().next().unwrap()] {
                click(main, 104);
                let mut add = null_mut();
                wait(
                    || {
                        add = find(pid, w!("#32770"), 301);
                        !add.is_null() && IsWindowVisible(add) != 0
                    },
                    "live add dialog",
                );
                let edit = control(add, 301);
                assert_ne!(GetWindowLongPtrW(edit, GWL_STYLE) & ES_PASSWORD as isize, 0);
                SendMessageW(edit, WM_SETTEXT, 0, wide(value).as_ptr() as isize);
                assert_ne!(IsWindowEnabled(control(add, IDOK)), 0);
                capture(add, "leto-add.png");
                click(add, IDOK);
                if value.contains(' ') {
                    wait(
                        || text(add, 302).contains("без пробелов"),
                        "failed add preserves current",
                    );
                    capture(add, "leto-add-error.png");
                    assert!(text(main, 131).contains('2'));
                    click(add, IDCANCEL);
                    wait(|| IsWindow(add) == 0, "cancel add");
                } else {
                    wait(|| IsWindow(add) == 0, "close add");
                    wait(|| text(main, 131).contains('3'), "added while connected");
                }
                assert_eq!(text(main, 110), "Отключить");
                assert_eq!(SendMessageW(control(main, 106), LB_GETCOUNT, 0, 0), 7);
            }
            println!(
                "UI live add: invalid kept 2; valid saved 3; connected, 7 active rows unchanged"
            );
        }
        click(main, 110);
        wait(
            || text(main, 110) == "Подключить",
            "stop core after hot-switch",
        );
        println!("UI subscription manager + live hot-switch=ok");
        click(main, 112);
        let mut modal = null_mut();
        wait(
            || {
                modal = find(pid, w!("#32770"), 203);
                !modal.is_null() && IsWindowVisible(modal) != 0
            },
            "apps",
        );
        let list = control(modal, 203);
        let n = SendMessageW(list, LB_GETCOUNT, 0, 0);
        assert!(n > 0);
        let _ = SendMessageW(list, LB_SETSEL, 1, 0);
        let search = control(modal, 208);
        SendMessageW(
            search,
            WM_SETTEXT,
            0,
            w!("no-match-leto-1234567890") as isize,
        );
        assert_eq!(SendMessageW(list, LB_GETCOUNT, 0, 0), 0);
        assert_eq!(
            text(modal, 207),
            "Выбрано: 1",
            "keep selected files across filtering"
        );
        capture(modal, "leto-apps.png");
        SendMessageW(search, WM_SETTEXT, 0, w!("") as isize);
        assert_eq!(SendMessageW(list, LB_GETSELCOUNT, 0, 0), 1);
        println!("UI app filter preserves selection=ok");
        click(modal, IDOK);
        wait(
            || text(main, 108).contains("Через VPN: 1"),
            "apply app list",
        );
        println!("UI process selection=1, available={n}");
        click(main, 137);
        wait(
            || {
                modal = find(pid, w!("#32770"), 220);
                !modal.is_null() && IsWindowVisible(modal) != 0
            },
            "settings",
        );
        capture(modal, "leto-settings.png");
        for (tab, id) in [(246, 251), (242, 216), (244, 224), (245, 227), (243, 220)] {
            click(modal, tab);
            wait(
                || IsWindowVisible(control(modal, id)) != 0,
                "preference page",
            );
            assert_eq!(IsWindowVisible(control(modal, 212)), 0);
        }
        println!("UI settings 6 tabs=ok");
        SendMessageW(control(modal, 220), BM_SETCHECK, 1, 0);
        click(modal, IDOK);
        wait(|| IsWindow(modal) == 0, "close settings");
        capture(main, "leto-dark.png");
        click(main, 107);
        click(main, 104);
        wait(|| IsWindowVisible(control(main, 101)) != 0, "new source");
        let many = wide(&"socks5://127.0.0.1:1#GB\n".repeat(2048));
        SendMessageW(control(main, 101), WM_SETTEXT, 0, many.as_ptr() as isize);
        let start = Instant::now();
        click(main, 102);
        wait(
            || SendMessageW(control(main, 106), LB_GETCOUNT, 0, 0) == 2048,
            "virtual rows",
        );
        println!(
            "UI virtual_rows=2048 import_ms={}",
            start.elapsed().as_millis()
        );
        PostMessageW(main, WM_CLOSE, 0, 0);
        wait(|| app.0.try_wait().unwrap().is_some(), "window exit");
        assert!(app.0.wait().unwrap().success());
        println!("UI close=ok");
    }
}
