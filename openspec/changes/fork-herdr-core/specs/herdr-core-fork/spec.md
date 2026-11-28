## ADDED Requirements

### Requirement: The fork lives in two repos with upstream read-only

The fork SHALL live in GitHub `colangelo/herdr-core` (a GitHub fork of `herdrdev/herdr-core`) and Gitea
`AC-forks/herdr-core`, with local remotes `origin` (GitHub), `internal` (Gitea) and `upstream` (`herdrdev/herdr-core`,
fetch only). Work SHALL be tracked by `[fork] core:` issues on AC-forks/herdr-max, referenced by full URL in commit
bodies.

#### Scenario: A push to upstream is refused locally
- **WHEN** someone runs `git push upstream` in the fork checkout
- **THEN** git fails because the upstream push URL is `no_push`, and nothing reaches herdrdev

### Requirement: main is an upstream release plus a patch stack

The `upstream` branch SHALL equal a commit of upstream `master` and move only by fast-forward. `main` SHALL be an
upstream release tag plus the fork's patches, one commit per concern, in the order of `FORK-INVENTORY.md`, each
carrying `Fork-Patch` and `Upstream` trailers. Every released `main` head SHALL be kept by a `stack/<version>` tag
before `main` is rewritten, and `main` SHALL be force-pushed only with `--force-with-lease` by the sync job.

#### Scenario: The stack splits into its patches
- **WHEN** a reader lists `base/<tag>..main`
- **THEN** each commit names one patch id from `FORK-INVENTORY.md`, and the inventory lists no patch missing from
  the range

#### Scenario: An old release can be rebuilt after a rebase
- **WHEN** `main` has been rebased onto a newer upstream release
- **THEN** `stack/<old version>` still points at the old head and builds the old release

### Requirement: The weekly measure runs with git only

A measure step SHALL run every week with git only: it lists new upstream commits and tags, flags edits to the
files named in design D3, and test-rebases the stack onto upstream `master` in a scratch worktree, reporting each
patch as clean, conflicting or empty.

#### Scenario: A week with no upstream release
- **WHEN** upstream pushed commits but no new `v*` tag
- **THEN** the measure report is filed with per-patch rebase results, and no branch, tag or release changes

### Requirement: A sync rebases the stack onto each new upstream release

A sync SHALL run only for a new upstream release tag, on its own Gitea issue, with a `range-diff` of the old and new
stack on the issue, `just check` under the m4m heavy lock, and fork CI green on Linux, macOS and Windows before a
release.

#### Scenario: Upstream took a patch
- **WHEN** a patch rebases to an empty commit onto the new release
- **THEN** the sync drops it and marks its inventory row `superseded` with the upstream commit

### Requirement: Our bundle is signed with our team and a stable identity

The fork SHALL build "Herdr Core.app" on m4m, sign it with team CW56R63WQF, identifier `dev.herdr.max.core` and
display name "Herdr Max Core", hardened runtime and upstream's entitlements, with the designated requirement
`identifier "dev.herdr.max.core" and anchor apple generic and certificate leaf[subject.OU] = "CW56R63WQF"`. The
installer and `hc update` SHALL accept only bundles meeting that requirement (or an ad-hoc local build with that
identifier) and SHALL refuse upstream's.

#### Scenario: Our installer refuses upstream's bundle
- **WHEN** our `hc` is asked to install a bundle signed by team 2W9652Q7QR
- **THEN** it refuses, names the expected identity, and the installed bundle is unchanged

#### Scenario: A renewed certificate keeps the identity
- **WHEN** a bundle is signed with a renewed certificate of team CW56R63WQF
- **THEN** `codesign --verify --strict -R` with the requirement above passes, and the grants given to the previous
  build still apply

### Requirement: The bundle carries an icon

The bundle SHALL contain `Contents/Resources/AppIcon.icns`, name it in `CFBundleIconFile`, seal it in the signature,
and be registered with LaunchServices after install.

#### Scenario: Privacy & Security shows the icon
- **WHEN** ac opens a Privacy & Security list holding "Herdr Max Core"
- **THEN** its row shows the herdr icon, not the generic app icon

### Requirement: Versions are our own semver and updates use our manifest

Fork releases SHALL use semver from 0.10.0 with no codenames, and `hc --version` SHALL print `hc <version>`. The
upstream base SHALL be named in the release notes, `CHANGELOG.md` and `FORK-INVENTORY.md`. `hc update` and `hc
machine add --install` SHALL read only our manifest, and the build SHALL advertise the feature `max.fork`.

#### Scenario: hc update on a fork Mac
- **WHEN** `hc update` runs with no `HERDR_RELEASES_URL` set
- **THEN** it reads our `core/latest.json` and makes no request to releases.herdr.dev

### Requirement: Install keeps running programs and has an offline rollback

`just install` SHALL keep a copy of the installed bundle under `~/.local/state/herdr-core-fork/rollback/`, install the
new bundle with its own `--hc-install-bundle`, and restart every running core session on that Mac through
`scripts/restart-core.sh` with that session's `HC_SESSION`. A rollback SHALL install the kept bundle with its own
executable and restart the same sessions, with no download.

#### Scenario: Install on a Mac with live agent panes
- **WHEN** `just install` runs on m4m while herdr-max panes run on cores `default` and `herdr`
- **THEN** both cores report our version, every terminal keeps its pid, and every herdr-max pane is re-adopted with
  no pane closed

#### Scenario: Rollback to upstream
- **WHEN** the rollback runs after a fork install
- **THEN** both cores report the upstream version, every terminal keeps its pid, and holders started by either build
  keep running

### Requirement: The privacy switch is one re-approval per Mac, canary first

The first fork install SHALL go to m4m only. Before it, the "Herdr Core" rows of every Privacy & Security list SHALL
be recorded on the Gitea issue. After it, ac SHALL approve "Herdr Max Core" once per needed grant, and ac-mbm5 SHALL be
installed only after at least one day on m4m with no rollback. A later fork release SHALL not prompt again for any
grant already given.

#### Scenario: A second release after the switch
- **WHEN** 0.10.1 is installed on m4m after ac approved 0.10.0's grants
- **THEN** new panes use the same grants with no new prompt and no new Privacy & Security row

#### Scenario: Trouble on the canary
- **WHEN** a pane on m4m loses a grant it needs or a core fails after the switch
- **THEN** m4m is rolled back, ac-mbm5 is not installed, and the issue records why

### Requirement: Wire generation 1 and holder protocol 1 stay frozen

Patches SHALL keep `GENERATION = 1` and holder `VERSION = 1`, SHALL add only optional params, optional result
fields, new methods and new `max.`-prefixed features, and SHALL keep every method, param and result field of the
upstream base's OpenRPC document unchanged. Holder payloads SHALL gain only optional fields.

#### Scenario: Our schema against the upstream base
- **WHEN** the frozen-wire test compares our generated OpenRPC document with the base fixture
- **THEN** every upstream method, param and result field is present with the same shape

#### Scenario: Mixed versions on a core link
- **WHEN** our core links to a far Mac or VM running upstream `hc` 0.1.x
- **THEN** listing, attach, run, send and read work across the link, and a fork-only feature is reported as missing,
  not failed

### Requirement: Patches stay thin, separate and inventoried

Each patch SHALL be one commit for one concern, built in core's style, recorded in `FORK-INVENTORY.md` with its
status, upstream issue and PR, Gitea issue and the herdr-max feature using it. A candidate patch SHALL have an
upstream issue before it is built and a PR branch cut from `upstream`. Each patch SHALL get the security agent's
review before its first release. When the stack passes 8 patches or a sync takes more than 2 hours three weeks in a
row, the fork SHALL be reviewed with ac.

#### Scenario: A patch as an upstream PR
- **WHEN** a candidate patch's PR branch is opened against `herdrdev/herdr-core`
- **THEN** it holds exactly one commit, upstream's `just check` passes on it, and it references no fork-only name

### Requirement: P1 gives a terminal a named privacy identity

When the core advertises `max.identity`, `terminal.run` SHALL accept an optional `identity`, start that terminal's
holder from the installed identity bundle (identifier `dev.herdr.max.core.<name>`), and refuse an unknown identity.
Without `identity` a terminal SHALL behave as upstream's. Installing or updating the core SHALL refresh every
installed identity bundle.

#### Scenario: A computer-use host on core
- **WHEN** a terminal is run with `identity = "screen"` and its program asks for Screen Recording
- **THEN** macOS names "Herdr Max Core (screen)", and a terminal run without an identity cannot use that grant

#### Scenario: Unknown identity
- **WHEN** `terminal.run` names an identity with no installed bundle
- **THEN** it refuses with an error naming the identity, and no terminal is created

### Requirement: P2 checks a terminal's instance inside the core

When the core advertises `max.instance`, each program a terminal runs SHALL have an `instance` id made at spawn,
kept by its holder across core restarts and new when `keep` replaces the program, reported by run, get, list, attach
hellos and events. Methods that act on a terminal SHALL accept an optional `if_instance` and refuse with
`instance_mismatch`, under the same lock as the act, when it differs; forwarded machine calls SHALL carry it to the
far core.

#### Scenario: Reattach after a replaced program
- **WHEN** a `keep` terminal's program is replaced and a client sends input with the old `if_instance`
- **THEN** the core refuses with `instance_mismatch` naming the new instance, and no byte reaches the new program

#### Scenario: Instance survives a core restart
- **WHEN** the core restarts with a terminal's holder alive
- **THEN** `terminal.get` reports the same instance as before the restart

### Requirement: P3 types without Enter and reads with ANSI

When advertised, `terminal.type` SHALL write text as typed input with no Enter, in bounded chunks, and `terminal.read`
SHALL accept `format: "ansi"` returning the screen text with its SGR styling. `terminal.send` and the default read
SHALL be unchanged.

#### Scenario: Type into a prompt
- **WHEN** `hc type t1 "hello"` runs against a shell at its prompt
- **THEN** the prompt shows `hello`, nothing ran, and a later `hc keys t1 Enter` runs it

#### Scenario: ANSI read
- **WHEN** a terminal shows red text and `terminal.read` is called with `format: "ansi"`
- **THEN** the result carries the SGR sequence for red around that text, and the same call without `format` returns
  plain text

### Requirement: The change is done only when every verifier row passes

The fork SHALL count as done only when every row V1-V22 of the table below passes. Rows V1-V3 SHALL pass before P1-P3
are built. Rows V8-V11 are the privacy switch on real Macs and need ac.

#### Scenario: Required tests
- **WHEN** the lead reports the fork done on #334
- **THEN** the report gives the result of every row below, and none failed

| Id | What it proves | Where it is met | Answer key | How compared | Pass |
|---|---|---|---|---|---|
| V1 | the plan is complete | this change | OpenSpec's schema | `openspec validate fork-herdr-core --strict` | exit 0 |
| V2 | the sync cost is known before we commit | a dry run: the P0 patches drafted on `v0.1.21`, rebased onto `v0.1.22` and onto upstream `master` | upstream's own suite | conflicts counted, lead time logged on the issue; upstream `just check` on the result | ≤ 1 conflicted file per patch and `just check` exit 0 |
| V3 | P1's premise: macOS names the identity bundle | a scratch `HC_SESSION` on m4m whose core and holders run a copy of the bundle signed `dev.herdr.max.core.probe` | the prompt and the Privacy & Security row | ac (or a Codex computer-use agent) reads the prompt's app name | the prompt names the probe identity, not "Herdr Core" |
| V4 | our build is signed as designed | the built bundle | requirement in D4 | `codesign --verify --strict -R '<requirement>'`; `codesign -dv` | exit 0; identifier and team match |
| V5 | our installer refuses upstream's bundle | our `hc --hc-install-bundle` on upstream's 0.1.22 bundle, scratch install dir | the error in the spec | exit code and installed-link target before and after | refused; link unchanged |
| V6 | the wire stays generation 1 | the fork's test suite | upstream base `schema/` fixture | frozen-wire test (superset check) | test passes; fails when a field is removed (checked once by hand) |
| V7 | install keeps programs; rollback works offline | m4m, scratch cores first, then the live `default` and `herdr` cores | pids and pane list before | `hc terminal list` pids and `herdr-max agent list` before and after install and rollback | identical pids; no pane closed; rollback with network off |
| V8 | the icon shows | Privacy & Security on m4m | herdr logo | ac looks, screenshot on the issue | icon visible |
| V9 | one re-approval on the canary | m4m after 0.10.0 | the grant inventory recorded before | each recorded grant re-approved once; a second new pane per grant | no second prompt |
| V10 | grants survive a release | m4m, install 0.10.1 after V9 | V9's rows | new panes after the upgrade; Privacy & Security rows | no prompt, no new row |
| V11 | the second Mac follows | ac-mbm5 after a day on m4m with no rollback | V9 on ac-mbm5 | same as V9 | no second prompt; icon visible |
| V12 | mixed versions on a link | our core on m4m linked to upstream `hc` 0.1.x in a scratch session (loop `--via`, as core-phase5's probes) | upstream-to-upstream behaviour | list, attach, run, send, read across the link; a fork feature asked of the far side | all work; the fork feature reported missing |
| V13 | herdr-max still runs on upstream hc | herdr-max core live tests (`just core-live-test`) against upstream 0.1.22 and against our build | same suite on both | exit code | 0 on both |
| V14 | Herdr Mobile keeps working | ac's phone against m4m on our core | today's behaviour on upstream core | spaces, terminals, typing, a status change seen on the phone | all seen as before |
| V15 | P1 isolates a grant | m4m, `manager-lab-hlp` on core with `identity = "screen"`; a plain pane beside it | V3's result | computer-use MCP loads in the identity pane; the plain pane is denied Screen Recording | both as stated |
| V16 | P2 closes #320 | fork test: `keep` terminal replaced, old `if_instance` sent; herdr-max reattach test against a fake core | spec scenario | refused with `instance_mismatch`; herdr-max holds input and shows the replacement | both pass |
| V17 | P2 closes #316 M1 | herdr-max view test: a far terminal respawned between the view's check and its close | spec scenario | the far core refuses; the new program lives | refused; pid alive |
| V18 | P2 instance survives a restart | fork test with a real holder across `hc server restart` | instance before | `terminal.get` after | equal |
| V19 | P3 type and ANSI read | fork tests with a real PTY; herdr-max `pane send-text` and `pane read --format ansi` on a core pane | spec scenarios | screen text and returned bytes | as in the scenarios |
| V20 | each patch is upstreamable | the PR branch of each candidate patch | upstream's `just check` and `CONTRIBUTING.md` | one commit, check exit 0, no fork name (`max.`, `dev.herdr.max`, herdr-max) in the diff; features named for upstream | all candidate patches pass |
| V21 | each patch passed security review | the security agent's review file per patch | no P0 or P1 findings | review file on the issue | present, no open P0/P1 |
| V22 | the sync works on a real release | the first weekly sync after 0.10.0 | the stack before | `range-diff`, `just check`, fork CI on three OS, install on m4m | all green; inventory updated |
