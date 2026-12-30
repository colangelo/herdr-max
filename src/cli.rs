use crate::build_info::{named_eprintln, named_println};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::api::client::{ApiClient, ApiClientError};
use crate::api::schema::{Method, Request};

macro_rules! print {
    ($($arg:tt)*) => {{
        crate::platform::begin_cli_output();
        std::print!($($arg)*);
    }};
}

/// The CLI's `println!`: output to stdout puts SIGPIPE back to its default first, so a
/// closed stdout ends the command quietly instead of a panic. `named_println!` is built on it.
macro_rules! cli_println {
    ($($arg:tt)*) => {{
        $crate::platform::begin_cli_output();
        ::std::println!($($arg)*);
    }};
}
pub(crate) use cli_println;

macro_rules! println {
    ($($arg:tt)*) => {
        cli_println!($($arg)*)
    };
}

pub(crate) mod agent;
mod agent_message;
mod api;
mod client;
mod client_bindings;
mod completion;
pub(crate) mod fork_help;
mod integration;
mod machine;
pub(crate) use machine::{interactive_arguments, open_add_machine_tab};
pub(crate) mod notification;
pub(crate) mod pane;
pub(crate) mod plugin;
mod popup;
pub(crate) mod projection;
mod protocol_guard;
mod server;
mod server_not_running;
mod spec;
mod status;
pub(crate) mod tab;
mod target;
mod task;
mod title;
mod todo;
mod todo_alias;
mod workspace;
pub(crate) mod workspace_bindings;
pub(crate) mod worktree;

#[cfg(test)]
mod fork_help_tests;
#[cfg(test)]
mod fork_inventory_tests;

const TERMINAL_SESSION_OBSERVE_USAGE: &str =
    "usage: herdr terminal session observe <target> [--cols N] [--rows N]";
const TERMINAL_SESSION_CONTROL_USAGE: &str =
    "usage: herdr terminal session control <target> [--takeover] [--cols N] [--rows N]";
pub(crate) const AGENT_HELP_FOOTER: &str = concat!(
    "Are you an AI? Use these resources ONLY IF your task specifically asks you to:\n",
    "  Control Herdr panes, agents, or workspaces:\n",
    "    SKIP if a Herdr skill is already in your context. Otherwise run: herdr --skill\n",
    "  Help a human understand or set up Herdr, or debug a problem with it:\n",
    "    read the source and docs: https://github.com/herdrdev/herdr",
);

pub(crate) fn parse_token_assignment(raw: &str) -> Result<(String, Option<String>), String> {
    let Some((key, value)) = raw.split_once('=') else {
        return Err("token must use NAME=VALUE".into());
    };
    if key.is_empty() {
        return Err("token name must not be empty".into());
    }
    Ok((key.to_string(), Some(value.to_string())))
}

pub(crate) fn parse_env_assignment(raw: &str) -> Result<(String, String), String> {
    let Some((key, value)) = raw.split_once('=') else {
        return Err("env must use KEY=VALUE".into());
    };
    if key.is_empty() {
        return Err("env key must not be empty".into());
    }
    if key.contains('\0') || value.contains('\0') {
        return Err("env must not contain NUL bytes".into());
    }
    Ok((key.to_string(), value.to_string()))
}

pub enum CommandOutcome {
    Handled(i32),
    NotCli,
}

pub(super) fn print_read_response(
    response: &serde_json::Value,
    requested_lines: Option<u32>,
) -> std::io::Result<i32> {
    if response.get("error").is_some() {
        eprint_json(response);
        return Ok(1);
    }
    if let Some(text) = response["result"]["read"]["text"].as_str() {
        print!("{text}");
        if let Some(note) = short_read_note(
            text,
            response["result"]["read"]["truncated"].as_bool() == Some(true),
            requested_lines,
        ) {
            named_eprintln!("{note}");
        }
    }
    Ok(0)
}

pub(crate) fn maybe_run_machine(args: &[String]) -> Option<std::io::Result<CommandOutcome>> {
    target::maybe_run(args)
}

pub fn maybe_run(args: &[String]) -> std::io::Result<CommandOutcome> {
    let Some(command) = args.get(1).map(|arg| arg.as_str()) else {
        return Ok(CommandOutcome::NotCli);
    };

    if spec::print_requested_help(args)? {
        return Ok(CommandOutcome::Handled(0));
    }

    if args.len() == 2 {
        if let Some(group) = api_group(command) {
            named_eprintln!("{}", projection::group_commands(&group));
            return Ok(CommandOutcome::Handled(2));
        }
    }

    let exit_code = match command {
        "server" => {
            let Some(exit_code) = server::run_server_command(&args[2..])? else {
                return Ok(CommandOutcome::NotCli);
            };
            exit_code
        }
        "api" => api::run_api_command(&args[2..])?,
        "client" => {
            let Some(exit_code) = client::run_client_command(&args[2..])? else {
                return Ok(CommandOutcome::NotCli);
            };
            exit_code
        }
        "popup" => popup::run_popup_command(&args[2..])?,
        "status" => status::run_status_command(&args[2..])?,
        "completion" | "completions" => completion::run_completion_command(&args[2..])?,
        "config" => run_config_command(&args[2..])?,
        "channel" => run_channel_command(&args[2..])?,
        "machine" => machine::run_machine_command(&args[2..])?,
        "workspace" => workspace::run_workspace_command(&args[2..])?,
        "worktree" => worktree::run_worktree_command(&args[2..])?,
        "tab" => tab::run_tab_command(&args[2..])?,
        "todo" => todo::run_todo_command(&args[2..])?,
        "task" => task::run_task_command(&args[2..])?,
        "notification" => notification::run_notification_command(&args[2..])?,
        "agent" => agent::run_agent_command(&args[2..])?,
        "terminal" => run_terminal_command(&args[2..])?,
        "pane" => pane::run_pane_command(&args[2..])?,
        "plugin" => plugin::run_plugin_command(&args[2..])?,
        "integration" => integration::run_integration_command(&args[2..])?,
        "session" => run_session_command(&args[2..])?,
        _ => return Ok(CommandOutcome::NotCli),
    };

    Ok(CommandOutcome::Handled(exit_code))
}

/// API-backed command groups, which list their commands when run without one.
fn api_group(name: &str) -> Option<clap::Command> {
    Some(match name {
        "workspace" => workspace_bindings::command(),
        "worktree" => worktree::command(),
        "popup" => plugin::bindings::popup_command(),
        "tab" => tab::command(),
        "todo" => todo::bindings::command(),
        "task" => task::command(),
        "notification" => notification::command(),
        "agent" => agent::command(),
        "pane" => pane::command(),
        "plugin" => plugin::command(),
        _ => return None,
    })
}

fn run_channel_command(args: &[String]) -> std::io::Result<i32> {
    match args.first().map(|arg| arg.as_str()) {
        Some("set") => channel_set(&args[1..]),
        Some("show") if args.len() == 1 => {
            let config = crate::config::Config::load().config;
            named_println!("{}", config.update.channel.as_str());
            Ok(0)
        }
        Some("help" | "--help" | "-h") => {
            print_channel_help();
            Ok(0)
        }
        _ => {
            print_channel_help();
            Ok(2)
        }
    }
}

fn channel_set(args: &[String]) -> std::io::Result<i32> {
    let Some(channel) = parse_channel_set_arg(args) else {
        named_eprintln!("usage: herdr channel set <stable|preview>");
        return Ok(2);
    };

    if let Some(reason) = channel_set_rejection(
        channel,
        crate::update::preview_channel_rejection_for_current_install(),
    ) {
        named_eprintln!("{reason}.");
        return Ok(1);
    }

    let path = crate::config::config_path();
    let content = if path.exists() {
        std::fs::read_to_string(&path)?
    } else {
        String::new()
    };
    if let Err(err) = content.parse::<toml::Value>() {
        named_eprintln!(
            "config file at {} is invalid TOML: {err}. Fix it before changing the update channel.",
            path.display()
        );
        return Ok(1);
    }

    let updated = crate::config::upsert_section_value(
        &content,
        "update",
        "channel",
        &format!("\"{channel}\""),
    );
    if let Err(err) = updated.parse::<toml::Value>() {
        named_eprintln!(
            "changing the update channel would make {} invalid TOML: {err}; leaving config unchanged",
            path.display()
        );
        return Ok(1);
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&path, updated)?;
    named_println!(
        "Herdr update channel set to {channel} in {}.",
        path.display()
    );

    match channel_set_install_action(
        crate::update::package_manager_channel_update_guidance_for_current_install(),
    ) {
        ChannelSetInstallAction::PrintGuidance(guidance) => {
            named_println!("{guidance}");
            return Ok(0);
        }
        ChannelSetInstallAction::RunSelfUpdate => {}
    }

    crate::platform::end_cli_output();
    if let Err(err) = crate::update::self_update(crate::update::SelfUpdateOptions::default()) {
        named_eprintln!("update failed: {err}");
        named_eprintln!("Run `herdr update` to retry.");
        return Ok(1);
    }

    Ok(0)
}

fn parse_channel_set_arg(args: &[String]) -> Option<&str> {
    let channel = args.first().map(|arg| arg.as_str())?;
    if args.len() == 1 && matches!(channel, "stable" | "preview") {
        Some(channel)
    } else {
        None
    }
}

fn channel_set_rejection(
    channel: &str,
    install_rejection: Option<&'static str>,
) -> Option<&'static str> {
    if channel == "preview" {
        return install_rejection;
    }

    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChannelSetInstallAction {
    RunSelfUpdate,
    PrintGuidance(&'static str),
}

fn channel_set_install_action(
    package_manager_guidance: Option<&'static str>,
) -> ChannelSetInstallAction {
    match package_manager_guidance {
        Some(guidance) => ChannelSetInstallAction::PrintGuidance(guidance),
        None => ChannelSetInstallAction::RunSelfUpdate,
    }
}

fn print_channel_help() {
    named_eprintln!("herdr channel commands:");
    named_eprintln!("  herdr channel show                  print the configured update channel");
    named_eprintln!("  herdr channel set <stable|preview>  choose the update channel");
}

fn run_config_command(args: &[String]) -> std::io::Result<i32> {
    let Some(subcommand) = args.first().map(|arg| arg.as_str()) else {
        print_config_help();
        return Ok(2);
    };

    match subcommand {
        "check" => config_check(&args[1..]),
        "reset-keys" => config_reset_keys(&args[1..]),
        "help" | "--help" | "-h" => {
            print_config_help();
            Ok(0)
        }
        _ => {
            print_config_help();
            Ok(2)
        }
    }
}

fn config_check(args: &[String]) -> std::io::Result<i32> {
    match args {
        [] => {}
        [flag] if matches!(flag.as_str(), "help" | "--help" | "-h") => {
            named_eprintln!("usage: herdr config check");
            return Ok(0);
        }
        _ => {
            named_eprintln!("usage: herdr config check");
            return Ok(2);
        }
    }

    let loaded = crate::config::Config::load();
    let mut diagnostics = loaded.diagnostics;
    let (groups, problems) =
        crate::config::load_superspace_groups(&crate::config::superspace_groups_path());
    diagnostics.extend(problems);
    diagnostics.extend(crate::config::groups_with_a_taken_name(
        &loaded.config.superspaces,
        &groups,
    ));
    let warnings = loaded.config.keybind_warnings();
    if diagnostics.is_empty() {
        named_println!("config: ok");
    } else {
        named_println!("config: issues found");
        for diagnostic in &diagnostics {
            named_println!("{diagnostic}");
        }
    }

    // These warnings describe a valid configuration and do not fail the check.
    for warning in &warnings {
        named_println!("warning: {warning}");
    }
    Ok(i32::from(!diagnostics.is_empty()))
}

fn config_reset_keys(args: &[String]) -> std::io::Result<i32> {
    if !args.is_empty() {
        named_eprintln!("usage: herdr config reset-keys");
        return Ok(2);
    }

    let path = crate::config::config_path();
    if !path.exists() {
        named_println!(
            "No config file found at {}. Built-in v2 keybindings already apply.",
            path.display()
        );
        return Ok(0);
    }

    let content = std::fs::read_to_string(&path)?;
    let parsed = match content.parse::<toml::Value>() {
        Ok(value) => value,
        Err(err) => {
            named_eprintln!(
                "config file at {} is invalid TOML: {err}. Fix it manually or move it aside to use defaults.",
                path.display()
            );
            return Ok(1);
        }
    };
    let Some(table) = parsed.as_table() else {
        named_eprintln!(
            "config file at {} is invalid TOML: top-level config must be a table.",
            path.display()
        );
        return Ok(1);
    };

    if !table.contains_key("keys") {
        named_println!(
            "No [keys] config found in {}. Built-in v2 keybindings already apply.",
            path.display()
        );
        return Ok(0);
    }

    let (updated, removed) = crate::config::remove_keybinding_config_sections(&content);
    if !removed {
        named_eprintln!(
            "could not safely remove keybinding config from {} without rewriting comments; edit the file manually or remove the top-level keys setting.",
            path.display()
        );
        return Ok(1);
    }
    if let Err(err) = updated.parse::<toml::Value>() {
        named_eprintln!(
            "removing keybinding config would make {} invalid TOML: {err}; leaving config unchanged",
            path.display()
        );
        return Ok(1);
    }

    let backup_path = key_config_backup_path(&path);
    std::fs::copy(&path, &backup_path)?;
    std::fs::write(&path, updated)?;

    named_println!("Created backup: {}", backup_path.display());
    named_println!(
        "Removed [keys], [keys.indexed], and [[keys.command]] from {}.",
        path.display()
    );
    named_println!("Built-in v2 keybindings will apply after Herdr restarts or reloads config.");
    named_println!(
        "If a Herdr server is running, run `herdr server reload-config` to apply this now."
    );
    named_println!(
        "To restore: cp {} {}",
        backup_path.display(),
        path.display()
    );
    Ok(0)
}

fn key_config_backup_path(path: &std::path::Path) -> std::path::PathBuf {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("config.toml");
    path.with_file_name(format!("{file_name}.bak-keybind-v2-{timestamp}"))
}

fn run_terminal_command(args: &[String]) -> std::io::Result<i32> {
    let Some(subcommand) = args.first().map(|arg| arg.as_str()) else {
        print_terminal_help();
        return Ok(2);
    };

    match subcommand {
        "attach" => terminal_attach(&args[1..]),
        "session" => terminal_session(&args[1..]),
        "title" => terminal_title(&args[1..]),
        "help" | "--help" | "-h" => {
            print_terminal_help();
            Ok(0)
        }
        _ => {
            print_terminal_help();
            Ok(2)
        }
    }
}

fn run_session_command(args: &[String]) -> std::io::Result<i32> {
    let Some(subcommand) = args.first().map(|arg| arg.as_str()) else {
        print_session_help();
        return Ok(2);
    };

    match subcommand {
        "list" => session_list(&args[1..]),
        "attach" => session_attach_help(&args[1..]),
        "stop" => session_stop(&args[1..]),
        "delete" => session_delete(&args[1..]),
        "help" | "--help" | "-h" => {
            print_session_help();
            Ok(0)
        }
        _ => {
            print_session_help();
            Ok(2)
        }
    }
}

fn session_attach_help(args: &[String]) -> std::io::Result<i32> {
    if matches!(
        args.first().map(String::as_str),
        Some("help" | "--help" | "-h")
    ) {
        named_eprintln!("usage: herdr session attach <name>");
        return Ok(0);
    }
    named_eprintln!("usage: herdr session attach <name>");
    Ok(2)
}

fn session_list(args: &[String]) -> std::io::Result<i32> {
    let json = match parse_session_json_only(args, "usage: herdr session list [--json]") {
        Ok(json) => json,
        Err(code) => return Ok(code),
    };

    let sessions = crate::session::list_sessions()?;
    if json {
        _print_json(&serde_json::json!({
            "sessions": sessions,
        }));
    } else {
        print_session_table(&sessions);
    }
    Ok(0)
}

fn session_stop(args: &[String]) -> std::io::Result<i32> {
    let (name, json) =
        match parse_session_name_and_json(args, "usage: herdr session stop <name> [--json]") {
            Ok(parsed) => parsed,
            Err(code) => return Ok(code),
        };

    let target = match crate::session::parse_target_name(&name) {
        Ok(target) => target,
        Err(message) => {
            print_session_error("invalid_session_name", &message);
            return Ok(1);
        }
    };
    match crate::session::stop_session(target.as_deref()) {
        Ok(session) => {
            if json {
                _print_json(&serde_json::json!({
                    "stopped": true,
                    "session": session,
                }));
            } else {
                named_println!("stopped session {}", session.name);
            }
            Ok(0)
        }
        Err(message) => {
            print_session_error("session_stop_failed", &message);
            Ok(1)
        }
    }
}

fn session_delete(args: &[String]) -> std::io::Result<i32> {
    let (name, json) =
        match parse_session_name_and_json(args, "usage: herdr session delete <name> [--json]") {
            Ok(parsed) => parsed,
            Err(code) => return Ok(code),
        };

    match crate::session::delete_session(&name) {
        Ok(session) => {
            if json {
                _print_json(&serde_json::json!({
                    "deleted": true,
                    "session": session,
                }));
            } else {
                named_println!("deleted session {}", session.name);
            }
            Ok(0)
        }
        Err(message) => {
            print_session_error("session_delete_failed", &message);
            Ok(1)
        }
    }
}

fn terminal_attach(args: &[String]) -> std::io::Result<i32> {
    let (terminal_id, takeover) = match parse_attach_target(
        args,
        "usage: herdr terminal attach <terminal_id> [--takeover]",
    ) {
        Ok(parsed) => parsed,
        Err(code) => return Ok(code),
    };
    crate::client::run_terminal_attach(terminal_id, takeover)?;
    Ok(0)
}

fn terminal_session(args: &[String]) -> std::io::Result<i32> {
    match args.first().map(|arg| arg.as_str()) {
        Some("control") => terminal_session_control(&args[1..]),
        Some("observe") => terminal_session_observe(&args[1..]),
        Some("help" | "--help" | "-h") => {
            named_eprintln!("{TERMINAL_SESSION_CONTROL_USAGE}");
            named_eprintln!("{TERMINAL_SESSION_OBSERVE_USAGE}");
            Ok(0)
        }
        _ => {
            named_eprintln!("{TERMINAL_SESSION_CONTROL_USAGE}");
            named_eprintln!("{TERMINAL_SESSION_OBSERVE_USAGE}");
            Ok(2)
        }
    }
}

fn terminal_session_control(args: &[String]) -> std::io::Result<i32> {
    let options = match parse_terminal_session_options(
        args,
        TERMINAL_SESSION_CONTROL_USAGE,
        "control",
        true,
    )? {
        Ok(options) => options,
        Err(code) => return Ok(code),
    };

    crate::client::run_terminal_session_control(
        options.target,
        options.takeover,
        options.cols,
        options.rows,
    )?;
    Ok(0)
}

fn terminal_session_observe(args: &[String]) -> std::io::Result<i32> {
    let options = match parse_terminal_session_options(
        args,
        TERMINAL_SESSION_OBSERVE_USAGE,
        "observe",
        false,
    )? {
        Ok(options) => options,
        Err(code) => return Ok(code),
    };

    crate::client::run_terminal_session_observe(options.target, options.cols, options.rows)?;
    Ok(0)
}

struct TerminalSessionOptions {
    target: String,
    cols: u16,
    rows: u16,
    takeover: bool,
}

fn parse_terminal_session_options(
    args: &[String],
    usage: &str,
    command: &str,
    allow_takeover: bool,
) -> std::io::Result<Result<TerminalSessionOptions, i32>> {
    if matches!(
        args.first().map(|arg| arg.as_str()),
        Some("help" | "--help" | "-h")
    ) {
        named_eprintln!("{usage}");
        return Ok(Err(0));
    }
    let Some(target) = args.first() else {
        named_eprintln!("{usage}");
        return Ok(Err(2));
    };

    let mut cols = 120;
    let mut rows = 40;
    let mut takeover = false;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--takeover" if allow_takeover => {
                takeover = true;
                i += 1;
            }
            "--cols" => {
                let Some(value) = args.get(i + 1) else {
                    named_eprintln!("{usage}");
                    return Ok(Err(2));
                };
                cols = parse_terminal_dimension(value, "--cols")?;
                i += 2;
            }
            "--rows" => {
                let Some(value) = args.get(i + 1) else {
                    named_eprintln!("{usage}");
                    return Ok(Err(2));
                };
                rows = parse_terminal_dimension(value, "--rows")?;
                i += 2;
            }
            "help" | "--help" | "-h" => {
                named_eprintln!("{usage}");
                return Ok(Err(0));
            }
            other => {
                named_eprintln!("unknown terminal session {command} option: {other}");
                named_eprintln!("{usage}");
                return Ok(Err(2));
            }
        }
    }

    Ok(Ok(TerminalSessionOptions {
        target: target.clone(),
        cols,
        rows,
        takeover,
    }))
}

fn parse_terminal_dimension(raw: &str, flag: &str) -> std::io::Result<u16> {
    let parsed = raw.parse::<u16>().map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("{flag} must be an integer between 1 and {}", u16::MAX),
        )
    })?;
    if parsed == 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("{flag} must be greater than 0"),
        ));
    }
    Ok(parsed)
}

fn terminal_title(args: &[String]) -> std::io::Result<i32> {
    title::run(args)
}

pub(super) fn parse_attach_target(args: &[String], usage: &str) -> Result<(String, bool), i32> {
    let Some(target) = args.first() else {
        named_eprintln!("{usage}");
        return Err(2);
    };
    let mut takeover = false;
    for arg in &args[1..] {
        match arg.as_str() {
            "--takeover" => takeover = true,
            "help" | "--help" | "-h" => {
                named_eprintln!("{usage}");
                return Err(0);
            }
            other => {
                named_eprintln!("unknown option: {other}");
                return Err(2);
            }
        }
    }
    Ok((target.clone(), takeover))
}

/// `value` as one line of JSON for the terminal: C1 controls and bidi marks
/// escaped, which serde leaves raw (#315).
pub(super) fn json_text(value: &impl Serialize) -> String {
    crate::remote::json_line(value).unwrap_or_else(render_failed)
}

/// Like `json_text`, indented over several lines.
pub(super) fn json_text_pretty(value: &impl Serialize) -> String {
    crate::remote::json_pretty(value).unwrap_or_else(render_failed)
}

fn render_failed(err: serde_json::Error) -> String {
    let failure = serde_json::json!({
        "error": {"code": "render_failed", "message": err.to_string()}
    });
    crate::remote::json_line(&failure).unwrap_or_default()
}

#[cfg(test)]
thread_local! {
    /// The JSON lines printed through `print_json` and `eprint_json` on this
    /// thread, for the dispatch tests.
    pub(super) static PRINTED_JSON: std::cell::RefCell<Vec<String>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// Prints `value` as a JSON line on stdout.
pub(super) fn print_json(value: &impl Serialize) {
    let text = json_text(value);
    #[cfg(test)]
    PRINTED_JSON.with_borrow_mut(|printed| printed.push(text.clone()));
    println!("{text}");
}

/// Prints `value` as a JSON line on stderr. Never through `named_eprintln!`: the program-name
/// rename would turn a value that is exactly `herdr` into `herdr-max`.
pub(super) fn eprint_json(value: &impl Serialize) {
    let text = json_text(value);
    #[cfg(test)]
    PRINTED_JSON.with_borrow_mut(|printed| printed.push(text.clone()));
    eprintln!("{text}");
}

pub(super) fn print_response(response: &serde_json::Value) -> std::io::Result<i32> {
    if response.get("error").is_some() {
        eprint_json(response);
        return Ok(1);
    }

    print_json(response);
    Ok(0)
}

/// Sends a parsed request and prints its JSON response; parse failures never connect.
fn run_json_request(request: Result<Request, projection::ParseError>) -> std::io::Result<i32> {
    let request = match request {
        Ok(request) => request,
        Err(projection::ParseError::Usage(message)) => {
            named_eprintln!("{message}");
            return Ok(2);
        }
        Err(projection::ParseError::Io(error)) => return Err(error),
        Err(projection::ParseError::Clap(error)) => return print_clap_error(&error),
    };
    print_response(&send_request(&request)?)
}

/// Prints a Clap diagnostic or help page and returns its exit code.
pub(super) fn print_clap_error(error: &clap::Error) -> std::io::Result<i32> {
    use std::io::Write;
    crate::platform::begin_cli_output();
    // As `clap::Error::print` (this build has no clap colour): help to stdout, errors to stderr.
    let text = clap_error_text(crate::build_info::program_name(), error);
    if error.use_stderr() {
        std::io::stderr().lock().write_all(text.as_bytes())?;
    } else {
        std::io::stdout().lock().write_all(text.as_bytes())?;
    }
    Ok(error.exit_code())
}

/// A parse error as clap renders it, its `Usage:` block naming `program` (fork issue 332).
/// The usage lines are written as `herdr ...` in the command tree; the error line and the
/// rest are left as they are, since they quote what was typed.
pub(super) fn clap_error_text(program: &str, error: &clap::Error) -> String {
    let rendered = error.render().to_string();
    let mut text = String::with_capacity(rendered.len() + 8);
    let mut in_usage = false;
    for line in rendered.split_inclusive('\n') {
        in_usage = if in_usage {
            !line.trim().is_empty()
        } else {
            line.starts_with("Usage:")
        };
        if in_usage {
            text.push_str(&crate::build_info::rename_program(program, line));
        } else {
            text.push_str(line);
        }
    }
    text
}

pub(super) fn send_ok_request(method: Method) -> std::io::Result<i32> {
    let response = send_request(&Request {
        id: "cli:request".into(),
        method,
    })?;

    if response.get("error").is_some() {
        eprint_json(&response);
        return Ok(1);
    }

    Ok(0)
}

/// Sends one request after the server protocol guard.
///
/// The `cfg(test)` branch is a test-only seam, compiled out of release builds.
/// While a test holds a `fork_inventory_tests::Capture`, requests go to it
/// instead of a server: `task.rs` tests run the real argument parsers and
/// request builders and read back the request they produced; `target.rs`
/// and `agent.rs` tests feed canned replies to check what a command prints
/// or how a wait ends. None of them cover the transport: `api_client`,
/// `ensure_server_protocol_compatible` and the error mapping are skipped
/// there and are covered by the protocol-guard and socket contract tests. Injecting the transport would mean threading a parameter
/// through every `send_request` caller (about 35 call sites), so the seam stays.
pub(super) fn send_request(request: &Request) -> std::io::Result<serde_json::Value> {
    #[cfg(test)]
    if let Some(response) = fork_inventory_tests::capture_request(request) {
        return Ok(response);
    }
    let client = target::api_client()?;
    ensure_server_protocol_compatible(&client, request)?;
    client
        .request_value(request)
        .map_err(|err| map_server_not_running_or_io(err, &request.id, &client))
}

pub(super) fn send_request_unchecked(request: &Request) -> std::io::Result<serde_json::Value> {
    let client = target::api_client()?;
    client
        .request_value(request)
        .map_err(|err| map_server_not_running_or_io(err, &request.id, &client))
}

/// The core machine a request starts its pane on (`--on`).
fn machine_target(method: &Method) -> Option<&str> {
    match method {
        Method::PaneSplit(params) => params.on.as_deref(),
        Method::TabCreate(params) => params.on.as_deref(),
        Method::WorkspaceCreate(params) => params.on.as_deref(),
        _ => None,
    }
}

/// Why `method` must not be sent: it starts a pane on a machine and the
/// server does not advertise `spawn_on_machine`. An older server would
/// ignore `on`, start the pane on its own host and report success
/// (core-phase5 D5; AGENTS.md § Stable client endpoint contract).
fn machine_capability_refusal(
    method: &Method,
    capabilities: Option<&crate::api::schema::ServerCapabilities>,
) -> Option<String> {
    let machine = machine_target(method)?;
    if capabilities.is_some_and(|capabilities| capabilities.spawn_on_machine) {
        return None;
    }
    Some(format!(
        "this herdr server cannot place panes on machines, so no pane was started on {machine}; update and restart the server (`herdr server restart`), or run it on a macOS or Linux host"
    ))
}

fn ensure_server_protocol_compatible(client: &ApiClient, request: &Request) -> std::io::Result<()> {
    let request_id = request.id.as_str();
    let status = target::server_status(client)
        .map_err(|err| map_server_not_running_or_io(err, request_id, client))?;
    let server_protocol = status
        .protocol
        .ok_or_else(|| std::io::Error::other("server ping did not include a protocol version"))?;
    let Some(response) =
        protocol_guard::mismatch_response(request_id, server_protocol, &target::restart_guidance())
    else {
        if let Some(message) =
            machine_capability_refusal(&request.method, status.capabilities.as_ref())
        {
            named_eprintln!("{message}");
            return Err(protocol_guard::reported_error());
        }
        return Ok(());
    };

    eprint_json(&response);
    Err(protocol_guard::reported_error())
}

pub(crate) fn protocol_mismatch_was_reported(err: &std::io::Error) -> bool {
    protocol_guard::was_reported(err)
}

pub(crate) fn server_not_running_was_reported(err: &std::io::Error) -> bool {
    server_not_running::was_reported(err)
}

/// Returns the `ErrorResponse` carried by a `server_not_running` marker, if any,
/// so the edge that surfaces the error can print it exactly once (deferred
/// printing: recovering callers like plugin offline fallback print nothing).
pub(crate) fn server_not_running_reported_response(
    err: &std::io::Error,
) -> Option<&crate::api::schema::ErrorResponse> {
    server_not_running::reported_response(err)
}

/// True when an io::Error indicates nothing is listening on the API socket.
/// Classify by `ErrorKind` only: Windows named pipes surface different raw
/// errno values than Unix domain sockets but the same error kinds.
pub(super) fn server_not_running_error(err: &std::io::Error) -> bool {
    matches!(
        err.kind(),
        std::io::ErrorKind::NotFound | std::io::ErrorKind::ConnectionRefused
    )
}

/// Maps an `ApiClientError` from a socket command into the io::Error that
/// bubbles up to `main`. A dead-server connect failure is reported as a
/// friendly `server_not_running` JSON error plus a recognizable marker; all
/// other errors fall through unchanged so existing handling is preserved.
fn map_server_not_running_or_io(
    err: ApiClientError,
    request_id: &str,
    client: &ApiClient,
) -> std::io::Error {
    if target::is_remote() {
        return target::remote_error(api_client_error_to_io(err));
    }
    match err {
        ApiClientError::Io(io_err) if server_not_running_error(&io_err) => {
            server_not_running::reported_error(server_not_running::response(
                request_id,
                &client.socket_path(),
            ))
        }
        err => api_client_error_to_io(err),
    }
}

fn api_client_error_to_io(err: ApiClientError) -> std::io::Error {
    match err {
        ApiClientError::Io(err) => err,
        err => std::io::Error::other(err),
    }
}

pub(super) fn normalize_workspace_id(value: &str) -> String {
    value.to_string()
}

pub(super) fn normalize_tab_id(value: &str) -> String {
    value.to_string()
}

pub(super) fn normalize_pane_id(value: &str) -> String {
    value.to_string()
}

pub(super) fn parse_u32_flag(flag: &str, value: &str) -> std::io::Result<u32> {
    value
        .parse::<u32>()
        .map_err(|_| std::io::Error::other(format!("invalid value for {flag}: {value}")))
}

pub(super) fn parse_u64_flag(flag: &str, value: &str) -> std::io::Result<u64> {
    value
        .parse::<u64>()
        .map_err(|_| std::io::Error::other(format!("invalid value for {flag}: {value}")))
}

/// Expand `--flag=value` tokens into separate `--flag` and `value` tokens so
/// the hand-rolled subcommand parsers accept the same `--flag=value` form the
/// clap-generated help and completions imply. Only `value_options` are split:
/// boolean and unknown options keep their attached value so they still reach
/// the parser's unknown-option branch.
pub(super) fn expand_equals_args(args: &[String], value_options: &[&str]) -> Vec<String> {
    let mut expanded = Vec::with_capacity(args.len());
    for arg in args {
        match arg.split_once('=') {
            Some((flag, value)) if value_options.contains(&flag) => {
                expanded.push(flag.to_string());
                expanded.push(value.to_string());
            }
            _ => expanded.push(arg.clone()),
        }
    }
    expanded
}

fn parse_session_json_only(args: &[String], usage: &str) -> Result<bool, i32> {
    match args {
        [] => Ok(false),
        [flag] if flag == "--json" => Ok(true),
        _ => {
            named_eprintln!("{usage}");
            Err(2)
        }
    }
}

fn parse_session_name_and_json(args: &[String], usage: &str) -> Result<(String, bool), i32> {
    let mut name = None;
    let mut json = false;
    let mut options_ended = false;
    for arg in args {
        if !options_ended && arg == "--" {
            options_ended = true;
        } else if !options_ended && arg == "--json" {
            json = true;
        } else if name.is_none() {
            name = Some(arg.clone());
        } else {
            named_eprintln!("{usage}");
            return Err(2);
        }
    }

    let Some(name) = name else {
        named_eprintln!("{usage}");
        return Err(2);
    };
    Ok((name, json))
}

fn print_session_table(sessions: &[crate::session::SessionInfo]) {
    println!("{:<20} {:<8} {:<48} socket", "name", "status", "directory");
    for session in sessions {
        println!(
            "{:<20} {:<8} {:<48} {}",
            session.name,
            if session.connection_error.is_some() {
                "unavailable"
            } else if session.running {
                "running"
            } else {
                "stopped"
            },
            session.session_dir,
            session.socket_path
        );
        if let Some(error) = &session.connection_error {
            println!("  {error}");
        }
    }
}

fn print_session_error(code: &str, message: &str) {
    eprint_json(&serde_json::json!({
        "error": {
            "code": code,
            "message": message,
        }
    }));
}

fn print_config_help() {
    named_eprintln!("herdr config commands:");
    named_eprintln!("  herdr config check  validate config.toml and print diagnostics");
    named_eprintln!("  herdr config reset-keys  back up config.toml and remove custom keybindings");
}

fn print_terminal_help() {
    named_eprintln!("herdr terminal commands:");
    named_eprintln!("  herdr terminal attach <terminal_id> [--takeover]");
    named_eprintln!("  herdr terminal session control <target> [--takeover] [--cols N] [--rows N]");
    named_eprintln!("  herdr terminal session observe <target> [--cols N] [--rows N]");
    named_eprintln!("  herdr terminal title set <title>");
    named_eprintln!("  herdr terminal title clear");
    named_eprintln!(
        "  detach from direct attach with ctrl+b q; send literal ctrl+b with ctrl+b ctrl+b"
    );
}

fn print_session_help() {
    named_eprintln!("herdr session commands:");
    named_eprintln!("  herdr session list [--json]");
    named_eprintln!("  herdr session attach <name>");
    named_eprintln!("  herdr session stop <name> [--json]");
    named_eprintln!("  herdr session delete <name> [--json]");
    named_eprintln!("  use 'default' as <name> to target the default session for stop");
}

fn _print_json<T: Serialize>(value: &T) {
    print_json(value);
}

#[cfg(test)]
mod tests {
    #[test]
    fn parses_channel_set_argument() {
        assert_eq!(
            super::parse_channel_set_arg(&["preview".to_string()]),
            Some("preview")
        );
        assert_eq!(
            super::parse_channel_set_arg(&["stable".to_string()]),
            Some("stable")
        );
        assert_eq!(super::parse_channel_set_arg(&["nightly".to_string()]), None);
        assert_eq!(
            super::parse_channel_set_arg(&["preview".to_string(), "stable".to_string()]),
            None
        );
    }

    #[test]
    fn channel_set_only_applies_package_rejection_to_preview() {
        assert_eq!(
            super::channel_set_rejection("preview", Some("no preview")),
            Some("no preview")
        );
        assert_eq!(
            super::channel_set_rejection("stable", Some("no preview")),
            None
        );
        assert_eq!(super::channel_set_rejection("preview", None), None);
    }

    #[test]
    fn channel_set_skips_self_update_for_package_manager_guidance() {
        assert_eq!(
            super::channel_set_install_action(Some("use package manager")),
            super::ChannelSetInstallAction::PrintGuidance("use package manager")
        );
        assert_eq!(
            super::channel_set_install_action(None),
            super::ChannelSetInstallAction::RunSelfUpdate
        );
    }

    #[test]
    fn session_name_parser_accepts_option_terminator() {
        for name in ["-h", "--json"] {
            assert_eq!(
                super::parse_session_name_and_json(&["--".to_string(), name.to_string()], "usage",),
                Ok((name.to_string(), false))
            );
        }
    }

    #[test]
    fn parse_env_assignment_accepts_empty_values() {
        assert_eq!(
            super::parse_env_assignment("HERDR_ROLE=").unwrap(),
            ("HERDR_ROLE".to_string(), String::new())
        );
    }

    #[test]
    fn parse_env_assignment_requires_key_value_separator() {
        assert_eq!(
            super::parse_env_assignment("HERDR_ROLE").unwrap_err(),
            "env must use KEY=VALUE"
        );
    }

    #[test]
    fn maps_dead_server_connect_failure_to_friendly_error() {
        use crate::api::client::{ApiClient, ApiClientError};

        let client = ApiClient::local();
        let socket = client.socket_path().display().to_string();

        // The helper does NOT print; it returns a recognizable marker carrying
        // the ErrorResponse so the surfacing edge can print it exactly once.
        let mapped = super::map_server_not_running_or_io(
            ApiClientError::Io(std::io::Error::from(std::io::ErrorKind::NotFound)),
            "cli:workspace:create",
            &client,
        );

        let response = super::server_not_running::reported_response(&mapped)
            .expect("dead-server connect failure should carry a server_not_running response");
        assert_eq!(response.id, "cli:workspace:create");
        assert_eq!(response.error.code, "server_not_running");
        assert!(response.error.message.contains(&socket));

        // The mapping is recognizable without string matching.
        assert!(super::server_not_running::was_reported(&mapped));
    }

    #[test]
    fn classifier_ignores_unrelated_io_kinds() {
        use crate::api::client::{ApiClient, ApiClientError};

        let client = ApiClient::local();
        let mapped = super::map_server_not_running_or_io(
            ApiClientError::Io(std::io::Error::from(std::io::ErrorKind::TimedOut)),
            "cli:workspace:create",
            &client,
        );
        assert!(!super::server_not_running::was_reported(&mapped));
    }

    #[test]
    fn expand_equals_args_splits_value_options_only() {
        // Known value options split; values may contain `=`. Boolean and
        // unknown options keep the attached form so parsers still reject them.
        let args = vec![
            "--match=a=b".to_string(),
            "name=value".to_string(),
            "--raw=value".to_string(),
            "--bogus=value".to_string(),
            "--timeout=5000".to_string(),
        ];
        assert_eq!(
            super::expand_equals_args(&args, &["--match", "--timeout"]),
            vec![
                "--match",
                "a=b",
                "name=value",
                "--raw=value",
                "--bogus=value",
                "--timeout",
                "5000",
            ]
        );
    }
}

fn short_read_note(text: &str, truncated: bool, requested_lines: Option<u32>) -> Option<String> {
    let requested = usize::try_from(requested_lines?).ok()?;
    let returned = text.lines().count();
    (truncated && returned < requested).then(|| {
        format!(
            "herdr: partial read: {returned} of {requested} requested lines; the rest of the history could not be read this time, so retry for more"
        )
    })
}

#[cfg(test)]
mod fork_regression_tests {
    #[test]
    fn short_truncated_read_is_reported_on_stderr_only_when_short() {
        let text = "a\nb\nc\n";
        let note = super::short_read_note(text, true, Some(400)).expect("short truncated read");
        assert!(note.contains("3 of 400"), "{note}");
        assert_eq!(
            super::short_read_note(text, false, Some(400)),
            None,
            "complete history"
        );
        assert_eq!(
            super::short_read_note(text, true, Some(3)),
            None,
            "got what was asked"
        );
        assert_eq!(
            super::short_read_note(text, true, None),
            None,
            "no line count asked"
        );
    }
}

#[cfg(test)]
mod machine_capability_tests {
    use super::*;
    use crate::api::schema::{PaneSplitParams, ServerCapabilities, SplitDirection};

    fn split(on: Option<&str>) -> Method {
        Method::PaneSplit(PaneSplitParams {
            workspace_id: None,
            target_pane_id: None,
            direction: SplitDirection::Right,
            ratio: None,
            cwd: None,
            focus: false,
            right_click: Default::default(),
            env: Default::default(),
            on: on.map(str::to_string),
        })
    }

    fn capabilities(spawn_on_machine: bool) -> ServerCapabilities {
        ServerCapabilities {
            live_handoff: true,
            detached_server_daemon: false,
            endpoint_protocol_generation: Some(1),
            surface_interest: true,
            health_check: true,
            ssh_agent_registration: false,
            spawn_on_machine,
        }
    }

    // V13 (core-phase5 D5): `--on` goes only to a server that advertises
    // `spawn_on_machine`; an older one would start the pane on its own host.
    #[test]
    fn on_is_refused_unless_the_server_advertises_spawn_on_machine() {
        let refused = machine_capability_refusal(&split(Some("loop")), Some(&capabilities(false)))
            .expect("refused");
        assert!(
            refused.contains("cannot place panes on machines"),
            "{refused}"
        );
        assert!(refused.contains("loop"), "{refused}");
        assert!(machine_capability_refusal(&split(Some("loop")), None).is_some());
        assert!(
            machine_capability_refusal(&split(Some("loop")), Some(&capabilities(true))).is_none()
        );
        // A split without `on` goes to any server.
        assert!(machine_capability_refusal(&split(None), Some(&capabilities(false))).is_none());
    }

    #[test]
    fn an_old_servers_capabilities_have_no_spawn_on_machine() {
        let old: ServerCapabilities =
            serde_json::from_str(r#"{"live_handoff": true}"#).expect("old capabilities");
        assert!(!old.spawn_on_machine);
        let json = serde_json::to_value(capabilities(false)).expect("json");
        assert!(
            json.get("spawn_on_machine").is_none(),
            "absent when false: {json}"
        );
    }
}
