//! The space icon and colour picker (fork issue 528).
//!
//! It opens from the space menu's **Icon & colour...** or the
//! `workspace_appearance` key. It holds a draft glyph and colour, which only
//! the preview row shows, until apply sends `workspace.set_appearance` to
//! the server that owns the space. Nothing changes locally: the next snapshot
//! shows the result. For a superspace the client itself keeps the choice.

use super::superspaces::panes::Choice;
use super::*;
use crate::workspace::appearance::{validate_glyph, SpaceAppearance, COLORS, COLORS_PER_ROW};
use crossterm::event::{KeyCode, KeyModifiers};

/// One named group of the curated glyphs.
pub(super) struct GlyphGroup {
    pub(super) name: &'static str,
    /// Each glyph with the name the filter matches. A letter or a number is
    /// `[a]` in a box and `(a)` in a circle, so `[` lists the boxes.
    pub(super) glyphs: &'static [(&'static str, &'static str)],
}

/// The curated Nerd Font glyphs, in grid order. Every class name and
/// codepoint was checked against Nerd Fonts 3.5.1 `glyphnames.json`;
/// `unicode-width` gives each one cell.
pub(super) const GLYPH_GROUPS: &[GlyphGroup] = &[
    GlyphGroup {
        name: "devices",
        glyphs: &[
            ("laptop", "\u{f0322}"),     // nf-md-laptop
            ("desktop", "\u{f01c4}"),    // nf-md-desktop_mac
            ("monitor", "\u{f0379}"),    // nf-md-monitor
            ("phone", "\u{f011c}"),      // nf-md-cellphone
            ("tablet", "\u{f04f6}"),     // nf-md-tablet
            ("watch", "\u{f0589}"),      // nf-md-watch
            ("keyboard", "\u{f030c}"),   // nf-md-keyboard
            ("mouse", "\u{f037d}"),      // nf-md-mouse
            ("printer", "\u{f042a}"),    // nf-md-printer
            ("router", "\u{f0469}"),     // nf-md-router_wireless
            ("wifi", "\u{f05a9}"),       // nf-md-wifi
            ("server", "\u{f048b}"),     // nf-md-server
            ("chip", "\u{f061a}"),       // nf-md-chip
            ("memory", "\u{f035b}"),     // nf-md-memory
            ("disk", "\u{f02ca}"),       // nf-md-harddisk
            ("usb", "\u{f0553}"),        // nf-md-usb
            ("battery", "\u{f0079}"),    // nf-md-battery
            ("plug", "\u{f06a5}"),       // nf-md-power_plug
            ("headphones", "\u{f02cb}"), // nf-md-headphones
            ("speaker", "\u{f04c3}"),    // nf-md-speaker
            ("microphone", "\u{f036c}"), // nf-md-microphone
            ("camera", "\u{f030}"),      // nf-fa-camera
            ("television", "\u{f0502}"), // nf-md-television
            ("gamepad", "\u{f0b82}"),    // nf-md-controller_classic
            ("robot", "\u{f06a9}"),      // nf-md-robot
            ("remote", "\u{f0454}"),     // nf-md-remote
            ("satellite", "\u{f0471}"),  // nf-md-satellite_variant
            ("gauge", "\u{f029a}"),      // nf-md-gauge
            ("overlap", "\u{f2d2}"),     // nf-fa-window_restore
        ],
    },
    GlyphGroup {
        name: "work",
        glyphs: &[
            ("briefcase", "\u{f0b1}"),     // nf-fa-briefcase
            ("calendar", "\u{f073}"),      // nf-fa-calendar
            ("clock", "\u{f0954}"),        // nf-md-clock
            ("history", "\u{f02da}"),      // nf-md-history
            ("mail", "\u{f01ee}"),         // nf-md-email
            ("sealed", "\u{f195b}"),       // nf-md-email_seal
            ("mailbox", "\u{f06ee}"),      // nf-md-mailbox
            ("chat", "\u{f0b79}"),         // nf-md-chat
            ("inbox", "\u{f0687}"),        // nf-md-inbox
            ("send", "\u{f048a}"),         // nf-md-send
            ("clipboard", "\u{f014d}"),    // nf-md-clipboard_text
            ("notebook", "\u{f082e}"),     // nf-md-notebook
            ("pencil", "\u{f040}"),        // nf-fa-pencil
            ("note", "\u{f039a}"),         // nf-md-note
            ("folder", "\u{f024b}"),       // nf-md-folder
            ("document", "\u{f0219}"),     // nf-md-file_document
            ("archive", "\u{f003c}"),      // nf-md-archive
            ("library", "\u{f0331}"),      // nf-md-library
            ("book", "\u{f02d}"),          // nf-fa-book
            ("school", "\u{f0474}"),       // nf-md-school
            ("chart", "\u{f012a}"),        // nf-md-chart_line
            ("pie", "\u{f012b}"),          // nf-md-chart_pie
            ("kanban", "\u{f056d}"),       // nf-md-view_column
            ("presentation", "\u{f0428}"), // nf-md-presentation
            ("target", "\u{f04fe}"),       // nf-md-target
            ("megaphone", "\u{f00e6}"),    // nf-md-bullhorn
            ("slack", "\u{f04b1}"),        // nf-md-slack
            ("bank", "\u{f0070}"),         // nf-md-bank
            ("money", "\u{f0116}"),        // nf-md-cash_multiple
            ("cart", "\u{f0110}"),         // nf-md-cart
            ("scale", "\u{f05d1}"),        // nf-md-scale_balance
            ("gavel", "\u{f029b}"),        // nf-md-gavel
            ("people", "\u{f0849}"),       // nf-md-account_group
            ("person", "\u{f0004}"),       // nf-md-account
            ("handshake", "\u{f1218}"),    // nf-md-handshake
        ],
    },
    GlyphGroup {
        name: "code",
        glyphs: &[
            ("terminal", "\u{f489}"),    // nf-oct-terminal
            ("code", "\u{f0169}"),       // nf-md-code_braces
            ("window", "\u{f08c6}"),     // nf-md-application
            ("menubar", "\u{f1513}"),    // nf-md-dock_top
            ("layers", "\u{f0328}"),     // nf-md-layers
            ("graph", "\u{f1049}"),      // nf-md-graph
            ("radar", "\u{f0437}"),      // nf-md-radar
            ("pulse", "\u{f0430}"),      // nf-md-pulse
            ("bug", "\u{f188}"),         // nf-fa-bug
            ("branch", "\u{f418}"),      // nf-oct-git_branch
            ("git", "\u{f02a2}"),        // nf-md-git
            ("github", "\u{f02a4}"),     // nf-md-github
            ("gitlab", "\u{f0ba0}"),     // nf-md-gitlab
            ("database", "\u{f1c0}"),    // nf-fa-database
            ("package", "\u{f487}"),     // nf-oct-package
            ("docker", "\u{f0868}"),     // nf-md-docker
            ("kubernetes", "\u{f10fe}"), // nf-md-kubernetes
            ("api", "\u{f109b}"),        // nf-md-api
            ("webhook", "\u{f062f}"),    // nf-md-webhook
            ("function", "\u{f0295}"),   // nf-md-function
            ("regex", "\u{f0451}"),      // nf-md-regex
            ("rust", "\u{e7a8}"),        // nf-dev-rust
            ("python", "\u{f0320}"),     // nf-md-language_python
            ("swift", "\u{f06e5}"),      // nf-md-language_swift
            ("go", "\u{f07d3}"),         // nf-md-language_go
            ("javascript", "\u{f031e}"), // nf-md-language_javascript
            ("typescript", "\u{f06e6}"), // nf-md-language_typescript
            ("java", "\u{f0b37}"),       // nf-md-language_java
            ("ruby", "\u{f0d2d}"),       // nf-md-language_ruby
            ("react", "\u{f0708}"),      // nf-md-react
            ("node", "\u{f0399}"),       // nf-md-nodejs
            ("apple", "\u{f0035}"),      // nf-md-apple
            ("linux", "\u{f033d}"),      // nf-md-linux
            ("windows", "\u{f05b3}"),    // nf-md-microsoft_windows
            ("android", "\u{f0032}"),    // nf-md-android
            ("openai", "\u{ec81}"),      // nf-cod-openai
        ],
    },
    GlyphGroup {
        name: "nature",
        glyphs: &[
            ("leaf", "\u{f032a}"),      // nf-md-leaf
            ("sprout", "\u{f0e66}"),    // nf-md-sprout
            ("tree", "\u{f0405}"),      // nf-md-pine_tree
            ("palm", "\u{f1055}"),      // nf-md-palm_tree
            ("cactus", "\u{f0db5}"),    // nf-md-cactus
            ("lotus", "\u{f024a}"),     // nf-md-flower
            ("mushroom", "\u{f07df}"),  // nf-md-mushroom
            ("sun", "\u{f0599}"),       // nf-md-weather_sunny
            ("moon", "\u{f0594}"),      // nf-md-weather_night
            ("cloud", "\u{f0c2}"),      // nf-fa-cloud
            ("bolt", "\u{f140b}"),      // nf-md-lightning_bolt
            ("rain", "\u{f0596}"),      // nf-md-weather_pouring
            ("umbrella", "\u{f054a}"),  // nf-md-umbrella
            ("snowflake", "\u{f0717}"), // nf-md-snowflake
            ("thaw", "\u{f12cb}"),      // nf-md-snowflake_melt
            ("fire", "\u{f0238}"),      // nf-md-fire
            ("wave", "\u{f078d}"),      // nf-md-waves
            ("mountain", "\u{ef08}"),   // nf-fa-mountain
            ("planet", "\u{f0018}"),    // nf-md-orbit
            ("globe", "\u{f0ac}"),      // nf-fa-globe
            ("paw", "\u{f03e9}"),       // nf-md-paw
            ("cat", "\u{f011b}"),       // nf-md-cat
            ("dog", "\u{f0a43}"),       // nf-md-dog
            ("rabbit", "\u{f0907}"),    // nf-md-rabbit
            ("sheep", "\u{f0cc6}"),     // nf-md-sheep
            ("bird", "\u{f15c6}"),      // nf-md-bird
            ("fish", "\u{f023a}"),      // nf-md-fish
            ("bee", "\u{f0fa1}"),       // nf-md-bee
            ("turtle", "\u{f0cd7}"),    // nf-md-turtle
        ],
    },
    GlyphGroup {
        name: "objects",
        glyphs: &[
            ("lightbulb", "\u{f0335}"), // nf-md-lightbulb
            ("wrench", "\u{f0ad}"),     // nf-fa-wrench
            ("hammer", "\u{f08ea}"),    // nf-md-hammer
            ("gear", "\u{f013}"),       // nf-fa-gear
            ("flask", "\u{f0093}"),     // nf-md-flask
            ("palette", "\u{f03d8}"),   // nf-md-palette
            ("drop", "\u{f058c}"),      // nf-md-water
            ("brush", "\u{f00e3}"),     // nf-md-brush
            ("scissors", "\u{f0190}"),  // nf-md-content_cut
            ("magnifier", "\u{f0349}"), // nf-md-magnify
            ("map", "\u{f034d}"),       // nf-md-map
            ("compass", "\u{f018b}"),   // nf-md-compass
            ("key", "\u{f084}"),        // nf-fa-key
            ("lock", "\u{f023}"),       // nf-fa-lock
            ("shield", "\u{f0498}"),    // nf-md-shield
            ("bell", "\u{f009a}"),      // nf-md-bell
            ("tag", "\u{f04f9}"),       // nf-md-tag
            ("gift", "\u{f0e44}"),      // nf-md-gift
            ("trophy", "\u{f0538}"),    // nf-md-trophy
            ("crown", "\u{f01a5}"),     // nf-md-crown
            ("diamond", "\u{f01c8}"),   // nf-md-diamond_stone
            ("anchor", "\u{f0031}"),    // nf-md-anchor
            ("rocket", "\u{f14de}"),    // nf-md-rocket_launch
            ("plane", "\u{f001d}"),     // nf-md-airplane
            ("car", "\u{f010b}"),       // nf-md-car
            ("bike", "\u{f00a3}"),      // nf-md-bike
            ("train", "\u{f052c}"),     // nf-md-train
            ("truck", "\u{f053d}"),     // nf-md-truck
            ("pump", "\u{f0298}"),      // nf-md-gas_station
            ("ship", "\u{f0213}"),      // nf-md-ferry
            ("home", "\u{f015}"),       // nf-fa-home
            ("factory", "\u{f020f}"),   // nf-md-factory
            ("coffee", "\u{f0f4}"),     // nf-fa-coffee
            ("cup", "\u{f01aa}"),       // nf-md-cup
            ("beer", "\u{f0098}"),      // nf-md-beer
            ("pizza", "\u{f0409}"),     // nf-md-pizza
            ("jar", "\u{f112e}"),       // nf-md-bottle_tonic (there is no md-jar)
            ("pill", "\u{f0402}"),      // nf-md-pill
            ("dumbbell", "\u{f01e6}"),  // nf-md-dumbbell
            ("ball", "\u{f04b8}"),      // nf-md-soccer
            ("metronome", "\u{f07da}"), // nf-md-metronome
            ("timer", "\u{f13ab}"),     // nf-md-timer
            ("music", "\u{f001}"),      // nf-fa-music
            ("guitar", "\u{f0771}"),    // nf-md-guitar_acoustic
            ("film", "\u{f0230}"),      // nf-md-filmstrip
            ("cube", "\u{f1b2}"),       // nf-fa-cube
            ("puzzle", "\u{f0431}"),    // nf-md-puzzle
            ("dice", "\u{f01ce}"),      // nf-md-dice_5
            ("glasses", "\u{f02aa}"),   // nf-md-glasses
        ],
    },
    GlyphGroup {
        name: "symbols",
        glyphs: &[
            ("heart", "\u{f004}"),       // nf-fa-heart
            ("star", "\u{f005}"),        // nf-fa-star
            ("eye", "\u{f06e}"),         // nf-fa-eye
            ("brain", "\u{f09d1}"),      // nf-md-brain
            ("flag", "\u{f024}"),        // nf-fa-flag
            ("check", "\u{f0e1e}"),      // nf-md-check_bold
            ("question", "\u{f02d7}"),   // nf-md-help_circle
            ("info", "\u{f02fc}"),       // nf-md-information
            ("warning", "\u{f0026}"),    // nf-md-alert
            ("alert", "\u{f0028}"),      // nf-md-alert_circle
            ("hash", "\u{f0423}"),       // nf-md-pound
            ("link", "\u{f0337}"),       // nf-md-link
            ("percent", "\u{f03f0}"),    // nf-md-percent
            ("infinity", "\u{f06e4}"),   // nf-md-infinity
            ("hand", "\u{f0e47}"),       // nf-md-hand_back_right
            ("gesture", "\u{f0741}"),    // nf-md-gesture_tap
            ("thumbsup", "\u{f0513}"),   // nf-md-thumb_up
            ("smile", "\u{f0c71}"),      // nf-md-emoticon_happy
            ("devil", "\u{f0c6f}"),      // nf-md-emoticon_devil
            ("ghost", "\u{f02a0}"),      // nf-md-ghost
            ("skull", "\u{f068c}"),      // nf-md-skull
            ("recycle", "\u{f044c}"),    // nf-md-recycle
            ("sync", "\u{f04e6}"),       // nf-md-sync
            ("power", "\u{f0425}"),      // nf-md-power
            ("at", "\u{f0065}"),         // nf-md-at
            ("asterisk", "\u{f06c4}"),   // nf-md-asterisk
            ("crosshair", "\u{f01a3}"),  // nf-md-crosshairs
            ("navigation", "\u{f0390}"), // nf-md-navigation
        ],
    },
    GlyphGroup {
        name: "separators",
        glyphs: crate::ui::SEPARATOR_ICONS,
    },
    GlyphGroup {
        name: "letters",
        glyphs: &[
            ("[a]", "\u{f0b08}"), // nf-md-alpha_a_box
            ("[b]", "\u{f0b09}"), // nf-md-alpha_b_box
            ("[c]", "\u{f0b0a}"), // nf-md-alpha_c_box
            ("[d]", "\u{f0b0b}"), // nf-md-alpha_d_box
            ("[e]", "\u{f0b0c}"), // nf-md-alpha_e_box
            ("[f]", "\u{f0b0d}"), // nf-md-alpha_f_box
            ("[g]", "\u{f0b0e}"), // nf-md-alpha_g_box
            ("[h]", "\u{f0b0f}"), // nf-md-alpha_h_box
            ("[i]", "\u{f0b10}"), // nf-md-alpha_i_box
            ("[j]", "\u{f0b11}"), // nf-md-alpha_j_box
            ("[k]", "\u{f0b12}"), // nf-md-alpha_k_box
            ("[l]", "\u{f0b13}"), // nf-md-alpha_l_box
            ("[m]", "\u{f0b14}"), // nf-md-alpha_m_box
            ("[n]", "\u{f0b15}"), // nf-md-alpha_n_box
            ("[o]", "\u{f0b16}"), // nf-md-alpha_o_box
            ("[p]", "\u{f0b17}"), // nf-md-alpha_p_box
            ("[q]", "\u{f0b18}"), // nf-md-alpha_q_box
            ("[r]", "\u{f0b19}"), // nf-md-alpha_r_box
            ("[s]", "\u{f0b1a}"), // nf-md-alpha_s_box
            ("[t]", "\u{f0b1b}"), // nf-md-alpha_t_box
            ("[u]", "\u{f0b1c}"), // nf-md-alpha_u_box
            ("[v]", "\u{f0b1d}"), // nf-md-alpha_v_box
            ("[w]", "\u{f0b1e}"), // nf-md-alpha_w_box
            ("[x]", "\u{f0b1f}"), // nf-md-alpha_x_box
            ("[y]", "\u{f0b20}"), // nf-md-alpha_y_box
            ("[z]", "\u{f0b21}"), // nf-md-alpha_z_box
            ("(a)", "\u{f0bec}"), // nf-md-alpha_a_circle
            ("(b)", "\u{f0bef}"), // nf-md-alpha_b_circle
            ("(c)", "\u{f0bf2}"), // nf-md-alpha_c_circle
            ("(d)", "\u{f0bf5}"), // nf-md-alpha_d_circle
            ("(e)", "\u{f0bf8}"), // nf-md-alpha_e_circle
            ("(f)", "\u{f0bfb}"), // nf-md-alpha_f_circle
            ("(g)", "\u{f0bfe}"), // nf-md-alpha_g_circle
            ("(h)", "\u{f0c01}"), // nf-md-alpha_h_circle
            ("(i)", "\u{f0c04}"), // nf-md-alpha_i_circle
            ("(j)", "\u{f0c07}"), // nf-md-alpha_j_circle
            ("(k)", "\u{f0c0a}"), // nf-md-alpha_k_circle
            ("(l)", "\u{f0c0d}"), // nf-md-alpha_l_circle
            ("(m)", "\u{f0c10}"), // nf-md-alpha_m_circle
            ("(n)", "\u{f0c13}"), // nf-md-alpha_n_circle
            ("(o)", "\u{f0c16}"), // nf-md-alpha_o_circle
            ("(p)", "\u{f0c19}"), // nf-md-alpha_p_circle
            ("(q)", "\u{f0c1c}"), // nf-md-alpha_q_circle
            ("(r)", "\u{f0c1f}"), // nf-md-alpha_r_circle
            ("(s)", "\u{f0c22}"), // nf-md-alpha_s_circle
            ("(t)", "\u{f0c25}"), // nf-md-alpha_t_circle
            ("(u)", "\u{f0c28}"), // nf-md-alpha_u_circle
            ("(v)", "\u{f0c2b}"), // nf-md-alpha_v_circle
            ("(w)", "\u{f0c2e}"), // nf-md-alpha_w_circle
            ("(x)", "\u{f0c31}"), // nf-md-alpha_x_circle
            ("(y)", "\u{f0c34}"), // nf-md-alpha_y_circle
            ("(z)", "\u{f0c37}"), // nf-md-alpha_z_circle
        ],
    },
    GlyphGroup {
        name: "numbers",
        glyphs: &[
            ("[0]", "\u{f03a1}"), // nf-md-numeric_0_box
            ("[1]", "\u{f03a4}"), // nf-md-numeric_1_box
            ("[2]", "\u{f03a7}"), // nf-md-numeric_2_box
            ("[3]", "\u{f03aa}"), // nf-md-numeric_3_box
            ("[4]", "\u{f03ad}"), // nf-md-numeric_4_box
            ("[5]", "\u{f03b1}"), // nf-md-numeric_5_box
            ("[6]", "\u{f03b3}"), // nf-md-numeric_6_box
            ("[7]", "\u{f03b6}"), // nf-md-numeric_7_box
            ("[8]", "\u{f03b9}"), // nf-md-numeric_8_box
            ("[9]", "\u{f03bc}"), // nf-md-numeric_9_box
            ("(0)", "\u{f0c9e}"), // nf-md-numeric_0_circle
            ("(1)", "\u{f0ca0}"), // nf-md-numeric_1_circle
            ("(2)", "\u{f0ca2}"), // nf-md-numeric_2_circle
            ("(3)", "\u{f0ca4}"), // nf-md-numeric_3_circle
            ("(4)", "\u{f0ca6}"), // nf-md-numeric_4_circle
            ("(5)", "\u{f0ca8}"), // nf-md-numeric_5_circle
            ("(6)", "\u{f0caa}"), // nf-md-numeric_6_circle
            ("(7)", "\u{f0cac}"), // nf-md-numeric_7_circle
            ("(8)", "\u{f0cae}"), // nf-md-numeric_8_circle
            ("(9)", "\u{f0cb0}"), // nf-md-numeric_9_circle
        ],
    },
];

/// The most glyph cells on one grid row.
const MAX_GRID_COLUMNS: usize = 12;
/// Columns of one glyph cell.
pub(super) const CELL_WIDTH: u16 = 4;
/// Columns of one colour swatch (`●  `); `none` takes [`NONE_WIDTH`].
pub(super) const SWATCH_WIDTH: u16 = 3;
pub(super) const NONE_WIDTH: u16 = 5;
/// The smallest popup that holds the swatch rows, 5 grid rows and the
/// buttons.
pub(super) const MIN_SIZE: (u16, u16) = (44, 18);
/// The largest popup: 12 cells per row, and every group without scrolling.
pub(super) const MAX_SIZE: (u16, u16) = (56, 50);
/// Grid rows per wheel step, as in the help panel.
const WHEEL_ROWS: usize = 3;
const FILTER_MAX_CHARS: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AppearanceFocus {
    Colors,
    Glyphs,
}

/// One cell of the glyph grid: a curated glyph, or the filter text itself
/// when it is one valid glyph (`custom`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct GlyphCell {
    pub(super) name: String,
    pub(super) glyph: String,
}

/// One row of the grid: a group's name, or a run of [`GlyphCell`]s.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum GridLine {
    Heading(&'static str),
    Cells(std::ops::Range<usize>),
}

/// The grid as it was last drawn: what the wheel, the scrollbar and the
/// arrow keys work on.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(crate) struct AppearanceGridView {
    /// 0 when no grid was drawn.
    pub(super) columns: usize,
    /// The first grid line in view.
    pub(super) scroll: usize,
    pub(super) scrollbar: Rect,
    pub(super) metrics: Option<crate::pane::ScrollMetrics>,
}

/// Whose look the picker changes.
#[derive(Debug)]
pub(super) enum AppearanceOwner {
    /// A space. Apply goes to the server that owns it only.
    Space {
        endpoint_id: ClientEndpointId,
        workspace_id: String,
    },
    Superspace(Choice),
}

#[derive(Debug)]
pub(super) struct ClientSpaceAppearanceOverlay {
    pub(super) owner: AppearanceOwner,
    /// The owner's name and state, read when the picker opened.
    pub(super) label: String,
    pub(super) status: crate::api::schema::AgentStatus,
    pub(super) glyph: Option<String>,
    pub(super) color: Option<String>,
    /// The server can write the look to the repo (fork issue 562).
    pub(super) can_save: bool,
    pub(super) filter: TextEditor,
    pub(super) focus: AppearanceFocus,
    /// The swatch under the colour cursor: 0 is `none`, then
    /// [`COLORS`] in order: one cursor over all swatch rows. `None` while the cursor is on no swatch, as when the stored
    /// colour is a hex value outside the palette: picking then keeps it.
    pub(super) swatch: Option<usize>,
    /// The grid cell under the icon cursor, an index into [`Self::cells`].
    /// `None` while the cursor is on no cell, as when the stored glyph is not
    /// in the grid or there is none: picking then keeps the glyph as it is.
    pub(super) cell: Option<usize>,
    /// The column up and down aim for, so a short row on the way does not
    /// pull the cursor to the left. Any other move forgets it.
    goal_column: Option<usize>,
    /// Cells per grid row and the first line in view, as last drawn.
    columns: usize,
    scroll: usize,
    /// Keep the icon cursor in view. The wheel and the scrollbar let go of
    /// it, and the next cursor move takes it back.
    follow_cursor: bool,
}

impl ClientSpaceAppearanceOverlay {
    pub(super) fn new(
        owner: AppearanceOwner,
        label: String,
        status: crate::api::schema::AgentStatus,
        SpaceAppearance { glyph, color }: SpaceAppearance,
    ) -> Self {
        let swatch = match color.as_deref() {
            None => Some(0),
            Some(color) => palette_swatch(color),
        };
        let mut overlay = Self {
            owner,
            label,
            status,
            glyph,
            color,
            can_save: false,
            filter: TextEditor::new("", false),
            focus: AppearanceFocus::Glyphs,
            swatch,
            cell: None,
            goal_column: None,
            columns: MAX_GRID_COLUMNS,
            scroll: 0,
            follow_cursor: true,
        };
        overlay.cell = overlay.cell_of_draft();
        overlay
    }

    /// The grid cell that holds the draft glyph.
    fn cell_of_draft(&self) -> Option<usize> {
        let glyph = self.glyph.as_ref()?;
        self.cells().iter().position(|cell| cell.glyph == *glyph)
    }

    /// The swatch the draft colour draws as: `Some(0)` for none, `None` for
    /// a colour outside the palette.
    pub(super) fn swatch_of_draft(&self) -> Option<usize> {
        match self.color.as_deref() {
            None => Some(0),
            Some(color) => palette_swatch(color),
        }
    }

    pub(super) fn filter_text(&self) -> &str {
        self.filter.as_str().trim()
    }

    /// The grid: the filter as a `custom` glyph when it is one, then the
    /// curated glyphs whose name contains the filter, ignoring case.
    pub(super) fn cells(&self) -> Vec<GlyphCell> {
        let filter = self.filter_text();
        let lower = filter.to_lowercase();
        let custom = (!filter.is_empty() && validate_glyph(filter).is_ok()).then(|| GlyphCell {
            name: "custom".into(),
            glyph: filter.to_owned(),
        });
        // One letter or number is asked for by itself: its glyphs come first.
        let own = [format!("[{lower}]"), format!("({lower})")];
        let mut found = GLYPH_GROUPS
            .iter()
            .flat_map(|group| group.glyphs)
            .filter(|(name, _)| name.contains(&lower))
            .collect::<Vec<_>>();
        found.sort_by_key(|(name, _)| !own.iter().any(|own| own == name));
        custom
            .into_iter()
            .chain(found.into_iter().map(|(name, glyph)| GlyphCell {
                name: (*name).into(),
                glyph: (*glyph).into(),
            }))
            .collect()
    }

    /// The grid's rows for `cells`: the groups, each under its name, or one
    /// flat list while a filter is on.
    pub(super) fn grid_lines(&self, cells: &[GlyphCell], columns: usize) -> Vec<GridLine> {
        let columns = columns.max(1);
        let mut lines = Vec::new();
        let add_cells = |lines: &mut Vec<GridLine>, start: usize, end: usize| {
            lines.extend(
                (start..end)
                    .step_by(columns)
                    .map(|at| GridLine::Cells(at..(at + columns).min(end))),
            );
        };
        if self.filter_text().is_empty() {
            let mut start = 0;
            for group in GLYPH_GROUPS {
                let end = start + group.glyphs.len();
                lines.push(GridLine::Heading(group.name));
                add_cells(&mut lines, start, end);
                start = end;
            }
        } else {
            add_cells(&mut lines, 0, cells.len());
        }
        lines
    }

    /// The first grid line to draw in `rows` rows. While it follows the
    /// cursor, the view moves only as far as it must to show the cursor's
    /// line, with the group's name when it scrolls up to a group's first row.
    pub(super) fn grid_scroll(&self, lines: &[GridLine], rows: usize) -> usize {
        let scroll = self.scroll.min(lines.len().saturating_sub(rows));
        let cursor = self.cell.filter(|_| self.follow_cursor).and_then(|cell| {
            lines
                .iter()
                .position(|line| matches!(line, GridLine::Cells(cells) if cells.contains(&cell)))
        });
        match cursor {
            Some(line) if line < scroll => {
                let heading = line
                    .checked_sub(1)
                    .filter(|at| matches!(lines.get(*at), Some(GridLine::Heading(_))));
                heading.unwrap_or(line)
            }
            Some(line) if line >= scroll + rows => line + 1 - rows,
            _ => scroll,
        }
    }

    /// Take over the grid as it was drawn. Without one (the popup was too
    /// small) the picker keeps what it had.
    pub(super) fn sync_grid_view(&mut self, view: &AppearanceGridView) {
        if view.columns > 0 {
            self.columns = view.columns;
            self.scroll = view.scroll;
        }
    }

    /// Scroll the grid to `scroll` and let go of the cursor.
    fn scroll_grid(&mut self, scroll: usize) -> bool {
        self.follow_cursor = false;
        let moved = self.scroll != scroll;
        self.scroll = scroll;
        moved
    }

    /// Typing narrows the grid and puts the cursor on its first cell: the
    /// person chose that cell by typing its name. An emptied filter chose
    /// nothing, so the cursor goes back to the draft's glyph.
    fn after_filter_change(&mut self) {
        self.cell = if self.filter_text().is_empty() {
            self.cell_of_draft()
        } else {
            (!self.cells().is_empty()).then_some(0)
        };
        self.scroll = 0;
        self.focus_glyphs();
    }

    /// The cursor enters or moves in the grid, which scrolls to show it.
    fn focus_glyphs(&mut self) {
        self.focus = AppearanceFocus::Glyphs;
        self.goal_column = None;
        self.follow_cursor = true;
    }

    /// The colour cursor starts on the draft's colour each time it enters the
    /// swatches, so Enter there changes nothing until it moves.
    fn focus_colors(&mut self) {
        self.focus = AppearanceFocus::Colors;
        self.swatch = self.swatch_of_draft();
    }

    /// Pick a swatch into the draft. A swatch of the colour the draft
    /// already draws keeps the draft's own text (`#cba6f7` stays as typed).
    pub(super) fn pick_swatch(&mut self, swatch: usize) {
        let swatch = swatch.min(SWATCHES - 1);
        self.swatch = Some(swatch);
        if self.swatch_of_draft() == Some(swatch) {
            return;
        }
        self.color = swatch
            .checked_sub(1)
            .and_then(|index| COLORS.get(index))
            .map(|(name, _)| (*name).to_owned());
    }

    pub(super) fn pick_cell(&mut self, cell: usize) {
        if let Some(picked) = self.cells().get(cell) {
            self.cell = Some(cell);
            self.glyph = Some(picked.glyph.clone());
            self.focus_glyphs();
        }
    }

    /// Pick the item under the cursor into the draft; with the cursor on no
    /// item, the draft stays as it is.
    fn pick_cursor(&mut self) {
        match self.focus {
            AppearanceFocus::Colors => {
                if let Some(swatch) = self.swatch {
                    self.pick_swatch(swatch);
                }
            }
            AppearanceFocus::Glyphs => {
                if let Some(cell) = self.cell {
                    self.pick_cell(cell);
                }
            }
        }
    }

    /// Left and right walk the swatch rows as one, or the whole grid. From
    /// no item, the first of them lands on the first item.
    fn move_sideways(&mut self, delta: isize) {
        match self.focus {
            AppearanceFocus::Colors => {
                self.swatch = Some(match self.swatch {
                    Some(swatch) => step(swatch, delta, SWATCHES),
                    None => 0,
                });
            }
            AppearanceFocus::Glyphs => {
                let count = self.cells().len();
                if count > 0 {
                    self.cell = Some(self.cell.map_or(0, |cell| step(cell, delta, count)));
                }
                self.focus_glyphs();
            }
        }
    }

    /// Up goes to the colour above, and stays put in the first row.
    fn move_up(&mut self) {
        match self.focus {
            AppearanceFocus::Colors => {
                if let Some(swatch) = self.swatch.filter(|swatch| *swatch > COLORS_PER_ROW) {
                    self.swatch = Some(swatch - COLORS_PER_ROW);
                }
            }
            AppearanceFocus::Glyphs => match self.cell {
                Some(cell) => self.move_rows(cell, -1),
                None => self.focus_colors(),
            },
        }
    }

    /// Down goes to the colour below, and from the last row, or from no
    /// swatch, to the grid. `none` stands before the first row.
    fn move_down(&mut self) {
        match self.focus {
            AppearanceFocus::Colors => match self.swatch {
                Some(swatch) if swatch.max(1).div_ceil(COLORS_PER_ROW) < SWATCH_ROWS => {
                    self.swatch = Some((swatch.max(1) + COLORS_PER_ROW).min(SWATCHES - 1));
                }
                _ => self.focus_glyphs(),
            },
            AppearanceFocus::Glyphs => match self.cell {
                Some(cell) => self.move_rows(cell, 1),
                None => self.move_sideways(1),
            },
        }
    }

    /// Move the icon cursor one row of cells up or down, across the group
    /// names. A shorter row puts it on its last cell; above the first row are
    /// the swatches.
    fn move_rows(&mut self, cell: usize, delta: isize) {
        let rows: Vec<_> = self
            .grid_lines(&self.cells(), self.columns)
            .into_iter()
            .filter_map(|line| match line {
                GridLine::Cells(cells) => Some(cells),
                GridLine::Heading(_) => None,
            })
            .collect();
        let Some(at) = rows.iter().position(|row| row.contains(&cell)) else {
            return;
        };
        let Some(target) = at.checked_add_signed(delta) else {
            self.focus_colors();
            return;
        };
        let column = self.goal_column.unwrap_or(cell - rows[at].start);
        self.focus_glyphs();
        if let Some(row) = rows.get(target) {
            self.cell = Some((row.start + column).min(row.end - 1));
            self.goal_column = Some(column);
        }
    }

    #[cfg(test)]
    pub(super) fn is_for_space(&self, id: &str) -> bool {
        matches!(&self.owner, AppearanceOwner::Space { workspace_id, .. } if workspace_id == id)
    }

    pub(super) fn draft(&self) -> SpaceAppearance {
        SpaceAppearance {
            glyph: self.glyph.clone(),
            color: self.color.clone(),
        }
    }

    /// The request apply sends: both parts explicit, `""` for an unset one.
    fn apply_method(&self, workspace_id: String) -> crate::api::schema::Method {
        crate::api::schema::Method::WorkspaceSetAppearance(
            crate::api::schema::WorkspaceSetAppearanceParams {
                workspace_id,
                glyph: Some(self.glyph.clone().unwrap_or_default()),
                color: Some(self.color.clone().unwrap_or_default()),
                clear: false,
            },
        )
    }

    /// Write the draft to the repo's `.herdr/settings.toml`.
    fn save_method(&self, workspace_id: String) -> crate::api::schema::Method {
        crate::api::schema::Method::WorkspaceSaveAppearance(
            crate::api::schema::WorkspaceSaveAppearanceParams {
                workspace_id,
                glyph: Some(self.glyph.clone().unwrap_or_default()),
                color: Some(self.color.clone().unwrap_or_default()),
            },
        )
    }

    fn clear_method(&self, workspace_id: String) -> crate::api::schema::Method {
        crate::api::schema::Method::WorkspaceSetAppearance(
            crate::api::schema::WorkspaceSetAppearanceParams {
                workspace_id,
                glyph: None,
                color: None,
                clear: true,
            },
        )
    }
}

/// `none` and the colours of the list.
const SWATCHES: usize = 1 + COLORS.len();
/// Rows of colours; `none` is in the first.
pub(super) const SWATCH_ROWS: usize = COLORS.len().div_ceil(COLORS_PER_ROW);

/// Glyph cells per row in a grid `width` columns wide, whose last column is
/// the scrollbar's.
pub(super) fn grid_columns(width: u16) -> usize {
    usize::from(width.saturating_sub(1) / CELL_WIDTH).clamp(1, MAX_GRID_COLUMNS)
}

fn step(value: usize, delta: isize, count: usize) -> usize {
    (value as isize + delta).clamp(0, count.saturating_sub(1) as isize) as usize
}

/// The swatch of a colour that the list has (by name, alias or the same
/// hex), from 1; `None` for any other colour.
fn palette_swatch(color: &str) -> Option<usize> {
    let rgb = crate::workspace::appearance::color_rgb(color)?;
    COLORS
        .iter()
        .position(|(_, known)| *known == rgb)
        .map(|index| index + 1)
}

impl ClientShellState {
    /// Open the picker for `workspace_id` of the active endpoint, when that
    /// server advertises `workspace.set_appearance`.
    pub(super) fn open_space_appearance(&mut self, workspace_id: &str) {
        self.open_space_appearance_on(&self.active_endpoint_id.clone(), workspace_id);
    }

    pub(super) fn open_space_appearance_on(
        &mut self,
        endpoint_id: &ClientEndpointId,
        workspace_id: &str,
    ) {
        if !self.advertises_additive_method(endpoint_id, "workspace.set_appearance") {
            return;
        }
        let Some(snapshot) = self.endpoint_snapshot(endpoint_id) else {
            return;
        };
        let Some(workspace) = snapshot
            .workspaces
            .iter()
            .find(|workspace| workspace.workspace_id == workspace_id)
        else {
            return;
        };
        let appearance = snapshot
            .resource_facts
            .as_ref()
            .and_then(|facts| facts.workspace_appearance.as_ref())
            .and_then(|appearance| appearance.get(workspace_id));
        let mut picker = ClientSpaceAppearanceOverlay::new(
            AppearanceOwner::Space {
                endpoint_id: endpoint_id.clone(),
                workspace_id: workspace_id.to_owned(),
            },
            workspace.label.clone(),
            workspace.agent_status,
            SpaceAppearance {
                glyph: appearance.and_then(|appearance| appearance.glyph.clone()),
                color: appearance.and_then(|appearance| appearance.color.clone()),
            },
        );
        picker.can_save = self.advertises_additive_method(endpoint_id, "workspace.save_appearance");
        self.overlay = Some(ClientShellOverlay::SpaceAppearance(picker));
    }

    /// Send `method` to the space's own server and close the picker. A superspace
    /// takes the draft when `keep` is set, or else loses its look.
    fn finish_space_appearance(
        &mut self,
        method: fn(&ClientSpaceAppearanceOverlay, String) -> crate::api::schema::Method,
        keep: bool,
        outcome: &mut ClientShellInput,
    ) {
        let Some(ClientShellOverlay::SpaceAppearance(picker)) = self.overlay.take() else {
            return;
        };
        match &picker.owner {
            AppearanceOwner::Space {
                endpoint_id,
                workspace_id,
            } => {
                self.push_method_to(endpoint_id, method(&picker, workspace_id.clone()), outcome);
            }
            AppearanceOwner::Superspace(choice) => {
                let look = keep.then(|| picker.draft());
                self.set_superspace_look(choice.clone(), look, outcome);
            }
        }
        outcome.repaint = true;
    }

    pub(super) fn apply_space_appearance(&mut self, outcome: &mut ClientShellInput) {
        self.finish_space_appearance(ClientSpaceAppearanceOverlay::apply_method, true, outcome);
    }

    pub(super) fn clear_space_appearance(&mut self, outcome: &mut ClientShellInput) {
        self.finish_space_appearance(ClientSpaceAppearanceOverlay::clear_method, false, outcome);
    }

    fn save_space_appearance(&mut self, outcome: &mut ClientShellInput) {
        self.finish_space_appearance(ClientSpaceAppearanceOverlay::save_method, true, outcome);
    }

    pub(super) fn insert_space_appearance_text(&mut self, text: &str) -> bool {
        let Some(ClientShellOverlay::SpaceAppearance(picker)) = self.overlay.as_mut() else {
            return false;
        };
        if picker.filter.as_str().chars().count() < FILTER_MAX_CHARS && picker.filter.insert(text) {
            picker.after_filter_change();
        }
        true
    }

    pub(super) fn route_space_appearance_key(
        &mut self,
        key: &crate::input::TerminalKey,
        outcome: &mut ClientShellInput,
    ) {
        let Some(ClientShellOverlay::SpaceAppearance(picker)) = self.overlay.as_mut() else {
            return;
        };
        outcome.repaint = true;
        let plain = key.modifiers.difference(KeyModifiers::SHIFT).is_empty();
        match key.code {
            KeyCode::Esc => {
                self.overlay = None;
            }
            KeyCode::Enter => {
                picker.pick_cursor();
                self.apply_space_appearance(outcome);
            }
            KeyCode::Delete => self.clear_space_appearance(outcome),
            KeyCode::Char('s') if key.modifiers == KeyModifiers::CONTROL => {
                if picker.can_save {
                    picker.pick_cursor();
                    self.save_space_appearance(outcome);
                }
            }
            KeyCode::Tab | KeyCode::BackTab => match picker.focus {
                AppearanceFocus::Colors => picker.focus_glyphs(),
                AppearanceFocus::Glyphs => picker.focus_colors(),
            },
            KeyCode::Left => picker.move_sideways(-1),
            KeyCode::Right => picker.move_sideways(1),
            KeyCode::Up => picker.move_up(),
            KeyCode::Down => picker.move_down(),
            KeyCode::Char(' ') if plain => picker.pick_cursor(),
            _ => {
                if picker.filter.handle_key(key) == Some(true) {
                    picker.after_filter_change();
                }
            }
        }
    }

    /// The mouse on the open picker: the wheel scrolls the grid, and a left
    /// click picks or presses what it is on.
    pub(super) fn route_space_appearance_mouse(
        &mut self,
        mouse: crossterm::event::MouseEvent,
        outcome: &mut ClientShellInput,
    ) {
        use crossterm::event::{MouseButton, MouseEventKind};

        // The picker's own scroll, not the drawn one: several wheel events can
        // arrive before the next draw.
        let Some(ClientShellOverlay::SpaceAppearance(picker)) = self.overlay.as_ref() else {
            return;
        };
        let first_line = self
            .hits
            .appearance_grid
            .metrics
            .map(|metrics| (picker.scroll, metrics));
        let scroll =
            match (mouse.kind, first_line) {
                (MouseEventKind::ScrollUp, Some((scroll, _))) => scroll.saturating_sub(WHEEL_ROWS),
                (MouseEventKind::ScrollDown, Some((scroll, metrics))) => {
                    (scroll + WHEEL_ROWS).min(metrics.max_offset_from_bottom)
                }
                (MouseEventKind::Down(MouseButton::Left), Some((_, metrics)))
                    if super::contains(
                        self.hits.appearance_grid.scrollbar,
                        (mouse.column, mouse.row),
                    ) =>
                {
                    let track = self.hits.appearance_grid.scrollbar;
                    if let Some(grab_row_offset) =
                        crate::ui::scrollbar_thumb_grab_offset(metrics, track, mouse.row)
                    {
                        self.chrome_drag =
                            Some(ClientChromeDrag::AppearanceScrollbar { grab_row_offset });
                        return;
                    }
                    metrics.max_offset_from_bottom.saturating_sub(
                        crate::ui::scrollbar_offset_from_row(metrics, track, mouse.row),
                    )
                }
                (MouseEventKind::Down(MouseButton::Left), _) => {
                    self.click_space_appearance((mouse.column, mouse.row), outcome);
                    return;
                }
                _ => return,
            };
        self.scroll_space_appearance_to(scroll, outcome);
    }

    pub(super) fn drag_space_appearance_scrollbar(
        &mut self,
        row: u16,
        grab_row_offset: u16,
        outcome: &mut ClientShellInput,
    ) {
        let grid = self.hits.appearance_grid;
        if let Some(metrics) = grid.metrics {
            let offset = crate::ui::scrollbar_offset_from_drag_row(
                metrics,
                grid.scrollbar,
                row,
                grab_row_offset,
            );
            let scroll = metrics.max_offset_from_bottom.saturating_sub(offset);
            self.scroll_space_appearance_to(scroll, outcome);
        }
    }

    fn scroll_space_appearance_to(&mut self, scroll: usize, outcome: &mut ClientShellInput) {
        if let Some(ClientShellOverlay::SpaceAppearance(picker)) = self.overlay.as_mut() {
            outcome.repaint |= picker.scroll_grid(scroll);
        }
    }

    /// A left click inside the picker: a swatch, a glyph cell or a button.
    /// Anything else closes it, as for any other modal.
    fn click_space_appearance(&mut self, point: (u16, u16), outcome: &mut ClientShellInput) {
        outcome.repaint = true;
        let swatch = self
            .hits
            .appearance_swatches
            .iter()
            .find(|(rect, _)| super::contains(*rect, point))
            .map(|(_, index)| *index);
        let cell = self
            .hits
            .appearance_glyphs
            .iter()
            .find(|(rect, _)| super::contains(*rect, point))
            .map(|(_, index)| *index);
        if super::contains(self.hits.overlay_primary, point) {
            self.apply_space_appearance(outcome);
        } else if super::contains(self.hits.overlay_clear, point) {
            self.clear_space_appearance(outcome);
        } else if super::contains(self.hits.overlay_cancel, point) {
            self.overlay = None;
        } else if super::contains(self.hits.appearance_save, point) {
            self.save_space_appearance(outcome);
        } else if let Some(ClientShellOverlay::SpaceAppearance(picker)) = self.overlay.as_mut() {
            if let Some(swatch) = swatch {
                picker.pick_swatch(swatch);
            } else if let Some(cell) = cell {
                picker.pick_cell(cell);
            } else if !super::contains(self.hits.appearance_popup, point) {
                self.overlay = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_curated_glyph_is_valid_and_named_once() {
        let groups: Vec<_> = GLYPH_GROUPS.iter().map(|group| group.name).collect();
        assert_eq!(
            groups,
            [
                "devices",
                "work",
                "code",
                "nature",
                "objects",
                "symbols",
                "separators",
                "letters",
                "numbers"
            ]
        );
        let mut names = std::collections::HashSet::new();
        let mut glyphs = std::collections::HashSet::new();
        for (name, glyph) in GLYPH_GROUPS.iter().flat_map(|group| group.glyphs) {
            assert!(validate_glyph(glyph).is_ok(), "{name}");
            assert_eq!(
                unicode_width::UnicodeWidthStr::width(*glyph),
                1,
                "{name} is one cell"
            );
            assert!(!name.is_empty() && *name == name.to_lowercase(), "{name}");
            assert!(names.insert(*name), "{name} is listed twice");
            assert!(glyphs.insert(*glyph), "{name}'s glyph is listed twice");
        }
        assert!(names.len() >= 140, "{} glyphs", names.len());
        for name in ["lightbulb", "laptop", "desktop", "monitor", "terminal"] {
            assert!(names.contains(name), "{name} is missing");
        }
    }
}
