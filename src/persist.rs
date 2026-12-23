//! Session persistence — save/restore workspaces, layouts, and working directories.
//!
//! Stored at `~/.config/herdr/session.json`.
//! Optional pane screen history is stored separately at `session-history.json`.
//! Installed plugins are persisted separately at `plugins.json`.

mod io;
pub mod plugin_registry;
mod restore;
mod snapshot;
mod writer;

#[cfg(unix)]
pub(crate) use self::io::classify_for_handoff;
#[cfg(test)]
pub use self::io::load;
pub(crate) use self::io::{load_saved, LoadedHistory, LoadedSession};

pub(crate) use self::restore::restored_worktree_space_membership;
#[cfg(unix)]
pub(crate) use self::restore::{
    after_failed_attach, search_after_failed_attach, AfterFailedAttach, SearchOutcome,
};
#[cfg(unix)]
pub use self::restore::{handoff_pane_aliases, restore_handoff};
pub use self::restore::{restore, restored_former_public_ids};
// The core live tests restore a session too (core-phase3 V10); they are Unix only.
#[cfg(all(test, unix))]
pub(crate) use self::restore::one_pane_snapshot_for_test;
#[cfg(all(test, unix))]
pub(crate) const SNAPSHOT_VERSION_FOR_TEST: u32 = self::snapshot::SNAPSHOT_VERSION;
#[cfg(unix)]
pub use self::snapshot::snapshot_version_supported;
pub use self::snapshot::{
    capture, capture_history, record_former_public_ids, DirectionSnapshot, LayoutSnapshot,
    SessionHistorySnapshot, SessionSnapshot, TabSnapshot, WorkspaceSnapshot,
};
pub(crate) use self::writer::SessionWriter;
