use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema, Default)]
pub struct PingParams {}

crate::cli::projection::cli_params! {
    #[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
    pub struct ServerLiveHandoffParams => ServerLiveHandoffProjection {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub import_exe: Option<String> => crate::cli::projection::Field::new(None).input(
            crate::cli::projection::Input::value("import-exe", "path", |slot, value| {
                *slot = Some(value.to_owned());
                Ok(())
            }).path()
        ),
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub expected_protocol: Option<u32> => crate::cli::projection::Field::new(None).input(
            crate::cli::projection::Input::value("expected-protocol", "n", |slot, value| {
                *slot = Some(value.parse::<u32>().map_err(|_| {
                    crate::cli::projection::ParseError::Usage(format!("invalid expected protocol: {value}"))
                })?);
                Ok(())
            })
        ),
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pub expected_version: Option<String> => crate::cli::projection::Field::new(None).input(
            crate::cli::projection::Input::value("expected-version", "version", |slot, value| {
                *slot = Some(value.to_owned());
                Ok(())
            })
        ),
        // Fork: https://gitea.cat-bluegill.ts.net/AC-forks/herdr-max/issues/445
        // A server from before this field ignores it and never refuses.
        #[serde(default, skip_serializing_if = "super::is_false")]
        pub force: bool => crate::cli::projection::Field::new(false).input(
            crate::cli::projection::Input::flag("force", |slot, _| {
                *slot = true;
                Ok(())
            })
        ),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ServerSshAgentRegisterParams {
    /// Absolute remote-host agent socket. Registration lasts until this API connection closes.
    pub socket_path: String,
}

/// What the server reaches of macOS services through its Mach bootstrap.
// Fork: https://gitea.cat-bluegill.ts.net/AC-forks/herdr-max/issues/228
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct MacosServicesInfo {
    /// `user` (the per-user bootstrap, which survives a logout), `session` (a
    /// login session's, which dies with it), or `unknown`.
    pub context: String,
    /// Whether macOS user, host and process lookups answer.
    pub reachable: bool,
}

impl From<crate::platform::MacosServices> for MacosServicesInfo {
    fn from(services: crate::platform::MacosServices) -> Self {
        Self {
            context: services.context.as_str().to_owned(),
            reachable: services.reachable,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct ServerCapabilities {
    pub live_handoff: bool,
    #[serde(default)]
    pub detached_server_daemon: bool,
    /// Stable client-owned endpoint generation supported by this server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub endpoint_protocol_generation: Option<u32>,
    /// Whether this server supports explicit client-shell surface interest.
    #[serde(default)]
    pub surface_interest: bool,
    /// Whether this server supports endpoint health probes.
    #[serde(default)]
    pub health_check: bool,
    /// Supports connection-scoped `server.ssh_agent.register` on the local JSON API.
    #[serde(default)]
    pub ssh_agent_registration: bool,
    /// Accepts `on` (a core machine) on `pane.split`, `tab.create` and
    /// `workspace.create`. A server without it ignores `on` and would start
    /// the pane on its own host (core-phase5 D5), so clients send `on` only
    /// when this is true.
    #[serde(default, skip_serializing_if = "super::is_false")]
    pub spawn_on_machine: bool,
}
