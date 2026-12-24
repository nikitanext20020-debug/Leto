mod browser;
mod chat;
mod countries;
mod guard;
mod import;
mod internet;
mod options;
#[cfg(all(test, feature = "ui-lab"))]
mod preflight;
mod recovery;
mod routes;
mod sites;
mod subscription;
mod telemetry;
use crate::{
    health::Health,
    mail::Wake,
    policy::{Metadata, Mode, Settings},
};
use checks::Plan;
const PING_READY: u32 = WM_APP + 1;
const WEB_READY: u32 = WM_APP + 2;
const LOADED: u32 = WM_APP + 3;
const VERIFIED: u32 = WM_APP + 4;
const CORE_EXIT: u32 = WM_APP + 5;
const TRAFFIC: u32 = WM_APP + 6;
const UPDATED: u32 = WM_APP + 7;
const WIDGET_CLICK: u32 = WM_APP + 8;
const ACTIVE_PATH: u32 = WM_APP + 9;
const QR_READY: u32 = WM_APP + 11;
const CHAT_READY: u32 = WM_APP + 12;
const ALL_UPDATED: u32 = WM_APP + 13;
const SITE_READY: u32 = WM_APP + 15;
const SHORTCUT: u32 = WM_APP + 14;
fn isolated() -> bool {
    static ISOLATED: std::sync::LazyLock<bool> =
        std::sync::LazyLock::new(|| std::env::args_os().any(|a| a == "--isolated"));
    cfg!(test) || *ISOLATED
}
#[cfg(all(test, feature = "ui-lab"))]
pub(crate) static LOGIN_FIXTURE: std::sync::OnceLock<u16> = std::sync::OnceLock::new();
fn from_login() -> bool {
    #[cfg(all(test, feature = "ui-lab"))]
    if LOGIN_FIXTURE.get().is_some() {
        return true;
    }
    std::env::args_os().any(|a| a == "--startup")
}
#[derive(Debug, PartialEq, Eq)]
enum Boot {
    None,
    Missing,
    Tray,
    Elevate,
    NoRights,
    Connect,
}
fn boot_action(s: &State, login: bool, admin: bool, relaunched: bool) -> Boot {
    if s.engine.is_some() || s.pending.is_some() || (login && !s.opts.startup) {
        return Boot::None;
    }
    if !s.opts.connect {
        return if login && s.persisted && s.selected.is_some() {
            Boot::Tray
        } else {
            Boot::None
        };
    }
    if !s.persisted || s.selected.is_none() {
        return Boot::Missing;
    }
    if s.opts.mode.tun() && !admin {
        return if relaunched {
            Boot::NoRights
        } else {
            Boot::Elevate
        };
    }
    Boot::Connect
}
fn job<T: Send + 'static>(ui: Ui, msg: u32, f: impl FnOnce() -> T + Send + 'static) -> Receiver<T> {
    let (tx, rx) = mpsc::channel();
    let hwnd = ui.0 as usize;
    thread::spawn(move || {
        if tx.send(f()).is_ok() {
            unsafe {
                PostMessageW(hwnd as _, msg, 0, 0);
            }
        }
    });
    rx
}

mod sources;
mod tray;
use super::library::{Library, Saved, Usage, MAX_BYTES, SAVE};
mod engine;
use super::checks::{self, Gateway, Outcome};
use engine::{Engine, Runner};
mod ping;
mod table;
use super::servers::{self, Delay, PingStats, Row, Sort};
mod meter;
mod paint;
use super::profile::{self, List, Res, LIMIT};
use sha2::{Digest, Sha256};
use std::{
    cell::RefCell,
    ffi::c_void,
    io::Write,
    os::windows::{io::AsRawHandle, process::CommandExt},
    process::{Child, Command, Stdio},
    ptr::{null, null_mut},
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
    time::{Duration, Instant},
};
use windows_sys::{
    core::w,
    Win32::{
        Foundation::*,
        Networking::WinHttp::*,
        Security::Cryptography::*,
        System::{JobObjects::*, LibraryLoader::GetModuleHandleW, Registry::*, Threading::*},
        UI::{
            Controls::{CheckDlgButton, IsDlgButtonChecked},
            Input::KeyboardAndMouse::EnableWindow,
            Shell::IsUserAnAdmin,
            WindowsAndMessaging::*,
        },
    },
};
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

struct Http(*mut c_void);
impl Http {
    fn new(p: *mut c_void) -> Res<Self> {
        if p.is_null() {
            Err(NET)
        } else {
            Ok(Self(p))
        }
    }
}
impl Drop for Http {
    fn drop(&mut self) {
        unsafe {
            WinHttpCloseHandle(self.0);
        }
    }
}
const NET: &str = "Не удалось загрузить подписку. Проверьте адрес и доступ к сети.";
struct Loaded {
    list: List,
    entry: Option<Saved>,
    remember: bool,
}
fn pick_file(h: HWND) -> Res<Option<std::path::PathBuf>> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::UI::Controls::Dialogs::*;
    let mut name = vec![0u16; 32768];
    let mut dlg = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: h,
        lpstrFile: name.as_mut_ptr(),
        nMaxFile: name.len() as u32,
        lpstrTitle: w!("Открыть подписку"),
        lpstrFilter: w!(
            "Подписки и QR\0*.json;*.txt;*.yaml;*.yml;*.png;*.jpg;*.jpeg;*.bmp\0Все файлы\0*.*\0"
        ),
        Flags: OFN_FILEMUSTEXIST
            | OFN_PATHMUSTEXIST
            | OFN_NOCHANGEDIR
            | OFN_DONTADDTORECENT
            | OFN_HIDEREADONLY,
        ..Default::default()
    };
    unsafe {
        if GetOpenFileNameW(&mut dlg) == 0 {
            return if CommDlgExtendedError() == 0 {
                Ok(None)
            } else {
                Err("Не удалось открыть диалог выбора файла.")
            };
        }
    }
    let n = name.iter().position(|c| *c == 0).unwrap_or(name.len());
    Ok(Some(std::ffi::OsString::from_wide(&name[..n]).into()))
}
fn read_file(path: &std::path::Path) -> Res<List> {
    use std::io::Read;
    let f = std::fs::File::open(path).map_err(|_| "Не удаётся открыть файл.")?;
    let mut content = String::new();
    f.take(LIMIT as u64 + 1)
        .read_to_string(&mut content)
        .map_err(|_| "Нужен файл в кодировке UTF-8.")?;
    profile::parse(&content)
}
const KEY: *const u16 = w!("Software\\LetoDesktop");
const VALUE: *const u16 = w!("Source");

fn crypt(b: &[u8], protect: bool) -> Res<Vec<u8>> {
    let input = CRYPT_INTEGER_BLOB {
        cbData: b.len() as u32,
        pbData: b.as_ptr().cast_mut(),
    };
    let mut out = CRYPT_INTEGER_BLOB::default();
    unsafe {
        let ok = if protect {
            CryptProtectData(
                &input,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        } else {
            CryptUnprotectData(
                &input,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        };
        if ok == 0 || out.pbData.is_null() {
            return Err(SAVE);
        }
        let vec = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        LocalFree(out.pbData.cast());
        Ok(vec)
    }
}
fn save(lib: &Library) -> Res<()> {
    if isolated() {
        return Ok(());
    }
    load_library()?; // Never replace an unreadable DPAPI record.
    unsafe {
        if lib.entries.is_empty() {
            return match RegDeleteKeyValueW(HKEY_CURRENT_USER, KEY, VALUE) {
                ERROR_SUCCESS | ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(()),
                _ => Err(SAVE),
            };
        }
        let data = crypt(&lib.encode()?, true)?;
        if RegSetKeyValueW(
            HKEY_CURRENT_USER,
            KEY,
            VALUE,
            REG_BINARY,
            data.as_ptr().cast(),
            data.len() as u32,
        ) != ERROR_SUCCESS
        {
            return Err(SAVE);
        }
        Ok(())
    }
}
fn restore() -> Res<Library> {
    if isolated() {
        #[cfg(all(test, feature = "ui-lab"))]
        if let Some(port) = LOGIN_FIXTURE.get() {
            let mut entry = Saved::from_source(format!("socks5://127.0.0.1:{port}#DE"));
            entry.mode = Some(Mode::Manual);
            let mut lib = Library::default();
            lib.upsert(entry)?;
            return Ok(lib);
        }
        return Ok(Library::default());
    }
    load_library()
}
fn load_library() -> Res<Library> {
    let mut len = 0u32;
    let read = |buf: *mut c_void, count: &mut u32| unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            KEY,
            VALUE,
            RRF_RT_REG_BINARY,
            null_mut(),
            buf,
            count,
        )
    };
    match read(null_mut(), &mut len) {
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(Library::default()),
        ERROR_SUCCESS if len > 0 && len as usize <= MAX_BYTES + 16384 => {
            let mut buf = vec![0u8; len as usize];
            if read(buf.as_mut_ptr().cast(), &mut len) != ERROR_SUCCESS {
                return Err(SAVE);
            }
            Library::decode(&crypt(&buf[..len as usize], false)?)
        }
        _ => Err(SAVE),
    }
}
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Status {
    #[default]
    Offline,
    Checking,
    Online,
    Limited,
    Failed,
    Unverified,
    Retrying,
    Blocked,
}
#[derive(Clone)]
struct CachedRow {
    speed: checks::speed::Speed,
    delay: Delay,
    ping: PingStats,
    ping_at: Option<Instant>,
    sites: checks::Report,
    checked_at: Option<Instant>,
    site_age: [Option<Instant>; 3],
    ip: Option<std::net::IpAddr>,
}
type BatchUpdateItem = (String, Res<(String, Usage, Metadata, usize)>);
#[derive(Default)]
struct State {
    cache: std::collections::HashMap<String, CachedRow>,
    sub_view: std::collections::HashMap<String, (Sort, bool, bool)>,
    batch_update: Option<Receiver<Vec<BatchUpdateItem>>>,
    connect_after_load: bool,
    import_request: Option<(String, bool)>,
    minimize_after_connect: bool,
    hidden: Vec<(profile::Profile, Row)>,
    excluded: Vec<String>,
    qr: Option<Receiver<Res<String>>>,
    opts: Settings,
    runner: Option<Runner>,
    verifying: Option<Receiver<Res<Runner>>>,
    update: Option<Receiver<Res<Loaded>>>,
    next_import: Option<Loaded>,
    health: Health,
    candidates: Vec<usize>,
    actual: Option<usize>,
    preview: Option<usize>,
    chat: Option<chat::Chat>,
    background: bool,
    comparing: bool,
    foreground: Option<browser::Foreground>,
    site_query: Option<browser::Query>,
    prefs_error: bool,
    widget: Option<HWND>,
    widget_pos: Option<POINT>,
    api: Option<telemetry::Api>,
    stats: Option<telemetry::Session>,
    path_job: Option<Receiver<Option<usize>>>,
    pending_auto: Option<(checks::Report, Instant)>,
    rate: String,
    traffic_total: u64,
    retry_solo: bool,
    items: Vec<profile::Profile>,
    rows: Vec<Row>,
    ids: Vec<usize>,
    selected: Option<usize>,
    sort: Sort,
    pings: Option<ping::Job>,
    pending: Option<Receiver<Res<Loaded>>>,
    library: Library,
    entry: Option<Saved>,
    gateway: Option<Gateway>,
    checks: Option<checks::Batch>,
    choose_after: bool,
    check_scope: Vec<usize>,
    web_groups: Vec<Vec<usize>>,
    status: Status,
    favorites: bool,
    working: bool,
    tray: bool,
    taskbar_msg: u32,
    uptime: Option<Instant>,
    persisted: bool,
    dirty: bool,
    store_readable: bool,
    engine: Option<Engine>,
    recovery: recovery::Recovery,
    local_file: bool,
    sample: Option<meter::Reading>,
}
thread_local! {static STATE:RefCell<State>=RefCell::new(State::default());}
#[derive(Copy, Clone)]
struct Ui(HWND);
impl Ui {
    fn set(self, id: i32, s: &str) {
        unsafe {
            SetDlgItemTextW(self.0, id, wide(s).as_ptr());
        }
    }
    fn message(self, s: &str) {
        self.set(109, s)
    }
    fn show(self, id: i32, b: bool) {
        unsafe {
            ShowWindow(GetDlgItem(self.0, id), if b { SW_SHOWNA } else { SW_HIDE });
        }
    }
    fn enable(self, id: i32, b: bool) {
        unsafe {
            EnableWindow(GetDlgItem(self.0, id), b as i32);
        }
    }
    fn send(self, id: i32, msg: u32, w: usize, l: isize) -> isize {
        unsafe { SendDlgItemMessageW(self.0, id, msg, w, l) }
    }
    fn input(self) -> String {
        let mut buf = vec![0u16; 65536];
        let n = unsafe { GetDlgItemTextW(self.0, 101, buf.as_mut_ptr(), buf.len() as i32) };
        String::from_utf16_lossy(&buf[..n as usize])
    }
    fn remember(self) -> bool {
        unsafe { IsDlgButtonChecked(self.0, 103) == 1 }
    }
    fn checked(self, id: i32, value: bool) {
        unsafe {
            CheckDlgButton(self.0, id, u32::from(value));
        }
    }
    fn tun(self) -> bool {
        paint::tun()
    }
    fn hint(self, s: &State) {
        let admin = unsafe { IsUserAnAdmin() != 0 };
        let m = s.opts.mode;
        let msg = match m {
            Mode::All if !admin => "TUN требует прав администратора.".into(),
            Mode::All if s.opts.ru => "Весь ПК · Россия напрямую".into(),
            Mode::All => "Весь трафик компьютера через VPN".into(),
            Mode::Only => format!("Через VPN: {} · остальные напрямую", s.opts.apps.len()),
            Mode::Except => format!("Напрямую: {} · остальные через VPN", s.opts.apps.len()),
            Mode::System => "Системный прокси Windows · порт 20808".into(),
            Mode::Manual => "HTTP / SOCKS5 · 127.0.0.1:20808".into(),
        };
        self.set(108, &msg);
        unsafe {
            ShowWindow(
                GetDlgItem(self.0, 134),
                if m.tun() && !admin {
                    SW_SHOWNA
                } else {
                    SW_HIDE
                },
            );
        }
    }
    fn refresh(self, s: &State) {
        let live = s.engine.is_some();
        let idle = !live && s.pending.is_none() && s.qr.is_none();
        let has = !s.items.is_empty() || !s.hidden.is_empty();
        self.enable(143, idle && has);
        let selected = s.selected.is_some();
        let busy = s.checks.is_some();
        let chat = s.chat.is_some();
        let ping = s.pings.is_some();
        let can_test =
            !s.items.is_empty() && s.runner.is_some() && s.pending.is_none() && s.qr.is_none();
        paint::source(self, has);
        let not_loading = s.pending.is_none() && s.qr.is_none();
        let multi = has && s.library.entries.len() > 1;
        paint::sub_switcher(self, multi);
        for id in [101, 114, 138] {
            self.show(id, !has);
        }
        for id in [104, 139] {
            self.show(id, has);
        }
        for id in [144, 145] {
            self.show(id, multi);
        }
        self.show(
            102,
            !has || s
                .entry
                .as_ref()
                .is_some_and(|e| e.source.starts_with("https://")),
        );
        self.show(103, !s.local_file);
        self.enable(
            141,
            !ping && (chat || (can_test && (!busy || s.background))),
        );
        self.set(
            141,
            &s.chat
                .as_ref()
                .map_or_else(|| "Проверить ChatGPT".into(), chat::Chat::caption),
        );
        paint::status(self, s.shown());
        for id in [101, 107, 114, 134, 136, 138] {
            self.enable(id, idle)
        }
        self.enable(104, not_loading && (!live || s.store_readable));
        self.enable(
            102,
            idle || (live
                && not_loading
                && s.update.is_none()
                && s.entry
                    .as_ref()
                    .is_some_and(|e| e.source.starts_with("https://"))),
        );
        for id in [112, 131, 137, 144, 145] {
            self.enable(id, not_loading);
        }
        self.enable(
            103,
            not_loading && (!live || !s.persisted) && !s.local_file && s.store_readable,
        );
        self.enable(106, not_loading && has);
        self.enable(116, not_loading);
        let speed = s.checks.as_ref().is_some_and(|b| b.plan == Plan::Speed);
        let visible = s
            .preview
            .or(s.actual)
            .or(s.selected)
            .is_some_and(|i| s.ids.contains(&i));
        self.enable(
            115,
            speed || (!ping && !busy && !chat && can_test && visible),
        );
        self.enable(
            122,
            ping || (!speed && ((busy && !s.background) || (!busy && can_test && !chat))),
        );
        self.enable(
            123,
            can_test && !s.ids.is_empty() && !busy && !chat && !ping,
        );
        self.enable(127, can_test && selected && !busy && !chat && !ping);
        self.enable(
            139,
            not_loading && (s.entry.is_some() || !s.library.entries.is_empty()),
        );
        let offer = live && s.health.offer.is_some() && !busy && !chat && s.preview.is_none();
        unsafe {
            ShowWindow(
                GetDlgItem(self.0, 140),
                if offer { SW_SHOWNA } else { SW_HIDE },
            );
            ShowWindow(
                GetDlgItem(self.0, 127),
                if offer { SW_HIDE } else { SW_SHOWNA },
            );
        }
        self.enable(128, selected && s.pending.is_none());
        self.enable(119, selected);
        self.enable(133, selected);
        self.enable(111, s.sample.is_none() && (!busy || live) && !chat);
        for id in [117, 118, 124, 126, 129, 130] {
            self.enable(id, has && s.pending.is_none());
        }
        self.set(
            110,
            if live || s.held() {
                "Отключить"
            } else {
                "Подключить"
            },
        );
        self.set(
            115,
            if speed {
                "Стоп"
            } else {
                "Скорость"
            },
        );
        self.set(
            122,
            if ping || (busy && !s.background && !speed) {
                "Стоп"
            } else {
                "Задержка"
            },
        );
        self.set(
            127,
            if s.preview.is_some() {
                "Сменить сервер"
            } else {
                "Тест сервера"
            },
        );
        self.enable(
            110,
            live || s.held() || (idle && selected && s.runner.is_some()),
        );
    }
    fn elevate(self, s: &mut State) {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::UI::Shell::ShellExecuteW;
        if s.engine.is_some() || s.pending.is_some() {
            return;
        }
        self.flush(s);
        if (!self.input().is_empty() || s.local_file) && !s.persisted {
            self.message("Для перезапуска сохраните подписку или запустите Лето от имени администратора и вставьте ключ снова.");
            return;
        }
        let Ok(path) = std::env::current_exe() else {
            return;
        };
        let path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let args = if isolated() {
            w!("--isolated --elevated")
        } else if from_login() {
            w!("--startup --elevated")
        } else {
            w!("--elevated")
        };
        unsafe {
            let result = ShellExecuteW(
                self.0,
                w!("runas"),
                path.as_ptr(),
                args,
                null(),
                SW_SHOWNORMAL,
            );
            if result as isize > 32 {
                PostMessageW(self.0, WM_CLOSE, 0, 0);
            } else {
                self.message("Запрос прав отменён. VPN не подключён.");
            }
        }
    }
    fn teardown(self, s: &mut State) {
        s.minimize_after_connect = false;
        self.clear_web(s);
        self.stop_chat(s);
        self.ping_stop(s);
        s.preview = None;
        s.stats = None;
        s.api = None;
        s.path_job = None;
        s.pending_auto = None;
        s.rate.clear();
        s.traffic_total = 0;
        s.gateway = None;
        s.engine = None;
        s.uptime = None;
        s.status = Status::Offline;
        s.health.reset();
        s.candidates.clear();
        s.actual = None;
        self.end_measure(s, false);
        self.set(135, "");
        self.set(120, "Задержка от 800 мс выделена красным");
        unsafe {
            KillTimer(self.0, 1);
            KillTimer(self.0, 7);
            KillTimer(self.0, 9);
        }
        paint::progress(self, None);
        self.show_list(s);
        self.tray_refresh(s);
    }
    fn toggle(self, s: &mut State) {
        if s.engine.is_some() || s.held() {
            self.stop(s);
            self.message("Отключено");
            self.apply_update(s);
            return;
        }
        self.connect_again(s);
    }
    fn connect(self, s: &mut State, solo: bool) {
        if s.pending.is_some() || s.engine.is_some() {
            return;
        }
        let Some(runner) = s.runner.clone() else {
            return self.message("Дождитесь проверки файлов ядра.");
        };
        if self.tun() && unsafe { IsUserAnAdmin() } == 0 {
            return self.message("Нажмите «Дать права» для TUN или выберите «Прокси».");
        }
        if let Err(e) = s.opts.validate() {
            return self.message(e);
        }
        self.end_measure(s, false);
        self.stop_chat(s);
        self.web_cancel(s);
        self.ping_stop(s);
        let Some(id) = s.selected else { return };
        self.cancel_retry(s);
        if let Err(e) = self.arm(s) {
            self.connect_failed(s, e);
            self.refresh(s);
            return self.tray_refresh(s);
        }
        let mut ids = Vec::new();
        if !solo && (s.opts.monitor || s.opts.auto) {
            let mut seen = std::collections::BTreeSet::new();
            seen.insert(s.rows[id].route_key());
            let mut choices = servers::order(&s.rows, "", Sort::Best);
            choices.sort_by_key(|&i| {
                (
                    checks::rank(s.rows[i].sites).is_none(),
                    !s.rows[i].favorite,
                    matches!(s.rows[i].sites[0], Outcome::Core),
                )
            });
            let has_xray = crate::bridge::is_xhttp(&s.items[id].out);
            for i in choices {
                // A dormant XHTTP reserve must not add another process to
                // a normal sing-box session unless auto failover was requested.
                if !has_xray && !s.opts.auto && crate::bridge::is_xhttp(&s.items[i].out) {
                    continue;
                }
                if s.rows[i].sites[0] != Outcome::Core && seen.insert(s.rows[i].route_key()) {
                    ids.push(i)
                }
                if ids.len() == 5 {
                    break;
                }
            }
        }
        let result = self.open_route(s, &runner, id, &ids, &s.opts);
        match result {
            Ok((e, gate, api)) => {
                s.engine = Some(e);
                s.gateway = Some(gate);
                s.api = api;
                s.retry_solo = !ids.is_empty();
                s.candidates = ids;
                s.uptime = Some(Instant::now());
                s.status = Status::Checking;
                self.set(135, "00:00:00");
                self.changed(s);
                self.visible_clock(s);
                self.start_check(s, Plan::Fast, false, false, false, true);
            }
            Err(_) if !ids.is_empty() => {
                self.connect(s, true);
                return;
            }
            Err(e) => self.connect_failed(s, e),
        }
        self.refresh(s);
        self.tray_refresh(s);
    }
    fn open_route(
        self,
        s: &State,
        runner: &Runner,
        id: usize,
        ids: &[usize],
        opts: &Settings,
    ) -> Res<(Engine, Gateway, Option<telemetry::Api>)> {
        let others = ids
            .iter()
            .map(|&i| s.items[i].out.clone())
            .collect::<Vec<_>>();
        let meta = s.entry.as_ref().map(|e| e.meta.clone()).unwrap_or_default();

        let gate = Gateway::new()?;
        let mut cfg = profile::config(&s.items[id].out, &others, opts, &meta, &gate)?;
        if opts.mode.tun() && s.items.iter().any(|i| crate::bridge::is_xhttp(&i.out)) {
            runner.allow_service_sidecar(&mut cfg)?;
        }
        let api = if opts.traffic || (opts.auto && !ids.is_empty()) {
            Some(telemetry::Api::attach(&mut cfg)?)
        } else {
            None
        };
        let mut e = runner.spawn(cfg)?;
        e.watch(self.0)?;
        Ok((e, gate, api))
    }
    fn core_exit(self, s: &mut State) {
        if s.engine.as_mut().is_none_or(Engine::alive) {
            return;
        }
        let uptime = s.uptime.map_or(0, |t| t.elapsed().as_secs());
        let early = uptime < 10;
        let retry = s.retry_solo && early;
        let wanted = s.recovery.wanted || !early;
        self.pause(s);
        s.recovery.wanted = wanted;
        if retry {
            self.connect(s, true);
            if s.engine.is_some() {
                return;
            }
        }
        if wanted {
            return self.recover(s, uptime);
        }
        self.stop(s);
        let reason = if early {
            if self.tun() {
                "Сбой запуска TUN. Проверьте права, профиль и другие VPN."
            } else {
                "Не удалось запустить прокси. Проверьте порт 20808 и профиль."
            }
        } else {
            "Ядро остановилось. Подключение прервано."
        };
        self.message(reason);
        self.notify(s, "Лето · нет подключения", reason);
        self.apply_update(s);
    }
    fn visible_clock(self, s: &mut State) {
        self.subscription_info(s);
        unsafe {
            KillTimer(self.0, 1);
        }
        s.stats = None;
        if s.engine.is_some() && !s.tray {
            self.tick(s);
            unsafe {
                SetTimer(self.0, 1, 1000, None);
            }
            if s.opts.traffic {
                if let Some(api) = s.api.clone() {
                    s.stats = Some(telemetry::Session::start(
                        api,
                        Wake::window(self.0, TRAFFIC),
                    ));
                }
            }
        }
    }
    fn tick(self, s: &State) {
        if !s.tray {
            if let Some(t) = s.uptime.map(|t| t.elapsed().as_secs()) {
                self.set(
                    135,
                    &format!("{:02}:{:02}:{:02}", t / 3600, t / 60 % 60, t % 60),
                );
            }
        }
    }
    fn verified(self, s: &mut State) {
        let Some(rx) = s.verifying.as_ref() else {
            return;
        };
        let Ok(value) = rx.try_recv() else { return };
        s.verifying = None;
        match value {
            Ok(r) => {
                s.runner = Some(r);
                if let Err(e) = options::repair_startup(&s.opts) {
                    self.set(120, e)
                } else if !from_login() {
                    if let Some(note) = options::startup_warning(&s.opts) {
                        self.set(120, note);
                    }
                }
                let action = boot_action(
                    s,
                    from_login(),
                    unsafe { IsUserAnAdmin() != 0 },
                    std::env::args_os().any(|a| a == "--elevated"),
                );
                match action {
                    Boot::Connect | Boot::Elevate
                        if s.opts.mode.tun() && ping::leto_tun_active() =>
                    {
                        self.message(
                            "Туннель «Лето» уже работает. Второе подключение не запущено.",
                        );
                    }
                    Boot::None => (),
                    Boot::Missing => self.message(
                        "Автоподключение: нужна сохранённая подписка с доступным сервером.",
                    ),
                    Boot::Tray => {
                        if self.minimize(s) {
                            self.notify(
                                s,
                                "Лето запущено",
                                "Окно свёрнуто в трей: значок рядом с часами.",
                            );
                        }
                    }
                    Boot::Elevate => self.elevate(s),
                    Boot::NoRights => self.message("Нет прав для запуска TUN. VPN не подключён."),
                    Boot::Connect => {
                        s.minimize_after_connect = from_login();
                        self.connect(s, false);
                        if s.engine.is_none() {
                            s.minimize_after_connect = false;
                        }
                    }
                }
            }
            Err(e) => self.message(e),
        }
        self.refresh(s)
    }
    fn handle(self, s: &mut State, msg: u32, wp: usize, lp: isize) -> isize {
        match msg {
            WM_INITDIALOG => {
                unsafe {
                    let icon = LoadIconW(GetModuleHandleW(null()), 10usize as _);
                    for k in [ICON_SMALL, ICON_BIG] {
                        SendMessageW(self.0, WM_SETICON, k as usize, icon as isize);
                    }
                    self.send(
                        101,
                        windows_sys::Win32::UI::Controls::EM_SETLIMITTEXT,
                        65535,
                        0,
                    );
                    paint::init(self);
                    windows_sys::Win32::UI::Shell::DragAcceptFiles(self.0, 1);
                    s.taskbar_msg = RegisterWindowMessageW(w!("TaskbarCreated"));
                }
                let settings = options::read_settings();
                s.prefs_error = settings.is_err();
                s.opts = settings.unwrap_or_default();
                if s.opts.hotkey && !options::shortcut(self.0, true) {
                    s.opts.hotkey = false;
                }
                paint::mode(self, s.opts.mode);
                paint::theme(self, s.opts.dark);
                s.verifying = Some(job(self, VERIFIED, Runner::verified));
                let store = restore();
                s.store_readable = store.is_ok();
                self.reset(s);
                self.hint(s);
                match store {
                    Ok(v) if !v.entries.is_empty() => {
                        let id = v.active.min(v.entries.len() - 1);
                        s.library = v;
                        self.switch(s, id);
                    }
                    Err(_) => self
                        .message("Не удалось прочитать сохранённые данные. Сохранение отключено."),
                    _ => self.message("Добавьте ключ, ссылку или файл подписки."),
                }
                if s.prefs_error {
                    self.message("Не удалось прочитать настройки. Автоподключение пропущено.")
                }
                self.refresh(s);
            }
            WM_TIMER => match wp {
                1 => self.tick(s),
                2 => self.end_measure(s, true),
                6 => self.flush(s),
                7 => self.monitor(s),
                8 => self.update_due(s),
                9 => self.repaint_list(s),
                10 => self.subscription_info(s),
                12 => self.retry(s),
                _ => return 0,
            },
            WM_TIMECHANGE | WM_ACTIVATEAPP if msg == WM_TIMECHANGE || wp != 0 => {
                self.subscription_info(s);
                return 0;
            }
            PING_READY => self.ping_tick(s),
            WEB_READY => self.web_tick(s),
            LOADED => self.loaded(s),
            VERIFIED => self.verified(s),
            CORE_EXIT => self.core_exit(s),
            TRAFFIC => self.traffic(s),
            UPDATED => self.updated(s),
            WIDGET_CLICK => self.restore_window(s),
            ACTIVE_PATH => self.path_ready(s),
            QR_READY => self.qr_done(s),
            CHAT_READY => self.chat_tick(s),
            ALL_UPDATED => self.all_updated(s),
            SHORTCUT => match wp {
                1..=9 => {
                    let idx = wp - 1;
                    if idx < s.library.entries.len() {
                        self.hot_switch(s, idx);
                    }
                }
                10 => self.cycle_subscription(s, true),
                11 => self.cycle_subscription(s, false),
                12 => self.manage_subscriptions(s),
                13 if !s.items.is_empty() => unsafe {
                    let edit = GetDlgItem(self.0, 116);
                    windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus(edit);
                    SendMessageW(edit, windows_sys::Win32::UI::Controls::EM_SETSEL, 0, -1);
                },
                14 if s.entry.is_some() => self.load_current(s),
                15 if !s.items.is_empty() && s.checks.is_none() && s.chat.is_none() => {
                    self.ping_start(s);
                }
                16 => {
                    if s.engine.is_none() {
                        self.select(s);
                        self.connect_again(s);
                    } else if let Some(id) = s.preview {
                        self.switch_prompt(s, id);
                    }
                }
                _ => (),
            },
            WM_DROPFILES => unsafe {
                use std::os::windows::ffi::OsStringExt;
                use windows_sys::Win32::UI::Shell::{DragFinish, DragQueryFileW};
                let drop = wp as _;
                let len = DragQueryFileW(drop, 0, null_mut(), 0);
                if len > 0 && len < 32768 {
                    let mut buf = vec![0u16; len as usize + 1];
                    let got = DragQueryFileW(drop, 0, buf.as_mut_ptr(), buf.len() as u32);
                    DragFinish(drop);
                    if got > 0 && s.pending.is_none() && s.qr.is_none() {
                        let path: std::path::PathBuf =
                            std::ffi::OsString::from_wide(&buf[..got as usize]).into();
                        self.import_path(s, path);
                    }
                } else {
                    DragFinish(drop);
                }
            },
            WM_HOTKEY if wp == 1 && s.opts.hotkey => self.toggle(s),
            WM_SYSCOMMAND if wp as u32 & 0xfff0 == SC_MINIMIZE => return self.minimize(s) as isize,
            tray::EVENT => self.tray_event(s, lp as u32, wp == 0),
            SITE_READY => self.site_ready(s),
            m if s.taskbar_msg != 0 && m == s.taskbar_msg && s.tray => {
                s.tray = false;
                if !self.minimize(s) {
                    self.restore_window(s);
                }
            }
            WM_CLOSE => {
                self.flush(s);
                self.remove_icon(s);
                if s.opts.hotkey {
                    options::shortcut(self.0, false);
                }
                s.stats = None;
                s.batch_update = None;
                s.update = None;
                s.verifying = None;
                s.pings = None;
                s.checks = None;
                s.chat = None;
                s.pending = None;
                s.gateway = None;
                s.engine = None;
                unsafe {
                    EndDialog(self.0, 0);
                }
            }
            WM_CONTEXTMENU if wp == unsafe { GetDlgItem(self.0, 142) } as usize => {
                self.edit_options(s, false, 5)
            }
            WM_CONTEXTMENU if wp == unsafe { GetDlgItem(self.0, 106) } as usize => {
                self.context_details(s, lp)
            }
            WM_CONTEXTMENU
                if wp == unsafe { GetDlgItem(self.0, 139) } as usize
                    || wp == unsafe { GetDlgItem(self.0, 131) } as usize =>
            {
                self.subscription_card_menu(s, lp)
            }
            WM_COMMAND => {
                let id = (wp & 0xffff) as i32;
                let event = (wp >> 16) as u32;
                if event == 0
                    && id > 100
                    && unsafe {
                        windows_sys::Win32::UI::Input::KeyboardAndMouse::IsWindowEnabled(
                            GetDlgItem(self.0, id),
                        )
                    } == 0
                {
                    return 1;
                }
                match (id, event) {
                    (101, EN_CHANGE) if s.engine.is_none() && s.pending.is_none() => {
                        self.edit_source(s)
                    }
                    (101 | 116, EN_SETFOCUS | EN_KILLFOCUS) => unsafe {
                        windows_sys::Win32::Graphics::Gdi::InvalidateRect(self.0, null(), 0);
                    },
                    (102, 0) => self.load_current(s),
                    (114, 0) => self.file(s),
                    (103, 0) => self.remember_click(s),
                    (104, 0) => self.clear(s),
                    (143, 0) => self.countries(s),
                    (131, 0) => self.subscriptions(s),
                    (144, 0) => self.cycle_subscription(s, false),
                    (145, 0) => self.cycle_subscription(s, true),
                    (107, 0) => self.mode(s, Mode::All),
                    (112, 0) => self.preferences(s, true),
                    (136, 0) => self.proxy_menu(s),
                    (137, 0) => self.preferences(s, false),
                    (138, 0) => self.paste(s),
                    (139, 0) => self.manage_subscriptions(s),
                    (140, 0) => self.accept(s),
                    (106, LBN_SELCHANGE) => self.select(s),
                    (106, LBN_DBLCLK) if s.engine.is_none() => {
                        self.select(s);
                        self.connect_again(s);
                    }
                    (116, EN_CHANGE) => self.show_list(s),
                    (106, LBN_DBLCLK) => {
                        if let Some(id) = s.preview {
                            self.switch_prompt(s, id);
                        } else {
                            self.details(s);
                        }
                    }
                    (117 | 118 | 124 | 126, 0) => self.sort(s, id),
                    (115, 0) => {
                        if s.checks.as_ref().is_some_and(|b| b.plan == Plan::Speed) {
                            self.web_cancel(s)
                        } else if let Some(target) = s
                            .preview
                            .or(s.actual)
                            .or(s.selected)
                            .filter(|i| s.ids.contains(i))
                        {
                            self.speed(s, target)
                        }
                    }
                    (122, 0) => {
                        if s.pings.is_some() {
                            self.ping_stop(s)
                        } else if s.checks.is_some() {
                            self.web_cancel(s)
                        } else {
                            s.sort = Sort::Tunnel(true);
                            self.show_list(s);
                            self.start_check(s, Plan::Fast, true, false, false, false)
                        }
                    }
                    (123, 0) => self.best(s),
                    (127, 0) => {
                        if let Some(id) = s.preview {
                            self.switch_prompt(s, id)
                        } else {
                            self.start_check(s, Plan::Full, false, false, false, false)
                        }
                    }
                    (141, 0) => self.test_chat(s),
                    (142, 0) => paint::report::show(
                        self,
                        s.actual.or(s.selected).and_then(|i| s.rows.get(i)),
                        true,
                    ),
                    (128, 0) => self.star(s),
                    (129 | 130, 0) => {
                        s.favorites = unsafe { IsDlgButtonChecked(self.0, 129) == 1 };
                        s.working = unsafe { IsDlgButtonChecked(self.0, 130) == 1 };
                        self.show_list(s);
                        if s.working
                            && s.rows.iter().all(|r| {
                                r.checked_at.is_none() && r.sites[checks::CHAT] == Outcome::Idle
                            })
                            && s.checks.is_none()
                        {
                            self.set(120, "Сначала запустите «Задержка» или проверку ChatGPT.");
                        }
                    }
                    (119 | 133, 0) => self.details(s),
                    (134, 0) => self.elevate(s),
                    (111, 0) => self.measure(s),
                    (110, 0) => self.toggle(s),
                    (IDCANCEL, 0) => {
                        if !self.minimize(s) {
                            unsafe {
                                ShowWindow(self.0, SW_MINIMIZE);
                            }
                        }
                    }
                    _ => return 0,
                }
            }
            _ => return 0,
        }
        1
    }
}
unsafe extern "system" fn dialog(h: HWND, msg: u32, wp: usize, lp: isize) -> isize {
    match msg {
        WM_DRAWITEM if wp == 106 && lp != 0 => {
            paint::draw_row(&*(lp as *const windows_sys::Win32::UI::Controls::DRAWITEMSTRUCT));
            return 1;
        }
        WM_MEASUREITEM if wp == 106 && lp != 0 => {
            (*(lp as *mut windows_sys::Win32::UI::Controls::MEASUREITEMSTRUCT)).itemHeight = 53;
            return 1;
        }
        WM_PAINT => {
            paint::page(h);
            return 1;
        }
        WM_ERASEBKGND => return 1,
        WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX | WM_CTLCOLORSTATIC => return paint::edit(wp as _),
        _ => (),
    }
    if msg < 0xc000
        && !matches!(
            msg,
            WM_INITDIALOG
                | WM_TIMER
                | WM_TIMECHANGE
                | WM_ACTIVATEAPP
                | WM_COMMAND
                | WM_CONTEXTMENU
                | WM_CLOSE
                | WM_SYSCOMMAND
                | WM_HOTKEY
                | WM_DROPFILES
                | PING_READY..=SITE_READY
        )
    {
        return 0;
    }
    // Modal Win32 dialogs dispatch messages while State is borrowed. Replay
    // notifications afterwards instead of dropping a result or polling.
    thread_local! {static QUEUED:std::cell::Cell<u32>=const{std::cell::Cell::new(0)};}
    STATE.with(|cell| {
        let Ok(mut s) = cell.try_borrow_mut() else {
            if (PING_READY..=ALL_UPDATED).contains(&msg) || msg == SITE_READY {
                QUEUED.set(QUEUED.get() | (1 << (msg - PING_READY)));
            }
            return 0;
        };
        let result = Ui(h).handle(&mut s, msg, wp, lp);
        drop(s);
        let bits = QUEUED.replace(0);
        for id in PING_READY..=SITE_READY {
            if bits & (1 << (id - PING_READY)) != 0 {
                PostMessageW(h, id, 0, 0);
            }
        }
        result
    })
}
pub fn run() {
    if browser::helper() {
        return;
    }
    unsafe {
        use windows_sys::Win32::Graphics::GdiPlus::*;
        let mut token = 0;
        let input = GdiplusStartupInput {
            GdiplusVersion: 1,
            DebugEventCallback: 0,
            SuppressBackgroundThread: 0,
            SuppressExternalCodecs: 1,
        };
        GdiplusStartup(&mut token, &input, null_mut());
        if DialogBoxParamW(
            GetModuleHandleW(null()),
            100usize as _,
            null_mut(),
            Some(dialog),
            0,
        ) == -1
        {
            MessageBoxW(
                null_mut(),
                w!("Не удалось открыть окно."),
                w!("Лето"),
                MB_ICONERROR,
            );
        }
        paint::cleanup();
        GdiplusShutdown(token);
    }
}

#[cfg(test)]
mod startup_tests {
    use super::*;
    #[test]
    fn login_is_not_a_privilege_bypass() {
        let mut s = State::default();
        assert_eq!(boot_action(&s, true, false, false), Boot::None);
        s.opts.startup = true;
        s.opts.connect = true;
        assert_eq!(boot_action(&s, true, false, false), Boot::Missing);
        s.persisted = true;
        s.selected = Some(0);
        assert_eq!(boot_action(&s, true, false, false), Boot::Elevate);
        assert_eq!(boot_action(&s, true, false, true), Boot::NoRights);
        assert_eq!(boot_action(&s, true, true, true), Boot::Connect);
        s.opts.mode = Mode::Manual;
        assert_eq!(boot_action(&s, true, false, false), Boot::Connect);
        s.opts.connect = false;
        assert_eq!(boot_action(&s, true, false, false), Boot::Tray);
        assert_eq!(boot_action(&s, false, false, false), Boot::None);
        s.opts.connect = true;
        s.opts.startup = false;
        assert_eq!(boot_action(&s, true, false, false), Boot::None);
    }
}
