# esc-while-scrolled Specification

## Purpose

An Esc typed in a scrolled-up pane does not stop the agent that works there by accident: the first one is held, with a note, and a later one stops the agent.

## Requirements

### Requirement: Hold a lone Esc in a scrolled working pane

When a person types a lone Esc in a pane whose agent is working and whose view is not at the bottom, herdr SHALL NOT send it to the program, and SHALL show a note in the centre of that pane saying that the agent was not stopped and that Esc again stops it.

#### Scenario: First Esc while reading back

- **WHEN** the agent works, the view is scrolled up and Esc is pressed
- **THEN** no byte reaches the program and the note shows in that pane

### Requirement: Let a later Esc through

Every Esc within 1 second of the first held press SHALL be swallowed, measured from that first press and never extended. From then until 4 seconds after the first press, Esc SHALL be sent, also while the view is still scrolled up. After that the guard SHALL start over.

#### Scenario: Esc Esc in quick succession

- **WHEN** Esc is pressed again 300 ms after the held one
- **THEN** it is not sent

#### Scenario: Somebody keeps pressing

- **WHEN** Esc is pressed every 300 ms
- **THEN** the first press at 1 second or later is sent

#### Scenario: The note has ended

- **WHEN** Esc is pressed 4 seconds or more after the held one and the view is still scrolled up
- **THEN** it is held as a first press

### Requirement: The scrolled_esc setting

`[ui] scrolled_esc` SHALL accept `jump`, `note` and `off`, with `jump` as the default. With `jump` the held press SHALL also take the view to the bottom; with `note` the view SHALL stay; with `off` Esc SHALL be sent as before.

#### Scenario: Default

- **WHEN** the first Esc is held with no configuration
- **THEN** the view goes to the bottom, and the times of the second Esc still hold

#### Scenario: Off

- **WHEN** `scrolled_esc = "off"` and Esc is pressed in a scrolled working pane
- **THEN** it is sent

### Requirement: Never hold anything else

herdr SHALL send without holding: input from the API, the CLI, another agent or a direct terminal attach; Esc in a popup, in a pane with no agent, or for an agent that waits on a question; Esc with modifiers, Alt chords, escape sequences and pasted text.

#### Scenario: A dialog is open

- **WHEN** the agent is blocked on a dialog and Esc is pressed
- **THEN** it is sent

### Requirement: Release and repeat follow their press

The Release and Repeat events of a held Esc SHALL be swallowed with it, and a Repeat event SHALL NOT count as a second press.

#### Scenario: Esc kept down

- **WHEN** a held Esc stays down past 1 second in a terminal that reports key repeats
- **THEN** no byte reaches the program

### Requirement: When a view is not at the bottom

A view SHALL count as scrolled up when herdr's own scroll offset is above zero or, for an agent on the alternate screen, when the last row above its prompt box, with at most one blank row between, carries the marker of its detection manifest. Up to three rows that hold only a hint at the right edge of the box SHALL be skipped. For Codex and pi, their "to the bottom" button within the last 14 rows of the screen SHALL count instead. With no match, Esc SHALL be sent.

#### Scenario: Claude Code fullscreen

- **WHEN** the row above the prompt box has `Jump to bottom · fn+↓ to scroll`
- **THEN** the view counts as scrolled up, also with one blank row between that row and the box

#### Scenario: A hint above the prompt box

- **WHEN** Claude Code shows `new task? /clear to save 210.3k tokens` at the right edge right above the box, and `Jump to bottom` on the row above it
- **THEN** the view counts as scrolled up

#### Scenario: Codex and pi fullscreen

- **WHEN** the last rows have `↓ Back to bottom · esc` in Codex or `↓ Jump to latest message` in pi
- **THEN** the view counts as scrolled up

#### Scenario: The words are in the transcript

- **WHEN** a higher row says "Jump to bottom" and the last row above the prompt box does not
- **THEN** the view does not count as scrolled up

### Requirement: Typed sync

When Esc is held in the pane it was typed in, it SHALL be held for the panes that share its typing too.

#### Scenario: Synchronized panes

- **WHEN** three panes share typing and Esc is held in the first
- **THEN** none of the three programs receives it

### Requirement: An idle agent's view goes to the bottom

With `jump`, a lone Esc typed in a pane whose agent is idle and whose view is not at the bottom SHALL take the view to the bottom, SHALL NOT be sent, and SHALL show no note. The times of the later Esc SHALL be the same as for a working agent. With `note` or `off` it SHALL be sent.

#### Scenario: Reading back in an idle pane

- **WHEN** the agent is idle, the view is scrolled up and Esc is pressed
- **THEN** the view goes to the bottom, no Esc reaches the program and no note shows
