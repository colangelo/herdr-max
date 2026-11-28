## Why

herdr-max runs its panes on upstream's herdr-core (`hc` 0.1.21 on both Macs, "Herdr Core.app" signed by upstream's
team 2W9652Q7QR, updated by `hc update` from releases.herdr.dev). Three needs cannot be met in herdr-max or by
waiting on upstream:

1. **macOS privacy per pane.** Every core pane's programs are attributed to Herdr Core.app, so a computer-use host
   session (Accessibility, Screen Recording) must stay on the PTY runtime (`core_pty_panes`), and phase 6 of the
   migration (delete the PTY runtime) cannot happen. Granting those rights to Herdr Core.app would give them to every
   pane (`openspec/changes/herdr-core-client/design.md` § 6.5, gap row 16).
2. **Terminal identity checked inside the core.** After a core reconnect a pane can adopt another live program at
   its address (#320), and a view action can hit another terminal between the check and the act (#316 M1). Only the
   core can close that window.
3. **Missing verbs:** type text without Enter (gap row 69) and read with ANSI (row 70).

ac, 2026-11-27, on https://gitea.cat-bluegill.ts.net/AC-forks/herdr-max/issues/334: *"i think in the end we will
fork pretty soon, bc having everything on our hands cant be beaten"*. This change is the plan the issue asks for. It
reverses one line of the migration plan (§ 6.2: the runtime is "used as an installed binary ... never forked") and
the bet of gap row 24 (our sync burden falls when the runtime is upstream's), so it keeps the fork as small as
possible: a **thin patch fork**, never a rewrite.

## What Changes

- **New repos** `colangelo/herdr-core` (GitHub fork of `herdrdev/herdr-core`, CI and releases) and
  `AC-forks/herdr-core` (Gitea, created by `git push`), local checkout `~/_sync/dev/herdr-core`, remotes `origin`,
  `internal`, `upstream` as in herdr-max.
- **Branch layout:** `upstream` mirrors upstream `master`; `main` is the latest upstream release tag plus a
  **rebased patch stack**, one commit per concern; every released stack is kept by a tag.
- **Weekly sync** on upstream release tags, run like herdr-max's (`herdr-sync-upstream`), with a zero-token measure
  step and a `range-diff` of the stack.
- **Our own build and signature.** Built on m4m, signed with our team CW56R63WQF, identifier `dev.herdr.max.core`,
  shown as "Herdr Max Core", with an explicit designated requirement so that certificate renewals keep privacy
  grants. The bundle gets an app icon (missing today in Privacy & Security).
- **Own semver from 0.10.0**, no codenames, our release manifest; `hc update` follows our manifest, never
  releases.herdr.dev.
- **One privacy re-approval per Mac.** The new signature makes macOS forget every grant to "Herdr Core". The switch
  is planned so ac re-approves once, m4m first (canary), then ac-mbm5, with running panes kept and a rollback.
- **Patch policy:** thin, upstreamable, one patch per concern, a `FORK-INVENTORY.md` with each patch's status and
  upstream PR, wire generation 1 frozen, holder protocol 1 frozen.
- **First three patches, in order:** P1 named privacy identities (per-pane TCC), P2 terminal instance checked in the
  core (#320, #316 M1), P3 type without Enter and ANSI read. Base patches P0 (signing identity, release host, icon,
  CI guard) come first and are fork-only.
- **herdr-max** gains feature-gated use of P1-P3 and works unchanged against upstream `hc`.

## Capabilities

### New Capabilities

- `herdr-core-fork`: the fork's repos and branches, sync, build and signing, privacy identity switch, install, update
  and rollback, versions, patch policy and the first three patches.

### Modified Capabilities

None. herdr-max's behaviour against upstream `hc` is unchanged; its use of the new core features is specified in each
patch's own herdr-max change.

## Impact

- New repo `herdr-core` (fork); in it: `FORK-INVENTORY.md`, `AGENTS.local.md` (fork rules), a sync skill, an install
  script, distribution files for our identity and icon.
- herdr-max: `.claude/skills/herdr-core-sync-upstream/` (new), the core install notes in the `herdr-dogfood` skill,
  `openspec/changes/herdr-core-client/design.md` § 6.2 and row 24 amended after ac's go, later code in
  `src/pane/runtime_io/core_backend/` behind core features.
- Both Macs: Herdr Core.app replaced by our build; privacy grants re-approved once per Mac.
- Cost: a second weekly sync, a security review per patch, signing kept healthy.
