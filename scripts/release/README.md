# Fork release path (herdr-max)

These are the scripts that land PRs and publish herdr-max on m4m. Logs and state stay in `~/.local/state/herdr-land/`; the scripts live here.
Each run of `release.sh` or `land.sh` copies this folder to a private `~/.local/state/herdr-land/run.XXXXXX/` and runs from there,
because a land changes this checkout while bash is still reading the script.

| script | does |
|---|---|
| `release.sh [--full] <version\|-> <pr>...` | Fast by default (house rule small-change-to-prod-in-10-minutes, fork issue 487): land locally, `cargo fmt --check` plus targeted nextest, bump, push, `just release-local`, install bells to mac-m4 and mac-m5, then `post-deploy.sh` in the background. `--full` runs the old gated path through `land.sh`. |
| `land.sh <pr>... [--beta]` | The gated land: GitHub PR checks or the Woodpecker homelab gate (fork issue 477), then the full `just check`, then push. |
| `targeted-filter.sh <base> [<head>]` | The nextest filter for the tests that cover the changed files. |
| `post-deploy.sh <version> <base> <release-commit>` | Runs the full `just check` after the deploy. When it is red, it rolls forward: it reverts, publishes a new patch version, and bells both Macs. |
| `delivery.sh` | Delivery events for ac's dashboard (ac/monitoring tools/delivery-events). `delivery.sh live <version> <m4m\|ac-mbm5>` records a Mac going live. |
| `trim.sh`, `trim-target.sh` | Trim the cargo build caches. |

On m4m the targeted gate runs at nice 15 with 4 workers and takes no slot. The publish build takes the release lane (`lockf -k /tmp/m4m-release.lock`). The full suites run through `m4m-heavy --repo herdr --` (macos-setup #137, CONTEXT MACHINES/m4m.md).
