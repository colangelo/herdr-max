//! One framed connection to a herdr-core session (openspec/changes/core-backend, D2 and D3).
//!
//! The writer is a mutex over the socket; one reader thread routes channel 0
//! (JSON-RPC replies and notifications) and each attach stream's frames to the
//! pane that owns the stream.

use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tracing::{debug, info, warn};

use super::frame::{kind, Frame, FrameDecoder, MAX_PAYLOAD};

/// The oldest core this client speaks to (phase 0 ran 0.1.21).
pub(crate) const MIN_CORE_VERSION: (u64, u64, u64) = (0, 1, 21);
const PROTOCOL_GENERATION: u64 = 1;
/// How long one frame's write may block before the connection is given up.
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
/// Detach writes for late attach replies that may wait on the writer at once.
const MAX_DETACH_WRITERS: usize = 4;
/// The longest a connect waits for core's hello, and for its version.
const HANDSHAKE_WAIT: Duration = Duration::from_secs(5);
// Dead-connection policy (fork issue 410). A timed-out call proves nothing:
// a forwarded call can be slow while every pane streams, and recycling a
// healthy connection reattaches every pane on it. So a timeout only starts
// one probe episode per connection, on a thread of its own: `PROBE_COUNT`
// `server.status` calls (core answers it itself), each with its own
// `PROBE_WAIT`. The connection is declared dead only when every probe was
// written whole, none was answered, and `Inner.reads` did not move over the
// whole episode. Any read, any reply, any probe that could not be written
// (zero bytes before its deadline, or no writer lock) or a connection
// already closed ends the episode with no shutdown. Request timeouts are
// untouched.
/// Probes in one episode.
const PROBE_COUNT: u32 = 3;
/// How long each probe waits for core's answer.
const PROBE_WAIT: Duration = Duration::from_secs(2);
/// The longest `hello` reply line this client reads.
const HELLO_LIMIT: u64 = 64 * 1024;

/// A core id as core 0.1.21 gives it (32 hex digits), within a generous
/// bound: it goes into a label value, so nothing else is taken.
fn is_core_id(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}
/// Core's credit window per stream (hc 0.1.21): a core that honours credit
/// never has more than this in flight on one stream.
pub(crate) const CREDIT_WINDOW: u32 = 256 * 1024;
/// What one stream may hold queued for its parser. More means core ignored
/// credit, a protocol error for that stream.
const STREAM_QUEUE_LIMIT: usize = 2 * CREDIT_WINDOW as usize;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CoreError {
    /// No core to talk to, or one this client refuses (reason for the notice).
    Unavailable(String),
    /// The session's socket does not exist: no core runs there, so it holds
    /// no terminal (security review M3, Sol H6).
    NoCore(String),
    /// Core answered with an error.
    Rpc {
        kind: String,
        message: String,
    },
    Timeout(&'static str),
    /// The connection is gone.
    Closed,
}

impl std::fmt::Display for CoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CoreError::Unavailable(reason) | CoreError::NoCore(reason) => {
                write!(f, "herdr-core unavailable: {reason}")
            }
            CoreError::Rpc { kind, message } => write!(f, "herdr-core {kind}: {message}"),
            CoreError::Timeout(what) => write!(f, "herdr-core did not answer {what} in time"),
            CoreError::Closed => write!(f, "herdr-core connection closed"),
        }
    }
}

impl std::error::Error for CoreError {}

/// What a stream's owner receives, in order.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum StreamEvent {
    Data(Vec<u8>),
    /// Core closed the stream; the JSON reason (empty for a detach answer).
    Close(Value),
    /// The connection ended under the stream.
    ConnectionLost,
    /// Not from core: the pane has a status record to mirror
    /// (openspec/changes/core-status-mirror, D3).
    Wake,
    /// Core sized the terminal, at this point of the stream: what follows is
    /// drawn at `cols` x `rows`. A SIZE_CONTROL frame (fork issue 525), or on
    /// a core without those a RESIZE frame (herdr-core#1, fork issue 523),
    /// sent only on an attach that asked for them.
    Resize {
        cols: u16,
        rows: u16,
        /// The viewer that sized the terminal left and none sizes it now
        /// (fork issue 560). Never on a RESIZE frame.
        vacant: bool,
    },
}

/// Where the reader queues a stream's events, counting the queued bytes so a
/// core that ignores credit cannot grow the queue without bound.
#[derive(Clone)]
pub(crate) struct StreamSink {
    tx: mpsc::Sender<StreamEvent>,
    queued: Arc<AtomicUsize>,
}

/// The receiving end of a [`StreamSink`].
pub(crate) struct StreamEvents {
    rx: mpsc::Receiver<StreamEvent>,
    queued: Arc<AtomicUsize>,
}

pub(crate) fn stream_channel() -> (StreamSink, StreamEvents) {
    let (tx, rx) = mpsc::channel();
    let queued = Arc::new(AtomicUsize::new(0));
    (
        StreamSink {
            tx,
            queued: Arc::clone(&queued),
        },
        StreamEvents { rx, queued },
    )
}

impl StreamSink {
    pub(crate) fn send(&self, event: StreamEvent) -> Result<(), mpsc::SendError<StreamEvent>> {
        let bytes = match &event {
            StreamEvent::Data(bytes) => bytes.len(),
            _ => 0,
        };
        self.queued.fetch_add(bytes, Ordering::AcqRel);
        self.tx.send(event).inspect_err(|_| {
            self.queued.fetch_sub(bytes, Ordering::AcqRel);
        })
    }

    fn queued(&self) -> usize {
        self.queued.load(Ordering::Acquire)
    }

    /// Whether `other` queues into the same receiver as this sink (a clone
    /// of it, not another stream's).
    fn same_as(&self, other: &StreamSink) -> bool {
        Arc::ptr_eq(&self.queued, &other.queued)
    }
}

impl StreamEvents {
    pub(crate) fn recv(&self) -> Result<StreamEvent, mpsc::RecvError> {
        self.rx.recv().inspect(|event| self.taken(event))
    }

    pub(crate) fn recv_timeout(
        &self,
        timeout: Duration,
    ) -> Result<StreamEvent, mpsc::RecvTimeoutError> {
        self.rx
            .recv_timeout(timeout)
            .inspect(|event| self.taken(event))
    }

    /// The next queued event, without waiting.
    fn try_recv(&self) -> Option<StreamEvent> {
        self.rx.try_recv().ok().inspect(|event| self.taken(event))
    }

    fn taken(&self, event: &StreamEvent) {
        if let StreamEvent::Data(bytes) = event {
            self.queued.fetch_sub(bytes.len(), Ordering::AcqRel);
        }
    }
}

type Reply = Result<Value, CoreError>;
type EventHandler = Box<dyn Fn(&Value) + Send + Sync>;

struct Pending {
    reply: mpsc::Sender<Reply>,
    /// For `terminal.attach`: registered by the reader as soon as the reply
    /// arrives, before any frame of the stream can be routed.
    stream: Option<StreamSink>,
    /// The longest reply message this call reads (`call_bounded`).
    max_reply: usize,
}

struct Inner {
    writer: Mutex<UnixStream>,
    pending: Mutex<HashMap<u64, Pending>>,
    streams: Mutex<HashMap<u32, StreamSink>>,
    /// Ids of stream calls (attach, subscribe) that timed out: a reply that
    /// comes later has made core attach a channel nobody reads, so the
    /// reader detaches it (fork issue 411).
    abandoned: Mutex<HashSet<u64>>,
    /// Detach writes running off the reader thread, at most
    /// `MAX_DETACH_WRITERS` (review P2).
    detaching: AtomicUsize,
    next_id: AtomicU64,
    closed: AtomicBool,
    /// Socket reads that brought bytes; the liveness probe's evidence that
    /// core is still talking (fork issue 410).
    reads: AtomicU64,
    /// A probe episode runs; at most one per connection.
    probing: AtomicBool,
    /// `PROBE_WAIT` in milliseconds; a field so tests can shorten it.
    probe_wait_ms: AtomicU64,
    automatic_input: bool,
    size_control: bool,
    /// This core's own id (`hello.core.id`), the owner part of a machine
    /// pane's session label (core-phase5 D5); `None` when it gave none.
    core_id: Option<String>,
    on_event: Option<EventHandler>,
}

#[derive(Clone)]
pub(crate) struct CoreClient {
    inner: Arc<Inner>,
    _handle: Arc<Handle>,
}

/// Shuts the connection when the last client handle goes. The reader thread
/// keeps `Inner`, so without this a dropped client (one refused for its
/// version, say) would leave its thread and connection behind for good.
struct Handle(UnixStream);

impl Drop for Handle {
    fn drop(&mut self) {
        let _ = self.0.shutdown(std::net::Shutdown::Both);
    }
}

impl CoreClient {
    /// Connects to the core at `socket`, says hello and switches to framed
    /// mode. Refuses a socket another user could have placed or serves, and a
    /// core of another protocol generation. Production callers connect
    /// through `connect_at`, bounded (`connect_by`).
    #[cfg(test)]
    pub(crate) fn connect(
        socket: &Path,
        on_event: Option<EventHandler>,
    ) -> Result<Self, CoreError> {
        Self::connect_by(socket, on_event, Instant::now() + HANDSHAKE_WAIT)
    }

    /// `connect`, all of it by `deadline` (fork issue 317 M6): the socket's
    /// connect, the hello's write and every read of its reply each get only
    /// what is left, so a core that accepts slowly, or sends its hello a byte
    /// at a time, cannot hold the caller past it.
    pub(crate) fn connect_by(
        socket: &Path,
        on_event: Option<EventHandler>,
        deadline: Instant,
    ) -> Result<Self, CoreError> {
        let left = || deadline.saturating_duration_since(Instant::now());
        if left().is_zero() {
            return Err(CoreError::Unavailable(format!(
                "no time left to connect to {}",
                socket.display()
            )));
        }
        let euid = unsafe { libc::geteuid() };
        check_socket_folder(socket, euid)?;
        let mut stream = connect_unix_by(socket, deadline)?;
        match crate::platform::unix_stream_peer_uid(&stream) {
            Some(uid) if uid == euid => {}
            Some(uid) => {
                return Err(CoreError::Unavailable(format!(
                    "{} is served by uid {uid}, not {euid}",
                    socket.display()
                )))
            }
            None => {
                return Err(CoreError::Unavailable(format!(
                    "cannot tell which user serves {}",
                    socket.display()
                )))
            }
        }
        let write_wait = left().min(WRITE_TIMEOUT);
        if write_wait.is_zero() {
            return Err(CoreError::Unavailable("no time left to say hello".into()));
        }
        stream
            .set_write_timeout(Some(write_wait))
            .map_err(|err| CoreError::Unavailable(err.to_string()))?;
        let hello =
            json!({"jsonrpc": "2.0", "id": 0, "method": "hello", "params": {"framed": true}});
        let mut line =
            serde_json::to_vec(&hello).map_err(|err| CoreError::Unavailable(err.to_string()))?;
        line.push(b'\n');
        stream
            .write_all(&line)
            .map_err(|err| CoreError::Unavailable(format!("hello not sent: {err}")))?;
        let mut read_half = stream
            .try_clone()
            .map_err(|err| CoreError::Unavailable(err.to_string()))?;
        let (reply, leftover) = read_hello_by(&mut read_half, deadline)?;
        let reply: Value = serde_json::from_slice(reply.trim_ascii())
            .map_err(|err| CoreError::Unavailable(format!("bad hello reply: {err}")))?;
        let result = reply
            .get("result")
            .ok_or_else(|| CoreError::Unavailable(format!("hello refused: {}", reply["error"])))?;
        let generation = result["generation"].as_u64().unwrap_or(0);
        if generation != PROTOCOL_GENERATION {
            return Err(CoreError::Unavailable(format!(
                "protocol generation {generation}, this herdr speaks {PROTOCOL_GENERATION}"
            )));
        }
        let has_feature = |name: &str| {
            result["features"]
                .as_array()
                .is_some_and(|features| features.iter().any(|feature| feature == name))
        };
        let automatic_input = has_feature("automatic_input");
        let size_control = has_feature("size_control");
        let core_id = result["core"]["id"]
            .as_str()
            .filter(|id| is_core_id(id))
            .map(str::to_string);
        stream
            .set_read_timeout(None)
            .map_err(|err| CoreError::Unavailable(err.to_string()))?;
        let handle = Arc::new(Handle(
            stream
                .try_clone()
                .map_err(|err| CoreError::Unavailable(err.to_string()))?,
        ));

        let inner = Arc::new(Inner {
            writer: Mutex::new(stream),
            pending: Mutex::new(HashMap::new()),
            streams: Mutex::new(HashMap::new()),
            abandoned: Mutex::new(HashSet::new()),
            detaching: AtomicUsize::new(0),
            next_id: AtomicU64::new(1),
            closed: AtomicBool::new(false),
            reads: AtomicU64::new(0),
            probing: AtomicBool::new(false),
            probe_wait_ms: AtomicU64::new(PROBE_WAIT.as_millis() as u64),
            automatic_input,
            size_control,
            core_id,
            on_event,
        });
        let reader_inner = Arc::clone(&inner);
        // Bytes read past the hello line belong to the framed stream.
        let socket = read_half;
        std::thread::Builder::new()
            .name("herdr-core-reader".into())
            .spawn(move || read_loop(reader_inner, socket, leftover))
            .map_err(|err| CoreError::Unavailable(format!("reader thread: {err}")))?;
        Ok(Self {
            inner,
            _handle: handle,
        })
    }

    /// Whether core negotiated AUTOMATIC_INPUT frames (terminal replies that
    /// are not a person typing).
    pub(crate) fn automatic_input(&self) -> bool {
        self.inner.automatic_input
    }

    /// Whether an attach on this core may ask for `size_control`.
    pub(crate) fn size_control(&self) -> bool {
        self.inner.size_control
    }

    /// This core's id from its hello, when it gave a well-formed one.
    pub(crate) fn core_id(&self) -> Option<&str> {
        self.inner.core_id.as_deref()
    }

    pub(crate) fn is_closed(&self) -> bool {
        self.inner.closed.load(Ordering::Acquire)
    }

    /// One JSON-RPC call on channel 0.
    pub(crate) fn call(&self, method: &str, params: Value, timeout: Duration) -> Reply {
        self.call_inner(method, params, timeout, None, MAX_PAYLOAD, None)
    }

    /// One call that ends by `deadline` (fork issue 317 M6): its write gets
    /// only what is left, and so does the wait for the reply after it. With
    /// nothing left it is not sent (`Unavailable`).
    pub(crate) fn call_by(&self, method: &str, params: Value, deadline: Instant) -> Reply {
        let left = deadline.saturating_duration_since(Instant::now());
        self.call_inner(method, params, left, None, MAX_PAYLOAD, Some(deadline))
    }

    /// `call_by` for a reply that is one small record (a terminal's, core's
    /// status, a kill's answer): one over `SMALL_REPLY` is refused, never
    /// parsed into a `Value` (fork issue 321). It is still read whole first,
    /// up to the framing's 16 MiB, as every reply is (`SMALL_REPLY` says
    /// why).
    pub(crate) fn call_small_by(&self, method: &str, params: Value, deadline: Instant) -> Reply {
        let left = deadline.saturating_duration_since(Instant::now());
        self.call_inner(method, params, left, None, SMALL_REPLY, Some(deadline))
    }

    /// One call whose reply is refused, unread, when its message is over
    /// `max_reply` bytes: an untrusted document is bounded before it is
    /// parsed into a `Value` (core-phase5 review L5.1).
    pub(crate) fn call_bounded(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
        max_reply: usize,
    ) -> Reply {
        self.call_inner(method, params, timeout, None, max_reply, None)
    }

    /// `terminal.attach`: returns the reply and routes the stream's frames to
    /// `sink` from the first one on.
    pub(crate) fn attach(&self, params: Value, sink: StreamSink, timeout: Duration) -> Reply {
        self.call_inner(
            "terminal.attach",
            params,
            timeout,
            Some(sink),
            MAX_PAYLOAD,
            None,
        )
    }

    /// `events.subscribe`: returns the snapshot and routes the subscription's
    /// event lines to `sink`.
    pub(crate) fn subscribe(&self, params: Value, sink: StreamSink, timeout: Duration) -> Reply {
        self.call_inner(
            "events.subscribe",
            params,
            timeout,
            Some(sink),
            MAX_PAYLOAD,
            None,
        )
    }

    fn call_inner(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
        stream: Option<StreamSink>,
        max_reply: usize,
        deadline: Option<Instant>,
    ) -> Reply {
        let reply = self.call_raw(method, params, timeout, stream, max_reply, deadline, false);
        // A timeout alone proves nothing about the link: a forwarded call can
        // be slow while every other pane streams. See the policy at
        // `PROBE_COUNT`.
        if matches!(reply, Err(CoreError::Timeout(_))) {
            self.probe_after_timeout();
        }
        reply
    }

    /// One call, with a timeout reported as `Timeout` and nothing more.
    /// `probe`: the write never shuts the socket unless it left a partial
    /// frame (see `send_frame`).
    #[allow(clippy::too_many_arguments)] // one more flag, for the probe's write
    fn call_raw(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
        stream: Option<StreamSink>,
        max_reply: usize,
        deadline: Option<Instant>,
        probe: bool,
    ) -> Reply {
        if self.is_closed() {
            return Err(CoreError::Closed);
        }
        if deadline.is_some_and(|deadline| deadline <= Instant::now()) {
            return Err(CoreError::Unavailable(format!(
                "no time left to send {method} to herdr-core"
            )));
        }
        let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
        let (reply_tx, reply_rx) = mpsc::channel();
        lock(&self.inner.pending).insert(
            id,
            Pending {
                reply: reply_tx,
                stream,
                max_reply,
            },
        );
        let request = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        let payload = serde_json::to_vec(&request).map_err(|err| CoreError::Rpc {
            kind: "encode".into(),
            message: err.to_string(),
        })?;
        if let Err(err) = self.send_frame(&Frame::new(0, kind::DATA, payload), deadline, probe) {
            lock(&self.inner.pending).remove(&id);
            return Err(err);
        }
        // The wait is what the deadline leaves after the write.
        let timeout = deadline.map_or(timeout, |deadline| {
            timeout.min(deadline.saturating_duration_since(Instant::now()))
        });
        match reply_rx.recv_timeout(timeout) {
            Ok(reply) => reply,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let gone = {
                    let mut pending = lock(&self.inner.pending);
                    let gone = pending.remove(&id);
                    // Marked while `pending` is held, so a reply either
                    // finds its call or finds this mark (fork issue 411).
                    if gone.as_ref().is_some_and(|call| call.stream.is_some()) {
                        lock(&self.inner.abandoned).insert(id);
                    }
                    gone
                };
                if gone.is_none() {
                    // The reader took the call as the wait ended and sends
                    // its reply next (or drops the sender if it stops), so
                    // the stream it registers has a reader (review P2).
                    return reply_rx.recv().unwrap_or(Err(CoreError::Closed));
                }
                Err(CoreError::Timeout("a call"))
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => Err(CoreError::Closed),
        }
    }

    /// After a call timed out: starts one probe episode (see `PROBE_COUNT`)
    /// on a thread of its own; a second timeout during one starts nothing.
    /// The episode never runs under the writer lock.
    fn probe_after_timeout(&self) {
        if self.inner.probing.swap(true, Ordering::AcqRel) {
            return;
        }
        // Cleared on every way out: the end, a panic, a failed spawn (the
        // closure, and the guard with it, is dropped then).
        let guard = ProbingGuard(Arc::clone(&self.inner));
        let client = self.clone();
        let spawned = std::thread::Builder::new()
            .name("herdr-core-probe".into())
            .spawn(move || {
                let _guard = guard;
                client.probe_episode();
            });
        if let Err(err) = spawned {
            debug!(err = %err, "no thread for the core liveness probe");
        }
    }

    /// The probe episode: shuts the connection only on sustained, complete
    /// silence (see `PROBE_COUNT`).
    fn probe_episode(&self) {
        let wait = Duration::from_millis(self.inner.probe_wait_ms.load(Ordering::Relaxed));
        let seen = self.inner.reads.load(Ordering::Acquire);
        for _ in 0..PROBE_COUNT {
            let reply = self.call_raw(
                "server.status",
                json!({}),
                wait,
                None,
                SMALL_REPLY,
                Some(Instant::now() + wait),
                true,
            );
            // Only a probe written whole and left unanswered is silence.
            // Anything else (a reply of any kind, `Unavailable` for a probe
            // not written, `Closed`) ends the episode with no shutdown.
            if !matches!(reply, Err(CoreError::Timeout(_))) {
                return;
            }
            // Any bytes read since the episode began (the timed-out call's
            // own late reply, a stream's data) show core is talking.
            if self.inner.reads.load(Ordering::Acquire) != seen {
                return;
            }
        }
        warn!("herdr-core answers nothing; closing the connection");
        self.inner.closed.store(true, Ordering::Release);
        let _ = self._handle.0.shutdown(std::net::Shutdown::Both);
    }

    /// Writes one frame. Frames are written whole under the writer lock, so
    /// streams interleave only at frame boundaries. A failed or stalled write
    /// (core not reading for `WRITE_TIMEOUT`) may have sent part of a frame,
    /// so it shuts the connection: every stream then sees ConnectionLost.
    pub(crate) fn send(&self, frame: &Frame) -> Result<(), CoreError> {
        self.send_by(frame, None)
    }

    /// `send`, with the write stalled no later than `deadline` when one is
    /// given (fork issue 317 M6); the connection's own write timeout comes
    /// back after it. The wait for the writer, which another stalled write
    /// can hold for its own `WRITE_TIMEOUT`, ends by the deadline too (fork
    /// issue 321, review P2).
    fn send_by(&self, frame: &Frame, deadline: Option<Instant>) -> Result<(), CoreError> {
        self.send_frame(frame, deadline, false)
    }

    /// `send_by`. With `probe`, a write that wrote nothing before its
    /// deadline is `Unavailable` and leaves the socket alone (core may just
    /// not be reading; the stream is intact); one that wrote part of the
    /// frame, or failed otherwise, shuts the connection as any write does.
    fn send_frame(
        &self,
        frame: &Frame,
        deadline: Option<Instant>,
        probe: bool,
    ) -> Result<(), CoreError> {
        let mut bytes = Vec::new();
        frame
            .encode_into(&mut bytes)
            .map_err(|err| CoreError::Rpc {
                kind: "encode".into(),
                message: err.to_string(),
            })?;
        let mut writer = match deadline {
            Some(deadline) => self.writer_by(deadline)?,
            None => lock(&self.inner.writer),
        };
        let wait = match deadline {
            Some(deadline) => {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return Err(CoreError::Unavailable(
                        "no time left to write to herdr-core".into(),
                    ));
                }
                Some(left.min(WRITE_TIMEOUT))
            }
            None => None,
        };
        if let Some(wait) = wait {
            writer
                .set_write_timeout(Some(wait))
                .map_err(|err| CoreError::Unavailable(err.to_string()))?;
        }
        let mut sent = 0;
        let written = if probe {
            let limit = deadline.unwrap_or_else(|| Instant::now() + WRITE_TIMEOUT);
            write_counting(&mut writer, &bytes, &mut sent, limit)
        } else {
            writer.write_all(&bytes)
        };
        if wait.is_some() {
            let _ = writer.set_write_timeout(Some(WRITE_TIMEOUT));
        }
        written.map_err(|err| {
            if probe
                && sent == 0
                && matches!(
                    err.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                )
            {
                return CoreError::Unavailable("herdr-core did not take the probe".into());
            }
            warn!(err = %err, "herdr-core write failed; closing the connection");
            let _ = writer.shutdown(std::net::Shutdown::Both);
            CoreError::Closed
        })
    }

    /// Routes stream `channel`, attached with a staging sink whose
    /// receiving end is `staged`, to `sink` from now on: first what the
    /// reader queued in `staged`, in order, then every later event. It runs
    /// under the streams lock the reader routes under, so no event is lost
    /// or reordered; a stream that ended meanwhile (its CLOSE or
    /// ConnectionLost forwarded) is not routed again. An attach that is
    /// refused instead is forgotten with `staged` dropped, and nothing it
    /// queued reaches `sink` (fork issue 320, review P2).
    pub(crate) fn adopt_stream(&self, channel: u32, staged: &StreamEvents, sink: &StreamSink) {
        let mut streams = lock(&self.inner.streams);
        while let Some(event) = staged.try_recv() {
            let _ = sink.send(event);
        }
        if let Some(routed) = streams.get_mut(&channel) {
            *routed = sink.clone();
        }
    }

    /// The connection's writer, once no other write holds it, or
    /// `Unavailable` at `deadline`. `std`'s mutex has no timed lock, so it
    /// is tried every millisecond; only calls with a deadline (a guarded
    /// close's) wait this way.
    fn writer_by(
        &self,
        deadline: Instant,
    ) -> Result<std::sync::MutexGuard<'_, UnixStream>, CoreError> {
        loop {
            match self.inner.writer.try_lock() {
                Ok(writer) => return Ok(writer),
                Err(std::sync::TryLockError::Poisoned(poisoned)) => {
                    return Ok(poisoned.into_inner())
                }
                Err(std::sync::TryLockError::WouldBlock) => {}
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(CoreError::Unavailable(
                    "another write to herdr-core held the connection until the deadline".into(),
                ));
            }
            std::thread::sleep(left.min(Duration::from_millis(1)));
        }
    }

    /// Stops routing a stream (after a detach or the stream's end).
    pub(crate) fn forget_stream(&self, channel: u32) {
        lock(&self.inner.streams).remove(&channel);
    }

    /// Stops routing stream `channel` only while it still goes to `sink`:
    /// a number core has since given another stream, or a number from
    /// another connection, leaves that stream's route alone (fork issue
    /// 408).
    pub(crate) fn forget_stream_of(&self, channel: u32, sink: &StreamSink) {
        let mut streams = lock(&self.inner.streams);
        if streams
            .get(&channel)
            .is_some_and(|routed| routed.same_as(sink))
        {
            streams.remove(&channel);
        }
    }
}

/// Clears `probing` when the episode ends, however it ends.
struct ProbingGuard(Arc<Inner>);

impl Drop for ProbingGuard {
    fn drop(&mut self) {
        self.0.probing.store(false, Ordering::Release);
    }
}

/// `write_all`, with the bytes written so far kept in `sent`, and the whole
/// of it (interrupted and short writes included) over by `deadline`: the
/// socket's write timeout is set to what is left before every attempt, and
/// an expired deadline is `TimedOut`, so the caller still tells a probe that
/// wrote nothing (`sent == 0`) from one that wrote a prefix.
fn write_counting(
    writer: &mut UnixStream,
    mut bytes: &[u8],
    sent: &mut usize,
    deadline: Instant,
) -> std::io::Result<()> {
    while !bytes.is_empty() {
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(std::io::ErrorKind::TimedOut.into());
        }
        writer.set_write_timeout(Some(left.min(WRITE_TIMEOUT)))?;
        match writer.write(bytes) {
            Ok(0) => return Err(std::io::ErrorKind::WriteZero.into()),
            Ok(n) => {
                *sent += n;
                bytes = &bytes[n..];
            }
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
            Err(err) => return Err(err),
        }
    }
    Ok(())
}

/// Connects to the Unix socket `socket` by `deadline` (fork issue 317 M6):
/// a connect blocks while core's listen queue is full, so it runs on a
/// thread of its own, and one that has not finished by then is left there
/// (its stream, should it come, is dropped).
fn connect_unix_by(socket: &Path, deadline: Instant) -> Result<UnixStream, CoreError> {
    let (done, connected) = mpsc::channel();
    let path = socket.to_path_buf();
    std::thread::Builder::new()
        .name("herdr-core-connect".into())
        .spawn(move || {
            let _ = done.send(UnixStream::connect(&path));
        })
        .map_err(|err| CoreError::Unavailable(format!("connect thread: {err}")))?;
    match connected.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        Ok(Ok(stream)) => Ok(stream),
        Ok(Err(err)) => Err(CoreError::Unavailable(format!(
            "cannot connect to {}: {err}",
            socket.display()
        ))),
        Err(_) => Err(CoreError::Unavailable(format!(
            "{} did not take the connection in time",
            socket.display()
        ))),
    }
}

/// Core's hello reply line, read by `deadline`, and the bytes after it, which
/// belong to the framed stream. Each read waits what is left, never a fresh
/// timeout (fork issue 317 M6).
fn read_hello_by(
    stream: &mut UnixStream,
    deadline: Instant,
) -> Result<(Vec<u8>, Vec<u8>), CoreError> {
    let mut got = Vec::new();
    let mut chunk = [0_u8; 4096];
    loop {
        if let Some(end) = got.iter().position(|byte| *byte == b'\n') {
            let rest = got.split_off(end + 1);
            return Ok((got, rest));
        }
        if got.len() as u64 >= HELLO_LIMIT {
            return Err(CoreError::Unavailable(format!(
                "hello reply longer than {} KiB",
                HELLO_LIMIT / 1024
            )));
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(CoreError::Unavailable("no hello reply in time".into()));
        }
        stream
            .set_read_timeout(Some(left))
            .map_err(|err| CoreError::Unavailable(err.to_string()))?;
        match stream.read(&mut chunk) {
            Ok(0) => {
                return Err(CoreError::Unavailable(
                    "no hello reply: the connection closed".into(),
                ))
            }
            Ok(read) => got.extend_from_slice(&chunk[..read]),
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => {}
            Err(err) => {
                return Err(CoreError::Unavailable(format!("no hello reply: {err}")));
            }
        }
    }
}

/// Refuses a socket whose folder another user owns or can write to: they
/// could have put their own socket there.
fn check_socket_folder(socket: &Path, euid: u32) -> Result<(), CoreError> {
    use std::os::unix::fs::MetadataExt as _;

    let folder = match socket.parent() {
        Some(folder) if !folder.as_os_str().is_empty() => folder,
        _ => Path::new("."),
    };
    let metadata = std::fs::metadata(folder).map_err(|err| {
        CoreError::Unavailable(format!("cannot inspect {}: {err}", folder.display()))
    })?;
    match socket_folder_refusal(metadata.uid(), metadata.mode(), euid) {
        Some(refusal) => Err(CoreError::Unavailable(format!(
            "the folder of {} {refusal}",
            socket.display()
        ))),
        None => Ok(()),
    }
}

/// Why a socket folder with this owner and mode is not trusted, or `None`.
fn socket_folder_refusal(owner: u32, mode: u32, euid: u32) -> Option<String> {
    if owner != euid {
        return Some(format!("is owned by uid {owner}, not {euid}"));
    }
    if mode & 0o022 != 0 {
        return Some(format!(
            "is writable by group or others (mode {:o})",
            mode & 0o7777
        ));
    }
    None
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

fn read_loop(inner: Arc<Inner>, mut socket: UnixStream, leftover: Vec<u8>) {
    let mut decoder = FrameDecoder::default();
    decoder.push(&leftover);
    let mut buf = vec![0u8; 64 * 1024];
    'read: loop {
        loop {
            match decoder.next_frame() {
                Ok(Some(frame)) => route(&inner, frame),
                Ok(None) => break,
                Err(err) => {
                    warn!(err = %err, "herdr-core sent a bad frame; closing the connection");
                    break 'read;
                }
            }
        }
        match socket.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                inner.reads.fetch_add(1, Ordering::Release);
                decoder.push(&buf[..n]);
            }
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => {
                debug!(err = %err, "herdr-core read failed");
                break;
            }
        }
    }
    inner.closed.store(true, Ordering::Release);
    for (_, pending) in lock(&inner.pending).drain() {
        let _ = pending.reply.send(Err(CoreError::Closed));
    }
    for (_, sink) in lock(&inner.streams).drain() {
        let _ = sink.send(StreamEvent::ConnectionLost);
    }
}

fn route(inner: &Arc<Inner>, frame: Frame) {
    if frame.channel == 0 {
        if frame.kind == kind::DATA {
            route_rpc(inner, &frame.payload);
        }
        return;
    }
    let event = match frame.kind {
        kind::DATA => StreamEvent::Data(frame.payload),
        kind::CLOSE => {
            let reason = serde_json::from_slice(&frame.payload).unwrap_or(Value::Null);
            StreamEvent::Close(reason)
        }
        // Sent only on an attach that asked for `resize_notifications`
        // (fork issue 523): cols then rows, u16 little-endian. Other kinds
        // are ignored, as core ignores ours.
        kind::RESIZE => match frame.payload[..] {
            [c0, c1, r0, r1] => StreamEvent::Resize {
                cols: u16::from_le_bytes([c0, c1]),
                rows: u16::from_le_bytes([r0, r1]),
                vacant: false,
            },
            _ => return,
        },
        // The same with a flags byte: bit 0 says this viewer leads, bit 1
        // that no viewer does.
        kind::SIZE_CONTROL => match frame.payload[..] {
            [c0, c1, r0, r1, flags] => StreamEvent::Resize {
                cols: u16::from_le_bytes([c0, c1]),
                rows: u16::from_le_bytes([r0, r1]),
                vacant: flags & 0b10 != 0,
            },
            _ => return,
        },
        _ => return,
    };
    let closing = matches!(event, StreamEvent::Close(_));
    let mut streams = lock(&inner.streams);
    let Some(sink) = streams.get(&frame.channel) else {
        return;
    };
    // Never wait on the parser here: this thread serves every stream.
    if let StreamEvent::Data(bytes) = &event {
        if sink.queued().saturating_add(bytes.len()) > STREAM_QUEUE_LIMIT {
            warn!(
                channel = frame.channel,
                queued = sink.queued(),
                "herdr-core sent past the stream's credit; dropping the stream"
            );
            if let Some(sink) = streams.remove(&frame.channel) {
                let _ = sink.send(StreamEvent::ConnectionLost);
            }
            return;
        }
    }
    if sink.send(event).is_err() || closing {
        streams.remove(&frame.channel);
    }
}

/// Replies at most this long are parsed at once; a longer one is first
/// checked against its call's bound (`call_bounded`, `call_small_by`).
///
/// What a call's bound limits is the parse into a `Value`, not the read
/// (fork issue 321, review P2). The reader learns which call a reply
/// answers only from the JSON id inside its payload, so it buffers every
/// channel-0 frame whole before it can tell, up to the framing's 16 MiB
/// `MAX_PAYLOAD`; a length prefix over that closes the connection before
/// any of its payload is buffered (`FrameDecoder`). A reply over its call's
/// bound, and a long one no call waits for any more (it came after its
/// call's deadline), is then dropped once its id is read, never built into
/// a `Value`. Bounding the read itself would need the id ahead of the
/// payload, which is a wire change. The caller's wait is bounded either
/// way: it ends at its deadline, whatever the reader is still reading.
const SMALL_REPLY: usize = 64 * 1024;

/// The id of a JSON-RPC message, read without building the message.
fn message_id(payload: &[u8]) -> Option<u64> {
    #[derive(serde::Deserialize)]
    struct Head {
        #[serde(default)]
        id: Option<Value>,
    }
    serde_json::from_slice::<Head>(payload).ok()?.id?.as_u64()
}

/// Detaches the stream a late reply to an abandoned attach carries: its
/// call timed out, so no pane reads the channel, and core would keep a
/// viewer attached on it for the life of the connection. Nothing routes the
/// channel, so its frames are dropped as they come (fork issue 411). A reply
/// that is not an abandoned call's does nothing.
fn detach_abandoned(inner: &Arc<Inner>, payload: &[u8]) {
    let Some(id) = message_id(payload) else {
        return;
    };
    if !lock(&inner.abandoned).remove(&id) {
        return;
    }
    let Ok(message) = serde_json::from_slice::<Value>(payload) else {
        return;
    };
    let Some(channel) = message
        .get("result")
        .and_then(|result| result.get("channel"))
        .and_then(Value::as_u64)
        .filter(|channel| *channel != 0)
    else {
        return;
    };
    let mut bytes = Vec::new();
    if Frame::new(channel as u32, kind::CLOSE, Vec::new())
        .encode_into(&mut bytes)
        .is_err()
    {
        return;
    }
    // Written off the reader thread: a stalled write holds the writer lock,
    // and the reader must keep routing meanwhile. A stalled writer shuts the
    // connection within its write timeout, so a few writers waiting is the
    // most there is; past that, or when no thread can start, the channel
    // stays attached until the connection ends (review P2).
    if inner.detaching.fetch_add(1, Ordering::AcqRel) >= MAX_DETACH_WRITERS {
        inner.detaching.fetch_sub(1, Ordering::AcqRel);
        warn!(
            channel,
            "herdr-core detach skipped: too many detaches waiting to write"
        );
        return;
    }
    let writer_inner = Arc::clone(inner);
    let started = std::thread::Builder::new()
        .name("herdr-core-detach".into())
        .spawn(move || {
            {
                let mut writer = lock(&writer_inner.writer);
                if let Err(err) = writer.write_all(&bytes) {
                    warn!(err = %err, "herdr-core write failed; closing the connection");
                    let _ = writer.shutdown(std::net::Shutdown::Both);
                }
            }
            writer_inner.detaching.fetch_sub(1, Ordering::AcqRel);
        });
    if let Err(err) = started {
        inner.detaching.fetch_sub(1, Ordering::AcqRel);
        warn!(err = %err, channel, "herdr-core detach skipped: no thread for the write");
    }
}

fn route_rpc(inner: &Arc<Inner>, payload: &[u8]) {
    if payload.len() > SMALL_REPLY {
        if let Some(id) = message_id(payload) {
            let mut pending = lock(&inner.pending);
            // A reply no call waits for: its call gave up (a deadline), so
            // its bound is gone with it. Dropped unparsed (review P2).
            if !pending.contains_key(&id) {
                // An attach that timed out still needs its detach, however
                // long its reply is (fork issue 411).
                drop(pending);
                detach_abandoned(inner, payload);
                return;
            }
            if pending
                .get(&id)
                .is_some_and(|call| payload.len() > call.max_reply)
            {
                if let Some(call) = pending.remove(&id) {
                    let _ = call.reply.send(Err(CoreError::Rpc {
                        kind: "too_large".into(),
                        message: format!(
                            "the reply is {} bytes, over the {} this call takes",
                            payload.len(),
                            call.max_reply
                        ),
                    }));
                }
                return;
            }
        }
    }
    let Ok(message) = serde_json::from_slice::<Value>(payload) else {
        warn!("herdr-core sent a message that is not JSON");
        return;
    };
    if let Some(id) = message.get("id").and_then(Value::as_u64) {
        let Some(pending) = lock(&inner.pending).remove(&id) else {
            detach_abandoned(inner, payload);
            return;
        };
        let reply = match (message.get("result"), message.get("error")) {
            (Some(result), _) => Ok(result.clone()),
            (None, Some(error)) => Err(CoreError::Rpc {
                kind: error["data"]["kind"]
                    .as_str()
                    .unwrap_or("error")
                    .to_string(),
                message: error["message"].as_str().unwrap_or_default().to_string(),
            }),
            (None, None) => Err(CoreError::Rpc {
                kind: "protocol".into(),
                message: "reply with neither result nor error".into(),
            }),
        };
        if let (Ok(result), Some(sink)) = (&reply, pending.stream) {
            if let Some(channel) = result.get("channel").and_then(Value::as_u64) {
                lock(&inner.streams).insert(channel as u32, sink);
            }
        }
        let _ = pending.reply.send(reply);
        return;
    }
    if let Some(on_event) = &inner.on_event {
        on_event(&message);
    }
}

/// The only variables of herdr's environment a core it starts gets (design
/// D2, security review M4): what core needs to find its home, state and
/// socket, and to run programs in the user's locale and terminal. A core
/// keeps the environment it starts with and hands it to every terminal any
/// client starts there, so anything else, a token or `SSH_AUTH_SOCK`
/// included, stays out. herdr's own panes get their full environment from
/// herdr's spawn, not from core.
const CORE_START_ENV_KEEP: &[&str] = &[
    "HOME",
    "PATH",
    "USER",
    "LOGNAME",
    "SHELL",
    "TMPDIR",
    "LANG",
    "TERM",
    "TERMINFO",
    "TERMINFO_DIRS",
    "COLORTERM",
    // Where core's socket and install are, when the user moved them.
    "HC_SOCKET",
    "HC_INSTALL_DIR",
];
const CORE_START_ENV_KEEP_PREFIXES: &[&str] = &["LC_", "XDG_"];

fn core_start_keeps(key: &str) -> bool {
    CORE_START_ENV_KEEP.contains(&key)
        || CORE_START_ENV_KEEP_PREFIXES
            .iter()
            .any(|prefix| key.starts_with(prefix))
}

/// The `hc` binary: the installed one (`~/.local/bin/hc`, where core's
/// installer puts it), else the first on `PATH` with a warning, so an `hc`
/// planted earlier on `PATH` is not run while the installed one exists
/// (security review M5). Chosen once, then run by that absolute path; its
/// path, target and version are logged then.
pub(crate) fn hc_binary() -> Result<&'static Path, CoreError> {
    static HC: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    if let Some(path) = HC.get() {
        return Ok(path);
    }
    let installed = std::env::var_os("HOME").map(|home| PathBuf::from(home).join(INSTALLED_HC));
    let (path, from_path) = choose_hc(installed.as_deref(), std::env::var_os("PATH").as_deref())
        .ok_or_else(|| CoreError::Unavailable("no hc installed or on PATH".into()))?;
    let version = binary_version(&path).unwrap_or_else(|| "unknown".into());
    let target = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
    if from_path {
        warn!(path = %path.display(), target = %target.display(), version, "no hc at ~/{INSTALLED_HC}; herdr-core is started with the first hc on PATH");
    } else {
        info!(path = %path.display(), target = %target.display(), version, "herdr-core is started with this hc");
    }
    Ok(HC.get_or_init(|| path))
}

/// Where core's installer puts `hc`, under `HOME`.
const INSTALLED_HC: &str = ".local/bin/hc";

/// The installed `hc` when it is an executable file, else the first on
/// `path`; true when it came from `path`.
fn choose_hc(installed: Option<&Path>, path: Option<&std::ffi::OsStr>) -> Option<(PathBuf, bool)> {
    installed
        .filter(|candidate| is_executable_file(candidate))
        .map(|candidate| (candidate.to_path_buf(), false))
        .or_else(|| find_on_path("hc", path).map(|found| (found, true)))
}

fn is_executable_file(candidate: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::metadata(candidate)
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

/// The first executable file `name` in an absolute `PATH` folder.
fn find_on_path(name: &str, path: Option<&std::ffi::OsStr>) -> Option<PathBuf> {
    std::env::split_paths(path?)
        .filter(|folder| folder.is_absolute())
        .map(|folder| folder.join(name))
        .find(|candidate| is_executable_file(candidate))
}

/// Waits for `child` at most `limit`, then kills it; `None` when it had to.
fn wait_at_most(
    child: &mut std::process::Child,
    limit: Duration,
) -> Option<std::process::ExitStatus> {
    let deadline = std::time::Instant::now() + limit;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10));
            }
            Ok(None) | Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// What `<binary> --version` prints, waiting at most two seconds.
fn binary_version(binary: &Path) -> Option<String> {
    let mut child = std::process::Command::new(binary)
        .arg("--version")
        .env_clear()
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    wait_at_most(&mut child, Duration::from_secs(2))?;
    let mut out = String::new();
    child.stdout.take()?.read_to_string(&mut out).ok()?;
    Some(out.trim().to_string())
}

/// The `hc server start` command for `session`, with only the variables
/// `CORE_START_ENV_KEEP` names.
pub(crate) fn core_start_command(
    hc: &Path,
    session: &str,
    inherited: impl IntoIterator<Item = (String, String)>,
) -> std::process::Command {
    let mut command = std::process::Command::new(hc);
    command.args(["server", "start"]);
    command.env_clear();
    let mut dropped = Vec::new();
    for (key, value) in inherited {
        if core_start_keeps(&key) {
            command.env(key, value);
        } else if key != "HC_SESSION" {
            dropped.push(key);
        }
    }
    command.env("HC_SESSION", session);
    dropped.sort_unstable();
    // Names only, never values.
    info!(
        session,
        dropped = %dropped.join(" "),
        "herdr-core is started without these variables"
    );
    command
}

/// Connects to the core at `socket` and refuses a core older than
/// [`MIN_CORE_VERSION`]. Returns core's `server.status` too. Never starts a
/// core.
pub(crate) fn connect_at(socket: &Path) -> Result<(CoreClient, Value), CoreError> {
    connect_at_within(socket, HANDSHAKE_WAIT)
}

/// `connect_at` with its hello and version check bounded by `wait` in all
/// (fork issue 316, M7).
pub(crate) fn connect_at_within(
    socket: &Path,
    wait: Duration,
) -> Result<(CoreClient, Value), CoreError> {
    connect_at_by(socket, Instant::now() + wait.min(HANDSHAKE_WAIT))
}

/// `connect_at` with its connect, hello and version check all by
/// `deadline` (fork issue 316 M7, 317 M6).
pub(crate) fn connect_at_by(
    socket: &Path,
    deadline: Instant,
) -> Result<(CoreClient, Value), CoreError> {
    if !socket.exists() {
        return Err(CoreError::NoCore(format!(
            "no herdr-core socket at {}",
            socket.display()
        )));
    }
    let client = CoreClient::connect_by(socket, None, deadline)?;
    let status = check_version_by(&client, deadline)?;
    Ok((client, status))
}

/// How the socket at `socket` is down after a connect failed: missing, or
/// there and refusing (core-phase3 D3). `None` when something accepts, so
/// the core runs and only did not answer.
pub(crate) fn socket_down(socket: &Path) -> Option<super::primary::SocketDown> {
    use super::primary::SocketDown;
    match UnixStream::connect(socket) {
        Ok(_) => None,
        Err(err) => match err.kind() {
            std::io::ErrorKind::NotFound => Some(SocketDown::Missing),
            std::io::ErrorKind::ConnectionRefused => Some(SocketDown::Refused),
            _ => None,
        },
    }
}

/// `hc server start` exit codes that leave a core running: 0, and 5 when
/// the core restarted while the start ran (an update), which started no
/// second core (core-phase3 D3, design.md § Context).
fn start_left_a_core(code: Option<i32>) -> bool {
    matches!(code, Some(0) | Some(5))
}

/// Starts the core session `session` with the environment D2 asks for.
#[cfg(not(test))]
pub(crate) fn start_core(session: &str) -> Result<(), CoreError> {
    run_core_start(session)
}

/// Unit tests never start a real core: one would outlive the test and could
/// reach a person's own sessions. A test installs its own start.
#[cfg(test)]
type CoreStart = fn(&str) -> Result<(), CoreError>;

#[cfg(test)]
pub(crate) static TEST_CORE_START: Mutex<Option<CoreStart>> = Mutex::new(None);

#[cfg(test)]
pub(crate) fn start_core(session: &str) -> Result<(), CoreError> {
    match *lock(&TEST_CORE_START) {
        Some(start) => start(session),
        None => Err(CoreError::Unavailable("unit tests start no core".into())),
    }
}

/// How long `hc server start` may run: a start that hangs holds the
/// primary's connector lock, so every core pane waits behind it (security
/// review M5). A start takes well under a second (design.md § Context).
const START_LIMIT: Duration = Duration::from_secs(10);

#[cfg_attr(test, allow(dead_code))] // tests use TEST_CORE_START instead
fn run_core_start(session: &str) -> Result<(), CoreError> {
    run_start(
        core_start_command(hc_binary()?, session, std::env::vars()),
        START_LIMIT,
    )
}

fn run_start(mut command: std::process::Command, limit: Duration) -> Result<(), CoreError> {
    let mut child = command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|err| CoreError::Unavailable(format!("cannot run hc: {err}")))?;
    let status = wait_at_most(&mut child, limit).ok_or_else(|| {
        CoreError::Unavailable(format!(
            "hc server start did not finish in {} s; it was stopped",
            limit.as_secs_f32()
        ))
    })?;
    if !start_left_a_core(status.code()) {
        return Err(CoreError::Unavailable(format!(
            "hc server start exited with {status}"
        )));
    }
    Ok(())
}

/// How long a start waits for the core's socket to answer: a start that
/// landed during a restart returns before the restarted core listens.
const START_POLL_LIMIT: Duration = Duration::from_secs(2);

/// Starts `session` and connects to it once it answers at `socket`. Returns
/// core's `server.status` too.
pub(crate) fn start_and_connect(
    session: &str,
    socket: &Path,
) -> Result<(CoreClient, Value), CoreError> {
    start_core(session)?;
    let deadline = std::time::Instant::now() + START_POLL_LIMIT;
    let (client, status) = loop {
        match connect_at(socket) {
            Ok(connected) => break connected,
            Err(err) if std::time::Instant::now() >= deadline => return Err(err),
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    };
    // core-backend D2: a core we start must outlive us. On macOS `hc server
    // start` goes through launchd; a start that fell back to our own child
    // would end with this server.
    let core_pid = status["pid"].as_u64().unwrap_or(0) as u32;
    if is_our_child(core_pid) {
        tracing::warn!(
            core_pid,
            session,
            "herdr-core runs in this server's session; it may end when this server does, and core panes with it"
        );
    }
    Ok((client, status))
}

/// Connects to a core session other than the server's own, at that
/// session's own socket even when `HC_SOCKET` is set, and never starts it
/// (core-phase3 D6).
pub(crate) fn connect_secondary(session: &str) -> Result<CoreClient, CoreError> {
    connect_at(&secondary_socket_path(session)).map(|(client, _)| client)
}

/// A secondary session's socket, by core's own rules: `HC_SOCKET` names the
/// primary's only (core-phase3 D6).
pub(crate) fn secondary_socket_path(session: &str) -> PathBuf {
    socket_path_from(
        session,
        None,
        std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from),
        std::env::var_os("XDG_STATE_HOME").map(PathBuf::from),
        std::env::var_os("HOME").map(PathBuf::from),
        Path::new(&format!("/run/user/{}", unsafe { libc::getuid() })).is_dir(),
    )
}

/// True when `pid` is this process's child: a core that fell back to a
/// direct child would be (D2); a launchd-started one has parent 1. (Comparing
/// sessions would not do: a herdr launchd started is in launchd's session.)
fn is_our_child(pid: u32) -> bool {
    pid != 0 && crate::platform::parent_pid(pid) == Some(std::process::id())
}

#[cfg(test)]
fn check_version(client: &CoreClient) -> Result<Value, CoreError> {
    check_version_by(client, Instant::now() + HANDSHAKE_WAIT)
}

fn check_version_by(client: &CoreClient, deadline: Instant) -> Result<Value, CoreError> {
    let deadline = deadline.min(Instant::now() + HANDSHAKE_WAIT);
    if deadline <= Instant::now() {
        return Err(CoreError::Unavailable(
            "no time left to ask herdr-core its version".into(),
        ));
    }
    let status = client.call_by("server.status", json!({}), deadline)?;
    let text = status["version"].as_str().unwrap_or_default();
    match parse_version(text) {
        Some(version) if version >= MIN_CORE_VERSION => Ok(status),
        _ => Err(CoreError::Unavailable(format!(
            "herdr-core {text} is older than {}.{}.{}",
            MIN_CORE_VERSION.0, MIN_CORE_VERSION.1, MIN_CORE_VERSION.2
        ))),
    }
}

/// The primary session's client socket, by core's endpoint rules
/// (`docs/security.md` § State and endpoints), where `HC_SOCKET` wins.
pub(crate) fn primary_socket_path(session: &str) -> PathBuf {
    let hc_socket = std::env::var_os("HC_SOCKET").map(PathBuf::from);
    if let Some(path) = &hc_socket {
        static LOGGED: std::sync::Once = std::sync::Once::new();
        LOGGED.call_once(|| {
            info!(
                socket = %path.display(),
                session,
                "HC_SOCKET is set: herdr-core is reached there, not at the session's own socket"
            );
        });
    }
    socket_path_from(
        session,
        hc_socket,
        std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from),
        std::env::var_os("XDG_STATE_HOME").map(PathBuf::from),
        std::env::var_os("HOME").map(PathBuf::from),
        Path::new(&format!("/run/user/{}", unsafe { libc::getuid() })).is_dir(),
    )
}

fn socket_path_from(
    session: &str,
    hc_socket: Option<PathBuf>,
    runtime_dir: Option<PathBuf>,
    state_home: Option<PathBuf>,
    home: Option<PathBuf>,
    run_user_exists: bool,
) -> PathBuf {
    let name = format!("{session}.sock");
    if let Some(path) = hc_socket {
        return path;
    }
    if let Some(dir) = runtime_dir {
        return dir.join("herdr-core").join(name);
    }
    if run_user_exists {
        let uid = unsafe { libc::getuid() };
        return PathBuf::from(format!("/run/user/{uid}/herdr-core")).join(name);
    }
    let state = state_home.unwrap_or_else(|| home.unwrap_or_default().join(".local/state"));
    state.join("herdr-core").join(session).join(name)
}

/// Parses `0.1.21` (or `0.1.21-rc.1`) as a comparable triple.
pub(crate) fn parse_version(text: &str) -> Option<(u64, u64, u64)> {
    let core = text
        .trim()
        .trim_start_matches("hc ")
        .split(['-', '+'])
        .next()?;
    let mut parts = core.split('.').map(|part| part.parse::<u64>().ok());
    Some((parts.next()??, parts.next()??, parts.next()??))
}

#[cfg(test)]
mod tests {
    use super::super::fake::FakeCore;
    use super::*;

    #[test]
    fn socket_path_follows_core_endpoint_rules() {
        let home = Some(PathBuf::from("/home/u"));
        assert_eq!(
            socket_path_from(
                "herdr",
                Some("/x.sock".into()),
                None,
                None,
                home.clone(),
                false
            ),
            PathBuf::from("/x.sock")
        );
        assert_eq!(
            socket_path_from(
                "herdr",
                None,
                Some("/run/rt".into()),
                None,
                home.clone(),
                true
            ),
            PathBuf::from("/run/rt/herdr-core/herdr.sock")
        );
        assert_eq!(
            socket_path_from("herdr", None, None, None, home.clone(), false),
            PathBuf::from("/home/u/.local/state/herdr-core/herdr/herdr.sock")
        );
        assert_eq!(
            socket_path_from("herdr", None, None, Some("/st".into()), home, false),
            PathBuf::from("/st/herdr-core/herdr/herdr.sock")
        );
    }

    // V42 (core-phase3 D6): with `HC_SOCKET` set, the primary is reached
    // there and every other session at its own socket.
    #[test]
    fn hc_socket_names_the_primarys_socket_only() {
        std::env::set_var("HC_SOCKET", "/x/primary.sock");
        std::env::set_var("XDG_RUNTIME_DIR", "/run/rt");
        assert_eq!(
            primary_socket_path("herdr"),
            PathBuf::from("/x/primary.sock")
        );
        for session in ["herdr", "default"] {
            assert_eq!(
                secondary_socket_path(session),
                PathBuf::from(format!("/run/rt/herdr-core/{session}.sock"))
            );
        }
    }

    #[test]
    fn only_a_folder_we_own_and_alone_can_write_holds_a_trusted_socket() {
        assert_eq!(socket_folder_refusal(501, 0o40700, 501), None);
        assert_eq!(socket_folder_refusal(501, 0o40755, 501), None);
        assert!(socket_folder_refusal(502, 0o40700, 501).is_some_and(|r| r.contains("uid 502")));
        assert!(socket_folder_refusal(0, 0o41777, 501).is_some(), "/tmp");
        for mode in [0o40770, 0o40720, 0o40702, 0o40777] {
            assert!(
                socket_folder_refusal(501, mode, 501).is_some_and(|r| r.contains("writable")),
                "{mode:o}"
            );
        }
    }

    #[test]
    fn a_core_socket_in_a_folder_others_can_write_is_refused_before_hello() {
        use std::os::unix::fs::PermissionsExt as _;
        let core = FakeCore::start();
        let folder = core.socket.parent().expect("socket folder");
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o770)).expect("chmod");
        let err = CoreClient::connect(&core.socket, None)
            .err()
            .expect("refused");
        assert!(
            matches!(&err, CoreError::Unavailable(reason) if reason.contains("writable")),
            "{err}"
        );
        assert!(core.requests().is_empty(), "no hello was sent");
    }

    #[test]
    fn parses_core_versions() {
        assert_eq!(parse_version("0.1.21"), Some((0, 1, 21)));
        assert_eq!(parse_version("hc 0.1.21"), Some((0, 1, 21)));
        assert_eq!(parse_version("0.2.0-rc.1"), Some((0, 2, 0)));
        assert_eq!(parse_version("nope"), None);
        assert!(parse_version("0.1.17").unwrap() < MIN_CORE_VERSION);
    }

    #[test]
    fn connects_says_hello_and_calls() {
        let core = FakeCore::start();
        let client = CoreClient::connect(&core.socket, None).expect("connect");
        assert!(client.automatic_input());
        let status = client
            .call("server.status", json!({}), Duration::from_secs(5))
            .expect("status");
        assert_eq!(status["version"], "0.1.21");
        let requests = core.requests();
        assert_eq!(
            requests.last().map(|r| r["method"].clone()),
            Some(json!("server.status"))
        );
        assert!(core
            .received()
            .iter()
            .all(|frame| frame.channel == 0 && frame.kind == kind::DATA));
    }

    #[test]
    fn refuses_another_protocol_generation() {
        let core = FakeCore::start_with(|config| config.generation = 2);
        let err = CoreClient::connect(&core.socket, None)
            .err()
            .expect("refused");
        assert!(matches!(err, CoreError::Unavailable(reason) if reason.contains("generation 2")));
    }

    #[test]
    fn refuses_a_core_older_than_the_minimum() {
        let core = FakeCore::start_with(|config| config.version = "0.1.17".into());
        let client = CoreClient::connect(&core.socket, None).expect("connect");
        let err = check_version(&client).expect_err("too old");
        assert!(matches!(err, CoreError::Unavailable(reason) if reason.contains("0.1.17")));
    }

    // Security review M4: an allow-list, so a token or an agent socket in
    // herdr's environment never reaches the core.
    #[test]
    fn the_core_starts_without_our_panes_identity() {
        let inherited = [
            ("PATH", "/usr/bin"),
            ("HOME", "/home/u"),
            ("LC_ALL", "en_US.UTF-8"),
            ("XDG_RUNTIME_DIR", "/run/u"),
            ("HC_SOCKET", "/run/u/hc.sock"),
            ("HC_SESSION", "other"),
            ("HERDR_PANE_ID", "w1:p1"),
            ("CLAUDECODE", "1"),
            ("CLAUDE_CODE_CHILD_SESSION", "1"),
            ("ANTHROPIC_BASE_URL", "http://proxy"),
            ("HC_TERMINAL_ID", "t7"),
            ("SSH_AUTH_SOCK", "/tmp/agent.sock"),
            ("GITEA_TOKEN", "secret"),
            ("OP_SESSION_x", "secret"),
        ]
        .map(|(k, v)| (k.to_string(), v.to_string()));
        let command = core_start_command(Path::new("/opt/hc/bin/hc"), "herdr", inherited);
        let env: Vec<(String, Option<String>)> = command
            .get_envs()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().into_owned(),
                    v.map(|v| v.to_string_lossy().into_owned()),
                )
            })
            .collect();
        let mut keys: Vec<&str> = env.iter().map(|(k, _)| k.as_str()).collect();
        keys.sort_unstable();
        assert_eq!(
            keys,
            [
                "HC_SESSION",
                "HC_SOCKET",
                "HOME",
                "LC_ALL",
                "PATH",
                "XDG_RUNTIME_DIR"
            ]
        );
        for stripped in [
            "HERDR_PANE_ID",
            "CLAUDECODE",
            "CLAUDE_CODE_CHILD_SESSION",
            "ANTHROPIC_BASE_URL",
            "HC_TERMINAL_ID",
            "SSH_AUTH_SOCK",
            "GITEA_TOKEN",
        ] {
            assert!(!keys.contains(&stripped), "{stripped} leaked: {keys:?}");
        }
        assert!(env.contains(&("HC_SESSION".into(), Some("herdr".into()))));
        assert_eq!(command.get_program(), "/opt/hc/bin/hc");
        assert_eq!(command.get_args().collect::<Vec<_>>(), ["server", "start"]);
    }

    // Security review M5: the installed hc wins over one earlier on PATH;
    // PATH is used only without it.
    #[test]
    fn the_installed_hc_wins_over_one_earlier_on_path() {
        use std::os::unix::fs::PermissionsExt as _;
        let root = std::env::temp_dir().join(format!("hcpick-{}", std::process::id()));
        let (planted, home_bin) = (root.join("planted"), root.join("home/.local/bin"));
        for folder in [&planted, &home_bin] {
            std::fs::create_dir_all(folder).expect("folder");
            let hc = folder.join("hc");
            std::fs::write(&hc, "#!/bin/sh\n").expect("hc");
            std::fs::set_permissions(&hc, std::fs::Permissions::from_mode(0o755)).expect("mode");
        }
        let path = std::env::join_paths([&planted]).unwrap();
        let installed = root.join("home").join(INSTALLED_HC);
        assert_eq!(
            choose_hc(Some(&installed), Some(&path)),
            Some((installed.clone(), false))
        );
        std::fs::remove_file(&installed).expect("uninstall");
        assert_eq!(
            choose_hc(Some(&installed), Some(&path)),
            Some((planted.join("hc"), true))
        );
        assert_eq!(choose_hc(None, None), None);
        let _ = std::fs::remove_dir_all(root);
    }

    // Security review M5: a start that hangs is stopped at its limit; exit
    // codes 0 and 5 leave a core, others do not.
    #[test]
    fn a_hanging_start_is_stopped_at_its_limit() {
        let sh = |script: &str| {
            let mut command = std::process::Command::new("/bin/sh");
            command.args(["-c", script]);
            command
        };
        let started = std::time::Instant::now();
        let err = run_start(sh("exec sleep 30"), Duration::from_millis(200))
            .expect_err("a hanging start fails");
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{:?}",
            started.elapsed()
        );
        assert!(err.to_string().contains("did not finish"), "{err}");
        assert_eq!(run_start(sh("exit 0"), START_LIMIT), Ok(()));
        assert_eq!(run_start(sh("exit 5"), START_LIMIT), Ok(()));
        assert!(run_start(sh("exit 1"), START_LIMIT).is_err());
    }

    #[test]
    fn hc_is_the_first_executable_in_an_absolute_path_folder() {
        use std::os::unix::fs::PermissionsExt as _;
        let root = std::env::temp_dir().join(format!("hcpath-{}", std::process::id()));
        let (plain, exec, later) = (root.join("a"), root.join("b"), root.join("c"));
        for (folder, mode) in [(&plain, 0o644), (&exec, 0o755), (&later, 0o755)] {
            std::fs::create_dir_all(folder).expect("folder");
            let hc = folder.join("hc");
            std::fs::write(&hc, "#!/bin/sh\n").expect("hc");
            std::fs::set_permissions(&hc, std::fs::Permissions::from_mode(mode)).expect("mode");
        }
        let path = std::env::join_paths([
            "relative",
            plain.to_str().unwrap(),
            exec.to_str().unwrap(),
            later.to_str().unwrap(),
        ])
        .expect("PATH");
        assert_eq!(find_on_path("hc", Some(&path)), Some(exec.join("hc")));
        assert_eq!(find_on_path("hc", None), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_missing_socket_is_unavailable() {
        let err = CoreClient::connect(Path::new("/nonexistent/herdr-core-test.sock"), None)
            .err()
            .expect("refused");
        assert!(matches!(err, CoreError::Unavailable(_)));
    }

    #[test]
    fn a_core_that_is_our_child_is_told_apart_from_a_detached_one() {
        let mut child = std::process::Command::new("sleep")
            .arg("5")
            .spawn()
            .expect("spawn sleep");
        assert!(is_our_child(child.id()), "a direct child");
        let _ = child.kill();
        let _ = child.wait();
        assert!(
            !is_our_child(std::process::id()),
            "this process is not its own child"
        );
        assert!(!is_our_child(1), "launchd or init");
        assert!(!is_our_child(0), "no pid");
    }

    #[test]
    fn dropping_the_last_client_closes_the_connection() {
        let core = FakeCore::start();
        let client = CoreClient::connect(&core.socket, None).expect("connect");
        let other = client.clone();
        drop(client);
        assert!(!other.is_closed(), "a clone keeps the connection");
        drop(other);
        // Behaviour, not timing: the core sees the hang-up (a leaked
        // connection would keep it open for good). Generous under load.
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !core.client_hung_up() {
            assert!(
                std::time::Instant::now() < deadline,
                "the dropped client's connection stayed open"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn core_errors_come_back_with_their_kind() {
        let core = FakeCore::start();
        let client = CoreClient::connect(&core.socket, None).expect("connect");
        let err = client
            .call(
                "terminal.get",
                json!({"terminal": "t404"}),
                Duration::from_secs(5),
            )
            .expect_err("not found");
        assert_eq!(
            err,
            CoreError::Rpc {
                kind: "not_found".into(),
                message: "no terminal t404".into()
            }
        );
    }

    #[test]
    fn stream_frames_sent_right_after_the_attach_reply_are_not_lost() {
        let core = FakeCore::start_with(|config| config.first_paint = b"first-paint".to_vec());
        let client = CoreClient::connect(&core.socket, None).expect("connect");
        let (sink, events) = stream_channel();
        let reply = client
            .attach(json!({"terminal": "t1"}), sink, Duration::from_secs(5))
            .expect("attach");
        assert_eq!(reply["channel"], 1);
        assert_eq!(
            events.recv_timeout(Duration::from_secs(5)).unwrap(),
            StreamEvent::Data(b"first-paint".to_vec())
        );
    }

    #[test]
    fn a_hello_reply_longer_than_the_limit_is_refused() {
        let mut padded = vec![b' '; HELLO_LIMIT as usize];
        padded.extend_from_slice(br#"{"jsonrpc":"2.0","id":0,"result":{"generation":1}}"#);
        padded.push(b'\n');
        let core = FakeCore::start_with(|config| config.hello_line = Some(padded));
        let err = CoreClient::connect(&core.socket, None)
            .err()
            .expect("refused");
        assert!(
            matches!(&err, CoreError::Unavailable(reason) if reason.contains("hello reply longer")),
            "{err}"
        );
    }

    #[test]
    fn a_stream_sent_past_its_credit_is_dropped_and_the_connection_stays() {
        let core = FakeCore::start();
        let client = CoreClient::connect(&core.socket, None).expect("connect");
        let (sink, events) = stream_channel();
        let reply = client
            .attach(json!({"terminal": "t1"}), sink, Duration::from_secs(5))
            .expect("attach");
        let channel = reply["channel"].as_u64().expect("channel") as u32;
        // Nothing reads the stream and nothing credits it: a core that
        // honours credit would stop at CREDIT_WINDOW.
        let chunk = vec![b'x'; 16 * 1024];
        for _ in 0..(3 * CREDIT_WINDOW as usize / chunk.len()) {
            core.send(Frame::new(channel, kind::DATA, chunk.clone()));
        }
        // The reader handles frames in order, so once this reply is back every
        // data frame above has been queued or refused; only then drain, or a
        // fast drain keeps the queue under the bound.
        client
            .call("server.status", json!({}), Duration::from_secs(5))
            .expect("the reader serves calls");
        let mut queued = 0;
        let lost = loop {
            match events.recv_timeout(Duration::from_secs(5)) {
                Ok(StreamEvent::Data(bytes)) => queued += bytes.len(),
                other => break other,
            }
        };
        assert_eq!(lost, Ok(StreamEvent::ConnectionLost));
        assert!(queued <= STREAM_QUEUE_LIMIT, "{queued} bytes queued");
        assert!(!client.is_closed(), "other streams keep the connection");
        client
            .call("server.status", json!({}), Duration::from_secs(5))
            .expect("the reader still serves calls");
    }

    #[test]
    fn a_core_that_stops_reading_is_disconnected_after_the_write_deadline() {
        let core = FakeCore::start_with(|config| config.reads_after_hello = false);
        let client = CoreClient::connect(&core.socket, None).expect("connect");
        let frame = Frame::new(1, kind::DATA, vec![0u8; 1024 * 1024]);
        let started = std::time::Instant::now();
        let err = loop {
            if let Err(err) = client.send(&frame) {
                break err;
            }
            assert!(
                started.elapsed() < Duration::from_secs(30),
                "writes never stalled"
            );
        };
        assert_eq!(err, CoreError::Closed);
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !client.is_closed() {
            assert!(
                std::time::Instant::now() < deadline,
                "the stalled connection stayed open"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Polls `done` for up to five seconds: a bounded wait for another
    /// thread, never a measure of how long anything took.
    fn wait_until(done: impl Fn() -> bool) -> bool {
        let limit = Instant::now() + Duration::from_secs(5);
        while Instant::now() < limit {
            if done() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        done()
    }

    fn requests_of(core: &FakeCore, method: &str) -> usize {
        core.methods().iter().filter(|m| *m == method).count()
    }

    /// Sets `flag` when dropped, so a panic inside a scope still stops the
    /// worker the scope would otherwise wait for.
    struct StopOnDrop<'a>(&'a AtomicBool);

    impl Drop for StopOnDrop<'_> {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Release);
        }
    }

    fn short_probes(client: &CoreClient) {
        client.inner.probe_wait_ms.store(150, Ordering::Relaxed);
    }

    // Fork issue 410: a forwarded call that times out while core still
    // answers `server.status` is a slow call, not a dead link. Fails if a
    // timeout shuts the connection itself (a4ff0937's shape), or if a
    // probe's reply is not taken as alive.
    #[test]
    fn a_slow_call_on_a_live_connection_keeps_it_and_its_streams() {
        let core = FakeCore::start_with(|config| config.first_paint = b"paint".to_vec());
        let client = CoreClient::connect(&core.socket, None).expect("connect");
        short_probes(&client);
        let (sink, events) = stream_channel();
        let reply = client
            .attach(json!({"terminal": "t1"}), sink, Duration::from_secs(5))
            .expect("attach");
        let channel = reply["channel"].as_u64().expect("channel") as u32;
        assert_eq!(
            events.recv_timeout(Duration::from_secs(5)),
            Ok(StreamEvent::Data(b"paint".to_vec()))
        );
        core.hold_replies(vec!["terminal.get"]);
        let slow = client.call(
            "terminal.get",
            json!({"terminal": "t1"}),
            Duration::from_millis(200),
        );
        assert!(matches!(slow, Err(CoreError::Timeout(_))), "{slow:?}");
        // At least one probe (a late status reply may let a second go).
        assert!(wait_until(|| requests_of(&core, "server.status") >= 1));
        assert!(wait_until(|| !client.inner.probing.load(Ordering::Acquire)));
        assert!(!client.is_closed(), "a slow call cut a healthy connection");
        core.send(Frame::new(channel, kind::DATA, b"more".to_vec()));
        assert_eq!(
            events.recv_timeout(Duration::from_secs(5)),
            Ok(StreamEvent::Data(b"more".to_vec()))
        );
        let ok = client.call("server.status", json!({}), Duration::from_secs(5));
        assert!(ok.is_ok(), "{ok:?}");
    }

    // Fork issue 410 (a): the status reply never comes, but stream data keeps
    // arriving the whole time: core is talking, so the connection stays.
    // Fails if the `reads` comparison in `probe_episode` is removed (all
    // probes go unanswered, so the episode ends in a shutdown and `closed`).
    #[test]
    fn a_connection_that_keeps_streaming_is_not_shut_for_a_silent_probe() {
        let core = FakeCore::start_with(|config| config.first_paint = b"paint".to_vec());
        let client = CoreClient::connect(&core.socket, None).expect("connect");
        short_probes(&client);
        let (sink, events) = stream_channel();
        let reply = client
            .attach(json!({"terminal": "t1"}), sink, Duration::from_secs(5))
            .expect("attach");
        let channel = reply["channel"].as_u64().expect("channel") as u32;
        core.hold_replies(vec!["terminal.get", "server.status"]);
        let stop = AtomicBool::new(false);
        std::thread::scope(|scope| {
            // Bounded as well: 20 s at most, whatever the main thread does.
            scope.spawn(|| {
                for _ in 0..2000 {
                    if stop.load(Ordering::Acquire) {
                        break;
                    }
                    core.send(Frame::new(channel, kind::DATA, b"tick".to_vec()));
                    std::thread::sleep(Duration::from_millis(10));
                }
            });
            let _stop_on_unwind = StopOnDrop(&stop);
            let slow = client.call(
                "terminal.get",
                json!({"terminal": "t1"}),
                Duration::from_millis(200),
            );
            assert!(matches!(slow, Err(CoreError::Timeout(_))), "{slow:?}");
            // The episode ends (data was read), and nothing was shut.
            assert!(wait_until(|| !client.inner.probing.load(Ordering::Acquire)));
        });
        assert!(!client.is_closed(), "a streaming connection was shut");
        assert!(!core.client_hung_up());
        drop(events);
    }

    // Fork issue 410 (b): nothing is answered and nothing arrives, probe
    // after probe: the connection is shut for real. The peer sees the
    // hang-up, streams get ConnectionLost, another pending call ends
    // `Closed`, and a later call is `Closed` and sends nothing. Fails if the
    // `shutdown` at the end of `probe_episode` is deleted (no hang-up, no
    // ConnectionLost, the other call keeps waiting).
    #[test]
    fn a_connection_core_does_not_answer_on_is_shut_and_its_users_told() {
        let core = FakeCore::start_with(|config| config.first_paint = b"paint".to_vec());
        let client = CoreClient::connect(&core.socket, None).expect("connect");
        short_probes(&client);
        let (sink, events) = stream_channel();
        client
            .attach(json!({"terminal": "t1"}), sink, Duration::from_secs(5))
            .expect("attach");
        assert_eq!(
            events.recv_timeout(Duration::from_secs(5)),
            Ok(StreamEvent::Data(b"paint".to_vec()))
        );
        core.hold_replies(vec!["terminal.get", "terminal.list", "server.status"]);
        let other = {
            let client = client.clone();
            std::thread::spawn(move || {
                client.call("terminal.list", json!({}), Duration::from_secs(30))
            })
        };
        assert!(wait_until(|| requests_of(&core, "terminal.list") == 1));
        let first = client.call(
            "terminal.get",
            json!({"terminal": "t1"}),
            Duration::from_millis(200),
        );
        assert!(matches!(first, Err(CoreError::Timeout(_))), "{first:?}");
        assert!(wait_until(|| client.is_closed()), "never closed");
        assert!(
            wait_until(|| core.client_hung_up()),
            "the socket stayed open"
        );
        assert_eq!(
            events.recv_timeout(Duration::from_secs(5)),
            Ok(StreamEvent::ConnectionLost)
        );
        assert_eq!(other.join().expect("other call"), Err(CoreError::Closed));
        let sent = core.methods();
        let next = client.call("terminal.get", json!({}), Duration::from_secs(5));
        assert_eq!(next, Err(CoreError::Closed));
        assert_eq!(core.methods(), sent, "a call was sent after the shutdown");
        // The policy itself, not its constant: three probes (`PROBE_COUNT`).
        assert_eq!(
            requests_of(&core, "server.status"),
            3,
            "every probe of the episode, and no more"
        );
    }

    // Fork issue 410 (c): a timeout that lands inside a running probe
    // episode starts no second one. The probes are held and each waits 30 s,
    // so the episode is still running whenever the second call times out,
    // however the threads are scheduled; the fake's request record says when
    // the first probe and the second call were seen, and core hanging up
    // ends the episode at the end. Fails if the `probing.swap` guard in
    // `probe_after_timeout` is removed (the second timeout sends a second
    // probe).
    #[test]
    fn timeouts_during_one_probe_episode_start_no_second_episode() {
        let core = FakeCore::start();
        let client = CoreClient::connect(&core.socket, None).expect("connect");
        client.inner.probe_wait_ms.store(30_000, Ordering::Relaxed);
        core.hold_replies(vec!["terminal.get", "server.status"]);
        let first = client.call(
            "terminal.get",
            json!({"terminal": "t1"}),
            Duration::from_millis(100),
        );
        assert!(matches!(first, Err(CoreError::Timeout(_))), "{first:?}");
        assert!(wait_until(|| requests_of(&core, "server.status") == 1));
        let second = client.call(
            "terminal.get",
            json!({"terminal": "t1"}),
            Duration::from_millis(100),
        );
        assert!(matches!(second, Err(CoreError::Timeout(_))), "{second:?}");
        assert_eq!(requests_of(&core, "terminal.get"), 2);
        assert!(client.inner.probing.load(Ordering::Acquire));
        // A second episode would send its probe within moments of that
        // timeout; give it a bounded while to show itself.
        assert!(
            !wait_for(Duration::from_millis(300), || requests_of(
                &core,
                "server.status"
            ) >= 2),
            "a second timeout started a second episode"
        );
        core.hang_up();
        assert!(wait_until(|| !client.inner.probing.load(Ordering::Acquire)));
    }

    /// Whether `done` became true within `span`.
    fn wait_for(span: Duration, done: impl Fn() -> bool) -> bool {
        let limit = Instant::now() + span;
        while Instant::now() < limit {
            if done() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        done()
    }

    /// Fills the client's outbound socket until a write cannot go on, as a
    /// core that stopped reading leaves it. The junk corrupts the frame
    /// stream; the tests that use it never read the connection's answers.
    fn fill_outbound(client: &CoreClient) {
        let mut writer = lock(&client.inner.writer);
        writer
            .set_write_timeout(Some(Duration::from_millis(20)))
            .expect("write timeout");
        for chunk in [4096_usize, 1] {
            let junk = vec![0_u8; chunk];
            for _ in 0..200_000 {
                if writer.write(&junk).is_err() {
                    break;
                }
            }
        }
        let _ = writer.set_write_timeout(Some(WRITE_TIMEOUT));
    }

    // Fork issue 410 (d): core stopped reading while it may still write; the
    // probe cannot write even one byte. That is inconclusive: no shutdown,
    // no ConnectionLost. Fails if `send_frame` shuts the socket on a probe
    // write that wrote nothing (the first rework's shape), because the
    // stream would then see ConnectionLost.
    #[test]
    fn a_probe_that_cannot_be_written_does_not_shut_the_connection() {
        let core = FakeCore::start();
        let client = CoreClient::connect(&core.socket, None).expect("connect");
        short_probes(&client);
        let (sink, events) = stream_channel();
        client
            .attach(json!({"terminal": "t1"}), sink, Duration::from_secs(5))
            .expect("attach");
        core.stop_reading();
        lock(&client.inner.writer).write_all(b"x").expect("write");
        assert!(wait_until(|| core.reading_stopped()));
        fill_outbound(&client);
        let before = requests_of(&core, "server.status");
        client.probe_episode();
        assert!(!client.is_closed());
        assert!(
            events.recv_timeout(Duration::from_millis(500)).is_err(),
            "the stream was told the connection was lost"
        );
        assert_eq!(requests_of(&core, "server.status"), before);
    }

    // Fork issue 410 (e): the probe wrote a prefix of its frame and then
    // blocked: the rest cannot be written without corrupting the stream, so
    // the connection IS shut, unlike the zero-byte case (d). The frame is
    // far larger than any socket buffer, so a prefix goes out and the rest
    // blocks, the fake having stopped reading. Fails if the `sent == 0`
    // test in `send_frame` is removed (every timed-out probe write would be
    // `Unavailable` and the half-written stream kept).
    #[test]
    fn a_probe_that_wrote_only_part_of_its_frame_shuts_the_connection() {
        let core = FakeCore::start();
        let client = CoreClient::connect(&core.socket, None).expect("connect");
        let (sink, events) = stream_channel();
        client
            .attach(json!({"terminal": "t1"}), sink, Duration::from_secs(5))
            .expect("attach");
        core.stop_reading();
        lock(&client.inner.writer).write_all(b"x").expect("write");
        assert!(wait_until(|| core.reading_stopped()));
        let big = Frame::new(0, kind::DATA, vec![0_u8; 8 * 1024 * 1024]);
        let written = client.send_frame(
            &big,
            Some(Instant::now() + Duration::from_millis(300)),
            true,
        );
        assert_eq!(written, Err(CoreError::Closed));
        assert!(wait_until(|| client.is_closed()), "never closed");
        // The fake no longer reads, so it cannot see the hang-up; the
        // stream's ConnectionLost comes from the reader ending on the shut
        // socket.
        let mut lost = false;
        while let Ok(event) = events.recv_timeout(Duration::from_secs(5)) {
            if event == StreamEvent::ConnectionLost {
                lost = true;
                break;
            }
        }
        assert!(lost, "the stream was not told the connection was lost");
    }

    // Fork issue 410 (d, second case): the writer lock is held elsewhere for
    // the whole probe: it is never sent, which is inconclusive too. Fails if
    // `Unavailable` from a probe is counted as silence.
    #[test]
    fn a_probe_that_cannot_get_the_writer_does_not_shut_the_connection() {
        let core = FakeCore::start();
        let client = CoreClient::connect(&core.socket, None).expect("connect");
        short_probes(&client);
        let (sink, events) = stream_channel();
        client
            .attach(json!({"terminal": "t1"}), sink, Duration::from_secs(5))
            .expect("attach");
        let held = lock(&client.inner.writer);
        client.probe_episode();
        drop(held);
        assert!(!client.is_closed());
        assert!(
            events.recv_timeout(Duration::from_millis(500)).is_err(),
            "the stream was told the connection was lost"
        );
    }

    // Fork issue 317 M6: one absolute deadline through the hello, the
    // version check and a call's write and wait. A hello that comes a byte at
    // a time (each read within a per-read timeout), a version reply that
    // never comes, and a call whose write stalls on a core that stopped
    // reading each end by the deadline, not a fresh timeout per step.
    #[test]
    fn a_slow_core_holds_no_step_past_the_deadline() {
        let within = |what: &str, started: Instant, limit: Duration| {
            assert!(
                started.elapsed() < limit,
                "{what} took {:?}",
                started.elapsed()
            );
        };
        let dripping = FakeCore::start_with(|config| {
            config.hello_drip = Some(Duration::from_millis(40));
        });
        let started = Instant::now();
        let slow_hello = CoreClient::connect_by(
            &dripping.socket,
            None,
            Instant::now() + Duration::from_millis(600),
        );
        assert!(slow_hello.is_err(), "the hello finished in time");
        within("a dripped hello", started, Duration::from_millis(1500));

        let no_version = FakeCore::start_with(|config| config.stall_on.push("server.status"));
        let started = Instant::now();
        let stalled = connect_at_by(
            &no_version.socket,
            Instant::now() + Duration::from_millis(600),
        );
        assert!(stalled.is_err(), "no version, no client");
        within("a stalled version", started, Duration::from_millis(1500));

        let deaf = FakeCore::start_with(|config| config.reads_after_hello = false);
        let client = CoreClient::connect(&deaf.socket, None).expect("connect");
        let big = json!({"data": "x".repeat(4 * 1024 * 1024)});
        let started = Instant::now();
        let blocked = client.call_by(
            "file.write",
            big,
            Instant::now() + Duration::from_millis(600),
        );
        assert!(blocked.is_err(), "{blocked:?}");
        within("a blocked write", started, Duration::from_millis(1500));

        let after = client.call_by("server.status", json!({}), Instant::now());
        assert!(
            matches!(after, Err(CoreError::Unavailable(_) | CoreError::Closed)),
            "with no time left nothing is sent: {after:?}"
        );
    }

    // Fork issue 321 (review P2): a call with a deadline never waits past
    // it for the connection's writer. Here another write, to a core that
    // stopped reading, holds the writer for its own 5 s write timeout; a
    // guarded close's call behind it gives up at its deadline instead.
    #[test]
    fn a_held_writer_keeps_no_call_past_its_deadline() {
        let deaf = FakeCore::start_with(|config| config.reads_after_hello = false);
        let client = CoreClient::connect(&deaf.socket, None).expect("connect");
        let writer = client.clone();
        let stalled = std::thread::spawn(move || {
            writer.send(&Frame::new(1, kind::DATA, vec![0u8; 8 * 1024 * 1024]))
        });
        std::thread::sleep(Duration::from_millis(300));
        let started = Instant::now();
        let answer = client.call_small_by(
            "server.status",
            json!({}),
            Instant::now() + Duration::from_millis(500),
        );
        let took = started.elapsed();
        assert!(answer.is_err(), "{answer:?}");
        assert!(
            took < Duration::from_millis(1500),
            "waited {took:?} behind another write"
        );
        let _ = stalled.join();
    }

    #[test]
    fn notifications_reach_the_event_handler() {
        let core = FakeCore::start();
        let (tx, rx) = mpsc::channel();
        let tx = Mutex::new(tx);
        let client = CoreClient::connect(
            &core.socket,
            Some(Box::new(move |message: &Value| {
                let _ = lock(&tx).send(message.clone());
            })),
        )
        .expect("connect");
        core.notify(json!({"jsonrpc": "2.0", "method": "event", "params": {"seq": 1, "type": "status", "terminal": "t1", "data": {"state": "working"}}}));
        let event = rx.recv_timeout(Duration::from_secs(5)).expect("event");
        assert_eq!(event["params"]["data"]["state"], "working");
        drop(client);
    }

    // Fork issue 411: an attach that timed out still got attached in core
    // when the slow core answered; the client detaches that channel and
    // routes none of its data.
    #[test]
    fn a_late_attach_reply_after_a_timeout_is_detached_and_routes_nothing() {
        let core = FakeCore::start_with(|config| config.first_paint = b"first-paint".to_vec());
        let client = CoreClient::connect(&core.socket, None).expect("connect");
        core.slow_down(vec!["terminal.attach"], Duration::from_millis(600));
        let (sink, events) = stream_channel();
        let reply = client.attach(json!({"terminal": "t1"}), sink, Duration::from_millis(100));
        assert_eq!(reply, Err(CoreError::Timeout("a call")));

        let deadline = Instant::now() + Duration::from_secs(5);
        let closes = || {
            core.received()
                .iter()
                .filter(|frame| frame.kind == kind::CLOSE)
                .map(|frame| frame.channel)
                .collect::<Vec<_>>()
        };
        while closes().is_empty() {
            assert!(
                Instant::now() < deadline,
                "the late channel was never detached"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(closes(), vec![1], "the attached channel is closed once");
        assert!(
            events.recv_timeout(Duration::from_millis(300)).is_err(),
            "no data of the abandoned attach reached the pane"
        );
    }

    #[test]
    fn a_dropped_connection_ends_pending_calls_and_streams() {
        let core = FakeCore::start();
        let client = CoreClient::connect(&core.socket, None).expect("connect");
        let (sink, events) = stream_channel();
        client
            .attach(json!({"terminal": "t1"}), sink, Duration::from_secs(5))
            .expect("attach");
        core.hang_up();
        assert_eq!(
            events.recv_timeout(Duration::from_secs(5)).unwrap(),
            StreamEvent::ConnectionLost
        );
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !client.is_closed() {
            assert!(
                std::time::Instant::now() < deadline,
                "client never saw the hang-up"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            client.call("server.status", json!({}), Duration::from_secs(1)),
            Err(CoreError::Closed)
        );
    }

    // L5.1: a bounded call refuses a reply over its bound before the reply
    // is parsed into a `Value`; one within it, and an unbounded call of the
    // same size, read it.
    #[test]
    fn a_bounded_call_refuses_a_reply_over_its_bound() {
        let big = "x".repeat(200 * 1024);
        let core = FakeCore::start_with(|config| {
            config.doc_value = json!({"pad": big});
        });
        let client = CoreClient::connect(&core.socket, None).expect("connect");
        let refused = client.call_bounded(
            "doc.get",
            json!({"name": "herdr-app"}),
            Duration::from_secs(5),
            128 * 1024,
        );
        assert!(
            matches!(&refused, Err(CoreError::Rpc { kind, .. }) if kind == "too_large"),
            "{refused:?}"
        );
        let read = client
            .call_bounded(
                "doc.get",
                json!({"name": "herdr-app"}),
                Duration::from_secs(5),
                256 * 1024,
            )
            .expect("within the bound");
        assert_eq!(
            read["value"]["pad"].as_str().map(str::len),
            Some(200 * 1024)
        );
        assert!(client
            .call(
                "doc.get",
                json!({"name": "herdr-app"}),
                Duration::from_secs(5)
            )
            .is_ok());
        assert_eq!(
            message_id(br#"{"jsonrpc":"2.0","id":7,"result":{}}"#),
            Some(7)
        );
        assert_eq!(message_id(br#"{"method":"event"}"#), None);
    }

    /// Live check against a real core: `HERDR_TEST_HC_SOCKET=<socket>` (a
    /// scratch or pilot session, never the user's default core).
    #[test]
    #[ignore = "needs a running herdr-core; set HERDR_TEST_HC_SOCKET"]
    fn live_client_runs_attaches_and_reads_a_real_core() {
        let Some(socket) = std::env::var_os("HERDR_TEST_HC_SOCKET") else {
            return;
        };
        let client = CoreClient::connect(Path::new(&socket), None).expect("connect");
        let status = client
            .call("server.status", json!({}), Duration::from_secs(5))
            .expect("status");
        let version = parse_version(status["version"].as_str().unwrap_or_default());
        assert!(version.is_some_and(|v| v >= MIN_CORE_VERSION), "{status}");
        let terminal = client
            .call(
                "terminal.run",
                json!({"argv": ["/bin/sh", "-c", "printf live-ok; exec sleep 5"],
                       "no_parent": true, "no_notify": true, "rm": true,
                       "labels": {"herdr.test": "client"}}),
                Duration::from_secs(5),
            )
            .expect("run");
        assert!(
            terminal["pid"].as_u64().is_some_and(|pid| pid > 0),
            "{terminal}"
        );
        let (sink, events) = stream_channel();
        let reply = client
            .attach(
                json!({"terminal": terminal["address"], "cols": 80, "rows": 24}),
                sink,
                Duration::from_secs(5),
            )
            .expect("attach");
        let channel = reply["channel"].as_u64().expect("channel") as u32;
        let mut seen = Vec::new();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !String::from_utf8_lossy(&seen).contains("live-ok") {
            let left = deadline.saturating_duration_since(std::time::Instant::now());
            match events.recv_timeout(left) {
                Ok(StreamEvent::Data(bytes)) => {
                    client
                        .send(&Frame::credit(channel, bytes.len() as u32))
                        .expect("credit");
                    seen.extend(bytes);
                }
                other => panic!("no output before {other:?}"),
            }
        }
        let _ = client.call(
            "terminal.kill",
            json!({"terminal": terminal["address"]}),
            Duration::from_secs(5),
        );
    }
}
