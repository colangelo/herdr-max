use crate::api::schema::{
    IntegrationInfo, IntegrationInstallResult, IntegrationState, IntegrationUninstallResult,
    ResponseResult,
};
use crate::app::App;

use super::responses::{encode_error, encode_success};

impl App {
    pub(super) fn handle_integration_list(&mut self, id: String) -> String {
        // Keep the server's snapshot in step with what the list shows, so the
        // update badge clears once an integration was updated elsewhere.
        self.state.integration_recommendations = crate::integration::integration_recommendations();
        let integrations = self
            .state
            .integration_recommendations
            .iter()
            .map(|recommendation| IntegrationInfo {
                target: recommendation.target,
                label: recommendation.label.to_owned(),
                command: recommendation.command.to_owned(),
                available: recommendation.available,
                state: match recommendation.state {
                    crate::integration::IntegrationStatusKind::NotInstalled => {
                        IntegrationState::NotInstalled
                    }
                    crate::integration::IntegrationStatusKind::Current => IntegrationState::Current,
                    crate::integration::IntegrationStatusKind::Outdated => {
                        IntegrationState::Outdated
                    }
                },
            })
            .collect();
        encode_success(id, ResponseResult::IntegrationList { integrations })
    }

    pub(super) fn handle_integration_install(
        &mut self,
        id: String,
        params: crate::api::schema::IntegrationInstallParams,
    ) -> String {
        let target = params.target;
        let messages = match crate::integration::install_target(target) {
            Ok(messages) => messages,
            Err(err) => return encode_error(id, "integration_install_failed", err.to_string()),
        };
        self.state.integration_recommendations = crate::integration::integration_recommendations();

        encode_success(
            id,
            ResponseResult::IntegrationInstall {
                target,
                details: IntegrationInstallResult { messages },
            },
        )
    }

    pub(super) fn handle_integration_uninstall(
        &mut self,
        id: String,
        params: crate::api::schema::IntegrationUninstallParams,
    ) -> String {
        let target = params.target;
        let messages = match crate::integration::uninstall_target(target) {
            Ok(messages) => messages,
            Err(err) => return encode_error(id, "integration_uninstall_failed", err.to_string()),
        };
        self.state.integration_recommendations = crate::integration::integration_recommendations();

        encode_success(
            id,
            ResponseResult::IntegrationUninstall {
                target,
                details: IntegrationUninstallResult { messages },
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::api::schema::{
        ErrorResponse, IntegrationInstallParams, IntegrationTarget, IntegrationUninstallParams,
        SuccessResponse,
    };
    use crate::config::Config;
    use crate::integration::IntegrationStatusKind;

    const PI_ENV: &str = "PI_CODING_AGENT_DIR";

    /// Points the Pi integration at a scratch agent directory for the test and
    /// puts the environment back afterwards, so no test touches a real home.
    struct ScratchPi {
        _lock: Box<dyn std::any::Any>,
        base: PathBuf,
        previous: Option<std::ffi::OsString>,
    }

    impl ScratchPi {
        fn new(name: &str) -> Self {
            let lock: Box<dyn std::any::Any> = Box::new(crate::integration::integration_env_lock());
            let previous = std::env::var_os(PI_ENV);
            let base = std::env::temp_dir().join(format!(
                "herdr-api-integration-{name}-{}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&base);
            std::fs::create_dir_all(&base).unwrap();
            std::env::set_var(PI_ENV, base.join("agent"));
            Self {
                _lock: lock,
                base,
                previous,
            }
        }

        fn agent_dir(&self) -> PathBuf {
            self.base.join("agent")
        }

        fn extension_file(&self) -> PathBuf {
            self.agent_dir()
                .join("extensions")
                .join("herdr-agent-state.ts")
        }
    }

    impl Drop for ScratchPi {
        fn drop(&mut self) {
            match self.previous.take() {
                Some(value) => std::env::set_var(PI_ENV, value),
                None => std::env::remove_var(PI_ENV),
            }
            let _ = std::fs::remove_dir_all(&self.base);
        }
    }

    fn test_app() -> App {
        let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
        let mut app = App::new(
            &Config::default(),
            crate::app::AppPolicy::TEST,
            None,
            api_rx,
            crate::api::EventHub::default(),
        );
        // A stale, empty snapshot: only a handler that refreshes it changes it.
        app.state.integration_recommendations = Vec::new();
        app
    }

    fn install(app: &mut App) -> String {
        app.handle_integration_install(
            "req".into(),
            IntegrationInstallParams {
                target: IntegrationTarget::Pi,
            },
        )
    }

    fn uninstall(app: &mut App) -> String {
        app.handle_integration_uninstall(
            "req".into(),
            IntegrationUninstallParams {
                target: IntegrationTarget::Pi,
            },
        )
    }

    fn pi_state(app: &App) -> Option<IntegrationStatusKind> {
        app.state
            .integration_recommendations
            .iter()
            .find(|recommendation| recommendation.target == IntegrationTarget::Pi)
            .map(|recommendation| recommendation.state)
    }

    fn messages_of(response: &str) -> Vec<String> {
        let success: SuccessResponse = serde_json::from_str(response).unwrap();
        match success.result {
            ResponseResult::IntegrationInstall { details, .. } => details.messages,
            ResponseResult::IntegrationUninstall { details, .. } => details.messages,
            other => panic!("expected an integration result, got {other:?}"),
        }
    }

    #[test]
    fn integration_install_writes_the_extension_and_refreshes_recommendations() {
        let scratch = ScratchPi::new("install");
        std::fs::create_dir_all(scratch.agent_dir()).unwrap();
        let mut app = test_app();

        let response = install(&mut app);

        let messages = messages_of(&response);
        assert!(
            messages.iter().any(|message| message.contains("pi")),
            "{messages:?}"
        );
        assert!(scratch.extension_file().is_file());
        assert_eq!(pi_state(&app), Some(IntegrationStatusKind::Current));
    }

    #[test]
    fn integration_list_refreshes_a_stale_snapshot() {
        let scratch = ScratchPi::new("list");
        std::fs::create_dir_all(scratch.agent_dir()).unwrap();
        let mut app = test_app();
        install(&mut app);
        app.state.integration_recommendations = Vec::new();

        app.handle_integration_list("req".into());

        assert_eq!(pi_state(&app), Some(IntegrationStatusKind::Current));
    }

    #[test]
    fn integration_install_failure_reports_the_code_and_leaves_state_untouched() {
        // The agent directory does not exist, so there is nothing to install into.
        let _scratch = ScratchPi::new("install-fails");
        let mut app = test_app();

        let response = install(&mut app);

        let error: ErrorResponse = serde_json::from_str(&response).unwrap();
        assert_eq!(error.error.code, "integration_install_failed");
        assert!(app.state.integration_recommendations.is_empty());
    }

    #[test]
    fn integration_uninstall_removes_the_extension_and_refreshes_recommendations() {
        let scratch = ScratchPi::new("uninstall");
        std::fs::create_dir_all(scratch.agent_dir()).unwrap();
        let mut app = test_app();
        install(&mut app);
        assert!(scratch.extension_file().is_file());

        let response = uninstall(&mut app);

        let messages = messages_of(&response);
        assert!(
            messages.iter().any(|message| message.contains("removed")),
            "{messages:?}"
        );
        assert!(!scratch.extension_file().exists());
        assert_eq!(pi_state(&app), Some(IntegrationStatusKind::NotInstalled));
    }

    #[test]
    fn integration_uninstall_of_a_missing_install_succeeds_and_says_nothing_was_found() {
        let scratch = ScratchPi::new("uninstall-missing");
        std::fs::create_dir_all(scratch.agent_dir()).unwrap();
        let mut app = test_app();

        let response = uninstall(&mut app);

        let messages = messages_of(&response);
        assert!(
            messages.iter().any(|message| message.contains("no pi")),
            "{messages:?}"
        );
        assert_eq!(pi_state(&app), Some(IntegrationStatusKind::NotInstalled));
    }

    #[test]
    fn integration_uninstall_failure_reports_the_code_and_leaves_state_untouched() {
        let scratch = ScratchPi::new("uninstall-fails");
        // A directory where the extension file belongs cannot be removed as a file.
        std::fs::create_dir_all(scratch.extension_file()).unwrap();
        let mut app = test_app();

        let response = uninstall(&mut app);

        let error: ErrorResponse = serde_json::from_str(&response).unwrap();
        assert_eq!(error.error.code, "integration_uninstall_failed");
        assert!(app.state.integration_recommendations.is_empty());
    }
}
