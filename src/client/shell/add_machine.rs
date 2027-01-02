//! The form that adds a machine to this window (fork issue 653). The work behind it is
//! in `client::machine_setup`: the form asks for it through `machine_requests` and gets
//! `MachineEvent`s back.

use super::*;
use crate::cli::interactive_arguments;
use crate::client::endpoint::{default_label, target_host, NewMachine};
use crate::client::machine_setup::{Attempt, MachineEvent, MachineRequest, Progress};
use crate::remote::PersonNeeded;
use crossterm::event::{KeyEventKind, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Field {
    #[default]
    Address,
    Name,
    Session,
}

impl Field {
    pub(super) const ALL: [Self; 3] = [Self::Address, Self::Name, Self::Session];

    fn next(self) -> Option<Self> {
        Self::ALL.get(self as usize + 1).copied()
    }

    fn previous(self) -> Option<Self> {
        (self as usize).checked_sub(1).map(|at| Self::ALL[at])
    }
}

#[derive(Debug, Default)]
pub(super) struct AddMachineOverlay {
    pub(super) address: TextEditor,
    pub(super) name: TextEditor,
    pub(super) session: TextEditor,
    pub(super) focus: Field,
    saved: Vec<SavedSshEndpoint>,
    /// The hosts of the SSH config that are not saved.
    pub(super) hosts: Vec<String>,
    /// The place in `suggestions`, once the person went into the list.
    pub(super) picked: Option<usize>,
    pub(super) step: Step,
}

#[derive(Debug)]
pub(super) enum Step {
    Fill(Note),
    Working {
        machine: NewMachine,
        stage: Stage,
        /// Held for its drop: a form that goes away ends its work.
        running: Running,
    },
    Person {
        machine: NewMachine,
        needed: PersonNeeded,
        /// While the tab is asked for.
        opening: Option<Arc<Attempt>>,
    },
    Failed {
        machine: NewMachine,
        stage: Stage,
        message: String,
    },
}

impl Default for Step {
    fn default() -> Self {
        Self::Fill(Note::None)
    }
}

#[derive(Debug)]
pub(super) enum Note {
    None,
    Wrong(String),
    Cancelled,
}

/// What it is at.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Stage {
    Connect,
    Check,
    Save,
    Saved,
}

#[derive(Debug)]
pub(super) struct Running(Arc<Attempt>);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

/// Where the last draw put it. The buttons are those of every dialog.
#[derive(Clone, Default, PartialEq)]
pub(crate) struct AddMachineHits {
    pub(super) fields: Vec<(Rect, Field)>,
    pub(super) hosts: Vec<(Rect, String)>,
}

impl AddMachineOverlay {
    fn editor(&mut self) -> &mut TextEditor {
        match self.focus {
            Field::Address => &mut self.address,
            Field::Name => &mut self.name,
            Field::Session => &mut self.session,
        }
    }

    /// What stands in an empty field.
    pub(super) fn placeholder(&self, field: Field) -> String {
        match field {
            Field::Address => "studio or dev@studio".into(),
            Field::Name if self.address.trim().is_empty() => "the name of the host".into(),
            Field::Name => default_label(self.address.trim(), &self.machine().session),
            Field::Session => crate::session::DEFAULT_SESSION_NAME.into(),
        }
    }

    /// The hosts that match the typed one, which is not among them.
    pub(super) fn suggestions(&self) -> Vec<&str> {
        let typed = typed_host(self.address.trim());
        let lower = typed.to_lowercase();
        let hosts = self.hosts.iter().map(String::as_str);
        hosts
            .filter(|host| *host != typed && host.to_lowercase().contains(&lower))
            .collect()
    }

    fn machine(&self) -> NewMachine {
        let or = |text: &str, default: &dyn Fn() -> String| match text.trim() {
            "" => default(),
            text => text.to_owned(),
        };
        let target = self.address.trim().to_owned();
        let session = or(&self.session, &|| {
            crate::session::DEFAULT_SESSION_NAME.into()
        });
        NewMachine {
            label: or(&self.name, &|| default_label(&target, &session)),
            target,
            session,
        }
    }

    /// What is wrong with a field, by the checks of the catalog.
    fn wrong(&self, field: Field) -> Option<String> {
        let NewMachine {
            target,
            label,
            session,
        } = &self.machine();
        // One part at a time, next to parts that are right.
        let check =
            |label: &str, target: &str| SavedSshEndpoint::new(label, target, "default").err();
        match field {
            Field::Address if target.is_empty() => {
                Some("type an address: a host of your SSH config, or user@host".into())
            }
            Field::Address if target.starts_with('-') => {
                Some("an address cannot start with -".into())
            }
            Field::Address if target.contains(char::is_whitespace) => {
                Some("an address has no spaces: studio, or dev@studio".into())
            }
            Field::Address => check("name", target),
            Field::Name => check(label, "host").or_else(|| self.machine().same_label(&self.saved)),
            Field::Session => crate::session::validate_name(session).err(),
        }
    }

    fn note(&mut self, note: Note) {
        self.step = Step::Fill(note);
    }

    fn go_to(&mut self, field: Field) {
        self.focus = field;
        self.picked = None;
        self.note(Note::None);
    }

    /// Puts a host in the address, behind the user that is typed.
    fn take_host(&mut self, host: &str) {
        let typed = self.address.trim();
        let user = &typed[..typed.len() - typed_host(typed).len()];
        self.address = TextEditor::from(format!("{user}{host}").as_str());
        self.go_to(Field::Name);
    }

    /// Goes to the next field, or returns the machine after the last one.
    fn go_on(&mut self) -> Option<NewMachine> {
        let picked = self.picked.filter(|_| self.focus == Field::Address);
        let host = picked.and_then(|at| self.suggestions().get(at).map(|host| host.to_string()));
        if let Some(host) = host {
            self.take_host(&host);
            return None;
        }
        if let Some(wrong) = self.wrong(self.focus) {
            self.note(Note::Wrong(wrong));
            return None;
        }
        if let Some(next) = self.focus.next() {
            self.go_to(next);
            return None;
        }
        let wrong = Field::ALL
            .into_iter()
            .find_map(|field| Some((field, self.wrong(field)?)));
        let machine = self.machine();
        let wrong = wrong.or_else(|| Some((Field::Address, machine.same_target(&self.saved)?)));
        if let Some((field, wrong)) = wrong {
            self.go_to(field);
            self.note(Note::Wrong(wrong));
            return None;
        }
        Some(machine)
    }

    fn handle_field_key(&mut self, key: &crate::input::TerminalKey) -> bool {
        let (code, modifiers) = crate::config::normalize_key_combo((key.code, key.modifiers));
        let ctrl = modifiers == KeyModifiers::CONTROL;
        let bare = modifiers.is_empty();
        let shift = modifiers == KeyModifiers::SHIFT;
        let step = match code {
            KeyCode::Tab if bare => {
                self.go_to(self.focus.next().unwrap_or_default());
                return true;
            }
            KeyCode::BackTab | KeyCode::Tab if bare || shift => {
                self.go_to(self.focus.previous().unwrap_or(Field::Session));
                return true;
            }
            KeyCode::Down if bare => Some(true),
            KeyCode::Up if bare => Some(false),
            KeyCode::Char('n') if ctrl => Some(true),
            KeyCode::Char('p') if ctrl => Some(false),
            _ => None,
        };
        if let Some(down) = step {
            self.move_selection(down);
            return true;
        }
        let Some(changed) = self.editor().handle_key(key) else {
            return false;
        };
        if changed {
            self.typed();
        }
        true
    }

    /// Through the hosts under the address, or else through the fields.
    fn move_selection(&mut self, down: bool) {
        let hosts = match self.focus {
            Field::Address => self.suggestions().len(),
            _ => 0,
        };
        if hosts > 0 {
            self.picked = match (self.picked, down) {
                (None, true) => Some(0),
                (Some(at), true) => Some((at + 1).min(hosts - 1)),
                (picked, false) => picked.and_then(|at| at.checked_sub(1)),
            };
        } else if let Some(field) = match down {
            true => self.focus.next(),
            false => self.focus.previous(),
        } {
            self.go_to(field);
        }
    }

    fn typed(&mut self) {
        self.picked = None;
        self.note(Note::None);
    }

    /// Whether an answer to `attempt` is one to this form.
    fn waits_for(&self, attempt: &Arc<Attempt>) -> bool {
        match &self.step {
            Step::Working { running, .. } => Arc::ptr_eq(&running.0, attempt),
            Step::Person {
                opening: Some(opening),
                ..
            } => Arc::ptr_eq(opening, attempt),
            _ => false,
        }
    }
}

/// The host behind `user@`, as far as it is typed.
fn typed_host(typed: &str) -> &str {
    typed.rsplit_once('@').map_or(typed, |(_, host)| host)
}

impl ClientShellConfig {
    /// A window started with `--remote` shows one machine and has no list of others.
    pub(super) fn has_saved_machines(&self) -> bool {
        self.keybinding_source == ClientShellKeybindingSource::Local
    }
}

impl ClientShellState {
    fn add_machine_mut(&mut self) -> Option<&mut AddMachineOverlay> {
        match self.overlay.as_mut() {
            Some(ClientShellOverlay::AddMachine(form)) => Some(form),
            _ => None,
        }
    }

    pub(crate) fn take_machine_requests(&mut self) -> Vec<MachineRequest> {
        std::mem::take(&mut self.machine_requests)
    }

    pub(super) fn open_add_machine(&mut self, outcome: &mut ClientShellInput) {
        if !self.config.has_saved_machines() {
            outcome.repaint |= self.push_endpoint_notice(
                ClientEndpointNoticeKind::Rejected,
                "add_machine",
                "No machines to add here",
                "A window started with --remote shows one machine. Add machines in a window of the Herdr on your own computer.",
            );
            return;
        }
        if matches!(
            self.mode,
            ClientShellMode::Prefix | ClientShellMode::Navigate | ClientShellMode::Resize
        ) {
            self.close_pane_labels();
            self.mode = self.copy_or_terminal_mode();
            self.navigate_workspace_id = None;
        }
        self.overlay = Some(ClientShellOverlay::AddMachine(Box::default()));
        self.machine_requests.push(MachineRequest::Look);
        outcome.repaint = true;
    }

    fn close_add_machine(&mut self, outcome: &mut ClientShellInput) {
        self.overlay = None;
        outcome.repaint = true;
    }

    /// What Enter and the first button do.
    fn accept_add_machine(&mut self, outcome: &mut ClientShellInput) {
        let local = self
            .endpoints
            .iter()
            .find(|endpoint| endpoint.endpoint_id.is_local());
        let workspace_id = local
            .and_then(|endpoint| endpoint.snapshot.as_deref())
            .and_then(|snapshot| snapshot.focused_workspace_id.clone());
        let Some(form) = self.add_machine_mut() else {
            return;
        };
        outcome.repaint = true;
        let machine = match &mut form.step {
            Step::Fill(_) => form.go_on(),
            Step::Working {
                stage: Stage::Saved,
                ..
            } => return self.close_add_machine(outcome),
            Step::Working { .. } => None,
            Step::Person {
                machine, opening, ..
            } => {
                if opening.is_none() {
                    let attempt = Arc::new(Attempt::default());
                    *opening = Some(Arc::clone(&attempt));
                    let request = MachineRequest::OpenTab {
                        machine: machine.clone(),
                        workspace_id,
                        attempt,
                    };
                    self.machine_requests.push(request);
                }
                None
            }
            Step::Failed { machine, .. } => Some(machine.clone()),
        };
        if let Some(machine) = machine {
            let attempt = Arc::new(Attempt::default());
            form_step(
                self,
                Step::Working {
                    machine: machine.clone(),
                    stage: Stage::Connect,
                    running: Running(Arc::clone(&attempt)),
                },
            );
            self.machine_requests
                .push(MachineRequest::Add { machine, attempt });
        }
    }

    /// What Esc and the second button do: a step back, and out of the form.
    fn leave_add_machine(&mut self, outcome: &mut ClientShellInput) {
        let Some(form) = self.add_machine_mut() else {
            return;
        };
        match &form.step {
            Step::Working {
                stage: Stage::Connect | Stage::Check,
                running,
                ..
            } => {
                // It is being saved in this moment otherwise.
                if running.0.cancel() {
                    form.note(Note::Cancelled);
                }
            }
            Step::Working {
                stage: Stage::Save, ..
            } => {}
            Step::Person { opening: None, .. } | Step::Failed { .. } => form.note(Note::None),
            Step::Fill(_) | Step::Working { .. } | Step::Person { .. } => {
                self.close_add_machine(outcome);
            }
        }
        outcome.repaint = true;
    }

    pub(super) fn insert_add_machine_text(&mut self, text: &str) -> bool {
        let Some(form) = self.add_machine_mut() else {
            return false;
        };
        if matches!(form.step, Step::Fill(_)) && form.editor().insert(text) {
            form.typed();
        }
        true
    }

    pub(super) fn route_add_machine_key(
        &mut self,
        key: &crate::input::TerminalKey,
        outcome: &mut ClientShellInput,
    ) {
        if key.kind == KeyEventKind::Release {
            return;
        }
        // The key that opened the form, or went to the last step, can still be down.
        let held = key.kind == KeyEventKind::Repeat;
        match key.code {
            KeyCode::Enter if !held => self.accept_add_machine(outcome),
            KeyCode::Esc if !held => self.leave_add_machine(outcome),
            KeyCode::Enter | KeyCode::Esc => {}
            _ => {
                if let Some(form) = self.add_machine_mut() {
                    if matches!(form.step, Step::Fill(_)) {
                        outcome.repaint |= form.handle_field_key(key);
                    }
                }
            }
        }
    }

    pub(super) fn route_add_machine_mouse(
        &mut self,
        mouse: MouseEvent,
        outcome: &mut ClientShellInput,
    ) {
        let point = (mouse.column, mouse.row);
        let on = |rect: Rect| contains(rect, point);
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) if on(self.hits.overlay_primary) => {
                return self.accept_add_machine(outcome);
            }
            MouseEventKind::Down(MouseButton::Left) if on(self.hits.overlay_cancel) => {
                return self.leave_add_machine(outcome);
            }
            _ => {}
        }
        let hits = &self.hits.add_machine;
        let host = hits.hosts.iter().find(|(rect, _)| on(*rect));
        let host = host.map(|(_, host)| host.clone());
        let field = hits.fields.iter().find(|(rect, _)| on(*rect));
        let field = field.map(|(_, field)| *field);
        let Some(form) = self.add_machine_mut() else {
            return;
        };
        if !matches!(form.step, Step::Fill(_)) {
            return;
        }
        match (mouse.kind, host, field) {
            (MouseEventKind::Down(MouseButton::Left), Some(host), _) => form.take_host(&host),
            (MouseEventKind::Down(MouseButton::Left), None, Some(field)) => form.go_to(field),
            (MouseEventKind::ScrollDown, Some(_), _) => form.move_selection(true),
            (MouseEventKind::ScrollUp, Some(_), _) => form.move_selection(false),
            _ => return,
        }
        outcome.repaint = true;
    }

    /// An answer from the work behind the form.
    pub(crate) fn handle_machine_event(&mut self, event: MachineEvent) -> ClientShellInput {
        let mut outcome = ClientShellInput::default();
        let Some(form) = self.add_machine_mut() else {
            return outcome;
        };
        let (attempt, progress) = match event {
            MachineEvent::Found { saved, hosts } => {
                let known = |host: &String| {
                    let mut saved = saved.iter();
                    saved.any(|profile| target_host(&profile.target) == host)
                };
                form.hosts = hosts.into_iter().filter(|host| !known(host)).collect();
                form.saved = saved;
                form.picked = None;
                outcome.repaint = true;
                return outcome;
            }
            MachineEvent::Progress(attempt, progress) => (attempt, progress),
        };
        if !form.waits_for(&attempt) {
            return outcome;
        }
        outcome.repaint = true;
        let (machine, at) = match &form.step {
            Step::Working { machine, stage, .. } => (machine.clone(), *stage),
            Step::Person { machine, .. } => (machine.clone(), Stage::Check),
            _ => return outcome,
        };
        let failed = |message| Step::Failed {
            machine: machine.clone(),
            stage: at,
            message,
        };
        match progress {
            Progress::Connected => form.reach(Stage::Check),
            Progress::Checked => form.reach(Stage::Save),
            Progress::Saved => form.reach(Stage::Saved),
            Progress::Finished => self.close_add_machine(&mut outcome),
            Progress::Person(needed) => {
                form.step = Step::Person {
                    machine,
                    needed,
                    opening: None,
                };
            }
            Progress::Failed(message) => form.step = failed(message),
            Progress::Tab(Ok(tab_id)) => {
                self.close_add_machine(&mut outcome);
                self.focus_or_activate(
                    ClientEndpointId::Local,
                    ClientEndpointFocusTarget::Tab(tab_id),
                    &mut outcome,
                );
            }
            Progress::Tab(Err(error)) => {
                form.step = failed(format!(
                    "No tab: {error}. Run this in a terminal: {}",
                    command_line(&machine)
                ));
            }
        }
        outcome
    }
}

impl AddMachineOverlay {
    fn reach(&mut self, to: Stage) {
        if let Step::Working { stage, .. } = &mut self.step {
            *stage = to;
        }
    }
}

fn form_step(state: &mut ClientShellState, step: Step) {
    if let Some(form) = state.add_machine_mut() {
        form.step = step;
    }
}

/// The interactive command, for a person to copy into a shell.
fn command_line(machine: &NewMachine) -> String {
    let words = interactive_arguments(machine);
    let words = words.iter().map(|word| crate::remote::shell_quote(word));
    std::iter::once(crate::build_info::program_name().to_owned())
        .chain(words)
        .collect::<Vec<_>>()
        .join(" ")
}
