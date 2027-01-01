//! Notes in the tab bar (fork issues 724, 725): what a script says with
//! `notification.show` and what an update changed. A note is drawn on a fill
//! in the colour of its level, and one that is kept stays until it is read.
use super::coin_bar::{ink_on, LEFT, RIGHT};
use super::color_top_bar::BELL_ICON;
use super::*;
use crate::api::schema::{Method, NotificationMarkSeenParams, PaneTarget};
use crate::protocol::ClientNote;
use ratatui::style::Color;
use ratatui::text::Span;

const UPDATE_ICON: &str = "\u{f06b0}"; // nf-md-update

fn level_colour(level: &str, palette: &Palette) -> Color {
    match level {
        "success" => palette.green,
        "warning" => palette.yellow,
        "error" => palette.red,
        _ => palette.accent,
    }
}

/// The note `event` is about, in the facts of the machine that sent it.
fn note_of<'a>(
    event: &SemanticNotification,
    snapshot: Option<&'a ClientShellSnapshot>,
) -> Option<&'a ClientNote> {
    let log = snapshot?.resource_facts.as_ref()?.notifications.as_ref()?;
    [&log.latest_note, &log.kept_note]
        .into_iter()
        .flatten()
        .find(|note| note.title == event.title)
}

/// The fill of a notification: the colour of its kind, or of a note's level.
pub(super) fn fill(
    event: &SemanticNotification,
    snapshot: Option<&ClientShellSnapshot>,
    palette: &Palette,
) -> Color {
    match event.kind {
        SemanticNotificationKind::NeedsAttention => palette.red,
        SemanticNotificationKind::Finished => palette.blue,
        SemanticNotificationKind::UpdateInstalled | SemanticNotificationKind::Custom => {
            level_colour(
                note_of(event, snapshot).map_or("", |note| &note.level),
                palette,
            )
        }
    }
}

/// A note as a pill of at most `width` cells on `bar`. `nerd` draws the icon
/// and the round ends, which need a Nerd Font.
pub(super) fn pill(
    event: &SemanticNotification,
    snapshot: Option<&ClientShellSnapshot>,
    palette: &Palette,
    bar: Color,
    nerd: bool,
    width: usize,
) -> Vec<Span<'static>> {
    let fill = fill(event, snapshot, palette);
    let text = Style::default().fg(ink_on(fill)).bg(fill);
    let bold = text.add_modifier(Modifier::BOLD);
    let end = Style::default().fg(fill).bg(bar);
    let icon = if note_of(event, snapshot).is_some_and(|note| note.update) {
        UPDATE_ICON
    } else {
        BELL_ICON
    };
    let (open, close, lead) = if nerd {
        (
            Span::styled(LEFT, end),
            Span::styled(RIGHT, end),
            format!("{icon}  "),
        )
    } else {
        (
            Span::styled(" ", text),
            Span::styled(" ", text),
            String::new(),
        )
    };
    let taken = 2 + usize::from(render::display_width(&lead));
    let title = event.title.lines().next().unwrap_or_default().to_owned();
    let body = event
        .body
        .as_deref()
        .and_then(|body| body.lines().find(|line| !line.trim().is_empty()))
        .map(|line| (format!(" · {}", line.trim()), text));
    let mut spans = vec![open, Span::styled(lead, bold)];
    spans.extend(color_top_bar::cut(
        [(title, bold)].into_iter().chain(body).collect(),
        width.saturating_sub(taken),
    ));
    spans.push(close);
    spans
}

impl ClientShellState {
    fn note_facts(&self) -> Option<&crate::protocol::ClientNotificationSummary> {
        self.snapshot
            .as_deref()?
            .resource_facts
            .as_ref()?
            .notifications
            .as_ref()
    }

    /// The note that is on screen for its few seconds: its entry in the log of
    /// the machine in front, which is the one the notification center lists.
    pub(super) fn visible_note(&self) -> Option<u64> {
        let shown = self.visible_notification.as_ref()?;
        if shown.event.kind != SemanticNotificationKind::Custom
            || shown.endpoint_id != self.active_endpoint_id
        {
            return None;
        }
        note_of(&shown.event, self.snapshot.as_deref()).map(|note| note.id)
    }

    /// The note the tab bar keeps until it is read, as a notification without
    /// an end. The note of an update is shown for this window's own server
    /// alone: the same news from every machine would be noise.
    pub(super) fn kept_note(&self) -> Option<(u64, ClientVisibleNotification)> {
        let note = self.note_facts()?.kept_note.as_ref()?;
        if note.update && self.active_endpoint_id != ClientEndpointId::Local {
            return None;
        }
        Some((
            note.id,
            ClientVisibleNotification {
                endpoint_id: self.active_endpoint_id.clone(),
                event: SemanticNotification {
                    kind: SemanticNotificationKind::Custom,
                    title: note.title.clone(),
                    body: (!note.body.is_empty()).then(|| note.body.clone()),
                    sound: None,
                    agent: None,
                    workspace_id: None,
                    tab_id: None,
                    pane_id: None,
                    position: None,
                },
                deadline: None,
            },
        ))
    }

    /// A click on a note in the tab bar marks it read and goes to its pane. One
    /// about no pane opens in the notification center, which shows its whole
    /// text.
    pub(super) fn open_note_at(
        &mut self,
        point: (u16, u16),
        outcome: &mut ClientShellInput,
    ) -> bool {
        let Some(id) = self.hits.note else {
            return false;
        };
        if self.overlay.is_some() || !super::contains(self.hits.notification_chip, point) {
            return false;
        }
        let pane_id = self
            .note_facts()
            .into_iter()
            .flat_map(|log| [&log.kept_note, &log.latest_note])
            .flatten()
            .find(|note| note.id == id)
            .and_then(|note| note.pane_id.clone());
        if self.visible_note() == Some(id) {
            self.dismiss_visible_notification();
        }
        if pane_id.is_none() {
            self.open_notification_center_at(id, outcome);
        }
        self.push_endpoint_method_with_kind(
            Method::NotificationMarkSeen(NotificationMarkSeenParams { id: Some(id) }),
            PendingEndpointKind::NotificationMutation,
            outcome,
        );
        if let Some(pane_id) = pane_id {
            self.push_endpoint_method(Method::PaneFocus(PaneTarget { pane_id }), outcome);
        }
        outcome.repaint = true;
        true
    }
}
