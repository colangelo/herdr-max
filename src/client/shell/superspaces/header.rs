//! The superspaces above the spaces: `all`, then one line each, with how many
//! agents it holds and how many of them need a person. The lists below show the
//! chosen one only, so these counts are of every agent.

use super::super::render::{display_width, put_right_text, put_text};
use super::super::sidebar_chrome;
use super::*;
use crate::api::schema::AgentStatus;
use crate::ui::text::truncate_end;

/// A sidebar with fewer rows has the folded header.
const OPEN_ROWS: u16 = 10;
/// `chosen` in front of a line.
const CHOSEN: &str = "›";
/// The open pane is here, and not in the chosen superspace.
const PANE_HERE: &str = "◆";
/// What a name keeps of its cells when there is little room.
const NAME: u16 = 8;

/// What a click on the header does.
#[derive(Default)]
pub(in crate::client::shell) struct HeaderHits {
    /// All of the header.
    pub(in crate::client::shell) area: Rect,
    /// Opens or folds it.
    pub(in crate::client::shell) fold: Rect,
    /// Chooses the superspace at this place, or `all`.
    pub(in crate::client::shell) lines: Vec<(Rect, Option<usize>)>,
    /// Turns to this page.
    pub(in crate::client::shell) more: Option<(Rect, usize)>,
    /// Opens the collapsed sidebar, where the header is.
    pub(in crate::client::shell) unfold: Rect,
}

/// The part of the sidebar for the header.
#[derive(Default)]
pub(in crate::client::shell) struct Header {
    area: Rect,
    /// `None` when it is folded.
    page: Option<Page>,
}

/// The header of a sidebar, and what it leaves for the lists.
pub(in crate::client::shell) fn split(
    sidebar: Rect,
    superspaces: Option<&Superspaces>,
) -> (Header, Rect) {
    let Rect {
        x,
        y,
        width,
        height,
    } = sidebar;
    let Some(superspaces) = superspaces.filter(|_| height > 2) else {
        return (Header::default(), sidebar);
    };
    let page = superspaces.page(height);
    // A blank row ends an open one.
    let rows = page.as_ref().map_or(1, |page| page.rows() + 1);
    let area = Rect::new(x, y, width.saturating_sub(1), rows);
    (
        Header { area, page },
        Rect::new(x, y + rows, width, height - rows),
    )
}

/// The lines of an open header.
struct Page {
    number: usize,
    /// How many superspaces a page has.
    size: usize,
    /// How many there are.
    of: usize,
}

impl Page {
    fn places(&self) -> std::ops::Range<usize> {
        let start = self.number * self.size;
        start..(start + self.size).min(self.of)
    }

    fn hidden(&self) -> usize {
        self.of - self.places().len()
    }

    /// The title, `all`, the superspaces, and the line that turns the page.
    fn rows(&self) -> u16 {
        let more = usize::from(self.hidden() > 0);
        (2 + self.places().len() + more).min(usize::from(u16::MAX)) as u16
    }

    fn next(&self) -> usize {
        (self.number + 1) % self.of.div_ceil(self.size)
    }
}

impl Superspaces {
    /// `None` when the header is folded in a sidebar of `height` rows. An open one
    /// takes up to a third of it.
    fn page(&self, height: u16) -> Option<Page> {
        if self.folded || height < OPEN_ROWS {
            return None;
        }
        let room = usize::from(height / 3);
        let of = self.list.len();
        let size = if of < room { of } else { room - 2 };
        let last = of.div_ceil(size) - 1;
        let chosen = self.chosen().map_or(0, |place| place / size);
        Some(Page {
            number: self.page.unwrap_or(chosen).min(last),
            size,
            of,
        })
    }
}

/// How many agents, on every machine.
#[derive(Clone, Copy, Default)]
struct Count {
    agents: usize,
    blocked: usize,
    /// On a machine that does not answer. Their last state says nothing about now.
    away: usize,
}

impl Count {
    fn add(&mut self, blocked: bool, away: bool) {
        self.agents += 1;
        self.away += usize::from(away);
        self.blocked += usize::from(blocked && !away);
    }
}

struct Counts {
    all: Count,
    each: Vec<Count>,
    /// The agents outside the chosen superspace that need a person.
    elsewhere: usize,
}

impl Counts {
    fn of(superspaces: &Superspaces, endpoints: &[ClientShellEndpoint]) -> Self {
        let chosen = superspaces.chosen();
        let mut counts = Self {
            all: Count::default(),
            each: vec![Count::default(); superspaces.list.len()],
            elsewhere: 0,
        };
        for endpoint in endpoints {
            let Some(snapshot) = endpoint.listed_snapshot() else {
                continue;
            };
            let away = !endpoint.presence().looks_online();
            for agent in &snapshot.agents {
                let blocked = agent.agent_status == AgentStatus::Blocked;
                counts.all.add(blocked, away);
                let places = endpoint.members.agents.get(&agent.pane_id);
                let places = places.map_or(&[][..], Vec::as_slice);
                for place in places {
                    if let Some(count) = counts.each.get_mut(*place) {
                        count.add(blocked, away);
                    }
                }
                let here = chosen.is_none_or(|chosen| places.contains(&chosen));
                counts.elsewhere += usize::from(blocked && !away && !here);
            }
        }
        counts
    }
}

/// The superspaces of the open pane, when the chosen one is not among them.
fn pane_elsewhere<'a>(
    superspaces: &Superspaces,
    endpoints: &'a [ClientShellEndpoint],
    active: &ClientEndpointId,
) -> Option<&'a [usize]> {
    let chosen = superspaces.chosen()?;
    let mut endpoints = endpoints.iter();
    let endpoint = endpoints.find(|endpoint| &endpoint.endpoint_id == active)?;
    let snapshot = endpoint.snapshot.as_deref()?;
    let members = &endpoint.members;
    let agent = snapshot.focused_pane_id.as_ref();
    let space = snapshot.focused_workspace_id.as_ref();
    let places = agent
        .and_then(|id| members.agents.get(id))
        .or_else(|| members.spaces.get(space?))?;
    (!places.contains(&chosen)).then_some(places)
}

pub(in crate::client::shell) fn render(
    buffer: &mut Buffer,
    header: Header,
    superspaces: &Superspaces,
    endpoints: &[ClientShellEndpoint],
    active: &ClientEndpointId,
    config: &ClientShellConfig,
) -> HeaderHits {
    let area = header.area;
    let mut hits = HeaderHits {
        area,
        ..HeaderHits::default()
    };
    if area.is_empty() {
        return hits;
    }
    let palette = &config.palette;
    let dim = Style::default().fg(palette.overlay0);
    let accent = Style::default()
        .fg(palette.accent)
        .add_modifier(Modifier::BOLD);
    let blocked = Style::default()
        .fg(config.state_color(AgentStatus::Blocked))
        .add_modifier(Modifier::BOLD);
    let counts = Counts::of(superspaces, endpoints);
    let pane = pane_elsewhere(superspaces, endpoints, active);
    let row = |at: u16| Rect::new(area.x, area.y + at, area.width, 1);
    hits.fold = row(0);
    let Some(page) = header.page else {
        let chosen = superspaces.chosen();
        let (name, count) = match chosen {
            Some(place) => (superspaces.list[place].name.as_str(), counts.each[place]),
            None => (ALL_SUPERSPACE, counts.all),
        };
        let waiting = counts.elsewhere;
        let notes = if waiting > 0 {
            vec![
                (format!("{waiting} blocked elsewhere"), blocked),
                (format!("+{waiting} blocked"), blocked),
                (format!("+{waiting}"), blocked),
            ]
        } else if pane.is_some() {
            vec![
                (format!("{PANE_HERE} open pane elsewhere"), dim),
                (format!("{PANE_HERE} elsewhere"), dim),
                (PANE_HERE.to_owned(), dim),
            ]
        } else {
            Vec::new()
        };
        let text = format!("{name} {}", count.agents);
        Line {
            mark: ("▸", accent),
            name: (&text, accent),
            notes,
            count: None,
        }
        .draw(buffer, row(0));
        return hits;
    };

    let label = sidebar_chrome::header_label(config, "superspaces", superspaces.list.len());
    let title = if config.color_bars() {
        accent
    } else {
        sidebar_chrome::header_style(config)
    };
    put_text(buffer, area.x, area.y, area.width, " ▾", title);
    put_text(
        buffer,
        area.x + 2,
        area.y,
        area.width.saturating_sub(2),
        &label,
        title,
    );
    let width = display_width(&counts.all.agents.to_string());
    let places = std::iter::once(None).chain(page.places().map(Some));
    let mut at = 1;
    for place in places {
        let (name, count) = match place {
            Some(place) => (superspaces.list[place].name.as_str(), counts.each[place]),
            None => (ALL_SUPERSPACE, counts.all),
        };
        let chosen = place == superspaces.chosen();
        let pane = pane.is_some_and(|pane| place.is_none_or(|place| pane.contains(&place)));
        let notes = if count.blocked > 0 {
            vec![
                (format!("{} blocked", count.blocked), blocked),
                (
                    format!(
                        "{} {}",
                        config.state_icon(AgentStatus::Blocked),
                        count.blocked
                    ),
                    blocked,
                ),
            ]
        } else if count.away > 0 {
            vec![(format!("{} away", count.away), dim)]
        } else {
            Vec::new()
        };
        let rect = row(at);
        if chosen {
            buffer.set_style(rect, Style::default().bg(palette.active_row_bg));
        }
        Line {
            mark: match (chosen, pane) {
                (true, _) => (CHOSEN, accent),
                (false, true) => (PANE_HERE, dim),
                (false, false) => (" ", dim),
            },
            name: (
                name,
                if chosen {
                    accent
                } else {
                    Style::default().fg(palette.subtext0)
                },
            ),
            notes,
            count: Some((count.agents, width, dim)),
        }
        .draw(buffer, rect);
        hits.lines.push((rect, place));
        at += 1;
    }
    if page.hidden() > 0 {
        let text = format!("   ↓ {} more", page.hidden());
        put_text(buffer, area.x, area.y + at, area.width, &text, dim);
        hits.more = Some((row(at), page.next()));
    }
    hits
}

/// ` › website        2 blocked  4`.
struct Line<'a> {
    mark: (&'static str, Style),
    name: (&'a str, Style),
    /// The same note, the longest first. The first one that leaves room for a name
    /// is drawn, or else the last.
    notes: Vec<(String, Style)>,
    /// The number, the width of its column and its look.
    count: Option<(usize, u16, Style)>,
}

impl Line<'_> {
    fn draw(self, buffer: &mut Buffer, rect: Rect) {
        const LEAD: u16 = 3;
        put_text(buffer, rect.x + 1, rect.y, 1, self.mark.0, self.mark.1);
        let mut room = Rect::new(rect.x + LEAD, rect.y, rect.width.saturating_sub(LEAD), 1);
        if let Some((count, width, style)) = self.count {
            put_right_text(buffer, room, room.y, &count.to_string(), style);
            room.width = room.width.saturating_sub(width + 2);
        }
        let (name, style) = self.name;
        let least = display_width(name).min(NAME);
        let fits = |(note, _): &&(String, Style)| display_width(note) + 1 + least <= room.width;
        if let Some((note, style)) = self.notes.iter().find(fits).or(self.notes.last()) {
            put_right_text(buffer, room, room.y, note, *style);
            room.width = room.width.saturating_sub(display_width(note) + 1);
        }
        let name = truncate_end(name, usize::from(room.width));
        put_text(buffer, room.x, room.y, room.width, name.as_ref(), style);
    }
}

/// Draws the one row of the collapsed sidebar that says that a superspace filters
/// its lists: `›w`, and the blocked icon when somebody waits outside of it.
pub(in crate::client::shell) fn render_narrow(
    buffer: &mut Buffer,
    area: Rect,
    superspaces: &Superspaces,
    endpoints: &[ClientShellEndpoint],
    config: &ClientShellConfig,
) {
    let Some(chosen) = superspaces.chosen() else {
        return;
    };
    let initial = superspaces.list[chosen].name.chars().next();
    let text = format!("{CHOSEN}{}", initial.unwrap_or(' '));
    let style = Style::default()
        .fg(config.palette.accent)
        .add_modifier(Modifier::BOLD);
    put_text(buffer, area.x, area.y, area.width, &text, style);
    if Counts::of(superspaces, endpoints).elsewhere > 0 {
        let blocked = Style::default().fg(config.state_color(AgentStatus::Blocked));
        let x = display_width(&text);
        let width = area.width.saturating_sub(x);
        let icon = config.state_icon(AgentStatus::Blocked);
        put_text(buffer, area.x + x, area.y, width, icon, blocked);
    }
}
