## Ground rules

Planned 2026-11-28 for https://gitea.cat-bluegill.ts.net/AC-forks/herdr-max/issues/334. Verifier rows V1-V22 are at the
end of `specs/herdr-core-fork/spec.md`. Nothing here starts before ac's go on the three decisions in design.md §
Decisions for ac.

Heavy cargo on m4m only under the shared lock: `lockf -k /tmp/m4m-heavy.lock nice -n 15 env CARGO_BUILD_JOBS=6
NEXTEST_TEST_THREADS=6 ZIG=/opt/homebrew/opt/zig@0.16/bin/zig <cmd>`. Core tests and smokes run in scratch
`HC_SESSION`s with scratch XDG paths under `/var/tmp`; no test touches ac's `default` or `herdr` core, runs upstream's
`hc update`, or launches a GUI app from a herdr pane. Real-agent smokes cost money: ask first. Privacy prompts are read
by ac or a Codex computer-use agent. Steps that restart cores on a real Mac go to m4m first; on any trouble, STOP both.

## 0. Before code

- [x] 0.1 ac answers the three decisions (identity, branch model, go and timing) through the gestore desk
  (2026-11-29: "rec, rec, rec", the three recommendations)
- [x] 0.2 Amend `openspec/changes/herdr-core-client/design.md` § 6.2 ("never forked") and § 2b row 24 to point at this
  change
- [ ] 0.3 Verifier review by a second reader (not the builder): the herdr coordinator or a subagent of it
- [x] 0.4 Gitea sub-issues `[fork] core: P0 base`, `P1 identities`, `P2 instance`, `P3 type and ANSI read`,
  `switch on m4m`, `switch on ac-mbm5`, each linking #334 (#341, #342, #343, #344, #345, #346)
- [ ] 0.5 Upstream issues on `herdrdev/herdr-core` for P1, P2 and P3, written in core's terms (no herdr-max names),
  before each is built. **On hold (2026-11-29):** the house rule for agents (herdr-max `AGENTS.md`, external contributor
  guardrail: an agent files upstream only verified, reproducible bug reports, never feature requests) conflicts
  with this task, although herdr-core's own `CONTRIBUTING.md` invites feature requests. ac decides whether these
  issues are filed, and by whom
- [ ] 0.6 V1: `openspec validate fork-herdr-core --strict`

## 1. Probes (no fork code)

- [ ] 1.1 V3: P1's premise, with no code. Copy the installed bundle to a scratch directory, re-sign the copy with our
  Apple Development identity and identifier `dev.herdr.max.core.probe` (the installer is not used), start a scratch
  core from the copy (`HC_SESSION=probe`, scratch XDG paths, through `scripts/restart-core.sh`) so its holders run
  the copy, and trigger one harmless prompt from a terminal (a Desktop file read). Record the app name macOS shows,
  then stop the scratch core and delete the copy. If the prompt does not name the probe identity, P1 is dropped
  (design D9) and the issue says so
- [x] 1.2 Read upstream's `holder.rs` spawn path and record where a holder's executable is chosen (P1 touch points)
  and where a terminal's lock is taken for send, keys, kill and resize (P2 touch points), in design D9

## 2. Repos and layout

- [x] 2.1 GitHub fork `colangelo/herdr-core` (fork button), Actions on; Gitea `AC-forks/herdr-core` by `git push`
- [x] 2.2 Clone to `~/_sync/dev/herdr-core`, submodule `vendor/ghostty` at depth 1, remotes `origin`, `internal`,
  `upstream` (push URL `no_push`); `just --list` default recipe kept
- [x] 2.3 Branches `upstream` and `main` at `v0.1.22`; tag `base/v0.1.22`; both pushed to both remotes
- [x] 2.4 `AGENTS.local.md` (fork rules: patch policy D8, trailers, never run upstream's installer, the heavy lock)
  and `FORK-INVENTORY.md` (empty table, columns of D8)

## 3. P0: base patches (fork-only except where marked)

- [x] 3.1 P0a: identifier and team as two constants used by `scripts/mac-sign`, `distribution/macos-Info.plist`,
  `platform/macos_bundle.rs` and `tests/macos_distribution.rs`; our values `dev.herdr.max.core`, CW56R63WQF; the
  explicit designated requirement passed to `codesign -r`; display name "Herdr Max Core". Upstream: candidate
  (constants only)
- [x] 3.2 P0b: default releases base `https://raw.githubusercontent.com/colangelo/herdr-core/releases`; help and
  error text name it; feature `max.fork` advertised
- [x] 3.3 P0c: `AppIcon.icns` from herdr's logo, `CFBundleIconFile`, `mac-bundle` copies `Contents/Resources`.
  Upstream: candidate
- [x] 3.4 P0d: `release.yml` guarded to `herdrdev/herdr-core`; `just release` (build on m4m, bundle, sign, V4 check,
  certificate expiry warning at 30 days, `scripts/manifest`, upload to GitHub Releases, update the `releases`
  branch)
- [x] 3.5 The frozen-wire test (D7, V6) with the `base/v0.1.22` schema fixture; checked once by hand to fail on a
  removed field
- [x] 3.6 V2: draft P0 on `v0.1.21`, rebase onto `v0.1.22` and `upstream/master`, count conflicts, log lead time on
  the issue
- [x] 3.7 V4, V5 on a scratch install dir; `just check` 0; fork CI green on three OS

P0 results (2026-11-29, m4m; record: https://gitea.cat-bluegill.ts.net/AC-forks/herdr-max/issues/341):

- 2.x: `main` and `upstream` at `v0.1.22`, tag `base/v0.1.22`, on both remotes. GitHub's default branch is
  `main`. The fork's copied `master` is left as upstream's. `target` is a symlink to `target.noindex`.
  `AGENTS.local.md` is force-added because upstream's `.gitignore` lists it.
- 3.4: `just release` builds and signs; `just release --publish` uploads, and it is not run yet. CI also runs
  on pushes to `main`. Bare `just` lists the recipes.
- 3.5: upstream already has `tests/compat.rs` (the "API only grows" rules). The frozen-wire test reuses those
  rules against `schema/upstream-base.openrpc.json`, and also asserts `GENERATION` and holder `VERSION` = 1.
  Checked by hand: with a field and a method added to the fixture, the test fails and names both.
- 3.6 (V2, git part): the stack rebases onto `upstream/master` (12 commits past `v0.1.22`) with 0 conflicts,
  and drafted on `v0.1.21` (44 commits back) with 0 conflicts. The first draft conflicted on one file,
  `api.rs` `FEATURES`, because upstream appends there. `max.fork` now sits first in that list. Lead time: under a
  minute of git. Not done: upstream's `just check` on the rebased-onto-master result.
- 3.7: V4 passes. The bundle and the standalone binary meet the D4 requirement, the embedded designated
  requirement names team CW56R63WQF, the display name is "Herdr Max Core", the icon is in `Contents/Resources`,
  and upstream's requirement rejects the bundle. V5 passes in a scratch `HOME`: our `--hc-install-bundle`
  refuses upstream's signed 0.1.22 bundle ("expected the signature of dev.herdr.max.core, team CW56R63WQF")
  and the installed link is unchanged. Upstream's installer refuses ours. `just check` exit 0. Fork CI is green
  on Linux, macOS, Windows and the upgrade-from-`v0.1.22` job. One local run failed once on the timing test
  `keep::a_kept_run_timeout_retains_the_claim_until_the_holder_answers` (it gives the holder 50 ms, on a
  loaded host). It passed on the rerun and in CI.
- The version stays `0.1.22` until the 0.10.0 bump (8.1).

## 4. Sync job

- [ ] 4.1 `scripts/sync_measure.sh` in the fork (D3 step 1, zero tokens), with `--notify` (file plus bell to
  `herdr`)
- [ ] 4.2 Skill `.claude/skills/herdr-core-sync-upstream/SKILL.md` in herdr-max (D3 steps 1-3, roles, rollback), and
  a pointer to it from `herdr-sync-upstream`
- [ ] 4.3 The weekly trigger: the same durable trigger as herdr-max's sync, run after it

## 5. P2: terminal instance

- [x] 5.1 Tests first (core style, real PTYs): instance at spawn, new on `keep` replacement, same across `hc server
  restart` (V18), `if_instance` refused under the act's lock for send, keys, kill, resize and typing attach, carried
  by machine forwarding (V16 core part)
- [x] 5.2 Build it: holder stores the instance (optional field in its payloads, `VERSION` 1), API fields and param,
  feature `max.instance`, schema regenerated, `hc --skill` manual updated
- [x] 5.3 Security review request (`--wake`), V21

P2 results (2026-11-29, m4m; record: https://gitea.cat-bluegill.ts.net/AC-forks/herdr-max/issues/343): PR
https://github.com/colangelo/herdr-core/pull/1, head `ecbe1a0`, CI green on Linux, macOS, Windows and upgrade.
Design as built in D9. Security asked `--wake` (msg_id `672542434b1e4c94a3428c9af443378e`); V21 stays open until
its review file is on the issue.
- [ ] 5.4 herdr-max change (own OpenSpec change and issue): save the instance, check on reattach (#320), send it on
  view actions (#316 M1), pass it on respawn and moves; V16 herdr part, V17

## 6. P1: named privacy identities (only if 1.1 passed)

- [ ] 6.1 Tests first: unknown identity refused; a terminal without `identity` unchanged; the holder of an identity
  terminal runs the identity bundle's executable; install and update refresh identity bundles
- [ ] 6.2 Build it: `identity` param and `--identity` flag, feature `max.identity`, the `identities/<name>/` bundles
  made and signed by `just install` from a list in the fork config, schema and manual updated
- [ ] 6.3 Security review request (`--wake`), V21
- [ ] 6.4 herdr-max change: `[experimental] core_identities` replacing `core_pty_panes`, used only when advertised;
  V15

## 7. P3: type without Enter, ANSI read

- [ ] 7.1 Tests first: `terminal.type` no Enter and chunking; `terminal.read format: "ansi"` styling; defaults
  unchanged
- [ ] 7.2 Build it; feature names; schema and manual updated; security review (V21)
- [ ] 7.3 herdr-max change: `pane send-text` and `--chunk`, `pane read --format ansi` on core and far panes through
  the new verbs when advertised; V19

## 8. Release 0.10.0 and the switch

- [ ] 8.1 Release 0.10.0 = P0 + P2 (+ P1 if done); `CHANGELOG.md` entry naming the base `v0.1.22`; inventory rows
- [ ] 8.2 V12 mixed link and V13 herdr-max live tests against both cores, in scratch sessions
- [ ] 8.3 m4m: grant inventory recorded (D10 step 1), rollback copy kept, `just install`, V7 on the live cores
- [ ] 8.4 m4m: re-approval sitting with ac (D10 step 3), V8, V9; with P1, `manager-lab-hlp` moved to core with
  `identity = "screen"` (V15)
- [ ] 8.5 m4m: 0.10.1 (a trivial release) installed, V10; Herdr Mobile check V14
- [ ] 8.6 One day on m4m without trouble, then ac-mbm5 the same way, V11; manager-aruba-hlp moved with P1
- [ ] 8.7 Herdr skill, `herdr-dogfood` and `hc --skill` notes: never run upstream's installer or `hc update` from
  releases.herdr.dev on a fork Mac
- [ ] 8.8 After a week on both Macs: ac removes the old "Herdr Core" rows; rollback copies kept one more release

## 9. Close

- [ ] 9.1 V20 for every candidate patch; upstream PRs opened with ac's go, one at a time
- [ ] 9.2 V22 on the first weekly sync after 0.10.0
- [ ] 9.3 Close #334 with a comment naming the installed version on each Mac and the verifier results
