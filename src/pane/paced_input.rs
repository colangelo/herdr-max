//! Input that reaches a program in several writes with a pause before each,
//! as a person types it (`agent.message`). The pane's writer keeps the order
//! and waits out the pauses, so the server's main loop never does, and
//! whatever else is typed meanwhile goes after the last of these writes.

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;

use super::{InputActivity, PaneRuntime, SubmitGate, SUBMIT_GATE_REFUSED};

/// One write: `bytes`, `after` the write before it is out.
pub(crate) struct PacedWrite {
    pub(crate) after: Duration,
    pub(crate) bytes: Bytes,
}

/// The writes of one [`PaneRuntime::queue_paced_input`], on their way.
pub(crate) struct PacedInput {
    replies: Vec<Receiver<io::Result<()>>>,
    /// Why the pane's queue took no more of them.
    refused: Option<io::Error>,
    /// Set once one write did not go out: no later one may, or the program
    /// gets a text with a hole in it.
    halted: Arc<AtomicBool>,
    input: Arc<InputActivity>,
}

impl PacedInput {
    /// Waits for the writes: how many went out, and what stopped the rest.
    pub(crate) fn wait(mut self) -> (usize, io::Result<()>) {
        let mut written = 0;
        for reply in std::mem::take(&mut self.replies) {
            let result = reply.recv().unwrap_or_else(|_| {
                Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "the pane closed before the input was out",
                ))
            });
            if let Err(err) = result {
                self.halted.store(true, Ordering::Release);
                return (written, Err(self.refused.take().unwrap_or(err)));
            }
            written += 1;
        }
        (written, self.refused.take().map_or(Ok(()), Err))
    }
}

impl Drop for PacedInput {
    fn drop(&mut self) {
        self.input.submit_settled();
    }
}

impl PaneRuntime {
    /// Queues `writes` and returns at once. `gate` runs right before each of
    /// them; once it refuses one, that one and all after it stay unsent.
    pub(crate) fn queue_paced_input(
        &self,
        writes: Vec<PacedWrite>,
        gate: SubmitGate,
    ) -> PacedInput {
        self.take_back_own_size();
        self.input.submit_queued();
        let halted = Arc::new(AtomicBool::new(false));
        let gate: SubmitGate = {
            let halted = Arc::clone(&halted);
            Arc::new(move || {
                if halted.load(Ordering::Acquire) {
                    return Err(io::Error::new(
                        SUBMIT_GATE_REFUSED,
                        "the input before this one was not sent",
                    ));
                }
                gate().inspect_err(|_| halted.store(true, Ordering::Release))
            })
        };
        let mut queued = PacedInput {
            replies: Vec::with_capacity(writes.len()),
            refused: None,
            halted,
            input: Arc::clone(&self.input),
        };
        #[cfg(test)]
        if let super::runtime_io::PaneIo::TestChannel { sender, .. } = &self.io {
            queued.replies = test_writer(sender.clone(), writes, gate);
            return queued;
        }
        for PacedWrite { after, bytes } in writes {
            // A submission with no text is exactly this: the pause, the gate,
            // then one write, with everything queued later held back.
            let reply = self.io.queue_user_input_submission_gated(
                Bytes::new(),
                bytes,
                after,
                None,
                Some(Arc::clone(&gate)),
            );
            match reply {
                Ok(reply) => queued.replies.push(reply),
                Err(err) => {
                    queued.halted.store(true, Ordering::Release);
                    queued.refused = Some(err);
                    break;
                }
            }
        }
        queued
    }
}

/// The writer of a test channel: one thread, so the order is kept.
#[cfg(test)]
fn test_writer(
    sender: tokio::sync::mpsc::Sender<Bytes>,
    writes: Vec<PacedWrite>,
    gate: SubmitGate,
) -> Vec<Receiver<io::Result<()>>> {
    let (answers, replies): (Vec<_>, Vec<_>) =
        writes.iter().map(|_| std::sync::mpsc::channel()).unzip();
    std::thread::spawn(move || {
        for (PacedWrite { after, bytes }, answer) in writes.into_iter().zip(answers) {
            std::thread::sleep(after);
            let result = gate().and_then(|()| sender.try_send(bytes).map_err(io::Error::other));
            let _ = answer.send(result);
        }
    });
    replies
}

#[cfg(all(test, unix))]
mod tests {
    use super::super::runtime_characterization_tests::{spawn_sh, wait_for_file, Scratch};
    use super::super::PaneLaunchEnv;
    use super::*;
    use std::sync::Mutex;

    fn write(after_ms: u64, bytes: &'static [u8]) -> PacedWrite {
        PacedWrite {
            after: Duration::from_millis(after_ms),
            bytes: Bytes::from_static(bytes),
        }
    }

    /// A pane whose program writes each byte it gets to `in.bin`.
    async fn recording_pane(scratch: &Scratch) -> PaneRuntime {
        let (runtime, _events) = spawn_sh(
            &scratch.0,
            "stty raw -echo\necho ready > ready\nexec dd bs=1 2>/dev/null > in.bin",
            &[],
            &PaneLaunchEnv::default(),
            24,
            80,
            0,
        );
        wait_for_file(&scratch.path("ready"), |text| text.ends_with('\n')).await;
        runtime
    }

    // #669: the pauses are the writer's, and a key typed meanwhile still
    // comes after the Enter, never into the middle of the text.
    #[tokio::test]
    async fn the_writer_takes_the_pauses_and_keeps_later_input_behind() {
        let scratch = Scratch::new("paced");
        let runtime = recording_pane(&scratch).await;
        let threads = Arc::new(Mutex::new(Vec::new()));
        let gate: SubmitGate = {
            let threads = Arc::clone(&threads);
            Arc::new(move || {
                threads.lock().unwrap().push(std::thread::current().id());
                Ok(())
            })
        };

        let started = std::time::Instant::now();
        let sending = runtime.queue_paced_input(
            vec![write(0, b"ab"), write(500, b"cd"), write(500, b"\r")],
            gate,
        );
        assert!(
            started.elapsed() < Duration::from_millis(500),
            "the caller waits out no pause"
        );
        runtime
            .try_send_bytes(Bytes::from_static(b"z"))
            .expect("a key typed meanwhile");
        assert!(runtime.input_activity().submit_pending());

        let (written, result) = tokio::task::spawn_blocking(move || sending.wait())
            .await
            .unwrap();
        assert!(result.is_ok(), "{result:?}");
        assert_eq!(written, 3);
        assert!(started.elapsed() >= Duration::from_secs(1), "two pauses");
        assert!(!runtime.input_activity().submit_pending());
        let typed = wait_for_file(&scratch.path("in.bin"), |text| text.ends_with('z')).await;
        runtime.shutdown();

        assert_eq!(typed, "abcd\rz");
        let threads = threads.lock().unwrap();
        assert_eq!(threads.len(), 3, "one look before each write");
        assert!(
            !threads.contains(&std::thread::current().id()),
            "the caller never waits for a write"
        );
    }

    #[tokio::test]
    async fn after_a_refused_write_none_of_the_rest_is_sent() {
        let scratch = Scratch::new("paced-refused");
        let runtime = recording_pane(&scratch).await;
        let looks = Arc::new(Mutex::new(0));
        let gate: SubmitGate = {
            let looks = Arc::clone(&looks);
            Arc::new(move || {
                let mut looks = looks.lock().unwrap();
                *looks += 1;
                // Only the third look refuses: the fourth would let the
                // Enter through to whatever made it refuse.
                if *looks == 3 {
                    return Err(io::Error::new(SUBMIT_GATE_REFUSED, "a prompt is open"));
                }
                Ok(())
            })
        };

        let sending = runtime.queue_paced_input(
            vec![
                write(0, b"ab"),
                write(5, b"cd"),
                write(5, b"ef"),
                write(5, b"\r"),
            ],
            gate,
        );
        runtime
            .try_send_bytes(Bytes::from_static(b"z"))
            .expect("a key typed meanwhile");
        let (written, result) = tokio::task::spawn_blocking(move || sending.wait())
            .await
            .unwrap();
        assert_eq!(written, 2);
        assert_eq!(result.unwrap_err().to_string(), "a prompt is open");
        assert!(!runtime.input_activity().submit_pending());

        let typed = wait_for_file(&scratch.path("in.bin"), |text| text.ends_with('z')).await;
        runtime.shutdown();
        assert_eq!(typed, "abcdz", "the pane still takes input");
        assert_eq!(*looks.lock().unwrap(), 3);
    }
}
