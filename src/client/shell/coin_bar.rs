//! The tab bar with `ui.tab_bar_style = "coins"` (fork issue 569): coins and
//! sleeves. A tab is a round coin, its number on the colour of its agent's
//! state, at the front of a sleeve, its name. The bell and the tasks are in
//! the middle, the status entries one sleeve that ends in the host's coin.
//! See openspec/changes/coin-tab-bar/design.md.
use super::color_top_bar::{capped, SpaceLook, BELL_ICON, WORK_ICON};
use super::render::{display_width, notification_text, ShellRenderState};
use super::sidebar_overflow::lift;
use super::state_presentation::Background;
use super::*;
use crate::api::schema::AgentStatus;
use ratatui::style::{Color, Stylize};
use ratatui::text::Span;
use unicode_width::UnicodeWidthChar;

mod status;
use status::{StatusEntries, LEVELS};

/// The round ends of a coin or a sleeve. Ghostty and other terminals draw
/// these themselves, so they have no seam.
pub(super) const LEFT: &str = "\u{e0b6}";
pub(super) const RIGHT: &str = "\u{e0b4}";

/// Cells of a named tab: at most, still comfortable, at least.
const NAME_MAX: u16 = 16;
const NAME_GOOD: u16 = 13;
const NAME_MIN: u16 = 11;
/// Cells between the tabs, the middle and the status entries.
const GAP: u16 = 2;
/// Cells of the bell and the tasks with one digit each; the middle of the bar
/// is worked out from these, so a second digit moves nothing.
const CALLS: u16 = 12;
/// The first level that shows bare digits, and the last a message may cause.
const DIGITS: usize = 6;
/// Cells of `‹nn ` and `nn› `.
const COUNTER: u16 = 4;

/// `top` as a share of `percent` over `under`; `top` alone when one of them is
/// a colour the terminal names.
fn over(top: Color, under: Color, percent: u32) -> Color {
    lift(under, top, percent).unwrap_or(top)
}

/// Text that reads on `background`: near black or full white. Not the
/// terminal's own black and white, which a theme makes grey.
pub(super) fn ink_on(background: Color) -> Color {
    let dark = match background {
        Color::Rgb(red, green, blue) => {
            u32::from(red) * 299 + u32::from(green) * 587 + u32::from(blue) * 114 <= 125_000
        }
        _ => false,
    };
    if dark {
        Color::Rgb(0xff, 0xff, 0xff)
    } else {
        Color::Rgb(0x1b, 0x1f, 0x27)
    }
}

fn width(pieces: &[Span<'_>]) -> u16 {
    pieces.iter().fold(0, |width, piece| {
        width.saturating_add(display_width(&piece.content))
    })
}

fn blank(cells: u16) -> String {
    " ".repeat(usize::from(cells))
}

fn piece(text: impl Into<String>, fg: Color, bg: Color) -> Span<'static> {
    Span::styled(text.into(), Style::default().fg(fg).bg(bg))
}

fn bold(span: Span<'static>) -> Span<'static> {
    span.add_modifier(Modifier::BOLD)
}

fn italic(span: Span<'static>) -> Span<'static> {
    span.add_modifier(Modifier::ITALIC)
}

/// `text` in exactly `room` cells. A text that does not fit loses its end, and
/// its last character comes back apart, to be drawn fading.
fn fit(text: &str, room: u16) -> (String, Option<String>) {
    let mut used = 0_u16;
    let mut kept: Vec<(char, u16)> = Vec::new();
    let mut whole = true;
    for character in text.chars() {
        let cells = character.width().unwrap_or(0) as u16;
        if used + cells > room {
            whole = false;
            break;
        }
        used += cells;
        kept.push((character, cells));
    }
    let mut fading = None;
    if !whole {
        while kept.last().is_some_and(|(last, _)| *last == ' ') {
            kept.pop();
            used -= 1;
        }
        if let Some((last, _)) = kept.pop() {
            fading = Some(last.to_string());
        }
    }
    let mut shown: String = kept.into_iter().map(|(character, _)| character).collect();
    let rest = blank(room - used);
    match &mut fading {
        Some(last) => last.push_str(&rest),
        None => shown.push_str(&rest),
    }
    (shown, fading)
}

/// What a tab's agents are doing, as the coin shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CoinState {
    /// No agent, or none that says.
    None,
    Idle,
    /// Working, done, blocked or background: a full colour.
    Lit(Color),
}

struct CoinTab<'a> {
    tab: &'a ClientShellTab,
    number: String,
    name: String,
    /// The name is the tab's own, not what runs in it.
    named: bool,
    state: CoinState,
}

impl<'a> CoinTab<'a> {
    /// `place` is the tab's place in the bar, from 1, which its key uses too.
    /// `tab.number` belongs to its id: it only grows and says nothing here.
    fn new(
        tab: &'a ClientShellTab,
        place: usize,
        snapshot: &ClientShellSnapshot,
        config: &ClientShellConfig,
    ) -> Self {
        let agents = || {
            snapshot
                .agents
                .iter()
                .filter(|agent| agent.tab_id == tab.tab_id)
        };
        let state = match tab.agent_status {
            AgentStatus::Unknown => CoinState::None,
            AgentStatus::Idle => CoinState::Idle,
            status => {
                let mut working = agents()
                    .filter(|agent| agent.agent_status == AgentStatus::Working)
                    .map(|agent| Background::from_snapshot(snapshot, &agent.pane_id).work)
                    .peekable();
                let background = status == AgentStatus::Working
                    && working.peek().is_some()
                    && working.all(|background| background);
                CoinState::Lit(config.state_presentation.agent_color(
                    status,
                    background,
                    &config.palette,
                ))
            }
        };
        let mut number = place.to_string();
        // A name that only repeats a number tells less than what runs there.
        let named = tab.custom_label
            && tab
                .label
                .trim()
                .parse::<usize>()
                .map_or(true, |label| label != place && label != tab.number);
        if tab.agent_status == AgentStatus::Blocked {
            number.push('!');
        }
        let mut name = if named {
            tab.label.clone()
        } else {
            agents()
                .find_map(|agent| agent.display_agent.clone().or_else(|| agent.agent.clone()))
                .unwrap_or_else(|| "shell".to_owned())
        };
        if tab.zoomed {
            name.push_str(" Z");
        }
        Self {
            tab,
            number,
            name,
            named,
            state,
        }
    }

    fn coin_width(&self) -> u16 {
        display_width(&self.number) + 2
    }
}

/// The colours the pieces share.
struct Paint<'a> {
    palette: &'a Palette,
    bar: Color,
    sleeve: Color,
    active: Color,
}

impl Paint<'_> {
    fn coin(&self, tab: &CoinTab<'_>, on: bool, behind: Color) -> Vec<Span<'static>> {
        let p = self.palette;
        let (fill, fg, strong) = match tab.state {
            CoinState::Lit(colour) => (colour, ink_on(colour), true),
            CoinState::Idle if on => (p.subtext0, ink_on(p.subtext0), true),
            CoinState::Idle => (p.surface1, p.text, false),
            CoinState::None if on => (p.overlay0, ink_on(p.overlay0), true),
            CoinState::None => (p.surface0, p.overlay1, false),
        };
        let number = piece(tab.number.clone(), fg, fill);
        vec![
            piece(LEFT, fill, self.bar),
            if strong { bold(number) } else { number },
            piece(RIGHT, fill, behind),
        ]
    }

    /// The coin and the name, `cells` wide.
    fn sleeve(&self, tab: &CoinTab<'_>, cells: u16) -> Vec<Span<'static>> {
        let p = self.palette;
        let on = tab.tab.focused;
        let body = if on { self.active } else { self.sleeve };
        let fg = match (on, tab.named) {
            (true, _) => ink_on(body),
            (false, true) => p.subtext0,
            (false, false) => p.overlay1,
        };
        let look = |span: Span<'static>| {
            let span = if on { bold(span) } else { span };
            if tab.named {
                span
            } else {
                italic(span)
            }
        };
        let (name, fading) = fit(&tab.name, cells.saturating_sub(tab.coin_width() + 2));
        let mut pieces = self.coin(tab, on, body);
        pieces.push(look(piece(format!(" {name}"), fg, body)));
        if let Some(last) = fading {
            pieces.push(look(piece(last, over(fg, body, 40), body)));
        }
        pieces.push(piece(RIGHT, body, self.bar));
        pieces
    }

    /// The bell, and the tasks in the same shape.
    fn calls(&self, waiting: usize, work: Option<&tab_indicators::WorkSummary>) -> Calls {
        let p = self.palette;
        let tint = if waiting > 0 {
            over(p.red, self.bar, 23)
        } else {
            p.surface0
        };
        let (fg, count) = match waiting {
            // The blank keeps the tasks where they are when nobody waits.
            0 => (p.overlay1, " ".to_owned()),
            _ => (p.red, capped(waiting)),
        };
        let mut pieces = vec![
            piece(LEFT, tint, self.bar),
            bold(piece(format!("{BELL_ICON}  {count}"), fg, tint)),
        ];
        let bell = width(&pieces) + 1;
        let Some(work) = work else {
            pieces.push(piece(RIGHT, tint, self.bar));
            return Calls { pieces, bell };
        };
        let fg = if work.conflicts > 0 {
            p.yellow
        } else if work.open == 0 {
            p.overlay1
        } else {
            p.text
        };
        pieces.push(piece(RIGHT, tint, p.surface0));
        pieces.push(bold(piece(
            format!(" {WORK_ICON}  {}", capped(work.open)),
            fg,
            p.surface0,
        )));
        pieces.push(piece(RIGHT, p.surface0, self.bar));
        Calls { pieces, bell }
    }
}

struct Calls {
    pieces: Vec<Span<'static>>,
    /// Cells of the bell; the rest are the tasks.
    bell: u16,
}

/// How the tabs are drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TabsLook {
    /// All with their names, this wide.
    Names(u16),
    /// The active one with its name, this wide; the others as coins.
    Coins(u16),
    /// As `Coins`, with a window of tabs around the active one.
    Window(u16),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Plan {
    tabs: TabsLook,
    /// The space's name follows its icon.
    lead_name: bool,
    /// The tasks follow the bell.
    work: bool,
    /// Where the bell starts, from the left end of the bar.
    calls_x: u16,
    gap: u16,
    /// How much the status entries have given up.
    level: usize,
}

/// What the plan needs to know of the bar, in cells.
struct Widths {
    bar: u16,
    /// The space's icon with and without its name.
    lead: [u16; 2],
    tabs: u16,
    /// The coins of the tabs that are not active, each with its blank.
    coins: u16,
    plus: u16,
    /// The bell alone, and with the tasks.
    calls: [u16; 2],
    /// The status entries on each level.
    status: [u16; LEVELS],
}

impl Widths {
    fn lead(&self, name: bool) -> u16 {
        self.lead[usize::from(name)]
    }

    fn end_of(&self, tabs: TabsLook, lead_name: bool) -> u16 {
        let strip = match tabs {
            TabsLook::Names(cells) => self.tabs.saturating_mul(cells + 1),
            TabsLook::Coins(cells) | TabsLook::Window(cells) => self.coins + cells + 1,
        };
        self.lead(lead_name).saturating_add(strip) + self.plus
    }

    /// The bell wants the exact middle; only the tabs can push it. The status
    /// entries take what is left, on the first of `levels` that fits.
    fn place(
        &self,
        tabs: TabsLook,
        lead_name: bool,
        work: bool,
        gap: u16,
        levels: std::ops::RangeInclusive<usize>,
    ) -> Option<Plan> {
        let middle = self.bar.saturating_sub(CALLS) / 2;
        let calls_x = middle.max(self.end_of(tabs, lead_name).saturating_add(gap));
        let taken = calls_x
            .saturating_add(self.calls[usize::from(work)])
            .saturating_add(gap);
        levels
            .into_iter()
            .find(|&level| taken.saturating_add(self.status[level]) <= self.bar)
            .map(|level| Plan {
                tabs,
                lead_name,
                work,
                calls_x,
                gap,
                level,
            })
    }

    fn plan(&self) -> Plan {
        let last = LEVELS - 2;
        let middle = self.bar.saturating_sub(CALLS) / 2;
        let names = |range: std::ops::RangeInclusive<u16>| range.rev().map(TabsLook::Names);
        // Names, the bell in the middle.
        if let Some(plan) = names(NAME_GOOD..=NAME_MAX)
            .filter(|&tabs| self.end_of(tabs, true).saturating_add(GAP) <= middle)
            .find_map(|tabs| self.place(tabs, true, true, GAP, 0..=last))
        {
            return plan;
        }
        // Names that push the bell: first with icons and the clock, then with
        // the digits, then with the clock alone.
        for levels in [0..=DIGITS - 1, DIGITS..=DIGITS, DIGITS + 1..=DIGITS + 1] {
            if let Some(plan) = names(NAME_MIN..=NAME_GOOD)
                .find_map(|tabs| self.place(tabs, true, true, GAP, levels.clone()))
            {
                return plan;
            }
        }
        // The sleeves go, the coins stay.
        let mut plan = [
            (NAME_MAX, true, true, GAP, DIGITS - 1),
            (NAME_GOOD, true, true, GAP, DIGITS - 1),
            (NAME_GOOD, false, true, GAP, DIGITS - 1),
            (NAME_MIN, false, true, GAP, DIGITS + 1),
            (NAME_MIN, false, true, 1, last),
            (NAME_MIN, false, false, 1, last),
        ]
        .into_iter()
        .find_map(|(cells, lead_name, work, gap, level)| {
            self.place(TabsLook::Coins(cells), lead_name, work, gap, 0..=level)
        });
        // Spare room goes back, first to the space's name, then to the tab's.
        if let Some(plan) = &mut plan {
            let same = |tabs, lead_name, plan: &Plan| {
                self.place(
                    tabs,
                    lead_name,
                    plan.work,
                    plan.gap,
                    plan.level..=plan.level,
                )
            };
            if let Some(wider) = same(plan.tabs, true, plan) {
                *plan = wider;
            }
            if let Some(wider) = (NAME_MIN..=NAME_MAX)
                .rev()
                .find_map(|cells| same(TabsLook::Coins(cells), plan.lead_name, plan))
            {
                *plan = wider;
            }
        }
        plan.unwrap_or(Plan {
            tabs: TabsLook::Window(NAME_MIN),
            lead_name: false,
            work: false,
            calls_x: 0,
            gap: 1,
            level: last,
        })
    }
}

/// Draws the pieces from `x` on, never past `right`, and returns their cells.
fn put(buffer: &mut Buffer, area: Rect, x: u16, pieces: &[Span<'_>]) -> Rect {
    let mut at = x;
    for piece in pieces {
        let room = area.right().saturating_sub(at);
        let cells = display_width(&piece.content).min(room);
        render::put_text(buffer, at, area.y, cells, &piece.content, piece.style);
        at += cells;
    }
    Rect::new(x, area.y, at.saturating_sub(x), 1)
}

/// The agents that wait for the person, on every machine that is there.
fn waiting(snapshot: &ClientShellSnapshot, state: &ShellRenderState<'_>) -> usize {
    let blocked = |snapshot: &ClientShellSnapshot| {
        snapshot
            .agents
            .iter()
            .filter(|agent| agent.agent_status == AgentStatus::Blocked)
            .count()
    };
    let others = state
        .endpoints
        .iter()
        .filter(|endpoint| {
            &endpoint.endpoint_id != state.active_endpoint_id && endpoint.presence().looks_online()
        })
        .filter_map(|endpoint| endpoint.snapshot.as_deref())
        .map(blocked)
        .sum::<usize>();
    blocked(snapshot) + others
}

/// The message: the space and what happened there, or a note. `None` without a
/// `notification` entry in `tab_bar_right`, as in the classic bar, unless the
/// note is kept.
fn message(
    snapshot: &ClientShellSnapshot,
    state: &ShellRenderState<'_>,
    palette: &Palette,
    bar: Color,
) -> Option<Vec<Span<'static>>> {
    let slot = snapshot
        .resource_facts
        .as_ref()
        .is_some_and(|facts| facts.tab_bar_notification.is_some());
    // A kept note needs no entry: whoever sent it asked for it to be seen.
    let notification = state
        .tab_bar_notification
        .filter(|_| slot)
        .or(state.kept_note)?;
    let event = &notification.event;
    let kind = match event.kind {
        SemanticNotificationKind::NeedsAttention => Some(("needs you", palette.red)),
        SemanticNotificationKind::Finished => Some(("finished", palette.green)),
        SemanticNotificationKind::UpdateInstalled | SemanticNotificationKind::Custom => None,
    };
    let sender = state.snapshot_of(&notification.endpoint_id, snapshot);
    let space = event
        .workspace_id
        .as_deref()
        .and_then(|id| SpaceLook::find(sender?, id));
    let cut = |text: &str| crate::ui::text::truncate_end(text, render::NOTIFICATION_CHIP_MAX_WIDTH);
    Some(match (kind, space) {
        (Some((words, colour)), Some(space)) => vec![
            piece(format!("{} ", cut(space.name)), palette.subtext0, bar),
            italic(piece(words, colour, bar)),
        ],
        (Some(_), None) => vec![piece(cut(&notification_text(event)), palette.subtext0, bar)],
        (None, _) => note_chip::pill(
            event,
            sender,
            palette,
            bar,
            true,
            render::NOTIFICATION_CHIP_MAX_WIDTH,
        ),
    })
}

pub(super) fn render(
    buffer: &mut Buffer,
    area: Rect,
    snapshot: &ClientShellSnapshot,
    config: &ClientShellConfig,
    state: &mut ShellRenderState<'_>,
    hits: &mut ShellHitMap,
) {
    let palette = &config.palette;
    let bar = palette.panel_bg;
    buffer.set_style(area, Style::default().bg(bar));
    let space = snapshot
        .focused_workspace_id
        .as_deref()
        .and_then(|id| SpaceLook::find(snapshot, id));
    let own = space
        .as_ref()
        .and_then(|space| space.colour)
        .unwrap_or(palette.accent);
    let paint = Paint {
        palette,
        bar,
        sleeve: over(palette.surface0, bar, 62),
        active: over(own, bar, 32),
    };
    let tabs = snapshot
        .tabs
        .iter()
        .filter(|tab| Some(tab.workspace_id.as_str()) == snapshot.focused_workspace_id.as_deref())
        .enumerate()
        .map(|(index, tab)| CoinTab::new(tab, index + 1, snapshot, config))
        .collect::<Vec<_>>();

    let lead = |name: bool| {
        let mut text = " ".to_owned();
        if let Some(space) = &space {
            text.push_str(&space.icon_slot());
            if name {
                text.push_str(space.name);
                text.push_str("  ");
            }
        }
        vec![bold(piece(text, own, bar))]
    };
    let work = tab_indicators::work(snapshot);
    let waiting = waiting(snapshot, state);
    let calls = |tasks: bool| paint.calls(waiting, work.as_ref().filter(|_| tasks));
    let entries = StatusEntries::new(snapshot, palette);
    let plus = if config.mouse_capture { "+ " } else { "" };
    let widths = Widths {
        bar: area.width,
        lead: [width(&lead(false)), width(&lead(true))],
        tabs: u16::try_from(tabs.len()).unwrap_or(u16::MAX),
        coins: tabs
            .iter()
            .filter(|tab| !tab.tab.focused)
            .fold(0, |cells, tab| cells + tab.coin_width() + 1),
        plus: display_width(plus),
        calls: [width(&calls(false).pieces), width(&calls(true).pieces)],
        status: entries.widths(&paint),
    };
    let mut plan = widths.plan();

    // The tabs.
    let mut x = put(buffer, area, area.x, &lead(plan.lead_name)).right();
    let mut shown = 0..tabs.len();
    if let TabsLook::Window(cells) = plan.tabs {
        // What the middle and the status entries keep, and both counters.
        let kept = widths.calls[0] + widths.status[plan.level] + 2 * plan.gap + widths.plus;
        let room = area
            .width
            .saturating_sub(x - area.x)
            .saturating_sub(kept + 2 * COUNTER);
        // Below a few coins the tabs are worth more than the numbers.
        let room = if room < 2 * NAME_MIN {
            plan.level = LEVELS - 1;
            area.width
                .saturating_sub(x - area.x)
                .saturating_sub(widths.plus + 2 * COUNTER)
        } else {
            room
        };
        let cells = tabs
            .iter()
            .map(|tab| {
                if tab.tab.focused {
                    cells
                } else {
                    tab.coin_width()
                }
            })
            .collect::<Vec<_>>();
        let furthest = render::max_tab_scroll(&cells, room);
        if *state.reveal_focused_tab {
            if let Some(focused) = tabs.iter().position(|tab| tab.tab.focused) {
                *state.tab_scroll = render::centered_tab_scroll(focused, &cells, room);
            }
        }
        *state.tab_scroll = (*state.tab_scroll).min(furthest);
        let mut used = 0;
        let count = cells[*state.tab_scroll..]
            .iter()
            .take_while(|cells| {
                used += **cells + 1;
                used <= room + 1
            })
            .count()
            .max(1);
        shown = *state.tab_scroll..(*state.tab_scroll + count).min(tabs.len());
    } else {
        *state.tab_scroll = 0;
    }
    *state.reveal_focused_tab = false;
    let counter = |text: String| vec![piece(text, palette.overlay1, bar)];
    if shown.start > 0 {
        let text = format!("{:<1$}", format!("‹{}", shown.start), usize::from(COUNTER));
        hits.tab_scroll_left = put(buffer, area, x, &counter(text));
        x = hits.tab_scroll_left.right();
    }
    for tab in &tabs[shown.clone()] {
        let pieces = match plan.tabs {
            TabsLook::Names(cells) => paint.sleeve(tab, cells),
            TabsLook::Coins(cells) | TabsLook::Window(cells) if tab.tab.focused => {
                paint.sleeve(tab, cells)
            }
            TabsLook::Coins(_) | TabsLook::Window(_) => paint.coin(tab, false, bar),
        };
        let rect = put(buffer, area, x, &pieces);
        if rect.is_empty() {
            break;
        }
        hits.tabs.push((rect, tab.tab.tab_id.clone()));
        x = rect.right() + 1;
    }
    if shown.end < tabs.len() {
        let text = format!("{}›", tabs.len() - shown.end);
        let rect = put(buffer, area, x, &counter(text));
        hits.tab_scroll_right = rect;
        x = rect.right() + 1;
    }
    if config.mouse_capture && x < area.right() {
        put(buffer, area, x, &[piece(plus, palette.overlay0, bar)]);
        // The blank before it is the button's too.
        hits.new_tab = Rect::new(x - 1, area.y, NEW_TAB_WIDTH, 1).intersection(area);
        x += widths.plus;
    }
    let tabs_end = x.min(area.right());

    // The bell and the tasks.
    let calls = calls(plan.work);
    let calls_width = width(&calls.pieces);
    let calls_x = (area.x + plan.calls_x).max(tabs_end + plan.gap);
    let mut free_from = tabs_end;
    if calls_x + calls_width <= area.right() {
        let rect = put(buffer, area, calls_x, &calls.pieces);
        hits.notification_indicator = Rect::new(rect.x, rect.y, calls.bell, 1);
        if calls_width > calls.bell {
            hits.work_count = Rect::new(rect.x + calls.bell, rect.y, calls_width - calls.bell, 1);
        }
        free_from = rect.right();
        // The message: left of the bell, or right of it while the numbers
        // step back.
        if let Some(pieces) = message(snapshot, state, palette, bar) {
            let cells = width(&pieces);
            if tabs_end + GAP + cells + GAP <= calls_x {
                hits.notification_chip = put(buffer, area, calls_x - GAP - cells, &pieces);
            } else {
                let end = free_from + plan.gap + cells;
                let level = (plan.level..=DIGITS.max(plan.level))
                    .find(|&level| end + 1 + widths.status[level] <= area.right());
                if let Some(level) = level {
                    plan.level = level;
                    hits.notification_chip = put(buffer, area, free_from + plan.gap, &pieces);
                    free_from = hits.notification_chip.right();
                }
            }
        }
    }

    // The status entries, as much of them as there is room for.
    if let Some(pieces) = (plan.level..LEVELS)
        .map(|level| entries.pieces(level, &paint))
        .find(|pieces| free_from + 1 + width(pieces) <= area.right())
    {
        hits.status_entries = put(buffer, area, area.right() - width(&pieces), &pieces);
    }

    if let Some(index) = state.tab_drag_insert_index {
        let tabs = tabs.iter().map(|tab| tab.tab).collect::<Vec<_>>();
        if let Some(x) = render::tab_drop_indicator_x(hits, &tabs, index) {
            let x = x.min(area.right().saturating_sub(1));
            put(buffer, area, x, &[piece("│", palette.accent, bar)]);
        }
    }
}
