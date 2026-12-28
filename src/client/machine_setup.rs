//! The work behind the add-machine form (fork issue 653). It runs on threads of its
//! own: the form asks for it with a [`MachineRequest`] and hears of it in
//! [`MachineEvent`]s.

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::Arc;
use std::time::Duration;

use super::endpoint::{EndpointCatalog, NewMachine, SaveError, SavedSshEndpoint};
use super::ClientLoopEvent;
use crate::remote::{PersonNeeded, UnattendedError};

/// How long the form says that the machine is saved.
const SAVED_SHOWS: Duration = Duration::from_millis(1500);

/// One try to add a machine. The form and the work on it hold the same one, so an
/// answer to an older try is known as such.
#[derive(Debug, Default)]
pub(crate) struct Attempt {
    phase: AtomicU8,
    /// What the SSH commands look at.
    pub(crate) cancelled: Arc<AtomicBool>,
}

const RUNNING: u8 = 0;
const CANCELLED: u8 = 1;
const SAVING: u8 = 2;

impl Attempt {
    fn step(&self, to: u8) -> bool {
        self.phase
            .compare_exchange(RUNNING, to, Ordering::AcqRel, Ordering::Acquire)
            .is_ok()
    }

    /// Ends it with nothing saved. `false` when it is being saved already.
    pub(crate) fn cancel(&self) -> bool {
        let ended = self.step(CANCELLED);
        if ended {
            self.cancelled.store(true, Ordering::Release);
        }
        ended || self.phase.load(Ordering::Acquire) == CANCELLED
    }

    /// From here on nothing cancels it. `false` when something did.
    fn start_saving(&self) -> bool {
        self.step(SAVING)
    }
}

#[derive(Debug)]
pub(crate) enum MachineRequest {
    /// The machines that are saved, and the hosts of the SSH config.
    Look,
    Add {
        machine: NewMachine,
        attempt: Arc<Attempt>,
    },
    /// The interactive command in a new tab on this computer.
    OpenTab {
        machine: NewMachine,
        workspace_id: Option<String>,
        attempt: Arc<Attempt>,
    },
}

#[derive(Debug)]
pub(crate) enum MachineEvent {
    Found {
        saved: Vec<SavedSshEndpoint>,
        hosts: Vec<String>,
    },
    Progress(Arc<Attempt>, Progress),
}

#[derive(Debug)]
pub(crate) enum Progress {
    Connected,
    Checked,
    Saved,
    /// The form said long enough that it is saved.
    Finished,
    Person(PersonNeeded),
    Failed(String),
    /// The id of the tab, or why there is none.
    Tab(Result<String, String>),
}

/// Starts what the form asked for since the last turn of the loop.
pub(super) fn start(
    requests: Vec<MachineRequest>,
    event_tx: &tokio::sync::mpsc::Sender<ClientLoopEvent>,
) {
    for request in requests {
        let event_tx = event_tx.clone();
        std::thread::spawn(move || {
            run(request, |event| {
                // The window can be gone by now.
                let _ = event_tx.blocking_send(ClientLoopEvent::Machine(event));
            });
        });
    }
}

fn run(request: MachineRequest, tell: impl Fn(MachineEvent)) {
    match request {
        MachineRequest::Look => tell(MachineEvent::Found {
            saved: EndpointCatalog::load_profiles().unwrap_or_default(),
            hosts: crate::remote::configured_ssh_hosts(),
        }),
        MachineRequest::Add { machine, attempt } => {
            let last = add(
                &attempt,
                || fits(&machine, &EndpointCatalog::load()?),
                |connected| {
                    crate::remote::prepare_saved_ssh_unattended(
                        &machine.target,
                        &machine.session,
                        Arc::clone(&attempt.cancelled),
                        connected,
                    )
                },
                |metadata| machine.save(metadata, |catalog| fits(&machine, catalog)),
                |progress| tell(MachineEvent::Progress(Arc::clone(&attempt), progress)),
            );
            let saved = matches!(last, Progress::Saved);
            tell(MachineEvent::Progress(Arc::clone(&attempt), last));
            if saved {
                std::thread::sleep(SAVED_SHOWS);
                tell(MachineEvent::Progress(attempt, Progress::Finished));
            }
        }
        MachineRequest::OpenTab {
            machine,
            workspace_id,
            attempt,
        } => {
            let tab = crate::cli::open_add_machine_tab(&machine, workspace_id);
            tell(MachineEvent::Progress(attempt, Progress::Tab(tab)));
        }
    }
}

fn fits(machine: &NewMachine, catalog: &EndpointCatalog) -> Result<(), String> {
    machine.taken(&catalog.ssh)?;
    machine.fits(catalog)
}

/// Checks, prepares and saves. Returns how it ended; nothing is saved but with
/// [`Progress::Saved`].
fn add<M, I>(
    attempt: &Attempt,
    check: impl FnOnce() -> Result<(), String>,
    prepare: impl FnOnce(&dyn Fn()) -> Result<M, UnattendedError>,
    save: impl FnOnce(M) -> Result<I, SaveError>,
    tell: impl Fn(Progress),
) -> Progress {
    if let Err(error) = check() {
        return Progress::Failed(error);
    }
    let prepared = match prepare(&|| tell(Progress::Connected)) {
        Ok(prepared) => prepared,
        Err(UnattendedError::Person(needed)) => return Progress::Person(needed),
        Err(UnattendedError::Failed(error)) => return Progress::Failed(error.to_string()),
    };
    if !attempt.start_saving() {
        return Progress::Failed("cancelled".into());
    }
    tell(Progress::Checked);
    match save(prepared) {
        Ok(_) => Progress::Saved,
        Err(SaveError::Refused(error)) => Progress::Failed(error),
        Err(SaveError::Failed(error)) => Progress::Failed(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::io;

    /// Runs an attempt. Returns the steps it told, how it ended, and whether it saved.
    fn result(
        attempt: &Attempt,
        prepare: impl FnOnce(&dyn Fn()) -> Result<(), UnattendedError>,
        save: Result<(), SaveError>,
    ) -> (Vec<String>, Progress, bool) {
        let steps = RefCell::new(Vec::new());
        let saved = std::cell::Cell::new(false);
        let last = add(
            attempt,
            || Ok(()),
            prepare,
            |()| {
                saved.set(true);
                save
            },
            |step| steps.borrow_mut().push(format!("{step:?}")),
        );
        (steps.into_inner(), last, saved.get())
    }

    #[test]
    fn a_machine_is_saved_after_the_checks() {
        let attempt = Attempt::default();
        let prepare = |connected: &dyn Fn()| {
            connected();
            Ok(())
        };
        let (steps, last, saved) = result(&attempt, prepare, Ok(()));
        assert_eq!(steps, ["Connected", "Checked"]);
        assert!(matches!(last, Progress::Saved) && saved);
        assert!(!attempt.cancel(), "too late");
        let refused = Err(SaveError::Refused("taken".into()));
        let (_, last, _) = result(&Attempt::default(), prepare, refused);
        assert!(matches!(last, Progress::Failed(error) if error == "taken"));
    }

    #[test]
    fn a_failure_a_person_and_a_cancel_save_nothing() {
        let failed = |_: &dyn Fn()| Err(io::Error::other("no route").into());
        let (_, last, saved) = result(&Attempt::default(), failed, Ok(()));
        assert!(matches!(last, Progress::Failed(error) if error == "no route") && !saved);

        let person = |_: &dyn Fn()| Err(UnattendedError::Person(PersonNeeded::Install));
        let (_, last, saved) = result(&Attempt::default(), person, Ok(()));
        assert!(matches!(last, Progress::Person(PersonNeeded::Install)) && !saved);

        // Cancelled in the last moment of the checks.
        let attempt = Attempt::default();
        let cancel = |_: &dyn Fn()| {
            assert!(attempt.cancel() && attempt.cancel());
            assert!(attempt.cancelled.load(Ordering::Acquire));
            Ok(())
        };
        let (_, last, saved) = result(&attempt, cancel, Ok(()));
        assert!(matches!(last, Progress::Failed(_)) && !saved);
    }

    #[test]
    fn a_machine_that_does_not_fit_connects_nowhere() {
        let last = add(
            &Attempt::default(),
            || Err("taken".to_owned()),
            |_| -> Result<(), UnattendedError> { panic!("connected") },
            |()| -> Result<(), SaveError> { panic!("saved") },
            |_| panic!("a step"),
        );
        assert!(matches!(last, Progress::Failed(error) if error == "taken"));
    }
}
