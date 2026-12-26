use serde::{Deserialize, Serialize};

pub(crate) const DEFAULT_TAB_BAR_COMMAND_INTERVAL_SECONDS: u64 = 5;
pub(crate) const DEFAULT_TAB_BAR_COMMAND_TIMEOUT_SECONDS: u64 = 2;
pub(crate) const MAX_TAB_BAR_COMMAND_INTERVAL_SECONDS: u64 = 31_536_000;
pub(crate) const MAX_TAB_BAR_COMMAND_TIMEOUT_SECONDS: u64 = 3_600;
pub(crate) const MAX_TAB_BAR_RIGHT_ENTRIES: usize = 16;
/// The host stats sampler's default period (fork issue 502).
pub(crate) const DEFAULT_TAB_BAR_STATS_INTERVAL_SECONDS: u64 = 2;

fn default_datetime_format() -> String {
    "%H:%M".to_string()
}

fn default_command_interval_seconds() -> u64 {
    DEFAULT_TAB_BAR_COMMAND_INTERVAL_SECONDS
}

fn default_stats_interval_seconds() -> u64 {
    DEFAULT_TAB_BAR_STATS_INTERVAL_SECONDS
}

fn default_command_timeout_seconds() -> u64 {
    DEFAULT_TAB_BAR_COMMAND_TIMEOUT_SECONDS
}

/// Optional look of any `tab_bar_right` entry (fork issue 502): an `icon`
/// shown before the value and a `fg` and `bg` colour that turn the entry into
/// a pill. Colours are read like theme colours (`#rrggbb`, `rgb(r,g,b)`, names).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct TabBarEntryStyle {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fg: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bg: Option<String>,
    /// Draw the value in italics (fork issue 504).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub italic: Option<bool>,
    /// Colour of the value text in the `chip` look (fork issue 508); the
    /// neutral `tab_bar_right_value_fg` when unset.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value_fg: Option<String>,
}

/// What a `hostname` entry changes for one machine (fork issue 508): the
/// shown text and the entry's look. Unset keys keep the entry's own.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct TabBarHostStyle {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fg: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bg: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value_fg: Option<String>,
}

/// The `chip` and `pill` looks of the right side of the tab bar.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TabBarRightLook {
    /// Each entry is one pill in its own colour.
    #[default]
    Pill,
    /// Each entry's colour holds only its icon; the value sits on a shared
    /// neutral area (fork issue 508).
    Chip,
}

impl TabBarRightLook {
    pub(crate) fn parse(value: &str) -> Option<Self> {
        match value {
            "pill" => Some(Self::Pill),
            "chip" => Some(Self::Chip),
            _ => None,
        }
    }
}

pub(crate) const DEFAULT_TAB_BAR_RIGHT_VALUE_BG: &str = "#31353f";
pub(crate) const DEFAULT_TAB_BAR_RIGHT_VALUE_FG: &str = "#abb2bf";

/// How a host name is compared with a `hosts` key: lower case, without a
/// trailing dot or `.local`.
pub(crate) fn normalize_host_name(name: &str) -> String {
    let lower = name.trim().trim_end_matches('.').to_ascii_lowercase();
    lower.strip_suffix(".local").unwrap_or(&lower).to_string()
}

/// The `hosts` entry for `hostname`, if any (exact match, case-insensitive,
/// with or without `.local`).
pub(crate) fn host_style_for<'a>(
    hosts: &'a std::collections::BTreeMap<String, TabBarHostStyle>,
    hostname: &str,
) -> Option<&'a TabBarHostStyle> {
    let wanted = normalize_host_name(hostname);
    hosts
        .iter()
        .find(|(key, _)| normalize_host_name(key) == wanted)
        .map(|(_, style)| style)
}

/// Reads one `hosts` table. A key that cannot be used is left out and
/// reported in `notes`; the others stay.
fn parse_hosts(
    table: toml::Table,
    notes: &mut Vec<String>,
) -> std::collections::BTreeMap<String, TabBarHostStyle> {
    let mut hosts = std::collections::BTreeMap::new();
    for (key, value) in table {
        if normalize_host_name(&key).is_empty() {
            notes.push(format!("hosts key `{key}` is empty; ignoring key"));
            continue;
        }
        let toml::Value::Table(fields) = value else {
            notes.push(format!(
                "hosts.{key} is not a table (expected alias, fg, bg, value_fg, icon); ignoring key"
            ));
            continue;
        };
        let mut host = TabBarHostStyle::default();
        let mut problem = None;
        for (name, value) in fields {
            let slot = match name.as_str() {
                "alias" => &mut host.alias,
                "icon" => &mut host.icon,
                "fg" => &mut host.fg,
                "bg" => &mut host.bg,
                "value_fg" => &mut host.value_fg,
                other => {
                    notes.push(format!(
                        "hosts.{key} has an unknown key `{other}`; ignoring key"
                    ));
                    continue;
                }
            };
            let toml::Value::String(text) = value else {
                problem = Some(format!(
                    "hosts.{key} has a wrong value type for `{name}` (expected a string)"
                ));
                break;
            };
            if matches!(name.as_str(), "fg" | "bg" | "value_fg")
                && crate::config::try_parse_color(&text).is_none()
            {
                problem = Some(format!("hosts.{key} {name} `{text}` is not a colour"));
                break;
            }
            if name == "alias" && text.trim().is_empty() {
                problem = Some(format!("hosts.{key} alias is empty"));
                break;
            }
            *slot = Some(text);
        }
        match problem {
            Some(problem) => notes.push(format!("{problem}; ignoring key")),
            None => {
                hosts.insert(key, host);
            }
        }
    }
    hosts
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TabBarCpuMode {
    /// One figure for every core.
    #[default]
    Total,
    /// Performance and efficiency cores apart (the total where the OS does
    /// not tell them apart).
    Split,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TabBarRightEntryConfig {
    Zoom {
        #[serde(flatten)]
        style: TabBarEntryStyle,
    },
    Hostname {
        #[serde(flatten)]
        style: TabBarEntryStyle,
        /// Per-machine alias and look, by host name (fork issue 508).
        #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
        hosts: std::collections::BTreeMap<String, TabBarHostStyle>,
        /// What was wrong with some `hosts` key; reported by the diagnostics.
        #[serde(skip_serializing_if = "Vec::is_empty")]
        host_notes: Vec<String>,
    },
    Datetime {
        #[serde(default = "default_datetime_format")]
        format: String,
        #[serde(flatten)]
        style: TabBarEntryStyle,
    },
    Text {
        text: String,
        #[serde(flatten)]
        style: TabBarEntryStyle,
    },
    Command {
        command: String,
        #[serde(default = "default_command_interval_seconds")]
        interval_seconds: u64,
        #[serde(default = "default_command_timeout_seconds")]
        timeout_seconds: u64,
        #[serde(flatten)]
        style: TabBarEntryStyle,
    },
    /// Load average over 1, 5 and 15 minutes.
    Load {
        #[serde(default = "default_stats_interval_seconds")]
        interval_seconds: u64,
        #[serde(flatten)]
        style: TabBarEntryStyle,
    },
    /// Time since boot, like `1d·16h·2m`.
    Uptime {
        #[serde(default = "default_stats_interval_seconds")]
        interval_seconds: u64,
        #[serde(flatten)]
        style: TabBarEntryStyle,
    },
    /// Memory in use and installed, like `41.2G │ 64G`.
    Memory {
        #[serde(default = "default_stats_interval_seconds")]
        interval_seconds: u64,
        #[serde(flatten)]
        style: TabBarEntryStyle,
    },
    /// CPU use, total or split into performance and efficiency cores.
    Cpu {
        #[serde(default)]
        mode: TabBarCpuMode,
        #[serde(default = "default_stats_interval_seconds")]
        interval_seconds: u64,
        #[serde(flatten)]
        style: TabBarEntryStyle,
    },
    /// The visible notification as its own chip or pill (fork issue 509). The
    /// client fills it; it takes no space when there is none.
    Notification {
        #[serde(flatten)]
        style: TabBarEntryStyle,
    },
    /// An entry that could not be read (a wrong value type, a missing or
    /// unknown `type`, a key of another entry type). It shows nothing and
    /// `tab_bar_right_diagnostics` names it by position, so one bad entry
    /// does not cost the file (fork issue 163).
    #[serde(skip_serializing)]
    Invalid { reason: String },
}

/// Written by hand rather than as an internally tagged enum with
/// `deny_unknown_fields` (fork issue 162): that buffers the table, so a key
/// from a newer build fails the entry and the error loses its name. An unknown
/// key is skipped through `IgnoredAny`, which the config loader reports by
/// path; a key that belongs to another entry type, or a wrong value type, is
/// still an error.
impl<'de> Deserialize<'de> for TabBarRightEntryConfig {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        struct EntryVisitor;

        impl<'de> serde::de::Visitor<'de> for EntryVisitor {
            type Value = TabBarRightEntryConfig;

            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a tab_bar_right entry table with a `type`")
            }

            fn visit_map<A>(self, mut map: A) -> Result<Self::Value, A::Error>
            where
                A: serde::de::MapAccess<'de>,
            {
                let mut kind: Option<String> = None;
                let mut format: Option<String> = None;
                let mut text: Option<String> = None;
                let mut command: Option<String> = None;
                let mut interval_seconds: Option<u64> = None;
                let mut timeout_seconds: Option<u64> = None;
                let mut mode: Option<String> = None;
                let mut hosts: Option<toml::Table> = None;
                let mut style = TabBarEntryStyle::default();
                // What is wrong with this entry, if anything. A wrong-typed
                // value is read through `toml::Value` so the entry survives
                // as `Invalid` instead of failing the whole file.
                let mut problems: Vec<String> = Vec::new();
                fn lenient<'de, A, T>(
                    map: &mut A,
                    key: &str,
                    expected: &str,
                    problems: &mut Vec<String>,
                ) -> Result<Option<T>, A::Error>
                where
                    A: serde::de::MapAccess<'de>,
                    T: serde::de::DeserializeOwned,
                {
                    let value = map.next_value::<toml::Value>()?;
                    match T::deserialize(value) {
                        Ok(value) => Ok(Some(value)),
                        Err(_) => {
                            problems.push(format!(
                                "has a wrong value type for `{key}` (expected {expected})"
                            ));
                            Ok(None)
                        }
                    }
                }
                while let Some(key) = map.next_key::<String>()? {
                    match key.as_str() {
                        "type" => kind = lenient(&mut map, "type", "a string", &mut problems)?,
                        "format" => {
                            format = lenient(&mut map, "format", "a string", &mut problems)?
                        }
                        "text" => text = lenient(&mut map, "text", "a string", &mut problems)?,
                        "command" => {
                            command = lenient(&mut map, "command", "a string", &mut problems)?
                        }
                        "interval_seconds" => {
                            interval_seconds = lenient(
                                &mut map,
                                "interval_seconds",
                                "a whole number",
                                &mut problems,
                            )?
                        }
                        "mode" => mode = lenient(&mut map, "mode", "a string", &mut problems)?,
                        "icon" => {
                            style.icon = lenient(&mut map, "icon", "a string", &mut problems)?
                        }
                        "hosts" => hosts = lenient(&mut map, "hosts", "a table", &mut problems)?,
                        "value_fg" => {
                            style.value_fg =
                                lenient(&mut map, "value_fg", "a string", &mut problems)?
                        }
                        "fg" => style.fg = lenient(&mut map, "fg", "a string", &mut problems)?,
                        "bg" => style.bg = lenient(&mut map, "bg", "a string", &mut problems)?,
                        "italic" => {
                            style.italic =
                                lenient(&mut map, "italic", "true or false", &mut problems)?
                        }
                        "timeout_seconds" => {
                            timeout_seconds = lenient(
                                &mut map,
                                "timeout_seconds",
                                "a whole number",
                                &mut problems,
                            )?
                        }
                        _ => {
                            map.next_value::<serde::de::IgnoredAny>()?;
                        }
                    }
                }
                let invalid = |reason: String| Ok(TabBarRightEntryConfig::Invalid { reason });
                if !problems.is_empty() {
                    return invalid(problems.join(", "));
                }
                let Some(kind) = kind else {
                    return invalid("is missing `type`".to_string());
                };
                let stray = |allowed: &[&str]| -> Option<String> {
                    let given = [
                        ("format", format.is_some()),
                        ("text", text.is_some()),
                        ("command", command.is_some()),
                        ("interval_seconds", interval_seconds.is_some()),
                        ("timeout_seconds", timeout_seconds.is_some()),
                        ("mode", mode.is_some()),
                        ("hosts", hosts.is_some()),
                    ];
                    given
                        .iter()
                        .find(|(name, present)| *present && !allowed.contains(name))
                        .map(|(name, _)| {
                            format!("has `{name}`, which does not belong to type `{kind}`")
                        })
                };
                let allowed: &[&str] = match kind.as_str() {
                    "zoom" => &[],
                    "hostname" => &["hosts"],
                    "datetime" => &["format"],
                    "text" => &["text"],
                    "command" => &["command", "interval_seconds", "timeout_seconds"],
                    "load" | "uptime" | "memory" => &["interval_seconds"],
                    "cpu" => &["mode", "interval_seconds"],
                    "notification" => &[],
                    other => {
                        return invalid(format!(
                            "has an unknown type `{other}` (expected zoom, hostname, datetime, text, command, load, uptime, cpu, memory or notification)"
                        ))
                    }
                };
                if let Some(reason) = stray(allowed) {
                    return invalid(reason);
                }
                let stats_interval =
                    || interval_seconds.unwrap_or_else(default_stats_interval_seconds);
                match kind.as_str() {
                    "zoom" => Ok(TabBarRightEntryConfig::Zoom { style }),
                    "notification" => Ok(TabBarRightEntryConfig::Notification { style }),
                    "hostname" => {
                        let mut host_notes = Vec::new();
                        let hosts = parse_hosts(hosts.unwrap_or_default(), &mut host_notes);
                        Ok(TabBarRightEntryConfig::Hostname {
                            style,
                            hosts,
                            host_notes,
                        })
                    }
                    "datetime" => Ok(TabBarRightEntryConfig::Datetime {
                        format: format.unwrap_or_else(default_datetime_format),
                        style,
                    }),
                    "load" => Ok(TabBarRightEntryConfig::Load {
                        interval_seconds: stats_interval(),
                        style,
                    }),
                    "uptime" => Ok(TabBarRightEntryConfig::Uptime {
                        interval_seconds: stats_interval(),
                        style,
                    }),
                    "memory" => Ok(TabBarRightEntryConfig::Memory {
                        interval_seconds: stats_interval(),
                        style,
                    }),
                    "cpu" => {
                        let mode = match mode.as_deref() {
                            None | Some("total") => TabBarCpuMode::Total,
                            Some("split") => TabBarCpuMode::Split,
                            Some(other) => {
                                return invalid(format!(
                                    "has an unknown `mode` `{other}` (expected total or split)"
                                ))
                            }
                        };
                        Ok(TabBarRightEntryConfig::Cpu {
                            mode,
                            interval_seconds: stats_interval(),
                            style,
                        })
                    }
                    "text" => match text {
                        Some(text) => Ok(TabBarRightEntryConfig::Text { text, style }),
                        None => invalid("is missing `text`".to_string()),
                    },
                    _ => match command {
                        Some(command) => Ok(TabBarRightEntryConfig::Command {
                            command,
                            interval_seconds: interval_seconds
                                .unwrap_or_else(default_command_interval_seconds),
                            timeout_seconds: timeout_seconds
                                .unwrap_or_else(default_command_timeout_seconds),
                            style,
                        }),
                        None => invalid("is missing `command`".to_string()),
                    },
                }
            }
        }

        deserializer.deserialize_map(EntryVisitor)
    }
}

impl TabBarRightEntryConfig {
    /// The entry's look; `None` for an entry that could not be read.
    pub(crate) fn style(&self) -> Option<&TabBarEntryStyle> {
        match self {
            Self::Zoom { style }
            | Self::Hostname { style, .. }
            | Self::Datetime { style, .. }
            | Self::Text { style, .. }
            | Self::Command { style, .. }
            | Self::Load { style, .. }
            | Self::Uptime { style, .. }
            | Self::Memory { style, .. }
            | Self::Cpu { style, .. }
            | Self::Notification { style } => Some(style),
            Self::Invalid { .. } => None,
        }
    }

    /// The entry's `type`, as the config writes it.
    pub(crate) fn kind_name(&self) -> &'static str {
        match self {
            Self::Zoom { .. } => "zoom",
            Self::Hostname { .. } => "hostname",
            Self::Datetime { .. } => "datetime",
            Self::Text { .. } => "text",
            Self::Command { .. } => "command",
            Self::Load { .. } => "load",
            Self::Uptime { .. } => "uptime",
            Self::Memory { .. } => "memory",
            Self::Cpu { .. } => "cpu",
            Self::Notification { .. } => "notification",
            Self::Invalid { .. } => "",
        }
    }
}

pub(crate) fn parse_tab_bar_datetime_format(
    value: &str,
) -> Result<time::format_description::OwnedFormatItem, String> {
    if value.is_empty() {
        return Err("datetime format is empty".into());
    }
    let format = time::format_description::parse_strftime_owned(value)
        .map_err(|err| format!("invalid datetime format: {err}"))?;
    time::PrimitiveDateTime::MIN
        .format(&format)
        .map_err(|err| format!("unsupported datetime format: {err}"))?;
    Ok(format)
}

pub(crate) fn tab_bar_right_diagnostics(entries: &[TabBarRightEntryConfig]) -> Vec<String> {
    let mut diagnostics = Vec::new();
    if entries.len() > MAX_TAB_BAR_RIGHT_ENTRIES {
        diagnostics.push(format!(
            "ui.tab_bar_right may contain at most {MAX_TAB_BAR_RIGHT_ENTRIES} entries; ignoring extras"
        ));
    }

    for (index, entry) in entries.iter().enumerate().take(MAX_TAB_BAR_RIGHT_ENTRIES) {
        if let Some(style) = entry.style() {
            for (key, value) in [
                ("fg", &style.fg),
                ("bg", &style.bg),
                ("value_fg", &style.value_fg),
            ] {
                if let Some(value) = value {
                    if crate::config::try_parse_color(value).is_none() {
                        diagnostics.push(format!(
                            "ui.tab_bar_right[{index}] {key} `{value}` is not a colour; hiding entry"
                        ));
                    }
                }
            }
        }
        match entry {
            TabBarRightEntryConfig::Datetime { format, .. } => {
                if format.is_empty() {
                    diagnostics.push(format!(
                        "ui.tab_bar_right[{index}] datetime format is empty; hiding entry"
                    ));
                } else if let Err(err) = parse_tab_bar_datetime_format(format) {
                    diagnostics.push(format!("ui.tab_bar_right[{index}] has {err}; hiding entry"));
                }
            }
            TabBarRightEntryConfig::Command {
                command,
                interval_seconds,
                timeout_seconds,
                ..
            } => {
                if command.trim().is_empty() {
                    diagnostics.push(format!(
                        "ui.tab_bar_right[{index}] command is empty; hiding entry"
                    ));
                }
                if *interval_seconds == 0 {
                    diagnostics.push(format!(
                        "ui.tab_bar_right[{index}] interval_seconds must be at least 1; hiding entry"
                    ));
                }
                if *interval_seconds > MAX_TAB_BAR_COMMAND_INTERVAL_SECONDS {
                    diagnostics.push(format!(
                        "ui.tab_bar_right[{index}] interval_seconds may be at most {MAX_TAB_BAR_COMMAND_INTERVAL_SECONDS}; hiding entry"
                    ));
                }
                if *timeout_seconds == 0 {
                    diagnostics.push(format!(
                        "ui.tab_bar_right[{index}] timeout_seconds must be at least 1; hiding entry"
                    ));
                }
                if *timeout_seconds > MAX_TAB_BAR_COMMAND_TIMEOUT_SECONDS {
                    diagnostics.push(format!(
                        "ui.tab_bar_right[{index}] timeout_seconds may be at most {MAX_TAB_BAR_COMMAND_TIMEOUT_SECONDS}; hiding entry"
                    ));
                }
            }
            TabBarRightEntryConfig::Invalid { reason } => {
                diagnostics.push(format!("ui.tab_bar_right[{index}] {reason}; hiding entry"));
            }
            TabBarRightEntryConfig::Load {
                interval_seconds, ..
            }
            | TabBarRightEntryConfig::Uptime {
                interval_seconds, ..
            }
            | TabBarRightEntryConfig::Memory {
                interval_seconds, ..
            }
            | TabBarRightEntryConfig::Cpu {
                interval_seconds, ..
            } => {
                if *interval_seconds == 0 {
                    diagnostics.push(format!(
                        "ui.tab_bar_right[{index}] interval_seconds must be at least 1; hiding entry"
                    ));
                }
                if *interval_seconds > MAX_TAB_BAR_COMMAND_INTERVAL_SECONDS {
                    diagnostics.push(format!(
                        "ui.tab_bar_right[{index}] interval_seconds may be at most {MAX_TAB_BAR_COMMAND_INTERVAL_SECONDS}; hiding entry"
                    ));
                }
            }
            TabBarRightEntryConfig::Hostname { host_notes, .. } => {
                for note in host_notes {
                    diagnostics.push(format!("ui.tab_bar_right[{index}] {note}"));
                }
            }
            TabBarRightEntryConfig::Zoom { .. }
            | TabBarRightEntryConfig::Notification { .. }
            | TabBarRightEntryConfig::Text { .. } => {}
        }
    }

    diagnostics
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_bar_entries_parse_with_command_defaults() {
        #[derive(Deserialize)]
        struct Wrapper {
            entries: Vec<TabBarRightEntryConfig>,
        }

        let parsed: Wrapper = toml::from_str(
            r#"
entries = [
  { type = "zoom" },
  { type = "hostname" },
  { type = "datetime", format = "%H:%M" },
  { type = "text", text = "prod" },
  { type = "command", command = "status.sh" },
]
"#,
        )
        .expect("parse tab bar entries");

        assert_eq!(parsed.entries.len(), 5);
        assert!(matches!(
            &parsed.entries[4],
            TabBarRightEntryConfig::Command {
                interval_seconds: DEFAULT_TAB_BAR_COMMAND_INTERVAL_SECONDS,
                timeout_seconds: DEFAULT_TAB_BAR_COMMAND_TIMEOUT_SECONDS,
                ..
            }
        ));
    }

    #[test]
    fn diagnostics_reject_invalid_datetime_and_command_schedules() {
        let entries = vec![
            TabBarRightEntryConfig::Datetime {
                format: "%Q".into(),
                style: Default::default(),
            },
            TabBarRightEntryConfig::Datetime {
                format: "%z".into(),
                style: Default::default(),
            },
            TabBarRightEntryConfig::Command {
                command: String::new(),
                interval_seconds: 0,
                timeout_seconds: 0,
                style: Default::default(),
            },
            TabBarRightEntryConfig::Command {
                command: "status.sh".into(),
                interval_seconds: MAX_TAB_BAR_COMMAND_INTERVAL_SECONDS + 1,
                timeout_seconds: MAX_TAB_BAR_COMMAND_TIMEOUT_SECONDS + 1,
                style: Default::default(),
            },
        ];

        let diagnostics = tab_bar_right_diagnostics(&entries).join("\n");
        assert!(diagnostics.contains("invalid datetime format"));
        assert!(diagnostics.contains("unsupported datetime format"));
        assert!(diagnostics.contains("command is empty"));
        assert!(diagnostics.contains("interval_seconds must be at least 1"));
        assert!(diagnostics.contains("interval_seconds may be at most"));
        assert!(diagnostics.contains("timeout_seconds must be at least 1"));
        assert!(diagnostics.contains("timeout_seconds may be at most"));
        assert!(parse_tab_bar_datetime_format("").is_err());
    }

    #[derive(Deserialize)]
    struct Wrapper {
        entries: Vec<TabBarRightEntryConfig>,
    }

    fn parse(entries: &str) -> Vec<TabBarRightEntryConfig> {
        toml::from_str::<Wrapper>(&format!("entries = [{entries}]"))
            .expect("parse tab bar entries")
            .entries
    }

    #[test]
    fn stats_entries_parse_with_defaults_and_styles() {
        let entries = parse(
            r##"
  { type = "load" },
  { type = "uptime", icon = "U", fg = "#fff", bg = "#335577", italic = true, interval_seconds = 10 },
  { type = "cpu" },
  { type = "cpu", mode = "split", icon = "C", bg = "blue" },
  { type = "hostname", bg = "#000000" },
  { type = "memory" },
  { type = "memory", icon = "M", fg = "#fff", bg = "#335577", italic = true, interval_seconds = 5 },
"##,
        );
        assert_eq!(
            entries[0],
            TabBarRightEntryConfig::Load {
                interval_seconds: DEFAULT_TAB_BAR_STATS_INTERVAL_SECONDS,
                style: TabBarEntryStyle::default(),
            }
        );
        assert_eq!(
            entries[1],
            TabBarRightEntryConfig::Uptime {
                interval_seconds: 10,
                style: TabBarEntryStyle {
                    icon: Some("U".into()),
                    fg: Some("#fff".into()),
                    bg: Some("#335577".into()),
                    italic: Some(true),
                    value_fg: None,
                },
            }
        );
        assert!(matches!(
            entries[2],
            TabBarRightEntryConfig::Cpu {
                mode: TabBarCpuMode::Total,
                interval_seconds: DEFAULT_TAB_BAR_STATS_INTERVAL_SECONDS,
                ..
            }
        ));
        assert!(matches!(
            entries[3],
            TabBarRightEntryConfig::Cpu {
                mode: TabBarCpuMode::Split,
                ..
            }
        ));
        assert!(matches!(
            &entries[4],
            TabBarRightEntryConfig::Hostname { style, .. } if style.bg.as_deref() == Some("#000000")
        ));
        assert_eq!(
            entries[5],
            TabBarRightEntryConfig::Memory {
                interval_seconds: DEFAULT_TAB_BAR_STATS_INTERVAL_SECONDS,
                style: TabBarEntryStyle::default(),
            }
        );
        assert!(matches!(
            &entries[6],
            TabBarRightEntryConfig::Memory { interval_seconds: 5, style }
                if style.icon.as_deref() == Some("M") && style.italic == Some(true)
        ));
        assert!(tab_bar_right_diagnostics(&entries).is_empty());
    }

    #[test]
    fn a_bad_stats_entry_hides_only_itself() {
        let entries = parse(
            r##"
  { type = "cpu", mode = "sideways" },
  { type = "load", mode = "split" },
  { type = "uptime", icon = 3 },
  { type = "cpu", interval_seconds = 0 },
  { type = "load", fg = "not-a-colour" },
  { type = "text", text = "kept", bg = "#102030" },
  { type = "memory", mode = "split" },
  { type = "memory", interval_seconds = 0 },
"##,
        );
        assert_eq!(entries.len(), 8);
        assert!(entries[..3]
            .iter()
            .all(|entry| matches!(entry, TabBarRightEntryConfig::Invalid { .. })));
        let diagnostics = tab_bar_right_diagnostics(&entries);
        assert_eq!(diagnostics.len(), 7, "{diagnostics:#?}");
        assert!(diagnostics[0].contains("[0]") && diagnostics[0].contains("unknown `mode`"));
        assert!(
            diagnostics[1].contains("[1]")
                && diagnostics[1].contains("`mode`, which does not belong")
        );
        assert!(diagnostics[2].contains("[2]") && diagnostics[2].contains("`icon`"));
        assert!(diagnostics[3].contains("[3]") && diagnostics[3].contains("at least 1"));
        assert!(diagnostics[4].contains("[4]") && diagnostics[4].contains("not a colour"));
        assert!(
            diagnostics[5].contains("[6]")
                && diagnostics[5].contains("`mode`, which does not belong")
        );
        assert!(diagnostics[6].contains("[7]") && diagnostics[6].contains("at least 1"));
    }

    #[test]
    fn style_keys_that_do_not_exist_for_an_entry_type_stay_an_error_only_when_misplaced() {
        // `format` belongs to datetime only, even beside style keys.
        let entries = parse(r#"{ type = "load", format = "%H", icon = "x" }"#);
        assert!(matches!(
            &entries[0],
            TabBarRightEntryConfig::Invalid { reason } if reason.contains("`format`")
        ));
    }

    #[test]
    fn hostname_hosts_and_value_fg_parse_and_stay_off_other_entry_types() {
        let entries = parse(
            r##"
  { type = "hostname", value_fg = "#fff", hosts = { "host-a.local" = { alias = "host-a", bg = "#d78700", icon = "M" }, "host-b.local" = { alias = "host-b", fg = "#000", value_fg = "red" } } },
  { type = "load", value_fg = "#abcdef" },
  { type = "load", hosts = { x = { alias = "y" } } },
  { type = "hostname", hosts = "host-a" },
  { type = "hostname", value_fg = "nonsense" },
"##,
        );
        let TabBarRightEntryConfig::Hostname {
            style,
            hosts,
            host_notes,
        } = &entries[0]
        else {
            panic!("hostname entry");
        };
        assert_eq!(style.value_fg.as_deref(), Some("#fff"));
        assert!(host_notes.is_empty());
        assert_eq!(hosts.len(), 2);
        assert_eq!(hosts["host-a.local"].alias.as_deref(), Some("host-a"));
        assert_eq!(hosts["host-b.local"].value_fg.as_deref(), Some("red"));
        assert!(matches!(
            &entries[1],
            TabBarRightEntryConfig::Load { style, .. } if style.value_fg.as_deref() == Some("#abcdef")
        ));
        assert!(matches!(
            &entries[2],
            TabBarRightEntryConfig::Invalid { reason } if reason.contains("`hosts`, which does not belong to type `load`")
        ));
        assert!(matches!(
            &entries[3],
            TabBarRightEntryConfig::Invalid { reason } if reason.contains("wrong value type for `hosts`")
        ));
        let diagnostics = tab_bar_right_diagnostics(&entries);
        assert_eq!(diagnostics.len(), 3, "{diagnostics:#?}");
        assert!(diagnostics[2].contains("[4] value_fg `nonsense` is not a colour"));
    }

    #[test]
    fn host_names_compare_lowercase_without_local() {
        assert_eq!(normalize_host_name("HOST-B.Local"), "host-b");
        assert_eq!(normalize_host_name("host-a."), "host-a");
        assert_eq!(normalize_host_name(".local"), "");
        let hosts = std::collections::BTreeMap::from([(
            "HOST-A.local".to_string(),
            TabBarHostStyle {
                alias: Some("a".into()),
                ..Default::default()
            },
        )]);
        assert!(host_style_for(&hosts, "host-a").is_some());
        assert!(host_style_for(&hosts, "host-a.local").is_some());
        assert!(host_style_for(&hosts, "host-ax").is_none());
        assert!(host_style_for(&hosts, "").is_none());
    }
}
