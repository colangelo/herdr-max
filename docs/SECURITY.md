# Security in herdr-max

Read this before you build or review a change to this fork, in the session or in CI. It is the fork's slice of the
owner's threat model, kept short on purpose: one-line rules, no copy. The source is the owner's private security repo
at commit `a93783e` (threat-model pages `herdr` and `fleet`, and the residuals list). If this page and the source
disagree, the source wins: tell `security`. Every relaxing line below cites its rule or residual id; a line without a
source does not belong here. This file may be mirrored publicly, so it names no hosts, paths or open findings.

**The setting.** A personal lab: one macOS user, a few machines, many AI agent sessions running in herdr panes.
Plan for commodity attackers, poisoned dependencies, leaked credentials, and outside text steering an agent. Do not
plan for a nation-state, insider fraud or physical access.

**The central fact.** Every session runs as the same user, and herdr serves one socket per user. Any session can read
and type into any pane. **A pane is not a security boundary between that user's sessions, and herdr does not try to
make it one.** Instance checks and typing guards are there against accidents (typing into the wrong program), not
against an attacker.

## What we protect

- **The socket.** Only the owning user connects: mode 0600, uid checks on both ends of the pane-job socket. Another
  local user never gets a pane.
- **Every session's input line.** Text typed into a pane runs with that session's permissions. A tool that types
  checks the program first (`--if-instance`, check and act under one lock), sends no control bytes, and never types
  text taken from another pane's output.
- **Pane content.** Screens and scrollback can hold tokens a tool printed. Pane content never leaves the machine: not
  in logs, crash reports, telemetry or issues.
- **Machine links.** Only machines the user enrolled, through the lease-gated link. Output from a far pane is
  untrusted terminal input (escape sequences, clipboard writes, Kitty graphics).
- **The supply chain and release.** Crates, upstream merges, CI actions, app signing.

## From whom

- **Hostile terminal output**: what a program or a far machine prints into a pane.
- **The supply chain**: a poisoned crate, a hostile upstream change, an unpinned CI action.
- **Our own tools' mistakes**: the wrong pane, a reused pid, a half-typed shell line.

## What we accept on purpose

- Sessions of the same user can read and drive each other (R5, R20).
- Sandboxed agent sessions run `herdr-max` outside their sandbox by design, so that sandbox is no boundary for herdr.
- Holds, exclusions and journals under the user's state folder are writable by any session; they can only skip or
  refuse an action.
- The core process holds macOS App Management, and the sessions it runs inherit it (R36).

## What you need not worry about

These are the over-cautious moves that cost work and protect nothing here:

- Authenticating sessions to each other, per-pane access lists, encrypting the local socket, isolating panes from one
  another (R5, R20).
- Privacy of pane content between the user's own sessions (R14).
- Guards against the fork's own trusted code, behind the edge only. The socket, a machine link and pane output are
  the edge: input across them is untrusted, and their checks stay (security-in-proportion, item 1).
- Compliance frameworks and other bank-scale controls (security-in-proportion, item 1).
- A chain that needs only the user's own agents: a note, never P0 or P1 (security-in-proportion, item 2).
- Holding a change for a security read. Ship; security reads after, and fixes go forward the same day
  (ship-first-review-bounded).
- A version bump of a dependency that is already locked is not a new dependency (`Cargo.lock` review covers it).

## What is worth flagging in a review

Tell `security`; only a P0 holds a ship.

- The socket's permissions loosened, a listener on a network port, or a machine link without enrollment.
- Typing without an instance check, control bytes reaching a PTY, or text from one pane typed into another.
- Pane content or a secret leaving the machine.
- Far-pane output acted on or rendered without sanitising.
- A new dependency, an unpinned action, or a change to release signing.
- A host name, private path or open finding written into a file that reaches the public mirror.
