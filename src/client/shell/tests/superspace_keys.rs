//! The keys of the superspaces (fork issue 630): the pane they go to, the picker,
//! and the results of the search.

use super::ghosts::{text, Window, COLS, LAB, MERGED, PER_HOST};
use super::superspaces::{choose, click, config, goal, header, key, there, window};
use super::*;
use crate::client::shell::ghosts::HOLD;
use crate::client::shell::superspaces::picker::PickerRow;
use crate::config::SpacesGroupingConfig;
use crate::input::KeybindAction;

const NEXT: KeybindAction = KeybindAction::NextSuperspace;
const PREVIOUS: KeybindAction = KeybindAction::PreviousSuperspace;
const SITE: KeybindAction = KeybindAction::SwitchSuperspace(0);
const THE_LAB: KeybindAction = KeybindAction::SwitchSuperspace(1);
const ALL: KeybindAction = KeybindAction::SwitchSuperspaceAll;

/// `f5` opens the picker, `f6` goes to the next one.
const F5: &[u8] = b"\x1b[15~";
const F6: &[u8] = b"\x1b[17~";
const ENTER: &[u8] = b"\r";
const ESC: &[u8] = b"\x1b";
const DOWN: &[u8] = b"\x1b[B";
const UP: &[u8] = b"\x1b[A";

fn with_keys(grouping: SpacesGroupingConfig) -> Config {
    let keys = r#"
[keys]
superspace_picker = ["f5", "prefix+f5"]
next_superspace = ["f6", "prefix+f6"]
"#;
    let mut config = config(grouping);
    config.keys = toml::from_str::<Config>(keys).expect("keys").keys;
    config.ui.sidebar_search = true;
    config
}

fn chosen(window: &Window) -> &str {
    let superspaces = &window.state.config.superspaces;
    superspaces.name(superspaces.chosen())
}

/// Presses a key, and the pane it asks for opens.
fn go(window: &mut Window, action: KeybindAction) -> Option<String> {
    let goal = goal(key(window, action));
    if let Some(pane) = &goal {
        open(window, pane);
    }
    goal
}

/// The pane `name` opens, on this machine or on `Lab`.
fn open(window: &mut Window, name: &str) {
    let far = LAB.iter().any(|(agent, ..)| *agent == name);
    let machine = if far {
        window.lab.clone()
    } else {
        ClientEndpointId::Local
    };
    window.state.activate_endpoint_projection(&machine);
    let mut snapshot = window.state.snapshot.as_deref().expect("snapshot").clone();
    snapshot.revision += 1;
    snapshot.focused_pane_id = Some(name.into());
    snapshot.focused_workspace_id = Some(format!("space_{name}"));
    let mut picture = surface();
    picture.boot_id = snapshot.boot_id.clone();
    picture.projection_revision = snapshot.revision;
    window.state.set_snapshot(Box::new(snapshot));
    window.state.set_pane_surface(picture);
}

fn notice(window: &mut Window) -> Option<(String, String)> {
    let notice = window.state.visible_endpoint_notice.take()?;
    Some((notice.title, notice.body))
}

#[test]
fn a_key_goes_to_the_pane_last_open_in_the_superspace() {
    for grouping in [PER_HOST, MERGED] {
        let mut window = window(&config(grouping));
        // The first time that is the first agent of its list.
        assert_eq!(go(&mut window, NEXT).as_deref(), Some("writer"));
        assert_eq!(chosen(&window), "site");
        assert_eq!(go(&mut window, NEXT).as_deref(), Some("asker"));
        assert_eq!(chosen(&window), "lab");
        open(&mut window, "waiter");
        assert_eq!(go(&mut window, NEXT).as_deref(), Some("reviewer"));
        assert_eq!(chosen(&window), "all");
        assert_eq!(go(&mut window, PREVIOUS).as_deref(), Some("waiter"));
        assert_eq!(go(&mut window, SITE).as_deref(), Some("writer"));
        assert_eq!(go(&mut window, THE_LAB).as_deref(), Some("waiter"));
        assert_eq!(go(&mut window, ALL).as_deref(), Some("reviewer"));
        // There is no third one.
        assert!(go(&mut window, KeybindAction::SwitchSuperspace(2)).is_none());
        assert_eq!(chosen(&window), "all");
        assert!(notice(&mut window).is_none());
    }
}

#[test]
fn a_click_on_a_line_goes_where_the_key_goes() {
    let mut window = window(&config(MERGED));
    let press = |window: &mut Window, line: usize| {
        window.draw();
        let line = window.state.hits.superspaces.lines[line].0;
        // Not the second one of a double click.
        window.state.config.superspaces.last_click = None;
        let went = goal(click(window, line).actions.into_iter().next());
        if let Some(pane) = &went {
            open(window, pane);
        }
        went
    };
    assert_eq!(press(&mut window, 2).as_deref(), Some("asker"));
    assert_eq!(chosen(&window), "lab");
    open(&mut window, "waiter");
    assert_eq!(press(&mut window, 1).as_deref(), Some("writer"));
    assert_eq!(press(&mut window, 2).as_deref(), Some("waiter"));
    assert_eq!(press(&mut window, 0).as_deref(), Some("reviewer"));
    assert_eq!(chosen(&window), "all");
    // Again on the chosen one: its pane is open, or comes back.
    assert_eq!(press(&mut window, 0), None);
    assert_eq!(press(&mut window, 2).as_deref(), Some("waiter"));
    open(&mut window, "writer");
    assert_eq!(press(&mut window, 2).as_deref(), Some("waiter"));
}

#[test]
fn a_pane_of_another_superspace_is_not_kept() {
    let mut window = window(&config(MERGED));
    go(&mut window, SITE);
    choose(&mut window, "lab");
    // The open pane is still `writer`, which is not in `lab`.
    assert!(go(&mut window, SITE).is_none(), "it is open");
    assert_eq!(go(&mut window, THE_LAB).as_deref(), Some("asker"));
}

#[test]
fn a_superspace_with_nothing_to_open_says_so() {
    let mut window = window(&config(MERGED));
    window.lose();
    window.wait(HOLD);
    // It was never open, so there is no pane to name.
    assert!(go(&mut window, THE_LAB).is_none());
    assert_eq!(chosen(&window), "lab");
    let (title, body) = notice(&mut window).expect("notice");
    assert_eq!(title, "Nothing to open in lab");
    assert!(body.ends_with("The open pane stays."), "{body}");
    assert!(go(&mut window, SITE).is_some());
    assert!(notice(&mut window).is_none());
}

#[test]
fn a_pane_that_does_not_open_in_time_is_not_the_last_one() {
    let mut window = window(&config(MERGED));
    go(&mut window, THE_LAB);
    // `builder` is in both.
    go(&mut window, SITE);
    open(&mut window, "builder");
    assert_eq!(goal(key(&mut window, THE_LAB)).as_deref(), Some("asker"));
    // Back before that arrived: the open pane is asked for, to stop the change.
    assert_eq!(goal(key(&mut window, SITE)).as_deref(), Some("builder"));
    assert_eq!(goal(key(&mut window, THE_LAB)).as_deref(), Some("asker"));
}

#[test]
fn when_its_machine_is_away_a_key_says_so() {
    let mut window = window(&config(MERGED));
    go(&mut window, THE_LAB);
    go(&mut window, SITE);
    open(&mut window, "builder");
    go(&mut window, ALL);
    open(&mut window, "reviewer");
    window.lose();
    window.wait(HOLD);
    assert_eq!(go(&mut window, SITE).as_deref(), Some("writer"));
    let (title, body) = notice(&mut window).expect("notice");
    assert_eq!(title, "builder is away");
    assert_eq!(body, "Its machine does not answer. writer is open instead.");
    // Nobody in this one can be reached.
    assert!(go(&mut window, THE_LAB).is_none());
    assert_eq!(chosen(&window), "lab");
    let (title, body) = notice(&mut window).expect("notice");
    assert_eq!(title, "asker is away");
    assert_eq!(body, "Its machine does not answer. The open pane stays.");
    // It is remembered, for when the machine is back.
    go(&mut window, ALL);
    window.back(there());
    assert_eq!(go(&mut window, THE_LAB).as_deref(), Some("asker"));
}

#[test]
fn a_pane_is_found_again_on_a_new_server_and_a_closed_one_is_not() {
    let named = |mut snapshot: ClientShellSnapshot| {
        let facts = snapshot.resource_facts.as_mut().expect("facts");
        let panes = snapshot.panes.iter();
        let identities = panes.map(|pane| {
            let identity = crate::protocol::ClientAgentIdentity {
                pane_key: Some(format!("key {}", pane.cwd.as_deref().unwrap_or(""))),
                ..Default::default()
            };
            (pane.pane_id.clone(), identity)
        });
        facts.agent_identities = Some(identities.collect());
        snapshot
    };
    let mut window = window(&config(MERGED));
    window.back(named(there()));
    go(&mut window, THE_LAB);
    open(&mut window, "builder");
    go(&mut window, ALL);
    open(&mut window, "reviewer");

    // The new server gave its panes other ids: `builder` is `resting` now.
    let mut snapshot = named(there());
    snapshot.boot_id = "boot-9".into();
    for pane in &mut snapshot.panes {
        pane.pane_id = match pane.pane_id.as_str() {
            "builder" => "resting".into(),
            "resting" => "builder".into(),
            _ => continue,
        };
    }
    window.back(named(snapshot));
    assert_eq!(go(&mut window, THE_LAB).as_deref(), Some("resting"));

    go(&mut window, ALL);
    open(&mut window, "reviewer");
    let mut snapshot = there();
    snapshot.revision += 20;
    snapshot.agents.retain(|agent| agent.pane_id != "resting");
    snapshot.panes.retain(|pane| pane.pane_id != "resting");
    window.back(snapshot);
    assert_eq!(go(&mut window, THE_LAB).as_deref(), Some("asker"));
    assert!(notice(&mut window).is_none());
}

#[test]
fn without_superspaces_a_key_is_the_panes() {
    let mut off = with_keys(MERGED);
    off.ui.superspaces = false;
    let sends = |window: &mut Window, bytes: &[u8]| {
        let outcome = window.state.handle_input_bytes(bytes);
        let mut actions = outcome.actions.iter();
        actions.any(|action| matches!(action, ClientShellAction::Endpoint { .. })) || {
            !outcome.requests.is_empty()
        }
    };
    let mut without = window(&off);
    let before = without.draw();
    assert!(sends(&mut without, F5) && sends(&mut without, F6));
    assert!(without.state.overlay.is_none());
    without.state.handle_input_bytes(b"\x02");
    assert!(!sends(&mut without, F6));
    let (title, _) = notice(&mut without).expect("notice");
    assert_eq!(title, "No superspaces");
    assert!(without.draw() == before);

    let mut window = window(&with_keys(MERGED));
    assert!(!sends(&mut window, F5));
    assert!(window.state.overlay.is_some());
}

/// The picker as it is drawn, its frame and the empty rows left out.
fn picker(window: &mut Window) -> Vec<String> {
    let frame = window.draw();
    let outer = window.state.hits.superspace_picker.outer;
    let rows = text(&frame, outer);
    let rows = rows.lines().map(|row| {
        let row = row.trim_matches(|c| "│╭╮╰╯─┌┐└┘┃".contains(c));
        row.trim_end().to_owned()
    });
    rows.filter(|row| !row.trim().chars().all(|c| c == '─'))
        .collect()
}

const SITE_ROW: PickerRow = PickerRow::Line(Some(0));
const LAB_ROW: PickerRow = PickerRow::Line(Some(1));

fn selected(window: &mut Window) -> Vec<PickerRow> {
    let frame = window.draw();
    let accent = crate::protocol::color_to_u32(window.state.config.palette.accent);
    let rows = window.state.hits.superspace_picker.rows.iter();
    let rows = rows.filter(|(rect, _)| {
        let at = usize::from(rect.y) * usize::from(frame.width) + usize::from(rect.x);
        frame.cells[at].bg == accent
    });
    rows.map(|(_, row)| *row).collect()
}

#[test]
fn the_picker_shows_the_lines_of_the_header() {
    let mut window = window(&with_keys(MERGED));
    choose(&mut window, "site");
    window.state.handle_input_bytes(F5);
    assert_eq!(
        picker(&mut window),
        [
            " superspaces                                    2 superspaces",
            " ⌕ search",
            " ◆ all [7]                                                ● 1",
            " › site [2]",
            "   lab [4]                                                ● 1",
            " + new group",
            " enter go  ↑↓ move  esc close  f5 back to all",
        ]
    );
    assert_eq!(selected(&mut window), [SITE_ROW], "the chosen one");
    window.state.handle_input_bytes(b"LA");
    let rows = picker(&mut window);
    assert_eq!(
        rows[0],
        " superspaces                                           1 of 3"
    );
    assert_eq!(rows[1], " ⌕ LA");
    assert_eq!(rows.len(), 5);
    assert_eq!(selected(&mut window), [LAB_ROW]);
    // The name after the key goes when there is no room for it.
    window.state.compose(46, 30).expect("frame");
    let frame = window.state.compose(46, 30).expect("frame").frame;
    let rows = text(&frame, window.state.hits.superspace_picker.outer);
    assert!(rows.contains(" f5 go back"), "{rows}");
    window.state.handle_input_bytes(b"x");
    assert_eq!(picker(&mut window)[2], " + new group “LAx”");
    // The first one clears the query, the next one closes.
    window.state.handle_input_bytes(ESC);
    assert_eq!(selected(&mut window), [SITE_ROW]);
    window.state.handle_input_bytes(ESC);
    assert!(window.state.overlay.is_none());
    assert_eq!(chosen(&window), "site");
}

#[test]
fn the_picker_goes_there_and_its_own_key_goes_back() {
    let sends = |window: &mut Window, bytes: &[u8]| {
        let outcome = window.state.handle_input_bytes(bytes);
        goal(outcome.actions.into_iter().next())
    };
    let mut window = window(&with_keys(MERGED));
    sends(&mut window, F5);
    window.draw();
    for _ in 0..5 {
        sends(&mut window, DOWN);
    }
    let last = selected(&mut window);
    assert_eq!(last, [PickerRow::NewGroup], "it stops at the end");
    sends(&mut window, UP);
    sends(&mut window, UP);
    assert_eq!(sends(&mut window, ENTER).as_deref(), Some("writer"));
    assert!(window.state.overlay.is_none());
    open(&mut window, "writer");
    // Pressed twice, with the prefix or without it.
    sends(&mut window, F5);
    assert_eq!(sends(&mut window, F5).as_deref(), Some("reviewer"));
    assert!(window.state.overlay.is_none());
    assert_eq!(chosen(&window), "all");
    open(&mut window, "reviewer");
    for at in [&b"\x02"[..], F5, b"\x02"] {
        assert!(sends(&mut window, at).is_none());
    }
    assert!(window.state.overlay.is_some());
    assert_eq!(sends(&mut window, F5).as_deref(), Some("writer"));
    assert_eq!(chosen(&window), "site");
    open(&mut window, "writer");
    // Another key with the prefix does what it does.
    sends(&mut window, F5);
    sends(&mut window, b"\x02");
    assert_eq!(sends(&mut window, F6).as_deref(), Some("asker"));
    assert!(window.state.overlay.is_none());
}

#[test]
fn the_picker_takes_the_mouse() {
    let mouse = |window: &mut Window, kind, at: Rect| {
        let event = crate::raw_input::RawInputEvent::Mouse(crossterm::event::MouseEvent {
            kind,
            column: at.x + 1,
            row: at.y,
            modifiers: KeyModifiers::NONE,
        });
        window.state.handle_raw_events(vec![event]);
    };
    let mut window = window(&with_keys(MERGED));
    window.state.handle_input_bytes(F5);
    window.draw();
    let rows = window.state.hits.superspace_picker.rows.clone();
    mouse(&mut window, MouseEventKind::Moved, rows[1].0);
    assert_eq!(selected(&mut window), [SITE_ROW]);
    mouse(&mut window, MouseEventKind::ScrollDown, rows[1].0);
    assert_eq!(selected(&mut window), [LAB_ROW]);
    let outcome = click(&mut window, rows[1].0);
    assert_eq!(
        goal(outcome.actions.into_iter().next()).as_deref(),
        Some("writer")
    );
    assert_eq!(chosen(&window), "site");
    window.state.handle_input_bytes(F5);
    window.draw();
    click(&mut window, Rect::new(0, 0, 1, 1));
    assert!(window.state.overlay.is_none());
    assert_eq!(chosen(&window), "site");
}

#[test]
fn many_superspaces_scroll_in_the_picker() {
    const NINE: PickerRow = PickerRow::Line(Some(9));
    let tables = (0..30)
        .map(|at| format!("[[superspaces]]\nname = \"project {at}\"\nfolder = \"/srv/{at}\"\n"))
        .collect::<String>();
    let mut config = with_keys(MERGED);
    config.superspaces = toml::from_str::<Config>(&tables)
        .expect("tables")
        .superspaces;
    let mut window = window(&config);
    choose(&mut window, "project 20");
    window.state.handle_input_bytes(F5);
    let twenty = PickerRow::Line(Some(20));
    assert_eq!(selected(&mut window), [twenty]);
    let rows = window.state.hits.superspace_picker.rows.clone();
    assert_eq!((rows.len(), rows[15].1), (16, twenty));
    // The pointer selects what is under it, and the rows stay.
    let event = crate::raw_input::RawInputEvent::Mouse(crossterm::event::MouseEvent {
        kind: MouseEventKind::Moved,
        column: rows[4].0.x + 1,
        row: rows[4].0.y,
        modifiers: KeyModifiers::NONE,
    });
    window.state.handle_raw_events(vec![event]);
    assert_eq!(selected(&mut window), [rows[4].1]);
    assert_eq!(window.state.hits.superspace_picker.rows, rows);
    // In a low window it has fewer rows, and still the selected one.
    window.state.compose(COLS, 14).expect("frame");
    let rows = &window.state.hits.superspace_picker.rows;
    assert!(rows.len() < 10 && rows.iter().any(|row| row.1 == NINE));

    // The results of the search are cut too, around the selected one.
    window.state.handle_input_bytes(ESC);
    window.state.handle_input_bytes(b"\x02\x0b");
    window.state.handle_input_bytes(b"project");
    let found = |window: &mut Window| {
        window.state.compose(COLS, 30).expect("frame");
        let hits = &window.state.hits.superspaces;
        assert!(hits.area.height <= 11 && hits.more.is_none());
        let places = hits.lines.iter().map(|(_, place)| *place);
        places.collect::<Vec<_>>()
    };
    assert_eq!(found(&mut window)[0], Some(0));
    window.state.handle_input_bytes(UP);
    assert_eq!(found(&mut window).last(), Some(&Some(29)));
}

#[test]
fn in_the_narrow_layout_the_picker_goes_there_and_the_lists_stay_complete() {
    let mut window = window(&with_keys(MERGED));
    window.state.compose(40, 30).expect("frame");
    window.state.handle_input_bytes(F5);
    let frame = window.state.compose(40, 30).expect("frame").frame;
    let outer = window.state.hits.superspace_picker.outer;
    assert!(text(&frame, outer).contains("site"));
    window.state.handle_input_bytes(b"site");
    let outcome = window.state.handle_input_bytes(ENTER);
    let goal = goal(outcome.actions.into_iter().next());
    assert_eq!(goal.as_deref(), Some("writer"));
    window.state.compose(40, 30).expect("frame");
    assert_eq!(window.state.lists().numbered_agents().len(), 7);
}

#[test]
fn the_search_finds_superspaces() {
    let mut window = window(&with_keys(MERGED));
    choose(&mut window, "lab");
    window.draw();
    window.state.handle_input_bytes(b"\x02\x0b");
    assert_eq!(header(&mut window).len(), 4, "no query yet");
    window.state.handle_input_bytes(b"painter");
    assert!(header(&mut window).is_empty(), "none matches");
    window.state.handle_input_bytes(ESC);
    window.state.handle_input_bytes(b"site");
    assert_eq!(header(&mut window), [" ▾ superspaces (1)", "   site [2]",]);
    // What the folder of an agent says is found too, and comes first.
    assert_eq!(window.agent_names(), ["writer", "builder"]);
    let outcome = window.state.handle_input_bytes(ENTER);
    assert_eq!(
        goal(outcome.actions.into_iter().next()).as_deref(),
        Some("writer")
    );
    assert_eq!(chosen(&window), "lab");
}

#[test]
fn enter_and_a_click_on_a_superspace_that_is_found_go_there() {
    let mut window = window(&with_keys(MERGED));
    window.draw();
    window.state.handle_input_bytes(b"\x02\x0b");
    window.state.handle_input_bytes(b"site");
    window.draw();
    // It is above the first space.
    window.state.handle_input_bytes(UP);
    let frame = window.draw();
    let line = window.state.hits.superspaces.lines[0].0;
    let cell = |rect: Rect| {
        let at = usize::from(rect.y) * usize::from(frame.width) + usize::from(rect.x);
        frame.cells[at].bg
    };
    let selection =
        crate::client::shell::sidebar::workspace_selection_background(&window.state.config.palette);
    assert_eq!(cell(line), crate::protocol::color_to_u32(selection));
    let outcome = window.state.handle_input_bytes(ENTER);
    let went = goal(outcome.actions.into_iter().next());
    assert_eq!(went.as_deref(), Some("writer"));
    assert!(window.state.sidebar_search().is_none());
    assert_eq!(chosen(&window), "site");

    window.draw();
    window.state.handle_input_bytes(b"\x02\x0b");
    window.state.handle_input_bytes(b"lab");
    window.draw();
    let line = window.state.hits.superspaces.lines[0].0;
    let went = goal(click(&mut window, line).actions.into_iter().next());
    assert_eq!(went.as_deref(), Some("asker"));
    assert!(window.state.sidebar_search().is_none());
    assert_eq!(chosen(&window), "lab");
}

#[test]
fn a_superspace_is_selected_when_nothing_else_matches() {
    let mut config = with_keys(MERGED);
    config.superspaces =
        toml::from_str::<Config>("[[superspaces]]\nname = \"zebra\"\nfolder = \"~/dev/site\"")
            .expect("tables")
            .superspaces;
    let mut window = window(&config);
    window.draw();
    window.state.handle_input_bytes(b"\x02\x0b");
    window.state.handle_input_bytes(b"zebra");
    window.draw();
    let outcome = window.state.handle_input_bytes(ENTER);
    let went = goal(outcome.actions.into_iter().next());
    assert_eq!(went.as_deref(), Some("writer"));
    assert_eq!(chosen(&window), "zebra");
    // Who asks for a state looks for an agent.
    window.draw();
    window.state.handle_input_bytes(b"\x02\x0b");
    window.state.handle_input_bytes(b"working zebra");
    assert!(header(&mut window).is_empty());
}

#[test]
fn the_superspace_of_this_machine_has_its_host_name() {
    let mut config = with_keys(MERGED);
    let written = std::mem::take(&mut config.superspaces);
    config.ui.superspace_machines = true;
    let mut window = window(&config);
    let names = |window: &mut Window| {
        let rows = header(window);
        let rows = rows
            .iter()
            .skip(1)
            .map(|row| row.trim_matches([' ', '›', '◆']).to_owned());
        rows.collect::<Vec<_>>()
    };
    assert!(
        names(&mut window)[1].starts_with("Local "),
        "no server said it"
    );

    let mut snapshot = window.state.snapshot.as_deref().expect("snapshot").clone();
    let facts = crate::protocol::ClientShellResourceFacts {
        host_label: Some("laptop".into()),
        ..snapshot.resource_facts.take().unwrap_or_default()
    };
    snapshot.resource_facts = Some(facts);
    window.state.set_snapshot(Box::new(snapshot));
    assert!(names(&mut window)[1].starts_with("laptop (local) "));
    assert!(names(&mut window)[2].starts_with("Lab "), "it has its own");

    // The name inside stays: it is what a file and a rule have.
    choose(&mut window, "Local");
    assert_eq!(chosen(&window), "Local");
    assert_eq!(window.agent_names(), ["reviewer", "writer"]);
    let frame = window.draw();
    let button = window.state.hits.new_workspace;
    assert_eq!(text(&frame, button).trim_end(), " new · laptop");
    window.state.handle_input_bytes(F5);
    window.state.handle_input_bytes(b"lapt");
    assert_eq!(picker(&mut window).len(), 5, "one is found");
    assert!(picker(&mut window)[2].contains("laptop (local)"));
    window.state.handle_input_bytes(ESC);
    window.state.handle_input_bytes(ESC);
    header(&mut window);
    let fold = window.state.hits.superspaces.fold;
    click(&mut window, fold);
    let folded = header(&mut window);
    assert!(folded[0].starts_with(" ▸ laptop [2]"), "{folded:?}");

    // One from the configuration has the name that it got there.
    window.state.config.superspaces.apply_live_config(
        &Config {
            superspaces: written,
            ..config
        },
        true,
    );
    window.state.refresh_superspaces();
    choose(&mut window, "site");
    assert!(header(&mut window)[0].starts_with(" ▸ site [2]"));
}

/// Fork issue 682.
#[test]
fn text_after_a_click_on_a_superspace_or_its_key_goes_to_its_pane() {
    for by_key in [false, true] {
        let mut window = window(&config(MERGED));
        let outcome = if by_key {
            let mut outcome = ClientShellInput::default();
            let site = crate::input::KeybindMatch::Action(SITE);
            window.state.record_binding(site, &mut outcome);
            outcome
        } else {
            window.draw();
            let line = window.state.hits.superspaces.lines[1].0;
            click(&mut window, line)
        };
        // There is a second machine, so the loop of the window asks the server, a step later.
        let Some(ClientShellAction::ActivateEndpoint {
            endpoint_id: ClientEndpointId::Local,
            target: Some(target),
        }) = outcome.actions.into_iter().next()
        else {
            panic!("a pane of this machine");
        };
        assert!(window.state.handle_input_bytes(b"x").requests.is_empty());
        let now = std::time::Instant::now();
        assert!(window
            .state
            .settle_switch(MachineChange::UnderWay, now)
            .is_empty());
        let asked = window.state.focus_endpoint_target(target);
        let Some(ClientShellAction::Endpoint { request, .. }) = asked.first() else {
            panic!("the server is asked");
        };
        let asked = request.id.clone();
        assert!(window.state.handle_input_bytes(b"\r").requests.is_empty());

        let boot = window.state.snapshot.as_deref().unwrap().boot_id.clone();
        let yes = Ok(crate::api::schema::ResponseResult::Ok {});
        window.state.handle_endpoint_result(&boot, &asked, yes);
        open(&mut window, "writer");
        let mut picture = window.state.pane_surface.clone().unwrap();
        picture.surface_revision += 1;
        picture.panes[0].pane_id = "writer".into();
        window.state.set_pane_surface(picture);
        let sent = window
            .state
            .settle_switch(MachineChange::Over, std::time::Instant::now());
        let sent: Vec<_> = sent.iter().flat_map(|outcome| &outcome.requests).collect();
        assert_eq!(sent.len(), 2, "by key: {by_key}");
        assert!(sent.iter().all(|request| matches!(request,
            ClientMessage::ClientShellPaneInput { pane_id, .. } if pane_id == "writer")));
    }
}
