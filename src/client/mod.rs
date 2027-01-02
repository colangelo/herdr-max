//! Thin client mode — connects to the server's client socket.
//!
//! The client:
//! - Connects to `herdr-client.sock`, sends TerminalHello with terminal size and protocol version
//! - Sets up the real terminal (raw mode, mouse capture, keyboard enhancements)
//! - Receives Frame messages and blits them to the terminal (diff against last frame)
//! - Reads stdin events (keystrokes, mouse, paste) and sends them as ClientMessage::Input
//! - Detects terminal resize and sends ClientMessage::Resize
//! - Restores terminal on exit (normal or error)
//! - Handles ServerShutdown gracefully (clean exit, informative message to stderr)
//! - Handles server unreachable (clear error screen, not blank/hang)
//! - Forwards OSC 52 clipboard writes from server to its own stdout
//! - Displays sound/toast notifications forwarded from server

mod attach;
mod catalog_reload;
mod clipboard_forwarding;
mod clipboard_images;
mod config_reload;
#[cfg(unix)]
mod direct_graphics;
pub(crate) mod endpoint;
mod endpoint_commands;
#[cfg(unix)]
pub(crate) use endpoint_commands::ENDPOINT_COMMAND_TIMEOUT;
mod errors;
mod events;
mod frame_output;
#[cfg(test)]
mod frame_output_tests;
mod handoff;
mod handshake;
mod image_files;
mod input;
#[cfg(unix)]
mod input_counts;
mod loop_config;
mod machine_setup;
mod notifications;
mod own_config;
mod paste_hold;
mod quiet_reconnect;
mod reexec;
mod rex_resume;
mod shell;
mod shell_runtime;
mod startup;
mod state;
mod terminal_geometry;
mod terminal_sessions;
mod terminal_setup;
mod timer;
mod transport;

#[cfg(test)]
use clipboard_forwarding::decode_clipboard_payload;
use clipboard_forwarding::forward_clipboard;
#[cfg(test)]
use config_reload::reload_local_client_config;
use config_reload::{apply_reload, init_logging};
use events::ClientLoopEvent;
use loop_config::ClientLoopConfig;
use quiet_reconnect::*;
use shell_runtime::*;
use state::ClientState;
#[cfg(unix)]
use state::RetiredDirectGraphicsMatch;
use transport::*;

pub use rex_resume::capture_token_from_env as capture_rex_resume_token;
pub(crate) use rex_resume::report_remote_launch as report_remote_resume;
#[cfg(test)]
pub(crate) use shell::{ClientShellConfig, ClientShellState};
pub use startup::{run_client, run_terminal_attach};
pub use terminal_sessions::{run_terminal_session_control, run_terminal_session_observe};

#[cfg(not(windows))]
use terminal_geometry::query_host_terminal_appearance;
#[cfg(test)]
use terminal_geometry::{
    cell_size_fallback, current_terminal_geometry_with, ioctl_cell_size, pack_cell_size,
    resize_report_required, should_query_host_cell_size, write_host_cell_size_query,
    write_host_terminal_appearance_query, write_host_terminal_theme_query,
};
use terminal_geometry::{
    host_cell_size_query_required, initial_terminal_geometry, query_host_cell_size,
    query_host_terminal_theme, resize_poll_loop,
};
#[cfg(unix)]
use terminal_geometry::{reported_cell_size_from_events, store_reported_cell_size};
use terminal_setup::{
    effective_mouse_capture, effective_sgr_pixel_mouse, set_mouse_capture,
    setup_direct_attach_terminal, setup_terminal, should_draw_host_cursor, TerminalGuard,
};

/// Keys, text, paste or mouse: input from the person at this client.
#[cfg(unix)]
fn events_are_user_input(events: &[crate::raw_input::RawInputEvent]) -> bool {
    events.iter().any(|event| {
        matches!(
            event,
            crate::raw_input::RawInputEvent::Key(_)
                | crate::raw_input::RawInputEvent::Text(_)
                | crate::raw_input::RawInputEvent::Paste(_)
                | crate::raw_input::RawInputEvent::Mouse(_)
        )
    })
}

/// Input, or the host terminal's focus coming back: the person is likely
/// about to type, so a dormant link starts its reconnect now and is usually
/// back before the first key (fork issue 337).
#[cfg(unix)]
fn events_wake_remotes(events: &[crate::raw_input::RawInputEvent]) -> bool {
    events_are_user_input(events)
        || events
            .iter()
            .any(|event| matches!(event, crate::raw_input::RawInputEvent::OuterFocusGained))
}

/// A person's act among the events, for a core machine lease (core-phase5
/// D3, review M7): a key, text, a paste, a click, a drag or a scroll; a bare
/// pointer motion is none (mouse capture reports it whenever the pointer
/// crosses the window).
#[cfg(unix)]
fn events_are_person_acts(events: &[crate::raw_input::RawInputEvent]) -> bool {
    events.iter().any(|event| match event {
        crate::raw_input::RawInputEvent::Key(_)
        | crate::raw_input::RawInputEvent::Text(_)
        | crate::raw_input::RawInputEvent::Paste(_) => true,
        crate::raw_input::RawInputEvent::Mouse(mouse) => {
            mouse.kind != crossterm::event::MouseEventKind::Moved
        }
        _ => false,
    })
}

/// Whether SGR mouse reports (`ESC [ < b ; x ; y M`) hold a person's act:
/// any report but a bare motion (motion bit 32 with no button, b & 3 == 3,
/// and no wheel bit 64). Bytes that are no such report count as an act.
#[cfg(unix)]
fn sgr_mouse_is_person_act(data: &[u8]) -> bool {
    let text = String::from_utf8_lossy(data);
    let reports: Vec<&str> = text.split("\x1b[<").skip(1).collect();
    if reports.is_empty() {
        return true;
    }
    reports.iter().any(|report| {
        match report.split(';').next().and_then(|b| b.parse::<u32>().ok()) {
            Some(b) => !(b & 32 != 0 && b & 3 == 3 && b & 64 == 0),
            None => true,
        }
    })
}

/// User input restarts the dormancy wait; the first input after dormancy probes
/// live remotes and retries waiting reconnects at once (fork issue 260). A
/// person's act in it (`person`: not a bare pointer motion, review M7) renews
/// this client's core machine lease, at most once a minute and off this
/// thread (core-phase5 D3).
#[cfg(unix)]
fn wake_remotes_on_input(
    input_clock: &mut endpoint::InputClock,
    presence: &mut crate::core_machine::presence::ClientPresence,
    supervisors: &mut endpoint::EndpointSupervisors,
    write_stream: &mut endpoint::EndpointRegistry,
    now: std::time::Instant,
    person: bool,
) {
    if person {
        presence.input(now);
    }
    if input_clock.input(now) == endpoint::Dormancy::Woke {
        info!("input after dormancy: probing remote endpoints and retrying reconnects");
        supervisors.set_remotes_dormant(false, now);
        write_stream.set_remotes_dormant(false, now);
    }
}

fn refresh_host_mouse_capture(enabled: bool, sgr_pixels: bool) {
    if let Err(err) = set_mouse_capture(enabled, sgr_pixels) {
        warn!(err = %err, "failed to re-assert host mouse capture");
    }
}

fn refresh_host_keyboard_protocol(
    terminal_guard: &TerminalGuard,
    report_all_keys: bool,
    focus_reporting: bool,
) {
    if let Err(err) = terminal_guard.refresh_host_keyboard_protocol(
        &mut io::stdout(),
        report_all_keys,
        focus_reporting,
    ) {
        warn!(err = %err, "failed to re-assert host keyboard protocol");
    }
}

#[cfg(windows)]
use terminal_setup::is_ssh_session;
#[cfg(test)]
use terminal_setup::{
    should_enable_host_color_scheme_reports, windows_virtual_terminal_input_mode,
    windows_win32_input_mode_enabled, write_host_color_scheme_report_mode,
    write_terminal_restore_postlude,
};

#[cfg(unix)]
use attach::direct_attach_pixel_mouse;
use attach::AttachEscapeState;
#[cfg(unix)]
use attach::{write_attach_semantic_action, AttachInputAction};
use clipboard_images::{
    client_remote_image_paste_key, finish_image_paste, image_paste, images_go_to_another_machine,
    needs_this_clipboard,
};
#[cfg(windows)]
use clipboard_images::{image_path_from_client_events, should_bridge_clipboard_image_events};
#[cfg(unix)]
use clipboard_images::{image_path_from_terminal_drop, should_bridge_clipboard_image_paste};
pub use errors::ClientError;
#[cfg(test)]
use frame_output::{clear_received_kitty_graphics, kitty_graphics_image_ids};
use frame_output::{
    contains_kitty_graphics_bytes, record_received_kitty_graphics,
    write_encoded_frame_with_graphics,
};
pub(crate) use handshake::probe_endpoint_negotiation;
use handshake::{
    client_shell_keybinding_source, do_handshake, is_remote_client_process,
    HandshakePixelCapabilities,
};
#[cfg(test)]
use handshake::{
    direct_graphics_profile_values, handshake_read_timeout, REMOTE_HANDSHAKE_READ_TIMEOUT,
};
use notifications::{handle_notify, handle_shell_notification_effects};
#[cfg(test)]
use notifications::{handle_notify_with_notifiers, sound_from_notify_message};
#[cfg(test)]
use terminal_sessions::terminal_control_command_from_json;

#[cfg(unix)]
use std::collections::HashMap;
use std::io::{self, Write as _};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::Arc;
#[cfg(unix)]
use std::sync::Mutex;
use std::time::Duration;

use interprocess::local_socket::traits::Stream as _;
use interprocess::TryClone as _;
use tracing::{debug, info, warn};

use crate::ipc::LocalStream;
use crate::protocol::render_ansi;
use crate::protocol::{self, ClientMessage, ServerMessage, MAX_GRAPHICS_FRAME_SIZE};
#[cfg(test)]
use crate::protocol::{AttachScrollDirection, AttachScrollSource, NotifyKind};
use crate::server::socket_paths::client_socket_path;

/// The decoder for whichever optional surface encodings this connection negotiated.
fn negotiated_surface_decoder(
    negotiation: &endpoint::EndpointNegotiation,
) -> Option<protocol::surface_reuse::Decoder> {
    let reuse = negotiation.supports_capability(protocol::surface_reuse::CAPABILITY);
    let delta = negotiation.supports_capability(protocol::surface_delta::CAPABILITY);
    let scroll = negotiation.supports_capability(protocol::surface_scroll::CAPABILITY);
    (reuse || delta || scroll).then(|| protocol::surface_reuse::Decoder::new(delta, scroll))
}

fn run_client_with_mode(
    attach_request: Option<(String, bool)>,
    attach_escape: Option<AttachEscapeState>,
    log_message: &'static str,
    reconnecting: bool,
) -> io::Result<handoff::ClientExit> {
    init_logging();

    let own_config = own_config::OwnConfig::for_client(is_remote_client_process());
    let loaded_config = crate::config::Config::load();
    // Windows may not have virtual terminal processing enabled until the rendered
    // client initializes the terminal, so defer the host mouse reset to
    // `setup_terminal_with_capabilities` instead of emitting raw escapes early.
    #[cfg(not(windows))]
    crate::terminal_modes::clear_host_mouse_reporting(&mut io::stdout())?;
    let client_rendered_shell = attach_request.is_none();
    let socket_path = client_socket_path();
    let keybinding_source = client_shell_keybinding_source();
    let mut diagnostics = loaded_config.diagnostics.clone();
    let shell_config = client_rendered_shell.then(|| {
        let mut config = shell::ClientShellConfig::from_config(&loaded_config.config);
        let groups = crate::config::superspace_groups_path();
        diagnostics.extend(config.load_superspace_groups(groups));
        config
    });
    let startup_config_diagnostic =
        if keybinding_source == shell::ClientShellKeybindingSource::Endpoint {
            crate::config::config_diagnostic_summary_without_keybindings(&diagnostics)
        } else {
            crate::config::config_diagnostic_summary(&diagnostics)
        };
    let startup_config_diagnostic = reexec::with_update_notice(startup_config_diagnostic);
    #[cfg(unix)]
    crate::platform::daemon_reaper::adopt_inherited(
        std::env::var(crate::platform::daemon_reaper::SPAWNED_DAEMONS_ENV_VAR)
            .ok()
            .as_deref(),
    );
    let shell_config = shell_config.map(|config| {
        config
            .with_startup_config_diagnostic(startup_config_diagnostic)
            .with_startup_onboarding(loaded_config.config.should_show_onboarding())
            .with_keybinding_source(keybinding_source)
            .with_process_endpoint_preferences(&socket_path)
    });
    let mouse_capture = loaded_config.config.ui.mouse_capture;
    let mouse_scroll_lines = loaded_config.config.ui.mouse_scroll_lines();
    let redraw_on_focus_gained = loaded_config.config.ui.redraw_on_focus_gained;
    let host_cursor = loaded_config.config.ui.host_cursor;
    let remote_image_paste_key = client_remote_image_paste_key(&loaded_config.config);
    let kitty_graphics_enabled =
        loaded_config.config.kitty_graphics_enabled() && client_rendered_shell;
    let pixel_geometry_enabled = kitty_graphics_enabled || attach_escape.is_some();
    let endpoint_keybindings = shell_config
        .as_ref()
        .is_some_and(shell::ClientShellConfig::uses_endpoint_keybindings);
    let mut loop_config = ClientLoopConfig {
        sound_config: loaded_config.config.ui.sound,
        mouse_scroll_lines,
        redraw_on_focus_gained,
        host_cursor,
        kitty_graphics_enabled,
        pixel_geometry_enabled,
        pixel_geometry_fallback: kitty_graphics_enabled,
        mouse_capture_active: mouse_capture,
        host_escape_disambiguation_active: false,
        host_sgr_pixel_mouse: None,
        initial_host_input: Vec::new(),
        endpoint_keybindings,
        remote_image_paste_key,
        shell_config,
        own_config,
    };

    crate::logging::startup("client");
    info!(path = %socket_path.display(), "{log_message}");

    let endpoint_catalog = if client_rendered_shell && !is_remote_client_process() {
        endpoint::EndpointCatalog::load_with_core_machines().unwrap_or_else(|error| {
            warn!(%error, "saved SSH endpoint catalog is unavailable");
            endpoint::EndpointCatalog::default()
        })
    } else {
        endpoint::EndpointCatalog::default()
    };
    let federated = endpoint_catalog.has_other_machines();

    let initial_stream = match crate::ipc::connect_local_stream(&socket_path) {
        Ok(stream) => Some(stream),
        Err(error) if federated => {
            warn!(%error, "Local is unavailable; keeping saved machines available");
            None
        }
        // Mid-handoff the socket may be gone or not yet the new server's.
        Err(_) if reconnecting => return Ok(handoff::ClientExit::Retry),
        Err(error) => {
            return Err(io::Error::other(
                ClientError::ConnectionFailed(error).to_string(),
            ));
        }
    };

    // Get one coherent geometry snapshot before raw mode changes the terminal.
    let (cols, rows, cell_width_px, cell_height_px, exact_cell_size) =
        initial_terminal_geometry(pixel_geometry_enabled, kitty_graphics_enabled)?;

    let direct_attach = attach_escape.is_some();
    let mut terminal_guard = if direct_attach {
        setup_direct_attach_terminal(mouse_capture)
    } else {
        setup_terminal(mouse_capture)
    }
    .map_err(|err| {
        eprintln!("herdr: failed to set up terminal: {err}");
        err
    })?;
    loop_config.host_escape_disambiguation_active =
        terminal_guard.host_escape_disambiguation_active();
    loop_config.host_sgr_pixel_mouse = terminal_guard.host_sgr_pixel_mouse();
    loop_config.initial_host_input = terminal_guard.take_buffered_host_input();

    let shell_surface_size = loop_config
        .shell_config
        .as_ref()
        .map(|shell| shell.initial_surface_size(cols, rows));
    // Healthy Local attaches directly; only an actual failure enters background recovery.
    let initial = initial_stream
        .map(|mut stream| {
            let handshake = do_handshake(
                &mut stream,
                cols,
                rows,
                cell_width_px,
                cell_height_px,
                HandshakePixelCapabilities {
                    exact_geometry: exact_cell_size,
                    sgr_mouse: loop_config.host_sgr_pixel_mouse == Some(true),
                },
                shell_surface_size,
                endpoint_keybindings,
                loop_config.mouse_capture_active,
                true,
                !is_remote_client_process(),
                &AtomicBool::new(false),
            )
            .map_err(io::Error::other)?;
            if federated
                && !endpoint::EndpointNegotiation::new(
                    handshake.endpoint_methods.clone().unwrap_or_default(),
                    handshake.endpoint_capabilities.clone().unwrap_or_default(),
                )
                .supports_surface_interest()
            {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "Local needs a server update before it can participate in multi-machine viewing",
                ));
            }
            if let Some((terminal_id, takeover)) = attach_request {
                write_to_server(
                    &mut stream,
                    &ClientMessage::AttachTerminal {
                        terminal_id,
                        takeover,
                    },
                )?;
            }
            Ok((stream, handshake))
        })
        .transpose();
    let initial = match initial {
        Ok(initial) => initial,
        Err(error) if federated => {
            warn!(%error, "Local handshake failed; keeping saved machines available");
            None
        }
        // Still the old server, refusing, or the new one not ready yet.
        Err(error) if reconnecting && handoff::is_transient_attach_failure(&error) => {
            return Ok(handoff::ClientExit::Retry);
        }
        Err(error) if client_rendered_shell && handoff::is_live_handoff_attach_failure(&error) => {
            return Ok(handoff::ClientExit::HandedOff);
        }
        Err(error) => return Err(error),
    };

    // Install a panic hook so the foreground client always restores its terminal.
    let panic_restore = terminal_guard.panic_restore();
    let original_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        panic_restore();
        original_hook(info);
    }));

    // Tell a terminal that can resume programs how to reattach this client.
    // The client a `--remote` launcher starts stays silent; the launcher reports.
    if client_rendered_shell {
        rex_resume::report_attach(&mut io::stdout());
    }

    // Create the tokio runtime.
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(io::Error::other)?;

    let should_quit = handoff::new_session_quit_flag();
    let session_quit = should_quit.clone();

    let result = rt.block_on(async {
        run_client_loop(
            initial,
            endpoint_catalog,
            cols,
            rows,
            cell_width_px,
            cell_height_px,
            exact_cell_size,
            should_quit,
            loop_config,
            attach_escape,
            &terminal_guard,
        )
        .await
    });

    // Stop the reader threads this session started; a reattached session
    // starts its own.
    session_quit.store(true, Ordering::Release);

    // Restore the terminal before printing any final status message.
    let terminal_restore_failed = terminal_guard.restore().is_err();
    rex_resume::finish(&mut io::stdout());

    if let Err(err) = result {
        // An app client follows its session to the server that took over. A
        // direct terminal attach has no session to follow, so it exits.
        if handoff::follows_handoff(&err, client_rendered_shell) {
            rt.shutdown_timeout(Duration::from_millis(100));
            return Ok(handoff::ClientExit::HandedOff);
        }
        let _ = writeln!(io::stderr(), "herdr: {err}");
        rt.shutdown_timeout(Duration::from_millis(100));
        crate::logging::shutdown("client");

        let detached = matches!(
            &err,
            ClientError::ServerShutdown {
                reason: Some(reason)
            } if reason == "detached"
        );
        let connection_lost_during_terminal_hangup =
            terminal_restore_failed && matches!(&err, ClientError::ConnectionLost(_));
        if detached || connection_lost_during_terminal_hangup {
            return Ok(handoff::ClientExit::Done);
        }

        std::process::exit(1);
    }

    rt.shutdown_timeout(Duration::from_millis(100));
    crate::logging::shutdown("client");
    Ok(handoff::ClientExit::Done)
}

// This guards server-supplied paths only. Client-owned temporary files generated
// from received graphics bytes remain usable for remote endpoints.
fn server_graphics_files_allowed(
    endpoint_id: &endpoint::ClientEndpointId,
    remote_client_process: bool,
) -> bool {
    endpoint_id.is_local() && !remote_client_process
}

#[cfg(unix)]
fn graphics_owner_is_active(
    state: &ClientState,
    endpoints: &endpoint::EndpointRegistry,
    owner: &endpoint::ClientEndpointId,
) -> bool {
    endpoints.active_id() == owner
        && endpoints
            .connection(owner)
            .is_some_and(|connection| connection.surface_active)
        && state
            .shell
            .as_ref()
            .is_some_and(|shell| shell.endpoint_is_active(owner))
}

/// How often a remote viewer looks at this machine's install (fork issue 486)
/// and at its own config file (fork issue 552).
const OWN_MACHINE_POLL: Duration = Duration::from_secs(30);

/// A remote viewer runs on this machine but is attached to another machine's
/// server, so no handoff and no config reload here reaches it. This thread
/// looks at the install and at the client's own config file and tells the loop
/// about each change once. It ends with the session (the channel closes).
fn spawn_own_machine_watch(
    event_tx: tokio::sync::mpsc::Sender<ClientLoopEvent>,
    mut own_config: own_config::OwnConfig,
) {
    let watch = move || loop {
        std::thread::sleep(OWN_MACHINE_POLL);
        if event_tx.is_closed() {
            return;
        }
        if own_config.changed()
            && event_tx
                .blocking_send(ClientLoopEvent::OwnConfigChanged)
                .is_err()
        {
            return;
        }
        #[cfg(unix)]
        if another_build_was_installed()
            && event_tx
                .blocking_send(ClientLoopEvent::InstalledBuildChanged)
                .is_err()
        {
            return;
        }
    };
    if let Err(error) = std::thread::Builder::new()
        .name("herdr-own-watch".into())
        .spawn(watch)
    {
        warn!(%error, "remote viewer: could not start the watch on this machine");
    }
}

/// True once per new build installed on this machine (fork issue 486). The
/// loop then leaves the session for the reconnect loop's follow.
#[cfg(unix)]
fn another_build_was_installed() -> bool {
    let Some((target, installed)) = reexec::installed_build_to_follow() else {
        return false;
    };
    if !reexec::first_notice_of_install(&target) {
        return false;
    }
    info!(%installed, target = %target.display(), "remote viewer: another build is installed here");
    true
}

/// The main client event loop.
///
/// Uses a threaded architecture:
/// - stdin reader thread → sends raw input bytes to main loop
/// - resize poller thread → sends resize events to main loop
/// - server reader thread → reads ServerMessages and sends to main loop
/// - main loop: coordinates input, output, and server communication
async fn run_client_loop(
    initial: Option<(LocalStream, handshake::HandshakeResult)>,
    mut endpoint_catalog: endpoint::EndpointCatalog,
    cols: u16,
    rows: u16,
    initial_cell_width_px: u32,
    initial_cell_height_px: u32,
    initial_pixel_geometry_exact: bool,
    should_quit: Arc<AtomicBool>,
    mut config: ClientLoopConfig,
    attach_escape: Option<AttachEscapeState>,
    _terminal_guard: &TerminalGuard,
) -> Result<(), ClientError> {
    #[cfg(windows)]
    let _ = config.mouse_scroll_lines;
    let draw_host_cursor = attach_escape.is_none() && should_draw_host_cursor(config.host_cursor);
    let is_remote_client = is_remote_client_process();
    let local_unavailable = initial.is_none();

    let mut state = ClientState {
        blit_encoder: render_ansi::BlitEncoder::new(),
        image_files: image_files::FileTransport::from_environment(),
        mouse_capture_active: config.mouse_capture_active,
        endpoint_mouse_capture_requested: false,
        endpoint_sgr_pixels_requested: false,
        host_theme_updates: Vec::new(),
        direct_mouse_capture_preference: attach_escape.is_some() && config.mouse_capture_active,
        shell_mouse_capture_preference: config.mouse_capture_active,
        direct_keyboard_protocol: crate::terminal_modes::DirectHostKeyboardState::default(),
        pane_keyboard_report_all: false,
        keyboard_report_all_active: false,
        reported_size: (cols, rows),
        reported_cell_size: (initial_cell_width_px, initial_cell_height_px),
        sound_config: config.sound_config,
        kitty_graphics_enabled: config.kitty_graphics_enabled,
        pixel_geometry_enabled: config.pixel_geometry_enabled,
        pixel_geometry_exact: initial_pixel_geometry_exact,
        host_sgr_pixel_mouse: config.host_sgr_pixel_mouse,
        #[cfg(unix)]
        direct_graphics_response: Arc::new(Mutex::new(direct_graphics::ResponseMatcher::default())),
        #[cfg(unix)]
        retired_direct_graphics: HashMap::new(),
        #[cfg(unix)]
        disabled_native_graphics: Default::default(),
        pending_native_cleanup: Vec::new(),
        #[cfg(unix)]
        pending_surface_graphics: HashMap::new(),
        attach_escape,
        #[cfg(unix)]
        mouse_scroll_lines: config.mouse_scroll_lines,
        remote_image_paste_key: config.remote_image_paste_key,
        redraw_on_focus_gained: config.redraw_on_focus_gained,
        repaint_pending: false,
        presentation_frozen: false,
        deferred_local_activation: None,
        quiet_links: endpoint::QuietLinks::default(),
        draw_host_cursor,
        detached_process_children: Vec::new(),
        shell: config.shell_config.map(shell::ClientShellState::new),
    };
    let mut federated = endpoint_catalog.has_other_machines();
    if let Some(shell) = state.shell.as_mut() {
        shell.set_host_reports_key_releases(config.host_escape_disambiguation_active);
        shell.set_host_erase_byte(crate::platform::terminal_erase_byte());
        shell.set_graphics_cell_size(initial_cell_width_px, initial_cell_height_px);
        shell.set_endpoint_catalog(&endpoint_catalog.ssh);
        let local_capability = |name: &str| {
            initial
                .as_ref()
                .and_then(|(_, handshake)| handshake.endpoint_capabilities.as_ref())
                .is_some_and(|capabilities| capabilities.iter().any(|known| known == name))
        };
        shell.set_endpoint_spawn_on_machine(
            &endpoint::ClientEndpointId::Local,
            local_capability(crate::protocol::endpoint::SPAWN_ON_MACHINE_CAPABILITY),
        );
        shell.set_endpoint_takes_inactive_methods(
            &endpoint::ClientEndpointId::Local,
            local_capability(crate::protocol::endpoint::INACTIVE_SURFACE_METHODS_CAPABILITY),
        );
        #[cfg(unix)]
        {
            shell.set_core_endpoints(&endpoint_catalog.core_names());
            shell.set_local_core_machines(
                endpoint_catalog
                    .core
                    .iter()
                    .map(|machine| (machine.name.to_string(), machine.gate.clone()))
                    .collect(),
            );
            // D8: one notice per run for a Mac reached both ways; both stay.
            for (label, machine) in endpoint_catalog.machines_on_two_paths() {
                shell.notice_machine_on_two_paths(&label, &machine);
            }
        }
        shell.set_endpoint_server_version(
            &endpoint::ClientEndpointId::Local,
            initial
                .as_ref()
                .and_then(|(_, handshake)| handshake.server_version.clone()),
        );
        shell.set_endpoint_methods_for(
            &endpoint::ClientEndpointId::Local,
            initial
                .as_ref()
                .and_then(|(_, handshake)| handshake.endpoint_methods.clone()),
        );
        shell.set_endpoint_agent_view_projection_supported(
            &endpoint::ClientEndpointId::Local,
            initial
                .as_ref()
                .and_then(|(_, handshake)| handshake.endpoint_capabilities.as_ref())
                .is_some_and(|capabilities| {
                    capabilities.iter().any(|capability| {
                        capability == crate::protocol::endpoint::AGENT_VIEW_PROJECTION_CAPABILITY
                    })
                }),
        );
        if local_unavailable {
            shell.set_endpoint_status(
                &endpoint::ClientEndpointId::Local,
                endpoint::ClientEndpointStatus::Connecting,
            );
        }
    }
    let host_mouse_capture_active = Arc::new(AtomicBool::new(state.mouse_capture_active));
    // Cell size reported by the host terminal, packed as width<<32 | height.
    // Zero means the host has not reported one.
    let reported_cell_size = Arc::new(AtomicU64::new(0));
    let host_sgr_pixels_active = Arc::new(AtomicBool::new(false));

    // Channel for events from the resize and server reader threads.
    let (event_tx, mut event_rx) = tokio::sync::mpsc::channel::<ClientLoopEvent>(256);
    let (supervisor_tx, mut supervisor_rx) =
        tokio::sync::mpsc::channel::<endpoint::EndpointSupervisorEvent>(64);
    // Keep Windows console draining independent of server-frame backpressure.
    #[cfg(windows)]
    let (stdin_tx, mut stdin_rx) = tokio::sync::mpsc::channel::<ClientLoopEvent>(256);
    #[cfg(unix)]
    let stdin_tx = event_tx.clone();
    if let Some(own_config) = config.own_config.take() {
        spawn_own_machine_watch(event_tx.clone(), own_config);
    }

    let mut endpoint_commands = endpoint_commands::EndpointCommands::default();
    let mut paste_hold = paste_hold::PasteHold::default();

    // Spawn the stdin reader thread.
    let will_query_host_terminal_theme = state.attach_escape.is_none();
    let host_theme_query_pending = Arc::new(AtomicU32::new(0));
    let stdin_host_theme_query_pending = host_theme_query_pending.clone();
    // Terminals behind ConPTY report no pixel size through the ioctl, so ask the
    // host terminal directly instead of falling back to an assumed cell size.
    let will_query_host_cell_size = state.attach_escape.is_none()
        && host_cell_size_query_required(state.kitty_graphics_enabled);
    let stdin_quit = should_quit.clone();
    let stdin_mouse_capture_active = host_mouse_capture_active.clone();
    let stdin_sgr_pixels_active = host_sgr_pixels_active.clone();
    let stdin_escape_disambiguation_active = config.host_escape_disambiguation_active;
    let stdin_initial_host_input = std::mem::take(&mut config.initial_host_input);
    #[cfg(unix)]
    let stdin_direct_response = state.direct_graphics_response.clone();
    #[cfg(unix)]
    let stdin_direct_response_active = stdin_direct_response
        .lock()
        .map(|matcher| matcher.active_handle())
        .unwrap_or_default();
    std::thread::spawn(move || {
        input::stdin_reader_loop(
            stdin_tx,
            &stdin_quit,
            will_query_host_terminal_theme,
            stdin_host_theme_query_pending,
            will_query_host_cell_size,
            stdin_mouse_capture_active,
            stdin_sgr_pixels_active,
            stdin_escape_disambiguation_active,
            stdin_initial_host_input,
            #[cfg(unix)]
            stdin_direct_response,
            #[cfg(unix)]
            stdin_direct_response_active,
        );
    });

    #[cfg(unix)]
    if will_query_host_terminal_theme {
        query_host_terminal_theme();
        if state.shell.is_some() {
            query_host_terminal_appearance();
        }
    }

    if will_query_host_cell_size {
        query_host_cell_size();
    }

    // Spawn the resize poller thread.
    let resize_quit = should_quit.clone();
    let resize_tx = event_tx.clone();
    let resize_cell_size = reported_cell_size.clone();
    let pixel_geometry_enabled = state.pixel_geometry_enabled;
    let pixel_geometry_fallback = config.pixel_geometry_fallback;
    std::thread::spawn(move || {
        resize_poll_loop(
            resize_tx,
            cols,
            rows,
            initial_cell_width_px,
            initial_cell_height_px,
            initial_pixel_geometry_exact,
            pixel_geometry_enabled,
            pixel_geometry_fallback,
            &resize_cell_size,
            &resize_quit,
        );
    });

    #[cfg(unix)]
    if rex_resume::active() && state.attach_escape.is_none() {
        let continue_tx = event_tx.clone();
        let continue_quit = should_quit.clone();
        std::thread::spawn(move || rex_resume::watch_continue(continue_tx, continue_quit));
    }

    let mut write_stream = if let Some((stream, handshake)) = initial {
        let max_frame_size = if state.kitty_graphics_enabled {
            MAX_GRAPHICS_FRAME_SIZE
        } else {
            crate::protocol::MAX_FRAME_SIZE
        };
        let negotiation = endpoint::EndpointNegotiation::new(
            handshake.endpoint_methods.unwrap_or_default(),
            handshake.endpoint_capabilities.unwrap_or_default(),
        )
        .with_server_version(handshake.server_version);
        let surface_decoder = negotiated_surface_decoder(&negotiation);
        let transport = start_endpoint_transport(
            stream,
            (),
            &event_tx,
            endpoint::ClientEndpointId::Local,
            1,
            max_frame_size,
            surface_decoder,
        )?;
        let mut registry = endpoint::EndpointRegistry::new(transport, 1, negotiation);
        if state.shell.is_some() {
            registry.send(&ClientMessage::ClientShellFocus { focused: true });
        }
        registry
    } else {
        endpoint::EndpointRegistry::empty()
    };
    let mut supervisors =
        endpoint::EndpointSupervisors::new(&endpoint_catalog.ssh, std::time::Instant::now());
    #[cfg(unix)]
    supervisors.reconcile_core(&endpoint_catalog.core_names(), std::time::Instant::now());
    // `herdr --remote` runs this client over a forwarded socket: its local
    // endpoint reaches the remote machine (fork issue 260).
    supervisors.set_local_is_remote(is_remote_client);
    // A `herdr --remote` client can reconnect Local through its launcher's
    // forwarded socket when the far server takes a fresh surface: that keeps a
    // link that closed while dormant from ending the tab (fork issue 337).
    let remote_local_path = (is_remote_client
        && state.shell.is_some()
        && write_stream
            .connection(&endpoint::ClientEndpointId::Local)
            .is_some_and(|connection| connection.negotiation.supports_surface_interest()))
    .then(client_socket_path);
    #[cfg(unix)]
    let mut input_clock = endpoint::InputClock::new(std::time::Instant::now());
    #[cfg(unix)]
    let mut input_counts = input_counts::InputCounts::new(std::time::Instant::now());
    #[cfg(unix)]
    let mut presence = crate::core_machine::presence::ClientPresence::start();
    // Local shut down for a live handoff and has not come back online since.
    let mut local_handed_off = false;
    if federated {
        supervisors.add_local(
            client_socket_path(),
            write_stream
                .connection(&endpoint::ClientEndpointId::Local)
                .map(|connection| connection.generation),
            std::time::Instant::now(),
        );
    }
    if local_unavailable {
        if let Some(frame) = state
            .shell
            .as_mut()
            .and_then(|shell| shell.compose(cols, rows))
        {
            state.present_frame(frame);
        }
    }
    let mut next_surface_serial = 1_u64;
    let mut pending_activation: Option<endpoint::PendingEndpointActivation> = None;
    let mut scheduled_activation = None;
    let mut pending_catalog: Option<Result<Vec<endpoint::SavedSshEndpoint>, String>> = None;
    if state.shell.is_some() && !is_remote_client && state.attach_escape.is_none() {
        catalog_reload::watch_profiles(event_tx.clone(), should_quit.clone());
        #[cfg(unix)]
        catalog_reload::watch_core_machines(
            event_tx.clone(),
            should_quit.clone(),
            endpoint_catalog.core.clone(),
        );
    }

    // This (foreground) client owns the prefix ASCII input-source switch
    // (implemented on macOS and Windows; a no-op on other platforms).
    let mut prefix_input_source = crate::platform::RealPrefixInputSource::default();

    // Main event loop.
    let mut client_timer = timer::ClientLoopTimer::new();
    let federated_links =
        state.shell.is_some() && !is_remote_client && state.attach_escape.is_none();
    let mut power_monitor = crate::platform::HostPowerMonitor::start(federated_links);
    let mut network_watch = federated_links
        .then(crate::platform::NetworkWatch::start)
        .flatten();
    supervisors.set_short_wait_after_loss(federated_links);
    #[cfg(windows)]
    let mut stdin_open = true;
    while !should_quit.load(Ordering::Acquire) {
        if let Some(shell) = state.shell.as_mut() {
            machine_setup::start(shell.take_machine_requests(), &event_tx);
        }
        if pending_activation.is_none() {
            if let Some(reload) = pending_catalog.take() {
                match reload {
                    Ok(profiles) => {
                        let now = std::time::Instant::now();
                        if !federated && profiles.iter().any(|profile| profile.enabled) {
                            // Keep Local recovery once enabled, even after removing the last SSH profile.
                            federated = true;
                            supervisors.add_local(
                                client_socket_path(),
                                write_stream
                                    .connection(&endpoint::ClientEndpointId::Local)
                                    .map(|connection| connection.generation),
                                now,
                            );
                            if write_stream
                                .connection(&endpoint::ClientEndpointId::Local)
                                .is_some_and(|connection| {
                                    !connection.negotiation.supports_surface_interest()
                                })
                            {
                                if let Some(shell) = state.shell.as_mut() {
                                    shell.receive_endpoint_unavailable(
                                        "Update the Local server before switching between machines"
                                            .into(),
                                    );
                                }
                            }
                        }
                        let active_removed = catalog_reload::apply_profiles(
                            &mut state,
                            &mut write_stream,
                            &mut endpoint_commands,
                            &mut supervisors,
                            &mut endpoint_catalog,
                            profiles,
                            now,
                        );
                        if active_removed {
                            clear_endpoint_host_effects(
                                &mut state,
                                &host_mouse_capture_active,
                                &host_sgr_pixels_active,
                            );
                            scheduled_activation = None;
                            if state.shell.as_ref().is_some_and(|shell| {
                                shell.endpoint_projection_available(
                                    &endpoint::ClientEndpointId::Local,
                                )
                            }) && write_stream
                                .connection(&endpoint::ClientEndpointId::Local)
                                .is_some()
                            {
                                scheduled_activation = Some(ClientLoopEvent::ActivateEndpoint {
                                    endpoint_id: endpoint::ClientEndpointId::Local,
                                    target: None,
                                    force: true,
                                });
                            } else {
                                present_handoff_unavailable(
                                    &mut state,
                                    "Local is unavailable; reconnecting".into(),
                                    None,
                                );
                            }
                        }
                    }
                    Err(error) => {
                        warn!(%error, "saved machines could not be reloaded; keeping current connections");
                        if let Some(shell) = state.shell.as_mut() {
                            shell.receive_endpoint_unavailable(format!(
                                "Saved machines could not be reloaded; keeping current connections: {error}"
                            ));
                        }
                    }
                }
                apply_client_shell_input_source_changes(&mut state, &mut prefix_input_source);
                if let Some(shell) = state.shell.as_mut() {
                    let cleanup = shell.take_pending_graphics_cleanup();
                    let frame = shell.compose(state.reported_size.0, state.reported_size.1);
                    let frozen = state.presentation_frozen;
                    state.presentation_frozen = false;
                    state.present_graphics(&cleanup);
                    state.presentation_frozen = frozen;
                    if let Some(frame) = frame {
                        state.present_frozen_chrome(frame);
                    }
                }
            }
        }
        let now = std::time::Instant::now();
        while let Some(event) = power_monitor.try_recv() {
            if supervisors.host_power_event(event, now) {
                write_stream.resume_health(now);
            }
        }
        if network_watch.as_mut().is_some_and(|watch| watch.changed()) {
            supervisors.network_changed(now);
        }
        if let Some(shell) = state.shell.as_mut() {
            for endpoint_id in shell.take_machine_retries() {
                supervisors.retry_now(&endpoint_id, now);
            }
        }
        settle_quiet_links(
            &mut state,
            &mut write_stream,
            pending_activation.is_some() || scheduled_activation.is_some(),
        );
        if settle_switch(
            &mut state,
            &mut write_stream,
            &mut pending_activation,
            &mut endpoint_commands,
            &mut prefix_input_source,
            &mut scheduled_activation,
            now,
        )? {
            return Ok(());
        }
        if let Some(shell) = state.shell.as_ref() {
            supervisors.spawn_due(
                now,
                endpoint::EndpointConnectOptions {
                    cols: state.reported_size.0,
                    rows: state.reported_size.1,
                    cell_width_px: state.reported_cell_size.0,
                    cell_height_px: state.reported_cell_size.1,
                    pixel_geometry_exact: state.pixel_geometry_exact,
                    pixel_mouse: state.pixel_mouse_available(),
                    surface_size: shell.surface_size(state.reported_size.0, state.reported_size.1),
                    endpoint_keybindings: config.endpoint_keybindings,
                    mouse_capture: state.shell_mouse_capture_preference,
                },
                &supervisor_tx,
            );
        }
        let timer_delay = state
            .shell
            .as_ref()
            .map_or(Duration::from_millis(100), |shell| {
                shell.timer_delay(std::time::Instant::now())
            });
        let timer_deadline = client_timer.deadline(std::time::Instant::now(), timer_delay);
        let mut clipboard_answer = None;
        let immediate_event = scheduled_activation.take().or_else(|| {
            let (event, answer) = paste_hold.next()?;
            clipboard_answer = answer;
            Some(event)
        });
        #[cfg(windows)]
        let event = if let Some(event) = immediate_event {
            event
        } else {
            tokio::select! {
                ev = power_monitor.recv() => ClientLoopEvent::HostPower(ev),
                _ = tokio::time::sleep_until(timer_deadline.into()) => ClientLoopEvent::Timer,
                ev = stdin_rx.recv(), if stdin_open => match ev {
                    Some(event) => event,
                    None => {
                        stdin_open = false;
                        ClientLoopEvent::Timer
                    }
                },
                ev = event_rx.recv() => ev.unwrap_or(ClientLoopEvent::Timer),
                ev = supervisor_rx.recv() => ev.map(ClientLoopEvent::EndpointSupervisor).unwrap_or(ClientLoopEvent::Timer),
            }
        };
        #[cfg(unix)]
        let event = if let Some(event) = immediate_event {
            event
        } else {
            tokio::select! {
                biased;
                ev = power_monitor.recv() => ClientLoopEvent::HostPower(ev),
                _ = tokio::time::sleep_until(timer_deadline.into()) => ClientLoopEvent::Timer,
                ev = supervisor_rx.recv() => ev.map(ClientLoopEvent::EndpointSupervisor).unwrap_or(ClientLoopEvent::Timer),
                ev = event_rx.recv() => ev.unwrap_or(ClientLoopEvent::Timer),
            }
        };
        let now = std::time::Instant::now();
        if let Some(shell) = state.shell.as_mut() {
            shell.tick_popup_pending(now);
        }
        let Some(event) = paste_hold.hold(event) else {
            continue;
        };
        if clipboard_answer.is_none()
            && needs_this_clipboard(&event, &state, is_remote_client, &write_stream)
        {
            paste_hold.start(
                event,
                event_tx.clone(),
                crate::platform::read_clipboard_image,
            );
            continue;
        }

        match event {
            ClientLoopEvent::ClipboardImageRead(answer) => paste_hold.finish(answer),
            ClientLoopEvent::HostPower(event) => {
                if supervisors.host_power_event(event, now) {
                    write_stream.resume_health(now);
                }
            }
            ClientLoopEvent::EndpointCatalog(reload) => pending_catalog = Some(reload),
            ClientLoopEvent::Machine(event) => {
                let Some(shell) = state.shell.as_mut() else {
                    continue;
                };
                let outcome = shell.handle_machine_event(event);
                let frame = outcome
                    .repaint
                    .then(|| shell.compose(state.reported_size.0, state.reported_size.1))
                    .flatten();
                if finish_client_shell_input(
                    &mut state,
                    outcome,
                    frame,
                    &mut write_stream,
                    &mut pending_activation,
                    &mut endpoint_commands,
                    &mut prefix_input_source,
                    &mut scheduled_activation,
                )? {
                    return Ok(());
                }
            }
            // A core machine listed after the client started, or one no
            // longer listed (PR D's second read, item 3).
            #[cfg(unix)]
            ClientLoopEvent::CoreMachines(machines) => {
                let now = std::time::Instant::now();
                endpoint_catalog.core = machines;
                let names = endpoint_catalog.core_names();
                if !federated && !names.is_empty() {
                    federated = true;
                    supervisors.add_local(
                        client_socket_path(),
                        write_stream
                            .connection(&endpoint::ClientEndpointId::Local)
                            .map(|connection| connection.generation),
                        now,
                    );
                }
                for endpoint_id in supervisors.reconcile_core(&names, now) {
                    write_stream.disconnect(&endpoint_id);
                    let cancelled = endpoint_commands.disconnect(&endpoint_id);
                    state.forget_endpoint_graphics(&endpoint_id);
                    if let Some(shell) = state.shell.as_mut() {
                        for request_id in cancelled {
                            shell.cancel_endpoint_request(&request_id);
                        }
                        shell.retire_endpoint(&endpoint_id);
                    }
                }
                if let Some(shell) = state.shell.as_mut() {
                    shell.set_core_endpoints(&names);
                    shell.set_local_core_machines(
                        endpoint_catalog
                            .core
                            .iter()
                            .map(|machine| (machine.name.to_string(), machine.gate.clone()))
                            .collect(),
                    );
                }
                let (cols, rows) = state.reported_size;
                if let Some(frame) = state
                    .shell
                    .as_mut()
                    .and_then(|shell| shell.compose(cols, rows))
                {
                    state.present_frame(frame);
                }
            }
            #[cfg(unix)]
            ClientLoopEvent::StdinInput {
                data,
                alt_from_held_escape,
            } => {
                if state.shell.is_some() {
                    if will_query_host_cell_size {
                        let events = crate::raw_input::parse_framed_input(&data);
                        if let Some((width_px, height_px)) = reported_cell_size_from_events(&events)
                        {
                            store_reported_cell_size(&reported_cell_size, width_px, height_px);
                        }
                    }
                    let mut events = crate::raw_input::parse_framed_input(&data);
                    if alt_from_held_escape {
                        crate::raw_input::mark_alt_from_held_escape(&mut events);
                    }
                    input_counts.log(&events, now);
                    if events_are_user_input(&events) {
                        supervisors.user_activity(now);
                    }
                    if events_wake_remotes(&events) {
                        wake_remotes(
                            &mut state,
                            &mut write_stream,
                            &mut endpoint_commands,
                            &mut supervisors,
                            &mut pending_activation,
                            &mut input_clock,
                            &mut presence,
                            now,
                            events_are_person_acts(&events),
                            DormantLinkPolicy {
                                dormant: true,
                                federated,
                                remote_local: remote_local_path.as_deref(),
                            },
                            &host_mouse_capture_active,
                            &host_sgr_pixels_active,
                        )?;
                    }
                    // After the wake: a picture is input too, and the link it needs is known.
                    if let Some(target) = state
                        .shell
                        .as_ref()
                        .and_then(|shell| shell.clipboard_image_target())
                    {
                        let bridge = images_go_to_another_machine(
                            is_remote_client,
                            write_stream.active_id(),
                        );
                        let paste = image_paste(
                            should_bridge_clipboard_image_paste(
                                &data,
                                bridge,
                                state.remote_image_paste_key,
                            ),
                            image_path_from_terminal_drop(&data, bridge),
                            pending_activation.is_none()
                                && shell_runtime::active_machine_takes_input(&state, &write_stream)
                                && !switch_under_way(&state),
                            || {
                                clipboard_answer
                                    .take()
                                    .unwrap_or_else(crate::platform::read_clipboard_image)
                            },
                        );
                        if finish_image_paste(&mut state, &mut write_stream, target, paste)? {
                            continue;
                        }
                    }
                    if crate::raw_input::events_require_host_mode_refresh(&events) {
                        refresh_host_mouse_capture(
                            state.mouse_capture_active,
                            host_sgr_pixels_active.load(Ordering::Acquire),
                        );
                        refresh_host_keyboard_protocol(
                            _terminal_guard,
                            state.keyboard_report_all_active,
                            false,
                        );
                    }
                    let (outcome, frame) = {
                        let shell = state.shell.as_mut().expect("checked shell mode");
                        let outcome = shell.handle_raw_events(events);
                        let frame = outcome
                            .repaint
                            .then(|| shell.compose(state.reported_size.0, state.reported_size.1))
                            .flatten();
                        (outcome, frame)
                    };
                    sync_client_shell_pixel_mouse(&state, &host_sgr_pixels_active)?;
                    if finish_client_shell_input(
                        &mut state,
                        outcome,
                        frame,
                        &mut write_stream,
                        &mut pending_activation,
                        &mut endpoint_commands,
                        &mut prefix_input_source,
                        &mut scheduled_activation,
                    )? {
                        return Ok(());
                    }
                    continue;
                }
                let data = if let Some(attach_escape) = &mut state.attach_escape {
                    match attach_escape.filter_input(
                        data,
                        state.reported_size.1,
                        state.mouse_scroll_lines,
                    ) {
                        AttachInputAction::Forward(data) => data,
                        AttachInputAction::ForwardPair(first, second) => {
                            for data in [first, second] {
                                if let Err(e) = write_to_server(
                                    &mut write_stream,
                                    &ClientMessage::Input { data },
                                ) {
                                    return Err(ClientError::ConnectionLost(e));
                                }
                            }
                            continue;
                        }
                        AttachInputAction::Semantic(action) => {
                            if let Err(e) = write_attach_semantic_action(&mut write_stream, action)
                            {
                                return Err(ClientError::ConnectionLost(e));
                            }
                            continue;
                        }
                        AttachInputAction::ForwardThenSemantic(prefix, action) => {
                            if let Err(e) = write_to_server(
                                &mut write_stream,
                                &ClientMessage::Input { data: prefix },
                            ) {
                                return Err(ClientError::ConnectionLost(e));
                            }
                            if let Err(e) = write_attach_semantic_action(&mut write_stream, action)
                            {
                                return Err(ClientError::ConnectionLost(e));
                            }
                            continue;
                        }
                        AttachInputAction::Detach => {
                            let _ = write_to_server(&mut write_stream, &ClientMessage::Detach);
                            return Ok(());
                        }
                        AttachInputAction::None => continue,
                    }
                } else {
                    let events = crate::raw_input::parse_framed_input(&data);
                    if events_wake_remotes(&events) {
                        wake_remotes(
                            &mut state,
                            &mut write_stream,
                            &mut endpoint_commands,
                            &mut supervisors,
                            &mut pending_activation,
                            &mut input_clock,
                            &mut presence,
                            now,
                            events_are_person_acts(&events),
                            DormantLinkPolicy {
                                dormant: true,
                                federated,
                                remote_local: remote_local_path.as_deref(),
                            },
                            &host_mouse_capture_active,
                            &host_sgr_pixels_active,
                        )?;
                    }
                    if crate::raw_input::events_require_host_surface_redraw(
                        &events,
                        state.redraw_on_focus_gained,
                    ) {
                        state.request_repaint();
                    }
                    if crate::raw_input::events_require_host_terminal_appearance_query(&events) {
                        query_host_terminal_appearance();
                    }
                    if crate::raw_input::events_require_host_terminal_theme_query(&events) {
                        query_host_terminal_theme();
                    }
                    if let Some((width_px, height_px)) = reported_cell_size_from_events(&events) {
                        store_reported_cell_size(&reported_cell_size, width_px, height_px);
                    }
                    data
                };
                let bridge =
                    images_go_to_another_machine(is_remote_client, write_stream.active_id());
                let paste = image_paste(
                    should_bridge_clipboard_image_paste(
                        &data,
                        bridge,
                        state.remote_image_paste_key,
                    ),
                    image_path_from_terminal_drop(&data, bridge),
                    write_stream.active_surface_available(),
                    || {
                        clipboard_answer
                            .take()
                            .unwrap_or_else(crate::platform::read_clipboard_image)
                    },
                );
                if finish_image_paste(
                    &mut state,
                    &mut write_stream,
                    crate::protocol::ClientClipboardImageTarget::DirectTerminal,
                    paste,
                )? {
                    continue;
                }
                let msg = ClientMessage::Input { data };
                if let Err(e) = write_to_server(&mut write_stream, &msg) {
                    return Err(ClientError::ConnectionLost(e));
                }
            }
            #[cfg(unix)]
            ClientLoopEvent::DirectGraphicsResponse(response) => {
                let pending_key = state
                    .pending_surface_graphics
                    .keys()
                    .find(|(_, _, transfer_id, image_id)| {
                        *transfer_id == response.transfer_id && *image_id == response.image_id
                    })
                    .cloned();
                let pending = pending_key.and_then(|key| {
                    state
                        .pending_surface_graphics
                        .remove(&key)
                        .map(|asset| (key, asset))
                });
                let Some(((owner, _, _, _), asset)) = pending else {
                    // Raw/non-surface transfers retain their existing response handling.
                    continue;
                };
                let eligible = response.success
                    && graphics_owner_is_active(&state, &write_stream, &owner)
                    && !state.presentation_frozen
                    && state.shell.as_ref().is_some_and(|shell| {
                        shell.accepts_direct_graphics_asset(&asset, response.image_id)
                    });
                let size = state.reported_size;
                let prepared = eligible
                    .then(|| {
                        let shell = state.shell.as_mut()?;
                        let checkpoint = shell.direct_graphics_checkpoint();
                        if !shell.trust_direct_graphics_asset(&asset, response.image_id) {
                            shell.restore_direct_graphics_checkpoint(checkpoint);
                            return None;
                        }
                        match shell.compose(size.0, size.1) {
                            Some(frame) => Some((frame, checkpoint)),
                            None => {
                                shell.restore_direct_graphics_checkpoint(checkpoint);
                                None
                            }
                        }
                    })
                    .flatten();
                let accepted = if let Some((frame, checkpoint)) = prepared {
                    if state.try_present_frame(frame) {
                        true
                    } else {
                        state
                            .shell
                            .as_mut()
                            .expect("prepared direct graphics requires a shell")
                            .restore_direct_graphics_checkpoint(checkpoint);
                        false
                    }
                } else {
                    false
                };
                if !accepted {
                    // The upload may have reached the terminal even when its response, owner, or
                    // composed swap cannot be accepted. Never leave that unowned image resident.
                    // Restoring the checkpoint also restores old-bank stale-image bookkeeping.
                    state.queue_native_image_cleanup(response.image_id);
                }
                let message = ClientMessage::GraphicsTransmissionResult {
                    transfer_id: response.transfer_id,
                    image_id: response.image_id,
                    success: accepted,
                };
                write_stream.send_to(&owner, &message);
            }
            #[cfg(unix)]
            ClientLoopEvent::PixelMouse(data, geometry) => {
                if state.shell.is_some() {
                    input_counts.log(&crate::raw_input::parse_framed_input(&data), now);
                    supervisors.user_activity(now);
                    wake_remotes_on_input(
                        &mut input_clock,
                        &mut presence,
                        &mut supervisors,
                        &mut write_stream,
                        now,
                        sgr_mouse_is_person_act(&data),
                    );
                    let (outcome, frame) = {
                        let shell = state.shell.as_mut().expect("checked shell mode");
                        let outcome = shell.handle_pixel_mouse(&data, geometry);
                        let frame = outcome
                            .repaint
                            .then(|| shell.compose(state.reported_size.0, state.reported_size.1))
                            .flatten();
                        (outcome, frame)
                    };
                    sync_client_shell_pixel_mouse(&state, &host_sgr_pixels_active)?;
                    if finish_client_shell_input(
                        &mut state,
                        outcome,
                        frame,
                        &mut write_stream,
                        &mut pending_activation,
                        &mut endpoint_commands,
                        &mut prefix_input_source,
                        &mut scheduled_activation,
                    )? {
                        return Ok(());
                    }
                    continue;
                }
                if let Some(attach_escape) = state.attach_escape.as_mut() {
                    if let Some(prefix) = attach_escape.take_pending_prefix() {
                        if let Err(err) = write_to_server(
                            &mut write_stream,
                            &ClientMessage::Input { data: prefix },
                        ) {
                            return Err(ClientError::ConnectionLost(err));
                        }
                    }
                    if let Some((kind, position, modifiers)) =
                        direct_attach_pixel_mouse(&data, geometry)
                    {
                        let message = ClientMessage::AttachMouse {
                            kind,
                            position,
                            geometry: Some(crate::protocol::ClientMouseGeometry {
                                cols: geometry.cols,
                                rows: geometry.rows,
                                width_px: geometry.width_px,
                                height_px: geometry.height_px,
                            }),
                            modifiers,
                            lines: state.mouse_scroll_lines.max(1).min(u16::MAX as usize) as u16,
                        };
                        if let Err(err) = write_to_server(&mut write_stream, &message) {
                            return Err(ClientError::ConnectionLost(err));
                        }
                    }
                }
            }
            #[cfg(windows)]
            ClientLoopEvent::StdinEvents(events) => {
                if state.shell.is_some() {
                    if events.iter().any(|event| {
                        matches!(event, crate::protocol::ClientInputEvent::FocusGained)
                    }) {
                        refresh_host_mouse_capture(
                            state.mouse_capture_active,
                            host_sgr_pixels_active.load(Ordering::Acquire),
                        );
                        refresh_host_keyboard_protocol(
                            _terminal_guard,
                            state.keyboard_report_all_active,
                            false,
                        );
                    }
                    if let Some(target) = state
                        .shell
                        .as_ref()
                        .and_then(|shell| shell.clipboard_image_target())
                    {
                        let bridge = images_go_to_another_machine(
                            is_remote_client,
                            write_stream.active_id(),
                        );
                        let paste = image_paste(
                            should_bridge_clipboard_image_events(
                                &events,
                                bridge,
                                state.remote_image_paste_key,
                            ),
                            image_path_from_client_events(&events, bridge),
                            pending_activation.is_none()
                                && shell_runtime::active_machine_takes_input(&state, &write_stream)
                                && !switch_under_way(&state),
                            || {
                                clipboard_answer
                                    .take()
                                    .unwrap_or_else(crate::platform::read_clipboard_image)
                            },
                        );
                        if finish_image_paste(&mut state, &mut write_stream, target, paste)? {
                            continue;
                        }
                    }
                    let (outcome, frame) = {
                        let shell = state.shell.as_mut().expect("checked shell mode");
                        let outcome = shell.handle_client_events(&events);
                        let frame = outcome
                            .repaint
                            .then(|| shell.compose(state.reported_size.0, state.reported_size.1))
                            .flatten();
                        (outcome, frame)
                    };
                    if finish_client_shell_input(
                        &mut state,
                        outcome,
                        frame,
                        &mut write_stream,
                        &mut pending_activation,
                        &mut endpoint_commands,
                        &mut prefix_input_source,
                        &mut scheduled_activation,
                    )? {
                        return Ok(());
                    }
                    continue;
                }
                // Direct terminal attach is Unix-only; every Windows client uses ClientShell.
            }
            #[cfg(windows)]
            ClientLoopEvent::NotificationActivated(target) => {
                if let Some(shell) = state.shell.as_mut() {
                    let outcome = shell.activate_system_notification(target);
                    if !outcome.actions.is_empty() {
                        crate::platform::foreground_desktop_notification_host();
                    }
                    let frame = outcome
                        .repaint
                        .then(|| shell.compose(state.reported_size.0, state.reported_size.1))
                        .flatten();
                    if finish_client_shell_input(
                        &mut state,
                        outcome,
                        frame,
                        &mut write_stream,
                        &mut pending_activation,
                        &mut endpoint_commands,
                        &mut prefix_input_source,
                        &mut scheduled_activation,
                    )? {
                        return Ok(());
                    }
                }
            }
            #[cfg(unix)]
            ClientLoopEvent::TerminalRegained => {
                rex_resume::report_attach(&mut io::stdout());
            }
            ClientLoopEvent::OwnConfigChanged => {
                info!("this machine's config file changed; the remote viewer applies it");
                apply_reload(
                    &mut state,
                    &mut write_stream,
                    &mut pending_activation,
                    &host_mouse_capture_active,
                    &host_sgr_pixels_active,
                    &mut prefix_input_source,
                )?;
            }
            // The reconnect loop's follow execs the installed build and
            // reattaches to the same server (fork issue 486).
            #[cfg(unix)]
            ClientLoopEvent::InstalledBuildChanged => {
                info!("this machine installed another build; the remote viewer follows it");
                return Err(handoff::federated_handoff_exit());
            }
            ClientLoopEvent::TerminalUnavailable(err) => {
                info!(err = %err, "client terminal unavailable; detaching");
                let _ = write_to_server(&mut write_stream, &ClientMessage::Detach);
                return Ok(());
            }
            ClientLoopEvent::Resize(
                new_cols,
                new_rows,
                cell_width_px,
                cell_height_px,
                pixel_geometry_exact,
            ) => {
                // On Unix, palette changes may lack a color-scheme notification.
                // Re-query on redraw, including SIGWINCH without a resize.
                #[cfg(unix)]
                if will_query_host_terminal_theme {
                    host_theme_query_pending.fetch_add(1, Ordering::AcqRel);
                    query_host_terminal_theme();
                }
                let pixel_mouse_available =
                    pixel_geometry_exact && state.host_sgr_pixel_mouse == Some(true);
                if !pixel_mouse_available && host_sgr_pixels_active.load(Ordering::Acquire) {
                    set_mouse_capture(state.mouse_capture_active, false)
                        .map_err(ClientError::ConnectionFailed)?;
                    host_sgr_pixels_active.store(false, Ordering::Release);
                } else {
                    refresh_host_mouse_capture(
                        state.mouse_capture_active,
                        host_sgr_pixels_active.load(Ordering::Acquire),
                    );
                }
                // A host that reset its modes (a reconnect or window reload)
                // stops sending focus reports, so a resize is the one
                // dependable trigger to restore them.
                refresh_host_keyboard_protocol(
                    _terminal_guard,
                    state.keyboard_report_all_active,
                    true,
                );
                state.reported_size = (new_cols, new_rows);
                state.reported_cell_size = (cell_width_px, cell_height_px);
                state.pixel_geometry_exact = pixel_geometry_exact;
                // Resizing invalidates both the host-side blit baseline and pane hit geometry.
                state.request_repaint();
                if let Some(shell) = state.shell.as_mut() {
                    shell.set_graphics_cell_size(cell_width_px, cell_height_px);
                    shell.invalidate_pane_surface();
                }
                let msg = if let Some(shell) = &state.shell {
                    client_shell_resize_message(
                        shell,
                        new_cols,
                        new_rows,
                        cell_width_px,
                        cell_height_px,
                        pixel_mouse_available,
                    )
                } else {
                    ClientMessage::Resize {
                        cols: new_cols,
                        rows: new_rows,
                        cell_width_px,
                        cell_height_px,
                        pixel_mouse: pixel_mouse_available,
                    }
                };
                if let Some(activation) = pending_activation.as_mut() {
                    if let Err(error) = activation.update_resize(msg, &mut write_stream) {
                        rollback_endpoint_activation(
                            &mut state,
                            &mut write_stream,
                            &mut pending_activation,
                            error,
                            false,
                        );
                    }
                } else if let Err(e) = write_to_server(&mut write_stream, &msg) {
                    return Err(ClientError::ConnectionLost(e));
                }
            }
            ClientLoopEvent::EndpointSupervisor(event) => match event {
                endpoint::EndpointSupervisorEvent::Status {
                    endpoint_id,
                    generation,
                    status,
                    message,
                } => {
                    handle_endpoint_status(
                        &mut state,
                        &mut supervisors,
                        endpoint_id,
                        generation,
                        status,
                        message,
                        now,
                        federated,
                        local_handed_off,
                    )?;
                }
                endpoint::EndpointSupervisorEvent::Connected {
                    endpoint_id,
                    generation,
                    reader,
                    writer,
                    negotiation,
                } => {
                    if !supervisors.record_status(
                        &endpoint_id,
                        generation,
                        endpoint::ClientEndpointStatus::Online,
                        now,
                    ) {
                        continue;
                    }
                    if endpoint_id.is_local() {
                        let follow = handoff::federated_local_follows_build(
                            true,
                            local_handed_off,
                            &crate::build_info::version(),
                            negotiation.server_version(),
                            std::env::var(reexec::REEXEC_ENV_VAR).ok().as_deref(),
                        );
                        local_handed_off = false;
                        if follow {
                            info!(
                                server_version = negotiation.server_version().unwrap_or("unknown"),
                                "Local came back on another build after a live handoff; following it"
                            );
                            return Err(handoff::federated_handoff_exit());
                        }
                    }
                    let surface_decoder = negotiated_surface_decoder(&negotiation);
                    let agent_view_projection_supported = negotiation.supports_capability(
                        crate::protocol::endpoint::AGENT_VIEW_PROJECTION_CAPABILITY,
                    );
                    let spawn_on_machine = negotiation.supports_capability(
                        crate::protocol::endpoint::SPAWN_ON_MACHINE_CAPABILITY,
                    );
                    let inactive_surface_methods = negotiation.supports_capability(
                        crate::protocol::endpoint::INACTIVE_SURFACE_METHODS_CAPABILITY,
                    );
                    let frame = state.shell.as_mut().and_then(|shell| {
                        shell.set_endpoint_spawn_on_machine(&endpoint_id, spawn_on_machine);
                        shell.set_endpoint_takes_inactive_methods(
                            &endpoint_id,
                            inactive_surface_methods,
                        );
                        shell.set_endpoint_server_version(
                            &endpoint_id,
                            negotiation.server_version().map(str::to_owned),
                        );
                        shell.set_endpoint_methods_for(&endpoint_id, Some(negotiation.methods()));
                        shell.set_endpoint_agent_view_projection_supported(
                            &endpoint_id,
                            agent_view_projection_supported,
                        );
                        shell.compose(state.reported_size.0, state.reported_size.1)
                    });
                    let reader_quit = writer.stop_handle();
                    #[cfg(unix)]
                    state.start_endpoint_graphics_generation(&endpoint_id, generation);
                    write_stream.insert(
                        endpoint_id.clone(),
                        writer,
                        generation,
                        negotiation,
                        false,
                    );
                    if let Some(frame) = frame {
                        state.present_frame(frame);
                    }
                    let reader_tx = event_tx.clone();
                    std::thread::spawn(move || {
                        server_reader_thread(
                            reader,
                            reader_tx,
                            &reader_quit,
                            MAX_GRAPHICS_FRAME_SIZE,
                            endpoint_id,
                            generation,
                            surface_decoder,
                        );
                    });
                }
            },
            ClientLoopEvent::ActivateEndpoint {
                endpoint_id,
                target,
                force,
            } => {
                if !endpoint_catalog.select_endpoint(&endpoint_id) {
                    continue;
                }
                if let Err(error) = endpoint_catalog.store_selection() {
                    warn!(%error, "failed to persist desired endpoint selection");
                }
                if hold_activation_for_quiet_link(&mut state, &write_stream, &endpoint_id, &target)
                {
                    // Selected: it is activated on this target once its link is back.
                    continue;
                }
                begin_endpoint_activation(
                    &mut state,
                    &mut write_stream,
                    &mut endpoint_commands,
                    &mut pending_activation,
                    &mut next_surface_serial,
                    endpoint_id,
                    target,
                    force,
                    now,
                    &mut scheduled_activation,
                )?;
            }
            ClientLoopEvent::ServerMessage {
                endpoint_id,
                generation,
                message,
            } => {
                if !write_stream.accepts(&endpoint_id, generation) {
                    continue;
                }
                write_stream.received(&endpoint_id, generation, now);
                supervisors.received(&endpoint_id, generation);
                // Retirements belong to the exact live connection, even after deactivation.
                // They must not be dropped with frozen/inactive presentation effects.
                if matches!(
                    message.as_ref(),
                    ServerMessage::GraphicsTransmissionRetired { .. }
                ) {
                    #[cfg(unix)]
                    if let ServerMessage::GraphicsTransmissionRetired {
                        transfer_id,
                        image_id,
                    } = message.as_ref()
                    {
                        let owner_active =
                            graphics_owner_is_active(&state, &write_stream, &endpoint_id);
                        state.receive_graphics_retirement(
                            &endpoint_id,
                            generation,
                            *transfer_id,
                            *image_id,
                            owner_active,
                        );
                    }
                    continue;
                }
                let endpoint_active = write_stream.active_id() == &endpoint_id
                    && write_stream
                        .connection(&endpoint_id)
                        .is_some_and(|connection| connection.surface_active);
                let activation_message = pending_activation
                    .as_ref()
                    .is_some_and(|pending| pending.accepts_endpoint(&endpoint_id, generation));
                let command_response = match message.as_ref() {
                    ServerMessage::ClientShellEndpointResponseChunk {
                        boot_id,
                        request_id,
                        ..
                    } => endpoint_commands.accepts_response(
                        &endpoint_id,
                        generation,
                        boot_id,
                        request_id,
                    ),
                    _ => false,
                };
                if !endpoint::accepts_endpoint_message(
                    endpoint_active,
                    activation_message,
                    command_response,
                    message.as_ref(),
                ) {
                    continue;
                }
                // Target presentation effects may arrive as soon as surface.set(true) is
                // acknowledged. They cannot be applied while the source frame is frozen; the
                // target receives one explicit replay after the coherent commit instead.
                if state.presentation_frozen
                    && activation_message
                    && endpoint::is_presentation_effect(message.as_ref())
                {
                    continue;
                }
                match *message {
                    ServerMessage::ClientShellSnapshot(_) => {
                        let message = "server sent an unnegotiated binary endpoint snapshot";
                        if federated || !endpoint_id.is_local() {
                            if handle_endpoint_attention(
                                &mut state,
                                &mut write_stream,
                                &mut endpoint_commands,
                                &mut supervisors,
                                &mut pending_activation,
                                &endpoint_id,
                                generation,
                                now,
                                message.into(),
                            ) {
                                clear_endpoint_host_effects(
                                    &mut state,
                                    &host_mouse_capture_active,
                                    &host_sgr_pixels_active,
                                );
                            }
                            continue;
                        }
                        return Err(ClientError::Protocol(protocol::FramingError::Io(
                            io::Error::new(io::ErrorKind::InvalidData, message),
                        )));
                    }
                    ServerMessage::PaneSurface(surface) => {
                        if activation_message {
                            let progress = pending_activation.as_mut().map(|pending| {
                                pending.receive_surface(&endpoint_id, generation, surface)
                            });
                            if matches!(progress, Some(endpoint::SurfaceActivationProgress::Ready))
                            {
                                if let Some(event) = complete_endpoint_activation(
                                    &mut state,
                                    &mut write_stream,
                                    &mut pending_activation,
                                    &mut endpoint_commands,
                                )? {
                                    scheduled_activation = Some(event);
                                }
                            }
                            continue;
                        }
                        if !endpoint_active {
                            continue;
                        }
                        let composed = if let Some(shell) = &mut state.shell {
                            shell.set_pane_surface(surface);
                            shell.compose(state.reported_size.0, state.reported_size.1)
                        } else {
                            None
                        };
                        apply_client_shell_input_source_changes(
                            &mut state,
                            &mut prefix_input_source,
                        );
                        if let Some(frame) = composed {
                            state.present_frame(frame);
                        }
                    }
                    ServerMessage::PaneSurfacePatch(patch) => {
                        let patch_started = crate::render_prof::timer();
                        let apply_started = crate::render_prof::timer();
                        let outcome = state
                            .shell
                            .as_mut()
                            .map(|shell| shell.apply_pane_surface_patch(patch));
                        crate::render_prof::duration_since(
                            "client_surface_patch.apply",
                            apply_started,
                        );
                        let compose_fallback = match outcome {
                            Some(shell::ClientPaneSurfacePatchOutcome::Applied(Some(patch))) => {
                                match state.present_surface_patch(patch) {
                                    Ok(presented) => !presented,
                                    Err(error) => {
                                        warn!(%error, "failed to present retained pane surface patch");
                                        state.request_repaint();
                                        false
                                    }
                                }
                            }
                            Some(shell::ClientPaneSurfacePatchOutcome::Applied(None)) => true,
                            Some(shell::ClientPaneSurfacePatchOutcome::Rejected) | None => false,
                        };
                        apply_client_shell_input_source_changes(
                            &mut state,
                            &mut prefix_input_source,
                        );
                        if compose_fallback {
                            let composed = state.shell.as_mut().and_then(|shell| {
                                shell.compose(state.reported_size.0, state.reported_size.1)
                            });
                            if let Some(frame) = composed {
                                state.present_frame(frame);
                            }
                        }
                        crate::render_prof::duration_since(
                            "client_surface_patch.total",
                            patch_started,
                        );
                        crate::render_prof::flush_if_due();
                    }
                    ServerMessage::Terminal(frame) => {
                        if state.kitty_graphics_enabled
                            && contains_kitty_graphics_bytes(&frame.bytes)
                        {
                            record_received_kitty_graphics(&frame.bytes);
                        }
                        let mut stdout = io::stdout();
                        let _ = stdout.write_all(&frame.bytes);
                        let _ = stdout.flush();
                    }
                    ServerMessage::Graphics { bytes } => {
                        if state.kitty_graphics_enabled {
                            record_received_kitty_graphics(&bytes);
                            let mut stdout = io::stdout();
                            let _ = stdout.write_all(&bytes);
                            let _ = stdout.flush();
                        }
                    }
                    ServerMessage::TerminalBell { count } => {
                        if let Err(err) =
                            crate::terminal_effects::write_terminal_bells(&mut io::stdout(), count)
                        {
                            warn!(err = %err, "failed to emit terminal bell");
                        }
                    }
                    ServerMessage::GraphicsFile {
                        path,
                        expected_len,
                        image_id,
                        transfer_id,
                        leading,
                        control,
                        surface_asset,
                    } => {
                        // Never interpret an SSH server's filesystem path on this host,
                        // including legacy peers that send files without negotiation.
                        if !server_graphics_files_allowed(&endpoint_id, is_remote_client_process())
                        {
                            write_stream.send_to(
                                &endpoint_id,
                                &ClientMessage::GraphicsTransmissionResult {
                                    transfer_id,
                                    image_id,
                                    success: false,
                                },
                            );
                            continue;
                        }
                        #[cfg(unix)]
                        {
                            let retirement = state.match_retired_direct_graphics(
                                &endpoint_id,
                                generation,
                                transfer_id,
                                image_id,
                            );
                            if retirement == RetiredDirectGraphicsMatch::Exact {
                                continue;
                            }
                            let surface_asset_valid = match (state.shell.as_ref(), &surface_asset) {
                                (Some(shell), Some(asset)) => {
                                    shell.accepts_direct_graphics_asset(asset, image_id)
                                }
                                (None, None) => true,
                                _ => false,
                            };
                            let native = surface_asset.as_ref().is_some_and(|asset| {
                                matches!(
                                    asset.source,
                                    crate::protocol::SurfaceGraphicsSource::Terminal { .. }
                                )
                            });
                            let native_valid = !native
                                || surface_asset.as_ref().is_some_and(|asset| {
                                    !state.presentation_frozen
                                        && state.disabled_native_graphics.get(&endpoint_id)
                                            != Some(&generation)
                                        && graphics_owner_is_active(
                                            &state,
                                            &write_stream,
                                            &endpoint_id,
                                        )
                                        && leading.is_empty()
                                        && asset.format
                                            == crate::protocol::SurfaceGraphicsFormat::Rgba
                                        && expected_len == asset.data_len
                                        && control
                                            == format!(
                                                "a=t,f=32,s={},v={},i={image_id},q=0",
                                                asset.image_width, asset.image_height
                                            )
                                });
                            let valid = retirement != RetiredDirectGraphicsMatch::Saturated
                                && state.kitty_graphics_enabled
                                && native_valid
                                && surface_asset_valid
                                && usize::try_from(expected_len).ok().is_some_and(|len| {
                                    let path = std::path::Path::new(&path);
                                    let valid_source = crate::pane_graphics_files::validate_direct_source(path, len).is_ok()
                                        || (native && crate::pane_graphics_files::validate_native_source(path, len).is_ok());
                                    valid_source && direct_graphics::valid_control(&control, image_id, len)
                                })
                                && state
                                    .direct_graphics_response
                                    .lock()
                                    .is_ok_and(|mut matcher| matcher.arm(transfer_id, image_id));
                            let sent = if valid {
                                let mut command = Vec::new();
                                crate::kitty_graphics::encode_kitty_regular_file(
                                    &mut command,
                                    &leading,
                                    &control,
                                    &path,
                                );
                                let mut stdout = io::stdout();
                                let written = state
                                    .flush_native_cleanup(&mut stdout)
                                    .and_then(|()| stdout.write_all(&command))
                                    .and_then(|()| stdout.flush())
                                    .is_ok();
                                if written {
                                    record_received_kitty_graphics(&command);
                                }
                                written
                            } else {
                                false
                            };
                            if sent {
                                if let Some(asset) = surface_asset {
                                    state.pending_surface_graphics.insert(
                                        (endpoint_id.clone(), generation, transfer_id, image_id),
                                        asset,
                                    );
                                }
                                if let Ok(mut matcher) = state.direct_graphics_response.lock() {
                                    matcher.start(transfer_id);
                                }
                                let started = ClientMessage::GraphicsTransmissionStarted {
                                    transfer_id,
                                    image_id,
                                };
                                write_stream.send_to(&endpoint_id, &started);
                            } else {
                                state.pending_surface_graphics.remove(&(
                                    endpoint_id.clone(),
                                    generation,
                                    transfer_id,
                                    image_id,
                                ));
                                if let Ok(mut matcher) = state.direct_graphics_response.lock() {
                                    if valid {
                                        matcher.retire(transfer_id);
                                    } else {
                                        matcher.cancel(transfer_id);
                                    }
                                }
                                let result = ClientMessage::GraphicsTransmissionResult {
                                    transfer_id,
                                    image_id,
                                    success: false,
                                };
                                write_stream.send_to(&endpoint_id, &result);
                            }
                        }
                        #[cfg(not(unix))]
                        let _ = (
                            path,
                            expected_len,
                            image_id,
                            transfer_id,
                            leading,
                            control,
                            surface_asset,
                        );
                    }
                    ServerMessage::GraphicsTransmissionRetired { .. } => {
                        unreachable!("retirements are handled before presentation gating")
                    }
                    ServerMessage::ServerShutdown { reason } => {
                        if !federated && endpoint_id.is_local() {
                            return Err(ClientError::ServerShutdown { reason });
                        }
                        if endpoint_id.is_local()
                            && reason.as_deref()
                                == Some(crate::protocol::LIVE_HANDOFF_SHUTDOWN_REASON)
                        {
                            local_handed_off = true;
                        }
                        write_stream.fail(
                            &endpoint_id,
                            io::Error::new(
                                io::ErrorKind::ConnectionAborted,
                                reason.unwrap_or_else(|| "server stopped".into()),
                            ),
                        );
                    }
                    ServerMessage::Notify {
                        kind,
                        message,
                        body,
                    } => {
                        if state.shell.is_none() {
                            handle_notify(kind, &message, body.as_deref(), &state.sound_config);
                        }
                    }
                    ServerMessage::SemanticNotification(event) => {
                        if state.shell.is_some() {
                            let (effects, frame) = {
                                let shell = state.shell.as_mut().expect("checked shell mode");
                                let (effects, repaint) = shell.receive_notification(
                                    &endpoint_id,
                                    event,
                                    std::time::Instant::now(),
                                );
                                let frame = repaint
                                    .then(|| {
                                        shell.compose(state.reported_size.0, state.reported_size.1)
                                    })
                                    .flatten();
                                (effects, frame)
                            };
                            handle_shell_notification_effects(
                                effects,
                                &state.sound_config,
                                #[cfg(windows)]
                                &event_tx,
                            );
                            if let Some(frame) = frame {
                                state.present_frame(frame);
                            }
                        }
                    }
                    ServerMessage::ClientShellError { message } => {
                        if let Some(shell) = state.shell.as_mut() {
                            if shell.receive_machine_error(&endpoint_id, "Paste rejected", message)
                            {
                                let frame =
                                    shell.compose(state.reported_size.0, state.reported_size.1);
                                if let Some(frame) = frame {
                                    state.present_frame(frame);
                                }
                            }
                        }
                    }
                    ServerMessage::ClientShellEndpointResponseChunk {
                        boot_id,
                        request_id,
                        final_chunk,
                        data,
                    } => {
                        if pending_activation.as_ref().is_some_and(|pending| {
                            pending.accepts_response(
                                &endpoint_id,
                                generation,
                                &boot_id,
                                &request_id,
                            )
                        }) {
                            if !final_chunk {
                                rollback_endpoint_activation(
                                    &mut state,
                                    &mut write_stream,
                                    &mut pending_activation,
                                    "endpoint returned a chunked activation acknowledgement".into(),
                                    false,
                                );
                                continue;
                            }
                            let progress = pending_activation.as_mut().map(|pending| {
                                pending.receive_response_for_boot(
                                    &endpoint_id,
                                    generation,
                                    &boot_id,
                                    &request_id,
                                    &data,
                                    &mut write_stream,
                                )
                            });
                            match progress {
                                Some(endpoint::SurfaceActivationProgress::Ready) => {
                                    if let Some(event) = complete_endpoint_activation(
                                        &mut state,
                                        &mut write_stream,
                                        &mut pending_activation,
                                        &mut endpoint_commands,
                                    )? {
                                        scheduled_activation = Some(event);
                                    }
                                }
                                Some(endpoint::SurfaceActivationProgress::Rejected {
                                    message,
                                    source_release_rejected,
                                }) => {
                                    rollback_endpoint_activation(
                                        &mut state,
                                        &mut write_stream,
                                        &mut pending_activation,
                                        message,
                                        source_release_rejected,
                                    );
                                }
                                _ => {}
                            }
                            continue;
                        }
                        if request_id.starts_with("client-shell-surface:") {
                            continue;
                        }
                        let completed = endpoint_commands
                            .receive_chunk(
                                &endpoint_id,
                                generation,
                                &boot_id,
                                &request_id,
                                final_chunk,
                                data,
                            )
                            .map_err(ClientError::ConnectionLost)?;
                        let Some(completed) = completed else {
                            continue;
                        };
                        let (repaint, actions) = state.shell.as_mut().map_or_else(
                            || (false, Vec::new()),
                            |shell| {
                                if completed.generation == generation
                                    && (shell.endpoint_is_active(&completed.endpoint_id)
                                        || shell.request_is_elsewhere(&completed.request_id))
                                {
                                    shell.handle_endpoint_result(
                                        &completed.boot_id,
                                        &completed.request_id,
                                        completed.result,
                                    )
                                } else {
                                    (
                                        shell.cancel_endpoint_request(&completed.request_id),
                                        Vec::new(),
                                    )
                                }
                            },
                        );
                        if let Some(shell) = state.shell.as_mut() {
                            shell.reconcile_input_source();
                        }
                        apply_client_shell_input_source_changes(
                            &mut state,
                            &mut prefix_input_source,
                        );
                        let (replay_mouse, dispatch_repaint) = dispatch_client_shell_actions(
                            actions,
                            &mut endpoint_commands,
                            &mut write_stream,
                            state.shell.as_mut(),
                            &mut state.detached_process_children,
                            &mut scheduled_activation,
                        )?;
                        let repaint = repaint || dispatch_repaint;
                        if replay_mouse.is_empty() {
                            if repaint {
                                if let Some(frame) = state.shell.as_mut().and_then(|shell| {
                                    shell.compose(state.reported_size.0, state.reported_size.1)
                                }) {
                                    state.present_frame(frame);
                                }
                            }
                        } else {
                            let (outcome, frame) = {
                                let shell = state.shell.as_mut().expect("shell endpoint response");
                                let mut outcome = shell.replay_mouse_events(replay_mouse);
                                outcome.repaint |= repaint;
                                let frame = outcome
                                    .repaint
                                    .then(|| {
                                        shell.compose(state.reported_size.0, state.reported_size.1)
                                    })
                                    .flatten();
                                (outcome, frame)
                            };
                            if finish_client_shell_input(
                                &mut state,
                                outcome,
                                frame,
                                &mut write_stream,
                                &mut pending_activation,
                                &mut endpoint_commands,
                                &mut prefix_input_source,
                                &mut scheduled_activation,
                            )? {
                                return Ok(());
                            }
                        }
                    }
                    ServerMessage::Clipboard { data } => {
                        if forward_clipboard(&data) {
                            let (width, height) = state.reported_size;
                            let frame = state.shell.as_mut().and_then(|shell| {
                                shell
                                    .show_forwarded_copy_feedback(&data, std::time::Instant::now())
                                    .then(|| shell.compose(width, height))
                                    .flatten()
                            });
                            if let Some(frame) = frame {
                                state.present_frame(frame);
                            }
                        }
                        let _ = io::stdout().flush();
                    }
                    ServerMessage::WindowTitle { title } => {
                        let _ = crate::terminal_effects::write_window_title(
                            &mut io::stdout(),
                            title.as_deref(),
                        );
                    }
                    ServerMessage::ReloadSoundConfig => apply_reload(
                        &mut state,
                        &mut write_stream,
                        &mut pending_activation,
                        &host_mouse_capture_active,
                        &host_sgr_pixels_active,
                        &mut prefix_input_source,
                    )?,
                    ServerMessage::MouseCapture {
                        enabled,
                        sgr_pixels,
                    } => {
                        state.endpoint_mouse_capture_requested = enabled;
                        state.endpoint_sgr_pixels_requested = sgr_pixels;
                        let enabled =
                            effective_mouse_capture(enabled, state.direct_mouse_capture_preference);
                        let next_sgr_pixels = effective_sgr_pixel_mouse(
                            enabled,
                            state.sgr_pixels_requested(),
                            state.pixel_mouse_available(),
                        );
                        let mouse_mode_changed = enabled != state.mouse_capture_active
                            || next_sgr_pixels != host_sgr_pixels_active.load(Ordering::Acquire);
                        #[cfg(windows)]
                        if enabled && is_ssh_session() {
                            _terminal_guard
                                .recover_windows_virtual_terminal_input()
                                .map_err(ClientError::ConnectionFailed)?;
                        }
                        if mouse_mode_changed {
                            set_mouse_capture(enabled, next_sgr_pixels)
                                .map_err(ClientError::ConnectionFailed)?;
                        }
                        #[cfg(windows)]
                        if enabled && !is_ssh_session() {
                            _terminal_guard
                                .recover_windows_virtual_terminal_input()
                                .map_err(ClientError::ConnectionFailed)?;
                        }
                        state.mouse_capture_active = enabled;
                        host_mouse_capture_active.store(enabled, Ordering::Release);
                        host_sgr_pixels_active.store(next_sgr_pixels, Ordering::Release);
                    }
                    ServerMessage::DirectTerminalKeyboardProtocol {
                        flags,
                        modify_other_keys_level,
                    } => {
                        if state.attach_escape.is_some() {
                            crate::terminal_modes::set_direct_host_keyboard_protocol(
                                &mut io::stdout(),
                                &mut state.direct_keyboard_protocol,
                                flags,
                                modify_other_keys_level,
                            )
                            .map_err(ClientError::ConnectionFailed)?;
                        }
                    }
                    ServerMessage::ClientShellKeyboardReportAll { enabled } => {
                        if state.shell.is_some() {
                            state.pane_keyboard_report_all = enabled;
                            sync_client_shell_keyboard_report_all(&mut state)?;
                        }
                    }
                    ServerMessage::EndpointControl { kind, data } => {
                        if kind == crate::protocol::endpoint::PRESENTATION_EFFECTS_READY_KIND {
                            let progress = pending_activation.as_mut().map(|activation| {
                                activation.receive_presentation_effects_ready(
                                    &endpoint_id,
                                    generation,
                                    &data,
                                )
                            });
                            if matches!(progress, Some(endpoint::SurfaceActivationProgress::Ready))
                            {
                                if let Some(event) = complete_endpoint_activation(
                                    &mut state,
                                    &mut write_stream,
                                    &mut pending_activation,
                                    &mut endpoint_commands,
                                )? {
                                    scheduled_activation = Some(event);
                                }
                            }
                            continue;
                        }
                        let snapshot = match endpoint::decode_endpoint_control(&kind, &data) {
                            Ok(endpoint::EndpointControlMessage::ClipboardOrigin(origin)) => {
                                if let Some(shell) = state.shell.as_mut() {
                                    shell.cache_clipboard_origin(
                                        &endpoint_id,
                                        Some(generation),
                                        origin,
                                    );
                                }
                                continue;
                            }
                            Ok(endpoint::EndpointControlMessage::HealthPong) => {
                                write_stream.pong_received(&endpoint_id, generation);
                                continue;
                            }
                            Ok(endpoint::EndpointControlMessage::AgentViewProjection(
                                projection,
                            )) => {
                                if let Some(shell) = state.shell.as_mut() {
                                    shell.set_endpoint_agent_view_projection_for_generation(
                                        &endpoint_id,
                                        generation,
                                        projection,
                                    );
                                }
                                continue;
                            }
                            Ok(endpoint::EndpointControlMessage::AgentCompletions(projection)) => {
                                if let Some(shell) = state.shell.as_mut() {
                                    shell.set_endpoint_agent_completions(
                                        &endpoint_id,
                                        generation,
                                        projection,
                                    );
                                }
                                continue;
                            }
                            Ok(endpoint::EndpointControlMessage::Ignored) => {
                                debug!(%kind, "ignoring unknown endpoint control message");
                                continue;
                            }
                            Ok(endpoint::EndpointControlMessage::Snapshot(snapshot)) => snapshot,
                            Err(message)
                                if federated
                                    || !endpoint::protocol_failure_is_fatal(&endpoint_id) =>
                            {
                                if handle_endpoint_attention(
                                    &mut state,
                                    &mut write_stream,
                                    &mut endpoint_commands,
                                    &mut supervisors,
                                    &mut pending_activation,
                                    &endpoint_id,
                                    generation,
                                    now,
                                    message,
                                ) {
                                    clear_endpoint_host_effects(
                                        &mut state,
                                        &host_mouse_capture_active,
                                        &host_sgr_pixels_active,
                                    );
                                }
                                continue;
                            }
                            Err(message) => {
                                return Err(ClientError::Protocol(protocol::FramingError::Io(
                                    io::Error::new(io::ErrorKind::InvalidData, message),
                                )));
                            }
                        };
                        let projection_pending = activation_message;
                        let activation_progress = activation_message
                            .then(|| {
                                pending_activation.as_mut().map(|pending| {
                                    pending.receive_snapshot(&endpoint_id, generation, &snapshot)
                                })
                            })
                            .flatten();
                        install_client_shell_snapshot(
                            &mut state,
                            &endpoint_id,
                            snapshot,
                            projection_pending,
                            &mut write_stream,
                            &mut prefix_input_source,
                        )?;
                        if matches!(
                            activation_progress,
                            Some(endpoint::SurfaceActivationProgress::Ready)
                        ) {
                            if let Some(event) = complete_endpoint_activation(
                                &mut state,
                                &mut write_stream,
                                &mut pending_activation,
                                &mut endpoint_commands,
                            )? {
                                scheduled_activation = Some(event);
                            }
                        }
                        write_stream.mark_ready(&endpoint_id, generation);
                        supervisors.mark_ready(&endpoint_id, generation, now);
                        if endpoint_id.is_local() {
                            if let Some(event) =
                                take_ready_local_activation(&mut state, &write_stream)
                            {
                                scheduled_activation = Some(event);
                                continue;
                            }
                        }
                        let selected_endpoint = endpoint_catalog
                            .selected_profile
                            .as_ref()
                            .map_or(endpoint::ClientEndpointId::Local, |profile_id| {
                                endpoint::ClientEndpointId::Ssh(profile_id.clone())
                            });
                        if let Some(event) = selected_endpoint_activation(
                            &mut state,
                            &write_stream,
                            selected_endpoint,
                            pending_activation.is_none(),
                        ) {
                            scheduled_activation = Some(event);
                        }
                    }
                    ServerMessage::Welcome { .. } => {
                        debug!("received unexpected Welcome in main loop");
                    }
                }
            }
            ClientLoopEvent::ServerDisconnected {
                endpoint_id,
                generation,
            } => {
                if !write_stream.accepts(&endpoint_id, generation) {
                    continue;
                }
                write_stream.fail(
                    &endpoint_id,
                    io::Error::new(io::ErrorKind::UnexpectedEof, "connection was lost"),
                );
            }
            ClientLoopEvent::Timer => {
                client_timer.fired();
                #[cfg(unix)]
                if let Ok(mut matcher) = state.direct_graphics_response.lock() {
                    matcher.expire();
                }
                state
                    .detached_process_children
                    .retain_mut(|child| child.try_wait().ok().flatten().is_none());
                #[cfg(unix)]
                tick_remote_dormancy(&mut input_clock, &mut supervisors, &mut write_stream, now);
                write_stream.tick_health(now);
                #[cfg(unix)]
                let remotes_dormant = input_clock.is_dormant();
                #[cfg(not(unix))]
                let remotes_dormant = false;
                handle_transport_failures(
                    &mut state,
                    &mut write_stream,
                    &mut endpoint_commands,
                    &mut supervisors,
                    &mut pending_activation,
                    now,
                    &DormantLinkPolicy {
                        dormant: remotes_dormant,
                        federated,
                        remote_local: remote_local_path.as_deref(),
                    },
                    &host_mouse_capture_active,
                    &host_sgr_pixels_active,
                )?;
                // A revoked transport changes the safe rollback destination. Handle those
                // failures before applying a timeout to the remaining activation phase.
                if pending_activation
                    .as_ref()
                    .is_some_and(|activation| activation.expired(now))
                {
                    let endpoint_id = pending_activation
                        .as_ref()
                        .map(|activation| activation.target().clone())
                        .expect("checked pending activation");
                    let label = state
                        .shell
                        .as_ref()
                        .map(|shell| shell.endpoint_label(&endpoint_id).to_owned())
                        .unwrap_or_else(|| "Endpoint".into());
                    rollback_endpoint_activation(
                        &mut state,
                        &mut write_stream,
                        &mut pending_activation,
                        format!("{label} did not produce a coherent surface in time"),
                        false,
                    );
                }
                if state.shell.is_some() {
                    let expired_endpoints = endpoint_commands
                        .expire(now)
                        .into_iter()
                        .filter(|expired| {
                            write_stream.accepts(&expired.endpoint_id, expired.generation)
                        })
                        .collect::<Vec<_>>();
                    let (effects, mut outcome, activity_step) = {
                        let shell = state.shell.as_mut().expect("checked shell mode");
                        let mut outcome = shell.tick_selection_autoscroll(now);
                        shell.tick_wheel_glide(now, &mut outcome);
                        shell.tick_zero_peek(now, &mut outcome);
                        shell.tick_todo_panel(&mut outcome);
                        shell.tick_notification_center(&mut outcome);
                        shell.tick_todo_editor(&mut outcome);
                        shell.tick_move_picker(&mut outcome);
                        shell.tick_todo_board(&mut outcome);
                        shell.tick_work_panel(&mut outcome);
                        for expired in expired_endpoints {
                            if !shell.endpoint_is_active(&expired.endpoint_id)
                                && !shell.request_is_elsewhere(&expired.request_id)
                            {
                                continue;
                            }
                            let (repaint, actions) = shell.handle_endpoint_result(
                                &expired.boot_id,
                                &expired.request_id,
                                expired.result,
                            );
                            outcome.repaint |= repaint;
                            outcome.actions.extend(actions);
                        }
                        shell.tick_remembered(now, std::time::SystemTime::now());
                        outcome.repaint |= shell.tick_stopped(now, std::time::SystemTime::now());
                        let (effects, notification_repaint) = shell.tick_notifications(now);
                        outcome.repaint |= notification_repaint
                            | shell.tick_copy_feedback(now)
                            | shell.tick_workspace_highlight(now)
                            | shell.tick_endpoint_error(now)
                            | shell.tick_ghosts(now)
                            | shell.tick_pane_note(now, |id| supervisors.next_try(id))
                            | shell.tick_sort_motion(now)
                            | shell.tick_pane_labels(now)
                            | shell.tick_repeat_window(now);
                        (effects, outcome, shell.tick_activity(now))
                    };
                    if activity_step && !outcome.repaint {
                        outcome.repaint = !state.present_activity_step();
                    }
                    let (cols, rows) = state.reported_size;
                    let shell = state.shell.as_mut().filter(|_| outcome.repaint);
                    let frame = shell.and_then(|shell| shell.compose(cols, rows));
                    handle_shell_notification_effects(
                        effects,
                        &state.sound_config,
                        #[cfg(windows)]
                        &event_tx,
                    );
                    if finish_client_shell_input(
                        &mut state,
                        outcome,
                        frame,
                        &mut write_stream,
                        &mut pending_activation,
                        &mut endpoint_commands,
                        &mut prefix_input_source,
                        &mut scheduled_activation,
                    )? {
                        return Ok(());
                    }
                }
            }
        }
    }

    // Clean exit (Ctrl+C). Send Detach before closing.
    let detach = ClientMessage::Detach;
    let _ = write_to_server(&mut write_stream, &detach);
    let _ = io::stdout().flush();

    Ok(())
}

#[cfg(test)]
mod tests;

#[cfg(all(test, unix))]
mod person_act_tests {
    use super::{events_are_person_acts, sgr_mouse_is_person_act};
    use crate::raw_input::RawInputEvent;
    use crossterm::event::{KeyModifiers, MouseButton, MouseEvent, MouseEventKind};

    fn mouse(kind: MouseEventKind) -> RawInputEvent {
        RawInputEvent::Mouse(MouseEvent {
            kind,
            column: 3,
            row: 4,
            modifiers: KeyModifiers::NONE,
        })
    }

    // M7 (core-phase5 D3): a bare pointer motion over the window renews no
    // core machine lease; a click, a drag, a scroll or a paste does.
    #[test]
    fn a_pointer_motion_is_no_persons_act_for_a_lease() {
        assert!(!events_are_person_acts(&[mouse(MouseEventKind::Moved)]));
        assert!(!events_are_person_acts(&[
            mouse(MouseEventKind::Moved),
            mouse(MouseEventKind::Moved)
        ]));
        assert!(events_are_person_acts(&[mouse(MouseEventKind::Down(
            MouseButton::Left
        ))]));
        assert!(events_are_person_acts(&[mouse(MouseEventKind::Drag(
            MouseButton::Left
        ))]));
        assert!(events_are_person_acts(&[mouse(MouseEventKind::ScrollUp)]));
        assert!(events_are_person_acts(&[RawInputEvent::Paste("x".into())]));
        assert!(!events_are_person_acts(&[RawInputEvent::OuterFocusGained]));
        // SGR pixel reports: 35 is a motion with no button, 32 a left drag,
        // 0 a press, 64 a wheel.
        assert!(!sgr_mouse_is_person_act(b"\x1b[<35;120;40M"));
        assert!(!sgr_mouse_is_person_act(
            b"\x1b[<35;120;40M\x1b[<35;121;40M"
        ));
        assert!(sgr_mouse_is_person_act(b"\x1b[<32;120;40M"));
        assert!(sgr_mouse_is_person_act(b"\x1b[<0;120;40M"));
        assert!(sgr_mouse_is_person_act(b"\x1b[<64;120;40M"));
    }
}
