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

**Touch points in upstream (task 1.2, read 2026-11-29 at `v0.1.22`, commit 6e29846; paths under
`crates/herdr-core/src/`, lines move with upstream).**

Two findings change the patch shapes:

- **The holder is shared, not per terminal.** `Core::start_holder` (`runtime.rs:298-312`, under
  `Core.holder_start`) starts a holder only when `State::current()` (`runtime.rs:133`) has none, and every
  new terminal goes to that one holder (`api/run.rs:136-146`). A holder is "current" only when its build id
  equals the core's (`platform/session.rs:17-27`, `client::build_id` `client.rs:54-66` = file identity
  `dev:ino:mtime:size` outside Linux); `take_over` (`runtime.rs:403-438`) drains any other. So P1 cannot
  just point one terminal at another executable: it needs one holder per identity (a current holder per
  identity, keyed by identity, with the build check comparing against that identity bundle's executable),
  plus `recover_kept` (`kept.rs:85`, which always picks `st.current()`) choosing by identity. This makes P1
  larger than D9 assumed; size it after the probe (1.1).
- **send and keys check and write under separate locks.** `Core::type_in` (`input.rs:316-404`) runs the
  checks in one `Core.state` critical section (`input.rs:343-368`) and writes the bytes under later, fresh
  acquisitions (`379-402`, with a paste pause between). The only serialization in between is the
  per-terminal tokio mutex `State.queues` (`runtime.rs:59`; `State.sends` `runtime.rs:60` too for a submit).
  `recover_kept` does not take `queues`. So P2's `if_instance` check must be repeated in each write section
  (or the write sections must refuse once the program changed), not only in the first check.

P1 (holder executable and privacy subject):

- Spawn: `Core::ensure_holder` `runtime.rs:293` → `start_holder` `298-312` → `client::spawn_detached`
  (`client.rs:200-221`, executable = `EXE` from `remember_exe` `client.rs:15` / `cli.rs:136`, else
  `current_exe()`; args `hold --socket <session>.holder.<hex>.sock`; env = the core's minus `HC_SCOPE`, plus
  `HC_RUNTIME=1`) → `platform::spawn_detached` (`platform/unix.rs:229-244`, setsid).
- Disclaim: `macos_responsibility::holder_startup` (`platform/macos_responsibility.rs:12-33`, from
  `platform::daemon_startup` `platform/mod.rs:63-68`, `cli.rs:135`) re-execs a `hold` process with
  `POSIX_SPAWN_SETEXEC` and `disclaim` (`92-93`), using the canonical bundle path when `source_is_bundle`.
  The core disclaims in `macos_launchd::detach` (`macos_launchd.rs:257-271`). Terminal programs are never
  disclaimed: `Holder::spawn` (`holder.rs:316-369`) → `platform::spawn_pty` (`unix.rs:712-753`).
- Bundle checks a second bundle must pass: `macos_bundle::bundle` (`macos_bundle.rs:13-16`, root named
  exactly `Herdr Core.app`), `source_is_bundle` (used by `holder_startup` and by `macos_appkit::check_in` via
  `prepare_holder`, `platform/mod.rs:83`, `holder.rs:92`). So an identity bundle keeps the directory name
  `identities/<name>/Herdr Core.app`.
- Per-terminal option path: `RunParams` (`api/types.rs:220`, no `deny_unknown_fields` anywhere, so an older
  core ignores a new param silently: gate on the feature) → `terminal_run` `api/run.rs:5` → `start`
  `api/run.rs:91` (holder chosen at `136-146`, `proto::Spawn` built at `174`, sent at `178`). Payload
  `holder_proto::Spawn` (`holder_proto.rs:39-46`; a new field needs `#[serde(default)]`). A per-terminal field
  that persists goes on `Terminal` (`terminals.rs:14`, kept out of `Public` via `PRIVATE`
  `terminals.rs:411-429`).
- Paths an identity must survive: keep restart (`Registry::finish` `terminals.rs:337-359`,
  `Core::recover_kept` `kept.rs:47-141`, run at `server.rs:78` and every second at `server.rs:81`); core
  restart (`Core::start` `runtime.rs:173` → `attach_all` `323-374` → `take_over` `378-455` → `adopt`
  `460-573`, matching `t.holder == welcome.instance`); relink (`read_holder` `591-641`, `relink`
  `646-685`); a holder restarting a dead core (`Holder::supervise` `holder.rs:437-464` → `client::spawn_core`
  `client.rs:194`, with the holder's own executable: an identity holder would start the core from the
  identity bundle, which must be prevented or made harmless).

P2 (terminal instance under the act's lock):

- Lock: `Core.state: Mutex<State>` (`runtime.rs:31`, `Core::lock` `223`). `resolve` (`api.rs:183-186`) maps
  address to id under a short lock; `st.link(id)` (`runtime.rs:127-130`); `Link::input`/`send` (`139-147`)
  only queue to a writer thread (`424-432`).
- send: `terminal_send` `api.rs:485` → `Core::send` `input.rs:408` → `send_message` `416` (`check_program`
  at `424`) → `type_in` (above). keys: `terminal_keys` `api.rs:557` → `Core::keys` `input.rs:516` →
  `type_in` (takes `queues`, not `sends`).
- kill: `terminal_kill` `api.rs:328` (several short locks: resolve `329`, live `330`, `killing.insert`
  `331`) → `Core::kill` `runtime.rs:879-913` (signal rounds, each a new lock, `Core::signal` `856-860`).
- resize: no `terminal.resize` method; only attach viewers resize: wire RESIZE (`server.rs:432-434`) →
  `viewer_resize` `viewers.rs:324-327` → `apply_size` `387-412`, one lock. Also attach `viewers.rs:96-98`,
  detach `364-383`, `nudge` `runtime.rs:576-589`. So P2's resize check rides on the attach.
- typing attach: `terminal_attach` `api.rs:449` (resolve `457`) → `Core::attach` `viewers.rs:70-111` (one
  lock, `check_program` at `73`). Input frames: `viewer_input` `viewers.rs:298-322` (lookup, gate and
  `link.input` under one lock). `record_finish` (`runtime.rs:807-809`) drops every viewer when a program ends,
  so an attach never spans two programs: checking `if_instance` at attach time is enough.
- keep replacement: `recover_kept` loop `kept.rs:84-139` (new scope token `kept.rs:98-99`, `Spawn` at
  `113`), confirmed in `spawn_result` `runtime.rs:725-760`. An existing per-program token already exists:
  `Terminal.scope` (`terminals.rs:113-115`, a fresh `sweep::token()` per spawn, `api/run.rs:169-170`, exported
  as `HC_SCOPE`, saved in `terminals.json` so it survives a core restart). P2 can derive `instance` from it
  or store a new id beside it; to be held by the holder, add it to `proto::Spawn`, keep it in `Term`
  (`holder.rs:20-33`, insert `348`) and report it in `HeldTerminal` (`holder_proto.rs:94-101`, filled at
  `holder.rs:210`), checked in `adopt` (`runtime.rs:475-490`).
- Machine forwarding: `server::handle` `server.rs:507-544` → `remote::route` (`remote.rs:844-881`) copies the
  params and changes only `terminal`, `caller` and `on`, so `if_instance` reaches the far core unchanged
  (`forward_once` `remote/run.rs:77` → `Line::call` `remote.rs:106-127`). Attach params are kept in
  `Relayed` (`remote/viewers.rs:165`) and resent on reattach (`25-44`), so the far core checks again. An older
  far core ignores `if_instance`: gate on `line.features` as `"shell"` is (`remote/run.rs:86`).
- Constants: `holder_proto::VERSION` `holder_proto.rs:9` (= 1, never enforced: the holder discards `Hello`,
  `holder.rs:187`, and the core does not read `welcome.version`); `api::GENERATION` `api.rs:16`;
  `api::FEATURES` `api.rs:17-27`, sent in `hello` at `api.rs:209`.

**P2 as built (2026-11-29, https://gitea.cat-bluegill.ts.net/AC-forks/herdr-max/issues/343).**

- **A new id beside `scope`, not derived from it.** `instance` is `platform::random_hex()` (128 bits), made by the
  core when it sends a spawn (`api/run.rs` `start`, `kept.rs` `recover_kept`) and stored on `Terminal`. Why not
  `scope`: it is crash-cleanup state (`PRIVATE`, never shown), it is put into every program's environment as
  `HC_SCOPE` and matched by the sweep, and it carries a timestamp prefix. Publishing it would tie a cleanup token
  to a public identity, and an upstream reviewer would have to reason about both. A separate field costs one
  string.
- **Held by the holder.** `Spawn`, `Spawned` and `HeldTerminal` gain an optional `instance` (`#[serde(default)]`,
  omitted when absent; holder `VERSION` stays 1). The holder keeps it in `Term` and reports it in every welcome
  and in a repeated `SPAWNED`. On `adopt` the core takes the holder's value; a holder that cannot say (upstream's)
  keeps the saved one, and a program with none (started by an upstream core) gets one then. The record is also
  saved in `terminals.json`, which upstream cores ignore.
- **Lock windows guarded.** send and keys: `type_in` checks `if_instance` in the same critical section as
  `check_program` and `prepare`, and again under the lock of every later write (`FirstTask`, `Write`,
  `EndDraft`); a change stops typing, drops the keys a person typed meanwhile and returns `instance_mismatch`
  (`send_message` also refuses before `settle`). kill: one critical section checks liveness and the instance and
  inserts into `killing`; `recover_kept` now skips terminals in `killing`, so no new program can start between the
  check and the signals. attach (typing and resize): checked under `Core::attach`'s one lock; a program's end drops
  its viewers, so a stream never reaches the next one. Without `if_instance` every path behaves as upstream's.
- **Forwarding.** `Line::call_into`, which every machine and peer call and every (re)attach goes through, refuses a
  call carrying `if_instance` with `needs_update` when the far line lacks `max.instance`; otherwise the param
  travels unchanged and the far core checks it.
- **API.** Feature `max.instance`; `instance` on the public terminal record (run, get, list, attach, events);
  `if_instance` on `terminal.send`, `terminal.keys`, `terminal.kill` (now `KillParams`, same fields plus this one)
  and `terminal.attach` (API only); CLI `--if-instance` on send, keys and kill; error kind `instance_mismatch`
  (message names the observed instance, CLI exit code 1).
- **Limits.** The core makes the id, the holder echoes it, so "made at spawn" means when the core sends the spawn.
  An `instance_mismatch` carries the observed instance only in its message (RPC errors have no data field beyond
  kind and hint). Upstream holders adopted after the install get an id from the core, kept only in
  `terminals.json`.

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
