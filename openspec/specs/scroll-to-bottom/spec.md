# scroll-to-bottom Specification

## Purpose

One key takes the focused pane to its bottom, whoever scrolled it up, and answers nothing.

## Requirements

### Requirement: One key to the bottom

The client SHALL bind `scroll_to_bottom` (default `prefix+ctrl+e`) to take the focused pane to its bottom through `pane.scroll_to_bottom`, whether herdr's scrollback or a known agent's own view is scrolled up, also while the agent waits on a question. The key SHALL NOT be typed into the program, and the action SHALL be listed in the `prefix+?` help.

#### Scenario: A blocked agent is scrolled up

- **WHEN** Claude Code waits on a question below its scrolled-up view and the key is pressed
- **THEN** the question shows and is not answered

#### Scenario: Without the prefix

- **WHEN** `ctrl+e` is pressed with no prefix and no direct binding
- **THEN** it goes to the program

### Requirement: It leaves the scrolling modes

From the scroll mode or copy mode the action SHALL leave the mode with the view at the bottom. A direct binding SHALL work in both modes, except while a copy mode search is typed.

#### Scenario: A direct key in the scroll mode

- **WHEN** `alt+e` is bound to `scroll_to_bottom` and pressed in the scroll mode
- **THEN** the pane goes to its bottom and the keys are the program's again

### Requirement: Quoted button words do not count

Claude Code's button for a waiting question SHALL count as a scrolled-up view only on the row right above a horizontal line.

#### Scenario: An answer quotes the words

- **WHEN** an idle Claude Code at its bottom shows the words of that button in its answer
- **THEN** the view counts as being at the bottom
