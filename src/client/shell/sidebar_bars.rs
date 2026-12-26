//! The sidebar's bars under `ui.bar_style = "color"` (fork issue 543): the
//! section headers and the new/menu row as coloured text, and the counts by
//! state that the headers and the edge rows of `sidebar_overflow` share.

use ratatui::{
    style::Color,
    text::{Line, Span},
};

use super::render::{display_width, put_text};
use super::state_presentation::Background;
use super::*;
use crate::api::schema::AgentStatus;
use crate::ui::text::truncate_end;

/// nf-md-menu. One cell wide by its width, but drawn wider: a space follows it.
const MENU_ICON: &str = "\u{f035c}";
/// The line under a header or the new row: at the very top of its row, so it
/// belongs to the text above it (fork issues 579 and 585).
const HEADER_LINE: &str = "⎺";

/// What a row counts as in a bar, in the order the counts are drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BarState {
    Blocked,
    Working,
    /// Held by background work.
    Background,
    Done,
    Idle,
}

impl BarState {
    const ALL: [Self; 5] = [
        Self::Blocked,
        Self::Working,
        Self::Background,
        Self::Done,
        Self::Idle,
    ];

    /// The state of a row, by the slot `state_presentation::row_rank` gives it.
    /// `None` for a row with no known state.
    pub(super) fn of(status: AgentStatus, background: Background) -> Option<Self> {
        match status {
            AgentStatus::Blocked => Some(Self::Blocked),
            _ if background.takes_slot(status) => Some(Self::Background),
            AgentStatus::Working => Some(Self::Working),
            AgentStatus::Done => Some(Self::Done),
            AgentStatus::Idle => Some(Self::Idle),
            AgentStatus::Unknown => None,
        }
    }

    fn glyph(self, config: &ClientShellConfig) -> &str {
        match self {
            Self::Blocked => config.state_icon(AgentStatus::Blocked),
            Self::Working => config.state_icon(AgentStatus::Working),
            Self::Background => config.state_presentation.background_icon(),
            Self::Done => config.state_icon(AgentStatus::Done),
            Self::Idle => config.state_icon(AgentStatus::Idle),
        }
    }

    fn style(self, config: &ClientShellConfig) -> Style {
        let color = match self {
            Self::Blocked => config.state_color(AgentStatus::Blocked),
            Self::Working => config.state_color(AgentStatus::Working),
            Self::Background => {
                config
                    .state_presentation
                    .agent_color(AgentStatus::Working, true, &config.palette)
            }
            Self::Done => config.state_color(AgentStatus::Done),
            Self::Idle => return Style::default().fg(config.palette.overlay0),
        };
        Style::default().fg(color).add_modifier(Modifier::BOLD)
    }
}

/// How many rows are in each state.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct StateCounts([usize; BarState::ALL.len()]);

impl FromIterator<Option<BarState>> for StateCounts {
    fn from_iter<I: IntoIterator<Item = Option<BarState>>>(states: I) -> Self {
        let mut counts = Self::default();
        for state in states.into_iter().flatten() {
            counts.0[state as usize] += 1;
        }
        counts
    }
}

impl StateCounts {
    /// `! 1 ◐ 2 · 4 □ 19 ✓ 7` in at most `room` cells, and its width. A zero is
    /// left out; the last states go first when there is no room.
    pub(super) fn spans(&self, room: u16, config: &ClientShellConfig) -> (Vec<Span<'static>>, u16) {
        let mut spans = Vec::new();
        let mut width = 0u16;
        for state in BarState::ALL {
            let count = self.0[state as usize];
            if count == 0 {
                continue;
            }
            let gap = u16::from(!spans.is_empty());
            let text = format!("{} {count}", state.glyph(config));
            let end = width
                .saturating_add(gap)
                .saturating_add(display_width(&text));
            if end > room {
                break;
            }
            if gap > 0 {
                spans.push(Span::raw(" "));
            }
            spans.push(Span::styled(text, state.style(config)));
            width = end;
        }
        (spans, width)
    }
}

/// The bar states of one machine's spaces, read in one pass over its agents
/// and spaces so that a list does not search them again for each row.
pub(super) struct SpaceBarStates<'a> {
    /// The spaces with a working agent, and whether one of them is in a turn
    /// of its own rather than held by background work.
    turns: HashMap<&'a str, bool>,
    /// What the linked worktrees of each collapsed group add to its parent's
    /// row: their most urgent status, and their `turns`.
    groups: HashMap<&'a str, (AgentStatus, Option<bool>)>,
}

impl<'a> SpaceBarStates<'a> {
    pub(super) fn new(
        snapshot: &'a ClientShellSnapshot,
        collapsed_groups: &HashSet<String>,
    ) -> Self {
        let mut turns = HashMap::<&str, bool>::new();
        for agent in &snapshot.agents {
            if agent.agent_status == AgentStatus::Working {
                *turns.entry(&agent.workspace_id).or_default() |=
                    !Background::from_snapshot(snapshot, &agent.pane_id).work;
            }
        }
        let mut groups = HashMap::<&str, (AgentStatus, Option<bool>)>::new();
        if !collapsed_groups.is_empty() {
            for workspace in &snapshot.workspaces {
                let Some(worktree) = workspace.worktree.as_ref().filter(|worktree| {
                    worktree.is_linked_worktree && collapsed_groups.contains(&worktree.key)
                }) else {
                    continue;
                };
                let own = turns.get(workspace.workspace_id.as_str()).copied();
                let group = groups
                    .entry(&worktree.key)
                    .or_insert((AgentStatus::Unknown, None));
                group.0 = more_urgent(group.0, workspace.agent_status);
                group.1 = group.1.max(own);
            }
        }
        Self { turns, groups }
    }

    /// The state of the row of `workspace`: the status it shows
    /// (`sidebar::displayed_workspace_status`), or `Background` when every
    /// working agent behind that status is held by background work.
    pub(super) fn of(&self, workspace: &ClientShellWorkspace) -> Option<BarState> {
        let mut status = workspace.agent_status;
        let mut turns = self.turns.get(workspace.workspace_id.as_str()).copied();
        if let Some((members, member_turns)) = workspace
            .worktree
            .as_ref()
            .filter(|worktree| !worktree.is_linked_worktree)
            .and_then(|worktree| self.groups.get(worktree.key.as_str()))
        {
            status = more_urgent(status, *members);
            turns = turns.max(*member_turns);
        }
        let held = status == AgentStatus::Working && turns == Some(false);
        BarState::of(status, held.into())
    }
}

fn more_urgent(left: AgentStatus, right: AgentStatus) -> AgentStatus {
    if display_status_priority(right) > display_status_priority(left) {
        right
    } else {
        left
    }
}

/// The colour behind the sidebar's text: its own background, the terminal's,
/// or the theme's panel background.
pub(super) fn sidebar_base(config: &ClientShellConfig) -> Color {
    if matches!(config.palette.sidebar_bg, Color::Rgb(..)) {
        config.palette.sidebar_bg
    } else {
        config
            .host_background
            .map(|c| Color::Rgb(c.r, c.g, c.b))
            .unwrap_or(config.palette.panel_bg)
    }
}

/// The text at the right end of a header.
pub(super) struct HeaderEnd<'a> {
    pub(super) text: &'a str,
    pub(super) style: Style,
    /// Stays when the header is narrow. Otherwise it goes before any count.
    pub(super) keep: bool,
}

/// Where a header drew its name with the count, and its end text.
#[derive(Default)]
pub(super) struct HeaderRects {
    pub(super) name: Rect,
    pub(super) end: Rect,
}

/// Draws ` SPACES 33     ! 1 ◐ 2 · 4 □ 19 ✓ 7` on the first row of `area` and
/// a line in the name's colour at the top of the second. Narrow, the blank
/// shrinks to one cell, then the counts go from the right.
pub(super) fn draw_header(
    buffer: &mut Buffer,
    area: Rect,
    name: (&str, Color),
    count: usize,
    states: &StateCounts,
    end: Option<HeaderEnd<'_>>,
    config: &ClientShellConfig,
) -> HeaderRects {
    if area.is_empty() {
        return HeaderRects::default();
    }
    let palette = &config.palette;
    let (name, color) = name;
    let name = if config.sidebar_style == crate::config::SidebarStyleConfig::Editorial {
        name.to_uppercase()
    } else {
        name.to_lowercase()
    };
    let count = format!(" {count}");
    let name_width = 1 + display_width(&name) + display_width(&count);
    let room = area.width.saturating_sub(name_width + 1);
    let end = end.filter(|end| {
        end.keep || {
            let (_, all) = states.spans(u16::MAX, config);
            all.saturating_add(1 + display_width(end.text)) <= room
        }
    });
    let end_width = end
        .as_ref()
        .map_or(0, |end| display_width(end.text).min(area.width));
    let end_gap = u16::from(end_width > 0);
    let (spans, states_width) = states.spans(room.saturating_sub(end_width + end_gap), config);

    let end_rect = Rect::new(area.right() - end_width, area.y, end_width, 1);
    if let Some(end) = end {
        put_text(buffer, end_rect.x, area.y, end_width, end.text, end.style);
    }
    let states_x = end_rect
        .x
        .saturating_sub(end_gap * u16::from(states_width > 0) + states_width);
    buffer.set_line(states_x, area.y, &Line::from(spans), states_width);

    let name_rect = Rect::new(
        area.x,
        area.y,
        name_width.min(end_rect.x.saturating_sub(area.x + end_gap)),
        1,
    );
    // The empty row under it holds the line, as wide as the header's text.
    if area.height > 1 {
        draw_line(buffer, Rect::new(area.x, area.y + 1, area.width, 1), color);
    }
    let name_style = Style::default().fg(color).add_modifier(Modifier::BOLD);
    if name_rect.width < name_width {
        let text = format!(" {name}{count}");
        let text = truncate_end(&text, usize::from(name_rect.width));
        put_text(
            buffer,
            area.x,
            area.y,
            name_rect.width,
            text.as_ref(),
            name_style,
        );
    } else {
        let line = Line::from(vec![
            Span::raw(" "),
            Span::styled(name, name_style),
            Span::styled(count, Style::default().fg(palette.text)),
        ]);
        buffer.set_line(area.x, area.y, &line, name_width);
    }
    HeaderRects {
        name: name_rect,
        end: end_rect,
    }
}

/// The line on `row`, as wide as the text above it.
fn draw_line(buffer: &mut Buffer, row: Rect, color: Color) {
    let width = row.width.saturating_sub(1);
    put_text(
        buffer,
        row.x + 1,
        row.y,
        width,
        &HEADER_LINE.repeat(usize::from(width)),
        Style::default().fg(color),
    );
}

/// Draws `+ new on build` and `󰍜  menu` on the last row of `area`, and a line
/// in the green of `+ new` on `divider`, the row between the two lists, which
/// is empty otherwise. `machine` is where a new space opens, when there is more
/// than one.
pub(super) fn draw_footer(
    buffer: &mut Buffer,
    area: Rect,
    divider: Rect,
    machine: Option<&str>,
    attention: bool,
    config: &ClientShellConfig,
    hits: &mut ShellHitMap,
) {
    if area.is_empty() {
        return;
    }
    let palette = &config.palette;
    let y = area.bottom() - 1;
    let accent = Style::default().fg(palette.accent);
    let menu = Line::from(vec![
        Span::styled(
            if attention { "● " } else { "" },
            accent.add_modifier(Modifier::BOLD),
        ),
        Span::styled(format!("{MENU_ICON}  menu"), accent),
    ]);
    let menu_width = (menu.width().min(usize::from(u16::MAX)) as u16).min(area.width);
    hits.global_launcher = Rect::new(area.right() - menu_width, y, menu_width, 1);
    buffer.set_line(hits.global_launcher.x, y, &menu, menu_width);

    const NEW: &str = " + new";
    let room = area.width.saturating_sub(menu_width + 1);
    let new_width = display_width(NEW).min(room);
    put_text(
        buffer,
        area.x,
        y,
        new_width,
        NEW,
        Style::default()
            .fg(palette.green)
            .add_modifier(Modifier::BOLD),
    );
    let machine = machine
        .map(|machine| format!(" on {machine}"))
        .unwrap_or_default();
    let machine = truncate_end(&machine, usize::from(room - new_width));
    let machine_width = display_width(machine.as_ref());
    put_text(
        buffer,
        area.x + new_width,
        y,
        machine_width,
        machine.as_ref(),
        Style::default().fg(palette.overlay0),
    );
    hits.new_workspace = Rect::new(area.x, y, new_width + machine_width, 1);

    if !divider.is_empty() {
        draw_line(buffer, divider, palette.green);
    }
}

/// The style of `«`, which collapses the sidebar.
pub(super) fn collapse_style(config: &ClientShellConfig) -> Style {
    Style::default().fg(if config.color_bars() {
        config.palette.accent
    } else {
        config.palette.overlay0
    })
}

impl ClientShellConfig {
    /// `ui.bar_style = "color"`.
    pub(super) fn color_bars(&self) -> bool {
        self.bar_style == crate::config::BarStyleConfig::Color
    }
}

#[cfg(test)]
mod tests {
    use super::super::state_presentation::row_rank;
    use super::*;

    /// The counts and the priority sort read the same facts: each pair of a
    /// status and its background lands in the slot of its bar state.
    #[test]
    fn a_bar_state_is_the_slot_the_lists_rank_by() {
        let order = crate::config::StatusOrder::parse(
            "agent_panel_order",
            "blocked, working, background, done, idle",
        )
        .0;
        for status in [
            AgentStatus::Blocked,
            AgentStatus::Working,
            AgentStatus::Done,
            AgentStatus::Idle,
        ] {
            for (work, count) in [(false, 0), (false, 2), (true, 0), (true, 2)] {
                let background = Background { work, count };
                assert_eq!(
                    BarState::of(status, background).map(|state| state as u8),
                    Some(row_rank(&order, status, background)),
                    "{status:?} {background:?}"
                );
            }
        }
        assert_eq!(BarState::of(AgentStatus::Unknown, false.into()), None);
    }
}
