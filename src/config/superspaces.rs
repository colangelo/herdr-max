//! `[[superspaces]]`: named filters over the agents of every machine (fork
//! issue 630).

use serde::{Deserialize, Deserializer};

use crate::workspace::appearance::{
    validate_color, validate_glyph, AppearanceError, SpaceAppearance,
};

/// The superspace that every window has and that no rule can describe.
pub(crate) const ALL_SUPERSPACE: &str = "all";

/// The `[[superspaces]]` tables, in their order.
///
/// A table that cannot be read, or not all of it, is left out as a whole and
/// reported. A superspace that lacks one of its rules would hide agents that the
/// rule names.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SuperspacesConfig(Vec<Result<SuperspaceConfig, String>>);

/// What one superspace holds: what `rules` take, without what `not` takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SuperspaceConfig {
    pub name: String,
    pub rules: SuperspaceRules,
    pub not: SuperspaceRules,
    /// `color` and `icon`.
    pub look: SpaceAppearance,
    /// Its rows go without the name of the machine while they are all of one.
    pub hide_machine: bool,
    /// What is wrong with those three. It costs only the value.
    problems: Vec<String>,
}

/// The fields add up.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SuperspaceRules {
    /// Names of machines as the sidebar shows them.
    pub machine: Vec<String>,
    /// Folders on any machine, absolute or under `~`.
    pub folder: Vec<String>,
}

impl SuperspacesConfig {
    /// Whether the configuration has no `[[superspaces]]` at all, readable or not.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn readable(&self) -> impl Iterator<Item = &SuperspaceConfig> {
        self.0.iter().filter_map(|entry| entry.as_ref().ok())
    }

    pub fn diagnostics(&self) -> Vec<String> {
        let problems = self.0.iter().map(|entry| match entry {
            Ok(entry) => entry.problems.as_slice(),
            Err(problem) => std::slice::from_ref(problem),
        });
        problems.flatten().cloned().collect()
    }
}

impl<'de> Deserialize<'de> for SuperspacesConfig {
    /// Never fails on a wrong value: that would cost the line with it, or the file.
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let toml::Value::Array(tables) = toml::Value::deserialize(deserializer)? else {
            let problem = "superspaces is a list: write each one as [[superspaces]]";
            return Ok(Self(vec![Err(problem.to_owned())]));
        };
        let mut entries = Vec::<Result<SuperspaceConfig, String>>::new();
        for (index, table) in tables.into_iter().enumerate() {
            let entry = SuperspaceConfig::read(table).and_then(|mut entry| {
                let mut known = entries.iter().flatten();
                if known.any(|known| known.name == entry.name) {
                    return Err(format!("has the name `{}` again", entry.name));
                }
                for problem in &mut entry.problems {
                    *problem = format!("superspaces[{index}] {problem}; leaving it out");
                }
                Ok(entry)
            });
            entries.push(entry.map_err(|problem| {
                format!("superspaces[{index}] {problem}; leaving this superspace out")
            }));
        }
        Ok(Self(entries))
    }
}

impl SuperspaceConfig {
    fn read(value: toml::Value) -> Result<Self, String> {
        let toml::Value::Table(mut table) = value else {
            return Err("is not a table".to_owned());
        };
        let name = match table.remove("name") {
            Some(toml::Value::String(name)) => name.trim().to_owned(),
            Some(_) => return Err("has a name that is not text".to_owned()),
            None => return Err("has no name".to_owned()),
        };
        if name.is_empty() || name.chars().any(char::is_control) {
            return Err("has an empty name or one with control characters".to_owned());
        }
        if name.eq_ignore_ascii_case(ALL_SUPERSPACE) {
            return Err(format!("has the name `{name}`, which lists every agent"));
        }
        let not = match table.remove("not") {
            Some(toml::Value::Table(not)) => SuperspaceRules::read(not, "not.")?,
            Some(_) => return Err("has a `not` that is not a table".to_owned()),
            None => SuperspaceRules::default(),
        };
        let mut problems = Vec::new();
        let look = SpaceAppearance {
            color: read_look(&mut table, "color", validate_color, &mut problems),
            glyph: read_look(&mut table, "icon", validate_glyph, &mut problems),
        };
        let hide_machine = match table.remove("hide_machine") {
            Some(toml::Value::Boolean(hide)) => hide,
            Some(_) => {
                problems.push("has a `hide_machine` that is not true or false".to_owned());
                false
            }
            None => false,
        };
        let rules = SuperspaceRules::read(table, "")?;
        if rules == SuperspaceRules::default() {
            return Err("names no machine and no folder".to_owned());
        }
        Ok(Self {
            name,
            rules,
            not,
            look,
            hide_machine,
            problems,
        })
    }
}

/// Takes a value that spaces have too. A wrong one is a problem and no value.
fn read_look(
    table: &mut toml::Table,
    key: &str,
    check: fn(&str) -> Result<(), AppearanceError>,
    problems: &mut Vec<String>,
) -> Option<String> {
    let toml::Value::String(text) = table.remove(key)? else {
        problems.push(format!("has a `{key}` that is not text"));
        return None;
    };
    let text = text.trim();
    match check(text) {
        Ok(()) => Some(text.to_owned()),
        Err(AppearanceError::Color(reason) | AppearanceError::Glyph(reason)) => {
            problems.push(format!("has the `{key}` {text:?}, which {reason}"));
            None
        }
    }
}

impl SuperspaceRules {
    fn read(table: toml::Table, prefix: &str) -> Result<Self, String> {
        let mut rules = Self::default();
        for (key, value) in table {
            let names = match key.as_str() {
                "machine" => &mut rules.machine,
                "folder" => &mut rules.folder,
                _ => return Err(format!("has the unknown key `{prefix}{key}`")),
            };
            *names = texts(value)
                .ok_or_else(|| format!("has a `{prefix}{key}` that is not a list of names"))?;
        }
        for folder in &rules.folder {
            check_superspace_folder(folder)
                .map_err(|problem| format!("has the folder `{folder}`{problem}"))?;
        }
        Ok(rules)
    }
}

/// A list of texts that are not empty. One text alone is a list of one.
fn texts(value: toml::Value) -> Option<Vec<String>> {
    let values = match value {
        toml::Value::Array(values) => values,
        value => vec![value],
    };
    let text = |value| match value {
        toml::Value::String(text) => Some(text.trim().to_owned()).filter(|text| !text.is_empty()),
        _ => None,
    };
    values.into_iter().map(text).collect()
}

/// Says why no agent could ever be in `folder`.
pub(crate) fn check_superspace_folder(folder: &str) -> Result<(), &'static str> {
    let drive = matches!(folder.as_bytes(), [letter, b':', b'/' | b'\\', ..] if letter.is_ascii_alphabetic());
    let home = folder == "~" || folder.starts_with("~/") || folder.starts_with("~\\");
    if !(drive || home || folder.starts_with('/')) {
        return Err(", which must start with / or ~/");
    }
    if folder.contains('*') {
        return Err(": it takes no *, a folder holds everything under it");
    }
    if folder.split(['/', '\\']).any(|part| part == "..") {
        return Err(", which must have no ..");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::config::Config;

    fn names(config: &Config) -> Vec<&str> {
        let readable = config.superspaces.readable();
        readable.map(|entry| entry.name.as_str()).collect()
    }

    #[test]
    fn a_wrong_hide_machine_costs_only_itself() {
        for (value, hides, problems) in [("true", true, 0), ("false", false, 0), ("1", false, 1)] {
            let table = format!(
                "[[superspaces]]\nname = \"lab\"\nmachine = \"lab\"\nhide_machine = {value}"
            );
            let config = toml::from_str::<Config>(&table).expect("config");
            let entry = config.superspaces.readable().next().expect("entry");
            assert_eq!(entry.hide_machine, hides, "{value}");
            assert_eq!(config.superspaces.diagnostics().len(), problems, "{value}");
        }
    }

    #[test]
    fn superspaces_are_off_and_none_is_written_by_default() {
        let config = Config::default();
        assert!(!config.ui.superspaces);
        assert!(config.superspaces.is_empty());
        assert!(config.superspaces.diagnostics().is_empty());
    }

    #[test]
    fn a_superspace_has_machines_and_folders_and_what_it_leaves_out() {
        let config: Config = toml::from_str(
            r#"
[ui]
superspaces = true

[[superspaces]]
name = "laptop"
machine = "laptop"

[[superspaces]]
name = "website"
folder = ["~/dev/site", "/srv/site"]
not = { folder = ["~/dev/site/old"], machine = ["studio"] }
"#,
        )
        .expect("config");
        assert!(config.ui.superspaces);
        assert_eq!(names(&config), ["laptop", "website"]);
        assert_eq!(config.collect_diagnostics(), Vec::<String>::new());
        let entries = config.superspaces.readable().collect::<Vec<_>>();
        assert_eq!(entries[0].rules.machine, ["laptop"]);
        assert_eq!(entries[1].rules.folder, ["~/dev/site", "/srv/site"]);
        assert_eq!(entries[1].not.folder, ["~/dev/site/old"]);
        assert_eq!(entries[1].not.machine, ["studio"]);
    }

    #[test]
    fn a_superspace_that_cannot_be_read_is_left_out_with_a_warning() {
        for (table, problem) in [
            ("machine = [\"laptop\"]", "has no name"),
            ("name = 3\nmachine = [\"laptop\"]", "name that is not text"),
            ("name = \" \"\nmachine = [\"laptop\"]", "empty name"),
            ("name = \"All\"\nmachine = [\"laptop\"]", "every agent"),
            ("name = \"site\"\nmachine = [\"laptop\"]", "again"),
            ("name = \"x\"", "names no machine and no folder"),
            (
                "name = \"x\"\nnot = { machine = [\"laptop\"] }",
                "names no machine and no folder",
            ),
            (
                "name = \"x\"\nmachine = [\"laptop\", 3]",
                "`machine` that is not",
            ),
            ("name = \"x\"\nfolder = [\"\"]", "`folder` that is not"),
            ("name = \"x\"\nfolder = [\"dev/x\"]", "start with / or ~/"),
            ("name = \"x\"\nfolder = [\"~/dev/*\"]", "takes no *"),
            ("name = \"x\"\nfolder = [\"~/dev/../x\"]", "no .."),
            (
                "name = \"x\"\nfolders = [\"~/dev/x\"]",
                "unknown key `folders`",
            ),
            (
                "name = \"x\"\nmachine = [\"laptop\"]\nnot = { name = \"a\" }",
                "unknown key `not.name`",
            ),
            (
                "name = \"x\"\nmachine = [\"laptop\"]\nnot = [\"~/a\"]",
                "`not` that is not a table",
            ),
        ] {
            let text = format!(
                "[ui]\nsidebar_width = 31\n\n[[superspaces]]\nname = \"site\"\nfolder = [\"~/site\"]\n\n[[superspaces]]\n{table}\n"
            );
            let config: Config = toml::from_str(&text).expect("the rest of the file applies");
            assert_eq!(config.ui.sidebar_width, 31);
            assert_eq!(names(&config), ["site"], "{table}");
            let diagnostics = config.collect_diagnostics();
            assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
            assert!(diagnostics[0].starts_with("superspaces[1] "));
            assert!(diagnostics[0].contains(problem), "{diagnostics:?}");
        }
    }

    #[test]
    fn a_wrong_colour_or_icon_costs_only_that_value() {
        let read = |look: &str| {
            let text = format!("[[superspaces]]\nname = \"site\"\nfolder = \"~/site\"\n{look}");
            let config: Config = toml::from_str(&text).expect("config");
            let entry = config.superspaces.readable().next().expect("site").clone();
            assert_eq!(entry.rules.folder, ["~/site"], "{look}");
            let look = [entry.look.color, entry.look.glyph];
            (look, config.collect_diagnostics())
        };
        for color in ["teal", "Vivid-Orange", "gray", "#0a1B2c"] {
            let (look, problems) = read(&format!("color = \" {color} \"\nicon = \"🌐\""));
            assert_eq!(look, [Some(color.into()), Some("🌐".into())]);
            assert!(problems.is_empty(), "{problems:?}");
        }
        for (wrong, kept, problem) in [
            (
                "color = \"purpel\"\nicon = \"★\"",
                [None, Some("★")],
                "superspaces[0] has the `color` \"purpel\", which must be a palette name",
            ),
            (
                "color = \"teal\"\nicon = \"web\"",
                [Some("teal"), None],
                "superspaces[0] has the `icon` \"web\", which must be a single character",
            ),
            (
                "color = 3\nicon = \"★\"",
                [None, Some("★")],
                "superspaces[0] has a `color` that is not text; leaving it out",
            ),
            (
                "icon = \"\"",
                [None, None],
                "superspaces[0] has the `icon` \"\", which is empty; leaving it out",
            ),
        ] {
            let (look, problems) = read(wrong);
            assert_eq!(look, kept.map(|kept| kept.map(str::to_owned)), "{wrong}");
            assert_eq!(problems.len(), 1, "{problems:?}");
            assert!(problems[0].starts_with(problem), "{problems:?}");
        }
    }

    #[test]
    fn a_single_table_is_reported() {
        for text in ["superspaces = true", "[superspaces]\nname = \"x\""] {
            let config: Config = toml::from_str(text).expect("config");
            assert!(!config.superspaces.is_empty());
            assert!(names(&config).is_empty());
            assert!(config.superspaces.diagnostics()[0].contains("[[superspaces]]"));
        }
    }
}
