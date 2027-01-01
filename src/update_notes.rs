//! The note an update leaves (fork issue 724): what changed for the person who
//! uses this server since the version whose note they read last.
//!
//! The texts are `update_notes.md`, built into the program. Which version was
//! read last is one small file per session, so a note that nobody read is
//! still there after a restart, and the next update's note covers it too.

use crate::app::state::{Note, ToastKind, ToastNotification};
use crate::update::Version;
use std::path::{Path, PathBuf};

const TEXTS: &str = include_str!("update_notes.md");
const READ_FILE: &str = "update-note-read";
/// Older versions a note names after the newest one.
const MAX_OLDER: usize = 5;

/// How this server came to run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Start {
    Fresh,
    /// It took over the panes of the server before it.
    Handoff,
}

#[derive(Debug, PartialEq, Eq)]
struct Section<'a> {
    version: Version,
    headline: &'a str,
    /// The lines after it, as one paragraph each.
    rest: String,
}

/// The sections that have a version; `## next` has none yet.
fn sections(texts: &str) -> Vec<Section<'_>> {
    texts
        .split("\n## ")
        .skip(1)
        .filter_map(|section| {
            let mut lines = section.lines();
            let version = Version::parse(lines.next()?.trim())?;
            let mut lines = lines.map(str::trim).skip_while(|line| line.is_empty());
            let headline = lines.next()?;
            let rest = lines
                .collect::<Vec<_>>()
                .split(|line| line.is_empty())
                .filter(|paragraph| !paragraph.is_empty())
                .map(|paragraph| paragraph.join(" "))
                .collect::<Vec<_>>()
                .join("\n");
            Some(Section {
                version,
                headline,
                rest,
            })
        })
        .collect()
}

/// The text of the note for the versions after `read`, up to `current`;
/// without `read`, for `current` alone. `None` when they have no text.
fn text(texts: &str, read: Option<&Version>, current: &Version, start: Start) -> Option<String> {
    let mut news = sections(texts);
    news.retain(|section| match read {
        Some(read) => section.version > *read && section.version <= *current,
        None => section.version == *current,
    });
    news.sort_by(|a, b| b.version.cmp(&a.version));
    let (newest, older) = news.split_first()?;
    let mut lines = vec![newest.headline.to_owned()];
    if !newest.rest.is_empty() {
        lines.push(newest.rest.clone());
    }
    for section in older.iter().take(MAX_OLDER) {
        lines.push(format!("{}: {}", section.version, section.headline));
    }
    if start == Start::Handoff {
        lines.push("Your panes and agents kept running.".to_owned());
    }
    Some(lines.join("\n"))
}

fn read_version(path: &Path) -> Option<Version> {
    Version::parse(std::fs::read_to_string(path).ok()?.trim())
}

/// The note on its way to being read.
#[derive(Debug)]
pub(crate) struct Pending {
    entry_id: u64,
    path: PathBuf,
}

fn write_read_version(path: &Path) {
    let written = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(path, format!("{}\n", Version::current())));
    if let Err(err) = written {
        tracing::warn!(err = %err, path = %path.display(), "cannot keep which update note was read");
    }
}

impl crate::app::App {
    /// Leave the note for what changed since the last one that was read. Runs
    /// once, when this server owns the session.
    pub(crate) fn leave_update_note(&mut self, start: Start) {
        if self.policy.persist_session {
            self.leave_update_note_at(crate::session::data_dir().join(READ_FILE), start, TEXTS);
        }
    }

    fn leave_update_note_at(&mut self, path: PathBuf, start: Start, texts: &str) {
        let current = Version::current();
        let read = read_version(&path);
        let note = match &read {
            // The first server of this session has nothing to compare with.
            None if start == Start::Fresh => None,
            Some(read) if *read >= current => None,
            read => text(texts, read.as_ref(), &current, start),
        };
        let Some(context) = note.filter(|_| self.state.toast_config.update_note) else {
            if read.as_ref() != Some(&current) {
                write_read_version(&path);
            }
            return;
        };
        let entry_id = self.state.notification_log.post_note(
            &ToastNotification {
                kind: ToastKind::UpdateInstalled,
                title: format!("Updated to {current}"),
                context,
                position: None,
                target: None,
                anchor_pane: None,
            },
            Note {
                level: crate::api::schema::NotificationLevel::Info,
                keep: true,
                update: true,
            },
        );
        self.update_note = Some(Pending { entry_id, path });
        self.emit_pending_notification_events();
    }

    /// Remember that the note was read, or cleared away, once it was.
    pub(crate) fn settle_update_note(&mut self) {
        let Some(pending) = &self.update_note else {
            return;
        };
        let unread = self
            .state
            .notification_log
            .entries_newest_first()
            .any(|entry| entry.id == pending.entry_id && !entry.read);
        if !unread {
            write_read_version(&pending.path);
            self.update_note = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "intro\n\n## next\nNot out yet.\n\n## 0.0.9\nNine.\n\n## 0.0.8\nEight is\nmore\nwords.\n\nAnd more.\n\n## 0.0.7\nSeven.\n";

    fn version(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    fn app() -> crate::app::App {
        let (_tx, rx) = tokio::sync::mpsc::unbounded_channel();
        crate::app::App::new(
            &crate::config::Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            rx,
            crate::api::EventHub::default(),
        )
    }

    /// The file of one test, in a folder of its own.
    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("herdr-note-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("read")
    }

    fn of_current(headline: &str) -> String {
        format!("\n## {}\n{headline}\n", Version::current())
    }

    #[test]
    fn a_note_covers_every_version_that_was_not_read() {
        let note = |read: Option<&str>, current: &str| {
            text(
                SAMPLE,
                read.map(version).as_ref(),
                &version(current),
                Start::Fresh,
            )
        };
        assert_eq!(
            note(Some("0.0.6"), "0.0.8").as_deref(),
            Some("Eight is\nmore words.\nAnd more.\n0.0.7: Seven.")
        );
        assert_eq!(note(Some("0.0.8"), "0.0.9").as_deref(), Some("Nine."));
        assert_eq!(note(None, "0.0.9").as_deref(), Some("Nine."));
        assert_eq!(note(Some("0.0.9"), "0.1.0"), None, "a version with no text");
        assert_eq!(
            text(SAMPLE, None, &version("0.0.7"), Start::Handoff).as_deref(),
            Some("Seven.\nYour panes and agents kept running.")
        );
    }

    #[test]
    fn a_note_is_left_once_and_comes_back_until_it_is_read() {
        let path = scratch("once");
        let texts = of_current("News.");
        let leave = |start| {
            let mut app = app();
            app.leave_update_note_at(path.clone(), start, &texts);
            app
        };

        assert!(
            leave(Start::Fresh).state.notification_log.is_empty(),
            "a first start"
        );
        assert_eq!(read_version(&path), Some(Version::current()));
        assert!(
            leave(Start::Handoff).state.notification_log.is_empty(),
            "the same version"
        );

        std::fs::write(&path, "0.0.1\n").unwrap();
        for start in [Start::Handoff, Start::Fresh] {
            let app = leave(start);
            let entry = app
                .state
                .notification_log
                .entries_newest_first()
                .next()
                .unwrap();
            assert!(entry.is_kept() && entry.context.starts_with("News."));
            assert_eq!(
                read_version(&path),
                Some(version("0.0.1")),
                "nobody read it"
            );
        }

        let mut app = leave(Start::Handoff);
        app.state.notification_log.mark_all_seen();
        app.settle_update_note();
        assert_eq!(read_version(&path), Some(Version::current()));
        assert!(leave(Start::Fresh).state.notification_log.is_empty());
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    #[test]
    fn clearing_the_log_counts_as_read_and_the_setting_turns_the_note_off() {
        let path = scratch("cleared");
        std::fs::write(&path, "0.0.1\n").unwrap();
        let mut app = app();
        app.leave_update_note_at(path.clone(), Start::Fresh, &of_current("News."));
        app.state.notification_log.clear();
        app.settle_update_note();
        assert_eq!(read_version(&path), Some(Version::current()));

        std::fs::write(&path, "0.0.1\n").unwrap();
        app.state.toast_config.update_note = false;
        app.leave_update_note_at(path.clone(), Start::Fresh, &of_current("News."));
        assert!(app.state.notification_log.is_empty());
        assert_eq!(read_version(&path), Some(Version::current()));
        std::fs::remove_dir_all(path.parent().unwrap()).unwrap();
    }

    /// `scripts/release/update-notes` and this file read the same texts.
    #[test]
    fn the_texts_are_in_order_and_short_enough_to_read() {
        let sections = sections(TEXTS);
        assert!(!sections.is_empty());
        assert!(sections
            .windows(2)
            .all(|pair| pair[0].version > pair[1].version));
        for section in sections {
            assert!(
                section.headline.chars().count() <= 70,
                "{}: the first line is too long",
                section.version
            );
            assert!(
                section.rest.chars().count() <= 500,
                "{}: too long",
                section.version
            );
        }
    }
}
