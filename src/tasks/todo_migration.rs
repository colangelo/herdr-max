//! The todo migration (fork issue 241, contracts 2.6): what one todo becomes,
//! and how a stored task is checked against the todo it came from.
//!
//! Plain data and pure functions: no app, no store. The server captures a
//! [`TodoSource`] for every todo, builds the task with [`expected_task`], and
//! after the store has taken it, [`mismatches`] compares the stored task with
//! the same source by content.

use sha2::{Digest, Sha256};

use super::{
    HostId, LegacyTodo, Origin, Owner, PaneBinding, Priority, Task, TaskError, TaskId, TaskKey,
    TaskStatus, Timestamp, Via,
};
use crate::terminal::todo::TodoPriority;

/// Who a migrated task says made it, and who closed a done one.
pub(crate) const MIGRATION_ACTOR: &str = "process:todo-migration";
/// The `review` hint of a todo that starts `your call:`.
pub(crate) const REVIEW_YOUR_CALL: &str = "your-call";
const TITLE_CHARS: usize = super::model::TITLE_MAX_CHARS;

/// One todo as the migration saw it when it captured the pane: the frozen
/// input of the task and of the check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TodoSource {
    pub host: String,
    pub session: String,
    /// The holding pane's stable key (`PaneSnapshot.pane_key`).
    pub pane_key: String,
    /// What the holding pane is called, for the binding's label.
    pub pane_label: String,
    /// The agent session name of the pane, when it runs a named one.
    pub agent_name: Option<String>,
    pub todo_id: u64,
    pub text: String,
    pub done: bool,
    pub priority: TodoPriority,
    pub created_at_unix: u64,
    pub updated_at_unix: u64,
    /// The link, kept as the related pane: the label it captured, and the
    /// target's stable key while that pane still exists.
    pub link: Option<LinkSource>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LinkSource {
    pub pane_key: Option<String>,
    pub label: String,
}

/// `tk-m-<h>`: `<h>` is the first 32 hex digits of SHA-256 over
/// `host_id NUL pane_key NUL todo_id NUL created_at_unix` (decimal numbers,
/// UTF-8). Never a std hasher, which is not stable across Rust versions.
pub(crate) fn migrated_id(
    host: &str,
    pane_key: &str,
    todo_id: u64,
    created_at_unix: u64,
) -> Option<TaskId> {
    let mut hasher = Sha256::new();
    hasher.update(host.as_bytes());
    hasher.update([0]);
    hasher.update(pane_key.as_bytes());
    hasher.update([0]);
    hasher.update(todo_id.to_string().as_bytes());
    hasher.update([0]);
    hasher.update(created_at_unix.to_string().as_bytes());
    let digest = hasher.finalize();
    let hex: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    TaskId::new(&format!("tk-m-{}", &hex[..32]))
}

impl TodoSource {
    /// The key the todo becomes, on the host that holds it.
    pub(crate) fn task_key(&self) -> Option<TaskKey> {
        let host = HostId::new(&self.host)?;
        let id = migrated_id(
            &self.host,
            &self.pane_key,
            self.todo_id,
            self.created_at_unix,
        )?;
        Some(TaskKey::new(host, id))
    }

    /// The first line, cut at 200 characters.
    pub(crate) fn title(&self) -> String {
        self.text
            .lines()
            .next()
            .unwrap_or_default()
            .chars()
            .take(TITLE_CHARS)
            .collect()
    }

    /// The whole original text, whenever it has more than the title.
    pub(crate) fn body(&self) -> Option<String> {
        (self.text != self.title()).then(|| self.text.clone())
    }

    pub(crate) fn review(&self) -> Option<&'static str> {
        self.text
            .trim_start()
            .to_lowercase()
            .starts_with("your call:")
            .then_some(REVIEW_YOUR_CALL)
    }

    fn priority(&self) -> Priority {
        match self.priority {
            TodoPriority::Low => Priority::Low,
            TodoPriority::Normal => Priority::Normal,
            TodoPriority::High => Priority::High,
        }
    }

    fn pane_binding(&self) -> PaneBinding {
        PaneBinding {
            host: self.host.clone(),
            session: self.session.clone(),
            pane_key: Some(self.pane_key.clone()),
            label: self.pane_label.clone(),
        }
    }

    fn related_binding(&self) -> Option<PaneBinding> {
        self.link.as_ref().map(|link| PaneBinding {
            host: self.host.clone(),
            session: self.session.clone(),
            pane_key: link.pane_key.clone(),
            label: link.label.clone(),
        })
    }
}

fn stamp(unix: u64) -> Timestamp {
    i64::try_from(unix)
        .ok()
        .and_then(|unix| time::OffsetDateTime::from_unix_timestamp(unix).ok())
        .and_then(|at| {
            at.format(&time::format_description::well_known::Rfc3339)
                .ok()
        })
        .map(Timestamp)
        .unwrap_or_else(Timestamp::now)
}

/// The task a todo becomes. A todo that is done becomes `Done`, closed by the
/// migration; the rest are `Open`.
pub(crate) fn expected_task(source: &TodoSource) -> Result<Task, TaskError> {
    let key = source.task_key().ok_or(TaskError::KeyMismatch)?;
    let origin = Origin {
        host: source.host.clone(),
        by: MIGRATION_ACTOR.to_owned(),
        via: Via::Migration,
    };
    let mut task = Task::new(
        key.host.clone(),
        key.id.clone(),
        &source.title(),
        origin,
        stamp(source.created_at_unix),
    )?;
    task.body = source.body();
    task.priority = source.priority();
    task.owner = match &source.agent_name {
        Some(name) if !name.trim().is_empty() => Owner::Agent {
            name: name.clone(),
            session_ref: None,
        },
        _ => Owner::Unassigned,
    };
    task.pane = Some(source.pane_binding());
    task.related_pane = source.related_binding();
    task.review = source.review().map(str::to_owned);
    task.legacy = Some(LegacyTodo {
        host: source.host.clone(),
        pane_key: source.pane_key.clone(),
        todo_id: source.todo_id,
        created_at_unix: source.created_at_unix,
    });
    task.updated_at = stamp(source.updated_at_unix);
    if source.done {
        task.status = TaskStatus::Done;
        task.closed = Some(super::Closed {
            at: task.updated_at.clone(),
            by: MIGRATION_ACTOR.to_owned(),
            reason: None,
        });
    }
    Ok(task)
}

/// The link, kept as the related pane. A target that has closed since the
/// migration left its key behind in the store: the label still decides.
fn related_matches(source: &TodoSource, stored: &Task) -> bool {
    match (&source.related_binding(), &stored.related_pane) {
        (None, None) => true,
        (Some(want), Some(have)) => {
            want.host == have.host
                && want.session == have.session
                && want.label == have.label
                && (want.pane_key.is_none() || want.pane_key == have.pane_key)
        }
        _ => false,
    }
}

/// The names of the fields of `stored` that differ from what `source` says,
/// compared by content: text (title and body), done, priority, and both pane
/// bindings. Empty means the task is what the todo was.
pub(crate) fn mismatches(source: &TodoSource, stored: &Task) -> Vec<&'static str> {
    let mut wrong = Vec::new();
    if stored.title != source.title() {
        wrong.push("title");
    }
    if stored.body != source.body() {
        wrong.push("body");
    }
    // Open and Running are both "not done"; a dropped task is neither.
    let stored_done = match stored.status {
        TaskStatus::Done => Some(true),
        TaskStatus::Open | TaskStatus::Running => Some(false),
        TaskStatus::Dropped | TaskStatus::Unknown => None,
    };
    if stored_done != Some(source.done) {
        wrong.push("done");
    }
    if stored.priority != source.priority() {
        wrong.push("priority");
    }
    if stored.pane.as_ref() != Some(&source.pane_binding()) {
        wrong.push("pane");
    }
    if !related_matches(source, stored) {
        wrong.push("related_pane");
    }
    wrong
}

#[cfg(test)]
mod tests {
    use super::*;

    fn source() -> TodoSource {
        TodoSource {
            host: "host-a".into(),
            session: "default".into(),
            pane_key: "pk-1".into(),
            pane_label: "claude".into(),
            agent_name: Some("herdr".into()),
            todo_id: 7,
            text: "fix the flaky test".into(),
            done: false,
            priority: TodoPriority::High,
            created_at_unix: 1_700_000_000,
            updated_at_unix: 1_700_000_100,
            link: None,
        }
    }

    #[test]
    fn the_id_is_a_sha256_of_the_source_identity_and_does_not_move() {
        let id = migrated_id("host-a", "pk-1", 7, 1_700_000_000).unwrap();
        // Fixed on purpose: a changed value would break the idempotence of
        // every migration already run.
        assert_eq!(
            id.as_str(),
            migrated_id("host-a", "pk-1", 7, 1_700_000_000)
                .unwrap()
                .as_str()
        );
        assert!(id.as_str().starts_with("tk-m-"));
        assert_eq!(id.as_str().len(), "tk-m-".len() + 32);
        let mut hasher = Sha256::new();
        hasher.update(b"host-a\0pk-1\x007\x001700000000");
        let digest = hasher.finalize();
        let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        assert_eq!(id.as_str(), format!("tk-m-{}", &hex[..32]));
        assert_ne!(
            id.as_str(),
            migrated_id("host-a", "pk-1", 8, 1_700_000_000)
                .unwrap()
                .as_str()
        );
    }

    #[test]
    fn a_long_two_line_todo_gets_a_cut_title_and_the_whole_text_as_body() {
        let mut long = source();
        let first = "a".repeat(250);
        long.text = format!("{first}\n{}", "b".repeat(200));
        let task = expected_task(&long).unwrap();
        assert_eq!(task.title.chars().count(), 200);
        assert_eq!(task.body.as_deref(), Some(long.text.as_str()));
        let short = expected_task(&source()).unwrap();
        assert_eq!(short.body, None);
    }

    #[test]
    fn a_done_todo_is_a_task_closed_by_the_migration_and_your_call_is_a_hint() {
        let mut done = source();
        done.done = true;
        done.text = "Your call: ship it?".into();
        let task = expected_task(&done).unwrap();
        assert_eq!(task.status, TaskStatus::Done);
        assert_eq!(task.closed.as_ref().unwrap().by, MIGRATION_ACTOR);
        assert_eq!(task.review.as_deref(), Some(REVIEW_YOUR_CALL));
        assert_eq!(task.origin.via, Via::Migration);
        assert_eq!(task.legacy.as_ref().unwrap().todo_id, 7);
    }

    #[test]
    fn the_owner_is_the_panes_agent_else_unassigned() {
        assert!(matches!(
            expected_task(&source()).unwrap().owner,
            Owner::Agent { .. }
        ));
        let mut plain = source();
        plain.agent_name = None;
        assert_eq!(expected_task(&plain).unwrap().owner, Owner::Unassigned);
    }

    #[test]
    fn a_task_made_from_a_todo_matches_it_and_a_changed_field_is_named() {
        let mut linked = source();
        linked.link = Some(LinkSource {
            pane_key: None,
            label: "infra".into(),
        });
        let task = expected_task(&linked).unwrap();
        assert!(mismatches(&linked, &task).is_empty());

        let mut changed = task.clone();
        changed.title = "fix the other test".into();
        changed.priority = Priority::Low;
        changed.status = TaskStatus::Done;
        changed.related_pane = None;
        assert_eq!(
            mismatches(&linked, &changed),
            ["title", "done", "priority", "related_pane"]
        );
    }
}
