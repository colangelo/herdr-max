//! When a pane last had input, on every input path (core-phase3 D9): bytes a
//! client or caller wrote, a queued Submit from the time it is queued until
//! it is delivered, and a note sent to the pane's agent. The idle move reads
//! it; resume and restore launches never write it.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

/// Who a write to a pane's PTY speaks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputSource {
    /// A caller: an API method, an agent command, a note, a forwarded write.
    Caller,
    /// A keystroke or paste from an attached client's terminal.
    Human,
}

#[derive(Debug, Default)]
pub(crate) struct InputActivity {
    /// Unix ms of the newest input; 0 when there was none.
    last_ms: AtomicU64,
    /// Unix ms of the newest keystroke or paste typed in an attached client;
    /// 0 when there was none. Never moved by an API write.
    last_human_ms: AtomicU64,
    /// Queued Submits the writer has not delivered yet.
    pending_submits: AtomicU32,
}

impl InputActivity {
    pub(crate) fn stamp(&self) {
        self.last_ms.fetch_max(now_ms(), Ordering::Relaxed);
    }

    /// Input from `source` reached the pane: every source moves the general
    /// stamp, only a human one moves the human stamp.
    pub(crate) fn stamp_from(&self, source: InputSource) {
        let now = now_ms();
        self.last_ms.fetch_max(now, Ordering::Relaxed);
        if source == InputSource::Human {
            self.last_human_ms.fetch_max(now, Ordering::Relaxed);
        }
    }

    pub(crate) fn last_human_at_ms(&self) -> Option<i64> {
        let stamp = self.last_human_ms.load(Ordering::Relaxed);
        (stamp > 0).then(|| i64::try_from(stamp).unwrap_or(i64::MAX))
    }

    pub(crate) fn last_at_ms(&self) -> Option<i64> {
        let stamp = self.last_ms.load(Ordering::Relaxed);
        (stamp > 0).then(|| i64::try_from(stamp).unwrap_or(i64::MAX))
    }

    /// A queued Submit is input now until it is delivered.
    pub(crate) fn submit_pending(&self) -> bool {
        self.pending_submits.load(Ordering::Acquire) > 0
    }

    pub(crate) fn submit_queued(&self) {
        self.stamp();
        self.pending_submits.fetch_add(1, Ordering::AcqRel);
    }

    pub(crate) fn submit_settled(&self) {
        self.stamp();
        let _ = self
            .pending_submits
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |count| {
                count.checked_sub(1)
            });
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
        })
}
