//! Preparing a machine for saving with nobody at the terminal: the checks of
//! `herdr machine add`, over an SSH that cannot ask. What a person has to settle is
//! named and left alone; nothing is installed, replaced or stopped here.

use super::*;

/// What only a person can settle, in a terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PersonNeeded {
    /// A password, or the passphrase of a key.
    Login,
    /// The host key is not known yet.
    HostKey,
    /// Herdr is not there.
    Install,
    /// The Herdr there cannot serve a saved machine.
    Update,
    /// Its running server cannot, and has to stop for that.
    Restart,
}

#[derive(Debug)]
pub(crate) enum UnattendedError {
    Person(PersonNeeded),
    Failed(io::Error),
}

impl From<io::Error> for UnattendedError {
    fn from(error: io::Error) -> Self {
        let message = error.to_string();
        let lower = message.to_ascii_lowercase();
        // ssh refuses a changed key in a terminal too.
        let changed = lower.contains("remote host identification has changed");
        if lower.contains("host key verification failed") && !changed {
            Self::Person(PersonNeeded::HostKey)
        } else if ssh_error_requires_authentication(&message) {
            Self::Person(PersonNeeded::Login)
        } else {
            Self::Failed(error)
        }
    }
}

/// Connects, finds a Herdr that fits, and starts its server when none runs. Calls
/// `connected` once the login worked. `cancelled` ends it at any point.
pub(crate) fn prepare_saved_ssh_unattended(
    target: &str,
    session: &str,
    cancelled: Arc<AtomicBool>,
    connected: impl FnOnce(),
) -> Result<Option<crate::client::endpoint::SshMachineMetadata>, UnattendedError> {
    let invalid = |error| io::Error::new(io::ErrorKind::InvalidInput, error);
    validate_remote_target(target).map_err(invalid)?;
    crate::session::validate_name(session).map_err(invalid)?;
    let mut ssh = RemoteSsh::new_noninteractive(target.to_owned());
    ssh.session_name = session.to_owned();
    ssh.cancelled = cancelled;
    ssh.prepare_shared_transport()?;
    let platform = detect_remote_platform(&ssh)?.platform;
    connected();
    let candidates = remote_binary_candidates(&ssh, &RemoteHerdr::for_platform(platform))?;
    if candidates.is_empty() {
        return Err(UnattendedError::Person(PersonNeeded::Install));
    }
    let Some(remote_herdr) = first_fitting_remote_herdr(&ssh, candidates)? else {
        return Err(UnattendedError::Person(PersonNeeded::Update));
    };
    if let RemoteServerStatus::Running {
        endpoint_protocol_generation,
        surface_interest,
        health_check,
        detached_server_daemon,
        ..
    } = remote_server_status(&ssh, &remote_herdr, true)?
    {
        let restart = remote_server_restart_reason(
            endpoint_protocol_generation,
            detached_server_daemon,
            true,
            surface_interest,
            health_check,
        );
        if restart.is_some() {
            return Err(UnattendedError::Person(PersonNeeded::Restart));
        }
    }
    Ok(start_saved_server(&ssh, &remote_herdr, session)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_login_and_an_unknown_host_need_a_person_and_a_changed_key_does_not() {
        let of = |message: &str| match UnattendedError::from(io::Error::other(message)) {
            UnattendedError::Person(needed) => Some(needed),
            UnattendedError::Failed(_) => None,
        };
        for (message, needed) in [
            (
                "remote platform detection failed: dev@studio: Permission denied (publickey,password).",
                Some(PersonNeeded::Login),
            ),
            (
                "No ED25519 host key is known for studio and you have requested strict checking.\nHost key verification failed.",
                Some(PersonNeeded::HostKey),
            ),
            (
                "WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!\nHost key verification failed.",
                None,
            ),
            ("ssh: Could not resolve hostname studio", None),
            ("noninteractive SSH command timed out", None),
        ] {
            assert_eq!(of(message), needed, "{message}");
        }
    }

    #[test]
    fn a_wrong_target_or_session_starts_no_ssh() {
        for (target, session) in [("-oProxyCommand=x", "default"), ("studio", "a/b")] {
            let result = prepare_saved_ssh_unattended(
                target,
                session,
                Arc::new(AtomicBool::new(false)),
                || panic!("connected"),
            );
            assert!(
                matches!(&result, Err(UnattendedError::Failed(error)) if error.kind() == io::ErrorKind::InvalidInput),
                "{result:?}"
            );
        }
    }

    #[test]
    fn a_cancelled_one_starts_no_ssh() {
        let result = prepare_saved_ssh_unattended(
            "studio.invalid",
            "default",
            Arc::new(AtomicBool::new(true)),
            || panic!("connected"),
        );
        assert!(matches!(result, Err(UnattendedError::Failed(_))));
    }

    /// Stands in for ssh: another machine whose Herdr is as the file `there` says. It
    /// writes down its arguments and the scripts it gets.
    #[cfg(unix)]
    const SSH: &str = r#"#!/bin/sh
root=${0%/*}
printf '%s\n' "$*" >>"$root/arguments"
case "$*" in
    *' -G '*) exit 0 ;;
    *'/bin/sh -s') script=$(cat) ;;
    *) script=$* ;;
esac
printf '%s\n' "$script" >>"$root/scripts"
there=$(cat "$root/there")
if [ "$there" = locked ]; then echo 'dev@studio: Permission denied (publickey).' >&2; exit 255; fi
printf '\n%s\n' 'herdr-remote-output-ready:1'
case "$script" in
    *'uname -s'*) echo Linux; echo x86_64 ;;
    *'version='*) if [ "$there" != missing ]; then echo /home/dev/.local/bin/herdr; fi ;;
    *'command -v'*) exit 1 ;;
    *'status client --json'*) if [ "$there" = old ]; then echo '{"version":"0.1.0"}'; else cat "$root/client"; fi ;;
    *'status server --json'*) echo '{"running":true,"version":"0.1.0","capabilities":{"live_handoff":true}}' ;;
    *) exit 1 ;;
esac
"#;

    #[cfg(unix)]
    #[test]
    fn what_is_missing_there_is_named_and_not_changed() {
        use std::os::unix::fs::PermissionsExt as _;
        let _lock = crate::config::test_config_env_lock().lock().unwrap();
        let root = std::env::temp_dir().join(format!("herdr-unattended-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("ssh"), SSH).unwrap();
        fs::set_permissions(root.join("ssh"), fs::Permissions::from_mode(0o700)).unwrap();
        let client = serde_json::json!({
            "version": "0.1.0",
            "endpoint_protocol_generation": crate::protocol::endpoint::ENDPOINT_PROTOCOL_GENERATION,
            "endpoint_capabilities": [
                crate::protocol::endpoint::SURFACE_INTEREST_CAPABILITY,
                crate::protocol::endpoint::PRESENTATION_EFFECTS_FENCE_CAPABILITY,
                crate::protocol::endpoint::HEALTH_CHECK_CAPABILITY,
            ],
        });
        fs::write(root.join("client"), format!("{client}\n")).unwrap();
        let path = std::env::var_os("PATH").unwrap_or_default();
        let paths = std::iter::once(root.clone()).chain(std::env::split_paths(&path));
        std::env::set_var("PATH", std::env::join_paths(paths).unwrap());
        let mut found = Vec::new();
        for there in ["locked", "missing", "old", "stale"] {
            fs::write(root.join("there"), there).unwrap();
            let connected = std::cell::Cell::new(false);
            let result = prepare_saved_ssh_unattended(
                "dev@studio",
                "default",
                Arc::new(AtomicBool::new(false)),
                || connected.set(true),
            );
            match result {
                Err(UnattendedError::Person(needed)) => found.push((needed, connected.get())),
                other => panic!("{there}: {other:?}"),
            }
        }
        std::env::set_var("PATH", path);
        let arguments = fs::read_to_string(root.join("arguments")).unwrap();
        let scripts = fs::read_to_string(root.join("scripts")).unwrap();
        let _ = fs::remove_dir_all(&root);
        assert_eq!(
            found,
            [
                (PersonNeeded::Login, false),
                (PersonNeeded::Install, true),
                (PersonNeeded::Update, true),
                (PersonNeeded::Restart, true),
            ]
        );
        // The one that only reads the configuration logs in nowhere.
        let calls: Vec<_> = arguments.lines().filter(|c| c.contains(" -T ")).collect();
        assert!(calls.len() > 4, "{arguments}");
        for call in calls {
            assert!(call.contains("BatchMode=yes"), "{call}");
            assert!(call.contains("StrictHostKeyChecking=yes"), "{call}");
        }
        for change in [
            "mkdir",
            "chmod",
            "server stop",
            "live-handoff",
            "remote-client-bridge",
        ] {
            assert!(!scripts.contains(change), "{change}: {scripts}");
        }
    }
}
