//! The idle agents the agent panel folds into one last line (fork issue 631).
//!
//! [`Lists::agents`](super::list_order::Lists::agents) decides which agents it folds.

use super::render::{display_width, put_text};
use super::*;

/// What `ui.agent_panel_fold_idle` and the open line make of the idle agents.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum IdleFold {
    #[default]
    Off,
    /// Only the line shows.
    Closed,
    /// The line shows with the idle agents under it.
    Open,
}

/// The line that stands for the idle agents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct IdleLine {
    /// How many rows are above the line.
    pub(super) at: usize,
    /// How many agents it folds.
    pub(super) count: usize,
    pub(super) open: bool,
}

/// The rows of the agent panel as they show, first row first.
pub(super) struct PanelRows<T> {
    pub(super) rows: Vec<T>,
    /// Set when some agent is in the fold.
    pub(super) line: Option<IdleLine>,
}

impl<T> PanelRows<T> {
    pub(super) fn filter_map<U>(mut self, mut f: impl FnMut(T) -> Option<U>) -> PanelRows<U> {
        let below = match self.line {
            Some(line) => self.rows.split_off(line.at),
            None => Vec::new(),
        };
        let mut rows = self.rows.into_iter().filter_map(&mut f).collect::<Vec<_>>();
        let line = self.line.map(|line| IdleLine {
            at: rows.len(),
            ..line
        });
        rows.extend(below.into_iter().filter_map(f));
        PanelRows { rows, line }
    }

    /// How many agents the closed fold hides.
    pub(super) fn hidden(&self) -> usize {
        self.line
            .filter(|line| !line.open)
            .map_or(0, |line| line.count)
    }

    /// The place of a row among the drawn entries, which count the line too.
    pub(super) fn entry_of(&self, row: usize) -> usize {
        entry_of(self.line, row)
    }
}

/// See [`PanelRows::entry_of`].
pub(super) fn entry_of(line: Option<IdleLine>, row: usize) -> usize {
    row + usize::from(line.is_some_and(|line| row >= line.at))
}

impl IdleLine {
    fn mark(self) -> &'static str {
        if self.open {
            "▾"
        } else {
            "▸"
        }
    }

    /// Draws `▸ 31 idle` in the expanded panel.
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
            &format!("{} {} idle", self.mark(), self.count),
            Style::default().fg(config.palette.overlay0),
        );
        hits.idle_agents = rect;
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
            Style::default().fg(config.palette.overlay0),
        );
        hits.idle_agents = rect;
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
    pub(super) fn idle_fold(&self) -> IdleFold {
        match (self.agent_panel_fold_idle, self.idle_agents_open) {
            (false, _) => IdleFold::Off,
            (true, false) => IdleFold::Closed,
            (true, true) => IdleFold::Open,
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
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(count: usize, open: bool) -> IdleLine {
        IdleLine { at: 0, count, open }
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
    fn a_dropped_row_moves_the_line_up() {
        let open = PanelRows {
            rows: vec!["d", "b", "a", "c", "e"],
            line: Some(IdleLine {
                at: 2,
                ..line(3, true)
            }),
        };
        assert_eq!(
            (open.entry_of(1), open.entry_of(2), open.hidden()),
            (1, 3, 0)
        );
        let open = open.filter_map(|row| (row != "d").then_some(row));
        assert_eq!(open.rows, ["b", "a", "c", "e"]);
        assert_eq!(open.line.map(|line| line.at), Some(1));
    }
}
