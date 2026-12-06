# Install the herdr-rex launchd agent (done by mac-m4, not by the repo)

The template is `dev.herdr-rex.plist.template`. Nothing here is loaded by a commit or a test.

```sh
mkdir -p ~/.local/state/herdr-rex ~/.config/herdr-rex
sed -e "s#@HOME@#$HOME#g" -e "s#@REPO@#/Users/ac/_sync/dev/herdr#g" \
  integrations/rex-viewer/launchd/dev.herdr-rex.plist.template \
  > ~/Library/LaunchAgents/dev.herdr-rex.plist
plutil -lint ~/Library/LaunchAgents/dev.herdr-rex.plist
launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/dev.herdr-rex.plist
```

- Canary: before bootstrapping, add a `<string>--workspace</string><string>NAME</string>` pair to ProgramArguments after `run` (one pair per workspace) so only
  those herdr workspaces get Rex blocks. Edit, then `launchctl bootout` and `bootstrap` again to change it.
- Logs: `~/.local/state/herdr-rex/adapter.out.log` and `adapter.err.log` (the adapter logs to stderr).
- KeepAlive: launchd restarts the adapter after a crash, or after a refusal (exit 4: the Rex API no longer
  matches `rex-pin.toml`), at most every 30 s.
- Kill switch: the agent runs only while `~/.config/herdr-rex/off` is absent. `herdr-rex off` writes it, stops the
  adapter and closes every Rex session it owns (no program ends: programs live in herdr-core). `herdr-rex on`
  removes it and launchd starts the adapter again within seconds. Do not set `HERDR_REX_LAUNCHD_LABEL`; the
  PathState rule does what it would do.
- Remove: `launchctl bootout gui/$(id -u)/dev.herdr-rex`, then trash the plist.
- Hidden Rex windows attach with `--passive-size` by default (`--no-passive-hidden` turns it off). The Rex pin is
  checked at start; re-pin with `herdr-rex pin` only after `just rex-viewer-smoke` passes.
