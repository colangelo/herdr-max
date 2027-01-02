//! Whether the agent of a pane is still the one the last full look found.
//!
//! A full look lists the job in front, behind a wrapper a second one, and each
//! list makes the system go through every process it has. An agent that sits in
//! a pane for hours gives the same answer each time, so [`SameAgent`] remembers
//! its process and asks only about that one.

use std::time::{Duration, Instant};

use crate::detect::Agent;
use crate::platform::ProcessMark;

/// How often the full look runs all the same. An agent that takes over inside
/// the same process group, while the first one lives on, shows in nothing
/// cheaper, and a message must not go to the wrong one for long.
const FULL_LOOK_EVERY: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Eq)]
struct Seen {
    agent: Agent,
    pid: u32,
    mark: ProcessMark,
}

#[derive(Debug, Default)]
pub(super) struct SameAgent {
    seen: Option<Seen>,
    /// Until when the short look may answer. Empty until two full looks in a
    /// row agree: a program can turn into another one between the look that
    /// found it and the reading of its mark.
    until: Option<Instant>,
}

impl SameAgent {
    /// Takes the answer of a full look: the agent and its process.
    pub(super) fn found(
        &mut self,
        agent: Option<Agent>,
        pid: Option<u32>,
        now: Instant,
        mark: impl FnOnce(u32) -> Option<ProcessMark>,
    ) {
        let seen = agent
            .zip(pid)
            .and_then(|(agent, pid)| mark(pid).map(|mark| Seen { agent, pid, mark }));
        self.until = (seen.is_some() && seen == self.seen).then(|| now + FULL_LOOK_EVERY);
        self.seen = seen;
    }

    /// The short look: the same process, in the same group, under the same
    /// name. Only for a pane whose groups in front have not moved.
    pub(super) fn still_there(
        &self,
        current: Option<Agent>,
        now: Instant,
        mark: impl FnOnce(u32) -> Option<ProcessMark>,
    ) -> bool {
        let Some(seen) = self.seen.as_ref() else {
            return false;
        };
        self.until.is_some_and(|until| now < until)
            && current == Some(seen.agent)
            && mark(seen.pid).as_ref() == Some(&seen.mark)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PID: u32 = 40;

    fn mark(started: u64, group: u32, name: &str) -> Option<ProcessMark> {
        Some(ProcessMark {
            started,
            group,
            name: name.to_string(),
        })
    }

    fn claude(pid: u32) -> Option<ProcessMark> {
        (pid == PID).then(|| mark(7, 30, "claude")).flatten()
    }

    fn known(now: Instant) -> SameAgent {
        let mut same = SameAgent::default();
        same.found(Some(Agent::Claude), Some(PID), now, claude);
        same.found(Some(Agent::Claude), Some(PID), now, claude);
        same
    }

    #[test]
    fn the_same_process_answers_until_the_full_look_is_due() {
        let now = Instant::now();
        let same = known(now);

        assert!(same.still_there(Some(Agent::Claude), now, claude));
        let just_before = now + FULL_LOOK_EVERY - Duration::from_millis(1);
        assert!(same.still_there(Some(Agent::Claude), just_before, claude));
        assert!(!same.still_there(Some(Agent::Claude), now + FULL_LOOK_EVERY, claude));
    }

    #[test]
    fn one_look_alone_is_not_enough() {
        let now = Instant::now();
        let mut same = SameAgent::default();
        same.found(Some(Agent::Claude), Some(PID), now, claude);

        assert!(!same.still_there(Some(Agent::Claude), now, claude));
    }

    #[test]
    fn looks_that_disagree_start_again() {
        let now = Instant::now();
        let mut same = known(now);
        same.found(Some(Agent::Codex), Some(PID), now, claude);
        assert!(!same.still_there(Some(Agent::Codex), now, claude));

        let mut same = known(now);
        same.found(Some(Agent::Claude), Some(41), now, |_| {
            mark(7, 30, "claude")
        });
        assert!(!same.still_there(Some(Agent::Claude), now, |_| mark(7, 30, "claude")));
    }

    #[test]
    fn a_process_that_changed_is_looked_at_in_full() {
        let now = Instant::now();
        let same = known(now);

        for (why, now_it_is) in [
            ("gone", None),
            ("its number went to a later one", mark(8, 30, "claude")),
            ("in another group", mark(7, 31, "claude")),
            ("it became another program", mark(7, 30, "codex")),
        ] {
            assert!(
                !same.still_there(Some(Agent::Claude), now, |_| now_it_is),
                "{why}"
            );
        }
    }

    #[test]
    fn an_agent_the_pane_does_not_hold_is_not_confirmed() {
        let now = Instant::now();
        let same = known(now);

        assert!(!same.still_there(None, now, claude));
        assert!(!same.still_there(Some(Agent::Codex), now, claude));
    }

    #[test]
    fn a_look_that_finds_no_agent_forgets_it() {
        let now = Instant::now();
        let mut same = known(now);
        same.found(None, None, now, claude);

        assert!(!same.still_there(Some(Agent::Claude), now, claude));
        same.found(Some(Agent::Claude), Some(PID), now, claude);
        assert!(!same.still_there(Some(Agent::Claude), now, claude));
    }

    // A wrapper script that replaces itself keeps its number, start and group.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn the_mark_of_a_real_process_shows_that_it_became_another_program() {
        use std::io::{BufRead, BufReader};

        let mut child = std::process::Command::new("/bin/sh")
            .args(["-c", "echo up; read go; exec sleep 30"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let pid = child.id();
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let before = crate::platform::process_mark(pid).unwrap();
        assert_eq!(
            Some(before.started),
            crate::platform::process_start_token(pid)
        );
        // SAFETY: getpgid only reads the group of a process.
        assert_eq!(before.group as i32, unsafe { libc::getpgid(pid as i32) });

        std::io::Write::write_all(child.stdin.as_mut().unwrap(), b"go\n").unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        let after = loop {
            let mark = crate::platform::process_mark(pid).unwrap();
            if mark != before || Instant::now() > deadline {
                break mark;
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(after.name, "sleep");
        assert_eq!((after.started, after.group), (before.started, before.group));

        // Dead but not yet waited for: nobody is there any more.
        child.kill().unwrap();
        while crate::platform::process_mark(pid).is_some() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(crate::platform::process_mark(pid), None);
        child.wait().unwrap();
    }
}
