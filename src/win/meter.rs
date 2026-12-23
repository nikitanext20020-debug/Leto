use super::*;
use windows_sys::Win32::System::ProcessStatus::*;
pub struct Reading {
    when: Instant,
    ticks: u64,
    ram: usize,
}
fn ticks(t: FILETIME) -> u64 {
    ((t.dwHighDateTime as u64) << 32) | t.dwLowDateTime as u64
}
impl Reading {
    pub fn take(s: &State) -> Option<Self> {
        unsafe {
            let mut r = Self {
                when: Instant::now(),
                ticks: 0,
                ram: 0,
            };
            for handle in std::iter::once(GetCurrentProcess())
                .chain(s.engine.as_ref().map(|e| e.child.as_raw_handle()))
                .chain(
                    s.engine
                        .as_ref()
                        .and_then(|e| e.sidecar.as_ref().map(AsRawHandle::as_raw_handle)),
                )
            {
                let mut a = FILETIME::default();
                let mut b = a;
                let mut k = a;
                let mut u = a;
                let mut info = PROCESS_MEMORY_COUNTERS::default();
                let n = std::mem::size_of_val(&info) as u32;
                info.cb = n;
                if GetProcessTimes(handle, &mut a, &mut b, &mut k, &mut u) == 0
                    || K32GetProcessMemoryInfo(handle, &mut info, n) == 0
                {
                    return None;
                }
                r.ticks += ticks(k) + ticks(u);
                r.ram += info.WorkingSetSize;
            }
            Some(r)
        }
    }
    pub fn since(&self, first: &Self) -> String {
        let cpus = std::thread::available_parallelism().map_or(1, |n| n.get()) as f64;
        let cpu = self.ticks.saturating_sub(first.ticks) as f64
            / 100000.
            / self.when.duration_since(first.when).as_secs_f64()
            / cpus;
        format!(
            "CPU {:.1}%    ·    {:.1} МиБ",
            cpu,
            self.ram as f64 / 1048576.
        )
    }
}
impl Ui {
    pub(super) fn measure(self, s: &mut State) {
        s.sample = Reading::take(s);
        if s.sample.is_some() {
            self.set(113, "Замер за 5 секунд…");
            self.enable(111, false);
            unsafe {
                SetTimer(self.0, 2, 5000, None);
            }
        } else {
            self.set(113, "Замер недоступен")
        }
    }
    pub(super) fn end_measure(self, s: &mut State, done: bool) {
        unsafe {
            KillTimer(self.0, 2);
        }
        self.enable(111, true);
        let first = s.sample.take();
        if done {
            if let (Some(a), Some(b)) = (first, Reading::take(s)) {
                self.set(113, &b.since(&a));
                return;
            }
            self.set(113, "Замер недоступен");
        } else {
            self.set(113, "")
        }
    }
}
