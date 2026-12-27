use bytes::Bytes;

use super::responses::{encode_error, encode_success};
use crate::api::schema::{PaneScrollApplicationParams, PaneTarget, ResponseResult};
use crate::app::scrolled_view::ScrolledView;
use crate::app::App;

impl App {
    /// `pane.scroll_to_bottom` (fork issue 619). The application gets its
    /// bottom key only while its screen shows that it is scrolled up, so a
    /// view that is at its bottom gets no input.
    pub(super) fn handle_pane_scroll_to_bottom(
        &mut self,
        id: String,
        target: PaneTarget,
    ) -> String {
        let Ok(resolved) = self.resolve_terminal_target(&target.pane_id) else {
            return encode_error(id, "pane_not_found", "pane not found");
        };
        let terminal = self.state.terminals.get(resolved.terminal_id.as_str());
        let runtime = self.state.runtime_for_pane_in_workspace(
            &self.terminal_runtimes,
            resolved.ws_idx,
            resolved.pane_id,
        );
        let (Some(terminal), Some(runtime)) = (terminal, runtime) else {
            return encode_error(id, "pane_not_found", "pane not found");
        };
        let view = ScrolledView::of(terminal, runtime);
        if let Some(view) = view {
            if let Err(err) = view.scroll_to_bottom(runtime) {
                return encode_error(id, "pane_scroll_failed", err);
            }
        }
        encode_success(
            id,
            ResponseResult::PaneScrolledToBottom {
                was_scrolled_up: view.is_some(),
            },
        )
    }

    pub(super) fn handle_pane_scroll_application(
        &mut self,
        id: String,
        params: PaneScrollApplicationParams,
    ) -> String {
        if !(1..=64).contains(&params.count) {
            return encode_error(
                id,
                "invalid_params",
                "scroll count must be between 1 and 64",
            );
        }
        let Some((workspace_index, pane_id)) = self.parse_pane_id(&params.pane_id) else {
            return encode_error(id, "pane_not_found", "pane not found");
        };
        let Some(runtime) = self.state.runtime_for_pane_in_workspace(
            &self.terminal_runtimes,
            workspace_index,
            pane_id,
        ) else {
            return encode_error(id, "pane_not_found", "pane not found");
        };
        let Some(bytes) = runtime.encode_application_scroll(params.intent, params.count) else {
            return encode_error(
                id,
                "pane_scroll_failed",
                "application scroll encoding unavailable",
            );
        };
        // Lost alternate screen or unsupported wheel routing is an intentional
        // no-op. Neither can fall back to host scrollback or typed sync input.
        if !bytes.is_empty() {
            if let Err(err) = runtime.try_send_bytes(Bytes::from(bytes)) {
                return encode_error(id, "pane_scroll_failed", err.to_string());
            }
        }
        encode_success(id, ResponseResult::Ok {})
    }
}
