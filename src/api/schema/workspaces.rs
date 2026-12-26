use crate::cli::projection::{cli_projection, Field};
use crate::cli::workspace_bindings as bindings;

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use super::common::AgentStatus;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct WorkspaceCreateParams {
    /// Workspace whose focused pane supplies the `follow` cwd policy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_workspace_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default)]
    pub focus: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub env: HashMap<String, String>,
    /// Runs the new workspace's pane on this core machine (`herdr machine add --core`)
    /// instead of this Mac. Sent only to a server that advertises
    /// `spawn_on_machine`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct WorkspaceCloseParams {
    pub workspace_id: String,
    #[serde(default, skip_serializing_if = "super::is_false")]
    pub close_group: bool,
    /// Close even when panes have open todos; the result lists them.
    #[serde(default, skip_serializing_if = "super::is_false")]
    pub force: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct WorkspaceRenameParams {
    pub workspace_id: String,
    pub label: String,
}

/// Set a workspace's icon and colour (fork issue 528). With `clear`, the
/// current appearance is removed first. An absent field keeps its part, `""`
/// clears it, and any other value sets it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct WorkspaceSetAppearanceParams {
    pub workspace_id: String,
    /// One grapheme, 1 or 2 cells wide (a Nerd Font icon or an emoji).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub glyph: Option<String>,
    /// A Catppuccin accent name (`mauve`, `blue`, ..., `grey`), a saturated name (`vivid-red`, ..., `vivid-grey`) or `#rrggbb`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    #[serde(default, skip_serializing_if = "super::is_false")]
    pub clear: bool,
}

/// Write a workspace's icon, colour and hand-given name to
/// `.herdr/settings.toml` in its repo (fork issue 562), where every herdr that
/// opens the repo reads them. An absent field keeps the part shown, `""` leaves
/// it out, and any other value replaces it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct WorkspaceSaveAppearanceParams {
    pub workspace_id: String,
    /// As in `workspace.set_appearance`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub glyph: Option<String>,
    /// As in `workspace.set_appearance`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct WorkspaceMoveParams {
    pub workspace_id: String,
    pub insert_index: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct WorkspaceMoveBlockParams {
    pub workspace_ids: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before_workspace_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct WorkspaceReportMetadataParams {
    pub workspace_id: String,
    pub source: String,
    #[schemars(schema_with = "super::common::metadata_token_patch_schema")]
    pub tokens: HashMap<String, Option<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seq: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(min = 1, max = 86_400_000))]
    pub ttl_ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct WorkspaceInfo {
    pub workspace_id: String,
    pub number: usize,
    pub label: String,
    pub focused: bool,
    pub pane_count: usize,
    pub tab_count: usize,
    pub active_tab_id: String,
    /// Aggregated over every pane in the workspace by display ranking, so a
    /// workspace containing a working agent reports `working` even when a
    /// sibling pane has finished unseen. Blocked still outranks working. This
    /// is the state the workspace *is*, not the one that most wants attention.
    pub agent_status: AgentStatus,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    #[schemars(schema_with = "super::common::metadata_token_values_schema")]
    pub tokens: HashMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<WorkspaceWorktreeInfo>,
    /// Pinned workspaces sit at the top of the workspace list in pin order.
    #[serde(default, skip_serializing_if = "super::is_false")]
    pub pinned: bool,
    /// The workspace's icon and colour, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub appearance: Option<WorkspaceAppearanceInfo>,
}

/// A workspace's icon and colour; each part is absent when unset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct WorkspaceAppearanceInfo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub glyph: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct WorkspaceWorktreeInfo {
    pub repo_key: String,
    pub repo_name: String,
    pub repo_root: String,
    pub checkout_path: String,
    pub is_linked_worktree: bool,
}

cli_projection! {
    pub(crate) WorkspaceCreateProjection for WorkspaceCreateParams {
        source_workspace_id => Field::new(None::<String>),
        cwd => Field::new(None)
            .input(bindings::optional_text("cwd", "PATH").path().order(0)),
        focus => Field::new(false)
            .input(bindings::boolean("focus", true).order(3))
            .input(bindings::boolean("no-focus", false).order(4)),
        label => Field::new(None)
            .input(bindings::optional_text("label", "TEXT").order(1)),
        env => Field::new(HashMap::new())
            .input(bindings::environment().order(2)),
        on => Field::new(None)
            .input(bindings::optional_text("on", "MACHINE").order(5)),
        }
}

cli_projection! {
    pub(crate) WorkspaceCloseProjection for WorkspaceCloseParams {
        workspace_id => Field::new(String::new()).input(bindings::workspace_id()),
        close_group => Field::new(false)
            .input(bindings::boolean("group", true).hidden()),

        force => Field::new(false).input(bindings::boolean("force", true)),
    }
}

cli_projection! {
    pub(crate) WorkspaceRenameProjection for WorkspaceRenameParams {
        workspace_id => Field::new(String::new())
            .input(bindings::workspace_id().value_name("WORKSPACE_ID")),
        label => Field::new(String::new()).input(bindings::label()),
        }
}

cli_projection! {
    pub(crate) WorkspaceSetAppearanceProjection for WorkspaceSetAppearanceParams {
        workspace_id => Field::new(String::new())
            .input(bindings::workspace_id().value_name("WORKSPACE_ID")),
        glyph => Field::new(None)
            .input(bindings::optional_text("glyph", "GLYPH")
                .help("Icon: one character such as a Nerd Font icon or an emoji; \"\" clears it")
                .order(0)),
        color => Field::new(None)
            .input(bindings::optional_text("color", "COLOR")
                .help("Colour: mauve, blue, peach, ... grey, vivid-red, ... vivid-grey, or #rrggbb; \"\" clears it")
                .order(1)),
        clear => Field::new(false)
            .input(bindings::boolean("clear", true)
                .help("Remove the icon and the colour first")
                .order(2)),
    }
}

cli_projection! {
    pub(crate) WorkspaceSaveAppearanceProjection for WorkspaceSaveAppearanceParams {
        workspace_id => Field::new(String::new())
            .input(bindings::workspace_id().value_name("WORKSPACE_ID")),
        glyph => Field::new(None)
            .input(bindings::optional_text("glyph", "GLYPH")
                .help("Save this icon instead of the one shown; \"\" saves none")
                .order(0)),
        color => Field::new(None)
            .input(bindings::optional_text("color", "COLOR")
                .help("Save this colour instead of the one shown; \"\" saves none")
                .order(1)),
    }
}

cli_projection! {
    pub(crate) WorkspaceMetadataProjection for WorkspaceReportMetadataParams {
        workspace_id => Field::new(String::new())
            .input(bindings::workspace_id().value_name("WORKSPACE_ID")),
        source => Field::new(String::new()).input(bindings::source())
            .validate(|source| bindings::validate_source(source)),
        tokens => Field::new(HashMap::new())
            .input(bindings::token()).input(bindings::clear_token())
            .validate(bindings::validate_tokens),
        seq => Field::new(None).input(bindings::seq()),

        ttl_ms => Field::new(None).input(bindings::ttl_ms()),
        }
}
