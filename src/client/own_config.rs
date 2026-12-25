//! A remote viewer follows its own config file (fork issue 552).
//!
//! `ServerMessage::ReloadSoundConfig` tells a client to read its config again,
//! but it comes from the machine the client is attached to. A viewer of another
//! machine's server therefore never hears about an edit to its own file. It
//! looks at the file itself instead, on the watch thread, never while drawing.
//! A client on the server's own machine keeps the explicit `reload-config`.

use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// The file as one look found it. The content catches a replacement that kept
/// the time and length; the time catches an edit made and undone between looks.
#[derive(Debug, PartialEq, Eq)]
struct Look {
    modified: Option<SystemTime>,
    content: Vec<u8>,
}

impl Look {
    /// `None` when the file is missing or cannot be read.
    fn at(path: &Path) -> Option<Self> {
        let modified = std::fs::metadata(path)
            .and_then(|metadata| metadata.modified())
            .ok();
        let content = std::fs::read(path).ok()?;
        Some(Self { modified, content })
    }
}

/// Decides when a changed config file is ready to apply.
#[derive(Debug)]
pub(super) struct OwnConfig {
    path: PathBuf,
    last: Option<Look>,
    /// `last` is what the client runs with, or was already reported.
    settled: bool,
}

impl OwnConfig {
    /// The file to follow, or `None` for a client on the server's own machine.
    /// Call it before the client loads its config, so an edit made while it
    /// starts counts as a change.
    pub(super) fn for_client(is_remote: bool) -> Option<Self> {
        is_remote.then(|| Self::starting_at(crate::config::config_path()))
    }

    fn starting_at(path: PathBuf) -> Self {
        let last = Look::at(&path);
        Self {
            path,
            last,
            settled: true,
        }
    }

    /// Looks at the file. True once per change, when two looks in a row found
    /// the same new file, so a half-written one is left alone.
    pub(super) fn changed(&mut self) -> bool {
        let now = Look::at(&self.path);
        self.record(now)
    }

    /// A missing file is never a change: the client keeps its settings until
    /// the file is back.
    fn record(&mut self, now: Option<Look>) -> bool {
        if now != self.last {
            self.last = now;
            self.settled = false;
            return false;
        }
        if self.settled || self.last.is_none() {
            return false;
        }
        self.settled = true;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::*;
    use std::time::Duration;

    /// A private folder for one test, removed when it ends.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let path = std::env::temp_dir().join(format!(
                "herdr-own-config-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn look(seconds: u64, content: &str) -> Option<Look> {
        Some(Look {
            modified: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(seconds)),
            content: content.into(),
        })
    }

    fn following(last: Option<Look>) -> OwnConfig {
        OwnConfig {
            path: PathBuf::new(),
            last,
            settled: true,
        }
    }

    #[test]
    fn an_unchanged_file_is_never_reported() {
        let mut config = following(look(1, "a"));
        assert!(!config.record(look(1, "a")));
        assert!(!config.record(look(1, "a")));
    }

    #[test]
    fn a_change_is_reported_once_on_the_second_equal_look() {
        let mut config = following(look(1, "a"));
        assert!(!config.record(look(2, "b")));
        assert!(config.record(look(2, "b")));
        assert!(!config.record(look(2, "b")));
    }

    #[test]
    fn a_file_still_changing_waits_until_it_stops() {
        let mut config = following(look(1, "a"));
        assert!(!config.record(look(2, "b")));
        assert!(!config.record(look(3, "bc")));
        assert!(!config.record(look(4, "bcd")));
        assert!(config.record(look(4, "bcd")));
    }

    #[test]
    fn an_edit_undone_between_looks_is_still_reported() {
        // An explicit reload may have applied the edit in between.
        let mut config = following(look(1, "a"));
        assert!(!config.record(look(3, "a")));
        assert!(config.record(look(3, "a")));
    }

    #[test]
    fn a_missing_file_is_not_a_change_and_its_return_is_one() {
        let mut config = following(look(1, "a"));
        assert!(!config.record(None));
        assert!(!config.record(None));
        assert!(!config.record(look(2, "b")));
        assert!(config.record(look(2, "b")));
        assert!(!config.record(look(2, "b")));
    }

    #[test]
    fn a_file_missing_between_two_looks_starts_the_count_again() {
        let mut config = following(look(1, "a"));
        assert!(!config.record(look(2, "b")));
        assert!(!config.record(None));
        assert!(!config.record(look(2, "b")));
        assert!(config.record(look(2, "b")));
    }

    #[test]
    fn a_file_created_after_the_client_started_is_reported() {
        let mut config = following(None);
        assert!(!config.record(None));
        assert!(!config.record(look(1, "a")));
        assert!(config.record(look(1, "a")));
    }

    #[test]
    fn a_replacement_with_the_same_time_and_length_is_reported() {
        let dir = Scratch::new();
        let path = dir.0.join("config.toml");
        let replacement = dir.0.join("config.toml.new");
        std::fs::write(&path, "a = 1\n").unwrap();
        std::fs::write(&replacement, "a = 2\n").unwrap();
        let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
        std::fs::File::options()
            .write(true)
            .open(&replacement)
            .unwrap()
            .set_modified(modified)
            .unwrap();
        let mut config = OwnConfig::starting_at(path.clone());

        std::fs::rename(&replacement, &path).unwrap();

        assert!(!config.changed());
        assert!(config.changed());
        assert!(!config.changed());
    }

    #[test]
    fn a_client_on_the_servers_own_machine_follows_nothing() {
        assert!(OwnConfig::for_client(false).is_none());
    }

    #[test]
    fn a_viewers_changed_file_reaches_its_settings_through_the_reload_path() {
        #[derive(Clone)]
        struct Capture(Arc<Mutex<Vec<ClientMessage>>>);

        impl endpoint::EndpointTransport for Capture {
            fn send(&mut self, message: &ClientMessage) -> io::Result<()> {
                self.0.lock().unwrap().push(message.clone());
                Ok(())
            }
        }

        let _lock = crate::config::test_config_env_lock().lock().unwrap();
        let dir = Scratch::new();
        let path = dir.0.join("config.toml");
        std::fs::write(&path, "").unwrap();
        let _env = crate::client::tests::EnvVarGuard::set(
            crate::config::CONFIG_PATH_ENV_VAR,
            &path.to_string_lossy(),
        );
        let mut config = OwnConfig::for_client(true).unwrap();
        let sent = Arc::new(Mutex::new(Vec::new()));
        let mut endpoints =
            endpoint::EndpointRegistry::new(Capture(sent.clone()), 1, Default::default());
        let mut state = ClientState::test_new();
        // Keeps the composed frames out of the test's own output.
        state.freeze_presentation();
        let mut reload = |state: &mut ClientState| {
            apply_reload(
                state,
                &mut endpoints,
                &mut None,
                &AtomicBool::new(false),
                &AtomicBool::new(false),
                &mut crate::platform::RealPrefixInputSource::default(),
            )
            .unwrap();
        };

        std::fs::write(
            &path,
            "[ui]\nredraw_on_focus_gained = true\nmouse_capture = true\n",
        )
        .unwrap();
        assert!(!config.changed());
        assert!(config.changed());
        reload(&mut state);
        assert!(state.redraw_on_focus_gained);
        assert!(state.shell_mouse_capture_preference);

        // A file that settled while broken keeps the previous settings.
        std::fs::write(&path, "[ui\nredraw_on_focus_gained = false\n").unwrap();
        assert!(!config.changed());
        assert!(config.changed());
        reload(&mut state);
        assert!(state.redraw_on_focus_gained);
        assert!(state.shell_mouse_capture_preference);
        assert!(sent
            .lock()
            .unwrap()
            .contains(&ClientMessage::ClientShellMouseCapture { enabled: true }));
    }
}
