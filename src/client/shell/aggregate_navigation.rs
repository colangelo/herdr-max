//! Endpoint-qualified rows shared by aggregate navigation surfaces.

use super::search_rank::{quality, score, Field, FieldKind};
use super::search_use::UseKey;
use super::state_presentation::Background;
use super::state_words::StateWords;
use super::*;
use crate::protocol::{ClientShellAgent, ClientShellPane, ClientShellTab, ClientShellWorkspace};

#[derive(Clone, Copy)]
pub(super) struct CachedEndpointSnapshot<'a> {
    pub(super) endpoint_index: usize,
    pub(super) endpoint_id: &'a ClientEndpointId,
    pub(super) label: &'a str,
    pub(super) status: ClientEndpointStatus,
    pub(super) snapshot: &'a ClientShellSnapshot,
    pub(super) agent_recency: &'a HashMap<String, u64>,
    pub(super) agent_presentation: &'a super::endpoint_agent_state::EndpointAgentPresentation,
}

impl CachedEndpointSnapshot<'_> {
    pub(super) fn stale(self) -> bool {
        self.status != ClientEndpointStatus::Online
    }
}

pub(super) fn cached_endpoint_snapshots(
    endpoints: &[ClientShellEndpoint],
) -> impl Iterator<Item = CachedEndpointSnapshot<'_>> {
    endpoints
        .iter()
        .enumerate()
        .filter_map(|(endpoint_index, endpoint)| cached_snapshot(endpoint_index, endpoint))
}

/// The cached snapshot of one machine, when it has sent one.
pub(super) fn cached_snapshot(
    endpoint_index: usize,
    endpoint: &ClientShellEndpoint,
) -> Option<CachedEndpointSnapshot<'_>> {
    endpoint
        .snapshot
        .as_deref()
        .map(|snapshot| CachedEndpointSnapshot {
            endpoint_index,
            endpoint_id: &endpoint.endpoint_id,
            label: &endpoint.label,
            status: endpoint.status,
            snapshot,
            agent_recency: &endpoint.agent_recency,
            agent_presentation: &endpoint.agent_presentation,
        })
}

pub(super) struct AggregateAgentRow<'a> {
    pub(super) endpoint: CachedEndpointSnapshot<'a>,
    pub(super) agent: &'a ClientShellAgent,
    pub(super) recency: u64,
}

pub(super) struct AggregateAgentTarget {
    pub(super) endpoint_id: ClientEndpointId,
    pub(super) pane_id: String,
}

/// The agents that show in the federated list, in drawn order: see
/// [`aggregate_agent_panel`].
pub(super) fn aggregate_agent_rows<'a>(
    endpoints: &'a [ClientShellEndpoint],
    active_endpoint_id: &ClientEndpointId,
    sort: impl Into<super::agent_sidebar::AgentSort>,
    motion: Option<&super::sort_motion::SortMotion>,
) -> Vec<AggregateAgentRow<'a>> {
    aggregate_agent_panel(endpoints, active_endpoint_id, sort, motion).rows
}

/// The federated agent list as it is drawn. `motion` applies the bubble-motion
/// projection to a priority sort; pass `None` only for the sorted target itself.
/// The rows of a machine that is not online are never folded.
pub(super) fn aggregate_agent_panel<'a>(
    endpoints: &'a [ClientShellEndpoint],
    active_endpoint_id: &ClientEndpointId,
    sort: impl Into<super::agent_sidebar::AgentSort>,
    motion: Option<&super::sort_motion::SortMotion>,
) -> super::agent_fold::PanelRows<AggregateAgentRow<'a>> {
    let sort = sort.into();
    super::agent_fold::visible_rows(
        sorted_aggregate_agent_rows(endpoints, active_endpoint_id, sort),
        sort.fold,
        |row| !row.endpoint.stale() && super::agent_fold::is_idle(row.endpoint.snapshot, row.agent),
        |row| row.agent.focused && row.endpoint.endpoint_id == active_endpoint_id,
        |rows| match motion {
            Some(motion) if sort.mode == crate::config::AgentPanelSortConfig::Priority => {
                motion.project_aggregate(rows)
            }
            _ => rows,
        },
    )
}

/// Every agent in sorted order: the fold is decided once, over the whole list.
fn sorted_aggregate_agent_rows<'a>(
    endpoints: &'a [ClientShellEndpoint],
    active_endpoint_id: &ClientEndpointId,
    sort: super::agent_sidebar::AgentSort,
) -> Vec<AggregateAgentRow<'a>> {
    let active_index = endpoints
        .iter()
        .position(|endpoint| &endpoint.endpoint_id == active_endpoint_id);
    let active_view = active_index.and_then(|index| {
        let endpoint = &endpoints[index];
        if !endpoint.agent_view_projection_supported {
            return None;
        }
        match ClientShellState::endpoint_agent_view(endpoint) {
            Some(Ok(view)) => Some(Ok(view.as_ref())),
            Some(Err(())) => Some(Err(())),
            None if endpoint
                .snapshot
                .as_deref()
                .is_some_and(|snapshot| snapshot.agent_view_label.is_none()) =>
            {
                Some(Ok(None))
            }
            None => Some(Err(())),
        }
    });

    if let Some(Ok(view)) = active_view {
        let mut rows = cached_endpoint_snapshots(endpoints)
            .flat_map(|endpoint| {
                endpoint
                    .snapshot
                    .agents
                    .iter()
                    .map(move |agent| AggregateAgentRow {
                        recency: endpoint
                            .agent_recency
                            .get(&agent.pane_id)
                            .copied()
                            .unwrap_or_default(),
                        endpoint,
                        agent,
                    })
            })
            .collect::<Vec<_>>();
        if let Some(view) = view {
            let context = active_index
                .and_then(|index| endpoints[index].snapshot.as_deref())
                .map(|snapshot| crate::agent_view_eval::AgentViewContext {
                    scope: active_index.unwrap_or_default(),
                    workspace_id: snapshot.focused_workspace_id.clone(),
                    tab_id: snapshot.focused_tab_id.clone(),
                });
            if let (Some(context), Some(filter)) = (context.as_ref(), view.filter.as_ref()) {
                rows.retain(|row| {
                    crate::agent_view_eval::matches_filter(
                        context,
                        &ClientAgentViewEntry::new(row),
                        filter,
                    )
                });
            }
            if !view.sort.is_empty() {
                rows.sort_by(|left, right| {
                    crate::agent_view_eval::compare_entries(
                        &ClientAgentViewEntry::new(left),
                        &ClientAgentViewEntry::new(right),
                        &view.sort,
                    )
                });
                order_pins(&mut rows);
                return rows;
            }
        }
        sort_aggregate_rows(&mut rows, sort);
        order_pins(&mut rows);
        return rows;
    }

    let mut rows = cached_endpoint_snapshots(endpoints)
        .flat_map(|endpoint| {
            super::agent_sidebar::ordered_agent_pane_ids(endpoint.snapshot, sort.unfolded(), None)
                .into_iter()
                .filter_map(move |pane_id| {
                    let agent = endpoint
                        .snapshot
                        .agents
                        .iter()
                        .find(|agent| agent.pane_id == pane_id)?;
                    Some(AggregateAgentRow {
                        recency: endpoint
                            .agent_recency
                            .get(&pane_id)
                            .copied()
                            .unwrap_or_default(),
                        endpoint,
                        agent,
                    })
                })
        })
        .collect::<Vec<_>>();
    sort_aggregate_rows(&mut rows, sort);
    order_pins(&mut rows);
    rows
}

fn order_pins(rows: &mut [AggregateAgentRow<'_>]) {
    if !rows
        .iter()
        .any(|row| super::pins::pane_pin(row.endpoint.snapshot, &row.agent.pane_id).is_some())
    {
        return;
    }
    rows.sort_by_key(|row| {
        let pin = super::pins::pane_pin(row.endpoint.snapshot, &row.agent.pane_id);
        (
            row.endpoint.endpoint_index,
            pin.is_none(),
            pin.unwrap_or(u64::MAX),
        )
    });
}

fn sort_aggregate_rows(rows: &mut [AggregateAgentRow<'_>], sort: super::agent_sidebar::AgentSort) {
    if sort.mode == crate::config::AgentPanelSortConfig::Priority {
        rows.sort_by_cached_key(|row| {
            (
                row.endpoint.stale(),
                super::state_presentation::agent_rank(
                    &sort.order,
                    row.endpoint.snapshot,
                    row.agent,
                ),
                std::cmp::Reverse(row.recency),
            )
        });
    }
}

struct ClientAgentViewEntry<'a> {
    endpoint_index: usize,
    snapshot: &'a ClientShellSnapshot,
    agent: &'a ClientShellAgent,
    seen: bool,
}

impl<'a> ClientAgentViewEntry<'a> {
    fn new(row: &AggregateAgentRow<'a>) -> Self {
        Self {
            endpoint_index: row.endpoint.endpoint_index,
            snapshot: row.endpoint.snapshot,
            agent: row.agent,
            seen: row.endpoint.agent_presentation.seen(row.agent),
        }
    }
}

impl crate::agent_view_eval::AgentViewEntry for ClientAgentViewEntry<'_> {
    fn scope(&self) -> usize {
        self.endpoint_index
    }

    fn status(&self) -> &'static str {
        status_text(self.agent.agent_status)
    }

    fn workspace_id(&self) -> Option<std::borrow::Cow<'_, str>> {
        Some(std::borrow::Cow::Borrowed(&self.agent.workspace_id))
    }

    fn tab_id(&self) -> Option<std::borrow::Cow<'_, str>> {
        Some(std::borrow::Cow::Borrowed(&self.agent.tab_id))
    }

    fn pane_id(&self) -> Option<std::borrow::Cow<'_, str>> {
        Some(std::borrow::Cow::Borrowed(&self.agent.pane_id))
    }

    fn agent(&self) -> Option<&str> {
        self.agent.agent.as_deref()
    }

    fn seen(&self) -> bool {
        self.seen
    }

    fn state_change_seq(&self) -> Option<u64> {
        Some(self.agent.state_change_seq)
    }

    fn token(&self, token: &str) -> Option<&str> {
        self.agent
            .tokens
            .iter()
            .find(|(name, _)| name == token)
            .map(|(_, value)| value.as_str())
    }

    fn workspace_order(&self) -> Option<u64> {
        self.snapshot
            .workspaces
            .iter()
            .position(|workspace| workspace.workspace_id == self.agent.workspace_id)
            .map(|index| index as u64)
    }

    fn tab_order(&self) -> Option<u64> {
        self.snapshot
            .tabs
            .iter()
            .find(|tab| tab.tab_id == self.agent.tab_id)
            .map(|tab| tab.number as u64)
    }

    fn pane_order(&self) -> Option<u64> {
        let suffix = self
            .agent
            .pane_id
            .strip_prefix(&self.agent.workspace_id)?
            .strip_prefix(":p")?;
        crate::workspace::decode_public_number(suffix).map(|number| number as u64)
    }

    fn attention(&self) -> u64 {
        u64::from(status_priority(self.agent.agent_status))
    }
}

pub(super) fn online_agent_targets(
    endpoints: &[ClientShellEndpoint],
    active_endpoint_id: &ClientEndpointId,
    sort: impl Into<super::agent_sidebar::AgentSort>,
    motion: Option<&super::sort_motion::SortMotion>,
) -> Vec<AggregateAgentTarget> {
    aggregate_agent_rows(endpoints, active_endpoint_id, sort, motion)
        .into_iter()
        .filter(|row| !row.endpoint.stale())
        .map(|row| AggregateAgentTarget {
            endpoint_id: row.endpoint.endpoint_id.clone(),
            pane_id: row.agent.pane_id.clone(),
        })
        .collect()
}

/// How well a space matches a search by its own name or branch.
pub(super) fn space_quality(query: &str, workspace: &ClientShellWorkspace) -> Option<f64> {
    quality(
        query,
        &[
            Field {
                text: &workspace.label,
                kind: FieldKind::Name,
            },
            Field {
                text: workspace.branch.as_deref().unwrap_or_default(),
                kind: FieldKind::Title,
            },
        ],
    )
}

/// How well a pane matches a search. `label` is the name its row shows.
pub(super) fn pane_quality(
    query: &str,
    label: &str,
    tab: &ClientShellTab,
    pane: &ClientShellPane,
    agent: Option<&ClientShellAgent>,
) -> Option<f64> {
    fn text(value: Option<&String>) -> &str {
        value.map_or("", String::as_str)
    }
    let field = |text, kind| Field { text, kind };
    let named_tab = tab_name(tab).is_some();
    quality(
        query,
        &[
            // A pane without an agent has a title, not a name.
            field(
                text(agent.and_then(|agent| pane.label.as_ref().or(agent.name.as_ref()))),
                FieldKind::Name,
            ),
            field(label, FieldKind::Title),
            field(text(agent.and_then(agent_title)), FieldKind::Title),
            field(
                text(agent.and_then(|agent| agent.agent.as_ref())),
                FieldKind::Title,
            ),
            field(
                text(agent.and_then(|agent| agent.display_agent.as_ref())),
                FieldKind::Title,
            ),
            field(
                &tab.label,
                if named_tab {
                    FieldKind::Title
                } else {
                    FieldKind::Detail
                },
            ),
            field(text(pane.foreground_cwd.as_ref()), FieldKind::Detail),
            field(text(pane.cwd.as_ref()), FieldKind::Detail),
            field(&pane.pane_id, FieldKind::Detail),
        ],
    )
}

fn agent_title(agent: &ClientShellAgent) -> Option<&String> {
    agent
        .title
        .as_ref()
        .or(agent.terminal_title_stripped.as_ref())
}

/// The name a tab was given; `None` for its plain number.
fn tab_name(tab: &ClientShellTab) -> Option<&str> {
    (tab.custom_label || tab.label.parse::<usize>().is_err()).then_some(tab.label.as_str())
}

pub(super) fn navigator_rows(
    endpoints: &[ClientShellEndpoint],
    active_endpoint_id: &ClientEndpointId,
    navigator: &ClientNavigatorOverlay,
) -> Vec<ClientNavigatorRow> {
    let (states, words) = StateWords::split(&navigator.query);
    let query = words.as_str();
    let filter = |status| match navigator.filter {
        Some(ClientNavigatorFilter::Blocked) => status == crate::api::schema::AgentStatus::Blocked,
        Some(ClientNavigatorFilter::Working) => status == crate::api::schema::AgentStatus::Working,
        Some(ClientNavigatorFilter::Idle) => status == crate::api::schema::AgentStatus::Idle,
        Some(ClientNavigatorFilter::Done) => status == crate::api::schema::AgentStatus::Done,
        None => true,
    };
    let searching = !query.is_empty();
    let filtering = navigator.filter.is_some() || states.any() || searching;
    // The link picker offers only the active server's panes: a todo links
    // within the server it lives on.
    let linking = navigator.purpose == ClientNavigatorPurpose::TodoLink;
    let own_pane = navigator
        .suspended_todo_edit
        .as_ref()
        .map(|edit| edit.pane_id.as_str());
    let federated = endpoints.len() > 1 && !linking;
    let depth_offset = u8::from(federated);
    let mut rows = Vec::new();
    if linking {
        rows.push(ClientNavigatorRow {
            depth: 0,
            label: "no link".to_owned(),
            meta: String::new(),
            detail: "leave this todo with no link".to_owned(),
            status: Some(crate::api::schema::AgentStatus::Unknown),
            status_text: "clear".to_owned(),
            stale: false,
            current: false,
            icon: None,
            agent: false,
            score: 0.0,
            target: ClientNavigatorTarget::ClearLink,
        });
    }

    // As in the merged list: one space with a look keeps the slot for all.
    let reserve_icon = endpoints
        .iter()
        .filter(|endpoint| !linking || endpoint.endpoint_id == *active_endpoint_id)
        .filter_map(|endpoint| endpoint.snapshot.as_deref())
        .any(render::sidebar::has_space_appearance);
    for endpoint in endpoints {
        let stale = endpoint.status != ClientEndpointStatus::Online;
        if linking && (stale || endpoint.endpoint_id != *active_endpoint_id) {
            continue;
        }
        let endpoint_query_matches = searching
            && quality(
                query,
                &[Field {
                    text: &endpoint.label,
                    kind: FieldKind::Title,
                }],
            )
            .is_some();
        // Each space's rows, with the space's score in the search: the best
        // of its own and its panes'. Equal scores keep the sidebar order.
        let mut workspace_groups: Vec<(f64, Vec<ClientNavigatorRow>)> = Vec::new();
        if let Some(snapshot) = endpoint.snapshot.as_deref() {
            let agents = snapshot
                .agents
                .iter()
                .map(|agent| (agent.pane_id.as_str(), agent))
                .collect::<HashMap<_, _>>();
            // Build endpoint-local indexes once. Walk each bucket in snapshot
            // order so interleaved input and overlapping IDs on other endpoints
            // retain their existing navigation order and targets.
            let mut tabs_by_workspace = HashMap::new();
            for tab in &snapshot.tabs {
                tabs_by_workspace
                    .entry(tab.workspace_id.as_str())
                    .or_insert_with(Vec::new)
                    .push(tab);
            }
            let mut panes_by_tab = HashMap::new();
            for pane in &snapshot.panes {
                panes_by_tab
                    .entry(pane.tab_id.as_str())
                    .or_insert_with(Vec::new)
                    .push(pane);
            }
            for workspace in &snapshot.workspaces {
                let own_quality = space_quality(query, workspace);
                let workspace_matches = endpoint_query_matches || own_quality.is_some();
                let own_score = own_quality.filter(|_| searching).map_or(0.0, |quality| {
                    let key = UseKey::space(&endpoint.endpoint_id, &workspace.workspace_id);
                    score(quality, navigator.search_use.boost(query, &key))
                });
                let mut best = own_score;
                let mut children = Vec::new();
                let workspace_tabs = tabs_by_workspace
                    .get(workspace.workspace_id.as_str())
                    .map(Vec::as_slice)
                    .unwrap_or_default();
                let multiple_tabs = workspace_tabs.len() > 1;
                for tab in workspace_tabs {
                    let tab_panes = panes_by_tab
                        .get(tab.tab_id.as_str())
                        .map(Vec::as_slice)
                        .unwrap_or_default();
                    for (index, pane) in tab_panes.iter().enumerate() {
                        if own_pane == Some(pane.pane_id.as_str()) {
                            continue;
                        }
                        let agent = agents.get(pane.pane_id.as_str()).copied();
                        let status = agent
                            .map_or(crate::api::schema::AgentStatus::Unknown, |agent| {
                                agent.agent_status
                            });
                        let agent_kind = agent.and_then(|agent| {
                            agent.agent.as_deref().or(agent.display_agent.as_deref())
                        });
                        let name = pane
                            .label
                            .as_deref()
                            .or_else(|| agent.and_then(|agent| agent.name.as_deref()));
                        let title = agent.and_then(agent_title).map(String::as_str);
                        let tab_name = tab_name(tab);
                        let label = if tab_panes.len() == 1 {
                            match name.or(tab_name).or(title) {
                                Some(label) => label.to_owned(),
                                None if multiple_tabs => {
                                    format!("{} · {}", agent_kind.unwrap_or("terminal"), tab.label)
                                }
                                None => workspace.label.clone(),
                            }
                        } else {
                            let pane_name = name.or(title).or(agent_kind).unwrap_or("terminal");
                            match tab_name {
                                Some(tab_name) if tab_name != pane_name => {
                                    format!("{tab_name} · {pane_name} · {}", index + 1)
                                }
                                _ => format!("{pane_name} · {}", index + 1),
                            }
                        };
                        let meta = pane
                            .foreground_cwd
                            .as_deref()
                            .or(pane.cwd.as_deref())
                            .unwrap_or_default();
                        let admitted = !states.any()
                            || agent.is_some()
                                && states.admit(
                                    status,
                                    Background::from_snapshot(snapshot, &pane.pane_id),
                                );
                        if !filter(status) || !admitted {
                            continue;
                        }
                        let pane_quality = pane_quality(query, &label, tab, pane, agent);
                        if workspace_matches || pane_quality.is_some() {
                            let pane_score =
                                pane_quality.filter(|_| searching).map_or(0.0, |quality| {
                                    let key = UseKey::pane(&endpoint.endpoint_id, &pane.pane_id);
                                    score(quality, navigator.search_use.boost(query, &key))
                                });
                            best = best.max(pane_score);
                            children.push(ClientNavigatorRow {
                                depth: 1 + depth_offset,
                                label,
                                meta: meta.to_owned(),
                                detail: format!(
                                    "{} / {} / {}",
                                    workspace.label, tab.label, pane.pane_id
                                ),
                                status: Some(status),
                                status_text: match agent_kind {
                                    Some(agent) => {
                                        format!("{agent} · {}", super::status_text(status))
                                    }
                                    None => "shell".to_owned(),
                                },
                                stale,
                                current: endpoint.endpoint_id == *active_endpoint_id
                                    && snapshot.focused_pane_id.as_deref() == Some(&pane.pane_id),
                                icon: None,
                                agent: agent.is_some(),
                                score: pane_score,
                                target: ClientNavigatorTarget::Pane {
                                    endpoint_id: endpoint.endpoint_id.clone(),
                                    pane_id: pane.pane_id.clone(),
                                },
                            });
                        }
                    }
                }
                if !filtering
                    || !children.is_empty()
                    || (navigator.filter.is_none()
                        && !states.any()
                        && searching
                        && workspace_matches)
                {
                    let mut group = vec![ClientNavigatorRow {
                        depth: depth_offset,
                        label: workspace.label.clone(),
                        meta: workspace.branch.clone().unwrap_or_default(),
                        detail: workspace.new_workspace_cwd.clone(),
                        status: None,
                        status_text: String::new(),
                        stale,
                        current: false,
                        icon: render::sidebar::space_icon(
                            snapshot,
                            &workspace.workspace_id,
                            reserve_icon,
                        )
                        .map(|icon| (icon.glyph.to_owned(), icon.color)),
                        agent: false,
                        score: own_score,
                        target: ClientNavigatorTarget::Workspace {
                            endpoint_id: endpoint.endpoint_id.clone(),
                            workspace_id: workspace.workspace_id.clone(),
                        },
                    }];
                    group.extend(children);
                    workspace_groups.push((best, group));
                }
            }
        }
        if searching {
            workspace_groups.sort_by(|(left, _), (right, _)| right.total_cmp(left));
        }
        let endpoint_rows = workspace_groups
            .into_iter()
            .flat_map(|(_, group)| group)
            .collect::<Vec<_>>();
        if !filtering || endpoint_query_matches && !states.any() || !endpoint_rows.is_empty() {
            if federated {
                rows.push(ClientNavigatorRow {
                    depth: 0,
                    label: endpoint.label.to_owned(),
                    meta: String::new(),
                    detail: String::new(),
                    status: None,
                    status_text: String::new(),
                    stale,
                    current: false,
                    icon: None,
                    agent: false,
                    score: 0.0,
                    target: ClientNavigatorTarget::Machine {
                        endpoint_id: endpoint.endpoint_id.clone(),
                    },
                });
            }
            rows.extend(endpoint_rows);
        }
    }
    rows
}

pub(super) fn navigator_selected_index(
    rows: &[ClientNavigatorRow],
    navigator: &ClientNavigatorOverlay,
) -> Option<usize> {
    if let Some(target) = navigator.selected.as_ref() {
        return rows.iter().position(|row| row.target == *target);
    }
    // The best match, as in the sidebar search; the first of equals. A machine
    // that is not online cannot be gone to, and a link needs a pane, as does
    // who asks for a state.
    let panes_only = navigator.purpose == ClientNavigatorPurpose::TodoLink
        || StateWords::split(&navigator.query).0.any();
    let is_pane =
        |row: &ClientNavigatorRow| matches!(row.target, ClientNavigatorTarget::Pane { .. });
    let mut best: Option<(usize, f64)> = None;
    for (index, row) in rows.iter().enumerate() {
        if row.score > best.map_or(0.0, |(_, score)| score)
            && !row.stale
            && (is_pane(row) || !panes_only)
        {
            best = Some((index, row.score));
        }
    }
    best.map(|(index, _)| index)
        .or_else(|| rows.iter().position(is_pane))
        .or_else(|| (!rows.is_empty()).then_some(0))
}

pub(super) fn selected_navigator_target(
    rows: &[ClientNavigatorRow],
    navigator: &ClientNavigatorOverlay,
) -> Option<ClientNavigatorTarget> {
    navigator_selected_index(rows, navigator).map(|index| rows[index].target.clone())
}

/// Every pane the navigator offers with no query or chip: the count its
/// search row shows, which stays put while the list narrows.
pub(super) fn navigator_pane_count(
    endpoints: &[ClientShellEndpoint],
    active_endpoint_id: &ClientEndpointId,
    navigator: &ClientNavigatorOverlay,
) -> usize {
    let linking = navigator.purpose == ClientNavigatorPurpose::TodoLink;
    let own_pane = navigator
        .suspended_todo_edit
        .as_ref()
        .map(|edit| edit.pane_id.as_str());
    endpoints
        .iter()
        .filter(|endpoint| {
            !linking
                || (endpoint.status == ClientEndpointStatus::Online
                    && endpoint.endpoint_id == *active_endpoint_id)
        })
        .filter_map(|endpoint| endpoint.snapshot.as_deref())
        .flat_map(|snapshot| snapshot.panes.iter())
        .filter(|pane| own_pane != Some(pane.pane_id.as_str()))
        .count()
}
