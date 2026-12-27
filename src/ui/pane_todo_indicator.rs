use crate::{app::state::Palette, terminal::todo::TodoPriority};
use ratatui::{
    buffer::Buffer,
    layout::Rect,
    style::{Color, Modifier, Style},
};

#[derive(Clone, Copy, Default)]
pub(crate) struct TodoDisplaySummary {
    pub total: usize,
    pub open: usize,
    pub priority: Option<TodoPriority>,
}
impl TodoDisplaySummary {
    pub(crate) fn from_terminal(terminal: &crate::terminal::TerminalState) -> Self {
        let mut result = Self {
            total: terminal.todos().len(),
            ..Self::default()
        };
        for todo in terminal.todos().iter().filter(|todo| !todo.done) {
            result.open += 1;
            result.priority = Some(
                result
                    .priority
                    .map_or(todo.priority, |old| old.max(todo.priority)),
            );
        }
        result
    }
    pub(crate) fn from_fact(fact: &crate::protocol::ClientPaneTodoSummary) -> Self {
        Self {
            total: fact.total,
            open: fact.open,
            priority: match fact.highest_priority.as_deref() {
                Some("high") => Some(TodoPriority::High),
                Some("normal") => Some(TodoPriority::Normal),
                Some("low") => Some(TodoPriority::Low),
                _ => None,
            },
        }
    }
}
/// One control in the right end of a pane's top border.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PaneCornerControl {
    pub rect: Rect,
    pub label: String,
    pub color: Color,
}
/// The right end of a pane's top border: the count of its open todos, and in
/// the corner the zoom button.
#[derive(Debug, Clone, Default)]
pub(crate) struct PaneCorner {
    pub todos: Option<PaneCornerControl>,
    pub zoom: Option<PaneCornerControl>,
}
impl PaneCorner {
    /// The columns the pane's title must leave free.
    pub(crate) fn width(&self) -> u16 {
        [&self.todos, &self.zoom]
            .into_iter()
            .flatten()
            .map(|control| control.rect.width)
            .sum()
    }
}
/// What the zoom button does to a pane: nothing for one alone in its tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PaneZoomState {
    Alone,
    Split,
    Zoomed,
}
impl PaneZoomState {
    pub(crate) fn new(zoomed: bool, panes: usize) -> Self {
        if panes < 2 {
            Self::Alone
        } else if zoomed {
            Self::Zoomed
        } else {
            Self::Split
        }
    }
}
pub(crate) fn todo_priority_color(
    priority: Option<TodoPriority>,
    palette: &Palette,
    override_color: Option<Color>,
) -> Color {
    override_color.unwrap_or(match priority {
        Some(TodoPriority::High) => palette.red,
        Some(TodoPriority::Normal) => palette.yellow,
        Some(TodoPriority::Low) => palette.blue,
        None => palette.overlay0,
    })
}
/// `focused` only picks the button's colour, so a hit test may pass either.
#[allow(clippy::too_many_arguments)] // one call each for paint and hit test, which must agree
pub(crate) fn pane_corner_for_rect(
    rect: Rect,
    top_border: bool,
    summary: TodoDisplaySummary,
    zoom: PaneZoomState,
    focused: bool,
    enabled: bool,
    palette: &Palette,
    override_color: Option<Color>,
) -> PaneCorner {
    let mut corner = PaneCorner::default();
    if !enabled || !top_border || rect.height == 0 {
        return corner;
    }
    let mut right = rect.right().saturating_sub(1);
    let mut control = |label: String, color: Color| {
        let width = u16::try_from(super::text::display_width(&label)).ok()?;
        let x = right.checked_sub(width).filter(|x| *x > rect.x)?;
        right = x;
        Some(PaneCornerControl {
            rect: Rect::new(x, rect.y, width, 1),
            label,
            color,
        })
    };
    corner.zoom = match zoom {
        PaneZoomState::Alone => None,
        PaneZoomState::Split if focused => control(" ▴ ".to_owned(), palette.green),
        PaneZoomState::Split => control(" ▴ ".to_owned(), palette.overlay1),
        PaneZoomState::Zoomed => control(" ▾ ".to_owned(), palette.peach),
    };
    if summary.open > 0 {
        corner.todos = control(
            format!(" τ {} ", summary.open),
            todo_priority_color(summary.priority, palette, override_color),
        );
    }
    corner
}
pub(crate) fn paint_pane_corner(buffer: &mut Buffer, corner: &PaneCorner) {
    for control in [&corner.todos, &corner.zoom].into_iter().flatten() {
        if control.rect.intersection(buffer.area) != control.rect {
            continue;
        }
        buffer.set_stringn(
            control.rect.x,
            control.rect.y,
            &control.label,
            usize::from(control.rect.width),
            Style::default()
                .fg(control.color)
                .add_modifier(Modifier::BOLD),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PANE: Rect = Rect::new(5, 3, 30, 8);

    fn corner(rect: Rect, open: usize, zoom: PaneZoomState, focused: bool) -> PaneCorner {
        let summary = TodoDisplaySummary {
            total: 3,
            open,
            priority: (open > 0).then_some(TodoPriority::High),
        };
        let palette = Palette::catppuccin();
        pane_corner_for_rect(rect, true, summary, zoom, focused, true, &palette, None)
    }

    #[test]
    fn the_corner_button_points_up_to_zoom_and_down_to_go_back() {
        let palette = Palette::catppuccin();
        let up = corner(PANE, 0, PaneZoomState::Split, true);
        let button = up.zoom.clone().unwrap();
        assert_eq!(
            (button.label.as_str(), button.color),
            (" ▴ ", palette.green)
        );
        assert_eq!(button.rect, Rect::new(PANE.right() - 4, PANE.y, 3, 1));
        assert_eq!(up.todos, None);
        assert_eq!(up.width(), 3);
        let quiet = corner(PANE, 0, PaneZoomState::Split, false).zoom.unwrap();
        assert_eq!(quiet.color, palette.overlay1);
        let down = corner(PANE, 0, PaneZoomState::Zoomed, true).zoom.unwrap();
        assert_eq!((down.label.as_str(), down.color), (" ▾ ", palette.peach));
        assert_eq!(down.rect, button.rect, "it does not move");
        assert_eq!(corner(PANE, 0, PaneZoomState::Alone, true).width(), 0);
        assert_eq!(PaneZoomState::new(false, 1), PaneZoomState::Alone);
        assert_eq!(PaneZoomState::new(true, 2), PaneZoomState::Zoomed);
    }

    #[test]
    fn open_todos_show_left_of_the_button() {
        let both = corner(PANE, 2, PaneZoomState::Split, true);
        let (todos, zoom) = (both.todos.clone().unwrap(), both.zoom.clone().unwrap());
        assert_eq!(todos.label, " τ 2 ");
        assert_eq!(todos.color, Palette::catppuccin().red);
        assert_eq!(todos.rect.right(), zoom.rect.x);
        assert_eq!(both.width(), 8);
        let mut buffer = Buffer::empty(Rect::new(0, 0, 40, 15));
        paint_pane_corner(&mut buffer, &both);
        let row: String = (todos.rect.x..zoom.rect.right())
            .map(|x| buffer[(x, PANE.y)].symbol())
            .collect();
        assert_eq!(row, " τ 2  ▴ ");
    }

    #[test]
    fn a_pane_without_room_or_border_has_no_controls() {
        let narrow = corner(Rect::new(0, 0, 4, 6), 2, PaneZoomState::Split, true);
        assert_eq!(narrow.width(), 0);
        let only_zoom = corner(Rect::new(0, 0, 8, 6), 2, PaneZoomState::Split, true);
        assert!(only_zoom.zoom.is_some() && only_zoom.todos.is_none());
        let palette = Palette::catppuccin();
        for (border, enabled) in [(false, true), (true, false)] {
            let none = pane_corner_for_rect(
                PANE,
                border,
                TodoDisplaySummary::default(),
                PaneZoomState::Split,
                true,
                enabled,
                &palette,
                None,
            );
            assert_eq!(none.width(), 0);
        }
    }
}
