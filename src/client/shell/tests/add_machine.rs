//! The form that adds a machine (fork issue 653). Its answers are made here: no test
//! connects anywhere, or reads a config or a catalog of this computer.

use super::ghosts::{text, Window, COLS, MERGED, ROWS};
use super::superspaces::{click, config, header, key, window};
use super::*;
use crate::client::endpoint::NewMachine;
use crate::client::machine_setup::{Attempt, MachineEvent, MachineRequest, Progress};
use crate::input::KeybindAction;
use crate::remote::PersonNeeded;
use std::sync::atomic::Ordering;
use std::sync::Arc;

const ENTER: &[u8] = b"\r";
const ESC: &[u8] = b"\x1b";
const TAB: &[u8] = b"\t";
const BACK_TAB: &[u8] = b"\x1b[Z";
const DOWN: &[u8] = b"\x1b[B";
const UP: &[u8] = b"\x1b[A";

fn press(window: &mut Window, keys: &[&[u8]]) -> ClientShellInput {
    let mut last = ClientShellInput::default();
    for bytes in keys {
        last = window.state.handle_input_bytes(bytes);
    }
    last
}

fn saved() -> Vec<SavedSshEndpoint> {
    vec![SavedSshEndpoint::new("Desk", "dev@desk", "default").expect("machine")]
}

/// The form, once it knows what is saved and what the SSH config has.
fn form() -> Window {
    let mut window = window(&config(MERGED));
    key(&mut window, KeybindAction::AddMachine);
    let requests = window.state.take_machine_requests();
    assert!(matches!(requests[..], [MachineRequest::Look]));
    let hosts = ["studio", "laptop", "desk", "build", "studio-old"];
    window.state.handle_machine_event(MachineEvent::Found {
        saved: saved(),
        hosts: hosts.map(str::to_owned).into(),
    });
    window
}

/// The rows of the box, without its frame and the blank ones.
fn rows_at(window: &mut Window, cols: u16, rows: u16) -> Vec<String> {
    window.state.compose(cols, rows).expect("frame");
    let frame = window.state.compose(cols, rows).expect("frame").frame;
    let screen = text(&frame, Rect::new(0, 0, cols, rows));
    let boxed = screen.lines().filter_map(|row| {
        // The sidebar has an edge of the same kind.
        let (row, _) = row.rsplit_once('│')?;
        let (_, row) = row.rsplit_once('│')?;
        Some(row.trim_end().to_owned())
    });
    boxed.filter(|row| !row.is_empty()).collect()
}

fn rows(window: &mut Window) -> Vec<String> {
    let rows = rows_at(window, COLS, ROWS);
    let title = rows.iter().position(|row| row.contains("add machine"));
    rows[title.unwrap_or(rows.len())..].to_vec()
}

fn is_open(window: &Window) -> bool {
    matches!(
        window.state.overlay,
        Some(ClientShellOverlay::AddMachine(_))
    )
}

fn added(window: &mut Window) -> (NewMachine, Arc<Attempt>) {
    let mut requests = window.state.take_machine_requests();
    assert_eq!(requests.len(), 1, "{requests:?}");
    match requests.remove(0) {
        MachineRequest::Add { machine, attempt } => (machine, attempt),
        request => panic!("{request:?}"),
    }
}

/// Sends the form for `studio`.
fn sent() -> (Window, Arc<Attempt>) {
    let mut window = form();
    press(&mut window, &[b"studio", ENTER, ENTER, ENTER]);
    let (_, attempt) = added(&mut window);
    (window, attempt)
}

fn tell(window: &mut Window, attempt: &Arc<Attempt>, progress: Progress) -> ClientShellInput {
    let event = MachineEvent::Progress(Arc::clone(attempt), progress);
    window.state.handle_machine_event(event)
}

/// A window with a sidebar of `width` cells.
fn wide(width: u16) -> Window {
    let mut config = config(MERGED);
    config.ui.sidebar_min_width = 10;
    config.ui.sidebar_max_width = 80;
    config.ui.sidebar_width = width;
    window(&config)
}

#[test]
fn the_title_of_the_superspaces_has_buttons_of_its_own() {
    let mut window = wide(40);
    assert_eq!(
        header(&mut window)[0],
        " ▾ superspaces (2)   + group  + machine"
    );
    let hits = &window.state.hits.superspaces;
    let (add, group, fold) = (hits.add, hits.add_group, hits.fold);
    assert_eq!((add.width, add.right()), (9, fold.right()));
    assert_eq!((group.width, group.right() + 2), (7, add.x));
    assert!(hits.add_menu.is_empty());
    let frame = window.draw();
    let green = crate::protocol::color_to_u32(window.state.config.palette.green);
    for button in [add, group] {
        let at = usize::from(button.y) * usize::from(COLS) + usize::from(button.x);
        assert_eq!(frame.cells[at].fg, green);
    }

    click(&mut window, add);
    assert!(is_open(&window));
    press(&mut window, &[ESC]);
    assert!(window.state.overlay.is_none());
    click(&mut window, group);
    assert!(matches!(
        window.state.overlay,
        Some(ClientShellOverlay::Group(_))
    ));
    press(&mut window, &[ESC]);
    click(&mut window, fold);
    assert!(window.state.overlay.is_none());
    assert!(!header(&mut window)[0].contains("+ "));
    let hits = &window.state.hits.superspaces;
    assert!(hits.lines.is_empty(), "folded");
    assert!(hits.add.is_empty() && hits.add_group.is_empty() && hits.add_menu.is_empty());
}

#[test]
fn in_a_narrow_title_one_button_has_a_menu_and_a_search_has_none() {
    for (width, button) in [
        (38, "+ group  + machine"),
        (37, "+ add"),
        (25, "+ add"),
        (24, "+"),
    ]
    .into_iter()
    .chain([(21, "+"), (20, "")])
    {
        let mut window = wide(width);
        let title = header(&mut window)[0].clone();
        let rest = title.strip_prefix(" ▾ superspaces (2)").expect("title");
        let shown = rest.trim_start();
        assert_eq!(shown, button, "{width}: {title}");
        assert!(
            shown.is_empty() || rest.starts_with(' '),
            "{width}: {title}"
        );
        let hits = &window.state.hits.superspaces;
        let menu = usize::from(hits.add_menu.width);
        let one = if button.len() > 5 { 0 } else { button.len() };
        assert_eq!(menu, one, "{width}");
        assert_eq!(hits.add.is_empty(), button.len() <= 5, "{width}");
    }
    let mut window = window(&config(MERGED));
    window.draw();
    let menu = window.state.hits.superspaces.add_menu;
    for (at, open) in [(0, false), (1, true)] {
        click(&mut window, menu);
        let Some(ClientShellOverlay::ContextMenu(menu)) = &window.state.overlay else {
            panic!("no menu");
        };
        let labels = menu.items().into_iter().map(|item| item.label.into_owned());
        assert_eq!(
            labels.collect::<Vec<_>>(),
            ["New group...", "Add machine..."]
        );
        let mut outcome = ClientShellInput::default();
        window.state.activate_context_menu_item(at, &mut outcome);
        assert_eq!(is_open(&window), open);
        press(&mut window, &[ESC]);
        assert!(window.state.overlay.is_none());
    }

    let mut outcome = ClientShellInput::default();
    window.state.open_sidebar_search(&mut outcome);
    press(&mut window, &[b"site"]);
    assert!(!header(&mut window)[0].contains("+ "));
    let hits = &window.state.hits.superspaces;
    assert!(hits.add.is_empty() && hits.add_menu.is_empty());
}

fn menu(window: &Window) -> Vec<&'static str> {
    let snapshot = window.state.snapshot.as_deref().expect("snapshot");
    let items = super::super::global_menu::global_menu_items(snapshot, &window.state.config);
    items.into_iter().map(|(label, _)| label).collect()
}

#[test]
fn without_superspaces_the_menu_and_the_key_open_it() {
    let mut off = config(MERGED);
    off.ui.superspaces = false;
    off.keys = toml::from_str::<Config>("[keys]\nadd_machine = \"f5\"")
        .expect("keys")
        .keys;
    let mut window = window(&off);
    let frame = window.draw();
    let screen = text(&frame, Rect::new(0, 0, COLS, ROWS));
    assert!(!screen.contains("+ machine"), "{screen}");

    let at = menu(&window).iter().position(|item| *item == "add machine");
    let mut outcome = ClientShellInput::default();
    window.state.toggle_global_menu();
    window
        .state
        .activate_global_menu_item(at.expect("entry"), &mut outcome);
    assert!(is_open(&window));
    press(&mut window, &[ESC]);
    press(&mut window, &[b"\x1b[15~"]);
    assert!(is_open(&window));
}

#[test]
fn a_remote_window_has_a_notice_and_nothing_to_open_it() {
    let mut start = ClientShellConfig::from_config(&config(MERGED));
    start.keybinding_source = ClientShellKeybindingSource::RemoteLocal;
    let mut window = super::superspaces::start(start);
    assert_eq!(
        header(&mut window)[0],
        " ▾ superspaces (2)          + group",
        "a group is of this window"
    );
    assert!(!menu(&window).contains(&"add machine"));
    key(&mut window, KeybindAction::AddMachine);
    assert!(window.state.overlay.is_none());
    assert!(window.state.take_machine_requests().is_empty());
    let notice = window.state.visible_endpoint_notice.take().expect("notice");
    assert_eq!(notice.title, "No machines to add here");
}

#[test]
fn the_form_shows_its_fields_and_the_hosts_that_are_not_saved() {
    let mut window = form();
    assert_eq!(
        rows(&mut window),
        [
            " add machine",
            " address                                 4 hosts in ~/.ssh/config",
            " studio or dev@studio",
            "   studio",
            "   laptop",
            "   build",
            "   studio-old",
            " name",
            " the name of the host",
            " session",
            " default",
            "                       ↵ next    esc cancel",
        ]
    );
    // The names of what the empty fields stand for follow the address.
    press(&mut window, &[b"dev@studio", TAB, TAB, b"agents"]);
    assert_eq!(
        rows(&mut window),
        [
            " add machine",
            " address                                 4 hosts in ~/.ssh/config",
            " dev@studio",
            " name",
            " studio/agents",
            " session",
            " agents",
            "                       ↵ add    esc cancel",
        ]
    );
}

#[test]
fn the_cursor_is_in_the_field_with_the_focus() {
    let mut window = form();
    let mut cursor = || {
        let frame = window.draw();
        let cursor = frame.cursor.expect("cursor");
        let fields = &window.state.hits.add_machine.fields;
        let mut field = fields.iter();
        let at = field.position(|(rect, _)| rect.y + 1 == cursor.y);
        press(&mut window, &[TAB]);
        at.expect("field")
    };
    assert_eq!([cursor(), cursor(), cursor(), cursor()], [0, 1, 2, 0]);
    press(&mut window, &[BACK_TAB, BACK_TAB]);
    press(&mut window, &[b"x"]);
    assert!(rows(&mut window).contains(&" x".to_owned()));
}

fn suggestions(window: &mut Window) -> Vec<String> {
    window.draw();
    let hosts = window.state.hits.add_machine.hosts.iter();
    hosts.map(|(_, host)| host.clone()).collect()
}

#[test]
fn typing_filters_the_hosts_and_the_arrows_pick_one() {
    let mut window = form();
    press(&mut window, &[b"STU"]);
    assert_eq!(suggestions(&mut window), ["studio", "studio-old"]);
    press(&mut window, &[DOWN, DOWN, DOWN, UP, DOWN, ENTER]);
    let shown = rows(&mut window);
    assert_eq!(shown[2], " studio-old");
    assert_eq!(shown[4], " studio-old", "its name");
    assert!(suggestions(&mut window).is_empty(), "the next field");

    // What stands before the @ stays, and a host that is typed is none to pick.
    let mut window = form();
    press(&mut window, &[b"dev@stu"]);
    assert_eq!(suggestions(&mut window), ["studio", "studio-old"]);
    let old = window.state.hits.add_machine.hosts[1].0;
    click(&mut window, old);
    assert_eq!(rows(&mut window)[2], " dev@studio-old");
    let address = window.state.hits.add_machine.fields[0].0;
    click(&mut window, address);
    assert!(suggestions(&mut window).is_empty());
    assert!(window.state.take_machine_requests().is_empty());
}

#[test]
fn a_long_list_of_hosts_scrolls_to_the_picked_one() {
    let mut window = form();
    window.state.handle_machine_event(MachineEvent::Found {
        saved: Vec::new(),
        hosts: (1..=9).map(|at| format!("build{at}")).collect(),
    });
    assert_eq!(suggestions(&mut window).len(), 4);
    press(&mut window, &[DOWN; 6]);
    assert_eq!(suggestions(&mut window).last().unwrap(), "build6");
    press(&mut window, &[ENTER]);
    assert_eq!(rows(&mut window)[2], " build6");
}

#[test]
fn what_is_wrong_is_said_before_anything_runs() {
    let note = |keys: &[&[u8]]| {
        let mut window = form();
        press(&mut window, keys);
        assert!(window.state.take_machine_requests().is_empty(), "{keys:?}");
        let rows = rows(&mut window);
        rows[rows.len() - 2].trim().to_owned()
    };
    for (keys, wrong) in [
        (&[ENTER][..], "type an address"),
        (&[b"-oProxyCommand=x", ENTER], "cannot start with -"),
        (&[b"ssh studio", ENTER], "has no spaces"),
        (&[b"ssh://dev:secret@studio", ENTER], "password"),
        (&[b"studio", ENTER, b"Desk", ENTER], "named Desk exists"),
        (&[b"studio", ENTER, ENTER, b"a/b", ENTER], "and '-'"),
        (&[b"dev@desk", ENTER, ENTER, ENTER], "saved already as Desk"),
        // Straight to the last field.
        (&[TAB, TAB, ENTER], "type an address"),
    ] {
        let note = note(keys);
        assert!(note.contains(wrong), "{keys:?}: {note}");
    }
    // The next letter takes the note away.
    let mut window = form();
    press(&mut window, &[ENTER, b"s"]);
    assert!(!rows(&mut window).join(" ").contains("type an address"));
}

#[test]
fn the_last_enter_asks_for_the_machine_and_the_steps_show() {
    let mut window = form();
    press(&mut window, &[b" dev@studio ", ENTER, b"Attic", ENTER]);
    press(&mut window, &[b"agents", ENTER]);
    let (machine, attempt) = added(&mut window);
    assert_eq!(
        (&*machine.target, &*machine.label, &*machine.session),
        ("dev@studio", "Attic", "agents")
    );
    let steps = |window: &mut Window| rows(window)[1..].to_vec();
    assert_eq!(
        steps(&mut window),
        [
            " ◐ connect to dev@studio",
            " · check herdr there",
            " · save it as Attic",
            "                            esc cancel",
        ]
    );
    // It takes no text now.
    press(&mut window, &[b"x", TAB, ENTER]);
    assert!(window.state.take_machine_requests().is_empty());
    tell(&mut window, &attempt, Progress::Connected);
    assert_eq!(steps(&mut window)[1], " ◐ check herdr there");
    tell(&mut window, &attempt, Progress::Checked);
    assert_eq!(steps(&mut window).len(), 3, "too late to cancel");
    press(&mut window, &[ESC]);
    assert_eq!(steps(&mut window)[2], " ◐ save it as Attic");
    tell(&mut window, &attempt, Progress::Saved);
    assert_eq!(
        steps(&mut window),
        [
            " ✓ connect to dev@studio",
            " ✓ check herdr there",
            " ✓ save it as Attic",
            " Saved. It shows in the sidebar in a moment.",
            "                             ↵ close",
        ]
    );
    tell(&mut window, &attempt, Progress::Finished);
    assert!(window.state.overlay.is_none());
}

#[test]
fn escape_cancels_and_an_answer_to_a_cancelled_one_changes_nothing() {
    let (mut window, attempt) = sent();
    press(&mut window, &[ESC]);
    assert!(attempt.cancelled.load(Ordering::Acquire));
    let shown = rows(&mut window);
    assert_eq!(shown[shown.len() - 2], " cancelled, nothing is saved");
    assert_eq!(shown[2], " studio", "the fields are as they were");
    tell(&mut window, &attempt, Progress::Saved);
    assert_eq!(rows(&mut window), shown);
    // Again, and the answer to the first one is still none.
    press(&mut window, &[ENTER]);
    let (_, second) = added(&mut window);
    tell(&mut window, &attempt, Progress::Failed("old".into()));
    assert_eq!(rows(&mut window)[1], " ◐ connect to studio");
    // A form that goes away ends its work.
    assert!(!second.cancelled.load(Ordering::Acquire));
    window.state.overlay = None;
    assert!(second.cancelled.load(Ordering::Acquire));
    tell(&mut window, &second, Progress::Failed("late".into()));
    assert!(window.state.overlay.is_none());
}

#[test]
fn a_failure_says_why_and_can_be_tried_again() {
    let (mut window, attempt) = sent();
    tell(&mut window, &attempt, Progress::Connected);
    let error = "ssh: \x1b]52;c;eA==\x07 no route";
    tell(&mut window, &attempt, Progress::Failed(error.into()));
    assert_eq!(
        rows(&mut window)[1..],
        [
            " ✓ connect to studio",
            " × check herdr there",
            " · save it as studio",
            r" ssh: \x1b]52;c;eA==\x07 no route",
            " Nothing is saved.",
            "                     ↵ try again    esc back",
        ]
    );
    let again = window.state.hits.overlay_primary;
    click(&mut window, again);
    let (machine, attempt) = added(&mut window);
    assert_eq!(machine.target, "studio");
    tell(&mut window, &attempt, Progress::Failed("no route".into()));
    window.draw();
    let back = window.state.hits.overlay_cancel;
    click(&mut window, back);
    assert_eq!(rows(&mut window)[2], " studio");
    press(&mut window, &[ESC]);
    assert!(window.state.overlay.is_none());
}

#[test]
fn a_person_answers_in_a_tab_on_this_computer() {
    let (mut window, attempt) = sent();
    // The window looks at another machine.
    let far = window.lab.clone();
    window.state.activate_endpoint_projection(&far);
    let mut snapshot = window.state.snapshot.as_deref().expect("snapshot").clone();
    snapshot.revision += 1;
    let mut picture = surface();
    picture.boot_id = snapshot.boot_id.clone();
    picture.projection_revision = snapshot.revision;
    window.state.set_snapshot(Box::new(snapshot));
    window.state.set_pane_surface(picture);
    tell(&mut window, &attempt, Progress::Connected);
    let needed = Progress::Person(PersonNeeded::Install);
    tell(&mut window, &attempt, needed);
    assert_eq!(
        rows(&mut window)[1..],
        [
            " ✓ connect to studio",
            " ! check herdr there",
            " · save it as studio",
            " Herdr is not installed on studio. A tab on this computer asks",
            " whether to install it there.",
            "                     ↵ open a tab    esc back",
        ]
    );
    press(&mut window, &[ENTER, ENTER]);
    let requests = window.state.take_machine_requests();
    let [MachineRequest::OpenTab {
        machine,
        workspace_id,
        attempt,
    }] = &requests[..]
    else {
        panic!("{requests:?}");
    };
    assert_eq!(machine.target, "studio");
    assert_eq!(workspace_id.as_deref(), Some("space_reviewer"));
    assert_eq!(rows(&mut window).last().unwrap(), " opening a tab…");
    let outcome = tell(&mut window, attempt, Progress::Tab(Ok("tab_9".into())));
    assert!(window.state.overlay.is_none());
    assert!(
        matches!(
            &outcome.actions[..],
            [ClientShellAction::ActivateEndpoint {
                endpoint_id: ClientEndpointId::Local,
                target: Some(ClientEndpointFocusTarget::Tab(tab)),
            }] if tab == "tab_9"
        ),
        "{:?}",
        outcome.actions
    );
}

#[test]
fn every_reason_for_a_person_has_its_step_and_words() {
    for (needed, step, words) in [
        (PersonNeeded::Login, 1, "password"),
        (PersonNeeded::HostKey, 1, "host key"),
        (PersonNeeded::Install, 2, "not installed"),
        (PersonNeeded::Update, 2, "replace"),
        (PersonNeeded::Restart, 2, "programs in its panes"),
    ] {
        let (mut window, attempt) = sent();
        tell(&mut window, &attempt, Progress::Person(needed));
        let rows = rows(&mut window);
        assert!(rows[step].starts_with(" ! "), "{rows:?}");
        assert!(rows[4..].join("").contains(words), "{rows:?}");
        assert!(rows.last().unwrap().contains("↵ open a tab"));
    }
}

#[test]
fn without_a_tab_the_form_has_the_command_with_its_words_quoted() {
    let mut window = form();
    press(
        &mut window,
        &[b"studio", ENTER, b"it's $(mine)", ENTER, ENTER],
    );
    let (_, attempt) = added(&mut window);
    tell(&mut window, &attempt, Progress::Person(PersonNeeded::Login));
    press(&mut window, &[ENTER]);
    let requests = window.state.take_machine_requests();
    let [MachineRequest::OpenTab { attempt, .. }] = &requests[..] else {
        panic!("{requests:?}");
    };
    let error = Progress::Tab(Err("no server".into()));
    tell(&mut window, attempt, error);
    // Wrapped where the box ends.
    let rows = rows(&mut window)[4..].join("");
    assert!(rows.contains("No tab: no server"), "{rows}");
    assert!(rows.contains("studio --label"), "{rows}");
    assert!(rows.contains(r"'it'\''s $(mine)'"), "{rows}");
}

#[test]
fn a_paste_goes_into_the_field() {
    let mut window = form();
    press(&mut window, &[b"\x1b[200~dev@studio\n\x1b[201~"]);
    assert_eq!(rows(&mut window)[2], " dev@studio");
    assert!(window.state.take_machine_requests().is_empty());
}

#[test]
fn a_small_window_has_fewer_hosts_and_a_tiny_one_says_so() {
    let mut window = form();
    let all = rows_at(&mut window, COLS, 24);
    assert!(all.iter().any(|row| row.contains("studio-old")), "{all:?}");
    let few = rows_at(&mut window, COLS, 16);
    assert!(few.iter().any(|row| row.contains("session")), "{few:?}");
    assert!(few.iter().any(|row| row.contains("esc cancel")), "{few:?}");
    assert!(window.state.hits.add_machine.hosts.len() < 4);
    let none = rows_at(&mut window, COLS, 12);
    assert!(
        none.iter()
            .any(|row| row.contains("make the window larger")),
        "{none:?}"
    );
    press(&mut window, &[ESC]);
    assert!(window.state.overlay.is_none());
}
