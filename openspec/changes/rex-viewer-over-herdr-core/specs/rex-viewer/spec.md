## ADDED Requirements

### Requirement: Public interfaces only

The Rex adapter SHALL read herdr only through the public JSON socket API and its events, SHALL
reach programs only by running `hc attach` inside Rex blocks, and SHALL drive Rex only through
the Rex CLI, the Rex server API and `rex do` scripts. It SHALL NOT use herdr's private TUI client
socket or link herdr code.

#### Scenario: no private socket

- **WHEN** the adapter runs for 10 minutes with 4 panes while panes are created, moved and closed
- **THEN** the only herdr socket it opened is the API socket, and the herdr server logs no
  client-protocol connection from it

### Requirement: One block per core pane, on the program's machine

For each herdr pane that runs in herdr-core and is not suspended, the adapter SHALL keep exactly
one Rex block labelled `hm:<pane_key>`. The block SHALL run on the Rex server of the machine whose
herdr-core runs the program, started with no interactive shell configuration, and SHALL run
`hc attach` with that machine's terminal address and an explicit `HC_SESSION`. When the pane ends,
the adapter SHALL close its block.

#### Scenario: pane created and closed

- **WHEN** a core pane is created in herdr and then closed
- **THEN** within 2 s a block `hm:<pane_key>` exists whose foreground process is `hc attach
  <core_address>` with `HC_SESSION` set, and within 2 s of the close the block is gone

#### Scenario: pane on a lab VM

- **WHEN** a pane runs on core machine `vm` with `core_address = vm/t3` and `vm` maps to a Rex host
- **THEN** its block is listed by `rex -S <vm host> block ls` and runs `hc attach t3` on the VM,
  and no `ssh` process runs inside any block for it

#### Scenario: session not provable

- **WHEN** herdr does not report the core session of a pane
- **THEN** the adapter opens no block for it and logs why, and it never assumes `default`

### Requirement: Workspace, tab and pane mapping

The adapter SHALL map each herdr workspace to a Rex session labelled `hm·<host>·<label>`, each
tab to a Rex window with the tab's label, and each pane to a block placed as herdr's layout places
it. It SHALL touch only Rex sessions, windows and blocks that carry its labels.

#### Scenario: rename follows

- **WHEN** a workspace or tab is renamed in herdr
- **THEN** the Rex session or window label matches within 2 s

#### Scenario: ac's own Rex sessions

- **WHEN** Rex holds sessions without an `hm` label
- **THEN** the adapter never closes, renames or adds blocks to them

### Requirement: Pinned Rex version and loud failure

The adapter SHALL record the Rex server version, API revision and the schema digests of the Rex
methods it uses. When any of them differs at start or on reconnect, it SHALL run its smoke test
against a throwaway Rex server before touching any window. On failure it SHALL exit non-zero, post
a herdr notification naming the failing method, and leave every Rex window and herdr pane as it
was.

#### Scenario: Rex update breaks a method

- **WHEN** a Rex method the adapter uses changes its schema
- **THEN** the adapter refuses to run, `notification.list` shows an entry naming the method, and
  the herdr TUI is unaffected

### Requirement: Kill switch

`herdr-rex off` SHALL stop the adapter, keep it from starting again until `herdr-rex on`, and close
every Rex session the adapter owns. No program in herdr-core SHALL end because of it.

#### Scenario: off keeps programs

- **WHEN** `herdr-rex off` runs with 4 adapter blocks open
- **THEN** within 5 s no `hm` session remains, and `hc ls` and herdr's pane list are unchanged

### Requirement: Size follows the screen in use without storms

A core terminal's size SHALL belong to its active viewer. herdr's grid for a core pane SHALL follow
the core terminal's size while another viewer holds it, so `pane read` and detection see what the
program drew. No side SHALL answer a size event with a resize. A Rex block on a window that is not
on screen SHALL NOT take a terminal's size.

#### Scenario: typing in Rex

- **WHEN** ac types in a Rex block of 120x40 for a pane herdr lays out at 90x30
- **THEN** the program sees 120x40, herdr's `pane read --source visible` lines are at most 120
  wide with no wrap artefacts, and the agent status matches the agent's real state

#### Scenario: hidden Rex window

- **WHEN** a Rex window holding adapter blocks is not on screen for 60 s
- **THEN** no terminal in it changes size

#### Scenario: no echo loop

- **WHEN** both the herdr TUI and a Rex block show a pane, and the Rex block is resized once
- **THEN** core emits at most 2 size events for that terminal

### Requirement: Reconcile after outside changes

The adapter SHALL rebuild its state from herdr and Rex after a Rex server restart, a herdr live
handoff or restart, a herdr-core reconnect, and an `events_lost` error. It SHALL key herdr panes by
`pane_key`, never `terminal_id`. A block whose foreground is not `hc attach` SHALL be closed and
opened again.

#### Scenario: Rex restart

- **WHEN** the Rex server restarts and restores adapter blocks as plain shells
- **THEN** within 10 s of reconnecting every adapter block runs `hc attach` again, and no program
  restarted

#### Scenario: herdr live handoff

- **WHEN** herdr live-hands off to a new build
- **THEN** no adapter block is closed or opened, and typing in a block reaches its program
  throughout

### Requirement: herdr keys in Rex

In adapter windows, the herdr chords listed as must-have SHALL run the same herdr action through
the API, and a Rex key mode SHALL repeat h/j/k/l focus or resize until Esc. Rex's own split and
close SHALL be unbound there, and hc's detach key SHALL NOT reach `hc attach`.

#### Scenario: split from Rex

- **WHEN** ac presses herdr's split-right chord in an adapter block
- **THEN** herdr creates the pane and the adapter adds its block to the right

#### Scenario: detach key

- **WHEN** ac presses ctrl+\ in an adapter block
- **THEN** `hc attach` keeps running

### Requirement: Rex remote features on adapter blocks

On a block that runs on the program's machine, file drops, Insert File, Insert Photo and pastes
SHALL reach the program as bracketed pastes, unchanged by herdr-core, with the file present on the
program's machine. Clicking a `localhost:<port>` link SHALL open a forward to that machine's port.
The adapter SHALL expose the listening ports of a pane's programs and SHALL make Rex show herdr's
agent status for the block through an OSC 7501 root record emitted by `hc attach`.

#### Scenario: drop a file

- **WHEN** ac drops a file on an adapter block whose program runs on a lab VM
- **THEN** the program receives `ESC[200~<path>ESC[201~`, and the path exists on the VM

#### Scenario: Claude Code image paste

- **WHEN** ac pastes an image into a Claude Code session in an adapter block
- **THEN** Claude Code attaches the image

#### Scenario: agent status in Rex

- **WHEN** herdr's agent status for a pane becomes blocked
- **THEN** Rex's program status for its block becomes blocked within 2 s, as one root record

#### Scenario: dev server ports

- **WHEN** a program in a pane listens on port 5173
- **THEN** the adapter's forward action for that block lists 5173 and opens a forward to it

### Requirement: herdr exposes the facts a screen needs

herdr SHALL report, as optional fields on pane records, the pane's core session, and for a pane on
a core machine its address and core session on that machine. It SHALL emit `pane.updated` when a
pane's `core_address`, `machine` or core session changes. A server without these fields SHALL
still serve every other method.

#### Scenario: core session present

- **WHEN** a client calls `pane.get` for a core pane
- **THEN** the result carries `core_session`, and an older client that ignores it still parses
  the result

#### Scenario: pane moved onto core

- **WHEN** `pane.respawn_if_idle` moves a pane onto herdr-core
- **THEN** subscribers receive `pane.updated` with the new `core_address`

### Requirement: No typing over a draft typed in Rex

herdr SHALL NOT type a message into a pane while text that ac typed through another viewer, such
as a Rex block, sits unsent at the program's prompt.

#### Scenario: draft in Rex

- **WHEN** ac has typed an unsent draft in a Claude Code pane through a Rex block and an agent
  sends `agent.message` in typed mode to it
- **THEN** the message is queued or refused, and the draft is unchanged
