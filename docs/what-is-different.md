# What Herdr Max adds

Everything here is on top of [Herdr](https://github.com/herdrdev/herdr) 0.9.5. The README shows the main points; this is the long list. The settings are explained in the [configuration guide](next/website/src/content/docs/configuration.mdx) and the keys in the [keyboard guide](next/website/src/content/docs/keyboard.mdx).

## colours and icons

- **Every space has its own icon and colour**, from a picker with over 270 icons, letters and numbers, or any emoji. `herdr-max workspace appearance` does the same from a script.
- **A repository can carry its look** in `.herdr/settings.toml`: name, icon and colour. Everyone who opens it sees the same.
- **`bar_style = "color"`** counts the rows of each list by state in its header, and draws the bars in colour.
- **`tab_bar_style = "coins"`** draws each tab as a numbered coin that takes the colour of its state.
- **A working space moves**: a turning mark, and a light that runs over its name.

## finding things

- **Search in the sidebar** (`prefix+ctrl+k`): type a name, or `@blocked`, `@working`, `@done`, `@idle`, `@background` for a state. The best match comes first, and what you use often ranks higher.
- **The goto picker** (`prefix+g`) uses the same search, icons and colours.
- **Space 0**: give one pinned space the number 0 (`ui.sidebar.spaces.zero`). `prefix+0` goes there. Hold the status chips or `alt+o` to look at it, let go to come back.
- **One list for all machines** (`ui.spaces_grouping = "merged"`).

## status chips

- `tab_bar_right` shows load, CPU, memory, uptime, date and host name, each with its own icon and colours.

## herdr-core

- **`runtime = "core"`** starts new panes as [herdr-core](https://github.com/herdrdev/herdr-core) terminals, so the programs live outside the Herdr server. Off by default.

## pins

- **Pin a space or an agent** to the top of its list. Pinned rows sit in the order you pinned them, under every sort, and never move for state changes; the rest sort below.
- **Mouse first** — `Pin` / `Unpin` is the first item of the right-click menu on a space and on an agent row; a click on the `↑` unpins.
- **Bubble motion** — a row you pin climbs into the pinned block one rung at a time, and slides back down when unpinned.
- **Graded marker** — the `↑` runs red, orange, yellow and yellow-green on the first four pins, then fades from light green to a darker green on every pin below.
- Saved with the session, kept across restarts and live handoffs. `herdr-max workspace pin|unpin`, `herdr-max agent pin|unpin`, `toggle_pin_workspace` / `toggle_pin_agent` keys.

## agents: restore, detection, and the API

- **Restore that brings sessions back as they were** — a pane comes back as the same agent, the same session, and the same launch flags: Claude's model, effort, permission mode and session name (the live footer wins over an older record), Codex threads on a shared app-server daemon, and a hand-started agent keeps its herdr name.
- **Agents report their own resume command** through the Claude integration hooks, kept current on every prompt and stop.
- **Blocked means blocked** — a Claude question dialog reads as `blocked`, with *why* and *since when* in the agent info.
- **What's really typed** — `agent get` reports `input_box.text`, the draft in a Claude Code prompt box with the grey suggestion and argument hints left out; `pane read --strip-dim` drops faint text from any read.
- **Fork-owned detection rules** — a bundled agent manifest that carries Herdr Max's own rules is never replaced by a downloaded upstream one.
- **Agents driving agents** — `pane send-text --chunk` for long text, closes and respawns from outside the TUI that answer instead of opening a modal, `--force` on close, each pane's last input time, and a look behind pty wrappers in `pane process-info`.

## seeing the layout

- **`prefix+i` shows everything** — every pane's number, address, name and size, the sidebar sections' sizes, the window size and the server's version, in red.
- **The same view pops up while you resize** — the herdr window, a pane split, or the sidebar edges — and stays for `ui.display_panes_ms`.
- **Hidden rows say so** — when the spaces list or the agent panel scrolls, an edge row tells what is out of view (`↑ 2 pinned · 3 more`, `↓ 5 more · ● 1 blocked`; a click scrolls a page) and the rows next to the edge get a lighter background, tinted toward a hidden blocked agent. `ui.sidebar_overflow` = `both`/`rows`/`fog`/`off`.

## config that forgives

- **One bad value no longer costs you the config** — an unknown value drops only that key to its default, with a warning and its line; the rest applies.
- **Unbound-key warning** — your bindings leaving an action with no key is reported, not silent.

## todos and tasks

- A list of next steps on each pane. `prefix+ctrl+t` opens it: `a` adds, `Enter` edits, `Space` marks done, `g` jumps to a linked pane. Each has a priority and, if you want, a link to another pane. They survive a restart.
- A board of every pane's todos (`keys.open_todo_board`), with a search.
- A task list for agents: `herdr-max task add "rerun the flaky test"` in a pane adds a task there, and the work panel (`keys.open_work_panel`) shows the tasks of all agents in one place.
- Closing a pane with open todos asks first, also over the API.

## notification center

- The server keeps a bounded log (newest 100) of every in-app toast — needs-attention, finished, update, and `notification.show` injections — with a per-entry read flag.
- A bell with a count at the right of the tab bar; `prefix+ctrl+n` or a click opens the list: first what needs you, then what finished, one row per space. Opening it does not mark anything read.
- `Enter` jumps to the notification's pane and marks it read, `r` marks all read, `c` clears the log.
- An update leaves a colored note in the tab bar that says what changed, until you read it (`ui.toast.update_note`).
- Scripts and agents leave notes with `herdr-max notification show "deploy failed" --level error --keep --pane "$HERDR_PANE_ID"`: a color by level, kept until read, one click to the pane. They are in the list also when nobody was there.
- `ui.notification_center_position = "bottom-right"` floats the indicator in the frame corner with the dropdown above it.
- `notification.list` / `notification.mark_seen` / `notification.clear` socket methods, a `notification.posted` event, and `herdr-max notification list|read|clear [--json]`.

## sidebar

- **Jump labels** — `ui.show_workspace_numbers` / `ui.show_agent_numbers` render each entry's jump target, continuing past 9 with `a`..`z`. Colorable (`ui.workspace_number_color`, `ui.agent_number_color`) with optional leader glyphs (`ui.workspace_number_prefix`, `ui.agent_number_prefix`) that hint the chord, e.g. `₽⌥2`.
- **`a..z` indexed keybindings** — `focus_agent = ["prefix+alt+1..9", "prefix+alt+a..z"]` and friends. On macOS the ranges skip `e`, `i`, `n`, `u` (Option dead keys that never reach the app), and the label and the matcher derive from one filtered sequence so a label can never name a key that does nothing.
- **Attention sort** — `ui.workspace_sort = "priority"` live-sorts spaces by state (blocked, done, working, idle), worktree groups moving as one unit.
- **Bubble motion** — reordered rows hold their place for `ui.sort_motion_settle_ms`, then travel one slot per `ui.sort_motion_step_ms` instead of teleporting, so the list stops reshuffling under the cursor. `ui.sort_motion_easing = "bubble"` eases the cadence; `ui.sort_motion = "instant"` restores immediate re-sorting. While the prefix is down, every list keeps its rows and numbers until the next key.
- **Editorial style** — `ui.sidebar_style = "editorial"` moves jump numbers to the right edge, renders thin uppercase section headers, and dims inactive meta lines. `[ui.state_colors]` overrides the working/idle/done/blocked/unknown glyph and text colors everywhere they appear.
- **Active-row emphasis** — `ui.sidebar_active_border` (`above`/`below`/`both`/`left`/`right`) and `ui.sidebar_active_bg`.
- **Follow focus** — the spaces and agents lists scroll just enough to keep the focused entry visible across any focus change or reorder; manual scrolling disengages, the next focus change re-engages.
- **Collapsed parity** — the collapsed rail highlights the active agent, uses real jump letters past the 9th, and honors the number colors and the left/right active border.
- **`ui.show_host`** — the server's short host name, right-aligned on the `SPACES` header, so you can tell which machine a session is on. Also on the API `ping` response.

## panes, layout, and copy mode

- **Layout presets** — `even_horizontal` / `even_vertical` / `tiled` via `layout.set_preset`, cycled with `next_layout` (`prefix+space`), plus `herdr-max pane layout --set <even-h|even-v|tiled>`.
- **Balance** — `balance_panes` (`prefix+=`), the `layout.balance` socket method, and `herdr-max pane balance`.
- **Pane to tab** — `break_pane` (`prefix+!`), `move_pane_to_tab` (`prefix+m`, destination picker), `move_pane_next_tab` / `move_pane_prev_tab` (`prefix+>` / `prefix+<`), all preserving the running terminal.
- **Clear scrollback** — `pane.clear` with tmux `clear-history` semantics, `herdr-max pane clear`, and the `keys.clear_scrollback` binding.
- **Styling** — `ui.pane_border_active_color` / `_inactive_color`, `ui.pane_border_active_style` (light/heavy/double), `ui.pane_title_active_color` / `_inactive_color`, `ui.pane_active_bg` / `ui.pane_inactive_bg` (tmux `window-active-style`), and `ui.dim_inactive_panes` for always-on dimming of unfocused panes.
- **Copy mode** — one-gesture pre-scrolled entry with `prefix+pageup`, `prefix+ctrl+u`, `prefix+ctrl+k` (tmux `copy-mode -u`); `ctrl+k` / `ctrl+j` line-wise viewport scroll (vim `ctrl+y`/`ctrl+e`); held escape-coded keys now repeat instead of firing once.
- **Toasts** — a `center` position floating over the pane area, `ui.toast.herdr.size` presets, and per-kind durations (`needs_attention_seconds`, `finished_seconds`, `update_seconds`).

## updates

- **A live handoff keeps the state**: after `herdr-max update --handoff`, working and blocked agents show their real state within seconds.
- **`herdr-max` never installs a normal Herdr over itself**: it reads its own update feed.
