# Fork herdr-core: design

Issue: https://gitea.cat-bluegill.ts.net/AC-forks/herdr-max/issues/334. Drafted 2026-11-28 on m4m. Plan only: no
repo, build or install exists yet. Decisions marked **(ac)** wait on ac's answer (§ Decisions for ac); the rest are
the planner's and can be changed in review.

## Context: facts read 2026-11-28

Upstream `herdrdev/herdr-core` (read with `gh api`, not cloned):

- Apache-2.0. Version 0.1.22 on `master` (tag `v0.1.22`), 44 commits and 88 files since `v0.1.21` (two weeks), over
  100 commits in the last month. Merges are squashed, one line each. Only Can releases. External PRs are taken
  (`CONTRIBUTING.md`: issues first for bigger changes); no approved-contributor gate as in herdr.
- Core's rules (`AGENTS.md`): a runtime, not a multiplexer; status only from OSC 7501, no screen detection, no
  per-agent logic; one API whose schema is generated from the method table (`HC_UPDATE_SCHEMA=1 cargo test -p
  herdr-core --test m0`); lean (no abstraction before a second caller); source files under 32 KB; tests in scratch
  `HC_SESSION`s; documented behaviour changes need the maintainer's agreement.
- Wire: `api.rs` `GENERATION = 1` and a `FEATURES` list (`framed`, `attach`, `events`, `status`, `shell`,
  `resize_notifications`, `automatic_input`, `restart_environment`, `put_chunks`). A far machine with another
  generation is refused. Holders speak `holder_proto.rs` `VERSION = 1`, checked at hello.
- macOS identity: `distribution/macos-Info.plist` (identifier `dev.herdr.core`, name "Herdr Core", no
  `CFBundleIconFile`), `macos-entitlements.plist` (hardened runtime; DYLD, Apple Events, audio, camera, contacts,
  calendars, photos), `scripts/mac-bundle`, `scripts/mac-sign` (`--identifier dev.herdr.core`), `build.rs` embeds the
  Info.plist into the executable. `platform/macos_bundle.rs` hard-codes the designated requirement it accepts:
  `identifier "dev.herdr.core" and anchor apple generic and certificate leaf[subject.OU] = "2W9652Q7QR"`, plus an
  ad-hoc exception for explicit local builds. **So upstream's installer refuses any bundle we sign, and ours must
  refuse upstream's.**
- Privacy subject: the core and each holder disclaim responsibility (`platform/macos_responsibility.rs`, SETEXEC
  `responsibility_spawnattrs_setdisclaim`); terminal programs never disclaim, so a pane's privacy subject is its
  live holder, which runs the Herdr Core.app executable. `distribution/macos-signing.md`: "Existing pre-upgrade
  holders cannot be repaired by restarting the core".
- Install and update: `hc update` and `install.sh` stage a whole bundle, verify it, and swap
  `~/.local/share/herdr-core/active/Herdr Core.app` (via `current`); previous bundles stay in `versions/` while
  their cores or holders run. `releases.rs` reads `{HERDR_RELEASES_URL or https://releases.herdr.dev}/core/latest.json`
  and `core/<version>/manifest.json` (`scripts/manifest` writes them; target URLs are absolute). `hc machine add
  --install` copies "this very hc" to a far machine of the same OS and CPU, else downloads this version's build from
  that manifest. `just install` (`scripts/install-local.sh`) builds, bundles, signs, installs with
  `--hc-install-bundle` and restarts the core through `scripts/restart-core.sh` (login variables only); running
  terminals are kept.
- CI: `.github/workflows/ci.yml` and `release.yml` (tag push; needs the five Apple secrets of herdr-app).

On m4m: `hc 0.1.21`, `~/.local/share/herdr-core/active/Herdr Core.app`, `Identifier=dev.herdr.core`,
`TeamIdentifier=2W9652Q7QR`, no `Contents/Resources` (hence no icon in Privacy & Security). Two bundles in
`versions/`. The keychain holds one code-signing identity, "Apple Development" of team CW56R63WQF, which
`scripts/beta_local.sh` already uses for herdr-max (`--identifier dev.herdr.beta`); no Developer ID certificate.

herdr-max: the server talks to core at `src/pane/runtime_io/core_backend/` and checks advertised features at
connect (`pane_io.rs`). It never installs or updates hc (core-phase5). Computer-use hosts stay on the PTY through
`[experimental] core_pty_panes`.

## Goals

- Own the runtime's release pace and the three patches of § Patches, at the smallest lasting cost.
- Every patch stays a PR candidate for upstream; the fork shrinks when upstream takes one.
- One privacy re-approval per Mac, canary first, panes kept, rollback ready.
- herdr-max keeps working against upstream `hc` (a far VM, a lagging Mac, a rollback).

## Non-goals

- No rewrite, no new architecture, no screen detection or per-agent logic in core (core's own rule; it would also
  make the patches unupstreamable).
- No change to wire generation 1 or holder protocol 1 (§ D7).
- No notarized public distribution, no Windows or Linux desktop releases in the first cut (§ D5).
- No Herdr Mobile changes; it must keep working as it is.

## Decisions

### D1. Repos and remotes

- GitHub `colangelo/herdr-core` made with GitHub's fork button from `herdrdev/herdr-core`, so a patch branch opens
  as an upstream PR with no extra remote. CI and releases run there.
- Gitea `AC-forks/herdr-core`, created by the first `git push` (push-to-create; a 403 on the API is expected and is
  not a reason to widen a token). It is the integration remote, pushed first, as for herdr-max.
- Local checkout `~/_sync/dev/herdr-core` (sibling of `herdr`), with `git submodule update --init --depth 1` for
  `vendor/ghostty`. Remotes: `origin` = GitHub fork, `internal` = Gitea, `upstream` = `herdrdev/herdr-core` (fetch
  only; push URL set to `no_push`). Worktrees through `wt`.
- Issues stay on the one tracker, AC-forks/herdr-max, titled `[fork] core: <what>`, so the fleet watches one place.
  Commit bodies reference them by full URL.

### D2. Branch layout: upstream mirror plus a rebased patch stack (ac)

- `upstream`: a plain copy of `upstream/master`, moved only by fast-forward, pushed to both remotes by the sync job.
- `main`: an upstream **release tag** plus the patch stack on top, one commit per concern in the order of
  `FORK-INVENTORY.md`. The stack is rebased at each sync. `main` is the only branch ever force-pushed, only by the
  sync job, only with `--force-with-lease`, and only after the old head is kept by a tag.
- Tags: `base/<upstream-tag>` (the upstream commit a stack sits on), `stack/<our-version>` (each released head; never
  moved), `v<our-version>` (release tag, same commit).
- Patch branches `patch/<id>-<slug>` hold work in progress and the upstream PR head (cut from `upstream`, not
  `main`, so the PR contains one patch).

Why not herdr-max's merge-based `master`: upstream squashes every PR into one line, so its history is linear and a
small stack rebases cleanly. A merge-based fork accumulates a tree that no longer splits into upstreamable commits,
which is how herdr-max ended up with 673 legacy commits and a closed upstream door. The cost: `main` is rewritten
weekly, so nobody builds on it except through tags.

### D3. Weekly sync

A skill `herdr-core-sync-upstream` in herdr-max's `.claude/skills/` (next to `herdr-sync-upstream`, same roles:
the `herdr` coordinator assigns a lead, asks go to the `herdr` coordinator) and a script `scripts/sync_measure.sh` in
the fork:

1. **Measure (git only, zero tokens).** Fetch; list `base..upstream/master` and new `v*` tags; flag upstream edits to
   `AGENTS.md`, `api.rs` (`GENERATION`, `FEATURES`), `holder_proto.rs`, `schema/`, `distribution/macos-*`,
   `macos_bundle.rs`, `macos_responsibility.rs`, `releases.rs`; rebase the stack in a scratch worktree onto
   `upstream/master` (`git rebase --onto`, aborted at once) and report per patch: clean, conflict, or empty
   (upstream took it). Runs every week, even without a release, so conflicts show early.
2. **Sync (only on a new upstream release tag).** A Gitea issue `[fork] core: weekly upstream sync <date>: <tag>`;
   worktree `sync/<tag>`; `git rebase --onto <new-tag> <old-base> main`; resolve per patch; `git range-diff` old
   stack vs new stack goes on the issue; schema regenerated and the frozen-wire test (§ D7) run; `just check` under
   the m4m heavy lock (`lockf -k /tmp/m4m-heavy.lock nice -n 15 env CARGO_BUILD_JOBS=6 ...`); CI green on the fork
   for Linux, macOS and Windows; then release (§ D5) and install (§ D6) on m4m, then ac-mbm5.
3. **Inventory.** A patch that rebased to empty, or whose upstream PR merged, moves to **superseded** with the
   upstream commit; a new divergence is a new row.

Day: the same weekly slot as herdr-max's sync, after it (the core build is short; `hc` and herdr-max are installed in
separate steps). A sync skips a week when upstream released nothing; the measure step never skips.

### D4. Build and signing identity (ac)

- **Identifier `dev.herdr.max.core`, display name "Herdr Max Core"**, team CW56R63WQF. A new identifier rather than
  reusing `dev.herdr.core` under our team: macOS would then hold two different apps with the same identifier
  (upstream's on a far Mac, a VM or a rollback), LaunchServices would mix them, and Privacy & Security would show two
  identical "Herdr Core" rows that cannot be told apart. Grants are lost either way, because the team is part of the
  designated requirement. The bundle directory stays `Herdr Core.app`, because the installer, `bundle()` and herdr's
  paths look for that name; only the displayed name changes.
- **Explicit designated requirement**, given to `codesign -r`: `designated => identifier "dev.herdr.max.core" and
  anchor apple generic and certificate leaf[subject.OU] = "CW56R63WQF"`. It names the team, not the certificate, so
  renewing the Apple Development certificate, or a later Developer ID certificate of the same team, keeps every
  grant. `macos_bundle.rs`'s requirement is built from the same two values.
- Certificate: the existing Apple Development identity, hardened runtime, upstream's entitlements unchanged, a secure
  timestamp. No notarization: our bundles are built on m4m and copied without a quarantine flag (scp, or curl from
  our manifest), as herdr-max betas are. A Developer ID certificate and notarization become a later task only if a
  bundle must pass Gatekeeper from a browser download.
- **App icon.** `Contents/Resources/AppIcon.icns` made from herdr's logo (`assets/logo.svg` in herdr-max, copied into
  the fork's `distribution/macos/`), `CFBundleIconFile = AppIcon` in the Info.plist, sealed by the signature, and the
  bundle registered with `lsregister` after install (core already does this) so Privacy & Security draws it. The
  icon part is upstreamable as its own PR (upstream has none either).
- Build on m4m, Apple silicon only at first, never on GitHub macOS runners (they time out; herdr-max's betas moved to
  local builds for that reason). `just release` in the fork: build, bundle, sign, verify the requirement with
  `codesign --verify --strict -R`, check `--version`, write the manifest, upload.

### D5. Versions, releases and `hc update`

- Own semver, starting at **0.10.0**, no codenames. `hc --version` stays `hc <version>` (the shape `mac-bundle` and
  `update.rs` parse). Minor bump for a sync onto a new upstream release or a new patch; patch bump for a fix to a
  patch. The upstream base goes in the release notes, the `CHANGELOG.md` entry and `FORK-INVENTORY.md`, not into the
  version string or the wire.
- Releases: GitHub Releases on `colangelo/herdr-core` hold the archives (upstream's archive names and layout, so the
  installer code is unchanged). A `releases` branch of the same repo holds `core/latest.json` and
  `core/<version>/manifest.json`, written by `scripts/manifest`; the default releases base becomes
  `https://raw.githubusercontent.com/colangelo/herdr-core/releases`. The manifest lists `macos-aarch64` first;
  Linux targets are added when a VM needs `hc machine add --install` from our hc (until then a Linux VM runs
  upstream's hc, § D7 keeps that working).
- `hc update` on our build reads only our manifest and installs only bundles that pass our requirement. Upstream's
  `hc update`, if run by hand on a Mac with our build, would replace it with upstream's bundle: the install notes,
  `hc --skill` and the herdr skill say "never run upstream's installer or `hc update` from releases.herdr.dev on a
  fork Mac". Our build advertises a feature `max.fork`, and a herdr-max server configured for the fork logs a
  warning when its core lacks it. Upstream's release workflow is guarded off in the fork
  (`if: github.repository == 'herdrdev/herdr-core'`).

### D6. Install, restart and rollback

`just install` in the fork, run by a person or the lead on one Mac at a time:

1. Keep a rollback copy of the installed bundle in `~/.local/state/herdr-core-fork/rollback/<version>/Herdr
   Core.app` (never `/tmp`, which macOS purges).
2. Build and sign (§ D4), install with the new bundle's own `--hc-install-bundle` (its verify accepts our team and
   refuses upstream's).
3. Restart **every running core session** on that Mac (the default session, `herdr`, scratch sessions excluded),
   each through `scripts/restart-core.sh` with its `HC_SESSION`. Core's restart keeps holders, so programs, pids and
   their privacy subjects are untouched; herdr-max servers reconnect and re-adopt by address (phase 3), with no
   herdr-max live handoff needed.
4. Check: `hc --version` is ours on every session, the pane count and pids before and after match, `codesign -dv`
   of the active bundle shows our identifier and team.

Old holders keep running from the previous bundle in `versions/` with upstream's identity and grants, until their
pane is closed or respawned. New panes get "Herdr Max Core". So the switch moves grants gradually, pane by pane, with
no forced restart of an agent.

Rollback: run the kept upstream bundle's own executable with `--hc-install-bundle` (its verify accepts upstream's
team), then the same restarts. The holders started by our build keep running under our identity until those panes
close. A rollback needs no download and no network.

### D7. Wire and holder compatibility

- `GENERATION` stays 1 and holder `VERSION` stays 1. A patch adds only optional params, optional result fields, new
  methods, and new `FEATURES` names; it never changes the meaning or shape of an existing method. A new param that
  an older core would ignore and then wrongly succeed on needs a feature name the caller checks first (herdr-max's own
  endpoint rule).
- Fork feature names carry a prefix, `max.<name>`, until upstream accepts the patch under its own name; then the
  fork advertises both for one release and drops ours. A patch's upstream PR branch uses the unprefixed name it
  proposes.
- A frozen test: the OpenRPC document of the upstream base (`schema/` at `base/<tag>`) is kept as a fixture, and our
  generated document must contain every upstream method, param and result field unchanged. The sync refreshes the
  fixture from the new base, never from our build.
- Holder hello and spawn payloads gain only optional JSON fields, so a fork core adopts upstream holders and an
  upstream core (rollback) adopts ours.
- Mixed links: our core and upstream `hc` 0.1.x on a far Mac or VM keep working, because neither generation nor
  existing methods change; features missing on one side disable only those actions in herdr-max.
- Herdr Mobile reads the same wire and documents and needs no change; checked live (Verifier V14).

### D8. Patch policy

- **Thin.** A patch is the smallest change that gives the behaviour, in core's own style (lean, one test per
  behaviour, files under 32 KB, platform code in `platform/`). No refactor rides along.
- **One patch per concern**, one commit on `main`, with trailers `Fork-Patch: P<n>-<slug>`, `Upstream: candidate |
  fork-only | <PR URL>` and a `refs <Gitea issue URL>` body line. Base patches (P0) are fork-only and stay at the
  bottom of the stack.
- **Upstreamable by default.** Before a candidate patch is built, an upstream issue describes the need in core's
  terms (core takes issues first for bigger changes). The patch branch is cut from `upstream`, so the PR is one
  commit. A patch upstream refuses stays as `divergent` with the reason.
- **FORK-INVENTORY.md** at the fork's root: one row per patch (id, concern, files, status `carried | upstream-pr |
  superseded | divergent | fork-only`, upstream issue and PR, the Gitea issue, the herdr-max feature that uses it).
  The sync job updates it.
- **Ceiling.** If the stack passes 8 patches, or a weekly sync takes more than 2 hours of lead time three weeks in a
  row, the fork is reviewed with ac: push harder upstream, drop patches, or accept a merge-based fork.
- **Review.** Each patch gets the security agent's two-vendor review before its first release (core holds every
  pane's program); the request goes `--wake`.
- Fork rules for agents go in the fork's `AGENTS.local.md`, which upstream's `AGENTS.md` already tells agents to read.

### D9. Patches and their order

P0 is the base the fork cannot run without. P1-P3 follow the issue's order of value; P1 rides in the first
installed release so the privacy re-approval happens once (§ D10).

| Id | Concern | Upstream | What it unblocks in herdr-max |
|---|---|---|---|
| P0a | Signing identity as two constants (identifier, team) used by `mac-sign`, `macos_bundle.rs`, Info.plist and tests | candidate (as "identity from build constants"); our values fork-only | building and installing our bundle at all |
| P0b | Default releases base and help text point at our manifest | fork-only | `hc update` that never swaps back to upstream |
| P0c | App icon in the bundle | candidate | the icon in Privacy & Security |
| P0d | Release workflow guarded to upstream's repo; `just release` for local signing | fork-only | releases without herdr-app's Apple secrets |
| P1 | Named privacy identities | candidate (issue first) | computer-use hosts on core; `core_pty_panes` retired; phase 6 (delete the PTY runtime) unblocked |
| P2 | Terminal instance checked in the core | candidate | #320 reattach check; #316 M1 far-side check with no window; guarded moves (#301 class) |
| P3 | Type without Enter; read with ANSI | candidate | `pane send-text` and `--chunk` on core and far panes without the DATA-stream adapter; `pane read --format ansi` on far panes |

**P1. Named privacy identities.** Today every holder runs the one bundle executable, so every pane has the same
privacy subject. P1 adds an optional `identity` param to `terminal.run` (and `hc run --identity <name>`), feature
`max.identity`. An identity is a second bundle installed beside the main one, `identities/<name>/Herdr Core.app`: the
same executable, signed with identifier `dev.herdr.max.core.<name>` and display name "Herdr Max Core (<name>)". The
core starts the holder of that terminal from the identity bundle's executable; the holder disclaims as today, so it
is the program's privacy subject. ac grants Accessibility and Screen Recording to "Herdr Max Core (screen)" only;
the main identity keeps none of them. An unknown identity is refused, never silently mapped to the main one. `hc
update` and the installer refresh every installed identity bundle with the main one. The bet that macOS names the
identity bundle (not the main core) in its prompts and lists is checked by a probe before any code (task 1.1). If it
fails, P1 is dropped and computer-use hosts stay on the PTY; P2 and P3 do not depend on it.

herdr-max side (its own change): `[experimental] core_identities = { "<exact session name>" = "screen" }` replaces
`core_pty_panes`, passed only when the core advertises `max.identity`.

**P2. Terminal instance.** Each program a terminal runs gets an `instance`: a random 128-bit id made when the holder
spawns it, stored by the holder (so it survives a core restart), and new when `keep` replaces the program.
`terminal.run`, `terminal.get`, `terminal.list`, attach hellos and terminal events report it. Every method that acts
on a terminal (`send`, `keys`, `kill`, `resize`, typing attach, `machine` forwarding of those) takes an optional
`if_instance` and refuses with `instance_mismatch` (observed instance in the error) when it differs, checked under the
same lock that does the act. Feature `max.instance`. Forwarded actions keep the param, so a check runs on the far
core, where the terminal is.

herdr-max side: the pane saves the instance at spawn; reattach compares it and treats a mismatch as a replaced
terminal (#320); view actions send the displayed instance through the far herdr to its core (#316 M1); `pane respawn`
and moves pass it.

**P3. Type without Enter, read with ANSI.** A new method `terminal.type` (`hc type <t> <text>`) writes text as typed
input with no Enter, in chunks of a bounded size, with core's existing paste handling; `terminal.send` is unchanged.
`terminal.read` gains `format: "ansi"` (text with SGR styling, as the screen holds it), feature `max.read_ansi`; the
default stays text. Both are small and the most likely to be accepted upstream, so they may be upstreamed first even
though they are built last.

Order of building: P0 → P1 probe → P2 → P1 → P3. P2 is built before P1's code because it needs no GUI and closes an
open bug; the first installed release (0.10.0) carries P0, P2 and, if its probe passed, P1.

### D10. The privacy switch: one re-approval, m4m first

What resets: every grant macOS keeps for "Herdr Core" by identity (Accessibility, Screen Recording, Full Disk
Access, Files and Folders, Local Network, Automation, Bluetooth, Camera, Microphone, Contacts, Calendars, Photos).
What does not: grants held by running holders of upstream's bundle stay with those panes until they close. AppData
("access data from other apps", the 1Password prompt) is answered per live responsible process anyway, so it is asked
once per new pane as today.

Steps, on **m4m (canary)**:

1. Before: list the "Herdr Core" rows in every Privacy & Security pane, by ac or by a Codex computer-use agent (no
   GUI app launched from a herdr pane), into the Gitea issue.
2. Install 0.10.0 (§ D6). Running panes keep working; check pane count and pids.
3. Open one new scratch pane per grant that matters (a local network call, a Desktop file read, an Apple Events call)
   and let macOS prompt; ac approves "Herdr Max Core" once per row. With P1: ac grants Accessibility and Screen
   Recording to "Herdr Max Core (screen)" and moves `manager-lab-hlp` to core with that identity.
4. Check: the icon shows, the rows are there, a second new pane does not prompt again, and after a `hc` restart and a
   rebuild with a new version nothing prompts again (the explicit requirement at work).
5. Wait at least one day of normal use on m4m. Any trouble: rollback (§ D6) and STOP before ac-mbm5.

Then **ac-mbm5**, the same steps. Old "Herdr Core" rows are removed by ac only after both Macs ran a week without a
rollback.

### D11. What stays upstream

Everything not in the stack: PTYs and holders, relay and graphics, restart and resume, machines and links, documents,
events, OSC 7501 status, files and exec, the CLI and schema generation, Windows and Linux support, docs. herdr-max
keeps detection, agent identity, layout, todos and the fleet API. Fixes to upstream behaviour (for example #301-class
kill timing) go upstream as issues or PRs first; a fork patch is the fallback when one is needed now, and is dropped
when upstream ships the fix.

## Risks and costs

| Risk or cost | Size | Mitigation |
|---|---|---|
| Weekly rebase conflicts: upstream is busy (44 commits in two weeks) and touches `api.rs`, `run.rs`, `holder.rs` | medium, weekly | small patches; the measure step every week; sync on release tags only; the ceiling in D8 |
| Upstream changes the signing or install code (`macos_bundle.rs`, `releases.rs`, `distribution/`) | medium | P0a makes our identity two constants, so the conflict surface is small; the measure step flags those files |
| A new identity loses every privacy grant | certain, once per Mac | D10: canary, inventory first, gradual by pane, explicit requirement against later resets |
| A wrong `hc update` or upstream installer swaps the identity back | low | docs and skill rule; herdr-max warns on a foreign core; rollback copy kept |
| P1's bet on macOS naming the identity bundle fails | unknown | probe first (task 1.1); P1 dropped without harming P2, P3 |
| Wire drift breaks a far upstream `hc`, a VM or Herdr Mobile | low | D7 rules, the frozen-schema test, live checks V12-V14 |
| We own the process that holds every program | high impact | security review per patch; patches stay thin; no new privileges or entitlements |
| Apple Development certificate expires | yearly | explicit requirement names the team, so renewal is grant-neutral; a check in `just release` warns 30 days ahead |
| Tokens and time (ac, 2026-11-23: keep them down) | ongoing | zero-token measure; sync only on releases; one lead; patches built once and upstreamed |
| Upstream takes a patch under another name or shape | likely, welcome | advertise both names for one release, then drop ours |

## Decisions for ac

1. **Identity (D4):** new identifier `dev.herdr.max.core` named "Herdr Max Core" (recommended), or keep
   `dev.herdr.core` under our team. Grants reset either way; the new name keeps the two apps apart.
2. **Branch model (D2):** rebased patch stack on upstream release tags (recommended), or a merge-based `main` like
   herdr-max.
3. **Go and timing (D9, D10):** build P0 and P2 now and install 0.10.0 on m4m first with one re-approval sitting, P1
   joining if its probe passes (recommended), or wait for P1 before the first install.

## Open questions

- Which Herdr Mobile build ac runs, so V14 uses it (asked at the canary, not now).
- Whether a Linux VM harness needs our hc soon (decides when Linux targets join the manifest).
