//! The colour and the icon of a superspace (fork issue 645). They come from its table
//! in the configuration, or from the picker that spaces have. A superspace is of this
//! client only, so no server hears of it.
//!
//! The same menu says whether the rows of a superspace go without the name of its
//! machine (fork issue 658).

use std::collections::BTreeMap;

use super::super::space_appearance::{AppearanceOwner, ClientSpaceAppearanceOverlay};
use super::panes::Choice;
use super::*;
use crate::workspace::appearance::{color_rgb, validate_glyph, SpaceAppearance};
use ratatui::style::Color;

/// What the person chose, by the name of the superspace.
pub(in crate::client::shell) type Looks = BTreeMap<String, SpaceAppearance>;
/// Whether the person hid the name of the machine in a superspace, or shows it.
pub(in crate::client::shell) type HiddenMachines = BTreeMap<String, bool>;

static PLAIN: SpaceAppearance = SpaceAppearance {
    glyph: None,
    color: None,
};

/// What a line draws of it.
#[derive(Clone, Copy)]
pub(super) struct Look<'a> {
    pub(super) icon: Option<&'a str>,
    pub(super) color: Color,
}

impl<'a> Look<'a> {
    /// What this version cannot draw is as if it were not there: the file can be of a
    /// newer one.
    pub(super) fn of(appearance: &'a SpaceAppearance, palette: &Palette) -> Self {
        let color = appearance.color.as_deref().and_then(color_rgb);
        Self {
            icon: icon(appearance),
            // A colour of their own: these lines are no spaces.
            color: color.map_or(palette.red, |(red, green, blue)| {
                Color::Rgb(red, green, blue)
            }),
        }
    }

    /// The cells of the icon and the space after it.
    pub(super) fn icon_cells(&self) -> u16 {
        cells(self.icon)
    }
}

fn icon(appearance: &SpaceAppearance) -> Option<&str> {
    let icon = appearance.glyph.as_deref().map(str::trim);
    icon.filter(|icon| validate_glyph(icon).is_ok())
}

fn cells(icon: Option<&str>) -> u16 {
    icon.map_or(0, |icon| super::super::render::display_width(icon) + 1)
}

/// The choices of one window, on top of what its file has.
#[derive(Clone, Debug, Default)]
pub(super) struct Chosen<T> {
    choices: BTreeMap<String, T>,
    /// The last choices, until the file has them. `None` takes a choice back.
    unsaved: Vec<(String, Option<T>)>,
}

impl<T: Clone> Chosen<T> {
    pub(super) fn restore(choices: BTreeMap<String, T>) -> Self {
        Self {
            choices,
            unsaved: Vec::new(),
        }
    }

    fn choose(&mut self, name: String, choice: Option<T>) {
        apply(&mut self.choices, &name, choice.clone());
        self.unsaved.push((name, choice));
    }

    /// A choice goes along with a new name.
    pub(super) fn rename(&mut self, old: &str, new: &str) {
        let choice = self.choices.get(old).cloned();
        self.choose(old.to_owned(), None);
        self.choose(new.to_owned(), choice);
    }

    pub(super) fn forget(&mut self, name: &str) {
        self.choose(name.to_owned(), None);
    }

    /// What the file gets. `stored` is what it has now: another window can have
    /// chosen something since this one read it.
    pub(super) fn save_over(&mut self, stored: Option<BTreeMap<String, T>>) -> BTreeMap<String, T> {
        let unsaved = std::mem::take(&mut self.unsaved);
        if let Some(stored) = stored {
            self.choices = stored;
            for (name, choice) in unsaved {
                apply(&mut self.choices, &name, choice);
            }
        }
        self.choices.clone()
    }
}

fn apply<T>(choices: &mut BTreeMap<String, T>, name: &str, choice: Option<T>) {
    match choice {
        Some(choice) => choices.insert(name.to_owned(), choice),
        None => choices.remove(name),
    };
}

impl Superspaces {
    /// The choice of the person, or else what the configuration says.
    pub(super) fn appearance(&self, name: &str) -> &SpaceAppearance {
        let chosen = self.looks.choices.get(name);
        chosen.unwrap_or_else(|| self.written_look(name))
    }

    fn written_look(&self, name: &str) -> &SpaceAppearance {
        self.known(name).map_or(&PLAIN, |known| &known.look)
    }

    fn known(&self, name: &str) -> Option<&Superspace> {
        self.list.iter().find(|known| known.name == name)
    }

    /// Whether the rows of a superspace go without the name of its machine. `None`
    /// for `all`, and for one that is gone.
    fn hides_machine(&self, name: &str) -> Option<bool> {
        let written = self.known(name)?.hide_machine;
        Some(*self.hidden_machines.choices.get(name).unwrap_or(&written))
    }

    /// The place of the machine whose name the rows of the superspace at `place` go
    /// without: the only one it has something of. With a second one the names are
    /// back, and a pinned space of another machine always has its name.
    pub(in crate::client::shell) fn nameless_machine(
        &self,
        place: Option<usize>,
        machines: &[ClientShellEndpoint],
    ) -> Option<usize> {
        if self.hides_machine(self.name(Some(place?))) != Some(true) {
            return None;
        }
        let machines = machines.iter().enumerate();
        let mut held = machines.filter(|(_, machine)| {
            let rows = [machine.held(place), machine.held_stopped(place)];
            machine.status != ClientEndpointStatus::Disabled
                && rows.iter().flatten().any(|held| held.some())
        });
        let (only, _) = held.next()?;
        held.next().is_none().then_some(only)
    }

    pub(super) fn look(&self, place: Option<usize>, palette: &Palette) -> Look<'_> {
        Look::of(self.appearance(self.name(place)), palette)
    }

    /// The most cells that an icon and the space after it take. None without icons.
    pub(super) fn icon_cells(&self) -> u16 {
        let looks = self.places().map(|place| self.appearance(self.name(place)));
        looks.map(|look| cells(icon(look))).max().unwrap_or(0)
    }
}

impl ClientShellState {
    /// The superspace whose line in the header is at `point`. A folded header is the
    /// line of the chosen one.
    pub(in crate::client::shell) fn superspace_at(&self, point: (u16, u16)) -> Option<Choice> {
        let superspaces = &self.config.superspaces;
        let hits = &self.hits.superspaces;
        let mut lines = hits.lines.iter();
        if let Some((_, place)) = lines.find(|(rect, _)| contains(*rect, point)) {
            return Some(superspaces.choice_at(*place));
        }
        let folded = hits.lines.is_empty() && contains(hits.fold, point);
        folded.then(|| superspaces.choice_at(superspaces.chosen()))
    }

    pub(in crate::client::shell) fn open_superspace_context_menu(
        &mut self,
        choice: Choice,
        (x, y): (u16, u16),
    ) {
        let name = choice.as_deref();
        let superspaces = &self.config.superspaces;
        let hides_machine = name.and_then(|name| superspaces.hides_machine(name));
        let is_group = name.is_some_and(|name| superspaces.is_group(name));
        self.overlay = Some(ClientShellOverlay::ContextMenu(ClientContextMenuOverlay {
            target: ClientContextMenuTarget::Superspace {
                choice,
                hides_machine,
                is_group,
            },
            x,
            y,
            highlighted: 0,
        }));
    }

    pub(in crate::client::shell) fn open_superspace_appearance(&mut self, choice: Choice) {
        let superspaces = &self.config.superspaces;
        let name = choice.as_deref().unwrap_or(ALL_SUPERSPACE);
        let look = superspaces.appearance(name).clone();
        let title = superspaces
            .place_of(&choice)
            .map(|place| superspaces.title(place));
        let title = title.unwrap_or(name.into()).into_owned();
        self.overlay = Some(ClientShellOverlay::SpaceAppearance(
            ClientSpaceAppearanceOverlay::new(
                AppearanceOwner::Superspace(choice),
                title,
                crate::api::schema::AgentStatus::Unknown,
                look,
            ),
        ));
    }

    /// Hides the name of the machine in the rows of a superspace, or shows it again.
    pub(in crate::client::shell) fn toggle_superspace_machine(
        &mut self,
        choice: Choice,
        outcome: &mut ClientShellInput,
    ) {
        let superspaces = &mut self.config.superspaces;
        let Some(name) = choice else { return };
        let Some(hides) = superspaces.hides_machine(&name) else {
            return;
        };
        let written = superspaces.known(&name).map(|known| known.hide_machine);
        // The same as the configuration is no choice, as with the look.
        let hides = Some(!hides).filter(|hides| Some(*hides) != written);
        superspaces.hidden_machines.choose(name, hides);
        self.persist_chrome_preferences(outcome);
        outcome.repaint = true;
    }

    /// Takes what the picker has, or with `None` goes back to the configuration.
    pub(in crate::client::shell) fn set_superspace_look(
        &mut self,
        choice: Choice,
        look: Option<SpaceAppearance>,
        outcome: &mut ClientShellInput,
    ) {
        let name = choice.unwrap_or_else(|| ALL_SUPERSPACE.to_owned());
        let superspaces = &mut self.config.superspaces;
        // The same as the configuration is no choice: it follows the next change there.
        let look = look.filter(|look| look != superspaces.written_look(&name));
        superspaces.looks.choose(name, look);
        self.persist_chrome_preferences(outcome);
        outcome.repaint = true;
    }
}
