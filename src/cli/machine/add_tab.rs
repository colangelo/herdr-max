//! The tab in which `herdr machine add` asks what the add-machine form cannot (fork
//! issue 653). It is opened over the local API, as any script would, and not over the
//! connection of the window: that one takes no commands to run.

use std::io;
use std::time::Duration;

use crate::api::client::{parse_response_value, ApiClient};
use crate::api::schema::{LayoutApplyParams, LayoutNode, LayoutPane, Method, Request};
use crate::client::endpoint::NewMachine;

/// Set in that tab.
pub(super) const ADD_MACHINE_TAB_ENV_VAR: &str = "HERDR_ADD_MACHINE_TAB";
const TAB_TIMEOUT: Duration = Duration::from_secs(5);

/// The arguments of the interactive command. They reach it as they are: no shell
/// reads them.
pub(crate) fn interactive_arguments(machine: &NewMachine) -> Vec<String> {
    [
        "machine",
        "add",
        &machine.target,
        "--label",
        &machine.label,
        "--remote-session",
        &machine.session,
    ]
    .map(str::to_owned)
    .into()
}

fn tab_request(program: String, machine: &NewMachine, workspace_id: Option<String>) -> Request {
    let command = std::iter::once(program)
        .chain(interactive_arguments(machine))
        .collect();
    Request {
        id: "client:add-machine".into(),
        method: Method::LayoutApply(LayoutApplyParams {
            workspace_id,
            tab_id: None,
            tab_label: Some(format!("add {}", machine.label)),
            // The form goes there, also from a window on another machine.
            focus: false,
            root: LayoutNode::Pane {
                pane: LayoutPane {
                    command: Some(command),
                    env: [(ADD_MACHINE_TAB_ENV_VAR.to_owned(), "1".to_owned())].into(),
                    ..LayoutPane::default()
                },
            },
        }),
    }
}

pub(crate) fn open_add_machine_tab(
    machine: &NewMachine,
    workspace_id: Option<String>,
) -> Result<String, String> {
    // The address is the first thing after `add`, and must not be read as an option.
    crate::remote::validate_remote_target(&machine.target)?;
    let program = crate::platform::launch_executable()
        .and_then(|path| {
            let path = path.into_os_string().into_string();
            path.map_err(|_| io::Error::other("the path of this program is not text"))
        })
        .map_err(|error| error.to_string())?;
    let request = tab_request(program, machine, workspace_id);
    let response = ApiClient::local()
        .request_value_with_timeout(&request, TAB_TIMEOUT)
        .and_then(parse_response_value)
        .map_err(|error| error.to_string())?;
    match response.result {
        crate::api::schema::ResponseResult::LayoutApply { layout } => Ok(layout.tab_id),
        _ => Err("the server gave another answer".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn studio() -> NewMachine {
        NewMachine {
            target: "dev@studio".into(),
            label: "it's; $(mine)".into(),
            session: "agents".into(),
        }
    }

    #[test]
    fn the_tab_runs_the_command_without_a_shell() {
        let request = tab_request("/opt/herdr".into(), &studio(), Some("ws_1".into()));
        let Method::LayoutApply(params) = request.method else {
            panic!("another method");
        };
        assert_eq!(params.workspace_id.as_deref(), Some("ws_1"));
        assert!(params.tab_id.is_none() && !params.focus);
        let LayoutNode::Pane { pane } = params.root else {
            panic!("more than one pane");
        };
        assert_eq!(
            pane.command.unwrap(),
            [
                "/opt/herdr",
                "machine",
                "add",
                "dev@studio",
                "--label",
                "it's; $(mine)",
                "--remote-session",
                "agents"
            ]
        );
        assert!(pane.env.contains_key(ADD_MACHINE_TAB_ENV_VAR));
    }

    #[test]
    fn an_address_that_is_an_option_opens_no_tab() {
        let mut machine = studio();
        machine.target = "--core".into();
        assert!(open_add_machine_tab(&machine, None).is_err());
    }
}
