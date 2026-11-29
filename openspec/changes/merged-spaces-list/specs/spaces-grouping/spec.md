## ADDED Requirements

### Requirement: One setting chooses per-host groups or one merged list

`ui.spaces_grouping` SHALL accept `"per-host"` (the default) and `"merged"`.
The client SHALL read it at startup and on `reload config`, with no restart.
An unknown value SHALL produce a config diagnostic and act as `"per-host"`.
The setting SHALL take effect only when the client knows more than one
machine. With `"per-host"`, the sidebar SHALL draw exactly as it did before
this change. The setting SHALL be client-side only: no server state, API
method, snapshot field or wire change.

#### Scenario: Default is unchanged

- **WHEN** a config without `spaces_grouping` is loaded with two machines connected
- **THEN** the sidebar shows one machine row per machine, each followed by its own spaces, as before

#### Scenario: Reload switches the layout

- **WHEN** `spaces_grouping = "merged"` is written to the config and `reload config` runs
- **THEN** the next frame shows one spaces list with no machine rows for online machines

#### Scenario: Unknown value

- **WHEN** the config says `spaces_grouping = "flat"`
- **THEN** a diagnostic names `ui.spaces_grouping` and the sidebar stays per host

### Requirement: The merged list orders spaces across machines

In merged mode, the spaces of every online machine that has a snapshot SHALL
form one list, sorted under the client's own `ui.workspace_sort`. Under
`"priority"`, unpinned units SHALL sort by the slot of their best agent in
`ui.workspace_order`, then by the client's agent recency (most recent first),
then by machine order, then by the machine's own order.

#### Scenario: Priority interleaves machines

- **WHEN** Local has spaces A (idle) and B (working), and remote R has space C (blocked), under `workspace_sort = "priority"`
- **THEN** the list is C, B, A

#### Scenario: Recency breaks a tie across machines

- **WHEN** Local's space A and R's space C both have a working agent, and C's agent changed state after A's
- **THEN** C is listed before A

### Requirement: Pins, manual order and worktree groups in the merged list

Pinned units SHALL come before all unpinned units, ordered by machine order
and then by pin order. Under `ui.workspace_sort = "manual"`, unpinned units
SHALL sort by machine order, then by each machine's own order. A top-level
space and its worktree children SHALL move as one unit.

#### Scenario: Pins by machine, then by pin order

- **WHEN** R has pinned space P1, and Local has pinned P2 and then P3
- **THEN** the list starts P2, P3, P1, whatever the agent states are

#### Scenario: Manual keeps each machine's order

- **WHEN** `workspace_sort = "manual"`, Local's order is A, B and R's order is C, D
- **THEN** the list is A, B, C, D

#### Scenario: A worktree group stays whole

- **WHEN** a parent space and two linked worktrees on R rank above a Local space
- **THEN** all three rows of the group are listed together, above the Local space

### Requirement: Each merged row shows its machine

The space row token `machine` SHALL resolve to the machine's label in merged
mode only, and to no value in per-host mode or with one machine. The default
space rows SHALL include it. The token SHALL use the secondary style and SHALL
accept the token style rules, including `hide`.

#### Scenario: Per-host rows ignore the token

- **WHEN** the rows include `machine` and the setting is `"per-host"`
- **THEN** no space row shows a machine label

### Requirement: Duplicate names and the collapsed sidebar

Two spaces with the same name on two machines SHALL be two rows, each with its
own machine label and its own target. In the collapsed sidebar, each merged
row SHALL begin with the first character of its machine's label.

#### Scenario: Same name on two machines

- **WHEN** Local and R both have a space named `api`
- **THEN** two `api` rows are listed, one tagged `Local` and one tagged `R`, and clicking each focuses the space on its own machine

#### Scenario: Collapsed sidebar

- **WHEN** the sidebar is collapsed in merged mode
- **THEN** each row draws the machine initial, the jump symbol and the state icon within the 4-cell column

### Requirement: Machines that are not online sit at the end

In merged mode, a machine that is not online, or has no snapshot, SHALL appear
after every online row. It SHALL show its existing status row (status glyph,
auth and error signals, collapse toggle), followed by its cached spaces in its
own order. Those spaces SHALL be dim and SHALL have no jump number. Online
machines SHALL have no row of their own. When the machine is online again with
a snapshot, its spaces SHALL rejoin the merged order.

#### Scenario: A machine drops offline

- **WHEN** R goes offline while its space C is the first row
- **THEN** C moves to the end, under R's status row, dim and without a number, and the other rows are renumbered from 1

#### Scenario: Needs authentication

- **WHEN** R needs authentication
- **THEN** R's status row shows `! auth` and clicking it opens the machine diagnostics, as in per-host mode

#### Scenario: Never connected

- **WHEN** a configured machine has no snapshot yet
- **THEN** only its status row is shown, at the end of the list

### Requirement: Numbers and keys follow the merged list

In merged mode, the jump symbols SHALL number the online rows in the order they
are drawn, motion included: `1`-`9`, then `a`-`z`. `switch_workspace N`, the
navigate-mode digits, `previous_workspace`/`next_workspace` and navigate
up/down SHALL all use that same sequence. A target on another machine SHALL
focus that space and make its machine active. Rows on machines that are not
online SHALL NOT be reachable by these keys.

#### Scenario: A number reaches another machine

- **WHEN** row 2 is R's space C and the active machine is Local
- **THEN** `prefix+2` makes R active and focuses C

#### Scenario: Next wraps across machines in drawn order

- **WHEN** the focused space is the last online row
- **THEN** `next_workspace` focuses the first row, whichever machine it is on

### Requirement: Creating, moving and collapsing keep their per-machine rules

In merged mode:

- a new space SHALL be created on the active machine, and the footer SHALL
  name that machine;
- a drag SHALL pick up only a top-level space of the active machine and SHALL
  offer drop slots only between that machine's rows;
- a drop over another machine's row SHALL show no indicator and SHALL send no
  request;
- worktree-group collapse SHALL stay per machine and per group.

#### Scenario: Drop on another machine

- **WHEN** a Local space is dragged over R's row and released there
- **THEN** no move request is sent and the order is unchanged

#### Scenario: New space

- **WHEN** the active machine is R and `new` is clicked
- **THEN** the space is created on R and is revealed in the merged list

### Requirement: Mobile and motion use the same order

In merged mode, the mobile switcher SHALL list spaces in the merged order. With
`sort_motion = "bubble"` and the client's `workspace_sort = "priority"`, a
re-sort of the merged list SHALL bubble its rows, one unit per step, as the
per-host list does. The jump order SHALL follow the drawn order during the
motion.

#### Scenario: Phone width

- **WHEN** the client is narrower than `mobile_width_threshold` in merged mode
- **THEN** the switcher lists spaces in the same order as the desktop list, each labelled `machine · name`

### Requirement: The change is done only when every verifier row passes

The change SHALL count as done only when every row V1-V18 of the table below
passes. The rows marked "test" SHALL be unit or client-shell tests with
synthetic snapshots (no PTYs). They SHALL build two or more endpoints through
the existing endpoint test helpers in `src/client/shell/tests/endpoints.rs`.

#### Scenario: Required tests

- **WHEN** the builder reports #420 done
- **THEN** the report gives the result of every row below, and none failed

| Id | Test | Kind | What it proves | Answer key | Pass |
|---|---|---|---|---|---|
| V1 | `openspec validate merged-spaces-list --strict` | plan check | the plan is complete | OpenSpec schema | exit 0 |
| V2 | `spaces_grouping` parses `per-host`, `merged`, unset; unknown value | test (config/model.rs) | the setting and its fallback | per-host default; diagnostic names `ui.spaces_grouping` | all pass |
| V3 | set `merged`, then `reload_client_config` | test (client shell) | applies on reload, no restart | next frame has no machine row for an online machine | pass |
| V4 | existing endpoint sidebar render tests, unchanged, plus `per-host` with `machine` in the rows | rendered-layout test | per-host mode is byte-for-byte unchanged | the current expected buffers; no label text on space rows | all pass, no expectation edited |
| V5 | Local A idle, B working; R C blocked; priority | test (merged_spaces) | cross-machine rank | C, B, A | pass |
| V6 | same rank, R's agent changed later | test (merged_spaces) | recency tie-break uses client recency, not `state_change_seq` | C before A, even when A's `state_change_seq` is higher | pass |
| V7 | R pins P1, Local pins P2 then P3 | test (merged_spaces) | pin rule | P2, P3, P1 first | pass |
| V8 | manual sort, two machines | test (merged_spaces) | manual = machine order, then own order | A, B, C, D | pass |
| V9 | a group of 3 on R ranks above a Local space | test (merged_spaces) | a unit never splits | group rows contiguous | pass |
| V10 | drawn jump symbols compared with `switch_workspace` and navigate-digit targets, during a bubble motion too | test (client shell) | numbers, keys and drawing agree | each drawn digit's key targets that row's (endpoint, workspace) | pass |
| V11 | `prefix+N` on a row of another machine; `next_workspace` at the last row | test (client shell) | cross-machine focus through `focus_or_activate` | activation of R plus `workspace.focus` for that id; wrap to row 1 | pass |
| V12 | R offline, connecting, needing auth, and without a snapshot | rendered-layout test | offline blocks at the end, status row and hits kept, no numbers | status row last with `! auth`; dim rows; `MachineHit` present; online rows renumbered | pass |
| V13 | R comes back online | test (client shell) | its rows rejoin the merged order | R's blocked space is first again after the motion settles (instant motion in the test) | pass |
| V14 | `api` on Local and on R | rendered-layout test | duplicate names stay apart, tagged | two rows, `Local` and `R` tags; each click targets its own endpoint | pass |
| V15 | drag a Local space over R's row and release | test (client shell) | no cross-machine move | no drop indicator, no `workspace.move` action | pass |
| V16 | collapsed sidebar, narrow; mobile width | rendered-layout test | collapsed `{initial}{jump}{icon}` fits 4 cells; mobile follows the merged order | expected buffers; mobile targets in merged order | pass |
| V17 | `just check` | suite | nothing else broke, on every target the check covers | the repo's own suite | exit 0 |
| V18 | beta via `herdr-dogfood` on m4m with ac-mbm5 connected, `spaces_grouping = "merged"`; then mbm5 offline; then `"per-host"` and reload | live check (real client) | the real sidebar is one list, tags show, offline block at the end, reload flips back | `tmux capture-pane -e` of the sidebar for each state, attached to #420 | the three captures match V5, V12 and V4 |
