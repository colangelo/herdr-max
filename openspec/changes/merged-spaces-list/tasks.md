https://gitea.cat-bluegill.ts.net/AC-forks/herdr-max/issues/420

Build after PR 133 (#419) lands: this change reuses its `StatusOrder`,
`state_presentation::agent_rank` and the `workspace_order` held in
`SortMotion`. The verifier table at the end of
`specs/spaces-grouping/spec.md` (rows V1-V18) is the definition of done. Heavy
cargo runs on m4m go under the shared lock: `lockf /tmp/m4m-heavy.lock nice
cargo ... -j 6`, or through the lead's runner.

## 1. Setting

- [ ] 1.1 Test first (V2): `SpacesGroupingConfig` (`per-host` by default, and
      `merged`) parses, and an unknown value gives a diagnostic and falls back
      to per-host.
- [ ] 1.2 Add `ui.spaces_grouping` in `src/config/model.rs`.
- [ ] 1.3 Add `spaces_grouping` and `workspace_sort` to `ClientShellConfig`,
      read in `from_config` and in `apply_live_config`.
- [ ] 1.4 Add the `--default-config` template entry in `src/main.rs`, next to
      `workspace_sort`.

## 2. Builder

- [ ] 2.1 Split `sidebar::workspace_entries` into `workspace_tree_entries`
      (the tree) and the existing ordering. The per-host callers stay
      identical, and the existing tests pass with no expectation edited.
- [ ] 2.2 Tests first (V5-V9): `merged_spaces::merged_space_rows` on
      synthetic two- and three-machine snapshots. Cover rank, the recency
      tie, pins, manual, and a group kept whole.
- [ ] 2.3 Write `src/client/shell/merged_spaces.rs`:
      - cut the tree entries into units and give each unit the D3 key, using
        PR 133's `agent_rank` and `agent_recency`;
      - append the offline blocks (D6);
      - assign jump indices to the online rows only.

## 3. Drawing

- [ ] 3.1 Add `SpaceSidebarToken::Machine` and `SpaceTokenContext.machine`.
      Change the default space rows to `state_icon, machine, workspace`. Update
      `defaults_match_the_compact_agent_and_existing_space_layouts` and the
      token test that gives `machine` a value only in merged mode.
- [ ] 3.2 Rendered-layout tests first (V4, V12, V14, V16): per-host
      unchanged; merged expanded; offline block; duplicate names; collapsed;
      mobile.
- [ ] 3.3 Draw the merged rows in `endpoint_sidebar::render_expanded` and
      `render_collapsed`: `spaces (N)` header, `row_gap` across machines,
      status rows only for machines that are not online, and the hits
      (`WorkspaceHit`, `MachineHit`, pin markers, group toggles) for every
      drawn row.
- [ ] 3.4 Make `mobile_items` take its order from `merged_space_rows` in
      merged mode.

## 4. Numbers and keys

- [ ] 4.1 Tests first (V10, V11): the drawn digits equal the key targets,
      motion included; `prefix+N` and `next_workspace` cross machines.
- [ ] 4.2 In merged mode, route `switch_workspace` through
      `handle_endpoint_navigation`. Do the same for
      `indexed_navigation_target_exists`, the navigate digits,
      `previous_workspace`/`next_workspace`, `move_navigate_workspace` and
      `reveal_workspace`.

## 5. Motion and reconnect

- [ ] 5.1 Add `SortMotion.merged_workspaces`, keyed by (boot id, unit key).
      Advance it in `tick_sort_motion` when the client is in merged mode with
      priority sort. Switching to `instant` drops it.
- [ ] 5.2 Test (V13): a machine that comes back online rejoins the order.

## 6. Unchanged paths, proved

- [ ] 6.1 Test (V15): a drop over another machine's row sends nothing.
- [ ] 6.2 Check that the `new` footer and `new_workspace` still target the
      active machine, and that the new space is revealed in the merged list.

## 7. Docs

- [ ] 7.1 `docs/next/website/src/content/docs/configuration.mdx`: document
      `spaces_grouping` and the `machine` space token, and say that custom
      rows need `machine` added.
- [ ] 7.2 `connecting-machines.mdx`: say that merged mode uses the client's
      `workspace_sort`.
- [ ] 7.3 `docs/next/website/src/data/config-reference.json`: the new key and
      the new default for `ui.sidebar.spaces.rows`. English only.

## 8. Proof and hand-off

- [ ] 8.1 Run `just check` (V17), under the lock, before every push.
- [ ] 8.2 Open a PR on `colangelo/herdr-max`, `refs` #420 by its full URL.
      Wait for green CI on every OS before merge.
- [ ] 8.3 Live check (V18): run the `herdr-dogfood` beta on m4m with ac-mbm5
      connected, using the three captures V18 lists. Add `machine` to ac's
      `[ui.sidebar.spaces] rows` only after he says yes (Decision for ac 1).
- [ ] 8.4 Comment on #420 with the SHAs, the beta version, the V1-V18
      results and the captures. Close the issue only after V18 passes.
