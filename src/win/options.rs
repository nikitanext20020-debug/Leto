use super::*;
use crate::policy::{valid_path, Mode, Settings};
use checks::ping::{Method, Mode as PingMode, Options as PingOptions};
use windows_sys::Win32::{
    System::ProcessStatus::K32EnumProcesses,
    UI::{
        Controls::Dialogs::*,
        Input::KeyboardAndMouse::{
            RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_CONTROL, MOD_NOREPEAT,
        },
    },
};
const PREFS: *const u16 = w!("Settings05");
const RUN: *const u16 = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const STARTUP: *const u16 = w!("LetoDesktop");
/// Task Manager / Settings keep their "disabled at startup" decision here,
/// separate from the Run value itself.
const APPROVED: *const u16 =
    w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run");
pub(super) fn read_settings() -> Res<Settings> {
    if isolated() {
        return Ok(Settings {
            #[cfg(all(test, feature = "ui-lab"))]
            startup: LOGIN_FIXTURE.get().is_some(),
            #[cfg(all(test, feature = "ui-lab"))]
            connect: LOGIN_FIXTURE.get().is_some(),
            mode: Mode::Manual,
            ..Default::default()
        });
    }
    load_settings()
}
pub(super) fn load_settings() -> Res<Settings> {
    let mut b = vec![0u8; 1024 * 1024];
    let mut len = b.len() as u32;
    match unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            KEY,
            PREFS,
            RRF_RT_REG_BINARY,
            null_mut(),
            b.as_mut_ptr().cast(),
            &mut len,
        )
    } {
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(Settings::default()),
        ERROR_SUCCESS => {
            let mut s: Settings =
                serde_json::from_slice(&crypt(&b[..len as usize], false)?).map_err(|_| SAVE)?;
            s.interval = s.interval.clamp(30, 1800);
            s.validate()?;
            Ok(s)
        }
        _ => Err(SAVE),
    }
}
fn store(s: &Settings) -> Res<()> {
    if isolated() {
        return Ok(());
    }
    load_settings()?;
    let b = crypt(&serde_json::to_vec(s).map_err(|_| SAVE)?, true)?;
    if unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            KEY,
            PREFS,
            REG_BINARY,
            b.as_ptr().cast(),
            b.len() as u32,
        )
    } != ERROR_SUCCESS
    {
        return Err(SAVE);
    }
    Ok(())
}
// A tray edit must not persist temporary session overrides (mode, widget,
// hotkey) or overwrite a concurrent edit made in another copy of Leto.
pub(super) fn save_sites(old: &Settings, next: &Settings) -> Res<()> {
    if isolated() {
        return Ok(());
    }
    let mut stored = load_settings()?;
    if old.personal != stored.personal || old.direct_hosts != stored.direct_hosts {
        return Err("Список уже изменён. Перезапустите Лето и повторите.");
    }
    stored.personal = next.personal;
    stored.direct_hosts.clone_from(&next.direct_hosts);
    stored.validate()?;
    store(&stored)
}
fn prepare_id(draft: &mut Settings) -> Res<()> {
    if !draft.device {
        return Ok(());
    }
    if draft.installation.is_empty() {
        let mut b = [0u8; 32];
        getrandom::fill(&mut b).map_err(|_| "Не удалось создать ID установки.")?;
        draft.installation = format!("{:x}", Sha256::digest(b));
    }
    if draft.installation.len() != 64 {
        return Err("Сохранённый ID повреждён. Новый ID не создавался.");
    }
    Ok(())
}
pub(super) fn enable_device(opts: &mut Settings) -> Res<()> {
    // Read the latest preferences before modifying this single option.
    let mut draft = read_settings()?;
    draft.device = true;
    prepare_id(&mut draft)?;
    store(&draft)?;
    opts.installation = draft.installation;
    opts.device = true;
    Ok(())
}
const RUN_ERROR: &str = "Не удалось обновить автозапуск Windows.";
fn registration(exe: &std::path::Path) -> Res<String> {
    let path = exe.to_str().ok_or(RUN_ERROR)?;
    let cmd = format!("\"{path}\" --startup");
    if !exe.is_absolute() || path.contains('"') || cmd.encode_utf16().count() > 260 {
        return Err(
            "Путь к Лету слишком длинный для автозапуска. Перенесите папку ближе к корню диска.",
        );
    }
    Ok(cmd)
}
fn read_run() -> Res<Option<String>> {
    let mut buf = [0u16; 512];
    let mut bytes = std::mem::size_of_val(&buf) as u32;
    match unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN,
            STARTUP,
            RRF_RT_REG_SZ,
            null_mut(),
            buf.as_mut_ptr().cast(),
            &mut bytes,
        )
    } {
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(None),
        ERROR_SUCCESS => {
            let len = buf.iter().position(|v| *v == 0).ok_or(RUN_ERROR)?;
            String::from_utf16(&buf[..len])
                .map(Some)
                .map_err(|_| RUN_ERROR)
        }
        _ => Err(RUN_ERROR),
    }
}
fn write_run(command: Option<&str>) -> Res<()> {
    if isolated() {
        return Ok(());
    }
    if let Some(command) = command {
        let cmd = wide(command);
        if unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                RUN,
                STARTUP,
                REG_SZ,
                cmd.as_ptr().cast(),
                (cmd.len() * 2) as u32,
            )
        } != ERROR_SUCCESS
        {
            return Err(RUN_ERROR);
        }
    } else if !matches!(
        unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN, STARTUP) },
        ERROR_SUCCESS | ERROR_PATH_NOT_FOUND | ERROR_FILE_NOT_FOUND
    ) {
        return Err(RUN_ERROR);
    }
    Ok(())
}
fn stale_registration(cmd: &str) -> bool {
    let Some(path) = cmd
        .strip_prefix('"')
        .and_then(|s| s.strip_suffix("\" --startup"))
    else {
        return false;
    };
    let p = std::path::Path::new(path);
    path.as_bytes().get(1..3) == Some(b":\\")
        && p.is_absolute()
        && p.file_name()
            .is_some_and(|s| s.eq_ignore_ascii_case("Leto.exe"))
        && matches!(p.try_exists(), Ok(false))
}
/// Moving a portable folder may leave an enabled command pointing at a
/// removed version. Never recreate a deleted entry, override a working copy
/// or change Windows' StartupApproved decision on an ordinary launch.
pub(super) fn repair_startup(s: &Settings) -> Res<()> {
    if isolated() || !s.startup || std::env::args_os().any(|a| a == "--startup") {
        return Ok(());
    }
    if read_run()?.as_deref().is_some_and(stale_registration) {
        let exe = std::env::current_exe().map_err(|_| RUN_ERROR)?;
        write_run(Some(&registration(&exe)?))?;
    }
    Ok(())
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Startup {
    /// The Run entry points at this copy and Windows has not disabled it.
    Active,
    /// The Run entry is correct, but Task Manager / Settings disabled it.
    Disabled,
    /// No Run entry exists for Leto.
    Missing,
    /// The Run entry starts another copy of Leto (or an unknown command).
    Other,
    /// The state could not be read; never guess in that case.
    Unknown,
}
/// `StartupApproved\Run` values are a state DWORD followed by the disable
/// timestamp. Bit 0 of the state marks the entry as disabled (0x03, 0x07);
/// 0x02 and 0x06 mean enabled.
fn approval_blocks(data: &[u8]) -> bool {
    data.len() >= 4 && data[0] & 1 != 0
}
fn read_approval() -> Res<Option<Vec<u8>>> {
    let mut buf = vec![0u8; 64];
    let mut bytes = buf.len() as u32;
    match unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            APPROVED,
            STARTUP,
            RRF_RT_REG_BINARY,
            null_mut(),
            buf.as_mut_ptr().cast(),
            &mut bytes,
        )
    } {
        ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND => Ok(None),
        ERROR_SUCCESS => {
            buf.truncate((bytes as usize).min(buf.len()));
            Ok(Some(buf))
        }
        _ => Err(RUN_ERROR),
    }
}
fn write_approval(data: Option<&[u8]>) -> Res<()> {
    if isolated() {
        return Ok(());
    }
    let status = match data {
        Some(bytes) => unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                APPROVED,
                STARTUP,
                REG_BINARY,
                bytes.as_ptr().cast(),
                bytes.len() as u32,
            )
        },
        None => unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, APPROVED, STARTUP) },
    };
    if matches!(
        status,
        ERROR_SUCCESS | ERROR_FILE_NOT_FOUND | ERROR_PATH_NOT_FOUND
    ) {
        Ok(())
    } else {
        Err(RUN_ERROR)
    }
}
fn startup_state() -> Startup {
    if isolated() {
        return Startup::Unknown;
    }
    let Ok(exe) = std::env::current_exe() else {
        return Startup::Unknown;
    };
    let Ok(cmd) = registration(&exe) else {
        return Startup::Unknown;
    };
    match read_run() {
        Ok(None) => Startup::Missing,
        Ok(Some(value)) if value.to_lowercase() == cmd.to_lowercase() => match read_approval() {
            Ok(Some(bytes)) if approval_blocks(&bytes) => Startup::Disabled,
            Ok(_) => Startup::Active,
            Err(_) => Startup::Unknown,
        },
        Ok(Some(_)) => Startup::Other,
        Err(_) => Startup::Unknown,
    }
}
const STARTUP_HINT: &str = "После входа в Windows. Успешный запуск свернёт окно в трей.";
pub(super) fn startup_hint(checked: bool) -> &'static str {
    if !checked {
        return STARTUP_HINT;
    }
    match startup_state() {
        Startup::Disabled => {
            "Windows отключил запуск в «Автозагрузке». Нажмите «Сохранить», чтобы включить снова."
        }
        Startup::Missing => {
            "Windows не запускает эту копию Лето. Нажмите «Сохранить», чтобы восстановить запуск."
        }
        Startup::Other => {
            "Автозапуск настроен на другую копию Лето. Нажмите «Сохранить», чтобы переключить."
        }
        Startup::Active | Startup::Unknown => STARTUP_HINT,
    }
}
/// Shown once in the main window when the saved preference is on but Windows
/// will not start this copy at logon.
pub(super) fn startup_warning(s: &Settings) -> Option<&'static str> {
    if !s.startup {
        return None;
    }
    match startup_state() {
        Startup::Disabled => Some("Автозапуск отключён Windows. Настройки → Windows → Сохранить."),
        Startup::Missing => Some("Автозапуск удалён из Windows. Настройки → Windows → Сохранить."),
        Startup::Other => Some("Автозапуск у другой копии Лето. Настройки → Windows → Сохранить."),
        Startup::Active | Startup::Unknown => None,
    }
}
fn save_options(draft: &Settings, picker: bool) -> Res<()> {
    if isolated() || picker {
        return store(draft);
    }
    if !draft.startup {
        let old = read_run().ok().flatten();
        if old.is_some() {
            write_run(None)?;
        }
        let result = store(draft);
        if result.is_err() {
            if let Some(old) = old.as_deref() {
                let _ = write_run(Some(old));
            }
        } else {
            let _ = write_approval(None);
        }
        return result;
    }
    // An explicit save is the user's confirmation: point the Run entry at this
    // copy and clear a "disabled at startup" mark left by Task Manager.
    let old = read_run()?;
    let new = registration(&std::env::current_exe().map_err(|_| RUN_ERROR)?)?;
    let approval = read_approval().ok().flatten();
    let blocked = approval.as_deref().is_some_and(approval_blocks);
    if old.as_deref() == Some(new.as_str()) && !blocked {
        return store(draft);
    }
    write_run(Some(&new))?;
    if blocked {
        if let Err(e) = write_approval(None) {
            let _ = write_run(old.as_deref());
            return Err(e);
        }
    }
    if let Err(e) = store(draft) {
        let _ = write_run(old.as_deref());
        if blocked {
            let _ = write_approval(approval.as_deref());
        }
        return Err(e);
    }
    Ok(())
}
pub(super) fn shortcut(h: HWND, enable: bool) -> bool {
    unsafe {
        if enable {
            RegisterHotKey(h, 1, MOD_CONTROL | MOD_ALT | MOD_NOREPEAT, b'L' as u32) != 0
        } else {
            UnregisterHotKey(h, 1);
            true
        }
    }
}
fn apps() -> Vec<String> {
    let mut paths = Vec::new();
    let mut ids = vec![0u32; 4096];
    let mut bytes = 0;
    let mut buf = vec![0u16; 32768];
    unsafe {
        if K32EnumProcesses(ids.as_mut_ptr(), (ids.len() * 4) as u32, &mut bytes) == 0 {
            return paths;
        }
        for &id in ids.iter().take(bytes as usize / 4) {
            if id <= 4 || id == std::process::id() {
                continue;
            }
            let proc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id);
            if proc.is_null() {
                continue;
            }
            let mut n = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(proc, 0, buf.as_mut_ptr(), &mut n);
            CloseHandle(proc);
            if ok == 0 {
                continue;
            }
            let path = String::from_utf16_lossy(&buf[..n as usize]);
            if valid_path(&path) {
                paths.push(path)
            }
        }
    }
    paths
}
fn browse(h: HWND) -> Vec<String> {
    let mut buf = vec![0u16; 65536];
    let mut d = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: h,
        lpstrFile: buf.as_mut_ptr(),
        nMaxFile: buf.len() as u32,
        lpstrTitle: w!("Выберите одну или несколько программ"),
        lpstrFilter: w!("Программы (*.exe)\0*.exe\0"),
        Flags: OFN_ALLOWMULTISELECT
            | OFN_EXPLORER
            | OFN_FILEMUSTEXIST
            | OFN_PATHMUSTEXIST
            | OFN_NOCHANGEDIR
            | OFN_DONTADDTORECENT
            | OFN_HIDEREADONLY,
        ..Default::default()
    };
    if unsafe { GetOpenFileNameW(&mut d) } == 0 {
        return vec![];
    }
    let mut parts = buf
        .split(|&v| v == 0)
        .take_while(|v| !v.is_empty())
        .map(String::from_utf16_lossy);
    let Some(base) = parts.next() else {
        return vec![];
    };
    let mut p: Vec<_> = parts
        .map(|v| {
            std::path::Path::new(&base)
                .join(v)
                .to_string_lossy()
                .to_string()
        })
        .collect();
    if p.is_empty() {
        p.push(base)
    }
    p.retain(|p| valid_path(p));
    p
}
#[derive(Default)]
struct List {
    paths: Vec<String>,
    running: Vec<String>,
    hidden: Vec<String>,
}
impl List {
    fn selection(&self, ui: Ui) -> Vec<String> {
        self.hidden
            .iter()
            .cloned()
            .chain(
                self.paths
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| ui.send(203, LB_GETSEL, *i, 0) > 0)
                    .map(|(_, p)| p.clone()),
            )
            .collect()
    }
    fn count(&self, ui: Ui) {
        let n = self.hidden.len() + ui.send(203, LB_GETSELCOUNT, 0, 0).max(0) as usize;
        ui.set(207, &format!("Выбрано: {n}"));
        ui.enable(206, n > 0);
    }
    fn fill(&mut self, ui: Ui, chosen: Vec<String>) {
        let mut buf = [0u16; 129];
        let n = unsafe { GetDlgItemTextW(ui.0, 208, buf.as_mut_ptr(), 129) };
        let q = String::from_utf16_lossy(&buf[..n as usize])
            .trim()
            .to_lowercase();
        let mut seen = std::collections::BTreeSet::new();
        self.paths.clear();
        self.hidden.clear();
        self.running
            .sort_by_cached_key(|v| basename(v).to_lowercase());
        ui.send(203, WM_SETREDRAW, 0, 0);
        ui.send(203, LB_RESETCONTENT, 0, 0);
        for (i, p) in chosen.iter().chain(&self.running).enumerate() {
            let key = p.to_lowercase();
            if !seen.insert(key.clone()) {
                continue;
            }
            if !key.contains(&q) {
                if i < chosen.len() {
                    self.hidden.push(p.clone());
                }
                continue;
            }
            let ix = ui.send(203, LB_ADDSTRING, 0, wide(p).as_ptr() as isize);
            if ix >= 0 {
                self.paths.push(p.clone());
                if i < chosen.len() {
                    ui.send(203, LB_SETSEL, 1, ix);
                }
            }
        }
        ui.send(203, LB_SETTOPINDEX, 0, 0);
        ui.send(203, WM_SETREDRAW, 1, 0);
        ui.show(203, !self.paths.is_empty());
        ui.show(209, self.paths.is_empty());
        unsafe {
            windows_sys::Win32::Graphics::Gdi::InvalidateRect(GetDlgItem(ui.0, 203), null(), 1);
        }
        self.count(ui);
    }
}
fn basename(p: &str) -> &str {
    p.rsplit('\\').next().unwrap_or(p)
}
const METHODS: [Method; 5] = [
    Method::Get,
    Method::Head,
    Method::Tcp,
    Method::Icmp,
    Method::Auto,
];
const MODES: [PingMode; 3] = [PingMode::Keepalive, PingMode::Double, PingMode::Single];
unsafe fn set_ping(ui: Ui, opts: &PingOptions) {
    for (i, &m) in METHODS.iter().enumerate() {
        ui.checked(251 + i as i32, m == opts.method)
    }
    for (i, &m) in MODES.iter().enumerate() {
        ui.checked(256 + i as i32, m == opts.mode)
    }
    ui.set(259, &opts.url);
    ui.set(250, &opts.workers.to_string());
    paint::modal::ping_changed(ui);
}
unsafe fn read_ping(ui: Ui) -> PingOptions {
    let checked = |i| IsDlgButtonChecked(ui.0, i) == 1;
    let mut buf = [0u16; 1025];
    let len = GetDlgItemTextW(ui.0, 259, buf.as_mut_ptr(), buf.len() as i32);
    PingOptions {
        method: METHODS[(251..=255).position(checked).unwrap_or_default()],
        mode: MODES[(256..=258).position(checked).unwrap_or_default()],
        url: String::from_utf16_lossy(&buf[..len as usize])
            .trim()
            .to_string(),
        workers: GetDlgItemInt(ui.0, 250, null_mut(), 0) as usize,
    }
}
struct Edit {
    open_tab: usize,
    settings: Settings,
    list: List,
}
fn edit(h: HWND, settings: &mut Settings, apps: bool, open_tab: usize) -> bool {
    let cell = RefCell::new(Edit {
        open_tab,
        settings: settings.clone(),
        list: List::default(),
    });
    let result = unsafe {
        DialogBoxParamW(
            GetModuleHandleW(null()),
            if apps { 200usize } else { 210usize } as _,
            h,
            Some(options),
            (&cell as *const RefCell<Edit>) as isize,
        )
    };
    if result == IDOK as isize {
        *settings = cell.into_inner().settings;
        true
    } else {
        false
    }
}
fn switches(s: &mut Settings) -> [(i32, &mut bool); 21] {
    [
        (211, &mut s.monitor),
        (213, &mut s.widget),
        (214, &mut s.auto),
        (234, &mut s.failover),
        (233, &mut s.guard),
        (215, &mut s.traffic),
        (216, &mut s.lan),
        (217, &mut s.ru),
        (231, &mut s.personal),
        (218, &mut s.routes),
        (219, &mut s.dns_cache),
        (220, &mut s.dark),
        (221, &mut s.hotkey),
        (222, &mut s.startup),
        (223, &mut s.connect),
        (224, &mut s.update),
        (225, &mut s.compatibility),
        (226, &mut s.device),
        (227, &mut s.jumbo),
        (228, &mut s.tfo),
        (229, &mut s.mux),
    ]
}
unsafe extern "system" fn options(h: HWND, m: u32, wp: usize, lp: isize) -> isize {
    if m == WM_CLOSE {
        EndDialog(h, IDCANCEL as isize);
        return 1;
    }
    if let Some(result) = paint::modal::message(h, m, wp, lp) {
        return result;
    }
    if !matches!(m, WM_INITDIALOG | WM_COMMAND) {
        return 0;
    }
    if m == WM_INITDIALOG {
        SetWindowLongPtrW(h, GWLP_USERDATA, lp);
    }
    let ptr = GetWindowLongPtrW(h, GWLP_USERDATA) as *const RefCell<Edit>;
    if ptr.is_null() {
        return 0;
    }
    let Ok(mut ctx) = (*ptr).try_borrow_mut() else {
        return 0;
    };
    let Edit {
        settings: s,
        list,
        open_tab,
    } = &mut *ctx;
    let ui = Ui(h);
    let picker = !GetDlgItem(h, 203).is_null();
    if m == WM_INITDIALOG {
        paint::modal::init(ui, picker);
        if picker {
            ui.checked(201, s.mode != Mode::Except);
            ui.checked(202, s.mode == Mode::Except);
            list.running = apps();
            list.fill(ui, s.apps.clone());
        } else {
            if !s.apps.is_empty() {
                ui.set(230, &format!("Приложения  ·  {}", s.apps.len()));
            }
            for (id, value) in switches(s) {
                ui.checked(id, *value)
            }
            ui.send(
                232,
                windows_sys::Win32::UI::Controls::EM_SETLIMITTEXT,
                65535,
                0,
            );
            ui.set(232, &s.direct_hosts.join("\r\n"));
            ui.send(250, windows_sys::Win32::UI::Controls::EM_SETLIMITTEXT, 2, 0);
            ui.send(
                259,
                windows_sys::Win32::UI::Controls::EM_SETLIMITTEXT,
                1024,
                0,
            );
            set_ping(ui, &s.ping);
            let focus_tab = *open_tab != 0;
            if focus_tab {
                paint::modal::tab(ui, *open_tab);
                windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus(GetDlgItem(
                    h,
                    if *open_tab == 6 { 232 } else { 246 },
                ));
            }
            ui.set(212, &s.interval.to_string());
            ui.send(212, windows_sys::Win32::UI::Controls::EM_SETLIMITTEXT, 4, 0);
            if focus_tab {
                return 0;
            }
        }
        return 1;
    }
    let id = (wp & 0xffff) as i32;
    match id {
        201 | 202 => paint::modal::mode_changed(ui),
        203 => list.count(ui),
        208 if (wp >> 16) as u32 == EN_CHANGE => {
            let selected = list.selection(ui);
            list.fill(ui, selected);
        }
        241..=247 => paint::modal::tab(ui, (id - 241) as usize),
        251..=258 => paint::modal::ping_changed(ui),
        249 => set_ping(ui, &PingOptions::default()),
        248 => set_ping(
            ui,
            &PingOptions {
                url: "https://detectportal.firefox.com/success.txt".into(),
                mode: PingMode::Single,
                ..Default::default()
            },
        ),
        204 | 205 => {
            let mut selected = list.selection(ui);
            if id == 204 {
                selected.extend(browse(h));
                ui.set(208, "");
            } else {
                list.running = apps()
            }
            list.fill(ui, selected);
        }
        206 => {
            ui.send(203, LB_SETSEL, 0, -1);
            list.hidden.clear();
            list.count(ui);
        }
        222 => {
            windows_sys::Win32::Graphics::Gdi::InvalidateRect(h, null(), 0);
        }
        230 => {
            if edit(h, s, true, 0) {
                ui.set(230, &format!("Приложения  ·  {}", s.apps.len()));
            }
        }
        IDOK => {
            if picker {
                s.apps = list.selection(ui);
                s.mode = if IsDlgButtonChecked(h, 202) == 1 {
                    Mode::Except
                } else {
                    Mode::Only
                };
            } else {
                for (id, value) in switches(s) {
                    *value = IsDlgButtonChecked(h, id) == 1
                }
                let mut buf = vec![0u16; 65536];
                let len = GetDlgItemTextW(h, 232, buf.as_mut_ptr(), buf.len() as i32);
                match crate::policy::parse_hosts(&String::from_utf16_lossy(&buf[..len as usize])) {
                    Ok(hosts) => s.direct_hosts = hosts,
                    Err(e) => {
                        paint::modal::tab(ui, 6);
                        MessageBoxW(
                            h,
                            wide(e).as_ptr(),
                            w!("Лето · Мои сайты"),
                            MB_ICONINFORMATION,
                        );
                        return 1;
                    }
                }
                if s.personal && s.direct_hosts.is_empty() {
                    paint::modal::tab(ui, 6);
                }
                s.interval = GetDlgItemInt(h, 212, null_mut(), 0);
                s.ping = read_ping(ui);
                if s.ping.validate().is_err() {
                    paint::modal::tab(ui, 5)
                } else if !(30..=1800).contains(&s.interval) {
                    paint::modal::tab(ui, 0)
                }
            }
            if let Err(e) = s.validate() {
                MessageBoxW(h, wide(e).as_ptr(), w!("Лето"), MB_ICONINFORMATION);
                return 1;
            }
            EndDialog(h, IDOK as isize);
        }
        IDCANCEL => {
            EndDialog(h, IDCANCEL as isize);
        }
        _ => return 0,
    }
    1
}
impl Ui {
    pub(super) fn preferences(self, s: &mut State, picker: bool) {
        self.edit_options(s, picker, 0)
    }
    pub(super) fn edit_options(self, s: &mut State, picker: bool, open_tab: usize) {
        if s.pending.is_some() {
            return;
        }
        if s.prefs_error {
            return self.message("Настройки недоступны. Сохранение отключено.");
        }
        let startup_notice = startup_warning(&s.opts);
        let mut draft = s.opts.clone();
        if !edit(self.0, &mut draft, picker, open_tab) {
            return;
        }
        if draft.personal != s.opts.personal || draft.direct_hosts != s.opts.direct_hosts {
            let mut only_sites = s.opts.clone();
            only_sites.personal = draft.personal;
            only_sites.direct_hosts.clone_from(&draft.direct_hosts);
            if serde_json::to_value(&only_sites).ok() == serde_json::to_value(&draft).ok() {
                return self.apply_sites(s, draft, "Список сайтов сохранён.");
            }
        }
        let live = s.engine.is_some();
        let reconnect = live
            && (draft.mode != s.opts.mode
                || draft.apps != s.opts.apps
                || draft.lan != s.opts.lan
                || draft.ru != s.opts.ru
                || draft.personal != s.opts.personal
                || (draft.personal && draft.direct_hosts != s.opts.direct_hosts)
                || draft.routes != s.opts.routes
                || draft.jumbo != s.opts.jumbo
                || draft.tfo != s.opts.tfo
                || draft.mux != s.opts.mux
                || draft.auto != s.opts.auto
                || draft.traffic != s.opts.traffic
                || draft.dns_cache != s.opts.dns_cache
                || draft.monitor != s.opts.monitor);
        if reconnect {
            if draft.mode.tun() && unsafe { IsUserAnAdmin() } == 0 {
                self.message("Для TUN отключитесь и запустите Лето от имени администратора.");
                return;
            }
            if unsafe {
                MessageBoxW(self.0,w!("Применить изменения и переподключиться? На время смены маршрута VPN будет отключён."),w!("Лето · Изменение подключения"),MB_YESNO|MB_ICONQUESTION|MB_DEFBUTTON2)
            } != IDYES
            {
                return;
            }
        }
        if let Err(e) = prepare_id(&mut draft) {
            self.message(e);
            return;
        }
        if draft.hotkey && !s.opts.hotkey && !shortcut(self.0, true) {
            self.message("Ctrl + Alt + L уже занята другой программой.");
            return;
        }
        if let Err(e) = save_options(&draft, picker) {
            if draft.hotkey && !s.opts.hotkey {
                shortcut(self.0, false);
            }
            self.message(e);
            return;
        }
        if !draft.hotkey && s.opts.hotkey {
            shortcut(self.0, false);
        }
        if reconnect {
            self.pause(s)
        }
        let reschedule = draft.interval != s.opts.interval;
        let ping_changed = s.opts.ping != draft.ping;
        if ping_changed {
            self.ping_stop(s);
            for r in s.rows.iter_mut().chain(s.hidden.iter_mut().map(|(_, r)| r)) {
                r.delay = Delay::Unset;
                r.ping = Default::default();
                r.ping_at = None;
            }
            for r in s.cache.values_mut() {
                r.delay = Delay::Unset;
                r.ping = Default::default();
                r.ping_at = None;
            }
        }
        let guard_changed = s.opts.guard != draft.guard;
        s.opts = draft;
        if startup_notice.is_some() && startup_warning(&s.opts).is_none() {
            self.set(
                120,
                "Красный цвет — задержка от 800 мс  ·  F5 — диагностика",
            );
        }
        if !s.opts.guard {
            s.recovery.lock = None;
        }
        if ping_changed {
            self.show_list(s);
            self.set(
                120,
                &format!(
                    "Пинг: {}  ·  F5 — проверить подписку",
                    s.opts.ping.method.label()
                ),
            );
        }
        paint::theme(self, s.opts.dark);
        self.mode(s, s.opts.mode);
        self.plan_update(s, false);
        if reconnect {
            self.connect_again(s);
            return;
        }
        if live {
            if guard_changed {
                let result = self.arm(s);
                self.message(match result {
                    Err(e) => e,
                    Ok(()) if s.recovery.lock.is_some() => "Блокировка интернета включена.",
                    Ok(()) if s.opts.guard => "Блокировка сработает только в режиме TUN.",
                    Ok(()) => "Блокировка интернета выключена.",
                });
            }
            if reschedule && s.checks.is_none() {
                self.schedule(s, false)
            }
            self.refresh(s);
            return;
        }
        self.message(if s.opts.mode.split() {
            "Приложения выбраны. Нажмите «Подключить»."
        } else {
            "Настройки сохранены."
        });
    }
    pub(super) fn mode(self, s: &mut State, mode: Mode) {
        s.opts.mode = mode;
        paint::mode(self, mode);
        self.hint(s);
        self.changed(s);
    }
    pub(super) fn proxy_menu(self, s: &mut State) {
        let n = self.popup(
            136,
            &[
                "Вручную · HTTP / SOCKS5 · 127.0.0.1:20808",
                "Системный прокси Windows",
            ],
        );
        match n {
            1 => self.mode(s, Mode::Manual),
            2 => self.mode(s, Mode::System),
            _ => return,
        }
        self.message(if n == 2 {
            "Прокси Windows изменится только на время подключения."
        } else {
            "Адрес для программ: 127.0.0.1:20808."
        });
    }
    pub(super) fn popup(self, id: i32, labels: &[&str]) -> i32 {
        unsafe {
            let menu = CreatePopupMenu();
            if menu.is_null() {
                return 0;
            }
            for (i, l) in labels.iter().enumerate() {
                AppendMenuW(menu, MF_STRING, i + 1, wide(l).as_ptr());
            }
            let mut r = RECT::default();
            GetWindowRect(GetDlgItem(self.0, id), &mut r);
            let v = TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY,
                r.left,
                r.bottom,
                0,
                self.0,
                null(),
            );
            DestroyMenu(menu);
            v
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn device_setting_reuses_persisted_seed() {
        let mut settings = Settings::default();
        prepare_id(&mut settings).unwrap();
        assert!(settings.installation.is_empty());
        settings.device = true;
        prepare_id(&mut settings).unwrap();
        let mut loaded: Settings =
            serde_json::from_slice(&serde_json::to_vec(&settings).unwrap()).unwrap();
        prepare_id(&mut loaded).unwrap();
        assert_eq!(settings.installation, loaded.installation);
        loaded.installation = "broken".into();
        assert!(prepare_id(&mut loaded).is_err());
    }
    #[test]
    fn registry_path_quoting_and_conservative_migration() {
        let missing =
            std::env::temp_dir().join(format!("Лето нет папки {}\\Leto.exe", std::process::id()));
        let cmd = registration(&missing).unwrap();
        assert_eq!(cmd, format!("\"{}\" --startup", missing.display()));
        assert!(stale_registration(&cmd));
        assert!(!stale_registration(&cmd.replace("Leto.exe", "Other.exe")));
        assert!(!stale_registration(&format!("{cmd} --other")));
        assert!(!stale_registration(
            &registration(&std::env::current_exe().unwrap()).unwrap()
        ));
        assert!(registration(std::path::Path::new("Leto.exe")).is_err());
        assert!(registration(&missing.join("я".repeat(300))).is_err());
    }
    #[test]
    fn startup_approved_disable_mark_is_recognized() {
        assert!(!approval_blocks(&[]));
        assert!(!approval_blocks(&[3, 0, 0]));
        assert!(!approval_blocks(&[2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]));
        assert!(!approval_blocks(&[6, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]));
        assert!(approval_blocks(&[3, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8]));
        assert!(approval_blocks(&[7, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]));
    }
    #[test]
    fn startup_notes_never_claim_unknown_state() {
        assert_eq!(startup_hint(false), STARTUP_HINT);
        assert_eq!(startup_hint(true), STARTUP_HINT);
        let mut settings = Settings::default();
        assert!(startup_warning(&settings).is_none());
        settings.startup = true;
        assert!(startup_warning(&settings).is_none());
    }
}
