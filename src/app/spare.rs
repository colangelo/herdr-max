//! The spare shell (openspec/changes/warm-terminal D1, D2): started ahead for
//! the next opening of a popup command with `spare = true`, asleep before its
//! first prompt. It is no pane; dropping it ends its processes.

use std::path::Path;
use std::time::{Duration, Instant};

use super::popup::PopupGeometry;
use super::App;
use crate::config::CustomCommandKeybind;
use crate::layout::PaneId;
use crate::pane::PaneLaunchEnv;
use crate::terminal::{TerminalId, TerminalRuntime};

/// The hook's text, which the last line of the user's `.zshrc` evaluates.
const HOOK_ENV: &str = "HERDR_SPARE_HOOK";
const HOOK: &str = include_str!("spare.zsh");
/// The terminal title the hook sets once the shell sleeps.
const READY_TITLE: &str = "herdr-spare-ready";
pub(crate) const START_AFTER: Duration = Duration::from_secs(1);
/// At a server start the panes come first.
pub(super) const START_AFTER_BOOT: Duration = Duration::from_secs(10);
const READY_WITHIN: Duration = Duration::from_secs(60);
/// Then a fresh one takes its place, so that a changed shell setup counts.
const KEPT_FOR: Duration = Duration::from_secs(8 * 60 * 60);
/// The whole message must fit the terminal's line buffer, 1024 bytes on macOS.
const MAX_MESSAGE: usize = 1000;
const ACTIVE_ENV_PREFIX: &str = "HERDR_ACTIVE_";

pub(crate) enum Spare {
    /// The next opening's shell starts at `at`.
    Due {
        at: Instant,
        binding: CustomCommandKeybind,
    },
    Started(Box<SpareShell>),
    /// It never got ready: the shell setup does not load the hook. None
    /// starts before the next config reload.
    GaveUp,
}

pub(crate) struct SpareShell {
    pub(super) pane_id: PaneId,
    pub(super) terminal_id: TerminalId,
    pub(super) runtime: TerminalRuntime,
    binding: CustomCommandKeybind,
    /// When it must be ready; from then on, when a fresh one replaces it.
    until: Instant,
    was_ready: bool,
}

impl SpareShell {
    fn is_ready(&self) -> bool {
        self.runtime.agent_osc_title() == READY_TITLE
    }
}

/// The one line the hook reads: the folder and the `HERDR_ACTIVE_*` values,
/// a tab before each. The first tab makes a late answer of the terminal, which
/// may be in front, an item of its own. `None` when a line cannot carry them.
fn message(cwd: &Path, env: &[(String, String)]) -> Option<String> {
    // The hook sets HERDR_ACTIVE_PANE_CWD from the folder.
    let values = env
        .iter()
        .filter(|(name, _)| name.starts_with(ACTIVE_ENV_PREFIX) && name != "HERDR_ACTIVE_PANE_CWD");
    let items: Vec<String> = std::iter::once(format!("cd {}", cwd.to_str()?))
        .chain(values.map(|(name, value)| format!("{name}={value}")))
        .collect();
    let message = format!("\t{}\n", items.join("\t"));
    let is_data = !items.iter().any(|item| item.contains(char::is_control));
    (is_data && message.len() <= MAX_MESSAGE).then_some(message)
}

impl App {
    /// The terminal of the spare that runs as `pane_id`.
    pub(crate) fn spare_terminal(&self, pane_id: PaneId) -> Option<&TerminalId> {
        match &self.spare {
            Some(Spare::Started(shell)) if shell.pane_id == pane_id => Some(&shell.terminal_id),
            _ => None,
        }
    }

    /// Ends the spare; the first popup command with `spare = true` gets a new
    /// one.
    pub(crate) fn renew_spare(&mut self, after: Duration) {
        self.spare = None;
        if let Some(binding) = self.spare_command().cloned() {
            self.request_spare(binding, after);
        }
    }

    /// Asks for a spare for the next opening of `binding`, unless there is
    /// one or it gave up.
    pub(super) fn request_spare(&mut self, binding: CustomCommandKeybind, after: Duration) {
        self.spare.get_or_insert_with(|| Spare::Due {
            at: Instant::now() + after,
            binding,
        });
    }

    pub(crate) fn spare_deadline(&self) -> Option<Instant> {
        match self.spare.as_ref()? {
            Spare::Due { at, .. } => Some(*at),
            Spare::Started(shell) => Some(shell.until),
            Spare::GaveUp => None,
        }
    }

    pub(crate) fn tick_spare(&mut self, now: Instant) {
        if self.spare_deadline().is_none_or(|deadline| now < deadline) {
            return;
        }
        self.spare = match self.spare.take() {
            Some(Spare::Due { binding, .. }) => self.start_spare(binding, now),
            Some(Spare::Started(mut shell)) if !shell.was_ready => {
                if shell.is_ready() {
                    shell.was_ready = true;
                    shell.until = now + KEPT_FOR;
                    Some(Spare::Started(shell))
                } else {
                    tracing::warn!(
                        "the spare shell did not get ready; does the shell setup load {HOOK_ENV}? \
                         none starts before the next config reload"
                    );
                    Some(Spare::GaveUp)
                }
            }
            Some(Spare::Started(shell)) => {
                let binding = shell.binding.clone();
                // The old one ends first: never two.
                drop(shell);
                self.start_spare(binding, now)
            }
            other => other,
        };
    }

    fn start_spare(&self, binding: CustomCommandKeybind, now: Instant) -> Option<Spare> {
        #[cfg(unix)]
        if self.view.is_some() {
            return None;
        }
        // Without a window that fits it, any size: its opening resizes it.
        let (rows, cols) = self
            .popup_grid(PopupGeometry::of(&binding))
            .unwrap_or((24, 80));
        let mut env = self.custom_command_env().0;
        env.retain(|(name, _)| !name.starts_with(ACTIVE_ENV_PREFIX));
        env.push((HOOK_ENV.to_owned(), HOOK.to_owned()));
        let pane_id = PaneId::alloc();
        let runtime = self
            .spawn_popup_shell(
                pane_id,
                (rows, cols),
                std::env::home_dir().unwrap_or_else(|| "/".into()),
                &binding.command,
                &PaneLaunchEnv::from_extra(env).without_pane_identity(),
            )
            .inspect_err(|err| tracing::warn!(%err, "failed to start the spare shell"))
            .ok()?;
        Some(Spare::Started(Box::new(SpareShell {
            pane_id,
            terminal_id: TerminalId::alloc(),
            runtime,
            binding,
            until: now + READY_WITHIN,
            was_ready: false,
        })))
    }

    /// Takes the spare for an opening of `binding` and tells it where to go.
    /// `None`: this opening starts a shell of its own.
    pub(super) fn wake_spare(
        &mut self,
        binding: &CustomCommandKeybind,
        (rows, cols): (u16, u16),
        cwd: &Path,
        env: &[(String, String)],
    ) -> Option<SpareShell> {
        let message = message(cwd, env)?;
        let Spare::Started(shell) = self.spare.take_if(|spare| {
            matches!(spare, Spare::Started(shell)
                if shell.binding.command == binding.command && shell.is_ready())
        })?
        else {
            return None;
        };
        // The theme and the window may have changed while it slept.
        shell
            .runtime
            .apply_host_terminal_theme(self.state.host_terminal_theme);
        shell
            .runtime
            .apply_host_terminal_appearance(self.pane_host_terminal_appearance());
        shell.runtime.resize(rows, cols, 0, 0);
        shell
            .runtime
            .try_send_bytes_untracked(message.into())
            .ok()?;
        Some(*shell)
    }
}

#[cfg(all(test, unix))]
impl App {
    /// A spare that runs `command`; its pid.
    pub(crate) fn start_test_spare(&mut self, command: &str) -> u32 {
        self.request_spare(tests::binding(command), START_AFTER);
        self.tick_spare(Instant::now() + START_AFTER);
        let Some(Spare::Started(shell)) = &self.spare else {
            panic!("no spare started");
        };
        shell.runtime.child_pid().expect("its shell")
    }

    pub(crate) fn spare_pane(&self) -> Option<PaneId> {
        match &self.spare {
            Some(Spare::Started(shell)) => Some(shell.pane_id),
            _ => None,
        }
    }
}

#[cfg(all(test, unix))]
pub(crate) mod tests;
