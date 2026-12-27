use std::time::{Duration, Instant};

use crate::api::schema::{
    AgentPromptParams, AgentReadParams, AgentRenameParams, AgentSendKeysParams, AgentStartParams,
    AgentTarget, AgentWaitParams, ErrorBody, ErrorResponse, Method, PaneProcessInfoParams,
    PaneTarget, Request,
};
use crate::build_info::named_eprintln;

const AGENT_START_POLL_INTERVAL: Duration = Duration::from_millis(100);
const PANE_SHELL_READINESS_RETRY_TIMEOUT: Duration = Duration::from_secs(2);

pub(crate) mod bindings;
#[cfg(test)]
mod bindings_tests;

pub(crate) fn command() -> clap::Command {
    bindings::command()
}

pub(super) fn run_agent_command(args: &[String]) -> std::io::Result<i32> {
    use super::projection::ParseError;
    use bindings::Operation;

    if args.first().is_some_and(|arg| arg == "message") {
        return super::agent_message::agent_message(&args[1..]);
    }
    // `explain` and `wait` historically treat a bare `help` operand after the target as help.
    let help_args;
    let args = match args.first().map(String::as_str) {
        Some(leaf @ ("explain" | "wait")) => {
            let operands = super::projection::operands(&command(), args);
            let skip = usize::from(leaf == "wait");
            if operands.iter().skip(skip).any(|operand| *operand == "help") {
                help_args = [leaf.to_owned(), "--help".to_owned()];
                &help_args[..]
            } else {
                args
            }
        }
        _ => args,
    };
    let operation = match super::projection::parse(
        command().bin_name("herdr agent"),
        args,
        bindings::from_matches,
    ) {
        Ok(operation) => operation,
        Err(ParseError::Clap(error)) => return super::print_clap_error(&error),
        Err(ParseError::Usage(message)) => {
            eprintln!("{message}");
            return Ok(2);
        }
        Err(ParseError::Io(error)) => return Err(error),
    };
    match operation {
        Operation::List(params) => agent_list(params),
        Operation::Pin(params) => agent_pin(params, true),
        Operation::Unpin(params) => agent_pin(params, false),
        Operation::Get(params) => agent_get(params),
        Operation::Focus(params) => agent_focus(params),
        Operation::Read(params) => agent_read(params),
        Operation::ReadAtBottom(params) => {
            if let Some(code) = scroll_agent_to_bottom(&params.target)? {
                return Ok(code);
            }
            agent_read(params)
        }
        Operation::SendKeys(params) => agent_send_keys(params),
        Operation::Rename(params) => agent_rename(params),
        Operation::Wait(params) => agent_wait(params),
        Operation::Prompt(params) => agent_prompt(params),
        Operation::Start(params) => agent_start(params),
        Operation::Attach(params) => agent_attach(params),
        Operation::Explain(params) => agent_explain(params),
    }
}

fn agent_explain(params: bindings::Explain) -> std::io::Result<i32> {
    let bindings::Explain {
        file,
        agent,
        json,
        verbose,
        target,
    } = params;

    let explain = if let Some(path) = file {
        if target.is_some() {
            named_eprintln!("usage: herdr agent explain --file PATH --agent LABEL [--json]");
            return Ok(2);
        }
        let Some(agent_label) = agent else {
            named_eprintln!("herdr agent explain --file requires --agent LABEL");
            return Ok(2);
        };
        let content = match std::fs::read_to_string(&path) {
            Ok(content) => content,
            Err(err) => {
                let response = ErrorResponse {
                    id: "cli:agent:explain".into(),
                    error: ErrorBody {
                        code: "agent_explain_file_read_failed".into(),
                        message: format!("failed to read agent explain file {path}: {err}"),
                    },
                };
                super::eprint_json(&response);
                return Ok(1);
            }
        };
        crate::detect::manifest::explain_to_json_value(&crate::detect::manifest::explain_for_label(
            &agent_label,
            &content,
        ))
    } else {
        let Some(target) = target else {
            named_eprintln!("usage: herdr agent explain <target> [--json]");
            named_eprintln!("usage: herdr agent explain --file PATH --agent LABEL [--json]");
            return Ok(2);
        };
        if agent.is_some() {
            eprintln!("--agent is only valid with --file");
            return Ok(2);
        }

        let response = super::send_request(&Request {
            id: "cli:agent:explain".into(),
            method: Method::AgentExplain(AgentTarget {
                target: target.to_owned(),
            }),
        })?;
        if response.get("error").is_some() {
            super::eprint_json(&response);
            return Ok(1);
        }
        response["result"]["explain"].clone()
    };

    if json {
        super::print_json(&explain);
    } else {
        print_agent_explain_text(&explain, verbose);
    }
    Ok(0)
}

fn print_agent_explain_text(explain: &serde_json::Value, verbose: bool) {
    print!("{}", agent_explain_text(explain, verbose));
}

/// The text form of an explain. Far strings go through `target::shown`, so
/// a remote target's agent, rule and reason text cannot carry terminal
/// controls to this terminal. Debug-formatted fields (`{:?}`) are escaped
/// by Rust already.
fn agent_explain_text(explain: &serde_json::Value, verbose: bool) -> String {
    use super::target::shown;
    use std::fmt::Write as _;
    let mut out = String::new();
    let _ = writeln!(
        out,
        "agent: {}",
        shown(explain["agent"].as_str().unwrap_or("unknown"))
    );
    let _ = writeln!(
        out,
        "state: {}",
        shown(explain["state"].as_str().unwrap_or("unknown"))
    );
    let _ = writeln!(
        out,
        "manifest: {} {}",
        shown(explain["manifest_source"].as_str().unwrap_or("none")),
        shown(explain["manifest_version"].as_str().unwrap_or("unknown"))
    );
    if let Some(rule) = explain["matched_rule"].as_object() {
        let rule_id = rule
            .get("id")
            .and_then(|value| value.as_str())
            .unwrap_or("-");
        let rule_id_shown = shown(rule_id);
        let _ = writeln!(
            out,
            "rule: {} (region={} priority={})",
            rule_id_shown,
            shown(
                rule.get("region")
                    .and_then(|value| value.as_str())
                    .unwrap_or("-")
            ),
            rule.get("priority")
                .and_then(|value| value.as_i64())
                .unwrap_or(0),
        );
        if let Some(preview) = matched_rule_region_preview(explain, rule_id) {
            let _ = writeln!(out, "evidence: {preview:?}");
        }
    } else {
        let _ = writeln!(out, "rule: none");
    }
    if let Some(reason) = explain["fallback_reason"].as_str() {
        let _ = writeln!(out, "fallback_reason: {}", shown(reason));
    }
    if let Some(reason) = explain["screen_detection_skip_reason"].as_str() {
        let _ = writeln!(out, "screen_detection_skip_reason: {}", shown(reason));
    }
    if let Some(reason) = explain["blocked_reason"].as_str() {
        let _ = writeln!(out, "blocked_reason: {}", shown(reason));
    }
    if let Some(reason) = explain["skipped_update_reason"].as_str() {
        let _ = writeln!(out, "skipped_update_reason: {}", shown(reason));
    }
    if let Some(warning) = explain["warning"].as_str() {
        let _ = writeln!(out, "warning: {}", shown(warning));
    }

    if !verbose {
        return out;
    }

    let _ = writeln!(
        out,
        "visible: idle={} blocker={} working={}",
        explain["visible_idle"].as_bool().unwrap_or(false),
        explain["visible_blocker"].as_bool().unwrap_or(false),
        explain["visible_working"].as_bool().unwrap_or(false)
    );
    let _ = writeln!(
        out,
        "cached_remote_version: {}",
        shown(explain["cached_remote_version"].as_str().unwrap_or("none"))
    );
    let _ = writeln!(
        out,
        "local_override_shadowing_remote: {}",
        explain["local_override_shadowing_remote"]
            .as_bool()
            .unwrap_or(false)
    );
    if let Some(status) = explain["remote_update_status"].as_str() {
        let _ = writeln!(out, "remote_update_status: {}", shown(status));
    }
    if let Some(error) = explain["remote_update_error"].as_str() {
        let _ = writeln!(out, "remote_update_error: {}", shown(error));
    }
    if let Some(evaluated_rules) = explain["evaluated_rules"]
        .as_array()
        .filter(|rules| !rules.is_empty())
    {
        let _ = writeln!(out, "evaluated_rules:");
        for rule in evaluated_rules {
            let _ = writeln!(
                out,
                "  {} {} priority={} region={} state={}",
                if rule["matched"].as_bool().unwrap_or(false) {
                    "✓"
                } else {
                    "✗"
                },
                shown(rule["id"].as_str().unwrap_or("-")),
                rule["priority"].as_i64().unwrap_or(0),
                shown(rule["region"].as_str().unwrap_or("-")),
                shown(rule["state"].as_str().unwrap_or("unknown"))
            );
            let evidence = &rule["evidence"];
            let _ = writeln!(
                out,
                "    matchers: contains={:?} regex={:?} line_regex={:?} all={} any={} not={}",
                evidence["contains"],
                evidence["regex"],
                evidence["line_regex"],
                evidence["all_count"].as_u64().unwrap_or(0),
                evidence["any_count"].as_u64().unwrap_or(0),
                evidence["not_count"].as_u64().unwrap_or(0)
            );
            let _ = writeln!(
                out,
                "    region: bytes={} preview={:?}",
                evidence["region_bytes"].as_u64().unwrap_or(0),
                evidence["region_preview"].as_str().unwrap_or("")
            );
        }
    }
    out
}

fn matched_rule_region_preview<'a>(
    explain: &'a serde_json::Value,
    rule_id: &str,
) -> Option<&'a str> {
    explain["evaluated_rules"]
        .as_array()?
        .iter()
        .find(|rule| rule["id"].as_str() == Some(rule_id))?["evidence"]["region_preview"]
        .as_str()
        .filter(|preview| !preview.is_empty())
}

fn agent_start(params: AgentStartParams) -> std::io::Result<i32> {
    let AgentStartParams {
        name,
        kind,
        pane_id,
        args: agent_args,
        timeout_ms,
    } = params;
    let Some(expected_kind) = crate::detect::parse_agent_label(&kind) else {
        eprintln!("unsupported interactive agent kind: {kind}");
        return Ok(2);
    };
    let expected_kind = crate::detect::agent_label(expected_kind).to_string();
    let timeout = Duration::from_millis(timeout_ms.unwrap_or(30_000));
    let retryable_timeout = timeout > crate::app::AGENT_START_SETTLE_DELAY
        && timeout <= crate::app::MAX_AGENT_START_TIMEOUT;
    let pinned_terminal_id = pane_terminal_id(&pane_id)?;
    let mut retry_deadline = None;
    let mut previous_busy_response = None;
    let (mut response, start_sent_at) = loop {
        if let Some(previous_busy_response) = previous_busy_response.as_ref() {
            let retry_expired = retry_deadline.is_some_and(|deadline| Instant::now() >= deadline);
            if retry_expired
                || pane_terminal_id(&pane_id)? != pinned_terminal_id
                || !pane_shell_is_initializing(&pane_id)?
            {
                return super::print_response(previous_busy_response);
            }
        }

        let sent_at = Instant::now();
        let response = super::send_request(&Request {
            id: "cli:agent:start".into(),
            method: Method::AgentStart(AgentStartParams {
                name: name.clone(),
                kind: kind.clone(),
                pane_id: pane_id.clone(),
                args: agent_args.clone(),
                timeout_ms,
            }),
        })?;
        if response.get("error").is_none() {
            break (response, sent_at);
        }
        if response["error"]["code"].as_str() != Some("agent_pane_busy")
            || !retryable_timeout
            || pinned_terminal_id.is_none()
            || pane_terminal_id(&pane_id)? != pinned_terminal_id
            || !pane_shell_is_initializing(&pane_id)?
        {
            return super::print_response(&response);
        }

        let deadline = *retry_deadline
            .get_or_insert_with(|| Instant::now() + PANE_SHELL_READINESS_RETRY_TIMEOUT);
        previous_busy_response = Some(response);
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            if let Some(previous_busy_response) = previous_busy_response.as_ref() {
                return super::print_response(previous_busy_response);
            }
        }
        std::thread::sleep(AGENT_START_POLL_INTERVAL.min(remaining));
    };

    let Some(expected_terminal_id) = response["result"]["agent"]["terminal_id"].as_str() else {
        return super::print_response(&cli_agent_error(
            "cli:agent:start",
            "agent_start_failed",
            "agent start response did not include terminal_id",
        ));
    };
    if pinned_terminal_id
        .as_deref()
        .is_some_and(|pinned| pinned != expected_terminal_id)
    {
        return super::print_response(&agent_name_lost_error("cli:agent:start", &name));
    }
    let waited = wait_for_named_agent(
        &name,
        &pane_id,
        timeout,
        start_sent_at.checked_add(timeout),
        &expected_kind,
        expected_terminal_id,
    );
    match waited {
        Ok(Ok(agent)) => {
            response["result"]["agent"] = agent;
            super::print_response(&response)
        }
        Ok(Err(error)) => super::print_response(&error),
        Err(err) => {
            print_agent_transport_error(err, "cli:agent:start", "agent_start_transport_failed")
        }
    }
}

fn agent_list(params: crate::api::schema::AgentListParams) -> std::io::Result<i32> {
    super::print_response(&super::send_request(&Request {
        id: "cli:agent:list".into(),
        method: Method::AgentList(params),
    })?)
}

fn agent_pin(params: AgentTarget, pin: bool) -> std::io::Result<i32> {
    super::print_response(&super::send_request(&Request {
        id: if pin {
            "cli:agent:pin"
        } else {
            "cli:agent:unpin"
        }
        .into(),
        method: if pin {
            Method::AgentPin(params)
        } else {
            Method::AgentUnpin(params)
        },
    })?)
}

fn agent_get(params: AgentTarget) -> std::io::Result<i32> {
    super::print_response(&super::send_request(&Request {
        id: "cli:agent:get".into(),
        method: Method::AgentGet(params),
    })?)
}

fn agent_focus(params: AgentTarget) -> std::io::Result<i32> {
    super::print_response(&super::send_request(&Request {
        id: "cli:agent:focus".into(),
        method: Method::AgentFocus(params),
    })?)
}

fn agent_attach(params: bindings::Attach) -> std::io::Result<i32> {
    let bindings::Attach { target, takeover } = params;

    let response = resolve_agent_target(&target, "cli:agent:attach:resolve")?;
    if response.get("error").is_some() {
        super::eprint_json(&response);
        return Ok(1);
    }
    let Some(terminal_id) = response["result"]["agent"]["terminal_id"].as_str() else {
        eprintln!("agent attach failed: response did not include terminal_id");
        return Ok(1);
    };
    crate::client::run_terminal_attach(terminal_id.to_owned(), takeover)?;
    Ok(0)
}

fn agent_wait(params: AgentWaitParams) -> std::io::Result<i32> {
    super::print_response(&super::send_request(&Request {
        id: "cli:agent:wait".into(),
        method: Method::AgentWait(params),
    })?)
}

fn wait_for_named_agent(
    name: &str,
    fallback_pane_id: &str,
    timeout: Duration,
    server_deadline: Option<Instant>,
    expected_kind: &str,
    expected_terminal_id: &str,
) -> std::io::Result<Result<serde_json::Value, serde_json::Value>> {
    let deadline = Instant::now().checked_add(timeout);
    let mut first_poll = true;
    loop {
        if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
            // Let the server reconcile its matching startup deadline before
            // returning so the pending name is immediately reusable.
            let _ = resolve_agent_target_unchecked(name, "cli:agent:start:timeout");
            return Ok(Err(agent_wait_timeout()));
        }
        let poll_id = "cli:agent:start";
        let mut response = if first_poll {
            first_poll = false;
            resolve_agent_target(name, poll_id)?
        } else {
            resolve_agent_target_unchecked(name, poll_id)?
        };
        if response.get("error").is_some() {
            response = resolve_agent_target_unchecked(fallback_pane_id, poll_id)?;
            if response.get("error").is_some() {
                std::thread::sleep(AGENT_START_POLL_INTERVAL);
                continue;
            }
        }
        let agent = &response["result"]["agent"];
        let outcome = if agent["terminal_id"].as_str() != Some(expected_terminal_id) {
            Some(Err(agent_name_lost_error("cli:agent:start", name)))
        } else if let Some(actual) = agent["agent"]
            .as_str()
            .filter(|actual| *actual != expected_kind)
        {
            Some(Err(cli_agent_error(
                "cli:agent:start",
                "agent_kind_mismatch",
                format!("expected {expected_kind}, detected {actual}"),
            )))
        } else if agent["name"].as_str() != Some(name) {
            if server_deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                Some(Err(agent_wait_timeout()))
            } else {
                Some(Err(agent_name_lost_error("cli:agent:start", name)))
            }
        } else {
            match agent["agent_status"].as_str() {
                Some("blocked") => Some(Err(cli_agent_error(
                    "cli:agent:start",
                    "agent_not_ready",
                    format!("agent {name} is blocked during startup and is not ready for prompts"),
                ))),
                Some("unknown")
                    if expected_kind == "codex"
                        && agent["interactive_ready"].as_bool() == Some(true) =>
                {
                    Some(Ok(agent.clone()))
                }
                Some("working" | "unknown") => None,
                Some("idle" | "done") if agent["interactive_ready"].as_bool() == Some(true) => {
                    Some(Ok(agent.clone()))
                }
                Some("idle" | "done") if !agent["launch_pending"].as_bool().unwrap_or(false) => {
                    Some(Err(cli_agent_error(
                        "cli:agent:start",
                        "agent_start_failed",
                        "agent process exited before becoming interactive",
                    )))
                }
                _ => None,
            }
        };
        if let Some(outcome) = outcome {
            return Ok(outcome);
        }
        std::thread::sleep(AGENT_START_POLL_INTERVAL);
    }
}

fn pane_terminal_id(pane_id: &str) -> std::io::Result<Option<String>> {
    let response = super::send_request(&Request {
        id: "cli:agent:start:pane".into(),
        method: Method::PaneGet(PaneTarget {
            pane_id: pane_id.to_owned(),
        }),
    })?;
    Ok(response["result"]["pane"]["terminal_id"]
        .as_str()
        .map(str::to_owned))
}

fn pane_shell_is_initializing(pane_id: &str) -> std::io::Result<bool> {
    let response = super::send_request(&Request {
        id: "cli:agent:start:process_info".into(),
        method: Method::PaneProcessInfo(PaneProcessInfoParams {
            pane_id: Some(pane_id.to_owned()),
        }),
    })?;
    Ok(process_info_shows_shell_initialization(
        &response["result"]["process_info"],
    ))
}

#[cfg(unix)]
fn process_info_shows_shell_initialization(process_info: &serde_json::Value) -> bool {
    let Some(shell_pid) = process_info["shell_pid"].as_u64() else {
        return false;
    };
    if process_info["foreground_process_group_id"].as_u64() != Some(shell_pid) {
        return false;
    }
    process_info["foreground_processes"]
        .as_array()
        .is_some_and(|processes| {
            processes.iter().any(|process| {
                process["pid"].as_u64() == Some(shell_pid)
                    && (process["name"]
                        .as_str()
                        .is_some_and(crate::platform::is_pane_shell_process_name)
                        || process["argv"]
                            .as_array()
                            .and_then(|argv| argv.first())
                            .and_then(serde_json::Value::as_str)
                            .is_some_and(crate::platform::is_pane_shell_process_name))
            })
        })
}

// Windows exposes no foreground process group, so shell initialization is not
// observable and a busy `agent.start` is not retried there.
#[cfg(not(unix))]
fn process_info_shows_shell_initialization(_process_info: &serde_json::Value) -> bool {
    false
}

fn agent_name_lost_error(request_id: &str, expected_name: &str) -> serde_json::Value {
    cli_agent_error(
        request_id,
        "agent_name_not_found",
        format!("named agent {expected_name} no longer owns the target terminal"),
    )
}

fn print_agent_transport_error(
    err: std::io::Error,
    request_id: &str,
    code: &str,
) -> std::io::Result<i32> {
    if super::protocol_mismatch_was_reported(&err) {
        return Ok(1);
    }
    // A dead-server marker reaches here from `send_request` in the agent
    // startup path; surface its deferred response exactly once instead of
    // printing a second, generic transport-error line.
    if let Some(response) = super::server_not_running_reported_response(&err) {
        let value = serde_json::to_value(response).map_err(std::io::Error::other)?;
        return super::print_response(&value);
    }
    super::print_response(&cli_agent_error(request_id, code, err.to_string()))
}

fn agent_wait_timeout() -> serde_json::Value {
    cli_agent_error(
        "cli:agent:start",
        "timeout",
        "timed out waiting for agent startup",
    )
}

fn cli_agent_error(id: &str, code: &str, message: impl Into<String>) -> serde_json::Value {
    serde_json::json!({
        "id": id,
        "error": { "code": code, "message": message.into() }
    })
}

fn resolve_agent_target(target: &str, request_id: &str) -> std::io::Result<serde_json::Value> {
    super::send_request(&agent_get_request(target, request_id))
}

fn resolve_agent_target_unchecked(
    target: &str,
    request_id: &str,
) -> std::io::Result<serde_json::Value> {
    super::send_request_unchecked(&agent_get_request(target, request_id))
}

fn agent_get_request(target: &str, request_id: &str) -> Request {
    Request {
        id: request_id.into(),
        method: Method::AgentGet(AgentTarget {
            target: target.to_owned(),
        }),
    }
}

fn agent_rename(params: AgentRenameParams) -> std::io::Result<i32> {
    super::print_response(&super::send_request(&Request {
        id: "cli:agent:rename".into(),
        method: Method::AgentRename(params),
    })?)
}

fn agent_prompt(params: AgentPromptParams) -> std::io::Result<i32> {
    let response = super::send_request(&Request {
        id: "cli:agent:prompt".into(),
        method: Method::AgentPrompt(params),
    })?;
    super::print_response(&response)
}

fn agent_send_keys(params: AgentSendKeysParams) -> std::io::Result<i32> {
    super::print_response(&super::send_request(&Request {
        id: "cli:agent:send-keys".into(),
        method: Method::AgentSendKeys(params),
    })?)
}

/// Scrolls until the view is at its bottom: an agent needs a moment to redraw
/// (fork issue 619). `Some` is the exit code of an error, already printed.
fn scroll_agent_to_bottom(target: &str) -> std::io::Result<Option<i32>> {
    const TRIES: usize = 20;
    for attempt in 0..TRIES {
        let response = super::send_request(&Request {
            id: "cli:agent:read:scroll-bottom".into(),
            method: Method::PaneScrollToBottom(crate::api::schema::PaneTarget {
                pane_id: target.to_owned(),
            }),
        })?;
        if response.get("error").is_some() {
            return super::print_response(&response).map(Some);
        }
        if response["result"]["was_scrolled_up"] != true {
            return Ok(None);
        }
        if attempt + 1 < TRIES {
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    eprintln!("the agent's view is still scrolled up; reading it as it is");
    Ok(None)
}

fn agent_read(params: AgentReadParams) -> std::io::Result<i32> {
    let lines = params.lines;
    let response = super::send_request(&Request {
        id: "cli:agent:read".into(),
        method: Method::AgentRead(params),
    })?;
    super::print_read_response(&response, lines)
}

#[cfg(test)]
mod fork_regression_tests {
    use super::*;

    // Fork issue 619.
    #[test]
    fn read_bottom_scrolls_until_the_view_is_down_and_then_reads() {
        let read = |capture: &crate::cli::fork_inventory_tests::Capture| {
            let args = args(&["read", "worker", "--bottom"]);
            let operation =
                crate::cli::projection::parse(command(), &args, bindings::from_matches).unwrap();
            let bindings::Operation::ReadAtBottom(params) = operation else {
                panic!("--bottom must scroll first");
            };
            let code = scroll_agent_to_bottom(&params.target).unwrap();
            if code.is_none() {
                agent_read(params).unwrap();
            }
            let methods: Vec<String> = capture
                .take()
                .iter()
                .map(|request| request["method"].as_str().unwrap().to_owned())
                .collect();
            (code, methods)
        };
        let capture = crate::cli::fork_inventory_tests::Capture::begin();
        for up in [true, false] {
            capture.queue_response(serde_json::json!({"result": {"was_scrolled_up": up}}));
        }
        let scroll = "pane.scroll_to_bottom".to_owned();
        assert_eq!(
            read(&capture),
            (
                None,
                vec![scroll.clone(), scroll.clone(), "agent.read".into()]
            )
        );
        capture.queue_response(serde_json::json!({"error": {"code": "pane_not_found"}}));
        assert_eq!(read(&capture), (Some(1), vec![scroll]));
    }

    #[test]
    fn fork_inventory_startup_deadline_reports_timeout_after_name_release() {
        let capture = crate::cli::fork_inventory_tests::Capture::begin();
        capture.respond_with(serde_json::json!({"agent": {
            "terminal_id": "terminal-1", "name": null, "agent": "claude"
        }}));
        let outcome = wait_for_named_agent(
            "reviewer",
            "w1:p2",
            Duration::from_secs(10),
            Some(Instant::now()),
            "claude",
            "terminal-1",
        )
        .unwrap()
        .unwrap_err();
        assert_eq!(outcome, agent_wait_timeout());
    }

    fn parse_agent_list_args(args: &[String]) -> Result<bool, ()> {
        let parsed = crate::cli::projection::parse(
            command(),
            &[&["list".to_owned()][..], args].concat(),
            bindings::from_matches,
        )
        .map_err(|_| ())?;
        let bindings::Operation::List(params) = parsed else {
            return Err(());
        };
        Ok(params.input_box)
    }
    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_string()).collect()
    }

    #[test]
    fn agent_list_args_accept_json_because_the_output_is_already_json() {
        assert_eq!(parse_agent_list_args(&args(&[])), Ok(false));
        assert_eq!(parse_agent_list_args(&args(&["--json"])), Ok(false));
        assert_eq!(parse_agent_list_args(&args(&["--input-box"])), Ok(true));
        assert_eq!(
            parse_agent_list_args(&args(&["--input-box", "--json"])),
            Ok(true)
        );
        assert_eq!(
            parse_agent_list_args(&args(&["--json", "--input-box"])),
            Ok(true)
        );
    }

    #[test]
    fn agent_list_args_reject_unknown_options() {
        assert!(parse_agent_list_args(&args(&["--yaml"])).is_err());
        assert!(parse_agent_list_args(&args(&["--json", "extra"])).is_err());
    }
}

#[cfg(test)]
pub(in crate::cli) mod far_output_tests {
    use super::*;

    use crate::cli::target::{as_remote, assert_escaped, FAR_CONTROLS};
    use serde_json::json;

    fn explain() -> serde_json::Value {
        json!({
            "agent": FAR_CONTROLS, "state": FAR_CONTROLS,
            "manifest_source": FAR_CONTROLS, "manifest_version": FAR_CONTROLS,
            "matched_rule": {"id": FAR_CONTROLS, "region": FAR_CONTROLS, "priority": 1},
            "fallback_reason": FAR_CONTROLS, "screen_detection_skip_reason": FAR_CONTROLS,
            "blocked_reason": FAR_CONTROLS, "skipped_update_reason": FAR_CONTROLS,
            "warning": FAR_CONTROLS, "cached_remote_version": FAR_CONTROLS,
            "remote_update_status": FAR_CONTROLS, "remote_update_error": FAR_CONTROLS,
            "evaluated_rules": [{"id": FAR_CONTROLS, "region": FAR_CONTROLS,
                "state": FAR_CONTROLS, "matched": true, "priority": 1,
                "evidence": {"region_preview": FAR_CONTROLS, "contains": [FAR_CONTROLS]}}]
        })
    }

    /// `agent explain` as printed, for the all-commands walk.
    pub(in crate::cli) fn walk_text() -> String {
        agent_explain_text(&explain(), true)
    }

    #[test]
    fn a_remote_agent_explain_prints_escaped_and_a_local_one_raw() {
        assert_escaped(&as_remote(|| agent_explain_text(&explain(), true)));
        let local = agent_explain_text(&explain(), true);
        assert!(local.contains(&format!("agent: {FAR_CONTROLS}")));
        assert!(local.contains(&format!("remote_update_error: {FAR_CONTROLS}")));
    }
}
