//! Cross-platform event-driven graceful shutdown signal coordination for `zia serve`.

use std::future::poll_fn;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Poll, Waker};

#[cfg(unix)]
use std::sync::atomic::{AtomicI32, AtomicUsize};
#[cfg(unix)]
use std::sync::Once;

#[derive(Default)]
struct ShutdownInner {
    requested: AtomicBool,
    wakers: Mutex<Vec<Waker>>,
}

impl ShutdownInner {
    fn trigger(&self) {
        self.requested.store(true, Ordering::Release);
        let wakers = {
            let mut guard = self.wakers.lock().unwrap_or_else(|e| e.into_inner());
            std::mem::take(&mut *guard)
        };
        for waker in wakers {
            waker.wake();
        }
    }

    fn is_requested(&self) -> bool {
        self.requested.load(Ordering::Acquire)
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
    pub async fn wait(&self) {
        poll_fn(|cx| {
            if self.is_requested() {
                return Poll::Ready(());
            }
            {
                let mut guard = self.inner.wakers.lock().unwrap_or_else(|e| e.into_inner());
                if !self.is_requested() {
                    guard.push(cx.waker().clone());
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

/// Installs `SIGINT` and `SIGTERM` handlers (Unix) and returns a shared [`ShutdownSignal`].
///
/// The first signal wakes all workers via a self-pipe relay thread for graceful draining
/// with zero idle timer polling; a second signal restores the default disposition and
/// terminates immediately.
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
    #[cfg(not(unix))]
    {
        ShutdownSignal::new()
    }
}
