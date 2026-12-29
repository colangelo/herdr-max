//! The lines at the end of the agent panel that each stand for a kind of agents:
//! the idle ones (fork issue 631) and those that stopped (fork issue 630).
//!
//! [`Lists::agents`](super::list_order::Lists::agents) decides which agents they fold.

use super::render::{display_width, put_text};
use super::sidebar_chrome::Counted;
use super::*;

/// What a line folds. The lines have this order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Folded {
    Idle,
    Stopped,
}

/// How the agents of one kind show.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Fold {
    /// Without a line.
    #[default]
    Off,
    /// Only the line shows.
    Closed,
    /// The line shows with the agents under it.
    Open,
}

/// The line that stands for the agents of one kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct FoldLine {
    pub(super) kind: Folded,
    /// How many rows are above the line, not counting other lines.
    pub(super) at: usize,
    /// How many agents it folds.
    pub(super) count: usize,
    pub(super) open: bool,
}

/// The rows of the agent panel as they show, first row first.
pub(super) struct PanelRows<T> {
    pub(super) rows: Vec<T>,
    /// The line of each kind that has some agent in its fold, first line first.
    pub(super) lines: Vec<FoldLine>,
}

impl<T> PanelRows<T> {
    pub(super) fn filter_map<U>(self, mut f: impl FnMut(T) -> Option<U>) -> PanelRows<U> {
        let mut lines = self.lines;
        let mut rows = Vec::with_capacity(self.rows.len());
        let mut above = lines.iter().map(|line| line.at).collect::<Vec<_>>();
        for (at, row) in self.rows.into_iter().enumerate() {
            match f(row) {
                Some(row) => rows.push(row),
                None => {
                    let below = lines
                        .iter()
                        .zip(&mut above)
                        .filter(|(line, _)| line.at > at);
                    below.for_each(|(_, above)| *above -= 1);
                }
            }
        }
        for (line, above) in lines.iter_mut().zip(above) {
            line.at = above;
        }
        PanelRows { rows, lines }
    }

    fn line(&self, kind: Folded) -> Option<FoldLine> {
        self.lines.iter().copied().find(|line| line.kind == kind)
    }

    /// How many idle agents the closed fold hides.
    pub(super) fn hidden_idle(&self) -> usize {
        self.line(Folded::Idle)
            .filter(|line| !line.open)
            .map_or(0, |line| line.count)
    }

    /// How many agents there are. One that stopped is only in its own line.
    pub(super) fn running(&self) -> usize {
        let stopped = self.line(Folded::Stopped).filter(|line| line.open);
        self.rows.len() - stopped.map_or(0, |line| line.count) + self.hidden_idle()
    }

    /// The place of a row among the drawn entries, which count the lines too.
    pub(super) fn entry_of(&self, row: usize) -> usize {
        entry_of(&self.lines, row)
    }
}

/// See [`PanelRows::entry_of`].
pub(super) fn entry_of(lines: &[FoldLine], row: usize) -> usize {
    row + lines.iter().filter(|line| row >= line.at).count()
}

/// The place of each line among the drawn entries.
pub(super) fn line_entries(lines: &[FoldLine]) -> impl Iterator<Item = (usize, FoldLine)> + '_ {
    let lines = lines.iter().copied().enumerate();
    lines.map(|(before, line)| (line.at + before, line))
}

/// Bright: agents are behind it, and it answers a click.
fn line_style(config: &ClientShellConfig) -> Style {
    Style::default()
        .fg(config.palette.text)
        .add_modifier(Modifier::BOLD)
}

impl FoldLine {
    fn name(self) -> &'static str {
        match self.kind {
            Folded::Idle => "idle",
            Folded::Stopped => "stopped",
        }
    }

    fn set_hit(self, rect: Rect, hits: &mut ShellHitMap) {
        match self.kind {
            Folded::Idle => hits.idle_agents = rect,
            Folded::Stopped => hits.stopped_agents = rect,
        }
    }

    fn mark(self) -> &'static str {
        if self.open {
            "▾"
        } else {
            "▸"
        }
    }

    /// Draws `▸ idle [31]` in the expanded panel.
    pub(super) fn draw(
        self,
        buffer: &mut Buffer,
        rect: Rect,
        config: &ClientShellConfig,
        hits: &mut ShellHitMap,
    ) {
        let indent = 1 + u16::from(
            config.sidebar_active_border == crate::config::SidebarActiveBorderConfig::Left,
        );
        put_text(
            buffer,
            rect.x.saturating_add(indent),
            rect.y,
            rect.width.saturating_sub(indent),
            &format!(
                "{} {} {}",
                self.mark(),
                self.name(),
                Counted::Agents.label(self.count)
            ),
            line_style(config),
        );
        self.set_hit(rect, hits);
    }

    /// Draws `▸31` in the collapsed panel.
    pub(super) fn draw_narrow(
        self,
        buffer: &mut Buffer,
        rect: Rect,
        config: &ClientShellConfig,
        hits: &mut ShellHitMap,
    ) {
        put_text(
            buffer,
            rect.x,
            rect.y,
            rect.width,
            &self.narrow_text(rect.width),
            line_style(config),
        );
        self.set_hit(rect, hits);
    }

    /// The mark and the count. A count too wide for the row is cut to `9+`.
    fn narrow_text(self, width: u16) -> String {
        let count = self.count.to_string();
        let room = width.saturating_sub(1);
        if display_width(&count) <= room {
            return format!("{}{count}", self.mark());
        }
        let nines = "9".repeat(usize::from(room.saturating_sub(1)));
        format!("{}{nines}+", self.mark())
    }
}

impl ClientShellConfig {
    pub(super) fn idle_fold(&self) -> Fold {
        match (self.agent_panel_fold_idle, self.idle_agents_open) {
            (false, _) => Fold::Off,
            (true, false) => Fold::Closed,
            (true, true) => Fold::Open,
        }
    }

    pub(super) fn stopped_fold(&self) -> Fold {
        if self.stopped_agents_open {
            Fold::Open
        } else {
            Fold::Closed
        }
    }
}

impl ClientShellState {
    /// Opens or closes the line of idle agents. Without
    /// `ui.agent_panel_fold_idle` there is no line, and nothing to do.
    pub(super) fn toggle_idle_agents(&mut self, outcome: &mut ClientShellInput) {
        if !self.config.agent_panel_fold_idle {
            return;
        }
        self.config.idle_agents_open = !self.config.idle_agents_open;
        self.persist_chrome_preferences(outcome);
        outcome.repaint = true;
    }

    /// Opens or closes the line of the agents that stopped. A new window has it
    /// closed.
    pub(super) fn toggle_stopped_agents(&mut self, outcome: &mut ClientShellInput) {
        self.config.stopped_agents_open = !self.config.stopped_agents_open;
        outcome.repaint = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(count: usize, open: bool) -> FoldLine {
        FoldLine {
            kind: Folded::Idle,
            at: 0,
            count,
            open,
        }
    }

    #[test]
    fn the_narrow_line_fits_its_row() {
        assert_eq!(line(7, false).narrow_text(3), "▸7");
        assert_eq!(line(31, true).narrow_text(3), "▾31");
        assert_eq!(line(100, false).narrow_text(3), "▸9+");
        assert_eq!(line(100, false).narrow_text(4), "▸100");
        assert_eq!(line(31, false).narrow_text(2), "▸+");
    }

    #[test]
    fn a_dropped_row_moves_the_lines_up() {
        let open = PanelRows {
            rows: vec!["d", "b", "a", "c", "e", "s"],
            lines: vec![
                FoldLine {
                    at: 2,
                    ..line(3, true)
                },
                FoldLine {
                    kind: Folded::Stopped,
                    at: 5,
                    ..line(1, true)
                },
            ],
        };
        let entries = [1, 2, 5].map(|row| open.entry_of(row));
        assert_eq!(entries, [1, 3, 7]);
        assert_eq!((open.hidden_idle(), open.running()), (0, 5));
        let lines = line_entries(&open.lines).map(|(entry, _)| entry);
        assert_eq!(lines.collect::<Vec<_>>(), [2, 6]);
        let open = open.filter_map(|row| (row != "d" && row != "c").then_some(row));
        assert_eq!(open.rows, ["b", "a", "e", "s"]);
        let at = open.lines.iter().map(|line| line.at).collect::<Vec<_>>();
        assert_eq!(at, [1, 3]);
    }
}
