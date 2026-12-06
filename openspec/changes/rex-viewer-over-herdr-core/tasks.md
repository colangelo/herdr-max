## 0. Plan

- [ ] 0.1 This change, validated with `openspec validate rex-viewer-over-herdr-core --strict`, reviewed by the herdr lead and landed
- [ ] 0.2 herdr-core asks filed on the herdr-core tracker, each linking #327: `hc attach --passive-size`, `hc --session`, OSC 7501 re-emit in `hc attach`, listening ports per terminal, optional stable `SSH_AUTH_SOCK`, OSC 7577 report from `hc attach` (later)
- [ ] 0.3 Fork issues opened before work starts (one per phase, `[fork]` titles, linking #327)

## 1. Phase 1: measure one Rex window on m4m (go/no-go)

Setup: everything runs against throwaway servers. That means a scratch herdr session (the
`herdr-throwaway-repro` skill, `SHELL=/opt/homebrew/bin/zsh`), a scratch core session
(`HC_SESSION=rex-trial`) and a throwaway Rex server (`rex server run --state-dir <tmp>`), as in
#329. ac's own herdr, core and Rex server are never touched. One Rex window holds 4 panes: two
Claude Code panes (test settings `direct-noconnectors`), one shell, and one pane running the
echo probe. The adapter here is the phase-1 cut: open, label, close and reconcile, with no layout
sync beyond the initial split. Heavy jobs go under `m4m-heavy`, with at most 7 niced load jobs,
announced to manager-lab first.

The thresholds below were fixed on 2026-12-03, before any measurement. A phase-1 result that
misses one is a **no-go** for phase 2 until it is fixed, or until ac accepts the miss in writing
on #327. A threshold is never moved after a run.

| Gate | Measurement | Go when |
|---|---|---|
| G1 echo latency | One driver keeps one Rex API connection open and sends a key to the block. The probe program echoes a marker, and the driver timestamps when the marker appears in the Rex server's screen. 500 samples per path: (a) a Rex block running the probe directly, (b) a Rex block running `hc attach` to a core terminal running the probe, (c) the herdr TUI path (`pane.send_input` → `pane.wait_for_output`) to the same core terminal. GUI paint is excluded and is the same for (a) and (b) | (b)−(a): median ≤ 3 ms and p95 ≤ 10 ms. (b) ≤ (c) + 5 ms at the median |
| G2 CPU | CPU-seconds of every process in each chain. Rex chain: core, herdr server, `hc attach` ×4, Rex server. TUI chain: core, herdr server, herdr client. Measured (i) idle with 4 idle agents for 5 min and (ii) during a burst where each pane prints 20 MB of mixed text and escapes in 60 s | idle: the Rex-only processes total ≤ 0.5 % of one core. Burst: Rex chain ≤ 1.5× the TUI chain |
| G3 memory | macOS `footprint` (not RSS) after the burst, with 10 000 lines of history per pane | each `hc attach` ≤ 15 MB; Rex server growth for the 4 blocks ≤ 200 MB |
| G4 scrollback and search | A marker printed 5 000 lines before attach, and one printed after attach, found by `rex capture --trim` and by Rex's find; `hc read` still holds lines older than the attach history | **Corrected 2026-12-03:** 4/4 panes find, in Rex, every marker that herdr-core still holds (`hc read`), and the marker printed after attach. *Original target, kept for the record:* "4/4 panes find both markers; `hc read` has the full history". It was changed because phase 1 showed herdr-core keeps about 9.6 k rows (4.6 k in a narrow pane), less than the 5 000-line marker distance the gate assumed for every pane width, so the miss was the gate's, not the viewer's. Decided by manager-lab on the lead's recommendation (desk row gestore-lab.a1203-07, F27). |
| G5 resize and size storms | `rex resize` a block, then read the program's size (`stty size` probe) and herdr's `pane read` widths. Count core `size` events per human resize with the herdr TUI and Rex both attached, for 60 s | program size updates ≤ 200 ms. Once D3's follow is in (or measured as unneeded), herdr's grid matches the program's size. ≤ 2 size events per resize; 0 events with no resize |
| G6 hidden Rex window | Switch to another Rex window for 60 s; read `hc get` cols and rows of every terminal in the hidden one | no size changes (a #488 regression is a no-go) |
| G7 core reconnect | `hc server restart` of the scratch core session only | every block shows its program again within 10 s with no person acting, or ends with a visible message and the adapter reopens it within 10 s. No block hangs taking keys to nowhere |
| G8 herdr live handoff | `server live-handoff` of the scratch herdr session | 0 blocks closed or opened. A key typed every 100 ms during the handoff reaches the program. The adapter resyncs within 5 s |
| G9 key parity | Parity list of every entry in the `panes` and `workspaces / tabs` groups of `src/input/keybind_help.rs`: same chord, different chord, or missing | every must-have works with the same chord (proposed must-have list: focus h/j/k/l, split right and down, close pane, zoom, next and previous tab, new tab, resize mode with repeat, rename); ≥ 90 % of the two groups mapped; ctrl+\ never detaches |
| G10 kill switch | `herdr-rex off` with 4 blocks open | no `hm` session within 5 s; `hc ls` and herdr's pane list unchanged |
| G11 smoke test catches a break | Run the smoke test against a shim `rex` that changes one method's schema | exits non-zero, names the method, posts a herdr notification |
| G12 draft safety | Type a draft in a Claude Code block through Rex, then `herdr agent message <pane> --mode typed` | the message is queued or refused; the draft is unchanged. A fail blocks phase 2 until D7's input fact exists |
| G13 files, photos, pastes | Drag a file onto a block, use Insert File and Insert Photo, paste text and an image into Claude Code. A byte log of the core terminal's input checks the bracketed paste | the program receives `ESC[200~…ESC[201~` unchanged; the path exists on the program's machine; Claude Code attaches the pasted image |
| G14 localhost links | Run `python3 -m http.server` in a pane, click the printed `localhost` URL in Rex, and try `rex forward open host:port` | both open a working forward to the program's machine |
| G15 port discovery (expected gap) | `rex forward open <block>` and the block `ports` method for that pane | phase 1 passes when the result matches the expectation (no ports found) and is recorded. Phase 2 gate: the adapter's forward action lists the port (row V20) |
| G16 ssh-agent (expected gap) | `rex forward ssh-agent`, then `ssh-add -l` in the pane's program | phase 1 passes when the result is recorded (expected: the program does not see the forwarded agent). The fix is optional and waits for ac |
| G17 OSC 7501 (expected gap) | A program in the pane prints an OSC 7501 record; read Rex's program status for the block | phase 1 passes when the result is recorded (expected: Rex shows nothing). Phase 2 gate: herdr's status shows in Rex through `hc attach` (row V21) |
| G18 ac's own feel check | ac types in one adapter window opened on his real Rex for a working session, on the phase-1 build | ac says it feels no slower than the herdr TUI (judgement; not run by the builder) |

- [x] 1.1 `scripts/rex_viewer/echo_probe.py` and `scripts/rex_viewer/measure.sh` (G1-G3), with chain process lists and `footprint` sampling
- [x] 1.2 Phase-1 adapter cut in `integrations/rex-viewer/herdr_rex.py`: snapshot, subscribe, open, label, close, reconcile by `pane_key`; `--shell=none`; explicit `HC_SESSION`; refuse unprovable sessions
- [x] 1.3 Pin file and smoke test (`integrations/rex-viewer/rex-pin.toml`, `just rex-viewer-smoke`); shim-`rex` test (G11)
- [x] 1.4 Kill switch `herdr-rex off|on` (G10)
- [x] 1.5 Run G1-G17 on the throwaway stack; raw numbers and the method saved under `scripts/rex_viewer/results/phase1-<date>.md`; summary comment on #327 (posted by the lead from that file)
- [x] 1.6 Key parity list (G9) in `integrations/rex-viewer/KEYS.md`, and the first `rex/herdr-keys.lua`
- [ ] 1.7 G18 asked through the gestore desk (one ASK) with the exact command to open the window
- [ ] 1.8 Go/no-go recorded on #327, with each gate's number against its threshold (phase-1 write-up with every number: scripts/rex_viewer/results/phase1-2026-12-03.md; the comment on #327 is the lead's)

## 2. Phase 2: all panes, layout sync, durable herdr-side and core-side facts

- [x] 2.1 herdr: `PaneInfo.core_session`, `machine_address`, `machine_core_session` (optional fields, schema tests, JSON-compat test that an old client parses the new record) (V12)
- [x] 2.2 herdr: `pane.updated` on `core_address` / `machine` / session change, with a test through `pane.respawn_if_idle` (V13)
- [x] 2.3 herdr: core panes follow the core terminal's size while another viewer is active (D3), reusing the phase-5 follow code; unit test plus a live test with a second `hc attach`; `just bench-render-scale` before and after if the parser thread is touched (V7)
- [x] 2.4 herdr (if G12 failed): consume herdr-core's last-input-per-terminal fact in the draft guard of `agent.message` and `pane.send_*` (V15)
- [x] 2.5 Adapter: full layout sync (splits, ratios, zoom, moves) from `layout.updated`; drift check every 60 s; decide the map-back of Rex split drags (`layout.set_split_ratio`) or re-assert, and record it in design.md (V8). Decision in design.md D12; V8 PASS in scripts/rex_viewer/results/phase2-adapter-2026-12-04.md
- [x] 2.6 Adapter: `pane.mark_seen` on Rex block focus; label updates; `core_waiting` placeholder blocks (V5). V5 PASS (0.33 s); `pane.mark_seen` takes a workspace, not a pane (design.md D12); the placeholder was run by hand on a scratch stack, with unit tests, and has no gate row
- [x] 2.7 herdr-core asks landed and taken: OSC 7501 re-emit in `hc attach` (V21); ports per terminal plus the adapter's forward action (V20); `--passive-size` if G6 needed it (V6). V20 and V21 PASS. `--passive-size` is built as an opt-in (`--passive-hidden`, off): G6 is still PENDING-GUI, so whether it is needed is not known (design.md D12)
- [x] 2.8 launchd agent template and install notes (`integrations/rex-viewer/launchd/`; not installed, mac-m4 installs it); `rex/herdr-keys.lua` installed by mac-m4 through chezmoi (still theirs). Also done: re-pin to Rex 1.0.2-preview.1, `--workspace`, passive-hidden on by default (scripts/rex_viewer/results/phase2-close-2026-12-06.md)
- [ ] 2.9 Phase-2 check on m4m with ac's real stack, one Mac first (pane moves canary rule): every core pane has its block, G1-G10 rerun at full pane count, with the same thresholds as phase 1
- [ ] 2.10 `just check` green for the herdr-side commits; beta through `just beta-local`; verified live (`herdr-dogfood`)

## 3. Phase 3: the second Mac (ac-mbm5)

- [ ] 3.1 Adapter and launchd agent on mbm5, driving mbm5's own Rex server
- [ ] 3.2 mbm5 added as a Rex host on m4m; ac's m4m Rex GUI shows mbm5's `hm` sessions
- [ ] 3.3 G1, G7, G8, G13 and G14 rerun with the GUI on m4m and the blocks on mbm5; latency thresholds for G1 here: median ≤ 15 ms above the m4m-local (b) path over the tailnet (V16)
- [ ] 3.4 A sleep and wake of mbm5 (it sleeps often): blocks come back by themselves within 30 s of the wake, with no program restarted (V17)

## 4. Phase 4: one lab VM

- [ ] 4.1 One lab VM (named by ac) added to m4m's herdr as a core machine; herdr-core linux-musl build installed by `hc machine add`
- [ ] 4.2 Rex Linux server on the VM, as a personal server with lingering; added as a Rex host on m4m; `~/.config/herdr-rex/hosts.toml` maps the machine to the host
- [ ] 4.3 Blocks for the VM's panes run on the VM's Rex server (`rex -S`), never through ssh in a local block (V3)
- [ ] 4.4 G13 and G14 on the VM (the file lands on the VM; the forward reaches the VM's port) (V18)
- [ ] 4.5 Network bytes per minute for one busy VM pane on both lines (Rex host connection and core machine line); recorded with no threshold, as input to whether `·relay` should be the default for busy panes (V19)
- [ ] 4.6 Count of mixed-machine tabs in a week of ac's use; decide whether D2's `·relay` rule stays

## 5. Close

- [ ] 5.1 Docs: `docs/next/website/src/content/docs/` page for the Rex screen (setup, kill switch, limits) once phase 2 is go
- [ ] 5.2 #327 closed after phase 4 verified live, with a closing comment on how each row was checked
- [ ] 5.3 Revisit #328 with the phase results

## Gates this plan adds, and their cost

| Gate | Cost per change | Where the number comes from | Review by |
|---|---|---|---|
| Rex smoke test at adapter start when the Rex pin differs | about 5 s per Rex update; 0 when the pin matches | estimate: one throwaway server start plus 6 Rex calls | 2027-03-03 |
| `just rex-viewer-smoke` | about 1 min, run by hand or on a Rex update; **not** in `just check`, so 0 min per herdr change | estimate | 2027-03-03 |
| Phase go/no-go (4 gates) | 1-2 h of agent time per phase for measurement, plus one ac feel check (G18) of about 10 min | estimate from the core-phase5 live tests | each phase end; whole plan by 2027-03-03 |
| "No moving a threshold after a run" | 0 min; a miss costs a written accept by ac on #327 | — | 2027-03-03 |

## Verifier table (required tests)

The answer keys are: the herdr TUI path on the same machine (G1-G3), herdr-core's own records
(`hc get`, `hc read`, core `size` events), herdr's API (`pane.get`, `notification.list`,
`events.subscribe`), Rex's API (`block ls`, `capture`, program status), and byte logs of the core
terminal's input. G18 is ac's judgement and has no answer key. Rows V1-V11 run on the phase-1
throwaway stack; V12-V15 are herdr unit or live tests; V16-V19 are later phases.

| # | Requirement | Proves | Where | Pass when |
|---|---|---|---|---|
| V1 | Public interfaces only | no private socket | `lsof` on the adapter during a 10-min run plus the herdr server log | only the API socket; no client-protocol connection |
| V2 | One block per core pane | open, label, close | live, phase-1 stack | block `hm:<pane_key>` with `hc attach <addr>` and `HC_SESSION` within 2 s; gone within 2 s of the close; unprovable session gives no block |
| V3 | One block per core pane (VM) | block on the program's machine | live, phase 4 | `rex -S <vm> block ls` lists it; foreground `hc attach t3` on the VM; no `ssh` in any block for it |
| V4 | Mapping | labels and ownership | live | renames match within 2 s; non-`hm` Rex sessions untouched (listing before and after is identical) |
| V5 | Mapping / seen | focus marks seen | live, phase 2 | focusing a block clears the pane's unseen mark in `pane.get` |
| V6 | Size (hidden window) | #488 analogue | G6 | no `hc get` size change in 60 s |
| V7 | Size (follow, no storm) | herdr's grid and detection right; no loop | G5 plus the 2.3 unit and live tests | program size ≤ 200 ms; herdr `pane read` width equals the program's; ≤ 2 size events per resize |
| V8 | Mapping (layout) | layout sync and drift | live, phase 2 | after 50 scripted layout changes, the drift check reports 0 differences |
| V9 | Pinned Rex | loud failure | G11 | non-zero exit; notification names the method; no Rex window touched |
| V10 | Kill switch | off keeps programs | G10 | no `hm` session within 5 s; `hc ls` and pane list unchanged |
| V11 | Reconcile | Rex restart, handoff, core reconnect | G7, G8, plus `rex server stop`/start on the throwaway Rex | blocks back on `hc attach` within 10 s; 0 blocks churned on handoff; no program restarted |
| V12 | Facts | new optional fields | unit, `src/api/schema/` tests | fields present for core and machine panes; an old-shape client parses the record |
| V13 | Facts | `pane.updated` on address change | unit or live via `pane.respawn_if_idle` | subscriber gets `pane.updated` with the new `core_address` |
| V14 | Keys | must-have chords, nav mode, detach blocked | G9 parity list, run by hand on the throwaway Rex | every must-have works; ≥ 90 % mapped; ctrl+\ leaves `hc attach` running |
| V15 | No typing over a draft | draft safety | G12 | message queued or refused; draft unchanged |
| V16 | One block per core pane (mbm5) | cross-Mac latency | phase 3 G1 | median ≤ 15 ms above the local path |
| V17 | Reconcile (mbm5 sleep) | wake recovery | phase 3 | blocks back within 30 s of the wake; no program restarted |
| V18 | Remote features (VM) | files and links on the VM | phase 4, G13 and G14 | file exists on the VM; forward reaches the VM's port |
| V19 | Efficiency (VM) | traffic of two lines | phase 4 | numbers recorded (no threshold; measurement only, said here as the weakest case) |
| V20 | Remote features (ports) | port discovery through the adapter | phase 2, after the herdr-core ports fact | the forward action lists 5173 for a pane running a dev server on it, and the forward works |
| V21 | Remote features (status) | herdr status shown natively in Rex | phase 2, after the `hc attach` re-emit | Rex program status for the block follows working, blocked, idle and done within 2 s, as one root record (no double notify) |
| V22 | Remote features (paste) | bracketed paste and image paste | G13 | `ESC[200~…ESC[201~` unchanged in the input byte log; Claude Code attaches the image |
| V23 | Remote features (links) | localhost forward | G14 | the clicked URL loads the program's page |
| V24 | Efficiency | latency, CPU, memory, scrollback | G1-G4 | every threshold in the phase-1 table met |
| V25 | — | it feels right | G18 | ac says so (not run by the builder) |
