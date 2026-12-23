//! One coalesced window message per pending group of results. Data stays in
//! the channel; a late message never carries a pointer or a previous job's data.
use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc,
};
#[derive(Clone, Default)]
pub struct Wake(Option<Arc<dyn Fn() + Send + Sync>>);
impl Wake {
    #[cfg(windows)]
    pub fn window(hwnd: windows_sys::Win32::Foundation::HWND, msg: u32) -> Self {
        let handle = hwnd as usize;
        Self(Some(Arc::new(move || unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::PostMessageW(handle as _, msg, 0, 0);
        })))
    }
}
pub struct Sender<T> {
    tx: mpsc::Sender<T>,
    pending: Arc<AtomicBool>,
    wake: Wake,
}
pub struct Inbox<T> {
    pub rx: mpsc::Receiver<T>,
    pending: Arc<AtomicBool>,
}
pub fn channel<T>(wake: Wake) -> (Sender<T>, Inbox<T>) {
    let (tx, rx) = mpsc::channel();
    let pending = Arc::new(AtomicBool::new(false));
    (
        Sender {
            tx,
            pending: pending.clone(),
            wake,
        },
        Inbox { rx, pending },
    )
}
impl<T> Sender<T> {
    pub fn send(&self, value: T) -> Result<(), mpsc::SendError<T>> {
        self.tx.send(value)?;
        if !self.pending.swap(true, Ordering::AcqRel) {
            if let Some(ref post) = self.wake.0 {
                post()
            }
        }
        Ok(())
    }
}
impl<T> Inbox<T> {
    pub fn drain(&self) -> mpsc::TryIter<'_, T> {
        // Clear BEFORE reading: a racing send is either seen now or posts again.
        self.pending.store(false, Ordering::Release);
        self.rx.try_iter()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_lost_wakeup_or_flood() {
        use std::sync::atomic::AtomicUsize;
        let calls = Arc::new(AtomicUsize::new(0));
        let c = calls.clone();
        let (tx, rx) = channel(Wake(Some(Arc::new(move || {
            c.fetch_add(1, Ordering::Relaxed);
        }))));
        for i in 0..2048 {
            tx.send(i).unwrap()
        }
        assert_eq!(calls.load(Ordering::Relaxed), 1);
        assert_eq!(rx.drain().count(), 2048);
        tx.send(7).unwrap();
        assert_eq!(calls.load(Ordering::Relaxed), 2);
        assert_eq!(rx.drain().next(), Some(7));
    }
}
