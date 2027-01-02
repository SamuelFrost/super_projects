use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::time::{Duration, Instant};

static STOP_REQUESTED: AtomicBool = AtomicBool::new(false);
static STOP_SIGNAL: AtomicI32 = AtomicI32::new(0);

extern "C" fn handle_termination_signal(sig: libc::c_int) {
    STOP_SIGNAL.store(sig, Ordering::Relaxed);
    STOP_REQUESTED.store(true, Ordering::Release);
}

/// Register SIGTERM and SIGINT handlers so in-flight RPCs finish cleanly
/// before state is flushed and bearer tokens are revoked.
pub fn install_signal_handlers() {
    unsafe {
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = handle_termination_signal as *const () as usize;
        libc::sigemptyset(&mut sa.sa_mask);
        // Do not set SA_RESTART so blocking syscalls return EINTR if needed,
        // while we also check STOP_REQUESTED between RPC boundaries.
        sa.sa_flags = 0;
        libc::sigaction(libc::SIGTERM, &sa, std::ptr::null_mut());
        libc::sigaction(libc::SIGINT, &sa, std::ptr::null_mut());
    }
}

pub fn stop_requested() -> bool {
    STOP_REQUESTED.load(Ordering::Acquire)
}

pub fn stop_signal() -> Option<i32> {
    if stop_requested() {
        let sig = STOP_SIGNAL.load(Ordering::Relaxed);
        if sig != 0 { Some(sig) } else { None }
    } else {
        None
    }
}

#[cfg(test)]
pub fn set_stop_requested_for_test(val: bool) {
    STOP_SIGNAL.store(if val { libc::SIGTERM } else { 0 }, Ordering::Relaxed);
    STOP_REQUESTED.store(val, Ordering::Release);
}

#[derive(Debug, Clone)]
pub struct TimeBudget {
    started: Instant,
    limit: Option<Duration>,
}

impl TimeBudget {
    pub fn new(seconds: f64) -> Self {
        let limit = if seconds > 0.0 && seconds.is_finite() {
            Some(Duration::from_secs_f64(seconds))
        } else {
            None
        };
        Self {
            started: Instant::now(),
            limit,
        }
    }

    pub fn unlimited() -> Self {
        Self {
            started: Instant::now(),
            limit: None,
        }
    }

    pub fn elapsed_secs(&self) -> f64 {
        self.started.elapsed().as_secs_f64()
    }

    pub fn remaining_secs(&self) -> Option<f64> {
        self.limit.map(|lim| {
            let elapsed = self.started.elapsed();
            if elapsed >= lim {
                0.0
            } else {
                (lim - elapsed).as_secs_f64()
            }
        })
    }

    /// Returns a human-readable stop reason if a termination signal arrived or
    /// the remaining time budget is below `reserve_secs` so we never start a
    /// new multi-second import RPC that would be cut off mid-flight.
    pub fn stop_reason(&self, reserve_secs: f64) -> Option<String> {
        if let Some(sig) = stop_signal() {
            let name = match sig {
                libc::SIGTERM => "SIGTERM",
                libc::SIGINT => "SIGINT",
                _ => "signal",
            };
            return Some(format!(
                "received {name}; stopped gracefully before starting further imports"
            ));
        }
        if let Some(rem) = self.remaining_secs()
            && rem < reserve_secs
        {
            return Some(format!(
                "time budget nearly exhausted ({rem:.1}s remaining, reserve {reserve_secs:.1}s); deferred remaining imports to next run"
            ));
        }
        None
    }

    /// Reserve seconds needed before launching an ACP `importAcpRegistrySession` RPC.
    /// Allows at least one import when total budget is small (e.g. 15s from `./ide`)
    /// as long as >= 4s remain, and keeps a 10s safety cushion otherwise.
    pub fn acp_import_reserve_secs(&self, imported_so_far: usize) -> f64 {
        match self.limit {
            None => 0.0,
            Some(lim) => {
                let total = lim.as_secs_f64();
                if imported_so_far == 0 && total <= 15.0 {
                    4.0_f64.min(total * 0.4)
                } else {
                    10.0_f64.min(total * 0.5)
                }
            }
        }
    }
}
