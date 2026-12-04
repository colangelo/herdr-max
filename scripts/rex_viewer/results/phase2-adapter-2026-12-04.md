# Rex viewer, phase 2 adapter: measured on m4m, 2026-12-04

Change: `openspec/changes/rex-viewer-over-herdr-core` (tasks 2.5, 2.6, 2.7; verifier rows V5, V8, V20, V21).
Issue: https://gitea.cat-bluegill.ts.net/AC-forks/herdr-max/issues/327. Decisions: design.md D12.

Builds: herdr-max 0.16.19 (build 20261203-d8ed020), herdr-core 0.1.23 (`hc`, has `ports` in `hc get` and
`hc attach --passive-size`), Rex server 1.0.0-preview.2 (API revision 31), all on m4m. Method as in phase 1: every
gate ran on its own throwaway stack (`scripts/rex_viewer/stack.sh`: scratch herdr session, the core session herdr starts
for it, scratch Rex server on its own socket with an empty config). ac's herdr, core sessions and Rex were never
addressed. Thresholds are those in tasks.md; none was changed. Raw JSON of every run, the failed ones included:
`results/raw/gates.jsonl` (names `v5`, `v8`, `v20`, `v21`, from 2026-12-04T00:52).

## Result table

| Row | Result | Threshold | Verdict |
|---|---|---|---|
| V5 focus marks seen | a pane that finished in a workspace not on screen was `done`; `session.focus_block` on its Rex block turned it `idle` in 0.33 s (run 1) and 0.45 s (final run). Without a focus move both done panes stayed done for 2 s. A done pane in another workspace stayed done. The done sibling in the same workspace was cleared too | focusing a block clears the pane's unseen mark in `pane.get` | PASS (the sibling effect is a limit, see notes) |
| V8 layout sync, drift | 50 scripted herdr changes (seed 327; mix in the notes) over 33 s; independent rect comparison and the adapter's own `drift` command: 0 differences 0.19 s after the last change, and 0 again after waiting 65 s (one drift timer period); Rex-side drags and zooms: 5 of 5 split drags and 2 of 2 zoom changes taken over by herdr, consistent in 0.65 to 0.67 s | after 50 scripted layout changes, the drift check reports 0 differences | PASS |
| V20 ports and forward | `hc get` listed `127.0.0.1:5173` for the dev-server pane in 0.07 s; the control pane (no listener) listed none and `--open` refused; `forward --open --url-only --detach` printed `http://localhost:53643`; the page through it returned HTTP 200 and the body `V20-OK` (a file served by the dev server); after the forward was stopped, 000. Rex's own `ports` method for the same block: `ports: []` | the forward action lists 5173 for a pane running a dev server on it, and the forward works | PASS |
| V21 status in Rex | (A) a program in a core pane sent OSC 7501 root records: working, blocked, idle, done, working reached Rex's `program_status` in 22 to 31 ms each (worst 0.031 s); one root record; after the block was closed and opened again, the first paint replays the records: still one root (plus the one child the program sent). (B) with `experimental.core_status_mirror`, herdr's status shows in Rex: `working` 32 ms, `blocked` 29 ms, `idle` for a pane nobody saw finish shows as `done` 28 ms, then `pane.mark_seen` shows `idle` 37 ms; one root record | follows working, blocked, idle and done within 2 s, as one root record (no double notify) | PASS |

Regression runs of the phase-1 gates on the new adapter, same day: V1/V2/V4 (PASS; V2's "unprovable session gives no
block" now runs with `--no-core-session-field`, because a 0.16.19 pane carries `core_session`), G7 PASS, G8 PASS,
G10 PASS, `just rex-viewer-smoke` PASS (the smoke test now also calls `session.resize_pane`, `swap_blocks` and
`zoom_block`, and the pin was regenerated for the four new methods).

## Run history (nothing hidden)

| Run | What happened | Fix |
|---|---|---|
| v5 00:52 | FAIL: the adapter only recorded focus the first time it saw a change, so the first real move was swallowed | focus is recorded when the session is first read |
| v8 00:56 | ERROR in the gate script (`StopIteration` while a window had no owned block yet) | the gate's lookup is tolerant of a state in transition |
| v8 00:58, 01:00, 01:02 | FAIL: after the Rex-side drags the adapter churned (closed 2, opened 2, every second). Cause: blocks opened passive in a hidden window were closed when the window came on screen and reopened passive again, because the window was judged hidden from a stale read | passive is off by default; the hidden test now needs a block left in the shown window; a window that lost its passive blocks reopens as the one on screen |
| v8 01:05 | PASS (3 of the 50 counted changes had been refused by herdr) | the gate now counts only changes herdr accepted |
| v21 01:06 | A PASS, B FAIL: B expected Rex `idle` after herdr's `idle`; herdr says `done` for a pane nobody saw finish and the mirror shows `done`, which is right | the gate expects `done`, then `idle` after `pane.mark_seen` |
| final | v5, v20, v21 at 01:15; v8 at 01:17 (PASS, the numbers above) | none |

## Notes

### V8

Mix of the 50 accepted changes in the final run: 12 splits, 2 pane closes, 14 resizes, 6 swaps, 2 zooms, 6 moves of a pane
to another tab or a new tab, 2 tab creates, 2 tab closes, 2 tab moves, 2 renames, 0 balances (the weight was 1 of 32, so
the seed did not draw it). herdr refused 6 more moves (the CLI exited non-zero; the reason was not recorded), not counted. The
independent comparison does not use the adapter's tree code: it compares each herdr pane rect, as a fraction of the tab
area, with the rect Rex gives the block in the window's layout (tolerance 0.04 for cell rounding), plus block sets per
window, zoom, window labels, window order against tab numbers, and session labels. 53 passes ran; one shape difference
was repaired by rebuilding a window (closing its blocks and opening the window again, no program restarted). The adapter's
`drift` subcommand (`herdr_rex.py drift`) is the same check on demand and exits 1 on a difference.

The "map back or re-assert" decision (design.md D12): ratio drags and zoom changes made in Rex are mapped back to herdr,
everything else is re-asserted; who moved is decided by what each side held when they last matched. The five drags used
random splits in random windows, ratios 0.46 to 0.74; the zooms toggled a block that was not zoomed and then restored.

### V5

`pane.mark_seen` takes a `workspace_id`, not a pane. So focusing one done pane clears every unread pane of its workspace
(measured: the done sibling went `idle` too). The plan said "focusing a block clears the pane's unseen mark"; that holds, with
this side effect. A per-pane mark needs a `pane_id` parameter on `pane.mark_seen` (a herdr-side follow-up, not made here).

### V20

`rex forward open --url-only` prints the URL and does not open a browser. The forward lives as long as that process, and its
block is kept in the session named with `-s`; the adapter passes the pane's own Rex session, so no forward block lands in an
unrelated session. The forward action asks `hc get` once per call (core scans processes for `ports`); nothing polls it.

### V21

The plan expected Rex to show nothing for a core program's OSC 7501 (phase 1 already found the opposite) and expected an
`hc attach` re-emit to be needed. Neither is true: core passes the program's records through. Rex shows exactly what the
program sent (a root record, plus a child record when the program sent one with `id=`); there is no duplicate root, live or
after a re-attach. There was nothing for the adapter to filter: the byte path runs through `hc attach`, so a root-only view
would be an `hc attach` option. With `core_status_mirror` herdr's own pane status reaches Rex natively, which is the
original goal of the re-emit row.

## PENDING-GUI (needs a Rex.app client, not run here)

- G6 for real: open an adapter window on Rex.app, switch to another window, wait 60 s, read each hidden terminal's size with
  `hc get`. This decides whether `--passive-hidden` is needed.
- That a split drag with the mouse and a zoom with the keyboard in Rex.app map back the same way as the API calls did (the
  GUI sends the same `session.resize_pane` / `session.zoom_block` and focus calls, but it was not driven).
- That Rex.app really sends `session.focus_block` on a click or a window switch (V5 used the API call).
- `hm/f` (forward) from the GUI: the Lua action was loaded by `rex config check` (48 bindings, 22 actions, 0 errors) but
  not run by a client.
