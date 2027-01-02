//! A remote link that closed while this client was dormant comes back without
//! a notice (fork issue 337).
//!
//! A dormant client sends nothing to its remote machines (fork issue 260), and
//! a saved machine's far bridge exits after a minute with no bytes either way
//! (`platform::remote_bridge`), so a dormant link closes on its own. Such a loss
//! keeps the endpoint's status and last picture, logs at info, and leaves the
//! reconnect to the next input or focus. Input that arrives before the link
//! takes input again is held and delivered in order. A reconnect that really
//! fails shows the usual error. A loss while not dormant is unchanged.
//! (fork issue 337)

use super::*;

/// What decides whether a transport failure is a dormant link closing.
#[derive(Clone, Copy)]
pub(super) struct DormantLinkPolicy<'a> {
    /// The client's remotes are dormant now.
    pub(super) dormant: bool,
    /// The client reconnects Local itself (it has other machines).
    pub(super) federated: bool,
    /// For a `herdr --remote` client whose server takes a fresh surface: the
    /// forwarded socket Local reconnects through. Its launcher opens a new ssh
    /// for every connection to it.
    pub(super) remote_local: Option<&'a std::path::Path>,
}

/// A timer turn of the dormancy clock: after a while with no input, remotes
/// get no pings and no reconnects (fork issue 260).
#[cfg(unix)]
pub(super) fn tick_remote_dormancy(
    input_clock: &mut endpoint::InputClock,
    supervisors: &mut endpoint::EndpointSupervisors,
    endpoints: &mut endpoint::EndpointRegistry,
    now: std::time::Instant,
) {
    if input_clock.tick(now) == endpoint::Dormancy::Slept {
        info!("no input for a while: remote endpoints dormant (no pings, no reconnects)");
        supervisors.set_remotes_dormant(true, now);
        endpoints.set_remotes_dormant(true, now);
    }
}

/// Input, or the host's focus coming back, wakes the remotes. A link that closed while
/// dormant may still wait in the failures the timer drains; it is drained first, with the
/// remotes still dormant, so it is lost quietly and this input is held for it instead of
/// being dropped and the loss shown.
#[cfg(unix)]
#[allow(clippy::too_many_arguments)] // the client loop's own state, borrowed as it is
pub(super) fn wake_remotes(
    state: &mut ClientState,
    endpoints: &mut endpoint::EndpointRegistry,
    endpoint_commands: &mut endpoint_commands::EndpointCommands,
    supervisors: &mut endpoint::EndpointSupervisors,
    pending_activation: &mut Option<endpoint::PendingEndpointActivation>,
    input_clock: &mut endpoint::InputClock,
    presence: &mut crate::core_machine::presence::ClientPresence,
    now: std::time::Instant,
    person: bool,
    policy: DormantLinkPolicy<'_>,
    host_mouse_capture_active: &std::sync::atomic::AtomicBool,
    host_sgr_pixels_active: &std::sync::atomic::AtomicBool,
) -> Result<(), ClientError> {
    if input_clock.is_dormant() {
        handle_transport_failures(
            state,
            endpoints,
            endpoint_commands,
            supervisors,
            pending_activation,
            now,
            &DormantLinkPolicy {
                dormant: true,
                ..policy
            },
            host_mouse_capture_active,
            host_sgr_pixels_active,
        )?;
    }
    wake_remotes_on_input(input_clock, presence, supervisors, endpoints, now, person);
    Ok(())
}

/// Handles every transport failure recorded since the last turn: a dormant
/// link closing is quiet; any other loss shows its notice and reconnects, or,
/// for Local of a client with no other machines, ends the client.
#[allow(clippy::too_many_arguments)] // the client loop's own state, borrowed as it is
pub(super) fn handle_transport_failures(
    state: &mut ClientState,
    endpoints: &mut endpoint::EndpointRegistry,
    endpoint_commands: &mut endpoint_commands::EndpointCommands,
    supervisors: &mut endpoint::EndpointSupervisors,
    pending_activation: &mut Option<endpoint::PendingEndpointActivation>,
    now: std::time::Instant,
    policy: &DormantLinkPolicy<'_>,
    host_mouse_capture_active: &std::sync::atomic::AtomicBool,
    host_sgr_pixels_active: &std::sync::atomic::AtomicBool,
) -> Result<(), ClientError> {
    for failure in endpoints.take_failures() {
        if endpoints.connection(&failure.endpoint_id).is_some()
            && !endpoints.accepts(&failure.endpoint_id, failure.generation)
        {
            continue;
        }
        if lose_dormant_link_quietly(
            state,
            endpoint_commands,
            supervisors,
            pending_activation.as_ref(),
            &failure,
            now,
            policy,
        ) {
            continue;
        }
        warn!(
            endpoint = %failure.endpoint_id.storage_key(),
            error = %failure.message,
            "endpoint transport failed"
        );
        if !policy.federated && failure.endpoint_id.is_local() {
            return Err(ClientError::ConnectionLost(io::Error::new(
                failure.kind,
                failure.message,
            )));
        }
        if handle_endpoint_disconnect(
            state,
            endpoints,
            endpoint_commands,
            supervisors,
            pending_activation,
            &failure.endpoint_id,
            failure.generation,
            now,
            &format!("{}; reconnecting", failure.message),
        ) {
            clear_endpoint_host_effects(state, host_mouse_capture_active, host_sgr_pixels_active);
        }
        if let Some(shell) = state.shell.as_mut().filter(|_| failure.typing_unanswered) {
            shell.typed_into_a_loss(&failure.endpoint_id);
        }
        if failure.image_on_its_way {
            clipboard_images::present_image_failure(
                state,
                &failure.endpoint_id,
                "The connection was lost while the picture was on its way. Paste it again when the machine is back.".into(),
            );
        }
    }
    Ok(())
}

/// Absorbs `failure` without a notice when it is a remote link that closed
/// while dormant: the reconnect waits for the next input, as every dormant
/// reconnect does, and the shell keeps the endpoint's status and picture.
/// Returns false, changing nothing, for any other failure.
pub(super) fn lose_dormant_link_quietly(
    state: &mut ClientState,
    endpoint_commands: &mut endpoint_commands::EndpointCommands,
    supervisors: &mut endpoint::EndpointSupervisors,
    pending_activation: Option<&endpoint::PendingEndpointActivation>,
    failure: &endpoint::EndpointTransportFailure,
    now: std::time::Instant,
    policy: &DormantLinkPolicy<'_>,
) -> bool {
    let endpoint_id = &failure.endpoint_id;
    if !policy.dormant
        || !supervisors.endpoint_reaches_remote(endpoint_id)
        || pending_activation.is_some_and(|pending| pending.involves_endpoint(endpoint_id))
    {
        return false;
    }
    if endpoint_id.is_local() && !policy.federated {
        let Some(path) = policy.remote_local else {
            return false;
        };
        // Until now this client had no Local reconnect: a lost Local ended it.
        supervisors.add_local(path.to_path_buf(), Some(failure.generation), now);
    }
    info!(
        endpoint = %endpoint_id.storage_key(),
        error = %failure.message,
        "remote link closed while dormant; it reconnects quietly on the next input"
    );
    supervisors.disconnected(endpoint_id, failure.generation, now);
    #[cfg(unix)]
    state.retire_endpoint_graphics(endpoint_id, failure.generation);
    let cancelled = endpoint_commands.disconnect(endpoint_id);
    if let Some(shell) = state.shell.as_mut() {
        for request_id in cancelled {
            shell.cancel_endpoint_request(&request_id);
        }
        shell.forget_endpoint_requests(endpoint_id);
    }
    // The screen keeps what it showed: input typed at it goes to that program or nowhere.
    let typed_at = state
        .shell
        .as_ref()
        .and_then(|shell| shell.endpoint_input_target(endpoint_id));
    state.quiet_links.lose(endpoint_id, typed_at);
    true
}

/// Holds `request` when it is input for the active endpoint and that
/// endpoint's link is quietly away. Returns whether it was held.
pub(super) fn hold_for_quiet_link(
    state: &mut ClientState,
    endpoints: &endpoint::EndpointRegistry,
    request: &ClientMessage,
) -> bool {
    let endpoint_id = endpoints.active_id();
    if !state.quiet_links.is_lost(endpoint_id) {
        return false;
    }
    state.quiet_links.hold(endpoint_id, request.clone())
}

/// Ends the quiet episode of every endpoint that is back: the active one once
/// it takes input again (its held input is delivered, oldest first), any
/// other as soon as it is connected. `activation_pending` holds the active
/// one while its surface activation runs or is about to.
///
/// A held message the endpoint does not take ends the delivery there, in order: the rest is
/// dropped (a paste must not reach the pane as a fragment) and the failure the registry
/// recorded takes the usual per-endpoint path, which shows it. Other endpoints are untouched.
pub(super) fn settle_quiet_links(
    state: &mut ClientState,
    endpoints: &mut endpoint::EndpointRegistry,
    activation_pending: bool,
) {
    if !state.quiet_links.any_lost() {
        return;
    }
    for endpoint_id in state.quiet_links.lost() {
        let Some(generation) = endpoints
            .connection(&endpoint_id)
            .map(|connection| connection.generation)
        else {
            continue;
        };
        if endpoints.active_id() != &endpoint_id {
            state.quiet_links.give_up(&endpoint_id);
            continue;
        }
        if activation_pending {
            continue;
        }
        // Online on this connection's own snapshot, not the one kept from before the loss.
        let online = state.shell.as_ref().is_none_or(|shell| {
            shell.endpoint_is_online(&endpoint_id)
                && shell
                    .endpoint_snapshot_identity(&endpoint_id, generation)
                    .is_some()
        });
        if endpoints.active_surface_available() && online {
            let now_at = state
                .shell
                .as_ref()
                .and_then(|shell| shell.endpoint_input_target(&endpoint_id));
            match state.quiet_links.rejoined(&endpoint_id, now_at.as_ref()) {
                endpoint::Rejoin::Deliver(held) => {
                    info!(
                        endpoint = %endpoint_id.storage_key(),
                        held = held.len(),
                        "remote link is back after dormancy"
                    );
                    for message in held {
                        if endpoints.send_to(&endpoint_id, &message)
                            != endpoint::EndpointSendOutcome::Sent
                        {
                            break;
                        }
                    }
                }
                dropped => drop_held_input(state, &endpoint_id, &dropped),
            }
            // A full redraw: anything another process wrote meanwhile is gone.
            state.request_repaint();
            if let Some(frame) = state
                .shell
                .as_mut()
                .and_then(|shell| shell.compose(state.reported_size.0, state.reported_size.1))
            {
                state.present_frame(frame);
            }
        } else if state.shell.as_ref().is_some_and(|shell| {
            shell
                .endpoint_snapshot_identity(&endpoint_id, generation)
                .is_some()
        }) {
            // Metadata arrived and no activation runs: it ended without
            // giving input back (its own path reports why).
            state.quiet_links.give_up(&endpoint_id);
        }
    }
}

/// The input held for `endpoint_id` would reach another program than the one it was typed
/// at, so it was dropped: say so, once, and why.
fn drop_held_input(
    state: &mut ClientState,
    endpoint_id: &endpoint::ClientEndpointId,
    rejoin: &endpoint::Rejoin,
) {
    warn!(
        endpoint = %endpoint_id.storage_key(),
        ?rejoin,
        "remote link is back after dormancy on another program; held input dropped"
    );
    if let Some(shell) = state.shell.as_mut() {
        let label = shell.endpoint_label(endpoint_id);
        let message = held_input_dropped_notice(label, rejoin);
        shell.receive_held_input_dropped(message);
    }
}

/// What the notice for dropped held input says.
fn held_input_dropped_notice(label: &str, rejoin: &endpoint::Rejoin) -> String {
    match rejoin {
        endpoint::Rejoin::PaneReplaced => format!(
            "{label}: the pane started again while the link was away; the keys typed meanwhile were not sent"
        ),
        endpoint::Rejoin::Unknown => format!(
            "{label}: could not be checked against the screen after the link was away; the keys typed meanwhile were not sent"
        ),
        _ => format!(
            "{label} restarted while the link was away; the keys typed meanwhile were not sent"
        ),
    }
}

/// An endpoint supervisor reported `status` for `endpoint_id`'s `generation`:
/// the client loop's whole answer to it. A report for a stale generation is
/// ignored. Returns `Err` when the tab must end: a Local that refused this
/// client after a live handoff (it follows the server's build), or a quiet
/// Local link whose reconnect failed in a client that does not reconnect Local
/// itself.
#[allow(clippy::too_many_arguments)] // the client loop's own state, borrowed as it is
pub(super) fn handle_endpoint_status(
    state: &mut ClientState,
    supervisors: &mut endpoint::EndpointSupervisors,
    endpoint_id: endpoint::ClientEndpointId,
    generation: u64,
    status: endpoint::ClientEndpointStatus,
    message: String,
    now: std::time::Instant,
    federated: bool,
    local_handed_off: bool,
) -> Result<(), ClientError> {
    if !supervisors.record_status(&endpoint_id, generation, status, now) {
        return Ok(());
    }
    if handoff::federated_local_follows_handoff(endpoint_id.is_local(), status, local_handed_off) {
        warn!(error = %message, "Local refused this client after a live handoff; following the server's build");
        return Err(handoff::federated_handoff_exit());
    }
    if end_quiet_link_on_failure(state, &endpoint_id, now) {
        warn!(endpoint = %endpoint_id.storage_key(), generation, error = %message, "reconnect after dormancy failed");
        if !federated && endpoint_id.is_local() {
            // As a lost Local without the quiet reconnect: the tab ends.
            return Err(ClientError::ConnectionLost(io::Error::other(message)));
        }
    }
    if status == endpoint::ClientEndpointStatus::Attention {
        warn!(endpoint = %endpoint_id.storage_key(), generation, error = %message, "endpoint needs attention");
    }
    present_endpoint_connection_failure(state, &endpoint_id, status, message, now);
    Ok(())
}

/// A connection attempt for `endpoint_id` failed. When its link was quietly
/// away, shows what the loss would have shown, so the failure reads as it
/// does today. Returns whether the link was quietly away.
pub(super) fn end_quiet_link_on_failure(
    state: &mut ClientState,
    endpoint_id: &endpoint::ClientEndpointId,
    now: std::time::Instant,
) -> bool {
    if !state.quiet_links.give_up(endpoint_id) {
        return false;
    }
    state.quiet_links.drop_activation(endpoint_id);
    let notice = state.shell.as_mut().and_then(|shell| {
        let active = shell.endpoint_is_active(endpoint_id);
        shell.mark_endpoint_disconnected_at(endpoint_id, now);
        active.then(|| {
            format!(
                "{} connection was lost; reconnecting",
                shell.endpoint_label(endpoint_id)
            )
        })
    });
    if let Some(notice) = notice {
        present_handoff_unavailable(state, notice, Some(endpoint_id));
    }
    true
}

/// An activation request for an endpoint whose link is quietly away and not back yet: it
/// cannot start. It is held, with its target (a workspace, tab or pane picked in the
/// navigator), and the endpoint is activated on that target once it is back. Returns
/// whether it was held; any other request replaces a held one.
pub(super) fn hold_activation_for_quiet_link(
    state: &mut ClientState,
    endpoints: &endpoint::EndpointRegistry,
    endpoint_id: &endpoint::ClientEndpointId,
    target: &Option<shell::ClientEndpointFocusTarget>,
) -> bool {
    let waits =
        state.quiet_links.is_lost(endpoint_id) && endpoints.connection(endpoint_id).is_none();
    state
        .quiet_links
        .hold_activation(waits.then(|| endpoint::EndpointActivationIntent {
            endpoint_id: endpoint_id.clone(),
            target: target.clone(),
        }));
    waits
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unchecked_rejoin_does_not_claim_a_restart() {
        let unknown = held_input_dropped_notice("Build", &endpoint::Rejoin::Unknown);
        assert!(!unknown.contains("restarted"), "{unknown}");
        assert!(unknown.contains("could not be checked"), "{unknown}");
        assert!(
            unknown.contains("keys typed meanwhile were not sent"),
            "{unknown}"
        );
        let restarted = held_input_dropped_notice("Build", &endpoint::Rejoin::Restarted);
        assert!(restarted.contains("restarted"), "{restarted}");
    }
}
