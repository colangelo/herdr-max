//! The colour and the icon of a superspace (fork issue 645). They come from its table
//! in the configuration, or from the picker that spaces have. A superspace is of this
//! client only, so no server hears of it.

use std::collections::BTreeMap;

use super::super::space_appearance::{AppearanceOwner, ClientSpaceAppearanceOverlay};
use super::panes::Choice;
use super::*;
use crate::workspace::appearance::{color_rgb, validate_glyph, SpaceAppearance};
use ratatui::style::Color;

/// What the person chose, by the name of the superspace.
pub(in crate::client::shell) type Looks = BTreeMap<String, SpaceAppearance>;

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
pub(super) struct ChosenLooks {
    looks: Looks,
    /// The last choice, until the file has it. `None` takes the choice back.
    unsaved: Option<(String, Option<SpaceAppearance>)>,
}

impl ChosenLooks {
    pub(super) fn restore(looks: Looks) -> Self {
        Self {
            looks,
            unsaved: None,
        }
    }

    fn choose(&mut self, name: String, look: Option<SpaceAppearance>) {
        apply(&mut self.looks, &name, look.clone());
        self.unsaved = Some((name, look));
    }

    /// What the file gets. `stored` is what it has now: another window can have
    /// chosen something since this one read it.
    pub(super) fn save_over(&mut self, stored: Option<Looks>) -> Looks {
        let unsaved = self.unsaved.take();
        if let Some(stored) = stored {
            self.looks = stored;
            if let Some((name, look)) = unsaved {
                apply(&mut self.looks, &name, look);
            }
        }
        self.looks.clone()
    }
}

fn apply(looks: &mut Looks, name: &str, look: Option<SpaceAppearance>) {
    match look {
        Some(look) => looks.insert(name.to_owned(), look),
        None => looks.remove(name),
    };
}

impl Superspaces {
    /// The choice of the person, or else what the configuration says.
    pub(super) fn appearance(&self, name: &str) -> &SpaceAppearance {
        let chosen = self.looks.looks.get(name);
        chosen.unwrap_or_else(|| self.written_look(name))
    }

    fn written_look(&self, name: &str) -> &SpaceAppearance {
        let mut list = self.list.iter();
        let known = list.find(|known| known.name == name);
        known.map_or(&PLAIN, |known| &known.look)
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
        self.overlay = Some(ClientShellOverlay::ContextMenu(ClientContextMenuOverlay {
            target: ClientContextMenuTarget::Superspace(choice),
            x,
            y,
            highlighted: 0,
        }));
    }

    pub(in crate::client::shell) fn open_superspace_appearance(&mut self, choice: Choice) {
        let name = choice.as_deref().unwrap_or(ALL_SUPERSPACE).to_owned();
        let look = self.config.superspaces.appearance(&name).clone();
        self.overlay = Some(ClientShellOverlay::SpaceAppearance(
            ClientSpaceAppearanceOverlay::new(
                AppearanceOwner::Superspace(choice),
                name,
                crate::api::schema::AgentStatus::Unknown,
                look,
            ),
        ));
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
