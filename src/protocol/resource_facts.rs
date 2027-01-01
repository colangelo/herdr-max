//! Optional JSON resource facts. These types never enter a published binary codec.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientShellResourceFacts {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_pins: Option<BTreeMap<String, u64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane_pins: Option<BTreeMap<String, u64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane_names: Option<BTreeMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_heads: Option<BTreeMap<String, ClientWorkspaceHead>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane_todos: Option<BTreeMap<String, ClientPaneTodoSummary>>,
    /// The tasks of each pane that has any (fork issue 241). An endpoint
    /// from before this fact ignores it; a pane with none is absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane_tasks: Option<BTreeMap<String, ClientPaneTaskSummary>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background_activity: Option<BTreeMap<String, bool>>,
    /// Background items (shells, monitors, agents, MCP tasks) an agent's
    /// screen lists, for panes where there are any (fork issue 172).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub background_count: Option<BTreeMap<String, u8>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab_sync: Option<BTreeMap<String, ClientTabSync>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notifications: Option<ClientNotificationSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_sort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_label: Option<String>,
    /// Present (true) while the server cannot reach macOS services through its
    /// Mach bootstrap, as after a logout took its login session (fork issue 228).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub macos_services_lost: Option<bool>,
    /// Panes whose program does not run as usual, by pane id (fork issue
    /// 288). A running pane is absent. A client that does not know a state
    /// shows the pane as it shows any other.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane_process: Option<BTreeMap<String, ClientPaneProcessState>>,
    /// The terminal behind each pane, by pane id (fork issue 337). Input a client held
    /// for a pane while its link was away goes only to the same terminal. A client that
    /// does not know the fact ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane_terminals: Option<BTreeMap<String, String>>,
    /// The look of each `tab_bar_right` segment, in the same order and count
    /// as the snapshot's `tab_bar_right` (fork issue 502). Absent when no entry
    /// has a colour; a client without it, or one that finds the count off,
    /// draws the plain bar. The icon is already part of the segment text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab_bar_styles: Option<Vec<ClientTabBarStyle>>,
    /// The `chip` look of the tab bar's right side (fork issue 508). Absent
    /// for the pill look; a client without it draws pills from the text and
    /// colours it was always sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab_bar_look: Option<ClientTabBarLook>,
    /// Where a `notification` entry of `tab_bar_right` goes (fork issue 509).
    /// Absent without such an entry; a client that does not know it shows no
    /// notification chip and the segments are the same as before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tab_bar_notification: Option<ClientTabBarNotification>,
    /// Each space's icon and colour, by workspace id (fork issue 528). A
    /// space without one is absent. A client that does not know the fact
    /// ignores it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_appearance: Option<BTreeMap<String, ClientWorkspaceAppearance>>,
    /// Which agent runs in a pane, by pane id, in terms that outlive the pane
    /// id (fork issue 630). Only panes with an agent. A client that does not
    /// know the fact ignores it; one that misses it has the pane id, the name
    /// and the folder to go by.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_identities: Option<BTreeMap<String, ClientAgentIdentity>>,
    /// When each agent changed its state last, by pane id, in unix ms of the
    /// server's clock (fork issue 633): the time of `state_change_seq`. An agent
    /// that never changed has none. A client that does not know the fact ignores
    /// it; one that misses it goes by when it saw the change.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_changed_at: Option<BTreeMap<String, i64>>,
}

/// What tells an agent apart after a restart or in another pane.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientAgentIdentity {
    /// The pane's stable key: the same after a server restart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane_key: Option<String>,
    /// The conversation the agent is in: the same when it is resumed in
    /// another pane. Absent while the agent has not reported one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<ClientAgentConversation>,
    /// Whether the agent's name is its terminal title, which stands in for a
    /// name it was never given. Absent from a server from before the field, and
    /// for an agent without any name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_is_title: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientAgentConversation {
    /// The agent program it belongs to (`claude`, `codex`, ...).
    pub agent: String,
    /// The agent's own reference to it.
    pub reference: String,
}

/// A space's icon and colour as the server holds them: the glyph, and the
/// colour as given (a palette name or `#rrggbb`). The client resolves the
/// colour; a name it does not know draws in its default colour.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientWorkspaceAppearance {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub glyph: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

/// The slot of the `notification` entry: the client draws its visible
/// notification there, among the snapshot's `tab_bar_right` segments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientTabBarNotification {
    /// How many of the snapshot's `tab_bar_right` segments come before it.
    pub position: usize,
    /// The entry's own look; its colours and icon, when set, replace the
    /// ones taken from the notification's kind.
    #[serde(default)]
    pub style: ClientTabBarStyle,
}

/// How the `chip` look is drawn: the neutral area the values sit on.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientTabBarLook {
    /// `chip`; any other value is drawn as the pill look.
    pub look: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value_bg: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value_fg: Option<String>,
}

/// Colours of one tab bar status segment, as config strings (`#rrggbb`,
/// `rgb(r,g,b)`, names). A client that cannot read one ignores it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientTabBarStyle {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fg: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bg: Option<String>,
    /// Italic value (fork issue 504); absent means upright.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub italic: bool,
    /// The icon apart from the value (fork issue 508), sent for the chip look
    /// only. The segment text still holds it for a client that draws pills.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    /// Value text colour for the chip look (fork issue 508).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub value_fg: Option<String>,
    /// What the entry shows, by its `type` in `tab_bar_right` (`load`, `cpu`,
    /// ...), so a client can shorten it (fork issue 569). An unknown one is
    /// only text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClientPaneProcessState {
    /// The session ended the pane's program (a logout, or its pane job was
    /// stopped); the pane starts again in place.
    Suspended,
    /// A state from a newer server.
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientWorkspaceHead {
    pub label: String,
    pub short_oid: String,
    #[serde(default)]
    pub operation: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientPaneTodoSummary {
    pub total: usize,
    pub open: usize,
    /// An open set of priority names; unknown values retain the count.
    #[serde(default)]
    pub highest_priority: Option<String>,
    /// Changes whenever any todo of the pane changes, so a client holding the
    /// full list knows to fetch it again. Older endpoints send none (0).
    #[serde(default)]
    pub revision: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientPaneTaskSummary {
    /// Open tasks bound to the pane.
    #[serde(default)]
    pub open: usize,
    /// Writes for them waiting for the store ("pending sync").
    #[serde(default)]
    pub pending: usize,
    /// Writes for them held for a decision.
    #[serde(default)]
    pub conflicts: usize,
    /// Changes whenever any of the three does or a task of the pane changes,
    /// so a client holding the tasks knows to read them again.
    #[serde(default)]
    pub revision: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientTabSync {
    pub members: Vec<String>,
    pub ending: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientNotificationSummary {
    pub total: usize,
    pub unread: usize,
    /// How many of the unread entries need the person (fork issue 543).
    /// `None` from an endpoint that does not count them apart: a client then
    /// shows `unread` as one number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unread_attention: Option<usize>,
    /// The newest entry's id: a client holding the history fetches it again
    /// when it moves, which a full log's counts alone would miss. Older
    /// endpoints send none (0).
    #[serde(default)]
    pub latest_id: u64,
    /// The newest note, for the level of the one on screen (fork issue 725).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub latest_note: Option<ClientNote>,
    /// The newest note that stays in the tab bar until it is read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kept_note: Option<ClientNote>,
}

/// A note of the notification log: sent with `notification.show`, or left by
/// an update.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClientNote {
    pub id: u64,
    pub title: String,
    /// The first line of its text.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub body: String,
    /// `info`, `success`, `warning` or `error`; any other name reads as `info`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub level: String,
    /// It says what an update of the server changed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub update: bool,
    /// The pane it is about, while there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane_id: Option<String>,
}

impl ClientShellResourceFacts {
    /// Decode independent feature maps/items so a malformed optional fact cannot
    /// discard a healthy sibling feature or reject the required core snapshot.
    pub(super) fn decode(value: &serde_json::Value) -> Option<Self> {
        let value = value.as_object()?;
        let get = |key| value.get(key).cloned();
        fn map<T: serde::de::DeserializeOwned>(
            value: Option<serde_json::Value>,
        ) -> Option<BTreeMap<String, T>> {
            let value = value?;
            Some(
                value
                    .as_object()?
                    .iter()
                    .filter_map(|(key, value)| {
                        serde_json::from_value(value.clone())
                            .ok()
                            .map(|decoded| (key.clone(), decoded))
                    })
                    .collect(),
            )
        }
        Some(Self {
            server_version: get("server_version").and_then(|v| serde_json::from_value(v).ok()),
            workspace_pins: map(get("workspace_pins")),
            pane_pins: map(get("pane_pins")),
            pane_names: map(get("pane_names")),
            workspace_heads: map(get("workspace_heads")),
            pane_todos: map(get("pane_todos")),
            pane_tasks: map(get("pane_tasks")),
            background_activity: map(get("background_activity")),
            background_count: map(get("background_count")),
            tab_sync: map(get("tab_sync")),
            notifications: get("notifications").and_then(|v| serde_json::from_value(v).ok()),
            workspace_sort: get("workspace_sort").and_then(|v| serde_json::from_value(v).ok()),
            host_label: get("host_label").and_then(|v| serde_json::from_value(v).ok()),
            macos_services_lost: get("macos_services_lost")
                .and_then(|v| serde_json::from_value(v).ok()),
            pane_process: map(get("pane_process")),
            pane_terminals: map(get("pane_terminals")),
            tab_bar_styles: get("tab_bar_styles").and_then(|v| serde_json::from_value(v).ok()),
            tab_bar_look: get("tab_bar_look").and_then(|v| serde_json::from_value(v).ok()),
            tab_bar_notification: get("tab_bar_notification")
                .and_then(|v| serde_json::from_value(v).ok()),
            workspace_appearance: map(get("workspace_appearance")),
            agent_identities: map(get("agent_identities")),
            agent_changed_at: map(get("agent_changed_at")),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn malformed_optional_items_preserve_healthy_features_and_future_priority_names() {
        let facts = ClientShellResourceFacts::decode(&serde_json::json!({
            "workspace_pins": {"good": 7, "bad": "wrong type"},
            "pane_pins": false,
            "pane_todos": {"pane": {"total": 3, "open": 2, "highest_priority": "future"}},
            "notifications": "wrong type", "future_feature": true
        }))
        .unwrap();
        assert_eq!(
            facts.workspace_pins.unwrap(),
            BTreeMap::from([("good".into(), 7)])
        );
        assert!(facts.pane_pins.is_none());
        assert_eq!(
            facts.pane_todos.unwrap()["pane"]
                .highest_priority
                .as_deref(),
            Some("future")
        );
        assert!(facts.notifications.is_none());
        assert!(ClientShellResourceFacts::decode(&serde_json::json!(false)).is_none());
    }

    #[test]
    fn tab_bar_styles_decode_alone_and_a_damaged_one_costs_nothing_else() {
        let facts = ClientShellResourceFacts::decode(&serde_json::json!({
            "pane_names": {"p": "name"},
            "tab_bar_styles": [{"bg": "#112233"}, {}, {"fg": "red", "future": 1}],
        }))
        .unwrap();
        assert_eq!(
            facts.tab_bar_styles.unwrap(),
            vec![
                ClientTabBarStyle {
                    fg: None,
                    bg: Some("#112233".into()),
                    italic: false,
                    icon: None,
                    value_fg: None,
                    kind: None,
                },
                ClientTabBarStyle::default(),
                ClientTabBarStyle {
                    fg: Some("red".into()),
                    bg: None,
                    italic: false,
                    icon: None,
                    value_fg: None,
                    kind: None,
                },
            ]
        );
        let damaged = ClientShellResourceFacts::decode(&serde_json::json!({
            "pane_names": {"p": "name"},
            "tab_bar_styles": "wrong type",
        }))
        .unwrap();
        assert!(damaged.tab_bar_styles.is_none());
        assert_eq!(damaged.pane_names.unwrap()["p"], "name");

        // Unstyled bars add no key to the JSON at all.
        let json = serde_json::to_value(ClientShellResourceFacts::default()).unwrap();
        assert!(json.get("tab_bar_styles").is_none());
        assert!(json.get("tab_bar_look").is_none());
    }

    #[test]
    fn chip_look_fields_decode_alone_and_a_damaged_look_costs_nothing_else() {
        let facts = ClientShellResourceFacts::decode(&serde_json::json!({
            "pane_names": {"p": "name"},
            "tab_bar_styles": [{"icon": "I", "value_fg": "#112233", "future": 1}],
            "tab_bar_look": {"look": "chip", "value_bg": "#31353f", "future": true},
        }))
        .unwrap();
        let style = &facts.tab_bar_styles.unwrap()[0];
        assert_eq!(style.icon.as_deref(), Some("I"));
        assert_eq!(style.value_fg.as_deref(), Some("#112233"));
        let look = facts.tab_bar_look.unwrap();
        assert_eq!(look.look, "chip");
        assert_eq!(look.value_bg.as_deref(), Some("#31353f"));
        assert!(look.value_fg.is_none());

        let damaged = ClientShellResourceFacts::decode(&serde_json::json!({
            "pane_names": {"p": "name"},
            "tab_bar_look": 7,
        }))
        .unwrap();
        assert!(damaged.tab_bar_look.is_none());
        assert_eq!(damaged.pane_names.unwrap()["p"], "name");
    }

    #[test]
    fn unread_attention_is_optional_in_both_directions() {
        let decode = |notifications: serde_json::Value| {
            ClientShellResourceFacts::decode(&serde_json::json!({
                "notifications": notifications,
            }))
            .unwrap()
            .notifications
            .unwrap()
        };
        let new = decode(serde_json::json!({
            "total": 9, "unread": 5, "latest_id": 12, "unread_attention": 2,
        }));
        assert_eq!(new.unread_attention, Some(2));

        // A server from before the count: the rest stays, the count is unknown.
        let old = decode(serde_json::json!({"total": 9, "unread": 5, "latest_id": 12}));
        assert_eq!((old.total, old.unread, old.latest_id), (9, 5, 12));
        assert_eq!(old.unread_attention, None);

        // Unknown is not written at all, so it never reads as zero.
        let json = serde_json::to_value(old).unwrap();
        assert!(json.get("unread_attention").is_none());

        // A client from before the count reads what the new server sends.
        #[derive(Deserialize)]
        struct BeforeAttention {
            total: usize,
            unread: usize,
        }
        let old: BeforeAttention =
            serde_json::from_value(serde_json::to_value(new).unwrap()).unwrap();
        assert_eq!((old.total, old.unread), (9, 5));
    }

    #[test]
    fn older_client_ignores_pane_tasks() {
        // A client from before the fact decodes what it knows and skips the
        // key it does not: modelled by the decoder meeting facts it has no
        // field for (`future_feature`), and by the new fact being absent from
        // the JSON of a server that has no tasks.
        let with_tasks = serde_json::json!({
            "pane_todos": {"pane": {"total": 1, "open": 1}},
            "pane_tasks": {"pane": {"open": 2, "pending": 1, "conflicts": 0, "revision": 5,
                                    "future_field": true}},
        });
        let facts = ClientShellResourceFacts::decode(&with_tasks).unwrap();
        assert_eq!(
            facts.pane_tasks.unwrap()["pane"],
            ClientPaneTaskSummary {
                open: 2,
                pending: 1,
                conflicts: 0,
                revision: 5
            }
        );
        assert_eq!(facts.pane_todos.unwrap()["pane"].open, 1);

        // A malformed fact costs nothing else, and a missing one is just None.
        let damaged = ClientShellResourceFacts::decode(&serde_json::json!({
            "pane_todos": {"pane": {"total": 1, "open": 1}},
            "pane_tasks": "wrong type",
        }))
        .unwrap();
        assert!(damaged.pane_tasks.is_none());
        assert_eq!(damaged.pane_todos.unwrap()["pane"].open, 1);
        let old = ClientShellResourceFacts::decode(&serde_json::json!({
            "pane_todos": {"pane": {"total": 1, "open": 1}},
        }))
        .unwrap();
        assert!(old.pane_tasks.is_none());

        // An endpoint from before the fact: a copy of the struct as it was,
        // which does not know `pane_tasks`, reads what the new server sends.
        #[derive(Debug, Default, Deserialize)]
        struct BeforeTasks {
            #[serde(default)]
            pane_todos: Option<BTreeMap<String, ClientPaneTodoSummary>>,
            #[serde(default)]
            workspace_pins: Option<BTreeMap<String, u64>>,
        }
        let new_server = serde_json::to_value(ClientShellResourceFacts {
            pane_todos: Some(
                [(
                    "pane".to_owned(),
                    ClientPaneTodoSummary {
                        total: 1,
                        open: 1,
                        ..Default::default()
                    },
                )]
                .into(),
            ),
            pane_tasks: Some(
                [(
                    "pane".to_owned(),
                    ClientPaneTaskSummary {
                        open: 3,
                        pending: 1,
                        conflicts: 0,
                        revision: 9,
                    },
                )]
                .into(),
            ),
            ..Default::default()
        })
        .unwrap();
        assert!(new_server.get("pane_tasks").is_some());
        let old: BeforeTasks = serde_json::from_value(new_server).unwrap();
        assert_eq!(old.pane_todos.unwrap()["pane"].open, 1);
        assert!(old.workspace_pins.is_none());

        // A server with no tasks writes the same JSON an older server did.
        let json = serde_json::to_value(ClientShellResourceFacts::default()).unwrap();
        assert!(json.get("pane_tasks").is_none());
    }

    #[test]
    fn background_count_decodes_and_is_optional() {
        let facts = ClientShellResourceFacts::decode(&serde_json::json!({
            "background_activity": {"pane": true},
            "background_count": {"pane": 4, "bad": "wrong type"}
        }))
        .unwrap();
        assert_eq!(
            facts.background_count.unwrap(),
            BTreeMap::from([("pane".into(), 4)])
        );
        let old = ClientShellResourceFacts::decode(&serde_json::json!({
            "background_activity": {"pane": true}
        }))
        .unwrap();
        assert!(old.background_count.is_none());
    }

    #[test]
    fn agent_identities_are_optional_in_both_directions() {
        let identity = ClientAgentIdentity {
            pane_key: Some("key".into()),
            conversation: Some(ClientAgentConversation {
                agent: "claude".into(),
                reference: "talk".into(),
            }),
            name_is_title: Some(true),
        };
        let sent = serde_json::to_value(ClientShellResourceFacts {
            pane_names: Some([("pane".to_owned(), "name".to_owned())].into()),
            agent_identities: Some([("pane".to_owned(), identity.clone())].into()),
            ..Default::default()
        })
        .unwrap();
        let read = ClientShellResourceFacts::decode(&sent).unwrap();
        assert_eq!(read.agent_identities.unwrap()["pane"], identity);

        // A client from before the fact reads the rest of what a new server sends.
        #[derive(Deserialize)]
        struct BeforeIdentities {
            pane_names: Option<BTreeMap<String, String>>,
        }
        let old: BeforeIdentities = serde_json::from_value(sent).unwrap();
        assert_eq!(old.pane_names.unwrap()["pane"], "name");

        // A server from before it, and a damaged entry, cost nothing else.
        let facts = ClientShellResourceFacts::decode(&serde_json::json!({
            "pane_names": {"pane": "name"},
        }))
        .unwrap();
        assert!(facts.agent_identities.is_none());
        let facts = ClientShellResourceFacts::decode(&serde_json::json!({
            "agent_identities": {
                "bad": 7,
                "half": {"pane_key": "key", "future": true},
            },
        }))
        .unwrap();
        assert_eq!(
            facts.agent_identities.unwrap(),
            BTreeMap::from([(
                "half".to_owned(),
                ClientAgentIdentity {
                    pane_key: Some("key".into()),
                    conversation: None,
                    name_is_title: None,
                }
            )])
        );
    }

    #[test]
    fn the_time_of_a_change_is_optional_in_both_directions() {
        let sent = serde_json::to_value(ClientShellResourceFacts {
            pane_names: Some([("pane".to_owned(), "name".to_owned())].into()),
            agent_changed_at: Some([("pane".to_owned(), 1_790_000_000_123)].into()),
            ..Default::default()
        })
        .unwrap();
        let read = ClientShellResourceFacts::decode(&sent).unwrap();
        assert_eq!(read.agent_changed_at.unwrap()["pane"], 1_790_000_000_123);

        // A client from before the fact reads the rest of what a new server sends.
        #[derive(Deserialize)]
        struct BeforeTimes {
            pane_names: Option<BTreeMap<String, String>>,
        }
        let old: BeforeTimes = serde_json::from_value(sent).unwrap();
        assert_eq!(old.pane_names.unwrap()["pane"], "name");

        // A server from before it, and a damaged entry, cost nothing else.
        let facts = ClientShellResourceFacts::decode(&serde_json::json!({
            "pane_names": {"pane": "name"},
        }))
        .unwrap();
        assert!(facts.agent_changed_at.is_none());
        let facts = ClientShellResourceFacts::decode(&serde_json::json!({
            "agent_changed_at": {"bad": "yesterday", "good": 5},
        }))
        .unwrap();
        assert_eq!(
            facts.agent_changed_at.unwrap(),
            BTreeMap::from([("good".to_owned(), 5)])
        );
    }
}
