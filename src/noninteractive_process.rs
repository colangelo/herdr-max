use std::{
    ffi::OsStr,
    io::{self, Read},
    process::{Child, Command, Output, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

/// Builds a subprocess whose stdio is controlled by the caller and which never opens a Windows console.
pub(crate) fn command(program: impl AsRef<OsStr>) -> Command {
    let mut command = Command::new(program);
    crate::platform::configure_background_command(&mut command);
    command
}

pub(crate) fn curl_command() -> Command {
    command("curl")
}

/// How often a bounded wait looks at the child.
const WAIT_POLL: Duration = Duration::from_millis(20);

#[derive(Clone, Copy)]
enum Pipe {
    Stdout,
    Stderr,
}

/// Runs `command` to completion like `Command::output`, but gives up after
/// `timeout`: the child and everything it started are killed, the child is
/// reaped, and the error (kind `TimedOut`) names the program. The deadline
/// also covers reading the output, which a grandchild can hold open after the
/// child exits. Stdin is closed; stdout and stderr are captured, and a failed
/// read is an error rather than a shorter output.
pub(crate) fn output_with_timeout(command: &mut Command, timeout: Duration) -> io::Result<Output> {
    let program = command.get_program().to_string_lossy().into_owned();
    crate::platform::isolate_background_command(command);
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    // Drain both pipes while waiting so a chatty child cannot block on a full pipe.
    let (sender, pipes) = mpsc::channel();
    drain(child.stdout.take(), Pipe::Stdout, sender.clone());
    drain(child.stderr.take(), Pipe::Stderr, sender);
    let deadline = Instant::now() + timeout;
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if Instant::now() >= deadline {
            return Err(stop(&mut child, &program, timeout));
        }
        thread::sleep(WAIT_POLL);
    };
    let (mut stdout, mut stderr) = (None, None);
    while stdout.is_none() || stderr.is_none() {
        match pipes.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok((Pipe::Stdout, bytes)) => stdout = Some(bytes?),
            Ok((Pipe::Stderr, bytes)) => stderr = Some(bytes?),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                return Err(stop(&mut child, &program, timeout))
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(io::Error::other(format!(
                    "reading the output of `{program}` failed"
                )))
            }
        }
    }
    Ok(Output {
        status,
        stdout: stdout.unwrap_or_default(),
        stderr: stderr.unwrap_or_default(),
    })
}

/// Kills the child's process tree and reaps the child. A reader still blocked
/// on a pipe some survivor holds is left to finish on its own.
fn stop(child: &mut Child, program: &str, timeout: Duration) -> io::Error {
    crate::platform::kill_background_child(child);
    let _ = child.wait();
    io::Error::new(
        io::ErrorKind::TimedOut,
        format!(
            "`{program}` did not finish within {}s and was stopped",
            timeout.as_secs_f32()
        ),
    )
}

fn drain<R: Read + Send + 'static>(
    pipe: Option<R>,
    which: Pipe,
    sender: mpsc::Sender<(Pipe, io::Result<Vec<u8>>)>,
) {
    thread::spawn(move || {
        let mut bytes = Vec::new();
        let read = match pipe {
            Some(mut pipe) => pipe.read_to_end(&mut bytes).map(|_| bytes),
            None => Ok(bytes),
        };
        let _ = sender.send((which, read));
    });
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_child_that_outlives_the_timeout_is_killed_with_an_error_naming_it() {
        let started = Instant::now();
        let mut command = command("sleep");
        command.arg("30");
        let err = output_with_timeout(&mut command, Duration::from_millis(150)).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        assert!(err.to_string().contains("sleep"), "{err}");
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    /// Runs `script` under `sh` with a pid file (named after `name`) as `$1`,
    /// times it out, and returns the pid the script wrote there.
    fn time_out_script(name: &str, script: &str) -> i32 {
        let pid_file =
            std::env::temp_dir().join(format!("herdr-timeout-{}-{name}", std::process::id()));
        let _ = std::fs::remove_file(&pid_file);
        let started = Instant::now();
        let mut command = command("sh");
        command.args(["-c", script, "sh"]).arg(&pid_file);
        let err = output_with_timeout(&mut command, Duration::from_millis(500)).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut, "{err}");
        assert!(started.elapsed() < Duration::from_secs(10));
        let pid = std::fs::read_to_string(&pid_file).unwrap();
        let _ = std::fs::remove_file(&pid_file);
        pid.trim().parse().unwrap()
    }

    fn is_gone_soon(pid: i32) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            // SAFETY: signal 0 only checks that the process exists.
            if unsafe { libc::kill(pid, 0) } != 0 {
                return true;
            }
            thread::sleep(Duration::from_millis(20));
        }
        false
    }

    #[test]
    fn a_grandchild_holding_the_output_open_after_the_child_exits_times_out_and_is_killed() {
        let grandchild = time_out_script("exited", r#"sleep 30 & echo $! >"$1"; exit 0"#);
        assert!(is_gone_soon(grandchild), "grandchild {grandchild} survived");
    }

    #[test]
    fn a_timeout_kills_what_the_child_started() {
        let grandchild = time_out_script("running", r#"sleep 30 & echo $! >"$1"; wait"#);
        assert!(is_gone_soon(grandchild), "grandchild {grandchild} survived");
    }

    #[test]
    fn a_child_that_finishes_in_time_returns_its_output() {
        let mut command = command("sh");
        command.args(["-c", "echo out; echo err >&2; exit 3"]);
        let output = output_with_timeout(&mut command, Duration::from_secs(10)).unwrap();
        assert_eq!(output.status.code(), Some(3));
        assert_eq!(String::from_utf8_lossy(&output.stdout), "out\n");
        assert_eq!(String::from_utf8_lossy(&output.stderr), "err\n");
    }
}
