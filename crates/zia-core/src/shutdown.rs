//! Cross-platform graceful shutdown signal coordination for `zia serve`.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

#[cfg(unix)]
static OS_SHUTDOWN_REQUESTED: AtomicBool = AtomicBool::new(false);
#[cfg(unix)]
static OS_SIGNAL_COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Shared cancellation flag observed by all `zia serve` workers.
#[derive(Clone, Debug, Default)]
pub struct ShutdownSignal {
    requested: Arc<AtomicBool>,
    #[cfg(unix)]
    listen_os_signals: bool,
}

impl ShutdownSignal {
    /// Creates an isolated shutdown signal (useful for tests or programmatic shutdown).
    pub fn new() -> Self {
        Self::default()
    }

    /// Manually triggers shutdown across all clones of this signal.
    pub fn request(&self) {
        self.requested.store(true, Ordering::Release);
    }

    /// Returns `true` once shutdown has been requested programmatically or via OS signal.
    pub fn is_requested(&self) -> bool {
        let local = self.requested.load(Ordering::Acquire);
        #[cfg(unix)]
        {
            local || (self.listen_os_signals && OS_SHUTDOWN_REQUESTED.load(Ordering::Acquire))
        }
        #[cfg(not(unix))]
        {
            local
        }
    }
}

#[cfg(unix)]
extern "C" fn handle_unix_signal(sig: libc::c_int) {
    let prev = OS_SIGNAL_COUNT.fetch_add(1, Ordering::AcqRel);
    OS_SHUTDOWN_REQUESTED.store(true, Ordering::Release);
    if prev >= 1 {
        // Second signal forces immediate default termination.
        unsafe {
            libc::signal(sig, libc::SIG_DFL);
            libc::raise(sig);
        }
    }
}

/// Installs `SIGINT` and `SIGTERM` handlers (Unix) and returns a shared [`ShutdownSignal`].
///
/// The first signal triggers graceful draining across all workers; a second signal restores the
/// default disposition and terminates immediately.
pub fn install_signal_handlers() -> ShutdownSignal {
    #[cfg(unix)]
    {
        OS_SHUTDOWN_REQUESTED.store(false, Ordering::Release);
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
        ShutdownSignal {
            requested: Arc::new(AtomicBool::new(false)),
            listen_os_signals: true,
        }
    }
    #[cfg(not(unix))]
    {
        ShutdownSignal::new()
    }
}
