//! The stock upload's whole-upload timeout: `ACTIONS_ARTIFACT_UPLOAD_TIMEOUT_MS`, read by
//! `getUploadChunkTimeout`, and the `chunkTimer` that fails the upload with
//! `Upload progress stalled.` when no block was sent for that long. Every stock upload release
//! reads it the same way.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use ghartifact::Stopper;

use crate::Error;

/// `getUploadChunkTimeout`'s value when the variable is unset or empty: 300 000 ms.
const DEFAULT_MS: i64 = 300_000;

/// The longest delay Node's timers take, `TIMEOUT_MAX`; a longer one makes `setInterval` tick
/// every millisecond.
const NODE_TIMEOUT_MAX_MS: i64 = 2_147_483_647;

/// The shortest delay Node's timers take: a smaller one ticks every millisecond.
const NODE_TIMEOUT_MIN_MS: i64 = 1;

/// `ACTIONS_ARTIFACT_UPLOAD_TIMEOUT_MS` as `getUploadChunkTimeout` reads it: 300 000 when unset
/// or empty, else `parseInt` of it, which fails when it is not a number.
pub fn upload_timeout_ms(value: &str) -> Result<i64, Error> {
    if value.is_empty() {
        return Ok(DEFAULT_MS);
    }
    inputs::js::parse_int(value, None)
        .map(inputs::js::to_i64)
        .ok_or_else(|| Error::Stock("Invalid value set for ACTIONS_ARTIFACT_UPLOAD_TIMEOUT_MS env variable".to_owned()))
}

/// The `chunkTimer` of one upload: from its start it ticks every `timeout_ms` (Node's timer
/// bounds applied), and at the first tick that finds no block sent for more than `timeout_ms` it
/// stops the upload with [`ghartifact::Error::Stalled`]. Dropping it ends it.
pub struct Watchdog {
    /// Set when the upload ends; wakes the ticking thread.
    over: Arc<(Mutex<bool>, Condvar)>,
    /// Set when the upload was stopped as stalled.
    fired: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Watchdog {
    /// Watches the upload `stopper` stops, whose last block was sent at the time `last` holds.
    pub fn start(timeout_ms: i64, last: Arc<Mutex<Instant>>, stopper: Stopper) -> Result<Self, Error> {
        let over = Arc::new((Mutex::new(false), Condvar::new()));
        let fired = Arc::new(AtomicBool::new(false));
        let tick_ms = if timeout_ms > NODE_TIMEOUT_MAX_MS { NODE_TIMEOUT_MIN_MS } else { timeout_ms.max(NODE_TIMEOUT_MIN_MS) };
        let tick = Duration::from_millis(tick_ms.unsigned_abs());
        let (watching, firing) = (Arc::clone(&over), Arc::clone(&fired));
        let thread = thread::Builder::new()
            .name("upload-stall".into())
            .spawn(move || {
                let started = Instant::now();
                let (lock, wake) = &*watching;
                let mut ended = lock.lock().unwrap_or_else(PoisonError::into_inner);
                let mut ticks: u32 = 0;
                while !*ended {
                    ticks = ticks.saturating_add(1);
                    let due = started + tick.saturating_mul(ticks);
                    while !*ended && Instant::now() < due {
                        let wait = due.saturating_duration_since(Instant::now());
                        ended = wake.wait_timeout(ended, wait).unwrap_or_else(PoisonError::into_inner).0;
                    }
                    if *ended {
                        return;
                    }
                    let quiet = last.lock().unwrap_or_else(PoisonError::into_inner).elapsed().as_millis();
                    if i128::try_from(quiet).unwrap_or(i128::MAX) > i128::from(timeout_ms) {
                        firing.store(true, Ordering::SeqCst);
                        stopper.stop(ghartifact::Error::Stalled);
                        return;
                    }
                }
            })
            .map_err(|_| ghartifact::Error::Thread("could not start"))?;
        Ok(Self { over, fired, thread: Some(thread) })
    }

    /// Whether the upload was stopped as stalled.
    pub fn fired(&self) -> bool {
        self.fired.load(Ordering::SeqCst)
    }
}

impl Drop for Watchdog {
    fn drop(&mut self) {
        let (lock, wake) = &*self.over;
        *lock.lock().unwrap_or_else(PoisonError::into_inner) = true;
        wake.notify_all();
        if let Some(thread) = self.thread.take() {
            // A panic in the ticking thread leaves nothing to undo.
            let _ = thread.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_timeout_is_read_with_parse_int_and_defaults_to_five_minutes() {
        assert_eq!(upload_timeout_ms("").unwrap(), DEFAULT_MS);
        assert_eq!(upload_timeout_ms("1500 ms").unwrap(), 1500);
        assert_eq!(upload_timeout_ms("-1").unwrap(), -1);
        assert_eq!(upload_timeout_ms("0x10").unwrap(), 16);
        assert_eq!(upload_timeout_ms("soon").unwrap_err().text(), "Invalid value set for ACTIONS_ARTIFACT_UPLOAD_TIMEOUT_MS env variable");
    }
}
