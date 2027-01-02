//! The cases that are easy to get wrong, each picked from the comparison with
//! the sorts this module replaced. More of them are in `shell/tests`: number 0
//! and pins of several machines in `merged_spaces.rs`, the fold in `idle_fold.rs`.

use std::time::{Duration, Instant};

use super::motion::ListKey;
use super::*;
use crate::client::endpoint::{ProfileId, SavedSshEndpoint};
use crate::client::shell::tests::background_order::machine;
use crate::config::{AgentPanelSortConfig, SpacesGroupingConfig, WorkspaceSortConfig};
use crate::protocol::ClientShellWorktree;

mod prefix;

use AgentStatus::{Blocked, Idle, Working};

thread_local! {
    /// How many lists were sorted.
    pub(super) static SORTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

const SETTLE: Duration = Duration::from_millis(2000);
const STEP: Duration = Duration::from_millis(150);

/// Both lists by state, in motion, the spaces of all machines in one list.
fn config() -> Config {
    let mut config = Config::default();
    config.ui.agent_panel_sort = AgentPanelSortConfig::Priority;
    config.ui.workspace_sort = WorkspaceSortConfig::Priority;
    config.ui.spaces_grouping = SpacesGroupingConfig::Merged;
    config
}

/// The other machines of a window.
fn links(count: usize) -> Vec<SavedSshEndpoint> {
    let links = (1..=count).map(|at| SavedSshEndpoint {
        id: ProfileId::parse(at.to_string().repeat(32)).expect("id"),
        label: format!("Machine {at}"),
        target: format!("dev@machine{at}.example"),
        session: "agents".into(),
        enabled: true,
    });
    links.collect()
}

/// A window on these machines, all online, the first one active.
fn window(config: &Config, machines: &[ClientShellSnapshot]) -> ClientShellState {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(config));
    state.set_endpoint_catalog(&links(machines.len() - 1));
    for (at, snapshot) in machines.iter().enumerate() {
        let id = state.endpoints[at].endpoint_id.clone();
        state.set_endpoint_status(&id, ClientEndpointStatus::Online);
        state.set_endpoint_snapshot(&id, Box::new(snapshot.clone()));
    }
    state
}

fn update(state: &mut ClientShellState, at: usize, snapshot: &mut ClientShellSnapshot) {
    snapshot.revision += 1;
    let id = state.endpoints[at].endpoint_id.clone();
    state.set_endpoint_snapshot(&id, Box::new(snapshot.clone()));
}

fn agents(state: &ClientShellState) -> Vec<String> {
    let rows = state.lists().agents().rows.into_iter();
    rows.map(|row| row.agent.pane_id.clone()).collect()
}

/// The labels of every list of spaces, one after the other.
fn spaces(state: &ClientShellState) -> Vec<String> {
    let rows = state.lists().spaces().flat_map(|list| list.rows());
    rows.map(|row| row.workspace().label.clone()).collect()
}

fn set(snapshot: &mut ClientShellSnapshot, name: &str, status: AgentStatus, seq: u64) {
    let mut agents = snapshot.agents.iter_mut();
    let agent = agents.find(|agent| agent.pane_id == name).expect("agent");
    agent.agent_status = status;
    agent.state_change_seq = seq;
}

/// A pin lifts its own row and nothing else (fork issue 633).
#[test]
fn a_pin_on_one_machine_leaves_the_rest_in_one_order() {
    let here = [("a", Idle, 1), ("b", Blocked, 2), ("c", Working, 3)];
    let there = [("d", Working, 1), ("e", Idle, 2), ("f", Blocked, 3)];
    let mut machines = [machine("one", &here, ""), machine("two", &there, "")];
    let rest = ["f", "b", "d", "c", "e", "a"];
    let pin = |snapshot: &mut ClientShellSnapshot, pins: &[(&str, u64)]| {
        let facts = snapshot.resource_facts.get_or_insert_default();
        let pins = pins.iter().map(|(name, pin)| ((*name).to_owned(), *pin));
        facts.pane_pins = Some(pins.collect());
    };
    assert_eq!(agents(&window(&config(), &machines)), rest);

    pin(&mut machines[1], &[("e", 1)]);
    let mut state = window(&config(), &machines);
    assert_eq!(agents(&state), ["e", "f", "b", "d", "c", "a"]);
    // Without a sort the others keep the order of the machines.
    state.config.agent_panel_sort = AgentPanelSortConfig::Spaces;
    assert_eq!(agents(&state), ["e", "a", "b", "c", "d", "f"]);

    // The pins of the first machine come first, each machine's in its pin order.
    pin(&mut machines[0], &[("a", 8), ("c", 7)]);
    let mut state = window(&config(), &machines);
    assert_eq!(agents(&state), ["c", "a", "e", "f", "b", "d"]);
    let ranks = state.lists().agents().rows.into_iter();
    let ranks = ranks.map(|row| row.pin_rank).collect::<Vec<_>>();
    assert_eq!(ranks[..4], [Some(0), Some(1), Some(0), None]);

    // An agent that no key can reach is not on top, pinned or not.
    let lost = state.endpoints[1].endpoint_id.clone();
    state.set_endpoint_status(&lost, ClientEndpointStatus::Reconnecting);
    assert_eq!(agents(&state), ["c", "a", "b", "f", "d", "e"]);
}

/// What changed before the window started has no order across machines, so it
/// must not depend on which machine answers first.
#[test]
fn a_new_window_has_the_same_order_whichever_machine_answers_first() {
    let sent = [
        [("a", Idle, 4), ("b", Idle, 9), ("new", Idle, 0)],
        [("c", Idle, 800), ("d", Idle, 700), ("other", Idle, 0)],
    ];
    let mut machines = [("one", sent[0]), ("two", sent[1])].map(|(boot, agents)| {
        let mut snapshot = machine(boot, &agents, "");
        snapshot.revision = 5;
        snapshot
    });
    let first = window(&config(), &machines);
    assert_eq!(agents(&first), ["c", "d", "b", "a", "new", "other"]);

    let mut state = ClientShellState::new(ClientShellConfig::from_config(&config()));
    state.set_endpoint_catalog(&links(1));
    for at in [1, 0] {
        let id = state.endpoints[at].endpoint_id.clone();
        state.set_endpoint_status(&id, ClientEndpointStatus::Online);
        update(&mut state, at, &mut machines[at]);
    }
    assert_eq!(agents(&state), agents(&first));

    // A change that the window sees is later than all of those.
    state.config.sort_motion = SortMotion::default();
    set(&mut machines[1], "d", Idle, 801);
    update(&mut state, 1, &mut machines[1]);
    assert_eq!(agents(&state), ["d", "c", "b", "a", "new", "other"]);
    set(&mut machines[0], "new", Idle, 10);
    update(&mut state, 0, &mut machines[0]);
    assert_eq!(agents(&state), ["new", "d", "c", "b", "a", "other"]);

    // A server that starts again counts from 0.
    machines[1] = machine("three", &[("c", Idle, 0), ("d", Idle, 2)], "");
    update(&mut state, 1, &mut machines[1]);
    assert_eq!(agents(&state), ["new", "d", "b", "a", "c"]);
}

/// "Changed last" says the same in the list of one machine and in the one of all.
#[test]
fn both_counters_order_the_agents_of_one_machine_the_same() {
    let sent = [
        ("a", Idle, 3),
        ("b", Idle, 0),
        ("c", Idle, 5),
        ("d", Idle, 0),
    ];
    let mut one = machine("one", &sent, "");
    let two = machine("two", &[("x", Idle, 1)], "");
    let mut config = config();
    config.ui.sort_motion = crate::config::SortMotionConfig::Instant;
    let mut alone = window(&config, &[one.clone()]);
    let mut across = window(&config, &[one.clone(), two]);
    let mut seq = 5;
    for names in [&[][..], &["d", "a"], &["b"], &["c", "a", "d"]] {
        for name in names {
            seq += 1;
            set(&mut one, name, Idle, seq);
        }
        update(&mut alone, 0, &mut one);
        update(&mut across, 0, &mut one);
        let mut both = agents(&across);
        both.retain(|name| name != "x");
        assert_eq!(both, agents(&alone), "after {names:?}");
    }
    assert_eq!(agents(&alone), ["d", "a", "c", "b"]);
}

fn now() -> i64 {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    i64::try_from(now.expect("clock").as_millis()).expect("ms")
}

/// Sets when the agents of `snapshot` changed. An older server does not say it.
fn changed_at(snapshot: &mut ClientShellSnapshot, times: &[(&str, i64)]) {
    let times = times.iter().map(|(name, at)| ((*name).to_owned(), *at));
    let facts = snapshot.resource_facts.get_or_insert_default();
    facts.agent_changed_at = Some(times.collect());
}

/// Fork issue 633: right after a start the servers say what changed last.
#[test]
fn a_new_window_sorts_by_the_times_of_the_servers() {
    let now = now();
    let mut machines = [
        machine("one", &[("a", Idle, 1), ("b", Idle, 2)], ""),
        machine("old", &[("c", Idle, 1), ("d", Idle, 2)], ""),
        machine("two", &[("e", Idle, 900), ("f", Idle, 0)], ""),
    ];
    changed_at(
        &mut machines[0],
        &[("a", now - 100_000), ("b", now - 10_000)],
    );
    changed_at(&mut machines[2], &[("e", now - 50_000)]);
    // Those of the older server have no time: they are below those that have.
    let order = ["b", "e", "a", "d", "c", "f"];
    let mut state = window(&config(), &machines);
    assert_eq!(agents(&state), order);
    let mut other = ClientShellState::new(ClientShellConfig::from_config(&config()));
    other.set_endpoint_catalog(&links(2));
    for at in [2, 0, 1] {
        let id = other.endpoints[at].endpoint_id.clone();
        other.set_endpoint_status(&id, ClientEndpointStatus::Online);
        update(&mut other, at, &mut machines[at]);
    }
    assert_eq!(agents(&other), order, "whichever answers first");

    // What the window sees change on the older server is now.
    state.config.sort_motion = SortMotion::default();
    set(&mut machines[1], "c", Idle, 3);
    update(&mut state, 1, &mut machines[1]);
    assert_eq!(agents(&state), ["c", "b", "e", "a", "d", "f"]);
}

#[test]
fn a_machine_whose_clock_is_hours_ahead_does_not_stay_on_top() {
    let ahead = now() + 5 * 3_600_000;
    let mut machines = [
        machine("one", &[("a", Idle, 1)], ""),
        machine("ahead", &[("b", Idle, 1), ("c", Idle, 2)], ""),
    ];
    changed_at(&mut machines[0], &[("a", now() - 10_000)]);
    changed_at(
        &mut machines[1],
        &[("b", ahead - 60_000), ("c", ahead - 5_000)],
    );
    let mut state = window(&config(), &machines);
    state.config.sort_motion = SortMotion::default();
    assert_eq!(agents(&state), ["a", "c", "b"]);
    set(&mut machines[1], "b", Idle, 3);
    changed_at(&mut machines[1], &[("b", ahead), ("c", ahead - 5_000)]);
    update(&mut state, 1, &mut machines[1]);
    assert_eq!(agents(&state), ["b", "a", "c"]);
    std::thread::sleep(Duration::from_millis(5));
    set(&mut machines[0], "a", Idle, 2);
    changed_at(&mut machines[0], &[("a", now())]);
    update(&mut state, 0, &mut machines[0]);
    assert_eq!(agents(&state), ["a", "b", "c"]);
}

/// Servers old and new, with clocks that are right, hours off, or set back while
/// they ran: in every list the agents of one machine follow its own numbers.
#[test]
fn no_clock_changes_the_order_inside_a_machine() {
    let mut dice = 0x2545_f491_4f6c_dd1d_u64;
    let mut roll = |sides: u64| {
        dice ^= dice << 13;
        dice ^= dice >> 7;
        dice ^= dice << 17;
        dice % sides
    };
    let mut config = config();
    config.ui.sort_motion = crate::config::SortMotionConfig::Instant;
    for case in 0..300 {
        let names: Vec<Vec<String>> = (0..3)
            .map(|at| (0..5).map(|agent| format!("{at}-{agent}")).collect())
            .collect();
        let mut machines: Vec<_> = (0..3)
            .map(|at| {
                let agents = names[at].iter().map(|name| (name.as_str(), Idle, 0));
                machine(&format!("boot-{at}"), &agents.collect::<Vec<_>>(), "")
            })
            .collect();
        let mut state = None;
        let mut seq = [0; 3];
        for step in 0..6 {
            for at in 0..3 {
                for name in &names[at] {
                    if roll(3) > 0 {
                        continue;
                    }
                    seq[at] += 1 + roll(3);
                    set(&mut machines[at], name, Idle, seq[at]);
                    let off = [0, 5 * 3_600_000, -5 * 3_600_000][roll(3) as usize];
                    let facts = machines[at].resource_facts.get_or_insert_default();
                    let times = facts.agent_changed_at.get_or_insert_default();
                    if roll(4) == 0 {
                        times.remove(name);
                    } else {
                        times.insert(name.clone(), now() - roll(90_000) as i64 + off);
                    }
                }
            }
            match state.as_mut() {
                None => state = Some(window(&config, &machines)),
                Some(state) => {
                    for (at, machine) in machines.iter_mut().enumerate() {
                        update(state, at, machine);
                    }
                }
            }
            let shown = agents(state.as_ref().expect("window"));
            for (at, machine) in machines.iter().enumerate() {
                let mut own = machine.agents.iter().collect::<Vec<_>>();
                own.sort_by_key(|agent| Reverse(agent.state_change_seq));
                let own = own.iter().map(|agent| &agent.pane_id);
                let there = shown.iter().filter(|id| names[at].contains(id));
                assert!(there.eq(own), "case {case}, step {step}: {shown:?}");
            }
        }
    }
}

/// Agents that never changed all have number 0.
#[test]
fn equal_change_numbers_keep_the_order_of_the_server() {
    let sent = [
        ("a", Idle, 0),
        ("b", Working, 0),
        ("c", Idle, 0),
        ("d", Idle, 3),
    ];
    let state = window(&config(), &[machine("boot-1", &sent, "")]);
    assert_eq!(agents(&state), ["b", "d", "a", "c"]);
    assert_eq!(spaces(&state), ["b", "d", "a", "c"]);
}

#[test]
fn a_view_with_its_own_order_replaces_the_sort_but_not_the_pins() {
    let sent = [("a", Idle, 1), ("b", Working, 2), ("c", Blocked, 3)];
    let mut snapshot = machine("boot-1", &sent, "");
    snapshot.agent_view_label = Some("mine".into());
    snapshot.agent_order = vec!["a".into(), "c".into(), "b".into()];
    let mut state = window(&config(), &[snapshot.clone()]);
    assert_eq!(agents(&state), ["a", "c", "b"]);

    let facts = snapshot.resource_facts.get_or_insert_default();
    facts.pane_pins = Some([("b".to_owned(), 7)].into());
    update(&mut state, 0, &mut snapshot);
    state.config.sort_motion = SortMotion::default();
    assert_eq!(agents(&state), ["b", "a", "c"]);
}

#[test]
fn a_row_in_motion_passes_the_rows_above_the_open_fold_only() {
    let mut config = config();
    config.ui.agent_panel_fold_idle = true;
    let sent = [
        ("a", Working, 9),
        ("b", Working, 8),
        ("rest", Idle, 7),
        ("c", Working, 1),
    ];
    let mut snapshot = machine("boot-1", &sent, "");
    let mut state = window(&config, &[snapshot.clone()]);
    state.config.idle_agents_open = true;
    let start = Instant::now();
    state.tick_sort_motion(start);
    assert_eq!(agents(&state), ["a", "b", "c", "rest"]);

    set(&mut snapshot, "c", Blocked, 10);
    update(&mut state, 0, &mut snapshot);
    state.tick_sort_motion(start);
    assert!(state.tick_sort_motion(start + SETTLE));
    assert_eq!(agents(&state), ["a", "c", "b", "rest"]);
    assert!(state.tick_sort_motion(start + SETTLE + STEP));
    assert_eq!(agents(&state), ["c", "a", "b", "rest"]);
}

/// Two links can lead to one server. A list in motion shows its rows once.
#[test]
fn two_links_to_one_server_do_not_drop_or_repeat_a_space_in_motion() {
    let mut config = config();
    config.ui.sidebar.spaces.zero = Some("hub".into());
    let sent = [("a", Working, 2), ("hub", Idle, 1), ("c", Idle, 0)];
    let mut snapshot = machine("boot-1", &sent, "");
    let facts = snapshot.resource_facts.get_or_insert_default();
    facts.workspace_pins = Some([("space_hub".to_owned(), 1)].into());
    let mut state = window(&config, &[snapshot.clone(), snapshot.clone()]);
    let start = Instant::now();
    state.tick_sort_motion(start);
    assert_eq!(spaces(&state), ["hub", "a", "c"]);
    set(&mut snapshot, "c", Blocked, 3);
    for at in 0..2 {
        update(&mut state, at, &mut snapshot);
    }
    state.tick_sort_motion(start);
    assert_eq!(spaces(&state), ["hub", "a", "c"]);
    assert!(state.tick_sort_motion(start + SETTLE));
    assert_eq!(spaces(&state), ["hub", "c", "a"]);

    // Without motion both links show theirs.
    state.config.sort_motion = SortMotion::default();
    assert_eq!(spaces(&state), ["hub", "c", "c", "a", "a", "hub"]);
}

/// Two spaces can be on the main checkout of one repository.
#[test]
fn two_main_checkouts_of_one_repository_stay_in_the_list_in_motion() {
    let sent = [
        ("a", Working, 4),
        ("main", Idle, 3),
        ("other", Idle, 2),
        ("child", Idle, 1),
    ];
    let mut snapshot = machine("boot-1", &sent, "");
    for space in &mut snapshot.workspaces[1..] {
        space.worktree = Some(ClientShellWorktree {
            key: "repo".into(),
            label: "repo".into(),
            is_linked_worktree: space.label == "child",
        });
    }
    let mut state = window(&config(), &[snapshot.clone()]);
    let start = Instant::now();
    state.tick_sort_motion(start);
    assert_eq!(spaces(&state), ["a", "main", "other", "child"]);
    set(&mut snapshot, "child", Blocked, 5);
    update(&mut state, 0, &mut snapshot);
    for step in 0..12 {
        state.tick_sort_motion(start + SETTLE / 4 * step);
        let mut shown = spaces(&state);
        shown.sort();
        assert_eq!(shown, ["a", "child", "main", "other"]);
    }
    assert_eq!(spaces(&state), ["main", "other", "child", "a"]);
}

/// One engine for each list that shows, none for the others.
#[test]
fn only_the_lists_that_show_are_in_motion() {
    let machines = ["one", "two"].map(|name| machine(name, &[(name, Idle, 1)], ""));
    let mut state = window(&config(), &machines);
    let mut in_motion = |change: &dyn Fn(&mut ClientShellState)| {
        change(&mut state);
        state.tick_sort_motion(Instant::now());
        let lists = state.config.sort_motion.engines.keys().cloned();
        let mut lists = lists.collect::<Vec<_>>();
        lists.sort_by_key(|list| format!("{list:?}"));
        lists
    };
    let own = |name: &str| ListKey::SpacesOf(name.into());
    assert_eq!(in_motion(&|_| {}), [ListKey::Agents, ListKey::Spaces]);
    assert_eq!(
        in_motion(&|state| {
            let lost = state.endpoints[1].endpoint_id.clone();
            state.set_endpoint_status(&lost, ClientEndpointStatus::Reconnecting);
        }),
        [ListKey::Agents, ListKey::Spaces, own("two")]
    );
    assert_eq!(
        in_motion(&|state| state.config.spaces_grouping = SpacesGroupingConfig::PerHost),
        [ListKey::Agents, own("one"), own("two")]
    );
    assert_eq!(
        in_motion(&|state| state.config.agent_panel_sort = AgentPanelSortConfig::Spaces),
        [own("one"), own("two")]
    );
}

/// These paths run for every frame and on every wake of the timer.
#[test]
fn a_frame_and_a_tick_sort_each_list_that_shows_once() {
    use SpacesGroupingConfig::{Merged, PerHost};
    let machines = ["one", "two", "three"];
    let machines = machines.map(|name| machine(name, &[(name, Idle, 1)], ""));
    // The agents, and the spaces of every machine or of all together.
    for (links, grouping, lists) in [(1, Merged, 2), (3, PerHost, 4), (3, Merged, 2)] {
        let mut config = config();
        config.ui.spaces_grouping = grouping;
        let mut state = window(&config, &machines[..links]);
        let mut surface = super::super::tests::surface();
        surface.boot_id = "one".into();
        state.set_pane_surface(surface);
        for narrow in [false, true] {
            state.sidebar_collapsed = narrow;
            state.compose(140, 60);
            SORTS.set(0);
            state.compose(140, 60);
            let frame = SORTS.take();
            state.tick_sort_motion(Instant::now());
            assert_eq!(
                (frame, SORTS.take()),
                (lists, lists),
                "{links} {grouping:?} {narrow}"
            );
        }
    }
}
