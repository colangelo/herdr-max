## Why

ac (2026-11-25, https://gitea.cat-bluegill.ts.net/AC-forks/herdr-max/issues/325):
one key that scrolls a Claude Code pane so the start of its last answer is at
the top. Claude Code's fullscreen renderer owns the alternate screen, so herdr
has no scrollback for it and cannot jump to a line. Claude Code has no
jump-to-message action (upstream ask anthropics/claude-code#109339 is open),
so herdr has to steer Claude Code's own scrolling.

## What Changes

- New socket method `pane.scroll_to_last_answer` (`{pane_id}`), advertised to
  the client shell. The server jumps the app to its bottom, pages up until the
  last submitted prompt is on screen, then scrolls down until the first answer
  line after that prompt is the top content row, reading the detection screen
  after every step. It answers once the pane is there, or with an error.
- An optional `[answer_anchor]` table in agent manifests says how to see a turn
  on the screen: prompt and answer line regexes, the content region, the rows
  the app pins at its top, and its jump-to-bottom key. The bundled Claude
  manifest gets one. Hot reload applies to it like to rules.
- New action `scroll_to_last_answer` (`[keys]`, default `prefix+shift+u`) in the
  client: it enters the alternate-screen scroll mode on the focused pane and
  sends the method, so `ctrl+u`/`ctrl+d`/`q` work after it as after
  `prefix+ctrl+u`. It is listed in the `prefix+?` help.

## Impact

- Server: new pending operation polled by the headless loop, beside the
  alternate-screen history read.
- Manifest format: one new optional table (fork manifests only; the
  distribution catalog is unchanged).
- Client: one keybinding, the scroll mode queue learns a second kind of entry.
- An older server answers `unknown method`; the client then shows the usual
  unsupported notice and the mode is not entered.
