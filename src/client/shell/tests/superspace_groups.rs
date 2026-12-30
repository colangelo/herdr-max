//! The groups that a person makes in the window (fork issue 706). Each test has a file
//! of its own for them.

use super::ghosts::{text, Window, COLS, MERGED, PER_HOST, ROWS};
use super::superspaces::{choose, click, config, goal, header, key, start};
use super::*;
use crate::client::shell::superspaces::group::Row;
use crate::client::shell::superspaces::panes::Choice;
use crate::input::KeybindAction;
use crate::workspace::appearance::SpaceAppearance;
use std::path::PathBuf;

const ENTER: &[u8] = b"\r";
const ESC: &[u8] = b"\x1b";
const TAB: &[u8] = b"\t";
const DOWN: &[u8] = b"\x1b[B";
const UP: &[u8] = b"\x1b[A";

/// The files of one test, removed at the end.
struct Files(PathBuf);

impl Files {
    fn new(name: &str) -> Self {
        let folder = std::env::temp_dir().join(format!(
            "herdr-superspace-groups-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).expect("folder");
        Self(folder)
    }

    fn groups(&self) -> PathBuf {
        self.0.join("superspaces.toml")
    }

    fn text(&self) -> String {
        std::fs::read_to_string(self.groups()).unwrap_or_default()
    }

    /// A window of `Local`, `Lab` and `Studio` with no table.
    fn window(&self) -> Window {
        self.window_of(&machines())
    }

    fn window_of(&self, config: &Config) -> Window {
        let mut config = ClientShellConfig::from_config(config)
            .with_preferences_path(self.0.join("preferences.json"));
        assert!(config.load_superspace_groups(self.groups()).is_empty());
        start(config)
    }
}

impl Drop for Files {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn machines() -> Config {
    let mut config = config(MERGED);
    config.superspaces = Default::default();
    config.ui.superspace_machines = true;
    config
}

fn press(window: &mut Window, keys: &[&[u8]]) -> ClientShellInput {
    let mut last = ClientShellInput::default();
    for bytes in keys {
        window.draw();
        last = window.state.handle_input_bytes(bytes);
    }
    last
}

fn new_group(window: &mut Window) {
    key(window, KeybindAction::AddSuperspace);
    assert!(is_open(window));
}

fn is_open(window: &Window) -> bool {
    matches!(window.state.overlay, Some(ClientShellOverlay::Group(_)))
}

/// The rows of the box, without its frame and the blank ones.
fn rows_at(window: &mut Window, cols: u16, rows: u16) -> Vec<String> {
    window.state.compose(cols, rows).expect("frame");
    let frame = window.state.compose(cols, rows).expect("frame").frame;
    let screen = text(&frame, Rect::new(0, 0, cols, rows));
    let boxed = screen.lines().filter_map(|row| {
        let (row, _) = row.rsplit_once('│')?;
        let (_, row) = row.rsplit_once('│')?;
        Some(row.trim_end().to_owned())
    });
    let boxed = boxed.filter(|row| !row.is_empty()).collect::<Vec<_>>();
    let title = [" new group", " change group", " remove group"];
    let title = boxed
        .iter()
        .position(|row| title.iter().any(|title| row.starts_with(title)));
    boxed[title.unwrap_or(boxed.len())..].to_vec()
}

fn rows(window: &mut Window) -> Vec<String> {
    rows_at(window, COLS, ROWS)
}

/// The names in the header, without their numbers.
fn lines(window: &mut Window) -> Vec<String> {
    let rows = header(window).into_iter().skip(1);
    rows.map(|row| {
        let row = row.chars().skip(3).collect::<String>();
        row.split(" [").next().unwrap_or("").trim().to_owned()
    })
    .collect()
}

fn chosen(window: &Window) -> &str {
    let superspaces = &window.state.config.superspaces;
    superspaces.name(superspaces.chosen())
}

/// Makes a group of the project on both machines.
fn with_site(files: &Files) -> Window {
    let mut window = files.window();
    new_group(&mut window);
    press(&mut window, &[b"dev/site", ENTER, ENTER, ENTER]);
    assert!(!is_open(&window), "{:?}", rows(&mut window));
    window
}

/// Opens the menu of a line and takes the entry `label`.
fn menu(window: &mut Window, name: &str, label: &str) {
    let choice: Choice = Some(name.to_owned());
    window.state.open_superspace_context_menu(choice, (1, 1));
    let labels = menu_labels(window);
    let at = labels.iter().position(|own| own == label);
    let at = at.unwrap_or_else(|| panic!("no {label} in {labels:?}"));
    let mut outcome = ClientShellInput::default();
    window.state.activate_context_menu_item(at, &mut outcome);
}

fn menu_labels(window: &Window) -> Vec<String> {
    let Some(ClientShellOverlay::ContextMenu(menu)) = &window.state.overlay else {
        panic!("no menu");
    };
    let items = menu.items().into_iter();
    items.map(|item| item.label.into_owned()).collect()
}

#[test]
fn the_form_offers_the_folders_where_agents_work_and_the_machines() {
    let files = Files::new("offers");
    let mut window = files.window();
    new_group(&mut window);
    assert_eq!(
        rows(&mut window),
        [
            " new group",
            " folders",
            " search, or type one: ~/dev/site",
            " ☐ ~/other [3]                                                Lab",
            " ☐ ~/dev/site [2]                                      Local, Lab",
            " ☐ ~/dev/site/pages [1]                                       Lab",
            " ☐ ~/notes [1]                                              Local",
            " ☐ everything on Local [2]                                  Local",
            " ☐ everything on Lab [4]                                      Lab",
            " ☐ everything on Studio [1]                                Studio",
            " name",
            " the name of the first folder",
            " Space ticks a row. Or type a part of its name, then Enter.",
            "                       ↵ tick    esc cancel",
        ]
    );
    press(&mut window, &[b" ", DOWN, b" "]);
    let ticked = rows(&mut window);
    assert!(ticked[1].ends_with("2 ticked"), "{ticked:#?}");
    assert!(ticked[3].starts_with(" ✔ ~/other"), "{ticked:#?}");
    assert!(ticked[4].starts_with(" ✔ ~/dev/site ["), "{ticked:#?}");
    assert!(ticked.contains(&" other".to_owned()), "{ticked:#?}");
    let holds = " holds 5 agents now, on Local, Lab";
    assert!(ticked.contains(&holds.to_owned()), "{ticked:#?}");
    // A blank takes the tick away again, Enter does not.
    press(&mut window, &[b" "]);
    assert!(rows(&mut window)[4].starts_with(" ☐ ~/dev/site ["));
    press(&mut window, &[b"other", ENTER]);
    assert!(rows(&mut window)[3].starts_with(" ✔ ~/other"));
    assert!(files.text().is_empty(), "nothing is written yet");
}

#[test]
fn a_new_group_has_a_line_and_the_window_goes_there() {
    let files = Files::new("new");
    let mut window = files.window();
    assert_eq!(lines(&mut window), ["all", "Local", "Lab", "Studio"]);
    new_group(&mut window);
    // The offer that matches is ticked, and nothing has to be typed as a name.
    press(&mut window, &[b"dev/site", ENTER]);
    assert!(rows(&mut window).contains(&" site".to_owned()));
    let last = press(&mut window, &[ENTER, ENTER]);
    assert!(window.state.overlay.is_none());
    assert_eq!(
        goal(last.actions.into_iter().next()).as_deref(),
        Some("writer")
    );
    assert_eq!(
        lines(&mut window),
        ["all", "site", "Local", "Lab", "Studio"]
    );
    assert_eq!(chosen(&window), "site");
    assert_eq!(window.agent_names(), ["writer", "builder"]);
    assert!(files
        .text()
        .ends_with("[[superspaces]]\nname = \"site\"\nfolder = [\"~/dev/site\"]\n"));

    // The next window has it, and the choice.
    let mut next = files.window();
    assert_eq!(lines(&mut next), ["all", "site", "Local", "Lab", "Studio"]);
    assert_eq!(chosen(&next), "site");
    // Off, the groups are as if they were not there.
    let mut off = machines();
    off.ui.superspaces = false;
    let mut off = files.window_of(&off);
    assert!(header(&mut off).is_empty());
    key(&mut off, KeybindAction::AddSuperspace);
    assert!(off.state.overlay.is_none());
    let notice = off.state.visible_endpoint_notice.take().expect("notice");
    assert_eq!(notice.title, "No superspaces");
}

#[test]
fn a_folder_can_be_typed_and_a_wrong_one_is_named() {
    let files = Files::new("typed");
    let mut window = files.window();
    new_group(&mut window);
    for (typed, problem) in [
        ("shop", "no folder has that"),
        ("~/dev/*", "takes no *"),
        ("/srv/../x", "no .."),
    ] {
        press(&mut window, &[typed.as_bytes(), ENTER]);
        let rows = rows(&mut window);
        assert!(rows.iter().any(|row| row.contains(problem)), "{rows:#?}");
        press(&mut window, &[ESC]);
        assert!(is_open(&window), "Esc clears the search first");
    }
    // A part of a path that is offered is no new folder until the person goes there.
    press(&mut window, &[b"~/dev/si"]);
    let found = rows(&mut window);
    assert!(found[3].starts_with(" ☐ ~/dev/site ["), "{found:#?}");
    assert_eq!(found[5], " + ~/dev/si");
    press(&mut window, &[DOWN, DOWN, ENTER]);
    assert!(rows(&mut window)[3].starts_with(" ✔ ~/dev/si [0]"));
    // A blank is text in a search, and a tick on a row that the person moved to.
    press(&mut window, &[b"on", b" ", b"lab"]);
    let found = rows(&mut window);
    assert!(found[3].starts_with(" ☐ everything on Lab"), "{found:#?}");
    assert_eq!(found.len(), 8, "one row: {found:#?}");
    press(&mut window, &[ESC, b"site", DOWN, b" "]);
    let found = rows(&mut window);
    assert!(found[4].starts_with(" ✔ ~/dev/site/pages"), "{found:#?}");
    press(&mut window, &[b" ", ESC]);
    press(&mut window, &[b"/", b"srv/my", b" ", b"shop/", ENTER]);
    let rows = rows(&mut window);
    assert!(rows[3].starts_with(" ✔ /srv/my shop [0]"), "{rows:#?}");
    let nobody = " No agent works there now. New ones join by themselves.";
    assert!(rows.contains(&nobody.to_owned()), "{rows:#?}");
    press(&mut window, &[TAB, b"Shop", ENTER]);
    assert!(files
        .text()
        .contains("folder = [\"~/dev/si\", \"/srv/my shop\"]"));
    assert_eq!(chosen(&window), "Shop");
}

#[test]
fn a_folder_of_this_user_is_written_below_the_home_folder() {
    let files = Files::new("home");
    let mut window = files.window();
    new_group(&mut window);
    let home = crate::config::home_env().expect("home");
    let folder = std::path::Path::new(&home).join("shop");
    let folder = folder.display().to_string();
    press(&mut window, &[folder.as_bytes(), ENTER, ENTER, ENTER]);
    assert!(
        files.text().contains("folder = [\"~/shop\"]"),
        "{}",
        files.text()
    );
}

#[test]
fn a_name_is_that_of_one_line_only() {
    let files = Files::new("names");
    let mut window = with_site(&files);
    for taken in ["SITE", "all", "studio", "local"] {
        new_group(&mut window);
        press(
            &mut window,
            &[b"notes", ENTER, ENTER, taken.as_bytes(), ENTER],
        );
        let rows = rows(&mut window);
        let says = format!(" `{taken}` is the name of another line");
        assert!(rows.contains(&says), "{rows:#?}");
        press(&mut window, &[ESC]);
        assert!(window.state.overlay.is_none());
    }
    // Without a name the first free one is taken.
    new_group(&mut window);
    press(&mut window, &[b"dev/site", ENTER, ENTER, ENTER]);
    assert_eq!(lines(&mut window)[..3], ["all", "site", "site 2"]);
    // Nothing ticked is no group.
    new_group(&mut window);
    press(&mut window, &[TAB, b"empty", ENTER]);
    let rows = rows(&mut window);
    assert!(
        rows.contains(&" tick a folder first".to_owned()),
        "{rows:#?}"
    );
}

#[test]
fn a_change_keeps_the_choice_and_the_look() {
    let files = Files::new("change");
    let mut window = with_site(&files);
    let look = SpaceAppearance {
        color: Some("teal".into()),
        glyph: Some("★".into()),
    };
    let mut outcome = ClientShellInput::default();
    window
        .state
        .set_superspace_look(Some("site".into()), Some(look), &mut outcome);
    window
        .state
        .toggle_superspace_machine(Some("site".into()), &mut outcome);
    menu(&mut window, "site", "Edit group...");
    let form = rows(&mut window);
    assert_eq!(form[0], " change group site");
    assert!(form[3].starts_with(" ✔ ~/dev/site ["), "{form:#?}");
    press(&mut window, &[b"notes", ENTER, TAB, b" two", ENTER]);
    assert!(window.state.overlay.is_none());
    assert_eq!(chosen(&window), "site two");
    assert_eq!(window.agent_names(), ["reviewer", "writer", "builder"]);
    assert!(header(&mut window)[2].contains("★ site two [3]"));
    assert_eq!(files.text().matches("\nname = ").count(), 1);

    // The file of the window has it under the new name only.
    let saved = std::fs::read_to_string(files.0.join("preferences.json")).expect("file");
    let saved = serde_json::from_str::<serde_json::Value>(&saved).expect("json");
    assert_eq!(saved["superspace"], "site two");
    let names = |key: &str| {
        let names = saved[key].as_object().expect(key).keys();
        names.cloned().collect::<Vec<_>>()
    };
    assert_eq!(names("superspace_looks"), ["site two"]);
    assert_eq!(names("superspace_hidden_machines"), ["site two"]);
    // The same name is no other line.
    menu(&mut window, "site two", "Edit group...");
    press(&mut window, &[TAB, ENTER]);
    assert!(window.state.overlay.is_none());
}

#[test]
fn a_removed_group_leaves_its_agents_and_is_forgotten() {
    let files = Files::new("remove");
    let mut window = with_site(&files);
    let look = SpaceAppearance {
        color: Some("teal".into()),
        glyph: None,
    };
    let mut outcome = ClientShellInput::default();
    window
        .state
        .set_superspace_look(Some("site".into()), Some(look), &mut outcome);
    menu(&mut window, "site", "Remove group...");
    let question = rows(&mut window);
    assert_eq!(question[0], " remove group site?");
    press(&mut window, &[ESC]);
    assert_eq!(lines(&mut window)[1], "site", "a no");
    menu(&mut window, "site", "Remove group...");
    let last = press(&mut window, &[ENTER]);
    assert!(last.actions.is_empty() && last.requests.is_empty());
    assert_eq!(lines(&mut window), ["all", "Local", "Lab", "Studio"]);
    assert_eq!(chosen(&window), "all");
    assert_eq!(window.agent_names().len(), 7);
    assert!(!files.text().contains("name = "));
    let saved = std::fs::read_to_string(files.0.join("preferences.json")).expect("file");
    assert!(
        !saved.contains("teal") && !saved.contains("site"),
        "{saved}"
    );
}

#[test]
fn only_a_group_can_be_changed_here() {
    let files = Files::new("whose");
    let mut both = machines();
    both.superspaces = config(MERGED).superspaces;
    let mut window = files.window_of(&both);
    new_group(&mut window);
    press(&mut window, &[b"notes", ENTER, ENTER, ENTER]);
    // `lab` is a table of the machine `Lab`, so that has no other line.
    let all = ["all", "site", "lab", "notes", "Local", "Studio"];
    assert_eq!(lines(&mut window), all);
    let group = [
        "Icon & colour...",
        "Edit group...",
        "Hide machine name",
        "Remove group...",
    ];
    for (name, labels) in [
        ("notes", &group[..]),
        ("site", &["Icon & colour...", "Hide machine name"]),
        ("Studio", &["Icon & colour...", "Hide machine name"]),
    ] {
        window
            .state
            .open_superspace_context_menu(Some(name.into()), (1, 1));
        assert_eq!(menu_labels(&window), labels, "{name}");
        window.state.overlay = None;
    }
}

#[test]
fn two_windows_do_not_take_groups_from_each_other() {
    let files = Files::new("two");
    let mut first = files.window();
    let mut second = with_site(&files);
    assert_eq!(lines(&mut first).len(), 4);
    new_group(&mut first);
    assert_eq!(lines(&mut first).len(), 5, "it looks again");
    press(&mut first, &[b"notes", ENTER, ENTER, ENTER]);
    assert_eq!(lines(&mut first)[..3], ["all", "site", "notes"]);
    // One that went in the other window is not made again by a change here.
    menu(&mut first, "site", "Edit group...");
    menu(&mut second, "site", "Remove group...");
    press(&mut second, &[ENTER]);
    press(&mut first, &[TAB, b"x", ENTER]);
    let rows = rows(&mut first);
    assert!(
        rows.iter()
            .any(|row| row.contains("not in superspaces.toml any more")),
        "{rows:#?}"
    );
    press(&mut first, &[ESC]);
    window_menu_of_a_group_that_went(&mut first);
}

/// Its line can still be there. The entry then only takes the line away.
fn window_menu_of_a_group_that_went(window: &mut Window) {
    assert_eq!(lines(window)[1], "site");
    menu(window, "site", "Edit group...");
    assert!(window.state.overlay.is_none());
    assert_eq!(lines(window)[1], "notes");
}

#[test]
fn a_damaged_file_costs_only_the_groups_and_is_not_written() {
    let files = Files::new("damaged");
    std::fs::write(files.groups(), "[[superspaces]\n").expect("file");
    let mut config = ClientShellConfig::from_config(&machines());
    let problems = config.load_superspace_groups(files.groups());
    assert_eq!(problems.len(), 1);
    let summary = crate::config::config_diagnostic_summary(&problems).expect("summary");
    assert!(summary.starts_with("superspaces.toml; "), "{summary}");
    let mut window = start(config);
    assert_eq!(lines(&mut window).len(), 4);
    new_group(&mut window);
    press(&mut window, &[b"notes", ENTER, ENTER, ENTER]);
    let form = rows(&mut window);
    assert!(form.iter().any(|row| row.contains("TOML")), "{form:#?}");
    assert_eq!(files.text(), "[[superspaces]\n");
    // A file that breaks while the window is open takes nothing away.
    std::fs::remove_file(files.groups()).expect("file");
    press(&mut window, &[ENTER]);
    assert_eq!(lines(&mut window)[1], "notes");
    std::fs::write(files.groups(), "[[superspaces]\n").expect("file");
    assert_eq!(window.state.config.superspaces.reload_groups().len(), 1);
    window.state.refresh_superspaces();
    assert_eq!(lines(&mut window)[1], "notes");
}

#[test]
fn the_form_takes_the_mouse() {
    let files = Files::new("mouse");
    let mut window = files.window();
    new_group(&mut window);
    window.draw();
    let row = |window: &Window, at: usize| {
        let rows = window.state.hits.group_form.rows.iter();
        let mut rows = rows.filter(|(_, row)| *row == Row::Offer(at));
        rows.next().expect("row").0
    };
    let second = row(&window, 1);
    click(&mut window, second);
    assert!(rows(&mut window)[4].starts_with(" ✔ ~/dev/site ["));
    let third = row(&window, 2);
    click(&mut window, third);
    click(&mut window, third);
    assert!(rows(&mut window)[5].starts_with(" ☐ ~/dev/site/pages"));
    let next = window.state.hits.overlay_primary;
    click(&mut window, next);
    let last = rows(&mut window).pop().expect("buttons");
    assert!(last.contains("↵ add"), "{last}");
    let search = window.state.hits.group_form.search;
    click(&mut window, search);
    assert!(rows(&mut window).pop().expect("buttons").contains("↵ next"));
    let name = window.state.hits.group_form.name;
    click(&mut window, name);
    let add = window.state.hits.overlay_primary;
    click(&mut window, add);
    assert_eq!(lines(&mut window)[1], "site");
    new_group(&mut window);
    window.draw();
    let cancel = window.state.hits.overlay_cancel;
    click(&mut window, cancel);
    assert!(window.state.overlay.is_none());
}

#[test]
fn many_folders_scroll_and_a_small_window_says_so() {
    let files = Files::new("many");
    let mut window = files.window();
    let mut snapshot = super::superspaces::there();
    snapshot.revision += 1;
    let (agent, pane) = (snapshot.agents[0].clone(), snapshot.panes[0].clone());
    for at in 0..30 {
        let id = format!("more_{at:02}");
        let (mut agent, mut pane) = (agent.clone(), pane.clone());
        agent.pane_id = id.clone();
        pane.cwd = Some(format!("/srv/project {at:02}"));
        pane.pane_id = id;
        snapshot.agents.push(agent);
        snapshot.panes.push(pane);
    }
    window.back(snapshot);
    new_group(&mut window);
    window.draw();
    let shown = window.state.hits.group_form.rows.len();
    for _ in 0..20 {
        press(&mut window, &[DOWN]);
    }
    press(&mut window, &[b" "]);
    let form = rows(&mut window);
    let last = form.iter().rfind(|row| row.contains("/srv/")).expect("row");
    assert!(last.starts_with(" ✔ /srv/project"), "{form:#?}");
    assert_eq!(window.state.hits.group_form.rows.len(), shown);
    press(&mut window, &[UP]);
    let moved = rows(&mut window);
    assert_eq!(moved[3], form[3], "the rows stay until the bar leaves them");
    // Every size draws, and in a very small one it says why there is no form.
    for cols in [20, 30, 45, 60, 110] {
        for height in 5..30 {
            window.state.compose(cols, height);
        }
    }
    let small = rows_at_any(&mut window, 60, 11);
    assert!(small.contains("make the window larger"), "{small}");
}

fn rows_at_any(window: &mut Window, cols: u16, rows: u16) -> String {
    window.state.compose(cols, rows).expect("frame");
    let frame = window.state.compose(cols, rows).expect("frame").frame;
    text(&frame, Rect::new(0, 0, cols, rows))
}

#[test]
fn a_window_with_one_machine_starts_from_the_menu() {
    let files = Files::new("one");
    let config = ClientShellConfig::from_config(&machines());
    let mut config = config.with_preferences_path(files.0.join("preferences.json"));
    config.load_superspace_groups(files.groups());
    let mut state = ClientShellState::new(config);
    let agents = [("reviewer", crate::api::schema::AgentStatus::Idle, 1)];
    let mut snapshot = super::background_order::machine("boot-1", &agents, "");
    snapshot.panes[0].pane_id = "reviewer".into();
    snapshot.panes[0].cwd = Some("/Users/dev/notes".into());
    state.set_snapshot(Box::new(snapshot));
    state.set_pane_surface(surface());
    state.compose(COLS, ROWS).expect("frame");
    assert!(state.hits.superspaces.area.is_empty(), "as without them");
    let snapshot = state.snapshot.as_deref().expect("snapshot");
    let items = super::super::global_menu::global_menu_items(snapshot, &state.config);
    let at = items.iter().position(|(label, _)| *label == "new group");
    let mut outcome = ClientShellInput::default();
    state.toggle_global_menu();
    state.activate_global_menu_item(at.expect("entry"), &mut outcome);
    let Some(ClientShellOverlay::Group(_)) = &state.overlay else {
        panic!("no form");
    };
    for bytes in [ENTER, ENTER, ENTER] {
        state.handle_input_bytes(bytes);
    }
    assert!(state.overlay.is_none());
    state.compose(COLS, ROWS).expect("frame");
    let frame = state.compose(COLS, ROWS).expect("frame").frame;
    let rows = text(&frame, state.hits.superspaces.area);
    let rows = rows.lines().map(str::trim_end).collect::<Vec<_>>();
    assert!(rows[0].starts_with(" ▾ superspaces (1)"), "{rows:#?}");
    assert_eq!(rows[1..3], ["   all [1]", " › notes [1]"]);
}

#[test]
fn a_repository_is_offered_for_all_its_worktrees() {
    let files = Files::new("worktrees");
    let mut window = files.window();
    let mut snapshot = super::superspaces::there();
    snapshot.revision += 1;
    let folders = [
        "/home/dev/shop",
        "/home/dev/trees/fix",
        "/home/dev/shop/api",
    ];
    for (at, folder) in folders.into_iter().enumerate() {
        snapshot.panes[at].cwd = Some(folder.into());
        snapshot.workspaces[at].worktree = Some(crate::protocol::ClientShellWorktree {
            key: "/home/dev/shop/.git".into(),
            label: "shop".into(),
            is_linked_worktree: at == 1,
        });
    }
    // The home folder and the disk would hold almost everything.
    snapshot.panes[3].cwd = Some("/home/dev".into());
    window.back(snapshot);
    new_group(&mut window);
    let form = rows(&mut window);
    assert!(form[3].starts_with(" ☐ ~/shop [3] "), "{form:#?}");
    let folders = form.iter().filter(|row| row.starts_with(" ☐ ~"));
    let folders = folders.map(|row| row.split(' ').nth(2).unwrap_or(""));
    let folders = folders.collect::<Vec<_>>();
    assert_eq!(folders, ["~/shop", "~/dev/site", "~/notes", "~/shop/api"]);
}

#[test]
fn a_group_can_be_of_machines_and_a_gone_one_is_named() {
    let files = Files::new("machines");
    let mut window = files.window();
    new_group(&mut window);
    press(
        &mut window,
        &[b"on lab", ENTER, b"on studio", ENTER, ENTER, b"far", ENTER],
    );
    let saved = files.text();
    let form = rows(&mut window);
    assert!(
        saved.contains("machine = [\"Lab\", \"Studio\"]"),
        "{saved} {form:#?}"
    );
    assert_eq!(lines(&mut window), ["all", "far", "Local", "Lab", "Studio"]);
    assert_eq!(window.agent_names().len(), 5);
    let written = "[[superspaces]]\nname = \"old\"\nmachine = [\"attic\"]\n";
    std::fs::write(files.groups(), written).expect("file");
    window.state.config.superspaces.reload_groups();
    window.state.refresh_superspaces();
    let header = header(&mut window);
    assert_eq!(header[2], "   old [0]          no such machine");
    // The form keeps what it does not know.
    menu(&mut window, "old", "Edit group...");
    let form = rows(&mut window);
    assert!(
        form[3].starts_with(" ✔ everything on attic [0]"),
        "{form:#?}"
    );
    press(&mut window, &[TAB, b"er", ENTER]);
    assert_eq!(files.text(), written.replace("old", "older"));
}

#[test]
fn the_picker_has_a_row_for_a_new_group() {
    let files = Files::new("picker");
    let mut window = files.window();
    key(&mut window, KeybindAction::SuperspacePicker);
    press(&mut window, &[b"shop", ENTER]);
    let form = rows(&mut window);
    assert!(form.contains(&" shop".to_owned()), "{form:#?}");
    press(&mut window, &[b"notes", ENTER, ENTER, ENTER]);
    assert_eq!(chosen(&window), "shop");
    choose(&mut window, "all");
    let mut per_host = machines();
    per_host.ui.spaces_grouping = PER_HOST;
    assert_eq!(lines(&mut files.window_of(&per_host))[1], "shop");
}
