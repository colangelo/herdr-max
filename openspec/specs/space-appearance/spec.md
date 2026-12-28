# space-appearance Specification

## Purpose

TBD - created by archiving change space-appearance. Update Purpose after archive.

## Requirements

### Requirement: A space has an optional appearance

Each space SHALL have an optional appearance made of an optional glyph and an optional colour. The server
SHALL store the colour as given, trimmed. An appearance with neither part SHALL be stored as no
appearance.

#### Scenario: valid values are accepted

- **WHEN** a space is given the glyph U+F489 (a Nerd Font terminal, 1 cell), or 🚀 (2 cells), with the
  colour `Mauve` or `#CBA6F7`
- **THEN** the appearance is stored with the glyph and with the colour text exactly as given

#### Scenario: an empty appearance is none

- **WHEN** both parts of a space's appearance are cleared
- **THEN** the space has no appearance

### Requirement: A glyph is one narrow grapheme

A glyph SHALL be one grapheme cluster that is 1 or 2 cells wide, has no control or whitespace character,
and is at most 32 bytes long.

#### Scenario: bad glyphs are refused

- **WHEN** the glyph is `ab`, empty after trimming, a tab, `\u{7}`, two emoji, or a 33-byte cluster
- **THEN** the value is refused with a reason that names `glyph`, and the stored appearance does not
  change

### Requirement: A colour is a palette name or a hex value

A colour SHALL be a name of the one colour list, matched case-insensitively, or `#` followed by 6 hex
digits. The list has 32 names in three rows, each from red round to pink:

- light: `red`, `peach`, `yellow`, `lime`, `green`, `teal`, `sky`, `blue`, `mauve`, `pink`, `rosewater`
- strong: `vivid-red`, `vivid-orange`, `vivid-yellow`, `vivid-lime`, `vivid-green`, `jade`, `cyan`, `vivid-blue`, `indigo`, `vivid-purple`, `magenta`
- dark: `brick`, `rust`, `vivid-brown`, `olive`, `forest`, `petrol`, `grey`, `steel`, `plum`, `wine`

`gray` and `overlay` SHALL mean `grey`, and `brown` SHALL mean `vivid-brown`. Any two colours of the list
SHALL differ by at least 10 in CIEDE2000. The names `flamingo`, `maroon`, `sapphire`, `lavender`,
`vivid-mint`, `vivid-teal`, `vivid-cyan`, `vivid-indigo`, `vivid-pink` and `vivid-grey` SHALL keep working
with their values, and the picker SHALL NOT offer them.

#### Scenario: a space with an older name keeps its colour

- **WHEN** a space has the colour `maroon`, and its picker opens and applies without a new colour
- **THEN** the space still has `maroon`, drawn in `#eba0ac`

#### Scenario: bad colours are refused

- **WHEN** the colour is `purple`, `#12345` or `cba6f7`
- **THEN** the value is refused with a reason that names `color`, and the stored appearance does not
  change

### Requirement: The appearance survives restart and live handoff

The appearance SHALL be saved with the session and restored with it, and SHALL be carried across a live
handoff. A session file without the field SHALL load with no appearance. A space without an appearance
SHALL write no appearance field. A change to the appearance SHALL count as a structural change for the
recovery ring.

#### Scenario: restart keeps it

- **WHEN** a space has the glyph U+F489 and colour `mauve`, the session is saved, and the server restarts
  and restores
- **THEN** the restored space has the same glyph and colour

#### Scenario: handoff keeps it

- **WHEN** a live handoff runs from a server whose space has an appearance
- **THEN** the importing server's space has the same appearance

#### Scenario: old files and unset spaces

- **WHEN** a `session.json` written before this change is loaded, and then saved again with no appearance
  set
- **THEN** every space has no appearance, and the saved workspaces contain no `appearance` key

#### Scenario: the fingerprint follows it

- **WHEN** only a space's appearance changes
- **THEN** `structure_fingerprint` returns a different value

### Requirement: The API sets the appearance

The server SHALL offer the method `workspace.set_appearance` with `workspace_id` and the optional fields
`glyph`, `color` and `clear`. With `clear` true it SHALL first remove the appearance. An absent field
SHALL keep its part, `""` SHALL clear its part, and any other value SHALL set it. The response SHALL be
the space's `WorkspaceInfo`. `WorkspaceInfo` SHALL include the appearance when there is one and omit it
otherwise.

#### Scenario: set, partial update and clear

- **WHEN** `workspace.set_appearance` is called with `glyph` U+F489 and `color` `blue`, then with only
  `color` `red`, then with `color` `""`, then with `clear` true
- **THEN** the space's appearance is (U+F489, blue), then (U+F489, red), then (U+F489, none), then none,
  and each response is the `WorkspaceInfo` showing that state

### Requirement: The API reports changes and refuses bad calls

A call that changes the appearance SHALL mark the session dirty and emit `workspace.updated`. A call that
changes nothing SHALL emit nothing. An invalid value SHALL fail the whole call with `invalid_appearance`.
An unknown workspace SHALL fail with `workspace_not_found`. A failed call SHALL change nothing.

#### Scenario: an event on change only

- **WHEN** the same appearance is set twice
- **THEN** exactly one `workspace.updated` event is emitted

#### Scenario: invalid value or unknown space

- **WHEN** the call has `glyph` `ab`, or names a workspace that does not exist
- **THEN** it fails with `invalid_appearance` or `workspace_not_found`, and no space changes

### Requirement: The method is additive

`workspace.set_appearance` SHALL be advertised to client shells as an additive fork method. No existing
method's shape or meaning SHALL change, and the generation-1 fixtures SHALL stay unchanged.

#### Scenario: frozen contract unchanged

- **WHEN** the advertised method shapes and the generation-1 fixtures are checked
- **THEN** `endpoint-method-shapes-v1.json` is unchanged, and `workspace.set_appearance` appears only in
  the fork's additive list with its own digest

### Requirement: The CLI sets the appearance

`herdr workspace appearance <workspace_id> [--glyph G] [--color C] [--clear]` SHALL send one
`workspace.set_appearance` request with exactly the given fields. With no flag it SHALL fail with a usage
error and send nothing.

#### Scenario: flags map to fields

- **WHEN** `herdr workspace appearance 2 --glyph 🚀 --color peach` runs
- **THEN** it sends `workspace.set_appearance` with that workspace id, `glyph` 🚀 and `color` `peach`, and
  no `clear`

#### Scenario: no flag

- **WHEN** `herdr workspace appearance 2` runs
- **THEN** it exits with a usage error and sends no request

### Requirement: Clients receive the appearance as an optional fact

The client shell snapshot SHALL carry the appearance of each space that has one in the optional resource
fact `workspace_appearance`, keyed by public workspace id, sent only in the JSON envelope. Frozen codecs
and generation-1 fixtures SHALL be unchanged. A client that does not know the fact SHALL decode the
snapshot as before. A malformed entry SHALL drop only itself.

#### Scenario: old client, new server

- **WHEN** a snapshot with `workspace_appearance` is decoded as the core-only generation-1 snapshot
- **THEN** it equals the frozen fixture's decode

#### Scenario: malformed entry

- **WHEN** `workspace_appearance` holds one valid entry and one entry whose `glyph` is a number
- **THEN** the decoded fact holds only the valid entry, and the other facts decode as usual

#### Scenario: the server sends it

- **WHEN** a server with one space that has an appearance builds a client shell snapshot
- **THEN** `resource_facts.workspace_appearance` holds exactly that space's id with its glyph and colour

### Requirement: The space_icon token draws the icon

The spaces rows and the agent rows SHALL accept the token `space_icon`, which SHALL refuse `rules`. It
SHALL draw the space's glyph in its colour, in a 2-cell slot followed by one space. A named colour SHALL
resolve to its fixed value. The space name SHALL keep its normal colour.

#### Scenario: config parsing

- **WHEN** a config has `space_icon` in spaces rows and agent rows, and another config gives `space_icon`
  a `rules` list
- **THEN** the first parses, and the second is refused with "sidebar rules require a text-valued token"

#### Scenario: agent rows

- **WHEN** the agent rows include `space_icon` and an agent's space has an appearance
- **THEN** that agent's row shows its space's icon in its colour

### Requirement: A partial appearance still draws

A colour without a glyph SHALL draw `●`. A glyph without a colour SHALL draw in the row's name colour, and
so SHALL a colour name the client does not know.

#### Scenario: colour only and unknown name

- **WHEN** a space has only the colour `teal`, and another has only a colour name this client does not
  know
- **THEN** the first shows `●` in `#94e2d5`, and the second shows `●` in the name colour

### Requirement: Unset looks like today and names align

When no space in a list has an appearance, `space_icon` SHALL resolve to nothing and the rows SHALL be
identical to today. When at least one space has one, a space without one SHALL get a blank slot so the
names align.

#### Scenario: nothing set looks like today

- **WHEN** the sidebar is drawn with the default rows and no space has an appearance
- **THEN** every existing sidebar rendered-layout test passes with no expectation edited

#### Scenario: icons and alignment

- **WHEN** space A has a 1-cell Nerd Font glyph in `mauve`, space B has 🚀 with no colour, and space C has
  none
- **THEN** A's icon cell is drawn in `#cba6f7`, B's 🚀 is in the name colour, C has a blank slot, the
  three names start in the same column, and every name keeps the normal name style

### Requirement: The default spaces rows show the icon

The default spaces rows SHALL be `[["state_icon", "machine", "space_icon", "workspace"], ["branch",
"git_status"]]`. The agent defaults SHALL be unchanged.

#### Scenario: defaults

- **WHEN** `SidebarConfig::default()` is read
- **THEN** the spaces rows are the ones above and the agent rows are as before

### Requirement: The merged list shows each server's own appearance

In the merged spaces list, each space row SHALL show the appearance held by the server that owns the
space. A space of a server that sends no `workspace_appearance` fact SHALL show no icon.

#### Scenario: two machines, same id

- **WHEN** Local's space `ws_1` is `mauve` and R's space `ws_1` is `red`, with `spaces_grouping =
  "merged"`
- **THEN** Local's row draws its icon in mauve and R's row draws it in red

#### Scenario: an older server

- **WHEN** R sends no `workspace_appearance` fact and does not advertise `workspace.set_appearance`
- **THEN** R's rows show no icon, and R's space menu has no **Icon & colour...** entry

### Requirement: The space menu opens a picker

Right-clicking a space SHALL offer **Icon & colour...** after **Rename** when that space's server
advertises `workspace.set_appearance`. Choosing it SHALL open a picker overlay that follows the client
shell overlay idiom.

#### Scenario: entry shown only when advertised

- **WHEN** a space's menu opens on a server that advertises the method, and on one that does not
- **THEN** the first menu lists **Icon & colour...** after **Rename**, and the second does not

### Requirement: The picker shows a preview, swatches and glyphs

The picker SHALL show a live preview of the space row with the draft appearance, three swatch rows (`none` and
the 32 colours), and a grid of the 48 curated glyphs. Typing SHALL filter the glyphs by name. A filter
that is itself a valid glyph SHALL be offered as `custom`. A popup below 44×18 SHALL show the "widen the
popup" line instead.

#### Scenario: layout

- **WHEN** the picker opens for a space with glyph U+F489 in `blue`, on a 100×30 client
- **THEN** the rendered buffer shows the `icon & colour` title, the preview row, the swatch row with
  `blue` marked, the 8-column glyph grid with `terminal` under the cursor, and the `↵ apply`, `clear`,
  `cancel` buttons

#### Scenario: custom glyph

- **WHEN** the user types `🦀`
- **THEN** the grid's first cell offers `🦀` as `custom`

### Requirement: The picker applies, cancels and clears

Enter or the apply button SHALL send `workspace.set_appearance` with both parts explicit to the owning
server and close the picker. Esc or cancel SHALL close it and send nothing. Delete or the clear button
SHALL send `clear: true`. Every swatch, glyph cell and button SHALL be clickable.

#### Scenario: filter, pick and apply

- **WHEN** the user types `rock`, picks the `peach` swatch with the mouse, and presses enter on the
  remaining `rocket` cell
- **THEN** one `workspace.set_appearance` request goes to the owning endpoint with the rocket glyph and
  `color` `peach`, and the picker closes

#### Scenario: cancel and clear

- **WHEN** the user changes the draft and presses esc, and then reopens the picker and presses delete
- **THEN** the first sends nothing, and the second sends one request with `clear: true`

### Requirement: The picker key is discoverable

A `KeysConfig` action `workspace_appearance`, unbound by default, SHALL open the picker for the selected
or focused space. It SHALL be listed in the help panel's `workspaces / tabs` group, showing `unset` until
it is bound. The picker's own chords SHALL be listed in its `help_lines`.

#### Scenario: help panel and key

- **WHEN** the help panel is opened with default keys, and then `workspace_appearance = "prefix+i"` is
  configured and pressed with a space selected
- **THEN** the panel lists "space icon & colour" as `unset`, and the key opens the picker for the selected
  space

### Requirement: A view does not change the far server's appearance

A view SHALL classify `workspace.set_appearance` as a far layout method. It SHALL not advertise the method
and SHALL refuse it before dispatch.

#### Scenario: refused in a view

- **WHEN** a view's policy classifies `workspace.set_appearance`
- **THEN** it is `FarLayout`, it is absent from the view's advertised methods, and
  `every_client_method_is_classified` passes

### Requirement: The change is done only when every verifier row passes

The change SHALL count as done only when every row V1 to V24 of the table below passes. Rows marked
"test" SHALL be unit, API or client-shell tests with synthetic state (no PTYs). Rendered-layout rows SHALL
compare exact buffers, including cell colours where the row says so.

#### Scenario: required tests

- **WHEN** the builder reports fork issue 528 done
- **THEN** the report gives the result of every row below, and none failed

| Id | Test | File | Kind | What it proves | Answer key | Pass |
|---|---|---|---|---|---|---|
| V1 | `openspec validate space-appearance --strict` | `openspec/changes/space-appearance` | plan check | the plan is complete | OpenSpec schema | exit 0 |
| V2 | `appearance_accepts_names_hex_and_one_glyph` | `src/workspace/appearance.rs` | test | valid values, stored as given | the 15 names and aliases, mixed case, `#rrggbb`, a 1-cell and a 2-cell glyph | all `Ok`; colour text unchanged |
| V3 | `appearance_rejects_bad_glyphs_and_colours` | `src/workspace/appearance.rs` | test | the D1 limits | `ab`, `""`, `"\t"`, `"\u{7}"`, two emoji, 33-byte cluster, `purple`, `#12345`, `cba6f7` | each `Err` names its field |
| V4 | `workspace_appearance_is_saved_and_an_old_file_without_it_has_none` | `src/persist/snapshot.rs` | test | save, load, old files, unset writes nothing | the pin test's shape (`workspace_pin_is_saved_...`) | round trip equal; no `appearance` key when unset |
| V5 | `restore_keeps_space_appearance` and `structure_fingerprint_changes_with_appearance` | `src/persist/restore.rs`, `src/persist/snapshot.rs` | test | restart keeps it; recovery ring sees it | restored `Workspace.appearance` equals the saved one; fingerprints differ | pass |
| V6 | `handoff_manifest_carries_space_appearance` | `src/server/handoff.rs` | test | live handoff keeps it | manifest JSON round trip and import keep the appearance; an older reader's struct ignores it | pass |
| V7 | `set_appearance_sets_updates_and_clears` | `src/app/api/workspaces.rs` | test | D4 semantics, response, single event | the four-step scenario; one `workspace.updated` for a repeated value | pass |
| V8 | `set_appearance_rejects_invalid_values_and_unknown_workspace` | `src/app/api/workspaces.rs` | test | errors change nothing | `invalid_appearance`, `workspace_not_found`; state and session dirty flag unchanged | pass |
| V9 | `generated_protocol_schema_artifact_is_current`, `operation_ui_impact_preserves_existing_classification`, `advertised_client_shell_method_shapes_stay_at_the_v1_contract` | `src/api/schema/tests.rs`, `src/api/schema/operations.rs`, `src/server/client_commands.rs` | test | schema, UI flag and additive advertisement | regenerated schema; new digest in the fork list; v1 fixture untouched (`git diff --stat tests/fixtures` empty) | all pass |
| V10 | `fork_inventory.json` entries plus `fork_help_preserves_command_summaries` | `src/cli/fork_inventory.json`, `src/cli/fork_help_tests.rs` | test | CLI maps flags to fields; no-flag usage error | the two CLI scenarios | pass |
| V11 | `space_appearance_reaches_clients_without_touching_the_frozen_snapshot` | `src/protocol/endpoint.rs` | test | optional JSON fact; old-client decode unchanged | `endpoint-snapshot-v1.json` decode; malformed entry dropped | pass |
| V12 | `resource_facts_carry_workspace_appearance` | `src/server/client_shell.rs` | test | the server fills the fact | one space with appearance, one without: map has exactly the first | pass |
| V13 | `space_icon_parses_in_both_row_kinds_and_refuses_rules` and `space_icon_resolves_only_when_a_list_has_one` | `src/config/sidebar.rs`, `src/ui/sidebar/tokens.rs` | test | token parsing, rules refusal, empty-list rule | the config-parsing scenario; no resolved token when every map is empty | pass |
| V14 | `defaults_match_the_compact_agent_and_existing_space_layouts` (updated) | `src/config/sidebar.rs` | test | the new default spaces rows; agent defaults unchanged | D7 defaults | pass |
| V15 | every existing sidebar rendered-layout test, with no expectation edited | `src/client/shell/tests/` | rendered-layout test | unset looks like today | the current expected buffers | all pass; `git diff` shows no edited expectation |
| V16 | `space_icon_draws_in_its_colour_and_names_align` | `src/client/shell/tests/space_appearance.rs` | rendered-layout test | slot, colour, alignment, name style | A mauve Nerd glyph, B 🚀 uncoloured, C none: icon fg `#cba6f7`, same name column, name style as today | pass |
| V17 | `colour_only_and_unknown_names_draw_a_dot` | `src/client/shell/tests/space_appearance.rs` | rendered-layout test | `●`, fallback colour | `teal` gives `●` in `#94e2d5`; an unknown name gives `●` in the name colour | pass |
| V18 | `agent_row_shows_its_space_icon` | `src/client/shell/tests/space_appearance.rs` | rendered-layout test | agent token | agent rows with `space_icon`: the icon cell is drawn in the space's colour | pass |
| V19 | `merged_list_shows_each_machines_own_appearance` and `an_older_server_shows_no_icon_and_no_menu_entry` | `src/client/shell/tests/merged_spaces.rs` | test | per-server appearance; old-server behaviour | the merged-list scenarios with the existing endpoint helpers | pass |
| V20 | `space_appearance_picker_layout` and `space_appearance_picker_too_small` | `src/client/shell/tests/space_appearance.rs` | rendered-layout test | overlay idiom, ui-style look | the layout scenario's buffer; the widen line below 44×18 | pass |
| V21 | `space_appearance_picker_filter_pick_apply_cancel_clear` | `src/client/shell/tests/space_appearance.rs` | test | keys, clicks, requests, custom glyph | the filter, cancel/clear and custom-glyph scenarios; requests read from `ClientShellInput.actions` | pass |
| V22 | `workspace_menu_offers_icon_and_colour_when_advertised` and `workspace_appearance_key_is_in_help_and_opens_the_picker` | `src/client/shell/tests/chrome_context.rs`, `src/input/keybind_help.rs` | test | entry points and discoverability | menu entry after Rename only when advertised; help row `unset`; bound key opens the picker | pass |
| V23 | `every_client_method_is_classified` plus a `FarLayout` assertion for `workspace.set_appearance` | `src/view/policy.rs` | test | a view refuses it | `classify("workspace.set_appearance") == Some(FarLayout)` | pass |
| V24 | `just check`, `just bench-render-scale` before and after, then a live beta through `herdr-dogfood` on one Mac with the other connected | the repo; both Macs | suite + live check (real client) | nothing else broke; no render-scaling change; the real sidebar shows it across restart and both Macs | the suite; the bench delta within noise; `tmux capture-pane -e` of the sidebar after the CLI sets an icon on each Mac, after a live handoff, and after a picker apply, attached to fork issue 528 | exit 0; delta reported; the captures show the icons in colour with names aligned and in their normal colour |
