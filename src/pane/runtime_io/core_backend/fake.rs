//! An in-process stand-in for herdr-core, speaking the subset of its protocol
//! the core backend uses, so tests run without `hc` (core-backend design.md
//! § Verifier, "fake core").

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

use super::frame::{kind, Frame, FrameDecoder};

/// The pid the fake core reports for every terminal. No OS assigns it (Linux
/// `pid_max` is at most 4194304, macOS stops at 99998) yet it is a well-formed
/// `pid_t`, so closing a fake pane lists and signals nothing on the machine
/// running the tests (issue 404). A test that needs a real sweep spawns its
/// own process and reports that pid instead.
pub(crate) const FAKE_CORE_PID: u32 = 99_999_999;

pub(crate) struct FakeConfig {
    pub generation: u64,
    pub version: String,
    pub features: Vec<&'static str>,
    /// Bytes sent on a stream right after its attach reply.
    pub first_paint: Vec<u8>,
    pub pid: u32,
    /// Sent instead of the hello reply when set.
    pub hello_line: Option<Vec<u8>>,
    /// False: after hello, never read again, as a stalled core.
    pub reads_after_hello: bool,
    /// The hello reply goes a byte at a time, this far apart, as a core
    /// that answers slowly.
    pub hello_drip: Option<std::time::Duration>,
    /// How long `terminal.run` takes to answer, as a slow core; other calls
    /// on the connection are answered meanwhile.
    pub run_delay: std::time::Duration,
    /// `terminal.run` starts the terminal, then the connection drops before
    /// the answer, as a core that restarts mid-call (security review M3).
    pub lose_run_reply: bool,
    /// These calls answer with an `internal` error.
    pub failing: Vec<&'static str>,
    /// `terminal.kill` answers with the terminal still `live`, as a core
    /// whose kill did not take.
    pub kill_leaves_live: bool,
    /// After a `terminal.kill` that finished, ends this stream with the
    /// finished record, as core ends the streams attached to the terminal.
    pub kill_closes_stream: Option<u32>,
    /// What `machine.exec` answers (core's `ExecResult`); an empty run
    /// with exit code 0 when unset.
    pub exec_reply: Option<Value>,
    /// These calls are recorded and then the connection drops before any
    /// answer, as a link lost after the request was sent.
    pub hang_up_on: Vec<&'static str>,
    /// These calls are recorded and never answered, the connection left
    /// open, as a far program that runs on.
    pub stall_on: Vec<&'static str>,
    /// The error `machine.exec` answers instead of a result.
    pub exec_error: Option<Value>,
    /// `doc.get`'s `value`, whatever the name asked for.
    pub doc_value: Value,
    /// When set, answers each `machine.exec` from its params (instead of
    /// `exec_reply`), at the moment core gets it: a test sees what the
    /// caller had written by then, and can answer each run its own way.
    pub exec_handler: Option<ExecHandler>,
    /// Each `terminal.run` gets an address of its own (`t1`, `t2`, ...), as
    /// core gives them, instead of every run `t1`.
    pub distinct_addresses: bool,
    /// `terminal.run` answers with no pid, as a core whose run returned
    /// before its program's pid was known; the terminal's record has it.
    pub run_reply_without_pid: bool,
    /// `terminal.attach` answers that the terminal finished, and marks its
    /// record finished, as core does for a program that ended before the
    /// attach (a quick command).
    pub attach_answers_finished: bool,
    /// `terminal.attach` answers `resize_notifications: true` to an attach
    /// that asks for it, as herdr-core#1 does (fork issue 523); the test
    /// sends the RESIZE frames itself.
    pub resize_notifications: bool,
    /// The core has `size_control` (fork issue 525): `hello` lists it and
    /// `terminal.attach` answers yes to an attach that asks for it. The test
    /// sends the SIZE_CONTROL frames itself.
    pub size_control: bool,
}

/// What a test's `machine.exec` handler is: the call's params in, core's
/// `ExecResult` out.
pub(crate) type ExecHandler = Arc<dyn Fn(&Value) -> Value + Send + Sync>;

impl Default for FakeConfig {
    fn default() -> Self {
        Self {
            generation: 1,
            version: "0.1.21".into(),
            features: vec!["framed", "attach", "events", "status", "automatic_input"],
            first_paint: Vec::new(),
            pid: FAKE_CORE_PID,
            hello_line: None,
            reads_after_hello: true,
            hello_drip: None,
            run_delay: std::time::Duration::ZERO,
            lose_run_reply: false,
            failing: Vec::new(),
            kill_leaves_live: false,
            kill_closes_stream: None,
            exec_reply: None,
            hang_up_on: Vec::new(),
            stall_on: Vec::new(),
            exec_error: None,
            doc_value: Value::Null,
            exec_handler: None,
            distinct_addresses: false,
            run_reply_without_pid: false,
            attach_answers_finished: false,
            resize_notifications: false,
            size_control: false,
        }
    }
}

#[derive(Default)]
struct Shared {
    stream: Option<UnixStream>,
    /// Every frame the client sent, in order.
    received: Vec<Frame>,
    /// The client connections so far; each is numbered by its place, from 1.
    connections: usize,
    /// Every frame the client sent, with the connection it came on.
    received_on: Vec<(usize, Frame)>,
    /// Every stream `terminal.attach` gave: its connection, the terminal's
    /// address and the channel. Core numbers channels per connection, from
    /// 1 on each.
    attached: Vec<(usize, String, u32)>,
    /// Every JSON-RPC request the client sent.
    requests: Vec<Value>,
    /// Terminal records by address: run here, or left by an earlier server.
    terminals: std::collections::HashMap<String, Value>,
    /// Addresses core no longer knows: `terminal.get` answers `not_found`.
    gone: std::collections::HashSet<String>,
    /// Machines by name and the record `machine.list` gives them.
    machines: std::collections::BTreeMap<String, Value>,
    /// The client closed its connection.
    client_gone: bool,
    /// `terminal.run` calls not answered yet, and the most there were.
    runs_pending: usize,
    runs_pending_max: usize,
    /// The runs so far, for `distinct_addresses`.
    runs: u32,
    /// These calls are answered this much later (`slow_down`), others on
    /// the connection meanwhile.
    slow: Option<(Vec<&'static str>, std::time::Duration)>,
    /// Records the next attach of an address puts there first
    /// (`swap_on_attach`).
    swap_on_attach: std::collections::HashMap<String, Value>,
    /// These calls are answered only on `release_replies` (`hold_replies`),
    /// others on the connection meanwhile.
    held: Vec<&'static str>,
    /// The answers held so far, in order, with the connection each goes on.
    held_replies: Vec<(UnixStream, Vec<u8>)>,
    /// Stop reading at the next bytes (`stop_reading`), and whether it has.
    reading_paused: bool,
    reading_stopped: bool,
    /// The `FakeCore` is being dropped: parked workers end.
    cancelled: bool,
}

pub(crate) struct FakeCore {
    pub socket: PathBuf,
    dir: PathBuf,
    shared: Arc<Mutex<Shared>>,
    /// The serving threads, joined (bounded) when the fake is dropped.
    workers: Arc<Mutex<Vec<std::thread::JoinHandle<()>>>>,
}

impl FakeCore {
    pub(crate) fn start() -> Self {
        Self::start_with(|_| {})
    }

    pub(crate) fn start_with(configure: impl FnOnce(&mut FakeConfig)) -> Self {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        // Short: Unix socket paths have a small length limit.
        let dir = std::env::temp_dir().join(format!("hcf-{}-{nanos}", std::process::id()));
        Self::start_in(dir, "c.sock", configure)
    }

    /// A fake core whose socket is `dir/name`, as core lays out a session's
    /// socket, so a test can stand it in for a named session.
    pub(crate) fn start_in(
        dir: PathBuf,
        name: &str,
        configure: impl FnOnce(&mut FakeConfig),
    ) -> Self {
        let mut config = FakeConfig::default();
        configure(&mut config);
        std::fs::create_dir_all(&dir).expect("fake core dir");
        // As core's own: a socket folder others can write to is refused.
        std::fs::set_permissions(&dir, std::os::unix::fs::PermissionsExt::from_mode(0o700))
            .expect("fake core dir mode");
        let socket = dir.join(name);
        let listener = UnixListener::bind(&socket).expect("fake core bind");
        let shared = Arc::new(Mutex::new(Shared::default()));
        let thread_shared = Arc::clone(&shared);
        let config = Arc::new(config);
        let workers = Arc::new(Mutex::new(Vec::new()));
        let thread_workers = Arc::clone(&workers);
        std::thread::spawn(move || {
            // Each client is served on its own thread; `send` and `hang_up`
            // act on the latest one.
            for stream in listener.incoming().flatten() {
                let config = Arc::clone(&config);
                let shared = Arc::clone(&thread_shared);
                let worker = std::thread::spawn(move || serve(stream, &config, shared));
                lock(&thread_workers).push(worker);
            }
        });
        Self {
            socket,
            dir,
            shared,
            workers,
        }
    }

    /// Sends a channel-0 notification (an event, a heartbeat) to the client.
    pub(crate) fn notify(&self, message: Value) {
        let payload = serde_json::to_vec(&message).expect("encode notification");
        self.send(Frame::new(0, kind::DATA, payload));
    }

    pub(crate) fn send(&self, frame: Frame) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            {
                let mut shared = lock(&self.shared);
                if let Some(stream) = shared.stream.as_mut() {
                    let mut bytes = Vec::new();
                    frame.encode_into(&mut bytes).expect("encode frame");
                    let _ = stream.write_all(&bytes);
                    return;
                }
            }
            assert!(std::time::Instant::now() < deadline, "no client connected");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    /// Says in stream `channel` that core sized its terminal, as a RESIZE
    /// frame does on an attach with `resize_notifications` (fork issue 523):
    /// cols then rows, u16 little-endian.
    pub(crate) fn send_resize(&self, channel: u32, cols: u16, rows: u16) {
        let mut payload = cols.to_le_bytes().to_vec();
        payload.extend_from_slice(&rows.to_le_bytes());
        self.send(Frame::new(channel, kind::RESIZE, payload));
    }

    /// Says the same as a SIZE_CONTROL frame does on an attach with
    /// `size_control` (fork issue 525), with herdr leading.
    pub(crate) fn send_size_control(&self, channel: u32, cols: u16, rows: u16) {
        let mut payload = cols.to_le_bytes().to_vec();
        payload.extend_from_slice(&rows.to_le_bytes());
        payload.push(1);
        self.send(Frame::new(channel, kind::SIZE_CONTROL, payload));
    }

    /// The same notice when the viewer that sized the terminal left and none
    /// sizes it now (fork issue 560).
    pub(crate) fn send_vacant_size(&self, channel: u32, cols: u16, rows: u16) {
        let mut payload = cols.to_le_bytes().to_vec();
        payload.extend_from_slice(&rows.to_le_bytes());
        payload.push(0b10);
        self.send(Frame::new(channel, kind::SIZE_CONTROL, payload));
    }

    /// Ends stream `channel` with `reason` (a JSON finished record, or empty
    /// for a stream that only dropped).
    pub(crate) fn close_stream(&self, channel: u32, reason: &[u8]) {
        self.send(Frame::new(channel, kind::CLOSE, reason.to_vec()));
    }

    /// Whether the client closed its connection.
    pub(crate) fn client_hung_up(&self) -> bool {
        lock(&self.shared).client_gone
    }

    /// Closes the connection, as a core restart does.
    pub(crate) fn hang_up(&self) {
        if let Some(stream) = lock(&self.shared).stream.take() {
            let _ = stream.shutdown(std::net::Shutdown::Both);
        }
    }

    pub(crate) fn received(&self) -> Vec<Frame> {
        lock(&self.shared).received.clone()
    }

    /// The frames the client sent on its `connection`th connection (from 1).
    pub(crate) fn received_on(&self, connection: usize) -> Vec<Frame> {
        lock(&self.shared)
            .received_on
            .iter()
            .filter(|(on, _)| *on == connection)
            .map(|(_, frame)| frame.clone())
            .collect()
    }

    /// Everything the client typed (DATA frames) on the latest stream
    /// `address` was attached on, on the `connection`th connection.
    pub(crate) fn typed_on(&self, connection: usize, address: &str) -> Vec<u8> {
        let Some(channel) = self.channel_of(connection, address) else {
            return Vec::new();
        };
        self.received_on(connection)
            .into_iter()
            .filter(|frame| frame.channel == channel && frame.kind == super::frame::kind::DATA)
            .flat_map(|frame| frame.payload)
            .collect()
    }

    /// The channel of the latest stream `address` was attached on, on the
    /// `connection`th connection (from 1).
    pub(crate) fn channel_of(&self, connection: usize, address: &str) -> Option<u32> {
        lock(&self.shared)
            .attached
            .iter()
            .rev()
            .find(|(on, attached, _)| *on == connection && attached == address)
            .map(|(_, _, channel)| *channel)
    }

    /// While `lost` is true, `terminal.get` answers `not_found` for
    /// `address` and its record is kept, as a core that lost track of a
    /// terminal whose program runs on; false finds it again.
    pub(crate) fn lose_track_of(&self, address: &str, lost: bool) {
        let mut shared = lock(&self.shared);
        if lost {
            shared.gone.insert(address.to_string());
        } else {
            shared.gone.remove(address);
        }
    }

    pub(crate) fn requests(&self) -> Vec<Value> {
        lock(&self.shared).requests.clone()
    }

    /// The methods the client called, in order.
    pub(crate) fn methods(&self) -> Vec<String> {
        self.requests()
            .iter()
            .filter_map(|request| request["method"].as_str().map(str::to_string))
            .collect()
    }

    /// Adds a terminal as an earlier server would have left it; `terminal.get`
    /// answers with `record`.
    /// From now on, answers `methods` only `by` after each call, as a core
    /// that answers slowly; other calls are answered meanwhile.
    pub(crate) fn slow_down(&self, methods: Vec<&'static str>, by: std::time::Duration) {
        lock(&self.shared).slow = Some((methods, by));
    }

    /// The fake reads and drops the next bytes the client sends, then never
    /// reads again, the connection left open, as a core that stopped
    /// consuming input while it may still write. `reading_stopped` says
    /// when it has.
    pub(crate) fn stop_reading(&self) {
        lock(&self.shared).reading_paused = true;
    }

    pub(crate) fn reading_stopped(&self) -> bool {
        lock(&self.shared).reading_stopped
    }

    /// The next `terminal.attach` of the record's address finds `record`
    /// there instead, as when another program takes the address between a
    /// client's read and its attach; `terminal.get` shows it from then on.
    pub(crate) fn swap_on_attach(&self, record: Value) {
        let address = record["address"].as_str().unwrap_or("t1").to_string();
        lock(&self.shared).swap_on_attach.insert(address, record);
    }

    /// From now on, answers `methods` only on `release_replies`, as a core
    /// that has not answered yet; other calls are answered meanwhile.
    pub(crate) fn hold_replies(&self, methods: Vec<&'static str>) {
        lock(&self.shared).held = methods;
    }

    /// Sends the answers `hold_replies` held, in order, and holds no more.
    pub(crate) fn release_replies(&self) {
        let mut shared = lock(&self.shared);
        shared.held.clear();
        for (mut out, bytes) in std::mem::take(&mut shared.held_replies) {
            let _ = out.write_all(&bytes);
        }
    }

    pub(crate) fn add_terminal(&self, record: Value) {
        let address = record["address"].as_str().unwrap_or("t1").to_string();
        let mut shared = lock(&self.shared);
        shared.gone.remove(&address);
        shared.terminals.insert(address, record);
    }

    /// Core's record of `address` now, as `terminal.get` would show it.
    pub(crate) fn terminal(&self, address: &str) -> Option<Value> {
        lock(&self.shared).terminals.get(address).cloned()
    }

    /// The most `terminal.run` calls that waited for an answer at once.
    pub(crate) fn most_runs_at_once(&self) -> usize {
        lock(&self.shared).runs_pending_max
    }

    /// Lists `name` in `machine.list` with `state` (`connected`,
    /// `connecting`, `unreachable`, ...).
    /// The record is one herdr's `machine add --core` makes: reached
    /// through `herdr core-link <name>`.
    pub(crate) fn set_machine(&self, name: &str, state: &str) {
        self.set_machine_record(
            name,
            json!({"state": state, "via": true, "target": format!("/bin/herdr core-link {name}")}),
        );
    }

    /// Lists `name` in `machine.list` with `record` as its fields.
    pub(crate) fn set_machine_record(&self, name: &str, mut record: Value) {
        record["name"] = json!(name);
        lock(&self.shared).machines.insert(name.to_string(), record);
    }

    /// Core forgets the terminal, as after its holder was lost and swept.
    pub(crate) fn forget_terminal(&self, address: &str) {
        let mut shared = lock(&self.shared);
        shared.terminals.remove(address);
        shared.gone.insert(address.to_string());
    }
}

impl Drop for FakeCore {
    fn drop(&mut self) {
        lock(&self.shared).cancelled = true;
        self.hang_up();
        // Joins the workers that end (a parked one ends at `cancelled`); one
        // still blocked reading another client's socket is left, not waited
        // for beyond a bound.
        let limit = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let workers = std::mem::take(&mut *lock(&self.workers));
        for worker in workers {
            while !worker.is_finished() && std::time::Instant::now() < limit {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            if worker.is_finished() {
                let _ = worker.join();
            }
        }
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    match mutex.lock() {
        Ok(guard) => guard,
        Err(poisoned) => poisoned.into_inner(),
    }
}

/// Parks the calling worker until the `FakeCore` is dropped.
fn park_until_cancelled(shared: &Arc<Mutex<Shared>>) {
    while !lock(shared).cancelled {
        std::thread::park_timeout(std::time::Duration::from_millis(10));
    }
}

fn serve(stream: UnixStream, config: &FakeConfig, shared: Arc<Mutex<Shared>>) {
    let Ok(read_half) = stream.try_clone() else {
        return;
    };
    let mut reader = BufReader::new(read_half);
    let mut hello = String::new();
    if reader.read_line(&mut hello).is_err() {
        return;
    }
    let id = serde_json::from_str::<Value>(hello.trim())
        .ok()
        .and_then(|message| message.get("id").cloned())
        .unwrap_or(Value::Null);
    let reply = json!({"jsonrpc": "2.0", "id": id, "result": {
        "generation": config.generation,
        "features": config.features,
        "framed": true,
        "core": {"id": "fake", "name": "fake"},
    }});
    let mut writer = match stream.try_clone() {
        Ok(writer) => writer,
        Err(_) => return,
    };
    let line = config.hello_line.clone().unwrap_or_else(|| {
        let mut line = serde_json::to_vec(&reply).unwrap_or_default();
        line.push(b'\n');
        line
    });
    match config.hello_drip {
        Some(pause) => {
            for byte in &line {
                if writer.write_all(std::slice::from_ref(byte)).is_err() {
                    return;
                }
                std::thread::sleep(pause);
            }
        }
        None => {
            if writer.write_all(&line).is_err() {
                return;
            }
        }
    }
    let connection = {
        let mut state = lock(&shared);
        state.stream = Some(stream);
        state.connections += 1;
        state.connections
    };
    if !config.reads_after_hello {
        park_until_cancelled(&shared);
        return;
    }

    let mut decoder = FrameDecoder::default();
    decoder.push(reader.buffer());
    let mut socket = reader.into_inner();
    let mut buf = vec![0u8; 64 * 1024];
    let mut next_channel = 1u32;
    loop {
        while let Ok(Some(frame)) = decoder.next_frame() {
            {
                let mut state = lock(&shared);
                state.received.push(frame.clone());
                state.received_on.push((connection, frame.clone()));
            }
            if frame.channel == 0 && frame.kind == kind::DATA {
                if let Ok(request) = serde_json::from_slice::<Value>(&frame.payload) {
                    lock(&shared).requests.push(request.clone());
                    answer(
                        &request,
                        config,
                        &shared,
                        connection,
                        &mut next_channel,
                        &mut writer,
                    );
                }
            }
        }
        match socket.read(&mut buf) {
            Ok(0) | Err(_) => {
                lock(&shared).client_gone = true;
                return;
            }
            Ok(n) => {
                {
                    let mut state = lock(&shared);
                    if state.reading_paused {
                        state.reading_stopped = true;
                        drop(state);
                        park_until_cancelled(&shared);
                        return;
                    }
                }
                decoder.push(&buf[..n]);
            }
        }
    }
}

/// Answers `request` on `connection`, whose next stream gets
/// `next_channel`.
fn answer(
    request: &Value,
    config: &FakeConfig,
    shared: &Arc<Mutex<Shared>>,
    connection: usize,
    next_channel: &mut u32,
    out: &mut UnixStream,
) {
    let id = request["id"].clone();
    let method = request["method"].as_str().unwrap_or_default();
    let params = &request["params"];
    if config.hang_up_on.contains(&method) {
        let _ = out.shutdown(std::net::Shutdown::Both);
        return;
    }
    if config.stall_on.contains(&method) {
        return;
    }
    let (result, then): (Result<Value, Value>, Option<Frame>) = match method {
        _ if config.failing.contains(&method) => (
            Err(
                json!({"code": -32000, "message": format!("{method} failed"),
                        "data": {"kind": "internal", "hint": ""}}),
            ),
            None,
        ),
        "server.status" => (
            Ok(json!({"version": config.version, "pid": 1, "holders": []})),
            None,
        ),
        // Core's API takes labels as a map (the CLI's `k=v` form is CLI only).
        "terminal.run" if !(params["labels"].is_null() || params["labels"].is_object()) => (
            Err(
                json!({"code": -32602, "message": "invalid type: sequence, expected a map",
                        "data": {"kind": "invalid_params", "hint": ""}}),
            ),
            None,
        ),
        "terminal.run" => {
            // `on` runs it on a machine: core names it `<machine>/t1`.
            let number = if config.distinct_addresses {
                let mut shared = lock(shared);
                shared.runs += 1;
                shared.runs
            } else {
                1
            };
            let address = match params["on"].as_str() {
                Some(machine) => format!("{machine}/t{number}"),
                None => format!("t{number}"),
            };
            let mut record = json!({"address": address, "pid": config.pid, "state": "live",
                                 "labels": params["labels"], "argv": params["argv"]});
            lock(shared).terminals.insert(address, record.clone());
            if config.run_reply_without_pid {
                record["pid"] = Value::Null;
            }
            (Ok(record), None)
        }
        "terminal.attach" if config.attach_answers_finished => {
            let address = params["terminal"].as_str().unwrap_or("t1");
            if let Some(record) = lock(shared).terminals.get_mut(address) {
                record["state"] = json!("finished");
                record["reason"] = json!("exited");
                record["exit_code"] = json!(0);
            }
            (
                Err(
                    json!({"code": -32000, "message": format!("terminal {address} finished"),
                        "data": {"kind": "finished", "hint": ""}}),
                ),
                None,
            )
        }
        "terminal.attach" => {
            let channel = *next_channel;
            *next_channel += 1;
            // As core's own, the answer names the attached terminal's record.
            let address = params["terminal"].as_str().unwrap_or("t1");
            let terminal = {
                let mut shared = lock(shared);
                shared
                    .attached
                    .push((connection, address.to_string(), channel));
                if let Some(swapped) = shared.swap_on_attach.remove(address) {
                    shared.terminals.insert(address.to_string(), swapped);
                }
                shared
                    .terminals
                    .get(address)
                    .cloned()
                    .unwrap_or_else(|| json!({"address": address}))
            };
            // A record's own `paint` is its program's first paint; else the
            // config's.
            let paint = terminal["paint"]
                .as_str()
                .map(|paint| paint.as_bytes().to_vec())
                .unwrap_or_else(|| config.first_paint.clone());
            let paint = (!paint.is_empty()).then(|| Frame::new(channel, kind::DATA, paint));
            let mut answer =
                json!({"channel": channel, "automatic_input": true, "terminal": terminal});
            if config.resize_notifications && params["resize_notifications"] == true {
                answer["resize_notifications"] = json!(true);
            }
            if config.size_control && params["size_control"] == true {
                answer["size_control"] = json!(true);
                answer["resize_notifications"] = json!(false);
            }
            (Ok(answer), paint)
        }
        "events.subscribe" => {
            let channel = *next_channel;
            *next_channel += 1;
            (
                Ok(json!({"channel": channel, "seq": 0, "terminals": []})),
                None,
            )
        }
        "terminal.get" if params["terminal"] == "t404" => (
            Err(json!({"code": -32000, "message": "no terminal t404",
                        "data": {"kind": "not_found", "hint": ""}})),
            None,
        ),
        "terminal.get"
            if lock(shared)
                .gone
                .contains(params["terminal"].as_str().unwrap_or_default()) =>
        {
            (
                Err(json!({"code": -32000, "message": "no such terminal",
                        "data": {"kind": "not_found", "hint": ""}})),
                None,
            )
        }
        "terminal.get" => {
            let address = params["terminal"].as_str().unwrap_or_default();
            let known = lock(shared).terminals.get(address).cloned();
            (
                Ok(known.unwrap_or_else(|| json!({"address": address, "state": "live"}))),
                None,
            )
        }
        "terminal.list" => {
            let want = params["labels"].as_object().cloned().unwrap_or_default();
            let mut terminals: Vec<Value> = lock(shared)
                .terminals
                .values()
                .filter(|record| {
                    want.iter()
                        .all(|(key, value)| &record["labels"][key] == value)
                })
                .cloned()
                .collect();
            terminals.sort_by_key(|record| record["address"].to_string());
            (Ok(json!({"terminals": terminals})), None)
        }
        "machine.exec" if config.exec_error.is_some() => {
            (Err(config.exec_error.clone().unwrap_or_default()), None)
        }
        "machine.exec" if config.exec_handler.is_some() => (
            Ok(config
                .exec_handler
                .as_ref()
                .map_or(Value::Null, |handler| handler(params))),
            None,
        ),
        "machine.exec" => (
            Ok(config.exec_reply.clone().unwrap_or_else(|| {
                json!({"stdout": "", "stderr": "", "truncated": false, "timed_out": false,
                       "ms": 0, "code": 0})
            })),
            None,
        ),
        "doc.get" => (Ok(json!({"value": config.doc_value})), None),
        "machine.list" => {
            let machines: Vec<Value> = lock(shared).machines.values().cloned().collect();
            (Ok(json!({"machines": machines})), None)
        }
        // Merges labels into the terminal's own; an empty value removes one.
        "terminal.label" => {
            let address = params["terminal"].as_str().unwrap_or_default();
            let mut shared = lock(shared);
            match shared.terminals.get_mut(address) {
                Some(record) => {
                    if !record["labels"].is_object() {
                        record["labels"] = json!({});
                    }
                    for (key, value) in params["labels"].as_object().into_iter().flatten() {
                        if value == "" {
                            if let Some(labels) = record["labels"].as_object_mut() {
                                labels.remove(key);
                            }
                        } else {
                            record["labels"][key] = value.clone();
                        }
                    }
                    (Ok(record.clone()), None)
                }
                None => (
                    Err(json!({"code": -32000, "message": "no such terminal",
                                "data": {"kind": "not_found", "hint": ""}})),
                    None,
                ),
            }
        }
        "terminal.kill" => {
            let address = params["terminal"].as_str().unwrap_or_default();
            let state = if config.kill_leaves_live {
                "live"
            } else {
                "finished"
            };
            let mut shared = lock(shared);
            let mut fallback = json!({"address": address});
            let record = shared.terminals.get_mut(address).unwrap_or(&mut fallback);
            record["state"] = json!(state);
            if state == "finished" {
                record["reason"] = json!("killed");
            }
            let close = (state == "finished")
                .then_some(config.kill_closes_stream)
                .flatten()
                .map(|channel| {
                    Frame::new(
                        channel,
                        kind::CLOSE,
                        serde_json::to_vec(&*record).unwrap_or_default(),
                    )
                });
            (Ok(record.clone()), close)
        }
        _ => (Ok(json!({})), None),
    };
    let reply = match result {
        Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
        Err(error) => json!({"jsonrpc": "2.0", "id": id, "error": error}),
    };
    let mut bytes = Vec::new();
    let payload = serde_json::to_vec(&reply).unwrap_or_default();
    let _ = Frame::new(0, kind::DATA, payload).encode_into(&mut bytes);
    if let Some(frame) = then {
        let _ = frame.encode_into(&mut bytes);
    }
    if method == "terminal.run" && config.lose_run_reply {
        let _ = out.shutdown(std::net::Shutdown::Both);
        return;
    }
    {
        let mut state = lock(shared);
        if state.held.contains(&method) {
            if let Ok(out) = out.try_clone() {
                state.held_replies.push((out, bytes));
            }
            return;
        }
    }
    let slow_by = lock(shared)
        .slow
        .as_ref()
        .filter(|(methods, _)| methods.contains(&method))
        .map(|(_, by)| *by);
    if let Some(by) = slow_by {
        let Ok(mut out) = out.try_clone() else {
            return;
        };
        let shared = Arc::clone(shared);
        std::thread::spawn(move || {
            std::thread::sleep(by);
            let _guard = lock(&shared);
            let _ = out.write_all(&bytes);
        });
        return;
    }
    if method == "terminal.run" && !config.run_delay.is_zero() {
        let Ok(mut out) = out.try_clone() else {
            return;
        };
        {
            let mut state = lock(shared);
            state.runs_pending += 1;
            state.runs_pending_max = state.runs_pending_max.max(state.runs_pending);
        }
        let shared = Arc::clone(shared);
        let delay = config.run_delay;
        std::thread::spawn(move || {
            std::thread::sleep(delay);
            let mut state = lock(&shared);
            state.runs_pending -= 1;
            let _ = out.write_all(&bytes);
        });
        return;
    }
    // The requester's own connection: with several clients, the latest one
    // is not necessarily it.
    let _guard = lock(shared);
    let _ = out.write_all(&bytes);
}
