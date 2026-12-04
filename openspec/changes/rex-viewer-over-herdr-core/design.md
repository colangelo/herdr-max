# Design: Rex as a screen over herdr-core terminals

## Context

Facts this design rests on, checked on m4m on 2026-12-03 (read-only):

- **Rex** on m4m now reports server `1.0.0-preview.2`, API `revision 31 (supports 0 to 31)`.
  On 2026-11-15 it reported `0.1.0-preview.19`, so Rex moved a major version in 18 days. Its
  docs tag the CLI and API references "Snapshot" and make no stability promise. Model: session >
  window > block. `rex run --shell=none --env NAME=VALUE --label TEXT -- <cmd>` starts a command
  block with no interactive shell config. That avoids the atuin pty-proxy trap found in #329.
  `rex.on` handlers fire only in `rex do` scripts, never in the config file. A typo in an event
  name registers silently and never fires. Block ids are never reused (firstmate relies on
  this). Key modes stay active until Esc; sequences use `>`.
- **herdr-core** (`hc`): `hc attach [--observe] [--history N] <t | machine/t>`; ctrl+\ detaches.
  The terminal's size belongs to its **active viewer**. An attach that types, a DATA key or a
  FOCUS frame takes the size. `resumed: true` plus AUTOMATIC_INPUT types without taking it.
  This is core-phase5 R7/R8. A first follow-size draft there made 149 000 size events in 12 s
  (core-phase5 design, "Size (F5)"). `hc attach machine/t7` goes through the local core's machine
  line, which already reattaches dropped viewers (`remote/viewers.rs`). herdr-core builds for
  macOS and linux-musl x86_64 and aarch64.
- **herdr's public API already gives most facts a screen needs.** `session.snapshot`;
  `events.subscribe` with `pane.created|updated|closed|focused|moved|agent_status_changed`,
  `tab.*`, `workspace.*` and `layout.updated`; `pane.layout` (rects, split ratios);
  `PaneInfo.pane_key` (stable across restart, move and live handoff); `PaneInfo.core_address`
  (`t7` or `ac-mbm5/t7`); `PaneInfo.machine`; `core_waiting` and its cause; `agent_status`;
  labels; `pane.mark_seen`; `pane.focus_direction`, `pane.split`, `pane.zoom`, `tab.focus` and
  the other actions. `terminal_id` changes on every restart or handoff, so no screen may key on
  it.
- **#488** (fixed in 0.16.18, acb97941): one small client (a 47x23 Rex window) shrank every pane
  that nobody viewed. Any screen that attaches at a size it does not show can repeat that.

## Goals and non-goals

Goals: a Rex screen that can stay for daily use on both Macs and later lab VMs, costs about what
the herdr TUI costs, fails loudly instead of quietly when Rex changes, and can be switched off in
one step with nothing lost. Non-goals: replacing the herdr TUI, or making Rex own programs or
agents (#328).

## The layered shape

```text
 screens (clients)      herdr TUI        Herdr Mobile        Rex (via adapter)
                           │                  │                   │  hc attach <t> per block
 agent management     herdr server  ── JSON API / events ──► rex-viewer adapter
                           │ core client                          │
 program host         herdr-core (per host: m4m, ac-mbm5, lab VM)  ◄┘
```

- **herdr-core = program host, one per machine.** Every program runs there, including on lab VMs
  (`herdr machine add --core`, `pane.split {on}`). A program survives any screen, the herdr
  server's live handoff and a Rex restart.
- **herdr = agent management.** It owns workspaces, tabs, layout, agent status, detection,
  resume, todos, asks and notifications. It is the only authority on what exists and where.
- **Screens = clients.** The herdr TUI, Herdr Mobile (through the `herdr-app` doc and core
  attach) and Rex. A screen holds no state that cannot be rebuilt from herdr plus core.

## Decisions

### D1. The adapter is a separate process that uses only public interfaces

The adapter (`integrations/rex-viewer/`) talks to:

1. herdr's JSON socket API: `session.snapshot` plus `events.subscribe`, then authoritative reads
   after each event, as `socket-api.mdx` § Event subscriptions requires. It resubscribes and
   re-snapshots on `events_lost` or a dropped connection (live handoff).
2. The `hc` CLI, only as the command inside a Rex block: `hc attach <address>`.
3. The Rex CLI and API (`rex run`, `rex block ls --json`, `rex window`, `rex session`, label
   setters, `rex api call`) and one `rex do --all` Lua script for Rex-side events.

It never touches the private TUI socket and never links herdr code, which satisfies the
runtime/client boundary guardrail. Language: a single-file Python script, standard library only,
run with `uv run` (PEP 723). It is off every hot path: it reacts to lifecycle events, never to
bytes. It stays replaceable in one file, and it adds no dependency to herdr's build. One adapter
process runs per herdr server, on that server's Mac, under a launchd agent like herdr's. It
drives the local Rex server and, through `rex -S`, the Rex servers of the core machines its
panes run on (D9).

Rejected: an adapter inside the herdr server, which would tie herdr releases to Rex API churn;
a Rex Lua-only adapter, which cannot stream herdr events because `rex.exec` blocks the handler
loop; and reading the `herdr-app` doc in herdr-core. That doc is per machine and shared with
Mobile, but it has no agent status and no focus events, so it stays a fallback source if the
herdr API is ever unavailable.

### D2. Mapping and identity

| herdr | Rex | Rex label |
|---|---|---|
| server on host H | — | — |
| workspace | session | `hm·<H>·<workspace label>` |
| tab | window | tab label |
| core pane | block running `hc attach` | `hm:<pane_key>` |

The adapter owns only what carries an `hm` label. It never touches ac's own Rex sessions. The
routing key is `pane_key` on the herdr side and the Rex block id on the Rex side. The adapter
keeps that map in memory and rebuilds it from labels on start, so it holds no state file of its
own. PTY-only panes and suspended panes get no block. A `core_waiting` pane gets a block that
shows why it is waiting (a small `hc`-free placeholder), never a stale attach.

Block command, run on **the Rex server of the machine whose herdr-core runs the program** (D9):

```text
rex [-S <host>] run --shell=none --focus=false --label hm:<pane_key> \
        --env HC_SESSION=<core session on that machine> \
        [--split <dir> --ratio <pct> -b <anchor>] -- hc attach --history 10000 <address on that machine>
```

`--shell=none` means no zsh and so no atuin proxy (#329). `HC_SESSION` is always explicit,
because a bare `hc` starts a default core. For a pane on this Mac, the address is
`core_address` and the session is the new `core_session` field (D7). For a pane on a core
machine (`core_address = vm/t3`), the block runs on that machine's Rex server with the address
`t3` and the far core's session (D7). Until those fields exist, the adapter refuses panes whose
session it cannot prove. It does not guess `default`.

A Rex session belongs to one Rex server (Rex API, `client.invoke` § `servers`), so one Rex window
cannot hold blocks from two machines. A herdr tab whose panes run on two machines gets its Rex
window on the machine of its first pane in layout order. Its other panes attach through that
machine's core machine line (`hc attach vm/t3`), carry `·relay` in their block label, and lose
the remote features of D10. Phase 4 counts how often this happens.

### D3. Size: one rule, no storms

Core gives the size to the active viewer. A Rex block that ac types in becomes the active viewer,
and the program redraws at the Rex block's size. That is right: the screen in use owns the size.
Two things must hold around that rule:

- **herdr's grid follows** (herdr-side, durable). herdr parses every core pane for detection.
  If its grid stays at herdr's layout size while the program draws at Rex's size, detection and
  `pane read` see a wrapped or clipped screen. A herdr core pane whose terminal has another
  active viewer follows core's `size` events into its grid, as the phase-5 view already does
  (`follow_far_size`). It does not send its own size back until a herdr client types or focuses
  that pane. The herdr TUI then shows that pane clipped or padded to its rect, with a marker in
  the frame. Herdr Mobile has the same need, so this lives in herdr, not in the adapter. Cost:
  one handled event per size change of a viewed terminal, nothing per byte.
- **No echo loop.** No side ever answers a size event with a resize. The phase-1 measurement
  counts size events per human resize (threshold G5).
- **A Rex block nobody views never takes the size.** That is the #488 analogue. A plain
  `hc attach` takes the size at attach. If Rex reports a tiny size for a window that is not on
  screen, every program in it would shrink. Phase 1 measures what Rex reports for a window not
  on screen. If it is below 80x24, the adapter opens blocks only for the window on screen and
  detaches hidden ones, or herdr-core gains `hc attach --passive-size` (take the size only on
  DATA or FOCUS, never at attach). The second is preferred and is a herdr-core ask.

### D4. Pinned Rex, smoke test, fail loudly

`integrations/rex-viewer/rex-pin.toml` records the Rex server version, API revision and the
SHA-256 of each `rex api describe <method>` output the adapter uses. On start, and on every Rex
server reconnect, the adapter compares:

- all equal: run;
- anything differs: run the smoke test against a throwaway Rex server (`rex server run
  --state-dir <tmp>`, never ac's). The test opens a block running a stub that prints a marker,
  labels it, splits, captures the marker, closes it and checks `block_closed` arrives through
  `rex do`. Pass: run, and print the new pin for a person to commit. Fail: exit non-zero, post
  `notification.show` ("Rex <version> broke the Rex screen: <method>: <error>; herdr TUI
  unaffected"), and do not touch any Rex window.

`just rex-viewer-smoke` runs the same test on demand. It is not part of `just check`.

### D5. Kill switch

`herdr-rex off` (a subcommand of the adapter script) writes `~/.config/herdr-rex/off`, stops the
launchd agent and closes every Rex session labelled `hm·<H>·*`. `herdr-rex on` reverses it. The
adapter refuses to start while the file exists. Closing a block ends only its `hc attach`. The
program keeps running in herdr-core and stays in herdr. Turning it off is always safe. That is the
point of keeping programs in core.

### D6. Reconcile, never assume

The adapter treats every outside change as a fresh read:

- **Rex server restart:** Rex restores adapter windows as plain shells, because `hc attach`
  sends no OSC 7577 report. On reconnect, the adapter closes every `hm:` block whose foreground
  process is not `hc` and opens it again. This does not depend on Rex's resume protocol.
  Later, `hc attach` may report itself over OSC 7577, as the herdr-max client does since #329.
  That needs an `hc --session` flag so the argv carries the session. It is a herdr-core
  follow-up, not required here.
- **herdr live handoff or restart:** programs and Rex blocks are untouched, because blocks
  attach to core, not to herdr. The adapter's subscription drops, so it resubscribes,
  re-snapshots and diffs by `pane_key`. Expected change: none.
- **herdr-core reconnect:** `hc attach` streams end on core loss. Before the adapter reopens a
  block, Phase 1 records whether `hc attach` reattaches by itself, exits, or hangs. A hang is a
  no-go until fixed in hc.
- **Drift check:** every 60 s, and after each burst of events, the adapter compares herdr's
  layout tree with Rex's window inspect output and logs any difference. Phase 2 sets how drift
  is repaired.

### D7. herdr-side API facts (additive, optional)

| Fact | Today | Change |
|---|---|---|
| core session of a pane | only in `pane.orphan.list` | `PaneInfo.core_session` (optional) |
| a machine pane's address and core session on its own machine (D9) | `core_address = vm/t3` only; the far core's session is not exposed | `PaneInfo.machine_address` (`t3`) and `PaneInfo.machine_core_session` (optional), or one documented rule that derives both |
| `core_address` / `machine` changed | unverified that `pane.updated` fires | test it; emit `pane.updated` if not |
| grid follows another active viewer | views only (phase 5) | all core panes (D3) |
| input typed through another viewer | invisible to herdr (`last_human_input_at_unix`, draft guards) | phase-1 test; if `agent.message` can type over a Rex draft, a herdr-core fact for last input per terminal is required before phase 2 |
| server instance id | none (`pong` has version and hostname) | optional `instance` in `pong`, so a screen can tell a handoff from a blip |
| external screen views a pane | none | later: neutral `screen.view.set`/`clear` (pane_key, size, focused), so attention and "seen" count Rex views. Until then the adapter calls `pane.mark_seen` on Rex focus |

Built in phase 2 (herdr side, tasks 2.1-2.4):

- **Size follow** (D3): one thread per server reads core's `size` events for the session's terminals
  (`herdr.session` label filter). A size that is not herdr's own last RESIZE is followed into the grid with
  nothing sent back; a size equal to herdr's own ends the follow. Herdr takes the size back only when its own
  rect for the pane changes. The design text also said "until a herdr client types or focuses that pane":
  that release is not built, because herdr cannot tell a person's keys from an API write at that seam.
  Core terminals of machines (`vm/t3`) and of secondary core sessions are not followed yet.
- **Draft guard** (D7, ac, 2026-12-03: stray keys must not stop a send for good): `agent.message`,
  `agent.prompt`, `pane.send_text` and `pane.send_input` to a core pane are refused with `viewer_draft` while a
  draft typed through another viewer is fresh (10 s after the last key for 3 characters or fewer, else 120 s;
  every draft is long when core gives no `viewer_draft_len`), and never for more than 10 min of waiting. A stale
  draft is cleared with ctrl-u, the message goes ahead, and a log entry names the length and time.
  `pane.send_keys` is never held back. Absent feature or fields means no guard.

Every field is optional with a default and changes no frozen codec. A missing field disables only
the adapter feature that needs it, as the stable endpoint contract requires.

### D8. Keys

The adapter ships `integrations/rex-viewer/rex/herdr-keys.lua`. ac's `init.lua` loads it, and
mac-m4 owns that file through chezmoi. It holds:

- herdr's prefix chord as a Rex sequence or one-shot mode (`client.mode.enter {name="hm",
  once=true}`). Each herdr action in the `panes` and `workspaces / tabs` groups of
  `src/input/keybind_help.rs` is bound to a custom action that calls the herdr API, for example
  `herdr-max pane split --direction right` for the focused block's pane. The pane comes from the
  block label, so the adapter is not consulted per key.
- a `hm-nav` mode: h/j/k/l focus or resize repeatedly until Esc (#324).
- ctrl+\ (hc's detach key) blocked in adapter windows. A detach there would leave an empty
  block. The adapter would reopen it, but it should not happen at all.

Rex's native split and close are unbound in adapter windows, so a pane cannot be created outside
herdr. The parity list (tasks 1.6) records each herdr key as same chord, different chord or
missing.

### D9. Multi-machine: the block runs where the program's core runs

**Decision:** each Rex block runs `hc attach` on the machine where the pane's herdr-core runs,
through Rex's own host connection to that machine's Rex server. That is Rex for Mac's personal
server on each Mac, and the Rex Linux server on a lab VM, reached with `rex -S <host>` (hosts
from `hosts.list`). A block never runs `ssh host hc attach` inside a local block. Only a block
that lives on the remote Rex server is known to Rex as remote, and Rex's file, paste and link
features (D10) depend on that.

- **Programs on a lab VM, herdr on m4m:** the VM is a core machine of m4m's herdr (`herdr
  machine add --core`). Its panes carry `machine` and `core_address = vm/t3`. The VM runs the
  Rex Linux server (no GUI). The m4m adapter drives it with `rex -S <vm host>` and opens blocks
  there that run `hc attach t3` against the VM's core. The adapter's config maps a herdr machine
  name to a Rex host label. A machine with no Rex host falls back to the relay attach
  (`hc attach vm/t3` on m4m, labelled `·relay`).
- **Another herdr, ac-mbm5:** mbm5 runs its own herdr, core and Rex server. Its own adapter drives
  its own Rex server over a unix socket, the same locality rule as firstmate. ac's Rex GUI on m4m
  shows mbm5's sessions as a Rex host. Each adapter drives only the Rex servers of machines its
  herdr server owns panes on.
- **Bonus:** the Rex iOS app sees the same blocks on any of these servers. That gives ac a phone
  screen with Rex's own UI next to Herdr Mobile, at no extra cost.
- ac's `hm5` / `--remote` tab is #333 and does not change here.

### D10. Rex's remote features over `hc attach`

What each Rex feature does when the block runs `hc attach` on the program's machine. Expected
results come from the Rex docs. Phase 1 measures each one (G13-G17).

| Feature | Expected | Why | Making it durable |
|---|---|---|---|
| Drag and drop, Insert File / Insert Photo (`pane.insert_file`, `pane.insert_photo`: "sends files from this device to the terminal and types their paths"), image paste | works | the upload lands on the block's machine, where the program runs; the path arrives as a paste through `hc attach` | verify bracketed paste (`ESC[200~ … ESC[201~`) passes through herdr-core unchanged, and that Claude Code's image paste works |
| Clicking a `localhost:<port>` URL (auto tunnel), `rex forward open host:port` | works | the forward goes to the server's `localhost:port`, whoever owns the listening process | none needed |
| Port discovery per block (`rex forward open BLOCK`, the block `ports` method, the port-change event) | does not work | Rex docs: "The server finds the ports of programs that are still attached to the terminal, so it does not find a daemon's". The dev server is a child of herdr-core's pty; the Rex terminal holds only `hc` | herdr-core reports listening ports per terminal from the pid tree it already knows; the adapter offers them (`rex forward open <host>:<port>` from a Rex action) |
| `rex forward ssh-agent` | does not reach programs | Rex sets a per-terminal `SSH_AUTH_SOCK`; herdr-core's programs do not inherit the Rex terminal's environment | optional: herdr-core terminals point `SSH_AUTH_SOCK` at a stable per-user path that the adapter relinks to the forwarded agent while a forward runs, and back when it ends |
| OSC 7501 program status | likely not shown | herdr-core's emulator consumes the program's OSC 7501 and stores it (`core_status_mirror` relies on that) | `hc attach` re-emits its terminal's stored status (which `core_status_mirror` fills from herdr's agent status) as one OSC 7501 root record to its outer terminal on each change. Rex then shows herdr's working, blocked, idle and done natively. `hc` is the block's foreground program, so Rex trusts the record. Root record only, never a duplicate (firstmate's double-notify trap) |
| Program resume (OSC 7577) | off for these blocks | herdr resumes agents (#329); D6 reopens blocks | no Rex rule for `hc`; `rex skill setup` never run |
| Scrollback and search | partial | Rex sees only what came through the attach (an attach redraws the screen, plus `--history`) | herdr-core keeps the full history (`hc read <t>`); herdr's own search and `pane read` stay the full record |

The three rows marked herdr-core or adapter work (ports, ssh-agent, OSC 7501) are what make this a
screen that stays rather than a trial. Each is a herdr-core ask or an adapter task in tasks.md
phase 2. Each has a test row in the verifier table.

### D11. Where each piece lives

| Piece | Location | Owner |
|---|---|---|
| adapter script, pin, smoke test | `integrations/rex-viewer/` in herdr-max | herdr |
| Rex keys and mode fragment | `integrations/rex-viewer/rex/herdr-keys.lua`, loaded from `~/.config/rex/init.lua` | herdr writes it; mac-m4 installs through chezmoi |
| launchd agent | `integrations/rex-viewer/launchd/` template | herdr; installed per Mac |
| herdr-side facts (D3, D7) | `src/api/schema/panes.rs`, `src/pane/runtime_io/core_backend/` | herdr |
| `hc attach --passive-size`, `--session`, OSC 7577 report, OSC 7501 re-emit, ports per terminal, stable `SSH_AUTH_SOCK` | herdr-core repo | herdr-core (asks) |
| Rex Linux server on a lab VM, host entry on the Macs | the VM; `rex hosts add` | phase 4 owner (infra for the VM) |
| machine name to Rex host map | `~/.config/herdr-rex/hosts.toml` | per Mac |
| measurement scripts | `scripts/rex_viewer/` | herdr |

### D12. Phase-2 adapter decisions (built 2026-12-04, issue 327)

Measured on a scratch stack: `scripts/rex_viewer/results/phase2-adapter-2026-12-04.md`.

- **Core session.** The pane record's `core_session` is used as it is; no `hc get` proof runs for such a pane. The
  label proof of phase 1 stays as the fallback for a server without the field (`--no-core-session-field` makes the
  adapter act like one, which is how the "unprovable gives no block" check still runs).
- **Layout sync: herdr is the authority, with two exceptions.** Every pass (a herdr `layout.updated`, any Rex view
  change, and the 60 s timer) compares herdr's split tree for each tab with the tiled layout of the Rex window that
  shows it, as trees whose leaves are pane keys. A difference is repaired in the cheapest way that works:
  a ratio with `session.resize_pane`; a pane order with `session.swap_blocks`; a shape (a split that moved, a pane
  that joined another place) by closing the window's blocks so the next pass opens the window again from herdr's tree
  (only `hc attach` ends, no program; at most 4 rebuilds of one window in 5 minutes, then it is left and logged);
  window order with `session.move_window`; zoom with `session.zoom_block`. A pane moved to another tab or workspace
  has its block closed and opened where the pane is now.
- **Map-back decision.** A split drag and a zoom change made in Rex are **mapped back** to herdr
  (`layout.set_split_ratio` with the path, `pane.zoom`); everything else is re-asserted. Reason: Rex reports no
  event kind for a drag, only `session_view_changed`, so the adapter learns of it only by comparing; a drag is a
  person's intent (re-asserting would snap it back and fight the hand), and it is the one structural change Rex keeps
  once its native split and close are unbound (D8). Who moved is told by memory: the adapter keeps, per Rex window,
  the herdr tree and zoom the window last matched. If herdr still has that and Rex differs, Rex moved (map back);
  if herdr has changed since, herdr wins (re-assert). The first sight of a window is herdr's. After a map-back the
  remembered ratio is the one just sent, so a drag in progress (many events) is followed, not fought. Mapping back is
  skipped while the tab has panes without a block (herdr's tree paths would not equal Rex's), where it re-asserts.
  herdr clamps ratios to 0.1-0.9; a drag outside that is re-asserted to the clamp on the next pass.
- **Focus marks seen.** The adapter reads the session view on every Rex `session_view_changed` of a session it owns.
  When a person moves focus (the active window's focused block changes, and the old block still exists) onto an
  adapter block whose pane is `done` (finished unseen), it calls `pane.mark_seen` for that pane's workspace.
  `pane.mark_seen` takes a workspace, not a pane, so unread siblings in that workspace are marked too (V5 measured it).
  A per-pane mark needs a `pane_id` parameter on `pane.mark_seen`, a herdr-side follow-up. The adapter's own focus
  moves (it never sets focus except to zoom a block herdr zoomed) and focus that moved because a block closed do not mark.
- **Block labels carry the block's kind.** `hm:<pane_key>`, then optional suffixes after U+00B7: `wait:<cause>` for a
  `core_waiting` pane (a placeholder block that prints why the pane waits and runs nothing else; closed and replaced by
  the attach when core answers, or when the cause changes) and `passive`. The pane key is everything before the first
  U+00B7. `herdr-keys.lua` and the gate scripts parse it that way.
- **`hc attach --passive-size` is opt-in** (`--passive-hidden`, default off). With it, blocks opened in a Rex window
  that is not on screen start passive (they never set the core size), and when the window first comes on screen they are
  closed and opened again without the flag (a window that lost all its blocks that way opens again as the one on
  screen). It stays off because G6 (does Rex.app report a tiny size for a hidden window) is PENDING-GUI: without that
  number the flag costs a flash of the tab on its first visit for a risk not shown to exist. Blocks already start at
  herdr's pane size.
- **Ports.** `herdr-rex forward --pane <id>` lists the pane's program's listening ports from `hc get` (core feature
  `max.ports`, asked once per call because core scans processes for it, never polled); `--open [--port N]` opens
  `rex forward open <host>:<port>` in the pane's Rex session (`--url-only` prints the URL without opening a browser;
  `--detach` leaves it running and prints JSON with the URL and the pid). With several ports and no `--port` it lists and
  forwards none. `herdr-keys.lua` binds it to `hm/f`.
- **OSC 7501.** Nothing to filter in the adapter. Core passes a program's records through to `hc attach`, and Rex shows
  exactly the records the program sent, as it sent them: one root record, plus a child record when the program itself
  sent one with `id=`. A re-attach replays the same records once, not twice. The byte path runs through `hc attach`,
  not through the adapter, so a root-only view would be an `hc attach` option (herdr-core), not an adapter job. With
  `experimental.core_status_mirror`, herdr's own status of a pane (working, blocked, idle, or done for a pane nobody
  has seen finish) appears in Rex as the pane's root record within about 40 ms.

## Efficiency: what each layer costs and how it is measured

Per byte of program output:

| Path | VT parsers | Hops |
|---|---|---|
| herdr TUI | core, herdr server (detection), outer terminal app (Ghostty) | core → herdr server → frame diff → herdr client → outer pty → app |
| Rex | core, herdr server (detection, unchanged), Rex server | core → `hc attach` (pass-through, small escape scan in `attach.rs`) → Rex pty → Rex server → Rex GUI |

Both paths parse three times. Rex adds one `hc attach` process per block and one unix-socket hop.
It drops herdr's frame diff and client render when no herdr TUI client views that tab. A pane on
a lab VM is parsed on the VM by its core and by the VM's Rex server. Its bytes then cross the
network twice: once on Rex's host connection to the GUI, and once on herdr's core machine line to
m4m's herdr for detection. Phase 4 measures that traffic. A `·relay` pane crosses once and then
takes the local path. The herdr-side changes add
work only per size event and per API request, never per byte, so the multiplicative-path rule's
1-vs-15-pane profile is needed only if D3's follow code touches the parser thread. In that case
`just bench-render-scale` runs before and after.

Measured in phase 1 (`scripts/rex_viewer/measure.sh`): echo latency through each path with one
driver, CPU-seconds and macOS footprint (not RSS) of every process in each chain, at idle and
under a scripted burst. Thresholds are in tasks.md and fixed before the first run.

## Risks

| Risk | Effect | Mitigation |
|---|---|---|
| Rex beta churn (0.1 → 1.0 in 18 days) | adapter breaks on an update | D4 pin and smoke test; adapter refuses and notifies; herdr TUI unaffected; kill switch |
| Resume overlap (#329) | after a Rex restart, blocks come back as shells; Rex's Claude rule could try to resume an agent | D6 reconcile closes and reopens; agents are not Rex children, so Rex's rules never match them; `rex skill setup` is never run |
| Key parity | a habit chord does nothing or reaches the program | D8 parity list with a must-have threshold (G9); prefix caught by Rex before the block |
| Layout sync drift | Rex split ratios differ from herdr's; user drags a Rex split | herdr is the authority; drift check (D6); phase 2 decides map-back (`layout.set_split_ratio`) or re-assert |
| Hidden Rex windows report a tiny size | programs shrink, footers clip (#488 again) | D3: measured in phase 1; `--passive-size` or attach only on screen |
| Size fights between herdr TUI and Rex | redraw churn, wrong detection | D3 follow rule; G5 counts size events |
| Typing over a draft typed in Rex | herdr `agent.message` lands in ac's draft | phase-1 test G12; no-go until covered |
| ctrl+\ in a block | empty block | blocked in adapter windows (D8); adapter reopens |
| Rex GUI is Mac-only | lab VMs have no Rex GUI | the VM runs the headless Rex Linux server; the GUI runs on the Macs (D9) |
| Remote features depend on where the block runs | a block that runs `ssh host hc attach` locally loses drag and drop, file insert and link handling | D9: blocks run on the program machine's Rex server; `·relay` fallback is labelled; G13-G14 |
| Port discovery, ssh-agent forwarding and Rex's status see only `hc` | Rex's per-block ports, agent and status features stay empty | D10 durable fixes in herdr-core and the adapter; G15-G17 record the gap before and the fix after |
| A herdr tab spans two machines | one Rex window cannot hold both | first pane's machine hosts the window; the others go `·relay` (D2) |
| An agent socket relinked for every program (ssh-agent fix) | a forwarded agent reaches programs ac did not mean to give it | opt-in per Mac, off by default; ac decides (open question) |
