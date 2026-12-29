//! A superspace whose rows go without the name of their machine (fork issue 658).

use super::ghosts::{text, Window, LAB, MERGED, PER_HOST};
use super::superspaces::{choose, config, start, window, with};
use super::*;
use crate::client::shell::ghosts::HOLD;
use crate::client::shell::preferences;
use crate::config::{AgentSidebarToken, SpacesGroupingConfig};

/// `site` has agents on two machines, `lab` is one machine.
const HIDDEN: &str = r#"
[[superspaces]]
name = "site"
folder = "~/dev/site"
hide_machine = true

[[superspaces]]
name = "lab"
machine = "lab"
hide_machine = true
"#;

fn hidden(grouping: SpacesGroupingConfig) -> Config {
    named(with(config(grouping), HIDDEN))
}

fn named(mut config: Config) -> Config {
    config.ui.sidebar.agents.rows =
        vec![vec![AgentSidebarToken::Machine, AgentSidebarToken::Agent]];
    config
}

/// The names of the spaces, and of the agents, whose rows say `Lab` or `Local`.
fn with_machine(window: &mut Window) -> (Vec<String>, Vec<String>) {
    let spaces = window.space_names();
    let agents = window.agent_names();
    let frame = window.draw();
    let says = |rect| {
        let row = text(&frame, rect);
        row.contains("Lab") || row.contains("Local")
    };
    let spaces = spaces.into_iter().filter(|name| says(window.space(name)));
    let spaces = spaces.collect();
    let agents = agents.into_iter().filter(|name| says(window.agent(name)));
    (spaces, agents.collect())
}

fn none() -> (Vec<String>, Vec<String>) {
    Default::default()
}

fn menu(window: &mut Window, name: &str) -> Vec<String> {
    let choice = (name != "all").then(|| name.to_owned());
    window.state.open_superspace_context_menu(choice, (1, 1));
    let Some(ClientShellOverlay::ContextMenu(menu)) = &window.state.overlay else {
        panic!("no menu");
    };
    let items = menu.items();
    items.iter().map(|item| item.label.to_string()).collect()
}

#[test]
fn the_rows_of_its_one_machine_have_no_name_in_both_lists() {
    let mut window = window(&hidden(MERGED));
    let all = with_machine(&mut window);
    assert_eq!((all.0.len(), all.1.len()), (6, 6), "all has the names");
    choose(&mut window, "lab");
    assert_eq!(window.space_names().len(), LAB.len());
    assert_eq!(window.agent_names().len(), LAB.len());
    assert_eq!(with_machine(&mut window), none());
    choose(&mut window, "all");
    assert_eq!(with_machine(&mut window), all);

    // A ghost has no name either: the machine is still the only one.
    choose(&mut window, "lab");
    window.lose();
    window.wait(HOLD);
    assert_eq!(window.agent_names().len(), LAB.len());
    assert_eq!(with_machine(&mut window), none());
}

#[test]
fn with_two_machines_the_names_are_there() {
    let mut window = window(&hidden(MERGED));
    choose(&mut window, "site");
    let (spaces, mut agents) = with_machine(&mut window);
    agents.sort();
    assert_eq!(
        (spaces.len(), agents),
        (2, vec!["builder".into(), "writer".into()])
    );

    // The one on this machine goes away: one machine is left.
    let mut snapshot = window.state.endpoints[0]
        .snapshot
        .clone()
        .expect("snapshot");
    snapshot
        .panes
        .iter_mut()
        .for_each(|pane| pane.cwd = Some("/tmp".into()));
    window.state.set_snapshot(snapshot);
    assert_eq!(window.agent_names(), ["builder"]);
    assert_eq!(with_machine(&mut window), none());
}

#[test]
fn a_pinned_space_of_another_machine_keeps_its_name() {
    let mut config = hidden(MERGED);
    config.ui.sidebar.spaces.zero = Some("reviewer".into());
    let mut window = window(&config);
    let mut snapshot = window.state.endpoints[0]
        .snapshot
        .clone()
        .expect("snapshot");
    let facts = snapshot.resource_facts.as_mut().expect("facts");
    facts.workspace_pins = Some([("space_reviewer".to_owned(), 1)].into_iter().collect());
    // The project has agents on the other machine only.
    snapshot
        .panes
        .iter_mut()
        .for_each(|pane| pane.cwd = Some("/tmp".into()));
    window.state.set_snapshot(snapshot);
    choose(&mut window, "site");
    assert_eq!(window.space_names(), ["reviewer", "builder"]);
    assert_eq!(with_machine(&mut window), (vec!["reviewer".into()], vec![]));
}

#[test]
fn a_search_finds_everywhere_so_its_results_have_the_name() {
    let mut config = hidden(MERGED);
    config.ui.sidebar_search = true;
    let mut window = window(&config);
    choose(&mut window, "lab");
    window.draw();
    window
        .state
        .open_sidebar_search(&mut ClientShellInput::default());
    window.state.handle_input_bytes(b"er");
    assert!(window.state.sidebar_search().is_some());
    let (spaces, agents) = with_machine(&mut window);
    assert!(spaces.contains(&"reviewer".into()), "{spaces:?}");
    assert!(spaces.contains(&"waiter".into()), "{spaces:?}");
    assert!(agents.contains(&"waiter".into()), "{agents:?}");
}

#[test]
fn the_row_of_a_machine_keeps_its_name() {
    let mut window = window(&hidden(PER_HOST));
    choose(&mut window, "lab");
    assert!(window.machine_row().expect("row").contains("Lab"));
    assert_eq!(with_machine(&mut window), none());
}

#[test]
fn the_menu_hides_it_and_shows_it_again() {
    let mut window = window(&named(config(MERGED)));
    assert_eq!(menu(&mut window, "all"), ["Icon & colour..."]);
    choose(&mut window, "lab");
    let shown = with_machine(&mut window);
    assert_eq!((shown.0.len(), shown.1.len()), (4, 4));
    for (label, rows) in [("Hide machine name", none()), ("Show machine name", shown)] {
        assert_eq!(menu(&mut window, "lab"), ["Icon & colour...", label]);
        window.state.handle_input_bytes(b"\x1b[B");
        window.state.handle_input_bytes(b"\r");
        assert!(window.state.overlay.is_none());
        assert_eq!(with_machine(&mut window), rows, "{label}");
    }
}

#[test]
fn the_choice_is_kept_and_wins_over_the_table() {
    let path = std::env::temp_dir().join(format!(
        "herdr-superspace-machine-{}.json",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path);
    let start = |config: &Config| {
        start(ClientShellConfig::from_config(config).with_preferences_path(path.clone()))
    };
    let kept = || {
        let kept = preferences::load(&path).expect("preferences");
        kept.superspace_hidden_machines
    };
    let toggle = |window: &mut Window| {
        let mut outcome = ClientShellInput::default();
        let choice = Some("lab".to_owned());
        window.state.toggle_superspace_machine(choice, &mut outcome);
    };
    let config = hidden(MERGED);
    let mut first = start(&config);
    choose(&mut first, "lab");
    toggle(&mut first);
    assert_eq!(with_machine(&mut first).1.len(), 4);
    assert_eq!(
        kept().into_iter().collect::<Vec<_>>(),
        [("lab".into(), false)]
    );
    let mut second = start(&config);
    assert_eq!(with_machine(&mut second).1.len(), 4, "the next window");
    // The same as the table is no choice.
    toggle(&mut second);
    assert!(kept().is_empty());
    assert_eq!(with_machine(&mut second), none());
    std::fs::remove_file(path).expect("remove preferences");
}
