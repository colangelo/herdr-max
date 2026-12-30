//! The colour and the icon of a superspace (fork issue 645).

use super::ghosts::{text, Window, COLS, MERGED};
use super::superspaces::{choose, click, config, header, start, window};
use super::*;
use crate::client::shell::preferences;
use crate::client::shell::superspaces::panes::Choice;
use crate::config::SpacesGroupingConfig;
use crate::workspace::appearance::SpaceAppearance;
use ratatui::style::Color;

/// `site` is green with a globe of two cells, `lab` has nothing.
const TABLES: &str = r##"
[[superspaces]]
name = "site"
folder = "~/dev/site"
color = "#00ff10"
icon = "🌐"

[[superspaces]]
name = "lab"
machine = "lab"
"##;
const GREEN: Color = Color::Rgb(0, 255, 16);

fn with_looks(grouping: SpacesGroupingConfig) -> Config {
    let mut config = config(grouping);
    config.superspaces = toml::from_str::<Config>(TABLES)
        .expect("tables")
        .superspaces;
    config
}

fn look(color: Option<&str>, icon: Option<&str>) -> SpaceAppearance {
    SpaceAppearance {
        color: color.map(str::to_owned),
        glyph: icon.map(str::to_owned),
    }
}

fn set(window: &mut Window, name: &str, look: Option<SpaceAppearance>) {
    let choice: Choice = (name != "all").then(|| name.to_owned());
    window
        .state
        .set_superspace_look(choice, look, &mut ClientShellInput::default());
}

/// The colour of the cell that has `text` first in `rect`, and whether it is bold.
fn style_of(frame: &FrameData, rect: Rect, text: &str) -> (u32, bool) {
    let row = usize::from(rect.y) * usize::from(frame.width);
    let cells = &frame.cells[row + usize::from(rect.x)..row + usize::from(rect.right())];
    let mut cells = cells.iter();
    let cell = cells.find(|cell| cell.symbol == text);
    let cell = cell.unwrap_or_else(|| panic!("no {text}"));
    (cell.fg, cell.modifier & Modifier::BOLD.bits() != 0)
}

fn rgb(color: Color) -> u32 {
    crate::protocol::color_to_u32(color)
}

/// The lines of the header without the numbers.
fn names(window: &mut Window) -> Vec<String> {
    let rows = header(window).into_iter().skip(1);
    rows.map(|row| {
        // The second cell of a wide icon is an empty one.
        let row = row
            .chars()
            .take(18)
            .collect::<String>()
            .replace("🌐 ", "🌐");
        row.split(" [").next().unwrap_or(&row).to_owned()
    })
    .collect()
}

/// Opens the menu on the line of the superspace at `line`, and then the picker.
fn open_picker(window: &mut Window, line: usize) {
    window.draw();
    let rect = window.state.hits.superspaces.lines[line].0;
    right_click(window, rect);
    let Some(ClientShellOverlay::ContextMenu(menu)) = &window.state.overlay else {
        panic!("no menu");
    };
    let items = menu.items();
    assert_eq!(items[0].label, "Icon & colour...");
    assert!(window.state.handle_input_bytes(b"\r").actions.is_empty());
    assert!(matches!(
        window.state.overlay,
        Some(ClientShellOverlay::SpaceAppearance(_))
    ));
}

fn right_click(window: &mut Window, at: Rect) {
    let event = crate::raw_input::RawInputEvent::Mouse(crossterm::event::MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Right),
        column: at.x + 1,
        row: at.y,
        modifiers: KeyModifiers::NONE,
    });
    window.state.handle_raw_events(vec![event]);
}

#[test]
fn a_line_has_the_colour_and_the_icon_of_its_table() {
    let mut window = window(&with_looks(MERGED));
    assert_eq!(
        names(&mut window),
        [" ›    all", "   🌐 site", "      lab"],
        "the names stand in one column"
    );
    let red = rgb(window.state.config.palette.red);
    let check = |window: &mut Window, chosen: usize| {
        let frame = window.draw();
        let lines = window.state.hits.superspaces.lines.clone();
        for (line, letter, color) in [(0, "a", red), (1, "s", rgb(GREEN)), (2, "l", red)] {
            let style = style_of(&frame, lines[line].0, letter);
            assert_eq!(style, (color, line == chosen), "{letter}");
        }
        let mark = style_of(&frame, lines[chosen].0, "›");
        assert_eq!(
            mark,
            style_of(&frame, lines[chosen].0, ["a", "s", "l"][chosen])
        );
    };
    check(&mut window, 0);
    choose(&mut window, "site");
    check(&mut window, 1);
}

#[test]
fn the_folded_header_and_the_collapsed_sidebar_have_it() {
    let mut window = window(&with_looks(MERGED));
    choose(&mut window, "site");
    window
        .state
        .toggle_superspaces(&mut ClientShellInput::default());
    let row = header(&mut window).remove(0);
    assert!(row.replace(' ', "").starts_with("▸🌐site[2]"), "{row}");
    let frame = window.draw();
    let fold = window.state.hits.superspaces.fold;
    assert_eq!(style_of(&frame, fold, "s"), (rgb(GREEN), true));

    // Somebody waits outside of it: that shows, and there is no room for both.
    window.state.sidebar_collapsed = true;
    let blocked = window
        .state
        .config
        .state_icon(AgentStatus::Blocked)
        .to_owned();
    let row = |window: &mut Window| {
        let frame = window.draw();
        let area = window.state.hits.superspaces.unfold;
        (text(&frame, area), style_of(&frame, area, "›"))
    };
    assert_eq!(
        row(&mut window),
        (format!("›s{blocked}"), (rgb(GREEN), true))
    );
    set(&mut window, "site", Some(look(Some("teal"), Some("★"))));
    assert_eq!(row(&mut window).0, format!("›★{blocked}"));
}

#[test]
fn the_menu_opens_the_picker_and_its_choice_wins_over_the_table() {
    let mut window = window(&with_looks(MERGED));
    open_picker(&mut window, 1);
    // The preview is the line as it will be.
    let rows = frame_rows(&window.draw());
    assert!(rows.iter().any(|row| row.contains("icon & colour")));
    assert!(!rows.iter().any(|row| row.contains("to repo")));
    let Some(ClientShellOverlay::SpaceAppearance(picker)) = &mut window.state.overlay else {
        panic!("no picker");
    };
    assert_eq!(picker.draft(), look(Some("#00ff10"), Some("🌐")));
    assert_eq!(picker.label, "site");
    (picker.color, picker.glyph) = (Some("teal".into()), Some("★".into()));
    let outcome = window.state.handle_input_bytes(b"\r");
    assert!(outcome.actions.is_empty(), "no server hears of it");
    assert!(outcome.requests.is_empty());
    assert!(window.state.overlay.is_none());
    assert_eq!(names(&mut window)[1], "   ★ site");

    // Taken back, it is what the table says.
    open_picker(&mut window, 1);
    window.state.handle_input_bytes(b"\x1b[3~");
    assert!(window.state.overlay.is_none());
    let row = names(&mut window).remove(1);
    assert_eq!(row, "   🌐 site");
}

#[test]
fn all_and_a_machine_have_it_too_and_none_can_be_chosen() {
    let mut per_machine = config(MERGED);
    per_machine.superspaces = Default::default();
    per_machine.ui.superspace_machines = true;
    let mut machines = window(&per_machine);
    open_picker(&mut machines, 0);
    for bytes in [&b"rocket"[..], b"\r"] {
        machines.state.handle_input_bytes(bytes);
    }
    set(&mut machines, "Lab", Some(look(Some("sky"), None)));
    let rows = names(&mut machines);
    assert!(rows[0].starts_with(" › ") && rows[0].ends_with(" all"));
    assert_eq!(rows[0].chars().count(), " › x all".chars().count());
    let frame = machines.draw();
    let lines = &machines.state.hits.superspaces.lines;
    let lab = lines.iter().find(|(_, place)| *place == Some(1));
    let (r, g, b) = crate::workspace::appearance::color_rgb("sky").expect("sky");
    let (color, _) = style_of(&frame, lab.expect("lab").0, "L");
    assert_eq!(color, rgb(Color::Rgb(r, g, b)));

    // Without a colour and an icon, over a table that has them.
    let mut window = window(&with_looks(MERGED));
    set(&mut window, "site", Some(SpaceAppearance::default()));
    assert_eq!(names(&mut window)[1], "   site");
    let frame = window.draw();
    let site = window.state.hits.superspaces.lines[1].0;
    let red = rgb(window.state.config.palette.red);
    assert_eq!(style_of(&frame, site, "s"), (red, false));
}

#[test]
fn a_right_click_works_on_the_folded_line_and_not_on_the_title() {
    let mut window = window(&with_looks(MERGED));
    choose(&mut window, "site");
    window.draw();
    let title = window.state.hits.superspaces.fold;
    right_click(&mut window, title);
    assert!(window.state.overlay.is_none());
    window
        .state
        .toggle_superspaces(&mut ClientShellInput::default());
    window.draw();
    let line = window.state.hits.superspaces.fold;
    right_click(&mut window, line);
    let Some(ClientShellOverlay::ContextMenu(menu)) = &window.state.overlay else {
        panic!("no menu");
    };
    assert!(matches!(
        &menu.target,
        ClientContextMenuTarget::Superspace { choice: Some(name), .. } if name == "site"
    ));
}

#[test]
fn the_picker_of_superspaces_and_the_search_show_it() {
    let mut config = with_looks(MERGED);
    config.ui.sidebar_search = true;
    config.keys = toml::from_str::<Config>("[keys]\nsuperspace_picker = \"f5\"")
        .expect("keys")
        .keys;
    let mut window = window(&config);
    window.draw();
    window.state.handle_input_bytes(b"\x1b[15~");
    let frame = window.draw();
    let rows = window.state.hits.superspace_picker.rows.clone();
    assert!(text(&frame, rows[1].0).contains("🌐"));
    assert_eq!(style_of(&frame, rows[1].0, "s"), (rgb(GREEN), false));
    // On the bar of the selected line everything has the colour of the bar.
    let palette = &window.state.config.palette;
    let bar = rgb(palette.accent_foreground());
    assert_eq!(style_of(&frame, rows[0].0, "a"), (bar, true));
    window.state.handle_input_bytes(b"\x1b");
    window.draw();

    window.state.handle_input_bytes(b"\x02\x0b");
    window.state.handle_input_bytes(b"site");
    let frame = window.draw();
    let line = window.state.hits.superspaces.lines[0].0;
    assert!(text(&frame, line).contains("🌐"));
    assert_eq!(style_of(&frame, line, "s"), (rgb(GREEN), false));
    click(&mut window, line);
    let superspaces = &window.state.config.superspaces;
    assert_eq!(superspaces.name(superspaces.chosen()), "site");
}

#[test]
fn in_a_narrow_sidebar_the_icon_goes_before_the_name() {
    let mut config = with_looks(MERGED);
    config.superspaces = toml::from_str::<Config>(
        "[[superspaces]]\nname = \"homepages\"\nmachine = \"lab\"\nicon = \"🌐\"",
    )
    .expect("tables")
    .superspaces;
    let mut window = window(&config);
    let blocked = window
        .state
        .config
        .state_icon(AgentStatus::Blocked)
        .to_owned();
    let mut line = |width: u16| {
        window.state.sidebar_width = width;
        let row = header(&mut window).remove(2);
        row.split_whitespace()
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    assert_eq!(line(30), ["🌐", "homepages", "[4]", "●", "1"]);
    let short = ["[4]", blocked.as_str(), "1"];
    // The name keeps 8 cells before the icon goes, and then gets shorter.
    assert_eq!(line(24), [&["🌐", "homepages"][..], &short].concat());
    let widths = (12..24).rev().map(&mut line).collect::<Vec<_>>();
    for row in widths.iter().filter(|row| row[0] == "🌐") {
        assert!(row[1].chars().count() >= 8, "{widths:?}");
    }
    let icon_gone = widths.iter().position(|row| row[0] != "🌐").expect("gone");
    assert_eq!(widths[icon_gone][0], "homepages", "{widths:?}");
    assert!(
        widths[icon_gone..].iter().all(|row| row[0] != "🌐"),
        "{widths:?}"
    );
}

#[test]
fn a_choice_is_kept_and_two_windows_do_not_lose_each_others() {
    let path = std::env::temp_dir().join(format!(
        "herdr-superspace-looks-{}.json",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path);
    let start = |config: &Config| {
        start(ClientShellConfig::from_config(config).with_preferences_path(path.clone()))
    };
    let on = with_looks(MERGED);
    let (mut first, mut second) = (start(&on), start(&on));
    set(&mut first, "site", Some(look(Some("teal"), Some("★"))));
    set(&mut second, "lab", Some(look(None, Some("♥"))));
    // Something else that the first one keeps in the file.
    choose(&mut first, "lab");
    let saved = || {
        let saved = preferences::load(&path).expect("preferences");
        saved.superspace_looks
    };
    assert_eq!(saved().len(), 2);
    assert_eq!(names(&mut start(&on))[1..], ["   ★ site", " › ♥ lab"]);
    // The first one saw the other choice when it wrote.
    assert_eq!(names(&mut first)[1..], ["   ★ site", " › ♥ lab"]);
    set(&mut second, "site", None);
    choose(&mut first, "all");
    assert_eq!(saved().into_keys().collect::<Vec<_>>(), ["lab"]);

    // A window without the feature leaves them alone.
    let mut off = with_looks(MERGED);
    off.ui.superspaces = false;
    start(&off)
        .state
        .persist_chrome_preferences(&mut ClientShellInput::default());
    assert_eq!(saved().len(), 1);
    // A look of a newer version is kept, and what is not known does not draw.
    let mut newer = preferences::load(&path).expect("preferences");
    let look = look(Some("ultraviolet"), Some("two"));
    newer.superspace_looks.insert("site".into(), look);
    preferences::store(&path, newer).expect("store");
    let mut window = start(&on);
    assert_eq!(names(&mut window)[1], "     site");
    choose(&mut window, "site");
    assert_eq!(saved().len(), 2);
    std::fs::remove_file(path).expect("remove preferences");
}

#[test]
fn a_reload_changes_the_look() {
    let mut window = window(&with_looks(MERGED));
    let mut other = with_looks(MERGED);
    let tables = TABLES.replace("🌐", "★").replace("#00ff10", "purpel");
    other.superspaces = toml::from_str::<Config>(&tables)
        .expect("tables")
        .superspaces;
    let diagnostics = window.state.config.apply_live_config(&other, &[], &[]);
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    window.state.refresh_superspaces();
    assert_eq!(names(&mut window)[1], "   ★ site");
    let frame = window.state.compose(COLS, 40).expect("frame").frame;
    let site = window.state.hits.superspaces.lines[1].0;
    let red = rgb(window.state.config.palette.red);
    assert_eq!(style_of(&frame, site, "s"), (red, false));
}
