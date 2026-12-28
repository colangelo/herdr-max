//! The window as it is without superspaces and ghosts (fork issue 630).
//!
//! Each scene is a text file in `scenes/`. A step that adds one of these
//! features may not change a scene while the feature is off. When a scene
//! changes on purpose, write the files again with
//! `HERDR_WRITE_SCENES=1` and read the difference before committing it.

use std::fmt::Write as _;

use super::background_order::machine;
use super::*;
use crate::client::endpoint::{ProfileId, SavedSshEndpoint};
use crate::config::{AgentPanelSortConfig, SortMotionConfig, SpacesGroupingConfig};

fn config() -> Config {
    let mut config = Config::default();
    config.ui.sidebar_width = 36;
    config.ui.sort_motion = SortMotionConfig::Instant;
    config
}

fn saved(id: char, label: &str) -> SavedSshEndpoint {
    SavedSshEndpoint {
        id: ProfileId::parse(id.to_string().repeat(32)).expect("id"),
        label: label.into(),
        target: format!("dev@{}.example", label.to_lowercase()),
        session: "agents".into(),
        enabled: true,
    }
}

/// This machine and two saved ones: `Build` answers, `Lab` did and no longer does.
fn three_machines(config: &Config) -> ClientShellState {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(config));
    let (build, lab) = (saved('a', "Build"), saved('b', "Lab"));
    let build_id = ClientEndpointId::Ssh(build.id.clone());
    let lab_id = ClientEndpointId::Ssh(lab.id.clone());
    state.set_endpoint_catalog(&[build, lab]);
    state.set_snapshot(Box::new(machine(
        "boot-1",
        &[
            ("website", AgentStatus::Idle, 1),
            ("reviewer", AgentStatus::Working, 2),
            ("notes", AgentStatus::Blocked, 3),
        ],
        "",
    )));
    state.set_pane_surface(surface());
    for (id, boot, agents) in [
        (
            &build_id,
            "boot-2",
            [
                ("compiler", AgentStatus::Working, 1),
                ("website", AgentStatus::Done, 2),
            ],
        ),
        (
            &lab_id,
            "boot-3",
            [
                ("sensors", AgentStatus::Blocked, 1),
                ("backup", AgentStatus::Idle, 2),
            ],
        ),
    ] {
        state.set_endpoint_status(id, ClientEndpointStatus::Online);
        state.set_endpoint_snapshot(id, Box::new(machine(boot, &agents, "")));
    }
    state.set_endpoint_status(&lab_id, ClientEndpointStatus::Reconnecting);
    state
}

/// The text of a frame, then its colours: one letter per look, with a list of
/// what each letter stands for.
fn written(frame: &FrameData) -> String {
    let width = usize::from(frame.width);
    let mut out = String::new();
    for row in frame.cells.chunks(width) {
        let text: String = row.iter().map(|cell| cell.symbol.as_str()).collect();
        writeln!(out, "|{text}|").unwrap();
    }
    let mut looks = Vec::new();
    out.push('\n');
    for row in frame.cells.chunks(width) {
        out.push('|');
        for cell in row {
            let look = (cell.fg, cell.bg, cell.modifier);
            let index = looks
                .iter()
                .position(|known| *known == look)
                .unwrap_or_else(|| {
                    looks.push(look);
                    looks.len() - 1
                });
            let letter = u32::try_from(index)
                .ok()
                .and_then(|index| char::from_u32(u32::from('A') + index))
                .expect("letter");
            out.push(letter);
        }
        out.push_str("|\n");
    }
    out.push('\n');
    for (index, (fg, bg, modifier)) in looks.iter().enumerate() {
        let letter = char::from_u32(u32::from('A') + index as u32).expect("letter");
        writeln!(out, "{letter} fg {fg:08x} bg {bg:08x} mod {modifier:04x}").unwrap();
    }
    out
}

fn check(name: &str, state: &mut ClientShellState, cols: u16, rows: u16) {
    state.compose(cols, rows).expect("first frame");
    let shown = written(&state.compose(cols, rows).expect("frame"));
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src/client/shell/tests/scenes")
        .join(format!("{name}.txt"));
    if std::env::var_os("HERDR_WRITE_SCENES").is_some() {
        std::fs::write(&path, &shown).expect("write scene");
        return;
    }
    let kept = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("{}: {error}", path.display()))
        .replace("\r\n", "\n");
    if kept == shown {
        return;
    }
    let changed: Vec<String> = kept
        .lines()
        .zip(shown.lines())
        .filter(|(before, now)| before != now)
        .take(6)
        .map(|(before, now)| format!("- {before}\n+ {now}"))
        .collect();
    panic!(
        "the scene {name} is not today's window any more:\n{}",
        changed.join("\n")
    );
}

#[test]
fn spaces_by_machine() {
    let mut config = config();
    config.ui.spaces_grouping = SpacesGroupingConfig::PerHost;
    check("by-machine", &mut three_machines(&config), 100, 40);
}

#[test]
fn spaces_merged_and_agents_by_priority() {
    let mut config = config();
    config.ui.spaces_grouping = SpacesGroupingConfig::Merged;
    config.ui.agent_panel_sort = AgentPanelSortConfig::Priority;
    check("merged-priority", &mut three_machines(&config), 100, 40);
}

#[test]
fn a_short_window_that_scrolls() {
    let mut config = config();
    config.ui.spaces_grouping = SpacesGroupingConfig::Merged;
    check("short", &mut three_machines(&config), 100, 16);
}

#[test]
fn the_folded_sidebar() {
    let mut state = three_machines(&config());
    state.sidebar_collapsed = true;
    check("folded-sidebar", &mut state, 100, 30);
}

#[test]
fn a_narrow_window() {
    check("narrow", &mut three_machines(&config()), 40, 30);
}

#[test]
fn a_search() {
    let mut config = config();
    config.ui.sidebar_search = true;
    let mut state = three_machines(&config);
    state.compose(100, 40).expect("frame");
    // `prefix+ctrl+k`, then the word.
    state.handle_input_bytes(b"\x02\x0bweb");
    assert!(state.sidebar_search().is_some());
    check("search", &mut state, 100, 40);
}

#[test]
fn one_machine() {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&config()));
    state.set_snapshot(Box::new(machine(
        "boot-1",
        &[
            ("website", AgentStatus::Idle, 1),
            ("reviewer", AgentStatus::Done, 2),
        ],
        "",
    )));
    state.set_pane_surface(surface());
    check("one-machine", &mut state, 100, 30);
}
