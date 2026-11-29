## Why

https://gitea.cat-bluegill.ts.net/AC-forks/herdr-max/issues/420, asked by ac
2026-11-29 (his pick "A"): "we will need more and more remote agents with time
and having that boundary with time could become more a distraction than
useful".

With more than one machine, the spaces sidebar draws one group per machine: a
machine row (`▾ Local (13)`), then that machine's spaces sorted by that
machine's own rules, then the next machine (`endpoint_sidebar.rs`). The agent
panel below it is already one list across machines
(`aggregate_navigation::aggregate_agent_rows`). So a blocked space on the
second machine sits under every space of the first one, and `prefix+N` only
reaches the active machine's spaces even though every group shows numbers.

## What Changes

- **Setting.** `ui.spaces_grouping = "per-host" | "merged"`, default
  `"per-host"`. It has an effect only when the client knows more than one
  machine. It applies on `reload config`, with no restart. `"per-host"` keeps
  today's sidebar unchanged.
- **One list.** With `"merged"`, the spaces of every connected machine form one
  list, built once by a new `merged_spaces` module that follows the shape of
  `aggregate_agent_rows`. That one list feeds drawing, numbers, keys, navigate
  mode and the mobile switcher.
- **Order.** Pinned spaces come first, by machine order and then by pin order,
  as the agent panel orders pins. The unpinned spaces follow under the client's
  own `ui.workspace_sort`. Under `"priority"`, a space ranks by the slot of its
  best agent (the `ui.workspace_order` line from #419, PR 133), then by how
  recently its agents changed, using the client's cross-machine recency
  counter. Under `"manual"`, each machine's spaces stay in that machine's own
  order, one machine after the other. A worktree group always moves as one
  unit.
- **Host tag.** A new space row token, `machine`, shows the machine's label in
  the same dim style as the agent token of the same name. It is in the default
  space rows and has a value only in merged mode, so the per-host and
  single-machine rows do not change.
- **Machines that are not online.** These are machines that are disconnected,
  connecting, reconnecting, need attention, or have no snapshot yet. Their
  spaces leave the merged order and go to the end of the list, under that
  machine's existing status row (status glyph, `! auth`, diagnostics, collapse
  toggle). The rows are dim and carry no number. A machine that is online and
  has a snapshot has no row of its own.
- **Numbers and keys.** One sequence numbers the online rows in drawn order.
  `switch_workspace N`, the digits in navigate mode,
  `previous_workspace`/`next_workspace` and navigate up/down all walk that
  sequence. They cross machines through the existing `focus_or_activate`.
- **Unchanged.** A new space is still created on the active machine. A space
  can still be dragged only within its own machine, and no space can move
  between machines. Each machine keeps its own worktree-group collapse.

## Capabilities

### New Capabilities

- `spaces-grouping`: one merged spaces list across machines, as an opt-in
  alternative to one group per machine.

## Impact

The change is client-side TUI presentation only. It adds no server state, API
method, snapshot field or wire change, and it does not bump `PROTOCOL_VERSION`.

Files:

- `src/config/model.rs`: the `SpacesGroupingConfig` setting.
- `src/config/sidebar.rs`: the `SpaceSidebarToken::Machine` token and the
  new default space rows.
- `src/ui/sidebar/tokens.rs`: the `machine` value in `SpaceTokenContext`.
- `src/client/shell/config.rs`: reading the setting at startup and on reload.
- `src/client/shell/merged_spaces.rs`: the new module that builds the list.
- `src/client/shell/sidebar.rs`: the tree-building step of `workspace_entries`
  is split from its ordering step.
- `src/client/shell/endpoint_sidebar.rs`: drawing, in both the expanded and
  the collapsed sidebar.
- `src/client/shell/endpoint_navigation.rs`, `actions.rs`, `input.rs`,
  `workspace_navigation.rs`: numbers and keys.
- `src/client/shell/mobile.rs`: the mobile switcher.
- `src/client/shell/sort_motion.rs`: one more `ListMotion` engine.
- Docs: `src/main.rs` (the default-config template),
  `docs/next/website/src/content/docs/{configuration,connecting-machines}.mdx`
  and `docs/next/website/src/data/config-reference.json`.

The build lands after PR 133 (#419), because it reuses PR 133's
`StatusOrder`, `state_presentation::agent_rank` and the `workspace_order` line
that the client holds.
