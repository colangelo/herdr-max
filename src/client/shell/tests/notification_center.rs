//! The notification center, re-expressed from the fork's oracles
//! (src/ui/notification_center.rs, src/app/state.rs, src/app/input/modal.rs at
//! sync-snapshot/2026-10-08) over snapshots and emitted endpoint requests,
//! plus the mouse rules the fork never tested.

use super::*;
use crate::api::schema::{Method, NotificationInfo, NotificationKind, ResponseResult};
use crate::input::KeybindAction;

const W: u16 = 106;
const H: u16 = 24;

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn entry(
    id: u64,
    title: &str,
    kind: NotificationKind,
    target: bool,
    read: bool,
) -> NotificationInfo {
    NotificationInfo {
        id,
        kind,
        title: title.into(),
        context: String::new(),
        workspace_id: target.then(|| "ws_1".into()),
        pane_id: target.then(|| "pane_1".into()),
        posted_at_unix: now(),
        read,
        level: None,
    }
}

fn state() -> ClientShellState {
    let mut state = ClientShellState::new(ClientShellConfig::from_config(&Config::default()));
    state.set_snapshot(Box::new(snapshot()));
    state.set_pane_surface(surface());
    state.compose(W, H).unwrap();
    state
}

fn methods(outcome: &ClientShellInput) -> Vec<Method> {
    outcome
        .actions
        .iter()
        .filter_map(|action| match action {
            ClientShellAction::Endpoint { request, .. } => Some(request.method.clone()),
            _ => None,
        })
        .collect()
}

fn open(state: &mut ClientShellState, entries: Vec<NotificationInfo>) {
    let mut outcome = ClientShellInput::default();
    state.record_binding(
        crate::input::KeybindMatch::Action(KeybindAction::OpenNotificationCenter),
        &mut outcome,
    );
    let [ClientShellAction::Endpoint { request, .. }] = outcome.actions.as_slice() else {
        panic!("opening lists the log: {:?}", outcome.actions);
    };
    assert!(matches!(request.method, Method::NotificationList(_)));
    let unread = entries.iter().filter(|entry| !entry.read).count() as u64;
    state.handle_endpoint_result(
        "boot-1",
        &request.id,
        Ok(ResponseResult::NotificationList {
            notifications: entries,
            unread_count: unread,
        }),
    );
    state.compose(W, H).unwrap();
}

fn screen(state: &mut ClientShellState) -> Vec<String> {
    let frame = state.compose(W, H).expect("frame");
    frame
        .cells
        .chunks(frame.width as usize)
        .map(|row| {
            row.iter()
                .map(|cell| cell.symbol.as_str())
                .collect::<String>()
        })
        .collect()
}

/// The panel as drawn, border to border, one string per row.
fn panel(state: &mut ClientShellState) -> Vec<String> {
    let frame = state.compose(W, H).expect("frame");
    let rect = layout(state).outer;
    (rect.y..rect.bottom())
        .map(|y| {
            let start = usize::from(y) * usize::from(W) + usize::from(rect.x);
            frame.cells[start..start + usize::from(rect.width)]
                .iter()
                .map(|cell| cell.symbol.as_str())
                .collect()
        })
        .collect()
}

fn layout(state: &ClientShellState) -> super::super::notification_center::NotificationCenterLayout {
    state.hits.notification_center.clone().expect("layout")
}

fn is_open(state: &ClientShellState) -> bool {
    matches!(
        state.overlay,
        Some(ClientShellOverlay::NotificationCenter(_))
    )
}

fn selected(state: &ClientShellState) -> usize {
    match state.overlay.as_ref() {
        Some(ClientShellOverlay::NotificationCenter(center)) => center.selected,
        other => panic!("expected the center, got {other:?}"),
    }
}

fn click(state: &mut ClientShellState, x: u16, y: u16) -> ClientShellInput {
    state.handle_raw_events(vec![crate::raw_input::RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Down(MouseButton::Left),
        column: x,
        row: y,
        modifiers: KeyModifiers::empty(),
    })])
}

fn two() -> Vec<NotificationInfo> {
    vec![
        entry(
            2,
            "tests failed",
            NotificationKind::NeedsAttention,
            true,
            false,
        ),
        entry(
            1,
            "build published",
            NotificationKind::UpdateInstalled,
            false,
            false,
        ),
    ]
}

#[test]
fn an_empty_center_is_just_the_box() {
    let mut state = state();
    open(&mut state, Vec::new());
    let text = screen(&mut state).join("\n");
    let rect = layout(&state).outer;

    assert!(text.contains("│ no notifications           │"), "{text}");
    assert_eq!((rect.width, rect.height), (30, 3));
    assert!(layout(&state).buttons.is_empty());
}

#[test]
fn the_panel_hangs_under_the_tab_bar_with_its_sections_and_footer() {
    let mut state = state();
    open(&mut state, two());
    let rect = layout(&state).outer;

    assert_eq!(
        panel(&mut state),
        [
            "┌─────────────────────────────────────────┐",
            "│ NEEDS YOU 1 ─────────────────────────── │",
            "│  client-shell  tests failed         now │",
            "│ NOTES 1 ─────────────────────────────── │",
            "│  build published                    now │",
            "│                                         │",
            "│ r mark read    c clear all    esc close │",
            "└─────────────────────────────────────────┘",
        ]
    );
    // Right-aligned under the tab bar.
    let tab_bar = state.layout(W, H).tab_bar;
    assert_eq!(rect.right(), tab_bar.right());
    assert_eq!(rect.y, tab_bar.bottom());
}

#[test]
fn a_wide_title_sizes_the_panel_up_to_its_limit() {
    let note = |title: &str| entry(1, title, NotificationKind::UpdateInstalled, false, false);
    let mut state = state();
    open(
        &mut state,
        vec![note("the build finished on the release runner")],
    );
    assert_eq!(
        panel(&mut state)[2],
        "│  the build finished on the release runner now │"
    );

    let mut state = super::notification_center::state();
    open(&mut state, vec![note(&"long ".repeat(20))]);
    let row = panel(&mut state).swap_remove(2);
    assert_eq!(layout(&state).outer.width, 60);
    assert!(row.ends_with("… now │"), "{row}");
}

#[test]
fn a_narrow_row_cuts_its_detail_first_then_drops_the_count_then_cuts_the_name() {
    let twice = |title: &str| {
        [2, 1]
            .map(|id| NotificationInfo {
                context: "a long story about what happened".into(),
                ..entry(id, title, NotificationKind::NeedsAttention, false, false)
            })
            .to_vec()
    };
    for (title, drawn) in [
        (
            "a title of thirty cells or so.",
            "│  a title of thirty cells or so.  a long story a…  ×2 now │",
        ),
        (
            "a title of fifty cells leaves the count no room at",
            "│  a title of fifty cells leaves the count no room at  now │",
        ),
        (
            "a title that is on its own already longer than a row can be",
            "│  a title that is on its own already longer than a r… now │",
        ),
    ] {
        let mut state = state();
        open(&mut state, twice(title));
        assert_eq!(panel(&mut state)[2], drawn);
    }
}

/// Four spaces, three of them with an icon and a colour.
fn four_spaces() -> ClientShellSnapshot {
    let mut snapshot = snapshot();
    for (id, label) in [
        ("ws_infra", "infra"),
        ("ws_dir", "direction"),
        ("ws_herdr", "herdr"),
    ] {
        let mut workspace = snapshot.workspaces[0].clone();
        workspace.workspace_id = id.into();
        workspace.label = label.into();
        workspace.focused = false;
        snapshot.workspaces.push(workspace);
    }
    super::space_appearance::appearance(
        &mut snapshot,
        &[
            ("ws_infra", Some("▤"), Some("#40c8e0")),
            ("ws_dir", Some("◎"), Some("#ff9230")),
            ("ws_herdr", Some("♣"), Some("#ff375f")),
        ],
    );
    snapshot
}

fn four_spaces_state() -> ClientShellState {
    let mut state = state();
    state.set_snapshot(Box::new(four_spaces()));
    state.compose(W, H).unwrap();
    state
}

fn in_space(
    id: u64,
    space: &str,
    kind: NotificationKind,
    title: &str,
    minutes: u64,
    read: bool,
) -> NotificationInfo {
    NotificationInfo {
        workspace_id: Some(space.into()),
        pane_id: Some(format!("{space}:p{id}")),
        context: format!("{space} · 3"),
        posted_at_unix: now() - minutes * 60,
        ..entry(id, title, kind, true, read)
    }
}

/// Newest first: three kinds, four spaces, one of them read.
fn mixed() -> Vec<NotificationInfo> {
    use NotificationKind::{Finished, NeedsAttention, UpdateInstalled};
    let mut note = entry(4, "reloaded config", UpdateInstalled, false, false);
    note.context = "using config.toml".into();
    note.posted_at_unix = now() - 30 * 60;
    let mut older_note = note.clone();
    older_note.id = 3;
    vec![
        in_space(10, "ws_1", Finished, "claude finished", 1, true),
        in_space(9, "ws_dir", Finished, "claude finished", 2, false),
        in_space(8, "ws_infra", NeedsAttention, "a question", 5, false),
        in_space(7, "ws_dir", Finished, "claude finished", 9, false),
        in_space(6, "ws_herdr", Finished, "claude finished", 12, false),
        in_space(5, "ws_dir", Finished, "claude finished", 20, false),
        note,
        older_note,
    ]
}

#[test]
fn the_center_shows_one_row_per_space_and_kind() {
    let mut state = four_spaces_state();
    open(&mut state, mixed());

    assert_eq!(
        panel(&mut state),
        [
            "┌────────────────────────────────────────────────┐",
            "│ NEEDS YOU 1 ────────────────────────────────── │",
            "│  ▤  infra  a question                       5m │",
            "│ FINISHED 3 spaces ──────────────────────────── │",
            "│  ◎  direction  ×3                           2m │",
            "│  ♣  herdr                                  12m │",
            "│  ·  client-shell                            1m │",
            "│ NOTES 1 ────────────────────────────────────── │",
            "│  ·  reloaded config  using config.toml  ×2 30m │",
            "│                                                │",
            "│    r mark read    c clear all    esc close     │",
            "└────────────────────────────────────────────────┘",
        ]
    );
}

#[test]
fn a_long_log_of_one_space_is_one_counted_row() {
    let mut entries: Vec<_> = (1..=42)
        .rev()
        .map(|id| {
            in_space(
                id,
                "ws_dir",
                NotificationKind::Finished,
                "claude finished",
                3,
                id == 1,
            )
        })
        .collect();
    let mut state = four_spaces_state();
    open(&mut state, entries.clone());
    // Only what is unread is counted.
    assert_eq!(
        panel(&mut state)[1..3],
        [
            "│ FINISHED 1 space ────────────────────── │",
            "│  ◎  direction  ×41                   3m │"
        ]
    );

    // A row with nothing unread counts what it stands for.
    entries.iter_mut().for_each(|entry| entry.read = true);
    let mut state = four_spaces_state();
    open(&mut state, entries);
    assert_eq!(
        panel(&mut state)[2],
        "│  ◎  direction  ×42                   3m │"
    );
}

#[test]
fn sections_and_spaces_have_their_colours_and_read_rows_are_dim() {
    let mut state = four_spaces_state();
    open(&mut state, mixed());
    let frame = state.compose(W, H).unwrap();
    let list = layout(&state).list;
    let cell = |x: u16, row: u16| {
        &frame.cells[usize::from(list.y + row) * usize::from(W) + usize::from(list.x + x)]
    };
    let palette = &state.config.palette;
    let color = crate::protocol::color_to_u32;
    let bold =
        |x, row| cell(x, row).modifier & crate::protocol::modifier_to_u16(Modifier::BOLD) != 0;

    for (row, tint, count_x) in [
        (0, palette.red, 11),
        (2, palette.green, 10),
        (6, palette.accent, 7),
    ] {
        assert_eq!(cell(1, row).fg, color(tint), "the name of section {row}");
        assert!(bold(1, row));
        assert_eq!(cell(count_x, row).fg, color(palette.text), "its count");
        let rule = cell(list.width - 2, row);
        assert_eq!(rule.symbol, "─");
        let thin = super::super::sidebar_overflow::lift(palette.panel_bg, tint, 45).unwrap();
        assert_eq!(rule.fg, color(thin), "its rule");
    }

    // The first row is selected; the next one has its space's colour.
    assert_eq!(cell(5, 1).bg, color(palette.accent));
    assert!(bold(5, 1));
    let orange = color(ratatui::style::Color::Rgb(0xff, 0x92, 0x30));
    assert_eq!((cell(2, 3).fg, cell(5, 3).fg), (orange, orange));
    assert!(bold(5, 3));
    // Read, so dim, whatever its age.
    assert_eq!(cell(5, 5).fg, color(palette.overlay0));
    assert!(!bold(5, 5));
}

#[test]
fn a_space_that_is_gone_keeps_its_context_as_the_name() {
    let mut state = four_spaces_state();
    open(
        &mut state,
        vec![in_space(
            2,
            "ws_old",
            NotificationKind::NeedsAttention,
            "a question",
            4,
            false,
        )],
    );
    assert_eq!(
        panel(&mut state)[2],
        "│  ·  ws_old · 3  a question           4m │"
    );
    // There is nowhere to go, so opening it does nothing.
    assert!(methods(&state.handle_input_bytes(b"\r")).is_empty());
    assert!(is_open(&state));
}

const OLD_METHODS: [&str; 4] = [
    "notification.list",
    "notification.mark_seen",
    "notification.clear",
    "pane.focus",
];

fn offer(state: &mut ClientShellState, extra: &[&str]) {
    state.set_endpoint_methods(Some(
        OLD_METHODS
            .iter()
            .chain(extra)
            .map(|method| method.to_string())
            .collect(),
    ));
}

#[test]
fn opening_a_row_goes_to_its_newest_pane_and_marks_only_its_entries() {
    let mut state = four_spaces_state();
    offer(&mut state, &["notification.mark_seen_many"]);
    let mut entries = mixed();
    entries[3].read = true;
    open(&mut state, entries);
    state.handle_input_bytes(b"j");
    let opened = methods(&state.handle_input_bytes(b"\r"));

    let [Method::NotificationMarkSeenMany(marked), Method::PaneFocus(target)] = opened.as_slice()
    else {
        panic!("expected one mark and one focus: {opened:?}");
    };
    assert_eq!(marked.ids, [9, 5], "what is unread in the row, no others");
    assert_eq!(target.pane_id, "ws_dir:p9");
    assert!(!is_open(&state));
}

#[test]
fn an_older_server_gets_only_the_newest_entry_marked() {
    // One that lists its methods, and one that sent no list at all.
    for listed in [true, false] {
        let mut state = four_spaces_state();
        if listed {
            offer(&mut state, &[]);
        }
        open(&mut state, mixed());
        state.handle_input_bytes(b"j");
        let opened = methods(&state.handle_input_bytes(b"\r"));
        assert!(
            matches!(opened.as_slice(),
                [Method::NotificationMarkSeen(marked), Method::PaneFocus(target)]
                    if marked.id == Some(9) && target.pane_id == "ws_dir:p9"),
            "{opened:?}"
        );
    }

    // Opened again, the row's next unread entry is the one to mark.
    let mut state = four_spaces_state();
    offer(&mut state, &[]);
    let mut entries = mixed();
    entries[1].read = true;
    open(&mut state, entries);
    state.handle_input_bytes(b"j");
    let opened = methods(&state.handle_input_bytes(b"\r"));
    assert!(
        matches!(opened.as_slice(),
            [Method::NotificationMarkSeen(marked), Method::PaneFocus(target)]
                if marked.id == Some(7) && target.pane_id == "ws_dir:p9"),
        "{opened:?}"
    );
}

#[test]
fn opening_a_read_row_only_goes_to_its_pane() {
    let mut state = four_spaces_state();
    offer(&mut state, &["notification.mark_seen_many"]);
    open(&mut state, vec![mixed().swap_remove(0)]);
    let opened = methods(&state.handle_input_bytes(b"\r"));
    assert!(
        matches!(opened.as_slice(),
            [Method::PaneFocus(target)] if target.pane_id == "ws_1:p10"),
        "{opened:?}"
    );
}

/// The text of the row the selection bar is on.
fn barred(state: &mut ClientShellState) -> String {
    let frame = state.compose(W, H).unwrap();
    let list = layout(state).list;
    let accent = crate::protocol::color_to_u32(state.config.palette.accent);
    let rows: Vec<String> = (list.y..list.bottom())
        .filter_map(|y| {
            let start = usize::from(y) * usize::from(W) + usize::from(list.x);
            let cells = &frame.cells[start..start + usize::from(list.width)];
            cells.iter().all(|cell| cell.bg == accent).then(|| {
                let text: String = cells.iter().map(|cell| cell.symbol.as_str()).collect();
                text.trim().to_string()
            })
        })
        .collect();
    assert_eq!(rows.len(), 1, "one row has the bar: {rows:?}");
    rows.into_iter().next().unwrap()
}

#[test]
fn the_keyboard_steps_over_the_headings() {
    let mut state = four_spaces_state();
    open(&mut state, mixed());
    let mut seen = vec![barred(&mut state)];
    for _ in 0..5 {
        state.handle_input_bytes(b"j");
        seen.push(barred(&mut state));
    }
    let names: Vec<&str> = seen
        .iter()
        .map(|row| row.split("  ").nth(1).unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "infra",
            "direction",
            "herdr",
            "client-shell",
            "reloaded config",
            "reloaded config"
        ]
    );
    state.handle_input_bytes(b"\x1b[H");
    assert!(barred(&mut state).contains("infra"));
    state.handle_input_bytes(b"\x1b[F");
    assert!(barred(&mut state).contains("reloaded config"));
}

/// Twenty spaces with one finished turn each, and one that needs the person.
fn crowded() -> (ClientShellState, Vec<NotificationInfo>) {
    let mut projected = snapshot();
    for index in 1..=20 {
        let mut workspace = projected.workspaces[0].clone();
        workspace.workspace_id = format!("s{index}");
        workspace.label = format!("space-{index}");
        projected.workspaces.push(workspace);
    }
    let mut state = state();
    state.set_snapshot(Box::new(projected));
    state.compose(W, H).unwrap();
    let mut entries = vec![in_space(
        100,
        "ws_1",
        NotificationKind::NeedsAttention,
        "a question",
        1,
        false,
    )];
    entries.extend((1..=20).map(|index| {
        in_space(
            100 - index,
            &format!("s{index}"),
            NotificationKind::Finished,
            "claude finished",
            index,
            false,
        )
    }));
    (state, entries)
}

fn hover(state: &mut ClientShellState, x: u16, y: u16) {
    state.handle_raw_events(vec![crate::raw_input::RawInputEvent::Mouse(MouseEvent {
        kind: MouseEventKind::Moved,
        column: x,
        row: y,
        modifiers: KeyModifiers::empty(),
    })]);
}

#[test]
fn the_list_scrolls_by_drawn_rows_and_clicks_open_what_they_hit() {
    let (mut state, entries) = crowded();
    open(&mut state, entries);
    assert_eq!(layout(&state).list.height, 12, "headings count as rows");
    for _ in 0..14 {
        state.handle_input_bytes(b"j");
    }
    assert!(barred(&mut state).starts_with("space-14"));
    let rows = panel(&mut state);
    assert!(rows[1].contains("space-3 "), "{rows:#?}");
    assert!(rows[12].contains("space-14"), "{rows:#?}");

    // Hovering selects the row under the pointer and does not scroll.
    let list = layout(&state).list;
    hover(&mut state, list.x + 3, list.y + 4);
    assert!(barred(&mut state).starts_with("space-7"));
    assert_eq!(panel(&mut state), rows);

    let opened = methods(&click(&mut state, list.x + 3, list.y + 2));
    assert!(
        matches!(opened.as_slice(), [Method::NotificationMarkSeen(marked), Method::PaneFocus(target)]
            if marked.id == Some(95) && target.pane_id == "s5:p95"),
        "{opened:?}"
    );
}

#[test]
fn scrolling_back_to_the_first_row_shows_its_heading() {
    let (mut state, entries) = crowded();
    open(&mut state, entries);
    state.handle_input_bytes(b"\x1b[F");
    state.compose(W, H).unwrap();
    for _ in 0..19 {
        state.handle_input_bytes(b"k");
        state.compose(W, H).unwrap();
    }
    assert!(barred(&mut state).starts_with("space-1 "));
    assert!(panel(&mut state)[1].contains("FINISHED 20 spaces"));
    state.handle_input_bytes(b"k");
    assert!(panel(&mut state)[1].contains("NEEDS YOU 1"));
}

#[test]
fn a_heading_takes_no_click_and_no_hover() {
    let mut state = four_spaces_state();
    open(&mut state, mixed());
    let list = layout(&state).list;
    hover(&mut state, list.x + 3, list.y + 2);
    assert!(barred(&mut state).contains("infra"));
    assert!(methods(&click(&mut state, list.x + 3, list.y + 2)).is_empty());
    assert!(is_open(&state));
}

/// The log moved: the panel asks for it again and gets `entries`.
fn refetch(state: &mut ClientShellState, entries: Vec<NotificationInfo>) {
    let mut projected = state.snapshot.as_deref().unwrap().clone();
    let facts = projected
        .resource_facts
        .get_or_insert_with(Default::default);
    let latest = facts.notifications.as_ref().map_or(0, |log| log.latest_id);
    facts.notifications = Some(crate::protocol::ClientNotificationSummary {
        total: entries.len(),
        unread: entries.iter().filter(|entry| !entry.read).count(),
        latest_id: latest + 1,
        ..Default::default()
    });
    state.set_snapshot(Box::new(projected));
    let mut outcome = ClientShellInput::default();
    state.tick_notification_center(&mut outcome);
    let [ClientShellAction::Endpoint { request, .. }] = outcome.actions.as_slice() else {
        panic!("a moved log is listed again: {:?}", outcome.actions);
    };
    state.handle_endpoint_result(
        "boot-1",
        &request.id,
        Ok(ResponseResult::NotificationList {
            notifications: entries,
            unread_count: 0,
        }),
    );
    state.compose(W, H).unwrap();
}

#[test]
fn a_refetch_keeps_the_selection_on_the_same_section_and_space() {
    use NotificationKind::{Finished, NeedsAttention};
    let mut state = four_spaces_state();
    open(&mut state, mixed());
    state.handle_input_bytes(b"j");
    state.handle_input_bytes(b"j");
    assert!(barred(&mut state).contains("herdr"));

    // The same space now also needs the person, and another one finished.
    let mut entries = mixed();
    entries.insert(
        0,
        in_space(11, "ws_herdr", NeedsAttention, "which one?", 0, false),
    );
    entries.insert(
        0,
        in_space(12, "ws_infra", Finished, "claude finished", 0, false),
    );
    refetch(&mut state, entries.clone());
    assert_eq!(barred(&mut state).split("  ").nth(1), Some("herdr"));
    let opened = methods(&state.handle_input_bytes(b"\r"));
    assert!(
        matches!(opened.last(), Some(Method::PaneFocus(target)) if target.pane_id == "ws_herdr:p6"),
        "the finished row, not the one that needs the person: {opened:?}"
    );

    // Read elsewhere, the row moves to the end of its section and keeps the bar.
    let mut state = four_spaces_state();
    open(&mut state, mixed());
    state.handle_input_bytes(b"j");
    entries.iter_mut().for_each(|entry| {
        entry.read |= entry.workspace_id.as_deref() == Some("ws_dir");
    });
    refetch(&mut state, entries.clone());
    assert!(barred(&mut state).contains("direction"));

    // A row that is gone leaves the bar at its place, within the list.
    state.handle_input_bytes(b"\x1b[F");
    refetch(&mut state, vec![mixed().swap_remove(2)]);
    assert!(barred(&mut state).contains("infra"));
}

#[test]
fn a_refetch_keeps_the_selected_row_in_view() {
    let (mut state, mut entries) = crowded();
    let finished = entries.split_off(1);
    open(&mut state, finished[11..].to_vec());
    assert!(barred(&mut state).starts_with("space-12"));
    // Eleven newer rows land above it.
    refetch(&mut state, finished);
    assert!(barred(&mut state).starts_with("space-12"));
}

#[test]
fn the_center_moves_on_every_shared_chord_and_clamps() {
    let mut state = state();
    open(&mut state, two());
    for key in [&b"j"[..], b"\x1b[B", b"\x0e"] {
        state.handle_input_bytes(b"k");
        state.handle_input_bytes(key);
        assert_eq!(selected(&state), 1, "{key:?}");
    }
    state.handle_input_bytes(b"j");
    assert_eq!(selected(&state), 1, "clamps at the end");
    for key in [&b"k"[..], b"\x1b[A", b"\x10", b"\x0b"] {
        state.handle_input_bytes(b"j");
        state.handle_input_bytes(key);
        assert_eq!(selected(&state), 0, "{key:?}");
    }
}

#[test]
fn c_clears_and_keeps_the_panel_and_r_marks_all_read() {
    let mut state = state();
    open(&mut state, two());
    state.handle_input_bytes(b"j");

    let cleared = state.handle_input_bytes(b"c");
    assert!(matches!(
        methods(&cleared).as_slice(),
        [Method::NotificationClear(_)]
    ));
    assert!(is_open(&state));
    assert_eq!(selected(&state), 0);

    let read = state.handle_input_bytes(b"r");
    assert!(matches!(methods(&read).as_slice(),
        [Method::NotificationMarkSeen(params)] if params.id.is_none()));
    assert!(is_open(&state));
}

#[test]
fn enter_marks_only_the_activated_entry_read_and_jumps_to_its_pane() {
    let mut state = state();
    open(&mut state, two());

    let jumped = state.handle_input_bytes(b"\r");

    assert!(matches!(methods(&jumped).as_slice(),
        [Method::NotificationMarkSeen(params), Method::PaneFocus(target)]
            if params.id == Some(2) && target.pane_id == "pane_1"));
    assert!(!is_open(&state));
}

#[test]
fn enter_on_a_note_without_a_pane_only_reads_it() {
    let mut state = state();
    open(&mut state, two());
    state.handle_input_bytes(b"j");

    assert!(matches!(
        methods(&state.handle_input_bytes(b"\r")).as_slice(),
        [Method::NotificationMarkSeen(params)] if params.id == Some(1)
    ));
    assert!(is_open(&state));
}

#[test]
fn a_target_whose_workspace_is_gone_is_inert_and_one_whose_pane_is_gone_only_reads() {
    let mut gone = entry(3, "old", NotificationKind::Finished, true, false);
    gone.workspace_id = Some("ws_gone".into());
    gone.pane_id = None;
    let mut state = state();
    open(&mut state, vec![gone]);
    assert!(methods(&state.handle_input_bytes(b"\r")).is_empty());
    assert!(is_open(&state));

    let mut pane_gone = entry(4, "pane left", NotificationKind::Finished, true, false);
    pane_gone.pane_id = None;
    let mut state = super::notification_center::state();
    open(&mut state, vec![pane_gone]);
    let read = state.handle_input_bytes(b"\r");
    assert!(matches!(methods(&read).as_slice(),
        [Method::NotificationMarkSeen(params)] if params.id == Some(4)));
    assert!(!is_open(&state));
}

#[test]
fn esc_and_q_close_without_jumping() {
    for key in [&b"\x1b"[..], b"q"] {
        let mut state = state();
        open(&mut state, two());
        assert!(methods(&state.handle_input_bytes(key)).is_empty());
        assert!(!is_open(&state));
    }
}

#[test]
fn a_moved_log_summary_fetches_the_log_again() {
    let mut state = state();
    open(&mut state, two());
    let mut quiet = ClientShellInput::default();
    state.tick_notification_center(&mut quiet);
    assert!(methods(&quiet).is_empty());

    let mut projected = snapshot();
    projected.revision = 2;
    projected.resource_facts = Some(crate::protocol::ClientShellResourceFacts {
        notifications: Some(crate::protocol::ClientNotificationSummary {
            total: 100,
            unread: 3,
            latest_id: 141,
            ..Default::default()
        }),
        ..Default::default()
    });
    state.set_snapshot(Box::new(projected));
    let mut outcome = ClientShellInput::default();
    state.tick_notification_center(&mut outcome);

    assert!(matches!(
        methods(&outcome).as_slice(),
        [Method::NotificationList(_)]
    ));
}

#[test]
fn a_click_inside_off_rows_closes_but_a_footer_near_miss_is_inert() {
    let mut state = state();
    open(&mut state, two());
    let layout = layout(&state);
    let (first, _) = layout.buttons[0];

    click(&mut state, first.right(), first.y);
    assert!(is_open(&state), "a near miss on the footer row");
    click(
        &mut state,
        layout.inner.x + 1,
        layout.footer_row.unwrap().y - 1,
    );
    assert!(!is_open(&state), "the blank row inside the panel closes it");
}

#[test]
fn clicking_a_row_activates_it_and_the_mark_read_button_reads_all() {
    let mut state = state();
    open(&mut state, two());
    let layout = layout(&state);

    let clicked = click(&mut state, layout.list.x + 4, layout.list.y + 1);
    assert!(matches!(methods(&clicked).as_slice(),
        [Method::NotificationMarkSeen(params), Method::PaneFocus(_)] if params.id == Some(2)));

    let mut state = super::notification_center::state();
    open(&mut state, two());
    let (mark, _) = super::notification_center::layout(&state).buttons[0];
    let read = click(&mut state, mark.x, mark.y);
    assert!(matches!(methods(&read).as_slice(),
        [Method::NotificationMarkSeen(params)] if params.id.is_none()));
    assert!(is_open(&state));
}

#[test]
fn the_bottom_right_center_opens_above_its_indicator_or_flush_with_the_bottom() {
    use super::super::notification_center::{
        notification_center_layout, ClientNotificationCenterOverlay,
    };
    use crate::config::NotificationCenterPositionConfig::{BottomRight, TopRight};
    let mut center = ClientNotificationCenterOverlay::new("boot-1".into());
    center.set_entries(two(), 12);
    let screen = Rect::new(0, 0, 80, 25);
    let tab_bar = Rect::new(0, 0, 80, 1);
    let at = |indicator, position| {
        notification_center_layout(&center, None, tab_bar, indicator, position, screen)
            .unwrap()
            .outer
    };

    assert_eq!(at(Rect::default(), TopRight), Rect::new(37, 1, 43, 8));
    assert_eq!(at(Rect::default(), BottomRight), Rect::new(37, 17, 43, 8));
    assert_eq!(
        at(Rect::new(75, 24, 5, 1), BottomRight),
        Rect::new(37, 16, 43, 8)
    );
}

#[test]
fn keybind_help_lists_the_notification_center() {
    let (live, _) = Config::default().live_keybinds_with_diagnostics().unwrap();
    let groups = crate::input::keybind_help_groups(&live.keybinds, &live.prefix);
    let global = &groups.iter().find(|(name, _)| *name == "global").unwrap().1;

    assert!(global
        .iter()
        .any(|(key, label)| key == "prefix+ctrl+n" && label == "notification center"));
}

/// A note whose text does not fit beside its title.
fn long_note(id: u64, read: bool) -> NotificationInfo {
    NotificationInfo {
        context: "The first line.\nA second one that goes on for quite a while, so that it has to be wrapped under the title.".into(),
        ..entry(id, "Updated to 1.2.3", NotificationKind::UpdateInstalled, false, read)
    }
}

#[test]
fn a_note_shows_its_whole_text_while_it_is_unread_or_selected() {
    let mut state = state();
    let other = || {
        entry(
            1,
            "tests failed",
            NotificationKind::NeedsAttention,
            true,
            false,
        )
    };
    open(&mut state, vec![long_note(2, false), other()]);
    assert_eq!(
        panel(&mut state)[3..8],
        [
            "│ NOTES 1 ──────────────────────────────────────────────── │",
            "│  Updated to 1.2.3                                    now │",
            "│    The first line.                                       │",
            "│    A second one that goes on for quite a while, so that  │",
            "│    it has to be wrapped under the title.                 │",
        ]
    );

    // Read, it folds; selected, it opens again.
    refetch(&mut state, vec![long_note(2, true), other()]);
    assert!(panel(&mut state)[5].trim_matches(['│', ' ']).is_empty());
    state.handle_input_bytes(b"j");
    assert!(panel(&mut state)[5].contains("The first line."));
}
