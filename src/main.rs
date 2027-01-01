use crate::build_info::named_eprintln;
use std::io;

pub(crate) const HERDR_ENV_VAR: &str = "HERDR_ENV";
pub(crate) const HERDR_ENV_VALUE: &str = "1";
const NESTED_HERDR_MESSAGES: [&str; 6] = [
    "inception detected. we need to go deeper... said no one ever.",
    "recursion is a pathway to many abilities some consider to be... unnatural.",
    "you were so preoccupied with whether you could, you didn't stop to think if you should. — dr. malcolm",
    "recursive herdring is disabled. somewhere, a call stack breathes a sigh of relief.",
    "recursive descent denied. there is, in fact, such a thing as too much herdr.",
    "recursion detected. base case not found. aborting.",
];

mod agent_priority;
mod agent_resume;
mod agent_view_eval;
mod api;
mod app;
mod build_info;
mod checksum;
mod cli;
mod client;
mod codex_app_server;
mod config;
mod copy_mode;
#[cfg(unix)]
mod core_machine;
mod detect;
mod events;
use ghostty_vt as ghostty;
mod handoff_runtime;
mod host_stats;
mod input;
mod integration;
mod ipc;
mod kitty_graphics;
mod layout;
mod logging;
mod metadata_tokens;
mod noninteractive_process;
mod pane;
use ghostty_vt::pane_graphics_files;
mod persist;
mod platform;
mod plugin_command;
mod plugin_installations;
mod plugin_paths;
mod popup_size;
mod product_announcements;
mod protocol;
mod pty;
mod raw_input;
mod release_notes;
mod remote;
mod render_prof;
mod render_signal;
mod selection;
mod server;
mod session;
mod sound;
mod tasks;
mod terminal;
mod terminal_effects;
mod terminal_modes;
mod terminal_notify;
mod terminal_theme;
#[cfg(test)]
mod test_git;
mod thread_spawn;
mod ui;
mod ulid;
mod update;
mod update_notes;
#[cfg(unix)]
mod view;
mod workspace;
mod worktree;

const DEFAULT_CONFIG: &str = r##"# herdr configuration
# Place this file at ~/.config/herdr/config.toml

# Show first-run notification setup on startup.
# Missing also shows onboarding; set false after you've chosen.
# onboarding = true

[theme]
# Built-in themes: catppuccin, terminal, tokyo-night, dracula, nord,
#                  gruvbox, one-dark, solarized, kanagawa, rose-pine,
#                  vesper
# name = "catppuccin"

# Follow host terminal light/dark appearance and switch Herdr UI themes.
# Existing manual behavior is unchanged unless this is true.
# auto_switch = false
# dark_name = "catppuccin"
# light_name = "catppuccin-latte"

# Override individual color tokens on top of the base theme.
# Accepts: hex (#rrggbb), named colors, rgb(r,g,b), or panel_bg = "reset"
# [theme.custom]
# sidebar_bg = "#181825"
# active_row_bg = "#1e1e2e"
# selection_bg = "#313244"
# panel_bg = "reset"
# accent = "#f5c2e7"
# red = "#ff6188"
# green = "#a6e3a1"

# Layer appearance-specific overrides on top when auto_switch is enabled.
# [theme.custom.light]
# panel_bg = "#eff1f5"
# text = "#4c4f69"
#
# [theme.custom.dark]
# panel_bg = "#1e1e2e"
# text = "#cdd6f4"

[terminal]
# Executable used for new interactive panes.
# Empty means $SHELL, then /bin/sh.
# default_shell = ""

# Startup mode for new interactive pane shells: "auto", "login", or "non_login".
# "auto" uses login shells on macOS and keeps the current behavior elsewhere.
# shell_mode = "auto"

# CWD policy for new panes, tabs, and workspaces when no explicit --cwd is provided.
# Use "follow" to inherit the source pane/workspace, "home" for $HOME,
# "current" for Herdr's process directory, or a fixed path such as "~/Projects".
# new_cwd = "follow"

# Render pane images in Kitty graphics-compatible outer terminals.
# kitty_graphics = true

[update]
# Update channel used by background version checks and `herdr update`.
# Stable builds default to "stable". Windows preview builds default to "preview"
# so existing preview installs stay there until explicitly switched.
# channel = "stable"

# Check herdr.dev for new Herdr versions in the background.
# version_check = true

# Check herdr.dev for remote agent-detection manifest updates in the background.
# manifest_check = true

[keys]
# Prefix key to enter prefix mode (default: "ctrl+b")
# Examples: "ctrl+b", "f12", "esc", "-"
# Action bindings use explicit syntax: "prefix+n" requires the prefix;
# "ctrl+alt+n" is a direct terminal-mode shortcut.
# Accepted key syntax: plain keys, ctrl/shift/alt/cmd/super modifiers, and special keys like enter/tab/esc/left/right/up/down.
# Named punctuation such as minus, comma, ampersand, plus, and backtick is also accepted.
# Most reliable direct bindings are ctrl+letter, function keys, and explicit modified chords.
# alt+..., cmd/super, and punctuation-with-modifiers may depend on your terminal/tmux setup.
# prefix = "ctrl+b"
# A list gives more than one prefix, for example one for each hand: any listed
# key enters prefix mode and every "prefix+X" binding works after any of them.
# The first is the primary one shown in help. "ctrl+;" only arrives through the
# kitty keyboard protocol (Ghostty, kitty, WezTerm, recent iTerm2); avoid
# "ctrl+/", which a legacy terminal sends as ctrl+_ (the shell's undo).
# prefix = ["ctrl+b", "ctrl+;"]

# Prefix-mode actions
# help = "prefix+?"
# settings = "prefix+s"
# detach = "prefix+q"
# reload_config = "prefix+shift+r"
# open_notification_target = "prefix+o"
# open_notification_center = "prefix+ctrl+n"
# open_pane_todos = "prefix+ctrl+t"
# add_pane_todo = ""      # optional, unset by default; compose a new todo for the focused pane
# open_todo_board = ""    # optional, unset by default; every pane's todos in one board
# open_work_panel = ""    # optional, unset by default; forge issues, decisions, work in flight and agents' tasks
# command_palette = "prefix+:"  # one bar for every command and its shortcut; also sends a message to a session
# sidebar_search = "prefix+ctrl+k"  # search field on top of the sidebar; filters the spaces and the agents
# info_mode = "alt+i"  # the same view without the prefix; r in it enters resize mode
# display_panes = "prefix+i"  # every pane's number, address, name and size, like tmux's prefix+q
# workspace_picker = "prefix+w"
# goto = "prefix+g"
# new_workspace = "prefix+shift+n"
# new_worktree = "prefix+shift+g"
# open_worktree = ""    # optional, unset by default
# remove_worktree = ""  # optional, unset by default; opens confirmation
# rename_workspace = "prefix+shift+w"
# toggle_pin_agent = ""      # optional, unset by default; pin or unpin the focused pane's agent to the top of the agent panel
# mark_all_read = "prefix+shift+m"  # mark every done agent on this machine as read
# toggle_sync_panes = "prefix+shift+s"  # type into every pane of the current tab at once
# redraw_panes = "prefix+ctrl+l"         # every pane repaints at herdr's size, e.g. after a small client left them small
# toggle_pane_sync = "ctrl+space"        # while syncing: focused pane out of the group or back in; else sent to the pane
# toggle_pin_workspace = ""  # optional, unset by default; pin or unpin the selected space to the top of the list
# workspace_appearance = ""  # optional, unset by default; pick the selected space's sidebar icon and colour
# close_workspace = "prefix+shift+d"
# previous_workspace = "" # optional, unset by default
# next_workspace = ""     # optional, unset by default
# previous_agent = ""     # optional, unset by default
# next_agent = ""         # optional, unset by default
# toggle_idle_agents = "" # optional, unset by default; open or close the line of idle agents (ui.agent_panel_fold_idle)
# focus_agent = ""        # optional indexed binding, e.g. "prefix+alt+1..9";
#                          # add an "a..z" range for entries 10-35, e.g.
#                          # ["prefix+alt+1..9", "prefix+alt+a..z"]
# superspace_picker = ""  # optional, e.g. "prefix+ctrl+o"; pick a superspace by name, twice goes back (ui.superspaces)
# previous_superspace = "" # optional, unset by default
# next_superspace = ""    # optional, unset by default
# switch_superspace = ""  # optional indexed binding, e.g. "alt+1..9"; programs in a pane may use these keys
# switch_superspace_all = "" # optional, e.g. "alt+0"; shows everything again
# add_machine = ""        # optional, unset by default; add another computer to this window over SSH
# add_superspace = ""     # optional, unset by default; make a group of folders, a superspace (ui.superspaces)
# remote_image_paste = "ctrl+v" # only for a pane on another machine; empty disables raw-key image paste
# new_tab = "prefix+c"
# rename_tab = "prefix+shift+t"
# previous_tab = "prefix+p"
# next_tab = "prefix+n"
# move_tab_previous = ""   # optional, e.g. "alt+shift+left" moves the tab toward the front
# move_tab_next = ""       # optional, e.g. "alt+shift+right" moves the tab toward the back
# switch_tab = "prefix+1..9"
# switch_workspace = ""   # optional indexed binding, e.g. "prefix+shift+1..9";
#                          # letters reach spaces 10, 11, ... in list order, e.g.
#                          # ["prefix+1..9", "prefix+a", "prefix+d", "prefix+f"]
# switch_workspace_zero = "prefix+0"  # the pinned space that ui.sidebar.spaces.zero names
# peek_workspace_zero = "alt+o"  # shows that space while held, then goes back; tapped, for ui.display_panes_ms
# close_tab = "prefix+shift+x"
# rename_pane = "prefix+shift+p"
# break_pane = "prefix+!"
# move_pane_to_tab = "prefix+m"
# move_pane_next_tab = "prefix+>"
# move_pane_prev_tab = "prefix+<"
# edit_scrollback = "prefix+e"
# clear_pane = ""                  # unbound; e.g. "super+k"
# clear_scrollback = ""   # optional, unset by default; purge saved scrollback (tmux clear-history)
# copy_mode = "prefix+["                    # enter keyboard copy mode for the focused pane
# copy_mode_page_up = "prefix+pageup"       # enter copy mode + page up in one gesture (tmux copy-mode -u)
# copy_mode_half_page_up = "prefix+ctrl+u"  # enter copy mode + half page up
# copy_mode_line_up = ""                    # unbound; enter copy mode + one line up; with a non-ctrl+b prefix
#                                           # "prefix+ctrl+b" is also free (the default prefix shadows it via send-prefix)
#                                           # On a fullscreen (alt-screen) app like vim, the scroll gestures
#                                           # scroll the app itself instead: ctrl+u/d page, ctrl+k/j line,
#                                           # g/G top/bottom, esc exits
# copy_mode_page_down = "prefix+pagedown"     # the mirrors: scroll back down a page,
# copy_mode_half_page_down = "prefix+ctrl+d"  # half page, or one line. On a fullscreen app they
# copy_mode_line_down = "prefix+ctrl+j"       # re-enter the scroll mode going down; on an ordinary
#                                             # pane they do nothing unless copy mode is already open
# scroll_to_last_answer = "prefix+shift+u"    # an agent pane (Claude Code): scroll so its last answer
#                                             # starts at the top, then stay in the scroll mode
# scroll_to_bottom = "prefix+ctrl+e"          # the focused pane, or an agent that scrolls its own view, goes
#                                             # to its bottom; also leaves the scroll mode and copy mode
# focus_pane_left = "prefix+h"
# focus_pane_down = "prefix+j"
# focus_pane_up = "prefix+k"
# focus_pane_right = "prefix+l"
# swap_pane_left = "prefix+shift+h"    # swap the focused pane with the pane to the left
# swap_pane_down = "prefix+shift+j"
# swap_pane_up = "prefix+shift+k"
# swap_pane_right = "prefix+shift+l"
# cycle_pane_next = "prefix+tab"
# cycle_pane_previous = "prefix+shift+tab"
# last_pane = ""          # optional, unset by default; bind e.g. "prefix+tab" for global back-and-forth
# split_vertical = "prefix+v"
# split_horizontal = "prefix+minus"
# close_pane = "prefix+x"
# respawn_pane = "prefix+ctrl+x"   # restart the focused pane's process in place
# zoom = "prefix+z"       # legacy alias: fullscreen
# resize_mode = "prefix+r"
# resize_pane_left = ""   # optional, e.g. "ctrl+shift+alt+left" resizes without entering resize mode
# resize_pane_down = ""   # optional, e.g. "ctrl+shift+alt+down"
# resize_pane_up = ""     # optional, e.g. "ctrl+shift+alt+up"
# resize_pane_right = ""  # optional, e.g. "ctrl+shift+alt+right"
# balance_panes = "prefix+="              # balance all panes in the current tab to equal sizes
# next_layout = "prefix+space"            # cycle the tab through layout presets (even-h -> even-v -> tiled -> main-vertical)
# toggle_sidebar = "prefix+b"

# Navigate-mode movement. These local shortcuts win while navigate mode is open.
# They are independent from focus_pane_*. Do not include prefix+, esc, enter, tab, or 1..9 here.
# navigate_workspace_up = "up"
# navigate_workspace_down = "down"
# navigate_pane_left = "h"      # left arrow always focuses the pane to the left
# navigate_pane_down = "j"
# navigate_pane_up = "k"
# navigate_pane_right = "l"     # right arrow always focuses the pane to the right

# Custom commands use the same binding syntax.
# type = "shell" runs detached in the background.
# type = "pane" opens a temporary pane and closes it when the command exits.
# type = "popup" opens a session-modal terminal without changing the tab layout.
# Popup width and height accept terminal cells or percentages such as "80%".
# The direct key of a popup command also closes its popup, or hides it while a program runs in it.
# spare = true keeps one shell started ahead for the next opening of a popup command that runs a
# shell. It needs this last line in ~/.zshrc:
#   [[ -z ${HERDR_SPARE_HOOK-} ]] || eval "$HERDR_SPARE_HOOK"
# On Windows, command strings run through cmd.exe /d /c.
# [[keys.command]]
# key = "prefix+alt+g"
# type = "popup"
# command = "lazygit"
# width = "80%"
# height = "80%"

# Legacy indexed shortcut config is still parsed for compatibility.
# Prefer switch_tab, switch_workspace, and focus_agent for new configs.
# [keys.indexed]
# tabs = ""       # e.g. "ctrl" makes ctrl+1..9 switch tabs directly
# workspaces = "" # e.g. "ctrl+shift" makes ctrl+shift+1..9 switch workspaces directly
# agents = ""     # e.g. "alt" makes alt+1..9 focus agent rows directly

# Size of the virtual terminal used when no client is attached.
# Attached clients always use their own terminal size.
[server]
# Windows only: allow ordinary same-account clients to control an elevated server.
# Requires a server restart.
# allow_unelevated_clients = false
# headless_cols = 120
# headless_rows = 40
# Keep the last attached client's size (80x24 or larger) for panes while no
# client is attached, across restarts too. The headless size above is then
# only the first-start fallback. false: always use the headless size.
# remember_client_size = true

# [worktrees]
# directory = "~/.herdr/worktrees"

[ui]
# Sidebar width (auto-scaled based on workspace names, this sets the default)
# sidebar_width = 26

# Minimum sidebar width when expanded (columns)
# sidebar_min_width = 18

# Maximum sidebar width when expanded (columns)
# sidebar_max_width = 36

# Start with the sidebar collapsed. Changes take effect on the next launch.
# sidebar_start_collapsed = false

# Collapsed sidebar presentation: "compact" keeps the narrow status rail, "hidden" uses zero width.
# sidebar_collapsed_mode = "compact"

# Terminal width at or below which Herdr uses the mobile single-column layout.
# Increase this for foldables, tablets, or wide phone terminals.
# mobile_width_threshold = 64

# Capture mouse input for Herdr's mouse UI.
# Set false to let the terminal handle normal clicks, such as Cmd-clicking URLs.
# Pane apps like lazygit and btop can still receive mouse when they request it.
# mouse_capture = true

# Automatically copy text selected with the mouse.
# Set false to retain drag or double-click word selection until Ctrl+C,
# or Cmd+C when the host forwards it, copies and clears it.
# copy_on_select = true

# Host cursor policy: "auto", "native", or "drawn".
# "auto" draws Herdr's own cursor on native Windows builds and WSL to avoid ConPTY cursor flicker, and uses the native terminal cursor elsewhere.
# "native" always uses the outer terminal cursor. "drawn" always draws Herdr's cursor as terminal cell content.
# host_cursor = "auto"

# Optional modifier that forwards right-click hold/drag gestures to pane apps instead of opening Herdr's pane menu.
# Empty/off disables this. Shift is intentionally unsupported because terminals commonly reserve Shift+mouse.
# right_click_passthrough_modifier = ""

# Force a full redraw when the outer terminal regains focus.
# Set false to reduce visible flashing when switching back to Herdr.
# Trade-off: rare host terminal surface corruption may persist until the next full redraw.
# redraw_on_focus_gained = true

# Pane scrollback lines to scroll per mouse wheel notch, at most a quarter of
# the pane's height so a small pane does not skip lines.
# mouse_scroll_lines = 3

# Ease wheel scrolling of pane scrollback: each notch's rows arrive over a few
# frames, fast at first and one row at a time at the end, instead of all at once.
# Apps that take the wheel themselves (mouse reporting, alternate screen) are unchanged.
# smooth_scroll = false

# Ask for confirmation before closing a workspace
# confirm_close = true

# Ask for a tab name before creating a new tab.
# Set false to create tabs immediately with generated names.
# prompt_new_tab_name = true

# Ask for a workspace name before interactive creation.
# prompt_new_workspace_name = false

# Draw borders around split panes.
# "auto" draws them only for split panes, "always" also frames a lone pane
# (only while pane_outer_borders is enabled), "off" disables them.
# Legacy booleans still parse: true = "auto", false = "off".
# pane_borders = "auto"

# Draw borders along the outside edge of the pane area.
# Disable for tmux-style internal splitters without an outside frame.
# pane_outer_borders = true

# Draw interactive scrollbars beside terminal panes.
# Set false to reclaim the scrollbar column and keep it out of terminal-native selections.
# pane_scrollbars = true

# Keep split panes visually separated instead of sharing divider borders.
# pane_gaps = true

# Show detected/reported agent labels in split pane borders when no manual pane name is set.
# show_agent_labels_on_pane_borders = false

# Hide the tab row when a workspace has exactly one tab.
# New tabs can still be created with the configured keybinding.
# hide_tab_bar_when_single_tab = false

# Desktop tab row placement: "top" or "bottom".
# tab_bar_position = "top"

# Ordered status entries at the right edge of the desktop tab bar.
# Supported types: zoom, hostname, datetime, text, command, load, uptime, cpu, and memory.
# Hostname, datetime, command, load, uptime, cpu, and memory entries resolve on the Herdr server.
# Any entry takes optional icon, fg, bg, and value_fg keys; a bg makes it a coloured pill.
# A hostname entry also takes hosts = { "name.local" = { alias, fg, bg, value_fg, icon } }.
# tab_bar_right = []
# tab_bar_right_separator = " "
# "pill" (default) or "chip": the colour holds only the icon, the value sits on a neutral area.
# tab_bar_right_look = "pill"
# tab_bar_right_value_bg = "#31353f"
# tab_bar_right_value_fg = "#abb2bf"

# Title Herdr writes to the terminal it runs in, which is what window managers
# show in title, tab, and group bars. Tokens are {hostname}, {workspace}, {tab},
# {pane}, and {terminal_title}; {{ and }} are literal braces.
# The title renders on the Herdr server, so {hostname} names the host the panes
# run on even when attaching from a remote client.
# Set to "" to leave the outer terminal title alone.
# window_title = "{hostname}: {workspace}"

# Agent panel ordering: "spaces" (grouped by space) or "priority" (attention queue).
# "workspaces" is accepted as an alias for "spaces".
# agent_panel_sort = "spaces"

# Slot order of the agent panel under agent_panel_sort = "priority": a comma list of
# blocked, working, background, done, idle. An agent takes the slot of the first token
# it matches. "background" is an agent with work it left running (shells, monitors,
# agents, MCP tasks), also while only that work keeps it working; an agent working in a
# turn of its own stays "working". Tokens left out follow in the built-in order
# (blocked, done, working, idle), except "background", which then matches nothing;
# unknown and repeated tokens are skipped with a warning. Unset keeps the built-in
# order. Reloads live.
# agent_panel_order = "blocked, working, background, done, idle"

# Fold the idle agents you have seen into one last line of the agent panel, "▸ idle [31]".
# A click on the line, or keys.toggle_idle_agents, opens and closes it. The focused agent
# and pinned agents stay out of the fold, and a sidebar search looks inside it.
# agent_panel_fold_idle = false

# Agent status indicators: "dots" preserves the compact color marks; "symbols" uses
# distinct static glyphs for blocked, working, done, idle, and unknown states.
# status_indicators = "dots"

# Accent color for highlights, borders, and navigation UI.
# Accepts: hex (#89b4fa), named colors (cyan, blue, magenta), or rgb(r,g,b)
# accent = "cyan"

# Expanded agent rows. Built-ins are state_icon, space_icon, state_text, machine, workspace,
# tab, pane, agent, terminal_title, and terminal_title_stripped. space_icon draws the
# icon and colour of the agent's space (`herdr workspace appearance`).
# Working icon in agent and space rows: "on" steps a spinner in both and runs a
# light over a busy space's name, on a slow shared tick while any agent is working (the tick is armed only
# then; a space whose agents only wait for background work stands still); "off" keeps the static
# working glyph. status_spinner_ms is the frame interval, clamped to 50..=2000.
# status_spinner = "on"
# status_spinner_ms = 200

# How long the prefix+i labels and the resize labels (window or pane) stay up,
# in milliseconds, clamped to 500..=60000.
# display_panes_ms = 3000

# After prefix+h/j/k/l (focus) or prefix+shift+h/j/k/l (swap), the same keys
# keep moving without the prefix for this many milliseconds, like tmux
# repeat-time. Each repeat restarts the window; any other key ends it and goes
# to the pane. 0 is off; clamped to 0..=10000. Try 400.
# repeat_time_ms = 0

# Esc in a pane whose agent is working while you are scrolled up would stop the
# agent by accident. "jump" holds that Esc, says so in the pane and goes to the
# bottom; "note" holds it and leaves the view; "off" sends it. Esc again after
# one second stops the agent. "jump" goes to the bottom for an idle agent too.
# scrolled_esc = "jump"

# Custom values reported through pane metadata use a $name token.
# A token occurrence may be styled with { token = "workspace", fg = "#89b4fa", bold = true, dim = false, italic = true }.
# fg = "space" takes the colour of the row's space, and changes nothing while it has none.
# keep = true gives a token its full width before the row's other tokens shrink or drop;
# truncate = "start" cuts a long token from its beginning ("…text") instead of its end.
# Omitted style fields preserve the contextual default.
# [ui.sidebar.agents]
# Blank rows between agent entries. Set to 1 to restore the previous spacing.
# row_gap = 0
# rows = [["state_icon", "machine", "workspace", "tab"], ["agent"]]
# Optional canonical agent IDs replace the default rows for matching agents.
# [ui.sidebar.agents.rows_by_agent]
# claude = [["state_icon", "machine", "workspace", "tab"], ["terminal_title_stripped"], ["agent"]]

# Expanded space rows. Built-ins are state_icon, space_icon, state_text, machine, workspace,
# branch, and git_status. space_icon draws the space's icon and colour in a 2-cell slot;
# it takes no room until some space has one. An older herdr refuses a row naming it.
# Custom values reported through workspace metadata use a $name token, for example $jj_status.
# Inline token styles accept strict #RGB/#RRGGBB foregrounds or fg = "space" (the space's colour) plus bold, dim and italic booleans, keep, and truncate = "start" or "end".
# [ui.sidebar.spaces]
# Blank rows between space entries. Set to 1 to restore the previous spacing.
# row_gap = 0
# rows = [["state_icon", "machine", "space_icon", "workspace"], ["branch", "git_status"]]
# The name of one space. While it is pinned it goes first, with number 0 (keys.switch_workspace_zero),
# and the others count from 1 without it.
# zero = "monitor"

# Workspace list ordering: "manual" (your drag order) or "priority"
# (attention-needing workspaces bubble to the top, like agent_panel_sort).
# workspace_sort = "manual"

# Slot order for workspace_sort = "priority", same tokens as agent_panel_order. A space
# takes the slot of its best agent, so one held only by background work ranks as
# "background". Unset keeps the built-in order. Reloads live.
# workspace_order = "blocked, working, background, done, idle"

# With more than one machine connected: "per-host" draws one group of spaces
# per machine (each sorted by that machine's own rules); "merged" draws one list
# across machines, sorted by this client's workspace_sort, with the machine
# shown by the "machine" row token. Reloads live.
# spaces_grouping = "per-host"

# How the rows of a machine that is away show. "off" dims them as soon as the connection
# is lost. "away" keeps them as they are for ten seconds, then dims them in their place
# with the time the machine is away, "away 3m"; under a priority sort they go below the
# other rows after one minute. "all" does the same and also keeps agents that stopped, if
# they had a name or a pin and ran for ten minutes, in one last line of the agents list,
# "▸ stopped [2]". Reloads live.
# ghosts = "off"

# Show the superspaces above the spaces: named filters over the spaces and agents of
# every machine. "all" is always first. Then come the [[superspaces]] tables at the end of
# this file, the groups that you make in the window, and each machine when there are
# several. The chosen one decides what both lists, their numbers and their keys have; it
# starts, stops and moves nothing. Reloads live.
# superspaces = false
# Give each machine a line of its own next to the tables and the groups.
# superspace_machines = true

# How priority-sorted lists (spaces, agents panel) apply reorders: "bubble"
# holds a row in place for sort_motion_settle_ms, then moves it one position
# per sort_motion_step_ms so the list never teleports under the cursor;
# "instant" re-sorts immediately.
# sort_motion = "bubble"
# sort_motion_settle_ms = 2000
# sort_motion_step_ms = 150

# Step cadence across a reshuffle: "linear" spaces every step evenly;
# "bubble" eases in and out — slow to break away, quickest mid-flight,
# slowing into the final slot. The curve stretches over the reshuffle, so it
# only reads as acceleration when rows travel several positions.
# sort_motion_easing = "linear"

# Sidebar entry composition: "default" keeps the current layout; "editorial"
# right-aligns jump numbers on the name row, renders thin uppercase section
# headers, and dims inactive meta lines.
# sidebar_style = "default"

# Leader glyph(s) shown before the editorial jump numbers, hinting the jump
# chord: workspaces jump with prefix+N, agents with prefix+alt+N. Rendered in
# the matching *_number_color. Only applies when sidebar_style = "editorial".
# workspace_number_prefix = "₽"
# agent_number_prefix = "₽⌥"

# Per-state color overrides for sidebar state glyphs and state text.
# Same syntax as accent; unset values follow the theme.
# [ui.state_colors]
# working = "#f9e2af"
# idle = "#a6e3a1"
# done = "#94e2d5"
# blocked = "#f38ba8"
# unknown = "#6c7086"
# Agents parked at their prompt behind work they launched; unset follows working.
# background = "#94e2d5"

# Per-state glyph overrides for sidebar state icons, layered on top of
# status_indicators. Each value must be exactly one terminal cell wide.
# "done" is a finished agent you have not looked at yet; "idle" is one you have.
# [ui.state_symbols]
# working = "◐"
# idle = "✓"
# done = "□"
# blocked = "×"
# unknown = "·"
# An agent parked at its prompt while work it launched keeps running (a
# background shell, a background agent, an MCP task) turns slowly between
# these two instead of spinning.
# background = "■"
# background_alt = "◆"

# How agent rows show background work (shells, monitors, agents, MCP tasks):
# "frames" (default) is the pulse above for an agent held Working by it;
# "braille" shows a braille cell of one dot per item, right column first, ⠠ ⠰ ⢰ ⢸
# ⢼ ⢾ ⣾ ⣿ (8 or more), on any idle or done row too, and blanks it for 3 of
# every 16 spinner ticks (status_spinner_ms). With the spinner off it shows the
# small dot (state_symbols.background). Reloads live.
# background_mark = "frames"

# Notification center position: "top-right" keeps the indicator in the tab
# bar with the dropdown under it; "bottom-right" floats the indicator in the
# frame's bottom-right corner with the dropdown opening above it.
# notification_center_position = "top-right"

# Show each workspace's jump symbol on the sidebar branch line: 1-9, then the
# letter of the switch_workspace binding that reaches the space, if one does.
# show_workspace_numbers = false

# Show each agent's jump symbol (1-9, then a-z; the focus_agent target) on
# the agent panel status line.
# show_agent_numbers = false

# Show the herdr server's short host name, right-aligned on the sidebar
# "SPACES" header row.
# show_host = true

# Color for show_workspace_numbers labels (same syntax as accent).
# Unset uses the theme's muted number color.
# workspace_number_color = "#89b4fa"

# Color for show_agent_numbers labels (same syntax as accent).
# Unset uses the theme's muted number color.
# agent_number_color = "#89b4fa"

# Color for the focused (active) pane border (same syntax as accent).
# Unset uses the theme accent.
# pane_border_active_color = "#d78700"

# Color for unfocused (inactive) pane borders (same syntax as accent).
# Unset uses the theme's muted border color.
# pane_border_inactive_color = "#4a4a4a"

# Box-drawing weight for the focused pane border: "light", "heavy", or "double".
# pane_border_active_style = "light"

# Colors for pane border titles (same syntax as accent). Unset follows the
# matching border color.
# pane_title_active_color = "#ffd700"
# pane_title_inactive_color = "#7a7a7a"

# Show the zoom button (▴, or ▾ while zoomed) at the far right of a split pane's
# top border, and before it the count of the pane's outstanding todos.
# show_pane_todo_indicator = true

# Colour for the pane todo indicator while todos are outstanding (same syntax
# as accent). Unset colours it by the highest outstanding priority.
# pane_todo_color = "#f38ba8"

# Highlight the active space and agent in the sidebar, using
# pane_border_active_color and pane_border_active_style. Modes: "off",
# "above", "below", "both" (lines in the spacer rows), "left", "right"
# (a vertical bar on that edge). Booleans still work: true = "both".
# sidebar_active_border = "off"

# Show what is scrolled out of view in the spaces list and the agent panel.
# "rows": a summary row at the edge ("↑ pinned (2) · more (3)", "↓ more (5) ·
# ● 1 blocked"); click it to scroll a page. "fog": the two rows next to the
# edge get a lighter background. "both" does both, "off" neither.
# sidebar_overflow = "both"

# Look of the bars: the section headers, the edge rows and the buttons of the sidebar, the
# tabs, and the todo, work and notification counters. "plain", or "color": coloured text,
# counts by state in the headers and edge rows, the active tab in its space's colour.
# bar_style = "plain"

# Look of the tab bar. "classic", or "coins": round tabs of one width with the number on the
# colour of the agent's state, the bell and the tasks in the middle, and the tab_bar_right
# entries as one shape that gives up detail first in a narrow window. Needs a Nerd Font.
# tab_bar_style = "classic"

# Keep the search field on top of the sidebar on screen. false: it shows only while it is in
# use, after keys.sidebar_search. It filters the spaces and the agents of every machine.
# sidebar_search = false

# How far the fog lifts the two rows next to a hidden edge, in percent of the
# way from the background to the text colour, nearest row first. 0 to 2
# entries, each 0..=60; 0 means no fog on that row.
# sidebar_fog = [17, 7]
# How much of the most urgent hidden state's colour the fog takes, 0..=100.
# sidebar_fog_tint = 70
# What the fog does: "lift" (a lighter background), "dim" (the text of those
# rows fades toward the background) or "both".
# sidebar_fog_style = "lift"
# How far "dim" and "both" fade the text of the two fog rows toward the
# background, in percent, nearest row first. 0 to 2 entries, each 0..=95; 0
# means no fade on that row.
# sidebar_fade = [85, 55]

# Background of the active space and agent rows in the sidebar (same syntax
# as accent). Unset uses the theme's subtle highlight.

# Default backgrounds for focused/unfocused pane cells (same syntax as accent),
# like tmux window-active-style / window-style. Only cells without an
# app-painted background are tinted. Unset keeps the terminal default.
# pane_active_bg = "#000000"
# pane_inactive_bg = "#0c0c0c"

# Dim unfocused pane content in all modes, not only while a herdr mode
# (prefix/navigate) is active.
# dim_inactive_panes = false

# A lighter, always-on dim for unfocused panes: how far their text colour
# moves toward the colour behind it, in percent (0..=90; 0 is off). It
# recolours the text, so it stays weaker than the terminal's faint (which
# dim_inactive_panes and prefix mode use) and the two stay different. 20 is
# a good start.
# inactive_pane_dim = 0

# Background notification popup delivery
[ui.toast]
# off = disable pop-up notifications
# herdr = show in-app toasts
# terminal = ask the outer terminal to show a desktop notification
# system = ask the OS notification service directly
# delivery = "off"
# delay_seconds = 1
# After an update, leave a note that says what changed. It stays in the tab bar
# until you read it.
# update_note = true

[ui.toast.herdr]
# In-app toast position: top-left, top-right, bottom-left, bottom-right, or center.
# "center" floats the toast over the pane area, between the panes.
# position = "bottom-right"
# Toast box size: auto (hug the text), medium (>= 40% of the area width),
# or large (>= 60%). medium/large add inner padding.
# size = "auto"
# How long each toast kind stays visible, in seconds. 0 keeps the toast
# visible until clicked or replaced.
# needs_attention_seconds = 8
# finished_seconds = 5
# update_seconds = 3
# Where notes about a pane action (a refused pane move, a failed clear
# scrollback) show: "corner" (the position above) or "pane" (centered in the
# pane acted on, the corner when it is too small).
# pane_feedback = "corner"
# Show the visible notification as the tab bar's `notification` chip (a
# `{ type = "notification" }` entry of ui.tab_bar_right) instead of the floating
# card. The card is drawn as usual when the bar has no such entry or drops it.
# in_tab_bar = false

[ui.toast.clipboard]
# enabled = true
# Copied-to-clipboard popup position: top-left, top-center, top-right,
# bottom-left, bottom-center, bottom-right, or "pane" (centered in the pane the
# text came from, bottom-center when it is too small).
# position = "bottom-center"

# Play sounds when agents change state in background workspaces
[ui.sound]
# enabled = true
# Optional custom mp3 sound files. Relative paths are resolved from this config file's directory.
# path = "sounds/notification.mp3"   # one mp3 file for all sound notifications
# done_path = "sounds/done.mp3"      # overrides only finished notifications
# request_path = "sounds/request.mp3" # overrides only needs-attention notifications
# done = true                        # false: no finished sound, and no player process
# request = true                     # false: no needs-attention sound, and no player process

# Per-agent overrides: default | on | off
# By default, droid is muted.
# [ui.sound.agents]
# droid = "off"

[session]
# Resume supported AI-agent panes into their native conversation sessions after
# a Herdr server restart. Requires official integrations that report session refs.
# resume_agents_on_restore = true
# Milliseconds between automatic agent restores; 0 starts them without spacing.
# startup_per_agent_delay_ms = 100

[remote]
# Whether herdr manages the ssh config used for `herdr --remote`.
# When true (default), herdr runs remote ssh through a generated config that
# includes your ~/.ssh/config and uses a private per-attach OpenSSH control
# socket to reuse the first authenticated connection. Herdr adds no ssh
# keepalive of its own (it would wake a sleeping remote Mac); set
# ServerAliveInterval in your ~/.ssh/config if an idle link must survive a NAT
# timeout. After 10 minutes without input the client also stops pinging and
# reconnecting remotes until your next key or click.
# Set false to run plain ssh against your ssh config unchanged — this does not
# force multiplexing off, it only stops herdr from adding its own.
# manage_ssh_config = true
# Which path `herdr --machine <name>` takes when a saved herdr machine and a
# Herdr Core machine (`herdr machine add --core`) share the name: "ssh" (the
# saved machine) or "core" (the Herdr Core machine link).
# prefer = "ssh"

[experimental]
# Allow launching herdr from inside a herdr-managed pane.
# allow_nested = false
# Save recent pane screen history across full server restarts.
pane_history = false
# Which backend new panes run on: "pty" or "core", a herdr-core terminal
# (Unix only; falls back to the PTY when core is not usable). Running panes,
# and programs a live handoff adopts, keep their backend.
# runtime = "pty"
# Start each new macOS PTY pane under its own launchd job, so stopping an app
# launched from one pane can end at most that pane. macOS only.
# pane_jobs = false
# Glob patterns for panes that always start on the PTY, even with
# runtime = "core", matched against a pane's stable name. Applies on reload.
# core_pty_panes = []
# Mirror each herdr-core pane's agent status into herdr-core so its clients
# (Herdr Mobile's Inbox) see it. Unix only.
# core_status_mirror = false
# Publish herdr's workspaces, tabs and splits into herdr-core as the
# herdr-app document, so the Herdr apps show them as spaces. Unix only.
# core_spaces_doc = false
# Publish herdr-max's extras (pins, custom names, metadata tokens, pane
# labels, agent names, open todo references) into herdr-core as the
# herdr-max document. Unix only.
# core_extras_doc = false
# Share which agents a person has seen, and which are pinned, with the Herdr
# apps through labels on herdr-core terminals. Unix only.
# core_label_sync = false
# While prefix mode is active, temporarily switch the host input source to
# an ASCII-capable mode so prefix commands register even when an IME is
# active, then restore the previous input source when prefix mode exits. On
# macOS this selects the ASCII-capable keyboard layout; on Windows it toggles
# a Korean IME between Hangul and English (other IME languages are left
# unchanged). macOS and Windows only; best-effort. Default: false.
# switch_ascii_input_source_in_prefix = false
# Expose the focused pane's cursor to the outer terminal so macOS input
# methods keep tracking the candidate window when TUIs paint their own
# cursor (Claude Code, pi, codex). Trade-off: extra cursor visible for
# apps that hide it without painting a replacement (vim normal mode, etc.).
# reveal_hidden_cursor_for_cjk_ime = false
# Optional allow-list: only reveal for focused panes whose detected agent
# matches one of these names. Empty means apply to any focused pane.
# If the list contains no valid names, the reveal does not apply.
# Accepted: pi, claude, codex, gemini, cursor, devin, cline, opencode,
# copilot, kimi, kiro, droid, amp, grok, hermes, kilo, qodercli, qoder, qwen,
# qwen-code, letta, letta-code, maki.
# cjk_ime_agents = []
# Cursor shape rendered when reveal_hidden_cursor_for_cjk_ime is true.
# Values: block, steady_block (default), underline, steady_underline, bar, steady_bar.
# cjk_ime_cursor_shape = "steady_block"

[advanced]
# Maximum scrollback buffer size in bytes retained per pane terminal.
# Matches Ghostty's default scrollback-limit behavior.
# scrollback_limit_bytes = 10000000

# Superspaces, shown with ui.superspaces = true. "+ group" in the window makes them too, in
# superspaces.toml beside this file. `machine` is the name of a machine in the sidebar;
# this computer is "Local" or its host name. `folder` starts with / or ~/ and holds everything in it, on any machine,
# and the worktrees of a repository in it. All of them add up, and `not` takes away.
# One that cannot be read is left out, with a warning. `color` (a name or "#rrggbb") and
# `icon` (one character) are optional; a choice in the right-click menu wins. Reloads live.
# `hide_machine = true` leaves the machine's name out of the rows while all are of one.
# [[superspaces]]
# name = "laptop"
# machine = ["laptop"]
# hide_machine = true
#
# [[superspaces]]
# name = "website"
# folder = ["~/dev/site", "~/dev/site-api"]
# not = { folder = ["~/dev/site/old"] }
# color = "teal"
# icon = "🌐"
"##;

// Bundled at build time so the printed skill always matches this binary's release.
const SKILL: &str = include_str!("../skills/herdr/SKILL.md");

fn should_block_nested(config: &config::Config) -> bool {
    should_block_nested_for_env(config, std::env::var(HERDR_ENV_VAR).ok().as_deref())
}

fn should_block_nested_for_env(config: &config::Config, herdr_env: Option<&str>) -> bool {
    !config.experimental.allow_nested && herdr_env == Some(HERDR_ENV_VALUE)
}

fn random_nested_message() -> &'static str {
    use std::time::{SystemTime, UNIX_EPOCH};

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.subsec_nanos() as usize)
        .unwrap_or(0);
    let index = (nanos ^ (std::process::id() as usize)) % NESTED_HERDR_MESSAGES.len();
    NESTED_HERDR_MESSAGES[index]
}

fn exit_if_nested_disabled(config: &config::Config) {
    if should_block_nested(config) {
        named_eprintln!("\x1b[1merror:\x1b[0m nested herdr is disabled by default.");
        named_eprintln!("see configuration if you want to enable it.");
        named_eprintln!();
        eprintln!("\x1b[2m\"{}\"\x1b[0m", random_nested_message());
        std::process::exit(1);
    }
}

fn args_as_utf8<I>(args: I) -> Result<Vec<String>, String>
where
    I: IntoIterator<Item = std::ffi::OsString>,
{
    args.into_iter()
        .enumerate()
        .map(|(index, arg)| {
            arg.into_string()
                .map_err(|_| format!("argument {index} is not valid UTF-8"))
        })
        .collect()
}

fn finish_cli(outcome: io::Result<cli::CommandOutcome>) -> io::Result<()> {
    match outcome {
        Ok(cli::CommandOutcome::Handled(code)) => std::process::exit(code),
        Ok(cli::CommandOutcome::NotCli) => Ok(()),
        Err(err) if cli::protocol_mismatch_was_reported(&err) => std::process::exit(1),
        Err(err) if cli::server_not_running_was_reported(&err) => {
            if let Some(response) = cli::server_not_running_reported_response(&err) {
                if let Ok(json) = serde_json::to_string(response) {
                    eprintln!("{json}");
                }
            }
            std::process::exit(1);
        }
        Err(err) => Err(err),
    }
}

/// The `--help` text of the bare command, naming the program `program` (fork issue 332).
fn root_help_text(program: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::new();
    macro_rules! line {
        () => {
            out.push('\n')
        };
        ($($arg:tt)*) => {{
            let _ = writeln!(out, $($arg)*);
        }};
    }
    line!(
        "{} — terminal workspace manager for AI coding agents",
        program
    );
    line!();
    line!("Usage: herdr [options]");
    line!("       herdr --session <name> [options]");
    line!("       herdr --machine <label-or-id> [--dial] <command>");
    line!("       herdr --remote <ssh-target> [--session <name>]");
    line!("       herdr session attach <name>");
    line!("       herdr completion zsh");
    line!("       herdr update [--handoff]");
    line!("       herdr channel set <stable|preview>");
    line!("       herdr machine <subcommand> ...");
    line!("       herdr server stop");
    line!("       herdr server reload-config");
    line!("       herdr api <subcommand> ...");
    line!("       herdr completion <shell>");
    line!("       herdr config <subcommand> ...");
    line!("       herdr channel <subcommand> ...");
    line!("       herdr workspace <subcommand> ...");
    line!("       herdr worktree <subcommand> ...");
    line!("       herdr tab <subcommand> ...");
    line!("       herdr notification <subcommand> ...");
    line!("       herdr todo <subcommand> ...");
    line!("       herdr agent <subcommand> ...");
    line!("       herdr pane <subcommand> ...");
    line!("       herdr session <subcommand> ...");
    line!("       herdr integration <subcommand> ...");
    line!();
    line!("Common commands:");
    for (command, description) in [
        ("herdr", "Launch or attach to the persistent session"),
        (
            "herdr status [server|client]",
            "Show local client and running server status",
        ),
        ("herdr update", "Download and install the latest version"),
        ("herdr completion zsh", "Generate shell completions for zsh"),
        (
            "herdr server stop",
            "Stop the running server via the API socket",
        ),
        (
            "herdr channel set <stable|preview>",
            "Choose the stable or preview update channel",
        ),
        (
            "herdr server reload-config",
            "Reload config.toml in the running server",
        ),
        (
            "herdr config reset-keys",
            "Back up config.toml and remove custom keybindings",
        ),
        (
            "herdr channel <subcommand>",
            "Manage the stable or preview update channel",
        ),
        ("herdr machine <subcommand>", "Manage saved SSH machines"),
        (
            "herdr api <subcommand>",
            "Inspect socket API metadata and live runtime state",
        ),
        (
            "herdr workspace <subcommand>",
            "Workspace helpers over the socket API",
        ),
        (
            "herdr worktree <subcommand>",
            "Git worktree helpers over the socket API",
        ),
        ("herdr tab <subcommand>", "Tab helpers over the socket API"),
        (
            "herdr notification <subcommand>",
            "Notification helpers over the socket API",
        ),
        (
            "herdr todo <subcommand>",
            "Per-pane todo helpers over the socket API",
        ),
        (
            "herdr agent <subcommand>",
            "Agent/terminal helpers over the socket API",
        ),
        (
            "herdr pane <subcommand>",
            "Pane control helpers over the socket API",
        ),
        (
            "herdr session <subcommand>",
            "Manage named persistent sessions",
        ),
        (
            "herdr integration <subcommand>",
            "Manage built-in agent integrations",
        ),
    ] {
        line!(
            "  {:<32} {description}",
            crate::build_info::rename_program(program, command)
        );
    }
    line!();
    line!("Advanced commands:");
    line!(
        "  {:<32} Run as headless server",
        crate::build_info::rename_program(program, "herdr server")
    );
    line!();
    line!("Options:");
    line!("  --session <name>    Use or create a named persistent session");
    line!("  --machine <label-or-id>  Run an API command on a saved SSH or Herdr Core machine");
    line!("  --dial              With --machine: reach a core machine that is not connected (opens ssh)");
    line!("  --remote <target>   Attach through SSH to a remote Herdr server");
    line!("  --remote-keybindings <local|server>");
    line!("                      Keybindings for --remote app attach (default: local)");
    line!("  --handoff           Opt into live handoff for update or remote attach");
    line!("  --default-config    Print default configuration and exit");
    line!("  --skill             Print the agent skill file and exit");
    line!("  --version, -V       Print version and exit");
    line!("  --help, -h          Show this help");
    line!();
    line!("Config: {}", config::config_path().display());
    line!("Logs:   {}", logging::help_log_paths_summary());
    line!("Env:    HERDR_CONFIG_PATH overrides config file path");
    line!("Home:   https://herdr.dev");
    line!();
    line!("{}", cli::AGENT_HELP_FOOTER);
    crate::build_info::rename_program(program, &out).into_owned()
}

fn main() -> io::Result<()> {
    // The terminal's resume token stays out of every child's environment.
    client::capture_rex_resume_token();
    let raw_args: Vec<String> = match args_as_utf8(std::env::args_os()) {
        Ok(args) => args,
        Err(err) => {
            named_eprintln!("error: {err}");
            named_eprintln!("run 'herdr --help' for usage");
            std::process::exit(2);
        }
    };
    #[cfg(windows)]
    if let Some(result) = platform::maybe_activate_desktop_notification(&raw_args) {
        return result;
    }
    if let Some(result) = platform::maybe_run_pane_helper(&raw_args) {
        return result;
    }
    // core-phase5 D2: core runs this for every dial. It forks and execs ssh,
    // so it runs first, while the process has a single thread.
    #[cfg(unix)]
    if raw_args.get(1).map(String::as_str) == Some("core-link") {
        std::process::exit(core_machine::link::run(&raw_args[2..]));
    }
    if let Some(outcome) = cli::maybe_run_machine(&raw_args) {
        return finish_cli(outcome);
    }
    let args = match session::configure_from_args(&raw_args) {
        Ok(args) => args,
        Err(err) => {
            named_eprintln!("error: {err}");
            named_eprintln!("run 'herdr --help' for usage");
            std::process::exit(2);
        }
    };
    let (args, remote_launch) = match remote::extract_remote_args(&args) {
        Ok(parsed) => parsed,
        Err(err) => {
            named_eprintln!("error: {err}");
            named_eprintln!("run 'herdr --help' for usage");
            std::process::exit(2);
        }
    };

    if remote_launch.is_some()
        && args.get(1).is_some()
        && !args.iter().any(|a| {
            matches!(
                a.as_str(),
                "--help" | "-h" | "--version" | "-V" | "--default-config" | "--skill"
            )
        })
    {
        named_eprintln!("error: --remote can only be used with the default launch command");
        named_eprintln!("run 'herdr --help' for usage");
        std::process::exit(2);
    }

    finish_cli(cli::maybe_run(&args))?;

    if args.get(1).map(String::as_str) == Some("remote-api-bridge") {
        return remote::run_remote_api_bridge(&args[2..]);
    }

    // Subcommands and flags (no TUI, no logging needed)
    if args.get(1).map(|s| s.as_str()) == Some("remote-client-bridge") {
        return remote::run_remote_client_bridge(&args[2..]);
    }

    if args.get(1).map(|s| s.as_str()) == Some("server") {
        return server::headless::run_server(&args);
    }

    // Hidden client mode: connect to an existing server's client socket.
    if args.get(1).map(|s| s.as_str()) == Some("client") {
        let loaded_config = config::Config::load();
        exit_if_nested_disabled(&loaded_config.config);
        return client::run_client();
    }

    if args.get(1).map(|s| s.as_str()) == Some("update") {
        let options = match update::parse_self_update_args(&args[2..]) {
            Ok(options) => options,
            Err(err) if err.starts_with("usage:") => {
                named_eprintln!("{err}");
                std::process::exit(0);
            }
            Err(err) => {
                named_eprintln!("{err}");
                named_eprintln!("usage: herdr update [--handoff]");
                std::process::exit(2);
            }
        };
        match update::self_update(options) {
            Ok(_) => return Ok(()),
            Err(e) => {
                if e.starts_with("self-update is disabled") {
                    named_eprintln!("{e}");
                } else {
                    named_eprintln!("update failed: {e}");
                }
                std::process::exit(1);
            }
        }
    }

    if args.iter().any(|a| a == "--help" || a == "-h") {
        platform::begin_cli_output();
        print!("{}", root_help_text(crate::build_info::program_name()));
        return Ok(());
    }

    if args.iter().any(|a| a == "--version" || a == "-V") {
        platform::begin_cli_output();
        println!("{}", crate::build_info::version_output());
        #[cfg(unix)]
        if std::env::var_os(server::handoff::HANDOFF_FEATURES_ENV).is_some() {
            println!("{}", server::handoff::HANDOFF_FEATURES);
        }
        return Ok(());
    }

    if args.iter().any(|a| a == "--default-config") {
        platform::begin_cli_output();
        print!("{DEFAULT_CONFIG}");
        return Ok(());
    }

    if args.iter().any(|a| a == "--skill") {
        platform::begin_cli_output();
        // The commands name the program that runs; the skill keeps its own name.
        let (header, body) = SKILL.split_at(SKILL.find("\n# ").unwrap_or(0));
        print!("{header}{}", crate::build_info::named(body));
        return Ok(());
    }

    // Reject unknown flags
    let known_flags = [
        "--session",
        "--machine",
        "--remote",
        "--remote-keybindings",
        "--version",
        "-V",
        "--default-config",
        "--skill",
        "--help",
        "-h",
    ];
    for arg in &args[1..] {
        let arg_name = arg.split_once('=').map(|(name, _)| name).unwrap_or(arg);
        if arg.starts_with('-') && !known_flags.contains(&arg_name) {
            named_eprintln!("unknown option: {arg}");
            named_eprintln!("run 'herdr --help' for usage");
            std::process::exit(2);
        }
        if !arg.starts_with('-')
            && ![
                "server",
                "client",
                "remote-client-bridge",
                "update",
                "status",
                "config",
                "channel",
                "machine",
                "workspace",
                "worktree",
                "pane",
                "session",
                "integration",
            ]
            .contains(&arg.as_str())
        {
            named_eprintln!("unknown command: {arg}");
            named_eprintln!("run 'herdr --help' for usage");
            std::process::exit(2);
        }
    }

    // `--remote core:<machine>`: the view server through Herdr Core's
    // machine link (core-phase5 D6, D8); any other target is the old remote.
    #[cfg(unix)]
    if let Some(machine) = remote_launch
        .as_ref()
        .and_then(|launch| view::start::core_target(&launch.target))
    {
        let keybindings = remote_launch
            .as_ref()
            .map_or(remote::RemoteKeybindings::Local, |launch| {
                launch.keybindings
            });
        let result = machine
            .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidInput, err))
            .and_then(|machine| view::start::run_view_client(&machine, keybindings));
        if let Err(err) = result {
            named_eprintln!("error: {err}");
            std::process::exit(1);
        }
        return Ok(());
    }

    if let Some(remote_launch) = remote_launch {
        let remote_target = remote_launch.target.clone();
        if let Err(err) = remote::run_remote(remote_launch) {
            named_eprintln!("error: {err}");
            remote::print_remote_error_hint(&err, &remote_target);
            std::process::exit(1);
        }
        return Ok(());
    }

    let loaded_config = config::Config::load();
    exit_if_nested_disabled(&loaded_config.config);

    let saved_federation = client::endpoint::EndpointCatalog::load_with_core_machines()
        .is_ok_and(|catalog| catalog.has_other_machines());
    if let Err(err) = server::autodetect::auto_detect_launch(saved_federation) {
        named_eprintln!("herdr: {err}");
        std::process::exit(1);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_lists_ui_accent_before_nested_tables() {
        let accent_marker = "# accent = \"cyan\"";
        assert_eq!(DEFAULT_CONFIG.matches(accent_marker).count(), 1);

        let accent = DEFAULT_CONFIG.find(accent_marker).unwrap();
        let sidebar = DEFAULT_CONFIG.find("# [ui.sidebar.agents]").unwrap();

        assert!(accent < sidebar);
    }

    #[test]
    fn nested_herdr_blocks_when_env_is_set() {
        let config = config::Config::default();
        assert!(should_block_nested_for_env(&config, Some(HERDR_ENV_VALUE)));
    }

    #[test]
    fn nested_herdr_does_not_block_when_allowed() {
        let config: config::Config =
            toml::from_str("[experimental]\nallow_nested = true\n").unwrap();
        assert!(!should_block_nested_for_env(&config, Some(HERDR_ENV_VALUE)));
    }

    #[test]
    fn nested_herdr_does_not_block_without_env() {
        let config = config::Config::default();
        assert!(!should_block_nested_for_env(&config, None));
    }

    #[test]
    fn random_nested_message_comes_from_known_set() {
        let message = random_nested_message();
        assert!(NESTED_HERDR_MESSAGES.contains(&message));
    }

    #[test]
    fn nested_message_strings_no_longer_repeat_herdr_prefix() {
        assert!(NESTED_HERDR_MESSAGES
            .iter()
            .all(|message| !message.starts_with("herdr:")));
    }

    #[cfg(unix)]
    fn invalid_utf8_arg() -> std::ffi::OsString {
        use std::os::unix::ffi::OsStringExt;
        std::ffi::OsString::from_vec(vec![0xff])
    }

    #[cfg(windows)]
    fn invalid_utf8_arg() -> std::ffi::OsString {
        use std::os::windows::ffi::OsStringExt;
        std::ffi::OsString::from_wide(&[0xd800])
    }

    #[test]
    fn args_as_utf8_passes_through_valid_arguments() {
        let args = ["herdr", "pane", "get", "pane-1"].map(std::ffi::OsString::from);
        assert_eq!(
            args_as_utf8(args).unwrap(),
            ["herdr", "pane", "get", "pane-1"]
        );
    }

    #[test]
    fn args_as_utf8_reports_the_offending_argument_instead_of_panicking() {
        let args = vec![
            std::ffi::OsString::from("herdr"),
            std::ffi::OsString::from("pane"),
            invalid_utf8_arg(),
        ];
        assert_eq!(
            args_as_utf8(args).unwrap_err(),
            "argument 2 is not valid UTF-8"
        );
    }

    #[test]
    fn default_config_documents_sidebar_overflow() {
        assert!(DEFAULT_CONFIG.contains("# sidebar_overflow = \"both\""));
        // Uncommented, the documented line parses to the default.
        let toml = DEFAULT_CONFIG
            .lines()
            .find_map(|line| line.strip_prefix("# sidebar_overflow = "))
            .expect("template line");
        let config: crate::config::Config =
            toml::from_str(&format!("[ui]\nsidebar_overflow = {toml}")).unwrap();
        assert_eq!(
            config.ui.sidebar_overflow,
            crate::config::SidebarOverflowConfig::Both
        );
    }

    /// Every `pub` field of `ExperimentalConfig` must appear in the
    /// `[experimental]` section of DEFAULT_CONFIG. The names come from the
    /// struct source, so a field added to the struct without a template line
    /// fails here. `kitty_graphics` is a deprecated alias documented under
    /// `[terminal]`, so it is exempt.
    #[test]
    fn default_config_documents_every_experimental_option() {
        const MODEL_SRC: &str = include_str!("config/model.rs");
        const EXEMPT: &[&str] = &["kitty_graphics"];

        let body = MODEL_SRC
            .split("pub struct ExperimentalConfig {")
            .nth(1)
            .and_then(|rest| rest.split("\n}").next())
            .expect("ExperimentalConfig struct in config/model.rs");
        let fields: Vec<&str> = body
            .lines()
            .filter_map(|line| line.trim().strip_prefix("pub "))
            .filter_map(|rest| rest.split_once(':').map(|(name, _)| name.trim()))
            .collect();
        assert!(fields.len() > 10, "field scan found too few: {fields:?}");

        let section = DEFAULT_CONFIG
            .split("\n[experimental]\n")
            .nth(1)
            .and_then(|rest| rest.split("\n[").next())
            .expect("[experimental] section in DEFAULT_CONFIG");
        let missing: Vec<&&str> = fields
            .iter()
            .filter(|name| !EXEMPT.contains(*name))
            .filter(|name| !section.contains(&format!("{name} = ")))
            .collect();
        assert!(
            missing.is_empty(),
            "options missing from the --default-config [experimental] template: {missing:?}"
        );
    }

    /// The `--default-config` template is a hand-maintained string that is
    /// disjoint from `KeysConfig`, so it drifts every time a keybinding action
    /// is added. Guard against that: every keybinding action of the real
    /// `KeysConfig` must be documented as a `[keys]` entry in DEFAULT_CONFIG.
    #[test]
    fn default_config_documents_every_binding_action() {
        let mut missing = Vec::new();
        for name in crate::config::keybinding_action_names() {
            // The template documents each action as `# <name> = ...`; the
            // trailing " = " avoids matching a longer action that shares this
            // name as a prefix (e.g. copy_mode vs copy_mode_page_up).
            if !DEFAULT_CONFIG.contains(&format!("{name} = ")) {
                missing.push(name);
            }
        }

        assert!(
            missing.is_empty(),
            "keybinding actions missing from the --default-config [keys] template: {missing:?}"
        );
    }

    #[test]
    fn help_names_herdr_max_on_the_max_channel_and_herdr_otherwise() {
        let max = root_help_text("herdr-max");
        assert!(max.starts_with("herdr-max — terminal workspace manager"));
        assert!(max.contains("Usage: herdr-max [options]"));
        assert!(max.contains("herdr-max update [--handoff]"));
        assert!(max.contains("herdr-max server stop"));
        assert!(max.contains("run: herdr-max --skill"));
        // No line still names the bare program (paths, URLs and `Herdr` stay).
        assert!(!max.contains("herdr "), "{max}");
        assert!(max.contains("https://herdr.dev"));

        let stable = root_help_text("herdr");
        assert!(stable.starts_with("herdr — terminal workspace manager"));
        assert!(stable.contains("Usage: herdr [options]"));
        assert!(!stable.contains("herdr-max"));
    }
}
