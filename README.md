<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/herdr-max-header-dark.svg">
    <img src="assets/herdr-max-header-light.svg" width="480" alt="Herdr Max">
  </picture>
</p>

<p align="center">The colourful, searchable Herdr, for people who run many coding agents at once.</p>

<p align="center">
  <a href="https://github.com/colangelo/herdr-max/releases/latest"><img src="https://img.shields.io/github/v/release/colangelo/herdr-max?label=release&labelColor=4a2a16&color=8a5632" alt="Latest release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-Apache--2.0-8a5632?labelColor=4a2a16" alt="License: Apache 2.0"></a>
  <a href="#install"><img src="https://img.shields.io/badge/macOS-Apple%20silicon%20%26%20Intel-8a5632?labelColor=4a2a16" alt="macOS, Apple silicon and Intel"></a>
</p>

<img src="assets/readme/hero.png" width="100%" alt="Herdr Max with nine coloured spaces and their agents on the left, and an agent that waits for an answer next to a test run and a dev server">

[Herdr](https://github.com/herdrdev/herdr) is a terminal app that keeps your coding agents running and shows which one needs you. Herdr Max is a fork of it with more of everything: more colour, more ways to find things, and more help when twenty agents work at the same time.

## Why Herdr Max

- **You know where you are.** Every space can have its own icon and colour, in the sidebar, in the tabs and in the notifications.
- **You see who waits for you.** Blocked agents go to the top, and each list counts its rows by state.
- **You find it by typing.** One search over all spaces and agents. `@blocked` shows only the ones that wait.
- **Agents come back as they were.** After a restart, an agent gets its session back with the same model and launch settings.
- **You lose nothing.** It is Herdr 0.9.5 underneath, and upstream changes are merged regularly.

## Compared with Herdr and herdr-core

| | Herdr Max | [Herdr](https://github.com/herdrdev/herdr) | [herdr-core](https://github.com/herdrdev/herdr-core) |
| --- | --- | --- | --- |
| What it is | terminal app | terminal app | engine, no window |
| Icon and colour per space | yes | no | – |
| Search in the sidebar, by name or state | yes | no | – |
| Pins for spaces and agents | yes | no | – |
| Notification list, grouped by space | yes | no | – |
| Todos on a pane | yes | no | – |
| Panes that run on herdr-core | optional | no | – |
| Ready-made builds | macOS | macOS, Linux, Windows | macOS, Linux, Windows |

Checked against Herdr's source of 5 December 2026. There is also [herdr-app](https://github.com/herdrdev/herdr-app), the desktop app by the Herdr team: choose that one if you want a window instead of a terminal. The [long list](docs/what-is-different.md) has everything Herdr Max adds.

## Install

```bash
brew install colangelo/tap/herdr-max
```

First run:

1. Go to your project and type `herdr-max`.
2. Start an agent, for example `claude` or `codex`. It shows up in the sidebar.
3. `ctrl+b` then `q` leaves, and everything keeps running. `herdr-max` brings you back.

Around 300 versions have come out since July 2026; every one has a [tag](https://github.com/colangelo/herdr-max/tags) with its day. The source is public from 0.17.10 on.

Or take a file from the [latest release](https://github.com/colangelo/herdr-max/releases/latest). On Linux, [build it from source](#build-from-source). Herdr's own install script installs the normal Herdr, not this one.

## An icon and a colour for every space

Pick from over 270 icons, letters and numbers, or use an emoji. Save the choice into the repository, and everyone who opens it gets the same name, icon and colour.

<img src="assets/readme/icons.png" width="100%" alt="The icon and colour picker open over a space called webshop, with two rows of colours and a grid of icons">

## Search that knows what agents are doing

`prefix+ctrl+k` puts the cursor in the search field. Type part of a name, or a state: `@blocked`, `@working`, `@done`, `@idle`, `@background`. Both lists shrink to what matches.

<img src="assets/readme/search.png" width="100%" alt="The sidebar search with @working typed in, showing only the spaces and agents that are working">

## Notifications you can act on

`prefix+ctrl+n` opens the list. What needs you comes first, then what finished, one row per space. Press Enter to go there.

Your scripts and agents can leave a note too. It gets a colour, stays in the top bar until you read it, and one click takes you to its pane:

```bash
herdr-max notification show "deploy failed" --body "the health check timed out" --level error --keep --pane "$HERDR_PANE_ID"
```

After an update, Herdr Max leaves a note of its own that says what changed.

<img src="assets/readme/notes.png" width="100%" alt="The notification list: the space api needs you, billing and mobile are finished">

## Your machine at a glance

Load, CPU, memory, clock and host name sit at the end of the top bar. Give one space the number 0, for example your monitors, then hold the bar to look at it and let go to come back.

<img src="assets/readme/status.png" width="100%" alt="The right end of the top bar: one agent waits, four tasks, load, CPU, memory, time and the host name studio">

## Colours

Herdr's 18 built-in themes work here too, and can follow the light and dark mode of your terminal.

<table>
  <tr>
    <td><img src="assets/readme/theme-tokyo-night.png" width="100%" alt="Herdr Max in the tokyo-night theme"><br>tokyo-night</td>
    <td><img src="assets/readme/theme-gruvbox.png" width="100%" alt="Herdr Max in the gruvbox theme"><br>gruvbox</td>
  </tr>
  <tr>
    <td><img src="assets/readme/theme-catppuccin-latte.png" width="100%" alt="Herdr Max in the light catppuccin-latte theme"><br>catppuccin-latte</td>
    <td><img src="assets/readme/theme-rose-pine-dawn.png" width="100%" alt="Herdr Max in the light rose-pine-dawn theme"><br>rose-pine-dawn</td>
  </tr>
</table>

## Configuration and keys

Out of the box Herdr Max looks close to normal Herdr. For the look of these pictures, copy [docs/look.toml](docs/look.toml) into `~/.config/herdr/config.toml` and run `herdr-max server reload-config`. The icons need a [Nerd Font](https://www.nerdfonts.com).

`prefix` is `ctrl+b`, and `prefix+?` shows every key. More in the [configuration guide](docs/next/website/src/content/docs/configuration.mdx) and the [keyboard guide](docs/next/website/src/content/docs/keyboard.mdx).

## Build from source

You need [Rust](https://rustup.rs), [Zig 0.16](https://ziglang.org/download/) and [just](https://just.systems).

```bash
git clone https://github.com/colangelo/herdr-max
cd herdr-max
cargo build --release
just test
```

AI agents read [AGENTS.md](AGENTS.md) first, and [CONTRIBUTING.md](CONTRIBUTING.md) before they open an issue or a pull request.

## Herdr, thanks and license

I love Herdr. I live in Herdr the whole day. I'm deeply thankful to Can Celik ([@ogulcancelik](https://github.com/ogulcancelik)), who started Herdr, to the whole team, and to everyone who has contributed to it — but I need my own version. In the deep OSS spirit, I hope Herdr Max gets forked in turn, as I've been so lucky to be able to do with theirs.

— Alfredo Colangelo

If Herdr Max is useful to you, the project to support is Herdr: [sponsor it](https://github.com/sponsors/ogulcancelik). Its past sponsors are in [SPONSORS.md](SPONSORS.md). Herdr and the changes made here are under the [Apache License 2.0](LICENSE).
