//! File-only check that an agent's own config still registers the herdr hook.
//!
//! A hook script with a current version marker is useless when the agent's
//! settings no longer point at it (a dotfiles sync, a settings reset, a
//! restored backup). These checks read the same file the installer edits and
//! never spawn a subprocess.

use std::fs;
use std::path::Path;

use base64::Engine;
use serde_json::Value;

use super::command::hook_command;
use super::config_edit::{
    build_codex_config_with_hooks, ensure_hermes_plugin_enabled, kimi_hook_table,
};
use super::KIMI_HOOK_EVENTS;
use crate::api::schema::IntegrationTarget;

/// Whether the agent's config registers the hook installed at `hook_path`.
/// Targets that discover their extension by directory (no registration file)
/// always report true.
pub(super) fn hook_registered(target: IntegrationTarget, hook_path: &Path) -> bool {
    let hooks_subdir_root = || hook_path.parent().and_then(Path::parent);
    let json_in = |dir: Option<&Path>, file: &str| {
        dir.is_some_and(|dir| json_file_registers_hook(&dir.join(file), hook_path, target))
    };
    match target {
        IntegrationTarget::Claude
        | IntegrationTarget::Copilot
        | IntegrationTarget::Droid
        | IntegrationTarget::Qodercli
        | IntegrationTarget::Qwen => json_in(hooks_subdir_root(), "settings.json"),
        IntegrationTarget::Mastracode | IntegrationTarget::AntigravityCli => {
            json_in(hooks_subdir_root(), "hooks.json")
        }
        // Codex runs hooks only with `[features] hooks = true` in config.toml.
        IntegrationTarget::Codex => {
            json_in(hook_path.parent(), "hooks.json")
                && hook_path
                    .parent()
                    .is_some_and(|dir| codex_config_enables_hooks(&dir.join("config.toml")))
        }
        IntegrationTarget::Cursor => json_in(hook_path.parent(), "hooks.json"),
        IntegrationTarget::Devin => json_in(hook_path.parent(), "config.json"),
        IntegrationTarget::Kimi => hooks_subdir_root()
            .is_some_and(|dir| kimi_config_registers_hook(&dir.join("config.toml"), hook_path)),
        // <hermes>/plugins/herdr-agent-state/__init__.py
        IntegrationTarget::Hermes => hook_path
            .ancestors()
            .nth(3)
            .is_some_and(|dir| hermes_config_enables_plugin(&dir.join("config.yaml"))),
        IntegrationTarget::Pi
        | IntegrationTarget::Omp
        | IntegrationTarget::Opencode
        | IntegrationTarget::Kilo
        | IntegrationTarget::Grok => true,
    }
}

/// Looks for the hook command among the file's registrations only: the
/// `hooks` object, or the whole file for targets whose file is that object.
/// A file that is not strict JSON is not registered: the installer cannot
/// read it either, so `herdr integration install` reports the parse error.
fn json_file_registers_hook(
    config_path: &Path,
    hook_path: &Path,
    target: IntegrationTarget,
) -> bool {
    let Some(value) = fs::read_to_string(config_path)
        .ok()
        .and_then(|content| serde_json::from_str::<Value>(&content).ok())
    else {
        return false;
    };
    let registrations = match target {
        IntegrationTarget::Mastracode | IntegrationTarget::AntigravityCli => Some(&value),
        _ => value.get("hooks"),
    };
    registrations.is_some_and(|hooks| json_has_hook_command(hooks, hook_path))
}

pub(super) fn json_has_hook_command(value: &Value, hook_path: &Path) -> bool {
    match value {
        Value::String(text) => command_invokes_hook(text, hook_path),
        Value::Array(items) => items
            .iter()
            .any(|item| json_has_hook_command(item, hook_path)),
        Value::Object(map) => map
            .values()
            .any(|item| json_has_hook_command(item, hook_path)),
        _ => false,
    }
}

/// True when `command` runs the hook script, directly or as a PowerShell
/// `-EncodedCommand` payload (how Windows registers some targets).
fn command_invokes_hook(command: &str, hook_path: &Path) -> bool {
    if command.contains(&hook_command(hook_path, None)) {
        return true;
    }
    let Some((_, rest)) = command.split_once("-EncodedCommand ") else {
        return false;
    };
    let Some(encoded) = rest.split_whitespace().next() else {
        return false;
    };
    let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(encoded) else {
        return false;
    };
    let utf16 = bytes
        .chunks_exact(2)
        .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
        .collect::<Vec<_>>();
    let Ok(script) = String::from_utf16(&utf16) else {
        return false;
    };
    script.contains(&hook_path.display().to_string().replace('\'', "''"))
}

fn kimi_config_registers_hook(config_path: &Path, hook_path: &Path) -> bool {
    let Ok(content) = fs::read_to_string(config_path) else {
        return false;
    };
    let content = content.replace("\r\n", "\n");
    KIMI_HOOK_EVENTS.iter().all(|(event, matcher, action)| {
        content.contains(&kimi_hook_table(event, *matcher, hook_path, action))
    })
}

fn codex_config_enables_hooks(config_path: &Path) -> bool {
    fs::read_to_string(config_path)
        .is_ok_and(|content| build_codex_config_with_hooks(&content) == content)
}

fn hermes_config_enables_plugin(config_path: &Path) -> bool {
    fs::read_to_string(config_path)
        .is_ok_and(|content| ensure_hermes_plugin_enabled(&content) == content)
}
