use std::io::Write;
use std::path::{Path, PathBuf};

use tracing::warn;

use super::snapshot::{
    layout_fingerprint, parse_history_snapshot, parse_snapshot_partial, snapshot_file_version,
    SessionHistorySnapshot, SessionSnapshot, SNAPSHOT_VERSION,
};

pub(super) fn session_path() -> PathBuf {
    crate::session::data_dir().join("session.json")
}

/// Whether the original of a saved file is safe from the next save.
///
/// Decided when the file is loaded, apart from whether a layout was restored:
/// the writer refuses to replace or delete a file whose status is `Failed`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Preserved {
    /// The file is absent, was read whole, or is deliberately being dropped.
    NotNeeded,
    /// A durable copy exists (or the file was moved aside whole).
    Done,
    /// The file is neither known good nor safely kept; do not touch it.
    Failed,
}

/// What loading the saved session found.
pub(crate) struct LoadedSession {
    pub(crate) snapshot: Option<SessionSnapshot>,
    /// A one-line notice for the user when part of it could not be restored.
    pub(crate) notice: Option<String>,
    pub(crate) session: Preserved,
}

impl LoadedSession {
    /// Nothing was loaded and nothing needs keeping (restore is off).
    pub(crate) fn none() -> Self {
        unloaded(None, Preserved::NotNeeded)
    }
}

/// What loading the saved pane history found. `preserved` is `NotNeeded` only
/// when there is no history file or it matches the restored layout and is in
/// use; every other existing file has a durable copy (`Done`) or is `Failed`.
pub(crate) struct LoadedHistory {
    pub(crate) history: Option<SessionHistorySnapshot>,
    pub(crate) preserved: Preserved,
}

impl LoadedHistory {
    /// Nothing was loaded and nothing needs keeping (history is off).
    pub(crate) fn none() -> Self {
        Self {
            history: None,
            preserved: Preserved::NotNeeded,
        }
    }
}

/// Keep a durable copy of a session file that cannot be used, and say so.
///
/// The original stays at its path: a move could fail between moving and
/// syncing and leave nothing to tell which side the file is on, whereas a copy
/// leaves the original until the copy is durable. The writer copies the file
/// at the session path again before its first save, because no layout loaded.
/// When the copy cannot be made the result is `Failed` and the writer leaves
/// the file alone.
///
/// Nothing deletes these. Each is the last copy of a session someone lost:
/// panes, working directories, and todos that exist nowhere else.
fn preserve_unusable_session(path: &Path, reason: &str) -> Preserved {
    match std::fs::read(path).and_then(|bytes| write_aside_copy(path, &bytes)) {
        Ok(copy) => {
            warn!(
                reason, preserved = %copy.display(),
                "file could not be used; kept a copy of it rather than letting the next save overwrite it"
            );
            Preserved::Done
        }
        Err(err) => {
            warn!(reason, err = %err, "file could not be used and could not be preserved");
            Preserved::Failed
        }
    }
}

/// A `.bak.json` name for these contents, named after the file (`session.…`
/// or `session-history.…`) and keyed by a hash and the length of the bytes, so
/// the same contents always map to the same name.
fn aside_name(path: &Path, bytes: &[u8]) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut hasher);
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("session");
    format!("{stem}.{:016x}-{}.bak.json", hasher.finish(), bytes.len())
}

/// The name `n` of a `.bak.json` family (1 is the name itself).
fn aside_candidate(name: &str, n: u32) -> String {
    if n == 1 {
        name.to_string()
    } else {
        name.replace(".bak.json", &format!("-{n}.bak.json"))
    }
}

/// An existing, complete copy of exactly `bytes` under this name family.
/// Copies are published only after a sync, so a name that holds the full
/// contents is durable; an empty reservation or a `.pending` file never
/// matches. Empty contents are never reused (they cannot be told from a
/// reservation).
fn find_existing_copy(path: &Path, name: &str, bytes: &[u8]) -> Option<PathBuf> {
    if bytes.is_empty() {
        return None;
    }
    (1..=99).find_map(|n| {
        let candidate = path.with_file_name(aside_candidate(name, n));
        let meta = std::fs::symlink_metadata(&candidate).ok()?;
        if !meta.is_file() || meta.len() != bytes.len() as u64 {
            return None;
        }
        (std::fs::read(&candidate).ok()? == bytes).then_some(candidate)
    })
}

/// Claim a `.bak.json` name beside `path` with an exclusive create, so an
/// earlier preserved file is never replaced, whoever else is allocating. A
/// second-resolution stamp can repeat, and a repeat would let the second
/// failure destroy what the first preserved. Fails when every name is taken.
fn reserve_aside(path: &Path, name: &str) -> std::io::Result<(PathBuf, std::fs::File)> {
    for n in 1..=99u32 {
        let target = path.with_file_name(aside_candidate(name, n));
        match crate::platform::create_config_temporary(&target, true) {
            Ok(file) => return Ok((target, file)),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "no unused name is left for a preserved copy",
    ))
}

/// Write `bytes` to a `.bak.json` beside `path` (or reuse the complete copy
/// of the same contents already there), durably: written to a
/// temporary file, synced, published over the reserved name through the
/// platform's replacement (write-through on Windows), then the directory
/// synced. Any failure removes what was made and is an error, so a name that
/// exists holds a complete copy.
fn write_aside_copy(path: &Path, bytes: &[u8]) -> std::io::Result<PathBuf> {
    let name = aside_name(path, bytes);
    // The same contents are kept once, however many starts see them.
    if let Some(existing) = find_existing_copy(path, &name, bytes) {
        return Ok(existing);
    }
    let (target, reserved) = reserve_aside(path, &name)?;
    drop(reserved);
    let pending = target.with_extension("pending");
    match publish_aside_copy(&pending, &target, bytes) {
        Ok(()) => Ok(target),
        Err(err) => {
            let _ = std::fs::remove_file(&pending);
            let _ = std::fs::remove_file(&target);
            Err(err)
        }
    }
}

fn publish_aside_copy(pending: &Path, target: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut file = crate::platform::create_config_temporary(pending, true)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    crate::platform::replace_file(pending, target)?;
    crate::platform::sync_parent_directory(target.parent().unwrap_or_else(|| Path::new(".")))
}

/// Keep a durable, byte-exact copy of a file that stays in place. Returns the
/// copy's path, or None when the file is absent.
pub(super) fn keep_copy_of(path: &Path) -> std::io::Result<Option<PathBuf>> {
    match std::fs::read(path) {
        Ok(bytes) => write_aside_copy(path, &bytes).map(Some),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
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
    let json = serde_json::to_string_pretty(snapshot)?;
    write_synced_atomic(&target, json.as_bytes())
}

/// Replace `target` with `bytes` through a synced temp file and a renamed
/// swap, then sync the parent directory. Shared by every persisted JSON file
/// so none of them can be left empty by a power loss after the rename.
pub(super) fn write_synced_atomic(target: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp_path = target.with_extension("json.tmp");
    let mut temporary = std::fs::File::create(&tmp_path)?;
    // A rename can survive a hard crash before unflushed file contents reach disk.
    let result = temporary
        .write_all(bytes)
        .and_then(|()| temporary.sync_all());
    drop(temporary);
    if let Err(err) = result.and_then(|()| crate::platform::replace_file(&tmp_path, target)) {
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

/// The saved session, for tests and callers that need nothing else.
#[cfg_attr(not(test), allow(dead_code))] // startup uses load_saved
pub fn load() -> Option<SessionSnapshot> {
    load_from_path(&session_path()).snapshot
}

impl LoadedSession {
    /// The writer must copy the file at the session path before its first
    /// save or clear: no layout loaded, or the copy made at load failed.
    /// The writer then refuses to touch the file until the copy exists.
    pub(crate) fn protect_session(&self) -> bool {
        self.snapshot.is_none() || self.session == Preserved::Failed
    }
}

/// Guards for a handoff replacement, which restores nothing from disk:
/// whether the writer must protect the session file, and the history status,
/// both classified against the layout the handoff brought.
#[cfg(unix)]
pub(crate) fn classify_for_handoff(
    layout: &SessionSnapshot,
    history_enabled: bool,
) -> (bool, Preserved) {
    classify_for_handoff_at(
        &session_path(),
        &session_history_path(),
        layout,
        history_enabled,
    )
}

#[cfg(unix)]
pub(super) fn classify_for_handoff_at(
    session: &Path,
    history: &Path,
    layout: &SessionSnapshot,
    history_enabled: bool,
) -> (bool, Preserved) {
    let loaded = load_from_path(session);
    let history = classify_history(history, history_enabled, Some(layout));
    (loaded.protect_session(), history.preserved)
}

/// Load the saved session and the pane history.
///
/// The history file is classified whatever the setting and whatever loaded: it
/// is used only when it parses and its fingerprint matches the layout that was
/// restored. Any other existing file (unreadable, newer build, torn, from a
/// different layout, history switched off, no layout restored) gets a durable
/// copy before anything can replace it, or the status is `Failed` and the
/// writer leaves it alone.
pub(crate) fn load_saved(history_enabled: bool) -> (LoadedSession, LoadedHistory) {
    load_saved_from(&session_path(), &session_history_path(), history_enabled)
}

pub(super) fn load_saved_from(
    session: &Path,
    history: &Path,
    history_enabled: bool,
) -> (LoadedSession, LoadedHistory) {
    let loaded = load_from_path(session);
    let loaded_history = classify_history(history, history_enabled, loaded.snapshot.as_ref());
    (loaded, loaded_history)
}

fn unloaded(notice: Option<String>, session: Preserved) -> LoadedSession {
    LoadedSession {
        snapshot: None,
        notice,
        session,
    }
}

pub(super) fn load_from_path(path: &Path) -> LoadedSession {
    let content = match std::fs::read_to_string(path) {
        Ok(content) => content,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            tracing::info!(
                event = "persist.restore", subsystem = "persist", outcome = "missing",
                path = %path.display(), "session file is missing"
            );
            return unloaded(None, Preserved::NotNeeded);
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
            return unloaded(
                Some(format!(
                    "Could not read the saved session ({err}); it was left untouched at {}",
                    path.display()
                )),
                Preserved::Failed,
            );
        }
    };
    match parse_snapshot_partial(&content) {
        Ok((snapshot, rejected)) => {
            if rejected.is_empty() {
                return LoadedSession {
                    snapshot: Some(snapshot),
                    notice: None,
                    session: Preserved::NotNeeded,
                };
            }
            let first = rejected.first().map(|r| r.error.as_str()).unwrap_or("");
            warn!(
                event = "persist.restore", subsystem = "persist", outcome = "partial",
                path = %path.display(), skipped = rejected.len(),
                skipped_indices = ?rejected.iter().map(|r| r.index).collect::<Vec<_>>(),
                first_error = first,
                "some workspaces in the session file could not be read, skipping them"
            );
            let kept = write_aside_copy(path, content.as_bytes());
            let (notice, session) = match kept {
                Ok(kept) => (
                    format!(
                        "{} saved workspace(s) could not be restored and were skipped; the original session is kept at {}",
                        rejected.len(),
                        kept.display()
                    ),
                    Preserved::Done,
                ),
                Err(err) => {
                    warn!(err = %err, "could not keep a copy of a partly unreadable session file");
                    (
                        format!(
                            "{} saved workspace(s) could not be restored and were skipped; saving is paused until a copy of the original can be kept",
                            rejected.len()
                        ),
                        Preserved::Failed,
                    )
                }
            };
            LoadedSession {
                snapshot: Some(snapshot),
                notice: Some(notice),
                session,
            }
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
                    let session = preserve_unusable_session(path, "newer snapshot version");
                    return unloaded(None, session);
                }
            }
            warn!(
                event = "persist.restore", subsystem = "persist", outcome = "parse_error",
                path = %path.display(), err = %err, "failed to parse session file, ignoring"
            );
            let session = preserve_unusable_session(path, "unparseable");
            unloaded(None, session)
        }
    }
}

/// Classify the history file at `path` against the layout that was restored
/// (`None` when none was). Returns the history only when `enabled` and the
/// file is matched.
pub(super) fn classify_history(
    path: &Path,
    enabled: bool,
    restored: Option<&SessionSnapshot>,
) -> LoadedHistory {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return LoadedHistory::none(),
        Err(err) => {
            // A read error says nothing about the content and nothing can be
            // copied: the writer must not replace or delete it. A restart
            // classifies it again from disk.
            warn!(err = %err, "failed to read session history file, leaving it in place");
            return LoadedHistory {
                history: None,
                preserved: Preserved::Failed,
            };
        }
    };
    let parsed = std::str::from_utf8(&bytes)
        .map_err(|err| err.to_string())
        .and_then(parse_history_snapshot);
    let history = match parsed {
        Ok(history) => Some(history),
        Err(err) => {
            let newer = std::str::from_utf8(&bytes)
                .ok()
                .and_then(snapshot_file_version)
                .is_some_and(|version| version > SNAPSHOT_VERSION);
            if newer {
                warn!(
                    supported = SNAPSHOT_VERSION,
                    "session history file is from a newer herdr version, ignoring"
                );
            } else {
                warn!(err = %err, "failed to parse session history file, ignoring");
            }
            None
        }
    };
    let matched = history.as_ref().is_some_and(|history| {
        history.layout_fingerprint.is_some()
            && history.layout_fingerprint == restored.and_then(layout_fingerprint)
    });
    let preserved = if enabled && matched {
        Preserved::NotNeeded
    } else {
        match write_aside_copy(path, &bytes) {
            Ok(copy) => {
                warn!(
                    preserved = %copy.display(),
                    "kept a copy of the pane history that is not in use"
                );
                Preserved::Done
            }
            Err(err) => {
                warn!(err = %err, "could not keep a copy of the pane history");
                Preserved::Failed
            }
        }
    };
    LoadedHistory {
        history: if enabled && matched { history } else { None },
        preserved,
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

        let loaded = load_from_path(&path);
        let (snapshot, notice) = (loaded.snapshot, loaded.notice);
        assert_eq!(loaded.session, Preserved::Done);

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

        let loaded = load_from_path(&path);

        assert!(loaded.snapshot.is_some());
        assert!(loaded.notice.is_none());
        assert_eq!(loaded.session, Preserved::NotNeeded);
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

        let loaded = load_from_path(&path);

        assert!(loaded.snapshot.is_none());
        assert!(loaded.notice.is_some(), "the user is told it was not read");
        assert!(loaded.protect_session(), "the writer copies it first");
        assert!(path.is_dir(), "still at its path");
        assert!(backups_in(path.parent().expect("parent"), "session.").is_empty());
    }

    /// Fork issue 417 C. History from a newer build or a damaged file is
    /// copied aside before the next save can rewrite it. Fails without the
    /// copy in `classify_history` for a history that did not parse.
    #[test]
    fn unusable_history_is_preserved_not_left_for_the_next_save() {
        for (name, body) in [
            ("history-newer", r#"{"version":999,"workspaces":[]}"#),
            ("history-torn", "{ torn"),
        ] {
            let (session, history) = temp_session_paths(name);
            std::fs::create_dir_all(session.parent().expect("parent")).expect("dir");
            std::fs::write(&history, body).expect("write");

            let loaded = classify_history(&history, true, None);
            assert!(loaded.history.is_none());
            assert_eq!(loaded.preserved, Preserved::Done, "{name}");

            assert_eq!(std::fs::read_to_string(&history).expect("kept"), body);
            let kept = backups_in(history.parent().expect("parent"), "session-history.");
            assert_eq!(kept.len(), 1, "{name}: {kept:?}");
            assert_eq!(std::fs::read_to_string(&kept[0]).expect("read"), body);
        }
    }

    /// A history file that cannot be read is left in place and reported
    /// `Failed` (as B).
    #[test]
    fn a_history_read_error_leaves_the_file_in_place() {
        let (session, history) = temp_session_paths("history-read-error");
        std::fs::create_dir_all(&history).expect("directory at the history path");

        let loaded = classify_history(&history, true, None);

        assert!(loaded.history.is_none());
        assert!(history.is_dir());
        assert_eq!(loaded.preserved, Preserved::Failed);
        assert!(backups_in(session.parent().expect("parent"), "session-history.").is_empty());
    }

    /// An unusable session file is the last copy of someone's panes, working
    /// directories and todos. A byte-exact copy is made before anything can
    /// replace it, and the original stays until then.
    #[test]
    fn an_unusable_session_file_is_preserved_with_its_contents() {
        let path = temp_session_path("preserve");
        std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
        std::fs::write(&path, b"{ torn json").expect("write");

        preserve_unusable_session(&path, "unparseable");

        assert!(
            path.exists(),
            "the original stays until the copy is durable"
        );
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

    const PARTLY_BAD: &str = r#"{"version":3,"workspaces":[
        {"custom_name":"first","identity_cwd":"/tmp","tabs":[]},
        {"custom_name":"BROKEN-MARKER","identity_cwd":"/tmp","tabs":"not a list"}
    ]}"#;

    /// Fork issue 417 P1b. History that is not valid UTF-8 is copied aside
    /// like any other unusable history. Fails without reading bytes in
    /// `classify_history` (`read_to_string` took the read-error path and left
    /// it for the next save).
    #[test]
    fn history_that_is_not_utf8_is_preserved() {
        let (session, history) = temp_session_paths("history-not-utf8");
        std::fs::create_dir_all(session.parent().expect("parent")).expect("dir");
        std::fs::write(&history, b"\xff\xfe not text").expect("write");

        let loaded = classify_history(&history, true, None);

        assert!(loaded.history.is_none());
        assert_eq!(loaded.preserved, Preserved::Done);
        assert!(history.exists());
        let kept = backups_in(history.parent().expect("parent"), "session-history.");
        assert_eq!(std::fs::read(&kept[0]).expect("read"), b"\xff\xfe not text");
    }

    /// Fork issue 417 P1c. A downgrade: session and history both from a newer
    /// build. Both are copied aside, the history too although no layout
    /// loaded. Fails without `load_saved_from` classifying history
    /// independently of the session (the history was never looked at).
    #[test]
    fn newer_build_session_and_history_are_both_preserved() {
        let (session, history) = temp_session_paths("both-newer");
        std::fs::create_dir_all(session.parent().expect("parent")).expect("dir");
        std::fs::write(&session, r#"{"version":999,"workspaces":[]}"#).expect("write");
        std::fs::write(&history, r#"{"version":999,"workspaces":[]}"#).expect("write");

        let (loaded, loaded_history) = load_saved_from(&session, &history, true);

        assert!(loaded.snapshot.is_none());
        assert_eq!(loaded.session, Preserved::Done);
        assert_eq!(loaded_history.preserved, Preserved::Done);
        assert!(session.exists() && history.exists());
        let dir = session.parent().expect("parent");
        assert_eq!(backups_in(dir, "session.").len(), 1);
        assert_eq!(backups_in(dir, "session-history.").len(), 1);
    }

    /// Fork issue 417 P1d. With a workspace skipped, the saved history no
    /// longer matches the restored layout; the original is kept aside before
    /// any save can replace it. Fails without the fingerprint match in
    /// `classify_history` (a readable history was never copied).
    #[test]
    fn partial_restore_keeps_the_original_history_aside() {
        let (session, history) = temp_session_paths("partial-history");
        std::fs::create_dir_all(session.parent().expect("parent")).expect("dir");
        std::fs::write(&session, PARTLY_BAD).expect("write");
        let body = serde_json::to_string(&history_snapshot("scrollback-marker")).expect("json");
        std::fs::write(&history, &body).expect("write");

        let (loaded, loaded_history) = load_saved_from(&session, &history, true);

        assert!(loaded.snapshot.is_some());
        assert_eq!(loaded_history.preserved, Preserved::Done);
        let kept = backups_in(session.parent().expect("parent"), "session-history.");
        assert_eq!(kept.len(), 1, "{kept:?}");
        assert_eq!(std::fs::read_to_string(&kept[0]).expect("read"), body);
        assert_eq!(std::fs::read_to_string(&history).expect("kept"), body);
    }

    fn matched_history(snapshot: &SessionSnapshot) -> String {
        let mut history = history_snapshot("matched-marker");
        history.layout_fingerprint = layout_fingerprint(snapshot);
        serde_json::to_string(&history).expect("json")
    }

    /// Fork issue 417 round 3. A history that matches the restored layout and
    /// is in use needs no copy; with history switched off, or with no layout
    /// restored, the same file is copied aside. Fails without `enabled` and
    /// `restored` in the `classify_history` match (a valid history was
    /// treated as safe whenever it parsed).
    #[test]
    fn only_a_matched_history_in_use_goes_uncopied() {
        let snapshot = empty_snapshot();
        for (name, enabled, layout, copied) in [
            ("in-use", true, Some(&snapshot), false),
            ("disabled", false, Some(&snapshot), true),
            ("no-layout", true, None, true),
        ] {
            let (session, history) = temp_session_paths(&format!("matched-{name}"));
            std::fs::create_dir_all(session.parent().expect("parent")).expect("dir");
            let body = matched_history(&snapshot);
            std::fs::write(&history, &body).expect("write");

            let loaded = classify_history(&history, enabled, layout);

            let kept = backups_in(session.parent().expect("parent"), "session-history.");
            assert_eq!(kept.len(), usize::from(copied), "{name}: {kept:?}");
            assert_eq!(
                loaded.preserved,
                if copied {
                    Preserved::Done
                } else {
                    Preserved::NotNeeded
                },
                "{name}"
            );
            assert_eq!(loaded.history.is_some(), enabled && !copied, "{name}");
            assert_eq!(std::fs::read_to_string(&history).expect("kept"), body);
        }
    }

    /// Fork issue 417 round 3. Whole session unparseable, valid history: the
    /// history is copied aside because no layout restores it. Fails without
    /// `classify_history` taking the restored layout (the old
    /// `keep_history=false` left it for the next save).
    #[test]
    fn an_unparseable_session_still_keeps_its_valid_history() {
        let (session, history) = temp_session_paths("torn-session-valid-history");
        std::fs::create_dir_all(session.parent().expect("parent")).expect("dir");
        std::fs::write(&session, "{ torn").expect("write");
        let body = matched_history(&empty_snapshot());
        std::fs::write(&history, &body).expect("write");

        let (loaded, loaded_history) = load_saved_from(&session, &history, true);

        assert!(loaded.snapshot.is_none());
        assert_eq!(loaded_history.preserved, Preserved::Done);
        let kept = backups_in(session.parent().expect("parent"), "session-history.");
        assert_eq!(kept.len(), 1, "{kept:?}");
        assert_eq!(std::fs::read_to_string(&kept[0]).expect("read"), body);
    }

    /// Fork issue 417 round 3 P2 (allocation). Copy failures are `Failed`, never `Done`,
    /// and leave neither a partial copy nor the reservation behind. A
    /// read-only directory makes the publish fail; skipped where permissions
    /// do not bind (root).
    #[cfg(unix)]
    #[test]
    fn a_failed_allocation_is_failed_and_leaves_no_partial_copy() {
        use std::os::unix::fs::PermissionsExt;
        let (session, history) = temp_session_paths("publish-fails");
        let dir = session.parent().expect("parent").to_path_buf();
        std::fs::create_dir_all(&dir).expect("dir");
        std::fs::write(&history, b"{ torn").expect("write");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).expect("chmod");
        if std::fs::write(dir.join("probe"), b"x").is_ok() {
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).expect("chmod");
            return;
        }

        let loaded = classify_history(&history, true, None);
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).expect("chmod");

        assert_eq!(loaded.preserved, Preserved::Failed);
        assert_eq!(std::fs::read(&history).expect("kept"), b"{ torn");
        assert!(backups_in(&dir, "session-history.").is_empty());
        let names: Vec<_> = std::fs::read_dir(&dir)
            .expect("dir")
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .collect();
        assert!(names.iter().all(|n| !n.ends_with(".pending")), "{names:?}");
    }

    /// Fork issue 417 round 4 P3. A failure after the name is reserved (the
    /// temporary path is taken by a directory) is `Failed`, and leaves
    /// neither the reservation nor a pending file. Fails without the cleanup
    /// in `write_aside_copy`.
    #[test]
    fn a_failure_after_reservation_is_failed_and_cleans_up() {
        let (session, history) = temp_session_paths("publish-fails-late");
        let dir = session.parent().expect("parent").to_path_buf();
        std::fs::create_dir_all(&dir).expect("dir");
        std::fs::write(&history, b"{ torn").expect("write");
        let target = history.with_file_name(aside_name(&history, b"{ torn"));
        let pending = target.with_extension("pending");
        std::fs::create_dir(&pending).expect("block the temporary path");

        let loaded = classify_history(&history, true, None);

        assert_eq!(loaded.preserved, Preserved::Failed);
        assert_eq!(std::fs::read(&history).expect("kept"), b"{ torn");
        assert!(backups_in(&dir, "session-history.").is_empty());
        assert!(pending.is_dir(), "only the blocker is left");
    }

    /// Fork issue 417 round 4 P2b. The same contents are kept once, however
    /// many starts see them; an empty reservation is not a copy. Fails
    /// without `find_existing_copy` (each start wrote another copy) and
    /// without the content check (the empty reservation was taken as one).
    #[test]
    fn identical_contents_are_kept_once() {
        let (session, history) = temp_session_paths("dedupe");
        let dir = session.parent().expect("parent").to_path_buf();
        std::fs::create_dir_all(&dir).expect("dir");
        std::fs::write(&history, b"{ torn").expect("write");
        let name = aside_name(&history, b"{ torn");
        std::fs::write(dir.join(&name), b"").expect("an empty reservation");

        for _ in 0..3 {
            let loaded = classify_history(&history, true, None);
            assert_eq!(loaded.preserved, Preserved::Done);
        }

        let mut kept = backups_in(&dir, "session-history.");
        kept.sort();
        assert_eq!(kept.len(), 2, "{kept:?}");
        assert_eq!(std::fs::read(dir.join(&name)).expect("empty"), b"");
        let copy = kept.iter().find(|p| **p != dir.join(&name)).expect("copy");
        assert_eq!(std::fs::read(copy).expect("copy"), b"{ torn");
    }

    /// Fork issue 417 P2b. The allocator never hands out an occupied name:
    /// it moves to the next suffix, and fails when every name is taken
    /// instead of returning the last one. Fails without the exclusive create
    /// in `reserve_aside`.
    #[test]
    fn the_allocator_never_overwrites_an_existing_copy() {
        let path = temp_session_path("allocator");
        let dir = path.parent().expect("parent").to_path_buf();
        std::fs::create_dir_all(&dir).expect("dir");
        let name = "session.20260101-000000Z.bak.json";
        std::fs::write(dir.join(name), b"first").expect("write");

        let (second, _) = reserve_aside(&path, name).expect("next name");
        assert_eq!(
            second.file_name().and_then(|n| n.to_str()),
            Some("session.20260101-000000Z-2.bak.json")
        );

        for n in 3..=99 {
            std::fs::write(
                dir.join(name.replace(".bak.json", &format!("-{n}.bak.json"))),
                format!("copy {n}"),
            )
            .expect("write");
        }
        assert!(reserve_aside(&path, name).is_err(), "exhausted is an error");
        assert_eq!(std::fs::read(dir.join(name)).expect("read"), b"first");
        assert_eq!(
            std::fs::read(dir.join(name.replace(".bak.json", "-99.bak.json"))).expect("read"),
            b"copy 99"
        );
    }

    fn temp_session_path(name: &str) -> PathBuf {
        let unique = format!(
            "session-{name}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        // Below the folder that goes when the test process ends.
        crate::config::unit_test_host_dir(&unique).join("session.json")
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
