//! Build identity helpers.

pub const BASE_VERSION: &str = env!("CARGO_PKG_VERSION");

pub fn channel() -> &'static str {
    non_empty(option_env!("HERDR_BUILD_CHANNEL")).unwrap_or("stable")
}

pub fn build_id() -> Option<&'static str> {
    non_empty(option_env!("HERDR_BUILD_ID"))
}

/// The channel of a herdr-max build (fork issue 330): the version is plain
/// semver, with no channel suffix and no build number.
const MAX_CHANNEL: &str = "max";

pub fn version() -> String {
    format_version(BASE_VERSION, channel(), build_id())
}

/// What `--version` prints: `herdr-max 0.11.0 (build ...)` for a herdr-max build (fork issue
/// 331), `herdr <version>` for every other channel. The version is always the second word.
pub fn version_output() -> String {
    format_version_output(BASE_VERSION, channel(), build_id())
}

fn format_version_output(base: &str, channel: &str, build_id: Option<&str>) -> String {
    format!(
        "{} {}",
        program_name_for(channel),
        format_version_line(base, channel, build_id)
    )
}

/// The name a person types and reads for this build: `herdr-max` on the max channel, `herdr`
/// on every other (fork issue 332). Use it, or [`named`] for a whole text, wherever the program
/// is named for a person; never for socket, file or dir names, env vars or API names.
pub fn program_name() -> &'static str {
    program_name_for(channel())
}

fn program_name_for(channel: &str) -> &'static str {
    if channel == MAX_CHANNEL {
        "herdr-max"
    } else {
        "herdr"
    }
}

/// `text` with the program named as this build names itself; borrowed (untouched) off the
/// max channel. Only a command-position `herdr` is renamed, see [`rename_program`].
pub fn named(text: &str) -> std::borrow::Cow<'_, str> {
    rename_program(program_name(), text)
}

/// Words after `herdr` that make it a command line or a sentence about the program, as in
/// `herdr update`, `herdr --help`, `herdr server restarted`. A bare `herdr` is also renamed when
/// quoted or followed by `:`. Paths (`~/.config/herdr`), `herdr-core`, `herdr.dev`, env names
/// and the capitalised product name `Herdr` are never touched.
const COMMAND_WORDS: &[&str] = &[
    "agent",
    "api",
    "channel",
    "client",
    "completion",
    "config",
    "core",
    "core-link",
    "integration",
    "machine",
    "notification",
    "pane",
    "plugin",
    "popup",
    "server",
    "session",
    "status",
    "tab",
    "task",
    "terminal",
    "todo",
    "update",
    "workspace",
    "worktree",
];

/// Renames `herdr` to `program` where it is the program word of a command, and nowhere else
/// (fork issue 332): the first word of a line, the word after an opening backtick, quote or
/// bracket, after a shell prompt (`$`), a separator (`;`, `&&`, `|`), a label (`usage:`,
/// `next:`), env assignments (`HERDR_X=1 herdr ...`) or a lead-in verb (`run herdr update`).
/// Arguments of a renamed command are never renamed: `herdr session stop herdr` stops the
/// session named `herdr` on every channel. Prose about "the herdr server" stays as written.
pub(crate) fn rename_program<'a>(program: &str, text: &'a str) -> std::borrow::Cow<'a, str> {
    if program == "herdr" || !text.contains("herdr") {
        return std::borrow::Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len() + 8);
    let mut last = 0;
    // Where the arguments of the last renamed command end.
    let mut arguments_end = 0;
    for (at, _) in text.match_indices("herdr") {
        if at < arguments_end {
            continue;
        }
        let end = at + "herdr".len();
        let rest = &text[end..];
        let Some(position) = command_position(&text[..at]) else {
            continue;
        };
        let program_use = match position {
            // A lead-in names a command, never a bare word: `session: herdr` is a name.
            CommandPosition::LeadIn => rest.starts_with(' ') && is_program_use(rest),
            _ => is_program_use(rest),
        };
        if !program_use {
            continue;
        }
        out.push_str(&text[last..at]);
        out.push_str(program);
        last = end;
        arguments_end = end + arguments_len(rest, position);
    }
    if last == 0 {
        return std::borrow::Cow::Borrowed(text);
    }
    out.push_str(&text[last..]);
    std::borrow::Cow::Owned(out)
}

/// How the text before a `herdr` puts it where a command starts.
#[derive(Clone, Copy)]
enum CommandPosition {
    /// The start of the text or of a line, a prompt or a separator.
    LineStart,
    /// After an opening backtick, quote or bracket: the command ends at its closing one.
    Delimited(char),
    /// After a label (`usage:`) or a verb that introduces a command (`run`).
    LeadIn,
}

/// Verbs that introduce a command in a sentence, as in `run herdr update`.
const LEAD_IN_WORDS: &[&str] = &["run", "rerun", "try", "type", "use", "with"];

fn command_position(before: &str) -> Option<CommandPosition> {
    let before = without_env_assignments(before);
    match before.chars().next_back() {
        None | Some('\n') => return Some(CommandPosition::LineStart),
        Some(quote @ ('`' | '\'' | '"')) => return Some(CommandPosition::Delimited(quote)),
        Some('(') => return Some(CommandPosition::Delimited(')')),
        Some('[') => return Some(CommandPosition::Delimited(']')),
        Some(' ' | '\t') => {}
        Some(_) => return None,
    }
    let line = before.rsplit('\n').next().unwrap_or(before);
    let head = line.trim_end_matches([' ', '\t']);
    if head.is_empty() {
        return Some(CommandPosition::LineStart);
    }
    let word = head.rsplit([' ', '\t']).next().unwrap_or(head);
    if matches!(word, "$" | "&&" | "||" | "|") || head.ends_with(';') {
        return Some(CommandPosition::LineStart);
    }
    let lead_in = head.ends_with(':')
        || LEAD_IN_WORDS
            .iter()
            .any(|verb| word.eq_ignore_ascii_case(verb));
    lead_in.then_some(CommandPosition::LeadIn)
}

/// `before` without the `NAME=value ` assignments that end it, as in `HERDR_X=1 herdr ...`.
fn without_env_assignments(mut before: &str) -> &str {
    while before.ends_with(' ') {
        let head = before.trim_end_matches(' ');
        let start = head
            .rfind([' ', '\t', '\n', '`', '\'', '"', '(', '['])
            .map_or(0, |index| index + 1);
        let is_assignment = head[start..].split_once('=').is_some_and(|(name, _)| {
            name.starts_with(|c: char| c.is_ascii_uppercase() || c == '_')
                && name
                    .chars()
                    .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
        });
        if !is_assignment {
            break;
        }
        before = &head[..start];
    }
    before
}

/// The length of the arguments after a renamed program word: to the closing delimiter, or
/// to the end of the line, a shell separator or the end of a sentence.
fn arguments_len(rest: &str, position: CommandPosition) -> usize {
    let line_end = rest.find('\n').unwrap_or(rest.len());
    if let CommandPosition::Delimited(close) = position {
        return rest[..line_end].find(close).unwrap_or(line_end);
    }
    for (index, c) in rest[..line_end].char_indices() {
        let sentence_end = matches!(c, ',' | '.')
            && rest[index + 1..]
                .chars()
                .next()
                .is_none_or(char::is_whitespace);
        if sentence_end || matches!(c, ';' | '|' | '&' | '`') {
            return index;
        }
    }
    line_end
}

/// Whether the text after a `herdr` names the program being run or described.
fn is_program_use(rest: &str) -> bool {
    let Some(first) = rest.chars().next() else {
        return true;
    };
    match first {
        '\'' | '"' | '`' | ')' | ',' | ';' | ']' | '\n' => true,
        ':' => rest[1..].starts_with(' '),
        ' ' => {
            let next = &rest[1..];
            next.starts_with("--")
                || next.starts_with('<')
                || next.starts_with('[')
                || next
                    .strip_prefix('-')
                    .is_some_and(|r| r.starts_with(|c: char| c.is_ascii_alphabetic()))
                || COMMAND_WORDS.iter().any(|word| {
                    next.strip_prefix(word).is_some_and(|r| {
                        !r.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_')
                    })
                })
        }
        _ => false,
    }
}

/// `println!` / `eprintln!` for text that names the program (usage lines, hints, help): the max
/// build says `herdr-max`. Not for output that carries user data (pane text, titles, JSON).
/// `named_println!` is the CLI's own `println!` (`crate::cli::cli_println!`), so a closed
/// stdout ends the command through SIGPIPE on every channel; `named_eprintln!` is `eprintln!`.
macro_rules! named_println {
    () => { $crate::cli::cli_println!() };
    ($($arg:tt)*) => {
        $crate::cli::cli_println!("{}", $crate::build_info::named(&::std::format!($($arg)*)))
    };
}
macro_rules! named_eprintln {
    () => { ::std::eprintln!() };
    ($($arg:tt)*) => {
        ::std::eprintln!("{}", $crate::build_info::named(&::std::format!($($arg)*)))
    };
}
pub(crate) use {named_eprintln, named_println};

fn format_version(base: &str, channel: &str, build_id: Option<&str>) -> String {
    match channel {
        "stable" | MAX_CHANNEL => base.to_string(),
        channel => match build_id {
            Some(build_id) => format!("{base}-{channel}.{build_id}"),
            None => format!("{base}-{channel}"),
        },
    }
}

fn format_version_line(base: &str, channel: &str, build_id: Option<&str>) -> String {
    let version = format_version(base, channel, build_id);
    match build_id {
        Some(build_id) if channel == MAX_CHANNEL => format!("{version} (build {build_id})"),
        _ => version,
    }
}

pub fn is_preview() -> bool {
    channel() == "preview"
}

fn non_empty(value: Option<&'static str>) -> Option<&'static str> {
    value.and_then(|value| {
        let trimmed = value.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        }
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn stable_version_defaults_to_cargo_version() {
        assert!(!super::version().is_empty());
    }

    #[test]
    fn a_herdr_max_build_is_plain_semver_with_the_build_id_in_the_version_line_only() {
        assert_eq!(
            super::format_version("0.10.0", "max", Some("20261126-ab12cd3")),
            "0.10.0"
        );
        assert_eq!(
            super::format_version_line("0.10.0", "max", Some("20261126-ab12cd3")),
            "0.10.0 (build 20261126-ab12cd3)"
        );
        assert_eq!(super::format_version_line("0.10.0", "max", None), "0.10.0");
        // The other channels keep their forms.
        assert_eq!(super::format_version("0.9.5", "stable", None), "0.9.5");
        assert_eq!(
            super::format_version("0.9.5", "ac-beta", Some("222-bonucci")),
            "0.9.5-ac-beta.222-bonucci"
        );
        assert_eq!(
            super::format_version_line("0.9.5", "ac-beta", Some("222-bonucci")),
            "0.9.5-ac-beta.222-bonucci"
        );
    }

    #[test]
    fn the_herdr_max_build_names_itself_herdr_max_and_the_other_channels_keep_herdr() {
        assert_eq!(
            super::format_version_output("0.11.0", "max", Some("20261126-9d5a725")),
            "herdr-max 0.11.0 (build 20261126-9d5a725)"
        );
        assert_eq!(
            super::format_version_output("0.9.5", "ac-beta", Some("222-bonucci")),
            "herdr 0.9.5-ac-beta.222-bonucci"
        );
        assert_eq!(
            super::format_version_output("0.9.5", "stable", None),
            "herdr 0.9.5"
        );
        assert_eq!(
            super::format_version_output("0.9.5", "preview", Some("x")),
            "herdr 0.9.5-preview.x"
        );
    }

    #[test]
    fn program_name_is_herdr_max_on_the_max_channel_and_herdr_otherwise() {
        assert_eq!(super::program_name_for("max"), "herdr-max");
        for channel in ["stable", "preview", "ac-beta"] {
            assert_eq!(super::program_name_for(channel), "herdr");
        }
    }

    #[test]
    fn the_max_build_renames_the_program_in_commands_and_hints_only() {
        let rename = |text: &str| super::rename_program("herdr-max", text).into_owned();
        for (from, to) in [
            ("run `herdr update` again", "run `herdr-max update` again"),
            (
                "usage: herdr session attach <name>",
                "usage: herdr-max session attach <name>",
            ),
            (
                "run 'herdr --help' for usage",
                "run 'herdr-max --help' for usage",
            ),
            ("herdr: no server", "herdr-max: no server"),
            ("Try `herdr`.", "Try `herdr-max`."),
            (
                "herdr server restarted (pid 4)",
                "herdr-max server restarted (pid 4)",
            ),
            (
                "HERDR_SOCKET_PATH=/x herdr server stop",
                "HERDR_SOCKET_PATH=/x herdr-max server stop",
            ),
        ] {
            assert_eq!(rename(from), to);
        }
        // Paths, other names, env vars, the product name and prose stay.
        for same in [
            "~/.config/herdr/herdr.sock",
            "herdr-core is running",
            "https://herdr.dev",
            "Herdr Core and Herdr update",
            "HERDR_CONFIG_PATH",
            "herdr-max update",
        ] {
            assert_eq!(rename(same), same);
        }
    }

    #[test]
    fn the_max_build_renames_the_core_link_hints() {
        let rename = |text: &str| super::rename_program("herdr-max", text).into_owned();
        for (from, to) in [
            (
                "Its link runs `herdr core-link loop`: core dials it.",
                "Its link runs `herdr-max core-link loop`: core dials it.",
            ),
            (
                "herdr core-link's log for these dials:",
                "herdr-max core-link's log for these dials:",
            ),
            (
                "usage: herdr core-link <machine> <line>",
                "usage: herdr-max core-link <machine> <line>",
            ),
        ] {
            assert_eq!(rename(from), to);
        }
    }

    #[test]
    fn only_the_program_word_is_renamed_never_an_argument() {
        let rename = |text: &str| super::rename_program("herdr-max", text).into_owned();
        for (from, to) in [
            // A session, a host or a label named herdr stays herdr.
            (
                "herdr session stop herdr",
                "herdr-max session stop herdr",
            ),
            (
                "Run `herdr session stop herdr`, then run `herdr session attach herdr` when ready.",
                "Run `herdr-max session stop herdr`, then run `herdr-max session attach herdr` when ready.",
            ),
            ("herdr --remote herdr", "herdr-max --remote herdr"),
            (
                "session herdr was replaced; reconnect clients with `herdr session attach herdr`.",
                "session herdr was replaced; reconnect clients with `herdr-max session attach herdr`.",
            ),
            (
                "herdr session stop 'herdr'",
                "herdr-max session stop 'herdr'",
            ),
            (
                "run herdr machine login herdr",
                "run herdr-max machine login herdr",
            ),
            // A command already named for this build has no program word left to rename.
            (
                "Run `herdr-max session stop herdr` first.",
                "Run `herdr-max session stop herdr` first.",
            ),
            // A label or a verb names a command, never a bare name.
            ("no such session: herdr", "no such session: herdr"),
            (
                "next: herdr agent prompt <TARGET>",
                "next: herdr-max agent prompt <TARGET>",
            ),
            // Each command of a text gets its own program word.
            (
                "herdr: no server, run herdr update",
                "herdr-max: no server, run herdr-max update",
            ),
            (
                "herdr server stop; herdr update",
                "herdr-max server stop; herdr-max update",
            ),
            (
                "  herdr agent list\n  herdr agent read herdr",
                "  herdr-max agent list\n  herdr-max agent read herdr",
            ),
            ("$ herdr pane list", "$ herdr-max pane list"),
            // Prose about the program is not a command.
            ("Restart the herdr server?", "Restart the herdr server?"),
            ("stop herdr update", "stop herdr update"),
        ] {
            assert_eq!(rename(from), to, "{from:?}");
        }
    }

    #[test]
    fn other_channels_keep_every_text_as_is() {
        let text = "run `herdr update`, then herdr server stop";
        assert!(matches!(
            super::rename_program("herdr", text),
            std::borrow::Cow::Borrowed(t) if t == text
        ));
    }

    #[test]
    fn a_hint_names_the_running_program() {
        // A notice built from the program name, as the update and server hints are.
        let hint = format!("run `{} update`", super::program_name_for("max"));
        assert_eq!(hint, "run `herdr-max update`");
        assert_eq!(
            super::rename_program(
                "herdr-max",
                "Stop it with `herdr server stop`, then run `herdr update` again."
            )
            .as_ref(),
            "Stop it with `herdr-max server stop`, then run `herdr-max update` again."
        );
    }
}
