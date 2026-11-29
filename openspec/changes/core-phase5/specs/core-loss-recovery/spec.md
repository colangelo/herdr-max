## ADDED Requirements

### Requirement: A pane attaches again only to the program it attached to

Every core pane, on this Mac and on a machine, SHALL record core's pid and the `herdr.launch` label of the program
its attach showed, taking the pid from its own run's record when core gave none with the run. A reattach, a
restore and a live handoff SHALL treat a live record at the pane's address with another pid (the pane knows one; a
record that shows none counts as another) or another launch label (the pane knows one) as a replaced terminal, and
SHALL NOT attach to it, send it input or feed its output to the pane, including output core sent on an attach
that was then refused.

#### Scenario: The core comes back without its state
- **WHEN** a pane on this Mac loses its stream and the core answers with a live terminal at the pane's address that
  has another pid or launch label
- **THEN** the pane does not attach to it, is suspended with cause `terminal_replaced` and the notice that another
  program runs at its terminal, and resumes in place once its own program has ended; the other program keeps
  running

#### Scenario: A pane on a machine
- **WHEN** the machine's record of a pane's address carries the pane's launch label with another pid
- **THEN** the pane waits as for any record that is not its program, and sends nothing there

#### Scenario: A restore finds another program at the saved address
- **WHEN** a saved link's pid or launch label differs from the live record at its address, even one labelled for
  the pane
- **THEN** that terminal is not attached, the known-session search leaves it out, and the pane starts fresh

#### Scenario: A stale run of the pane at another address
- **WHEN** the saved terminal is replaced or gone and another live terminal carries the pane's labels with another
  pid or launch label than the link saved
- **THEN** the known-session search does not find it, it is never attached or killed, and the pane starts fresh

#### Scenario: A link saved without its run
- **WHEN** a saved link has neither a pid nor a launch label
- **THEN** it attaches only when its terminal is the one live terminal of this Mac's core labelled for the pane;
  with several, none is attached or killed and the pane waits with cause `conflict`

### Requirement: A close never ends a program the pane did not attach to

A plain close of a core pane SHALL read the live record of its address first. When the record shows another program
than the pane attached to, the close SHALL close the pane, SHALL NOT send `terminal.kill`, and SHALL NOT signal any
process by the pane's pid.

#### Scenario: A plain close after the address changed
- **WHEN** a person closes a pane (`pane.close`, `prefix x`) whose address core now shows with another program
- **THEN** the pane closes, no `terminal.kill` is sent, and no process is signalled by the pane's pid
