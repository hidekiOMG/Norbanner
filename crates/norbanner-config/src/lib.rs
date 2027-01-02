//! The shell's configuration, `%APPDATA%\Norbanner\shell.json`.
//!
//! Every field has a default and missing fields take it, so a file only has
//! to name what it changes:
//!
//! ```json
//! { "border": { "thickness": 14 }, "bar": { "clock": { "showDate": true } } }
//! ```
//!
//! The running shell watches the file and applies changes live; Settings
//! writes it through [`update`].

use std::{
    env,
    fs::{self, File, TryLockError},
    io,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const CURRENT_VERSION: u32 = 4;

/// Keep pre-release builds isolated from other products' signed update channels.
/// Enable only once Mewon has its own published manifest and signing key.
pub const OFFICIAL_UPDATES_AVAILABLE: bool = match option_env!("MEWONS_SIGNED_UPDATES") {
    Some(flag) => matches!(flag.as_bytes(), [b'1']),
    None => false,
};

/// Signed installed copies only, never portable trials.
pub fn official_updates_available() -> bool {
    OFFICIAL_UPDATES_AVAILABLE && env::var_os("NORBANNER_CONFIG").is_none()
}

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("could not access `{path}`")]
    Io {
        path: PathBuf,
        #[source]
        source: io::Error,
    },
    #[error("`{path}` is not a valid configuration")]
    Parse {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("could not serialize the configuration")]
    Serialize(#[from] serde_json::Error),
}

macro_rules! section {
    ($(#[$meta:meta])* $name:ident { $($(#[$fmeta:meta])* $field:ident : $ty:ty = $default:expr),* $(,)? }) => {
        $(#[$meta])*
        #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
        #[serde(default, rename_all = "camelCase")]
        pub struct $name {
            $($(#[$fmeta])* pub $field: $ty,)*
        }

        impl Default for $name {
            fn default() -> Self {
                Self { $($field: $default,)* }
            }
        }
    };
}

/// One entry of an ordered, switchable list (bar entries, status icons).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub id: String,
    #[serde(default = "yes")]
    pub enabled: bool,
}

const fn yes() -> bool {
    true
}

/// Swaps where the bar's app icons (`workspaces`) and the app's name
/// (`activeWindow`) sit, whatever edge the bar is on. Returns whether both
/// were there to swap.
pub fn swap_apps_and_name(entries: &mut [Entry]) -> bool {
    let apps = entries.iter().position(|e| e.id == "workspaces");
    let name = entries.iter().position(|e| e.id == "activeWindow");
    match (apps, name) {
        (Some(a), Some(n)) => {
            entries.swap(a, n);
            true
        }
        _ => false,
    }
}

fn entries(list: &[(&str, bool)]) -> Vec<Entry> {
    list.iter()
        .map(|&(id, enabled)| Entry {
            id: id.to_string(),
            enabled,
        })
        .collect()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Language {
    #[default]
    System,
    En,
    Es,
    Fr,
    Pt,
    Zh,
    Hi,
    Ar,
    Bn,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Mode {
    #[default]
    Dark,
    Light,
    /// Follow Windows' app mode.
    System,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SchemeSource {
    /// Material You from the current wallpaper.
    #[default]
    Wallpaper,
    /// Windows' accent colour.
    Accent,
    /// `theme.sourceColor`.
    Custom,
}

/// The screen edge something sits on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Side {
    #[default]
    Left,
    Right,
    Top,
    Bottom,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GalleryStyle {
    #[default]
    Cinematic,
    Minimal,
    Neon,
}

/// One shared surface material for all shell components.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SystemMaterial {
    Solid,
    #[default]
    Glass,
    Liquid,
}
impl SystemMaterial {
    pub fn key(self) -> &'static str {
        match self {
            Self::Solid => "solid",
            Self::Glass => "glass",
            Self::Liquid => "liquid",
        }
    }
}
pub const MATERIAL_REFERENCE: f32 = 0.75;
pub const MEWONS_INITIAL_TRANSPARENCY: f32 = 0.55;

/// Clear-coat strength: at 75% the widget's original material is unchanged.
pub fn material_strength(transparency: f32) -> f32 {
    1.0 - 0.45 * ((transparency - MATERIAL_REFERENCE) / 0.25).clamp(0.0, 1.0)
}
/// Solid colour over the reference crystal when its transparency is reduced.
pub fn material_fill(transparency: f32) -> f32 {
    (1.0 - transparency / MATERIAL_REFERENCE).clamp(0.0, 1.0)
}
/// The reference's frosted glass tint (0.45 at 75%).
pub fn frosted_material_tint(transparency: f32) -> f32 {
    0.45 * material_strength(transparency) + (1.0 - 0.45 * material_strength(transparency)) * material_fill(transparency)
}

section!(
    /// Colours.
    ThemeConfig {
        source: SchemeSource = SchemeSource::Wallpaper,
        /// Temporarily use the active song's neon/cover colour, without changing source.
        music_palette: bool = false,
        /// `#rrggbb`, used when `source` is `custom`.
        source_color: String = "#9ccbfb".into(),
        mode: Mode = Mode::Dark,
        /// Material scheme variant: tonalSpot, vibrant, expressive, neutral,
        /// monochrome, fidelity, content, rainbow, fruitSalad.
        variant: String = "tonalSpot".into(),
        /// Liquid glass: the whole shell as clear glass that bends what is
        /// behind it, over the light or the dark mode.
        liquid_glass: bool = false,
        /// None in legacy files: migrate from the old liquid-glass switch.
        material: Option<SystemMaterial> = None,
        material_transparency: f32 = MATERIAL_REFERENCE,
        /// How much the glass is coloured, so words on it read: 0 is clear.
        glass_tint: f32 = 0.22,
        /// The glass around the windows: "soft" (it blurs and bends what is
        /// behind), "clear" (only its edge shows) or "pane" (clear, with the
        /// bar and its groups as panes of the menus' glass).
        glass_frame: String = "soft".into(),
        /// How much shows through the glass of the bar and the frame: 1 is
        /// all of it, 0 the theme's solid colour.
        frame_transparency: f32 = 1.0,
    }
);

impl ThemeConfig {
    pub fn selected_material(&self) -> SystemMaterial {
        self.material.unwrap_or(if self.liquid_glass {
            SystemMaterial::Liquid
        } else {
            SystemMaterial::Glass
        })
    }
    /// Keep the old field in exported configurations for rollback.
    pub fn select_material(&mut self, material: SystemMaterial) {
        self.material = Some(material);
        self.liquid_glass = material == SystemMaterial::Liquid;
    }
}

section!(Transparency {
    enabled: bool = false,
    /// Opacity of the frame and drawers.
    base: f32 = 0.85,
    /// Opacity of the cards inside drawers.
    layers: f32 = 0.4,
});

section!(Scale { scale: f32 = 1.0 });

section!(FontFamily {
    sans: String = "Rubik".into(),
    mono: String = "Cascadia Code".into(),
    material: String = "Material Symbols Rounded".into(),
});

section!(FontConfig {
    family: FontFamily = FontFamily::default(),
    size: Scale = Scale::default(),
});

section!(
    /// Global looks.
    Appearance {
        rounding: Scale = Scale::default(),
        spacing: Scale = Scale::default(),
        padding: Scale = Scale::default(),
        font: FontConfig = FontConfig::default(),
        /// Multiplies every animation duration; 0 turns animations off.
        anim_scale: f32 = 1.0,
        /// The routine mascot animation while the shell starts.
        mascot_startup_animation: bool = true,
        /// The mascot farewell on manual shell exit (not Windows power actions).
        mascot_exit_animation: bool = true,
        /// A soft neon light around the windows' area, in the playing
        /// song's cover colour, beating with the music.
        neon_frame: bool = true,
        /// How fast the neon wave travels (1 = the design's rhythm).
        neon_speed: f32 = 1.0,
        /// Thickness multiplier of the neon tube (1 = the design's width).
        neon_width: f32 = 1.0,
        /// How far the neon glow reaches inward (1 = the design's reach).
        neon_height: f32 = 1.0,
        /// How strongly the music expands the neon glow (0 = none).
        neon_expand: f32 = 1.0,
        /// Brightness multiplier of the neon light (1 = the design's).
        neon_intensity: f32 = 1.0,
        /// How hard the shell works for its looks: `max` (performance
        /// first), `balanced` or `visual` (looks first). See
        /// `Appearance::performance`.
        performance: String = "balanced".into(),
        transparency: Transparency = Transparency::default(),
    }
);

section!(General {
    language: Language = Language::System,
    /// Hide the Windows taskbar while the shell runs.
    replace_taskbar: bool = true,
    /// Keep maximized windows inside the frame.
    reserve_space: bool = true,
    /// Look for a newer version while Settings is open, and once a day in
    /// the background (the shell shows a bubble when there is one).
    check_updates: bool = true,
    /// Install updates in the background, once a day.
    auto_update: bool = false,
});

section!(
    /// The frame drawn around every screen.
    Border {
        thickness: f32 = 10.0,
        rounding: f32 = 25.0,
        /// How softly drawers melt into the frame.
        smoothing: f32 = 20.0,
        /// Preserve the existing frame and bar when Windows' snip overlay has focus.
        keep_during_capture: bool = true,
    }
);

section!(Workspaces {
    shown: u32 = 3,
    active_indicator: bool = true,
    show_windows: bool = true,
    max_window_icons: u32 = 10,
    /// With several monitors, each bar shows the apps open on its own (and
    /// the pins); otherwise every bar shows them all.
    per_monitor: bool = true,
});

section!(BarClock {
    show_icon: bool = true,
    show_date: bool = false,
    show_seconds: bool = false,
});

section!(ScrollActions {
    workspaces: bool = true,
    volume: bool = true,
    brightness: bool = true,
});

section!(BarPopouts {
    active_window: bool = true,
    tray: bool = true,
    status_icons: bool = true,
});

/// Built-in artwork or a user-provided image. Old configurations have no
/// explicit selection and infer it from the saved custom image path.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BarLogoKind {
    Mewon,
    Windows,
    Custom,
}

impl Bar {
    pub fn effective_logo_kind(&self) -> BarLogoKind {
        self.logo_kind.unwrap_or_else(|| {
            if self.logo.trim().is_empty() {
                BarLogoKind::Mewon
            } else {
                BarLogoKind::Custom
            }
        })
    }
}

/// Size of the start-button artwork; the clickable bar slot stays fixed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BarLogoSize {
    Small,
    #[default]
    Medium,
    Large,
}

/// Size of the running and pinned app artwork; bar slots stay fixed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BarAppIconSize {
    Small,
    #[default]
    Medium,
    Large,
}

/// Colour of the start button, independently of its image and hit target.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BarLogoColorMode {
    #[default]
    Adaptive,
    White,
    Custom,
    Original,
}

/// Spacing between the bar's components, independent of other surfaces.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum BarDistribution {
    Compact,
    #[default]
    Balanced,
    Custom,
}

section!(
    /// The bar along one screen edge.
    Bar {
        /// The edge it sits on: left (the default), right, top or bottom.
        side: Side = Side::Left,
        /// Its items gathered in the middle on a soft glass island (as a
        /// dock) instead of spread along the edge.
        centered: bool = false,
        distribution: BarDistribution = BarDistribution::Balanced,
        custom_spacing: f32 = 10.0,
        /// A compact rounded bar while the Windows desktop is in front.
        floating_desktop: bool = false,
        /// Always shown and reserved; otherwise it slides out on hover.
        persistent: bool = true,
        /// Last selected custom image file, retained while a built-in logo is active.
        logo: String = String::new(),
        /// None preserves the behavior of configurations from older builds.
        logo_kind: Option<BarLogoKind> = None,
        logo_size: BarLogoSize = BarLogoSize::Medium,
        app_icon_size: BarAppIconSize = BarAppIconSize::Medium,
        logo_color_mode: BarLogoColorMode = BarLogoColorMode::Adaptive,
        logo_color: String = "#ffffff".to_owned(),
        show_on_hover: bool = true,
        drag_threshold: f32 = 20.0,
        entries: Vec<Entry> = entries(&[
            ("logo", true),
            ("workspaces", true),
            ("spacer", true),
            ("activeWindow", true),
            ("spacer", true),
            // The song playing: its cover, title, play/pause and progress.
            ("music", true),
            ("tray", true),
            // Off until switched on: it looks the weather up by the
            // machine's address.
            ("weather", false),
            ("clock", true),
            ("statusIcons", true),
            // The user's picture: the control centre comes out of it.
            ("power", true),
        ]),
        status_icons: Vec<Entry> = entries(&[
            // Only the battery: the rest is in the control centre.
            ("lockStatus", false),
            ("audio", false),
            ("microphone", false),
            // Only shows with two or more keyboard layouts installed.
            ("kbLayout", true),
            ("network", false),
            ("bluetooth", false),
            ("battery", true),
        ]),
        workspaces: Workspaces = Workspaces::default(),
        clock: BarClock = BarClock::default(),
        scroll_actions: ScrollActions = ScrollActions::default(),
        popouts: BarPopouts = BarPopouts::default(),
        /// Apps pinned to the bar, in order (`shell:AppsFolder\…` ids or
        /// program paths). Unset, the bar shows Windows' taskbar pins; the
        /// first pin or unpin in the bar starts this list from them.
        #[serde(skip_serializing_if = "Option::is_none")]
        pins: Option<Vec<String>> = None,
        /// The user's app folders beside the pins (Games, Office…), each
        /// opening as a bubble of its apps.
        #[serde(skip_serializing_if = "Vec::is_empty")]
        folders: Vec<BarFolder> = Vec::new(),
    }
);

/// An app folder in the bar: a name the user gave it and its apps' ids.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BarFolder {
    pub name: String,
    pub apps: Vec<String>,
}

section!(
    /// The drawer at the top: date, calendar, media, resources.
    Dashboard {
        enabled: bool = true,
        /// Ordered dashboard tabs. `terminal` is available but hidden by default.
        sections: Vec<String> = vec!["dashboard".into(), "media".into(), "performance".into(), "weather".into(), "workspaces".into()],
        show_on_hover: bool = true,
        /// Milliseconds the pointer must rest on the panel's edge; zero opens immediately.
        hover_delay_ms: u32 = 400,
        drag_threshold: f32 = 50.0,
        /// The edge it opens from: top (the default), bottom, left or right.
        side: Side = Side::Top,
        /// Refresh interval of the resource meters, in milliseconds.
        resource_update_interval: u32 = 1000,
        /// A small island at the top shows the playing song's synced lyrics.
        /// Off by default: it looks the song up on lrclib.net and on
        /// Better Lyrics (Unison and its API).
        lyrics: bool = false,
        /// How the lyrics move: `sweep` (colour fills word by word), `word`
        /// (the word being sung stands out), `line` (whole lines slide in)
        /// or `fade` (lines fade into each other).
        lyrics_animation: String = "sweep".into(),
        /// How the playing song looks: `front` (the cover fills the card,
        /// the title over it) or `classic` (a round cover in a progress arc).
        media_style: String = "front".into(),
        /// Performance page arrangement: `rings`, `tiles` or `caelestia`.
        performance_style: String = "rings".into(),
        /// Size of the dashboard, 1 = normal.
        scale: f32 = 1.0,
    }
);

section!(
    /// The app launcher at the bottom.
    Launcher {
        enabled: bool = true,
        show_on_hover: bool = false,
        drag_threshold: f32 = 50.0,
        /// The edge it opens from: bottom (the default), top, left or right.
        side: Side = Side::Bottom,
        action_prefix: String = ">".into(),
        /// `super` (tap the Windows key), `alt+space`, `ctrl+space`, or `none`.
        hotkey: String = "super".into(),
        /// Shortcuts that run a launcher command from anywhere: the
        /// command's id (`wallpaper`, `neon`…) and its keys
        /// (`ctrl+shift+w`).
        shortcuts: std::collections::BTreeMap<String, String> = std::collections::BTreeMap::new(),
        enable_calculator: bool = true,
        /// Normalize only launcher app artwork using installed resources.
        smart_icons: bool = false,
        /// Wallpaper gallery selection style.
        gallery_style: GalleryStyle = GalleryStyle::Cinematic,
        /// Enables the gallery's selection animation and motion effects.
        gallery_animation: bool = true,
        /// Whether Settings has been opened: until then its button in the
        /// launcher glows, so it is found.
        settings_seen: bool = false,
    }
);

section!(
    /// Volume and brightness sliders on the right edge (the left one when
    /// the bar is on the right).
    Osd {
        enabled: bool = true,
        hide_delay: u32 = 2000,
        enable_brightness: bool = true,
        enable_microphone: bool = false,
        /// Each app's volume beside the main one, as Windows' mixer.
        enable_mixer: bool = true,
        /// Preferred lateral edge (auto, left, right); a vertical bar takes priority.
        side: String = "auto".into(),
        /// Where along the edge they come out, and so where resting the
        /// pointer opens them: `top`, `center` or `bottom`.
        position: String = "center".into(),
    }
);

section!(
    /// The control centre beside the user's picture: Wi-Fi, music, sliders,
    /// tiles, the timer and the session buttons.
    Session {
        enabled: bool = true,
        drag_threshold: f32 = 30.0,
        /// `ctrl+alt+delete`-free shortcut for the session menu.
        hotkey: String = "ctrl+alt+end".into(),
    }
);

section!(Services {
    use_twelve_hour_clock: bool = false,
    /// Maximum volume the sliders reach, 1 = 100 %.
    max_volume: f32 = 1.0,
    audio_increment: f32 = 0.05,
    brightness_increment: f32 = 0.1,
    weather_location: String = String::new(),
    use_fahrenheit: bool = false,
});

section!(Paths {
    /// Folder the wallpaper switcher lists; empty means Pictures\Wallpapers.
    wallpaper_dir: String = String::new(),
    /// Extra sources are references, never copies of the media.
    wallpaper_dirs: Vec<String> = Vec::new(),
    wallpaper_files: Vec<String> = Vec::new(),
    /// Empty primary folder no longer falls back to Pictures after removal.
    wallpaper_default_disabled: bool = false,
    /// Explicitly hidden individual media, including members of folders.
    wallpaper_hidden: Vec<String> = Vec::new(),
});

section!(
    /// One widget on the desktop.
    Widget {
        /// `clock`, `music`, `lyrics`, `calendar`, `notes`, `system` or
        /// `claude` (Claude Code's tokens).
        kind: String = "clock".into(),
        /// How it looks; each kind has its own (see `WIDGET_STYLES`).
        style: String = String::new(),
        /// Theme colour it is drawn in: `primary`, `secondary` or `tertiary`.
        color: String = "primary".into(),
        /// Card behind it: `glass` (frosted wallpaper), `solid` or `none`.
        background: String = "glass".into(),
        /// Legacy glass widgets followed the global theme. Keep that
        /// behavior until a specific background is selected.
        background_follows_theme: bool = true,
        /// Which screen: 0 is the main one, then the others left to right.
        screen: u32 = 0,
        /// Top-left corner as a fraction of the screen (0–1), so widgets keep
        /// their place when the resolution changes.
        x: f32 = 0.1,
        y: f32 = 0.1,
        /// Size in logical pixels.
        width: f32 = 300.0,
        height: f32 = 160.0,
        /// Prevent accidental movement and resizing independently of the desktop.
        locked: bool = false,
        /// The text of a `notes` widget.
        text: String = String::new(),
        /// Which kept note a `notes` widget shows (the shell keeps every
        /// note apart from the widgets, in `notes\notes.json`); 0 = none yet.
        note: u64 = 0,
        /// The pieces it shows (see `WIDGET_PARTS`); empty shows its defaults.
        parts: Vec<String> = Vec::new(),
        /// The font of its main text (a clock's time): empty is the
        /// theme's; otherwise one of `WIDGET_FONTS`.
        font: String = String::new(),
        /// Turned in depth, in degrees: positive brings its left side
        /// closer and sends the right side back; 0 is flat.
        tilt: f32 = 0.0,
        /// Turned in depth around the horizontal axis, in degrees: positive
        /// brings its top closer and sends the bottom back. Combines with
        /// `tilt`.
        tilt_y: f32 = 0.0,
        /// How fast a `drip` music widget drips:
        /// `slow`, `normal` or `fast`.
        drip: String = "normal".into(),
        /// A clock behind what stands out in the wallpaper.
        depth: bool = false,
        /// A clock's date apart from it, to be moved on its own.
        date_free: bool = false,
        /// Where that date is (top-left corner, as a fraction of the
        /// screen); below 0, under the clock.
        date_x: f32 = -1.0,
        date_y: f32 = -1.0,
        /// The size of its letters, in logical pixels.
        date_size: f32 = 22.0,
    }
);

/// How hard the shell works for its looks (`appearance.performance`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Performance {
    /// Fewer frames, shorter animations, no glass blur and no neon frame.
    Max,
    Balanced,
    /// Every effect, at the smoothest rate.
    Visual,
}

impl Appearance {
    #[must_use]
    pub fn performance(&self) -> Performance {
        match self.performance.as_str() {
            "max" => Performance::Max,
            "visual" => Performance::Visual,
            _ => Performance::Balanced,
        }
    }

    /// The animation durations' multiplier, the profile's included: the
    /// performance profile shortens them.
    #[must_use]
    pub fn anim(&self) -> f32 {
        match self.performance() {
            Performance::Max => self.anim_scale * 0.6,
            _ => self.anim_scale,
        }
    }

    /// Milliseconds between frames of the desktop's moving widgets;
    /// `smooth` for the ones that move every frame (Beautiful lyrics).
    #[must_use]
    pub fn frame_ms(&self, smooth: bool) -> u32 {
        match (self.performance(), smooth) {
            (Performance::Max, true) => 33,
            (Performance::Max, false) => 50,
            (Performance::Balanced, true) | (Performance::Visual, _) => 16,
            (Performance::Balanced, false) => 33,
        }
    }

    /// Whether the neon frame shows (on, and not in the performance
    /// profile).
    #[must_use]
    pub fn neon(&self) -> bool {
        self.neon_frame && self.performance() != Performance::Max
    }

    /// Whether panels are frosted glass (the blurred wallpaper under them);
    /// the performance profile draws them plain.
    #[must_use]
    pub fn glass(&self) -> bool {
        self.performance() != Performance::Max
    }
}

/// Fonts a widget's main text can use besides the theme's (Windows ships
/// them all).
pub const WIDGET_FONTS: &[&str] = &[
    "Bahnschrift",
    "Segoe UI Variable Display",
    "Cascadia Code",
    "Georgia",
    "Impact",
    "Consolas",
    "Segoe Print",
    "Gabriola",
    "Ink Free",
    // Ships with Norbanner (see `assets/fonts/FaithCollapsing-READ-ME.txt`).
    "Faith Collapsing",
];

/// Styles each widget kind offers, the first being its default.
pub const WIDGET_STYLES: &[(&str, &[&str])] = &[
    (
        "clock",
        &[
            "digital", "analog", "stacked", "flip", "neon", "words", "rings", "dots", "orbit",
            "gradient", "lcd", "outline", "huge", "liquid",
        ],
    ),
    (
        "music",
        &[
            "crystal", "wave", "vinyl", "poster", "pill", "spectrum", "record", "front", "drip",
        ],
    ),
    ("claude", &["summary", "chart"]),
    (
        "lyrics",
        &[
            "beautiful",
            "karaoke",
            "pop",
            "wave",
            "neon",
            "typewriter",
            "lines",
        ],
    ),
    ("calendar", &["month"]),
    ("notes", &["paper", "list", "sticky", "terminal"]),
    ("system", &["rings", "bars"]),
    (
        "visualizer",
        &["bars", "wave", "circle", "fluid", "minimal", "pulse"],
    ),
];

/// Pieces each widget kind can show or hide, and whether each shows by
/// default.
pub const WIDGET_PARTS: &[(&str, &[(&str, bool)])] = &[
    ("clock", &[("date", true), ("seconds", false)]),
    (
        "music",
        &[
            ("cover", true),
            ("title", true),
            ("artist", true),
            ("progress", true),
            ("time", true),
            ("controls", true),
        ],
    ),
    ("lyrics", &[("title", true)]),
];

#[test]
fn widget_material_respects_explicit_choice_in_all_styles() {
    let old: Widget = serde_json::from_str(r#"{"background":"glass"}"#).unwrap();
    assert_eq!(old.background_choice(), "background_auto");
    assert_eq!(old.effective_background(true), "liquid");
    assert_eq!(old.effective_background(false), "glass");
    for (kind, styles) in WIDGET_STYLES {
        for style in *styles {
            let mut w = Widget { kind: (*kind).into(), style: (*style).into(), ..Default::default() };
            for choice in ["glass", "liquid", "solid", "none"] {
                w.set_background_choice(choice);
                let saved = serde_json::to_string(&w).unwrap();
                let read: Widget = serde_json::from_str(&saved).unwrap();
                assert!(!read.native_material());
                assert_eq!(read.background_choice(), choice);
                assert_eq!(read.effective_background(true), choice);
                assert_eq!(read.effective_background(false), choice);
            }
            w.set_background_choice("background_auto");
            assert!(w.native_material());
            assert_eq!(w.effective_background(true), "liquid");
        }
    }
    let old: Widget = serde_json::from_str(r#"{"background":"solid"}"#).unwrap();
    assert_eq!(old.effective_background(true), "solid");
}

impl Widget {
    /// The global lock never changes this widget's own preference.
    pub fn layout_locked(&self, desktop_locked: bool) -> bool {
        desktop_locked || self.locked
    }

    /// Displayed choice, including the legacy theme-following behavior.
    pub fn background_choice(&self) -> &str {
        if self.background == "glass" && self.background_follows_theme {
            "background_auto"
        } else {
            self.background.as_str()
        }
    }

    pub fn set_background_choice(&mut self, choice: &str) {
        self.background_follows_theme = choice == "background_auto";
        self.background = if self.background_follows_theme { "glass" } else { choice }.to_owned();
    }

    pub fn effective_background(&self, global_liquid: bool) -> &str {
        if self.background_choice() == "background_auto" {
            if global_liquid { "liquid" } else { "glass" }
        } else {
            self.background_choice()
        }
    }

    /// Explicit choices always win; automatic widgets follow all three global materials.
    pub fn effective_material_background(&self, material: SystemMaterial) -> &str {
        if self.native_material() { material.key() } else { self.background_choice() }
    }

    pub fn native_material(&self) -> bool {
        self.background_choice() == "background_auto"
    }

    /// Whether it goes behind the wallpaper's subject.
    #[must_use]
    pub fn in_depth(&self) -> bool {
        self.depth && self.kind == "clock"
    }

    /// Whether its date goes on its own.
    #[must_use]
    pub fn free_date(&self) -> bool {
        self.date_free && self.kind == "clock" && self.shows("date")
    }

    /// Whether it shows `part` (its own choice, or the kind's default).
    #[must_use]
    pub fn shows(&self, part: &str) -> bool {
        if self.parts.is_empty() {
            WIDGET_PARTS
                .iter()
                .find(|(kind, _)| *kind == self.kind)
                .and_then(|(_, parts)| parts.iter().find(|(p, _)| *p == part))
                .is_some_and(|(_, on)| *on)
        } else {
            self.parts.iter().any(|p| p == part)
        }
    }

    /// Shows or hides `part`, starting from the defaults.
    pub fn set_part(&mut self, part: &str, on: bool) {
        if self.parts.is_empty() {
            self.parts = WIDGET_PARTS
                .iter()
                .find(|(kind, _)| *kind == self.kind)
                .map(|(_, parts)| {
                    parts
                        .iter()
                        .filter(|(_, on)| *on)
                        .map(|(p, _)| (*p).to_string())
                        .collect()
                })
                .unwrap_or_default();
        }
        self.parts.retain(|p| p != part);
        if on {
            self.parts.push(part.to_string());
        }
        // Nothing left: a marker keeps "all hidden" from meaning defaults.
        if self.parts.is_empty() {
            self.parts.push("none".into());
        }
    }
}

/// Smallest size of each widget kind, in logical pixels.
#[must_use]
pub fn widget_min_size(kind: &str, style: &str) -> (f32, f32) {
    // Each style needs its own room: below it, its parts would overlap.
    match (kind, style) {
        ("clock", "analog") => (170.0, 170.0),
        ("clock", "stacked") => (160.0, 210.0),
        ("clock", "flip") => (250.0, 120.0),
        ("clock", "words") => (230.0, 220.0),
        ("clock", "rings") => (240.0, 140.0),
        ("clock", "orbit") => (180.0, 180.0),
        ("clock", "dots") => (250.0, 110.0),
        ("clock", _) => (230.0, 120.0),
        ("music", "wave") => (360.0, 160.0),
        ("music", "vinyl") => (400.0, 170.0),
        ("music", "poster") => (230.0, 320.0),
        ("music", "pill") => (280.0, 76.0),
        ("music", "spectrum") => (360.0, 150.0),
        ("music", "record") => (400.0, 170.0),
        ("music", "front") => (220.0, 320.0),
        ("music", "drip") => (240.0, 380.0),
        ("music", _) => (330.0, 150.0),
        ("lyrics", "lines") => (300.0, 140.0),
        ("lyrics", "beautiful") => (320.0, 200.0),
        ("lyrics", _) => (280.0, 100.0),
        ("calendar", _) => (240.0, 240.0),
        ("notes", "sticky") => (180.0, 180.0),
        ("notes", "terminal") => (220.0, 140.0),
        ("notes", _) => (190.0, 150.0),
        ("system", "bars") => (250.0, 160.0),
        ("system", _) => (270.0, 130.0),
        ("claude", "chart") => (270.0, 200.0),
        ("claude", _) => (270.0, 160.0),
        ("visualizer", "circle" | "pulse") => (150.0, 150.0),
        ("visualizer", _) => (160.0, 70.0),
        _ => (120.0, 80.0),
    }
}

/// The size each style is designed at, in logical pixels: a widget takes it
/// when added or when its style changes (the user may resize it after).
#[must_use]
pub fn widget_size(kind: &str, style: &str) -> (f32, f32) {
    match (kind, style) {
        ("clock", "analog") => (240.0, 240.0),
        ("clock", "stacked") => (220.0, 300.0),
        ("clock", "flip") => (380.0, 180.0),
        ("clock", "neon") => (360.0, 170.0),
        ("clock", "words") => (300.0, 290.0),
        ("clock", "rings") => (340.0, 200.0),
        ("clock", "dots") => (380.0, 160.0),
        ("clock", "orbit") => (260.0, 260.0),
        ("clock", "gradient") => (380.0, 190.0),
        ("clock", "lcd") => (340.0, 150.0),
        ("clock", "outline") => (380.0, 190.0),
        ("clock", "huge") => (680.0, 300.0),
        ("clock", "liquid") => (460.0, 220.0),
        ("clock", _) => (340.0, 160.0),
        ("music", "wave") => (420.0, 180.0),
        ("music", "vinyl") => (480.0, 200.0),
        ("music", "poster") => (260.0, 380.0),
        ("music", "pill") => (360.0, 84.0),
        ("music", "spectrum") => (420.0, 170.0),
        ("music", "record") => (480.0, 200.0),
        ("music", "front") => (260.0, 380.0),
        ("music", "drip") => (300.0, 540.0),
        ("music", _) => (380.0, 180.0),
        ("lyrics", "lines") => (480.0, 180.0),
        ("lyrics", "beautiful") => (520.0, 320.0),
        ("lyrics", _) => (480.0, 130.0),
        ("calendar", _) => (280.0, 280.0),
        ("notes", "sticky") => (240.0, 240.0),
        ("notes", "terminal") => (320.0, 200.0),
        ("notes", _) => (260.0, 220.0),
        ("system", "bars") => (300.0, 180.0),
        ("system", _) => (330.0, 150.0),
        ("claude", "chart") => (330.0, 230.0),
        ("claude", _) => (330.0, 180.0),
        ("visualizer", "circle" | "pulse") => (240.0, 240.0),
        ("visualizer", "minimal") => (220.0, 100.0),
        ("visualizer", _) => (380.0, 160.0),
        _ => (240.0, 160.0),
    }
}

section!(
    /// A category box on the desktop, as the user left it.
    FenceSetting {
        /// Optional custom header; the category key and membership never change.
        #[serde(skip_serializing_if = "String::is_empty")]
        title: String = String::new(),
        /// Top-left corner as a fraction of the screen; below 0 the shell
        /// places it.
        x: f32 = -1.0,
        y: f32 = -1.0,
        /// Columns of icons; 0 picks them from how many there are.
        columns: u32 = 0,
        /// Only the title shows.
        collapsed: bool = false,
        /// Kept where it is: no dragging.
        locked: bool = false,
        /// Rows of icons shown before it scrolls; 0 fits the content.
        rows: u32 = 0,
        /// What its surface looks like: `glass`, `liquid`, `solid` or `none`.
        background: String = "glass".into(),
        /// Rolls up to its title unless the pointer is over it.
        auto_hide: bool = false,
    }
);

section!(
    /// A saved arrangement of the desktop, applied from Settings.
    DesktopTheme {
        name: String = String::new(),
        widgets: Vec<Widget> = Vec::new(),
        arrange: String = "free".into(),
        hover_effect: String = "lift".into(),
    }
);

/// The bundled desktop theme is also used by the Settings preset picker.
fn classic_desktop_theme() -> &'static DesktopTheme {
    static THEME: std::sync::OnceLock<DesktopTheme> = std::sync::OnceLock::new();
    THEME.get_or_init(|| {
        serde_json::from_str(include_str!("classic-desktop.json"))
            .expect("valid bundled Classic desktop theme")
    })
}

// Keep the legacy defaults for missing individual fields in an existing
// desktop configuration. A new Desktop::default() uses Classic instead.
fn legacy_desktop_hover_effect() -> String { "lift".into() }
fn legacy_desktop_arrange() -> String { "free".into() }
fn legacy_desktop_widgets() -> Vec<Widget> {
    vec![
        Widget { kind: "clock".into(), x: 0.05, y: 0.08, width: 330.0, height: 170.0, ..Widget::default() },
        Widget { kind: "music".into(), x: 0.05, y: 0.3, width: 360.0, height: 150.0, ..Widget::default() },
    ]
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DesktopPin {
    pub id: String,
    pub name: String,
}

pub const DESKTOP_PIN_PREFIX: &str = "mewons-desktop-pin:";
pub fn desktop_pin_target(id: &str) -> Option<&str> {
    id.strip_prefix(DESKTOP_PIN_PREFIX)
}

section!(
    /// Norbanner's own desktop: widgets over the wallpaper, behind windows.
    Desktop {
        /// Norbanner's own desktop in place of Windows': the wallpaper, the
        /// Desktop folder's icons and widgets.
        enabled: bool = true,
        /// Draw the wallpaper behind the desktop. Off, the real one shows
        /// through (Wallpaper Engine's included).
        wallpaper: bool = false,
        /// Mewon's own static image; never inferred from Windows.
        wallpaper_path: String = String::new(),
        /// Take the colours and the glass from the screen itself, so they
        /// match what a wallpaper program draws; off, from the wallpaper
        /// file (cheaper, but only as faithful as its preview).
        sample_screen: bool = false,
        /// Show the Desktop folder's files and shortcuts.
        icons: bool = true,
        /// Independent launcher shortcuts; never written to the Windows Desktop folder.
        pinned_apps: Vec<DesktopPin> = Vec::new(),
        /// Prevent rearranging widgets, categories and desktop icons.
        layout_locked: bool = false,
        /// Desktop icon size preset: `small`, `medium`, `large` or `custom`.
        icon_size: String = "medium".into(),
        /// Custom desktop icon size, in logical pixels (16–64).
        custom_icon_size: u32 = 46,
        /// What an icon does under the pointer: `lift`, `glow`, `tile` or
        /// `none`.
        #[serde(default = "legacy_desktop_hover_effect")]
        hover_effect: String = classic_desktop_theme().hover_effect.clone(),
        /// Folders drawn in the theme's colours instead of Windows' yellow.
        themed_folders: bool = true,
        /// Those folders as panes of glass: the wallpaper, blurred, shows
        /// through them.
        glass_folders: bool = true,
        /// Where each desktop item sits: its id (path, lowercase) and its
        /// cell (column, row). Unknown items fill the first free cells; at
        /// first the layout comes from Windows' desktop.
        icon_cells: std::collections::BTreeMap<String, [u32; 2]> = std::collections::BTreeMap::new(),
        /// How icons are laid out: `free` (where the user puts them) or
        /// `categories` (grouped in a box per category, placed by the shell).
        #[serde(default = "legacy_desktop_arrange")]
        arrange: String = classic_desktop_theme().arrange.clone(),
        /// Categories the user gave items (id, lowercase → category key),
        /// over the ones guessed from their names.
        icon_categories: std::collections::BTreeMap<String, String> = std::collections::BTreeMap::new(),
        /// Each category box's place, columns and state, by category key.
        fences: std::collections::BTreeMap<String, FenceSetting> = std::collections::BTreeMap::new(),
        /// Arrangements the user saved as themes.
        themes: Vec<DesktopTheme> = Vec::new(),
        /// The widgets of each arrangement of screens (keyed by their sizes,
        /// main screen first: `1536x864+1920x1080`), so the laptop alone
        /// and the laptop with a monitor each keep their own desk.
        layouts: std::collections::BTreeMap<String, Vec<Widget>> = std::collections::BTreeMap::new(),
        /// The arrangement `widgets` belongs to.
        layout_key: String = String::new(),
        #[serde(default = "legacy_desktop_widgets")]
        widgets: Vec<Widget> = classic_desktop_theme().widgets.clone(),
    }
);

impl FenceSetting {
    /// Keep a single-line, bounded label; empty restores the translated default.
    pub fn set_title(&mut self, title: &str) {
        self.title = title.trim().chars().filter(|c| !c.is_control()).take(48)
            .collect::<String>().trim().to_owned();
    }
}

impl Desktop {
    pub fn widget_locked(&self, index: usize) -> bool {
        self.widgets.get(index).is_some_and(|w| w.layout_locked(self.layout_locked))
    }

    pub fn fence_locked(&self, key: &str) -> bool {
        self.layout_locked || self.fences.get(key).is_some_and(|f| f.locked)
    }

    /// The desktop icon image size selected by the user, in logical pixels.
    #[must_use]
    pub fn icon_size_px(&self) -> u32 {
        match self.icon_size.as_str() {
            "small" => 32,
            "large" => 64,
            "custom" => self.custom_icon_size,
            _ => 46,
        }
    }
}

section!(
    /// The whole configuration.
    Config {
        version: u32 = CURRENT_VERSION,
        appearance: Appearance = Appearance::default(),
        theme: ThemeConfig = ThemeConfig::default(),
        general: General = General::default(),
        border: Border = Border::default(),
        bar: Bar = Bar::default(),
        dashboard: Dashboard = Dashboard::default(),
        launcher: Launcher = Launcher::default(),
        osd: Osd = Osd::default(),
        session: Session = Session::default(),
        services: Services = Services::default(),
        paths: Paths = Paths::default(),
        desktop: Desktop = Desktop::default(),
    }
);

impl Config {
    /// New installs only. Deserialization retains legacy defaults, and
    /// upgrading an existing file never replaces the user's layout.
    pub fn first_run() -> Self {
        let mut config = Self::default();
        config.apply_mewons_layout();
        config
    }

    /// An intentionally selected, clean desktop layout. Retain wallpaper,
    /// app pins, saved themes, note storage and other unrelated preferences.
    pub fn apply_mewons_layout(&mut self) {
        self.bar.side = Side::Bottom;
        self.bar.centered = true;
        self.bar.floating_desktop = true;
        self.bar.persistent = true;
        self.bar.logo_kind = Some(BarLogoKind::Mewon);
        for entry in &mut self.bar.entries {
            if matches!(entry.id.as_str(), "activeWindow" | "spacer") {
                entry.enabled = false;
            }
        }
        self.border.thickness = 0.0;
        self.appearance.neon_frame = true;
        self.theme.music_palette = true;
        self.osd.side = "left".into();
        self.bar.distribution = BarDistribution::Balanced;
        self.theme.source = SchemeSource::Wallpaper;
        self.theme.select_material(SystemMaterial::Liquid);
        self.theme.material_transparency = MEWONS_INITIAL_TRANSPARENCY;
        self.desktop.enabled = true;
        self.desktop.icons = false;
        self.desktop.arrange = "free".into();
        self.desktop.hover_effect = "glow".into();
        self.desktop.layout_locked = false;
        self.desktop.layouts.clear();
        self.desktop.layout_key = "1366x768".into();
        let mut widgets = classic_desktop_theme().widgets.clone();
        widgets.retain(|w| w.kind != "lyrics");
        for w in &mut widgets {
            w.background = "glass".into();
            w.background_follows_theme = true;
            match w.kind.as_str() {
                "clock" => { w.x = 0.035; w.y = 0.12; w.width = 340.0; w.height = 170.0; w.font.clear(); }
                "music" => { w.x = 0.035; w.y = 0.52; w.width = 360.0; w.height = 180.0; }
                "notes" => { w.x = 0.775; w.y = 0.08; w.width = 260.0; w.height = 220.0; }
                "calendar" => { w.x = 0.775; w.y = 0.47; w.width = 270.0; w.height = 280.0; }
                _ => {}
            }
        }
        self.desktop.widgets = widgets;
    }

    /// Keep the chosen material in the file, but avoid glass work in the
    /// maximum-performance profile or when the slider is fully opaque.
    pub fn effective_material(&self) -> SystemMaterial {
        if self.appearance.performance() == Performance::Max
            || self.theme.material_transparency <= 0.0 {
            SystemMaterial::Solid
        } else {
            self.theme.selected_material()
        }
    }

    /// Whether the bar shows the keyboard language, and so the shell (not
    /// Windows) answers Win+Space.
    #[must_use]
    pub fn keyboard_switcher(&self) -> bool {
        self.bar
            .status_icons
            .iter()
            .any(|e| e.id == "kbLayout" && e.enabled)
    }

    /// Clamps values the shell cannot draw sensibly.
    #[must_use]
    pub fn sanitized(mut self) -> Self {
        if self.desktop.wallpaper_path.trim().is_empty() { self.desktop.wallpaper = false; }
        let material = self.theme.selected_material();
        self.theme.select_material(material);
        self.theme.material_transparency = if self.theme.material_transparency.is_finite() {
            self.theme.material_transparency.clamp(0.0, 1.0)
        } else { MATERIAL_REFERENCE };
        if parse_hex(&self.bar.logo_color).is_none() {
            self.bar.logo_color = "#ffffff".to_owned();
        }
        let b = &mut self.border;
        b.thickness = b.thickness.clamp(0.0, 60.0);
        b.rounding = b.rounding.clamp(0.0, 80.0);
        b.smoothing = b.smoothing.clamp(0.0, 80.0);
        let a = &mut self.appearance;
        a.anim_scale = a.anim_scale.clamp(0.0, 5.0);
        a.neon_speed = a.neon_speed.clamp(0.25, 4.0);
        a.neon_width = a.neon_width.clamp(0.25, 4.0);
        a.neon_height = a.neon_height.clamp(0.25, 4.0);
        a.neon_expand = a.neon_expand.clamp(0.0, 3.0);
        a.neon_intensity = a.neon_intensity.clamp(0.2, 2.0);
        for scale in [
            &mut a.rounding,
            &mut a.spacing,
            &mut a.padding,
            &mut a.font.size,
        ] {
            scale.scale = scale.scale.clamp(0.25, 4.0);
        }
        a.transparency.base = a.transparency.base.clamp(0.0, 1.0);
        a.transparency.layers = a.transparency.layers.clamp(0.0, 1.0);
        self.bar.workspaces.shown = self.bar.workspaces.shown.clamp(1, 20);
        self.bar.workspaces.max_window_icons = self.bar.workspaces.max_window_icons.clamp(1, 20);
        self.bar.custom_spacing = if self.bar.custom_spacing.is_finite() {
            self.bar.custom_spacing.clamp(4.0, 100.0)
        } else { 10.0 };
        // Bound repeated separators; every other stored entry keeps its order.
        let mut spacer_count = 0;
        self.bar.entries.retain(|entry| {
            if entry.id == "spacer" { spacer_count += 1; spacer_count <= 8 } else { true }
        });
        // Lists saved before an item existed lack it: it joins, switched off,
        // before the clock (or last), so Settings offers it.
        if !self.bar.entries.iter().any(|e| e.id == "weather") {
            let at = self
                .bar
                .entries
                .iter()
                .position(|e| e.id == "clock")
                .unwrap_or(self.bar.entries.len());
            self.bar.entries.insert(
                at,
                Entry {
                    id: "weather".to_string(),
                    enabled: false,
                },
            );
        }
        // The bar's music item, new: before the tray (or the weather, or
        // the clock), on, since it only shows while something plays.
        if !self.bar.entries.iter().any(|e| e.id == "music") {
            let at = ["tray", "weather", "clock"]
                .iter()
                .find_map(|id| self.bar.entries.iter().position(|e| e.id == *id))
                .unwrap_or(self.bar.entries.len());
            self.bar.entries.insert(
                at,
                Entry {
                    id: "music".to_string(),
                    enabled: true,
                },
            );
        }
        // Version 3: the language indicator became the keyboard switcher,
        // on by default; before, it did nothing and was off.
        if self.version < 3 {
            match self
                .bar
                .status_icons
                .iter_mut()
                .find(|e| e.id == "kbLayout")
            {
                Some(entry) => entry.enabled = true,
                None => self.bar.status_icons.insert(
                    0,
                    Entry {
                        id: "kbLayout".to_string(),
                        enabled: true,
                    },
                ),
            }
        }
        if self.launcher.action_prefix.trim().is_empty() {
            self.launcher.action_prefix = ">".into();
        }
        // Settings clears a shortcut by leaving it empty.
        self.launcher.shortcuts = std::mem::take(&mut self.launcher.shortcuts)
            .into_iter()
            .map(|(id, keys)| (id.trim().to_lowercase(), keys.trim().to_lowercase()))
            .filter(|(id, keys)| !id.is_empty() && !keys.is_empty())
            .collect();
        // Version 4: the control centre, beside the user's picture, took over
        // what the status icons did: only the battery stays in the bar (and
        // the keyboard's language, which is more than an icon).
        if self.version < 4 && self.session.enabled {
            for entry in &mut self.bar.status_icons {
                if !matches!(entry.id.as_str(), "battery" | "kbLayout") {
                    entry.enabled = false;
                }
            }
            match self.bar.entries.iter_mut().find(|e| e.id == "power") {
                Some(entry) => entry.enabled = true,
                None => self.bar.entries.push(Entry {
                    id: "power".to_string(),
                    enabled: true,
                }),
            }
        }
        // 0.1.96 had depth as a style of its own, always without a card and
        // white unless given a colour.
        let desktop = &mut self.desktop;
        for w in desktop
            .widgets
            .iter_mut()
            .chain(desktop.layouts.values_mut().flatten())
            .chain(desktop.themes.iter_mut().flat_map(|t| &mut t.widgets))
        {
            w.date_size = w.date_size.clamp(10.0, 160.0);
            if w.kind == "clock" && w.style == "depth" {
                w.style = "huge".into();
                w.depth = true;
                w.background = "none".into();
                if parse_hex(&w.color).is_none() {
                    w.color = "#ffffff".into();
                }
            }
        }
        self.dashboard.hover_delay_ms = self.dashboard.hover_delay_ms.min(2000);
        self.dashboard.scale = self.dashboard.scale.clamp(0.7, 1.5);
        if !matches!(
            self.dashboard.lyrics_animation.as_str(),
            "beautiful" | "sweep" | "word" | "line" | "fade"
        ) {
            self.dashboard.lyrics_animation = "sweep".into();
        }
        if !matches!(self.osd.side.as_str(), "auto" | "left" | "right") {
            self.osd.side = "auto".into();
        }
        if !matches!(self.osd.position.as_str(), "top" | "center" | "bottom") {
            self.osd.position = "center".into();
        }
        if !matches!(self.dashboard.media_style.as_str(), "front" | "classic") {
            self.dashboard.media_style = "front".into();
        }
        if !matches!(
            self.desktop.hover_effect.as_str(),
            "lift" | "glow" | "tile" | "none"
        ) {
            self.desktop.hover_effect = "lift".into();
        }
        if !matches!(
            self.desktop.icon_size.as_str(),
            "small" | "medium" | "large" | "custom"
        ) {
            self.desktop.icon_size = "medium".into();
        }
        self.desktop.custom_icon_size = self.desktop.custom_icon_size.clamp(16, 64);
        for fence in self.desktop.fences.values_mut() {
            let title = std::mem::take(&mut fence.title);
            fence.set_title(&title);
        }
        if !matches!(self.desktop.arrange.as_str(), "free" | "categories") {
            self.desktop.arrange = "free".into();
        }
        for w in &mut self.desktop.widgets {
            let styles = WIDGET_STYLES
                .iter()
                .find(|(kind, _)| *kind == w.kind)
                .map_or(&[][..], |(_, styles)| *styles);
            if !styles.contains(&w.style.as_str()) {
                w.style = styles.first().copied().unwrap_or_default().into();
            }
            if !matches!(w.color.as_str(), "primary" | "secondary" | "tertiary")
                && parse_hex(&w.color).is_none()
            {
                w.color = "primary".into();
            }
            if !matches!(w.background.as_str(), "glass" | "liquid" | "solid" | "none") {
                w.background = "glass".into();
            }
            let (min_w, min_h) = widget_min_size(&w.kind, &w.style);
            w.width = w.width.clamp(min_w, 2000.0);
            w.height = w.height.clamp(min_h, 2000.0);
            w.x = w.x.clamp(0.0, 0.98);
            w.y = w.y.clamp(0.0, 0.98);
            w.tilt = w.tilt.clamp(-35.0, 35.0);
        }
        let s = &mut self.services;
        s.max_volume = s.max_volume.clamp(0.1, 1.0);
        s.audio_increment = s.audio_increment.clamp(0.01, 0.5);
        s.brightness_increment = s.brightness_increment.clamp(0.01, 0.5);
        self.version = CURRENT_VERSION;
        self
    }
}

/// Existing portable configuration next to an executable.
pub fn adjacent_config(executable: &Path) -> Option<PathBuf> {
    let config = executable.parent()?.join("shell.json");
    config.is_file().then_some(config)
}

/// `%APPDATA%\Norbanner\shell.json`, or `NORBANNER_CONFIG` when set (handy for
/// trying settings without touching the real file).
#[must_use]
pub fn default_path() -> PathBuf {
    env::var_os("NORBANNER_CONFIG")
        .map(PathBuf::from)
        .unwrap_or_else(|| data_dir().join("shell.json"))
}

/// `%APPDATA%\Norbanner`.
#[must_use]
pub fn data_dir() -> PathBuf {
    env::var_os("MEWONS_TEST_PROFILE").map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env::var_os("APPDATA").unwrap_or_default()).join("Norbanner"))
}

/// Reads the configuration; `None` when the file does not exist yet.
pub fn load(path: &Path) -> Result<Option<Config>, ConfigError> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(ConfigError::Io {
                path: path.to_owned(),
                source,
            });
        }
    };
    // Tolerate a byte-order mark left by editors such as Notepad.
    let text = text.trim_start_matches('\u{feff}');
    serde_json::from_str(text)
        .map(|config: Config| Some(config.sanitized()))
        .map_err(|source| ConfigError::Parse {
            path: path.to_owned(),
            source,
        })
}

/// Reads the configuration, falling back to defaults when it is missing or
/// broken (a broken file is reported, never overwritten).
#[must_use]
pub fn load_or_default(path: &Path) -> (Config, Option<ConfigError>) {
    match load(path) {
        Ok(config) => (config.unwrap_or_else(|| Config::first_run().sanitized()), None),
        Err(error) => (Config::default(), Some(error)),
    }
}

pub fn save(path: &Path, config: &Config) -> Result<(), ConfigError> {
    let _lock = lock_for_write(path)?;
    write_config(path, config)
}

/// Reads, edits and writes the configuration under a lock, so Settings and
/// the shell never overwrite each other's changes.
pub fn update(path: &Path, edit: impl FnOnce(Config) -> Config) -> Result<Config, ConfigError> {
    let _lock = lock_for_write(path)?;
    let config = edit(load(path)?.unwrap_or_else(Config::first_run)).sanitized();
    write_config(path, &config)?;
    Ok(config)
}

/// Apply only preferences actually edited by a shell menu or command. A stale
/// shell snapshot must not overwrite independent changes from Settings.
pub fn apply_shell_shared_preferences(saved: &mut Config, before: &Config, edited: &Config) {
    macro_rules! changed {
        ($section:ident, $field:ident) => {
            if before.$section.$field != edited.$section.$field {
                saved.$section.$field = edited.$section.$field.clone();
            }
        };
    }
    changed!(theme, mode);
    changed!(theme, variant);
    changed!(theme, liquid_glass);
    changed!(theme, material);
    changed!(theme, material_transparency);
    changed!(dashboard, lyrics);
    changed!(appearance, neon_frame);
    changed!(desktop, icons);
    changed!(desktop, pinned_apps);
    changed!(desktop, layout_locked);
    changed!(desktop, arrange);
    changed!(bar, entries);
}

/// Merges a JSON patch (as Settings sends it) into the saved configuration.
/// Objects merge recursively; any other value replaces the saved one.
pub fn patch(path: &Path, patch: serde_json::Value) -> Result<Config, ConfigError> {
    let _lock = lock_for_write(path)?;
    let saved = load(path)?.unwrap_or_else(Config::first_run);
    let mut value = serde_json::to_value(saved)?;
    merge(&mut value, patch);
    let config: Config = serde_json::from_value(value).map_err(|source| ConfigError::Parse {
        path: path.to_owned(),
        source,
    })?;
    let config = config.sanitized();
    write_config(path, &config)?;
    Ok(config)
}

fn merge(into: &mut serde_json::Value, from: serde_json::Value) {
    match (into, from) {
        (serde_json::Value::Object(into), serde_json::Value::Object(from)) => {
            for (key, value) in from {
                merge(into.entry(key).or_insert(serde_json::Value::Null), value);
            }
        }
        (into, from) => *into = from,
    }
}

fn lock_for_write(path: &Path) -> Result<File, ConfigError> {
    let io_error = |source| ConfigError::Io {
        path: path.to_owned(),
        source,
    };
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder).map_err(io_error)?;
    }
    // Lock a separate file so the atomic rename cannot replace the lock.
    // Closing the handle releases it, including when a process exits.
    let lock = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path.with_extension("json.lock"))
        .map_err(io_error)?;
    let start = Instant::now();
    loop {
        match lock.try_lock() {
            Ok(()) => return Ok(lock),
            Err(TryLockError::WouldBlock) if start.elapsed() < Duration::from_millis(200) => {
                thread::sleep(Duration::from_millis(4));
            }
            Err(TryLockError::WouldBlock) => {
                return Err(io_error(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "another Norbanner process is saving the configuration",
                )));
            }
            Err(TryLockError::Error(error)) => return Err(io_error(error)),
        }
    }
}

fn write_config(path: &Path, config: &Config) -> Result<(), ConfigError> {
    let io_error = |source| ConfigError::Io {
        path: path.to_owned(),
        source,
    };
    let temporary = path.with_extension("json.tmp");
    fs::write(&temporary, serde_json::to_string_pretty(config)?).map_err(io_error)?;
    fs::rename(&temporary, path).map_err(io_error)
}

/// Parses `#rrggbb` / `rrggbb`.
#[must_use]
pub fn parse_hex(text: &str) -> Option<u32> {
    let hex = text.trim().trim_start_matches('#');
    (hex.len() == 6)
        .then(|| u32::from_str_radix(hex, 16).ok())
        .flatten()
}

#[cfg(test)]
mod tests {
    #[test]
    fn desktop_layout_lock_round_trip_and_independence() {
        let mut config: Config = serde_json::from_str(r#"{"desktop":{"widgets":[{},{}],"fences":{"games":{"locked":true},"other":{}}}}"#).unwrap();
        assert!(!config.desktop.layout_locked);
        assert!(!config.desktop.widget_locked(0));
        config.desktop.widgets[0].locked = true;
        let before = config.clone();
        config.desktop.layout_locked = true;
        let mut saved = before.clone();
        apply_shell_shared_preferences(&mut saved, &before, &config);
        assert!(saved.desktop.widget_locked(0) && saved.desktop.widget_locked(1));
        assert!(saved.desktop.fence_locked("other"));
        let json = serde_json::to_value(saved).unwrap();
        assert_eq!(json["desktop"]["layoutLocked"], true);
        let mut restored: Config = serde_json::from_value(json).unwrap();
        restored.desktop.layout_locked = false;
        assert!(restored.desktop.widget_locked(0));
        assert!(!restored.desktop.widget_locked(1));
        assert!(restored.desktop.fence_locked("games"));
        assert!(!restored.desktop.fence_locked("other"));
    }

    #[test]
    fn global_material_migrates_and_preserves_widget_overrides() {
        let mut config = serde_json::from_str::<Config>(r#"{"theme":{"liquidGlass":true,"glassTint":0.0,"glassFrame":"clear"}}"#).unwrap().sanitized();
        assert_eq!(config.theme.selected_material(), SystemMaterial::Liquid);
        assert_eq!(config.theme.material_transparency, MATERIAL_REFERENCE);
        let mut widget = Widget::default();
        assert_eq!(widget.effective_material_background(config.effective_material()), "liquid");
        config.theme.select_material(SystemMaterial::Solid);
        assert_eq!(widget.effective_material_background(config.effective_material()), "solid");
        widget.set_background_choice("liquid");
        assert_eq!(widget.effective_material_background(config.effective_material()), "liquid");
        config.theme.select_material(SystemMaterial::Glass);
        config.theme.material_transparency = 0.0;
        assert_eq!(config.effective_material(), SystemMaterial::Solid);
        config.theme.material_transparency = 0.75;
        assert_eq!(config.effective_material(), SystemMaterial::Glass);
        config.appearance.performance = "max".into();
        assert_eq!(config.effective_material(), SystemMaterial::Solid);
        assert_eq!(config.theme.selected_material(), SystemMaterial::Glass);
        assert_eq!(material_fill(0.75), 0.0);
        assert_eq!(material_fill(0.0), 1.0);
        assert_eq!(material_strength(0.75), 1.0);
        assert!(frosted_material_tint(1.0) < frosted_material_tint(0.75));
        assert!((frosted_material_tint(0.75) - 0.45).abs() < 0.001);
        let saved = serde_json::to_string(&config).unwrap();
        assert_eq!(serde_json::from_str::<Config>(&saved).unwrap().sanitized(), config);
    }
    #[test]
    fn global_material_shared_save_keeps_independent_transparency() {
        let before = Config::default().sanitized();
        let mut edited = before.clone();
        edited.theme.select_material(SystemMaterial::Liquid);
        let mut saved = before.clone();
        saved.theme.material_transparency = 0.91;
        apply_shell_shared_preferences(&mut saved, &before, &edited);
        assert_eq!(saved.theme.selected_material(), SystemMaterial::Liquid);
        assert_eq!(saved.theme.material_transparency, 0.91);
    }

    #[test]
    fn shell_shared_preferences_keep_independent_settings_changes() {
        let before = Config::default();
        let mut saved = before.clone();
        saved.theme.glass_tint = 0.67;
        saved.theme.frame_transparency = 0.24;
        saved.theme.music_palette = true;
        saved.theme.mode = Mode::Light;
        saved.appearance.neon_frame = !before.appearance.neon_frame;
        saved.dashboard.lyrics = !before.dashboard.lyrics;
        saved.desktop.arrange = "categories".into();
        saved.bar.entries.reverse();
        let mut edited = before.clone();
        edited.theme.liquid_glass = !before.theme.liquid_glass;
        edited.desktop.icons = !before.desktop.icons;
        let mut expected = saved.clone();
        expected.theme.liquid_glass = edited.theme.liquid_glass;
        expected.desktop.icons = edited.desktop.icons;
        apply_shell_shared_preferences(&mut saved, &before, &edited);
        assert_eq!(saved, expected);
        let mut edited = before.clone();
        edited.dashboard.lyrics = !before.dashboard.lyrics;
        edited.theme.mode = Mode::Light;
        edited.appearance.neon_frame = !before.appearance.neon_frame;
        edited.desktop.arrange = "categories".into();
        edited.bar.entries.reverse();
        let mut fresh = before.clone();
        apply_shell_shared_preferences(&mut fresh, &before, &edited);
        assert_eq!(fresh, edited);
    }

    #[test]
    fn mascot_lifecycle_preferences_are_independent_of_legacy_arcade_flags() {
        let legacy: Config = serde_json::from_str(r#"{"appearance":{"startupAnimation":false,"shutdownAnimation":false}}"#).unwrap();
        assert!(legacy.appearance.mascot_startup_animation);
        assert!(legacy.appearance.mascot_exit_animation);
        let disabled: Config = serde_json::from_str(r#"{"appearance":{"mascotStartupAnimation":false,"mascotExitAnimation":false}}"#).unwrap();
        assert!(!disabled.appearance.mascot_startup_animation);
        assert!(!disabled.appearance.mascot_exit_animation);
    }
    #[test]
    fn shortcuts_are_tidied_and_empty_ones_dropped() {
        let mut config = Config::default();
        for (id, keys) in [(" Wallpaper", "Ctrl+Shift+W "), ("next", ""), ("", "f8")] {
            config.launcher.shortcuts.insert(id.into(), keys.into());
        }
        let shortcuts = config.sanitized().launcher.shortcuts;
        assert_eq!(shortcuts.len(), 1);
        assert_eq!(shortcuts["wallpaper"], "ctrl+shift+w");
    }

    #[test]
    fn apps_and_name_swap_both_ways() {
        let mut entries = super::Bar::default().entries;
        let ids = |e: &[super::Entry]| e.iter().map(|e| e.id.clone()).collect::<Vec<_>>();
        let before = ids(&entries);
        assert!(super::swap_apps_and_name(&mut entries));
        let after = ids(&entries);
        let at = |v: &[String], id: &str| v.iter().position(|x| x == id);
        assert_eq!(at(&after, "activeWindow"), at(&before, "workspaces"));
        assert_eq!(at(&after, "workspaces"), at(&before, "activeWindow"));
        assert!(super::swap_apps_and_name(&mut entries));
        assert_eq!(ids(&entries), before);
        let mut none: Vec<super::Entry> = Vec::new();
        assert!(!super::swap_apps_and_name(&mut none));
    }

    use super::*;

    #[test]
    fn the_depth_style_becomes_the_switch() -> Result<(), serde_json::Error> {
        let config: Config = serde_json::from_str(
            r#"{"desktop":{"widgets":[{"kind":"clock","style":"depth","width":500}],
                "layouts":{"1x1":[{"kind":"clock","style":"depth"}]}}}"#,
        )?;
        let config = config.sanitized();
        for w in [
            &config.desktop.widgets[0],
            &config.desktop.layouts["1x1"][0],
        ] {
            assert!(w.in_depth());
            assert_eq!((w.style.as_str(), w.background.as_str()), ("huge", "none"));
        }
        assert_eq!(config.desktop.widgets[0].width, 500.0);
        Ok(())
    }

    #[test]
    fn mewons_first_run_minimal_desktop_and_virtual_pins() {
        let config = Config::first_run().sanitized();
        assert_eq!(config.bar.side, Side::Bottom);
        assert!(config.appearance.neon_frame && config.theme.music_palette);
        assert_eq!(config.osd.side, "left");
        assert_eq!(config.bar.distribution, BarDistribution::Balanced);
        assert!(config.bar.centered && config.bar.floating_desktop);
        assert_eq!(config.theme.selected_material(), SystemMaterial::Liquid);
        assert_eq!(config.theme.material_transparency, MEWONS_INITIAL_TRANSPARENCY);
        assert_eq!(config.border.thickness, 0.0);
        assert!(!config.desktop.icons && !config.desktop.wallpaper);
        assert!(config.desktop.wallpaper_path.is_empty());
        assert_eq!(config.desktop.arrange, "free");
        assert_eq!(config.desktop.widgets.len(), 4);
        assert!(config.desktop.widgets.iter().all(|w| w.background_follows_theme && w.kind != "lyrics"));
        let mut existing = config;
        existing.desktop.wallpaper_path = "local.jpg".into();
        existing.desktop.wallpaper = true;
        existing.desktop.pinned_apps.push(DesktopPin { id: "example.exe".into(), name: "Example".into() });
        existing.apply_mewons_layout();
        assert!(existing.desktop.wallpaper);
        assert_eq!(existing.desktop.wallpaper_path, "local.jpg");
        let reloaded: Config = serde_json::from_value(serde_json::to_value(&existing).unwrap()).unwrap();
        assert_eq!(reloaded.desktop.pinned_apps, existing.desktop.pinned_apps);
        assert_eq!(desktop_pin_target("mewons-desktop-pin:example.exe"), Some("example.exe"));
        assert_eq!(desktop_pin_target("example.exe"), None);
    }

    #[test]
    fn classic_desktop_remains_the_legacy_default() {
        let config = Config::default().sanitized();
        let classic = classic_desktop_theme();
        assert_eq!(config.desktop.widgets, classic.widgets);
        assert_eq!(config.desktop.arrange, "categories");
        assert_eq!(config.desktop.hover_effect, "glow");
        assert_eq!(classic.widgets.len(), 5);
        assert_eq!(classic.widgets[0].tilt_y, -22.0);
        assert!(classic.widgets.iter().all(|w| w.text.is_empty() && w.note == 0));
        assert!(config.desktop.themes.is_empty());
    }

    #[test]
    fn classic_desktop_preserves_existing_config() -> Result<(), serde_json::Error> {
        let existing: Config = serde_json::from_str(
            r#"{"desktop":{"arrange":"free","hoverEffect":"tile","widgets":[],"liveWallpaper":"local.mp4","themes":[{"name":"Custom","widgets":[]}]}}"#,
        )?;
        assert!(existing.desktop.widgets.is_empty());
        assert_eq!(existing.desktop.arrange, "free");
        assert_eq!(existing.desktop.hover_effect, "tile");
        assert_eq!(existing.desktop.themes[0].name, "Custom");
        let partial: Config = serde_json::from_str(r#"{"desktop":{"enabled":false}}"#)?;
        assert!(!partial.desktop.enabled);
        assert_eq!(partial.desktop.widgets.len(), 2);
        assert_eq!(partial.desktop.arrange, "free");
        assert_eq!(partial.desktop.hover_effect, "lift");
        Ok(())
    }

    #[test]
    fn every_style_is_designed_at_least_at_its_minimum() {
        for (kind, styles) in WIDGET_STYLES {
            for style in *styles {
                let (w, h) = widget_size(kind, style);
                let (min_w, min_h) = widget_min_size(kind, style);
                assert!(w >= min_w && h >= min_h, "{kind}/{style}");
            }
        }
    }

    #[test]
    fn dashboard_hover_delay_defaults_and_clamps() -> Result<(), serde_json::Error> {
        let old: Config = serde_json::from_str(r#"{"dashboard":{"showOnHover":true}}"#)?;
        assert_eq!(old.dashboard.hover_delay_ms, 400);
        let immediate: Config = serde_json::from_str(r#"{"dashboard":{"hoverDelayMs":0}}"#)?;
        assert_eq!(immediate.sanitized().dashboard.hover_delay_ms, 0);
        let long: Config = serde_json::from_str(r#"{"dashboard":{"hoverDelayMs":9999}}"#)?;
        assert_eq!(long.sanitized().dashboard.hover_delay_ms, 2000);
        Ok(())
    }

    #[test]
    fn capture_visibility_defaults_and_preserves_opt_out() -> Result<(), serde_json::Error> {
        let old: Config = serde_json::from_str(r#"{"border":{"thickness":2}}"#)?;
        assert!(old.border.keep_during_capture);
        let disabled: Config = serde_json::from_str(r#"{"border":{"keepDuringCapture":false}}"#)?;
        let disabled = disabled.sanitized();
        assert!(!disabled.border.keep_during_capture);
        assert_eq!(serde_json::to_value(disabled)?.get("border").and_then(|v| v.get("keepDuringCapture")).and_then(|v| v.as_bool()), Some(false));
        Ok(())
    }

    #[test]
    fn partial_files_take_defaults() -> Result<(), serde_json::Error> {
        let config: Config = serde_json::from_str(
            r#"{"border":{"thickness":14},"bar":{"clock":{"showDate":true}}}"#,
        )?;
        assert_eq!(config.border.thickness, 14.0);
        assert_eq!(config.border.rounding, 25.0);
        assert!(config.bar.clock.show_date);
        assert!(config.bar.clock.show_icon);
        assert_eq!(config.desktop.icon_size, "medium");
        assert_eq!(config.desktop.icon_size_px(), 46);
        assert_eq!(config.bar.entries.len(), 11);
        assert_eq!(config.dashboard.sections.len(), 5);
        assert!(!config.dashboard.sections.iter().any(|id| id == "terminal"));
        Ok(())
    }

    #[test]
    fn custom_desktop_icon_size_is_clamped_to_supported_range() {
        let mut config = Config::default();
        config.desktop.icon_size = "custom".into();
        config.desktop.custom_icon_size = 100;

        let config = config.sanitized();

        assert_eq!(config.desktop.icon_size_px(), 64);
    }

    #[test]
    fn desktop_icon_presets_resolve_to_their_sizes() {
        let small = Desktop {
            icon_size: "small".into(),
            ..Desktop::default()
        };
        assert_eq!(small.icon_size_px(), 32);
        let large = Desktop {
            icon_size: "large".into(),
            ..Desktop::default()
        };
        assert_eq!(large.icon_size_px(), 64);
    }

    #[test]
    fn unknown_desktop_icon_size_uses_the_legacy_medium_size() {
        let mut config = Config::default();
        config.desktop.icon_size = "unknown".into();
        config.desktop.custom_icon_size = 4;

        let config = config.sanitized();

        assert_eq!(config.desktop.icon_size, "medium");
        assert_eq!(config.desktop.icon_size_px(), 46);
        assert_eq!(config.desktop.custom_icon_size, 16);
    }

    #[test]
    fn old_bar_lists_gain_the_weather_item() -> Result<(), serde_json::Error> {
        let config: Config = serde_json::from_str(
            r#"{"bar":{"entries":[{"id":"logo"},{"id":"clock"},{"id":"power","enabled":false}]}}"#,
        )?;
        let mut config = config.sanitized();
        let ids: Vec<&str> = config.bar.entries.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, ["logo", "music", "weather", "clock", "power"]);
        assert!(config.bar.entries[1].enabled);
        assert!(!config.bar.entries[2].enabled);
        // Once there, it stays where the user put it.
        config.bar.entries.swap(2, 0);
        let config = config.sanitized();
        assert_eq!(config.bar.entries.len(), 5);
        assert_eq!(config.bar.entries[0].id, "weather");
        Ok(())
    }

    #[test]
    fn round_trips() -> Result<(), serde_json::Error> {
        let config = Config::default();
        let back: Config = serde_json::from_str(&serde_json::to_string(&config)?)?;
        assert_eq!(back, config);
        Ok(())
    }

    #[test]
    fn custom_desktop_icon_size_round_trips_through_shell_json() -> Result<(), serde_json::Error> {
        let mut config = Config::default();
        config.desktop.icon_size = "custom".into();
        config.desktop.custom_icon_size = 37;

        let saved = serde_json::to_value(&config)?;
        assert_eq!(saved["desktop"]["iconSize"], "custom");
        assert_eq!(saved["desktop"]["customIconSize"], 37);
        let loaded: Config = serde_json::from_value(saved)?;
        assert_eq!(loaded.desktop, config.desktop);
        Ok(())
    }

    #[test]
    fn music_palette_is_opt_in_and_preserves_the_base_source() {
        let mut theme: ThemeConfig = serde_json::from_str("{}").unwrap();
        assert!(!theme.music_palette);
        theme.music_palette = true;
        theme.source = SchemeSource::Custom;
        theme.source_color = "#ff7799".into();
        let restored: ThemeConfig = serde_json::from_value(serde_json::to_value(&theme).unwrap()).unwrap();
        assert!(restored.music_palette);
        assert_eq!(restored.source, SchemeSource::Custom);
        assert_eq!(restored.source_color, "#ff7799");
    }

    #[test]
    fn borderless_mode_keeps_zero_and_one_pixel_thickness() {
        let mut config = Config::default();
        config.border.thickness = 0.0;
        assert_eq!(config.clone().sanitized().border.thickness, 0.0);
        config.border.thickness = 1.0;
        assert_eq!(config.clone().sanitized().border.thickness, 1.0);
        config.border.thickness = -5.0;
        assert_eq!(config.sanitized().border.thickness, 0.0);
    }

    #[test]
    fn sanitizes_out_of_range_values() {
        let mut config = Config::default();
        config.border.thickness = 500.0;
        config.appearance.anim_scale = -1.0;
        config.dashboard.scale = 9.0;
        config.dashboard.lyrics_animation = "spin".into();
        config.appearance.neon_speed = 99.0;
        config.appearance.neon_width = 0.0;
        config.appearance.neon_height = 99.0;
        config.appearance.neon_expand = -2.0;
        config.appearance.neon_intensity = 99.0;
        let config = config.sanitized();
        assert_eq!(config.border.thickness, 60.0);
        assert_eq!(config.appearance.anim_scale, 0.0);
        assert_eq!(config.dashboard.scale, 1.5);
        assert_eq!(config.dashboard.lyrics_animation, "sweep");
        assert_eq!(config.appearance.neon_speed, 4.0);
        assert_eq!(config.appearance.neon_width, 0.25);
        assert_eq!(config.appearance.neon_height, 4.0);
        assert_eq!(config.appearance.neon_expand, 0.0);
        assert_eq!(config.appearance.neon_intensity, 2.0);
    }

    #[test]
    fn the_keyboard_switcher_turns_on_once() {
        let off = |version| {
            let mut config = Config {
                version,
                ..Config::default()
            };
            for entry in &mut config.bar.status_icons {
                entry.enabled = false;
            }
            config.sanitized()
        };
        // Saved by an older version: on, and saved as this one.
        let config = off(2);
        assert!(config.keyboard_switcher());
        assert_eq!(config.version, CURRENT_VERSION);
        // Turned off by the user since: it stays off.
        assert!(!off(CURRENT_VERSION).keyboard_switcher());
    }

    #[test]
    fn the_control_centre_takes_the_status_icons_once() {
        let saved = |version, session: bool| {
            let mut config = Config {
                version,
                ..Config::default()
            };
            config.session.enabled = session;
            for entry in &mut config.bar.status_icons {
                entry.enabled = true;
            }
            for entry in &mut config.bar.entries {
                entry.enabled = entry.id != "power";
            }
            config.sanitized()
        };
        let on = |config: &Config| {
            let icons = config.bar.status_icons.iter().filter(|e| e.enabled);
            icons.map(|e| e.id.clone()).collect::<Vec<_>>()
        };
        let power = |config: &Config| {
            let mut entries = config.bar.entries.iter();
            entries.any(|e| e.id == "power" && e.enabled)
        };
        let config = saved(3, true);
        assert_eq!(on(&config), ["kbLayout", "battery"]);
        assert!(power(&config));
        // Brought back by the user since: they stay. And without the control
        // centre they are the only way to the Wi-Fi.
        assert_eq!(on(&saved(CURRENT_VERSION, true)).len(), 7);
        let without = saved(3, false);
        assert_eq!(on(&without).len(), 7);
        assert!(!power(&without));
    }

    #[test]
    fn patch_merges_nested_objects() -> Result<(), ConfigError> {
        let dir = env::temp_dir().join(format!("norbanner-config-test-{}", std::process::id()));
        let path = dir.join("shell.json");
        let _ = fs::remove_file(&path);
        save(&path, &Config::default())?;
        let config = patch(
            &path,
            serde_json::json!({"bar": {"clock": {"showSeconds": true}}}),
        )?;
        assert!(config.bar.clock.show_seconds);
        assert!(config.bar.clock.show_icon);
        assert!(config.bar.persistent);
        let _ = fs::remove_dir_all(dir);
        Ok(())
    }

    #[test]
    fn wallpaper_original_ignores_legacy_video_without_changing_other_preferences() {
        let config: Config = serde_json::from_value(serde_json::json!({"desktop":{"liveWallpaper":"original.mp4","liveWallpaperQuality":"balanced","wallpaper":false}})).unwrap();
        assert!(!config.desktop.wallpaper);
        let saved = serde_json::to_value(config).unwrap();
        assert!(saved["desktop"].get("liveWallpaper").is_none());
        assert!(saved["desktop"].get("liveWallpaperQuality").is_none());
    }

    #[test]
    fn smart_launcher_icons_default_to_off_and_round_trip() {
        let old: Config = serde_json::from_str(r#"{"launcher":{"enabled":true}}"#).unwrap();
        assert!(!old.launcher.smart_icons);
        let enabled: Config = serde_json::from_str(r#"{"launcher":{"smartIcons":true}}"#).unwrap();
        assert!(enabled.launcher.smart_icons);
        assert_eq!(serde_json::to_value(&enabled).unwrap()["launcher"]["smartIcons"], true);
        let restored: Config = serde_json::from_value(serde_json::to_value(enabled).unwrap()).unwrap();
        assert!(restored.launcher.smart_icons);
    }

    #[test]
    fn bar_logo_color_config_round_trip() {
        let old: Config = serde_json::from_value(serde_json::json!({"bar": {"logo": "custom.png"}})).unwrap();
        assert_eq!(old.bar.logo_color_mode, BarLogoColorMode::Adaptive);
        assert_eq!(old.bar.logo_color, "#ffffff");
        for (name, mode) in [("adaptive", BarLogoColorMode::Adaptive), ("white", BarLogoColorMode::White), ("custom", BarLogoColorMode::Custom), ("original", BarLogoColorMode::Original)] {
            let config: Config = serde_json::from_value(serde_json::json!({"bar": {"logoColorMode": name, "logoColor": "#ffcf24"}})).unwrap();
            assert_eq!(config.bar.logo_color_mode, mode);
            assert_eq!(serde_json::to_value(config).unwrap()["bar"]["logoColorMode"], name);
        }
        let invalid: Config = serde_json::from_value(serde_json::json!({"bar": {"logoColor": "invalid"}})).unwrap();
        assert_eq!(invalid.sanitized().bar.logo_color, "#ffffff");
    }

    #[test]
    fn bar_logo_kind_preserves_legacy_paths_and_switches() {
        let default: Config = serde_json::from_value(serde_json::json!({})).unwrap();
        assert_eq!(default.bar.effective_logo_kind(), BarLogoKind::Mewon);
        let legacy: Config = serde_json::from_value(serde_json::json!({"bar": {"logo": "custom.png"}})).unwrap();
        assert_eq!(legacy.bar.effective_logo_kind(), BarLogoKind::Custom);
        for (name, kind) in [
            ("mewon", BarLogoKind::Mewon),
            ("windows", BarLogoKind::Windows),
            ("custom", BarLogoKind::Custom),
        ] {
            let config: Config = serde_json::from_value(serde_json::json!({"bar": {"logoKind": name, "logo": "custom.png"}})).unwrap();
            assert_eq!(config.bar.effective_logo_kind(), kind);
            assert_eq!(config.bar.logo, "custom.png");
            let saved = serde_json::to_value(config).unwrap();
            assert_eq!(saved["bar"]["logoKind"], name);
            assert_eq!(saved["bar"]["logo"], "custom.png");
        }
    }

    #[test]
    fn bar_logo_size_config_round_trip() {
        let old: Config = serde_json::from_value(serde_json::json!({"bar": {"logo": "custom.png"}})).unwrap();
        assert_eq!(old.bar.logo_size, BarLogoSize::Medium);
        for (name, size) in [("small", BarLogoSize::Small), ("medium", BarLogoSize::Medium), ("large", BarLogoSize::Large)] {
            let config: Config = serde_json::from_value(serde_json::json!({"bar": {"logoSize": name, "logo": "custom.png"}})).unwrap();
            assert_eq!(config.bar.logo_size, size);
            assert_eq!(config.bar.logo, "custom.png");
            assert_eq!(serde_json::to_value(config).unwrap()["bar"]["logoSize"], name);
        }
    }

    #[test]
    fn desktop_category_polish_config_round_trip() {
        let mut old: Config = serde_json::from_value(serde_json::json!({
            "desktop": {"fences": {"games": {"collapsed": true, "columns": 3}}}
        })).unwrap();
        assert_eq!(old.bar.app_icon_size, BarAppIconSize::Medium);
        let group = old.desktop.fences.get_mut("games").unwrap();
        assert!(group.title.is_empty());
        group.set_title("  Mis juegos  ");
        assert!(group.collapsed);
        assert_eq!(group.columns, 3);
        old.bar.app_icon_size = BarAppIconSize::Large;
        let json = serde_json::to_value(old).unwrap();
        assert_eq!(json["bar"]["appIconSize"], "large");
        assert_eq!(json["desktop"]["fences"]["games"]["title"], "Mis juegos");
        let saved: Config = serde_json::from_value(json).unwrap();
        assert_eq!(saved.desktop.fences["games"].title, "Mis juegos");
        let mut title = FenceSetting::default();
        title.set_title(&"é".repeat(80));
        assert_eq!(title.title.chars().count(), 48);
        title.set_title("   ");
        assert!(title.title.is_empty());
    }

    #[test]
    fn floating_bar_config_round_trip() {
        let old: Config = serde_json::from_value(serde_json::json!({"bar": {"centered": true}})).unwrap();
        assert!(!old.bar.floating_desktop);
        assert!(old.bar.centered);
        let enabled: Config = serde_json::from_value(serde_json::json!({"bar": {"floatingDesktop": true}})).unwrap();
        assert!(enabled.bar.floating_desktop);
        assert_eq!(serde_json::to_value(enabled).unwrap()["bar"]["floatingDesktop"], true);
    }

    #[test]
    fn floating_bar_toggle_does_not_change_taskbar_or_reservation() -> Result<(), ConfigError> {
        let dir = env::temp_dir().join(format!("norbanner-floating-independence-{}", std::process::id()));
        let path = dir.join("shell.json");
        for replace_taskbar in [true, false] {
            let mut initial = Config::default();
            initial.general.replace_taskbar = replace_taskbar;
            initial.general.reserve_space = true;
            save(&path, &initial)?;
            for floating in [true, false] {
                let loaded = patch(&path, serde_json::json!({"bar": {"floatingDesktop": floating}}))?;
                assert_eq!(loaded.bar.floating_desktop, floating);
                assert_eq!(loaded.general.replace_taskbar, replace_taskbar);
                assert!(loaded.general.reserve_space);
            }
        }
        let _ = fs::remove_dir_all(dir);
        Ok(())
    }

    #[test]
    fn patch_changes_the_bar_side_without_losing_the_rest() -> Result<(), ConfigError> {
        let dir =
            env::temp_dir().join(format!("norbanner-config-side-test-{}", std::process::id()));
        let path = dir.join("shell.json");
        let _ = fs::remove_file(&path);
        save(&path, &Config::default())?;
        let config = patch(&path, serde_json::json!({"bar": {"side": "bottom"}}))?;
        assert_eq!(config.bar.side, Side::Bottom);
        assert!(config.bar.persistent);
        let _ = fs::remove_dir_all(dir);
        Ok(())
    }

    #[test]
    fn parses_hex() {
        assert_eq!(parse_hex("#9ccbfb"), Some(0x9ccbfb));
        assert_eq!(parse_hex("zz"), None);
    }
}

#[cfg(test)]
#[test]
fn osd_side_defaults_and_preserves_valid_preferences() {
    let mut config = Config::default();
    let mut old = serde_json::to_value(&config).unwrap();
    old["osd"].as_object_mut().unwrap().remove("side");
    let loaded: Config = serde_json::from_value(old).unwrap();
    assert_eq!(loaded.osd.side, "auto");
    config.osd.side = "left".into();
    assert_eq!(config.clone().sanitized().osd.side, "left");
    config.osd.side = "invalid".into();
    assert_eq!(config.sanitized().osd.side, "auto");
}

#[cfg(test)]
mod wallpaper_clean_profile_tests {
    use super::*;
    #[test]
    fn wallpaper_clean_profile_never_restores_unselected_wallpaper() {
        let mut config = Config::default();
        assert!(!config.desktop.wallpaper);
        config.desktop.wallpaper = true;
        assert!(!config.clone().sanitized().desktop.wallpaper);
        config.desktop.wallpaper_path = "C:/walls/example.jpg".into();
        assert!(config.sanitized().desktop.wallpaper);
    }
}
