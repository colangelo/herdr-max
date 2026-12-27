//! The tab bar with `ui.tab_bar_style = "coins"` (fork issue 569). The
//! numbers in the comments are the rows of the table in
//! openspec/changes/coin-tab-bar/design.md.
use super::*;
use crate::api::schema::AgentStatus;
use crate::client::endpoint::{ProfileId, SavedSshEndpoint};
use crate::config::TabBarStyleConfig;
use crate::protocol::{
    ClientPaneTaskSummary, ClientShellResourceFacts, ClientShellTabStatusSegment,
    ClientTabBarNotification, ClientTabBarStyle, ClientWorkspaceAppearance,
};
use ratatui::buffer::Cell;
use ratatui::style::Color;

const LEFT: &str = "\u{e0b6}";
const RIGHT: &str = "\u{e0b4}";
const BELL: &str = "\u{f009a}";
const BRIEFCASE: &str = "\u{f00d6}";

/// The space `infra` with `count` tabs, `active` (from 0) in front. Tab 1 has
/// no name and runs claude; tab 2 works, 3 is done, 4 waits, 5 has no agent.
fn tabs(count: usize, active: usize) -> ClientShellSnapshot {
    let mut projected = snapshot();
    projected.workspaces[0].label = "infra".into();
    let tab = projected.tabs[0].clone();
    let agent = ClientShellAgent {
        pane_id: String::new(),
        workspace_id: tab.workspace_id.clone(),
        tab_id: String::new(),
        name: None,
        display_agent: Some("claude".into()),
        agent: Some("claude".into()),
        title: None,
        terminal_title: None,
        terminal_title_stripped: None,
        agent_status: AgentStatus::Idle,
        state_change_seq: 0,
        state_labels: Vec::new(),
        tokens: Vec::new(),
        focused: false,
    };
    projected.tabs.clear();
    projected.agents.clear();
    for index in 0..count {
        let number = index + 1;
        let status = match number {
            2 => AgentStatus::Working,
            3 => AgentStatus::Done,
            4 => AgentStatus::Blocked,
            5 => AgentStatus::Unknown,
            _ => AgentStatus::Idle,
        };
        projected.tabs.push(ClientShellTab {
            tab_id: format!("tab_{number}"),
            number,
            label: if number == 1 {
                "1".into()
            } else {
                format!("name {number}")
            },
            custom_label: number != 1,
            focused: index == active,
            agent_status: status,
            ..tab.clone()
        });
        if number != 5 {
            projected.agents.push(ClientShellAgent {
                pane_id: format!("pane_{number}"),
                tab_id: format!("tab_{number}"),
                agent_status: status,
                ..agent.clone()
            });
        }
    }
    projected.focused_tab_id = Some(format!("tab_{}", active + 1));
    let entry = |icon: &str, value: &str, kind: &str, bg: &str| {
        (
            ClientShellTabStatusSegment {
                text: format!("{icon}  {value}"),
                accent: false,
            },
            ClientTabBarStyle {
                bg: Some(bg.into()),
                kind: Some(kind.into()),
                ..Default::default()
            },
        )
    };
    let (segments, styles) = [
        entry("L", "14.88 │ 19.78 │ 20.31", "load", "#f38ba8"),
        entry("C", "P 79% │ E 96%", "cpu", "#c678dd"),
        entry("M", "49.6G │ 64G", "memory", "#56b6c2"),
        entry("U", "2d·17h·8m", "uptime", "#a3be8c"),
        entry("D", "26/12/2026 13:46", "datetime", "#ebcb8b"),
        entry("H", "host-a", "hostname", "#d78700"),
    ]
    .into_iter()
    .unzip();
    projected.tab_bar_right = segments;
    projected.resource_facts = Some(ClientShellResourceFacts {
        workspace_appearance: Some(
            [(
                "ws_1".into(),
                ClientWorkspaceAppearance {
                    glyph: Some("\u{f0cc6}".into()),
                    color: Some("#00d2e0".into()),
                },
            )]
            .into(),
        ),
        pane_tasks: Some(
            [(
                "pane_1".into(),
                ClientPaneTaskSummary {
                    open: 5,
                    ..Default::default()
                },
            )]
            .into(),
        ),
        tab_bar_styles: Some(styles),
        tab_bar_notification: Some(ClientTabBarNotification {
            position: 0,
            style: ClientTabBarStyle::default(),
        }),
        ..Default::default()
    });
    projected
}

fn state_with(projected: ClientShellSnapshot) -> ClientShellState {
    let mut config = ClientShellConfig::from_config(&Config::default());
    config.mobile_width_threshold = 0;
    config.tab_bar_style = TabBarStyleConfig::Coins;
    let mut state = ClientShellState::new(config);
    state.set_snapshot(Box::new(projected));
    state.set_pane_surface(surface());
    state.reveal_focused_tab = true;
    state
}

/// Draws the bar `cells` wide and returns its cells.
fn bar(state: &mut ClientShellState, cells: u16) -> Vec<Cell> {
    let side = state.layout(300, 20).tab_bar.x;
    let frame = state.compose(cells + side, 20).expect("frame");
    let area = state.layout(cells + side, 20).tab_bar;
    assert_eq!(area.width, cells);
    let buffer = frame.to_ratatui_buffer().expect("buffer");
    (area.x..area.right())
        .map(|x| buffer[(x, area.y)].clone())
        .collect()
}

fn text(row: &[Cell]) -> String {
    row.iter().map(Cell::symbol).collect()
}

fn drawn(state: &ClientShellState, row: &[Cell], rect: Rect) -> String {
    let start = usize::from(rect.x - state.layout(300, 20).tab_bar.x);
    text(&row[start..start + usize::from(rect.width)])
}

fn cell_at<'a>(state: &ClientShellState, row: &'a [Cell], x: u16) -> &'a Cell {
    &row[usize::from(x - state.layout(300, 20).tab_bar.x)]
}

fn column(row: &[Cell], needle: &str) -> usize {
    (0..row.len())
        .find(|&start| text(&row[start..]).starts_with(needle))
        .unwrap_or_else(|| panic!("{needle:?} not in {:?}", text(row)))
}

// 2
#[test]
fn a_tab_is_a_coin_in_its_state_and_a_sleeve_with_its_name() {
    // The client itself tells a finished agent from an idle one: it saw it work.
    let mut before = tabs(5, 1);
    before.agents[2].agent_status = AgentStatus::Working;
    let mut state = state_with(before);
    let mut after = tabs(5, 1);
    after.agents[2].state_change_seq = 1;
    state.set_snapshot(Box::new(after));
    let row = bar(&mut state, 180);
    let palette = state.config.palette.clone();
    assert!(
        text(&row).starts_with(" \u{f0cc6}  infra  "),
        "{:?}",
        text(&row)
    );
    let hits = state.hits.tabs.clone();
    let shown = hits
        .iter()
        .map(|(rect, _)| drawn(&state, &row, *rect))
        .collect::<Vec<_>>();
    for (shown, start) in shown.iter().zip([
        "1\u{e0b4} claude ",
        "2\u{e0b4} name 2 ",
        "3\u{e0b4} name 3 ",
        "4!\u{e0b4} name 4 ",
        "5\u{e0b4} name 5 ",
    ]) {
        assert!(shown.starts_with(&format!("{LEFT}{start}")), "{shown:?}");
        assert!(shown.ends_with(RIGHT), "{shown:?}");
    }
    let widths = hits.iter().map(|(rect, _)| rect.width).collect::<Vec<_>>();
    assert!(widths.iter().all(|width| *width == widths[0]), "{widths:?}");
    let number = |index: usize| cell_at(&state, &row, hits[index].0.x + 1);
    for (index, status) in [
        (1, AgentStatus::Working),
        (2, AgentStatus::Done),
        (3, AgentStatus::Blocked),
    ] {
        assert_eq!(number(index).bg, state.config.state_color(status));
    }
    assert_eq!(number(0).bg, palette.surface1, "idle has no full colour");
    assert_eq!(number(4).bg, palette.surface0, "no agent");
    let active = cell_at(&state, &row, hits[1].0.x + 4);
    assert!(active.modifier.contains(Modifier::BOLD));
    assert_eq!(active.fg, Color::Rgb(0xff, 0xff, 0xff));
    assert_ne!(active.bg, cell_at(&state, &row, hits[2].0.x + 4).bg);
    let unnamed = cell_at(&state, &row, hits[0].0.x + 4);
    assert!(unnamed.modifier.contains(Modifier::ITALIC));
}

#[test]
fn a_tab_held_only_by_background_work_has_the_background_colour() {
    let mut projected = tabs(2, 0);
    projected
        .resource_facts
        .as_mut()
        .unwrap()
        .background_activity = Some([("pane_2".into(), true)].into());
    let mut config = Config::default();
    config.ui.state_colors.background = Some("#22d3ee".into());
    let mut state = state_with(projected);
    state.config.state_presentation =
        crate::client::shell::state_presentation::StatePresentation::from_config(&config);
    let row = bar(&mut state, 180);
    let coin = state.hits.tabs[1].0;
    assert_eq!(
        cell_at(&state, &row, coin.x + 1).bg,
        Color::Rgb(0x22, 0xd3, 0xee)
    );
}

// 3
#[test]
fn the_bell_and_the_tasks_sit_in_the_middle_and_stay_there() {
    let mut state = state_with(tabs(4, 0));
    let row = bar(&mut state, 180);
    let palette = state.config.palette.clone();
    assert_eq!(column(&row, BELL), (180 - 12) / 2 + 1);
    let bell = state.hits.notification_indicator;
    let work = state.hits.work_count;
    assert_eq!(drawn(&state, &row, bell), format!("{LEFT}{BELL}  1{RIGHT}"));
    assert_eq!(drawn(&state, &row, work), format!(" {BRIEFCASE}  5{RIGHT}"));
    assert_eq!(bell.right(), work.x);
    assert_eq!(cell_at(&state, &row, bell.x + 1).fg, palette.red);

    let mut calm = tabs(4, 0);
    calm.agents[3].agent_status = AgentStatus::Idle;
    state.set_snapshot(Box::new(calm));
    let row = bar(&mut state, 180);
    assert_eq!(state.hits.notification_indicator, bell);
    assert_eq!(state.hits.work_count, work, "the tasks do not move");
    assert_eq!(drawn(&state, &row, bell), format!("{LEFT}{BELL}   {RIGHT}"));
    assert_eq!(cell_at(&state, &row, bell.x + 1).fg, palette.overlay1);
}

#[test]
fn the_bell_counts_every_machine_that_is_there() {
    let mut state = state_with(tabs(4, 0));
    let profile = SavedSshEndpoint {
        id: ProfileId::parse("0123456789abcdef0123456789abcdef").unwrap(),
        label: "Build".into(),
        target: "build".into(),
        session: "agents".into(),
        enabled: true,
    };
    let remote = ClientEndpointId::Ssh(profile.id.clone());
    state.set_endpoint_catalog(&[profile]);
    state.set_endpoint_snapshot(&remote, Box::new(tabs(4, 0)));
    state.set_endpoint_status(&remote, ClientEndpointStatus::Online);
    let row = bar(&mut state, 180);
    assert!(text(&row).contains(&format!("{BELL}  2")));
    state.set_endpoint_status(&remote, ClientEndpointStatus::Connecting);
    let row = bar(&mut state, 180);
    assert!(text(&row).contains(&format!("{BELL}  1")));
}

// 4
#[test]
fn nothing_is_drawn_over_anything_else_at_any_width() {
    for count in [1, 2, 5, 9, 16, 30] {
        for active in [0, count - 1] {
            let mut state = state_with(tabs(count, active));
            for cells in (60..=260).step_by(8) {
                state.reveal_focused_tab = true;
                let row = bar(&mut state, cells);
                let what = format!("{cells} cells, {count} tabs: {:?}", text(&row));
                let edge = state.layout(300, 20).tab_bar.x + cells;
                let mut from = state.layout(300, 20).tab_bar.x;
                let mut in_order = |rect: Rect| {
                    if !rect.is_empty() {
                        assert!(rect.x >= from, "{rect:?} in {what}");
                        from = rect.right();
                        assert!(from <= edge, "{rect:?} in {what}");
                    }
                };
                in_order(state.hits.tab_scroll_left);
                for (rect, tab) in &state.hits.tabs {
                    in_order(*rect);
                    let shown = drawn(&state, &row, *rect);
                    let number = tab.trim_start_matches("tab_");
                    assert!(
                        shown.starts_with(&format!("{LEFT}{number}")) && shown.ends_with(RIGHT),
                        "{shown:?} for {tab} in {what}"
                    );
                }
                in_order(state.hits.tab_scroll_right);
                let plus = state.hits.new_tab;
                assert_eq!(drawn(&state, &row, plus), " + ", "{what}");
                in_order(Rect::new(plus.x + 1, plus.y, 2, 1));
                in_order(state.hits.notification_indicator);
                in_order(state.hits.work_count);
                let focused = format!("tab_{}", active + 1);
                assert!(
                    state.hits.tabs.iter().any(|(_, tab)| *tab == focused),
                    "{what}"
                );
                if state.hits.tab_scroll_left.is_empty() && state.hits.tab_scroll_right.is_empty() {
                    assert_eq!(state.hits.tabs.len(), count, "{what}");
                }
                if cells >= 180 {
                    assert_eq!(state.hits.tabs.len(), count, "{what}");
                    assert!(!state.hits.work_count.is_empty(), "{what}");
                    assert!(text(&row).contains("host-a"), "{what}");
                }
            }
        }
    }
}

// 5
#[test]
fn the_numbers_give_way_before_the_tabs() {
    let mut state = state_with(tabs(5, 1));
    let row = bar(&mut state, 240);
    let wide = text(&row);
    assert!(wide.ends_with(&format!("{RIGHT} ")), "{wide:?}");
    let end = row.last().map(|cell| cell.bg);
    assert_eq!(
        end,
        Some(state.config.palette.panel_bg),
        "the window's edge"
    );
    for shown in [
        "14.88 │ 19.78 │ 20.31",
        "P 79% │ E 96%",
        "49.6G / 64G",
        "2d·17h·8m",
        "26/12/2026 13:46",
        "host-a",
    ] {
        assert!(wide.contains(shown), "{shown:?} not in {wide:?}");
    }
    let between = |symbol: &str| {
        row.iter()
            .find(|cell| cell.symbol() == symbol)
            .map(|c| c.fg)
    };
    assert_eq!(
        between("│"),
        Some(Color::Rgb(0xf3, 0x8b, 0xa8)),
        "the load's"
    );
    assert_eq!(
        between("·"),
        row.iter().find(|c| c.symbol() == "U").map(|c| c.fg)
    );
    let laptop = text(&bar(&mut state, 180));
    assert!(laptop.contains("26/12 13:46"), "{laptop:?}");
    assert!(
        laptop.contains("14.88") && !laptop.contains("19.78"),
        "{laptop:?}"
    );
    assert!(laptop.contains("name 5"), "the tabs keep their names");
    let narrow = text(&bar(&mut state, 100));
    assert!(narrow.contains("host-a"), "{narrow:?}");
    assert!(!narrow.contains("26/12"), "{narrow:?}");
    assert_eq!(state.hits.tabs.len(), 5);
}

// 5
#[test]
fn an_entry_without_a_kind_is_drawn_whole_while_there_is_room() {
    let mut projected = tabs(1, 0);
    projected.resource_facts.as_mut().unwrap().tab_bar_styles = None;
    let mut state = state_with(projected);
    let row = text(&bar(&mut state, 260));
    assert!(row.contains("L  14.88 │ 19.78 │ 20.31"), "{row:?}");
    assert!(row.contains("H  host-a"), "{row:?}");
    let narrow = text(&bar(&mut state, 100));
    assert!(!narrow.contains("14.88"), "{narrow:?}");
}

fn finished() -> ClientVisibleNotification {
    ClientVisibleNotification {
        endpoint_id: ClientEndpointId::Local,
        event: SemanticNotification {
            kind: SemanticNotificationKind::Finished,
            title: "codex finished".into(),
            body: None,
            sound: None,
            agent: None,
            workspace_id: Some("ws_1".into()),
            tab_id: None,
            pane_id: None,
            position: None,
        },
        deadline: None,
    }
}

// 6
#[test]
fn a_message_goes_left_of_the_bell_then_right_and_moves_nothing() {
    let mut chips = Vec::new();
    for (count, cells) in [(1, 180), (5, 180), (16, 110)] {
        let mut state = state_with(tabs(count, 0));
        bar(&mut state, cells);
        let before = (state.hits.tabs.clone(), state.hits.notification_indicator);
        assert!(state.hits.notification_chip.is_empty());
        state.visible_notification = Some(finished());
        let row = bar(&mut state, cells);
        assert_eq!(
            before,
            (state.hits.tabs.clone(), state.hits.notification_indicator)
        );
        let chip = state.hits.notification_chip;
        if !chip.is_empty() {
            assert_eq!(drawn(&state, &row, chip), "infra finished");
            assert_eq!(
                cell_at(&state, &row, chip.right() - 1).fg,
                state.config.palette.green
            );
        }
        chips.push((!chip.is_empty()).then_some(chip.x < before.1.x));
    }
    assert_eq!(chips, [Some(true), Some(false), None]);
}

// 7
#[test]
fn tabs_that_do_not_fit_scroll_as_coins() {
    let mut state = state_with(tabs(30, 14));
    let row = bar(&mut state, 90);
    let (left, right) = (state.hits.tab_scroll_left, state.hits.tab_scroll_right);
    let first = state.hits.tabs[0].1.clone();
    assert!(drawn(&state, &row, left).starts_with('‹'));
    assert!(drawn(&state, &row, right).ends_with('›'));
    assert!(state.hits.tabs.iter().any(|(_, tab)| tab == "tab_15"));

    let press = |state: &mut ClientShellState, rect: Rect| {
        state.handle_raw_events(vec![RawInputEvent::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: rect.x,
            row: rect.y,
            modifiers: KeyModifiers::empty(),
        })]);
    };
    press(&mut state, right);
    bar(&mut state, 90);
    assert_ne!(state.hits.tabs[0].1, first, "one on");
    let left = state.hits.tab_scroll_left;
    press(&mut state, left);
    bar(&mut state, 90);
    assert_eq!(state.hits.tabs[0].1, first, "and back");
}

/// Fork issue 612: the number in a tab's id only grows, so the coin counts the
/// places in the bar, as the keys do.
#[test]
fn a_coin_shows_the_place_of_its_tab_and_not_the_number_of_its_id() {
    let mut projected = tabs(3, 1);
    for (tab, (number, label)) in
        projected
            .tabs
            .iter_mut()
            .zip([(9, "1"), (45, "45"), (46, "2027")])
    {
        tab.number = number;
        tab.label = label.into();
        tab.custom_label = true;
    }
    let mut state = state_with(projected);
    let row = bar(&mut state, 180);
    let hits = state.hits.tabs.clone();
    // A name that is only the place or the id's number gives way to the agent.
    for ((rect, _), start) in
        hits.iter()
            .zip(["1\u{e0b4} claude ", "2\u{e0b4} claude ", "3\u{e0b4} 2027 "])
    {
        let shown = drawn(&state, &row, *rect);
        assert!(shown.starts_with(&format!("{LEFT}{start}")), "{shown:?}");
    }
}
