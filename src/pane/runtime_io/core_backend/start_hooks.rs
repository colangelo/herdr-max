//! What a test decides about starting the primary core: the start itself, the
//! clock the start rule reads, and whether this server runs over SSH. No unit
//! test ever starts a real core.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

pub(crate) use super::client::CoreError;
use super::client::TEST_CORE_START;

static AHEAD_MS: AtomicU64 = AtomicU64::new(0);
static OVER_SSH: AtomicBool = AtomicBool::new(false);

/// Every start of the primary runs `start` instead.
pub(crate) fn on_start(start: fn(&str) -> Result<(), CoreError>) {
    *super::lock(&TEST_CORE_START) = Some(start);
}

/// The start rule reads a clock this far ahead of the real one.
pub(crate) fn set_clock_ahead(ahead: Duration) {
    AHEAD_MS.store(ahead.as_millis() as u64, Ordering::Release);
}

pub(crate) fn set_over_ssh(over_ssh: bool) {
    OVER_SSH.store(over_ssh, Ordering::Release);
}

/// The primary is marked as stopped by a person.
pub(crate) fn stopped_by_person() {
    super::note_stopped_by_person(&super::core_session_name());
}

/// A start that fails, as `hc` gives it.
pub(crate) fn failed_start() -> CoreError {
    CoreError::Unavailable("hc server start exited with exit status: 1".into())
}

pub(super) fn now() -> Instant {
    Instant::now() + Duration::from_millis(AHEAD_MS.load(Ordering::Acquire))
}

pub(super) fn over_ssh() -> bool {
    OVER_SSH.load(Ordering::Acquire)
}
