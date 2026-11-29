use std::io::Write;
use std::path::{Path, PathBuf};

use tracing::warn;

use super::snapshot::{
    parse_history_snapshot, parse_snapshot_partial, snapshot_file_version, SessionHistorySnapshot,
    SessionSnapshot, SNAPSHOT_VERSION,
};

pub(super) fn session_path() -> PathBuf {
    crate::session::data_dir().join("session.json")
}

/// Move a session file that cannot be used out of the way, under a
/// timestamped name, and say so.
///
/// Renaming rather than copying is the point: a copy leaves the original
/// sitting at the path the next save writes to, so the protection would depend
/// on ordering. A rename preserves the file and removes it from harm in one
/// act, and the next start finds no session file rather than the same
/// unusable one.
///
/// Nothing deletes these. Each is the last copy of a session someone lost —
/// panes, working directories, and todos that exist nowhere else.
fn preserve_unusable_session(path: &Path, reason: &str) {
    let target = unused_aside_path(path);
    match std::fs::rename(path, &target) {
        Ok(()) => warn!(
            reason,
            preserved = %target.display(),
            "file could not be used; preserved it rather than letting the next save overwrite it"
        ),
        Err(err) => warn!(
            reason,
            err = %err,
            "file could not be used and could not be preserved"
        ),
    }
}

/// A timestamped `.bak.json` name beside `path` that nothing occupies yet,
/// named after the file (`session.…` or `session-history.…`).
fn unused_aside_path(path: &Path) -> PathBuf {
    let stamp = time::OffsetDateTime::now_utc();
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("session");
    let name = format!(
        "{stem}.{:04}{:02}{:02}-{:02}{:02}{:02}Z.bak.json",
        stamp.year(),
        u8::from(stamp.month()),
        stamp.day(),
        stamp.hour(),
        stamp.minute(),
        stamp.second()
    );
    // A second-resolution stamp can repeat, and a repeat would let the second
    // failure destroy what the first preserved — the same bug one level up.
    let mut target = path.with_file_name(&name);
    for n in 2..100 {
        if !target.exists() {
            break;
        }
        target = path.with_file_name(name.replace(".bak.json", &format!("-{n}.bak.json")));
    }
    target
}

/// Keep a byte-exact copy of a session file whose good parts were loaded
/// anyway. A copy, not a move: the file stays where it is, and the entries
/// that could not be read stay recoverable in the copy. Returns where the
/// copy is, or None when it could not be written.
fn keep_copy_of_partly_unusable_session(path: &Path, content: &str) -> Option<PathBuf> {
    let target = unused_aside_path(path);
    match std::fs::write(&target, content) {
        Ok(()) => Some(target),
        Err(err) => {
            warn!(err = %err, "could not keep a copy of a partly unreadable session file");
            None
        }
    }
}

fn session_history_path() -> PathBuf {
    crate::session::data_dir().join("session-history.json")
}

// Follow symlinks manually so a write through a (possibly dangling) symlink
// lands on the target. `fs::canonicalize` requires the target to exist, which
// excludes the dangling-symlink case stow users hit on the very first save.
fn resolve_write_target(path: &Path) -> std::io::Result<PathBuf> {
    let mut current = path.to_path_buf();
    for _ in 0..16 {
        let meta = match std::fs::symlink_metadata(&current) {
            Ok(meta) => meta,
            Err(_) => return Ok(current),
        };
        if !meta.file_type().is_symlink() {
            return Ok(current);
        }
        let link = std::fs::read_link(&current)?;
        current = if link.is_absolute() {
            link
        } else {
            current
                .parent()
                .unwrap_or_else(|| Path::new("."))
                .join(link)
        };
    }
    Ok(current)
}

pub(super) fn save_to_path(path: &Path, snapshot: &SessionSnapshot) -> std::io::Result<()> {
    save_json_to_path(path, snapshot)
}

fn save_json_to_path<T: serde::Serialize>(path: &Path, snapshot: &T) -> std::io::Result<()> {
    let target = resolve_write_target(path)?;
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(snapshot)?;
    let tmp_path = target.with_extension("json.tmp");
    let mut temporary = std::fs::File::create(&tmp_path)?;
    // A rename can survive a hard crash before unflushed file contents reach disk.
    let result = temporary
        .write_all(json.as_bytes())
        .and_then(|()| temporary.sync_all());
    drop(temporary);
    if let Err(err) = result.and_then(|()| crate::platform::replace_file(&tmp_path, &target)) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err);
    }
    crate::platform::sync_parent_directory(target.parent().unwrap_or_else(|| Path::new(".")))
}

pub(super) fn save_history_to_path(
    path: &Path,
    history: Option<&SessionHistorySnapshot>,
) -> std::io::Result<()> {
    match history {
        Some(history) => save_json_to_path(path, history),
        None => clear_path(path),
    }
}

pub(super) fn clear_path(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

pub fn clear_history() {
    let path = session_history_path();
    if let Err(err) = clear_path(&path) {
        crate::logging::session_clear_failed(&path, &err.to_string());
    }
}

/// The session without the notice; see [`load_with_notice`].
#[cfg_attr(not(test), allow(dead_code))] // startup uses load_with_notice
pub fn load() -> Option<SessionSnapshot> {
    load_with_notice().0
}

/// Load the saved session, plus a one-line notice for the user when part of it
/// could not be restored.
pub fn load_with_notice() -> (Option<SessionSnapshot>, Option<String>) {
    load_from_path(&session_path())
}

fn load_from_path(path: &Path) -> (Option<SessionSnapshot>, Option<String>) {
    let content = match std::fs::read_to_string(path) {
        Ok(content) => content,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            tracing::info!(
                event = "persist.restore", subsystem = "persist", outcome = "missing",
                path = %path.display(), "session file is missing"
            );
            return (None, None);
        }
        Err(err) => {
            // The file may be perfectly good (too many open files, a wrong
            // mode, a locked network file), so it stays where it is. Only a
            // file that was read and found unusable is moved aside. The
            // writer copies an existing file to session-backups before the
            // first save and refuses to save when it cannot, so this run
            // cannot overwrite it either.
            warn!(
                event = "persist.restore", subsystem = "persist", outcome = "read_error",
                path = %path.display(), err = %err,
                "failed to read session file, leaving it in place"
            );
            return (
                None,
                Some(format!(
                    "Could not read the saved session ({err}); it was left untouched at {}",
                    path.display()
                )),
            );
        }
    };
    match parse_snapshot_partial(&content) {
        Ok((snapshot, rejected)) => {
            if rejected.is_empty() {
                return (Some(snapshot), None);
            }
            let first = rejected.first().map(|r| r.error.as_str()).unwrap_or("");
            warn!(
                event = "persist.restore", subsystem = "persist", outcome = "partial",
                path = %path.display(), skipped = rejected.len(),
                skipped_indices = ?rejected.iter().map(|r| r.index).collect::<Vec<_>>(),
                first_error = first,
                "some workspaces in the session file could not be read, skipping them"
            );
            let kept = keep_copy_of_partly_unusable_session(path, &content);
            let notice = match kept {
                Some(kept) => format!(
                    "{} saved workspace(s) could not be restored and were skipped; the original session is kept at {}",
                    rejected.len(),
                    kept.display()
                ),
                None => format!(
                    "{} saved workspace(s) could not be restored and were skipped",
                    rejected.len()
                ),
            };
            (Some(snapshot), Some(notice))
        }
        Err(err) => {
            if let Some(version) = snapshot_file_version(&content) {
                if version > SNAPSHOT_VERSION {
                    warn!(
                        event = "persist.restore", subsystem = "persist", outcome = "unsupported_version",
                        path = %path.display(), file_version = version, supported = SNAPSHOT_VERSION,
                        "session file is from a newer herdr version, ignoring"
                    );
                    // Declined deliberately, but the consequence is the same
                    // as a failure: the save that follows would overwrite it,
                    // so running an older herdr once would destroy the newer
                    // session it politely refused to read.
                    preserve_unusable_session(path, "newer snapshot version");
                    return (None, None);
                }
            }
            warn!(
                event = "persist.restore", subsystem = "persist", outcome = "parse_error",
                path = %path.display(), err = %err, "failed to parse session file, ignoring"
            );
            preserve_unusable_session(path, "unparseable");
            (None, None)
        }
    }
}

pub fn load_history() -> Option<SessionHistorySnapshot> {
    load_history_from_path(&session_history_path())
}

fn load_history_from_path(path: &Path) -> Option<SessionHistorySnapshot> {
    let content = match std::fs::read_to_string(path) {
        Ok(content) => content,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return None,
        Err(err) => {
            // Left in place, as for the session file: a read error says
            // nothing about the content.
            warn!(err = %err, "failed to read session history file, leaving it in place");
            return None;
        }
    };
    match parse_history_snapshot(&content) {
        Ok(snapshot) => Some(snapshot),
        Err(err) => {
            // The next save rewrites this file, so an unusable one is moved
            // aside first, newer-build history included: a downgrade must not
            // cost the saved scrollback.
            if let Some(version) = snapshot_file_version(&content) {
                if version > SNAPSHOT_VERSION {
                    warn!(
                        file_version = version,
                        supported = SNAPSHOT_VERSION,
                        "session history file is from a newer herdr version, ignoring"
                    );
                    preserve_unusable_session(path, "newer snapshot version");
                    return None;
                }
            }
            warn!(err = %err, "failed to parse session history file, ignoring");
            preserve_unusable_session(path, "unparseable");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::persist::snapshot::{
        parse_snapshot, PaneHistorySnapshot, TabHistorySnapshot, WorkspaceHistorySnapshot,
    };

    fn backups_in(dir: &Path, prefix: &str) -> Vec<PathBuf> {
        std::fs::read_dir(dir)
            .expect("read dir")
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with(prefix) && n.ends_with(".bak.json"))
            })
            .collect()
    }

    /// Fork issue 417 A. One workspace entry that cannot be read costs only
    /// itself: the others load, the file is copied aside whole, and the user
    /// gets a notice. Fails without the per-workspace parse in
    /// `migrate_snapshot` (the whole session was refused).
    #[test]
    fn one_bad_workspace_does_not_cost_the_others() {
        let path = temp_session_path("one-bad-workspace");
        std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
        let content = r#"{"version":3,"workspaces":[
            {"custom_name":"first","identity_cwd":"/tmp","tabs":[]},
            {"custom_name":"BROKEN-MARKER","identity_cwd":"/tmp","tabs":"not a list"},
            {"custom_name":"third","identity_cwd":"/tmp","tabs":[]}
        ],"active":2,"selected":1}"#;
        std::fs::write(&path, content).expect("write");

        let (snapshot, notice) = load_from_path(&path);

        let snapshot = snapshot.expect("the good workspaces load");
        let names: Vec<_> = snapshot
            .workspaces
            .iter()
            .map(|w| w.custom_name.clone())
            .collect();
        assert_eq!(
            names,
            vec![Some("first".to_string()), Some("third".to_string())]
        );
        assert_eq!(snapshot.active, Some(1), "active follows its workspace");
        assert_eq!(snapshot.selected, 1, "selection stays inside the list");
        let notice = notice.expect("the user is told");
        assert!(notice.contains("1 saved workspace"), "{notice}");
        let kept = backups_in(path.parent().expect("parent"), "session.");
        assert_eq!(kept.len(), 1, "{kept:?}");
        assert!(notice.contains(&kept[0].display().to_string()), "{notice}");
        let copy = std::fs::read_to_string(&kept[0]).expect("read copy");
        assert!(copy.contains("BROKEN-MARKER"), "the bad entry is kept");
        assert_eq!(
            std::fs::read_to_string(&path).expect("original"),
            content,
            "the session file itself is untouched"
        );
    }

    /// A healthy session has no notice and no copy.
    #[test]
    fn a_clean_session_loads_without_notice_or_copy() {
        let path = temp_session_path("clean-session");
        std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
        save_to_path(&path, &empty_snapshot()).expect("save");

        let (snapshot, notice) = load_from_path(&path);

        assert!(snapshot.is_some());
        assert!(notice.is_none());
        assert!(backups_in(path.parent().expect("parent"), "session.").is_empty());
    }

    /// Fork issue 417 B. A read error says nothing about the content, so the
    /// file stays at its path. (A directory at the path stands in for any
    /// non-NotFound read error and fails the same way on every platform.)
    /// Fails without the change in `load_from_path` that stopped renaming on
    /// a read error.
    #[test]
    fn a_read_error_leaves_the_session_file_in_place() {
        let path = temp_session_path("read-error");
        std::fs::create_dir_all(&path).expect("directory at the session path");

        let (snapshot, notice) = load_from_path(&path);

        assert!(snapshot.is_none());
        assert!(notice.is_some(), "the user is told it was not read");
        assert!(path.is_dir(), "still at its path");
        assert!(backups_in(path.parent().expect("parent"), "session.").is_empty());
    }

    /// Fork issue 417 C. History from a newer build or a damaged file is
    /// moved aside before the next save can rewrite it. Fails without the
    /// `preserve_unusable_session` calls in `load_history_from_path`.
    #[test]
    fn unusable_history_is_preserved_not_left_for_the_next_save() {
        for (name, body) in [
            ("history-newer", r#"{"version":999,"workspaces":[]}"#),
            ("history-torn", "{ torn"),
        ] {
            let (session, history) = temp_session_paths(name);
            std::fs::create_dir_all(session.parent().expect("parent")).expect("dir");
            std::fs::write(&history, body).expect("write");

            assert!(load_history_from_path(&history).is_none());

            assert!(!history.exists(), "{name}: the save path is clear");
            let kept = backups_in(history.parent().expect("parent"), "session-history.");
            assert_eq!(kept.len(), 1, "{name}: {kept:?}");
            assert_eq!(std::fs::read_to_string(&kept[0]).expect("read"), body);
        }
    }

    /// A history file that cannot be read is not moved either (as B).
    #[test]
    fn a_history_read_error_leaves_the_file_in_place() {
        let (session, history) = temp_session_paths("history-read-error");
        std::fs::create_dir_all(&history).expect("directory at the history path");

        assert!(load_history_from_path(&history).is_none());

        assert!(history.is_dir());
        assert!(backups_in(session.parent().expect("parent"), "session-history.").is_empty());
    }

    /// An unusable session file is the last copy of someone's panes, working
    /// directories and todos. It is moved aside intact, and the path a save
    /// would write to is left empty so the save cannot destroy it.
    #[test]
    fn an_unusable_session_file_is_preserved_with_its_contents() {
        let path = temp_session_path("preserve");
        std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
        std::fs::write(&path, b"{ torn json").expect("write");

        preserve_unusable_session(&path, "unparseable");

        assert!(!path.exists(), "the save path is clear");
        let preserved: Vec<PathBuf> = std::fs::read_dir(path.parent().expect("parent"))
            .expect("read dir")
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.ends_with(".bak.json"))
            })
            .collect();
        assert_eq!(preserved.len(), 1, "one preserved file: {preserved:?}");
        assert_eq!(
            std::fs::read(&preserved[0]).expect("read preserved"),
            b"{ torn json",
            "preserved byte for byte"
        );
    }

    /// Two failures in the same second must not let the later one overwrite
    /// what the earlier one saved.
    #[test]
    fn repeated_failures_each_keep_their_own_copy() {
        let path = temp_session_path("preserve-twice");
        std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");

        std::fs::write(&path, b"first").expect("write");
        preserve_unusable_session(&path, "unparseable");
        std::fs::write(&path, b"second").expect("write");
        preserve_unusable_session(&path, "unparseable");

        let mut bodies: Vec<Vec<u8>> = std::fs::read_dir(path.parent().expect("parent"))
            .expect("read dir")
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.ends_with(".bak.json"))
            })
            .map(|p| std::fs::read(p).expect("read preserved"))
            .collect();
        bodies.sort();
        assert_eq!(bodies, vec![b"first".to_vec(), b"second".to_vec()]);
    }

    fn temp_session_path(name: &str) -> PathBuf {
        let unique = format!(
            "herdr-session-tests-{}-{}-{}",
            name,
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        std::env::temp_dir().join(unique).join("session.json")
    }

    fn temp_session_paths(name: &str) -> (PathBuf, PathBuf) {
        let session = temp_session_path(name);
        let history = session.with_file_name("session-history.json");
        (session, history)
    }

    fn empty_snapshot() -> SessionSnapshot {
        SessionSnapshot {
            version: SNAPSHOT_VERSION,
            workspaces: vec![],
            active: None,
            selected: 0,
            sidebar_width: Some(26),
            sidebar_section_split: Some(0.5),
            collapsed_space_keys: std::collections::HashSet::new(),
            last_client_size: None,
        }
    }

    fn history_snapshot(secret: &str) -> SessionHistorySnapshot {
        SessionHistorySnapshot {
            version: SNAPSHOT_VERSION,
            layout_fingerprint: None,
            workspaces: vec![WorkspaceHistorySnapshot {
                tabs: vec![TabHistorySnapshot {
                    panes: std::collections::HashMap::from([(
                        0,
                        PaneHistorySnapshot {
                            ansi: secret.to_string(),
                            lines: 1,
                        },
                    )]),
                }],
            }],
        }
    }

    #[test]
    fn save_to_paths_writes_pane_history_only_to_history_file() {
        let (session_path, history_path) = temp_session_paths("split-history");

        save_to_path(&session_path, &empty_snapshot()).unwrap();
        save_history_to_path(&history_path, Some(&history_snapshot("split-secret"))).unwrap();

        let session = std::fs::read_to_string(&session_path).unwrap();
        let history = std::fs::read_to_string(&history_path).unwrap();
        assert!(!session.contains("split-secret"));
        assert!(!session.contains("history"));
        assert!(history.contains("split-secret"));
    }

    #[cfg(windows)]
    #[test]
    fn failed_replacement_preserves_saved_files_and_retries() {
        use std::os::windows::fs::OpenOptionsExt;

        let (session_path, history_path) = temp_session_paths("failed-replacement");
        save_to_path(&session_path, &empty_snapshot()).unwrap();
        save_history_to_path(&history_path, Some(&history_snapshot("old history"))).unwrap();

        for path in [&session_path, &history_path] {
            let original = std::fs::read(path).unwrap();
            let locked = std::fs::OpenOptions::new()
                .read(true)
                .share_mode(windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ)
                .open(path)
                .unwrap();
            let mut changed = empty_snapshot();
            changed.selected = 7;
            let save = || {
                if path == &session_path {
                    save_to_path(path, &changed)
                } else {
                    save_history_to_path(path, Some(&history_snapshot("new history")))
                }
            };
            assert!(save().is_err());
            assert_eq!(std::fs::read(path).unwrap(), original);
            assert!(!path.with_extension("json.tmp").exists());

            drop(locked);
            save().unwrap();
            assert!(!path.with_extension("json.tmp").exists());
        }

        assert_eq!(
            parse_snapshot(&std::fs::read_to_string(&session_path).unwrap())
                .unwrap()
                .selected,
            7
        );
        let history = std::fs::read_to_string(&history_path).unwrap();
        assert!(history.contains("new history"));
        assert!(!history.contains("old history"));
        std::fs::remove_dir_all(session_path.parent().unwrap()).unwrap();
    }

    #[test]
    fn save_to_paths_removes_stale_history_when_history_is_disabled() {
        let (session_path, history_path) = temp_session_paths("clear-history");
        save_to_path(&session_path, &empty_snapshot()).unwrap();
        save_history_to_path(&history_path, Some(&history_snapshot("stale-secret"))).unwrap();

        save_history_to_path(&history_path, None).unwrap();

        assert!(session_path.exists());
        assert!(!history_path.exists());
    }

    #[test]
    fn clear_path_removes_existing_session_file() {
        let path = temp_session_path("clear-existing");
        save_to_path(&path, &empty_snapshot()).unwrap();

        clear_path(&path).unwrap();

        assert!(!path.exists());
    }

    #[test]
    fn clear_path_ignores_missing_session_file() {
        let path = temp_session_path("clear-missing");

        clear_path(&path).unwrap();

        assert!(!path.exists());
    }

    #[cfg(unix)]
    #[test]
    fn save_to_path_preserves_existing_symlink() {
        let target = temp_session_path("symlink-target");
        let link = target.with_file_name("link.json");
        save_to_path(&target, &empty_snapshot()).unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();

        let mut snap = empty_snapshot();
        snap.selected = 7;
        save_to_path(&link, &snap).unwrap();

        assert!(std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
        let parsed = parse_snapshot(&std::fs::read_to_string(&target).unwrap()).unwrap();
        assert_eq!(parsed.selected, 7);
    }

    #[cfg(unix)]
    #[test]
    fn save_to_path_writes_through_dangling_symlink() {
        let target = temp_session_path("dangling-target");
        let link = target.with_file_name("link.json");
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&target, &link).unwrap();

        save_to_path(&link, &empty_snapshot()).unwrap();

        assert!(std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
        assert!(target.exists());
    }

    #[cfg(unix)]
    #[test]
    fn save_to_path_resolves_relative_symlink() {
        let session = temp_session_path("relative-symlink");
        let dir = session.parent().unwrap();
        std::fs::create_dir_all(dir).unwrap();
        let target = dir.join("real.json");
        let link = dir.join("link.json");
        std::os::unix::fs::symlink("real.json", &link).unwrap();

        save_to_path(&link, &empty_snapshot()).unwrap();

        assert!(std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
        assert!(target.exists());
    }
}
