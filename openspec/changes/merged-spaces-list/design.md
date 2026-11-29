## Context

With more than one machine, `render_shell` draws the sidebar with
`endpoint_sidebar::render_expanded` or `render_collapsed`. Both walk
`state.endpoints` in order. For each machine they push one machine row and then
that machine's `sidebar::workspace_entries`. Those entries are ordered by
`pins::order_workspaces` from the machine's own `resource_facts.workspace_sort`
and pins. The numbers drawn on each row are per machine (`entry.visible_index`),
but `switch_workspace N` resolves against the active machine only
(`navigation_workspace_entries`). The other key paths already cross machines:
`previous_workspace`/`next_workspace` (`handle_endpoint_navigation`) and
navigate up/down (`move_navigate_workspace`) walk every online machine, one
after the other.

The agent panel already does what this change asks for spaces.
`aggregate_navigation::aggregate_agent_rows` takes the cached snapshot of every
machine (`cached_endpoint_snapshots`) and sorts once:

- stale machines last;
- then rank;
- then the client-side `agent_recency` counter, which `set_endpoint_snapshot`
  assigns across all machines, so it can be compared between them;
- then `order_pins`, which sorts pins by machine index and then by pin order.

`SortMotion::project_aggregate` animates that list with one
`ListMotion<(boot id, pane id)>`. The jump numbers and the keys come from the
same rows. This change copies that shape.

## Goals / Non-Goals

Goals:

- one spaces list across machines, opt-in;
- numbers and keys that match what is drawn;
- per-host mode unchanged;
- client-side only.

Non-goals:

- moving a space between machines;
- a cross-machine manual order;
- a machine picker for new spaces;
- changing the agent panel.

## Decisions

### D1. The setting

`ui.spaces_grouping` is a `SpacesGroupingConfig` enum (`PerHost`, the default,
and `Merged`) with kebab-case serde names: `"per-host"` and `"merged"`. An
unknown value gets the usual ui-enum diagnostic and falls back to
`"per-host"`, as `ui.workspace_sort` does.

`ClientShellConfig` reads the setting in `from_config` and again in
`apply_live_config`, so `reload config` applies it. The same goes for the
client's `ui.workspace_sort`, which the client does not hold today. The setting
counts only when `multi_endpoint_active()` is true. With one machine there is
nothing to merge, and `render_sidebar` draws the sidebar as now.

The setting is presentation only. It lives in the client's config, which
`connecting-machines.mdx` already describes ("The UI uses the client's local
theme, sidebar settings…"). No server knows about it.

### D2. One builder

`merged_spaces::merged_space_rows(endpoints, active_endpoint_id, config,
collapsed_groups_of, motion) -> MergedSpaces` returns:

- the drawn rows in order. Each row has a `CachedEndpointSnapshot`, a
  `WorkspaceEntry` and a jump index (`Option<usize>`);
- the trailing machine blocks for machines that are not online (D6).

Every consumer calls this one function and nothing else:

- the expanded and collapsed render;
- the mobile switcher;
- `switch_workspace`, `previous_workspace`/`next_workspace`, navigate up/down
  and the navigate digits;
- `reveal_workspace` and the reveal of the focused or selected row.

This is how `endpoint_agents::agent_rows` and `online_agent_targets` share
`aggregate_agent_rows`. It is also how numbers, keys and drawing stay in step:
a test checks that the digits drawn equal the targets the keys reach.

To build units without the per-machine ordering, `sidebar::workspace_entries`
is split into its tree step and its ordering step:

- `workspace_tree_entries(snapshot, collapsed)` builds parents, children and
  the collapsed-group handling;
- `order_workspaces` orders the entries afterwards.

The per-host path calls both, exactly as today. The merged path calls only the
first and then cuts the entries into **units**: a top-level entry together with
the indented children that follow it. A unit belongs to one machine, because a
worktree key comes from one snapshot.

### D3. Order of the online part

Each unit gets one key:

1. **Pinned before unpinned.** Pinned units are ordered by machine index and
   then by the lowest pin order in the unit. `pin_order` is a per-server
   counter (`AppState::pin_workspace` uses max+1), so pins on two machines
   cannot be compared. The agent panel's `order_pins` makes the same choice.
2. **Unpinned, under the client's `ui.workspace_sort = "priority"`.** The rank
   is the unit's best agent slot. That is PR 133's `state_presentation::agent_rank`
   under `ui.workspace_order` (a lower slot sorts first). A space with no
   agents uses `order.rank(workspace.agent_status, false)`, as PR 133's
   `order_workspaces` does. Ties go to the highest `agent_recency` among the
   unit's agents, then to machine index, then to the space's position in its
   machine's own entries. `state_change_seq` is not used across machines,
   because each server counts it separately. `agent_recency` is the counter
   the merged agent panel already uses for the same purpose.
3. **Unpinned, under `"manual"`.** Sort by machine index, then by the space's
   position in its machine's own order. There is no manual order across
   machines: a drag moves a space only within its own server (D9). So merged
   manual is the per-host list without the machine rows, plus the tags.

Group units take the minimum pin, the best rank and the highest recency of
their members, as `order_workspaces` already does for groups. The sort is
stable.

### D4. The host tag is a row token

`SpaceSidebarToken::Machine` (`"machine"`) gets its value from a new
`SpaceTokenContext.machine: Option<&str>`. It is set to the machine's label
only in merged mode and is `None` everywhere else. A token with no value drops
out together with its separator (`tokens.rs`), so per-host and single-machine
rows stay byte-for-byte the same. This is how the agent token behaves
(`machine_token_only_resolves_for_multi_machine_rows`).

The token draws in the secondary style, is cut like the other flexible tokens,
and takes the token rules. For example, `rules = [{ equals = "Local", hide =
true }]` tags only remote rows. The default `ui.sidebar.spaces.rows` becomes
`[["state_icon", "machine", "workspace"], ["branch", "git_status"]]`, which
mirrors the agent default `state_icon, machine, workspace, tab`. Custom rows
are not rewritten. The docs say to add `machine`, as they already do for agents.

Reasons:

- it reuses the token system rather than adding a second drawing path;
- users can style it or hide it;
- it matches the agent panel.

The cost: a user whose custom space rows lack `machine`, ac included, sees no
tag until it is added. That is Decision for ac 1.

**Collapsed sidebar** (4 cells): each row is `{initial}{jump}{icon}`. The
initial is the first character of the machine label, dim. It takes the place
of today's leading space, in the same way the collapsed agent column already
draws `{initial}{icon}`.

### D5. Header and spacing

The expanded header reads `spaces (N)`, using `header_label` and keeping the
editorial upper-casing. N is the number of spaces in the list, offline blocks
included. `ui.sidebar.spaces.row_gap` applies between any two consecutive
space rows, whichever machine they belong to. Today it applies only within one
machine.

### D6. Machines that are not online

These are machines whose `ClientEndpointStatus` is not `Online`, and machines
that have no snapshot yet. Each one becomes a block at the end of the list,
the blocks in machine order. A block is:

- the existing `render_endpoint_row`, with its `MachineHit`, status badge,
  `! auth` and `! error` signals and collapse toggle;
- the machine's cached units, in that machine's own order, dim as today,
  with no jump number.

A machine with no snapshot shows only its status row. Online machines with a
snapshot get no row.

Reasons:

- a stale state cannot be trusted for a priority rank;
- the rows cannot be focused (`navigation_target_valid` requires `Online`);
- the status row says why the rows are dim, and it keeps the diagnostics
  click.

The status row's collapse toggle keeps working on those blocks
(`collapsed_endpoints`).

When the machine is back `Online` with a snapshot, its units rejoin D3. The
motion engine (D10) keys on (boot id, unit key) and holds for
`sort_motion_settle_ms` (2 s by default) before it moves a row. So a reconnect
shorter than that moves nothing, and a longer outage moves the rows down and
back like any other re-sort. A restarted server has a new boot id, so its rows
appear at their place without travelling. Whether the rows should instead
stay in place is Decision for ac 2.

### D7. Numbers and keys

The jump index counts the online rows only, in drawn (motion-projected) order:
`1`–`9`, then `a`–`z` (`jump_symbol`). Rows in offline blocks have none. The
following all resolve against `merged_space_rows`:

- `switch_workspace(N)`;
- `indexed_navigation_target_exists`;
- the navigate digits;
- `previous_workspace`/`next_workspace` in `handle_endpoint_navigation`;
- `move_navigate_workspace`.

A target on another machine goes through `focus_or_activate`, the call that
navigate Enter and `next_workspace` already use to cross machines. Per-host
mode keeps today's behaviour, where `switch_workspace` targets the active
machine's Nth space.

The agent panel numbers its stale rows, but `focus_agent` skips them
(`endpoint_agents::agent_rows` and `online_agent_targets`). Merged spaces do
not copy that mismatch. It is filed separately as
https://gitea.cat-bluegill.ts.net/AC-forks/herdr-max/issues/423.

### D8. Same name on two machines

Two spaces with the same name on two machines are two rows; they are never
folded together. Identity is always (endpoint id, workspace id):

- `WorkspaceHit` and `WorkspaceNavigationTarget` already carry the endpoint
  id;
- the motion key includes the boot id.

The `machine` token tells the two rows apart. The same holds for repeated
workspace ids, such as `w1` on both machines.

### D9. New space, reorder, collapse

- **New space.** The footer `new · <active machine>` and the `new_workspace`
  key keep creating the space on the active machine, the machine of the
  focused space. The new space lands where D3 puts it, and the existing
  reveal of the focused space scrolls to it. No machine picker is added: to
  create a space on another machine, focus a space there first.
- **Reorder.** The API has no move between servers, and there is no keyboard
  reorder action (navigate up/down moves the selection, not the space). Drag
  keeps today's code unchanged:
  - only the active machine's top-level spaces can be picked up
    (`endpoint_workspace_is_draggable`);
  - drop slots exist only between the active machine's rows;
  - `workspace_drop_target_at` returns `None` over another machine's row.

  So a drop on another machine shows no indicator and sends nothing. Under
  manual sort, the active machine's rows are contiguous and drag works as in
  per-host mode. Under priority sort, a drag changes only that machine's
  manual order, which is no more visible than in per-host mode today.
- **Collapse.** Online machines have no row in merged mode, so there is
  nothing to collapse. `collapsed_endpoints` is left as it is and applies
  again in per-host mode. It is not persisted today, and that does not
  change. Worktree-group collapse stays per machine and per group: the toggle
  carries its endpoint id.

### D10. Motion

`SortMotion` gains a `merged_workspaces: ListMotion<(String, String)>`, keyed
by boot id and unit key (`ws:<id>` or `space:<group>`, as `workspace_units`
builds them). In merged mode with the client's `workspace_sort = "priority"`,
`tick_sort_motion` advances this engine, and `merged_space_rows` projects the
online units through it. This is the same as `aggregate` for the agent panel.
The per-machine engines stay for per-host mode. Switching to `instant` drops
the engine, as it does now.

### D11. Mobile

`mobile_items` already lists spaces flat, one machine after the other, as
`label · name`. In merged mode it takes the order from `merged_space_rows`
instead, so the phone and the desktop agree. The labels stay the same, and
mobile keeps ignoring collapsed groups.

### D12. Cost

The list is built once per sidebar render and once per navigation action:

- it reads cached snapshots only;
- it sorts in O(S log S) over the spaces;
- it takes no terminal lock, does no I/O and does no per-pane work.

It does not run inside the pane-scaled render, PTY or detection loops listed
in AGENTS.md, so no render-scale bench is required. The collapsed render
builds it once instead of the two `workspace_entries` passes per machine it
makes today.

## Risks / Trade-offs

- **Two sources for the sort mode.** In merged mode, the client's
  `ui.workspace_sort` decides; in per-host mode, each server's
  `workspace_sort` fact decides. If the two differ, toggling the setting
  changes the order. This is documented. One list needs one rule, and the
  client is where the list is drawn.
- **Manual sort is less useful when merged.** Merged manual is per-host order
  without the machine rows. This is the honest result of having no
  cross-machine order. Priority sort is where merging pays off.
- **The default space rows change.** The `machine` token has no value outside
  merged mode, so nothing renders differently there. The test
  `defaults_match_the_compact_agent_and_existing_space_layouts` and the
  config reference change with it.

## Decisions for ac

Decided 2026-11-29 by the herdr lead from the recommendations below (ac picked "A", build
both opt-in, and the rule decide-from-acs-principles-v3 leaves small UI choices to agents). ac
can override either one before the build.

1. **The host tag: a token, or always drawn?** The plan makes it a `machine`
   row token, as in the agent panel. Your own `[ui.sidebar.spaces] rows` (and
   your agent rows) have no `machine`, so you would see no tag until you add
   it. The other option is a tag drawn at the right edge whatever the rows
   are. **Recommendation, decided:** the token, with `machine` added to your space rows
   at the dogfood step, once you say yes, since your config is yours to edit.
2. **A machine that drops offline: do its spaces go to the bottom, or stay in
   place?** The plan moves them to the end, under that machine's status row,
   dim and unnumbered. Outages under the 2 s settle time move nothing. The
   other option keeps the rows where they were, dimmed, with their last
   (stale) rank. **Recommendation, decided:** to the bottom. A stale "blocked" row
   pinned to the top would point you at something you cannot act on.

## Build notes

Where the code differed from the plan above. Behaviour is as planned; these are
shapes the build settled on.

- **D2, the builder's signature.** `merged_spaces::merged_space_rows(endpoints,
  config, collapsed, project)` takes the client config (for `workspace_sort`,
  `workspace_order` and the motion engine), a `CollapsedGroups` value (the
  local and remote group sets, or `ignore` for the phone) and a `project` flag
  (false only for the sorted target the motion tick compares against). It needs
  no active endpoint. It returns `rows` (each a `CachedEndpointSnapshot` and a
  `WorkspaceEntry` whose `visible_index` is the jump index), `offline` blocks
  (entries carry `WorkspaceEntry::UNNUMBERED`) and `units`, the motion key of
  each unit in drawn order.
- **D2/D3, shared ranking.** The per-machine `pins::order_workspaces` and the
  merged sort share one `pins::WorkspaceRanks` (pin, slot of the best agent,
  recency, group-aware). Only the recency source differs: the server's
  `state_change_seq` per machine, the client's `agent_recency` when merged.
- **D4, offline rows.** Rows under an offline machine's status row also carry
  the `machine` tag, because the same row builder draws them. They stay dim and
  unnumbered.
- **D5, header count.** `spaces (N)` counts every space of every machine that
  has a snapshot, collapsed worktree children included, as the per-host header
  does for one machine.
- **D7, keys.** `switch_workspace N` in merged mode is routed through
  `handle_endpoint_navigation` and `focus_or_activate`, and `reveal_workspace`
  scrolls to the row in the merged list. Collapsed worktree groups are honoured
  by the keys (the drawn sequence); the per-host `next_workspace` keeps ignoring
  them as before.
- **V3.** The test applies the reloaded config through
  `ClientShellConfig::apply_live_config`, the call `reload_client_config` makes
  after reading the file. Reading the real file would need the config path
  environment variable, which a unit test must not touch.

