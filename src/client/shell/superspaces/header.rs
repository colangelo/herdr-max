//! The superspaces above the spaces: `all`, then one line each, with how many
//! agents it holds and how many of them need a person. The lists below show the
//! chosen one only, so these counts are of every agent.

use super::super::render::{display_width, put_right_text, put_text};
use super::super::sidebar_chrome::Counted;
use super::super::sidebar_search::SidebarSearch;
use super::super::{sidebar, sidebar_chrome};
use super::look::Look;
use super::*;
use crate::api::schema::AgentStatus;
use crate::ui::text::truncate_end;

/// A sidebar with fewer rows has the folded header.
const OPEN_ROWS: u16 = 10;
/// `chosen` in front of a line.
const CHOSEN: &str = "›";
/// The open pane is here, and not in the chosen superspace.
const PANE_HERE: &str = "◆";
/// What adds a group and a machine, at the right end of the title.
const ADD_GROUP: &str = "+ group";
const ADD_MACHINE: &str = "+ machine";
/// Opens a menu of the two where they have no room: the first that fits.
const ADD: [&str; 2] = ["+ add", "+"];
/// Says that a group has nothing to hold, and why.
const NO_SUCH_MACHINE: &str = "no such machine";
/// What a name keeps of its cells when there is little room. Its number stays whole.
const NAME: u16 = 8;

/// What a click on the header does.
#[derive(Clone, Default, PartialEq)]
pub(in crate::client::shell) struct HeaderHits {
    /// All of the header.
    pub(in crate::client::shell) area: Rect,
    /// Opens or folds it.
    pub(in crate::client::shell) fold: Rect,
    /// Chooses the superspace at this place, or `all`.
    pub(in crate::client::shell) lines: Vec<(Rect, Option<usize>)>,
    /// Turns to this page.
    pub(in crate::client::shell) more: Option<(Rect, usize)>,
    /// Opens the form that adds a machine.
    pub(in crate::client::shell) add: Rect,
    /// Opens the form that makes a group.
    pub(in crate::client::shell) add_group: Rect,
    /// Opens a menu of the two.
    pub(in crate::client::shell) add_menu: Rect,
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

/// The header of a sidebar, and what it leaves for the lists. While `search` filters
/// them it has the superspaces that match, and is not there without any.
pub(in crate::client::shell) fn split(
    sidebar: Rect,
    superspaces: Option<&Superspaces>,
    search: Option<&SidebarSearch>,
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
    let page = match search.filter(|search| search.filtering()) {
        Some(search) => match Page::of_search(height, search) {
            Some(page) => Some(page),
            None => return (Header::default(), sidebar),
        },
        None => superspaces.page(height),
    };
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
    /// The places in the list of superspaces, and `None` for `all`.
    lines: Vec<Option<usize>>,
    /// How many are on other pages.
    hidden: usize,
    /// The page that a click shows. The results of a search follow the selection.
    next: Option<usize>,
}

impl Page {
    /// The title, the superspaces, and the line that says how many more there are.
    fn rows(&self) -> u16 {
        let more = usize::from(self.hidden > 0);
        (1 + self.lines.len() + more).min(usize::from(u16::MAX)) as u16
    }

    /// `None` when no superspace matches, or in a sidebar without room for them.
    fn of_search(height: u16, search: &SidebarSearch) -> Option<Self> {
        let found = search.superspaces();
        if found.is_empty() || height < OPEN_ROWS {
            return None;
        }
        let room = usize::from(height / 3);
        let of = found.len();
        let size = if of < room { of } else { room - 2 };
        let selected = found.iter().position(|(_, selected)| *selected);
        let start = selected.unwrap_or(0) / size * size;
        let lines = found.iter().skip(start).take(size);
        let lines = lines.map(|(place, _)| *place).collect::<Vec<_>>();
        Some(Self {
            hidden: of - lines.len(),
            lines,
            next: None,
        })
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
        let pages = of.div_ceil(size);
        let chosen = self.chosen().map_or(0, |place| place / size);
        let start = self.page.unwrap_or(chosen).min(pages - 1) * size;
        let shown = start..(start + size).min(of);
        Some(Page {
            hidden: of - shown.len(),
            next: Some((start / size + 1) % pages),
            lines: std::iter::once(None).chain(shown.map(Some)).collect(),
        })
    }
}

/// How many agents, on every machine.
#[derive(Clone, Copy, Default)]
pub(super) struct Count {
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

pub(super) struct Counts {
    all: Count,
    each: Vec<Count>,
    /// The agents outside the chosen superspace that need a person.
    elsewhere: usize,
    /// The cells of the widest icon, so that the names stand in one column.
    icon_cells: u16,
}

/// How a line looks where it is drawn.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum LineLook {
    Plain,
    /// The selection of the search field.
    Selected,
    /// The selection of the picker.
    Bar,
}

impl Counts {
    pub(super) fn of(superspaces: &Superspaces, endpoints: &[ClientShellEndpoint]) -> Self {
        let chosen = superspaces.chosen();
        let mut counts = Self {
            all: Count::default(),
            each: vec![Count::default(); superspaces.list.len()],
            elsewhere: 0,
            icon_cells: superspaces.icon_cells(),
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
pub(super) fn pane_elsewhere<'a>(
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
    search: Option<&SidebarSearch>,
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
    // A colour of its own: these lines are no spaces.
    let red = Style::default().fg(palette.red);
    let accent = red.add_modifier(Modifier::BOLD);
    let blocked = Style::default()
        .fg(config.state_color(AgentStatus::Blocked))
        .add_modifier(Modifier::BOLD);
    let counts = Counts::of(superspaces, endpoints);
    let pane = pane_elsewhere(superspaces, endpoints, active);
    let row = |at: u16| Rect::new(area.x, area.y + at, area.width, 1);
    let search = search.filter(|search| search.filtering());
    if search.is_none() {
        hits.fold = row(0);
    }
    let Some(page) = header.page else {
        let chosen = superspaces.chosen();
        let name = superspaces.short_title(chosen);
        let count = chosen.map_or(counts.all, |place| counts.each[place]);
        let waiting = counts.elsewhere;
        let icon = config.state_icon(AgentStatus::Blocked);
        let notes = if waiting > 0 {
            vec![
                (format!("{icon} {waiting} elsewhere"), blocked),
                (format!("{icon} {waiting}"), blocked),
            ]
        } else {
            Vec::new()
        };
        let look = superspaces.look(chosen, palette);
        let style = accent.fg(look.color);
        Line {
            mark: ("▸", style),
            icon: look.icon,
            icon_cells: look.icon_cells(),
            name: (name, style),
            count: Some(count.agents),
            notes,
        }
        .draw(buffer, row(0));
        return hits;
    };

    let count = search.map_or(superspaces.list.len(), |search| search.superspaces().len());
    let label = sidebar_chrome::header_label(config, "superspaces", count, Counted::Others);
    put_text(buffer, area.x, area.y, area.width, " ▾", accent);
    put_text(
        buffer,
        area.x + 2,
        area.y,
        area.width.saturating_sub(2),
        &label,
        accent,
    );
    if search.is_none() {
        // Not without a blank between them and the title.
        let start = area.x + 2 + display_width(&label) + 1;
        let green = Style::default().fg(palette.green);
        let green = green.add_modifier(Modifier::BOLD);
        let mut end = area.right();
        let mut button = |text: &str| {
            let width = display_width(text);
            let fits = start + width <= end;
            fits.then(|| {
                end -= width;
                put_text(buffer, end, area.y, width, text, green);
                let rect = Rect::new(end, area.y, width, 1);
                end = end.saturating_sub(2);
                rect
            })
        };
        let both = display_width(ADD_GROUP) + 2 + display_width(ADD_MACHINE);
        if !config.has_saved_machines() {
            let group = button(ADD_GROUP).or_else(|| button("+"));
            hits.add_group = group.unwrap_or_default();
        } else if start + both <= area.right() {
            hits.add = button(ADD_MACHINE).unwrap_or_default();
            hits.add_group = button(ADD_GROUP).unwrap_or_default();
        } else {
            let menu = ADD.into_iter().find_map(button);
            hits.add_menu = menu.unwrap_or_default();
        }
    }
    let mut at = 1;
    for place in page.lines {
        let rect = row(at);
        let selected = search.is_some_and(|search| search.superspaces().contains(&(place, true)));
        let look = if selected {
            LineLook::Selected
        } else {
            LineLook::Plain
        };
        counts.draw_line(buffer, rect, superspaces, place, pane, config, look);
        hits.lines.push((rect, place));
        at += 1;
    }
    if page.hidden > 0 {
        let text = format!("   ↓ more {}", Counted::Others.label(page.hidden));
        put_text(buffer, area.x, area.y + at, area.width, &text, dim);
        hits.more = page.next.map(|next| (row(at), next));
    }
    hits
}

impl Counts {
    /// Draws the line of the superspace at `place`. `pane` has the superspaces of the
    /// open pane when that is not in the chosen one.
    #[allow(clippy::too_many_arguments)] // what one line shows
    pub(super) fn draw_line(
        &self,
        buffer: &mut Buffer,
        rect: Rect,
        superspaces: &Superspaces,
        place: Option<usize>,
        pane: Option<&[usize]>,
        config: &ClientShellConfig,
        look: LineLook,
    ) {
        let palette = &config.palette;
        let bar = Style::default()
            .fg(palette.accent_foreground())
            .add_modifier(Modifier::BOLD);
        let or_bar = |style: Style| if look == LineLook::Bar { bar } else { style };
        let dim = or_bar(Style::default().fg(palette.overlay0));
        let look_of = superspaces.look(place, palette);
        let own = Style::default().fg(look_of.color);
        let own_bold = or_bar(own.add_modifier(Modifier::BOLD));
        let blocked = or_bar(
            Style::default()
                .fg(config.state_color(AgentStatus::Blocked))
                .add_modifier(Modifier::BOLD),
        );
        let count = place.map_or(self.all, |place| self.each[place]);
        let chosen = place == superspaces.chosen();
        let pane = pane.is_some_and(|pane| place.is_none_or(|place| pane.contains(&place)));
        let notes = if count.blocked > 0 {
            let icon = config.state_icon(AgentStatus::Blocked);
            vec![(format!("{icon} {}", count.blocked), blocked)]
        } else if count.away > 0 {
            vec![(format!("{} away", count.away), dim)]
        } else if count.agents == 0 && superspaces.no_such_machine(place) {
            vec![(NO_SUCH_MACHINE.to_owned(), dim), ("?".to_owned(), dim)]
        } else {
            Vec::new()
        };
        let background = match look {
            LineLook::Selected => Some(sidebar::workspace_selection_background(palette)),
            LineLook::Plain if chosen => Some(palette.active_row_bg),
            LineLook::Plain | LineLook::Bar => None,
        };
        if let Some(background) = background {
            buffer.set_style(rect, Style::default().bg(background));
        }
        let name = if chosen { own_bold } else { or_bar(own) };
        Line {
            mark: match (chosen, pane) {
                (true, _) => (CHOSEN, own_bold),
                (false, true) => (PANE_HERE, dim),
                (false, false) => (" ", dim),
            },
            icon: look_of.icon,
            icon_cells: self.icon_cells,
            name: (&superspaces.title(place), name),
            count: Some(count.agents),
            notes,
        }
        .draw(buffer, rect);
    }
}

/// ` › website [4]        × 2`.
struct Line<'a> {
    mark: (&'static str, Style),
    /// Before the name, in its look.
    icon: Option<&'a str>,
    /// The cells that lines with icons keep for them. They go before the name gets
    /// less than [`NAME`].
    icon_cells: u16,
    name: (&'a str, Style),
    /// How many agents, behind the name.
    count: Option<usize>,
    /// The same note, the longest first. The first one that leaves room for the icon
    /// and the whole name is drawn, or else the last.
    notes: Vec<(String, Style)>,
}

impl Line<'_> {
    fn draw(self, buffer: &mut Buffer, rect: Rect) {
        const LEAD: u16 = 3;
        put_text(buffer, rect.x + 1, rect.y, 1, self.mark.0, self.mark.1);
        let mut room = Rect::new(rect.x + LEAD, rect.y, rect.width.saturating_sub(LEAD), 1);
        let (name, style) = self.name;
        let count = self.count.map(|count| Counted::Agents.label(count));
        let count = count.map_or(String::new(), |count| format!(" {count}"));
        let count_width = display_width(&count);
        let least = display_width(name).min(NAME) + count_width;
        // A shorter note goes before a cut name.
        let whole = self.icon_cells + display_width(name) + count_width;
        let mut notes = self.notes.iter();
        let note = notes
            .find(|(note, _)| display_width(note) + 1 + whole <= room.width)
            .or_else(|| self.notes.last());
        if let Some((note, style)) = note {
            put_right_text(buffer, room, room.y, note, *style);
            room.width = room.width.saturating_sub(display_width(note) + 1);
        }
        if room.width >= self.icon_cells + least {
            if let Some(icon) = self.icon {
                put_text(buffer, room.x, room.y, self.icon_cells, icon, style);
            }
            room.x += self.icon_cells;
            room.width -= self.icon_cells;
        }
        let name = truncate_end(name, usize::from(room.width.saturating_sub(count_width)));
        let text = format!("{name}{count}");
        put_text(buffer, room.x, room.y, room.width, &text, style);
    }
}

/// Draws the line that a superspace with this look has, for the picker of looks.
pub(in crate::client::shell) fn render_preview(
    buffer: &mut Buffer,
    rect: Rect,
    name: &str,
    appearance: &SpaceAppearance,
    palette: &Palette,
) {
    let look = Look::of(appearance, palette);
    let style = Style::default().fg(look.color).add_modifier(Modifier::BOLD);
    Line {
        mark: (CHOSEN, style),
        icon: look.icon,
        icon_cells: look.icon_cells(),
        name: (name, style),
        count: None,
        notes: Vec::new(),
    }
    .draw(buffer, rect);
}

/// Draws the one row of the collapsed sidebar that says that a superspace filters
/// its lists: `›w`, or `›` and its icon, and the blocked icon when somebody waits
/// outside of it. That one goes before its own icon where there is no room for both.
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
    let waits = Counts::of(superspaces, endpoints).elsewhere > 0;
    let waits = waits.then(|| config.state_icon(AgentStatus::Blocked));
    let look = superspaces.look(Some(chosen), &config.palette);
    let icon = look
        .icon
        .filter(|icon| 1 + display_width(icon) + waits.map_or(0, display_width) <= area.width);
    let initial = superspaces.short_title(Some(chosen)).chars().next();
    let text = match icon {
        Some(icon) => format!("{CHOSEN}{icon}"),
        None => format!("{CHOSEN}{}", initial.unwrap_or(' ')),
    };
    let style = Style::default().fg(look.color).add_modifier(Modifier::BOLD);
    put_text(buffer, area.x, area.y, area.width, &text, style);
    if let Some(waits) = waits {
        let blocked = Style::default().fg(config.state_color(AgentStatus::Blocked));
        let x = display_width(&text);
        let width = area.width.saturating_sub(x);
        put_text(buffer, area.x + x, area.y, width, waits, blocked);
    }
}
