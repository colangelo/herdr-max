//! Follows what other viewers do to this herdr session's core terminals
//! (openspec/changes/rex-viewer-over-herdr-core, D3 and D7). A Rex block
//! running `hc attach` can size a terminal herdr shows and type into it; core
//! says so only through its `size` and `viewer_input` events, so one thread
//! keeps one framed subscription filtered on the `herdr.session` label and
//! hands each of them to the server as `AppEvent::CoreViewer`. It starts with
//! the first core pane of this Mac, never starts a core, and costs one handled
//! event per size change and per draft change of a viewed terminal, nothing
//! per byte.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::time::Duration;

use serde_json::{json, Value};

use super::client::{stream_channel, CoreError, StreamEvent};
use super::frame::{kind, Frame};
use super::labels::Lines;
use crate::events::AppEvent;
use crate::pane::{CoreSize, CoreViewerFact, CoreViewerInput};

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
        .name("herdr-core-viewers".into())
        .spawn(move || run(&events))
    {
        STARTED.store(false, Ordering::Release);
        tracing::warn!(err = %err, "cannot start the herdr-core viewer thread");
    }
}

fn run(events: &tokio::sync::mpsc::Sender<AppEvent>) {
    let mut warned = false;
    loop {
        if let Err(err) = follow(events) {
            if std::mem::replace(&mut warned, true) {
                tracing::debug!(err = %err, "herdr-core viewers: subscription lost");
            } else {
                tracing::warn!(err = %err, "herdr-core viewers: subscription lost");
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
    // What core lists now: a terminal another viewer sized or typed in before
    // herdr subscribed (after a handoff, say) counts from the start.
    for record in reply["terminals"].as_array().into_iter().flatten() {
        for fact in listed_facts(record) {
            if events.blocking_send(AppEvent::CoreViewer(fact)).is_err() {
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
                    if let Some(fact) = parse_fact(&line) {
                        if events.blocking_send(AppEvent::CoreViewer(fact)).is_err() {
                            break;
                        }
                    }
                }
            }
            Ok(StreamEvent::Close(_) | StreamEvent::ConnectionLost)
            | Err(RecvTimeoutError::Disconnected) => break Err(CoreError::Closed),
            Ok(StreamEvent::Wake | StreamEvent::Resize { .. }) | Err(RecvTimeoutError::Timeout) => {
            }
        }
    };
    if channel != 0 {
        client.forget_stream(channel);
        let _ = client.send(&Frame::new(channel, kind::CLOSE, Vec::new()));
    }
    outcome
}

fn size_of(address: &Value, rows: &Value, cols: &Value) -> Option<CoreViewerFact> {
    let dimension = |value: &Value| {
        value
            .as_u64()
            .and_then(|value| u16::try_from(value).ok())
            .filter(|value| *value > 0)
    };
    Some(CoreViewerFact::Size(CoreSize {
        address: address.as_str()?.to_string(),
        rows: dimension(rows)?,
        cols: dimension(cols)?,
    }))
}

fn input_of(
    address: &Value,
    draft: &Value,
    at_ms: &Value,
    draft_len: &Value,
) -> Option<CoreViewerFact> {
    Some(CoreViewerFact::Input(CoreViewerInput {
        address: address.as_str()?.to_string(),
        draft: draft.as_bool()?,
        at_ms: at_ms.as_u64()?,
        draft_len: draft_len.as_u64().and_then(|len| u32::try_from(len).ok()),
    }))
}

/// What a live terminal of core's listing says: its size, and the typing
/// through viewers once someone has typed (both fields absent before, and on
/// a core without `max.viewer_input`).
fn listed_facts(record: &Value) -> Vec<CoreViewerFact> {
    if record["state"] != "live" {
        return Vec::new();
    }
    [
        size_of(&record["address"], &record["rows"], &record["cols"]),
        input_of(
            &record["address"],
            &record["viewer_draft"],
            &record["viewer_input_ms"],
            &record["viewer_draft_len"],
        ),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// One notification line as a viewer fact; `None` for anything else.
pub(super) fn parse_fact(line: &[u8]) -> Option<CoreViewerFact> {
    let message: Value = serde_json::from_slice(line).ok()?;
    let params = &message["params"];
    if message["method"] != "event" {
        return None;
    }
    let data = &params["data"];
    match params["type"].as_str()? {
        "size" => size_of(&params["terminal"], &data["rows"], &data["cols"]),
        "viewer_input" => input_of(
            &params["terminal"],
            &data["draft"],
            &data["at_ms"],
            &data["draft_len"],
        ),
        _ => None,
    }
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
        let size = parse_fact(&event("size", "t4", json!({"cols": 100, "rows": 30})));
        assert_eq!(
            size,
            Some(CoreViewerFact::Size(CoreSize {
                address: "t4".into(),
                rows: 30,
                cols: 100
            }))
        );
        assert_eq!(
            parse_fact(&event("title", "t4", json!({"cols": 100, "rows": 30}))),
            None
        );
        assert_eq!(
            parse_fact(&event("size", "t4", json!({"cols": 0, "rows": 30}))),
            None
        );
        assert_eq!(
            parse_fact(&event("size", "t4", json!({"cols": 70000, "rows": 30}))),
            None
        );
        assert_eq!(parse_fact(b"not json"), None);
    }

    #[test]
    fn a_viewer_input_event_carries_the_draft_and_when() {
        let input = parse_fact(&event(
            "viewer_input",
            "t4",
            json!({"draft": true, "at_ms": 1_700_000_000_123u64}),
        ));
        assert_eq!(
            input,
            Some(CoreViewerFact::Input(CoreViewerInput {
                address: "t4".into(),
                draft: true,
                at_ms: 1_700_000_000_123,
                draft_len: None
            }))
        );
        // The length is optional (a core that does not say leaves it out).
        let sized = parse_fact(&event(
            "viewer_input",
            "t4",
            json!({"draft": true, "at_ms": 5, "draft_len": 2}),
        ));
        assert!(matches!(
            sized,
            Some(CoreViewerFact::Input(CoreViewerInput {
                draft_len: Some(2),
                ..
            }))
        ));
        // Both fields or nothing: a half record is no fact.
        assert_eq!(
            parse_fact(&event("viewer_input", "t4", json!({"draft": true}))),
            None
        );
    }

    #[test]
    fn only_a_live_listed_terminal_has_facts_and_typing_only_once_someone_typed() {
        let live = json!({"address": "t1", "state": "live", "cols": 90, "rows": 25});
        assert_eq!(listed_facts(&live).len(), 1, "a size, no typing yet");
        let typed = json!({"address": "t1", "state": "live", "cols": 90, "rows": 25,
            "viewer_draft": false, "viewer_input_ms": 1_700_000_000_000u64});
        assert_eq!(
            listed_facts(&typed)[1],
            CoreViewerFact::Input(CoreViewerInput {
                address: "t1".into(),
                draft: false,
                at_ms: 1_700_000_000_000,
                draft_len: None
            })
        );
        let ended = json!({"address": "t1", "state": "finished", "cols": 90, "rows": 25});
        assert!(listed_facts(&ended).is_empty());
    }
}
