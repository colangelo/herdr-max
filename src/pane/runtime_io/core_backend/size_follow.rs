//! Follows the size of this herdr session's core terminals (openspec/changes/
//! rex-viewer-over-herdr-core, D3). Another viewer (a Rex block running
//! `hc attach`) can be the active sizer of a terminal herdr shows; core says so
//! only through its `size` events, so one thread keeps one framed subscription
//! filtered on the `herdr.session` label and hands each size to the server as
//! `AppEvent::CoreSize`. It starts with the first core pane of this Mac, never
//! starts a core, and costs one handled event per size change of a viewed
//! terminal, nothing per byte.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::time::Duration;

use serde_json::{json, Value};

use super::client::{stream_channel, CoreError, StreamEvent};
use super::frame::{kind, Frame};
use super::labels::Lines;
use crate::events::AppEvent;

const CALL_TIMEOUT: Duration = Duration::from_secs(5);
/// How long a lost subscription waits before it subscribes again.
const RETRY: Duration = Duration::from_secs(2);
const POLL: Duration = Duration::from_millis(250);

static STARTED: AtomicBool = AtomicBool::new(false);

/// Starts the thread once, when the server's event channel is known. Unit
/// tests start none: their fake cores number the channels they count, and the
/// thread would outlive the test that started it.
pub(super) fn ensure_started() {
    if cfg!(test) {
        return;
    }
    let Some(events) = super::lock(&super::EVENTS).clone() else {
        return;
    };
    if STARTED.swap(true, Ordering::AcqRel) {
        return;
    }
    if let Err(err) = std::thread::Builder::new()
        .name("herdr-core-sizes".into())
        .spawn(move || run(&events))
    {
        STARTED.store(false, Ordering::Release);
        tracing::warn!(err = %err, "cannot start the herdr-core size thread");
    }
}

fn run(events: &tokio::sync::mpsc::Sender<AppEvent>) {
    let mut warned = false;
    loop {
        if let Err(err) = follow(events) {
            if std::mem::replace(&mut warned, true) {
                tracing::debug!(err = %err, "herdr-core sizes: subscription lost");
            } else {
                tracing::warn!(err = %err, "herdr-core sizes: subscription lost");
            }
        }
        if events.is_closed() {
            return;
        }
        std::thread::sleep(RETRY);
    }
}

/// One subscription, until it is lost.
fn follow(events: &tokio::sync::mpsc::Sender<AppEvent>) -> Result<(), CoreError> {
    let client = super::existing_core_connector()()?;
    let (sink, stream) = stream_channel();
    let reply = client.subscribe(
        json!({"labels": {"herdr.session": super::herdr_session_label()}}),
        sink,
        CALL_TIMEOUT,
    )?;
    let channel = reply["channel"].as_u64().unwrap_or(0) as u32;
    // Sizes core lists now: a terminal another viewer sized before herdr
    // subscribed (after a handoff, say) is followed from the start.
    for record in reply["terminals"].as_array().into_iter().flatten() {
        if let Some(size) = listed_size(record) {
            if events.blocking_send(AppEvent::CoreSize(size)).is_err() {
                return Ok(());
            }
        }
    }
    let mut lines = Lines::default();
    let outcome = loop {
        if events.is_closed() {
            break Ok(());
        }
        match stream.recv_timeout(POLL) {
            Ok(StreamEvent::Data(bytes)) => {
                let _ = client.send(&Frame::credit(channel, bytes.len() as u32));
                for line in lines.push(&bytes) {
                    if let Some(size) = parse_size(&line) {
                        if events.blocking_send(AppEvent::CoreSize(size)).is_err() {
                            break;
                        }
                    }
                }
            }
            Ok(StreamEvent::Close(_) | StreamEvent::ConnectionLost)
            | Err(RecvTimeoutError::Disconnected) => break Err(CoreError::Closed),
            Ok(StreamEvent::Wake) | Err(RecvTimeoutError::Timeout) => {}
        }
    };
    if channel != 0 {
        client.forget_stream(channel);
        let _ = client.send(&Frame::new(channel, kind::CLOSE, Vec::new()));
    }
    outcome
}

fn size_of(address: &Value, rows: &Value, cols: &Value) -> Option<crate::pane::CoreSize> {
    let dimension = |value: &Value| {
        value
            .as_u64()
            .and_then(|value| u16::try_from(value).ok())
            .filter(|value| *value > 0)
    };
    Some(crate::pane::CoreSize {
        address: address.as_str()?.to_string(),
        rows: dimension(rows)?,
        cols: dimension(cols)?,
    })
}

/// A live terminal of core's listing with its size.
fn listed_size(record: &Value) -> Option<crate::pane::CoreSize> {
    if record["state"] != "live" {
        return None;
    }
    size_of(&record["address"], &record["rows"], &record["cols"])
}

/// One notification line as a size; `None` for anything else.
pub(super) fn parse_size(line: &[u8]) -> Option<crate::pane::CoreSize> {
    let message: Value = serde_json::from_slice(line).ok()?;
    let params = &message["params"];
    if message["method"] != "event" || params["type"] != "size" {
        return None;
    }
    size_of(
        &params["terminal"],
        &params["data"]["rows"],
        &params["data"]["cols"],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(kind: &str, terminal: &str, data: Value) -> Vec<u8> {
        serde_json::to_vec(&json!({"jsonrpc": "2.0", "method": "event",
            "params": {"type": kind, "terminal": terminal, "data": data}}))
        .expect("json")
    }

    #[test]
    fn a_size_event_is_a_size_and_nothing_else_is() {
        let size = parse_size(&event("size", "t4", json!({"cols": 100, "rows": 30})));
        assert_eq!(
            size,
            Some(crate::pane::CoreSize {
                address: "t4".into(),
                rows: 30,
                cols: 100
            })
        );
        assert_eq!(
            parse_size(&event("title", "t4", json!({"cols": 100, "rows": 30}))),
            None
        );
        assert_eq!(
            parse_size(&event("size", "t4", json!({"cols": 0, "rows": 30}))),
            None
        );
        assert_eq!(
            parse_size(&event("size", "t4", json!({"cols": 70000, "rows": 30}))),
            None
        );
        assert_eq!(parse_size(b"not json"), None);
    }

    #[test]
    fn only_a_live_listed_terminal_has_a_size() {
        let live = json!({"address": "t1", "state": "live", "cols": 90, "rows": 25});
        assert!(listed_size(&live).is_some());
        let ended = json!({"address": "t1", "state": "finished", "cols": 90, "rows": 25});
        assert_eq!(listed_size(&ended), None);
    }
}
