//! `herdr todo` as an alias of `herdr task` (fork issue 241, phase 5).
//!
//! On a server that has the task store, `todo add|done|undone|edit|rm|clear|list`
//! are carried out as `task.*` calls, and the old numbers still work: a todo's
//! number is read back through the `legacy` record of the task it became. A
//! server without the task store (an older one, or tasks off) is spoken to in
//! `todo.*`, exactly as before. The first request is the probe: only its
//! answer decides which of the two a command is.

use serde_json::Value;

use super::task::{wait_for_outcome, DEFAULT_WAIT};
use super::todo::bindings::Invocation;
use crate::api::schema::{
    Method, Request, TaskAddParams, TaskBindParams, TaskFields, TaskListParams,
    TaskMoveStatusParams, TaskPriorityInfo, TaskUpdateParams, TodoAddParams, TodoClearParams,
    TodoListParams,
};
use crate::build_info::named_eprintln;
use crate::terminal::todo::TodoPriority;

const TITLE_CHARS: usize = 200;

/// What the old CLI could not tell a user: the verb is now a task verb.
const NOTE: &str = "note: herdr todo is an alias of herdr task; todos are now tasks";

fn unavailable(response: &Value) -> bool {
    matches!(
        response["error"]["code"].as_str(),
        Some("unknown_method" | "tasks_disabled")
    )
}

fn call(verb: &str, method: Method) -> std::io::Result<Value> {
    super::send_request(&Request {
        id: format!("cli:todo:{verb}"),
        method,
    })
}

fn priority(priority: Option<TodoPriority>) -> Option<TaskPriorityInfo> {
    priority.map(|priority| match priority {
        TodoPriority::Low => TaskPriorityInfo::Low,
        TodoPriority::Normal => TaskPriorityInfo::Normal,
        TodoPriority::High => TaskPriorityInfo::High,
    })
}

/// The title of a task made from todo text: its first line, cut at 200.
pub(super) fn title_of(text: &str) -> String {
    text.lines()
        .next()
        .unwrap_or_default()
        .chars()
        .take(TITLE_CHARS)
        .collect()
}

/// The whole text, when the title is not all of it.
fn body_of(text: &str) -> Option<String> {
    (text != title_of(text)).then(|| text.to_owned())
}

/// The task a todo number names on a pane: through the `legacy` record.
pub(super) fn resolve_legacy(tasks: &[Value], todo_id: u64) -> Option<&Value> {
    tasks.iter().find(|task| {
        let legacy = &task["legacy"];
        legacy["todo_id"].as_u64() == Some(todo_id)
            && task["pane"]["pane_key"]
                .as_str()
                .is_none_or(|key| legacy["pane_key"].as_str() == Some(key))
    })
}

/// The task method an old todo write is carried out as, once the task is
/// known. `rm` drops the task; `done` and `undone` move its status.
pub(super) fn status_method(method: &Method, key: &str, by: Option<String>) -> Option<Method> {
    let params = |reason: &str| TaskMoveStatusParams {
        key: key.to_owned(),
        expected_rev: None,
        by,
        reason: Some(reason.to_owned()),
    };
    match method {
        Method::TodoRemove(_) => Some(Method::TaskDrop(params("todo rm"))),
        Method::TodoUpdate(update) => match update.done {
            Some(true) => Some(Method::TaskDone(params("todo done"))),
            Some(false) => Some(Method::TaskReopen(params("todo undone"))),
            None => None,
        },
        _ => None,
    }
}

fn who() -> Option<String> {
    std::env::var("HERDR_AGENT_NAME")
        .ok()
        .filter(|name| !name.trim().is_empty())
}

/// Carry the todo command out as task calls. `None` means the server has no
/// task store (or the todo is not a task yet): do it the old way.
pub(super) fn run(invocation: &Invocation) -> std::io::Result<Option<i32>> {
    let json = invocation.json;
    match &invocation.request.method {
        Method::TodoAdd(params) => add(params, json),
        Method::TodoList(params) => list(params, json),
        Method::TodoUpdate(params) => {
            change(&invocation.request.method, &params.pane_id, params.id, json)
        }
        Method::TodoRemove(params) => {
            change(&invocation.request.method, &params.pane_id, params.id, json)
        }
        Method::TodoClear(params) => clear(params, json),
        _ => Ok(None),
    }
}

/// The write's outcome, waited for as `herdr task` does.
fn settle(response: &Value) -> std::io::Result<Option<Value>> {
    match response["result"]["write_id"].as_str() {
        Some(write_id) => wait_for_outcome(write_id, DEFAULT_WAIT),
        None => Ok(None),
    }
}

fn finish(response: &Value, outcome: Option<&Value>, json: bool) -> std::io::Result<i32> {
    let applied = outcome.is_none_or(|outcome| outcome["status"].as_str() == Some("applied"));
    if json {
        super::print_response(response)?;
    }
    if !applied {
        named_eprintln!(
            "the store did not take the write: {}",
            outcome.map(|o| o.to_string()).unwrap_or_default()
        );
        return Ok(1);
    }
    Ok(0)
}

fn add(params: &TodoAddParams, json: bool) -> std::io::Result<Option<i32>> {
    let response = call(
        "add",
        Method::TaskAdd(TaskAddParams {
            title: title_of(&params.text),
            body: body_of(&params.text),
            priority: priority(params.priority),
            pane_id: Some(params.pane_id.clone()),
            by: who(),
            via: Some("cli".into()),
            ..TaskAddParams::default()
        }),
    )?;
    if unavailable(&response) {
        return Ok(None);
    }
    named_eprintln!("{NOTE}");
    if response.get("error").is_some() {
        return super::print_response(&response).map(Some);
    }
    let mut outcome = settle(&response)?;
    let key = response["result"]["task"]["key"].as_str().unwrap_or("");
    let rev = outcome.as_ref().and_then(|outcome| outcome["rev"].as_u64());
    if params.link_pane_id.is_some() && rev.is_none() {
        named_eprintln!(
            "the link is not set yet: the store has not taken the task; run herdr task bind {key} --related --pane <link>"
        );
    }
    if let (Some(link), Some(rev)) = (params.link_pane_id.as_deref(), rev) {
        let bound = call(
            "add",
            Method::TaskBind(TaskBindParams {
                key: key.to_owned(),
                expected_rev: rev,
                pane_id: Some(link.to_owned()),
                clear: false,
                related: true,
            }),
        )?;
        if bound.get("error").is_some() {
            return super::print_response(&bound).map(Some);
        }
        outcome = settle(&bound)?;
    }
    if !json {
        println!(
            "added todo {} on {}: {}",
            super::target::shown(key),
            super::target::shown(&params.pane_id),
            super::target::shown(&title_of(&params.text))
        );
    }
    finish(&response, outcome.as_ref(), json).map(Some)
}

/// `todo update|rm` on a todo number.
fn change(
    method: &Method,
    pane_id: &str,
    todo_id: u64,
    json: bool,
) -> std::io::Result<Option<i32>> {
    let listed = call(
        "list",
        Method::TaskList(TaskListParams {
            pane_id: Some(pane_id.to_owned()),
            owner: None,
            include_closed: true,
        }),
    )?;
    if unavailable(&listed) {
        return Ok(None);
    }
    let tasks = listed["result"]["tasks"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let Some(task) = resolve_legacy(&tasks, todo_id) else {
        // Not migrated: it is still a todo, and the old store answers.
        return Ok(None);
    };
    named_eprintln!("{NOTE}");
    let key = task["key"].as_str().unwrap_or("").to_owned();
    let mut rev = task["rev"].as_u64().unwrap_or(0);
    let mut last = Value::Null;
    let mut outcome = None;
    if let Method::TodoUpdate(update) = method {
        let fields = TaskFields {
            title: update.text.as_deref().map(title_of),
            body: update
                .text
                .as_deref()
                .map(|text| body_of(text).unwrap_or_default()),
            priority: priority(update.priority),
            ..TaskFields::default()
        };
        if fields != TaskFields::default() {
            last = call(
                "edit",
                Method::TaskUpdate(TaskUpdateParams {
                    key: key.clone(),
                    expected_rev: rev,
                    fields,
                }),
            )?;
            if last.get("error").is_some() {
                return super::print_response(&last).map(Some);
            }
            outcome = settle(&last)?;
            rev = outcome
                .as_ref()
                .and_then(|o| o["rev"].as_u64())
                .unwrap_or(rev);
        }
        if update.clear_link || update.link_pane_id.is_some() {
            last = call(
                "edit",
                Method::TaskBind(TaskBindParams {
                    key: key.clone(),
                    expected_rev: rev,
                    pane_id: update.link_pane_id.clone().filter(|_| !update.clear_link),
                    clear: update.clear_link,
                    related: true,
                }),
            )?;
            if last.get("error").is_some() {
                return super::print_response(&last).map(Some);
            }
            outcome = settle(&last)?;
        }
    }
    if let Some(step) = status_method(method, &key, who()) {
        last = call("status", step)?;
        if last.get("error").is_some() {
            return super::print_response(&last).map(Some);
        }
        outcome = settle(&last)?;
    }
    if !json {
        let verb = match method {
            Method::TodoRemove(_) => "removed",
            Method::TodoUpdate(update) => match update.done {
                Some(true) => "completed",
                Some(false) => "reopened",
                None => "updated",
            },
            _ => "updated",
        };
        println!("{verb} todo {todo_id} ({})", super::target::shown(&key));
    }
    finish(&last, outcome.as_ref(), json).map(Some)
}

/// `todo clear`: every open task of the pane is dropped. Done tasks stay as
/// the record they are; `--done-only` has nothing left to remove.
fn clear(params: &TodoClearParams, json: bool) -> std::io::Result<Option<i32>> {
    let listed = call(
        "list",
        Method::TaskList(TaskListParams {
            pane_id: Some(params.pane_id.clone()),
            owner: None,
            include_closed: false,
        }),
    )?;
    if unavailable(&listed) {
        return Ok(None);
    }
    named_eprintln!("{NOTE}");
    if listed.get("error").is_some() {
        return super::print_response(&listed).map(Some);
    }
    let tasks = listed["result"]["tasks"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let mut dropped = 0;
    let mut code = 0;
    if !params.done_only {
        for task in &tasks {
            let response = call(
                "clear",
                Method::TaskDrop(TaskMoveStatusParams {
                    key: task["key"].as_str().unwrap_or("").to_owned(),
                    expected_rev: None,
                    by: who(),
                    reason: Some("todo clear".into()),
                }),
            )?;
            if response.get("error").is_some() {
                code = super::print_response(&response)?;
                continue;
            }
            let outcome = settle(&response)?;
            if outcome
                .as_ref()
                .is_none_or(|o| o["status"].as_str() == Some("applied"))
            {
                dropped += 1;
            } else {
                code = 1;
            }
        }
    }
    if json {
        println!(
            "{}",
            serde_json::json!({"result": {"type": "todo_cleared", "removed": dropped}})
        );
    } else {
        println!(
            "cleared {dropped} todo{} on {}",
            if dropped == 1 { "" } else { "s" },
            super::target::shown(&params.pane_id)
        );
    }
    Ok(Some(code))
}

/// One line per task, in the todo list's shape: `*` marks an open one, the
/// number is the old todo number while the task has one, else its key.
pub(super) fn task_as_todo_line(task: &Value, show_pane: bool) -> String {
    use super::target::shown;
    let done = matches!(task["status"].as_str(), Some("done" | "dropped"));
    let marker = if done { " " } else { "*" };
    let number = task["legacy"]["todo_id"]
        .as_u64()
        .map(|id| id.to_string())
        .unwrap_or_else(|| task["key"].as_str().unwrap_or("").to_owned());
    let mut line = String::from(marker);
    if show_pane {
        let pane = task["pane"]["pane_id"].as_str().unwrap_or("-");
        line.push_str(&format!(" {:<12}", shown(pane)));
    }
    line.push_str(&format!(
        " {:>4}  {:<6}  {}",
        shown(&number),
        shown(task["priority"].as_str().unwrap_or("normal")),
        shown(task["title"].as_str().unwrap_or(""))
    ));
    if let Some(label) = task["related_pane"]["label"].as_str() {
        line.push_str(&format!(" → {}", shown(label)));
        if task["related_pane"]["pane_id"].as_str().is_none() {
            line.push_str(" (gone)");
        }
    }
    line
}

fn list(params: &TodoListParams, json: bool) -> std::io::Result<Option<i32>> {
    let listed = call(
        "list",
        Method::TaskList(TaskListParams {
            pane_id: params.pane_id.clone(),
            owner: None,
            include_closed: true,
        }),
    )?;
    if unavailable(&listed) {
        return Ok(None);
    }
    if json || listed.get("error").is_some() {
        return super::print_response(&listed).map(Some);
    }
    let tasks = listed["result"]["tasks"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    // A todo that has not been migrated yet is still shown, from the old store.
    let old = call("list", Method::TodoList(params.clone()))?;
    let left_over: Vec<Value> = old["result"]["todos"]
        .as_array()
        .map(|todos| {
            todos
                .iter()
                .filter(|todo| {
                    !tasks.iter().any(|task| {
                        task["legacy"]["todo_id"] == todo["id"]
                            && task["pane"]["pane_id"] == todo["pane_id"]
                    })
                })
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    let shown_tasks = tasks
        .iter()
        .filter(|task| task["status"] != "dropped")
        .count();
    if shown_tasks == 0 && left_over.is_empty() {
        println!("no todos");
        return Ok(Some(0));
    }
    let show_pane = params.pane_id.is_none();
    for task in tasks.iter().filter(|task| task["status"] != "dropped") {
        println!("{}", task_as_todo_line(task, show_pane));
    }
    for todo in &left_over {
        println!("{}", super::todo::format_todo_line(todo, show_pane));
    }
    Ok(Some(0))
}

/// A task key as a todo argument names the task directly (`todo done task.host-a.tk-1`).
/// The same call as `herdr task`, with the verbs renamed.
pub(super) fn task_args(args: &[String]) -> Option<Vec<String>> {
    let (verb, rest) = args.split_first()?;
    let (target, rest) = rest.split_first()?;
    if !target.starts_with("task.") {
        return None;
    }
    let mut out = vec![match verb.as_str() {
        "done" => "done",
        "undone" => "reopen",
        "rm" => "drop",
        "edit" => "update",
        _ => return None,
    }
    .to_owned()];
    out.push(target.clone());
    if verb == "edit" {
        // `todo edit <key> <text>` sets the title.
        let (text, rest) = rest.split_first()?;
        if !text.starts_with('-') {
            out.extend(["--title".to_owned(), text.clone()]);
            out.extend(rest.iter().cloned());
            return Some(out);
        }
    }
    out.extend(rest.iter().cloned());
    Some(out)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::api::schema::{TodoRemoveParams, TodoUpdateParams};
    use crate::cli::fork_inventory_tests::Capture;

    fn args(words: &[&str]) -> Vec<String> {
        words.iter().map(|word| (*word).to_owned()).collect()
    }

    fn migrated(todo_id: u64, key: &str) -> Value {
        json!({"key": key, "rev": 3, "status": "open", "title": "t", "priority": "normal",
            "pane": {"pane_key": "pk-1", "pane_id": "w1:p1"},
            "legacy": {"todo_id": todo_id, "pane_key": "pk-1", "host": "host-a", "created_at_unix": 1}})
    }

    #[test]
    fn a_todo_number_is_found_through_the_legacy_record() {
        let tasks = vec![
            migrated(2, "task.host-a.tk-m-a"),
            migrated(3, "task.host-a.tk-m-b"),
        ];
        assert_eq!(
            resolve_legacy(&tasks, 3).unwrap()["key"],
            "task.host-a.tk-m-b"
        );
        assert!(resolve_legacy(&tasks, 9).is_none());
    }

    #[test]
    fn todo_alias_maps_rm_to_dropped() {
        let remove = Method::TodoRemove(TodoRemoveParams {
            pane_id: "w1:p1".into(),
            id: 3,
        });
        let Some(Method::TaskDrop(params)) = status_method(&remove, "task.host-a.tk-m-b", None)
        else {
            panic!("rm is a drop");
        };
        assert_eq!(params.key, "task.host-a.tk-m-b");
        let undone = Method::TodoUpdate(TodoUpdateParams {
            pane_id: "w1:p1".into(),
            id: 3,
            done: Some(false),
            ..TodoUpdateParams::default()
        });
        assert!(matches!(
            status_method(&undone, "k", None),
            Some(Method::TaskReopen(_))
        ));
    }

    #[test]
    fn rm_of_a_migrated_todo_sends_task_list_then_task_drop() {
        let capture = Capture::begin();
        capture.queue_response(json!({"id": "x", "result": {"type": "task_list",
            "tasks": [migrated(3, "task.host-a.tk-m-b")]}}));
        let invocation = Invocation {
            request: Request {
                id: "x".into(),
                method: Method::TodoRemove(TodoRemoveParams {
                    pane_id: "w1:p1".into(),
                    id: 3,
                }),
            },
            json: false,
        };
        assert_eq!(run(&invocation).unwrap(), Some(0));
        let sent = capture.take();
        assert_eq!(sent[0]["method"], "task.list");
        assert_eq!(sent[1]["method"], "task.drop");
        assert_eq!(sent[1]["params"]["key"], "task.host-a.tk-m-b");
    }

    #[test]
    fn a_server_without_tasks_is_spoken_to_in_todo_methods() {
        let capture = Capture::begin();
        capture.queue_response(
            json!({"id": "x", "error": {"code": "unknown_method", "message": "no"}}),
        );
        let invocation = Invocation {
            request: Request {
                id: "x".into(),
                method: Method::TodoAdd(TodoAddParams {
                    pane_id: "w1:p1".into(),
                    text: "x".into(),
                    priority: None,
                    link_pane_id: None,
                }),
            },
            json: false,
        };
        assert_eq!(run(&invocation).unwrap(), None);
    }

    #[test]
    fn a_task_key_in_place_of_a_number_goes_to_the_task_command() {
        assert_eq!(
            task_args(&args(&["rm", "task.host-a.tk-1"])).unwrap(),
            args(&["drop", "task.host-a.tk-1"])
        );
        assert_eq!(
            task_args(&args(&["edit", "task.host-a.tk-1", "new words"])).unwrap(),
            args(&["update", "task.host-a.tk-1", "--title", "new words"])
        );
        assert!(task_args(&args(&["rm", "3"])).is_none());
    }
}
