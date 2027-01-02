use super::*;

/// Internal events for the client event loop.
pub(super) enum ClientLoopEvent {
    /// Host input bytes, one framed chunk. `alt_from_held_escape`: the chunk is a legacy Alt key
    /// the reader made of an ESC held from its previous read (fork issue 331).
    #[cfg(unix)]
    StdinInput {
        data: Vec<u8>,
        alt_from_held_escape: bool,
    },
    #[cfg(unix)]
    PixelMouse(Vec<u8>, crate::input::mouse::HostGeometry),
    #[cfg(unix)]
    DirectGraphicsResponse(direct_graphics::Response),
    #[cfg(windows)]
    StdinEvents(Vec<crate::protocol::ClientInputEvent>),
    #[cfg(windows)]
    NotificationActivated(shell::ClientSystemNotificationTarget),
    /// SIGCONT: this client has the terminal back after a stop.
    #[cfg(unix)]
    TerminalRegained,
    /// A remote viewer: this machine installed another build (fork issue 486).
    #[cfg(unix)]
    InstalledBuildChanged,
    /// A remote viewer: this machine's config file changed (fork issue 552).
    OwnConfigChanged,
    Resize(u16, u16, u32, u32, bool),
    TerminalUnavailable(io::Error),
    /// The clipboard's answer to an image paste key (`paste_hold`).
    ClipboardImageRead(paste_hold::ClipboardAnswer),
    ServerMessage {
        endpoint_id: endpoint::ClientEndpointId,
        generation: u64,
        message: Box<ServerMessage>,
    },
    ServerDisconnected {
        endpoint_id: endpoint::ClientEndpointId,
        generation: u64,
    },
    EndpointSupervisor(endpoint::EndpointSupervisorEvent),
    EndpointCatalog(Result<Vec<endpoint::SavedSshEndpoint>, String>),
    /// The core machines this session's primary core lists now (core-phase5
    /// D6, PR D's second read, item 3).
    #[cfg(unix)]
    CoreMachines(Vec<crate::core_machine::command::LinkedMachine>),
    /// An answer to the add-machine form (fork issue 653).
    Machine(machine_setup::MachineEvent),
    HostPower(crate::platform::HostPowerEvent),
    ActivateEndpoint {
        endpoint_id: endpoint::ClientEndpointId,
        target: Option<shell::ClientEndpointFocusTarget>,
        /// A superseded handoff deliberately starts a fresh target-on epoch even when source and
        /// latest target have the same identity after restoration.
        force: bool,
    },
    Timer,
}

impl ClientLoopEvent {
    /// Keys, pastes and the mouse: what a person does, in order.
    pub(super) fn is_typed_input(&self) -> bool {
        #[cfg(unix)]
        return matches!(self, Self::StdinInput { .. } | Self::PixelMouse(..));
        #[cfg(windows)]
        return matches!(self, Self::StdinEvents(_));
    }
}
