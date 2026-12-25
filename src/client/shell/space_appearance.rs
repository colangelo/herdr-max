//! The space icon and colour picker (fork issue 528).
//!
//! It opens from the space menu's **Icon & colour...** or the
//! `workspace_appearance` key. It holds a draft glyph and colour, which only
//! the preview row shows, until apply sends `workspace.set_appearance` to
//! the server that owns the space. Nothing changes locally: the next snapshot
//! shows the result.

use super::*;
use crate::workspace::appearance::{validate_glyph, PALETTE};
use crossterm::event::{KeyCode, KeyModifiers};

/// The curated Nerd Font glyphs, each with the name the filter matches.
/// Every class name and codepoint was checked against Nerd Fonts 3.5.1
/// `glyphnames.json`; `unicode-width` gives each one cell.
pub(super) const GLYPHS: &[(&str, &str)] = &[
    ("terminal", "\u{f489}"),  // nf-oct-terminal
    ("code", "\u{f0169}"),     // nf-md-code_braces
    ("wrench", "\u{f0ad}"),    // nf-fa-wrench
    ("hammer", "\u{f08ea}"),   // nf-md-hammer
    ("gear", "\u{f013}"),      // nf-fa-gear
    ("bug", "\u{f188}"),       // nf-fa-bug
    ("rocket", "\u{f14de}"),   // nf-md-rocket_launch
    ("flask", "\u{f0093}"),    // nf-md-flask
    ("book", "\u{f02d}"),      // nf-fa-book
    ("notebook", "\u{f082e}"), // nf-md-notebook
    ("pencil", "\u{f040}"),    // nf-fa-pencil
    ("palette", "\u{f03d8}"),  // nf-md-palette
    ("camera", "\u{f030}"),    // nf-fa-camera
    ("music", "\u{f001}"),     // nf-fa-music
    ("film", "\u{f0230}"),     // nf-md-filmstrip
    ("globe", "\u{f0ac}"),     // nf-fa-globe
    ("planet", "\u{f0018}"),   // nf-md-orbit
    ("cloud", "\u{f0c2}"),     // nf-fa-cloud
    ("server", "\u{f048b}"),   // nf-md-server
    ("database", "\u{f1c0}"),  // nf-fa-database
    ("lock", "\u{f023}"),      // nf-fa-lock
    ("key", "\u{f084}"),       // nf-fa-key
    ("shield", "\u{f0498}"),   // nf-md-shield
    ("home", "\u{f015}"),      // nf-fa-home
    ("briefcase", "\u{f0b1}"), // nf-fa-briefcase
    ("chart", "\u{f012a}"),    // nf-md-chart_line
    ("calendar", "\u{f073}"),  // nf-fa-calendar
    ("mail", "\u{f01ee}"),     // nf-md-email
    ("chat", "\u{f0b79}"),     // nf-md-chat
    ("heart", "\u{f004}"),     // nf-fa-heart
    ("star", "\u{f005}"),      // nf-fa-star
    ("bolt", "\u{f140b}"),     // nf-md-lightning_bolt
    ("fire", "\u{f0238}"),     // nf-md-fire
    ("leaf", "\u{f032a}"),     // nf-md-leaf
    ("lotus", "\u{f024a}"),    // nf-md-flower
    ("tree", "\u{f0405}"),     // nf-md-pine_tree
    ("coffee", "\u{f0f4}"),    // nf-fa-coffee
    ("jar", "\u{f112e}"),      // nf-md-bottle_tonic (there is no md-jar)
    ("package", "\u{f487}"),   // nf-oct-package
    ("cube", "\u{f1b2}"),      // nf-fa-cube
    ("puzzle", "\u{f0431}"),   // nf-md-puzzle
    ("robot", "\u{f06a9}"),    // nf-md-robot
    ("brain", "\u{f09d1}"),    // nf-md-brain
    ("eye", "\u{f06e}"),       // nf-fa-eye
    ("flag", "\u{f024}"),      // nf-fa-flag
    ("branch", "\u{f418}"),    // nf-oct-git_branch
    ("docker", "\u{f0868}"),   // nf-md-docker
    ("rust", "\u{e7a8}"),      // nf-dev-rust
];

/// Glyph cells per grid row.
pub(super) const GRID_COLUMNS: usize = 8;
/// Columns of one glyph cell.
pub(super) const CELL_WIDTH: u16 = 4;
/// Columns of one colour swatch (`● `); `none` takes [`NONE_WIDTH`].
pub(super) const SWATCH_WIDTH: u16 = 2;
pub(super) const NONE_WIDTH: u16 = 5;
/// The smallest popup that holds every row and the whole grid.
pub(super) const MIN_SIZE: (u16, u16) = (44, 18);
const FILTER_MAX_CHARS: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AppearanceFocus {
    Colors,
    Glyphs,
}

/// One cell of the glyph grid: a curated glyph, or the filter text itself
/// when it is one valid glyph (`custom`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct GlyphCell {
    pub(super) name: String,
    pub(super) glyph: String,
}

#[derive(Debug)]
pub(super) struct ClientSpaceAppearanceOverlay {
    /// The server that owns the space; apply goes there only.
    pub(super) endpoint_id: ClientEndpointId,
    pub(super) workspace_id: String,
    /// The space's name and state, read when the picker opened.
    pub(super) label: String,
    pub(super) status: crate::api::schema::AgentStatus,
    pub(super) glyph: Option<String>,
    pub(super) color: Option<String>,
    pub(super) filter: TextEditor,
    pub(super) focus: AppearanceFocus,
    /// The swatch under the colour cursor: 0 is `none`, then the palette in
    /// order. `None` while the cursor is on no swatch, as when the stored
    /// colour is a hex value outside the palette: picking then keeps it.
    pub(super) swatch: Option<usize>,
    /// The grid cell under the icon cursor, an index into [`Self::cells`].
    /// `None` while the cursor is on no cell, as when the stored glyph is not
    /// in the grid or there is none: picking then keeps the glyph as it is.
    pub(super) cell: Option<usize>,
}

impl ClientSpaceAppearanceOverlay {
    pub(super) fn new(
        endpoint_id: ClientEndpointId,
        workspace: &ClientShellWorkspace,
        appearance: Option<&crate::protocol::ClientWorkspaceAppearance>,
    ) -> Self {
        let glyph = appearance.and_then(|appearance| appearance.glyph.clone());
        let color = appearance.and_then(|appearance| appearance.color.clone());
        let swatch = match color.as_deref() {
            None => Some(0),
            Some(color) => palette_swatch(color),
        };
        let mut overlay = Self {
            endpoint_id,
            workspace_id: workspace.workspace_id.clone(),
            label: workspace.label.clone(),
            status: workspace.agent_status,
            glyph,
            color,
            filter: TextEditor::new("", false),
            focus: AppearanceFocus::Glyphs,
            swatch,
            cell: None,
        };
        overlay.cell = overlay
            .cells()
            .iter()
            .position(|cell| Some(&cell.glyph) == overlay.glyph.as_ref());
        overlay
    }

    /// The swatch the draft colour draws as: `Some(0)` for none, `None` for
    /// a colour outside the palette.
    pub(super) fn swatch_of_draft(&self) -> Option<usize> {
        match self.color.as_deref() {
            None => Some(0),
            Some(color) => palette_swatch(color),
        }
    }

    pub(super) fn filter_text(&self) -> &str {
        self.filter.as_str().trim()
    }

    /// The grid: the filter as a `custom` glyph when it is one, then the
    /// curated glyphs whose name contains the filter, ignoring case.
    pub(super) fn cells(&self) -> Vec<GlyphCell> {
        let filter = self.filter_text();
        let lower = filter.to_lowercase();
        let custom = (!filter.is_empty() && validate_glyph(filter).is_ok()).then(|| GlyphCell {
            name: "custom".into(),
            glyph: filter.to_owned(),
        });
        custom
            .into_iter()
            .chain(
                GLYPHS
                    .iter()
                    .filter(|(name, _)| name.contains(&lower))
                    .map(|(name, glyph)| GlyphCell {
                        name: (*name).into(),
                        glyph: (*glyph).into(),
                    }),
            )
            .collect()
    }

    /// Typing narrows the grid and puts the cursor on its first cell: the
    /// person chose that cell by typing its name.
    fn after_filter_change(&mut self) {
        self.cell = (!self.cells().is_empty()).then_some(0);
        self.focus = AppearanceFocus::Glyphs;
    }

    /// Pick a swatch into the draft. A swatch of the colour the draft
    /// already draws keeps the draft's own text (`#cba6f7` stays as typed).
    pub(super) fn pick_swatch(&mut self, swatch: usize) {
        let swatch = swatch.min(PALETTE.len());
        self.swatch = Some(swatch);
        if self.swatch_of_draft() == Some(swatch) {
            return;
        }
        self.color = swatch
            .checked_sub(1)
            .and_then(|index| PALETTE.get(index))
            .map(|(name, _)| (*name).to_owned());
    }

    pub(super) fn pick_cell(&mut self, cell: usize) {
        if let Some(picked) = self.cells().get(cell) {
            self.cell = Some(cell);
            self.glyph = Some(picked.glyph.clone());
            self.focus = AppearanceFocus::Glyphs;
        }
    }

    /// Pick the item under the cursor into the draft; with the cursor on no
    /// item, the draft stays as it is.
    fn pick_cursor(&mut self) {
        match self.focus {
            AppearanceFocus::Colors => {
                if let Some(swatch) = self.swatch {
                    self.pick_swatch(swatch);
                }
            }
            AppearanceFocus::Glyphs => {
                if let Some(cell) = self.cell {
                    self.pick_cell(cell);
                }
            }
        }
    }

    fn move_cursor(&mut self, dx: isize, dy: isize) {
        match self.focus {
            AppearanceFocus::Colors => {
                // From no swatch, the first move lands on `none`.
                self.swatch = Some(match self.swatch {
                    Some(swatch) => step(swatch, dx, PALETTE.len() + 1),
                    None => 0,
                });
            }
            AppearanceFocus::Glyphs => {
                let count = self.cells().len();
                if count == 0 {
                    return;
                }
                let Some(cell) = self.cell else {
                    // From no cell, the first move lands on the first one.
                    if dy < 0 {
                        self.focus = AppearanceFocus::Colors;
                    } else {
                        self.cell = Some(0);
                    }
                    return;
                };
                let moved = cell as isize + dx + dy * GRID_COLUMNS as isize;
                if dy < 0 && moved < 0 {
                    self.focus = AppearanceFocus::Colors;
                    return;
                }
                self.cell = Some(moved.clamp(0, count as isize - 1) as usize);
            }
        }
        if dy > 0 && self.focus == AppearanceFocus::Colors {
            self.focus = AppearanceFocus::Glyphs;
        }
    }

    /// The request apply sends: both parts explicit, `""` for an unset one.
    pub(super) fn apply_method(&self) -> crate::api::schema::Method {
        crate::api::schema::Method::WorkspaceSetAppearance(
            crate::api::schema::WorkspaceSetAppearanceParams {
                workspace_id: self.workspace_id.clone(),
                glyph: Some(self.glyph.clone().unwrap_or_default()),
                color: Some(self.color.clone().unwrap_or_default()),
                clear: false,
            },
        )
    }

    pub(super) fn clear_method(&self) -> crate::api::schema::Method {
        crate::api::schema::Method::WorkspaceSetAppearance(
            crate::api::schema::WorkspaceSetAppearanceParams {
                workspace_id: self.workspace_id.clone(),
                glyph: None,
                color: None,
                clear: true,
            },
        )
    }
}

fn step(value: usize, delta: isize, count: usize) -> usize {
    (value as isize + delta).clamp(0, count.saturating_sub(1) as isize) as usize
}

/// The swatch of a colour that is a palette value (by name, alias or the
/// same hex), from 1; `None` for any other colour.
fn palette_swatch(color: &str) -> Option<usize> {
    let rgb = crate::workspace::appearance::color_rgb(color)?;
    PALETTE
        .iter()
        .position(|(_, known)| *known == rgb)
        .map(|index| index + 1)
}

impl ClientShellState {
    /// Open the picker for `workspace_id` of the active endpoint, when that
    /// server advertises `workspace.set_appearance`.
    pub(super) fn open_space_appearance(&mut self, workspace_id: &str) {
        if !self.endpoint_advertises_additive_method("workspace.set_appearance") {
            return;
        }
        let Some(snapshot) = self.snapshot.as_deref() else {
            return;
        };
        let Some(workspace) = snapshot
            .workspaces
            .iter()
            .find(|workspace| workspace.workspace_id == workspace_id)
        else {
            return;
        };
        let appearance = snapshot
            .resource_facts
            .as_ref()
            .and_then(|facts| facts.workspace_appearance.as_ref())
            .and_then(|appearance| appearance.get(workspace_id));
        self.overlay = Some(ClientShellOverlay::SpaceAppearance(
            ClientSpaceAppearanceOverlay::new(
                self.active_endpoint_id.clone(),
                workspace,
                appearance,
            ),
        ));
    }

    /// Send `method` to the space's own server and close the picker. When
    /// another endpoint became active meanwhile, nothing is sent.
    fn finish_space_appearance(&mut self, clear: bool, outcome: &mut ClientShellInput) {
        let Some(ClientShellOverlay::SpaceAppearance(picker)) = self.overlay.take() else {
            return;
        };
        if picker.endpoint_id == self.active_endpoint_id {
            let method = if clear {
                picker.clear_method()
            } else {
                picker.apply_method()
            };
            self.push_endpoint_method(method, outcome);
        }
        outcome.repaint = true;
    }

    pub(super) fn apply_space_appearance(&mut self, outcome: &mut ClientShellInput) {
        self.finish_space_appearance(false, outcome);
    }

    pub(super) fn clear_space_appearance(&mut self, outcome: &mut ClientShellInput) {
        self.finish_space_appearance(true, outcome);
    }

    pub(super) fn insert_space_appearance_text(&mut self, text: &str) -> bool {
        let Some(ClientShellOverlay::SpaceAppearance(picker)) = self.overlay.as_mut() else {
            return false;
        };
        if picker.filter.as_str().chars().count() < FILTER_MAX_CHARS && picker.filter.insert(text) {
            picker.after_filter_change();
        }
        true
    }

    pub(super) fn route_space_appearance_key(
        &mut self,
        key: &crate::input::TerminalKey,
        outcome: &mut ClientShellInput,
    ) {
        let Some(ClientShellOverlay::SpaceAppearance(picker)) = self.overlay.as_mut() else {
            return;
        };
        outcome.repaint = true;
        let plain = key.modifiers.difference(KeyModifiers::SHIFT).is_empty();
        match key.code {
            KeyCode::Esc => {
                self.overlay = None;
            }
            KeyCode::Enter => {
                picker.pick_cursor();
                self.apply_space_appearance(outcome);
            }
            KeyCode::Delete => self.clear_space_appearance(outcome),
            KeyCode::Tab | KeyCode::BackTab => {
                picker.focus = match picker.focus {
                    AppearanceFocus::Colors => AppearanceFocus::Glyphs,
                    AppearanceFocus::Glyphs => AppearanceFocus::Colors,
                };
            }
            KeyCode::Left => picker.move_cursor(-1, 0),
            KeyCode::Right => picker.move_cursor(1, 0),
            KeyCode::Up => picker.move_cursor(0, -1),
            KeyCode::Down => picker.move_cursor(0, 1),
            KeyCode::Char(' ') if plain => picker.pick_cursor(),
            _ => {
                if picker.filter.handle_key(key).is_some() {
                    picker.after_filter_change();
                }
            }
        }
    }

    /// A left click inside the picker: a swatch, a glyph cell or a button.
    /// Anything else closes it, as for any other modal.
    pub(super) fn click_space_appearance(
        &mut self,
        point: (u16, u16),
        outcome: &mut ClientShellInput,
    ) {
        outcome.repaint = true;
        let swatch = self
            .hits
            .appearance_swatches
            .iter()
            .find(|(rect, _)| super::contains(*rect, point))
            .map(|(_, index)| *index);
        let cell = self
            .hits
            .appearance_glyphs
            .iter()
            .find(|(rect, _)| super::contains(*rect, point))
            .map(|(_, index)| *index);
        if super::contains(self.hits.overlay_primary, point) {
            self.apply_space_appearance(outcome);
        } else if super::contains(self.hits.overlay_clear, point) {
            self.clear_space_appearance(outcome);
        } else if super::contains(self.hits.overlay_cancel, point) {
            self.overlay = None;
        } else if let Some(ClientShellOverlay::SpaceAppearance(picker)) = self.overlay.as_mut() {
            if let Some(swatch) = swatch {
                picker.pick_swatch(swatch);
            } else if let Some(cell) = cell {
                picker.pick_cell(cell);
            } else if !super::contains(self.hits.appearance_popup, point) {
                self.overlay = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_curated_glyph_is_valid_and_named_once() {
        assert_eq!(GLYPHS.len(), 48);
        let mut names = std::collections::HashSet::new();
        let mut glyphs = std::collections::HashSet::new();
        for (name, glyph) in GLYPHS {
            assert!(validate_glyph(glyph).is_ok(), "{name}");
            assert_eq!(
                unicode_width::UnicodeWidthStr::width(*glyph),
                1,
                "{name} is one cell"
            );
            assert!(names.insert(*name), "{name} is listed twice");
            assert!(glyphs.insert(*glyph), "{name}'s glyph is listed twice");
        }
    }
}
