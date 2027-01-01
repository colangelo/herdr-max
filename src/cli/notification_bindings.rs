use clap::Command;

use crate::api::schema::common::NotificationShowProjection;
use crate::api::schema::{EmptyParams, Method, NotificationMarkSeenParams, Request};

use super::super::projection::{self, Leaf, ParseError};

const LEAVES: &[Leaf] = &[
    Leaf {
        name: "show",
        about: "Show a notification",
        id: "cli:notification:show",
        arguments: NotificationShowProjection::arguments,
        method: |matches| {
            NotificationShowProjection::from_matches(matches).map(Method::NotificationShow)
        },
    },
    Leaf {
        name: "list",
        about: "List the notification log",
        id: "cli:notification:list",
        arguments: json_option,
        method: |_| Ok(Method::NotificationList(EmptyParams::default())),
    },
    Leaf {
        name: "read",
        about: "Mark a notification read, or all of them",
        id: "cli:notification:read",
        arguments: || {
            let mut arguments = json_option();
            arguments.push(
                clap::Arg::new("id")
                    .value_name("ID")
                    .value_parser(clap::value_parser!(u64))
                    .help("Its number in the list; without one, all of them"),
            );
            arguments
        },
        method: |matches| {
            Ok(Method::NotificationMarkSeen(NotificationMarkSeenParams {
                id: matches.get_one::<u64>("id").copied(),
            }))
        },
    },
    Leaf {
        name: "clear",
        about: "Clear the notification log",
        id: "cli:notification:clear",
        arguments: json_option,
        method: |_| Ok(Method::NotificationClear(EmptyParams::default())),
    },
];
fn json_option() -> Vec<clap::Arg> {
    vec![clap::Arg::new("json")
        .long("json")
        .action(clap::ArgAction::SetTrue)]
}
pub(crate) fn command() -> Command {
    Command::new("notification")
        .about("Show and list Herdr notifications")
        .subcommand_required(true)
        .subcommands(crate::cli::fork_help::ordered(
            LEAVES.iter().map(Leaf::command),
            &[
                ("list", "show", false),
                ("read", "list", false),
                ("clear", "read", true),
            ],
        ))
}

pub(crate) fn request(args: &[String]) -> Result<Request, ParseError> {
    // A bare `help` title historically asks for usage instead of showing a notification.
    // The title is a verbatim slot, so route through the help subcommand.
    let help_args;
    let args = match args {
        [show, title, ..] if show == "show" && title == "help" => {
            help_args = ["help".to_owned(), show.clone()];
            &help_args[..]
        }
        _ => args,
    };
    projection::group_request(command(), LEAVES, args)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Request, ParseError> {
        request(&args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>())
    }

    #[test]
    fn notification_projection_preserves_request_literals_and_last_wins() {
        for (args, expected) in [
            (
                vec!["show", "build failed"],
                serde_json::json!({"id":"cli:notification:show", "method":"notification.show", "params":{"title":"build failed"}}),
            ),
            (
                vec![
                    "show",
                    "--literal-title",
                    "--body",
                    "first",
                    "--body",
                    "--literal-body",
                    "--position",
                    "bottom-left",
                    "--position",
                    "top-right",
                    "--sound",
                    "done",
                    "--sound",
                    "request",
                ],
                serde_json::json!({"id":"cli:notification:show", "method":"notification.show", "params":{"title":"--literal-title", "body":"--literal-body", "position":"top-right", "sound":"request"}}),
            ),
            (
                vec!["show", "title", "--sound=none"],
                serde_json::json!({"id":"cli:notification:show", "method":"notification.show", "params":{"title":"title"}}),
            ),
        ] {
            assert_eq!(
                serde_json::to_value(parse(&args).unwrap()).unwrap(),
                expected
            );
        }
    }

    #[test]
    fn notification_projection_preserves_all_cli_enum_values() {
        for position in ["top-left", "top-right", "bottom-left", "bottom-right"] {
            assert_eq!(
                serde_json::to_value(parse(&["show", "title", "--position", position]).unwrap())
                    .unwrap()["params"]["position"],
                position
            );
        }
        for sound in ["done", "request"] {
            assert_eq!(
                serde_json::to_value(parse(&["show", "title", "--sound", sound]).unwrap()).unwrap()
                    ["params"]["sound"],
                sound
            );
        }
        command().debug_assert();
    }

    #[test]
    fn notification_projection_clap_validation_and_help_before_transport() {
        for args in [
            vec!["show"],
            vec!["show", "title", "extra"],
            vec!["show", "title", "--body"],
            vec!["show", "title", "--position", "top_right"],
            vec!["show", "title", "--sound", "DONE"],
        ] {
            assert!(matches!(parse(&args), Err(ParseError::Clap(error)) if error.exit_code() == 2));
        }
        assert!(
            matches!(parse(&["show", "title", "--help"]), Err(ParseError::Clap(error)) if error.exit_code() == 0)
        );
        assert_eq!(
            serde_json::to_value(parse(&["show", "title", "--sound=request"]).unwrap()).unwrap(),
            serde_json::json!({"id":"cli:notification:show", "method":"notification.show", "params":{"title":"title", "sound":"request"}})
        );
    }
}
