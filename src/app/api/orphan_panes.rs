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
    /// This session's core terminals no pane shows, whether or not this
    /// server uses core now: a person asking sees every one a core that
    /// answers holds.
    fn orphan_core_terminals(&self) -> Vec<crate::pane::UnclaimedCoreTerminal> {
        crate::pane::orphan_core_terminals(&self.core_terminal_claims())
    }

    /// `pane.orphan.list`.
    pub(super) fn handle_pane_orphan_list(&self, id: String) -> String {
        let orphans = self
            .orphan_core_terminals()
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
            .orphan_core_terminals()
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
        let public = self.public_pane_id(ws_idx, pane_id);
        // The id the terminal is labelled for becomes the pane's former id,
        // saved as a move's is: a relabel that fails, or a restart before
        // it lands, never strands the program, since the next restore finds
        // the terminal by that id too.
        if let Some(former) = orphan.pane_id.clone() {
            if public.as_deref() != Some(former.as_str()) {
                self.state.public_pane_id_aliases.insert(former, pane_id);
            }
        }
        if let (Some(public), Some(runtime)) = (public, self.terminal_runtimes.get(&terminal_id)) {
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

// Fork issue 347: no herdr-core terminal outlives its pane unseen. Each
// removal of a core-backed pane ends its program (or keeps the pane), and a
// program no pane shows is listed, adopted or ended by a person, never
// killed silently.
#[cfg(all(test, unix))]
mod tests {
    use serde_json::{json, Value};

    use crate::api::schema::Request;
    use crate::app::App;
    use crate::layout::PaneId;
    use crate::pane::FakeCore;

    struct Session {
        app: App,
        core: FakeCore,
        panes: Vec<PaneId>,
    }

    impl Drop for Session {
        fn drop(&mut self) {
            for (_, runtime) in self.app.terminal_runtimes.drain() {
                let _ = runtime.shutdown();
            }
        }
    }

    /// Workspace `split` with two panes and workspace `alone` with one, each
    /// pane's program in a fake herdr-core (`t1`, `t2`, `t3`).
    fn session_with(kill_leaves_live: bool) -> Session {
        session_on(|config| config.kill_leaves_live = kill_leaves_live)
    }

    /// `session_with`, its fake core set up by `configure` too.
    fn session_on(configure: impl FnOnce(&mut crate::pane::FakeConfig)) -> Session {
        let core = FakeCore::start_with(|config| {
            config.distinct_addresses = true;
            configure(config);
        });
        let mut split = crate::workspace::Workspace::test_new("split");
        let first = split.tabs[0].root_pane;
        let second = split.test_split(ratatui::layout::Direction::Horizontal);
        let alone = crate::workspace::Workspace::test_new("alone");
        let third = alone.tabs[0].root_pane;
        let panes = vec![first, second, third];
        let app =
            super::super::guarded_panes::test_app_on_fake_core(&core, vec![split, alone], &panes);
        Session { app, core, panes }
    }

    fn session() -> Session {
        session_with(false)
    }

    impl Session {
        fn call(&mut self, method: &str, params: Value) -> Value {
            let request: Request =
                serde_json::from_value(json!({"id": "t:1", "method": method, "params": params}))
                    .expect("a request");
            serde_json::from_str(&self.app.handle_api_request(request)).expect("json")
        }

        fn pane_id(&self, nth: usize) -> String {
            let (ws, _) = self.app.find_pane(self.panes[nth]).expect("a pane");
            self.app
                .public_pane_id(ws, self.panes[nth])
                .expect("a public id")
        }

        /// The fake core's state of terminal `address` (`live`, `finished`).
        fn state(&self, address: &str) -> Value {
            self.core.terminal(address).expect("a terminal")["state"].clone()
        }

        fn kills_of(&self, address: &str) -> usize {
            self.core
                .requests()
                .iter()
                .filter(|request| {
                    request["method"] == "terminal.kill" && request["params"]["terminal"] == address
                })
                .count()
        }
    }

    /// An orphan in the fake core: live, labelled for this herdr session
    /// and for pane `pane`, with launch label `launch`.
    fn orphan(core: &FakeCore, address: &str, pane: &str, launch: &str) {
        orphan_with_pid(core, address, pane, launch, 4242);
    }

    /// `orphan` whose program is `pid`: an end sweeps that pid's session,
    /// so an orphan a test ends runs a program of the test's own.
    fn orphan_with_pid(core: &FakeCore, address: &str, pane: &str, launch: &str, pid: u32) {
        core.add_terminal(json!({"address": address, "pid": pid, "state": "live",
            "labels": {"herdr.session": crate::pane::herdr_session_label(),
                       "herdr.pane_id": pane, "herdr.launch": launch}}));
    }

    // Row 1: closing a workspace that holds a core-backed pane ends its
    // terminal; the other workspace's programs run on.
    #[tokio::test(flavor = "multi_thread")]
    async fn closing_a_workspace_ends_its_core_terminals() {
        let mut session = session();
        let workspace = session.app.public_workspace_id(1);
        let closed = session.call("workspace.close", json!({"workspace_id": workspace}));
        assert!(closed["result"].is_object(), "{closed}");
        assert_eq!(
            session.state("t3"),
            "finished",
            "{:?}",
            session.core.methods()
        );
        assert_eq!(session.state("t1"), "live");
        assert_eq!(session.state("t2"), "live");
    }

    // Row 2: a pane's close and a tab's close end the terminal they drop.
    #[tokio::test(flavor = "multi_thread")]
    async fn closing_a_pane_or_a_tab_ends_its_core_terminal() {
        let mut session = session();
        let pane = session.pane_id(1);
        let closed = session.call("pane.close", json!({"pane_id": pane}));
        assert!(closed["result"].is_object(), "{closed}");
        assert_eq!(session.state("t2"), "finished");
        assert_eq!(session.state("t1"), "live");

        // A second tab in `alone`, then its close.
        let workspace = session.app.public_workspace_id(1);
        let created = session.call("tab.create", json!({"workspace_id": workspace}));
        let tab = created["result"]["tab"]["tab_id"].clone();
        assert!(tab.is_string(), "{created}");
        let closed = session.call("tab.close", json!({"tab_id": tab}));
        assert!(closed["result"].is_object(), "{closed}");
        assert_eq!(
            session.state("t4"),
            "finished",
            "{:?}",
            session.core.methods()
        );
        assert_eq!(session.state("t3"), "live");
    }

    // Row 2: a close whose kill core does not confirm cannot end the
    // program, so it says so, naming where to find it, instead of leaving it
    // running unseen.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_close_core_does_not_confirm_names_the_program_left_running() {
        let mut session = session_with(true);
        let pane = session.pane_id(1);
        let closed = session.call("pane.close", json!({"pane_id": pane}));
        assert!(closed["result"].is_object(), "{closed}");
        assert_eq!(session.kills_of("t2"), 1);
        let toast = session.app.state.toast.clone().expect("a notice");
        assert!(toast.context.contains("t2"), "{}", toast.context);
        assert!(
            toast.context.contains("herdr pane orphans"),
            "{}",
            toast.context
        );
    }

    // Row 2: a move to another workspace keeps the pane and its program,
    // and labels the terminal for the pane's new id, which the next
    // server's restore checks (see restore's
    // `a_terminal_labelled_for_a_former_id_attaches_and_takes_the_new_one`).
    #[tokio::test(flavor = "multi_thread")]
    async fn a_pane_moved_to_another_workspace_keeps_its_program_and_takes_its_new_id() {
        let mut session = session();
        let pane = session.pane_id(1);
        let moved = session.call(
            "pane.move",
            json!({"pane_id": pane, "destination": {"type": "new_workspace"}}),
        );
        let new_id = moved["result"]["move_result"]["pane"]["pane_id"].clone();
        assert!(new_id.is_string(), "{moved}");
        assert_ne!(new_id, json!(pane));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while session.core.terminal("t2").expect("t2")["labels"]["herdr.pane_id"] != new_id {
            assert!(
                std::time::Instant::now() < deadline,
                "not relabelled: {:?}",
                session.core.terminal("t2")
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(session.state("t2"), "live");
        assert_eq!(session.kills_of("t2"), 0);
    }

    // Row 2: a restart keeps only the programs of panes the session saves
    // for the next server. A runtime no pane shows (a popup's) ends with
    // the server, as any other stop's programs do, instead of running on
    // where the next server never looks.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_restart_keeps_only_the_programs_of_saved_panes() {
        let mut session = session();
        // `alone` leaves the layout; its runtime stays, as a popup's does.
        session.app.state.workspaces.remove(1);
        session.app.keep_core_programs_for_stop(true);
        for (_, runtime) in session.app.terminal_runtimes.drain() {
            drop(runtime);
        }
        assert_eq!(session.state("t3"), "finished");
        assert_eq!(session.kills_of("t1"), 0, "{:?}", session.core.methods());
        assert_eq!(session.kills_of("t2"), 0);
    }

    // Row 3: an orphan at startup is reported and listed by
    // `pane.orphan.list`, never killed; a person adopts one into a new pane
    // or ends one.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_orphan_at_startup_is_listed_not_killed_and_can_be_adopted_or_ended() {
        let mut session = session();
        let mut program = in_its_own_session("sleep 60");
        orphan(&session.core, "t8", "w9:p2", "L8");
        orphan_with_pid(&session.core, "t9", "w9:p3", "L9", program.id());

        session.app.report_unclaimed_core_terminals();
        let toast = session.app.state.toast.clone().expect("the startup notice");
        assert!(
            toast.context.contains("herdr pane orphans"),
            "{}",
            toast.context
        );
        let listed = session.call("pane.orphan.list", json!({}));
        let terminals: Vec<&str> = listed["result"]["orphans"]
            .as_array()
            .expect("orphans")
            .iter()
            .filter_map(|orphan| orphan["terminal"].as_str())
            .collect();
        assert_eq!(terminals, ["t8", "t9"], "{listed}");
        assert_eq!(listed["result"]["orphans"][0]["pane_id"], "w9:p2");
        assert_eq!(session.kills_of("t8") + session.kills_of("t9"), 0);

        // A pane's own program is no orphan: refused, nothing killed.
        let refused = session.call("pane.orphan.end", json!({"terminal": "t1"}));
        assert_eq!(refused["error"]["code"], "orphan_not_found", "{refused}");
        assert_eq!(session.kills_of("t1"), 0);

        let workspaces = session.app.state.workspaces.len();
        let adopted = session.call("pane.orphan.adopt", json!({"terminal": "t8"}));
        let pane = adopted["result"]["pane"]["pane_id"].clone();
        assert!(pane.is_string(), "{adopted}");
        assert_eq!(session.app.state.workspaces.len(), workspaces + 1);
        assert!(session
            .core
            .requests()
            .iter()
            .any(|request| request["method"] == "terminal.attach"
                && request["params"]["terminal"] == "t8"));
        assert_eq!(session.state("t8"), "live");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while session.core.terminal("t8").expect("t8")["labels"]["herdr.pane_id"] != pane {
            assert!(std::time::Instant::now() < deadline, "not relabelled");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }

        let ended = session.call("pane.orphan.end", json!({"terminal": "t9"}));
        assert!(ended["result"].is_object(), "{ended}");
        assert_eq!(session.state("t9"), "finished");
        let _ = program.kill();
        let _ = program.wait();
        let listed = session.call("pane.orphan.list", json!({}));
        assert_eq!(listed["result"]["orphans"], json!([]), "{listed}");
    }

    /// Restores what `session` saves now, as the next server does, and
    /// returns the core terminal address each restored pane shows. The
    /// restored programs are kept, as a handoff keeps them.
    fn restored_addresses(session: &Session) -> Vec<String> {
        let mut snapshot = crate::persist::capture(
            &session.app.state.workspaces,
            &session.app.state.terminals,
            &session.app.terminal_runtimes,
            session.app.state.active,
            session.app.state.selected,
            session.app.state.last_client_size,
        );
        crate::persist::record_former_public_ids(
            &mut snapshot,
            &session.app.state.workspaces,
            &session.app.state.public_pane_id_aliases,
        );
        let (events, _rx) = tokio::sync::mpsc::channel(64);
        let (_, _, runtimes) = crate::persist::restore(
            &snapshot,
            None,
            24,
            80,
            0,
            "/bin/sh",
            crate::config::ShellModeConfig::NonLogin,
            false,
            events,
            std::sync::Arc::new(tokio::sync::Notify::new()),
            std::sync::Arc::new(crate::render_signal::RenderSignal::new()),
        );
        let mut addresses = Vec::new();
        for runtime in runtimes.into_values() {
            if let Some(link) = runtime.core_terminal() {
                addresses.push(link.address);
            }
            runtime.set_keep_core_terminal(true);
        }
        addresses.sort();
        addresses
    }

    fn runs(core: &FakeCore) -> usize {
        core.methods()
            .iter()
            .filter(|method| *method == "terminal.run")
            .count()
    }

    // Review P2 (fork issue 347): an adoption saves the orphan's old pane id
    // as a former id of the pane that adopted it, as a move's is. When the
    // relabel fails (or a restart comes before it), the terminal still
    // carries the old id, and the next restore attaches it by that id
    // instead of starting the pane fresh and leaving the program running
    // with no pane, which the adopting pane's claim would hide from
    // `pane.orphan.list` too.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_adopted_orphan_whose_relabel_failed_attaches_again_after_a_restart() {
        let mut session = session_on(|config| config.failing = vec!["terminal.label"]);
        orphan(&session.core, "t8", "w9:p2", "L8");
        let adopted = session.call("pane.orphan.adopt", json!({"terminal": "t8"}));
        assert!(adopted["result"]["pane"]["pane_id"].is_string(), "{adopted}");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while !session.core.methods().iter().any(|m| m == "terminal.label") {
            assert!(std::time::Instant::now() < deadline, "no relabel tried");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(
            session.core.terminal("t8").expect("t8")["labels"]["herdr.pane_id"],
            "w9:p2",
            "the relabel failed"
        );

        let before = runs(&session.core);
        assert_eq!(restored_addresses(&session), ["t1", "t2", "t3", "t8"]);
        assert_eq!(
            runs(&session.core),
            before,
            "nothing started fresh: {:?}",
            session.core.methods()
        );
        assert_eq!(session.state("t8"), "live");
    }

    // Review P2 (fork issue 347): a pane that waits for its core keeps its
    // former ids. When core answers, the retry finds its terminal still
    // labelled for the id the pane had before a move (whose relabel did
    // not land), attaches it and labels it for the pane's id now, as the
    // first restore does, instead of starting the pane fresh beside it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_pane_waiting_for_core_attaches_by_its_former_id_when_core_answers() {
        use crate::terminal::state::{CoreWaitReason, CoreWaiting, PaneHold};
        let mut session = session();
        let pane = session.panes[2];
        let current = session.pane_id(2);
        let (_, state) = session.app.find_pane(pane).expect("a pane");
        let terminal_id = state.attached_terminal_id.clone();
        let runtime = session
            .app
            .terminal_runtimes
            .remove(&terminal_id)
            .expect("a runtime");
        let link = runtime.core_terminal().expect("a core pane");
        assert_eq!(link.address, "t3");
        runtime.set_keep_core_terminal(true);
        drop(runtime);
        // As a restore leaves it while core does not answer, after a move
        // whose relabel did not land.
        let mut record = session.core.terminal("t3").expect("t3");
        record["labels"]["herdr.pane_id"] = json!("w9:p7");
        session.core.add_terminal(record);
        session
            .app
            .state
            .public_pane_id_aliases
            .insert("w9:p7".into(), pane);
        session
            .app
            .state
            .terminals
            .get_mut(&terminal_id)
            .expect("its terminal")
            .hold = Some(PaneHold::CoreWaiting(CoreWaiting {
            link: link.clone(),
            public_pane_id: Some(current.clone()),
            why: CoreWaitReason::Unreachable,
        }));

        let before = runs(&session.core);
        session.app.attach_waiting_panes(
            std::slice::from_ref(&link.session),
            std::time::Instant::now(),
        );
        let attached = session
            .app
            .terminal_runtimes
            .get(&terminal_id)
            .and_then(|runtime| runtime.core_terminal())
            .map(|link| link.address);
        assert_eq!(
            attached.as_deref(),
            Some("t3"),
            "{:?}",
            session.core.methods()
        );
        assert_eq!(runs(&session.core), before, "nothing started fresh");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while session.core.terminal("t3").expect("t3")["labels"]["herdr.pane_id"] != json!(current)
        {
            assert!(std::time::Instant::now() < deadline, "not relabelled");
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(session.state("t3"), "live");
    }

    // Review P2 (fork issue 347): after a switch to `runtime = "pty"`, the
    // close of the last core panes, whose kills core did not confirm, says
    // to look in `herdr pane orphans`. The commands then list and act on
    // those programs: a core that answers holds them, whether or not this
    // server prefers core now.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_orphan_commands_see_core_programs_after_a_switch_to_pty() {
        let mut session = session_with(true);
        crate::pane::set_preferred_runtime(false);
        for _ in 0..2 {
            let workspace = session.app.public_workspace_id(0);
            let closed = session.call("workspace.close", json!({"workspace_id": workspace}));
            assert!(closed["result"].is_object(), "{closed}");
        }
        assert_eq!(session.app.terminal_runtimes.len(), 0, "no core pane is left");
        let listed = session.call("pane.orphan.list", json!({}));
        let terminals: Vec<&str> = listed["result"]["orphans"]
            .as_array()
            .expect("orphans")
            .iter()
            .filter_map(|orphan| orphan["terminal"].as_str())
            .collect();
        assert_eq!(terminals, ["t1", "t2", "t3"], "{listed}");

        let adopted = session.call("pane.orphan.adopt", json!({"terminal": "t2"}));
        assert!(adopted["result"]["pane"]["pane_id"].is_string(), "{adopted}");
        assert_eq!(session.state("t2"), "live");
    }

    /// `script` run by `/bin/sh` as the leader of a session of its own, as
    /// core starts a terminal's program; its output is piped.
    fn in_its_own_session(script: &str) -> std::process::Child {
        use std::os::unix::process::CommandExt;
        let mut command = std::process::Command::new("/bin/sh");
        command
            .args(["-c", script])
            .stdout(std::process::Stdio::piped());
        // SAFETY: setsid is async-signal-safe and touches no parent state.
        unsafe {
            command.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
        command.spawn().expect("spawn sh")
    }

    fn runs_still(pid: u32) -> bool {
        // SAFETY: signal 0 only checks that the process exists.
        unsafe { libc::kill(pid as libc::pid_t, 0) == 0 }
    }

    // Review P2 (fork issue 347): `pane.orphan.end` ends the program as a
    // close of its pane does, with `terminal.kill` and then the sweep of the
    // program's session: a detached job of the orphaned shell
    // (`nohup sleep 300 &`) ends too, instead of running on where no
    // listing shows it. The fake core's kill ends nothing on this Mac, so
    // only the sweep ends the shell and its job.
    #[tokio::test(flavor = "multi_thread")]
    async fn ending_an_orphan_sweeps_its_session_and_its_detached_jobs() {
        use std::io::BufRead;
        let mut session = session();
        let mut shell =
            in_its_own_session("nohup sleep 300 >/dev/null 2>&1 & echo $!; wait");
        let mut line = String::new();
        std::io::BufReader::new(shell.stdout.take().expect("stdout"))
            .read_line(&mut line)
            .expect("the job's pid");
        let job: u32 = line.trim().parse().expect("a pid");
        orphan_with_pid(&session.core, "t9", "w9:p3", "L9", shell.id());

        let ended = session.call("pane.orphan.end", json!({"terminal": "t9"}));
        assert!(ended["result"].is_object(), "{ended}");
        assert_eq!(session.kills_of("t9"), 1);
        assert_eq!(session.state("t9"), "finished");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while shell.try_wait().expect("wait").is_none() || runs_still(job) {
            if std::time::Instant::now() > deadline {
                // SAFETY: the test's own job, by the pid it printed.
                unsafe { libc::kill(job as libc::pid_t, libc::SIGKILL) };
                let _ = shell.kill();
                let _ = shell.wait();
                panic!("the sweep did not end the shell and its detached job");
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
    }
}
