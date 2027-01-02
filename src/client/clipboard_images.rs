use std::io;
use std::path::{Path, PathBuf};

use tracing::{info, warn};

#[cfg(windows)]
use crate::protocol::ClientInputEvent;
use crate::protocol::MAX_CLIPBOARD_IMAGE_PAYLOAD;
use crate::protocol::{ClientClipboardImageTarget, ClientMessage};

use super::{write_to_server, ClientError};

/// What a piece of input is for a pane on another machine.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum ImagePaste {
    /// No picture: the input goes on as it came.
    NotAnImage,
    /// This picture goes to the machine, which pastes the path of its own copy.
    Send {
        image: crate::platform::ClipboardImage,
        source: &'static str,
    },
    /// A picture that cannot go there, and why. Nothing is pasted: neither the program there
    /// nor its machine could use the key or the path of this computer.
    Refused(String),
}

/// Decides what an image paste key, an empty paste (`from_clipboard`) or the pasted path of an
/// image file (`file`) becomes. `machine_takes_input` is false while the link is away.
pub(super) fn image_paste(
    from_clipboard: bool,
    file: Option<(PathBuf, &'static str)>,
    machine_takes_input: bool,
    read_clipboard: impl FnOnce() -> io::Result<Option<crate::platform::ClipboardImage>>,
) -> ImagePaste {
    let (read, source) = if from_clipboard {
        (read_clipboard(), "clipboard paste")
    } else if let Some((path, extension)) = file {
        (read_image_file(&path, extension), "file drop")
    } else {
        return ImagePaste::NotAnImage;
    };
    let image = match read {
        Ok(Some(image)) if image.bytes.len() <= MAX_CLIPBOARD_IMAGE_PAYLOAD => image,
        Ok(Some(_)) => return ImagePaste::Refused(refusal(&io::ErrorKind::FileTooLarge.into())),
        Ok(None) => {
            info!(source, "image paste received, but there is no local image");
            return ImagePaste::NotAnImage;
        }
        Err(error) => return ImagePaste::Refused(refusal(&error)),
    };
    if !machine_takes_input {
        return ImagePaste::Refused(
            "The picture was not sent: the machine takes no input now. Paste it again when it does."
                .into(),
        );
    }
    ImagePaste::Send { image, source }
}

fn refusal(error: &io::Error) -> String {
    if error.kind() == io::ErrorKind::FileTooLarge {
        return format!(
            "The picture was not sent: it is larger than {} MB.",
            MAX_CLIPBOARD_IMAGE_PAYLOAD / (1024 * 1024)
        );
    }
    format!("The picture was not sent: it could not be read ({error}).")
}

/// Sends the picture, or says why it was not sent. Returns whether `paste` was one: such input
/// is done with and does not reach the pane as a key or as text.
pub(super) fn finish_image_paste(
    state: &mut super::ClientState,
    endpoints: &mut super::endpoint::EndpointRegistry,
    target: ClientClipboardImageTarget,
    paste: ImagePaste,
) -> Result<bool, ClientError> {
    match paste {
        ImagePaste::NotAnImage => Ok(false),
        ImagePaste::Send { image, source } => {
            info!(
                bytes = image.bytes.len(),
                extension = image.extension,
                source,
                "bridging local image to remote server"
            );
            write_to_server(
                endpoints,
                &ClientMessage::ClipboardImage {
                    target,
                    extension: image.extension.to_owned(),
                    data: image.bytes,
                },
            )
            .map_err(ClientError::ConnectionLost)?;
            Ok(true)
        }
        ImagePaste::Refused(reason) => {
            let endpoint_id = endpoints.active_id().clone();
            present_image_failure(state, &endpoint_id, reason);
            Ok(true)
        }
    }
}

/// Says that a picture did not reach `endpoint_id`'s machine.
pub(super) fn present_image_failure(
    state: &mut super::ClientState,
    endpoint_id: &super::endpoint::ClientEndpointId,
    reason: String,
) {
    warn!(endpoint = %endpoint_id.storage_key(), %reason, "image paste failed");
    let Some(shell) = state.shell.as_mut() else {
        super::handle_notify(
            crate::protocol::NotifyKind::Toast,
            "Picture not pasted",
            Some(&reason),
            &state.sound_config,
        );
        return;
    };
    shell.receive_machine_error(endpoint_id, "Picture not pasted", reason);
    if let Some(frame) = shell.compose(state.reported_size.0, state.reported_size.1) {
        state.present_frozen_chrome(frame);
    }
}

pub(super) fn client_remote_image_paste_key(
    config: &crate::config::Config,
) -> Option<(crossterm::event::KeyCode, crossterm::event::KeyModifiers)> {
    match config.remote_image_paste_key() {
        Ok(key) => key,
        Err(diagnostic) => {
            warn!(diagnostic = %diagnostic, "local remote image paste key config diagnostic");
            None
        }
    }
}

/// Whether a picture pasted at `endpoint_id` has to travel: its programs run on another machine,
/// which cannot read this computer's clipboard or files.
pub(super) fn images_go_to_another_machine(
    remote_client_process: bool,
    endpoint_id: &super::endpoint::ClientEndpointId,
) -> bool {
    remote_client_process || !endpoint_id.is_local()
}

/// Whether `event` is an image paste key for a pane that cannot read this
/// computer's clipboard.
pub(super) fn needs_this_clipboard(
    event: &super::ClientLoopEvent,
    state: &super::ClientState,
    remote_client_process: bool,
    endpoints: &super::endpoint::EndpointRegistry,
) -> bool {
    if !images_go_to_another_machine(remote_client_process, endpoints.active_id()) {
        return false;
    }
    let is_paste_key = match event {
        #[cfg(unix)]
        super::ClientLoopEvent::StdinInput { data, .. } => {
            should_bridge_clipboard_image_paste(data, true, state.remote_image_paste_key)
        }
        #[cfg(windows)]
        super::ClientLoopEvent::StdinEvents(events) => {
            should_bridge_clipboard_image_events(events, true, state.remote_image_paste_key)
        }
        _ => false,
    };
    is_paste_key
        && state
            .shell
            .as_ref()
            .is_none_or(|shell| shell.clipboard_image_target().is_some())
}

#[cfg(unix)]
pub(super) fn should_bridge_clipboard_image_paste(
    data: &[u8],
    is_remote_client: bool,
    remote_image_paste_key: Option<(crossterm::event::KeyCode, crossterm::event::KeyModifiers)>,
) -> bool {
    if !is_remote_client {
        return false;
    }
    if data == b"\x1b[200~\x1b[201~" {
        return true;
    }

    let Some(remote_image_paste_key) = remote_image_paste_key else {
        return false;
    };

    let events = crate::raw_input::parse_framed_input(data);
    matches!(
        events.as_slice(),
        [crate::raw_input::RawInputEvent::Key(key)]
            if key.kind == crossterm::event::KeyEventKind::Press
                && crate::config::terminal_key_matches_combo(key, remote_image_paste_key)
    )
}

#[cfg(windows)]
pub(super) fn should_bridge_clipboard_image_events(
    events: &[ClientInputEvent],
    is_remote_client: bool,
    remote_image_paste_key: Option<(crossterm::event::KeyCode, crossterm::event::KeyModifiers)>,
) -> bool {
    if !is_remote_client {
        return false;
    }
    if matches!(events, [ClientInputEvent::Paste { text }] if text.is_empty()) {
        return true;
    }

    let Some(remote_image_paste_key) = remote_image_paste_key else {
        return false;
    };
    matches!(
        events,
        [event]
            if matches!(
                event.to_raw_input_event(),
                crate::raw_input::RawInputEvent::Key(key)
                    if key.kind == crossterm::event::KeyEventKind::Press
                        && crate::config::terminal_key_matches_combo(
                            &key,
                            remote_image_paste_key,
                        )
            )
    )
}

#[cfg(windows)]
pub(super) fn image_path_from_client_events(
    events: &[ClientInputEvent],
    is_remote_client: bool,
) -> Option<(PathBuf, &'static str)> {
    let [ClientInputEvent::Paste { text }] = events else {
        return None;
    };
    let text = normalized_terminal_drop_text(text)?;
    image_path_from_drop_text(strip_matching_path_quotes(text), is_remote_client)
}

/// `Ok(None)` when no such file is here: the text is no path of this computer, and goes on.
fn read_image_file(
    path: &Path,
    extension: &'static str,
) -> io::Result<Option<crate::platform::ClipboardImage>> {
    match std::fs::metadata(path) {
        Ok(metadata) if metadata.is_file() => {}
        _ => return Ok(None),
    }
    let file = std::fs::File::open(path)?;
    match crate::platform::read_limited_reader(file, MAX_CLIPBOARD_IMAGE_PAYLOAD)? {
        crate::platform::LimitedRead::Complete(bytes) => {
            Ok(Some(crate::platform::ClipboardImage { bytes, extension }))
        }
        crate::platform::LimitedRead::Empty => Err(io::Error::other("the file is empty")),
        crate::platform::LimitedRead::Oversized => Err(io::ErrorKind::FileTooLarge.into()),
    }
}

#[cfg(unix)]
pub(super) fn image_path_from_terminal_drop(
    data: &[u8],
    is_remote_client: bool,
) -> Option<(PathBuf, &'static str)> {
    let bytes = bracketed_paste_payload(data).unwrap_or(data);
    let text = std::str::from_utf8(bytes).ok()?;
    let text = normalized_terminal_drop_text(text)?;
    let text = unescape_terminal_drop_path(strip_matching_path_quotes(text));
    image_path_from_drop_text(&text, is_remote_client)
}

fn normalized_terminal_drop_text(text: &str) -> Option<&str> {
    let text = text.trim_end_matches(['\r', '\n']);
    (!text.is_empty() && !text.contains(['\r', '\n'])).then_some(text)
}

fn image_path_from_drop_text(
    text: &str,
    is_remote_client: bool,
) -> Option<(PathBuf, &'static str)> {
    if !is_remote_client {
        return None;
    }
    let path = PathBuf::from(text);
    if !path.is_absolute() {
        return None;
    }
    let extension = recognized_image_extension(path.extension()?.to_str()?)?;
    Some((path, extension))
}

#[cfg(unix)]
fn bracketed_paste_payload(data: &[u8]) -> Option<&[u8]> {
    const START: &[u8] = b"\x1b[200~";
    const END: &[u8] = b"\x1b[201~";
    data.strip_prefix(START)?.strip_suffix(END)
}

fn strip_matching_path_quotes(text: &str) -> &str {
    if text.len() < 2 {
        return text;
    }

    let bytes = text.as_bytes();
    match (bytes.first(), bytes.last()) {
        (Some(b'\''), Some(b'\'')) | (Some(b'"'), Some(b'"')) => &text[1..text.len() - 1],
        _ => text,
    }
}

#[cfg(unix)]
fn unescape_terminal_drop_path(text: &str) -> String {
    let mut unescaped = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            if let Some(escaped) = chars.next() {
                unescaped.push(escaped);
            } else {
                unescaped.push(ch);
            }
        } else {
            unescaped.push(ch);
        }
    }
    unescaped
}

fn recognized_image_extension(extension: &str) -> Option<&'static str> {
    if extension.eq_ignore_ascii_case("png") {
        Some("png")
    } else if extension.eq_ignore_ascii_case("jpg") || extension.eq_ignore_ascii_case("jpeg") {
        Some("jpg")
    } else if extension.eq_ignore_ascii_case("gif") {
        Some("gif")
    } else if extension.eq_ignore_ascii_case("webp") {
        Some("webp")
    } else if extension.eq_ignore_ascii_case("bmp") {
        Some("bmp")
    } else {
        None
    }
}
