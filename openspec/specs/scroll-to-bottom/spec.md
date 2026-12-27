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

### Requirement: It does not depend on the button

`pane.scroll_to_bottom` SHALL give Claude Code, Codex and pi their bottom key also when their screen does not show that it is scrolled up, unless the agent waits on a question.

#### Scenario: A button herdr does not know

- **WHEN** an idle agent is scrolled up, its button is not recognised and the key is pressed
- **THEN** the view goes to the bottom

#### Scenario: A question at the bottom

- **WHEN** the agent waits on a question that shows on the screen and the key is pressed
- **THEN** the program receives nothing

### Requirement: It leaves the scrolling modes

From the scroll mode or copy mode the action SHALL leave the mode with the view at the bottom. Inside both modes `ctrl+e` and a direct binding SHALL do the same without the prefix, except while a copy mode search is typed. In copy mode with text selected they SHALL go to the bottom and stay in the mode with the selection kept.

#### Scenario: No second prefix

- **WHEN** the scroll mode was opened with `prefix+ctrl+u` and `ctrl+e` is pressed
- **THEN** the pane goes to its bottom and the keys are the program's again

#### Scenario: Text is selected

- **WHEN** text is selected in copy mode and `ctrl+e` is pressed
- **THEN** the view goes to the bottom, copy mode stays open and the selection grows to there

#### Scenario: A direct key in the scroll mode

- **WHEN** `alt+e` is bound to `scroll_to_bottom` and pressed in the scroll mode
- **THEN** the pane goes to its bottom and the keys are the program's again

### Requirement: Quoted button words do not count

Claude Code's button for a waiting question SHALL count as a scrolled-up view only on the row right above a horizontal line.

#### Scenario: An answer quotes the words

- **WHEN** an idle Claude Code at its bottom shows the words of that button in its answer
- **THEN** the view counts as being at the bottom
