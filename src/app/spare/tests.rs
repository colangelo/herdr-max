use super::*;
use crate::config::{ActionKeybinds, CustomCommandAction, CustomCommandKeybind};
use std::path::PathBuf;

/// One pane in a folder of its own, and a zsh setup that loads the hook in
/// its last line. The app ends every shell when it is dropped, so also when
/// a test fails.
struct Fixture {
    app: App,
    dir: PathBuf,
    binding: CustomCommandKeybind,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// `None` where there is no zsh: the test then proves nothing and passes.
fn fixture() -> Option<Fixture> {
    fixture_with("")
}

/// A shell setup with `setup` in front of the hook.
fn fixture_with(setup: &str) -> Option<Fixture> {
    let has_zsh = std::process::Command::new("zsh")
        .args(["-fc", ":"])
        .status()
        .is_ok_and(|status| status.success());
    if !has_zsh {
        eprintln!("skipped: no zsh");
        return None;
    }
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let dir = std::env::temp_dir().join(format!(
        "herdr-spare-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    std::fs::create_dir_all(dir.join("pane")).unwrap();
    let dir = dir.canonicalize().unwrap();
    std::fs::write(
        dir.join(".zshrc"),
        format!("PROMPT='P> '\nHISTSIZE=100\n{setup}\n[[ -z ${{HERDR_SPARE_HOOK-}} ]] || eval \"$HERDR_SPARE_HOOK\"\n"),
    )
    .unwrap();
    let command = format!("ZDOTDIR='{}' exec zsh -di", dir.display());
    let mut fixture = Fixture {
        app: app(),
        binding: binding(&command),
        dir,
    };
    let pane = fixture.dir.join("pane");
    fixture.stand_in(&pane);
    Some(fixture)
}

fn app() -> App {
    app_of("")
}

fn app_of(config: &str) -> App {
    let (_api_tx, api_rx) = tokio::sync::mpsc::unbounded_channel();
    let mut app = App::new(
        &toml::from_str(config).unwrap(),
        crate::app::AppPolicy::TEST,
        None,
        api_rx,
        crate::api::EventHub::default(),
    );
    app.state.workspaces = vec![crate::workspace::Workspace::test_new("spare")];
    app.state.ensure_test_terminals();
    app.state.active = Some(0);
    app
}

pub(crate) fn binding(command: &str) -> CustomCommandKeybind {
    CustomCommandKeybind {
        bindings: ActionKeybinds::prefix("t"),
        label: "prefix+t".into(),
        command: command.into(),
        action: CustomCommandAction::Popup,
        description: None,
        width: None,
        height: None,
        spare: true,
    }
}

pub(crate) async fn wait(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < deadline, "timed out: {what}");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

async fn wait_gone(pid: u32) {
    wait("the process ends", || {
        !crate::platform::process_running(pid)
    })
    .await;
}

impl Fixture {
    fn stand_in(&mut self, folder: &Path) {
        for terminal in self.app.state.terminals.values_mut() {
            terminal.cwd = folder.to_path_buf();
        }
    }

    fn press(&mut self) {
        let binding = self.binding.clone();
        self.app
            .execute_custom_command_binding(&binding, None)
            .expect("the key works");
    }

    /// A spare as an opening leaves one, once it sleeps.
    async fn ready_spare(&mut self) -> u32 {
        let pid = self.app.start_test_spare(&self.binding.command);
        self.wait_ready().await;
        pid
    }

    async fn wait_ready(&self) {
        wait(
            "the spare sleeps",
            || matches!(&self.app.spare, Some(Spare::Started(shell)) if shell.is_ready()),
        )
        .await;
    }

    fn reload(&mut self, config: &str) {
        let path = self.dir.join("config.toml");
        std::fs::write(&path, config).unwrap();
        let _guard = crate::config::test_config_env_lock().lock().unwrap();
        std::env::set_var(crate::config::CONFIG_PATH_ENV_VAR, &path);
        self.app.reload_config();
        std::env::remove_var(crate::config::CONFIG_PATH_ENV_VAR);
    }

    fn spare_pid(&self) -> Option<u32> {
        match &self.app.spare {
            Some(Spare::Started(shell)) => shell.runtime.child_pid(),
            _ => None,
        }
    }

    fn popup(&self) -> &TerminalRuntime {
        let popup = self.app.state.popup_pane.as_ref();
        let popup = popup.or(self.app.state.hidden_popup.as_ref());
        self.app
            .terminal_runtimes
            .get(&popup.expect("a popup").terminal_id)
            .expect("its runtime")
    }

    fn popup_pid(&self) -> u32 {
        self.popup().child_pid().expect("its shell")
    }

    /// Whether the key would end the popup now.
    fn alone(&self) -> bool {
        let state = &self.app.state;
        let popup = state.popup_pane.as_ref().or(state.hidden_popup.as_ref());
        self.app.popup_shell_is_alone(popup.expect("a popup"))
    }

    fn type_text(&self, text: &str) {
        self.popup()
            .try_send_bytes(text.to_owned().into())
            .expect("typed");
    }

    async fn wait_for(&self, text: &str) {
        wait(text, || self.popup().visible_text().contains(text)).await;
    }
}

#[tokio::test]
async fn the_spare_takes_the_folder_and_the_values_and_evaluates_nothing() {
    let Some(mut fixture) = fixture() else { return };
    let folder = fixture.dir.join("a $(touch evil) `touch evil` 'ü");
    std::fs::create_dir_all(&folder).unwrap();
    fixture.stand_in(&folder);
    let spare = fixture.ready_spare().await;

    fixture.press();

    assert_eq!(fixture.popup_pid(), spare, "the spare became the popup");
    assert_eq!(fixture.app.spare_terminal(PaneId::alloc()), None);
    // Typed at once, so behind the message in the same terminal.
    fixture.type_text(" print -r -- \"[$PWD|$HERDR_ACTIVE_PANE_CWD]\" > out\r");
    fixture.type_text(" print -r -- $HERDR_ACTIVE_PANE_ID ${HERDR_SPARE_HOOK-unset} >> out\r");
    fixture.type_text(" stty -a | grep -oE '[ -]echo ' >> out\r");
    fixture.type_text(" fc -l 1 >> out 2>&1; functions _herdr_spare >> out; print do\"\"ne\r");
    fixture.wait_for("done").await;
    let pane = fixture.app.state.workspaces[0].tabs[0].root_pane;
    let pane_id = fixture.app.public_pane_id(0, pane).unwrap();
    let folder = folder.display();
    let out = std::fs::read_to_string(format!("{folder}/out")).unwrap();
    let mut lines = out.lines();
    assert_eq!(lines.next(), Some(&*format!("[{folder}|{folder}]")));
    assert_eq!(lines.next(), Some(&*format!("{pane_id} unset")));
    assert_eq!(
        lines.next(),
        Some(" echo "),
        "a program shows what is typed"
    );
    let rest: Vec<_> = lines.collect();
    assert!(!rest.iter().any(|line| line.contains("cd ")), "{rest:?}");
    let screen = fixture.popup().recent_unwrapped_text(100);
    assert!(!screen.contains("cd "), "{screen}");
    assert!(!screen.contains("WORKSPACE_ID"), "{screen}");
    assert!(!Path::new(&format!("{folder}/evil")).exists());
    assert!(!std::env::home_dir().unwrap().join("evil").exists());
}

#[test]
fn a_folder_the_terminal_line_cannot_carry_gives_no_message() {
    let env = [
        ("HERDR_ACTIVE_PANE_ID".to_owned(), "w1:p1".to_owned()),
        ("HERDR_ACTIVE_PANE_CWD".to_owned(), "/home/dev".to_owned()),
        ("HERDR_BIN_PATH".to_owned(), "/bin/herdr".to_owned()),
    ];
    assert_eq!(
        message(Path::new("/home/dev"), &env).as_deref(),
        Some("\tcd /home/dev\tHERDR_ACTIVE_PANE_ID=w1:p1\n")
    );
    let long = format!("/{}", "x".repeat(2000));
    for folder in [
        "/home/dev/a\nb",
        "/home/dev/a\tb",
        "/home/dev/\u{7f}",
        &long,
    ] {
        assert_eq!(message(Path::new(folder), &env), None, "{folder:?}");
    }
}

#[tokio::test]
async fn an_opening_the_spare_cannot_serve_starts_a_shell_and_keeps_the_spare() {
    let Some(mut fixture) = fixture() else { return };
    let folder = fixture.dir.join("tab\there");
    std::fs::create_dir_all(&folder).unwrap();
    fixture.stand_in(&folder);
    let spare = fixture.ready_spare().await;

    fixture.press();

    assert_ne!(fixture.popup_pid(), spare);
    fixture.type_text(" pwd > ../out && print do\"\"ne\r");
    fixture.wait_for("done").await;
    let out = std::fs::read_to_string(fixture.dir.join("out")).unwrap();
    assert_eq!(out.trim_end(), folder.display().to_string());
    assert_eq!(fixture.spare_pid(), Some(spare));
}

#[tokio::test]
async fn a_spare_that_never_gets_ready_ends_and_no_other_starts() {
    let mut app = app();
    let sleeper = binding("exec sleep 600");
    app.execute_custom_command_binding(&sleeper, None).unwrap();
    assert!(matches!(app.spare, Some(Spare::Due { .. })));
    let started = app.spare_deadline().expect("due");
    app.tick_spare(started);
    let Some(Spare::Started(shell)) = &app.spare else {
        panic!("a spare started")
    };
    let pid = shell.runtime.child_pid().unwrap();
    let deadline = app.spare_deadline().expect("must be ready by then");
    assert_eq!(deadline, started + READY_WITHIN);

    app.tick_spare(deadline);

    assert!(matches!(app.spare, Some(Spare::GaveUp)));
    assert_eq!(app.spare_deadline(), None);
    wait_gone(pid).await;
    // The popup still works, and asks for no other spare.
    assert!(app.close_popup_pane());
    app.execute_custom_command_binding(&sleeper, None).unwrap();
    assert!(app.state.popup_pane.is_some());
    assert!(matches!(app.spare, Some(Spare::GaveUp)));
}

#[tokio::test]
async fn a_spare_that_exits_is_removed_until_the_next_opening() {
    let Some(mut fixture) = fixture() else { return };
    let pid = fixture.ready_spare().await;
    crate::platform::signal_processes(&[pid], crate::platform::Signal::Kill);

    let app = &mut fixture.app;
    wait("the spare is removed", || {
        app.drain_all_internal_events();
        app.spare.is_none()
    })
    .await;
    assert_eq!(app.spare_deadline(), None);
}

#[tokio::test]
async fn a_spare_is_used_after_hours_and_replaced_after_eight() {
    let Some(mut fixture) = fixture() else { return };
    let old = fixture.ready_spare().await;
    let app = &mut fixture.app;
    app.tick_spare(app.spare_deadline().unwrap());
    let replaced_at = app.spare_deadline().unwrap();
    assert!(replaced_at > Instant::now() + KEPT_FOR);
    app.tick_spare(replaced_at - Duration::from_secs(1));
    assert_eq!(fixture.spare_pid(), Some(old), "the same until then");

    fixture.app.tick_spare(replaced_at);

    assert!(!crate::platform::process_running(old));
    let fresh = fixture.spare_pid().expect("a fresh one");
    assert_ne!(fresh, old);
    fixture.wait_ready().await;
    let app = &mut fixture.app;
    app.tick_spare(app.spare_deadline().unwrap());
    app.tick_spare(app.spare_deadline().unwrap() - Duration::from_secs(1));
    fixture.press();
    assert_eq!(fixture.popup_pid(), fresh, "an opening after a long idle");
}

#[tokio::test]
async fn a_hidden_popup_outlives_a_reload_and_the_spares() {
    let Some(mut fixture) = fixture() else { return };
    fixture.press();
    fixture.wait_for("P>").await;
    fixture.type_text("sleep 600\r");
    let popup = fixture.popup_pid();
    wait("sleep runs", || {
        super::super::idle_move::shell_pane_busy(popup)
    })
    .await;
    fixture.press();
    fixture.app.spare = None;
    let spare = fixture.ready_spare().await;
    let app = &mut fixture.app;
    app.tick_spare(app.spare_deadline().unwrap());
    app.tick_spare(app.spare_deadline().unwrap());
    let fresh = fixture.spare_pid().expect("replaced");
    assert_ne!(fresh, spare);

    fixture.reload("");

    assert!(fixture.app.spare.is_none(), "no command asks for one");
    wait_gone(fresh).await;
    assert!(crate::platform::process_running(popup));
    fixture.press();
    assert!(fixture.app.state.popup_pane.is_some(), "it came back");
    assert_eq!(fixture.popup_pid(), popup);
}

const PLAIN: &str = r#"
[[keys.command]]
key = "prefix+z"
type = "popup"
command = "true"
"#;
const WITH_SPARE: &str = r#"
[[keys.command]]
key = "alt+j"
type = "popup"
command = "exec sleep 600"
spare = true
"#;

#[tokio::test]
async fn a_reload_replaces_the_spare() {
    let Some(mut fixture) = fixture() else { return };
    let old = fixture.ready_spare().await;

    let before = Instant::now();
    fixture.reload(&format!("{PLAIN}{WITH_SPARE}"));
    let after = Instant::now();

    wait_gone(old).await;
    let due = fixture.app.spare_deadline().expect("a new one is due");
    assert!(due >= before + START_AFTER && due <= after + START_AFTER);
    fixture.app.tick_spare(due);
    let new = fixture.spare_pid().expect("without any opening");
    assert!(crate::platform::process_running(new));
}

#[tokio::test]
async fn a_server_start_gets_a_spare_without_an_opening_only_when_asked() {
    let started = Instant::now();
    let app = app_of(PLAIN);
    assert!(app.spare.is_none());

    // No window yet, and not even the headless size fits a popup.
    let mut app = app_of(&format!("{PLAIN}{WITH_SPARE}"));
    assert_eq!(
        app.state.view.terminal_area,
        ratatui::layout::Rect::default()
    );
    app.state.headless_size = (4, 2);
    let due = app.spare_deadline().expect("due without an opening");
    assert!(due >= started + START_AFTER_BOOT);
    app.tick_spare(due - Duration::from_millis(1));
    assert!(matches!(app.spare, Some(Spare::Due { .. })), "not yet");

    app.tick_spare(due);

    let Some(Spare::Started(shell)) = &app.spare else {
        panic!("no spare started");
    };
    let pid = shell.runtime.child_pid().unwrap();
    assert!(crate::platform::process_running(pid));
}

#[tokio::test]
async fn a_server_that_stops_ends_the_spare_the_open_and_the_hidden_popup() {
    let Some(mut fixture) = fixture() else { return };
    let spare = fixture.ready_spare().await;
    let mut other = binding("exec sleep 600");
    other.spare = false;
    let app = &mut fixture.app;
    app.execute_custom_command_binding(&other, None).unwrap();
    let (_, runtime) = app.terminal_runtimes.iter().next().unwrap();
    let hidden = runtime.child_pid().unwrap();
    wait("sleep runs", || {
        crate::detect::foreground_program_name(hidden).as_deref() == Some("sleep")
    })
    .await;
    app.execute_custom_command_binding(&other, None).unwrap();
    assert!(app.state.hidden_popup.is_some());
    let mut open = binding("sleep 601; true");
    open.spare = false;
    app.execute_custom_command_binding(&open, None).unwrap();
    let pids: Vec<u32> = app
        .terminal_runtimes
        .iter()
        .filter_map(|(_, runtime)| runtime.child_pid())
        .chain([spare])
        .collect();
    assert_eq!(pids.len(), 3);
    assert!(pids.contains(&hidden));

    drop(fixture);

    for pid in pids {
        wait_gone(pid).await;
    }
}

/// Between two programs of a loop, and in `read`, the shell is the only
/// process there is.
#[tokio::test]
async fn a_shell_between_two_programs_or_in_read_is_not_alone() {
    let Some(mut fixture) = fixture() else { return };
    fixture.press();
    fixture.wait_for("P>").await;
    wait("alone", || fixture.alone()).await;
    let pid = fixture.popup_pid();
    fixture.type_text("while true; do /usr/bin/true; done\r");
    wait("the loop runs", || !fixture.alone()).await;
    let until = Instant::now() + Duration::from_secs(1);
    let (mut samples, mut lone) = (0, 0);
    while Instant::now() < until {
        lone += u32::from(super::super::idle_move::lone_shell(pid).is_some());
        samples += 1;
        assert!(!fixture.alone(), "sample {samples}");
    }
    eprintln!("the shell was the only process in {lone} of {samples} samples");
    wait("alone after ctrl+c", || {
        fixture.type_text("\u{3}");
        fixture.alone()
    })
    .await;
    // One of them can still be on its way, and takes the line that is typed after it.
    let (mut tries, mut next) = (0, Instant::now());
    wait("a line that is read", || {
        if Instant::now() >= next {
            tries += 1;
            fixture.type_text(&format!("print re\"\"ad {tries}.\r"));
            next += Duration::from_secs(1);
        }
        let last = format!("read {tries}.");
        fixture.popup().visible_text().contains(&last)
    })
    .await;
    wait("alone again", || fixture.alone()).await;

    for (reads, answer) in [("read line", "x\r"), ("read -k line", "x")] {
        fixture.type_text(&format!("print as\"\"ks {reads}; {reads}\r"));
        fixture.wait_for(&format!("asks {reads}")).await;
        assert!(super::super::idle_move::lone_shell(pid).is_some());
        assert!(!fixture.alone(), "{reads}");
        fixture.type_text(answer);
        wait("alone after the answer", || fixture.alone()).await;
    }
}

/// Shell setups that upset a naive hook: an instant prompt that holds the
/// standard streams, options that split and glob, a plain `precmd`.
#[tokio::test]
async fn the_spare_works_with_other_shell_setups() {
    let instant_prompt = "exec {in}<&0 {out}>&1 {err}>&2 </dev/null >$ZDOTDIR/held 2>&1
restore() { exec <&$in >&$out 2>&$err; precmd_functions=(${precmd_functions:#restore}) }
precmd_functions=(restore)";
    let options = "setopt sh_word_split glob_subst null_glob ksh_arrays
other() { true; }
precmd_functions=(other)";
    let plain_precmd = "precmd() { PROMPT=\"P> ${PWD:t} \" }";
    for setup in [instant_prompt, options, plain_precmd] {
        let Some(mut fixture) = fixture_with(setup) else {
            return;
        };
        let folder = fixture.dir.join("a * [b");
        std::fs::create_dir_all(&folder).unwrap();
        fixture.stand_in(&folder);
        let spare = fixture.ready_spare().await;
        // A late answer to a question of the setup, in front of the message.
        let Some(Spare::Started(shell)) = &fixture.app.spare else {
            panic!("a spare")
        };
        shell.runtime.try_send_bytes("\x1b[?62;22c".into()).unwrap();

        fixture.press();

        assert_eq!(fixture.popup_pid(), spare, "{setup}");
        fixture.type_text(" print -r -- \"$PWD|$HERDR_ACTIVE_PANE_CWD\" > out\r");
        fixture.type_text(" print -r -- \"${precmd_functions[@]}\" >> out; print do\"\"ne\r");
        fixture.wait_for("done").await;
        let out = std::fs::read_to_string(folder.join("out")).unwrap();
        let mut lines = out.lines();
        let folder = folder.display();
        assert_eq!(lines.next(), Some(&*format!("{folder}|{folder}")));
        let left = if setup == options { "other" } else { "" };
        assert_eq!(lines.next(), Some(left), "{setup}");
        let screen = fixture.popup().recent_unwrapped_text(100);
        assert!(!screen.contains("cd "), "{screen}");
        assert_eq!(screen.matches("do\"\"ne").count(), 1, "{screen}");
        if setup == plain_precmd {
            let first = screen.lines().next().unwrap_or_default();
            assert!(first.starts_with("P> a * [b "), "{screen}");
        }
    }
}

/// A zpty job has a session of its own, and is no program of the shell's
/// terminal.
#[tokio::test]
async fn a_shell_with_a_job_in_a_terminal_of_its_own_is_not_alone() {
    let Some(mut fixture) = fixture() else { return };
    fixture.press();
    fixture.wait_for("P>").await;
    wait("alone", || fixture.alone()).await;
    fixture.type_text("zmodload zsh/zpty; zpty job sleep 600; print do\"\"ne\r");
    fixture.wait_for("done").await;
    let job = crate::platform::child_pids(fixture.popup_pid());
    assert_eq!(job.len(), 1);

    fixture.press();

    assert!(fixture.app.state.hidden_popup.is_some());
    fixture.press();
    fixture.type_text("zpty -d job\r");
    wait("alone", || fixture.alone()).await;
    fixture.press();
    assert!(fixture.app.state.hidden_popup.is_none());
    wait_gone(job[0]).await;
}

/// Two keys, one command, two sizes.
#[tokio::test]
async fn a_popup_belongs_to_the_key_that_opened_it() {
    const TWO_KEYS: &str = r#"
[[keys.command]]
key = "alt+j"
type = "popup"
command = "exec sleep 600"
width = "50%"
[[keys.command]]
key = "alt+k"
type = "popup"
command = "exec sleep 600"
"#;
    let mut app = app_of(TWO_KEYS);
    let ids: Vec<String> = app
        .client_shell_command_manifest()
        .into_iter()
        .map(|command| command.command_id)
        .collect();
    let keys: Vec<_> = ids
        .iter()
        .map(|id| app.resolve_client_shell_command(id).unwrap())
        .collect();
    app.toggle_popup_command(&keys[1]).unwrap();
    let pid = app
        .terminal_runtimes
        .iter()
        .next()
        .unwrap()
        .1
        .child_pid()
        .unwrap();
    wait("sleep runs", || {
        crate::detect::foreground_program_name(pid).as_deref() == Some("sleep")
    })
    .await;
    assert_eq!(app.popup_command_id(), Some(&*ids[1]));
    assert!(app.toggle_popup_command(&keys[0]).is_err(), "not its key");
    app.toggle_popup_command(&keys[1]).unwrap();
    assert!(app.state.hidden_popup.is_some());

    app.toggle_popup_command(&keys[0]).unwrap();
    assert!(
        app.state.hidden_popup.is_some(),
        "the other key opens its own"
    );
    assert_eq!(app.popup_command_id(), Some(&*ids[0]));
    assert!(app.close_popup_pane());
    app.toggle_popup_command(&keys[1]).unwrap();
    assert!(
        app.state.hidden_popup.is_none(),
        "its own key brings it back"
    );

    // A reload takes its key away: the other one takes over.
    app.endpoint_commands = super::super::custom_commands::EndpointCommandRegistry::new(&keys[..1]);
    assert_eq!(
        app.popup_command_id(),
        Some(&*app.client_shell_command_manifest()[0].command_id)
    );
}

#[tokio::test]
async fn the_key_hides_a_running_program_and_shows_what_it_wrote() {
    let Some(mut fixture) = fixture() else { return };
    fixture.press();
    fixture.wait_for("P>").await;
    let pid = fixture.popup_pid();
    for (line, ends) in [("sleep 600; print written", true), ("sleep 600 &", false)] {
        fixture.type_text(&format!("{line}\r"));
        wait("it runs", || super::super::idle_move::shell_pane_busy(pid)).await;

        fixture.press();

        assert!(fixture.app.state.popup_pane.is_none(), "{line}");
        assert!(fixture.app.state.hidden_popup.is_some(), "{line}");
        fixture.app.state.assert_invariants_for_test();
        if ends {
            wait("it ends", || {
                let mut program = crate::platform::session_processes(pid);
                program.retain(|other| *other != pid);
                crate::platform::signal_processes(&program, crate::platform::Signal::Terminate);
                program.is_empty()
            })
            .await;
            assert!(fixture.app.state.hidden_popup.is_some());
        }
        fixture.press();
        assert!(fixture.app.state.hidden_popup.is_none(), "{line}");
        assert_eq!(fixture.popup_pid(), pid, "the same shell came back");
        fixture.wait_for("\nwritten").await;
    }
    // The job ends, and the next press ends the shell.
    fixture.type_text("kill %1; wait\r");
    wait("alone", || fixture.alone()).await;
    fixture.press();
    wait_gone(pid).await;
}

#[tokio::test]
async fn a_popup_that_cannot_be_looked_at_is_hidden_and_only_one_is() {
    let mut app = app();
    let unknown = binding("unknown");
    for hides in [true, false] {
        app.install_test_popup_runtime(TerminalRuntime::test_with_screen_bytes(40, 12, b"RUNS"));
        app.state.popup_pane.as_mut().unwrap().command = Some(unknown.clone());
        let pressed = app.execute_custom_command_binding(&unknown, None);
        assert_eq!(pressed.is_ok(), hides);
        assert_eq!(app.state.popup_pane.is_none(), hides);
        assert!(app.state.hidden_popup.is_some());
    }
    assert!(app.close_popup_pane());
    assert!(app.close_hidden_popup());
    assert_eq!(app.terminal_runtimes.iter().count(), 0);
}

/// The inner shell of a terminal proxy has a session and a PTY of its own, so
/// the sweep of the spare's session does not reach it.
#[tokio::test]
async fn the_shell_behind_a_terminal_proxy_ends_too() {
    let Some(mut fixture) = fixture() else { return };
    if std::process::Command::new("atuin")
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("skipped: no atuin");
        return;
    }
    let dir = fixture.dir.display().to_string();
    fixture.binding.command = format!(
        "ATUIN_CONFIG_DIR='{dir}' XDG_DATA_HOME='{dir}' ZDOTDIR='{dir}' exec atuin pty-proxy --shell \"$(command -v zsh)\""
    );
    let inner = |outer| {
        crate::platform::nested_foreground_job_with_owner(outer)
            .unwrap()
            .0
    };
    let unused = fixture.ready_spare().await;
    let unused_inner = inner(unused);
    assert_ne!(unused, unused_inner);
    fixture.app.spare = None;
    wait_gone(unused).await;
    wait_gone(unused_inner).await;

    let used = fixture.ready_spare().await;
    let used_inner = inner(used);
    fixture.press();
    assert_eq!(fixture.popup_pid(), used);
    fixture.type_text(" print -r -- \"$PWD\" > out; print do\"\"ne\r");
    fixture.wait_for("done").await;
    let folder = fixture.dir.join("pane");
    let out = std::fs::read_to_string(folder.join("out")).unwrap();
    assert_eq!(out.trim_end(), folder.display().to_string());
    fixture.type_text("sleep 600\r");
    wait("sleep runs", || {
        super::super::idle_move::shell_pane_busy(used)
    })
    .await;
    fixture.press();
    assert!(fixture.app.state.hidden_popup.is_some());
    fixture.press();
    // A ctrl+c is lost when it comes while the shell still starts the program.
    wait("alone", || {
        fixture.type_text("\u{3}");
        fixture.alone()
    })
    .await;
    fixture.press();
    assert!(fixture.app.state.hidden_popup.is_none());
    wait_gone(used).await;
    wait_gone(used_inner).await;
}

/// Descriptors this process has open.
fn open_descriptors() -> usize {
    std::fs::read_dir("/dev/fd").unwrap().count()
}

#[tokio::test]
async fn many_openings_leave_nothing_behind() {
    let Some(mut fixture) = fixture() else { return };
    let mut pids = Vec::new();
    let mut after_ten = 0;
    let (mut opening, mut closing) = (Duration::ZERO, Duration::ZERO);
    for round in 0..200 {
        pids.push(fixture.ready_spare().await);
        let pressed = Instant::now();
        fixture.press();
        assert_eq!(Some(&fixture.popup_pid()), pids.last());
        fixture.wait_for("P>").await;
        opening += pressed.elapsed();
        wait("the line editor waits", || fixture.alone()).await;
        let pressed = Instant::now();
        fixture.press();
        closing += pressed.elapsed();
        assert!(fixture.app.state.popup_pane.is_none());
        assert!(fixture.app.state.hidden_popup.is_none(), "it ended");
        fixture.app.drain_all_internal_events();
        fixture.app.spare = None;
        if round == 9 {
            after_ten = open_descriptors();
        }
    }
    for pid in pids {
        wait_gone(pid).await;
    }
    wait("the descriptors close", || open_descriptors() <= after_ten).await;
    assert_eq!(fixture.app.terminal_runtimes.iter().count(), 0);
    assert!(!fixture.app.state.terminals.is_empty());
    eprintln!(
        "press to prompt {:?}, press to closed {:?}",
        opening / 200,
        closing / 200
    );
}
