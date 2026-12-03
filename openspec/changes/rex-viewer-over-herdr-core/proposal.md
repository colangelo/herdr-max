# Rex as a screen over herdr-core terminals

Tracking issue: https://gitea.cat-bluegill.ts.net/AC-forks/herdr-max/issues/327
Related: #328 (option 2, Rex as the only screen: parked), #329 (Rex resume, OSC 7577), #488
(panes nobody views shrank to a small client).

## Why

On 2026-11-25 ac asked for Rex panes as the screen for herdr's terminals, with herdr keeping
agent management and our keyboard shortcuts. On 2026-12-03 he chose option A (#327) and widened
it:

> "A, but consider if this architecture could stay and be efficient, also for having sessions
> on my 2 macs and eventually other agents running on lab vms, while we wait for the rex api to
> stabilize, is there something more that we can do to make it more stable, instead of just a
> trial?"

So this change does not plan a throwaway trial. It plans a shape that can stay: programs live in
herdr-core on each host, herdr manages agents, and Rex is one more screen next to the herdr TUI
and Herdr Mobile. The Rex-specific part is kept small enough to replace when the Rex API moves.
The work on the herdr side (API facts, size handling, reconnect behaviour) helps every screen,
whatever happens with Rex.

## What changes

- **A Rex adapter, `integrations/rex-viewer/`.** It is a separate process with no herdr code
  linked in. It reads herdr's public JSON API and events, and puts one Rex block on each herdr
  pane that runs in herdr-core. Each block runs `hc attach <address>` with the core session
  named explicitly. Workspaces map to Rex sessions, tabs to Rex windows, panes to blocks. The
  adapter closes a block when its pane ends, and keeps labels and layout in step.
- **Pinned Rex version and a smoke test.** The adapter records the Rex server version and API
  revision it was tested on. It runs a smoke test when either changes. On failure it refuses to
  run, posts a herdr notification and leaves everything else as it was.
- **A kill switch.** One command closes every Rex window the adapter owns. No program ends,
  because programs live in herdr-core.
- **Keys.** A Rex `init.lua` fragment maps herdr's chords in adapter windows to herdr actions
  through the API, and adds a Rex key mode for repeated h/j/k/l (#324).
- **Durable herdr-side facts** (shared runtime facts, through the JSON API and events):
  - `core_session` on pane records;
  - herdr's grid for a core pane follows the core terminal's size while another viewer holds
    it, so detection and `pane read` stay right when ac types in Rex;
  - a check that `pane.updated` fires when `core_address` or `machine` changes.
  These are additive optional fields and behaviour. They change no frozen codec.
- **Blocks run where the program runs.** Each block runs `hc attach` on the Rex server of the
  machine whose herdr-core runs the program (Rex for Mac on each Mac, the Rex Linux server on a
  lab VM), reached through Rex's own host connection, never `ssh host hc attach` in a local
  block. Rex's drag and drop, file insert, image paste and localhost links then work. Three Rex
  features see only `hc` and get durable fixes in herdr-core and the adapter: per-block port
  discovery, `rex forward ssh-agent`, and OSC 7501 status. For status, `hc attach` re-emits
  herdr's agent status, so Rex shows it natively. The Rex iOS app sees the same blocks.
- **Phased rollout with written go/no-go thresholds.** Phase 1 measures one Rex window with 3-4
  panes on m4m against the herdr TUI. Then come layout sync for all panes, the second Mac
  (ac-mbm5) and one lab VM. Each phase ends verifiable.

## What does not change

- The herdr TUI stays the main screen and keeps every feature. Rex is optional and additive.
- herdr keeps agent management, detection, resume (`src/agent_resume.rs`), todos, asks and
  notifications. Rex never runs agents directly. Rex's shipped resume rules never see our
  agents, because those agents are children of herdr-core, not of a Rex block (#329).
- herdr-core keeps owning programs. The core runtime (phases 3-5), Herdr Mobile and the
  `herdr-app` spaces document are untouched.
- The private TUI client socket gets nothing new.
- #328 (herdr headless over Rex's API) stays parked until the Rex API is stable and the phase
  results below exist.

## Out of scope

- Sidebar-only herdr client modes in Rex blocks (`--sidebar spaces|agents`, ac's comments on
  #327 of 2026-11-25). They come in a later change once phase 2 shows the block layer holds.
- PTY-backed panes (not in herdr-core), Windows, and Rex on iOS.
- Making herdr an OSC 7577 terminal (#329, "option for later").
