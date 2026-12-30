use super::*;
use crate::client::shell::state_presentation::StatePresentation;

mod add_machine_overlay;
mod group_overlay;
mod settings_overlay;
mod worktree_overlays;

#[derive(Default)]
pub(crate) struct OverlayRender {
    pub(crate) area: Rect,
    pub(crate) menu_rows: Vec<(Rect, usize)>,
    pub(crate) primary: Rect,
    pub(crate) clear: Rect,
    pub(crate) cancel: Rect,
    /// The space icon picker's popup, swatches (0 is `none`) and glyph
    /// cells (an index into its grid) (fork issue 528).
    pub(crate) appearance_popup: Rect,
    /// Its "to repo" button (fork issue 562).
    pub(crate) appearance_save: Rect,
    pub(crate) appearance_swatches: Vec<(Rect, usize)>,
    pub(crate) appearance_glyphs: Vec<(Rect, usize)>,
    pub(crate) appearance_grid: super::super::space_appearance::AppearanceGridView,
    pub(crate) navigator_popup: Rect,
    pub(crate) navigator_search: Rect,
    pub(crate) navigator_rows: Vec<(Rect, ClientNavigatorTarget)>,
    pub(crate) navigator_scrollbar: Rect,
    pub(crate) navigator_scroll_metrics: Option<crate::pane::ScrollMetrics>,
    pub(crate) worktree_search: Rect,
    pub(crate) worktree_rows: Vec<(Rect, usize)>,
    pub(crate) add_machine: super::super::add_machine::AddMachineHits,
    pub(crate) group_form: super::super::superspaces::group::GroupFormHits,
    pub(crate) help_popup: Rect,
    pub(crate) help_scrollbar: Rect,
    pub(crate) help_scroll_metrics: Option<crate::pane::ScrollMetrics>,
    pub(crate) help_max_scroll: usize,
    pub(crate) settings_popup: Rect,
    pub(crate) settings_tabs: Vec<(Rect, ClientSettingsSection)>,
    pub(crate) settings_choices: Vec<(Rect, usize)>,
    pub(crate) product_announcement_scrollbar: Rect,
    pub(crate) product_announcement_scroll_metrics: Option<crate::pane::ScrollMetrics>,
    pub(crate) product_announcement_max_scroll: usize,
    pub(crate) release_notes_scrollbar: Rect,
    pub(crate) release_notes_scroll_metrics: Option<crate::pane::ScrollMetrics>,
    pub(crate) release_notes_max_scroll: usize,
    pub(crate) cursor: Option<crate::protocol::CursorState>,
}

pub(crate) fn render_client_overlay(
    b: &mut Buffer,
    o: &ClientShellOverlay,
    s: &ClientShellSnapshot,
    endpoints: &[ClientShellEndpoint],
    active_endpoint_id: &ClientEndpointId,
    k: &LiveKeybindConfig,
    p: &Palette,
    config: &ClientShellConfig,
    pane_area: Rect,
) -> Option<OverlayRender> {
    // The fork centres the close confirmation on the pane area and dims only
    // that, so the sidebar stays lit; everything else uses the whole screen.
    let confirm_area = {
        let area = pane_area.intersection(b.area);
        if popup(area, CONFIRM_CLOSE_SIZE.0, CONFIRM_CLOSE_SIZE.1).is_some() {
            area
        } else {
            b.area
        }
    };
    if !matches!(
        o,
        ClientShellOverlay::Navigator(_)
            | ClientShellOverlay::ContextMenu(_)
            | ClientShellOverlay::GlobalMenu(_)
    ) {
        let dim = if matches!(o, ClientShellOverlay::ConfirmClose(_)) {
            confirm_area
        } else {
            b.area
        };
        for y in dim.y..dim.bottom() {
            for x in dim.x..dim.right() {
                let c = &mut b[(x, y)];
                c.set_style(c.style().add_modifier(Modifier::DIM));
            }
        }
    }
    match o {
        ClientShellOverlay::Onboarding => render_onboarding_overlay(b, k, p),
        ClientShellOverlay::ProductAnnouncement(v) => render_product_announcement_overlay(b, v, p),
        ClientShellOverlay::ReleaseNotes(v) => {
            render_release_notes_overlay(b, v, &s.update_install_command, p)
        }
        ClientShellOverlay::Rename(v) => render_rename_overlay(b, v, p),
        ClientShellOverlay::ConfirmClose(v) => render_confirm_close_overlay(b, v, confirm_area, p),
        ClientShellOverlay::Help(v) => render_help_overlay(b, v, k, p),
        ClientShellOverlay::Navigator(v) => {
            render_navigator_overlay(b, v, endpoints, active_endpoint_id, p, config)
        }
        ClientShellOverlay::Settings(v) => settings_overlay::render_settings_overlay(
            b,
            v,
            s.integration_updates_available,
            config,
            p,
        ),
        ClientShellOverlay::WorktreeCreate(v) => {
            worktree_overlays::render_worktree_create_overlay(b, v, p)
        }
        ClientShellOverlay::WorktreeOpen(v) => {
            worktree_overlays::render_worktree_open_overlay(b, v, p)
        }
        ClientShellOverlay::WorktreeRemove(v) => {
            worktree_overlays::render_worktree_remove_overlay(b, v, p)
        }
        ClientShellOverlay::AddMachine(v) => add_machine_overlay::render(b, v, p),
        ClientShellOverlay::Group(v) => group_overlay::render(b, v, p),
        ClientShellOverlay::SpaceAppearance(v) => render_space_appearance_overlay(b, v, config, p),
        // Drawn by their own branches in composition: they need the pane
        // geometry this function does not have.
        ClientShellOverlay::ContextMenu(_)
        | ClientShellOverlay::GlobalMenu(_)
        | ClientShellOverlay::NotificationCenter(_)
        | ClientShellOverlay::TodoPanel(_)
        | ClientShellOverlay::TodoEdit(_)
        | ClientShellOverlay::TodoBoard(_)
        | ClientShellOverlay::MovePicker(_)
        | ClientShellOverlay::WorkPanel(_)
        | ClientShellOverlay::Palette(_)
        | ClientShellOverlay::SidebarSearch(_)
        | ClientShellOverlay::SuperspacePicker(_) => None,
    }
}

pub(crate) fn render_global_menu(
    buffer: &mut Buffer,
    launcher: Rect,
    menu: &ClientGlobalMenuOverlay,
    snapshot: &ClientShellSnapshot,
    config: &ClientShellConfig,
) -> Option<OverlayRender> {
    let palette = &config.palette;
    let items = super::super::global_menu::global_menu_items(snapshot, config);
    let screen = buffer.area;
    let width = items
        .iter()
        .map(|(label, action)| {
            display_width(label)
                + u16::from(super::super::global_menu::global_menu_item_has_badge(
                    snapshot, *action,
                )) * 2
        })
        .max()
        .unwrap_or(8)
        .saturating_add(4)
        .min(screen.width.max(1));
    let height = (items.len() as u16)
        .saturating_add(2)
        .min(screen.height.max(1));
    let x = launcher
        .right()
        .saturating_sub(width)
        .min(screen.right().saturating_sub(width));
    let y = launcher.y.saturating_sub(height).max(screen.y);
    let rect = Rect::new(x, y, width, height);
    let inner = panel(buffer, rect, palette.accent, palette.panel_bg)?;
    let mut rows = Vec::new();
    for (index, (label, action)) in items.iter().enumerate() {
        let row_y = inner.y.saturating_add(index as u16);
        if row_y >= inner.bottom() {
            break;
        }
        let row = Rect::new(inner.x, row_y, inner.width, 1);
        let highlighted = index == menu.highlighted;
        let style = if highlighted {
            Style::default()
                .fg(palette.accent_foreground())
                .bg(palette.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(palette.text).bg(palette.panel_bg)
        };
        // As the fork draws it: the highlight covers the spans, " label ",
        // and not the rest of the row.
        let has_badge = super::super::global_menu::global_menu_item_has_badge(snapshot, *action);
        let mut x = row.x;
        if has_badge {
            let badge_style = if highlighted {
                style
            } else {
                Style::default()
                    .fg(palette.accent)
                    .bg(palette.panel_bg)
                    .add_modifier(Modifier::BOLD)
            };
            x = put_segment(buffer, x, row.y, row.right(), " ●", badge_style);
        }
        put_segment(buffer, x, row.y, row.right(), &format!(" {label} "), style);
        rows.push((row, index));
    }
    Some(OverlayRender {
        area: rect,
        menu_rows: rows,
        ..OverlayRender::default()
    })
}

pub(crate) fn render_context_menu(
    buffer: &mut Buffer,
    menu: &ClientContextMenuOverlay,
    palette: &Palette,
) -> Option<OverlayRender> {
    let items = menu.items();
    let screen = buffer.area;
    let max_item_width = items
        .iter()
        .map(|item| display_width(&item.label))
        .max()
        .unwrap_or(0);
    let width = max_item_width
        .saturating_add(4)
        .max(14)
        .min(screen.width.max(1));
    let height = (items.len() as u16)
        .saturating_add(2)
        .min(screen.height.max(1));
    let x = menu
        .x
        .min(screen.x.saturating_add(screen.width.saturating_sub(width)));
    let y = menu.y.min(
        screen
            .y
            .saturating_add(screen.height.saturating_sub(height)),
    );
    let rect = Rect::new(x, y, width, height);
    let inner = panel(buffer, rect, palette.accent, palette.panel_bg)?;
    let mut rows = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let row_y = inner.y.saturating_add(index as u16);
        if row_y >= inner.bottom() {
            break;
        }
        let row = Rect::new(inner.x, row_y, inner.width, 1);
        let highlighted = index == menu.highlighted;
        let style = if highlighted {
            Style::default()
                .fg(palette.accent_foreground())
                .bg(palette.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(palette.text).bg(palette.panel_bg)
        };
        buffer.set_style(row, style);
        // The fork's List gives every row a one-column gutter.
        put_text(
            buffer,
            row.x,
            row.y,
            row.width,
            &format!(" {}", item.label),
            style,
        );
        rows.push((row, index));
    }
    Some(OverlayRender {
        area: rect,
        menu_rows: rows,
        ..OverlayRender::default()
    })
}

/// The frame of every overlay, and the room in it.
pub(in crate::client::shell) fn panel(
    b: &mut Buffer,
    a: Rect,
    c: ratatui::style::Color,
    bg: ratatui::style::Color,
) -> Option<Rect> {
    if a.width < 2 || a.height < 2 {
        return None;
    }
    let background = Style::default().bg(bg).remove_modifier(Modifier::DIM);
    let border = Style::default().fg(c).bg(bg).remove_modifier(Modifier::DIM);
    for y in a.y..a.bottom() {
        for x in a.x..a.right() {
            b[(x, y)].set_symbol(" ").set_style(background);
        }
    }
    for x in a.x..a.right() {
        b[(x, a.y)]
            .set_symbol(if x == a.x {
                "┌"
            } else if x + 1 == a.right() {
                "┐"
            } else {
                "─"
            })
            .set_style(border);
        let y = a.bottom() - 1;
        b[(x, y)]
            .set_symbol(if x == a.x {
                "└"
            } else if x + 1 == a.right() {
                "┘"
            } else {
                "─"
            })
            .set_style(border);
    }
    for y in a.y + 1..a.bottom() - 1 {
        b[(a.x, y)].set_symbol("│").set_style(border);
        b[(a.right() - 1, y)].set_symbol("│").set_style(border);
    }
    Some(Rect::new(a.x + 1, a.y + 1, a.width - 2, a.height - 2))
}
fn popup(a: Rect, w: u16, h: u16) -> Option<Rect> {
    popup_with_width_cap(a, w, h, 4)
}

fn popup_with_width_cap(a: Rect, w: u16, h: u16, width_cap: u16) -> Option<Rect> {
    let w = w.min(a.width.saturating_sub(width_cap));
    let h = h.min(a.height.saturating_sub(2));
    if w < 4 || h < 4 {
        return None;
    }
    Some(Rect::new(
        a.x + (a.width - w) / 2,
        a.y + (a.height - h) / 2,
        w,
        h,
    ))
}
fn button(b: &mut Buffer, r: Rect, t: &str, s: Style) {
    b.set_style(r, s);
    let w = display_width(t).min(r.width);
    put_text(b, r.x + (r.width - w) / 2, r.y, w, t, s)
}
/// The fork's modal title: bold text, held one column off the frame on each
/// side so it lines up with the rows under it. Dropped when there is no room.
fn render_modal_header(b: &mut Buffer, area: Rect, title: &str, p: &Palette) {
    let width = area.width.saturating_sub(MODAL_TITLE_INSET * 2);
    if width == 0 || area.height == 0 {
        return;
    }
    put_text(
        b,
        area.x + MODAL_TITLE_INSET,
        area.y,
        width,
        title,
        Style::default()
            .fg(p.text)
            .bg(p.panel_bg)
            .add_modifier(Modifier::BOLD),
    );
}

/// Columns a modal title is held off the frame on each side.
const MODAL_TITLE_INSET: u16 = 1;
/// Columns between two buttons of a row.
const BUTTON_GAP: u16 = 2;

/// A footer key bar (docs/ui-style.md, Footer): ` key label  key label`,
/// each key bold in the accent, each label dim, on `base`.
fn key_bar_line<'a>(
    pairs: &[(&'a str, &'a str)],
    base: Style,
    p: &Palette,
) -> ratatui::text::Line<'a> {
    let key = base.fg(p.accent).add_modifier(Modifier::BOLD);
    let label = base.fg(p.overlay0);
    let mut spans = vec![ratatui::text::Span::styled(" ", base)];
    for (index, (keys, text)) in pairs.iter().enumerate() {
        if index > 0 {
            spans.push(ratatui::text::Span::styled("  ", base));
        }
        spans.push(ratatui::text::Span::styled(*keys, key));
        spans.push(ratatui::text::Span::styled(format!(" {text}"), label));
    }
    ratatui::text::Line::from(spans)
}

/// One button of a modal's action row: its text is ` {hint} {label} `, and
/// the width follows from it. A `fill` makes it the primary button (panel
/// contrast text on that colour); without one it is a secondary button.
#[derive(Clone, Copy)]
struct ModalButton<'a> {
    hint: Option<&'a str>,
    label: &'a str,
    fill: Option<ratatui::style::Color>,
}

impl<'a> ModalButton<'a> {
    fn primary(hint: &'a str, label: &'a str, fill: ratatui::style::Color) -> Self {
        Self {
            hint: Some(hint),
            label,
            fill: Some(fill),
        }
    }

    fn secondary(hint: &'a str, label: &'a str) -> Self {
        Self {
            hint: Some(hint),
            label,
            fill: None,
        }
    }

    fn text(&self) -> String {
        match self.hint {
            Some(hint) => format!(" {hint} {} ", self.label),
            None => format!(" {} ", self.label),
        }
    }
}

/// Draws a row of buttons centred in `area` on its row `row_offset` (clamped
/// to the area), `gap` apart, each as wide as its own text. When the group is
/// wider than the area the last buttons are dropped, never the first. Returns
/// one rect per button, in order; a dropped button's rect is empty.
fn render_button_row(
    b: &mut Buffer,
    area: Rect,
    buttons: &[ModalButton<'_>],
    gap: u16,
    row_offset: u16,
    p: &Palette,
) -> Vec<Rect> {
    let texts: Vec<String> = buttons.iter().map(ModalButton::text).collect();
    let widths: Vec<u16> = texts.iter().map(|text| display_width(text)).collect();
    let group =
        |kept: usize| widths.iter().take(kept).sum::<u16>() + gap * (kept.saturating_sub(1) as u16);
    let mut kept = buttons.len();
    while kept > 1 && group(kept) > area.width {
        kept -= 1;
    }
    let y = area.y + row_offset.min(area.height.saturating_sub(1));
    let mut x = area.x + area.width.saturating_sub(group(kept)) / 2;
    let mut rects = Vec::with_capacity(buttons.len());
    for (index, button_spec) in buttons.iter().enumerate() {
        if index >= kept {
            rects.push(Rect::default());
            continue;
        }
        let rect = Rect::new(x, y, widths[index].min(area.right().saturating_sub(x)), 1);
        x = x.saturating_add(widths[index] + gap);
        let style = match button_spec.fill {
            // Upstream's light-terminal theme: text on the accent takes the
            // theme's accent foreground, any other fill the panel contrast.
            Some(fill) => Style::default()
                .fg(if fill == p.accent {
                    p.accent_foreground()
                } else {
                    p.fill_foreground()
                })
                .bg(fill)
                .add_modifier(Modifier::BOLD),
            None => Style::default()
                .fg(p.text)
                .bg(p.surface0)
                .add_modifier(Modifier::BOLD),
        };
        button(b, rect, &texts[index], style);
        rects.push(rect);
    }
    rects
}

fn render_release_notes_overlay(
    b: &mut Buffer,
    notes: &crate::app::state::ReleaseNotesState,
    install_command: &str,
    p: &Palette,
) -> Option<OverlayRender> {
    let outer = popup(
        b.area,
        crate::ui::RELEASE_NOTES_MODAL_SIZE.0,
        crate::ui::RELEASE_NOTES_MODAL_SIZE.1,
    )?;
    let inner = panel(b, outer, p.accent, p.panel_bg)?;
    if inner.height < 8 || inner.width < 20 {
        return Some(OverlayRender {
            area: outer,
            ..OverlayRender::default()
        });
    }

    let stack = crate::ui::modal_stack_areas(inner, 2, 1, 0, 1);
    let title_area = Rect::new(
        stack.header.x.saturating_add(1),
        stack.header.y,
        stack.header.width.saturating_sub(2),
        1,
    );
    let subtitle_area = Rect::new(
        stack.header.x.saturating_add(1),
        stack.header.y.saturating_add(1),
        stack.header.width.saturating_sub(2),
        1,
    );
    let base = Style::default()
        .bg(p.panel_bg)
        .remove_modifier(Modifier::DIM);
    put_text(
        b,
        title_area.x,
        title_area.y,
        title_area.width,
        &format!("v{}", notes.version),
        base.fg(p.text).add_modifier(Modifier::BOLD),
    );
    put_text(
        b,
        subtitle_area.x,
        subtitle_area.y,
        subtitle_area.width,
        if notes.preview {
            "update ready"
        } else {
            "what's new in this release"
        },
        base.fg(p.overlay1),
    );
    let close = crate::ui::release_notes_close_button_rect(Rect::new(
        stack.header.x,
        stack.header.y,
        stack.header.width,
        1,
    ));
    button(
        b,
        close,
        " esc close ",
        Style::default()
            .fg(p.accent_foreground())
            .bg(p.accent)
            .add_modifier(Modifier::BOLD)
            .remove_modifier(Modifier::DIM),
    );

    let body = stack.content;
    let lines = crate::ui::release_notes_display_lines(notes, install_command, p);
    let metrics = crate::ui::release_notes_scroll_metrics(notes, install_command, body, p);
    let max_scroll = metrics.max_offset_from_bottom;
    let scroll = usize::from(notes.scroll).min(max_scroll);
    let track = crate::ui::release_notes_scrollbar_rect(body, metrics);
    let text_area = track
        .map(|_| Rect::new(body.x, body.y, body.width.saturating_sub(1), body.height))
        .unwrap_or(body);
    let paragraph = ratatui::widgets::Paragraph::new(
        lines.into_iter().map(|(_, line)| line).collect::<Vec<_>>(),
    )
    .wrap(ratatui::widgets::Wrap { trim: false })
    .scroll((u16::try_from(scroll).unwrap_or(u16::MAX), 0));
    ratatui::widgets::Widget::render(paragraph, text_area, b);
    if let Some(track) = track {
        crate::ui::render_scrollbar_buffer(b, metrics, track, p.overlay0, p.overlay1, "▐");
    }

    if let Some(footer_area) = stack.footer {
        ratatui::widgets::Widget::render(
            ratatui::widgets::Paragraph::new(key_bar_line(
                &[("wheel ↑↓", "scroll"), ("esc/enter", "close")],
                base,
                p,
            )),
            footer_area,
            b,
        );
    }

    Some(OverlayRender {
        area: outer,
        primary: close,
        release_notes_scrollbar: track.unwrap_or_default(),
        release_notes_scroll_metrics: Some(metrics),
        release_notes_max_scroll: max_scroll,
        ..OverlayRender::default()
    })
}

fn render_product_announcement_overlay(
    b: &mut Buffer,
    announcement: &crate::app::state::ProductAnnouncementState,
    p: &Palette,
) -> Option<OverlayRender> {
    let outer = popup(
        b.area,
        crate::ui::PRODUCT_ANNOUNCEMENT_MODAL_SIZE.0,
        crate::ui::PRODUCT_ANNOUNCEMENT_MODAL_SIZE.1,
    )?;
    let inner = panel(b, outer, p.accent, p.panel_bg)?;
    if inner.height < 8 || inner.width < 20 {
        return Some(OverlayRender {
            area: outer,
            ..OverlayRender::default()
        });
    }

    let stack = crate::ui::modal_stack_areas(inner, 2, 1, 0, 1);
    let title_area = Rect::new(
        stack.header.x.saturating_add(1),
        stack.header.y,
        stack.header.width.saturating_sub(2),
        1,
    );
    let subtitle_area = Rect::new(
        stack.header.x.saturating_add(1),
        stack.header.y.saturating_add(1),
        stack.header.width.saturating_sub(2),
        1,
    );
    let base = Style::default()
        .bg(p.panel_bg)
        .remove_modifier(Modifier::DIM);
    put_text(
        b,
        title_area.x,
        title_area.y,
        title_area.width,
        &announcement.title,
        base.fg(p.text).add_modifier(Modifier::BOLD),
    );
    let subtitle = if announcement.preview {
        "product announcement preview"
    } else {
        "product announcement"
    };
    put_text(
        b,
        subtitle_area.x,
        subtitle_area.y,
        subtitle_area.width,
        &format!("{subtitle} · v{}", announcement.version),
        base.fg(p.overlay1),
    );
    let close = crate::ui::release_notes_close_button_rect(Rect::new(
        stack.header.x,
        stack.header.y,
        stack.header.width,
        1,
    ));
    button(
        b,
        close,
        " esc close ",
        Style::default()
            .fg(p.accent_foreground())
            .bg(p.accent)
            .add_modifier(Modifier::BOLD)
            .remove_modifier(Modifier::DIM),
    );

    let body = stack.content;
    let lines = crate::ui::product_announcement_display_lines(announcement, p);
    let metrics = crate::ui::product_announcement_scroll_metrics(announcement, body, p);
    let max_scroll = metrics.max_offset_from_bottom;
    let scroll = usize::from(announcement.scroll).min(max_scroll);
    let track = crate::ui::release_notes_scrollbar_rect(body, metrics);
    let text_area = track
        .map(|_| Rect::new(body.x, body.y, body.width.saturating_sub(1), body.height))
        .unwrap_or(body);
    let paragraph = ratatui::widgets::Paragraph::new(
        lines.into_iter().map(|(_, line)| line).collect::<Vec<_>>(),
    )
    .wrap(ratatui::widgets::Wrap { trim: false })
    .scroll((u16::try_from(scroll).unwrap_or(u16::MAX), 0));
    ratatui::widgets::Widget::render(paragraph, text_area, b);
    if let Some(track) = track {
        crate::ui::render_scrollbar_buffer(b, metrics, track, p.overlay0, p.overlay1, "▐");
    }

    if let Some(footer_area) = stack.footer {
        ratatui::widgets::Widget::render(
            ratatui::widgets::Paragraph::new(key_bar_line(
                &[("wheel ↑↓", "scroll"), ("esc/enter", "close")],
                base,
                p,
            )),
            footer_area,
            b,
        );
    }

    Some(OverlayRender {
        area: outer,
        primary: close,
        product_announcement_scrollbar: track.unwrap_or_default(),
        product_announcement_scroll_metrics: Some(metrics),
        product_announcement_max_scroll: max_scroll,
        ..OverlayRender::default()
    })
}

fn render_onboarding_overlay(
    b: &mut Buffer,
    k: &LiveKeybindConfig,
    p: &Palette,
) -> Option<OverlayRender> {
    let prefix = k.primary_prefix_label();
    let hint_width = display_width("  ")
        + display_width(&prefix)
        + display_width(crate::ui::ONBOARDING_PREFIX_SUFFIX)
        + display_width(crate::ui::ONBOARDING_HELP_LABEL)
        + display_width(crate::ui::ONBOARDING_HELP_SUFFIX);
    let outer = popup_with_width_cap(b.area, (hint_width + 5).max(64), 16, 3)?;
    let inner = panel(b, outer, p.accent, p.panel_bg)?;
    if inner.height < 11 {
        return Some(OverlayRender {
            area: outer,
            ..OverlayRender::default()
        });
    }
    let stack = crate::ui::modal_stack_areas(inner, 2, 0, 1, 1);
    let base = Style::default()
        .bg(p.panel_bg)
        .remove_modifier(Modifier::DIM);
    let title = base.fg(p.text).add_modifier(Modifier::BOLD);
    let muted = base.fg(p.overlay0);
    let text = base.fg(p.overlay1);
    let accent = base.fg(p.accent).add_modifier(Modifier::BOLD);

    put_text(
        b,
        stack.header.x,
        stack.header.y,
        stack.header.width,
        crate::ui::ONBOARDING_TITLE,
        title,
    );
    put_text(
        b,
        stack.header.x,
        stack.header.y.saturating_add(1),
        stack.header.width,
        crate::ui::ONBOARDING_SUBTITLE,
        muted,
    );

    let content = stack.content;
    for (offset, line) in crate::ui::ONBOARDING_DESCRIPTION.iter().enumerate() {
        put_text(
            b,
            content.x,
            content.y.saturating_add(offset as u16),
            content.width,
            line,
            text,
        );
    }

    let key_y = content.y.saturating_add(4);
    let mut key_x = content.x;
    for (value, style) in [
        ("  ", base),
        (prefix.as_str(), accent),
        (crate::ui::ONBOARDING_PREFIX_SUFFIX, text),
        (crate::ui::ONBOARDING_HELP_LABEL, accent),
        (crate::ui::ONBOARDING_HELP_SUFFIX, text),
    ] {
        let width = display_width(value);
        put_text(
            b,
            key_x,
            key_y,
            content.right().saturating_sub(key_x),
            value,
            style,
        );
        key_x = key_x.saturating_add(width);
    }
    put_text(
        b,
        content.x,
        content.y.saturating_add(5),
        content.width,
        crate::ui::ONBOARDING_NEXT,
        text,
    );

    let primary = crate::ui::onboarding_welcome_continue_rect(stack.actions.unwrap_or_default());
    button(
        b,
        primary,
        " ↵ continue ",
        Style::default()
            .fg(p.accent_foreground())
            .bg(p.accent)
            .add_modifier(Modifier::BOLD)
            .remove_modifier(Modifier::DIM),
    );
    let skip_x = primary.right().saturating_add(1);
    let skip_room = stack
        .actions
        .unwrap_or_default()
        .right()
        .saturating_sub(skip_x);
    let skip = Rect::new(
        skip_x,
        primary.y,
        display_width("esc skip").min(skip_room),
        1,
    );
    put_text(b, skip.x, skip.y, skip.width, "esc skip", muted);
    Some(OverlayRender {
        area: outer,
        primary,
        cancel: skip,
        ..OverlayRender::default()
    })
}

fn render_rename_overlay(
    b: &mut Buffer,
    v: &ClientRenameOverlay,
    p: &Palette,
) -> Option<OverlayRender> {
    let q = popup(b.area, 56, 7)?;
    let i = panel(b, q, p.accent, p.panel_bg)?;
    if i.height < 4 {
        return Some(OverlayRender {
            area: q,
            ..OverlayRender::default()
        });
    }
    render_modal_header(b, Rect::new(i.x, i.y, i.width, 1), v.title, p);
    let input = Rect::new(i.x, i.y + 2, i.width, 1);
    b.set_style(input, Style::default().fg(p.text).bg(p.surface0));
    let cursor = text_editor::render(
        b,
        Rect::new(input.x + 1, input.y, input.width.saturating_sub(1), 1),
        &v.input,
        Style::default().fg(p.text).bg(p.surface0),
    );
    let rects = render_button_row(
        b,
        i,
        &[
            ModalButton::primary("↵", "save", p.accent),
            ModalButton::secondary("^c", "clear"),
            ModalButton::secondary("esc", "cancel"),
        ],
        BUTTON_GAP,
        3,
        p,
    );
    let [save, clear, cancel] = rects.as_slice() else {
        return None;
    };
    Some(OverlayRender {
        area: q,
        primary: *save,
        clear: *clear,
        cancel: *cancel,
        cursor,
        ..OverlayRender::default()
    })
}

/// The space icon and colour picker (fork issue 528): title, filter line,
/// a preview row drawn as the sidebar draws it, the swatches, the glyph grid,
/// the cursor's name and the buttons.
fn render_space_appearance_overlay(
    b: &mut Buffer,
    v: &super::super::space_appearance::ClientSpaceAppearanceOverlay,
    config: &ClientShellConfig,
    p: &Palette,
) -> Option<OverlayRender> {
    use super::super::space_appearance::{
        grid_columns, AppearanceFocus, AppearanceGridView, GridLine, CELL_WIDTH, MAX_SIZE,
        MIN_SIZE, NONE_WIDTH, SWATCH_ROWS, SWATCH_WIDTH,
    };
    use crate::workspace::appearance::{COLORS, COLORS_PER_ROW};

    let q = popup(b.area, MAX_SIZE.0, MAX_SIZE.1)?;
    let i = panel(b, q, p.accent, p.panel_bg)?;
    let base = Style::default().bg(p.panel_bg);
    let dim = base.fg(p.overlay0);
    if q.width < MIN_SIZE.0 || q.height < MIN_SIZE.1 {
        put_text(
            b,
            i.x + 1,
            i.y,
            i.width.saturating_sub(2),
            &format!(
                "widen the popup — icon & colour needs {}×{}, this is {}×{}",
                MIN_SIZE.0, MIN_SIZE.1, q.width, q.height
            ),
            base.fg(p.yellow),
        );
        return Some(OverlayRender {
            area: q,
            appearance_popup: q,
            ..OverlayRender::default()
        });
    }
    let x = i.x + 1;
    let width = i.width.saturating_sub(2);

    // Title, with the space's name right-aligned in dim.
    render_modal_header(b, Rect::new(i.x, i.y, i.width, 1), "icon & colour", p);
    let name_width = display_width(&v.label).min(width.saturating_sub(16));
    if name_width > 0 {
        let name = crate::ui::truncate_end(&v.label, usize::from(name_width));
        put_text(
            b,
            x + width - display_width(&name),
            i.y,
            display_width(&name),
            &name,
            dim,
        );
    }
    // The filter, or the hint.
    let filter = v.filter_text();
    if filter.is_empty() {
        put_text(b, x, i.y + 1, width, "type to filter icons", dim);
    } else {
        put_text(b, x, i.y + 1, width, filter, base.fg(p.accent));
    }

    // The preview: the space's row as the sidebar draws it, with the draft.
    let fallback;
    let spaces = if config
        .spaces
        .rows
        .iter()
        .flatten()
        .any(|token| matches!(token.parts().0, crate::config::SpaceSidebarToken::SpaceIcon))
    {
        &config.spaces
    } else {
        fallback = crate::config::SpacesSidebarConfig::default();
        &fallback
    };
    let rows: Vec<_> = crate::ui::sidebar_space_rows(
        spaces,
        crate::ui::SpaceTokenContext {
            machine: None,
            space_icon: crate::ui::SpaceIconValue::resolve(
                v.glyph.as_deref(),
                v.color.as_deref(),
                true,
            ),
            workspace: &v.label,
            branch: None,
            state_text: "",
            ahead_behind: None,
            tokens: &std::collections::HashMap::new(),
            suppress_git_details: true,
        },
    )
    .into_iter()
    .filter(|row| {
        row.iter()
            .any(|token| matches!(token.kind, crate::ui::ResolvedTokenKind::SpaceIcon { .. }))
    })
    .take(1)
    .collect();
    let preview = Rect::new(x, i.y + 2, width.min(32), 1);
    if let super::super::space_appearance::AppearanceOwner::Superspace(_) = v.owner {
        super::super::superspaces::header::render_preview(b, preview, &v.label, &v.draft(), p);
    } else {
        super::super::sidebar::render_workspace_rows(
            b,
            preview,
            super::super::sidebar::SpaceRowState::new(v.status, false),
            config,
            &WorkspaceEntry {
                pin_rank: None,
                visible_index: WorkspaceEntry::UNNUMBERED,
                group_collapsed: None,
                index: 0,
                indented: false,
                last_child: false,
            },
            rows,
            false,
            false,
            false,
            false,
            p,
        );
    }

    let rule = |b: &mut Buffer, y: u16| {
        put_text(
            b,
            x,
            y,
            width,
            &"─".repeat(usize::from(width)),
            base.fg(p.surface1),
        );
    };
    rule(b, i.y + 3);

    // The swatches: `none`, and the rows of the list.
    let swatch_y = i.y + 4;
    let current = v.swatch_of_draft();
    let mut swatches = Vec::with_capacity(1 + COLORS.len());
    let mut draw_swatch = |b: &mut Buffer, index: usize, rect: Rect, text: &str, color| {
        let mut style = base.fg(color);
        if v.focus == AppearanceFocus::Colors && v.swatch == Some(index) {
            style = style.bg(p.surface0);
            b.set_style(rect, Style::default().bg(p.surface0));
        }
        if current == Some(index) {
            style = style
                .add_modifier(Modifier::UNDERLINED)
                .underline_color(p.accent);
        }
        put_text(b, rect.x, rect.y, display_width(text), text, style);
        swatches.push((rect, index));
    };
    draw_swatch(b, 0, Rect::new(x, swatch_y, NONE_WIDTH, 1), "none", p.text);
    for (at, (_, (red, green, blue))) in COLORS.iter().enumerate() {
        let (row, column) = (at / COLORS_PER_ROW, at % COLORS_PER_ROW);
        let rect = Rect::new(
            x + NONE_WIDTH + column as u16 * SWATCH_WIDTH,
            swatch_y + row as u16,
            SWATCH_WIDTH,
            1,
        );
        let color = ratatui::style::Color::Rgb(*red, *green, *blue);
        draw_swatch(b, at + 1, rect, "●", color);
    }
    let rule_y = swatch_y + SWATCH_ROWS as u16;
    rule(b, rule_y);

    // The glyph grid: the lines in view, with a scrollbar when there are more.
    let cells = v.cells();
    let grid = Rect::new(x, rule_y + 1, width, i.bottom().saturating_sub(rule_y + 4));
    let columns = grid_columns(width);
    let lines = v.grid_lines(&cells, columns);
    let rows = usize::from(grid.height);
    let scroll = v.grid_scroll(&lines, rows);
    let max_scroll = lines.len().saturating_sub(rows);
    let glyph_color = v
        .color
        .as_deref()
        .and_then(crate::workspace::appearance::color_rgb)
        .map_or(p.text, |(red, green, blue)| {
            ratatui::style::Color::Rgb(red, green, blue)
        });
    let mut glyphs = Vec::new();
    for (y, line) in (grid.y..grid.bottom()).zip(lines.iter().skip(scroll)) {
        let range = match line {
            GridLine::Heading(name) => {
                put_text(b, grid.x, y, grid.width, name, dim);
                continue;
            }
            GridLine::Cells(range) => range.clone(),
        };
        for (column, index) in range.enumerate() {
            let Some(cell) = cells.get(index) else {
                break;
            };
            let rect = Rect::new(grid.x + column as u16 * CELL_WIDTH, y, CELL_WIDTH, 1);
            let style = if v.focus == AppearanceFocus::Glyphs && v.cell == Some(index) {
                b.set_style(rect, Style::default().bg(p.accent));
                Style::default()
                    .fg(p.accent_foreground())
                    .bg(p.accent)
                    .add_modifier(Modifier::BOLD)
            } else {
                base.fg(glyph_color)
            };
            put_text(b, rect.x + 1, rect.y, 2, &cell.glyph, style);
            glyphs.push((rect, index));
        }
    }
    let metrics = crate::pane::ScrollMetrics {
        offset_from_bottom: max_scroll.saturating_sub(scroll),
        max_offset_from_bottom: max_scroll,
        viewport_rows: rows,
    };
    let scrollbar = if max_scroll > 0 {
        let track = Rect::new(grid.right() - 1, grid.y, 1, grid.height);
        crate::ui::render_scrollbar_buffer(b, metrics, track, p.overlay0, p.overlay1, "▐");
        track
    } else {
        Rect::default()
    };
    // The name of what the cursor is on.
    let cursor_name = match (v.focus, v.swatch, v.cell) {
        (AppearanceFocus::Colors, Some(swatch), _) => swatch
            .checked_sub(1)
            .and_then(|at| COLORS.get(at))
            .map_or("none", |(name, _)| name)
            .to_owned(),
        (AppearanceFocus::Colors, None, _) => {
            format!("current colour {}", v.color.as_deref().unwrap_or("none"))
        }
        (AppearanceFocus::Glyphs, _, Some(cell)) => cells
            .get(cell)
            .map(|cell| cell.name.clone())
            .unwrap_or_default(),
        (AppearanceFocus::Glyphs, _, None) if cells.is_empty() => {
            "no icon matches the filter".to_owned()
        }
        (AppearanceFocus::Glyphs, _, None) => match v.glyph.as_deref() {
            Some(glyph) => format!("current icon {glyph}"),
            None => "no icon".to_owned(),
        },
    };
    put_text(b, x, grid.bottom(), width, &cursor_name, dim);

    // Last, so a narrow popup drops this one; its key still works.
    let mut buttons = vec![
        ModalButton::primary("↵", "apply", p.accent),
        ModalButton::secondary("del", "clear"),
        ModalButton::secondary("esc", "cancel"),
    ];
    if v.can_save {
        buttons.push(ModalButton::secondary("^s", "to repo"));
    }
    let rects = render_button_row(b, i, &buttons, BUTTON_GAP, i.height.saturating_sub(1), p);
    let [apply, clear, cancel, save @ ..] = rects.as_slice() else {
        return None;
    };
    Some(OverlayRender {
        area: q,
        primary: *apply,
        clear: *clear,
        cancel: *cancel,
        appearance_save: save.first().copied().unwrap_or_default(),
        appearance_popup: q,
        appearance_swatches: swatches,
        appearance_glyphs: glyphs,
        appearance_grid: AppearanceGridView {
            columns,
            scroll,
            scrollbar,
            metrics: Some(metrics),
        },
        ..OverlayRender::default()
    })
}

pub(super) const NAVIGATOR_MIN_WIDTH: u16 = 73;
const NAVIGATOR_MAX_WIDTH: u16 = 120;
const NAVIGATOR_STATUS_MAX_COLUMNS: u16 = 40;
/// The label room a row keeps before its status column gives way.
const NAVIGATOR_LABEL_FLOOR: u16 = 28;
/// "unknown" and "blocked" and "working": the widest state word.
const NAVIGATOR_LONGEST_STATE_WORD: u16 = 7;

fn navigator_filter_status(filter: ClientNavigatorFilter) -> crate::api::schema::AgentStatus {
    use crate::api::schema::AgentStatus;
    match filter {
        ClientNavigatorFilter::Blocked => AgentStatus::Blocked,
        ClientNavigatorFilter::Working => AgentStatus::Working,
        ClientNavigatorFilter::Idle => AgentStatus::Idle,
        ClientNavigatorFilter::Done => AgentStatus::Done,
    }
}

/// A row's label as drawn: tree indent and connector, the current marker,
/// the state dot and, in the link picker, the pane's id before its name.
/// Returns where the id starts and the id, so it can be drawn dim.
pub(super) fn navigator_row_label(
    rows: &[ClientNavigatorRow],
    ix: usize,
    purpose: ClientNavigatorPurpose,
    presentation: &StatePresentation,
) -> (String, Option<(u16, String)>) {
    let r = &rows[ix];
    let is_pane = matches!(r.target, ClientNavigatorTarget::Pane { .. });
    let connector = if !is_pane {
        ""
    } else if rows
        .get(ix + 1)
        .is_some_and(|next| matches!(next.target, ClientNavigatorTarget::Pane { .. }))
    {
        "├─ "
    } else {
        "└─ "
    };
    let padding = usize::from(r.depth.saturating_sub(u8::from(is_pane))) * 2 + 1;
    let indent = format!("{:padding$}{connector}", "");
    let current = if r.current { "◆ " } else { "" };
    let status = r
        .status
        .map(|status| presentation.icon(status, crate::config::StatusIndicatorStyle::Dots))
        .unwrap_or_default();
    let status_separator = if status.is_empty() { "" } else { " " };
    // The icon has a slot of its own width, so the names line up.
    let icon = r.icon.as_ref().map_or_else(String::new, |(glyph, _)| {
        let pad = crate::ui::SPACE_ICON_SLOT.saturating_sub(usize::from(display_width(glyph)));
        format!("{glyph}{:pad$} ", "")
    });
    let lead = format!("{indent}{current}{icon}{status}{status_separator}");
    match &r.target {
        ClientNavigatorTarget::Pane { pane_id, .. }
            if purpose == ClientNavigatorPurpose::TodoLink =>
        {
            let id = format!("{pane_id} ");
            (
                format!("{lead}{id}{}", r.label),
                Some((display_width(&lead), id)),
            )
        }
        _ => (format!("{lead}{}", r.label), None),
    }
}

/// The width a status counts for: its text, with a trailing state word
/// counted as the widest one, so the column does not move as states change.
pub(in crate::client::shell) fn navigator_status_measure(text: &str) -> u16 {
    let width = display_width(text);
    for word in ["blocked", "working", "done", "idle", "unknown"] {
        if text.ends_with(&format!(" · {word}")) {
            return width - display_width(word) + NAVIGATOR_LONGEST_STATE_WORD;
        }
    }
    width
}

/// Measure the box once, over every row: the widest label, plus the status
/// column (0 when no row has a status), plus the border.
pub(in crate::client::shell) fn navigator_columns(
    rows: &[ClientNavigatorRow],
    purpose: ClientNavigatorPurpose,
    presentation: &StatePresentation,
) -> (u16, u16) {
    let labels = (0..rows.len())
        .map(|ix| display_width(&navigator_row_label(rows, ix, purpose, presentation).0) + 1)
        .max()
        .unwrap_or(0);
    let measure = rows
        .iter()
        .filter(|row| row.status.is_some())
        .map(|row| navigator_status_measure(&row.status_text))
        .max()
        .unwrap_or(0);
    let status = if measure == 0 {
        0
    } else {
        (measure + 2).min(NAVIGATOR_STATUS_MAX_COLUMNS)
    };
    (labels + status + 2, status)
}

fn render_navigator_overlay(
    b: &mut Buffer,
    n: &ClientNavigatorOverlay,
    endpoints: &[ClientShellEndpoint],
    active_endpoint_id: &ClientEndpointId,
    p: &Palette,
    config: &ClientShellConfig,
) -> Option<OverlayRender> {
    let a = b.area;
    let linking = n.purpose == ClientNavigatorPurpose::TodoLink;
    let width = n
        .content_width
        .clamp(NAVIGATOR_MIN_WIDTH, NAVIGATOR_MAX_WIDTH)
        .min(a.width);
    let height = a.height.saturating_sub(2).min(42);
    if width < 4 || height < 9 {
        return None;
    }
    let q = Rect::new(
        a.x + (a.width - width) / 2,
        a.y + (a.height - height) / 2,
        width,
        height,
    )
    .intersection(a);
    let i = panel(b, q, p.accent, p.panel_bg)?;
    put_text(
        b,
        q.x + 2,
        q.y,
        q.width.saturating_sub(4),
        if linking { " Link to " } else { " Go to " },
        Style::default().fg(p.accent).bg(p.panel_bg),
    );
    let rows = super::aggregate_navigation::navigator_rows(endpoints, active_endpoint_id, n);
    // The fork's search row: " / " (accent when focused), then the state
    // chip, the query or the placeholder, and the pane count at the right,
    // dropped rather than cut when the query reaches it.
    put_text(
        b,
        i.x,
        i.y,
        i.width.min(3),
        " / ",
        if n.search_focused {
            Style::default()
                .fg(p.accent)
                .bg(p.panel_bg)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(p.overlay0).bg(p.panel_bg)
        },
    );
    let text_x = i.x + i.width.min(3);
    let text_room = i.right().saturating_sub(text_x);
    let placeholder = if linking {
        "search panes to link"
    } else {
        "search panes"
    };
    let mut used = if let Some(filter) = n.filter.filter(|_| !n.search_focused) {
        let status = navigator_filter_status(filter);
        let chip = format!(
            "{} {}",
            config
                .state_presentation
                .icon(status, crate::config::StatusIndicatorStyle::Dots),
            status_text(status)
        );
        put_text(
            b,
            text_x,
            i.y,
            text_room,
            &chip,
            Style::default()
                .fg(config.state_color(status))
                .bg(p.panel_bg)
                .add_modifier(Modifier::BOLD),
        );
        display_width(&chip)
    } else if n.query.is_empty() {
        display_width(placeholder)
    } else {
        put_text(
            b,
            text_x,
            i.y,
            text_room,
            &n.query,
            Style::default().fg(p.text).bg(p.panel_bg),
        );
        display_width(&n.query)
    };
    let cursor = if n.search_focused {
        text_editor::render(
            b,
            Rect::new(text_x, i.y, text_room.saturating_sub(1), 1),
            &n.query,
            Style::default().fg(p.text).bg(p.panel_bg),
        )
    } else {
        None
    };
    if n.search_focused {
        used += super::sidebar_search::render_state_hint(
            b,
            Rect::new(text_x, i.y, text_room.saturating_sub(1), 1),
            &n.query,
            Style::default().fg(p.overlay0).bg(p.panel_bg),
        );
    }
    // Over the empty field, which the editor has cleared.
    if n.query.is_empty() && n.filter.is_none() {
        put_text(
            b,
            text_x,
            i.y,
            text_room,
            placeholder,
            Style::default().fg(p.overlay0).bg(p.panel_bg),
        );
    }
    let pane_count =
        super::aggregate_navigation::navigator_pane_count(endpoints, active_endpoint_id, n);
    let count = format!(
        "{pane_count} {}",
        if pane_count == 1 { "pane" } else { "panes" }
    );
    let count_width = display_width(&count);
    if 3 + used + 1 + count_width < i.width {
        put_text(
            b,
            i.right() - 1 - count_width,
            i.y,
            count_width,
            &count,
            Style::default().fg(p.overlay0).bg(p.panel_bg),
        );
    }
    put_text(
        b,
        i.x,
        i.y + 1,
        i.width,
        &"─".repeat(i.width as usize),
        Style::default().fg(p.surface1).bg(p.panel_bg),
    );
    let body = Rect::new(i.x, i.y + 2, i.width, i.height.saturating_sub(5));
    let selected = super::aggregate_navigation::navigator_selected_index(&rows, n).unwrap_or(0);
    let max = rows.len().saturating_sub(body.height as usize);
    let scroll = n
        .scroll
        .max(selected.saturating_sub(body.height.saturating_sub(1) as usize))
        .min(selected)
        .min(max);
    let metrics = crate::pane::ScrollMetrics {
        offset_from_bottom: max.saturating_sub(scroll),
        max_offset_from_bottom: max,
        viewport_rows: usize::from(body.height),
    };
    let scrollbar =
        (max > 0 && body.width > 1).then_some(Rect::new(body.right() - 1, body.y, 1, body.height));
    let row_width = body.width.saturating_sub(u16::from(scrollbar.is_some()));
    let mut row_hits = Vec::new();
    if rows.is_empty() {
        put_text(
            b,
            body.x,
            body.y,
            body.width,
            " No matching agents or terminals",
            Style::default().fg(p.overlay0).bg(p.panel_bg),
        );
    }
    for (ix, r) in rows
        .iter()
        .enumerate()
        .skip(scroll)
        .take(body.height as usize)
    {
        let rect = Rect::new(body.x, body.y + (ix - scroll) as u16, row_width, 1);
        row_hits.push((rect, r.target.clone()));
        let st = if r.stale {
            Style::default()
                .fg(p.overlay0)
                .bg(if ix == selected {
                    p.surface0
                } else {
                    p.panel_bg
                })
                .add_modifier(Modifier::DIM)
        } else if ix == selected {
            Style::default()
                .fg(p.accent_foreground())
                .bg(p.accent)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default()
                .fg(
                    if matches!(r.target, ClientNavigatorTarget::Machine { .. }) {
                        p.subtext0
                    } else {
                        p.text
                    },
                )
                .bg(p.panel_bg)
        };
        let is_pane = matches!(r.target, ClientNavigatorTarget::Pane { .. });
        let connector = if !is_pane {
            ""
        } else if rows
            .get(ix + 1)
            .is_some_and(|next| matches!(next.target, ClientNavigatorTarget::Pane { .. }))
        {
            "├─ "
        } else {
            "└─ "
        };
        let padding = u16::from(r.depth.saturating_sub(u8::from(is_pane))) * 2 + 1;
        let connector_x = rect.x + padding;
        let indent = format!("{:width$}{connector}", "", width = usize::from(padding));
        let current = if r.current { "◆ " } else { "" };
        let (label, id_at) = navigator_row_label(&rows, ix, n.purpose, &config.state_presentation);
        let st = if r.status.is_none() {
            st.add_modifier(Modifier::BOLD)
        } else {
            st
        };
        b.set_style(rect, st);
        // One status column, as measured at open; labels give way first,
        // down to the floor the labels themselves need.
        let columns = if r.status.is_some() {
            let labels = n
                .content_width
                .saturating_sub(n.status_width + 2)
                .min(NAVIGATOR_LABEL_FLOOR);
            n.status_width.min(rect.width.saturating_sub(labels))
        } else {
            0
        };
        put_text(
            b,
            rect.x,
            rect.y,
            rect.width.saturating_sub(columns),
            &label,
            st,
        );
        // The space's look, as the sidebar draws it. The selection bar and a
        // machine that is not online keep the row's one colour.
        if let Some((glyph, color)) = r.icon.as_ref().filter(|_| !r.stale && ix != selected) {
            let color = match color {
                crate::ui::SpaceIconColor::Rgb(red, green, blue) => {
                    Some(ratatui::style::Color::Rgb(*red, *green, *blue))
                }
                crate::ui::SpaceIconColor::Name => None,
                crate::ui::SpaceIconColor::Placeholder => Some(p.overlay0),
            };
            let colored = color.map_or(st, |color| st.fg(color));
            let right = rect.right().saturating_sub(columns);
            put_text(
                b,
                connector_x,
                rect.y,
                right.saturating_sub(connector_x),
                glyph,
                colored,
            );
            let named = matches!(r.icon, Some((_, crate::ui::SpaceIconColor::Rgb(..))))
                && config.spaces.names_take_the_space_color();
            if named {
                let x = connector_x + crate::ui::SPACE_ICON_SLOT as u16 + 1;
                put_text(b, x, rect.y, right.saturating_sub(x), &r.label, colored);
            }
        }
        if let Some((at, id)) = id_at.as_ref().filter(|_| !r.stale && ix != selected) {
            let x = rect.x.saturating_add(*at);
            put_text(
                b,
                x,
                rect.y,
                rect.right()
                    .saturating_sub(columns)
                    .saturating_sub(x)
                    .min(display_width(id)),
                id,
                st.fg(p.overlay0),
            );
        }
        if is_pane {
            put_text(
                b,
                connector_x,
                rect.y,
                rect.right().saturating_sub(connector_x).min(2),
                connector,
                if r.stale || ix == selected {
                    st
                } else {
                    st.fg(p.overlay0)
                },
            );
        }
        if let Some(status) = r.status {
            let prefix = format!("{indent}{current}");
            let status_style = if r.stale || ix == selected {
                st
            } else {
                Style::default()
                    .fg(config.state_color(status))
                    .bg(p.panel_bg)
            };
            put_text(
                b,
                rect.x.saturating_add(display_width(&prefix)),
                rect.y,
                display_width(
                    config
                        .state_presentation
                        .icon(status, crate::config::StatusIndicatorStyle::Dots),
                ),
                config
                    .state_presentation
                    .icon(status, crate::config::StatusIndicatorStyle::Dots),
                status_style,
            );
            if columns > 0 {
                let text = format!(
                    " {}",
                    crate::ui::text::truncate_end(
                        &r.status_text,
                        usize::from(columns.saturating_sub(2))
                    )
                );
                put_text(
                    b,
                    rect.right() - columns,
                    rect.y,
                    columns,
                    &text,
                    status_style,
                );
            }
        }
        let machine_status = match &r.target {
            ClientNavigatorTarget::Machine { endpoint_id } if !endpoint_id.is_local() => endpoints
                .iter()
                .find(|endpoint| &endpoint.endpoint_id == endpoint_id)
                .map(|endpoint| endpoint.status),
            _ => None,
        };
        if let Some(status) = machine_status {
            let (glyph, state, color) = endpoint_status_presentation(status, p);
            let signal = if status == ClientEndpointStatus::Online {
                glyph.to_owned()
            } else {
                format!("{glyph} {state}")
            };
            let signal_style = if ix == selected {
                st
            } else {
                Style::default()
                    .fg(color)
                    .bg(p.panel_bg)
                    .add_modifier(if r.stale {
                        Modifier::DIM
                    } else {
                        Modifier::empty()
                    })
            };
            put_right_text(b, rect, rect.y, &signal, signal_style);
        } else if r.status.is_none() && !r.meta.is_empty() {
            let label_width = display_width(&label).min(rect.width);
            let meta = Rect::new(
                rect.x.saturating_add(label_width).saturating_add(1),
                rect.y,
                rect.width.saturating_sub(label_width.saturating_add(1)),
                1,
            );
            put_right_text(b, meta, rect.y, &r.meta, st)
        }
    }
    if let Some(track) = scrollbar {
        crate::ui::render_scrollbar_buffer(b, metrics, track, p.overlay0, p.overlay1, "▐");
    }
    if let Some(r) = rows.get(selected) {
        put_text(
            b,
            i.x,
            i.bottom() - 3,
            i.width,
            &format!(" {}", r.detail),
            Style::default().fg(p.subtext0).bg(p.panel_bg),
        );
        put_text(
            b,
            i.x,
            i.bottom() - 2,
            i.width,
            &format!(" {}", r.meta),
            Style::default().fg(p.overlay0).bg(p.panel_bg),
        );
    }
    let accept = if linking { "link" } else { "switch" };
    let hints: &[(&str, &str)] = if n.search_focused {
        &[
            ("enter", accept),
            ("^p/^n/↑↓", "move"),
            ("^,/^.", "agents"),
            ("tab", "list keys"),
            ("esc", if n.query.is_empty() { "close" } else { "clear" }),
        ]
    } else {
        &[
            ("enter", accept),
            ("tab", "search"),
            ("b/w/i/d/a", "states"),
            ("j/k/^j/^k/↑↓", "move"),
            ("esc", "close"),
        ]
    };
    let mut x = i.x;
    for (index, (key, text)) in hints.iter().enumerate() {
        let lead = if index == 0 { " " } else { "  " };
        for (part, style) in [
            (lead, Style::default().bg(p.panel_bg)),
            (
                *key,
                Style::default()
                    .fg(p.accent)
                    .bg(p.panel_bg)
                    .add_modifier(Modifier::BOLD),
            ),
            (" ", Style::default().bg(p.panel_bg)),
            (*text, Style::default().fg(p.overlay0).bg(p.panel_bg)),
        ] {
            let width = display_width(part).min(i.right().saturating_sub(x));
            put_text(b, x, i.bottom() - 1, width, part, style);
            x = x.saturating_add(width);
        }
    }
    Some(OverlayRender {
        area: q,
        primary: Rect::default(),
        clear: Rect::default(),
        cancel: Rect::default(),
        navigator_popup: q,
        navigator_search: Rect::new(i.x, i.y, i.width, 1),
        navigator_rows: row_hits,
        navigator_scrollbar: scrollbar.unwrap_or_default(),
        navigator_scroll_metrics: Some(metrics),
        worktree_search: Rect::default(),
        worktree_rows: Vec::new(),
        cursor,
        ..OverlayRender::default()
    })
}

fn help_lines(
    keybinds: &LiveKeybindConfig,
    query: &str,
    palette: &Palette,
) -> Vec<(usize, ratatui::text::Line<'static>)> {
    use ratatui::text::{Line, Span};

    let groups = crate::input::filter_keybind_help_groups(
        crate::input::keybind_help_groups(&keybinds.keybinds, &keybinds.prefix),
        query,
    );
    let key_width = groups
        .iter()
        .flat_map(|(_, entries)| entries.iter().map(|(key, _)| key.chars().count()))
        .max()
        .unwrap_or(8);
    if groups.is_empty() {
        let message = " no matching keybinds";
        return vec![(
            message.chars().count(),
            Line::from(Span::styled(
                message,
                Style::default().fg(palette.overlay1).bg(palette.panel_bg),
            )),
        )];
    }

    let mut lines = Vec::new();
    for (group, entries) in groups {
        lines.push((
            group.len() + 1,
            Line::from(Span::styled(
                format!(" {group}"),
                Style::default()
                    .fg(palette.accent)
                    .bg(palette.panel_bg)
                    .add_modifier(Modifier::BOLD),
            )),
        ));
        for (key, label) in entries {
            let padded_key = format!(" {key:<key_width$} ");
            let width = padded_key.chars().count() + label.chars().count();
            lines.push((
                width,
                Line::from(vec![
                    Span::styled(
                        padded_key,
                        Style::default()
                            .fg(palette.mauve)
                            .bg(palette.panel_bg)
                            .add_modifier(Modifier::BOLD),
                    ),
                    Span::styled(
                        label.into_owned(),
                        Style::default().fg(palette.text).bg(palette.panel_bg),
                    ),
                ]),
            ));
        }
        lines.push((0, Line::raw("")));
    }
    lines
}

fn render_help_overlay(
    b: &mut Buffer,
    h: &ClientHelpOverlay,
    k: &LiveKeybindConfig,
    p: &Palette,
) -> Option<OverlayRender> {
    use ratatui::widgets::{Paragraph, Widget, Wrap};

    let q = popup(b.area, 76, 22)?;
    let i = panel(b, q, p.accent, p.panel_bg)?;
    if i.width < 20 || i.height < 6 {
        return Some(OverlayRender {
            area: q,
            ..OverlayRender::default()
        });
    }
    let stack = crate::ui::modal_stack_areas(i, 2, 1, 0, 1);
    let title_row = Rect::new(stack.header.x, stack.header.y, stack.header.width, 1);
    render_modal_header(b, title_row, "keybinds", p);
    let close = crate::ui::release_notes_close_button_rect(title_row);
    button(
        b,
        close,
        if h.search_focused {
            " esc back "
        } else {
            " esc close "
        },
        Style::default()
            .fg(p.accent_foreground())
            .bg(p.accent)
            .add_modifier(Modifier::BOLD),
    );
    let search_row = Rect::new(stack.header.x, stack.header.y + 1, stack.header.width, 1);
    let sy = search_row.y;
    if h.search_focused {
        put_text(
            b,
            search_row.x,
            sy,
            search_row.width.min(3),
            " / ",
            Style::default()
                .fg(p.accent)
                .bg(p.panel_bg)
                .add_modifier(Modifier::BOLD),
        );
    } else {
        put_text(
            b,
            search_row.x,
            sy,
            search_row.width,
            " press / to filter by command or shortcut",
            Style::default().fg(p.overlay0).bg(p.panel_bg),
        );
    }
    let cursor = if h.search_focused {
        text_editor::render(
            b,
            Rect::new(search_row.x + 3, sy, search_row.width.saturating_sub(3), 1),
            &h.query,
            Style::default()
                .fg(p.text)
                .bg(p.panel_bg)
                .add_modifier(Modifier::BOLD),
        )
    } else {
        None
    };

    let body = stack.content;
    let lines = help_lines(k, &h.query, p);
    let viewport_rows = usize::from(body.height.max(1));
    let wrapped_rows = |width: u16| {
        let width = usize::from(width.max(1));
        lines
            .iter()
            .map(|(line_width, _)| line_width.max(&1).div_ceil(width))
            .sum::<usize>()
    };
    let needs_scrollbar = wrapped_rows(body.width) > viewport_rows;
    let text_area = if needs_scrollbar {
        Rect::new(body.x, body.y, body.width.saturating_sub(1), body.height)
    } else {
        body
    };
    let total_rows = wrapped_rows(text_area.width);
    let max_scroll = total_rows.saturating_sub(viewport_rows);
    let scroll = h.scroll.min(max_scroll);
    let metrics = crate::pane::ScrollMetrics {
        offset_from_bottom: max_scroll.saturating_sub(scroll),
        max_offset_from_bottom: max_scroll,
        viewport_rows,
    };
    let scrollbar = needs_scrollbar.then_some(Rect::new(
        body.right().saturating_sub(1),
        body.y,
        1,
        body.height,
    ));
    Widget::render(
        Paragraph::new(lines.into_iter().map(|(_, line)| line).collect::<Vec<_>>())
            .wrap(Wrap { trim: false })
            .scroll((u16::try_from(scroll).unwrap_or(u16::MAX), 0)),
        text_area,
        b,
    );
    if let Some(track) = scrollbar {
        crate::ui::render_scrollbar_buffer(b, metrics, track, p.overlay0, p.overlay1, "▐");
    }

    // The key bar (docs/ui-style.md, Footer): keys first in bold accent,
    // labels dim. The focused wording is the editor's own.
    let pairs: &[(&str, &str)] = if h.search_focused {
        &[
            ("←→/home/end", "edit"),
            ("^u/^k", "kill"),
            ("^y", "yank"),
            ("↑↓", "scroll"),
            ("esc", "back"),
        ]
    } else {
        &[
            ("/", "search"),
            ("j/k/↑↓/pgup/pgdn", "scroll"),
            ("esc/enter", "close"),
        ]
    };
    if let Some(footer) = stack.footer {
        Widget::render(
            Paragraph::new(key_bar_line(pairs, Style::default().bg(p.panel_bg), p)),
            footer,
            b,
        );
    }
    Some(OverlayRender {
        area: q,
        cancel: close,
        help_popup: q,
        help_scrollbar: scrollbar.unwrap_or_default(),
        help_scroll_metrics: Some(metrics),
        help_max_scroll: max_scroll,
        cursor,
        ..OverlayRender::default()
    })
}

/// The fork's confirmation popup: 64 by 6.
const CONFIRM_CLOSE_SIZE: (u16, u16) = (64, 6);

fn render_confirm_close_overlay(
    b: &mut Buffer,
    c: &ClientConfirmCloseOverlay,
    area: Rect,
    p: &Palette,
) -> Option<OverlayRender> {
    let q = popup(area, CONFIRM_CLOSE_SIZE.0, CONFIRM_CLOSE_SIZE.1)?;
    let i = panel(b, q, p.red, p.panel_bg)?;
    if i.height < 3 {
        return Some(OverlayRender {
            area: q,
            ..OverlayRender::default()
        });
    }
    put_text(
        b,
        i.x,
        i.y,
        i.width,
        &format!(" {}", c.title),
        Style::default()
            .fg(p.red)
            .bg(p.panel_bg)
            .add_modifier(Modifier::BOLD),
    );
    // As the fork draws it: the name in bold, then " — scope" dimmed.
    let (name, scope) = c
        .detail
        .split_once(" — ")
        .map_or((c.detail.as_str(), None), |(name, scope)| {
            (name, Some(scope))
        });
    let name = format!(" {name}");
    put_text(
        b,
        i.x,
        i.y + 1,
        i.width,
        &name,
        Style::default()
            .fg(p.text)
            .bg(p.panel_bg)
            .add_modifier(Modifier::BOLD),
    );
    if let Some(scope) = scope {
        let x = i.x.saturating_add(display_width(&name).min(i.width));
        put_text(
            b,
            x,
            i.y + 1,
            i.right().saturating_sub(x),
            &format!(" — {scope}"),
            Style::default().fg(p.overlay0).bg(p.panel_bg),
        );
    }
    // A suspended pane's respawn is its own choice: say what the forced
    // choice does, and leave the safe one as the way out (fork issue 424).
    let waits = c
        .force
        .as_ref()
        .is_some_and(|force| force.waits_for_old_program);
    if waits {
        put_text(
            b,
            i.x,
            i.y + 2,
            i.width,
            " Respawn anyway: two copies of the program may run.",
            Style::default().fg(p.yellow).bg(p.panel_bg),
        );
    }
    let (ok_label, cancel_label) = if waits {
        ("respawn anyway", "keep waiting")
    } else {
        ("confirm", "cancel")
    };
    let rects = render_button_row(
        b,
        i,
        &[
            ModalButton::primary("↵", ok_label, p.red),
            ModalButton::secondary("esc", cancel_label),
        ],
        BUTTON_GAP,
        3,
        p,
    );
    let [ok, cancel] = rects.as_slice() else {
        return None;
    };
    Some(OverlayRender {
        area: q,
        primary: *ok,
        cancel: *cancel,
        ..OverlayRender::default()
    })
}
