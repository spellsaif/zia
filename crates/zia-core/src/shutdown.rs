//! Cross-platform event-driven graceful shutdown signal coordination for `zia serve`.

use std::collections::HashMap;
use std::future::poll_fn;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Poll, Waker};

#[cfg(windows)]
use std::sync::atomic::AtomicUsize;
#[cfg(unix)]
use std::sync::atomic::{AtomicI32, AtomicUsize};
#[cfg(unix)]
use std::sync::Once;

#[derive(Default)]
struct ShutdownInner {
    requested: AtomicBool,
    next_waiter_id: AtomicU64,
    wakers: Mutex<HashMap<u64, Waker>>,
}

impl ShutdownInner {
    fn trigger(&self) {
        self.requested.store(true, Ordering::Release);
        let wakers = {
            let mut guard = self.wakers.lock().unwrap_or_else(|e| e.into_inner());
            std::mem::take(&mut *guard)
        };
        for (_, waker) in wakers {
            waker.wake();
        }
    }

    fn is_requested(&self) -> bool {
        self.requested.load(Ordering::Acquire)
    }

    #[cfg(test)]
    fn waiter_count(&self) -> usize {
        self.wakers.lock().unwrap_or_else(|e| e.into_inner()).len()
    }
}

struct ShutdownWaiterGuard<'a> {
    inner: &'a ShutdownInner,
    id: u64,
}

impl Drop for ShutdownWaiterGuard<'_> {
    fn drop(&mut self) {
        let mut guard = self.inner.wakers.lock().unwrap_or_else(|e| e.into_inner());
        guard.remove(&self.id);
    }
}

/// Shared event-driven cancellation signal observed by all `zia serve` workers.
#[derive(Clone, Default)]
pub struct ShutdownSignal {
    inner: Arc<ShutdownInner>,
}

impl std::fmt::Debug for ShutdownSignal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShutdownSignal")
            .field("requested", &self.is_requested())
            .finish()
    }
}

impl ShutdownSignal {
    /// Creates an isolated shutdown signal (useful for tests or programmatic shutdown).
    pub fn new() -> Self {
        Self::default()
    }

    /// Manually triggers shutdown and wakes all parked workers immediately.
    pub fn request(&self) {
        self.inner.trigger();
    }

    /// Returns `true` once shutdown has been requested programmatically or via OS signal.
    pub fn is_requested(&self) -> bool {
        self.inner.is_requested()
    }

    /// Asynchronously waits until shutdown is requested with zero timer polling.
    ///
    /// Uses a unique waiter slot removed on drop so repeated polling inside `select!`
    /// neither duplicates nor leaks wakers.
    pub async fn wait(&self) {
        let id = self.inner.next_waiter_id.fetch_add(1, Ordering::Relaxed);
        let _guard = ShutdownWaiterGuard {
            inner: &self.inner,
            id,
        };
        poll_fn(|cx| {
            if self.is_requested() {
                return Poll::Ready(());
            }
            {
                let mut guard = self.inner.wakers.lock().unwrap_or_else(|e| e.into_inner());
                if !self.is_requested() {
                    guard.insert(id, cx.waker().clone());
                    return Poll::Pending;
                }
            }
            Poll::Ready(())
        })
        .await;
    }
}

#[cfg(unix)]
static OS_SIGNAL_COUNT: AtomicUsize = AtomicUsize::new(0);
#[cfg(unix)]
static SIGNAL_PIPE_WRITE_FD: AtomicI32 = AtomicI32::new(-1);
#[cfg(unix)]
static SIGNAL_INIT: Once = Once::new();
#[cfg(unix)]
static SIGNAL_TARGET: Mutex<Option<Arc<ShutdownInner>>> = Mutex::new(None);

#[cfg(unix)]
extern "C" fn handle_unix_signal(sig: libc::c_int) {
    let prev = OS_SIGNAL_COUNT.fetch_add(1, Ordering::AcqRel);
    let fd = SIGNAL_PIPE_WRITE_FD.load(Ordering::Acquire);
    if fd >= 0 {
        // `write(2)` is async-signal-safe; wakes the single relay thread.
        let byte: [u8; 1] = [1];
        unsafe {
            let _ = libc::write(fd, byte.as_ptr().cast::<libc::c_void>(), 1);
        }
    }
    if prev >= 1 {
        // Second signal forces immediate default termination.
        unsafe {
            libc::signal(sig, libc::SIG_DFL);
            libc::raise(sig);
        }
    }
}

#[cfg(unix)]
fn ensure_signal_relay() {
    SIGNAL_INIT.call_once(|| {
        let mut fds = [0 as libc::c_int; 2];
        let created = unsafe { libc::pipe(fds.as_mut_ptr()) };
        if created != 0 {
            return;
        }
        let read_fd = fds[0];
        let write_fd = fds[1];
        unsafe {
            let _ = libc::fcntl(read_fd, libc::F_SETFD, libc::FD_CLOEXEC);
            let _ = libc::fcntl(write_fd, libc::F_SETFD, libc::FD_CLOEXEC);
            let flags = libc::fcntl(write_fd, libc::F_GETFL);
            if flags >= 0 {
                let _ = libc::fcntl(write_fd, libc::F_SETFL, flags | libc::O_NONBLOCK);
            }
        }
        SIGNAL_PIPE_WRITE_FD.store(write_fd, Ordering::Release);
        let _ = std::thread::Builder::new()
            .name("zia-signal".to_string())
            .spawn(move || {
                let mut byte = [0u8; 1];
                loop {
                    let n = unsafe { libc::read(read_fd, byte.as_mut_ptr().cast(), 1) };
                    if n > 0 {
                        let target = SIGNAL_TARGET
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .clone();
                        if let Some(inner) = target {
                            inner.trigger();
                        }
                    } else if n == 0 {
                        break;
                    }
                }
            });
    });
}

#[cfg(windows)]
static WIN_SIGNAL_COUNT: AtomicUsize = AtomicUsize::new(0);
#[cfg(windows)]
static WIN_SIGNAL_TARGET: Mutex<Option<Arc<ShutdownInner>>> = Mutex::new(None);
#[cfg(windows)]
static WIN_HANDLER_REGISTERED: AtomicBool = AtomicBool::new(false);

#[cfg(windows)]
type WinCtrlHandler = extern "system" fn(u32) -> i32;

#[cfg(windows)]
#[link(name = "kernel32")]
extern "system" {
    fn SetConsoleCtrlHandler(handler: Option<WinCtrlHandler>, add: i32) -> i32;
}

#[cfg(windows)]
extern "system" fn handle_windows_ctrl(ctrl_type: u32) -> i32 {
    // CTRL_C_EVENT = 0, CTRL_BREAK_EVENT = 1, CTRL_CLOSE_EVENT = 2
    if !matches!(ctrl_type, 0 | 1 | 2) {
        return 0;
    }
    let prev = WIN_SIGNAL_COUNT.fetch_add(1, Ordering::AcqRel);
    if prev >= 1 {
        // Second Ctrl+C/Break lets Windows perform default immediate termination.
        return 0;
    }
    let target = WIN_SIGNAL_TARGET
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    if let Some(inner) = target {
        inner.trigger();
        1
    } else {
        0
    }
}

/// Installs OS shutdown handlers (`SIGINT`/`SIGTERM` on Unix, console control handler on Windows)
/// and returns a shared [`ShutdownSignal`].
///
/// The first signal wakes all workers for graceful draining with zero idle timer polling;
/// a second signal restores default termination.
pub fn install_signal_handlers() -> ShutdownSignal {
    #[cfg(unix)]
    {
        ensure_signal_relay();
        let signal = ShutdownSignal::new();
        {
            let mut target = SIGNAL_TARGET.lock().unwrap_or_else(|e| e.into_inner());
            *target = Some(Arc::clone(&signal.inner));
        }
        OS_SIGNAL_COUNT.store(0, Ordering::Release);
        unsafe {
            libc::signal(
                libc::SIGINT,
                handle_unix_signal as *const () as libc::sighandler_t,
            );
            libc::signal(
                libc::SIGTERM,
                handle_unix_signal as *const () as libc::sighandler_t,
            );
        }
        signal
    }
    #[cfg(windows)]
    {
        let signal = ShutdownSignal::new();
        {
            let mut target = WIN_SIGNAL_TARGET.lock().unwrap_or_else(|e| e.into_inner());
            *target = Some(Arc::clone(&signal.inner));
        }
        WIN_SIGNAL_COUNT.store(0, Ordering::Release);
        if !WIN_HANDLER_REGISTERED.swap(true, Ordering::AcqRel) {
            unsafe {
                let _ = SetConsoleCtrlHandler(Some(handle_windows_ctrl), 1);
            }
        }
        signal
    }
    #[cfg(not(any(unix, windows)))]
    {
        ShutdownSignal::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::Future;
    use std::pin::Pin;
    use std::task::{Context, RawWaker, RawWakerVTable};

    fn noop_waker() -> Waker {
        fn clone(_: *const ()) -> RawWaker {
            RawWaker::new(std::ptr::null(), &VTABLE)
        }
        fn noop(_: *const ()) {}
        const VTABLE: RawWakerVTable = RawWakerVTable::new(clone, noop, noop, noop);
        unsafe { Waker::from_raw(RawWaker::new(std::ptr::null(), &VTABLE)) }
    }

    #[test]
    fn shutdown_wait_deduplicates_and_cleans_up_on_drop() {
        let signal = ShutdownSignal::new();
        let waker = noop_waker();
        let mut cx = Context::from_waker(&waker);

        {
            let mut fut = Box::pin(signal.wait());
            assert!(matches!(Pin::as_mut(&mut fut).poll(&mut cx), Poll::Pending));
            assert!(matches!(Pin::as_mut(&mut fut).poll(&mut cx), Poll::Pending));
            assert_eq!(signal.inner.waiter_count(), 1);
        }
        assert_eq!(signal.inner.waiter_count(), 0);

        let mut fut = Box::pin(signal.wait());
        assert!(matches!(Pin::as_mut(&mut fut).poll(&mut cx), Poll::Pending));
        assert_eq!(signal.inner.waiter_count(), 1);
        signal.request();
        assert_eq!(signal.inner.waiter_count(), 0);
        assert!(matches!(
            Pin::as_mut(&mut fut).poll(&mut cx),
            Poll::Ready(())
        ));
    }
}
