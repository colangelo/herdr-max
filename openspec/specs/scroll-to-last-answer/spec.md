# scroll-to-last-answer Specification

## Purpose

Jump to the start of the last answer of an agent with one key or one API call.

## Requirements

### Requirement: Scroll an agent pane to the start of its last answer

Herdr SHALL provide a socket method `pane.scroll_to_last_answer` that takes a
`pane_id` and, for a pane running an agent whose manifest declares an
`[answer_anchor]`, scrolls the agent's own alternate-screen view until the
first answer line after the last submitted prompt is the top content row, and
SHALL answer only after the view is there. When the whole last turn already
fits on the screen at the bottom, the call SHALL succeed without scrolling
further down.

#### Scenario: A long last answer

- **WHEN** Claude Code shows the end of a 70-line answer and the method is called
- **THEN** the pane shows the pinned last prompt on row 0 and the answer's first `⏺` line on row 1

#### Scenario: Tool calls inside the answer

- **WHEN** the last answer contains several `⏺` blocks
- **THEN** the view stops at the first `⏺` line after the prompt, not a later one

#### Scenario: Started from somewhere else in the transcript

- **WHEN** the view is scrolled to an older turn
- **THEN** the method still ends at the start of the last answer

#### Scenario: No prompt in the transcript

- **WHEN** no prompt row is found up to the top
- **THEN** the view returns to the bottom and the call fails with `answer_not_found`

#### Scenario: Unsupported pane

- **WHEN** the pane is not on the alternate screen, runs no agent with an anchor, or the agent is blocked on a dialog
- **THEN** the call fails at once and nothing is sent to the pane

### Requirement: Answer anchors are manifest data

Agent manifests SHALL accept an optional `[answer_anchor]` table with
`prompt_line_regex`, `answer_line_regex`, `region` (`above_prompt_box` or
`whole_recent`), `pinned_top_rows` and `bottom` (`end` or `ctrl_end`), validated
like rules, and a manifest reload SHALL apply it.

#### Scenario: Invalid anchor

- **WHEN** an override's anchor has an empty regex list or an unknown region
- **THEN** the override is refused with a warning, as for an invalid rule

### Requirement: One key in the client

The client SHALL bind `scroll_to_last_answer` (default `prefix+shift+u`) to
enter the alternate-screen scroll mode on the focused pane and send
`pane.scroll_to_last_answer`; the action SHALL be listed in the `prefix+?` help
whether bound or not. A failed call SHALL leave the mode and show the error.

#### Scenario: Keys after the jump

- **WHEN** the jump finished and the user presses `ctrl+d`
- **THEN** the pane pages down, as in the scroll mode entered with `prefix+ctrl+u`
