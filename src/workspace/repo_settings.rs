//! The settings a repo carries for its own spaces (fork issue 562):
//! `.herdr/settings.toml` at the root of the checkout, with a `[space]` table
//! of `name`, `icon` and `color`.
//!
//! The file is outside text. Every value is checked before use, and a problem
//! is described without quoting the file.

use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};

use super::appearance::{validate_color, validate_glyph, AppearanceError, SpaceAppearance};

const FOLDER: &str = ".herdr";
const FILE: &str = "settings.toml";
const MAX_FILE_BYTES: u64 = 64 * 1024;
const MAX_NAME_CHARS: usize = 64;

/// What a repo's file says about its spaces. The default is "no file".
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RepoSettings {
    pub name: Option<String>,
    /// Never `Some` with both parts `None`.
    pub appearance: Option<SpaceAppearance>,
    /// Why some or all of the file was not used, for the log.
    pub problem: Option<String>,
}

impl RepoSettings {
    fn unusable(problem: impl Into<String>) -> Self {
        Self {
            problem: Some(problem.into()),
            ..Self::default()
        }
    }
}

/// Read the settings of the checkout at `root`. This reads a file: never call
/// it while drawing.
pub(crate) fn read(root: &Path) -> RepoSettings {
    let text = match read_text(&root.join(FOLDER).join(FILE)) {
        Ok(Some(text)) => text,
        Ok(None) => return RepoSettings::default(),
        Err(problem) => return RepoSettings::unusable(problem),
    };
    let table = match text.parse::<toml::Table>() {
        Ok(table) => table,
        // Where, not what: the parser's message can name a key of the file.
        Err(error) => {
            let line = error
                .span()
                .and_then(|span| text.get(..span.start))
                .map_or(1, |before| before.matches('\n').count() + 1);
            return RepoSettings::unusable(format!("not valid TOML, line {line}"));
        }
    };
    let space = match table.get("space") {
        None => return RepoSettings::default(),
        Some(toml::Value::Table(space)) => space,
        Some(_) => return RepoSettings::unusable("space must be a table"),
    };

    let mut problems = Vec::new();
    let mut value = |key: &str, check: &dyn Fn(&str) -> Result<(), String>| {
        let checked = match space.get(key)? {
            toml::Value::String(text) => check(text).map(|()| text.trim().to_owned()),
            _ => Err(format!("{key}: must be a string")),
        };
        checked.map_err(|problem| problems.push(problem)).ok()
    };
    let name = value("name", &validate_name);
    let glyph = value("icon", &|icon| {
        validate_glyph(icon).map_err(|error| match error {
            // The file's key is `icon`.
            AppearanceError::Glyph(reason) => format!("icon: {reason}"),
            other => other.to_string(),
        })
    });
    let color = value("color", &|color| {
        validate_color(color).map_err(|error| error.to_string())
    });
    RepoSettings {
        name,
        appearance: SpaceAppearance { glyph, color }.normalized(),
        problem: (!problems.is_empty()).then(|| problems.join("; ")),
    }
}

/// The file's text, or `None` when there is no file.
fn read_text(path: &Path) -> Result<Option<String>, String> {
    let missing = |kind| matches!(kind, ErrorKind::NotFound | ErrorKind::NotADirectory);
    // The link itself, not its target: a repo could link its settings to a
    // private file, and saving would copy that file into the repo.
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if missing(error.kind()) => return Ok(None),
        Err(error) => return Err(format!("cannot be read: {error}")),
    };
    // Checked before opening: opening a FIFO would block the worker.
    if !metadata.is_file() {
        return Err("is not a regular file".into());
    }
    let mut text = String::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(MAX_FILE_BYTES + 1).read_to_string(&mut text))
        .map_err(|error| format!("cannot be read: {error}"))?;
    if text.len() as u64 > MAX_FILE_BYTES {
        return Err("is larger than 64 KiB".into());
    }
    Ok(Some(text))
}

fn validate_name(name: &str) -> Result<(), String> {
    let name = name.trim();
    if name.is_empty() {
        Err("name: is empty".into())
    } else if name.chars().count() > MAX_NAME_CHARS {
        Err("name: is longer than 64 characters".into())
    } else if name.chars().any(char::is_control) {
        Err("name: has a control character".into())
    } else {
        Ok(())
    }
}

/// Write `appearance`, and `name` when there is one, into the settings of the
/// checkout at `root`. Everything else in the file stays as it is.
pub(crate) fn save(
    root: &Path,
    name: Option<&str>,
    appearance: &SpaceAppearance,
) -> Result<PathBuf, String> {
    let folder = root.join(FOLDER);
    let path = folder.join(FILE);
    // A repo could point its folder somewhere else; write only inside it.
    if std::fs::symlink_metadata(&folder).is_ok_and(|metadata| metadata.is_symlink()) {
        return Err(format!("{} is a symbolic link", folder.display()));
    }
    let describe = |problem: String| format!("{}: {problem}", path.display());
    let mut document = read_text(&path)
        .map_err(describe)?
        .unwrap_or_default()
        .parse::<toml_edit::DocumentMut>()
        .map_err(|error| describe(format!("not valid TOML: {}", error.message())))?;
    let space = document
        .entry("space")
        .or_insert_with(toml_edit::table)
        .as_table_like_mut()
        .ok_or_else(|| describe("space must be a table".into()))?;
    if let Some(name) = name {
        validate_name(name)?;
        space.insert("name", toml_edit::value(name.trim()));
    }
    for (key, part) in [("icon", &appearance.glyph), ("color", &appearance.color)] {
        match part {
            Some(part) => {
                space.insert(key, toml_edit::value(part.as_str()));
            }
            None => {
                space.remove(key);
            }
        }
    }

    // Renamed into place, so a reader never sees half a file. Whatever has the
    // temporary name is removed and the file made new: writing to a link the
    // repo left there would change a file somewhere else.
    let temporary = folder.join(format!("{FILE}.{}.new", std::process::id()));
    std::fs::create_dir_all(&folder)
        .and_then(|()| match std::fs::remove_file(&temporary) {
            Err(error) if error.kind() != ErrorKind::NotFound => Err(error),
            _ => std::fs::File::create_new(&temporary),
        })
        .and_then(|mut file| file.write_all(document.to_string().as_bytes()))
        .and_then(|()| std::fs::rename(&temporary, &path))
        .map_err(|error| {
            let _ = std::fs::remove_file(&temporary);
            describe(error.to_string())
        })?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder of its own for one test, removed at the end.
    struct Root(PathBuf);

    impl Root {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir()
                .join(format!("herdr-repo-settings-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            std::fs::create_dir_all(&root).unwrap();
            Self(root)
        }

        fn with(name: &str, text: &str) -> Self {
            let root = Self::new(name);
            std::fs::create_dir(root.0.join(FOLDER)).unwrap();
            std::fs::write(root.file(), text).unwrap();
            root
        }

        fn file(&self) -> PathBuf {
            self.0.join(FOLDER).join(FILE)
        }
    }

    impl Drop for Root {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn look(glyph: Option<&str>, color: Option<&str>) -> SpaceAppearance {
        SpaceAppearance {
            glyph: glyph.map(Into::into),
            color: color.map(Into::into),
        }
    }

    #[test]
    fn bad_values_are_dropped_and_good_ones_kept() {
        let missing = Root::new("missing");
        assert_eq!(read(&missing.0), RepoSettings::default());

        let root = Root::with(
            "mixed",
            "later = 1\n[space]\nname = \" api \"\nicon = \"ab\"\ncolor = \"teal\"\nlayout = []\n",
        );
        let settings = read(&root.0);
        assert_eq!(settings.name.as_deref(), Some("api"));
        assert_eq!(settings.appearance, Some(look(None, Some("teal"))));
        assert!(settings.problem.unwrap().starts_with("icon:"));

        for text in [
            "[space]\nname = \"a\\u001b[31mb\"\n",
            "[space]\nname = \"\"\ncolor = 3\n",
            "space = \"secret-value\"\n",
            "secret-value\n",
            "[space]\nsecret-value = 1\nsecret-value = 2\n",
        ] {
            std::fs::write(root.file(), text).unwrap();
            let settings = read(&root.0);
            assert_eq!((settings.name, settings.appearance), (None, None), "{text}");
            let problem = settings.problem.expect("a reason");
            assert!(!problem.contains("secret-value"), "{problem}");
        }

        std::fs::write(root.file(), "#".repeat(MAX_FILE_BYTES as usize + 1)).unwrap();
        assert_eq!(
            read(&root.0).problem.as_deref(),
            Some("is larger than 64 KiB")
        );
        std::fs::remove_file(root.file()).unwrap();
        std::fs::create_dir(root.file()).unwrap();
        assert_eq!(
            read(&root.0).problem.as_deref(),
            Some("is not a regular file")
        );
    }

    #[test]
    fn save_keeps_the_rest_of_the_file() {
        let root = Root::new("save");
        save(&root.0, None, &look(Some("🚀"), Some("peach"))).unwrap();
        assert_eq!(
            std::fs::read_to_string(root.file()).unwrap(),
            "[space]\nicon = \"🚀\"\ncolor = \"peach\"\n"
        );

        std::fs::write(
            root.file(),
            "# ours\n[space]\nname = \"api\" # short\ncolor = \"red\"\n\n[later]\nkey = 1\n",
        )
        .unwrap();
        save(&root.0, None, &look(Some("🚀"), None)).unwrap();
        let text = std::fs::read_to_string(root.file()).unwrap();
        for kept in ["# ours", "name = \"api\" # short", "[later]\nkey = 1"] {
            assert!(text.contains(kept), "{text}");
        }
        assert!(!text.contains("color"), "{text}");
        save(&root.0, Some("web"), &look(Some("🚀"), None)).unwrap();
        assert_eq!(
            read(&root.0),
            RepoSettings {
                name: Some("web".into()),
                appearance: Some(look(Some("🚀"), None)),
                problem: None,
            }
        );
        assert_eq!(
            std::fs::read_dir(root.0.join(FOLDER)).unwrap().count(),
            1,
            "no temporary file is left"
        );

        let long = "x".repeat(MAX_NAME_CHARS + 1);
        assert!(save(&root.0, Some(&long), &look(None, Some("red"))).is_err());
        assert_eq!(read(&root.0).name.as_deref(), Some("web"));

        std::fs::write(root.file(), "not toml").unwrap();
        assert!(save(&root.0, None, &look(None, Some("red"))).is_err());
        assert_eq!(std::fs::read_to_string(root.file()).unwrap(), "not toml");
    }

    /// A repo can hold links. Saving never reads or writes through one.
    #[cfg(unix)]
    #[test]
    fn save_never_follows_a_link_in_the_repo() {
        use std::os::unix::fs::symlink;
        let outside = Root::new("outside");
        let private = outside.0.join("private.toml");
        let text = "token = \"private\"\n[space]\ncolor = \"red\"\n";
        std::fs::write(&private, text).unwrap();
        let red = look(None, Some("red"));

        let root = Root::new("linked-folder");
        symlink(&outside.0, root.0.join(FOLDER)).unwrap();
        assert!(save(&root.0, None, &red).is_err());
        assert_eq!(std::fs::read_dir(&outside.0).unwrap().count(), 1);

        let root = Root::with("linked-file", "");
        std::fs::remove_file(root.file()).unwrap();
        symlink(&private, root.file()).unwrap();
        assert_eq!(read(&root.0).appearance, None);
        assert!(save(&root.0, None, &red).is_err());

        let root = Root::with("linked-temporary", "");
        let temporary = format!("{FILE}.{}.new", std::process::id());
        symlink(&private, root.0.join(FOLDER).join(temporary)).unwrap();
        save(&root.0, None, &red).unwrap();
        assert!(!std::fs::symlink_metadata(root.file()).unwrap().is_symlink());
        assert_eq!(read(&root.0).appearance, Some(red));
        assert_eq!(std::fs::read_to_string(&private).unwrap(), text);
    }
}
