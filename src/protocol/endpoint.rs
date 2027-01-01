//! Stable endpoint compatibility contract for client-owned shells.
//!
//! The endpoint generation is intentionally independent from the private
//! binary protocol used by same-install CLI, direct-terminal, and handoff
//! paths. Generation 1 is the compatibility floor for Local, SSH, and Cloud
//! shell endpoints and must remain available indefinitely unless retired for a
//! security reason. New JSON fields must be optional or have serde defaults;
//! new enum values need an `Unknown` fallback. Unknown named controls are
//! optional and ignored unless negotiated as part of the core.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::{ClientShellSnapshot, ClientSurfaceSize, ServerMessage};

pub const ENDPOINT_PROTOCOL_GENERATION: u32 = 1;
pub const ENDPOINT_HELLO_KIND: &str = "endpoint.hello.v1";
pub const ENDPOINT_WELCOME_KIND: &str = "endpoint.welcome.v1";
pub const SNAPSHOT_CODEC_V1: &str = "shell.snapshot.v1";
pub const ENDPOINT_SNAPSHOT_KIND: &str = SNAPSHOT_CODEC_V1;
pub const SURFACE_CODEC_V1: &str = "shell.surface.v1";
pub const INPUT_CODEC_V1: &str = "shell.input.semantic.v1";
pub const BLOB_CODEC_V1: &str = "shell.blob.v1";
pub const SURFACE_INTEREST_CAPABILITY: &str = "surface_interest";
pub const PRESENTATION_EFFECTS_FENCE_CAPABILITY: &str = "presentation_effects_fence";
pub const PRESENTATION_EFFECTS_SYNC_KIND: &str = "endpoint.presentation.sync.v1";
pub const PRESENTATION_EFFECTS_READY_KIND: &str = "endpoint.presentation.ready.v1";
pub const HEALTH_CHECK_CAPABILITY: &str = "health_check";
pub const HEALTH_PING_KIND: &str = "endpoint.health.ping.v1";
pub const HEALTH_PONG_KIND: &str = "endpoint.health.pong.v1";
pub const AGENT_VIEW_PROJECTION_CAPABILITY: &str = "agent_view_projection";
pub const AGENT_VIEW_PROJECTION_KIND: &str = "endpoint.agent-view.v1";
pub const AGENT_COMPLETIONS_CAPABILITY: &str = "agent_completions";
/// The server starts a pane on a Herdr Core machine when a create method
/// carries `on` (fork, core-phase5 D5): without it an older server would
/// ignore `on` and start the pane on its own host, so a client offers a
/// machine choice only when this is advertised.
pub const SPAWN_ON_MACHINE_CAPABILITY: &str = "spawn_on_machine";
/// The server does the methods of [`INACTIVE_SURFACE_METHODS`] also for a client whose surface is
/// inactive there, and moves no client's focus for them (fork issue 652). A server without it
/// answers `surface_inactive`.
pub const INACTIVE_SURFACE_METHODS_CAPABILITY: &str = "inactive_surface_methods";
/// What [`INACTIVE_SURFACE_METHODS_CAPABILITY`] promises. A longer list needs a capability of its
/// own: a server that has this one does not know the new methods. Each names its target by id,
/// never "the focused one": the client does not see what is focused there.
pub const INACTIVE_SURFACE_METHODS: &[&str] = &[
    "agent.pin",
    "agent.unpin",
    "pane.mark_seen",
    "pane.rename",
    "workspace.close",
    "workspace.pin",
    "workspace.rename",
    "workspace.save_appearance",
    "workspace.set_appearance",
    "workspace.unpin",
];
pub const AGENT_COMPLETIONS_KIND: &str = "endpoint.agent-completions.v1";

/// What a client's structural action to a view carries of the window it
/// came from (fork, core-phase5 D7, fork issue 317 M2, M3):
/// an optional `view` member of the endpoint request's JSON, beside its `id`,
/// `method` and `params`. A client sends it only to an endpoint whose
/// snapshot carried a `view_binding` (a view that checks it), so a server
/// that would ignore it is never sent it; `Request` ignores the member.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EndpointViewAction {
    /// The `view_binding` of the snapshot the window showed when the person
    /// acted.
    pub binding: u64,
    /// For a forced close: the client's request id of the unforced close
    /// whose confirmation the person answered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirms: Option<String>,
}

/// The endpoint request line `request` with `view` as its `view` member.
pub fn endpoint_request_with_view(
    request: &crate::api::schema::Request,
    view: &EndpointViewAction,
) -> serde_json::Result<String> {
    let mut value = serde_json::to_value(request)?;
    if let serde_json::Value::Object(members) = &mut value {
        members.insert("view".into(), serde_json::to_value(view)?);
    }
    serde_json::to_string(&value)
}

/// Optional clipboard provenance; the published Clipboard payload remains unchanged.
pub const CLIPBOARD_ORIGIN_KIND: &str = "endpoint.clipboard-origin.v1";
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EndpointClipboardOrigin {
    pub boot_id: String,
    pub pane_id: String,
    pub data_digest: String,
}
pub fn clipboard_data_digest(data: &str) -> String {
    use sha2::Digest;
    format!("{:x}", sha2::Sha256::digest(data.as_bytes()))
}
pub fn clipboard_origin_message(
    boot_id: &str,
    pane_id: String,
    data: &str,
) -> serde_json::Result<ServerMessage> {
    Ok(ServerMessage::EndpointControl {
        kind: CLIPBOARD_ORIGIN_KIND.into(),
        data: serde_json::to_string(&EndpointClipboardOrigin {
            boot_id: boot_id.into(),
            pane_id,
            data_digest: clipboard_data_digest(data),
        })?,
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EndpointAgentCompletions {
    pub boot_id: String,
    pub revision: u64,
    pub completions: std::collections::BTreeMap<String, u64>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EndpointClientHello {
    pub generation: u32,
    pub cell_width_px: u32,
    pub cell_height_px: u32,
    pub surface_size: ClientSurfaceSize,
    pub pixel_mouse: bool,
    pub direct_graphics: bool,
    pub endpoint_keybindings: bool,
    pub mouse_capture: bool,
    #[serde(default = "default_true")]
    pub surface_active: bool,
    /// Accept the optional cell-retaining surface encoding on this connection.
    #[serde(default)]
    pub surface_reuse: bool,
    /// Accept the optional surface-delta encoding on this connection.
    #[serde(default)]
    pub surface_delta: bool,
    /// Accept the optional scroll-aware patch encoding on this connection.
    #[serde(default)]
    pub surface_scroll: bool,
    /// Take the popup's own row in a surface's `panes`, under its terminal id, and with it
    /// the pane text requests on the popup (fork issue 712).
    #[serde(default)]
    pub popup_pane: bool,
    #[serde(default)]
    pub snapshot_codecs: Vec<String>,
    #[serde(default)]
    pub surface_codecs: Vec<String>,
    #[serde(default)]
    pub input_codecs: Vec<String>,
    #[serde(default)]
    pub blob_codecs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EndpointHandshakeError {
    pub code: String,
    pub message: String,
}

/// Optional companion to a V1 snapshot. The view payload is intentionally opaque to this
/// stable envelope so clients can ignore view language additions they do not understand.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EndpointAgentViewProjection {
    pub boot_id: String,
    pub revision: u64,
    #[serde(default)]
    pub view: Option<serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EndpointServerWelcome {
    pub generation: u32,
    pub server_version: String,
    pub snapshot_codec: String,
    pub surface_codec: String,
    pub input_codec: String,
    pub blob_codec: String,
    #[serde(default)]
    pub methods: Vec<String>,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<EndpointHandshakeError>,
}

/// The JSON envelope adds optional facts while the core serde graph stays frozen.
#[derive(Serialize)]
struct SnapshotJson<'a> {
    #[serde(flatten)]
    snapshot: &'a ClientShellSnapshot,
    #[serde(skip_serializing_if = "Option::is_none")]
    resource_facts: &'a Option<super::ClientShellResourceFacts>,
    /// A view's binding revision (fork issue 317 M2): a client sends it back
    /// with each structural action.
    #[serde(skip_serializing_if = "Option::is_none")]
    view_binding: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    popup_command_id: Option<&'a str>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    agent_repositories: &'a BTreeMap<String, String>,
}

pub fn snapshot_message(snapshot: &ClientShellSnapshot) -> serde_json::Result<ServerMessage> {
    Ok(ServerMessage::EndpointControl {
        kind: ENDPOINT_SNAPSHOT_KIND.into(),
        data: serde_json::to_string(&SnapshotJson {
            snapshot,
            resource_facts: &snapshot.resource_facts,
            view_binding: snapshot.view_binding,
            popup_command_id: snapshot.popup_command_id.as_deref(),
            agent_repositories: &snapshot.agent_repositories,
        })?,
    })
}

pub fn decode_snapshot(data: &str) -> serde_json::Result<ClientShellSnapshot> {
    // Decode required fields with their unchanged core contract. The second pass
    // ignores all core values rather than cloning an entire resource projection.
    #[derive(Deserialize)]
    struct OptionalFacts {
        #[serde(default)]
        resource_facts: Option<serde_json::Value>,
        #[serde(default)]
        view_binding: Option<u64>,
        #[serde(default)]
        popup_command_id: Option<String>,
        #[serde(default)]
        agent_repositories: BTreeMap<String, String>,
    }
    let mut snapshot: ClientShellSnapshot = serde_json::from_str(data)?;
    let extension: OptionalFacts = serde_json::from_str(data)?;
    snapshot.resource_facts = extension
        .resource_facts
        .as_ref()
        .and_then(super::ClientShellResourceFacts::decode);
    snapshot.view_binding = extension.view_binding;
    snapshot.popup_command_id = extension.popup_command_id;
    snapshot.agent_repositories = extension.agent_repositories;
    Ok(snapshot)
}

pub fn agent_completions_message(
    projection: &EndpointAgentCompletions,
) -> serde_json::Result<ServerMessage> {
    Ok(ServerMessage::EndpointControl {
        kind: AGENT_COMPLETIONS_KIND.into(),
        data: serde_json::to_string(projection)?,
    })
}

pub fn agent_view_projection_message(
    boot_id: &str,
    revision: u64,
    view: Option<&crate::api::schema::AgentViewSetParams>,
) -> serde_json::Result<ServerMessage> {
    let projection = EndpointAgentViewProjection {
        boot_id: boot_id.to_owned(),
        revision,
        view: view.map(serde_json::to_value).transpose()?,
    };
    Ok(ServerMessage::EndpointControl {
        kind: AGENT_VIEW_PROJECTION_KIND.into(),
        data: serde_json::to_string(&projection)?,
    })
}

impl EndpointClientHello {
    pub fn supports_required_codecs(&self) -> bool {
        self.snapshot_codecs
            .iter()
            .any(|codec| codec == SNAPSHOT_CODEC_V1)
            && self
                .surface_codecs
                .iter()
                .any(|codec| codec == SURFACE_CODEC_V1)
            && self
                .input_codecs
                .iter()
                .any(|codec| codec == INPUT_CODEC_V1)
            && self.blob_codecs.iter().any(|codec| codec == BLOB_CODEC_V1)
    }
}

impl EndpointServerWelcome {
    pub fn compatible(methods: Vec<String>) -> Self {
        Self {
            generation: ENDPOINT_PROTOCOL_GENERATION,
            server_version: crate::build_info::version(),
            snapshot_codec: SNAPSHOT_CODEC_V1.into(),
            surface_codec: SURFACE_CODEC_V1.into(),
            input_codec: INPUT_CODEC_V1.into(),
            blob_codec: BLOB_CODEC_V1.into(),
            methods,
            capabilities: vec![
                super::surface_reuse::CAPABILITY.into(),
                super::surface_delta::CAPABILITY.into(),
                super::surface_scroll::CAPABILITY.into(),
                SURFACE_INTEREST_CAPABILITY.into(),
                PRESENTATION_EFFECTS_FENCE_CAPABILITY.into(),
                HEALTH_CHECK_CAPABILITY.into(),
                AGENT_VIEW_PROJECTION_CAPABILITY.into(),
                AGENT_COMPLETIONS_CAPABILITY.into(),
            ],
            error: None,
        }
    }

    pub fn incompatible(code: &str, message: impl Into<String>) -> Self {
        Self {
            generation: ENDPOINT_PROTOCOL_GENERATION,
            server_version: crate::build_info::version(),
            snapshot_codec: SNAPSHOT_CODEC_V1.into(),
            surface_codec: SURFACE_CODEC_V1.into(),
            input_codec: INPUT_CODEC_V1.into(),
            blob_codec: BLOB_CODEC_V1.into(),
            methods: Vec::new(),
            capabilities: Vec::new(),
            error: Some(EndpointHandshakeError {
                code: code.into(),
                message: message.into(),
            }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hello() -> EndpointClientHello {
        EndpointClientHello {
            generation: ENDPOINT_PROTOCOL_GENERATION,
            cell_width_px: 8,
            cell_height_px: 16,
            surface_size: ClientSurfaceSize { cols: 80, rows: 24 },
            pixel_mouse: true,
            direct_graphics: false,
            endpoint_keybindings: false,
            mouse_capture: true,
            surface_active: true,
            surface_reuse: false,
            surface_delta: false,
            surface_scroll: false,
            popup_pane: false,
            snapshot_codecs: vec![SNAPSHOT_CODEC_V1.into()],
            surface_codecs: vec![SURFACE_CODEC_V1.into()],
            input_codecs: vec![INPUT_CODEC_V1.into()],
            blob_codecs: vec![BLOB_CODEC_V1.into()],
        }
    }

    fn snapshot() -> ClientShellSnapshot {
        ClientShellSnapshot {
            resource_facts: None,
            view_binding: None,
            popup_command_id: None,
            agent_repositories: Default::default(),
            boot_id: "boot".into(),
            revision: 1,
            config_diagnostic: None,
            product_announcement: None,
            update_available: None,
            update_install_command: "herdr update".into(),
            server_keybindings_toml: None,
            latest_release_notes_available: false,
            integration_updates_available: false,
            worktree_directory: String::new(),
            release_notes: None,
            focused_workspace_id: None,
            focused_tab_id: None,
            focused_pane_id: None,
            tab_bar_right: Vec::new(),
            tab_bar_right_separator: String::new(),
            agent_view_label: None,
            agent_order: Vec::new(),
            workspaces: Vec::new(),
            tabs: Vec::new(),
            panes: Vec::new(),
            agents: Vec::new(),
            commands: Vec::new(),
        }
    }

    #[test]
    fn the_popup_command_reaches_a_new_window_and_an_old_one_ignores_it() {
        let mut named = snapshot();
        named.popup_command_id = Some("cmd_popup".into());
        let ServerMessage::EndpointControl { data, .. } = snapshot_message(&named).unwrap() else {
            panic!("a snapshot");
        };
        assert_eq!(decode_snapshot(&data).unwrap(), named);
        // An old window reads the core fields only.
        let core: ClientShellSnapshot = serde_json::from_str(&data).unwrap();
        assert_eq!(core, snapshot());
        // An old server sends no such field.
        let old = serde_json::to_string(&snapshot()).unwrap();
        assert_eq!(decode_snapshot(&old).unwrap().popup_command_id, None);
    }

    #[test]
    fn the_repositories_of_agents_reach_a_new_window_and_an_old_one_ignores_them() {
        let mut sent = snapshot();
        sent.agent_repositories = BTreeMap::from([(
            "/home/dev/trees/fix".to_owned(),
            "/home/dev/shop/.git".to_owned(),
        )]);
        let ServerMessage::EndpointControl { data, .. } = snapshot_message(&sent).unwrap() else {
            panic!("a snapshot");
        };
        assert_eq!(decode_snapshot(&data).unwrap(), sent);
        let core: ClientShellSnapshot = serde_json::from_str(&data).unwrap();
        assert_eq!(core, snapshot());
        // Nothing is sent when no agent works in a worktree, as by an old server.
        let ServerMessage::EndpointControl { data, .. } = snapshot_message(&snapshot()).unwrap()
        else {
            panic!("a snapshot");
        };
        assert!(!data.contains("agent_repositories"));
        assert_eq!(decode_snapshot(&data).unwrap(), snapshot());
    }

    #[test]
    fn hello_ignores_future_named_fields() {
        let mut value = serde_json::to_value(hello()).unwrap();
        value["future_feature"] = serde_json::json!({"enabled": true});
        let decoded: EndpointClientHello = serde_json::from_value(value).unwrap();
        assert_eq!(decoded, hello());
    }

    #[test]
    fn frozen_generation_one_handshake_decodes() {
        let hello: EndpointClientHello = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/endpoint-hello-v1.json"
        )))
        .unwrap();
        assert!(hello.supports_required_codecs());

        let welcome: EndpointServerWelcome = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/endpoint-welcome-v1.json"
        )))
        .unwrap();
        assert_eq!(welcome.generation, ENDPOINT_PROTOCOL_GENERATION);
        assert_eq!(welcome.snapshot_codec, SNAPSHOT_CODEC_V1);
        assert_eq!(welcome.surface_codec, SURFACE_CODEC_V1);
        assert_eq!(welcome.input_codec, INPUT_CODEC_V1);
        assert_eq!(welcome.blob_codec, BLOB_CODEC_V1);
        assert!(welcome.capabilities.is_empty());
    }

    #[test]
    fn frozen_generation_one_snapshot_decodes() {
        let snapshot: ClientShellSnapshot = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/endpoint-snapshot-v1.json"
        )))
        .unwrap();
        assert_eq!(snapshot.boot_id, "boot-v1");
        assert_eq!(
            snapshot.workspaces[0].agent_status,
            crate::api::schema::AgentStatus::Unknown
        );
    }

    fn json_kind(value: &serde_json::Value) -> &'static str {
        match value {
            serde_json::Value::Null => "null",
            serde_json::Value::Bool(_) => "bool",
            serde_json::Value::Number(_) => "number",
            serde_json::Value::String(_) => "string",
            serde_json::Value::Array(_) => "array",
            serde_json::Value::Object(_) => "object",
        }
    }

    /// Every key path of `frozen` (the published fixture) must exist in
    /// `current` with the same JSON type; array elements are matched by index.
    /// Extra keys in `current` are allowed (compatible additions).
    fn assert_covers_fixture(frozen: &serde_json::Value, current: &serde_json::Value, path: &str) {
        assert_eq!(
            json_kind(frozen),
            json_kind(current),
            "{path}: current encoder emits a different JSON type than the v1 fixture"
        );
        match (frozen, current) {
            (serde_json::Value::Object(frozen), serde_json::Value::Object(current)) => {
                for (key, frozen_value) in frozen {
                    let child = format!("{path}.{key}");
                    let current_value = current.get(key).unwrap_or_else(|| {
                        panic!(
                            "{child}: v1 fixture key is no longer emitted by the current encoder"
                        )
                    });
                    assert_covers_fixture(frozen_value, current_value, &child);
                }
            }
            (serde_json::Value::Array(frozen), serde_json::Value::Array(current)) => {
                assert!(
                    current.len() >= frozen.len(),
                    "{path}: current encoder emits fewer array elements than the v1 fixture"
                );
                for (index, frozen_value) in frozen.iter().enumerate() {
                    assert_covers_fixture(
                        frozen_value,
                        &current[index],
                        &format!("{path}[{index}]"),
                    );
                }
            }
            _ => {}
        }
    }

    /// Fails if the current client hello encoder drops, renames or retypes a
    /// field of the published generation-1 hello (for example a
    /// `skip_serializing_if` on a required field, or a rename kept alive only
    /// by a decode-side alias).
    #[test]
    fn current_hello_encoder_covers_the_frozen_v1_fixture() {
        let fixture = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/endpoint-hello-v1.json"
        ));
        let frozen: serde_json::Value = serde_json::from_str(fixture).unwrap();
        let decoded: EndpointClientHello = serde_json::from_str(fixture).unwrap();
        let current = serde_json::to_value(&decoded).unwrap();
        assert_covers_fixture(&frozen, &current, "hello");
        let reread: EndpointClientHello = serde_json::from_value(current).unwrap();
        assert_eq!(reread, decoded);
    }

    /// Fails if `EndpointServerWelcome::compatible` stops emitting (or
    /// retypes) any key of the published generation-1 welcome, which an old
    /// client requires.
    #[test]
    fn current_welcome_encoder_covers_the_frozen_v1_fixture() {
        let frozen: serde_json::Value = serde_json::from_str(include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/endpoint-welcome-v1.json"
        )))
        .unwrap();
        let current =
            serde_json::to_value(EndpointServerWelcome::compatible(vec!["pane.focus".into()]))
                .unwrap();
        assert_covers_fixture(&frozen, &current, "welcome");
        let reread: EndpointServerWelcome = serde_json::from_value(current).unwrap();
        assert_eq!(reread.methods, vec!["pane.focus".to_string()]);
        assert_eq!(reread.generation, ENDPOINT_PROTOCOL_GENERATION);
    }

    /// Fails if the current snapshot JSON encoder (the real
    /// `snapshot_message` path) drops, renames or retypes any key path of the
    /// published generation-1 snapshot, including nested workspace, tab, pane,
    /// agent and command members. The value encoded is the fixture decoded by
    /// the current structs, so it exercises every fixture field.
    #[test]
    fn current_snapshot_encoder_covers_the_frozen_v1_fixture() {
        let fixture = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/endpoint-snapshot-v1.json"
        ));
        let frozen: serde_json::Value = serde_json::from_str(fixture).unwrap();
        let decoded = decode_snapshot(fixture).unwrap();
        let ServerMessage::EndpointControl { kind, data } = snapshot_message(&decoded).unwrap()
        else {
            panic!("snapshot is an endpoint control");
        };
        assert_eq!(kind, ENDPOINT_SNAPSHOT_KIND);
        let current: serde_json::Value = serde_json::from_str(&data).unwrap();
        assert_covers_fixture(&frozen, &current, "snapshot");
        assert_eq!(decode_snapshot(&data).unwrap(), decoded);
    }

    /// V14 (fork issue 288): the suspended state is optional JSON beside the
    /// frozen generation-1 snapshot, and a state a client does not know reads
    /// as `Unknown`.
    #[test]
    fn a_suspended_pane_reaches_clients_without_touching_the_frozen_snapshot() {
        use super::super::ClientPaneProcessState;
        let fixture = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/endpoint-snapshot-v1.json"
        ));
        let frozen: ClientShellSnapshot = serde_json::from_str(fixture).unwrap();
        let mut value: serde_json::Value = serde_json::from_str(fixture).unwrap();
        value["resource_facts"] = serde_json::json!({
            "pane_todos": {"w1:p1": {"total": 1, "open": 1}},
            "pane_process": {"w1:p1": "suspended", "w1:p2": "a_future_state"},
        });
        let json = value.to_string();

        // A client that knows only the core reads the fixture's snapshot.
        let core_only: ClientShellSnapshot = serde_json::from_str(&json).unwrap();
        assert_eq!(core_only, frozen);

        let decoded = decode_snapshot(&json).unwrap();
        let facts = decoded.resource_facts.clone().unwrap();
        assert_eq!(
            facts.pane_process,
            Some(
                [
                    ("w1:p1".to_string(), ClientPaneProcessState::Suspended),
                    ("w1:p2".to_string(), ClientPaneProcessState::Unknown),
                ]
                .into_iter()
                .collect()
            )
        );
        assert_eq!(facts.pane_todos.unwrap()["w1:p1"].open, 1);
        assert_eq!(
            bincode::serde::encode_to_vec(&decoded, bincode::config::standard()).unwrap(),
            bincode::serde::encode_to_vec(&frozen, bincode::config::standard()).unwrap(),
            "the binary core codec does not carry the fact"
        );
        let ServerMessage::EndpointControl { data, .. } = snapshot_message(&decoded).unwrap()
        else {
            panic!("snapshot JSON");
        };
        assert_eq!(decode_snapshot(&data).unwrap(), decoded);
    }

    /// V11 (fork issue 528): each space's icon and colour is optional JSON
    /// beside the frozen generation-1 snapshot, and a malformed entry drops
    /// only itself.
    #[test]
    fn space_appearance_reaches_clients_without_touching_the_frozen_snapshot() {
        use super::super::ClientWorkspaceAppearance;
        let fixture = include_str!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/endpoint-snapshot-v1.json"
        ));
        let frozen: ClientShellSnapshot = serde_json::from_str(fixture).unwrap();
        let mut value: serde_json::Value = serde_json::from_str(fixture).unwrap();
        value["resource_facts"] = serde_json::json!({
            "workspace_pins": {"w1": 1},
            "workspace_appearance": {
                "w1": {"glyph": "\u{f489}", "color": "mauve"},
                "w2": {"glyph": 7},
            },
        });
        let json = value.to_string();

        // A client that knows only the core reads the fixture's snapshot.
        let core_only: ClientShellSnapshot = serde_json::from_str(&json).unwrap();
        assert_eq!(core_only, frozen);

        let decoded = decode_snapshot(&json).unwrap();
        let facts = decoded.resource_facts.clone().unwrap();
        assert_eq!(
            facts.workspace_appearance,
            Some(
                [(
                    "w1".to_string(),
                    ClientWorkspaceAppearance {
                        glyph: Some("\u{f489}".into()),
                        color: Some("mauve".into()),
                    },
                )]
                .into_iter()
                .collect()
            )
        );
        assert_eq!(facts.workspace_pins.unwrap()["w1"], 1);
        assert_eq!(
            bincode::serde::encode_to_vec(&decoded, bincode::config::standard()).unwrap(),
            bincode::serde::encode_to_vec(&frozen, bincode::config::standard()).unwrap(),
            "the binary core codec does not carry the fact"
        );
        let ServerMessage::EndpointControl { data, .. } = snapshot_message(&decoded).unwrap()
        else {
            panic!("snapshot JSON");
        };
        assert_eq!(decode_snapshot(&data).unwrap(), decoded);
    }

    #[test]
    fn snapshot_message_uses_named_json_control() {
        let snapshot = snapshot();
        let ServerMessage::EndpointControl { kind, data } = snapshot_message(&snapshot).unwrap()
        else {
            panic!("snapshot should use endpoint control");
        };
        assert_eq!(kind, ENDPOINT_SNAPSHOT_KIND);
        let decoded: ClientShellSnapshot = serde_json::from_str(&data).unwrap();
        assert_eq!(decoded, snapshot);
    }

    #[test]
    fn agent_view_projection_is_an_optional_revision_bound_control() {
        let view = crate::api::schema::AgentViewSetParams {
            source: "example.views".into(),
            label: Some("focus".into()),
            filter: None,
            sort: Vec::new(),
        };
        let ServerMessage::EndpointControl { kind, data } =
            agent_view_projection_message("boot", 7, Some(&view)).unwrap()
        else {
            panic!("projection should use endpoint control");
        };
        assert_eq!(kind, AGENT_VIEW_PROJECTION_KIND);
        let projection: EndpointAgentViewProjection = serde_json::from_str(&data).unwrap();
        assert_eq!(projection.boot_id, "boot");
        assert_eq!(projection.revision, 7);
        assert_eq!(
            projection
                .view
                .map(serde_json::from_value)
                .transpose()
                .unwrap(),
            Some(view)
        );
    }

    #[test]
    fn snapshot_json_tolerates_future_fields_and_command_actions() {
        let mut snapshot = match snapshot_message(&snapshot()).unwrap() {
            ServerMessage::EndpointControl { data, .. } => {
                serde_json::from_str::<serde_json::Value>(&data).unwrap()
            }
            _ => unreachable!(),
        };
        snapshot["future_projection"] = serde_json::json!({"enabled": true});
        snapshot["commands"] = serde_json::json!([{
            "command_id": "future",
            "binding_label": "x",
            "binding_labels": ["x"],
            "action": "FutureAction",
            "description": null
        }]);

        let decoded: ClientShellSnapshot = serde_json::from_value(snapshot).unwrap();
        assert_eq!(
            decoded.commands[0].action,
            crate::protocol::ClientShellCommandAction::Unknown
        );
    }

    #[test]
    fn legacy_hello_defaults_to_an_active_surface() {
        let mut value = serde_json::to_value(hello()).unwrap();
        value.as_object_mut().unwrap().remove("surface_active");
        value.as_object_mut().unwrap().remove("surface_reuse");
        value.as_object_mut().unwrap().remove("surface_delta");
        value.as_object_mut().unwrap().remove("surface_scroll");
        let decoded: EndpointClientHello = serde_json::from_value(value).unwrap();
        assert!(decoded.surface_active);
        assert!(!decoded.surface_reuse);
        assert!(!decoded.surface_delta);
        assert!(!decoded.surface_scroll);
    }

    #[test]
    fn compatible_server_advertises_endpoint_lifecycle_capabilities() {
        let welcome = EndpointServerWelcome::compatible(Vec::new());
        assert_eq!(
            welcome.capabilities,
            vec![
                super::super::surface_reuse::CAPABILITY.to_string(),
                super::super::surface_delta::CAPABILITY.to_string(),
                super::super::surface_scroll::CAPABILITY.to_string(),
                SURFACE_INTEREST_CAPABILITY.to_string(),
                PRESENTATION_EFFECTS_FENCE_CAPABILITY.to_string(),
                HEALTH_CHECK_CAPABILITY.to_string(),
                AGENT_VIEW_PROJECTION_CAPABILITY.to_string(),
                AGENT_COMPLETIONS_CAPABILITY.to_string(),
            ]
        );
    }

    #[test]
    fn required_codecs_are_explicit() {
        let mut value = hello();
        assert!(value.supports_required_codecs());
        value.snapshot_codecs.clear();
        assert!(!value.supports_required_codecs());

        let mut value = hello();
        value.surface_codecs.clear();
        assert!(!value.supports_required_codecs());

        let mut value = hello();
        value.input_codecs.clear();
        assert!(!value.supports_required_codecs());

        let mut value = hello();
        value.blob_codecs.clear();
        assert!(!value.supports_required_codecs());
    }

    #[test]
    fn welcome_ignores_future_named_fields() {
        let welcome = EndpointServerWelcome::compatible(vec!["pane.close".into()]);
        let mut value = serde_json::to_value(&welcome).unwrap();
        value["future_service"] = serde_json::json!("v2");
        let decoded: EndpointServerWelcome = serde_json::from_value(value).unwrap();
        assert_eq!(decoded, welcome);
    }
    #[test]
    fn optional_resource_facts_round_trip_only_through_snapshot_json() {
        let mut snapshot = snapshot();
        let core = bincode::serde::encode_to_vec(&snapshot, bincode::config::standard()).unwrap();
        snapshot.resource_facts = Some(super::super::ClientShellResourceFacts {
            workspace_pins: Some([(String::from("workspace"), 4)].into_iter().collect()),
            ..Default::default()
        });
        assert_eq!(
            core,
            bincode::serde::encode_to_vec(&snapshot, bincode::config::standard()).unwrap()
        );
        let ServerMessage::EndpointControl { data, .. } = snapshot_message(&snapshot).unwrap()
        else {
            panic!("snapshot JSON");
        };
        assert_eq!(decode_snapshot(&data).unwrap(), snapshot);
        let core_json = serde_json::to_string(&snapshot).unwrap();
        assert!(decode_snapshot(&core_json)
            .unwrap()
            .resource_facts
            .is_none());
        let mut value: serde_json::Value = serde_json::from_str(&data).unwrap();
        value["resource_facts"] = serde_json::json!(false);
        assert!(decode_snapshot(&value.to_string())
            .unwrap()
            .resource_facts
            .is_none());
        value.as_object_mut().unwrap().remove("boot_id");
        assert!(decode_snapshot(&value.to_string()).is_err());
    }
}
