pub(crate) mod actor;
pub(crate) mod backend;
#[cfg(unix)]
pub(crate) mod fd;

/// A last-moment check the writer runs right before it sends the Enter of a
/// queued submission, after the delay that follows the text. `Err` means do
/// not send the Enter: the writer answers the submission with that error.
/// A caller that passes no gate gets today's behaviour (fork issue 514).
pub(crate) type SubmitGate = std::sync::Arc<dyn Fn() -> std::io::Result<()> + Send + Sync>;

/// The error kind a [`SubmitGate`] refusal carries, so the waiter can tell
/// "the gate stopped the Enter" from a write failure.
pub(crate) const SUBMIT_GATE_REFUSED: std::io::ErrorKind = std::io::ErrorKind::Interrupted;
