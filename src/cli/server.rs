use super::projection::{self, ParseError};
use crate::api::schema::server::ServerLiveHandoffProjection;
use crate::api::schema::{EmptyParams, Method, Request, ServerLiveHandoffParams};
use crate::build_info::named_eprintln;

pub(super) fn run_server_command(args: &[String]) -> std::io::Result<Option<i32>> {
    #[cfg(windows)]
    if args == ["--allow-unelevated-clients"] {
        crate::platform::allow_unelevated_clients();
        return Ok(None);
    }
    let Some(subcommand) = args.first().map(|arg| arg.as_str()) else {
        return Ok(None);
    };

    match subcommand {
        "stop" => server_stop(&args[1..]).map(Some),
        "restart" => server_restart(&args[1..]).map(Some),
        "live-handoff" => server_live_handoff(&args[1..]).map(Some),
        "--handoff-import" => Ok(None),
        // A view server (core-phase5 D6): run by `run_server`.
        #[cfg(unix)]
        "--view" => Ok(None),
        "status" => {
            named_eprintln!("{}", server_status_hint(&args[1..]));
            Ok(Some(2))
        }
        "reload-config" => server_reload_config(&args[1..]).map(Some),
        "agent-manifests" => server_agent_manifests(&args[1..]).map(Some),
        "update-agent-manifests" => server_update_agent_manifests(&args[1..]).map(Some),
        "reload-agent-manifests" => server_reload_agent_manifests(&args[1..]).map(Some),
        "help" | "--help" | "-h" => {
            print_server_help();
            Ok(Some(0))
        }
        _ => {
            print_server_help();
            Ok(Some(2))
        }
    }
}

/// `server status` does not exist; the server's status lives under `herdr
/// status server`. Carry the caller's flags into the suggested command.
fn server_status_hint(rest: &[String]) -> String {
    let mut command = String::from("herdr status server");
    for arg in rest {
        command.push(' ');
        command.push_str(arg);
    }
    format!("herdr server has no status subcommand; use: {command}")
}

fn server_stop(args: &[String]) -> std::io::Result<i32> {
    if !args.is_empty() {
        named_eprintln!("usage: herdr server stop");
        return Ok(2);
    }

    if super::target::is_remote() {
        return super::send_ok_request(Method::ServerStop(EmptyParams::default()));
    }

    match crate::session::stop_active_server() {
        Ok(()) => Ok(0),
        Err(err) => {
            named_eprintln!("{err}");
            Ok(1)
        }
    }
}

/// Stops the server so its windows wait, starts a fresh one from this terminal,
/// and the windows reattach. A fresh daemon adopts the per-user macOS context,
/// so this also recovers a server whose login session a logout took
/// (https://gitea.cat-bluegill.ts.net/AC-forks/herdr-max/issues/227).
fn server_restart(args: &[String]) -> std::io::Result<i32> {
    use std::io::{BufRead as _, IsTerminal as _, Write as _};

    let mut assume_yes = false;
    for arg in args {
        match arg.as_str() {
            "--yes" | "-y" => assume_yes = true,
            _ => {
                named_eprintln!("usage: herdr server restart [--yes]");
                return Ok(2);
            }
        }
    }
    if super::target::is_remote() {
        named_eprintln!(
            "herdr server restart starts the new server from this terminal, so it only runs on the server's own machine"
        );
        return Ok(2);
    }
    if crate::platform::macos_services().is_some_and(|services| !services.reachable) {
        named_eprintln!(
            "this terminal has lost its macOS session too, so a server started from it would be just as broken; run herdr server restart from a terminal that works, such as Terminal.app"
        );
        return Ok(1);
    }

    if crate::server::autodetect::is_server_listening()? {
        if !assume_yes {
            if !std::io::stdin().is_terminal() {
                named_eprintln!(
                    "herdr server restart ends every pane's process (panes in herdr-core keep theirs); pass --yes to confirm"
                );
                return Ok(2);
            }
            eprint!(
                "Restart the herdr server? Every pane's running process ends, except in panes that run in herdr-core. Workspaces, tabs, panes and todos come back, agents resume their sessions, and open windows reattach. [y/N] "
            );
            std::io::stderr().flush()?;
            let mut answer = String::new();
            std::io::stdin().lock().read_line(&mut answer)?;
            if !matches!(answer.trim(), "y" | "Y" | "yes" | "YES" | "Yes") {
                named_eprintln!("not restarted");
                return Ok(1);
            }
        }
        match crate::session::stop_active_server_for_restart() {
            Ok(crate::session::RestartStop::Followed) => {}
            Ok(crate::session::RestartStop::Plain) => named_eprintln!(
                "the server was an older build: its windows closed; run herdr in them again"
            ),
            Err(err) => {
                named_eprintln!("{err}");
                return Ok(1);
            }
        }
    }

    let pid = crate::server::autodetect::spawn_server_daemon()?;
    crate::server::autodetect::wait_for_server_socket(
        &crate::server::socket_paths::client_socket_path(),
        std::time::Duration::from_secs(30),
    )?;
    // On macOS launchd starts the server, so there is no child pid to name.
    if pid == 0 {
        named_eprintln!("herdr server restarted");
    } else {
        named_eprintln!("herdr server restarted (pid {pid})");
    }
    report_server_macos_context(false);
    Ok(0)
}

/// Prints which macOS context the server now runs in, after a restart or a
/// `--user-context` handoff. The new server binds its sockets just after the
/// old one closes them, so this waits for it briefly.
fn report_server_macos_context(expect_user: bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let status = loop {
        let status = super::target::api_client()
            .ok()
            .and_then(|client| super::target::server_status(&client).ok());
        match status {
            Some(status) => break status,
            None if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(200));
            }
            None => {
                named_eprintln!("warning: the new server did not answer within 10 s");
                return;
            }
        }
    };
    // Off macOS, and on an older server, there is nothing to report.
    let Some(services) = status.macos_services else {
        return;
    };
    named_eprintln!(
        "server macos_services: {}",
        super::status::macos_services_label(&services)
    );
    if expect_user && services.context != crate::platform::MacosServiceContext::User.as_str() {
        named_eprintln!(
            "warning: the new server did not move to the per-user context; see the server log"
        );
    }
}

fn server_reload_config(args: &[String]) -> std::io::Result<i32> {
    if !args.is_empty() {
        named_eprintln!("usage: herdr server reload-config");
        return Ok(2);
    }

    super::print_response(&super::send_request(&Request {
        id: "cli:server:reload-config".into(),
        method: Method::ServerReloadConfig(EmptyParams::default()),
    })?)
}

fn server_agent_manifests(args: &[String]) -> std::io::Result<i32> {
    let json = match args {
        [] => false,
        [flag] if flag == "--json" => true,
        _ => {
            named_eprintln!("usage: herdr server agent-manifests [--json]");
            return Ok(2);
        }
    };

    let response = super::send_request(&Request {
        id: "cli:server:agent-manifests".into(),
        method: Method::ServerAgentManifests(EmptyParams::default()),
    })?;
    if json || response.get("error").is_some() {
        return super::print_response(&response);
    }

    print_agent_manifest_status(&response);
    Ok(0)
}

fn server_reload_agent_manifests(args: &[String]) -> std::io::Result<i32> {
    if !args.is_empty() {
        named_eprintln!("usage: herdr server reload-agent-manifests");
        return Ok(2);
    }

    super::print_response(&super::send_request(&Request {
        id: "cli:server:reload-agent-manifests".into(),
        method: Method::ServerReloadAgentManifests(EmptyParams::default()),
    })?)
}

fn server_update_agent_manifests(args: &[String]) -> std::io::Result<i32> {
    let json = match args {
        [] => false,
        [flag] if flag == "--json" => true,
        _ => {
            named_eprintln!("usage: herdr server update-agent-manifests [--json]");
            return Ok(2);
        }
    };

    let response = match update_agent_manifest_status(super::send_request, || {
        crate::detect::manifest_update::check_and_update().map(|_| ())
    })? {
        Ok(response) => response,
        Err(err) => {
            if json {
                return super::print_response(&agent_manifest_update_error_response(&err));
            }
            named_eprintln!("failed to update agent detection manifests: {err}");
            return Ok(1);
        }
    };
    if json || response.get("error").is_some() {
        return super::print_response(&response);
    }

    print_agent_manifest_status(&response);
    Ok(0)
}

fn update_agent_manifest_status(
    mut send_request: impl FnMut(&Request) -> std::io::Result<serde_json::Value>,
    update_manifests: impl FnOnce() -> Result<(), String>,
) -> std::io::Result<Result<serde_json::Value, String>> {
    if let Err(err) = update_manifests() {
        return Ok(Err(err));
    }

    let reload_response = send_request(&Request {
        id: "cli:server:reload-agent-manifests".into(),
        method: Method::ServerReloadAgentManifests(EmptyParams::default()),
    })?;
    if reload_response.get("error").is_some() {
        return Ok(Ok(reload_response));
    }

    send_request(&Request {
        id: "cli:server:agent-manifests".into(),
        method: Method::ServerAgentManifests(EmptyParams::default()),
    })
    .map(Ok)
}

fn agent_manifest_update_error_response(err: &str) -> serde_json::Value {
    serde_json::json!({
        "id": "cli:server:update-agent-manifests",
        "error": {
            "code": "agent_manifest_update_failed",
            "message": err,
        }
    })
}

fn print_agent_manifest_status(response: &serde_json::Value) {
    print!("{}", agent_manifest_status_text(response));
}

/// The manifest status as printed. Far strings go through `target::shown`.
fn agent_manifest_status_text(response: &serde_json::Value) -> String {
    use super::target::shown;
    use std::fmt::Write as _;
    let mut out = String::new();
    let result = &response["result"];
    let last_check = result["last_check_unix"]
        .as_u64()
        .map(|value| value.to_string())
        .unwrap_or_else(|| "never".to_string());
    let last_result = shown(result["last_result"].as_str().unwrap_or("not checked"));
    let _ = writeln!(out, "last check: {last_check}");
    let _ = writeln!(out, "result: {last_result}");
    let _ = writeln!(out);

    let Some(manifests) = result["manifests"].as_array() else {
        return out;
    };
    for manifest in manifests {
        let agent = shown(manifest["agent"].as_str().unwrap_or("-"));
        let source = shown(manifest["source_kind"].as_str().unwrap_or("-"));
        let active_version = shown(manifest["active_version"].as_str().unwrap_or("-"));
        let remote_version = shown(manifest["cached_remote_version"].as_str().unwrap_or("-"));
        let remote_result = shown(
            manifest["remote_update_result"]
                .as_str()
                .unwrap_or("not checked"),
        );
        let local_override_shadowing_remote = manifest["local_override_shadowing_remote"]
            .as_bool()
            .unwrap_or(false);
        let marker = if local_override_shadowing_remote {
            "!"
        } else if manifest["remote_update_error"].as_str().is_some() {
            "x"
        } else {
            " "
        };
        let _ = writeln!(
            out,
            "{marker} {agent:<9} {source:<14} active {active_version:<14} remote {remote_version:<14} {remote_result}"
        );
        if let Some(error) = manifest["remote_update_error"].as_str() {
            let _ = writeln!(out, "  {}", shown(error));
        } else if local_override_shadowing_remote {
            let _ = writeln!(out, "  local override shadows cached remote rules");
        } else if let Some(warning) = manifest["warning"].as_str() {
            let _ = writeln!(out, "  {}", shown(warning));
        }
    }
    out
}

pub(super) fn live_handoff_command() -> clap::Command {
    projection::command("live-handoff", ServerLiveHandoffProjection::arguments())
        .about("Hand off live panes to a new local server")
        .arg(
            // Fork: declared so --help lists it; `server_live_handoff` reads it
            // (https://gitea.cat-bluegill.ts.net/AC-forks/herdr-max/issues/231).
            clap::Arg::new("user_context")
                .long("user-context")
                .action(clap::ArgAction::SetTrue)
                .help("On macOS, move the new server to the per-user context, which survives a logout"),
        )
        .hide(true)
}

/// Fork: asks the new server to adopt the per-user macOS context, which
/// survives a logout. A CLI flag, not an API parameter: the importer reads it,
/// so it works whatever build the old server is
/// (https://gitea.cat-bluegill.ts.net/AC-forks/herdr-max/issues/226).
const USER_CONTEXT_FLAG: &str = "--user-context";

fn server_live_handoff(args: &[String]) -> std::io::Result<i32> {
    let user_context = args.iter().any(|arg| arg == USER_CONTEXT_FLAG);
    let args = args
        .iter()
        .filter(|arg| *arg != USER_CONTEXT_FLAG)
        .cloned()
        .collect::<Vec<_>>();
    let params = match parse_live_handoff_params(&args) {
        Ok(params) => params,
        Err(ParseError::Clap(error)) => return super::print_clap_error(&error),
        Err(ParseError::Usage(message)) => {
            named_eprintln!("{message}");
            return Ok(2);
        }
        Err(ParseError::Io(error)) => return Err(error),
    };

    if user_context && super::target::is_remote() {
        named_eprintln!("{USER_CONTEXT_FLAG} only applies to a server on this machine");
        return Ok(2);
    }
    #[cfg(unix)]
    let user_context_request = user_context
        .then(|| crate::server::handoff::request_user_context(&crate::session::data_dir()))
        .transpose()?;

    // Live handoff is itself a protocol-mismatch recovery path, so it must
    // reach the running server without the normal CLI compatibility guard.
    let response = super::send_request_unchecked(&Request {
        id: "cli:server:live-handoff".into(),
        method: Method::ServerLiveHandoff(params),
    });
    // The importer consumed the request at its start; a handoff that never
    // started must not leave it for a later one.
    #[cfg(unix)]
    if let Some(path) = user_context_request {
        let _ = std::fs::remove_file(path);
    }
    let response = response?;
    if response.get("error").is_some() {
        super::eprint_json(&response);
        return Ok(1);
    }

    named_eprintln!(
        "live handoff complete; server log: {}",
        crate::session::data_dir()
            .join("herdr-server.log")
            .display()
    );
    if user_context {
        report_server_macos_context(true);
    }
    Ok(0)
}

fn parse_live_handoff_params(args: &[String]) -> Result<ServerLiveHandoffParams, ParseError> {
    projection::parse(
        live_handoff_command().bin_name("herdr server live-handoff"),
        args,
        ServerLiveHandoffProjection::from_matches,
    )
}

fn print_server_help() {
    named_eprintln!("herdr server commands:");
    named_eprintln!("  herdr server                run as headless server");
    #[cfg(windows)]
    named_eprintln!("  herdr server --allow-unelevated-clients  allow ordinary same-account clients to control an elevated server");
    named_eprintln!("  herdr server stop           stop the running server via the API socket");
    named_eprintln!("  herdr server restart [--yes]  stop the server and start a fresh one from this terminal; windows reattach, agents resume");
    named_eprintln!(
        "  herdr server live-handoff [--user-context] [--force]  hand off live panes to a new local server; --force hands off with a popup open and ends its program"
    );
    named_eprintln!("  herdr server reload-config  reload config.toml in the running server");
    named_eprintln!(
        "  herdr server agent-manifests [--json]  show agent detection manifest status"
    );
    named_eprintln!("  herdr server update-agent-manifests [--json]  fetch and reload agent detection manifests");
    named_eprintln!("  herdr server reload-agent-manifests  reload agent detection manifests in the running server");
}

#[cfg(test)]
pub(in crate::cli) mod tests {
    use super::*;

    fn far_manifests_response() -> serde_json::Value {
        use crate::cli::target::FAR_CONTROLS as F;
        serde_json::json!({"result": {
            "last_check_unix": 5, "last_result": F,
            "manifests": [
                {"agent": F, "source_kind": F, "active_version": F,
                 "cached_remote_version": F, "remote_update_result": F,
                 "remote_update_error": F},
                {"agent": "claude", "warning": F}
            ]
        }})
    }

    /// `server agent-manifests` as printed, for the all-commands walk.
    pub(in crate::cli) fn walk_text() -> String {
        agent_manifest_status_text(&far_manifests_response())
    }

    #[test]
    fn a_remote_manifest_status_prints_escaped_and_a_local_one_raw() {
        use crate::cli::target::{as_remote, assert_escaped, FAR_CONTROLS};
        assert_escaped(&as_remote(walk_text));
        let local = walk_text();
        assert!(local.contains(&format!("result: {FAR_CONTROLS}")));
        assert!(local.contains(&format!("  {FAR_CONTROLS}")));
    }

    #[test]
    fn server_status_hint_points_at_the_status_command_and_keeps_the_flags() {
        let args = |values: &[&str]| -> Vec<String> {
            values.iter().map(|value| (*value).to_string()).collect()
        };

        assert_eq!(
            server_status_hint(&args(&[])),
            "herdr server has no status subcommand; use: herdr status server"
        );
        assert_eq!(
            server_status_hint(&args(&["--json"])),
            "herdr server has no status subcommand; use: herdr status server --json"
        );
    }

    #[test]
    fn update_agent_manifest_status_fetches_reloads_then_reads_status() {
        let mut methods = Vec::new();
        let response = update_agent_manifest_status(
            |request| {
                methods.push(request.method.clone());
                match &request.method {
                    Method::ServerReloadAgentManifests(_) => Ok(serde_json::json!({
                        "id": request.id,
                        "result": { "type": "agent_manifest_reload", "manifests": [] }
                    })),
                    Method::ServerAgentManifests(_) => Ok(serde_json::json!({
                        "id": request.id,
                        "result": {
                            "type": "agent_manifest_status",
                            "last_result": "checked",
                            "manifests": []
                        }
                    })),
                    _ => panic!("unexpected request"),
                }
            },
            || Ok(()),
        )
        .unwrap()
        .unwrap();

        assert_eq!(response["result"]["type"], "agent_manifest_status");
        assert_eq!(
            methods,
            vec![
                Method::ServerReloadAgentManifests(EmptyParams::default()),
                Method::ServerAgentManifests(EmptyParams::default())
            ]
        );
    }

    #[test]
    fn update_agent_manifest_status_skips_server_when_fetch_fails() {
        let response = update_agent_manifest_status(
            |_request| panic!("server should not be called after fetch failure"),
            || Err("network unavailable".to_string()),
        )
        .unwrap();

        assert_eq!(response, Err("network unavailable".to_string()));
        assert_eq!(
            agent_manifest_update_error_response("network unavailable")["error"]["code"],
            "agent_manifest_update_failed"
        );
    }

    #[test]
    fn update_agent_manifest_status_stops_after_reload_error() {
        let mut methods = Vec::new();
        let response = update_agent_manifest_status(
            |request| {
                methods.push(request.method.clone());
                Ok(serde_json::json!({
                    "id": request.id,
                    "error": {
                        "code": "reload_failed",
                        "message": "reload failed"
                    }
                }))
            },
            || Ok(()),
        )
        .unwrap()
        .unwrap();

        assert_eq!(response["error"]["code"], "reload_failed");
        assert_eq!(
            methods,
            vec![Method::ServerReloadAgentManifests(EmptyParams::default())]
        );
    }

    #[test]
    fn live_handoff_projection_preserves_defaults_and_stays_hidden() {
        assert_eq!(
            serde_json::to_value(parse_live_handoff_params(&[]).unwrap()).unwrap(),
            serde_json::json!({})
        );
        assert!(live_handoff_command().is_hide_set());
        let args = vec!["--help".into()];
        assert!(
            matches!(parse_live_handoff_params(&args), Err(ParseError::Clap(error)) if error.exit_code() == 0)
        );
        for values in [
            vec!["--expected-protocol", "bad"],
            vec!["--expected-protocol", "4294967296"],
            vec!["--import-exe"],
            vec!["--other", "value"],
        ] {
            let args = values.into_iter().map(String::from).collect::<Vec<_>>();
            assert!(parse_live_handoff_params(&args).is_err());
        }
    }

    #[test]
    fn live_handoff_params_parse_remote_update_fields() {
        let args = vec![
            "--import-exe".to_string(),
            "/home/me/.local/bin/herdr".to_string(),
            "--expected-protocol=9".to_string(),
            "--expected-version".to_string(),
            "0.6.2".to_string(),
        ];

        let params = parse_live_handoff_params(&args).expect("params");

        assert_eq!(
            params.import_exe.as_deref(),
            Some("/home/me/.local/bin/herdr")
        );
        assert_eq!(params.expected_protocol, Some(9));
        assert_eq!(params.expected_version.as_deref(), Some("0.6.2"));
    }

    #[test]
    fn live_handoff_force_flag_reaches_the_request_and_is_omitted_by_default() {
        let args = vec!["--force".to_string()];
        assert_eq!(
            serde_json::to_value(parse_live_handoff_params(&args).unwrap()).unwrap(),
            serde_json::json!({ "force": true })
        );
        assert!(live_handoff_command()
            .render_long_help()
            .to_string()
            .contains("--force"));
    }

    #[test]
    fn live_handoff_help_lists_the_user_context_flag_and_the_request_omits_it() {
        let help = live_handoff_command().render_long_help().to_string();
        assert!(help.contains("--user-context"), "{help}");
        let args = vec![USER_CONTEXT_FLAG.to_string()];
        assert_eq!(
            serde_json::to_value(parse_live_handoff_params(&args).unwrap()).unwrap(),
            serde_json::json!({})
        );
    }
}
