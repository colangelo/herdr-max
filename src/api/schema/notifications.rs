use serde::{Deserialize, Serialize};

/// One entry of the server-owned notification log as exposed over the API.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct NotificationInfo {
    pub id: u64,
    pub kind: NotificationKind,
    pub title: String,
    pub context: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane_id: Option<String>,
    pub posted_at_unix: u64,
    #[serde(default)]
    pub read: bool,
    /// The level of a note sent with `notification.show`: `info`, `success`,
    /// `warning` or `error`. A name, so that a later level does not make an
    /// older client refuse the list.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<String>,
}

/// How much a note of `notification.show` matters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum NotificationLevel {
    Info,
    Success,
    Warning,
    Error,
}

impl NotificationLevel {
    pub const ALL: [Self; 4] = [Self::Info, Self::Success, Self::Warning, Self::Error];

    pub fn name(self) -> &'static str {
        match self {
            Self::Info => "info",
            Self::Success => "success",
            Self::Warning => "warning",
            Self::Error => "error",
        }
    }
}

/// Params for `notification.mark_seen`: an `id` marks that one entry read,
/// no `id` marks every entry read.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, schemars::JsonSchema)]
pub struct NotificationMarkSeenParams {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<u64>,
}

/// Params for `notification.mark_seen_many`: marks the entries with these ids
/// read and no others. An unknown id is skipped and an empty list changes
/// nothing. A list longer than the log (100 entries) is refused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
pub struct NotificationMarkSeenManyParams {
    pub ids: Vec<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum NotificationKind {
    NeedsAttention,
    Finished,
    UpdateInstalled,
}
