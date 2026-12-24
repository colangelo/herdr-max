# public-copy Specification

## Purpose

TBD - created by archiving change github-public-copy. Update Purpose after archive.

## Requirements

### Requirement: GitHub receives only exported commits

No release, land, roll-forward or build script SHALL push `master`, a feature branch or a private tag to the
GitHub remote. The GitHub `master` SHALL only ever receive commits made by `github-export`.

#### Scenario: a release publishes the export

- **WHEN** `release.sh <version>` runs to the end
- **THEN** Gitea `master` holds the release commit, and GitHub `master` holds one new commit whose tree is
  the export of that release commit and whose message names the private sha

#### Scenario: no script pushes master to GitHub

- **WHEN** the release scripts are searched for pushes to the GitHub remote
- **THEN** the only push to it is the one inside `github-export --push`

### Requirement: The public tree names nothing private

The exported tree SHALL contain no match of the leak pattern outside the exact-line allow list, and the
export SHALL stop, with file and line, when one is found. The export SHALL NOT rewrite the contents of any
file it keeps.

#### Scenario: a private host stops the export

- **WHEN** a kept file names the Gitea host
- **THEN** `github-export` exits non-zero, prints the file and line, and pushes nothing

#### Scenario: kept files are byte-identical

- **WHEN** an export is built from sha S
- **THEN** every path in the public tree has the same blob as in S

### Requirement: The check runs before landing

`just check` SHALL run the export check in dry mode, so a change that adds a private name to a kept path
fails before it lands.

#### Scenario: a new private name fails the check

- **WHEN** a commit adds a machine name to a comment in `src/`
- **THEN** `just public-copy-check` fails and names the line

### Requirement: Public history only moves forward

After the cutover, each export SHALL be a child of the current public head, and an export whose tree
equals the head's tree SHALL make no commit.

#### Scenario: two releases in a row

- **WHEN** two releases are published one after the other
- **THEN** GitHub `master` moved by fast-forward both times and the first release's commit is still an
  ancestor of the head

#### Scenario: re-running the export

- **WHEN** `github-export --push` runs twice with no new commit on Gitea
- **THEN** the second run makes no commit and pushes nothing

### Requirement: The release path survives the cutover

The 5 releases SHALL keep their names, tags and assets; the update feed files on raw GitHub SHALL be
byte-identical before and after the cutover; the brew formula SHALL download the same asset.

#### Scenario: update check after the cutover

- **WHEN** a herdr-max binary runs its update check against the stable and preview feeds after the cutover
- **THEN** it reports the same available version it reported before

#### Scenario: only public refs remain

- **WHEN** the GitHub refs are listed after the cutover
- **THEN** they are `master` and the 5 release tags, and every commit reachable from them passes the leak
  check
