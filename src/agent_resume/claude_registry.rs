//! The session a running Claude process is on, from Claude Code's own
//! registry, `<claude config dir>/sessions/<pid>.json` (fork issue 511).
//!
//! The Claude hook reports the session on every event that carries one. When
//! no report arrives (the hook could not reach herdr), the pane has no session
//! to resume. Claude Code keeps this file current for each interactive
//! process, so the pane detector reads it for a Claude pane every couple of
//! minutes, and the app takes it only when the pane has no session at all.

use std::path::{Path, PathBuf};

/// The real file is well under 1 KiB.
const MAX_REGISTRY_BYTES: u64 = 64 * 1024;
/// How much earlier than the process a registry entry may say it started
/// before it counts as another process's that had the same pid.
const START_SKEW_MS: i64 = 5_000;

/// The session `<config_dir>/sessions/<pid>.json` names, when the entry is an
/// interactive CLI's (`entrypoint: cli`), belongs to `pid`, and was not
/// started before the process (`process_started_at_ms`, when known).
pub fn claude_registry_session(
    config_dir: &Path,
    pid: u32,
    process_started_at_ms: Option<i64>,
) -> Option<String> {
    let path = config_dir.join("sessions").join(format!("{pid}.json"));
    let file = std::fs::File::open(path).ok()?;
    if file.metadata().ok()?.len() > MAX_REGISTRY_BYTES {
        return None;
    }
    let entry: serde_json::Value = serde_json::from_reader(file).ok()?;
    registry_entry_session(&entry, pid, process_started_at_ms)
}

fn registry_entry_session(
    entry: &serde_json::Value,
    pid: u32,
    process_started_at_ms: Option<i64>,
) -> Option<String> {
    if entry.get("pid")?.as_u64()? != u64::from(pid) || entry.get("entrypoint")?.as_str()? != "cli"
    {
        return None;
    }
    let entry_started = entry.get("startedAt").and_then(serde_json::Value::as_i64);
    if let (Some(entry_started), Some(process_started)) = (entry_started, process_started_at_ms) {
        if entry_started < process_started - START_SKEW_MS {
            return None;
        }
    }
    let session_id = entry.get("sessionId")?.as_str()?;
    super::AgentSessionRef::id(session_id).map(|session_ref| session_ref.value)
}

/// The config directory the Claude process `pid` runs with: its own
/// `CLAUDE_CONFIG_DIR` when absolute, else `~/.claude`, as Claude Code
/// resolves it.
pub fn claude_process_config_dir(pid: u32) -> Option<PathBuf> {
    crate::platform::process_env_var(pid, "CLAUDE_CONFIG_DIR")
        .filter(|dir| Path::new(dir).is_absolute())
        .map(PathBuf::from)
        .or_else(|| crate::config::home_env().map(|home| PathBuf::from(home).join(".claude")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn entry(pid: u32, entrypoint: &str, session: &str) -> serde_json::Value {
        json!({
            "pid": pid,
            "sessionId": session,
            "entrypoint": entrypoint,
            "kind": "interactive",
            "startedAt": 1_000_000,
        })
    }

    #[test]
    fn an_interactive_entry_for_the_same_pid_names_its_session() {
        assert_eq!(
            registry_entry_session(&entry(42, "cli", "b1de0eec"), 42, Some(999_000)).as_deref(),
            Some("b1de0eec")
        );
    }

    #[test]
    fn another_pid_or_a_non_cli_entry_names_nothing() {
        assert_eq!(
            registry_entry_session(&entry(43, "cli", "s"), 42, None),
            None
        );
        assert_eq!(
            registry_entry_session(&entry(42, "sdk-ts", "s"), 42, None),
            None
        );
        assert_eq!(registry_entry_session(&json!({"pid": 42}), 42, None), None);
    }

    #[test]
    fn an_entry_older_than_the_process_is_a_reused_pid() {
        assert_eq!(
            registry_entry_session(
                &entry(42, "cli", "s"),
                42,
                Some(1_000_000 + START_SKEW_MS + 1)
            ),
            None
        );
        assert_eq!(
            registry_entry_session(&entry(42, "cli", "s"), 42, Some(1_000_000 + START_SKEW_MS))
                .as_deref(),
            Some("s")
        );
    }

    #[test]
    fn an_invalid_session_id_names_nothing() {
        assert_eq!(
            registry_entry_session(&entry(42, "cli", ""), 42, None),
            None
        );
        assert_eq!(
            registry_entry_session(&entry(42, "cli", "a\nb"), 42, None),
            None
        );
    }

    #[test]
    fn the_session_is_read_from_the_sessions_folder() {
        let dir =
            std::env::temp_dir().join(format!("herdr-claude-registry-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("sessions")).unwrap();
        std::fs::write(
            dir.join("sessions").join("42.json"),
            entry(42, "cli", "s511").to_string(),
        )
        .unwrap();
        let found = claude_registry_session(&dir, 42, None);
        let missing = claude_registry_session(&dir, 43, None);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(found.as_deref(), Some("s511"));
        assert_eq!(missing, None);
    }
}
