## Context

Measured in a throwaway session (Claude Code 2.1.332, fullscreen, 40-row pane):

- Every scrolled screen pins the prompt of the turn at the top as row 0
  (`❯ <prompt>`, truncated with `…`), and shows a `Jump to bottom` pill on the
  last content row. At the bottom neither is drawn.
- A submitted prompt row starts `❯ `; each answer block starts `⏺ ` (tool
  calls too); collapsed tool groups (`Read 2 files`) carry no marker.
- PageUp/PageDown move half the viewport (16 rows here), with no acceleration.
- One wheel notch moves one row when notches are at least ~50 ms apart; closer
  notches accelerate (6 notches 20 ms apart moved 8 rows).
- Ctrl+End jumps to the bottom (`scroll:bottom`).

## Decisions

1. **Server-side, as a socket method.** The screen, the manifests and the PTY
   are the server's; the TUI and any API client get the same behavior. The
   operation is a pending state machine in the headless loop, like
   `PendingAltScreenRead`, not a thread.
2. **Search from the bottom.** Jump to the bottom first, so the first prompt
   found going up is the last one. Page up (no acceleration) until a prompt row
   is visible below the pinned rows. The pinned row is never taken as a prompt,
   because it can show the last prompt while the screen is in the middle of the
   answer, where a later `⏺` (a tool call) would be mistaken for the start.
3. **Align by text.** The first answer row after that prompt is the target; it
   is found again after every step by its text (cut before a gap of 3+ spaces,
   so the pill does not change it), taking the lowest copy not below its last
   row. PageDown while the distance is more than half the region, else one
   wheel notch at least 70 ms after the previous one. If the prompt's answer is
   not on screen yet (a long prompt), the prompt row is the target until the
   answer row shows.
4. **Stops.** Done when the target is at or above the first content row, or
   when a step no longer moves the screen (the app is at its bottom: the whole
   answer is already visible). An overshoot (target gone) takes one notch back
   up and ends. At the top of the transcript the pinned rows are scanned too;
   with no prompt found the app goes back to the bottom and the call fails with
   `answer_not_found`. A 10 s cap fails with `timeout`.
5. **A step lands when the top of the view moves.** A redraw alone does not
   end a step: a busy agent redraws its spinner, and a jump from the top of a
   160-row transcript took ~110 ms to draw (found live: the first build ended
   a step on an early redraw and aligned on an older turn). A step that has
   not moved the top half of the view in 300 ms did not move it.
6. **Guards.** Refused unless the pane runs a known agent whose manifest has an
   `[answer_anchor]`, the screen is alternate, the agent is not blocked (a
   dialog would take the keys), and no other alternate-screen read or answer
   scroll runs on the terminal. A running one ends with `interrupted` when the
   terminal goes, leaves the alternate screen, changes size, turns blocked or
   gets a direct attach.

## Risks

- A Claude Code redesign of its markers breaks it until the manifest is
  updated (hot-reloadable override, no release needed).
- A prompt typed with a leading `❯`-like glyph, or an answer whose first block
  has no marker, lands one block off.
- Visible scrolling: roughly one PageUp per half screen of answer, then up to
  half a screen of 70 ms notches.

## Verifier

| # | What it proves | Where | Answer key | Pass |
|---|---|---|---|---|
| 1 | Anchor parsing, validation, hot reload | `cargo nextest` engine tests (synthetic manifest) | expected errors / compiled anchor | all pass |
| 2 | Locating a turn and following a row by text | unit tests on synthetic screens (no captured CLI screens) | hand-written row numbers | all pass |
| 3 | The state machine stops, recovers an overshoot, fails at the top, aborts on loss of the alternate screen | unit tests driving a test `TerminalRuntime` with a fake app | expected bytes sent and responses | all pass |
| 4 | Key, help entry, client queue | client shell tests | method sent, help row present bound and unbound | all pass |
| 5 | Real Claude Code, long answer, tool-call answer, from an older turn | throwaway herdr session, live Claude Code, `pane.read --source detection` after the call | row 0 = last prompt, row 1 = first `⏺` of the last answer | 3 of 3 |
| 6 | The key in a real TUI client | debug client in a sized tmux on the throwaway session, `prefix+shift+u` | same as row 5 | pass |
| 7 | Whole suite | `just check` | exit 0 | exit 0 |
