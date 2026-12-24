use super::*;
use std::sync::Arc;
use windows_sys::Win32::Networking::WinInet::{
    InternetSetOptionW, INTERNET_OPTION_REFRESH, INTERNET_OPTION_SETTINGS_CHANGED,
};
use windows_sys::Win32::System::Console::*;
const CORE: &str = "Проверьте sing-box.exe и libcronet.dll. Распакуйте весь архив заново.";
const START: &str = "Ошибка запуска ядра. Проверьте права, сервер и занятые порты.";
pub(super) struct Job(pub(super) HANDLE);
impl Job {
    pub(super) fn new() -> Res<Self> {
        unsafe {
            let job = Job(CreateJobObjectW(null(), null()));
            let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            if job.0.is_null()
                || SetInformationJobObject(
                    job.0,
                    JobObjectExtendedLimitInformation,
                    (&info as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                    std::mem::size_of_val(&info) as u32,
                ) == 0
            {
                return Err(START);
            }
            Ok(job)
        }
    }
}
impl Drop for Job {
    fn drop(&mut self) {
        unsafe {
            CloseHandle(self.0);
        }
    }
}
struct Watch(HANDLE);
unsafe extern "system" fn exited(h: *mut c_void, _: bool) {
    PostMessageW(h, CORE_EXIT, 0, 0);
}
impl Watch {
    fn new(child: &Child, h: HWND) -> Res<Self> {
        let mut handle = null_mut();
        if unsafe {
            RegisterWaitForSingleObject(
                &mut handle,
                child.as_raw_handle(),
                Some(exited),
                h,
                INFINITE,
                WT_EXECUTEONLYONCE,
            )
        } == 0
        {
            return Err("Не удалось включить наблюдение за ядром.");
        }
        Ok(Self(handle))
    }
}
impl Drop for Watch {
    fn drop(&mut self) {
        unsafe {
            UnregisterWaitEx(self.0, INVALID_HANDLE_VALUE);
        }
    }
}

// sing-box owns the proxy while connected. Preserve prior values even if
// its process is killed. Never overwrite another client's new proxy.
const INTERNET: *const u16 = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Internet Settings");
const FIELDS: [*const u16; 3] = [w!("ProxyEnable"), w!("ProxyServer"), w!("ProxyOverride")];
type Raw = Option<(u32, Vec<u8>)>;
struct ProxyGuard([Raw; 3]);
fn reg(name: *const u16) -> Res<Raw> {
    let mut b = vec![0u8; 65536];
    let mut len = b.len() as u32;
    let mut kind = 0;
    match unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            INTERNET,
            name,
            RRF_RT_ANY | RRF_NOEXPAND,
            &mut kind,
            b.as_mut_ptr().cast(),
            &mut len,
        )
    } {
        ERROR_FILE_NOT_FOUND => Ok(None),
        ERROR_SUCCESS => {
            b.truncate(len as usize);
            Ok(Some((kind, b)))
        }
        _ => Err("Не удалось сохранить прежние настройки системного прокси."),
    }
}
fn owned(v: &Raw) -> bool {
    let Some((REG_SZ, b)) = v else { return false };
    let text = String::from_utf16_lossy(
        &b.as_chunks::<2>()
            .0
            .iter()
            .map(|p| u16::from_le_bytes([p[0], p[1]]))
            .collect::<Vec<_>>(),
    );
    text.trim_end_matches('\0')
        .split(';')
        .filter(|v| !v.is_empty())
        .all(|val| val.rsplit('=').next() == Some("127.0.0.1:20808"))
        && text.contains("127.0.0.1:20808")
}
impl ProxyGuard {
    fn new() -> Res<Self> {
        Ok(Self([reg(FIELDS[0])?, reg(FIELDS[1])?, reg(FIELDS[2])?]))
    }
}
impl Drop for ProxyGuard {
    fn drop(&mut self) {
        let Ok(current) = reg(FIELDS[1]) else { return };
        if !owned(&current) && current != self.0[1] && current.is_some() {
            return;
        }
        unsafe {
            for i in [1, 2, 0] {
                if let Some((t, b)) = &self.0[i] {
                    RegSetKeyValueW(
                        HKEY_CURRENT_USER,
                        INTERNET,
                        FIELDS[i],
                        *t,
                        b.as_ptr().cast(),
                        b.len() as u32,
                    );
                } else {
                    RegDeleteKeyValueW(HKEY_CURRENT_USER, INTERNET, FIELDS[i]);
                }
            }
            InternetSetOptionW(null_mut(), INTERNET_OPTION_SETTINGS_CHANGED, null(), 0);
            InternetSetOptionW(null_mut(), INTERNET_OPTION_REFRESH, null(), 0);
        }
    }
}
pub(super) struct Engine {
    pub(super) child: Child,
    pub(super) sidecar: Option<Child>,
    watches: Vec<Watch>,
    desktop: bool,
    _job: Job,
    _proxy: Option<ProxyGuard>,
}
impl Engine {
    pub(super) fn watch(&mut self, h: HWND) -> Res<()> {
        self.watches.push(Watch::new(&self.child, h)?);
        if let Some(c) = &self.sidecar {
            self.watches.push(Watch::new(c, h)?);
        }
        Ok(())
    }
    pub(super) fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
            && self
                .sidecar
                .as_mut()
                .is_none_or(|c| matches!(c.try_wait(), Ok(None)))
    }
}
fn terminate(c: &mut Child) {
    if !matches!(c.try_wait(), Ok(Some(_))) {
        let _ = c.kill();
        let _ = c.wait();
    }
}
impl Drop for Engine {
    fn drop(&mut self) {
        self.watches.clear();
        if self.desktop && matches!(self.child.try_wait(), Ok(None)) {
            // Only the live core has its own hidden console. Give it a chance
            // to close the cache, remove routes and release the adapter.
            unsafe {
                if AttachConsole(self.child.id()) != 0 {
                    SetConsoleCtrlHandler(None, 1);
                    if GenerateConsoleCtrlEvent(CTRL_C_EVENT, 0) != 0 {
                        WaitForSingleObject(self.child.as_raw_handle(), 1800);
                    }
                    FreeConsole();
                    SetConsoleCtrlHandler(None, 0);
                }
            }
        }
        terminate(&mut self.child);
        if let Some(c) = &mut self.sidecar {
            terminate(c)
        }
    }
}
#[derive(Clone)]
pub(super) struct Runner {
    dir: std::path::PathBuf,
    _locks: Arc<Vec<std::fs::File>>,
    xray: bool,
    test_during_tun: bool,
    rules: bool,
}
impl checks::ChildCore for Engine {
    fn running(&mut self) -> bool {
        self.alive()
    }
}
impl checks::Core for Runner {
    type Child = Engine;
    fn launch(&mut self, data: &[u8]) -> Res<Engine> {
        let mut config: serde_json::Value = serde_json::from_slice(data).map_err(|_| START)?;
        if self.test_during_tun {
            // Bind the auxiliary core to the default device, not the Leto TUN.
            config["route"]["auto_detect_interface"] = serde_json::json!(true);
        }
        self.spawn(config)
    }
}
impl Runner {
    pub(super) fn allow_service_sidecar(&self, cfg: &mut serde_json::Value) -> Res<()> {
        if self.xray
            && !cfg["outbounds"]
                .as_array()
                .is_some_and(|v| v.iter().any(crate::bridge::is_xhttp))
        {
            crate::bridge::protect_sidecar(cfg, &self.dir.join("xray.exe").to_string_lossy())?;
        }
        Ok(())
    }
    /// Programs that must reach the network while everything else is blocked.
    pub(super) fn programs(&self) -> Res<Vec<String>> {
        let mut out = vec![
            std::env::current_exe().map_err(|_| CORE)?,
            self.dir.join("sing-box.exe"),
        ];
        if self.xray {
            out.push(self.dir.join("xray.exe"));
        }
        Ok(out
            .into_iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect())
    }
    pub(super) fn diagnostics(mut self, tun: bool) -> Self {
        self.test_during_tun = tun;
        self
    }
    pub(super) fn verified() -> Res<Self> {
        let exe = std::env::current_exe().map_err(|_| CORE)?;
        Self::verify_dir(exe.parent().ok_or(CORE)?)
    }
    pub(super) fn verify_dir(dir: &std::path::Path) -> Res<Self> {
        let mut locks = Vec::new();
        let mut check = |name: &str, digest: &str| -> Res<()> {
            use std::os::windows::fs::OpenOptionsExt;
            let mut file = std::fs::OpenOptions::new()
                .read(true)
                .share_mode(1)
                .open(dir.join(name))
                .map_err(|_| CORE)?;
            let mut hash = Sha256::new();
            std::io::copy(&mut file, &mut hash).map_err(|_| CORE)?;
            if format!("{:x}", hash.finalize()) != digest {
                return Err(CORE);
            }
            locks.push(file);
            Ok(())
        };
        check(
            "sing-box.exe",
            "3b05bed4dcbfcaf2cea3de786486d8bcc0354582b104a31db67c3a7c27ff9b2c",
        )?;
        check(
            "libcronet.dll",
            "605af9efeb8daeab3926f6c3f34e0f075edf31645e2952be2e2a5dca13a97fc2",
        )?;
        let xray = check(
            "xray.exe",
            "1ca7a2cf61ba2c5d20b21a80d405b57933939751081cb289f07bd8ddf7cc3185",
        )
        .is_ok();
        let rules = check(
            "rules/geoip-ru.srs",
            "0d084f49ccfabc3533ec655341e6b6ec04f403a9140fb667d11d5fcac2fba330",
        )
        .is_ok()
            && check(
                "rules/geosite-category-ru.srs",
                "3d442bb975b49f4e02767f936bb9dfba8b05f3018e03decee86b47571eab6cb6",
            )
            .is_ok();
        Ok(Self {
            dir: dir.to_owned(),
            _locks: Arc::new(locks),
            xray,
            test_during_tun: false,
            rules,
        })
    }
    fn launch_part(&self, job: &Job, xray: bool, cfg: &serde_json::Value) -> Res<Child> {
        let name = if xray { "xray.exe" } else { "sing-box.exe" };
        let live = !xray && cfg["inbounds"][0]["tag"] == "desktop";
        let mut child = Command::new(self.dir.join(name))
            .current_dir(&self.dir)
            .args(["run", "-c", if xray { "stdin:" } else { "stdin" }])
            .creation_flags(if live {
                CREATE_NEW_CONSOLE
            } else {
                CREATE_NO_WINDOW
            })
            .show_window(SW_HIDE as u16)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| START)?;
        if unsafe { AssignProcessToJobObject(job.0, child.as_raw_handle()) } == 0
            || child
                .stdin
                .take()
                .is_none_or(|mut input| input.write_all(cfg.to_string().as_bytes()).is_err())
        {
            terminate(&mut child);
            return Err(START);
        }
        Ok(child)
    }
    pub(super) fn spawn(&self, mut cfg: serde_json::Value) -> Res<Engine> {
        if cfg["route"].get("rule_set").is_some() && !self.rules {
            return Err("Проверьте контрольные суммы файлов в папке rules.");
        }
        let extra = crate::bridge::split(&mut cfg, &self.dir.join("xray.exe").to_string_lossy())?;
        if extra.is_some() && !self.xray {
            return Err("Для XHTTP нужен проверенный xray.exe из поставки Лета.");
        }
        let job = Job::new()?;
        let proxy = if cfg["inbounds"][0]["set_system_proxy"] == true {
            Some(ProxyGuard::new()?)
        } else {
            None
        };
        let mut sidecar = extra
            .as_ref()
            .map(|x| self.launch_part(&job, true, x))
            .transpose()?;
        let child = match self.launch_part(&job, false, &cfg) {
            Ok(child) => child,
            Err(e) => {
                if let Some(c) = &mut sidecar {
                    terminate(c)
                }
                return Err(e);
            }
        };
        Ok(Engine {
            child,
            sidecar,
            watches: vec![],
            desktop: cfg["inbounds"][0]["tag"] == "desktop",
            _job: job,
            _proxy: proxy,
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn proxy_identity() {
        let proxy = |s: &str| {
            Some((
                REG_SZ,
                wide(s).into_iter().flat_map(u16::to_le_bytes).collect(),
            ))
        };
        assert!(owned(&proxy("127.0.0.1:20808")));
        assert!(!owned(&proxy("127.0.0.1:208080")));
        assert!(!owned(&proxy("http=127.0.0.1:20808;https=other:88")));
    }
}
