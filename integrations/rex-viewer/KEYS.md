# herdr keys in Rex: parity list (G9)

Source of truth for the rows: the `panes` and `workspaces / tabs` groups of
`src/input/keybind_help.rs` (`command_table`) and the defaults of `KeysConfig` in
`src/config/model.rs`, as of herdr-max 0.16.18. `herdr-keys.lua` below means
`rex/herdr-keys.lua` in this folder; it is never installed by this change.

Classes:

- **S** same chord: the chord a herdr user presses (after the prefix) runs the same action. The
  Rex side is the herdr CLI/API call, a Rex-native action with the same visible result, or both.
- **D** different: the feature exists in Rex under Rex's own chord or UI (a Rex picker over herdr
  data, Rex's copy mode and scroll).
- **M** missing: no public API method and no Rex equivalent. The row stays herdr-TUI only.

`state`: `lua` = written in the first `herdr-keys.lua` cut; `designed` = listed with its Rex
side, not written yet; `-` = missing.

## Totals

| group | rows | S | D | M |
|---|---|---|---|---|
| panes | 48 | 31 | 12 | 5 |
| workspaces / tabs | 25 | 23 | 2 | 0 |
| both | 73 | 54 | 14 | 5 |

Mapped (S + D) = 68 of 73 = 93.2 % (gate G9: at least 90 %, so at least
66 rows). Written in the first lua cut: 35 rows. A "mapped" row is a design
that the Rex API and the herdr API can carry; only the `lua` rows exist as code, and nothing here
has been tried with a Rex GUI client yet (G9's hands-on half is PENDING-GUI).

## Must-have list (G9: all of these with the same chord)

- focus h/j/k/l
- split right and down
- close pane
- zoom
- next and previous tab
- new tab
- resize mode with repeat
- rename (pane, tab, workspace)

The detach chord of `hc` (ctrl+\) is bound to nothing in adapter windows, so it never reaches
`hc attach` (V14).

## Known limits of the same-chord claim

- Until layout sync (tasks 2.5), a herdr-side split, resize, zoom or swap changes herdr's layout
  and the adapter only adds or closes blocks. A key that must be visible in Rex at once (focus,
  zoom, swap, tab switch) therefore also calls the Rex-native action. `herdr-keys.lua` does both.
- The prefix is a Rex client chord, so it exists in every Rex window. `herdr-keys.lua` returns
  "not handled" for blocks that do not carry an `hm:` label, so the chord reaches the user's own Rex
  blocks unchanged.
- Rex's `rex.client.queue` works only inside an action. The prefix is therefore bound to an
  action, and the action checks the block label. If Rex cannot pass a key through from an
  action, the prefix must move to a chord ac does not use elsewhere (decide at G18).

## panes

| herdr action (help label) | herdr default | class | Rex side | state |
|---|---|---|---|---|
| display pane labels | `prefix+i` | M | TUI overlay; no API method; Rex has no equivalent | - |
| info mode | `alt+i` | M | TUI overlay; no API method | - |
| split vertical | `prefix+v` | S | `herdr pane split --direction right` | lua |
| split horizontal | `prefix+minus` | S | `herdr pane split --direction down` | lua |
| close pane | `prefix+x` | S | `herdr pane close`; adapter closes the block within 2 s | lua |
| respawn pane | `prefix+ctrl+x` | S | `herdr pane respawn` | lua |
| rename pane | `prefix+shift+p` | S | `rex.ui.input`, then `herdr pane rename` | designed |
| break pane to new tab | `prefix+!` | S | `herdr pane move --new-tab` | lua |
| move pane to tab or space | `prefix+m` | D | `rex.ui.pick` over `tab.list` / `workspace.list`, then `herdr pane move --tab` | designed |
| move pane to next tab | `prefix+>` | S | `herdr pane move --tab <next>` | lua |
| move pane to previous tab | `prefix+<` | S | `herdr pane move --tab <prev>` | lua |
| edit scrollback | `prefix+e` | M | opens the herdr client's editor; no Rex equivalent for a core pane | - |
| clear pane | `unset` | S | `herdr pane clear` | lua |
| clear scrollback | `unset` | S | `pane.clear_scrollback` | lua |
| balance panes | `prefix+=` | S | `herdr pane balance` (+ Rex re-balance until layout sync, phase 2) | lua |
| cycle layout | `prefix+space` | S | `layout.apply_preset` (Rex follows after layout sync, phase 2) | designed |
| pane todos | `prefix+ctrl+t` | D | `rex.ui.pick` over `todo.list` | designed |
| add pane todo | `unset` | S | `rex.ui.input`, then `todo.add` | designed |
| session todo board | `unset` | D | `rex.ui.pick` over `todo.list --all` | designed |
| work panel | `unset` | D | `rex.ui.pick` over `issue.list` | designed |
| copy mode | `prefix+[` | D | Rex's own copy mode (Rex sees only what came through the attach plus --history) | designed |
| scroll page up | `prefix+pageup` | D | Rex-native scroll; `hc read` has the full history | designed |
| scroll half page up | `prefix+ctrl+u` | D | Rex-native scroll | designed |
| scroll line up | `prefix+ctrl+k` | D | Rex-native scroll | designed |
| scroll page down | `prefix+pagedown` | D | Rex-native scroll | designed |
| scroll half page down | `prefix+ctrl+d` | D | Rex-native scroll | designed |
| scroll line down | `prefix+ctrl+j` | D | Rex-native scroll | designed |
| scroll to last answer (claude) | `prefix+shift+u` | M | `pane.scroll_to_last_answer` scrolls herdr's own view; Rex's view is not it | - |
| zoom pane | `prefix+z` | S | `herdr pane zoom` and Rex `session.zoom_block` (same visible result) | lua |
| sync panes | `prefix+shift+s` | S | `herdr pane sync` | lua |
| pane in/out of sync (sync mode) | `ctrl+space` | S | `pane.sync` (a direct chord; Rex binds it in adapter windows only) | designed |
| resize mode | `prefix+r` | S | Rex key mode `hm-nav`, h/j/k/l repeat until Esc (#324) | lua |
| resize pane left | `unset` | S | `herdr pane resize --direction left` (+ Rex resize until phase 2) | lua |
| resize pane down | `unset` | S | same, down | lua |
| resize pane up | `unset` | S | same, up | lua |
| resize pane right | `unset` | S | same, right | lua |
| toggle sidebar | `prefix+b` | M | client presentation state; Rex has no herdr sidebar | - |
| focus pane left | `prefix+h` | S | Rex `session.focus_direction` and `herdr pane focus` | lua |
| focus pane down | `prefix+j` | S | same, down | lua |
| focus pane up | `prefix+k` | S | same, up | lua |
| focus pane right | `prefix+l` | S | same, right | lua |
| swap pane left | `prefix+shift+h` | S | `herdr pane swap --direction left` and Rex `session.swap_blocks` | lua |
| swap pane down | `prefix+shift+j` | S | same, down | lua |
| swap pane up | `prefix+shift+k` | S | same, up | lua |
| swap pane right | `prefix+shift+l` | S | same, right | lua |
| cycle pane next | `prefix+tab` | S | Rex `session.focus_next_pane` | lua |
| cycle pane previous | `prefix+shift+tab` | S | Rex `session.focus_previous_pane` | lua |
| last pane | `unset` | D | Rex `focus_history.reverse` | designed |

## workspaces / tabs

| herdr action (help label) | herdr default | class | Rex side | state |
|---|---|---|---|---|
| workspace navigation | `prefix+w` | D | Rex's own session switcher (a herdr workspace is a Rex session) | designed |
| session navigator | `prefix+g` | D | Rex's own session switcher | designed |
| new workspace | `prefix+shift+n` | S | `herdr workspace create`; adapter adds the session | lua |
| pin / unpin space | `unset` | S | `workspace.pin` / `workspace.unpin` | designed |
| pin / unpin agent | `unset` | S | `agent.pin` / `agent.unpin` | designed |
| mark all read | `prefix+shift+m` | S | `herdr pane mark-seen` | lua |
| new worktree | `prefix+shift+g` | S | `rex.ui.input`, then `worktree.create` | designed |
| open worktree | `unset` | S | `rex.ui.pick` over `worktree.list`, then `worktree.open` | designed |
| delete worktree checkout | `unset` | S | `rex.ui.pick`, then `worktree.remove` | designed |
| rename workspace | `prefix+shift+w` | S | `rex.ui.input`, then `herdr workspace rename` | designed |
| close workspace | `prefix+shift+d` | S | `herdr workspace close` | lua |
| previous workspace | `unset` | S | `workspace.focus` of the previous id; Rex `session` switch | designed |
| next workspace | `unset` | S | same, next | designed |
| switch workspace 1-9 | `unset` | S | `workspace.focus` by index | designed |
| previous agent | `unset` | S | `agent.focus` over `agent.list` | designed |
| next agent | `unset` | S | same, next | designed |
| focus agent 1-9 | `unset` | S | `agent.focus` by index | designed |
| new tab | `prefix+c` | S | `herdr tab create`; adapter adds the window | lua |
| rename tab | `prefix+shift+t` | S | `rex.ui.input`, then `herdr tab rename` | designed |
| previous tab | `prefix+p` | S | Rex `session.focus_previous_window` (a herdr tab is one Rex window) | lua |
| next tab | `prefix+n` | S | Rex `session.focus_next_window` | lua |
| move tab left | `unset` | S | `tab.move` (Rex `session.move_window` until phase 2) | designed |
| move tab right | `unset` | S | same, right | designed |
| switch tab 1-9 | `prefix+1..9` | S | Rex `session.focus_window` by index | lua |
| close tab | `prefix+shift+x` | S | `herdr tab close` | lua |

## Adapter extras (not herdr chords)

| action | chord in `hm` mode | what it runs |
|---|---|---|
| forward the pane's listening port | `f` | `herdr-rex forward --pane <id> --open --detach`: `hc get` ports (herdr-core `max.ports`), then `rex forward open` to the only port; with several it lists them and opens none |
