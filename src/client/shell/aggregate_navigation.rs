//! The rows of the navigator popup, over every machine.

use super::search_rank::{quality, score, Field, FieldKind};
use super::search_use::UseKey;
use super::state_presentation::Background;
use super::state_words::StateWords;
use super::*;
use crate::protocol::{ClientShellAgent, ClientShellPane, ClientShellTab, ClientShellWorkspace};

/// What is left of the score of a pane that matches only together with its space. The
/// best of these (`search_use::PICK_BOOST` times a whole name) is below the least of
/// those that match alone, letters in a name.
const WITH_SPACE: f64 = 0.01;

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

/// How well a pane matches a search. `label` is the name its row shows. With a
/// `space`, a word can also be in the name or the branch of that.
pub(super) fn pane_quality(
    query: &str,
    space: Option<&ClientShellWorkspace>,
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
            field(space.map_or("", |space| &space.label), FieldKind::Name),
            field(
                text(space.and_then(|space| space.branch.as_ref())),
                FieldKind::Title,
            ),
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
                let mut with_space_only = Vec::new();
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
                        let quality = |space| pane_quality(query, space, &label, tab, pane, agent);
                        let alone = quality(None);
                        let pane_quality = alone.or_else(|| {
                            let space = (!workspace_matches).then_some(workspace)?;
                            Some(quality(Some(space))? * WITH_SPACE)
                        });
                        if workspace_matches || pane_quality.is_some() {
                            let pane_score =
                                pane_quality.filter(|_| searching).map_or(0.0, |quality| {
                                    let key = UseKey::pane(&endpoint.endpoint_id, &pane.pane_id);
                                    score(quality, navigator.search_use.boost(query, &key))
                                });
                            best = best.max(pane_score);
                            let rows = if workspace_matches || alone.is_some() {
                                &mut children
                            } else {
                                &mut with_space_only
                            };
                            rows.push(ClientNavigatorRow {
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
                children.append(&mut with_space_only);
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
