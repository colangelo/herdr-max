# agent-panel-fold-idle Specification

## Purpose

Keep the agent panel short when most agents are idle: they fold into one last line that a click or a key opens.

## Requirements

### Requirement: Idle agents fold into one last line

With `ui.agent_panel_fold_idle` on, the agent panel SHALL replace the agents that are idle and seen with one last line that gives their number. The setting SHALL be off by default. The fold SHALL apply to one machine and to several, under every sort, in the expanded and the collapsed sidebar. The count in the panel's header SHALL still include every agent.

#### Scenario: Many idle agents

- **WHEN** the setting is on and the panel has 31 idle agents and 4 working ones
- **THEN** it shows the 4 working agents and a last line `▸ idle [31]`, and its header counts 35

#### Scenario: Collapsed sidebar

- **WHEN** the sidebar is collapsed
- **THEN** the last line shows the mark and the number, `▸31`

### Requirement: What stays out of the fold

With the line closed, the focused agent SHALL show. A pinned agent, an agent in any state other than idle, an idle agent with work it launched still running, a finished agent the user has not seen, and the agents of a machine that is not online SHALL NOT be folded.

#### Scenario: A folded agent changes state

- **WHEN** a folded agent starts to work or asks a question
- **THEN** its row shows in the panel at its place in the sort

#### Scenario: A folded agent gets focus

- **WHEN** the user goes to a folded agent, for example through a search
- **THEN** its row shows while it has the focus

### Requirement: The line opens and closes

A click on the line and the key action `toggle_idle_agents` SHALL open and close it. The open line SHALL have the idle agents under it. The action SHALL have no default key and SHALL be listed in the `prefix+?` help. The client SHALL keep the state over a restart.

#### Scenario: A click

- **WHEN** the user clicks `▸ idle [31]`
- **THEN** the line reads `▾ idle [31]` and the idle agents show under it

#### Scenario: Restart

- **WHEN** the client restarts after the user opened the line
- **THEN** the line is open

### Requirement: Numbers and keys follow the rows on screen

The jump numbers, `focus_agent`, `previous_agent` and `next_agent` SHALL count exactly the agents that show and that a key can reach. A folded agent SHALL have no number.

#### Scenario: Next agent skips the fold

- **WHEN** the line is closed and the user steps through the agents
- **THEN** focus visits each drawn agent once and no folded one

#### Scenario: Next agent inside the open fold

- **WHEN** the line is open and the user steps through the agents
- **THEN** focus visits every agent once before it starts again

### Requirement: A search and the mobile switcher fold nothing

While a query filters the sidebar, and in the mobile switcher, no agent SHALL be folded.

#### Scenario: Search for a folded agent

- **WHEN** a sidebar search matches a folded agent
- **THEN** the agent is among the results and there is no idle line
