//! The `file` backend: one JSON file per key under a directory the caller
//! owns, each with its own revision counter.
//!
//! Only the store task writes it, and each named session has its own data dir,
//! so no two processes share one. A write goes to a temp file that is synced
//! and then renamed over the key's file, so a crash leaves the old document or
//! the new one, never half of one.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::ids::{Rev, TaskKey, WriteId};
use super::model::Task;
use super::store::{
    landed_before, StoreError, StoreKey, StoreResult, TaskStore, WatchEvent, WatchSink,
};

const EXTENSION: &str = "json";
const LOCK_FILE: &str = ".lock";

/// What a key's file holds: the revision and the document.
#[derive(Serialize, Deserialize)]
struct Stored {
    rev: u64,
    value: serde_json::Value,
}

pub(crate) struct FileStore {
    dir: PathBuf,
    watchers: Vec<(String, WatchSink)>,
    /// Holds the directory's lock for as long as the store lives.
    _lock: fs::File,
}

impl FileStore {
    /// Open the store in `dir`, creating it if needed. Only one store may hold
    /// a directory: a second one (another server, or the old server of a live
    /// handoff that has not let go yet) is `Unavailable`, which the store task
    /// retries.
    pub(crate) fn open(dir: PathBuf) -> StoreResult<Self> {
        fs::create_dir_all(&dir).map_err(io_error)?;
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(dir.join(LOCK_FILE))
            .map_err(io_error)?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(fs::TryLockError::WouldBlock) => {
                return Err(StoreError::Unavailable(format!(
                    "another herdr server holds the task store in {}",
                    dir.display()
                )));
            }
            Err(fs::TryLockError::Error(err)) => return Err(io_error(err)),
        }
        clear_stale_temp_files(&dir);
        Ok(Self {
            dir,
            watchers: Vec::new(),
            _lock: lock,
        })
    }

    /// The file of a key, or `None` for a key that is not a safe file name.
    fn path_for(&self, key: &str) -> Option<PathBuf> {
        // Lowercase only: on a case-insensitive disk two keys that differ in
        // case would share one file.
        let safe = !key.is_empty()
            && !key.starts_with('.')
            && key.bytes().all(|byte| {
                byte.is_ascii_lowercase()
                    || byte.is_ascii_digit()
                    || matches!(byte, b'-' | b'_' | b'.' | b'=')
            });
        safe.then(|| self.dir.join(format!("{key}.{EXTENSION}")))
    }

    fn read(&self, key: &str) -> StoreResult<Option<(Rev, Vec<u8>)>> {
        let Some(path) = self.path_for(key) else {
            return Ok(None);
        };
        read_file(&path)
    }

    fn write(&mut self, key: &str, rev: Rev, value: &Task) -> StoreResult<()> {
        let path = self
            .path_for(key)
            .ok_or_else(|| StoreError::Refused(format!("not a usable key: {key}")))?;
        let value =
            serde_json::to_value(value).map_err(|err| StoreError::Refused(err.to_string()))?;
        let bytes = serde_json::to_vec(&Stored { rev: rev.0, value })
            .map_err(|err| StoreError::Refused(err.to_string()))?;
        let temp = self.dir.join(format!(
            "{key}.{EXTENSION}.{}.tmp",
            crate::ulid::new_ulid().to_ascii_lowercase()
        ));
        let mut file = fs::File::create(&temp).map_err(io_error)?;
        file.write_all(&bytes).map_err(io_error)?;
        file.sync_all().map_err(io_error)?;
        drop(file);
        fs::rename(&temp, &path).map_err(io_error)?;
        sync_dir(&self.dir);
        self.notify(key, rev);
        Ok(())
    }

    /// Tell every watcher whose prefix matches. A watcher that hung up is
    /// dropped.
    fn notify(&mut self, key: &str, rev: Rev) {
        let Ok(Some((_, value))) = self.read(key) else {
            return;
        };
        let at = self.path_for(key).and_then(|path| file_time(&path));
        self.watchers.retain(|(prefix, sink)| {
            if !key.starts_with(prefix.as_str()) {
                return true;
            }
            sink(WatchEvent {
                key: StoreKey(key.to_owned()),
                rev,
                value: Some(value.clone()),
                at,
            })
        });
    }
}

/// Make the rename itself durable: the directory entry is what a crash loses.
#[cfg(unix)]
fn sync_dir(dir: &Path) {
    if let Err(err) = fs::File::open(dir).and_then(|dir| dir.sync_all()) {
        tracing::warn!(error = %err, "could not sync the task store directory");
    }
}

/// Windows cannot open a directory to sync it; the rename is journalled.
#[cfg(not(unix))]
fn sync_dir(_dir: &Path) {}

/// Remove what a writer that crashed before its rename left behind.
fn clear_stale_temp_files(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().is_some_and(|ext| ext == "tmp") {
            let _ = fs::remove_file(path);
        }
    }
}

fn io_error(err: std::io::Error) -> StoreError {
    StoreError::Io(err.to_string())
}

/// Read one key's file. A file that does not parse is renamed to
/// `<name>.corrupt`, so it stays for a person to look at, and the key reads as
/// absent instead of failing for good.
/// When the file was last written: the store's own clock for the entry.
fn file_time(path: &Path) -> Option<std::time::SystemTime> {
    fs::metadata(path).ok()?.modified().ok()
}

fn read_file(path: &Path) -> StoreResult<Option<(Rev, Vec<u8>)>> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(io_error(err)),
    };
    let parsed = serde_json::from_slice::<Stored>(&bytes)
        .ok()
        .and_then(|stored| {
            let value = serde_json::to_vec(&stored.value).ok()?;
            Some((Rev(stored.rev), value))
        });
    if parsed.is_none() {
        let aside = path.with_extension(format!("{EXTENSION}.corrupt"));
        tracing::warn!(file = %path.display(), aside = %aside.display(), "setting aside a corrupt task file");
        fs::rename(path, &aside).map_err(io_error)?;
    }
    Ok(parsed)
}

impl TaskStore for FileStore {
    fn create(&mut self, key: &TaskKey, doc: &Task, write: WriteId) -> StoreResult<Rev> {
        let name = key.to_string();
        if let Some((rev, current)) = self.read(&name)? {
            return if landed_before(&current, &write) {
                Ok(rev)
            } else {
                Err(StoreError::AlreadyExists {
                    current: (rev, current),
                })
            };
        }
        let rev = Rev(1);
        self.write(&name, rev, doc)?;
        Ok(rev)
    }

    fn update(
        &mut self,
        key: &TaskKey,
        doc: &Task,
        expected: Rev,
        write: WriteId,
    ) -> StoreResult<Rev> {
        let name = key.to_string();
        let Some((rev, current)) = self.read(&name)? else {
            return Err(StoreError::Conflict { current: None });
        };
        if rev != expected {
            return if landed_before(&current, &write) {
                Ok(rev)
            } else {
                Err(StoreError::Conflict {
                    current: Some((rev, current)),
                })
            };
        }
        let next = Rev(rev.0 + 1);
        self.write(&name, next, doc)?;
        Ok(next)
    }

    fn get(&mut self, key: &StoreKey) -> StoreResult<Option<(Rev, Vec<u8>)>> {
        self.read(&key.0)
    }

    fn scan(&mut self, prefix: &str) -> StoreResult<Vec<WatchEvent>> {
        let mut found = Vec::new();
        for entry in fs::read_dir(&self.dir).map_err(io_error)? {
            let path = entry.map_err(io_error)?.path();
            if path.extension().and_then(|ext| ext.to_str()) != Some(EXTENSION) {
                continue;
            }
            let Some(key) = path.file_stem().and_then(|stem| stem.to_str()) else {
                continue;
            };
            if !key.starts_with(prefix) {
                continue;
            }
            match read_file(&path) {
                Ok(Some((rev, value))) => found.push(WatchEvent {
                    key: StoreKey(key.to_owned()),
                    rev,
                    value: Some(value),
                    at: file_time(&path),
                }),
                Ok(None) => {}
                // One damaged file must not hide the rest.
                Err(err) => tracing::warn!(key, error = ?err, "skipping an unreadable task file"),
            }
        }
        found.sort_by(|left, right| left.key.cmp(&right.key));
        Ok(found)
    }

    fn watch(&mut self, prefix: &str, sink: WatchSink) -> StoreResult<()> {
        self.watchers.push((prefix.to_owned(), sink));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tasks::ids::{HostId, TaskId};
    use crate::tasks::model::{Origin, Timestamp, Via};

    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!(
                "herdr-task-store-{}-{}",
                std::process::id(),
                crate::ulid::new_ulid()
            ));
            Self(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn task(id: &str) -> Task {
        Task::new(
            HostId::new("host-a").unwrap(),
            TaskId::new(id).unwrap(),
            "a task",
            Origin {
                host: "host-a".into(),
                by: "x".into(),
                via: Via::Cli,
            },
            Timestamp("2026-10-21T20:00:00Z".into()),
        )
        .unwrap()
    }

    fn with_write(mut task: Task, write: &WriteId) -> Task {
        task.record_write(write.clone(), |_| false);
        task
    }

    #[test]
    fn file_store_compare_and_set_conflicts() {
        let scratch = Scratch::new();
        let mut store = FileStore::open(scratch.0.clone()).unwrap();
        let one = task("tk-1");
        let key = one.key();

        // Create starts the key at revision 1; a second create is refused.
        let w1 = WriteId::generate();
        let first = with_write(one.clone(), &w1);
        assert_eq!(store.create(&key, &first, w1.clone()), Ok(Rev(1)));
        let other = WriteId::generate();
        match store.create(&key, &with_write(one.clone(), &other), other) {
            Err(StoreError::AlreadyExists {
                current: (Rev(1), _),
            }) => {}
            result => panic!("expected AlreadyExists, got {result:?}"),
        }

        // An update at the revision it saw moves it on by one.
        let w2 = WriteId::generate();
        let mut second = with_write(first.clone(), &w2);
        second.title = "edited".into();
        assert_eq!(store.update(&key, &second, Rev(1), w2.clone()), Ok(Rev(2)));

        // A stale update is a conflict that carries what is stored now.
        let w3 = WriteId::generate();
        let mut stale = with_write(first.clone(), &w3);
        stale.title = "mine".into();
        match store.update(&key, &stale, Rev(1), w3) {
            Err(StoreError::Conflict {
                current: Some((Rev(2), bytes)),
            }) => {
                let theirs: Task = serde_json::from_slice(&bytes).unwrap();
                assert_eq!(theirs.title, "edited");
            }
            result => panic!("expected Conflict, got {result:?}"),
        }
        let stored = store.get(&StoreKey::from(&key)).unwrap().unwrap();
        assert_eq!(stored.0, Rev(2), "a refused write changes nothing");

        // An update of a key that does not exist is a conflict with no current.
        let missing = task("tk-missing");
        let w4 = WriteId::generate();
        assert_eq!(
            store.update(&missing.key(), &missing, Rev(1), w4),
            Err(StoreError::Conflict { current: None })
        );
    }

    #[test]
    fn file_store_meets_the_backend_conformance_cases() {
        let scratch = Scratch::new();
        let mut store = FileStore::open(scratch.0.clone()).unwrap();
        crate::tasks::conformance::run(&mut store);
    }

    #[test]
    fn a_replayed_write_that_already_landed_is_answered_as_success() {
        let scratch = Scratch::new();
        let mut store = FileStore::open(scratch.0.clone()).unwrap();
        let w1 = WriteId::generate();
        let created = with_write(task("tk-1"), &w1);
        let key = created.key();
        assert_eq!(store.create(&key, &created, w1.clone()), Ok(Rev(1)));
        // The acknowledgement was lost; the same create comes again.
        assert_eq!(store.create(&key, &created, w1), Ok(Rev(1)));

        let w2 = WriteId::generate();
        let edited = with_write(created, &w2);
        assert_eq!(store.update(&key, &edited, Rev(1), w2.clone()), Ok(Rev(2)));
        // And the same update again, still holding the old expected revision.
        assert_eq!(store.update(&key, &edited, Rev(1), w2), Ok(Rev(2)));
        assert_eq!(store.get(&StoreKey::from(&key)).unwrap().unwrap().0, Rev(2));
    }

    #[test]
    fn documents_and_revisions_survive_reopening_and_scan_by_prefix() {
        let scratch = Scratch::new();
        let (a, b) = (task("tk-a"), task("tk-b"));
        {
            let mut store = FileStore::open(scratch.0.clone()).unwrap();
            for task in [&a, &b] {
                let write = WriteId::generate();
                store
                    .create(&task.key(), &with_write(task.clone(), &write), write)
                    .unwrap();
            }
        }
        let mut store = FileStore::open(scratch.0.clone()).unwrap();
        let all = store.scan("task.").unwrap();
        let keys: Vec<&str> = all.iter().map(|event| event.key.0.as_str()).collect();
        assert_eq!(keys, ["task.host-a.tk-a", "task.host-a.tk-b"]);
        assert!(all.iter().all(|event| event.rev == Rev(1)));
        assert!(
            all.iter().all(|event| event.at.is_some()),
            "an entry carries the time the store took it"
        );
        assert!(store.scan("run.").unwrap().is_empty());
        assert_eq!(store.get(&StoreKey("nope".into())).unwrap(), None);
        assert_eq!(store.get(&StoreKey("../escape".into())).unwrap(), None);
        // No temp file is left behind by a write.
        let leftovers = fs::read_dir(&scratch.0)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|entry| entry.path().extension().is_some_and(|ext| ext == "tmp"))
            .count();
        assert_eq!(leftovers, 0);
    }

    #[test]
    fn a_watcher_sees_writes_under_its_prefix_only() {
        let scratch = Scratch::new();
        let mut store = FileStore::open(scratch.0.clone()).unwrap();
        let (task_sender, tasks) = std::sync::mpsc::channel();
        let (run_sender, runs) = std::sync::mpsc::channel();
        store
            .watch(
                "task.",
                Box::new(move |event| task_sender.send(event).is_ok()),
            )
            .unwrap();
        store
            .watch(
                "run.",
                Box::new(move |event| run_sender.send(event).is_ok()),
            )
            .unwrap();
        let one = task("tk-1");
        let write = WriteId::generate();
        store
            .create(&one.key(), &with_write(one.clone(), &write), write)
            .unwrap();

        let event = tasks.try_recv().expect("the task watcher is told");
        assert_eq!(event.key.0, "task.host-a.tk-1");
        assert_eq!(event.rev, Rev(1));
        assert!(event.value.is_some());
        assert!(runs.try_recv().is_err(), "the run watcher hears nothing");
    }

    #[test]
    fn a_damaged_file_does_not_hide_the_others() {
        let scratch = Scratch::new();
        let mut store = FileStore::open(scratch.0.clone()).unwrap();
        let one = task("tk-1");
        let write = WriteId::generate();
        store
            .create(&one.key(), &with_write(one.clone(), &write), write)
            .unwrap();
        fs::write(scratch.0.join("task.host-a.tk-broken.json"), b"{nope").unwrap();
        let found = store.scan("task.").unwrap();
        assert_eq!(found.len(), 1);
    }

    #[test]
    fn a_corrupt_file_is_set_aside_and_the_key_reads_as_absent() {
        let scratch = Scratch::new();
        let mut store = FileStore::open(scratch.0.clone()).unwrap();
        let path = scratch.0.join("task.host-a.tk-bad.json");
        fs::write(&path, b"{nope").unwrap();

        // The key reads as absent, the damaged bytes are kept for a person to
        // look at, and the key can be created again.
        let key = StoreKey("task.host-a.tk-bad".into());
        assert_eq!(store.get(&key).unwrap(), None);
        assert!(!path.exists());
        assert_eq!(
            fs::read(scratch.0.join("task.host-a.tk-bad.json.corrupt")).unwrap(),
            b"{nope"
        );
        let task = task("tk-bad");
        let write = WriteId::generate();
        assert_eq!(
            store.create(&task.key(), &with_write(task.clone(), &write), write),
            Ok(Rev(1))
        );
        assert_eq!(
            store.scan("task.").unwrap().len(),
            1,
            "the aside file is not a key"
        );
    }

    #[test]
    fn a_second_store_on_one_directory_is_refused_while_the_first_lives() {
        let scratch = Scratch::new();
        let first = FileStore::open(scratch.0.clone()).unwrap();
        match FileStore::open(scratch.0.clone()) {
            Err(StoreError::Unavailable(why)) => assert!(why.contains("another"), "{why}"),
            Err(err) => panic!("expected Unavailable, got {err:?}"),
            Ok(_) => panic!("two stores on one directory"),
        }
        drop(first);
        assert!(FileStore::open(scratch.0.clone()).is_ok());
    }

    #[test]
    fn temp_files_left_by_a_crashed_writer_are_cleared_on_open() {
        let scratch = Scratch::new();
        fs::create_dir_all(&scratch.0).unwrap();
        let stale = scratch.0.join("task.host-a.tk-1.json.01hz.tmp");
        fs::write(&stale, b"half a document").unwrap();
        let mut store = FileStore::open(scratch.0.clone()).unwrap();
        assert!(!stale.exists());
        assert!(store.scan("").unwrap().is_empty());
    }

    #[test]
    fn a_key_with_uppercase_letters_is_not_a_usable_file_name() {
        // On a case-insensitive disk it would be the same file as its
        // lowercase twin.
        let scratch = Scratch::new();
        let mut store = FileStore::open(scratch.0.clone()).unwrap();
        assert_eq!(
            store.get(&StoreKey("task.host-a.TK-1".into())).unwrap(),
            None
        );
        assert!(store.path_for("task.host-a.TK-1").is_none());
    }
}
