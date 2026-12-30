//! `superspaces.toml` beside `config.toml`: the superspaces that a person made in the
//! window (fork issue 706), as the `[[superspaces]]` tables of the configuration.
//! herdr never writes `config.toml` for them.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use serde::Deserialize as _;

use super::{SuperspaceRules, SuperspacesConfig};

pub(super) const FILE: &str = "superspaces.toml";
const KEY: &str = "superspaces";
const TOP: &str = "\
# The groups made in herdr's window. herdr changes only the one that you change there.
# They are written as the [[superspaces]] tables of config.toml.

";

/// One change that a person made.
pub(crate) enum GroupChange<'a> {
    Add {
        name: &'a str,
        rules: &'a SuperspaceRules,
    },
    /// Gives the group `of` this name and these rules. Its other keys stay.
    Set {
        of: &'a str,
        name: &'a str,
        rules: &'a SuperspaceRules,
    },
    Remove(&'a str),
}

pub(crate) fn superspace_groups_path() -> PathBuf {
    super::config_path().with_file_name(FILE)
}

/// What the file has, and what is wrong with it. No file is no group.
pub(crate) fn load_superspace_groups(path: &Path) -> (SuperspacesConfig, Vec<String>) {
    let describe = |problem: String| format!("{FILE}: {problem}");
    let read = super::io::read_optional_config(path).map_err(|error| error.to_string());
    let groups = read.and_then(|content| read_groups(&content.unwrap_or_default()));
    match groups {
        Ok((groups, unknown)) => {
            let unknown = unknown.map(|key| format!("unknown key `{key}`"));
            let problems = unknown.into_iter().chain(groups.diagnostics());
            let problems = problems.map(describe).collect();
            (groups, problems)
        }
        Err(problem) => (SuperspacesConfig::default(), vec![describe(problem)]),
    }
}

/// Says which groups do not show, because `config.toml` has their name.
pub(crate) fn groups_with_a_taken_name(
    written: &SuperspacesConfig,
    groups: &SuperspacesConfig,
) -> Vec<String> {
    let taken = |name: &str| written.readable().any(|written| written.name == name);
    let groups = groups.readable().filter(|group| taken(&group.name));
    let says = |name: &str| {
        format!("{FILE}: config.toml has the name `{name}` too; leaving this group out")
    };
    groups.map(|group| says(&group.name)).collect()
}

/// The groups in `content`, and a key next to them that nobody reads.
fn read_groups(content: &str) -> Result<(SuperspacesConfig, Option<String>), String> {
    let table = content.parse::<toml::Table>();
    let mut table = table.map_err(|error| format!("not valid TOML: {}", error.message()))?;
    let groups = match table.remove(KEY) {
        Some(groups) => {
            SuperspacesConfig::deserialize(groups).map_err(|error| error.message().to_owned())?
        }
        None => SuperspacesConfig::default(),
    };
    Ok((groups, table.keys().next().cloned()))
}

/// Makes `change` in the file as it is now, which another window can have written, and
/// returns what it has then. The rest of the file stays as it is.
pub(crate) fn change_superspace_groups(
    path: &Path,
    change: &GroupChange<'_>,
) -> Result<SuperspacesConfig, String> {
    // A link to a file in another place stays one.
    let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let describe = |problem: String| format!("{}: {problem}", path.display());
    let before = super::io::read_optional_config(&path)
        .map_err(|error| describe(error.to_string()))?
        .unwrap_or_else(|| TOP.to_owned());
    let own_top = before.strip_prefix(TOP);
    let mut document = own_top
        .unwrap_or(&before)
        .parse::<toml_edit::DocumentMut>()
        .map_err(|error| describe(format!("not valid TOML: {}", error.message())))?;
    let tables = document
        .entry(KEY)
        .or_insert_with(|| toml_edit::Item::ArrayOfTables(Default::default()))
        .as_array_of_tables_mut()
        .ok_or_else(|| describe("write each group as [[superspaces]]".into()))?;
    let first = tables.is_empty();
    let (changed, left) = apply(tables, change)?;
    // Without a table every comment is the end of the file, and stays before the first.
    let trailing = document.trailing().as_str().unwrap_or_default().to_owned();
    if first {
        document.set_trailing("");
    } else if let Some(left) = left {
        document.set_trailing(format!("{left}{trailing}"));
    }
    let head = if own_top.is_some() { TOP } else { "" };
    let end = if first { trailing.as_str() } else { "" };
    let content = format!("{head}{end}{document}");
    let (groups, _) = read_groups(&content).map_err(describe)?;
    if let Some(name) = changed {
        // The checks are those of the configuration.
        if !groups.readable().any(|group| group.name == name) {
            let problem = groups.diagnostics().pop().unwrap_or_default();
            return Err(format!("the group {problem}"));
        }
    }
    write(&path, content.as_bytes()).map_err(|error| describe(error.to_string()))?;
    Ok(groups)
}

/// Returns the name of the group that is new or other than before, and the comments
/// above one that is gone, when no other table took them.
fn apply<'a>(
    tables: &mut toml_edit::ArrayOfTables,
    change: &GroupChange<'a>,
) -> Result<(Option<&'a str>, Option<String>), String> {
    let place = |tables: &toml_edit::ArrayOfTables, name: &str| {
        let mut names = tables.iter().map(|table| table.get("name"));
        names.position(|own| own.and_then(|own| own.as_str()).map(str::trim) == Some(name))
    };
    let gone = |name: &str| format!("`{name}` is not in {FILE} any more");
    let (at, name, rules) = match *change {
        GroupChange::Remove(name) => {
            let at = place(tables, name).ok_or_else(|| gone(name))?;
            // They can be about more than this group.
            let above = tables.get(at).and_then(comments).map(str::to_owned);
            tables.remove(at);
            let Some(above) = above else {
                return Ok((None, None));
            };
            let Some(next) = tables.get_mut(at) else {
                return Ok((None, Some(above)));
            };
            let own = next.decor().prefix().and_then(|own| own.as_str());
            let both = format!("{above}{}", own.unwrap_or("\n"));
            next.decor_mut().set_prefix(both);
            return Ok((None, None));
        }
        GroupChange::Add { name, rules } => (None, name, rules),
        GroupChange::Set { of, name, rules } => {
            let at = place(tables, of).ok_or_else(|| gone(of))?;
            (Some(at), name, rules)
        }
    };
    if place(tables, name).is_some_and(|other| Some(other) != at) {
        return Err(format!("`{name}` is already in {FILE}"));
    }
    let at = at.unwrap_or_else(|| {
        tables.push(toml_edit::Table::new());
        tables.len() - 1
    });
    let table = tables.get_mut(at).ok_or_else(|| gone(name))?;
    // Another value keeps the comment behind the old one.
    let mut set = |key: &str, value: toml_edit::Value| match table.get_mut(key) {
        Some(toml_edit::Item::Value(old)) => {
            let decor = old.decor().clone();
            *old = value;
            *old.decor_mut() = decor;
        }
        _ => {
            table.insert(key, toml_edit::value(value));
        }
    };
    set("name", name.into());
    let lists = [("folder", &rules.folder), ("machine", &rules.machine)];
    for (key, list) in lists.into_iter().filter(|(_, list)| !list.is_empty()) {
        let list = list.iter().map(String::as_str);
        set(key, list.collect::<toml_edit::Array>().into());
    }
    for (key, _) in lists.into_iter().filter(|(_, list)| list.is_empty()) {
        table.remove(key);
    }
    Ok((Some(name), None))
}

/// The comments above a table.
fn comments(table: &toml_edit::Table) -> Option<&str> {
    let above = table.decor().prefix()?.as_str()?;
    above.contains('#').then_some(above)
}

/// Puts the file in place in one step, so that no reader sees half of it.
fn write(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)?;
    let temporary = parent.join(format!(".{FILE}.{}.new", std::process::id()));
    match std::fs::remove_file(&temporary) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    crate::platform::create_private_state_file(&temporary)
        .and_then(|mut file| file.write_all(bytes).and_then(|()| file.sync_all()))
        .and_then(|()| crate::platform::replace_file(&temporary, path))
        .inspect_err(|_| {
            let _ = std::fs::remove_file(&temporary);
        })?;
    crate::platform::sync_parent_directory(parent)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of its own for one test, removed at the end.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let folder =
                std::env::temp_dir().join(format!("herdr-groups-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&folder);
            std::fs::create_dir_all(&folder).expect("folder");
            Self(folder)
        }

        fn file(&self) -> PathBuf {
            self.0.join(FILE)
        }

        fn text(&self) -> String {
            std::fs::read_to_string(self.file()).expect("file")
        }

        fn names(&self) -> Vec<String> {
            let (groups, problems) = load_superspace_groups(&self.file());
            assert_eq!(problems, Vec::<String>::new());
            groups.readable().map(|group| group.name.clone()).collect()
        }

        fn change(&self, change: GroupChange<'_>) -> Result<SuperspacesConfig, String> {
            change_superspace_groups(&self.file(), &change)
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn rules(folders: &[&str], machines: &[&str]) -> SuperspaceRules {
        let owned = |texts: &[&str]| texts.iter().map(|text| text.to_string()).collect();
        SuperspaceRules {
            folder: owned(folders),
            machine: owned(machines),
        }
    }

    #[test]
    fn it_is_beside_the_configuration() {
        let path = superspace_groups_path();
        assert_eq!(path.parent(), super::super::config_path().parent());
        assert_eq!(path.file_name(), Some(FILE.as_ref()));
    }

    #[test]
    fn a_group_is_added_changed_and_removed() {
        let folder = Folder::new("round");
        assert!(folder.names().is_empty(), "no file");
        let first = rules(&["~/dev/site", "/srv/my site"], &["Studio"]);
        let groups = folder.change(GroupChange::Add {
            name: "website",
            rules: &first,
        });
        let groups = groups.expect("added");
        assert!(folder.text().starts_with(TOP), "{}", folder.text());
        assert_eq!(groups.readable().next().expect("group").rules, first);
        let second = rules(&["~/dev/api"], &[]);
        folder
            .change(GroupChange::Add {
                name: "api \"two\"",
                rules: &second,
            })
            .expect("added");
        assert_eq!(folder.names(), ["website", "api \"two\""]);

        let machine = rules(&[], &["Local"]);
        folder
            .change(GroupChange::Set {
                of: "website",
                name: "laptop",
                rules: &machine,
            })
            .expect("changed");
        assert_eq!(folder.names(), ["laptop", "api \"two\""]);
        let (groups, _) = load_superspace_groups(&folder.file());
        assert_eq!(groups.readable().next().expect("group").rules, machine);
        folder
            .change(GroupChange::Remove("laptop"))
            .expect("removed");
        folder
            .change(GroupChange::Remove("api \"two\""))
            .expect("removed");
        assert!(folder.names().is_empty());
        assert_eq!(folder.text(), TOP);
    }

    #[test]
    fn a_change_keeps_what_it_is_not_about() {
        let folder = Folder::new("keeps");
        let before = r#"# mine
[[superspaces]]
name = "site" # the shop
folder = ["~/dev/site"]
not = { folder = ["~/dev/site/old"] }
color = "teal"

# not for this version
[[superspaces]]
name = "later"
branch = ["main"]
"#;
        std::fs::write(folder.file(), before).expect("file");
        let rules = rules(&["~/dev/shop"], &[]);
        folder
            .change(GroupChange::Set {
                of: "site",
                name: "shop",
                rules: &rules,
            })
            .expect("changed");
        let after = before.replace("\"site\"", "\"shop\"");
        let after = after.replace("[\"~/dev/site\"]", "[\"~/dev/shop\"]");
        assert_eq!(folder.text(), after);
        // The comments above a group stay when it goes.
        folder.change(GroupChange::Remove("shop")).expect("removed");
        let left =
            "\n# not for this version\n[[superspaces]]\nname = \"later\"\nbranch = [\"main\"]\n";
        assert_eq!(folder.text(), format!("# mine\n{left}"));
        folder
            .change(GroupChange::Remove("later"))
            .expect("removed");
        assert_eq!(folder.text(), "# mine\n\n# not for this version\n");
        folder
            .change(GroupChange::Add {
                name: "shop",
                rules: &rules,
            })
            .expect("added");
        let text = folder.text();
        assert!(
            text.starts_with("# mine\n\n# not for this version\n"),
            "{text}"
        );
    }

    #[test]
    fn what_cannot_be_saved_leaves_the_file_alone() {
        let folder = Folder::new("refused");
        let good = rules(&["~/dev/site"], &[]);
        let add = |name, rules| folder.change(GroupChange::Add { name, rules });
        add("site", &good).expect("added");
        let before = folder.text();
        for (name, rules, problem) in [
            ("site", &good, "already in"),
            ("all", &good, "lists every agent"),
            (" ", &good, "empty name"),
            ("x", &rules(&["dev/x"], &[]), "start with / or ~/"),
            ("x", &rules(&["~/dev/../x"], &[]), "no .."),
            ("x", &rules(&[], &[]), "no machine and no folder"),
        ] {
            let error = add(name, rules).expect_err(name);
            assert!(error.contains(problem), "{error}");
        }
        for of in ["gone", "Site"] {
            let gone = folder.change(GroupChange::Set {
                of,
                name: "new",
                rules: &good,
            });
            assert!(gone.expect_err("gone").contains("not in superspaces.toml"));
            assert!(folder.change(GroupChange::Remove(of)).is_err());
        }
        assert_eq!(folder.text(), before);
    }

    #[test]
    fn a_damaged_file_gives_a_problem_and_is_not_written() {
        let folder = Folder::new("damaged");
        let good = rules(&["~/dev/site"], &[]);
        for (text, problem) in [
            ("[[superspaces]\nname = ", "not valid TOML"),
            ("superspaces = [{ name = \"x\", folder = \"~/x\" }]", ""),
            ("superspaces = 3", "[[superspaces]]"),
        ] {
            std::fs::write(folder.file(), text).expect("file");
            let (_, problems) = load_superspace_groups(&folder.file());
            assert_eq!(problems.is_empty(), problem.is_empty(), "{problems:?}");
            assert!(problems
                .iter()
                .all(|text| { text.starts_with("superspaces.toml: ") && text.contains(problem) }));
            let change = GroupChange::Add {
                name: "site",
                rules: &good,
            };
            assert!(folder.change(change).is_err());
            assert_eq!(folder.text(), text);
        }
        std::fs::write(folder.file(), "[ui]\nsuperspaces = true").expect("file");
        let (_, problems) = load_superspace_groups(&folder.file());
        assert_eq!(problems, ["superspaces.toml: unknown key `ui`"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_stays_a_link() {
        let folder = Folder::new("link");
        let real = folder.0.join("dotfiles.toml");
        std::fs::write(&real, "# kept\n").expect("file");
        std::os::unix::fs::symlink(&real, folder.file()).expect("link");
        let rules = rules(&["~/dev/site"], &[]);
        folder
            .change(GroupChange::Add {
                name: "site",
                rules: &rules,
            })
            .expect("added");
        let metadata = std::fs::symlink_metadata(folder.file()).expect("link");
        assert!(metadata.is_symlink());
        let text = std::fs::read_to_string(&real).expect("file");
        assert!(
            text.starts_with("# kept\n") && text.contains("site"),
            "{text}"
        );
        assert_eq!(folder.names(), ["site"]);
    }
}
