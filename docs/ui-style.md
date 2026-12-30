# UI style guide

One rule sheet so herdr's overlays, its mode bars and the popup programs that run inside herdr
(the asks pane) look like one program. Follow it for any new screen. Origin:
`openspec/changes/unify-tui-look` and
fork issue 174.

## Palette

Catppuccin tokens, with the nearest xterm-256 colour for curses programs (curses has no true
colour; numbers picked by smallest RGB distance).

| Role | Name | Hex | 256 | Use |
|---|---|---|---|---|
| accent | `accent` | `#89b4fa` | 111 | frame, selection bar, keys, primary button, section headings |
| overlay background | `panel_bg` | `#181825` | 234 | overlay background; dark text on the accent bar |
| secondary fill | `surface0` | `#313244` | 237 | secondary buttons, settings-style selection, text field |
| rule | `surface1` | `#45475a` | 239 | rules (`─`) |
| dim | `overlay0` | `#6c7086` | 243 | labels, subtitles, counts, metadata, done rows |
| text | `text` | `#cdd6f4` | 189 | normal and bold text |
| name | `mauve` | `#cba6f7` | 183 | ids and names next to a heading (keybinds, todo owners) |
| good | `green` | `#a6e3a1` | 151 | done, saved, idle |
| attention | `yellow` | `#f9e2af` | 223 | working, changed, needs a look |
| bad | `red` | `#f38ba8` | 211 | urgent, failed, offline |
| choice | (none) | `#afafff` | 147 | asks pane option labels and descriptions only |

`accent` (111) and choice (147) are both light blue and must never mean the same thing: 111 is a
background (the bar) or a key; 147 is the text of an option that is not under the cursor.

## Frame and title

- Herdr draws the frame: single line, `accent`, on `panel_bg`. A program inside a herdr popup draws
  no frame of its own. Never draw a second frame inside the first.
- Row 1: the title in bold `text`, lowercase (`keybinds`, `settings`, `todos/notes`, `asks`),
  inset one column. A count or position sits right-aligned in dim on the same row (`25 panes`,
  `74 todos`, `30 open`).
- Row 2, when there is one: a dim subtitle (a hint, a summary, or the active filter). A filter that
  is on is shown in `accent`; a filter that is off is dim.
- Then a rule, or a blank row, before the body.

## Rules and spacing

- A rule is `─` in `surface1`, inset one column on both sides.
- A short label may sit at the start of a rule (`infra · 4 panes────`, as the navigator does). A
  connection banner goes there.
- Content is inset one column. Separate groups with one blank row.
- One row separates the body from the footer. A status message, when there is one, uses that row.

## Selection

- Primary lists: the whole row is the `accent` bar with `panel_bg` text in bold. No pointer glyph
  (`❯`) and no reverse video. Marks on the row take the bar's text colour. In curses: background
  111, foreground 234, bold; without colours, fall back to reverse video.
- Settings-style lists (pick one value): `surface0` bar with bold `text`, `▸` in front, `✓` after
  the current value.
- Tabs and chips: the active one is an `accent` chip. The others are dim text, with their mark in
  its state colour.

## State colours and marks

One meaning per colour:

- green = done or saved
- yellow = changed or working
- red = urgent or failed
- `accent` = the selected thing or a key
- dim = secondary

Each glyph keeps its colour wherever it appears. Asks pane marks: `☐` open is `text`, `✔` answered
is green, `!` changed is yellow, `·` closed is dim. Keep the asks glyphs as they are; the asks web
page and Claude Code's question tool use the same ones. Done items may be struck through and dim
(todos). Priority bullets (`▲ ● ▼`) keep their colours: shape and colour both carry the priority.
A scroll hint (`more lines`, `↓ more (5)`) is dim, not yellow.

## Colour bars

The look of the bars under `ui.bar_style = "color"`: coloured text and thin rules, no filled chips.
`"plain"` keeps the dim bars. Origin: `openspec/changes/color-bars` and fork issue 543.

- **Numbers:** a number stands behind its name, in the name's colour, and its brackets say what it counts:
  `[ ]` agents, `( )` spaces and whatever else a title names (`MACHINES (2)`). When room is short the name is cut,
  never the number. A glyph with a number and no brackets is how many are in that state. A popup keeps the
  number with its word at the right of the title (`25 panes`). Origin: fork issue 700.
- **Section header:** `SPACES (33)     × 1 ◐ 2 · 4 □ 19 ✓ 7`. The name and the count are bold,
  `accent` for spaces and machines and `mauve` for agents. The row under it holds a full line in the
  name's colour, `⎺` (U+23BA), which sits close to the header.
- **New row:** `+ new on build … menu` has the same line under it, in the `green` of `+ new`.
- **Counts by state:** always in the order blocked, working, background, done, idle. Each is a bold
  glyph and number in the state's colour; idle is dim and not bold. Leave a zero out.
- **Narrow:** the blank shrinks to one cell, then the counts go from the right, idle first. The name
  and the sort label go last. An optional label (the host name) goes before any count.
- **Edge row:** `↓ more (15)  ◐ 1 □ 4`, the text dim, then the same counts. Pin arrows keep their colours. It counts
  what is out of sight: the agents behind a closed line too, and no row of a machine.
- **Buttons:** what adds something is bold `green` (`+ new`, the `+` of the tabs), what opens or
  collapses something is `accent` (`menu`, `«`), and the detail next to it (`on build`) is dim.
- **Tabs:** the active tab has the icon and the colour of its space, in bold and without a fill, or
  `accent` when the space has no colour. The other tabs are dim.
- **Coins** (`ui.tab_bar_style = "coins"`): round ends (`U+E0B6`, `U+E0B4`). Full colour only for a
  state; a name sits on `surface0` or, when active, on a shade of its space. What waits for the
  person is `red` on a tint of red.
- **Counters:** an icon, then the number, in the counter's colour. The bell counts what needs the
  person in bold `red` and the rest dim.
- **Icons:** a Nerd Font icon counts as one cell but is drawn wider, so leave a space after it.
- A click area is exactly the text that is drawn.

## Idle line

The last line of the agent panel under `ui.agent_panel_fold_idle`. Origin: `openspec/changes/fold-idle-agents`
and fork issue 631.

- `▸ idle [31]` closed, `▾ idle [31]` open with the idle rows under it. All of it is bold `text`, inset like the
  rows; `stopped [2]` looks the same. In the collapsed sidebar it is `▸31`.
- The whole row takes the click.

## Ghosts

The rows of a machine that is away under `ui.ghosts`. Origin: `openspec/changes/superspaces` and fork
issue 630.

- Ten seconds as before, so that a short loss shows nothing.
- Then the whole row is dim `overlay0`, with `away 3m` at the right end of its last line, where a jump number
  would be. The icon is the last state's and stands still.
- The machine row says `◐ away 3m`. `! auth` and `! error` go first: they ask for an action.
- **Back:** the icon is `panel_bg` on `accent`, bold, for five seconds.

## Note over an old picture

The open pane while its machine is away, under `ui.ghosts`. Same origin as the ghosts.

- The last picture and the tabs above it are dim and have no cursor. They stay so until a new picture is
  there, not only until the link is back.
- In the middle an overlay box, `accent` on `panel_bg`: the machine in bold and `for 3m` dim on the first row,
  what a person has to do in yellow, when the next try is in `text`, the rest dim, then the key bar.
- It is no modal. It takes Enter and a click on itself; the sidebar, the prefix keys and every overlay go on, and
  an overlay covers it. It takes the place of the `reconnecting` banner.
- A pane too small for the box is only dim.

## Superspaces

The header above the spaces under `ui.superspaces`. Same origin as the ghosts.

- The title ` ▾ superspaces (3)` is bold `red`, and so is the chosen line: the section has a colour of its own.
  One line each follows, then a blank row. `all` is always the first line.
- **A line:** ` › website [4]        × 2`. The name and the number of agents are `red`.
  What waits is bold in the colour of the blocked state; `3 away` is dim.
- **Chosen:** `›` and the name in bold `red`, on the background of an active row.
- **The open pane** is in another one: a dim `◆` in front of the lines that hold it.
- **Folded:** ` ▸ website [4]`, in `red`, with `× 2 elsewhere` at the right end, or `× 2` when that would cut the
  name. Nothing else: the lists show whether they have the open pane.
- **Collapsed sidebar:** `›w` in `red`, only while a superspace filters the lists.
- The whole row takes the click.
- **`+ group  + machine`** at the right end of the open title are bold `green`, as `+ new`, and each takes its own click. Where
  both do not fit there is `+ add`, and then `+`, with a menu of the two. Nothing is there without a blank cell before it, in the
  folded line, and while a search filters the lists.
- **`no such machine`**, dim, at the right end: the line holds nothing because this window has none of its machines. `?` when that would
  cut the name.
- **Colour and icon** (`color`, `icon`, or the right-click menu): the name, the icon before it, `›` and the folded line
  have that colour in place of `red`; the title does not. Chosen is still bold, with `›` and the background. If one line
  has an icon, all names start after the widest one. In a narrow row first the note gets short, then the name, then
  the icon goes, and then the name gets shorter than 8 cells. Collapsed: the icon in place of the letter, if the blocked icon has room too.
- **While a search filters the lists** the header has only the superspaces that match, open even when it is folded, and is
  not there without any. The selected one has the background of a selected result.
- **Picker** (`keys.superspace_picker`): the box, the search row and the key bar of the command palette, 64 columns wide.
  Its rows are the lines of the header; the selected one is bold on an `accent` bar. The key bar ends with the key of
  the picker and `back to website`. The last row is `+ new group` in bold `green`.

## Add-machine form

`add machine`, a dialog of 68 by 20 cells. Origin: `openspec/changes/superspaces` and fork issue 653.

- **Fields:** a dim label, then a row on `surface0`. What an empty field stands for is `overlay0` in it.
- **Hosts** under the address, inset three cells, four rows at most, only while the address has the focus. The picked one is a
  primary list's bar.
- **Steps**, once it runs: one row each with its mark in front. `✓` done is green, `◐` running and `!` waiting for a person are
  yellow, `×` failed is red, and a later one is all dim behind `·`. What there is to say follows after a blank row.
- **Buttons:** `↵ next`, or `↵ add` in the last field, `↵ open a tab`, `↵ try again`; `esc cancel` while something can be
  stopped, else `esc back`.

## Group form

`new group`, a dialog of 68 by 22 cells. Origin: `openspec/changes/superspaces` and fork issue 706.

- **Fields** as in the add-machine form. The number of ticks is dim at the right end of the label `folders`.
- **Rows** under the search: `☐` is `text` and `✔` is green, then the folder and `[4]` agents, and dim at the right end the
  machines, which go before a folder is cut. The selected one is a primary list's bar while the search has the focus. `+` in front of
  a folder that is typed and not offered.
- **The line above the buttons** says what the ticks hold now, dim, or what is wrong, in red.
- **Buttons:** `↵ tick`, `↵ next`, `↵ add` or `↵ save`: what Enter does at that moment. `esc cancel`.
- **Remove** asks first, in a box with a red frame: `↵ remove`, `esc cancel`.

## Search field

The field on top of the sidebar, under `ui.sidebar_search` or while it is in use. Origin:
`openspec/changes/sidebar-search` and fork issue 547.

- One row, ` ⌕ search`, on the first line of the sidebar. It has no frame, no rule and no fill.
- **Not in use:** the icon and the word are `overlay0`.
- **In use:** the icon is bold `accent`, the query is `text`, and the caret is the terminal's. The word
  `search` stays, dim, until something is typed.
- **State word:** what is left of the word being typed (`@w` + `orking`) follows it in `overlay0`.
- **Results:** the rows of the list they stand in for, flat, with the jump number only where the key
  reaches it. The count in a section header is the number of results.
- **Selected result:** the background of the sidebar's cursor row. The focused space or agent keeps its
  own background next to it.
- **None:** ` no match`, dim, in place of the first row.
- The panes are not dimmed: the field is not a popup.

## Mode colour

A mode that has its own colour keeps it. Its chip and its keys use that colour so modes tell apart
at a glance. The layout is the same for every mode: one filled chip with the mode name in dark bold
text, keys bold in the mode's colour, labels dim, secondary information as dim labels, and no
second chip. `accent` is the colour for modes without one of their own and for everything that is
not a mode bar. A new mode picks a palette colour no other mode uses and keeps it. Mode colours are
a separate set from state colours: on a mode bar, red means "PANES mode", not "failed".

| Mode | Colour | Hex | 256 |
|---|---|---|---|
| PREFIX, SCROLL, COPY, NAVIGATE | `accent` | `#89b4fa` | 111 |
| PANES (display panes) | soft red (`red`) | `#f38ba8` | 211 |
| RESIZE | violet (`Palette::resize_violet`) | `#d29eff` | 183 |
| SYNC (`SYNC N panes`) | `SYNC_YELLOW` | `#ffd60a` | 220 |

RESIZE's violet is the theme's `mauve` pushed 40% further from its own grey, so it reads a bit more
saturated than the mauve it came from (`#cba6f7` in catppuccin) and a custom theme's mauve still
carries through. Info mode (PANES, red) and resize mode share one overlay: the same number and
size on every pane, the version once in the mode bar, and only the colour tells them apart. Info mode hides after
`ui.display_panes_ms`; resize mode stays until esc, enter, its own key or `i`.

SYNC's yellow is a fixed colour (`SYNC_YELLOW`), not the palette's soft `yellow` (`#f9e2af`). Keep it yellow.

Which file draws which bar moves with the code: the current map is in
`openspec/changes/unify-tui-look/tasks.md` (phase 3 file map).

## Footer

- Browsing and editing views end with one key bar: `key label` pairs, the key in bold `accent`
  (or the mode's colour on a mode bar), the label in dim, two spaces between pairs, inset one
  column. Pairs that do not fit are dropped from the right.
- A key that does nothing right now is drawn all dim, or left out.
- Modals that end a task use a button row instead: centred chips, `↵ label` primary in `accent`
  with dark bold text, the rest in `surface0` with bold `text`, two spaces apart.
- Use the key bar for views you browse or edit in; use the button row for a modal that ends a task
  (apply, confirm, open). A view never has both. The primary chip is the one action `↵` performs
  (`↵ apply` in settings, `↵ open pane` in todos/notes).

## Text, numbers, truncation

- Cut long text with `…`; never wrap it into the next column.
- Metadata (owner, key, age, turn, `#N`) is dim and sits on the right. Right-align numbers.
- When a row is too narrow, drop metadata first, then cut the title. The title column is the last
  thing to go. Asks list order of loss: turn, then owner, then key, then cut the title.
- A list has no column-header row: columns run mark, header, title on the left and own, key, age,
  turn dim on the right.

## Empty, loading and error states

- Empty: one dim line in the body, inset one column: `no open asks`, `loading…`,
  `no ask matches the filter`.
- Too small: one yellow line, `widen the popup — asks needs 60×12, this is W×H`.
- A failed action: the status row in red; a success: the status row in green; a note: dim.
- Lost connection: a red label at the start of the rule under the title
  (`▲ bus unreachable — read-only, retrying`), a yellow status row, and the keys that would write
  drawn dim.
- A popup program keeps the terminal's own background; herdr's popup frame marks the edge. Do not
  paint `panel_bg` in a 256-colour program, because the nearest grey (234) is neutral, not
  catppuccin's blue-black.
