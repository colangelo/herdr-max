use std::collections::HashMap;

use clap::{ArgMatches, Command};

use crate::api::schema::panes::*;
use crate::api::schema::{
    AgentHintKind, AppliedLayoutPreset, LayoutApplyPresetParams, LayoutBalanceParams, LayoutPreset,
    LayoutSetPresetParams, Method, OutputMatch, PaneAgentState, PaneCloseParams, PaneDirection,
    PaneReportHintParams, PaneRespawnParams, PaneSyncParams, PaneTarget, PaneWaitForOutputParams,
    ReadFormat, ReadSource, Request, SplitDirection, SyncMode, READ_FORMATS, READ_SOURCES,
};
use crate::api::schema::{EmptyParams, PaneOrphanParams, PaneRedrawParams};
pub(crate) use crate::cli::projection::parse_choice;
use crate::cli::projection::{choices, choices_where, Choice};

pub(crate) const DIRECTIONS: &[Choice<PaneDirection>] = &[
    Choice::new("left", PaneDirection::Left),
    Choice::new("right", PaneDirection::Right),
    Choice::new("up", PaneDirection::Up),
    Choice::new("down", PaneDirection::Down),
];
pub(crate) const SPLITS: &[Choice<SplitDirection>] = &[
    Choice::new("right", SplitDirection::Right),
    Choice::new("down", SplitDirection::Down),
];
const RIGHT_CLICK: &[Choice<PaneRightClickTarget>] = &[
    Choice::new("herdr", PaneRightClickTarget::Herdr),
    Choice::new("pane", PaneRightClickTarget::Pane),
];
const STATES: &[Choice<PaneAgentState>] = &[
    Choice::new("idle", PaneAgentState::Idle),
    Choice::new("working", PaneAgentState::Working),
    Choice::new("blocked", PaneAgentState::Blocked),
    Choice::new("unknown", PaneAgentState::Unknown),
];

pub(crate) fn state() -> Input<PaneAgentState> {
    Input::value("state", "STATE", |slot, value| {
        *slot = parse_choice(STATES, "agent state", value)?;
        Ok(())
    })
    .required()
    .configure(|arg| choices(arg, STATES))
}
use crate::cli::projection::{self, cli_projection, Field, Input, ParseError};
pub(crate) use crate::cli::projection::{boolean, optional_text};

pub(crate) fn pane_id() -> Input<String> {
    Input::positional("pane_id", 0, |slot, value| {
        *slot = crate::cli::normalize_pane_id(value);
        Ok(())
    })
    .value_name("PANE_ID")
}

pub(crate) fn text(name: &'static str, value: &'static str) -> Input<String> {
    Input::value(name, value, |slot, value| {
        *slot = value.to_owned();
        Ok(())
    })
}

pub(crate) fn target(positional: bool) -> Field<Option<String>> {
    let mut field = Field::new(None)
        .input(Input::value("pane", "ID", |slot, value| {
            *slot = Some(crate::cli::normalize_pane_id(value));
            Ok(())
        }))
        .input(Input::flag("current", |slot, _| {
            *slot = None;
            Ok(())
        }));
    if positional {
        field = field.input(
            Input::positional("pane_id", 0, |slot, value| {
                // Single-dash ids are accepted; `--` words are mistyped options.
                if value.starts_with("--") {
                    return Err(ParseError::Usage(format!("unknown option: {value}")));
                }
                *slot = Some(crate::cli::normalize_pane_id(value));
                Ok(())
            })
            .value_name("PANE_ID")
            .configure(|arg| arg.required(false).allow_hyphen_values(true)),
        );
    }
    field
}

pub(crate) fn input_target() -> Field<String> {
    Field::new(String::new())
        .input(pane_id().configure(|arg| {
            arg.required(false)
                .allow_hyphen_values(false)
                .conflicts_with_all(["pane", "current"])
        }))
        .input(
            Input::value("pane", "ID", |slot, value| {
                *slot = crate::cli::normalize_pane_id(value);
                Ok(())
            })
            .configure(|arg| arg.conflicts_with("current")),
        )
        .input(Input::flag("current", |_, _| Ok(())))
}

pub(crate) fn direction() -> Input<crate::api::schema::PaneDirection> {
    Input::value("direction", "DIRECTION", |slot, value| {
        *slot = super::direction(value)?;
        Ok(())
    })
    .required()
    .configure(|arg| choices(arg, DIRECTIONS))
}

pub(crate) fn optional_direction() -> Input<Option<crate::api::schema::PaneDirection>> {
    Input::value("direction", "DIRECTION", |slot, value| {
        *slot = Some(super::direction(value)?);
        Ok(())
    })
    .configure(|arg| choices(arg, DIRECTIONS))
}

pub(crate) fn split_direction() -> Input<SplitDirection> {
    Input::value("direction", "DIRECTION", |slot, value| {
        *slot = parse_choice(SPLITS, "split direction", value)?;
        Ok(())
    })
    .required()
    .configure(|arg| choices(arg, SPLITS))
}

pub(crate) fn finite(name: &'static str) -> Input<Option<f32>> {
    let update: fn(&mut Option<f32>, &str) -> Result<(), ParseError> = if name == "ratio" {
        |slot, value| {
            *slot = Some(super::finite("ratio", value)?);
            Ok(())
        }
    } else {
        |slot, value| {
            *slot = Some(super::finite("amount", value)?);
            Ok(())
        }
    };
    Input::value(name, "FLOAT", update)
}

pub(crate) fn right_click() -> Input<PaneRightClickTarget> {
    Input::value("right-click", "TARGET", |slot, value| {
        *slot = parse_choice(RIGHT_CLICK, "right-click target", value)?;
        Ok(())
    })
    .configure(|arg| choices(arg, RIGHT_CLICK))
}

pub(crate) fn environment() -> Input<HashMap<String, String>> {
    Input::<HashMap<String, String>>::value("env", "KEY=VALUE", |slot, value| {
        let (key, value) = crate::cli::parse_env_assignment(value)?;
        slot.insert(key, value);
        Ok(())
    })
    .help("Set an environment variable for the launched process")
}

pub(crate) fn joined(name: &'static str, value: &'static str) -> Input<String> {
    Input::rest(name, value, 1, |slot, value| {
        *slot = value.to_owned();
        Ok(())
    })
    .verbatim()
}

pub(crate) fn keys() -> Input<Vec<String>> {
    Input::positional("key", 1, |slot: &mut Vec<String>, value| {
        slot.push(value.to_owned());
        Ok(())
    })
    .value_name("KEY")
    .configure(|arg| arg.num_args(1..))
    .verbatim()
}

pub(crate) fn label() -> Field<Option<String>> {
    Field::new(None)
        .input(
            Input::rest("label", "LABEL", 1, |slot, value| {
                *slot = Some(value.to_owned());
                Ok(())
            })
            .verbatim()
            .configure(|arg| {
                arg.required(false)
                    .required_unless_present("clear")
                    .conflicts_with("clear")
            }),
        )
        .input(Input::flag("clear", |slot, _| {
            *slot = None;
            Ok(())
        }))
}

pub(crate) fn read_source(include_detection: bool) -> Input<ReadSource> {
    Input::value("source", "SOURCE", |slot, value| {
        *slot = parse_choice(READ_SOURCES, "read source", value)?;
        Ok(())
    })
    .configure(|arg| {
        choices_where(arg, READ_SOURCES, |source| {
            include_detection || *source != ReadSource::Detection
        })
    })
}

pub(crate) fn lines() -> Input<Option<u32>> {
    Input::value("lines", "N", |slot, value| {
        *slot = Some(crate::cli::parse_u32_flag("--lines", value)?);
        Ok(())
    })
}

pub(crate) fn number(name: &'static str, value: &'static str) -> Input<Option<u64>> {
    let update: fn(&mut Option<u64>, &str) -> Result<(), ParseError> = match name {
        "seq" => |slot, value| {
            *slot = Some(crate::cli::parse_u64_flag("--seq", value)?);
            Ok(())
        },
        "ttl-ms" => |slot, value| {
            *slot = Some(crate::cli::parse_u64_flag("--ttl-ms", value)?);
            Ok(())
        },
        _ => |slot, value| {
            *slot = Some(crate::cli::parse_u64_flag("--timeout", value)?);
            Ok(())
        },
    };
    Input::value(name, value, update)
}

pub(crate) fn read_format() -> Field<ReadFormat> {
    Field::new(ReadFormat::Text)
        .input(
            Input::value("format", "FORMAT", |slot, value| {
                *slot = parse_choice(READ_FORMATS, "read format", value)?;
                Ok(())
            })
            .configure(|arg| choices(arg, READ_FORMATS)),
        )
        .input(Input::flag("ansi", |slot, _| {
            *slot = ReadFormat::Ansi;
            Ok(())
        }))
}

pub(crate) fn matcher() -> Field<OutputMatch> {
    Field::new(OutputMatch::Substring {
        value: String::new(),
    })
    .input(
        Input::value("match", "TEXT", |slot, value| {
            *slot = OutputMatch::Substring {
                value: value.to_owned(),
            };
            Ok(())
        })
        .once()
        .configure(|arg| arg.conflicts_with("regex").required_unless_present("regex"))
        .help("Match a literal substring"),
    )
    .input(
        Input::value("regex", "PATTERN", |slot, value| {
            *slot = OutputMatch::Regex {
                value: value.to_owned(),
            };
            Ok(())
        })
        .once()
        .configure(|arg| arg.conflicts_with("match").required_unless_present("match"))
        .help("Match a Rust regular expression"),
    )
}

pub(crate) fn source() -> Input<String> {
    text("source", "ID").required()
}

pub(crate) fn resume() -> Input<Option<Vec<String>>> {
    Input::positional("resume_argv", 1, |slot: &mut Option<Vec<String>>, value| {
        slot.get_or_insert_with(Vec::new).push(value.to_owned());
        Ok(())
    })
    .value_name("RESUME_ARG")
    .configure(|arg| arg.required(false).num_args(0..).last(true))
    .help(
        "Command that resumes this session after a Herdr restart; starts with a plain command name",
    )
}

pub(crate) fn token() -> Input<HashMap<String, Option<String>>> {
    Input::<HashMap<String, Option<String>>>::value("token", "NAME=VALUE", |slot, value| {
        let (key, value) = crate::cli::parse_token_assignment(value)?;
        slot.insert(key, value);
        Ok(())
    })
}

pub(crate) fn clear_token() -> Input<HashMap<String, Option<String>>> {
    Input::<HashMap<String, Option<String>>>::value("clear-token", "NAME", |slot, value| {
        slot.insert(value.to_owned(), None);
        Ok(())
    })
}

pub(crate) fn state_label() -> Input<HashMap<String, String>> {
    Input::<HashMap<String, String>>::value("state-label", "STATUS=TEXT", |slot, value| {
        let Some((status, label)) = value.split_once('=') else {
            return Err(ParseError::Usage(
                "expected --state-label STATUS=TEXT".into(),
            ));
        };
        let status = status.trim().to_ascii_lowercase();
        if !matches!(
            status.as_str(),
            "idle" | "working" | "blocked" | "done" | "unknown"
        ) {
            return Err(ParseError::Usage(format!("unknown state label: {status}")));
        }
        slot.insert(status, label.to_owned());
        Ok(())
    })
}

// The destination is validated and constructed as a tagged value after Clap parses
// these inputs. Its grammar still belongs to this shared field declaration.
pub(crate) fn destination() -> Field<PaneMoveDestination> {
    let value = |name, label| Input::value(name, label, |_: &mut PaneMoveDestination, _| Ok(()));
    let flag = |name| Input::flag(name, |_: &mut PaneMoveDestination, _| Ok(()));
    Field::new(PaneMoveDestination::NewTab {
        workspace_id: None,
        label: None,
    })
    .input(value("tab", "TAB_ID").configure(|arg| {
        arg.conflicts_with_all(["new-tab", "new-workspace"])
            .requires("split")
    }))
    // Clap skips `requires` when the required arg conflicts with a present one,
    // so each destination's options also conflict with the other destinations.
    .input(value("split", "DIRECTION").configure(|arg| {
        choices(arg, SPLITS)
            .requires("tab")
            .conflicts_with_all(["new-tab", "new-workspace"])
    }))
    .input(value("target-pane", "ID").configure(|arg| {
        arg.requires("tab")
            .conflicts_with_all(["new-tab", "new-workspace"])
    }))
    .input(Input::value(
        "ratio",
        "FLOAT",
        |_: &mut PaneMoveDestination, value| super::finite("ratio", value).map(drop),
    ))
    .input(flag("new-tab").configure(|arg| arg.conflicts_with_all(["tab", "new-workspace"])))
    .input(value("workspace", "ID").configure(|arg| {
        arg.requires("new-tab")
            .conflicts_with_all(["tab", "new-workspace"])
    }))
    .input(flag("new-workspace").configure(|arg| arg.conflicts_with_all(["tab", "new-tab"])))
    .input(value("label", "TEXT").configure(|arg| arg.conflicts_with("tab")))
    .input(value("tab-label", "TEXT").configure(|arg| {
        arg.requires("new-workspace")
            .conflicts_with_all(["tab", "new-tab"])
    }))
}

cli_projection! { pub(crate) PaneWaitProjection for PaneWaitForOutputParams {
    pane_id => Field::new(String::new()).input(pane_id()),
    source => Field::new(ReadSource::Recent).input(read_source(false)),
    lines => Field::new(None).input(lines().help("Restrict the searched snapshot to N lines")),
    r#match => matcher(),
    timeout_ms => Field::new(None).input(number("timeout", "MS").help("Fail after this many milliseconds")),
    strip_ansi => Field::new(true).input(boolean("raw", false).help("Keep ANSI escape sequences while matching")),
} }

cli_projection! { pub(crate) PaneCloseProjection for PaneCloseParams {
    pane_id => Field::new(String::new()).input(pane_id()),
    force => Field::new(false).input(boolean("force", true)),
} }

cli_projection! { pub(crate) PaneTargetProjection for PaneTarget {
    pane_id => Field::new(String::new()).input(pane_id()),
} }

// Fork issue 347: herdr-core programs of this session that no pane shows.
cli_projection! { pub(crate) PaneOrphanListProjection for EmptyParams {} }

cli_projection! { pub(crate) PaneOrphanAdoptProjection for PaneOrphanParams {
    terminal => Field::new(String::new()).input(Input::positional("terminal", 0, |slot, value| {
        *slot = value.to_owned();
        Ok(())
    }).value_name("TERMINAL").required()),
    core_session => Field::new(None).input(optional_text("core-session", "NAME").help("The core session the terminal lives in, when two list it")),
    workspace_id => Field::new(None).input(optional_text("workspace", "ID").help("Show it in a new tab of this workspace instead of a new workspace")),
} }

cli_projection! { pub(crate) PaneOrphanEndProjection for PaneOrphanParams {
    terminal => Field::new(String::new()).input(Input::positional("terminal", 0, |slot, value| {
        *slot = value.to_owned();
        Ok(())
    }).value_name("TERMINAL").required()),
    core_session => Field::new(None).input(optional_text("core-session", "NAME").help("The core session the terminal lives in, when two list it")),
    workspace_id => Field::new(None::<String>),
} }

#[derive(Clone, Copy)]
pub(super) enum Output {
    Json,
    Quiet,
    Read,
}

pub(super) struct Leaf {
    pub(super) name: &'static str,
    about: &'static str,
    id: &'static str,
    pub(super) output: Output,
    arguments: fn() -> Vec<clap::Arg>,
    method: fn(&ArgMatches) -> Result<Method, ParseError>,
}

impl Leaf {
    pub(super) fn command(&self) -> Command {
        let command = projection::command(self.name, (self.arguments)()).about(self.about);
        let command = match self.name {
            "input" => command.group(clap::ArgGroup::new("selector").args(["pane_id", "pane", "current"]).required(true)),
            "move" => command.group(clap::ArgGroup::new("destination").args(["tab", "new-tab", "new-workspace"]).required(true)),
            "send-text" => command.after_help("next: herdr pane run <PANE_ID> <COMMAND> sends text and Enter in one call"),
            "send-keys" => command.after_help("Use esc as the canonical Escape key name; escape is also accepted."),
            "wait-output" => command.after_help("The selected snapshot is searched immediately, including existing output, then polled. Without --timeout, this waits indefinitely."),
            _ => command,
        };
        crate::cli::fork_help::pane_leaf(command)
    }

    pub(super) fn request(&self, args: &[String]) -> Result<Request, ParseError> {
        let mut method = projection::parse(
            self.command().bin_name(format!("herdr pane {}", self.name)),
            args,
            self.method,
        )?;
        // Clap cannot distinguish an absent zero-arity last positional from an
        // explicit empty separator. This is presence metadata, not another parser.
        if args.iter().any(|arg| arg == "--") {
            match &mut method {
                Method::PaneReportAgent(params) => {
                    params.resume_argv.get_or_insert_with(Vec::new);
                }
                Method::PaneReportAgentSession(params) => {
                    params.resume_argv.get_or_insert_with(Vec::new);
                }
                _ => {}
            }
        }
        Ok(Request {
            id: self.id.into(),
            method,
        })
    }
}

macro_rules! leaf {
    ($name:literal, $about:literal, $id:literal, $output:ident, $projection:ident, $method:ident) => {
        Leaf {
            name: $name,
            about: $about,
            id: $id,
            output: Output::$output,
            arguments: $projection::arguments,
            method: |matches| $projection::from_matches(matches).map(Method::$method),
        }
    };
}

pub(super) const LEAVES: &[Leaf] = &[
    // Fork issue 347: a herdr-core program no pane shows, seen, adopted
    // into a new pane, or ended.
    leaf!(
        "orphans",
        "List this session's herdr-core programs that no pane shows",
        "cli:pane:orphans",
        Json,
        PaneOrphanListProjection,
        PaneOrphanList
    ),
    leaf!(
        "adopt",
        "Show a herdr-core program that no pane shows in a new pane",
        "cli:pane:adopt",
        Json,
        PaneOrphanAdoptProjection,
        PaneOrphanAdopt
    ),
    leaf!(
        "end-orphan",
        "End a herdr-core program that no pane shows",
        "cli:pane:end-orphan",
        Json,
        PaneOrphanEndProjection,
        PaneOrphanEnd
    ),
    leaf!(
        "clear",
        "Clear a pane's saved scrollback",
        "cli:request",
        Quiet,
        PaneClearScrollbackProjection,
        PaneClearScrollback
    ),
    // Fork issue 522: every pane, or one, repaints at herdr's size.
    leaf!(
        "redraw",
        "Make every pane (or the --pane one) repaint at herdr's size",
        "cli:pane:redraw",
        Json,
        PaneRedrawProjection,
        PaneRedraw
    ),
    // Fork issue 619: herdr's scrollback or the agent's own view.
    leaf!(
        "scroll-bottom",
        "Take a pane's view to its bottom",
        "cli:pane:scroll-bottom",
        Json,
        PaneScrollToBottomProjection,
        PaneScrollToBottom
    ),
    // Fork issue 276: clear every unread pane, in one space or the session.
    leaf!(
        "mark-seen",
        "Mark unread panes read, in one space or the whole session",
        "cli:pane:mark-seen",
        Json,
        PaneMarkSeenProjection,
        PaneMarkSeen
    ),
    // Fork: `--resume` sends `pane.respawn_agent`, which brings the pane's
    // agent back from its saved session as a restore does
    // (fork issue 238).
    Leaf {
        name: "respawn",
        about: "Restart a pane's process in place",
        id: "cli:pane:respawn",
        output: Output::Json,
        arguments: || {
            let mut arguments = PaneRespawnProjection::arguments();
            arguments.push(
                clap::Arg::new("resume")
                    .long("resume")
                    .action(clap::ArgAction::SetTrue)
                    .help("Start the pane's agent again from its saved session, as a restore does"),
            );
            // Fork: `--if-idle` sends `pane.respawn_if_idle`, the idle move
            // onto the primary herdr-core session
            // (fork issue 295, D9).
            arguments.push(
                clap::Arg::new("if_idle")
                    .long("if-idle")
                    .action(clap::ArgAction::SetTrue)
                    .conflicts_with_all(["resume", "force"])
                    .help("Move the pane onto the primary herdr-core session, only if it is idle"),
            );
            arguments.push(
                clap::Arg::new("check")
                    .long("check")
                    .action(clap::ArgAction::SetTrue)
                    .requires("if_idle")
                    .help("With --if-idle: only say whether the pane would move"),
            );
            arguments
        },
        method: |matches| {
            let params = PaneRespawnProjection::from_matches(matches)?;
            Ok(if matches.get_flag("if_idle") {
                Method::PaneRespawnIfIdle(crate::api::schema::PaneRespawnIfIdleParams {
                    pane_id: params.pane_id,
                    check_only: matches.get_flag("check"),
                })
            } else if matches.get_flag("resume") {
                Method::PaneRespawnAgent(params)
            } else {
                Method::PaneRespawn(params)
            })
        },
    },
    Leaf {
        name: "sync",
        about: "Put a pane in or out of its tab's synced input",
        id: "cli:pane:sync",
        output: Output::Json,
        arguments: PaneSyncProjection::arguments,
        method: |matches| {
            validate_sync_mode(matches)?;
            PaneSyncProjection::from_matches(matches).map(Method::PaneSync)
        },
    },
    Leaf {
        name: "balance",
        about: "Balance the pane layout",
        id: "cli:pane:balance",
        output: Output::Json,
        arguments: LayoutBalanceProjection::arguments,
        method: |matches| {
            let mut params = LayoutBalanceProjection::from_matches(matches)?;
            params.pane_id = super::caller_target(
                matches,
                params.pane_id,
                crate::cli::target::caller_pane_id().as_deref(),
                false,
                false,
            )?;
            Ok(Method::LayoutBalance(params))
        },
    },
    Leaf {
        name: "report-hint",
        about: "Report that an agent waits on a question or a permission, or that it stopped",
        id: "cli:request",
        output: Output::Quiet,
        arguments: PaneReportHintProjection::arguments,
        method: |matches| {
            let params = PaneReportHintProjection::from_matches(matches)?;
            if params.source.trim().is_empty() {
                return Err(ParseError::Usage("missing required --source".into()));
            }
            if params.agent.trim().is_empty() {
                return Err(ParseError::Usage("missing required --agent".into()));
            }
            if !params.clear && params.kind.is_none() {
                return Err(ParseError::Usage(
                    "give --kind, or --clear to end the hint".into(),
                ));
            }
            Ok(Method::PaneReportHint(params))
        },
    },
    leaf!(
        "list",
        "List panes",
        "cli:pane:list",
        Json,
        PaneListProjection,
        PaneList
    ),
    Leaf {
        name: "current",
        about: "Show the current pane",
        id: "cli:pane:current",
        output: Output::Json,
        arguments: PaneCurrentProjection::arguments,
        method: |matches| {
            let mut params = PaneCurrentProjection::from_matches(matches)?;
            params.caller_pane_id = super::caller_target(
                matches,
                params.caller_pane_id,
                crate::cli::target::caller_pane_id().as_deref(),
                true,
                false,
            )?;
            Ok(Method::PaneCurrent(params))
        },
    },
    leaf!(
        "get",
        "Show a pane",
        "cli:pane:get",
        Json,
        PaneTargetProjection,
        PaneGet
    ),
    Leaf {
        name: "layout",
        about: "Show pane layout information",
        id: "cli:pane:layout",
        output: Output::Json,
        arguments: || {
            let mut arguments = PaneLayoutProjection::arguments();
            arguments.extend(
                LayoutApplyPresetProjection::arguments()
                    .into_iter()
                    .filter(|arg| arg.get_id().as_str() == "preset"),
            );
            arguments
        },
        method: |matches| {
            let mut params = PaneLayoutProjection::from_matches(matches)?;
            params.pane_id = super::caller_target(
                matches,
                params.pane_id,
                crate::cli::target::caller_pane_id().as_deref(),
                false,
                false,
            )?;
            let Some(preset) = matches.get_one::<String>("preset") else {
                return Ok(Method::PaneLayout(params));
            };
            let _ = preset;
            let preset = LayoutApplyPresetProjection::from_matches(matches)?.preset;
            match preset {
                AppliedLayoutPreset::MainVertical => {
                    Ok(Method::LayoutApplyPreset(LayoutApplyPresetParams {
                        tab_id: None,
                        pane_id: params.pane_id,
                        preset,
                    }))
                }
                _ => Ok(Method::LayoutSetPreset(LayoutSetPresetParams {
                    tab_id: None,
                    pane_id: params.pane_id,
                    preset: match preset {
                        AppliedLayoutPreset::EvenHorizontal => LayoutPreset::EvenHorizontal,
                        AppliedLayoutPreset::EvenVertical => LayoutPreset::EvenVertical,
                        AppliedLayoutPreset::Tiled => LayoutPreset::Tiled,
                        AppliedLayoutPreset::MainVertical => unreachable!("handled above"),
                    },
                })),
            }
        },
    },
    Leaf {
        name: "process-info",
        about: "Show pane process information",
        id: "cli:pane:process_info",
        output: Output::Json,
        arguments: PaneProcessInfoProjection::arguments,
        method: |matches| {
            let mut params = PaneProcessInfoProjection::from_matches(matches)?;
            params.pane_id = super::caller_target(
                matches,
                params.pane_id,
                crate::cli::target::caller_pane_id().as_deref(),
                false,
                false,
            )?;
            Ok(Method::PaneProcessInfo(params))
        },
    },
    leaf!(
        "neighbor",
        "Find a pane neighbor",
        "cli:pane:neighbor",
        Json,
        PaneNeighborProjection,
        PaneNeighbor
    ),
    Leaf {
        name: "edges",
        about: "Show pane edge information",
        id: "cli:pane:edges",
        output: Output::Json,
        arguments: PaneEdgesProjection::arguments,
        method: |matches| {
            let mut params = PaneEdgesProjection::from_matches(matches)?;
            params.pane_id = super::caller_target(
                matches,
                params.pane_id,
                crate::cli::target::caller_pane_id().as_deref(),
                false,
                false,
            )?;
            Ok(Method::PaneEdges(params))
        },
    },
    leaf!(
        "focus",
        "Focus a neighboring pane",
        "cli:pane:focus",
        Json,
        PaneFocusProjection,
        PaneFocusDirection
    ),
    leaf!(
        "resize",
        "Resize a pane split",
        "cli:pane:resize",
        Json,
        PaneResizeProjection,
        PaneResize
    ),
    leaf!(
        "zoom",
        "Toggle or set pane zoom",
        "cli:pane:zoom",
        Json,
        PaneZoomProjection,
        PaneZoom
    ),
    Leaf {
        name: "read",
        about: "Read pane terminal output",
        id: "cli:pane:read",
        output: Output::Read,
        arguments: PaneReadProjection::arguments,
        method: |matches| {
            let mut params = PaneReadProjection::from_matches(matches)?;
            if matches.get_flag("raw")
                && matches.index_of("raw") > super::last_index(matches, &["format", "ansi"])
            {
                params.format = ReadFormat::Ansi;
            }
            Ok(Method::PaneRead(params))
        },
    },
    leaf!(
        "rename",
        "Rename a pane",
        "cli:pane:rename",
        Json,
        PaneRenameProjection,
        PaneRename
    ),
    Leaf {
        name: "input",
        about: "Set pane input routing",
        id: "cli:pane:input:set",
        output: Output::Json,
        arguments: PaneInputProjection::arguments,
        method: |matches| {
            let mut params = PaneInputProjection::from_matches(matches)?;
            if matches.get_flag("current") {
                params.pane_id = crate::cli::target::caller_pane_id()
                    .map(|value| crate::cli::normalize_pane_id(&value))
                    .ok_or_else(|| ParseError::Usage("--current requires HERDR_PANE_ID".into()))?;
            }
            Ok(Method::PaneInputSet(params))
        },
    },
    Leaf {
        name: "split",
        about: "Split a pane",
        id: "cli:pane:split",
        output: Output::Json,
        arguments: PaneSplitProjection::arguments,
        method: |matches| {
            let mut params = PaneSplitProjection::from_matches(matches)?;
            params.target_pane_id = super::caller_target(
                matches,
                params.target_pane_id,
                crate::cli::target::caller_pane_id().as_deref(),
                true,
                true,
            )?;
            Ok(Method::PaneSplit(params))
        },
    },
    Leaf {
        name: "swap",
        about: "Swap panes",
        id: "cli:pane:swap",
        output: Output::Json,
        arguments: PaneSwapProjection::arguments,
        method: super::swap,
    },
    Leaf {
        name: "move",
        about: "Move a pane",
        id: "cli:pane:move",
        output: Output::Json,
        arguments: PaneMoveProjection::arguments,
        method: super::move_pane,
    },
    leaf!(
        "close",
        "Close a pane",
        "cli:pane:close",
        Json,
        PaneCloseProjection,
        PaneClose
    ),
    leaf!(
        "send-text",
        "Send literal text to a pane",
        "cli:request",
        Quiet,
        PaneSendTextProjection,
        PaneSendText
    ),
    leaf!(
        "send-keys",
        "Send key presses to a pane",
        "cli:request",
        Quiet,
        PaneSendKeysProjection,
        PaneSendKeys
    ),
    leaf!(
        "wait-output",
        "Wait for matching pane output",
        "cli:pane:wait-output",
        Json,
        PaneWaitProjection,
        PaneWaitForOutput
    ),
    leaf!(
        "run",
        "Run a command in a pane",
        "cli:request",
        Quiet,
        PaneRunProjection,
        PaneSendInput
    ),
    Leaf {
        name: "report-agent",
        about: "Report pane agent lifecycle state",
        id: "cli:request",
        output: Output::Quiet,
        arguments: PaneReportAgentProjection::arguments,
        method: |matches| {
            let mut params = PaneReportAgentProjection::from_matches(matches)?;
            params.source = super::source(params.source)?;
            Ok(Method::PaneReportAgent(params))
        },
    },
    Leaf {
        name: "report-agent-session",
        about: "Report pane agent session identity",
        id: "cli:request",
        output: Output::Quiet,
        arguments: PaneReportSessionProjection::arguments,
        method: |matches| {
            let mut params = PaneReportSessionProjection::from_matches(matches)?;
            params.source = super::source(params.source)?;
            Ok(Method::PaneReportAgentSession(params))
        },
    },
    Leaf {
        name: "release-agent",
        about: "Release pane agent lifecycle authority",
        id: "cli:request",
        output: Output::Quiet,
        arguments: PaneReleaseProjection::arguments,
        method: |matches| {
            let mut params = PaneReleaseProjection::from_matches(matches)?;
            params.source = super::source(params.source)?;
            Ok(Method::PaneReleaseAgent(params))
        },
    },
    Leaf {
        name: "report-metadata",
        about: "Report display-only pane metadata",
        id: "cli:request",
        output: Output::Quiet,
        arguments: PaneMetadataProjection::arguments,
        method: super::metadata,
    },
];

pub(super) fn command() -> Command {
    Command::new("pane")
        .about("Control terminal panes")
        .subcommands(crate::cli::fork_help::ordered(
            LEAVES.iter().map(Leaf::command),
            &[
                ("sync", "zoom", true),
                ("clear", "close", false),
                ("respawn", "close", true),
                ("report-hint", "report-metadata", true),
                ("balance", "layout", true),
            ],
        ))
}

#[cfg(test)]
mod choice_tests {
    use crate::cli::projection::assert_choices_cover_api_enum;

    #[test]
    fn pane_choices_cover_every_api_value() {
        assert_choices_cover_api_enum(super::DIRECTIONS);
        assert_choices_cover_api_enum(super::SPLITS);
        assert_choices_cover_api_enum(super::RIGHT_CLICK);
        assert_choices_cover_api_enum(super::STATES);
    }
}

pub(crate) fn sync_mode() -> Field<SyncMode> {
    Field::new(SyncMode::Toggle)
        .input(
            Input::flag("toggle", |slot, _| {
                *slot = SyncMode::Toggle;
                Ok(())
            })
            .configure(|arg| arg.conflicts_with_all(["on", "off"])),
        )
        .input(
            Input::flag("on", |slot, _| {
                *slot = SyncMode::On;
                Ok(())
            })
            .configure(|arg| arg.conflicts_with_all(["off", "toggle"])),
        )
        .input(
            Input::flag("off", |slot, _| {
                *slot = SyncMode::Off;
                Ok(())
            })
            .configure(|arg| arg.conflicts_with_all(["on", "toggle"])),
        )
}
fn validate_sync_mode(matches: &ArgMatches) -> Result<(), ParseError> {
    for name in ["on", "off", "toggle"] {
        if matches
            .indices_of(name)
            .is_some_and(|indices| indices.len() > 1)
        {
            return Err(ParseError::Usage(
                "provide only one of --toggle, --on, or --off".into(),
            ));
        }
    }
    Ok(())
}
fn clear_target() -> Field<String> {
    Field::new(crate::cli::target::caller_pane_id().unwrap_or_default())
        .input(pane_id().configure(|arg| arg.required(false)))
        .input(text("pane", "ID"))
        .input(Input::flag("current", |slot, _| {
            *slot = crate::cli::target::caller_pane_id().unwrap_or_default();
            Ok(())
        }))
        .validate(|value| {
            if value.is_empty() {
                Err(ParseError::Usage(
                    "no pane specified: pass <pane_id>, or use --current inside a herdr pane"
                        .into(),
                ))
            } else {
                Ok(())
            }
        })
}
fn layout_preset(value: &str) -> Result<AppliedLayoutPreset, ParseError> {
    match value {
        "even-h" | "even-horizontal" => Ok(AppliedLayoutPreset::EvenHorizontal),
        "even-v" | "even-vertical" => Ok(AppliedLayoutPreset::EvenVertical),
        "main-v" | "main-vertical" => Ok(AppliedLayoutPreset::MainVertical),
        "tiled" => Ok(AppliedLayoutPreset::Tiled),
        _ => Err(ParseError::Usage(format!("unknown layout preset: {value}"))),
    }
}
cli_projection! { pub(crate) PaneClearScrollbackProjection for PaneTarget {
    pane_id => clear_target(),
} }
cli_projection! { pub(crate) PaneRedrawProjection for PaneRedrawParams {
    pane_id => Field::new(None::<String>).input(Input::value("pane", "PANE_ID", |slot, value| { *slot = Some(crate::cli::normalize_pane_id(value)); Ok(()) })),
} }
cli_projection! { pub(crate) PaneScrollToBottomProjection for PaneTarget {
    pane_id => Field::new(String::new()).input(pane_id().value_name("target")),
} }
cli_projection! { pub(crate) PaneMarkSeenProjection for PaneMarkSeenParams {
    workspace_id => Field::new(None::<String>).input(Input::value("workspace", "WORKSPACE_ID", |slot, value| { *slot = Some(crate::cli::normalize_workspace_id(value)); Ok(()) })),
} }
cli_projection! { pub(crate) PaneRespawnProjection for PaneRespawnParams {
    pane_id => Field::new(String::new()).input(pane_id().value_name("pane_id")),
    force => Field::new(false).input(boolean("force", true)),
} }
cli_projection! { pub(crate) PaneSyncProjection for PaneSyncParams {
    pane_id => target(true),
    mode => sync_mode(),
} }
cli_projection! { pub(crate) LayoutBalanceProjection for LayoutBalanceParams {
    tab_id => Field::new(None::<String>), pane_id => target(false),
} }
cli_projection! { pub(crate) LayoutApplyPresetProjection for LayoutApplyPresetParams {
    tab_id => Field::new(None::<String>), pane_id => target(false),
    preset => Field::new(AppliedLayoutPreset::Tiled).input(Input::value("preset", "PRESET", |slot, value| { *slot = layout_preset(value)?; Ok(()) })
        .configure(|arg| arg.visible_alias("set").display_order(0).value_parser(["even-horizontal", "even-h", "even-vertical", "even-v", "tiled", "main-vertical", "main-v"]))),
} }
cli_projection! { pub(crate) PaneReportHintProjection for PaneReportHintParams {
    pane_id => Field::new(String::new()).input(pane_id()),
    source => Field::new(String::new()).input(source()),
    agent => Field::new(String::new()).input(text("agent", "LABEL").required()),
    kind => Field::new(None::<AgentHintKind>).input(Input::value("kind", "question|permission", |slot, value| {
        *slot = Some(match value { "question" => AgentHintKind::Question, "permission" => AgentHintKind::Permission,
            _ => return Err(ParseError::Usage(format!("unknown hint kind: {value}"))), }); Ok(())
    }).configure(|arg| arg.conflicts_with("clear").hide_possible_values(true).value_parser(crate::cli::fork_help::Values(crate::cli::fork_help::HINT_KINDS)))),
    id => Field::new(None).input(optional_text("id", "ID")),
    ttl_ms => Field::new(None).input(number("ttl-ms", "N")),
    clear => Field::new(false).input(boolean("clear", true)),
    seq => Field::new(None).input(number("seq", "N")),
} }
