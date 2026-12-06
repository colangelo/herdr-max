# Phase 2 close-out for the canary, 2026-12-06 (issue 500)

All runs on throwaway stacks (`stack.sh`), never ac's Rex sessions, herdr session or core session `default`.
Rex 1.0.2-preview.1, API 37, herdr-max 0.16.20.

## 1. Re-pin to Rex 1.0.2-preview.1 (API 37)

`herdr-rex pin` showed 3 changed digests. The old schemas are not retrievable (the pin keeps only hashes and the old
Rex is gone), so the change is read from the new schemas: all three gained optional fields, none required.

| method | new in the schema | adapter affected |
|---|---|---|
| `block.close` | optional `undoable_for_secs`, `keep_last`, `window_id` (still `session_id` required; exactly one of `block_id`/`window_id`) | no: sends `session_id` + `block_id` |
| `session.destroy` | optional `undoable_for_secs` (hold a session for `client.undo_close`) | no: sends `session_id` only |
| `com.superlogical.terminal.format` | args are all optional (`area`, `format`, `max_bytes`, `trim`, `unwrap`, `extra_*`) | no: sends `trim` |

`contract_check` (fields sent, fields still needed) passes on all three, and the full scripted smoke on a throwaway Rex
passes. `rex-pin.toml` updated. Two harness bugs surfaced because a pin mismatch now runs the real smoke through the
G11 shim: the smoke scrubbed `REX_SHIM_*` from the throwaway server's environment, and the shim buffered `rex do`
instead of passing it through. Both fixed.
`just rex-viewer-smoke`: 7 of 7 checks pass (was 6 of 7 before the fixes, with the unmodified pin).

## 2. `--workspace NAME` (repeatable)

Unit tests: `python3 -m unittest scripts.test_rex_viewer` 61 tests OK (7 new: scope helper, repeatable flag, reconcile
closes and destroys a scoped-out workspace's block and session, unscoped closes nothing, a scoped-out pane is never
offered to `eligible`). Throwaway gate `gates.py scope`: PASS. Scoped to `scope-a`: 1 session, 2 blocks. Unscoped: 2
sessions, 4 blocks. Scoped to `scope-a` again: the `scope-b` blocks closed and its session destroyed, 1 session, 2 blocks.

## 3. Passive attach for hidden windows is the default

`--passive-hidden` is on by default; `--no-passive-hidden` turns it off (tested through the parser). Gate
`gates.py g6p` (G6 headless method, 60 s): workspace with two tabs, the second tab's window not on screen, so its
block is `hm:<key>·passive`. Sizes of its core terminal over 60 s: 0 changes. Control: resizing the hidden block in Rex
to 31x9 left its terminal at 119x40; resizing a visible block to 47x11 moved its terminal to 47x11. PASS.
Still PENDING-GUI: whether Rex.app reports a tiny size for a hidden window (headless has no client).

## 4. launchd template

`integrations/rex-viewer/launchd/dev.herdr-rex.plist.template` and `INSTALL.md`. KeepAlive is a PathState rule on
`~/.config/herdr-rex/off` (runs only while the kill-switch file is absent; `herdr-rex off` stops it, `on` lets it
start), logs under `~/.local/state/herdr-rex/`, ThrottleInterval 30 s for crash or refusal restarts. `plutil -lint`
passes on the template and on a substituted copy. Not installed or loaded.

## Not done

- 2.9 (canary on ac's real stack) and 2.10 (`just check`, beta, live verification): not in this task. 2.9 is mac-m4's.
- `rex/herdr-keys.lua` install through chezmoi: mac-m4's.

## 5. Two adapters on one Rex server (canary bug)

Cause confirmed: both adapters used the same `hm·<host>·` session prefix (default host) and treated every `hm:<key>`
block in it as theirs, so each closed the other's blocks as "pane is gone" and destroyed the emptied sessions.
Fix: blocks carry `·i:<herdr session name>`; an adapter keeps only sessions holding one of its blocks (or held one
earlier); other instances' blocks stay in the list but are never parsed, closed or moved; untagged legacy blocks count
as ours only if their pane is one of this herdr's panes; `off` destroys only owned sessions. Plain blocks in a managed
session are never touched. Unit tests: 68 OK (7 new ownership tests). Gate `gates.py two` (two scratch herdr stacks, two
adapters, one scratch Rex, same `--host`, 60 s): 0 closes in either log, both sessions unchanged, a plain shell inside a
managed session survived, a scoped-out run of A left B's blocks alone. PASS.
A running adapter built before this fix (the live demo one) must be restarted to get the tag; until then it still
treats untagged hm: blocks of its own prefix as its own.
