use super::list_order::Lists;
use super::render::{display_width, put_text};
use super::state_presentation::Background;
use super::*;

pub(super) fn render_collapsed(
    buffer: &mut Buffer,
    area: Rect,
    lists: &Lists<'_>,
    hits: &mut ShellHitMap,
) {
    let config = lists.config;
    let panel = lists.agents();
    let lines = panel.lines;
    for (entry, line) in super::agent_fold::line_entries(&lines) {
        if entry < usize::from(area.height) {
            let rect = Rect::new(area.x, area.y + entry as u16, area.width, 1);
            line.draw_narrow(buffer, rect, config, hits);
        }
    }
    for (index, row) in panel.rows.into_iter().enumerate() {
        let entry = super::agent_fold::entry_of(&lines, index);
        if entry >= usize::from(area.height) {
            break;
        }
        let rect = Rect::new(area.x, area.y + entry as u16, area.width, 1);
        if row.focused {
            buffer.set_style(rect, Style::default().bg(config.palette.active_row_bg));
        }
        let endpoint = &lists.endpoints[row.machine.index];
        let status = row.agent.agent_status;
        let background = Background::from_snapshot(row.machine.snapshot, &row.agent.pane_id);
        let states = &config.state_presentation;
        let initial = endpoint.label.chars().next().unwrap_or('?').to_string();
        let icon = if row.machine.presence.is_ghost() {
            states.still_icon(status, background, config.status_indicators)
        } else {
            states.agent_icon(status, background, row.agent.state_change_seq, config)
        };
        put_text(
            buffer,
            rect.x,
            rect.y,
            rect.width,
            &format!("{initial}{icon}"),
            if row.machine.presence.looks_online() {
                Style::default().fg(states.agent_color(status, background, &config.palette))
            } else {
                Style::default()
                    .fg(config.palette.overlay0)
                    .add_modifier(Modifier::DIM)
            },
        );
        if endpoint.lights_agent(&row.agent.pane_id) {
            let icon = Rect::new(rect.x + display_width(&initial), rect.y, 1, 1);
            buffer.set_style(
                icon.intersection(rect),
                super::ghosts::lit_mark(&config.palette),
            );
        }
        hits.endpoint_agents.push((
            rect,
            endpoint.endpoint_id.clone(),
            row.agent.pane_id.clone(),
        ));
    }
}

impl ClientShellState {
    pub(super) fn reveal_endpoint_agent(
        &mut self,
        endpoint_id: &ClientEndpointId,
        pane_id: &str,
        body_height: u16,
    ) {
        if body_height == 0 {
            return;
        }
        // A search has a scroll of its own: this is that of the list behind it.
        let lists = Lists {
            fold: self.config.idle_fold(),
            stopped: self.config.stopped_fold(),
            ..self.lists()
        };
        let panel = super::agent_sidebar::agent_rows(&lists, None);
        let Some(target) = panel
            .rows
            .iter()
            .position(|row| &row.endpoint_id == endpoint_id && row.pane_id == pane_id)
        else {
            return;
        };
        let mut heights = panel
            .rows
            .iter()
            .map(|row| row.rows.len().max(1).min(u16::MAX as usize) as u16)
            .collect::<Vec<_>>();
        for (entry, _) in super::agent_fold::line_entries(&panel.lines) {
            heights.insert(entry, 1);
        }
        let mut gaps = vec![self.config.agents.row_gap; heights.len()];
        if let Some(last) = gaps.last_mut() {
            *last = 0;
        }
        self.agent_scroll = super::sidebar_overflow::reveal_start(
            &heights,
            &gaps,
            body_height,
            self.agent_scroll,
            panel.entry_of(target),
            self.config.sidebar_overflow.edge_rows(),
        );
    }
}
