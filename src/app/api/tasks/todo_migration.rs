//! The todo migration, server side (fork issue 241, phase 5; contracts 2.6).
//!
//! `task.migrate_todos` freezes the todo store (the barrier), captures every
//! todo once, writes each as the task `tk-m-<h>`, and reports by content what
//! the store holds. Each call is idempotent: ids are fixed and a task that
//! exists is checked, never made twice, so the CLI calls it again until
//! nothing is pending, and a rerun after a crash reaches the same tasks.

use std::collections::HashMap;

use super::{encode_error, encode_success, submit_failed};
use crate::api::schema::{
    ResponseResult, TaskMigrateTodosParams, TodoMigrationEntry, TodoMigrationReport,
};
use crate::app::App;
use crate::tasks::{LinkSource, SubmitError, TaskKey, TodoSource, WriteId, WriteOutcome};

/// The error a todo write answers while the todos are migrating.
pub(crate) const MIGRATING_CODE: &str = "todo_migrating";
pub(crate) const MIGRATING_MESSAGE: &str = "todos are migrating; use herdr-beta task add";
/// Writes queued per call, so a big store never fills the store's own queue.
const WRITES_PER_CALL: usize = 100;
/// The report shows this much of a todo's text.
const TEXT_SHOWN: usize = 60;

/// What a run keeps between calls: the frozen capture and the writes made.
#[derive(Debug, Default)]
pub(crate) struct TodoMigration {
    /// The todo writes are refused. Set when a real run starts, and read from
    /// the stamps too, so a restart or a handoff in the middle keeps it.
    barrier: bool,
    /// Every todo as it was when the run began, with its pane's public id.
    captured: Option<Vec<(String, TodoSource)>>,
    writes: HashMap<TaskKey, WriteId>,
}

impl App {
    /// The answer a todo write gets while the migration holds the store.
    pub(in crate::app::api) fn todo_barrier(&self, id: &str) -> Option<String> {
        let stamped = self.state.terminals.values().any(|terminal| {
            terminal
                .todos()
                .iter()
                .any(|todo| todo.migrated_to.is_some())
        });
        (self.todo_migration.barrier || stamped)
            .then(|| encode_error(id.to_owned(), MIGRATING_CODE, MIGRATING_MESSAGE))
    }

    /// Every todo of this server, in workspace, tab and layout order.
    fn capture_todos(&self) -> Vec<(String, TodoSource)> {
        let Some(identity) = self.tasks.identity().cloned() else {
            return Vec::new();
        };
        let mut sources = Vec::new();
        for (ws_idx, ws) in self.state.workspaces.iter().enumerate() {
            for pane_id in ws.tabs.iter().flat_map(|tab| tab.layout.pane_ids()) {
                let Some(public) = self.public_pane_id(ws_idx, pane_id) else {
                    continue;
                };
                let Some(terminal) = self.state.pane_terminal(pane_id) else {
                    continue;
                };
                if terminal.todos().is_empty() {
                    continue;
                }
                let label = self
                    .binding_for_pane(&public)
                    .map(|binding| binding.label)
                    .unwrap_or_else(|| public.clone());
                let mut todos: Vec<_> = terminal.todos().iter().collect();
                todos.sort_by_key(|todo| todo.id);
                for todo in todos {
                    let link = todo.link.as_ref().map(|link| LinkSource {
                        pane_key: link
                            .pane
                            .and_then(|target| self.state.pane_terminal(target))
                            .map(|target| target.pane_key.clone()),
                        label: link.label.clone(),
                    });
                    sources.push((
                        public.clone(),
                        TodoSource {
                            host: identity.host.to_string(),
                            session: identity.session.clone(),
                            pane_key: terminal.pane_key.clone(),
                            pane_label: label.clone(),
                            agent_name: terminal.agent_name.clone(),
                            todo_id: todo.id,
                            text: todo.text.clone(),
                            done: todo.done,
                            priority: todo.priority,
                            created_at_unix: todo.created_at_unix,
                            updated_at_unix: todo.updated_at_unix,
                            link,
                        },
                    ));
                }
            }
        }
        sources
    }

    /// Stamp `migrated_to` on a todo that has been checked. Returns whether
    /// anything changed.
    fn stamp_migrated(&mut self, source: &TodoSource, key: &TaskKey) -> bool {
        let stamp = key.to_string();
        self.state
            .terminals
            .values_mut()
            .filter(|terminal| terminal.pane_key == source.pane_key)
            .any(|terminal| terminal.stamp_todo_migrated(source.todo_id, &stamp))
    }

    pub(in crate::app::api) fn handle_task_migrate_todos(
        &mut self,
        id: String,
        params: TaskMigrateTodosParams,
    ) -> String {
        let Some(identity) = self.tasks.identity().cloned() else {
            return submit_failed(id, &SubmitError::Disabled);
        };
        let (state, detail) = self.tasks.state();
        if state != "ready" {
            return encode_error(
                id,
                "task_store_not_ready",
                format!(
                    "the task store is {state}{}; try again when it is ready",
                    detail.map(|why| format!(" ({why})")).unwrap_or_default()
                ),
            );
        }
        let dry_run = params.dry_run;
        if !dry_run {
            self.todo_migration.barrier = true;
        }
        // A dry run looks at the todos as they are now and leaves no capture.
        let restart = params.restart || self.todo_migration.captured.is_none();
        if restart {
            self.todo_migration.writes.clear();
        }
        let captured = if dry_run {
            self.capture_todos()
        } else {
            if restart {
                self.todo_migration.captured = Some(self.capture_todos());
            }
            self.todo_migration.captured.clone().unwrap_or_default()
        };

        let mut queued = 0;
        let mut stamped_now = false;
        let mut entries = Vec::with_capacity(captured.len());
        for (pane_id, source) in &captured {
            let (key, status, problems) = self.migrate_one(source, dry_run, restart, &mut queued);
            if status == "ok" && !dry_run {
                if let Some(key) = &key {
                    stamped_now |= self.stamp_migrated(source, key);
                }
            }
            let text: String = source
                .text
                .lines()
                .next()
                .unwrap_or_default()
                .chars()
                .take(TEXT_SHOWN)
                .collect();
            entries.push(TodoMigrationEntry {
                pane_id: pane_id.clone(),
                todo_id: source.todo_id,
                text,
                task_key: key.map(|key| key.to_string()).unwrap_or_default(),
                status: status.to_owned(),
                problems,
                review: source.review().map(str::to_owned),
            });
        }
        if stamped_now {
            self.state.mark_session_dirty_urgent();
        }
        // Counted after this pass, so the run that writes the stamps reports them.
        let stamped = captured
            .iter()
            .filter(|(_, source)| self.todo_is_stamped(source))
            .count();
        let count = |status: &str| entries.iter().filter(|e| e.status == status).count() as u32;
        let report = TodoMigrationReport {
            host: identity.host.to_string(),
            session: identity.session,
            dry_run,
            barrier: self.todo_migration.barrier,
            state: if count("pending") == 0 {
                "settled"
            } else {
                "pending"
            }
            .to_owned(),
            clean: count("ok") == entries.len() as u32,
            total: entries.len() as u32,
            ok: count("ok"),
            pending: count("pending"),
            would_create: count("would_create"),
            mismatch: count("mismatch"),
            failed: count("failed"),
            stamped: stamped as u32,
            entries,
        };
        encode_success(
            id,
            ResponseResult::TodoMigration {
                report: Box::new(report),
            },
        )
    }

    fn todo_is_stamped(&self, source: &TodoSource) -> bool {
        self.state
            .terminals
            .values()
            .filter(|terminal| terminal.pane_key == source.pane_key)
            .any(|terminal| {
                terminal
                    .todos()
                    .iter()
                    .any(|todo| todo.id == source.todo_id && todo.migrated_to.is_some())
            })
    }

    /// Check one todo against the store, and queue its task when it is absent.
    /// Answers its key, its status and the problems found.
    fn migrate_one(
        &mut self,
        source: &TodoSource,
        dry_run: bool,
        restart: bool,
        queued: &mut usize,
    ) -> (Option<TaskKey>, &'static str, Vec<String>) {
        let Some(key) = source.task_key() else {
            return (None, "failed", vec!["no key for this todo".to_owned()]);
        };
        if let Some(stored) = self.tasks.cache().get(&key) {
            let wrong = crate::tasks::mismatches(source, &stored.task);
            return if wrong.is_empty() {
                (Some(key), "ok", Vec::new())
            } else {
                let wrong = wrong.into_iter().map(str::to_owned).collect();
                (Some(key), "mismatch", wrong)
            };
        }
        if dry_run {
            return (Some(key), "would_create", Vec::new());
        }
        if let Some(write) = self.todo_migration.writes.get(&key).cloned() {
            if self.tasks.is_pending_write(&write) {
                return (Some(key), "pending", Vec::new());
            }
            match self.tasks.recent_outcome(&write) {
                // Taken: the cache has it next.
                Some(WriteOutcome::Applied { .. } | WriteOutcome::Exists { .. }) => {
                    return (Some(key), "pending", Vec::new());
                }
                Some(WriteOutcome::Failed(why)) if !restart => {
                    return (Some(key), "failed", vec![why.clone()]);
                }
                Some(WriteOutcome::Conflict { .. }) if !restart => {
                    return (
                        Some(key),
                        "failed",
                        vec!["the store holds another version".to_owned()],
                    );
                }
                _ => {}
            }
        }
        if *queued >= WRITES_PER_CALL {
            return (Some(key), "pending", Vec::new());
        }
        let task = match crate::tasks::expected_task(source) {
            Ok(task) => task,
            Err(err) => return (Some(key), "failed", vec![err.message()]),
        };
        match self.tasks.submit_create(&task) {
            Ok(write) => {
                self.todo_migration.writes.insert(key.clone(), write);
                *queued += 1;
                (Some(key), "pending", Vec::new())
            }
            // The queue is full: the next call carries on.
            Err(SubmitError::Busy) => (Some(key), "pending", Vec::new()),
            Err(err) => (Some(key), "failed", vec![super::error_text(&err)]),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{harness, Harness};
    use crate::api::schema::{
        Method, TaskFields, TaskMigrateTodosParams, TaskUpdateParams, TodoAddParams,
        TodoUpdateParams,
    };
    use crate::terminal::todo::TodoPriority;
    use crate::workspace::Workspace;

    fn todo(h: &mut Harness, pane_id: &str, text: &str, link: Option<&str>) {
        let response = h.request(Method::TodoAdd(TodoAddParams {
            pane_id: pane_id.to_owned(),
            text: text.to_owned(),
            priority: Some(TodoPriority::High),
            link_pane_id: link.map(str::to_owned),
        }));
        assert!(response["error"].is_null(), "{response}");
    }

    /// A second pane, in a workspace of its own.
    fn other_pane(h: &mut Harness) -> String {
        h.app.state.workspaces.push(Workspace::test_new("other"));
        h.app.state.ensure_test_terminals();
        let pane = h.app.state.workspaces[1].tabs[0].root_pane;
        h.app.public_pane_id(1, pane).unwrap()
    }

    fn migrate(h: &mut Harness, dry_run: bool, restart: bool) -> serde_json::Value {
        let response = h.request(Method::TaskMigrateTodos(TaskMigrateTodosParams {
            dry_run,
            restart,
        }));
        assert!(response["error"].is_null(), "{response}");
        response["result"]["report"].clone()
    }

    /// Run until the store has taken every task, as the CLI does.
    fn settle(h: &mut Harness) -> serde_json::Value {
        let mut restart = true;
        for _ in 0..200 {
            let report = migrate(h, false, restart);
            restart = false;
            if report["state"] == "settled" {
                return report;
            }
            h.wait(|app| app.tasks.pending_count() == 0);
        }
        panic!("the migration did not settle");
    }

    #[test]
    fn old_client_toast_shows_migrating_message() {
        let mut h = harness().loaded();
        let pane = h.pane_id.clone();
        todo(&mut h, &pane, "before", None);
        settle(&mut h);

        let refused = h.request(Method::TodoAdd(TodoAddParams {
            pane_id: pane.clone(),
            text: "after".into(),
            priority: None,
            link_pane_id: None,
        }));
        assert_eq!(refused["error"]["code"], "todo_migrating");
        assert_eq!(
            refused["error"]["message"],
            "todos are migrating; use herdr-beta task add"
        );
        let update = h.request(Method::TodoUpdate(TodoUpdateParams {
            pane_id: pane.clone(),
            id: 1,
            done: Some(true),
            ..TodoUpdateParams::default()
        }));
        assert_eq!(update["error"]["code"], "todo_migrating");
        for method in [
            Method::TodoRemove(crate::api::schema::TodoRemoveParams {
                pane_id: pane.clone(),
                id: 1,
            }),
            Method::TodoClear(crate::api::schema::TodoClearParams {
                pane_id: pane.clone(),
                done_only: false,
            }),
        ] {
            assert_eq!(h.request(method)["error"]["code"], "todo_migrating");
        }
        // Reading keeps working, and the store is as it was.
        let listed = h.request(Method::TodoList(crate::api::schema::TodoListParams {
            pane_id: Some(pane),
        }));
        assert_eq!(listed["result"]["todos"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn a_dry_run_writes_nothing_and_freezes_nothing() {
        let mut h = harness().loaded();
        let pane = h.pane_id.clone();
        todo(&mut h, &pane, "look", None);
        let report = migrate(&mut h, true, true);
        assert_eq!(report["dry_run"], true);
        assert_eq!(report["barrier"], false);
        assert_eq!(report["would_create"], 1);
        assert_eq!(h.app.tasks.cache().len(), 0);
        assert_eq!(h.app.tasks.pending_count(), 0);
        todo(&mut h, &pane, "still writable", None);
    }

    #[test]
    fn migration_is_idempotent() {
        let mut h = harness().loaded();
        let pane = h.pane_id.clone();
        todo(&mut h, &pane, "one", None);
        todo(&mut h, &pane, "two\nwith a second line", None);
        h.request(Method::TodoUpdate(TodoUpdateParams {
            pane_id: pane.clone(),
            id: 1,
            done: Some(true),
            ..TodoUpdateParams::default()
        }));

        let first = settle(&mut h);
        assert_eq!(first["total"], 2);
        assert_eq!(first["ok"], 2);
        assert_eq!(first["clean"], true);
        assert_eq!(first["stamped"], 2, "the run that stamps reports it");
        let keys = |report: &serde_json::Value| -> Vec<String> {
            report["entries"]
                .as_array()
                .unwrap()
                .iter()
                .map(|e| e["task_key"].as_str().unwrap().to_owned())
                .collect()
        };
        assert!(keys(&first).iter().all(|key| key.contains(".tk-m-")));
        assert_eq!(h.app.tasks.cache().len(), 2);

        // Again, as after a crash: the same ids, no second task, checked again.
        let second = settle(&mut h);
        assert_eq!(keys(&second), keys(&first));
        assert_eq!(second["ok"], 2);
        assert_eq!(second["stamped"], 2, "both todos carry their task");
        assert_eq!(h.app.tasks.cache().len(), 2);

        let stamped: Vec<_> = h
            .app
            .state
            .terminals
            .values()
            .flat_map(|terminal| terminal.todos().iter())
            .map(|todo| todo.migrated_to.clone())
            .collect();
        assert!(stamped.iter().all(Option::is_some), "{stamped:?}");
    }

    #[test]
    fn migration_keeps_link_as_related_pane() {
        let mut h = harness().loaded();
        let pane = h.pane_id.clone();
        let other = other_pane(&mut h);
        todo(&mut h, &pane, "see the other one", Some(&other));
        let report = settle(&mut h);
        assert_eq!(report["ok"], 1, "{report}");

        let key = report["entries"][0]["task_key"]
            .as_str()
            .unwrap()
            .to_owned();
        let shown = h.request(Method::TaskShow(crate::api::schema::TaskTarget { key }));
        let task = &shown["result"]["task"];
        assert!(task["pane"]["pane_key"].is_string());
        assert!(task["related_pane"]["pane_key"].is_string());
        assert_eq!(task["related_pane"]["pane_id"], other.as_str());
        assert_ne!(task["pane"]["pane_key"], task["related_pane"]["pane_key"]);
        assert_eq!(task["legacy"]["todo_id"], 1);
    }

    #[test]
    fn report_flags_changed_text() {
        let mut h = harness().loaded();
        let pane = h.pane_id.clone();
        todo(&mut h, &pane, "the original words", None);
        let report = settle(&mut h);
        let key = report["entries"][0]["task_key"]
            .as_str()
            .unwrap()
            .to_owned();

        // Someone edits the migrated task: the next report must say so.
        let shown = h.request(Method::TaskShow(crate::api::schema::TaskTarget {
            key: key.clone(),
        }));
        let rev = shown["result"]["task"]["rev"].as_u64().unwrap();
        h.request(Method::TaskUpdate(TaskUpdateParams {
            key,
            expected_rev: rev,
            fields: TaskFields {
                title: Some("other words".into()),
                ..TaskFields::default()
            },
        }));
        h.wait(|app| app.tasks.pending_count() == 0);
        let again = migrate(&mut h, false, true);
        assert_eq!(again["clean"], false);
        assert_eq!(again["mismatch"], 1);
        assert_eq!(again["entries"][0]["status"], "mismatch");
        assert_eq!(again["entries"][0]["problems"][0], "title");
    }
}
