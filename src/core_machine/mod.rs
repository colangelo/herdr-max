//! Core machines (openspec/changes/core-phase5): another Mac or VM added to
//! the primary herdr-core as a machine, reached through herdr's own link
//! command, `herdr core-link`, which is the dial gate (D2, D10). Unix only,
//! as the core backend is.

pub(crate) mod command;
mod dialer;
pub(crate) mod fleet;
pub(crate) mod link;
mod name;
pub(crate) mod panes;
pub(crate) mod presence;
mod ssh;
mod state;

pub(crate) use name::MachineName;

/// The core session on `machine` that `herdr machine add --remote-session`
/// recorded for it (`default` unless chosen), `None` when the machine's
/// record cannot be read. One small file read; the API asks per pane record,
/// never per frame or per byte.
pub(crate) fn remote_core_session(machine: &MachineName) -> Option<String> {
    let root = state::passwd_machines_root().ok()?;
    state::MachineDir::at(&root, machine).remote_core_session()
}

#[cfg(test)]
mod tests;
