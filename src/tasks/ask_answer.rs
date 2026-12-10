//! ac's done and not-doing on their own task rows (fork issue 241, task 3.8).
//!
//! The server never writes the asks bucket and never holds the relay
//! credential. It runs the gestore's `asks.py task-answer` on this Mac and
//! passes on what that prints. The child gets a FIXED environment built from
//! nothing (contracts v0.8 § 2.5): no `NATS_*`, so asks.py reads the relay env
//! file itself and never herdr's read-only credential, and no `GESTORE_ASKS_*`
//! that a pane, a test or the shell that started the server could have leaked
//! in. Everything here runs on a worker thread, never on the server loop.

use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use serde::Deserialize;

use crate::api::schema::AskTaskAnswer;

/// How long asks.py may take: it opens a NATS connection, reads the row and
/// writes it, and its own connect timeout is 3 s.
pub(crate) const CHILD_TIMEOUT: Duration = Duration::from_secs(20);
/// At most this many children at once.
const MAX_IN_FLIGHT: usize = 2;
/// What is kept of a child's output.
const OUTPUT_MAX_BYTES: u64 = 64 * 1024;
const ERROR_MAX_CHARS: usize = 300;
/// Where asks.py is when `[tasks] asks_py` is empty, under the home folder.
pub(crate) const DEFAULT_ASKS_PY: &str = "_sync/dev/CONTEXT/SKILLS/gestore/asks.py";

static IN_FLIGHT: AtomicUsize = AtomicUsize::new(0);

/// One answer to give or take back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AnswerCall {
    pub key: String,
    pub answer: AskTaskAnswer,
    pub take_back: bool,
    pub fingerprint: String,
    /// Which herdr client the key came from.
    pub client: String,
}

/// How a call ended: the `state` of `ResponseResult::AskTaskAnswered`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AnswerOutcome {
    pub state: &'static str,
    pub error: Option<String>,
    pub answer: Option<String>,
}

impl AnswerOutcome {
    fn failed(state: &'static str, error: impl Into<String>) -> Self {
        Self {
            state,
            error: Some(error.into()),
            answer: None,
        }
    }
}

/// A key as asks.py names rows: `<gestore>.<id>`, never an option.
pub(crate) fn valid_key(key: &str) -> bool {
    !key.is_empty()
        && key.len() <= 200
        && key.contains('.')
        && !key.starts_with(['-', '.'])
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// A fingerprint as asks.py writes it: lowercase hex.
pub(crate) fn valid_fingerprint(fingerprint: &str) -> bool {
    !fingerprint.is_empty()
        && fingerprint.len() <= 64
        && fingerprint
            .chars()
            .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
}

/// The one environment the child gets. Built from nothing, so whatever the
/// server's own environment holds never reaches it. asks.py needs the program
/// search path to find `uv` (its shebang), `HOME` for the relay env file and
/// the uv cache, and a UTF-8 locale for its JSON.
pub(crate) fn child_env(home: &Path) -> Vec<(&'static str, OsString)> {
    let mut path = OsString::from("/opt/homebrew/bin:/usr/local/bin:");
    path.push(home.join(".local/bin"));
    path.push(":/usr/bin:/bin:/usr/sbin:/sbin");
    vec![
        ("PATH", path),
        ("HOME", home.as_os_str().to_owned()),
        ("LANG", "en_US.UTF-8".into()),
        ("PYTHONIOENCODING", "utf-8".into()),
    ]
}

/// The argv after the script: `task-answer <key> <answer> ...`.
fn child_args(call: &AnswerCall) -> Vec<String> {
    let mut args = vec![
        "task-answer".to_owned(),
        call.key.clone(),
        match call.answer {
            AskTaskAnswer::Done => "done",
            AskTaskAnswer::NotDoing => "not-doing",
        }
        .to_owned(),
    ];
    if call.take_back {
        args.push("--take-back".to_owned());
    }
    args.extend([
        "--fingerprint".to_owned(),
        call.fingerprint.clone(),
        "--via".to_owned(),
        "herdr".to_owned(),
        "--client".to_owned(),
        call.client.clone(),
    ]);
    args
}

/// Where asks.py is: the configured path with a leading `~/` opened, or the
/// default under `home`.
pub(crate) fn script_path(configured: &str, home: &Path) -> PathBuf {
    let configured = configured.trim();
    if configured.is_empty() {
        return home.join(DEFAULT_ASKS_PY);
    }
    match configured.strip_prefix("~/") {
        Some(rest) => home.join(rest),
        None => PathBuf::from(configured),
    }
}

#[derive(Deserialize)]
struct ChildJson {
    #[serde(default)]
    state: String,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    answer: Option<String>,
}

/// Read one capped stream on its own thread, so a full pipe never stalls the
/// child.
fn drain<R: Read + Send + 'static>(stream: R) -> std::sync::mpsc::Receiver<String> {
    let (tx, rx) = std::sync::mpsc::channel();
    let spawned = std::thread::Builder::new()
        .name("herdr-ask-answer-read".into())
        .spawn(move || {
            let mut bytes = Vec::new();
            let _ = stream.take(OUTPUT_MAX_BYTES).read_to_end(&mut bytes);
            let _ = tx.send(String::from_utf8_lossy(&bytes).into_owned());
        });
    if let Err(err) = spawned {
        tracing::warn!(err = %err, "could not read the output of asks.py");
    }
    rx
}

fn one_line(text: &str) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .rfind(|line| !line.is_empty())
        .unwrap_or("");
    line.chars()
        .filter(|c| !c.is_control())
        .take(ERROR_MAX_CHARS)
        .collect()
}

/// Run `asks.py task-answer` once and say how it ended. Blocks up to
/// `timeout`: call it from a worker thread.
pub(crate) fn run(
    script: &Path,
    home: &Path,
    call: &AnswerCall,
    timeout: Duration,
) -> AnswerOutcome {
    let mut command = Command::new(script);
    command
        .args(child_args(call))
        .env_clear()
        .envs(child_env(home))
        .current_dir(std::env::temp_dir())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(err) => {
            tracing::warn!(script = %script.display(), err = %err, "could not start asks.py");
            return AnswerOutcome::failed(
                "failed",
                format!("could not start {}: {err}", script.display()),
            );
        }
    };
    let stdout = child.stdout.take().map(drain);
    let stderr = child.stderr.take().map(drain);
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if Instant::now() >= deadline => break None,
            Ok(None) => std::thread::sleep(Duration::from_millis(25)),
            Err(err) => {
                let _ = child.kill();
                let _ = child.wait();
                return AnswerOutcome::failed("failed", format!("asks.py: {err}"));
            }
        }
    };
    let Some(status) = status else {
        let _ = child.kill();
        let _ = child.wait();
        return AnswerOutcome::failed("timeout", "asks.py did not answer in time");
    };
    // The readers end with the pipes; a grandchild that kept one open must
    // not hold this thread.
    let grace = Duration::from_secs(2);
    let out = stdout
        .and_then(|rx| rx.recv_timeout(grace).ok())
        .unwrap_or_default();
    let err = stderr
        .and_then(|rx| rx.recv_timeout(grace).ok())
        .unwrap_or_default();
    outcome_of(status.code(), &out, &err)
}

/// What an exit code, the JSON line and the error text say together.
fn outcome_of(code: Option<i32>, stdout: &str, stderr: &str) -> AnswerOutcome {
    let json = stdout
        .lines()
        .rev()
        .find_map(|line| serde_json::from_str::<ChildJson>(line.trim()).ok());
    let said = json
        .as_ref()
        .and_then(|json| json.error.as_deref().filter(|e| !e.is_empty()))
        .map(one_line)
        .filter(|text| !text.is_empty())
        .unwrap_or_else(|| one_line(stderr));
    let answer = json.as_ref().and_then(|json| json.answer.clone());
    let state = match (code, json.as_ref().map(|json| json.state.as_str())) {
        (Some(0), Some("saved")) => "saved",
        (Some(0), Some("taken_back")) => "taken_back",
        (Some(0), _) => {
            return AnswerOutcome::failed("failed", "asks.py answered in a form not understood")
        }
        (Some(5), _) => "conflict",
        (Some(3), _) => "bus_down",
        (Some(2), _) => "refused",
        _ => "failed",
    };
    AnswerOutcome {
        state,
        error: (!matches!(state, "saved" | "taken_back")).then(|| {
            if said.is_empty() {
                format!(
                    "asks.py ended with {}",
                    code.map_or("a signal".to_owned(), |c| c.to_string())
                )
            } else {
                said
            }
        }),
        answer,
    }
}

/// Take a place among the children allowed at once. `None` when they are all
/// taken; the place frees when the guard drops.
pub(crate) fn take_place() -> Option<Place> {
    let taken = IN_FLIGHT.fetch_add(1, Ordering::SeqCst);
    if taken >= MAX_IN_FLIGHT {
        IN_FLIGHT.fetch_sub(1, Ordering::SeqCst);
        return None;
    }
    Some(Place(()))
}

#[derive(Debug)]
pub(crate) struct Place(());

impl Drop for Place {
    fn drop(&mut self) {
        IN_FLIGHT.fetch_sub(1, Ordering::SeqCst);
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn call() -> AnswerCall {
        AnswerCall {
            key: "gestore-lab.t1210-01".into(),
            answer: AskTaskAnswer::NotDoing,
            take_back: false,
            fingerprint: "0123456789abcdef".into(),
            client: "herdr-client-3".into(),
        }
    }

    /// A stand-in asks.py: writes what it was given to files next to it, then
    /// prints what its first line of `reply` says and exits with its code.
    fn stand_in(dir: &Path, reply: &str, code: i32) -> PathBuf {
        let script = dir.join("asks.py");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\nenv > \"$HOME/child.env\"\nprintf '%s\\n' \"$@\" > \"$HOME/child.args\"\n\
                 echo '{reply}'\necho 'stderr words' >&2\nexit {code}\n"
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        script
    }

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("herdr-ask-answer-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn ask_answer_child_env_is_fixed() {
        let home = scratch("env");
        // Everything the server's own environment could hold.
        for leaked in [
            "NATS_URL",
            "NATS_USER",
            "NATS_PASSWORD",
            "NATS_JS_DOMAIN",
            "NATS_INBOX_PREFIX",
            "GESTORE_ASKS_NATS_ENV",
            "GESTORE_ASKS_BUCKET",
            "GESTORE_ASKS_HOST",
            "GESTORE_ASKS_STATE",
            "GESTORE_ASKS_ASSUME_CLIENT",
            "HERDR_SOCKET_PATH",
            "SECRET_FROM_THE_SERVER",
        ] {
            std::env::set_var(leaked, "leaked-value");
        }
        let script = stand_in(
            &home,
            r#"{"state": "saved", "key": "gestore-lab.t1210-01", "error": null, "answer": "not doing"}"#,
            0,
        );
        let outcome = run(&script, &home, &call(), Duration::from_secs(10));
        assert_eq!(outcome.state, "saved");
        assert_eq!(outcome.answer.as_deref(), Some("not doing"));

        let env = std::fs::read_to_string(home.join("child.env")).unwrap();
        let mut names: Vec<&str> = env
            .lines()
            .filter_map(|line| line.split_once('=').map(|(name, _)| name))
            .collect();
        names.sort_unstable();
        // The shell the stand-in runs under may add PWD, SHLVL and `_`; nothing else.
        names.retain(|name| !matches!(*name, "PWD" | "SHLVL" | "_" | "OLDPWD"));
        let mut allowed: Vec<&str> = child_env(&home).iter().map(|(name, _)| *name).collect();
        allowed.sort_unstable();
        assert_eq!(names, allowed);
        assert!(!env.contains("leaked-value"), "{env}");
        assert!(
            !env.contains("NATS_") && !env.contains("GESTORE_ASKS_"),
            "{env}"
        );
        assert!(env.contains(&format!("HOME={}", home.display())));

        let args = std::fs::read_to_string(home.join("child.args")).unwrap();
        assert_eq!(
            args.lines().collect::<Vec<_>>(),
            [
                "task-answer",
                "gestore-lab.t1210-01",
                "not-doing",
                "--fingerprint",
                "0123456789abcdef",
                "--via",
                "herdr",
                "--client",
                "herdr-client-3",
            ]
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_take_back_passes_its_flag_and_a_refusal_keeps_the_tools_words() {
        let home = scratch("refused");
        let script = stand_in(
            &home,
            r#"{"state": "refused", "error": "refused: nothing to take back"}"#,
            2,
        );
        let mut taking = call();
        taking.take_back = true;
        taking.answer = AskTaskAnswer::Done;
        let outcome = run(&script, &home, &taking, Duration::from_secs(10));
        assert_eq!(outcome.state, "refused");
        assert!(outcome
            .error
            .as_deref()
            .unwrap()
            .contains("nothing to take back"));
        let args = std::fs::read_to_string(home.join("child.args")).unwrap();
        assert!(args.lines().any(|arg| arg == "--take-back"), "{args}");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn exit_codes_map_to_the_states_the_panel_words() {
        let json = |state: &str| format!(r#"{{"state": "{state}", "error": "why"}}"#);
        assert_eq!(outcome_of(Some(5), &json("conflict"), "").state, "conflict");
        assert_eq!(outcome_of(Some(3), "", "bus unreachable").state, "bus_down");
        assert_eq!(outcome_of(Some(2), "", "refused: no").state, "refused");
        assert_eq!(outcome_of(Some(1), "", "boom").state, "failed");
        assert_eq!(outcome_of(None, "", "").state, "failed");
        // Exit 0 without the JSON is not a saved answer.
        assert_eq!(outcome_of(Some(0), "ok", "").state, "failed");
        assert_eq!(
            outcome_of(Some(0), &json("taken_back"), "").state,
            "taken_back"
        );
        assert_eq!(outcome_of(Some(0), &json("saved"), "").error, None);
        // Exit 5 with a "saved" line is still a conflict.
        assert_eq!(outcome_of(Some(5), &json("saved"), "").state, "conflict");
    }

    #[test]
    fn a_child_that_hangs_is_killed_at_the_timeout() {
        let home = scratch("hang");
        let script = home.join("asks.py");
        std::fs::write(&script, "#!/bin/sh\nexec sleep 30\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let started = Instant::now();
        let outcome = run(&script, &home, &call(), Duration::from_millis(300));
        assert_eq!(outcome.state, "timeout");
        assert!(started.elapsed() < Duration::from_secs(5));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_missing_script_is_a_failure_not_a_panic() {
        let home = scratch("missing");
        let outcome = run(
            &home.join("nope.py"),
            &home,
            &call(),
            Duration::from_secs(1),
        );
        assert_eq!(outcome.state, "failed");
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn keys_and_fingerprints_cannot_smuggle_an_option() {
        assert!(valid_key("gestore-lab.t1210-01"));
        assert!(valid_key("gestore-lab.wl.12"));
        for bad in [
            "",
            "--take-back",
            "-x.y",
            "nodot",
            "a b.c",
            "a.b\n",
            ".x",
            "a;b.c",
        ] {
            assert!(!valid_key(bad), "{bad:?}");
        }
        assert!(valid_fingerprint("0123456789abcdef"));
        for bad in ["", "--via", "ABC", "12 34", "xyz"] {
            assert!(!valid_fingerprint(bad), "{bad:?}");
        }
    }

    #[test]
    fn the_script_path_opens_a_tilde_and_defaults_under_home() {
        let home = Path::new("/home/ac");
        assert_eq!(script_path("", home), home.join(DEFAULT_ASKS_PY));
        assert_eq!(script_path("~/bin/asks.py", home), home.join("bin/asks.py"));
        assert_eq!(
            script_path("/opt/asks.py", home),
            PathBuf::from("/opt/asks.py")
        );
    }

    #[test]
    fn only_a_few_children_run_at_once() {
        let first = take_place().unwrap();
        let second = take_place().unwrap();
        assert!(take_place().is_none());
        drop(first);
        assert!(take_place().is_some());
        drop(second);
    }
}
