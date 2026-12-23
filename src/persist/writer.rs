use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use super::io::Preserved;
use super::{SessionHistorySnapshot, SessionSnapshot};

/// Shared by autosave, pane-exit checkpoints, and shutdown.
pub(crate) struct SessionWriter {
    path: PathBuf,
    protect_unloaded: bool,
    /// Whether the history file found at startup is safe from replacement.
    /// `Failed` keeps the writer's hands off it until a copy can be made.
    history: Preserved,
}

impl SessionWriter {
    pub(crate) fn new(protect_unloaded: bool, history: Preserved) -> Self {
        Self {
            path: super::io::session_path(),
            protect_unloaded,
            history,
        }
    }

    /// Replace the guards decided at construction. A handoff replacement
    /// restores nothing from disk, so it classifies the saved files once its
    /// layout has arrived, before any save.
    #[cfg(unix)]
    pub(crate) fn set_preservation(&mut self, protect_unloaded: bool, history: Preserved) {
        self.protect_unloaded = protect_unloaded;
        self.history = history;
    }

    /// Whether the history file may be replaced or deleted now. While its
    /// original is not preserved, retry keeping a copy; if that still fails,
    /// leave the file alone.
    fn history_writable(&mut self, history_path: &Path) -> bool {
        if self.history == Preserved::Failed {
            match super::io::keep_copy_of(history_path) {
                Ok(_) => self.history = Preserved::Done,
                Err(err) => {
                    crate::logging::session_save_failed(
                        history_path,
                        &format!("the saved history could not be preserved first: {err}"),
                    );
                    return false;
                }
            }
        }
        true
    }

    /// Delete the history file because history was switched off. Goes through
    /// the same guard as every other replacement: while the original is not
    /// preserved it stays.
    pub(crate) fn clear_history(&mut self) {
        let history_path = self.path.with_file_name("session-history.json");
        if self.history_writable(&history_path) {
            if let Err(err) = super::io::clear_path(&history_path) {
                crate::logging::session_clear_failed(&history_path, &err.to_string());
            }
        }
    }

    fn preserve_unloaded(&mut self) -> io::Result<()> {
        if self.protect_unloaded && preserve_existing(&self.path)? {
            self.protect_unloaded = false;
        }
        Ok(())
    }

    fn preserve_snapshot_history(&self) {
        if let Err(err) = preserve_snapshot_history(&self.path) {
            tracing::warn!(
                event = "persist.snapshot", outcome = "error", path = %self.path.display(),
                err = %err, "failed to preserve session snapshot"
            );
        }
    }

    pub(crate) fn save(
        &mut self,
        snapshot: &SessionSnapshot,
        history: Option<&SessionHistorySnapshot>,
    ) {
        let result = self.preserve_unloaded().and_then(|()| {
            self.preserve_snapshot_history();
            super::io::save_to_path(&self.path, snapshot)
        });
        if let Err(err) = result {
            crate::logging::session_save_failed(&self.path, &err.to_string());
            return;
        }
        // Optional history failure must not reclassify our committed layout as unloaded.
        self.protect_unloaded = false;
        self.preserve_snapshot_history();
        let history_path = self.path.with_file_name("session-history.json");
        if self.history_writable(&history_path) {
            if let Err(err) = super::io::save_history_to_path(&history_path, history) {
                crate::logging::session_save_failed(&history_path, &err.to_string());
            }
        }
        crate::logging::session_saved(&self.path, snapshot.workspaces.len());
    }

    pub(crate) fn clear(&mut self) {
        let result = self.preserve_unloaded().and_then(|()| {
            self.preserve_snapshot_history();
            super::io::clear_path(&self.path)
        });
        if let Err(err) = result {
            crate::logging::session_clear_failed(&self.path, &err.to_string());
            return;
        }
        let history_path = self.path.with_file_name("session-history.json");
        if self.history_writable(&history_path) {
            if let Err(err) = super::io::clear_path(&history_path) {
                crate::logging::session_clear_failed(&history_path, &err.to_string());
            }
        }
        crate::logging::session_cleared(&self.path);
    }
}

const SNAPSHOT_INTERVAL: std::time::Duration = std::time::Duration::from_secs(15 * 60);
const SNAPSHOT_LIMIT: usize = 48;

fn preserve_snapshot_history(path: &Path) -> io::Result<()> {
    let directory = path.with_file_name("session-snapshots");
    let existing = match recovery_files(&directory) {
        Ok(files) => files,
        Err(err) if err.kind() == io::ErrorKind::NotFound => Vec::new(),
        Err(err) => return Err(err),
    };
    if let Some((_, latest)) = existing.last() {
        let modified = std::fs::metadata(latest)?.modified()?;
        if SystemTime::now()
            .duration_since(modified)
            .is_ok_and(|age| age < SNAPSHOT_INTERVAL)
        {
            return Ok(());
        }
    }
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(err),
    };
    let Ok(snapshot) = serde_json::from_slice::<SessionSnapshot>(&bytes) else {
        return Ok(());
    };
    if snapshot.version > super::snapshot::SNAPSHOT_VERSION || snapshot.workspaces.is_empty() {
        return Ok(());
    }
    if let Some((_, latest)) = existing.last() {
        let previous_bytes = std::fs::read(latest)?;
        if let Ok(previous) = serde_json::from_slice::<SessionSnapshot>(&previous_bytes) {
            if super::snapshot::structure_fingerprint(&snapshot).is_some_and(|fingerprint| {
                super::snapshot::structure_fingerprint(&previous).as_ref() == Some(&fingerprint)
            }) {
                return Ok(());
            }
        }
    }
    preserve_existing_in(path, "session-snapshots", SNAPSHOT_LIMIT)?;
    Ok(())
}

fn preserve_existing(path: &Path) -> io::Result<bool> {
    preserve_existing_in(path, "session-backups", 3)
}

fn preserve_existing_in(path: &Path, directory_name: &str, keep: usize) -> io::Result<bool> {
    let mut source = match File::open(path) {
        Ok(file) => file,
        // Recheck on the next mutation until a fresh session is actually saved.
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(err) => return Err(err),
    };
    if !source.metadata()?.is_file() {
        return Err(io::Error::other("session path is not a regular file"));
    }
    let directory = path.with_file_name(directory_name);
    std::fs::create_dir_all(&directory)?;
    let older = recovery_files(&directory)?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    // Keep creation order even when the wall clock moves backwards.
    let timestamp = match older.last() {
        Some((previous, _)) => now.max(
            previous
                .checked_add(1)
                .ok_or_else(|| io::Error::other("session recovery sequence exhausted"))?,
        ),
        None => now,
    };
    for sequence in 0..128 {
        let backup = directory.join(format!(
            "session-{timestamp:039}-{}-{sequence}.json",
            std::process::id()
        ));
        // A name taken after an earlier try read the source to its end;
        // every try copies the whole file again.
        io::Seek::seek(&mut source, io::SeekFrom::Start(0))?;
        match copy_recovery(&mut source, &backup) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(err),
        }
        tracing::info!(
            event = "persist.backup",
            subsystem = "persist",
            outcome = "ok",
            path = %path.display(),
            backup_path = %backup.display(),
            "preserved session recovery copy"
        );
        if let Err(err) = prune_backups(&older, keep) {
            if directory_name == "session-snapshots" {
                std::fs::remove_file(&backup)?;
                return Err(err);
            }
            tracing::warn!(
                event = "persist.backup", subsystem = "persist", outcome = "prune_error",
                path = %directory.display(), err = %err, "failed to prune session recovery copies"
            );
        }
        return Ok(true);
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "could not allocate session recovery copy",
    ))
}

fn copy_recovery(source: &mut impl io::Read, backup: &Path) -> io::Result<()> {
    let directory = backup.parent().unwrap_or_else(|| Path::new("."));
    let pending = backup.with_extension("pending");
    let mut output = crate::platform::create_config_temporary(&pending, true)?;
    let mut published = false;
    let result = (|| {
        match std::fs::symlink_metadata(backup) {
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(err),
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "recovery copy already exists",
                ))
            }
        }
        io::copy(source, &mut output)?;
        output.sync_all()?;
        drop(output);
        // publish_file never replaces a name that exists: a copy that
        // appeared since the check above is kept and this try fails with
        // AlreadyExists. On Windows it writes the move through to disk.
        crate::platform::publish_file(&pending, backup)?;
        published = true;
        crate::platform::sync_parent_directory(directory)?;
        crate::platform::sync_parent_directory(directory.parent().unwrap_or_else(|| Path::new(".")))
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(pending);
        if published {
            let _ = std::fs::remove_file(backup);
        }
    }
    result
}

fn recovery_files(directory: &Path) -> io::Result<Vec<(u128, PathBuf)>> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(directory)? {
        let entry = entry?;
        if entry.file_type()?.is_file() {
            if let Some(timestamp) = entry.file_name().to_str().and_then(recovery_timestamp) {
                files.push((timestamp, entry.path()));
            }
        }
    }
    files.sort();
    Ok(files)
}

fn prune_backups(older: &[(u128, PathBuf)], keep: usize) -> io::Result<()> {
    // The new copy is durable before any of the previous copies are removed.
    let mut remaining = older.len().saturating_sub(keep.saturating_sub(1));
    let mut failure = None;
    for (_, path) in older {
        if remaining == 0 {
            return Ok(());
        }
        match std::fs::remove_file(path) {
            Ok(()) => remaining -= 1,
            Err(err) => failure = Some(err),
        }
    }
    if remaining > 0 {
        if let Some(err) = failure {
            return Err(err);
        }
    }
    Ok(())
}

fn recovery_timestamp(name: &str) -> Option<u128> {
    let fields = name.strip_prefix("session-")?.strip_suffix(".json")?;
    let fields: Vec<_> = fields.split('-').collect();
    if fields.len() == 3
        && fields[0].len() == 39
        && fields
            .iter()
            .all(|field| !field.is_empty() && field.bytes().all(|byte| byte.is_ascii_digit()))
    {
        fields[0].parse().ok()
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn writer(protect_unloaded: bool) -> SessionWriter {
        let directory = std::env::temp_dir().join(format!(
            "herdr-session-recovery-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&directory).unwrap();
        SessionWriter {
            path: directory.join("session.json"),
            protect_unloaded,
            history: Preserved::NotNeeded,
        }
    }

    fn snapshot() -> SessionSnapshot {
        serde_json::from_str(include_str!(
            "../../tests/fixtures/session/current-herdr-session.json"
        ))
        .unwrap()
    }

    fn backups(writer: &SessionWriter) -> Vec<Vec<u8>> {
        let directory = writer.path.with_file_name("session-backups");
        if !directory.exists() {
            return Vec::new();
        }
        let mut entries: Vec<_> = std::fs::read_dir(directory)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        entries.sort();
        entries
            .into_iter()
            .map(|path| std::fs::read(path).unwrap())
            .collect()
    }

    fn snapshots(writer: &SessionWriter) -> Vec<(u128, PathBuf)> {
        recovery_files(&writer.path.with_file_name("session-snapshots")).unwrap()
    }

    #[test]
    fn snapshot_survives_exit_bursts_clears_and_writer_restarts() {
        let mut writer = writer(false);
        let original = snapshot();
        writer.save(&original, None);
        let files = snapshots(&writer);
        assert_eq!(files.len(), 1);
        let saved = std::fs::read(&files[0].1).unwrap();
        for i in 0..100 {
            let mut shrinking = snapshot();
            shrinking.workspaces[0].custom_name = Some(format!("remaining pane {i}"));
            writer.save(&shrinking, None);
            writer = SessionWriter {
                path: writer.path.clone(),
                protect_unloaded: false,
                history: Preserved::NotNeeded,
            };
        }
        writer.clear();
        assert!(
            !writer.path.exists(),
            "intentional clear must still persist"
        );
        assert_eq!(snapshots(&writer), files);
        assert_eq!(std::fs::read(&files[0].1).unwrap(), saved);
        assert!(backups(&writer).is_empty());
        std::fs::remove_dir_all(writer.path.parent().unwrap()).unwrap();
    }

    #[test]
    fn snapshot_history_is_bounded_and_does_not_rotate_identical_layouts() {
        let mut writer = writer(false);
        let directory = writer.path.with_file_name("session-snapshots");
        std::fs::create_dir(&directory).unwrap();
        let manual = directory.join("my-layout.json");
        std::fs::write(&manual, b"manual").unwrap();
        for i in 0..SNAPSHOT_LIMIT {
            std::fs::write(
                directory.join(format!("session-{i:039}-1-0.json")),
                b"old snapshot",
            )
            .unwrap();
        }
        for (_, path) in snapshots(&writer) {
            File::options()
                .write(true)
                .open(path)
                .unwrap()
                .set_times(std::fs::FileTimes::new().set_modified(UNIX_EPOCH))
                .unwrap();
        }
        writer.save(&snapshot(), None);
        assert_eq!(snapshots(&writer).len(), SNAPSHOT_LIMIT);
        assert!(!directory
            .join(format!("session-{:039}-1-0.json", 0))
            .exists());
        assert!(manual.exists());

        for (_, path) in snapshots(&writer) {
            std::fs::remove_file(path).unwrap();
        }
        let old = directory.join(format!("session-{:039}-1-0.json", 1));
        let saved = std::fs::read(&writer.path).unwrap();
        let reordered: serde_json::Value = serde_json::from_slice(&saved).unwrap();
        let equivalent = serde_json::to_vec(&reordered).unwrap();
        assert_ne!(saved, equivalent);
        std::fs::write(&old, equivalent).unwrap();
        File::options()
            .write(true)
            .open(&old)
            .unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(UNIX_EPOCH))
            .unwrap();
        writer.save(&snapshot(), None);
        assert_eq!(snapshots(&writer), vec![(1, old)]);
        std::fs::remove_dir_all(writer.path.parent().unwrap()).unwrap();
    }

    #[test]
    fn snapshot_ring_ignores_activity_but_takes_layout_changes() {
        let mut writer = writer(false);
        writer.save(&snapshot(), None);
        assert_eq!(snapshots(&writer).len(), 1);
        let age = |writer: &SessionWriter| {
            for (_, path) in snapshots(writer) {
                File::options()
                    .write(true)
                    .open(path)
                    .unwrap()
                    .set_times(std::fs::FileTimes::new().set_modified(UNIX_EPOCH))
                    .unwrap();
            }
        };

        age(&writer);
        let mut typed = snapshot();
        for pane in typed.workspaces[0].tabs[0].panes.values_mut() {
            pane.last_input_at_ms = Some(pane.last_input_at_ms.unwrap_or(0) + 1);
            pane.cwd = PathBuf::from("/typed/elsewhere");
        }
        writer.save(&typed, None);
        assert_eq!(snapshots(&writer).len(), 1);

        age(&writer);
        let mut changed = snapshot();
        changed.workspaces[0].tabs[0].custom_name = Some("a different tab".into());
        writer.save(&changed, None);
        assert_eq!(snapshots(&writer).len(), 2);
        std::fs::remove_dir_all(writer.path.parent().unwrap()).unwrap();
    }

    #[test]
    fn snapshot_cadence_recovers_after_clock_rollback_and_restart() {
        let mut writer = writer(false);
        writer.save(&snapshot(), None);
        let file = snapshots(&writer).pop().unwrap().1;
        File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_times(
                std::fs::FileTimes::new()
                    .set_modified(SystemTime::now() + std::time::Duration::from_secs(86400)),
            )
            .unwrap();
        let mut changed = snapshot();
        changed.workspaces[0].custom_name = Some("after clock rollback".into());
        writer.save(&changed, None);
        assert_eq!(snapshots(&writer).len(), 2);
        writer = SessionWriter {
            path: writer.path.clone(),
            protect_unloaded: false,
            history: Preserved::NotNeeded,
        };
        changed.workspaces[0].custom_name = Some("after restart".into());
        writer.save(&changed, None);
        assert_eq!(
            snapshots(&writer).len(),
            2,
            "new mtime restores cadence across restart"
        );
        std::fs::remove_dir_all(writer.path.parent().unwrap()).unwrap();
    }

    #[test]
    fn pruning_continues_past_an_undeletable_entry() {
        let writer = writer(false);
        let locked = writer.path.with_file_name("undeletable");
        std::fs::create_dir(&locked).unwrap();
        let removable = writer.path.with_file_name("removable");
        std::fs::write(&removable, b"old").unwrap();
        assert!(prune_backups(&[(1, locked.clone()), (2, removable.clone())], 2).is_ok());
        assert!(locked.exists());
        assert!(!removable.exists());
        assert!(prune_backups(&[(1, locked)], 1).is_err());
        std::fs::remove_dir_all(writer.path.parent().unwrap()).unwrap();
    }

    #[test]
    fn snapshot_failure_does_not_block_primary_save_and_clear() {
        let mut writer = writer(false);
        std::fs::write(writer.path.with_file_name("session-snapshots"), b"blocked").unwrap();
        writer.save(&snapshot(), None);
        assert!(writer.path.exists());
        writer.clear();
        assert!(!writer.path.exists());
        std::fs::remove_dir_all(writer.path.parent().unwrap()).unwrap();
    }

    #[test]
    fn healthy_and_fresh_sessions_save_and_clear_without_backups() {
        for protect_unloaded in [false, true] {
            let mut writer = writer(protect_unloaded);
            if !protect_unloaded {
                super::super::io::save_to_path(&writer.path, &snapshot()).unwrap();
            }
            writer.save(&snapshot(), None);
            assert!(!writer.protect_unloaded);
            assert!(writer.path.exists());
            writer.save(&snapshot(), None);
            writer.clear();
            assert!(!writer.path.exists());
            assert!(backups(&writer).is_empty());
            std::fs::remove_dir_all(writer.path.parent().unwrap()).unwrap();
        }
    }

    #[test]
    fn failed_recovery_blocks_mutations_then_retries_preserving_exact_bytes_once() {
        let original = b"invalid utf8 \xff";
        let mut writer = writer(true);
        std::fs::write(&writer.path, original).unwrap();
        let history_path = writer.path.with_file_name("session-history.json");
        std::fs::write(&history_path, b"history").unwrap();
        let directory = writer.path.with_file_name("session-backups");
        std::fs::write(&directory, b"blocks recovery").unwrap();
        writer.save(&snapshot(), None);
        writer.clear();
        assert!(writer.protect_unloaded);
        assert_eq!(std::fs::read(&writer.path).unwrap(), original);
        assert_eq!(std::fs::read(&history_path).unwrap(), b"history");

        std::fs::remove_file(&directory).unwrap();
        writer.save(&snapshot(), None);
        assert!(!writer.protect_unloaded);
        writer.save(&snapshot(), None);
        writer.clear();
        assert!(!writer.path.exists());
        assert_eq!(backups(&writer), vec![original.to_vec()]);
        std::fs::remove_dir_all(writer.path.parent().unwrap()).unwrap();
    }

    #[test]
    fn optional_history_failure_does_not_block_later_layout_saves() {
        let mut writer = writer(true);
        let history = writer.path.with_file_name("session-history.json");
        std::fs::create_dir(&history).unwrap();
        std::fs::write(
            writer.path.with_file_name("session-backups"),
            b"unavailable",
        )
        .unwrap();
        writer.save(&snapshot(), None);
        assert!(
            !writer.protect_unloaded,
            "structural session was saved successfully"
        );
        let mut changed = snapshot();
        changed.workspaces[0].custom_name = Some("latest layout".into());
        writer.save(&changed, None);
        let saved: SessionSnapshot =
            serde_json::from_slice(&std::fs::read(&writer.path).unwrap()).unwrap();
        assert_eq!(
            saved.workspaces[0].custom_name.as_deref(),
            Some("latest layout")
        );
        std::fs::remove_dir_all(writer.path.parent().unwrap()).unwrap();
    }

    #[test]
    fn pruning_leaves_user_named_recovery_files_alone() {
        let mut writer = writer(true);
        let directory = writer.path.with_file_name("session-backups");
        std::fs::create_dir(&directory).unwrap();
        let manual = directory.join("session-000-manual.json");
        std::fs::write(&manual, b"manual recovery copy").unwrap();
        for i in 0..5u8 {
            writer.protect_unloaded = true;
            std::fs::write(&writer.path, [i]).unwrap();
            writer.save(&snapshot(), None);
        }
        assert_eq!(std::fs::read(manual).unwrap(), b"manual recovery copy");
        assert_eq!(std::fs::read_dir(directory).unwrap().count(), 4);
        std::fs::remove_dir_all(writer.path.parent().unwrap()).unwrap();
    }

    #[test]
    fn first_clear_preserves_an_unloaded_file_even_after_an_earlier_missing_clear() {
        let mut writer = writer(true);
        writer.clear();
        assert!(writer.protect_unloaded);
        std::fs::write(&writer.path, b"late layout").unwrap();
        writer.clear();
        assert!(!writer.path.exists());
        assert_eq!(backups(&writer), vec![b"late layout".to_vec()]);
        std::fs::remove_dir_all(writer.path.parent().unwrap()).unwrap();
    }

    #[test]
    fn repeated_failed_saves_do_not_replace_a_completed_recovery_copy() {
        let mut writer = writer(true);
        std::fs::write(&writer.path, b"original").unwrap();
        let temporary = writer.path.with_extension("json.tmp");
        std::fs::create_dir(&temporary).unwrap();
        writer.save(&snapshot(), None);
        writer.save(&snapshot(), None);
        assert_eq!(std::fs::read(&writer.path).unwrap(), b"original");
        std::fs::remove_dir(&temporary).unwrap();
        writer.save(&snapshot(), None);
        assert_eq!(backups(&writer), vec![b"original".to_vec()]);
        std::fs::remove_dir_all(writer.path.parent().unwrap()).unwrap();
    }

    #[test]
    fn interrupted_copy_is_not_published_as_a_recovery_file() {
        use std::io::Read;
        struct Interrupted;
        impl Read for Interrupted {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                panic!("interrupt the copy after writing its prefix");
            }
        }
        let writer = writer(true);
        let backup = writer
            .path
            .with_file_name("session-000000000000000000000000000000000000001-1-0.json");
        let mut source = io::Cursor::new(b"partial").chain(Interrupted);
        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            copy_recovery(&mut source, &backup)
        }))
        .is_err());
        assert!(
            !backup.exists(),
            "an interrupted copy must not look complete"
        );
        assert_eq!(
            std::fs::read(backup.with_extension("pending")).unwrap(),
            b"partial"
        );
        assert!(recovery_files(writer.path.parent().unwrap())
            .unwrap()
            .is_empty());
        std::fs::remove_dir_all(writer.path.parent().unwrap()).unwrap();
    }

    #[test]
    fn recovery_order_survives_clock_rollback() {
        let mut writer = writer(true);
        let directory = writer.path.with_file_name("session-backups");
        std::fs::create_dir(&directory).unwrap();
        let future = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos()
            + 1_000_000_000_000_000;
        for i in 0..2u8 {
            std::fs::write(
                directory.join(format!("session-{:039}-1-0.json", future + u128::from(i))),
                [i],
            )
            .unwrap();
        }
        for i in 2..4u8 {
            writer.protect_unloaded = true;
            std::fs::write(&writer.path, [i]).unwrap();
            writer.save(&snapshot(), None);
        }
        assert_eq!(backups(&writer), vec![vec![1], vec![2], vec![3]]);
        std::fs::remove_dir_all(writer.path.parent().unwrap()).unwrap();
    }

    #[test]
    fn recovery_keeps_three_copies_and_healthy_saves_do_not_rotate_them() {
        let mut writer = writer(true);
        for i in 0..5u8 {
            writer.protect_unloaded = true;
            std::fs::write(&writer.path, [i]).unwrap();
            writer.save(&snapshot(), None);
        }
        assert_eq!(backups(&writer), vec![vec![2], vec![3], vec![4]]);
        writer.save(&snapshot(), None);
        writer.clear();
        assert_eq!(backups(&writer), vec![vec![2], vec![3], vec![4]]);
        std::fs::remove_dir_all(writer.path.parent().unwrap()).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn dangling_symlink_allows_first_save_and_late_target_is_preserved() {
        use std::os::unix::{fs::symlink, fs::PermissionsExt};
        for late_target in [false, true] {
            let mut writer = writer(true);
            let target = writer.path.with_file_name("target.json");
            symlink("target.json", &writer.path).unwrap();
            if late_target {
                std::fs::write(&target, b"late layout").unwrap();
            }
            writer.save(&snapshot(), None);
            assert!(std::fs::symlink_metadata(&writer.path)
                .unwrap()
                .file_type()
                .is_symlink());
            assert!(target.exists());
            if late_target {
                assert_eq!(backups(&writer), vec![b"late layout".to_vec()]);
                let backup = std::fs::read_dir(writer.path.with_file_name("session-backups"))
                    .unwrap()
                    .next()
                    .unwrap()
                    .unwrap()
                    .path();
                assert_eq!(
                    std::fs::metadata(backup).unwrap().permissions().mode() & 0o777,
                    0o600
                );
            } else {
                assert!(backups(&writer).is_empty());
            }
            writer.clear();
            assert!(target.exists());
            std::fs::remove_dir_all(writer.path.parent().unwrap()).unwrap();
        }
    }

    #[cfg(unix)]
    const PARTLY_BAD: &str = r#"{"version":3,"workspaces":[
        {"custom_name":"first","identity_cwd":"/tmp","tabs":[]},
        {"custom_name":"BROKEN-MARKER","identity_cwd":"/tmp","tabs":"not a list"}
    ]}"#;

    /// Fork issue 417 P1a. When the copy of a partly unreadable session
    /// cannot be made, the writer is told to copy the original itself and
    /// refuses to save or clear until it has. Fails without
    /// `Preserved::Failed` in `protect_session`: the later save replaced the
    /// original with no copy anywhere. A read-only directory makes the copy
    /// fail; skipped where permissions do not bind (root).
    #[cfg(unix)]
    #[test]
    fn a_failed_copy_blocks_save_and_clear_until_the_original_is_kept() {
        use std::os::unix::fs::PermissionsExt;
        let mut writer = writer(false);
        let dir = writer.path.parent().unwrap().to_path_buf();
        std::fs::write(&writer.path, PARTLY_BAD).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
        if std::fs::write(dir.join("probe"), b"x").is_ok() {
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
            return;
        }

        let loaded = super::super::io::load_from_path(&writer.path);
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();

        assert!(loaded.snapshot.is_some(), "the good workspace still loads");
        assert_eq!(loaded.session, Preserved::Failed);
        writer.protect_unloaded = loaded.protect_session();
        // Block the writer's own copy too: it must refuse, not save over.
        std::fs::write(dir.join("session-backups"), b"blocks the copy").unwrap();
        writer.save(&snapshot(), None);
        writer.clear();
        assert_eq!(std::fs::read_to_string(&writer.path).unwrap(), PARTLY_BAD);

        std::fs::remove_file(dir.join("session-backups")).unwrap();
        writer.save(&snapshot(), None);
        assert_eq!(backups(&writer), vec![PARTLY_BAD.as_bytes().to_vec()]);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Fork issue 417 P1b. History that cannot be read is neither replaced
    /// nor deleted by a save; once it can be read, a copy is kept first.
    /// Fails without the `history_writable` guard (the first save replaced
    /// it). Skipped where permissions do not bind (root).
    #[cfg(unix)]
    #[test]
    fn unreadable_history_is_not_replaced_until_a_copy_exists() {
        use std::os::unix::fs::PermissionsExt;
        let mut writer = writer(false);
        let dir = writer.path.parent().unwrap().to_path_buf();
        let history = dir.join("session-history.json");
        std::fs::write(&history, b"ORIGINAL-HISTORY").unwrap();
        std::fs::set_permissions(&history, std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::read(&history).is_ok() {
            return;
        }
        let loaded = super::super::io::classify_history(&history, true, None);
        assert_eq!(loaded.preserved, Preserved::Failed);
        writer.history = loaded.preserved;
        let replacement = SessionHistorySnapshot {
            version: super::super::snapshot::SNAPSHOT_VERSION,
            layout_fingerprint: None,
            workspaces: Vec::new(),
        };

        writer.save(&snapshot(), Some(&replacement));
        writer.clear();
        std::fs::set_permissions(&history, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(std::fs::read(&history).unwrap(), b"ORIGINAL-HISTORY");

        writer.save(&snapshot(), Some(&replacement));
        assert_ne!(std::fs::read(&history).unwrap(), b"ORIGINAL-HISTORY");
        let copies: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                path.file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| {
                        name.starts_with("session-history.") && name.ends_with(".bak.json")
                    })
            })
            .collect();
        assert_eq!(copies.len(), 1, "{copies:?}");
        assert_eq!(std::fs::read(&copies[0]).unwrap(), b"ORIGINAL-HISTORY");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    mod denied_history {
        use super::*;
        use std::os::unix::fs::PermissionsExt;

        /// A history file nobody can read, in a writable directory. None when
        /// permissions do not bind (root).
        fn denied(writer: &SessionWriter, body: &[u8]) -> Option<PathBuf> {
            let history = writer.path.with_file_name("session-history.json");
            std::fs::write(&history, body).unwrap();
            std::fs::set_permissions(&history, std::fs::Permissions::from_mode(0o000)).unwrap();
            if std::fs::read(&history).is_ok() {
                std::fs::remove_dir_all(writer.path.parent().unwrap()).unwrap();
                return None;
            }
            Some(history)
        }

        /// Valid history bytes from a layout that is not the one restored.
        fn history_snapshot_with_fingerprint(fingerprint: &str) -> SessionHistorySnapshot {
            SessionHistorySnapshot {
                layout_fingerprint: Some(fingerprint.to_string()),
                ..empty_history()
            }
        }

        fn allow(history: &Path) {
            std::fs::set_permissions(history, std::fs::Permissions::from_mode(0o644)).unwrap();
        }

        fn empty_history() -> SessionHistorySnapshot {
            SessionHistorySnapshot {
                version: super::super::super::snapshot::SNAPSHOT_VERSION,
                layout_fingerprint: None,
                workspaces: Vec::new(),
            }
        }

        fn aside_copies(dir: &Path) -> Vec<PathBuf> {
            std::fs::read_dir(dir)
                .unwrap()
                .map(|entry| entry.unwrap().path())
                .filter(|path| {
                    path.file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| {
                            name.starts_with("session-history.") && name.ends_with(".bak.json")
                        })
                })
                .collect()
        }

        /// Fork issue 417 round 3. History switched off at startup with a
        /// history file that cannot be read: the save that follows (history
        /// `None`, which deletes) must leave it. Fails without classifying
        /// history when the setting is off (status was `NotNeeded` and the
        /// save deleted it).
        #[test]
        fn history_off_at_startup_does_not_delete_an_unreadable_history() {
            let mut writer = writer(false);
            let Some(history) = denied(&writer, b"ORIGINAL-HISTORY") else {
                return;
            };
            let loaded = super::super::super::io::classify_history(&history, false, None);
            assert_eq!(loaded.preserved, Preserved::Failed);
            writer.history = loaded.preserved;

            writer.save(&snapshot(), None);
            writer.clear();

            allow(&history);
            assert_eq!(std::fs::read(&history).unwrap(), b"ORIGINAL-HISTORY");
            std::fs::remove_dir_all(writer.path.parent().unwrap()).unwrap();
        }

        /// Fork issue 417 round 4 P1a. A handoff replacement restores nothing
        /// from disk; its guards come from classifying the files against the
        /// layout the handoff brought. Fails without that classification
        /// (the guards stayed at `NotNeeded` and the first save replaced the
        /// unreadable history).
        #[test]
        fn a_handoff_replacement_classifies_before_its_first_save() {
            let mut writer = writer(false);
            let Some(history) = denied(&writer, b"ORIGINAL-HISTORY") else {
                return;
            };
            std::fs::write(&writer.path, b"{ torn").unwrap();

            let (protect, preserved) = super::super::super::io::classify_for_handoff_at(
                &writer.path,
                &history,
                &snapshot(),
                true,
            );
            assert!(protect, "the unusable session is guarded");
            assert_eq!(preserved, Preserved::Failed);
            writer.set_preservation(protect, preserved);

            writer.save(&snapshot(), Some(&empty_history()));

            allow(&history);
            assert_eq!(std::fs::read(&history).unwrap(), b"ORIGINAL-HISTORY");
            assert_eq!(backups(&writer), vec![b"{ torn".to_vec()]);
            std::fs::remove_dir_all(writer.path.parent().unwrap()).unwrap();
        }

        /// Fork issue 417 round 3. A config reload that turns history off
        /// while the status is `Failed` must not delete the file. Fails
        /// without `SessionWriter::clear_history` (the reload called an
        /// unconditional delete).
        #[test]
        fn reload_turning_history_off_is_refused_while_failed() {
            let mut writer = writer(false);
            let Some(history) = denied(&writer, b"ORIGINAL-HISTORY") else {
                return;
            };
            writer.history = Preserved::Failed;

            writer.clear_history();

            allow(&history);
            assert_eq!(std::fs::read(&history).unwrap(), b"ORIGINAL-HISTORY");
            writer.clear_history();
            assert!(!history.exists(), "once copied, the clear goes through");
            assert_eq!(aside_copies(writer.path.parent().unwrap()).len(), 1);
            std::fs::remove_dir_all(writer.path.parent().unwrap()).unwrap();
        }

        /// Fork issue 417 round 3. Partial layout, history read-denied at
        /// first start; the reduced layout is saved; on restart with
        /// permissions back the history (now unmatched) is copied aside
        /// before the reduced layout's history replaces it. Fails without
        /// classifying every startup against the restored layout (the second
        /// start saw a readable history and called it `NotNeeded`).
        #[test]
        fn a_partial_layout_with_denied_history_keeps_it_across_a_restart() {
            const PARTLY_BAD: &str = r#"{"version":3,"workspaces":[
                {"custom_name":"first","identity_cwd":"/tmp","tabs":[]},
                {"custom_name":"BROKEN","identity_cwd":"/tmp","tabs":"not a list"}
            ]}"#;
            let mut first = writer(false);
            let dir = first.path.parent().unwrap().to_path_buf();
            let other = history_snapshot_with_fingerprint("a-different-layout");
            let original = serde_json::to_vec(&other).unwrap();
            let Some(history) = denied(&first, &original) else {
                return;
            };
            std::fs::write(&first.path, PARTLY_BAD).unwrap();

            let (loaded, loaded_history) =
                super::super::super::io::load_saved_from(&first.path, &history, true);
            assert_eq!(loaded_history.preserved, Preserved::Failed);
            first.history = loaded_history.preserved;
            first.protect_unloaded = loaded.protect_session();
            let reduced = loaded.snapshot.expect("the good workspace loads");
            first.save(&reduced, Some(&empty_history()));
            allow(&history);
            assert_eq!(std::fs::read(&history).unwrap(), original.as_slice());

            let (loaded, loaded_history) =
                super::super::super::io::load_saved_from(&first.path, &history, true);
            assert_eq!(loaded_history.preserved, Preserved::Done);
            let mut second = SessionWriter {
                path: first.path.clone(),
                protect_unloaded: loaded.protect_session(),
                history: loaded_history.preserved,
            };
            second.save(&reduced, Some(&empty_history()));

            assert_ne!(std::fs::read(&history).unwrap(), original.as_slice());
            let copies = aside_copies(&dir);
            assert_eq!(copies.len(), 1, "{copies:?}");
            assert_eq!(std::fs::read(&copies[0]).unwrap(), original.as_slice());
            std::fs::remove_dir_all(dir).unwrap();
        }
    }
}
