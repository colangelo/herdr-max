//! Looks for a picture in this computer's clipboard beside the window's loop.
//!
//! An image paste key for a pane on another machine needs the clipboard, and
//! asking for it takes a program of its own: 0.15 to 0.25 s on macOS, longer
//! on a busy computer. The loop goes on drawing meanwhile. The key itself and
//! all input after it wait here and go on in the order they came, once the
//! clipboard has answered.

use std::collections::VecDeque;
use std::io;
use std::time::Duration;

use super::events::ClientLoopEvent;
use crate::platform::ClipboardImage;

/// What the clipboard holds: a picture, none, or why it could not be read.
pub(super) type ClipboardAnswer = io::Result<Option<ClipboardImage>>;

/// A clipboard that says nothing for this long has no answer: the input that
/// waits must go on. Long, because the picture is lost then, and a computer
/// under heavy load needs seconds to start a program.
const LONGEST_READ: Duration = Duration::from_secs(10);

#[derive(Default)]
pub(super) struct PasteHold {
    /// A read is under way: input waits.
    reading: bool,
    /// The input that waits, the paste key first.
    waiting: VecDeque<ClientLoopEvent>,
    /// For the paste key, which is next once this is here.
    answer: Option<ClipboardAnswer>,
}

impl PasteHold {
    /// Holds `key` and asks the clipboard with `read` on a thread; the answer
    /// comes to the loop as [`ClientLoopEvent::ClipboardImageRead`].
    pub(super) fn start(
        &mut self,
        key: ClientLoopEvent,
        events: tokio::sync::mpsc::Sender<ClientLoopEvent>,
        read: fn() -> ClipboardAnswer,
    ) {
        // In front of what waits already: that was typed after this key.
        self.waiting.push_front(key);
        self.reading = true;
        let started = crate::thread_spawn::spawn_named("herdr-clipboard-read", move || {
            let answer = read_within(LONGEST_READ, read);
            let _ = events.blocking_send(ClientLoopEvent::ClipboardImageRead(answer));
        });
        if let Err(err) = started {
            self.finish(Err(err));
        }
    }

    pub(super) fn finish(&mut self, answer: ClipboardAnswer) {
        self.reading = false;
        self.answer = Some(answer);
    }

    /// Takes `event` when it is input that has to wait.
    pub(super) fn hold(&mut self, event: ClientLoopEvent) -> Option<ClientLoopEvent> {
        if self.reading && event.is_typed_input() {
            self.waiting.push_back(event);
            return None;
        }
        Some(event)
    }

    /// The next input whose wait is over, and for the paste key the
    /// clipboard's answer.
    pub(super) fn next(&mut self) -> Option<(ClientLoopEvent, Option<ClipboardAnswer>)> {
        if self.reading {
            return None;
        }
        let event = self.waiting.pop_front()?;
        Some((event, self.answer.take()))
    }
}

/// `read`, or an error once `limit` is over. The read itself cannot be
/// stopped; its answer then reaches nobody.
fn read_within(limit: Duration, read: fn() -> ClipboardAnswer) -> ClipboardAnswer {
    let (answer, answers) = std::sync::mpsc::channel();
    crate::thread_spawn::spawn_named("herdr-clipboard-image", move || {
        let _ = answer.send(read());
    })?;
    answers.recv_timeout(limit).unwrap_or_else(|_| {
        Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "the clipboard did not answer",
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[cfg(unix)]
    fn typed(text: &str) -> ClientLoopEvent {
        ClientLoopEvent::StdinInput {
            data: text.as_bytes().to_vec(),
            alt_from_held_escape: false,
        }
    }

    #[cfg(windows)]
    fn typed(text: &str) -> ClientLoopEvent {
        ClientLoopEvent::StdinEvents(vec![crate::protocol::ClientInputEvent::Paste {
            text: text.into(),
        }])
    }

    fn text(event: ClientLoopEvent) -> String {
        match event {
            #[cfg(unix)]
            ClientLoopEvent::StdinInput { data, .. } => String::from_utf8(data).unwrap(),
            #[cfg(windows)]
            ClientLoopEvent::StdinEvents(events) => match &events[..] {
                [crate::protocol::ClientInputEvent::Paste { text }] => text.clone(),
                other => panic!("{other:?}"),
            },
            _ => panic!("no input"),
        }
    }

    fn picture() -> ClipboardAnswer {
        std::thread::sleep(Duration::from_millis(100));
        Ok(Some(ClipboardImage {
            bytes: b"png".to_vec(),
            extension: "png",
        }))
    }

    /// Plays the loop: whatever comes waits or passes, until the answer is there.
    fn until_answered(
        hold: &mut PasteHold,
        events: &mut tokio::sync::mpsc::Receiver<ClientLoopEvent>,
    ) {
        match events.blocking_recv().expect("an answer") {
            ClientLoopEvent::ClipboardImageRead(answer) => hold.finish(answer),
            _ => panic!("another event"),
        }
    }

    // #670: the loop is free while the clipboard is read, and what is typed
    // meanwhile keeps its place after the paste.
    #[test]
    fn input_typed_during_a_read_goes_on_after_the_paste_in_order() {
        let (events, mut inbox) = tokio::sync::mpsc::channel(4);
        let mut hold = PasteHold::default();
        assert!(hold.next().is_none());
        assert!(hold.hold(typed("before")).is_some(), "nothing is read yet");

        let started = Instant::now();
        hold.start(typed("paste"), events, picture);
        assert!(hold.hold(typed("a")).is_none());
        assert!(hold.hold(typed("b")).is_none());
        assert!(
            hold.hold(ClientLoopEvent::Timer).is_some(),
            "only input waits"
        );
        assert!(hold.next().is_none(), "no answer yet");
        assert!(started.elapsed() < Duration::from_millis(100));

        until_answered(&mut hold, &mut inbox);
        let (key, answer) = hold.next().expect("the key");
        assert_eq!(text(key), "paste");
        let image = answer.expect("its answer").unwrap().expect("a picture");
        assert_eq!(image.bytes, b"png");
        let (a, answer) = hold.next().expect("a");
        assert_eq!((text(a).as_str(), answer.is_none()), ("a", true));
        assert_eq!(text(hold.next().expect("b").0), "b");
        assert!(hold.next().is_none());
        assert!(hold.hold(typed("after")).is_some());
    }

    // Two pastes in a row: the second is read after the first has gone on,
    // and what followed it still follows it.
    #[test]
    fn a_second_paste_that_waited_reads_again_and_keeps_its_place() {
        let (events, mut inbox) = tokio::sync::mpsc::channel(4);
        let mut hold = PasteHold::default();
        hold.start(typed("first"), events.clone(), picture);
        assert!(hold.hold(typed("second")).is_none());
        assert!(hold.hold(typed("x")).is_none());
        until_answered(&mut hold, &mut inbox);
        assert_eq!(text(hold.next().expect("first").0), "first");
        let (second, answer) = hold.next().expect("second");
        assert!(answer.is_none(), "the first answer was for the first key");

        hold.start(second, events, picture);
        assert!(hold.next().is_none(), "x waits again");
        until_answered(&mut hold, &mut inbox);
        let (second, answer) = hold.next().expect("second");
        assert_eq!((text(second).as_str(), answer.is_some()), ("second", true));
        assert_eq!(text(hold.next().expect("x").0), "x");
    }

    #[test]
    fn a_clipboard_that_never_answers_lets_the_input_go_on() {
        let started = Instant::now();
        let answer = read_within(Duration::from_millis(50), || {
            std::thread::sleep(Duration::from_secs(30));
            Ok(None)
        });
        assert_eq!(answer.unwrap_err().kind(), io::ErrorKind::TimedOut);
        assert!(started.elapsed() < Duration::from_secs(20));
    }

    #[test]
    fn with_no_thread_to_read_it_the_input_goes_on_at_once() {
        let (events, _inbox) = tokio::sync::mpsc::channel(4);
        let mut hold = PasteHold::default();
        crate::thread_spawn::test_hook::fail_next_spawns(1);
        hold.start(typed("paste"), events, picture);
        let (key, answer) = hold.next().expect("the key");
        assert_eq!(text(key), "paste");
        assert!(answer.expect("an answer").is_err());
    }
}
