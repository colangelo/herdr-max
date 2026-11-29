//! herdr-core terminals of this session that no pane shows: listed, adopted
//! into a new pane, or ended (fork issue 347). The startup check leaves such
//! an orphan running, since it may hold someone's work; these give a person
//! the way to see it and act on it, never a silent kill.

use crate::api::schema::{PaneOrphanInfo, PaneOrphanParams, ResponseResult};
use crate::app::App;

use super::responses::{encode_error, encode_success};

/// The code of an orphan request whose terminal is not an orphan (now).
const ORPHAN_NOT_FOUND: &str = "orphan_not_found";

impl App {
    /// `pane.orphan.list`.
    pub(super) fn handle_pane_orphan_list(&self, id: String) -> String {
        let orphans = self
            .unclaimed_core_terminals()
            .into_iter()
            .map(|terminal| PaneOrphanInfo {
                on_machine: crate::app::core_terminals::on_machine(&terminal.address),
                core_session: terminal.session,
                terminal: terminal.address,
                pane_id: terminal.pane_id,
            })
            .collect();
        encode_success(id, ResponseResult::PaneOrphanList { orphans })
    }

    /// The one orphan `params` names, still one now, of this Mac's core.
    /// `Err` is the encoded refusal.
    fn named_orphan(
        &self,
        id: &str,
        params: &PaneOrphanParams,
    ) -> Result<crate::pane::UnclaimedCoreTerminal, String> {
        let mut found: Vec<_> = self
            .unclaimed_core_terminals()
            .into_iter()
            .filter(|terminal| terminal.address == params.terminal)
            .filter(|terminal| {
                params
                    .core_session
                    .as_ref()
                    .is_none_or(|session| *session == terminal.session)
            })
            .collect();
        let orphan = match found.len() {
            0 => {
                return Err(encode_error(
                    id.to_string(),
                    ORPHAN_NOT_FOUND,
                    format!(
                        "terminal {} is not a herdr-core program of this session without a pane; see pane.orphan.list",
                        params.terminal
                    ),
                ))
            }
            1 => found.remove(0),
            _ => {
                return Err(encode_error(
                    id.to_string(),
                    "orphan_ambiguous",
                    format!(
                        "several core sessions have an orphan terminal {}; name one with core_session",
                        params.terminal
                    ),
                ))
            }
        };
        if crate::app::core_terminals::on_machine(&orphan.address) {
            return Err(encode_error(
                id.to_string(),
                "orphan_on_machine",
                format!(
                    "terminal {} runs on a core machine; only its machine's rules end or attach it",
                    orphan.address
                ),
            ));
        }
        Ok(orphan)
    }

    /// `pane.orphan.end`: `terminal.kill` of one orphan, as its pane's close
    /// would have done.
    pub(super) fn handle_pane_orphan_end(&self, id: String, params: PaneOrphanParams) -> String {
        let orphan = match self.named_orphan(&id, &params) {
            Ok(orphan) => orphan,
            Err(response) => return response,
        };
        match end_orphan(&orphan) {
            Ok(()) => {
                tracing::info!(session = %orphan.session, terminal = %orphan.address, "ended a herdr-core program that had no pane");
                encode_success(id, ResponseResult::Ok {})
            }
            Err(why) => encode_error(
                id,
                "program_not_ended",
                format!("Herdr Core did not confirm the program ended: {why}"),
            ),
        }
    }

    /// `pane.orphan.adopt`: a new pane, in a new tab of `workspace_id` or a
    /// new workspace, that shows the orphan's program. Nothing is started:
    /// a pane whose attach fails is removed again and the orphan runs on.
    pub(super) fn handle_pane_orphan_adopt(
        &mut self,
        id: String,
        params: PaneOrphanParams,
    ) -> String {
        let target_ws_idx = match params.workspace_id.as_deref() {
            None => None,
            Some(workspace_id) => match self.parse_workspace_id(workspace_id) {
                Some(ws_idx) => Some(ws_idx),
                None => {
                    return encode_error(
                        id,
                        "workspace_not_found",
                        format!("workspace {workspace_id} not found"),
                    )
                }
            },
        };
        let orphan = match self.named_orphan(&id, &params) {
            Ok(orphan) => orphan,
            Err(response) => return response,
        };
        self.adopt_orphan(id, orphan, target_ws_idx)
    }

    #[cfg(unix)]
    fn adopt_orphan(
        &mut self,
        id: String,
        orphan: crate::pane::UnclaimedCoreTerminal,
        target_ws_idx: Option<usize>,
    ) -> String {
        use crate::api::schema::{EventData, EventEnvelope, EventKind};
        let (link, cwd) = match crate::pane::orphan_core_link(&orphan.session, &orphan.address) {
            Ok(found) => found,
            Err(why) => return encode_error(id, ORPHAN_NOT_FOUND, why),
        };
        let cwd = cwd
            .filter(|cwd| cwd.is_dir())
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| "/".into()));
        let terminal_id = crate::terminal::TerminalId::alloc();
        let pane_id = crate::layout::PaneId::alloc();
        let moved = crate::workspace::MovedPane {
            pane_id,
            pane_state: crate::pane::PaneState::new(terminal_id.clone()),
        };
        self.state.terminals.insert(
            terminal_id.clone(),
            crate::terminal::TerminalState::new(terminal_id.clone(), cwd.clone()),
        );
        let (ws_idx, tab_idx) = match target_ws_idx {
            Some(ws_idx) => {
                let tab_idx = self.state.workspaces[ws_idx].create_tab_from_existing_pane(
                    moved,
                    None,
                    self.event_tx.clone(),
                    self.render_notify.clone(),
                    self.render_dirty.clone(),
                );
                (ws_idx, tab_idx)
            }
            None => {
                let workspace = crate::workspace::Workspace::from_existing_pane(
                    None,
                    None,
                    cwd,
                    moved,
                    self.event_tx.clone(),
                    self.render_notify.clone(),
                    self.render_dirty.clone(),
                );
                self.state.workspaces.push(workspace);
                (self.state.workspaces.len() - 1, 0)
            }
        };
        let waiting = crate::terminal::state::CoreWaiting {
            link,
            // The id the terminal is labelled for: the attach checks it.
            public_pane_id: orphan.pane_id.clone(),
            why: crate::terminal::state::CoreWaitReason::Unreachable,
        };
        if let Err(failure) = self.attach_core_terminal(pane_id, &waiting) {
            // Nothing of the new pane stays; the orphan runs on, unchanged.
            if target_ws_idx.is_some() {
                self.state.workspaces[ws_idx].close_tab(tab_idx);
            } else {
                self.state.workspaces.remove(ws_idx);
            }
            self.state.terminals.remove(&terminal_id);
            return encode_error(
                id,
                "orphan_not_attached",
                format!(
                    "terminal {} did not attach ({failure:?}); it runs on with no pane",
                    orphan.address
                ),
            );
        }
        if let (Some(public), Some(runtime)) = (
            self.public_pane_id(ws_idx, pane_id),
            self.terminal_runtimes.get(&terminal_id),
        ) {
            runtime.relabel_core_pane_id(&public);
        }
        tracing::info!(session = %orphan.session, terminal = %orphan.address, "adopted a herdr-core program that had no pane");
        if self.state.active.is_none() {
            self.state.active = Some(ws_idx);
            self.state.selected = ws_idx;
        }
        self.state.mark_session_dirty();
        self.schedule_session_save();
        self.render_dirty.request_generic();
        self.render_notify.notify_one();
        if target_ws_idx.is_none() {
            let workspace = self.workspace_info(ws_idx);
            self.emit_event(EventEnvelope {
                event: EventKind::WorkspaceCreated,
                data: EventData::WorkspaceCreated { workspace },
            });
        } else if let Some(tab) = self.tab_info(ws_idx, tab_idx) {
            self.emit_event(EventEnvelope {
                event: EventKind::TabCreated,
                data: EventData::TabCreated { tab },
            });
        }
        match self.pane_info(ws_idx, pane_id) {
            Some(pane) => encode_success(id, ResponseResult::PaneInfo { pane }),
            None => encode_error(id, "pane_not_found", "the adopted pane is unavailable"),
        }
    }

    #[cfg(not(unix))]
    fn adopt_orphan(
        &mut self,
        id: String,
        _orphan: crate::pane::UnclaimedCoreTerminal,
        _target_ws_idx: Option<usize>,
    ) -> String {
        encode_error(
            id,
            ORPHAN_NOT_FOUND,
            "Herdr Core runs only on macOS and Linux",
        )
    }
}

#[cfg(unix)]
fn end_orphan(orphan: &crate::pane::UnclaimedCoreTerminal) -> Result<(), String> {
    crate::pane::end_orphan_core_terminal(&orphan.session, &orphan.address)
}

#[cfg(not(unix))]
fn end_orphan(_orphan: &crate::pane::UnclaimedCoreTerminal) -> Result<(), String> {
    Err("Herdr Core runs only on macOS and Linux".into())
}
