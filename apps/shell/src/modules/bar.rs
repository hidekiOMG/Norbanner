//! The vertical bar on the left edge.
//!
//! Its look is Norbanner's own: a gradient logo and a compact system control
//! group; workspaces are numbered orbs, the current one glowing
//! in the wallpaper's colours, each with tiles for the apps on it; a record
//! disc for what is playing, with its progress ring; large gradient clock
//! digits; and a battery drawn as a capsule of liquid. Everything takes its
//! colours from the Material You scheme.

use std::{
    cell::RefCell,
    sync::{Arc, atomic::{AtomicU64, Ordering}},
    time::Instant,
};

use norbanner_core::{
    anim::{Anim, Curve},
    geom::Rect,
    sdf::Blob,
};
use norbanner_config::BarLogoColorMode;
use norbanner_shell::{icons::IconImage, status::Network};
use norbanner_theme::Color;

use crate::{
    actions::Action,
    icons,
    layout::{self, Item, Justify},
    render::paint::TextStyle,
    state::{DesktopApp, image_key},
    ui::Ui,
};

/// Per-screen bar state that outlives a frame.
pub struct BarState {
    /// Where the active app's selector sits, relative to the workspace
    /// island; it slides between tiles.
    selector: Anim,
    selector_shown: bool,
    /// The current workspace's app tiles last frame, for the windows panel.
    pub app_tiles: Vec<(Rect, DesktopApp)>,
    /// The tray button last frame, for the background apps bubble.
    pub tray: Option<Rect>,
    /// The network icon last frame, for the Wi-Fi panel.
    pub network: Option<Rect>,
    /// The Bluetooth icon last frame, for the Bluetooth panel.
    pub bluetooth: Option<Rect>,
    /// The keyboard language last frame, for its bubble.
    pub keyboard: Option<Rect>,
    /// The battery icon last frame, for the battery panel.
    pub battery: Option<Rect>,
    /// The unified system control capsule last frame, for the session bubble.
    pub power: Option<Rect>,
    /// The app folders' tiles last frame (with each folder's place), and
    /// the + that makes one.
    pub folder_tiles: Vec<(Rect, usize)>,
    pub add_folder: Option<Rect>,
    /// The folder whose bubble is open (or closing), or [`MORE`].
    pub folder_open: Option<usize>,
    /// The apps there was no room for, each with its desktop: the [`MORE`]
    /// bubble shows them.
    pub hidden: Vec<(usize, DesktopApp)>,
    /// Rounded desktop bar's actual visible and interactive bounds.
    pub floating_rect: Option<Rect>,
    pub floating_radius: f32,
    /// Real Mewon artwork destination and cache generation from this draw.
    pub(crate) logo_anchor: Option<LogoAnchor>,
}

/// The place, among the app folders', of the button that shows the apps the
/// bar has no room for.
pub const MORE: usize = usize::MAX;

/// Each desktop's apps as this bar shows them.
type Apps = [Vec<DesktopApp>];

impl Default for BarState {
    fn default() -> Self {
        Self {
            selector: Anim::new(0.0),
            selector_shown: false,
            app_tiles: Vec::new(),
            tray: None,
            network: None,
            bluetooth: None,
            keyboard: None,
            battery: None,
            power: None,
            folder_tiles: Vec::new(),
            add_folder: None,
            folder_open: None,
            hidden: Vec::new(),
            floating_rect: None,
            floating_radius: 0.0,
            logo_anchor: None,
        }
    }
}

impl BarState {
    pub fn animating(&self, now: Instant) -> bool {
        self.selector.animating(now)
    }
}

/// The bar's full width for these tokens and border.
pub fn width(ui_inner: f32, border: f32, padding_small: f32) -> f32 {
    ui_inner + padding_small.max(border) * 2.0
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Entry {
    Logo,
    Workspaces,
    Spacer,
    ActiveWindow,
    Tray,
    Weather,
    Clock,
    StatusIcons,
    /// Legacy status and power entries share one capsule.
    GroupedStatus,
    Power,
    Music,
}

fn entry(id: &str) -> Option<Entry> {
    Some(match id {
        "logo" => Entry::Logo,
        "workspaces" => Entry::Workspaces,
        "spacer" => Entry::Spacer,
        "activeWindow" => Entry::ActiveWindow,
        "tray" => Entry::Tray,
        "weather" => Entry::Weather,
        "clock" => Entry::Clock,
        "statusIcons" => Entry::StatusIcons,
        "power" => Entry::Power,
        "music" => Entry::Music,
        _ => return None,
    })
}

/// Keep the saved order and visibility switches. When both entries are
/// enabled, use the status entry's position and omit the separate power orb.
fn group_control_entries(entries: Vec<Entry>, centre_enabled: bool) -> Vec<Entry> {
    let merge = centre_enabled && entries.contains(&Entry::Power)
        && entries.contains(&Entry::StatusIcons);
    let mut grouped = false;
    let mut standalone = false;
    entries.into_iter().filter_map(|entry| match entry {
        Entry::Power if !centre_enabled || merge => None,
        Entry::Power if standalone => None,
        Entry::Power => { standalone = true; Some(Entry::Power) }
        Entry::StatusIcons if merge && grouped => None,
        Entry::StatusIcons if merge => { grouped = true; Some(Entry::GroupedStatus) }
        _ => Some(entry),
    }).collect()
}

/// Responsive fit: first make optional content compact; then send excess
/// apps to the existing overflow gallery. The tray and main controls stay.
#[derive(Clone, Copy, Debug)]
struct Fit {
    max_tiles: usize,
    no_tray: bool,
    no_weekday: bool,
    compact_music: bool,
    compact_gaps: bool,
}

impl Fit {
    fn levels(max_tiles: usize) -> Vec<Self> {
        let full = Self { max_tiles, no_tray: false, no_weekday: false,
            compact_music: false, compact_gaps: false };
        let tight = Self { no_weekday: true, compact_music: true,
            compact_gaps: true, ..full };
        let mut levels = vec![full, tight];
        for tiles in (0..max_tiles).rev() {
            levels.push(Self { max_tiles: tiles, ..tight });
        }
        levels
    }
}

/// Gaps are intentionally bounded in narrow layouts, including custom gaps.
fn bar_spacing(config: &norbanner_config::Config, t: &crate::tokens::Tokens, fit: Fit) -> f32 {
    use norbanner_config::BarDistribution::*;
    let scale = t.bar_inner / 44.0;
    let normal = match config.bar.distribution {
        Compact => t.spacing.medium * 0.65,
        Balanced => t.spacing.medium,
        Custom => config.bar.custom_spacing.min(24.0) * scale,
    };
    if fit.compact_gaps { normal.min(4.0 * scale) } else { normal }
}

/// Above the original 24px range, expand towards a screen-relative width.
/// Preserve the compact fit and actual item sizes on crowded displays.
fn expanded_custom_gap(config: &norbanner_config::Config, fit: Fit, items: &[Item], available: f32, base: f32) -> f32 {
    if config.bar.distribution != norbanner_config::BarDistribution::Custom || fit.compact_gaps {
        return base;
    }
    let fraction = ((config.bar.custom_spacing - 24.0) / 76.0).clamp(0.0, 1.0);
    let gaps = items.iter().filter(|item| item.shown()).count().saturating_sub(1);
    if fraction <= 0.0 || gaps == 0 { return base; }
    let fixed = layout::needed(items, 0.0);
    // Padding and capsule ends are added outside the item run. At maximum
    // extension we retain a small, resolution-independent margin.
    let wide = ((available * 0.94 - fixed) / gaps as f32).max(base);
    base + (wide - base) * fraction
}

/// The two accent colours every gradient runs between.
fn accents(ui: &Ui) -> (Color, Color) {
    (ui.pal.primary, ui.pal.tertiary)
}

/// The bar's long axis: vertical on the left and right edges, horizontal on
/// the top and bottom ones.
use layout::Axis as Along;

/// A capsule around the occupied slots, not the transparent edge strip.
fn floating_bar_rect(bar: Rect, slots: &[Option<(f32, f32)>]) -> Option<Rect> {
    let along = Along::of(bar);
    let (start, span) = along.span(bar);
    let (cross, thickness) = along.cross(bar);
    let inset = (thickness * 0.065).clamp(2.0, 5.0);
    let cap = (thickness - 2.0 * inset) / 2.0;
    if cap <= 0.0 || span <= 2.0 * inset {
        return None;
    }
    let mut occupied = slots.iter().flatten().filter(|slot| slot.1 > 0.0);
    let first = occupied.next()?;
    let (lo, hi) = occupied.fold((first.0, first.0 + first.1), |(lo, hi), &(pos, len)| {
        (lo.min(pos), hi.max(pos + len))
    });
    let lo = (lo - cap).max(start + inset);
    let hi = (hi + cap).min(start + span - inset);
    (hi > lo).then(|| along.rect((lo, hi - lo), (cross + inset, thickness - 2.0 * inset)))
}

pub fn floating_bar_contains(rect: Rect, x: f32, y: f32) -> bool {
    norbanner_core::sdf::rounded_box(x, y, &rect, rect.w.min(rect.h) / 2.0) <= 0.0
}

/// One outline, not two overlaid panels: its long sides contract towards
/// the occupied items while its corners round and its outer margins grow.
fn floating_bar_shape(strip: Rect, pill: Rect, progress: f32) -> Blob {
    let t = progress.clamp(0.0, 1.0);
    let lerp = |a: f32, b: f32| if t == 0.0 { a } else if t == 1.0 { b } else { a + (b - a) * t };
    Blob {
        rect: Rect::new(lerp(strip.x, pill.x), lerp(strip.y, pill.y),
            lerp(strip.w, pill.w), lerp(strip.h, pill.h)),
        radius: pill.w.min(pill.h) / 2.0 * t,
    }
}

/// The normal strip is part of an infinite outer frame. Extend just its
/// outside edges off screen so the shader's neon never traces a false seam
/// along the monitor edge just before the morph finishes.
fn floating_bar_normal_outline(strip: Rect, side: norbanner_config::Side) -> Rect {
    let bleed = strip.w.min(strip.h).max(1.0);
    match side {
        norbanner_config::Side::Left =>
            Rect::new(strip.x - bleed, strip.y - bleed, strip.w + bleed, strip.h + 2.0 * bleed),
        norbanner_config::Side::Right =>
            Rect::new(strip.x, strip.y - bleed, strip.w + bleed, strip.h + 2.0 * bleed),
        norbanner_config::Side::Top =>
            Rect::new(strip.x - bleed, strip.y - bleed, strip.w + 2.0 * bleed, strip.h + bleed),
        norbanner_config::Side::Bottom =>
            Rect::new(strip.x - bleed, strip.y, strip.w + 2.0 * bleed, strip.h + bleed),
    }
}

/// Keep each visible item tied to the same animated slot while alignment changes.
fn floating_bar_interpolate_slots(
    normal: &[Option<(f32, f32)>],
    dock: &[Option<(f32, f32)>],
    progress: f32,
) -> Vec<Option<(f32, f32)>> {
    let t = progress.clamp(0.0, 1.0);
    normal.iter().zip(dock).map(|(a, b)| match (*a, *b) {
        (Some((x, l)), Some((y, r))) => Some((x + (y - x) * t, l + (r - l) * t)),
        // Fit chooses the corresponding endpoint when a narrow screen cannot
        // display an optional item in both layouts.
        (a, b) => if t < 0.5 { a } else { b },
    }).collect()
}

pub(crate) struct BarPlan {
    tokens: crate::tokens::Tokens,
    entries: Vec<Entry>,
    apps: Vec<Vec<DesktopApp>>,
    fit: Fit,
    slots: Vec<Option<(f32, f32)>>,
    pill: Option<Rect>,
    pub shape: Option<Blob>,
}

/// Measure the slots before the GPU draws the surface, so the material and
/// the controls use exactly the same shape and animation sample.
pub(crate) fn plan(ui: &mut Ui, bar: Rect, monitor: isize, dock_progress: f32) -> BarPlan {
    let mut result = plan_once(ui, bar, monitor, dock_progress);
    let (start, span) = Along::of(bar).span(bar);
    // The ordinary fit levels already move apps into the overflow gallery.
    // If even the tightest level cannot contain all fixed entries, scale
    // the content together rather than letting controls run off the edge.
    for _ in 0..8 {
        let end = result.slots.iter().flatten().map(|(x, len)| x + len)
            .fold(start, f32::max);
        if end <= start + span + 0.1 {
            break;
        }
        let factor = (span / (end - start).max(1.0)).clamp(0.1, 0.98);
        let density = (result.tokens.bar_inner / 44.0 * factor * 0.98).max(0.02);
        let tokens = crate::tokens::Tokens::with_density(ui.config, density);
        let mut compact = Ui {
            p: &mut *ui.p, pal: ui.pal, t: &tokens, config: ui.config, state: ui.state,
            hits: &mut *ui.hits, pointer: ui.pointer, pressed: ui.pressed,
            now: ui.now, layer: ui.layer,
        };
        result = plan_once(&mut compact, bar, monitor, dock_progress);
    }
    result
}

fn plan_once(ui: &mut Ui, bar: Rect, monitor: isize, dock_progress: f32) -> BarPlan {
    let t = *ui.t;
    let inner = t.bar_inner;
    let along = Along::of(bar);
    let (_, cross_len) = along.cross(bar);
    let entries: Vec<Entry> = ui
        .config
        .bar
        .entries
        .iter()
        .filter(|e| e.enabled)
        .filter_map(|e| entry(&e.id))
        .collect();
    let entries = group_control_entries(entries, ui.config.session.enabled);

    // Heights of fixed entries. The active window takes what its name
    // needs (up to what is left); spacers share the rest. Entries with
    // nothing to show take no room at all.
    let has_active = entries.iter().any(|e| matches!(e, Entry::ActiveWindow));
    let active_natural = if has_active {
        let style = TextStyle::new(t.font.normal).weight(600.0);
        let (w, _) = ui.p.measure(&active_label(ui), style);
        (w + 6.0).min(inner * 4.0)
    } else { 0.0 };
    let vertical = matches!(along, Along::Vertical);
    let weather_len = if entries.iter().any(|e| matches!(e, Entry::Weather)) {
        super::weather::chip_length(ui, vertical)
    } else {
        0.0
    };
    let normal_padding = t.padding.large;
    let dock_padding = normal_padding.max(cross_len / 2.0 + 5.0).min(along.span(bar).1 / 4.0);
    let progress = dock_progress.clamp(0.0, 1.0);
    let apps = ui.state.bar_apps(ui.config, monitor);
    let max_tiles = ui.config.bar.workspaces.max_window_icons as usize;
    let max_tiles = max_tiles.min(apps.iter().map(Vec::len).sum::<usize>());
    let music_len = if entries.iter().any(|e| matches!(e, Entry::Music)) {
        music_length(ui, vertical, false)
    } else {
        0.0
    };
    let calculate_slots = |centered: bool, v_padding: f32, force: Option<Fit>| {
        let heights_for = |fit: Fit| -> Vec<Option<f32>> {
            entries
                .iter()
                .map(|e| match e {
                    // A chosen separator is a bounded gap in a centered bar.
                    // It collapses before important controls lose their space.
                    Entry::Spacer if fit.compact_gaps => Some(0.0),
                    Entry::Spacer if centered => Some(inner * 0.28),
                    Entry::Spacer | Entry::ActiveWindow => None,
                    Entry::Music => Some(if fit.compact_music && music_len > 0.0 { music_length(ui, vertical, true) } else { music_len }),
                    Entry::Logo => Some(inner),
                    Entry::Workspaces => Some(workspaces_height(ui, &apps, fit)),
                    Entry::Tray => Some(if fit.no_tray { 0.0 } else { inner * 0.6 }),
                    Entry::Weather => Some(weather_len),
                    Entry::Clock => Some(clock_height(ui, fit)),
                    Entry::StatusIcons => Some(status_height(ui, along, false)),
                    Entry::GroupedStatus => Some(status_height(ui, along, true)),
                    Entry::Power => Some(inner),
                })
                .collect()
        };
        // The app's name at an end of the bar with a spacer beside it (the
        // icons and the name swapped): the name takes that spacer's room and
        // sits in the middle of the gap, not against the edge.
        let last = entries.len().saturating_sub(1);
        let absorbed = if centered || entries.len() < 2 {
            None
        } else if matches!(entries[0], Entry::ActiveWindow) && matches!(entries[1], Entry::Spacer) {
            Some(1)
        } else if matches!(entries[last], Entry::ActiveWindow)
            && matches!(entries[last - 1], Entry::Spacer)
        {
            Some(last - 1)
        } else {
            None
        };
        // Each entry as a flex item: a fixed length, or a share of the rest.
        let items_for = |heights: &[Option<f32>], active_h: f32| -> Vec<Item> {
            entries
                .iter()
                .zip(heights)
                .enumerate()
                .map(|(n, (entry, height))| match (entry, height) {
                    _ if absorbed == Some(n) => Item::fixed(0.0),
                    (_, Some(h)) => Item::fixed(*h),
                    (Entry::ActiveWindow, None) if absorbed.is_some() => Item::grow(1.0),
                    (Entry::ActiveWindow, None) => Item::fixed(active_h),
                    _ => Item::grow(1.0),
                })
                .collect()
        };
        // Measure each candidate using its own spacing, not the full layout's.
        // Reserve essential controls before the optional active-window title.
        let available = (along.span(bar).1 - v_padding * 2.0).max(0.0);
        let levels = Fit::levels(max_tiles);
        let (fit, heights) = force.map(|fit| (fit, heights_for(fit))).unwrap_or_else(|| levels.iter().map(|&fit| (fit, heights_for(fit)))
            .find(|(fit, heights)| {
                layout::needed(&items_for(heights, 0.0), bar_spacing(ui.config, &t, *fit)) <= available
            })
            .unwrap_or_else(|| {
                let fit = levels[levels.len() - 1];
                (fit, heights_for(fit))
            }));
        let spacing = bar_spacing(ui.config, &t, fit);
        let fixed = layout::needed(&items_for(&heights, 0.0), spacing);
        // Include the gap introduced by a newly-visible active-window label.
        let left = (available - fixed - spacing).max(0.0);
        let active_h = if has_active && left >= (inner * 0.5).max(20.0) {
            active_natural.min(left)
        } else { 0.0 };
        let items = items_for(&heights, active_h);
        let spacing = expanded_custom_gap(ui.config, fit, &items, available, spacing);
        let slots = layout::flex(
            &items,
            along.span(bar).0 + v_padding,
            available,
            spacing,
            if centered {
                Justify::Center
            } else {
                Justify::Start
            },
        );

        (fit, slots)
    };
    // One shared progress moves the items too when the normal alignment
    // is spread out. With a centered bar only the endpoint padding changes.
    let (fit, slots) = if progress <= 0.0 {
        calculate_slots(ui.config.bar.centered, normal_padding, None)
    } else if progress >= 1.0 {
        calculate_slots(true, dock_padding, None)
    } else if ui.config.bar.centered {
        calculate_slots(true, normal_padding + (dock_padding - normal_padding) * progress, None)
    } else {
        let (normal_fit, _) = calculate_slots(false, normal_padding, None);
        let (dock_fit, _) = calculate_slots(true, dock_padding, None);
        // One fit for both endpoints: a wider normal slot must not paint
        // extra apps into the smaller interpolated dock during the morph.
        let fit = if (normal_fit.max_tiles, !normal_fit.compact_music)
            <= (dock_fit.max_tiles, !dock_fit.compact_music) { normal_fit } else { dock_fit };
        let (_, normal) = calculate_slots(false, normal_padding, Some(fit));
        let (_, dock) = calculate_slots(true, dock_padding, Some(fit));
        (fit, floating_bar_interpolate_slots(&normal, &dock, progress))
    };
    // An unoccupied flexible spacer is never part of the capsule outline.
    let pill = if progress > 0.0 {
        let occupied: Vec<_> = entries.iter().zip(&slots)
            .map(|(entry, slot)| if matches!(entry, Entry::Spacer) { None } else { *slot })
            .collect();
        floating_bar_rect(bar, &occupied)
    } else {
        None
    };
    let normal_outline = floating_bar_normal_outline(bar, ui.config.bar.side);
    let shape = if progress > 0.0 {
        // With no enabled entries, contract away rather than leaving a strip.
        let end = pill.unwrap_or_else(|| Rect::new(bar.x + bar.w / 2.0,
            bar.y + bar.h / 2.0, 0.0, 0.0));
        let shape = floating_bar_shape(normal_outline, end, progress);
        (shape.rect.w > 0.5 && shape.rect.h > 0.5).then_some(shape)
    } else {
        None
    };
    BarPlan { tokens: t, entries, apps, fit, slots, pill, shape }
}

pub(crate) fn draw(ui: &mut Ui, bar: Rect, state: &mut BarState, monitor: isize,
    dock_progress: f32, plan: BarPlan, jump: Option<JumpRequest>) -> Option<JumpPaint>
{
    let tokens = plan.tokens;
    let mut compact = Ui {
        p: &mut *ui.p, pal: ui.pal, t: &tokens, config: ui.config, state: ui.state,
        hits: &mut *ui.hits, pointer: ui.pointer, pressed: ui.pressed,
        now: ui.now, layer: ui.layer,
    };
    draw_plan(&mut compact, bar, state, monitor, dock_progress, plan, jump)
}

fn draw_plan(ui: &mut Ui, bar: Rect, state: &mut BarState, monitor: isize,
    dock_progress: f32, plan: BarPlan, jump: Option<JumpRequest>) -> Option<JumpPaint>
{
    let BarPlan { entries, apps, fit, slots, pill, shape, .. } = plan;
    let t = *ui.t;
    let inner = t.bar_inner;
    let along = Along::of(bar);
    let vertical = matches!(along, Along::Vertical);
    let (cross_start, cross_len) = along.cross(bar);
    let cross = cross_start + (cross_len - inner) / 2.0;
    let progress = dock_progress.clamp(0.0, 1.0);
    state.floating_rect = shape.map(|b| b.rect);
    state.floating_radius = shape.map_or(0.0, |b| b.radius);

    // Scrolling: workspaces over the workspace island, volume over the
    // first half, brightness over the second. Keep the two rounded ends
    // and the transparent margins free of rectangular scroll hits.
    let scroll_bar = if let Some(pill) = pill {
        let (start, span) = along.span(pill);
        let cap = pill.w.min(pill.h) / 2.0;
        let (normal_start, normal_span) = along.span(bar);
        let (pill_cross, pill_thickness) = along.cross(pill);
        let lerp = |a: f32, b: f32| a + (b - a) * progress;
        along.rect(
            (lerp(normal_start, start + cap), lerp(normal_span, (span - 2.0 * cap).max(0.0))),
            (lerp(cross_start, pill_cross), lerp(cross_len, pill_thickness)),
        )
    } else if progress > 0.0 {
        along.rect((0.0, 0.0), (0.0, 0.0))
    } else {
        bar
    };
    let bar = scroll_bar;
    let (first_half, second_half) = match along {
        Along::Vertical => (
            Rect::new(bar.x, bar.y, bar.w, bar.h / 2.0),
            Rect::new(bar.x, bar.y + bar.h / 2.0, bar.w, bar.h / 2.0),
        ),
        Along::Horizontal => (
            Rect::new(bar.x, bar.y, bar.w / 2.0, bar.h),
            Rect::new(bar.x + bar.w / 2.0, bar.y, bar.w / 2.0, bar.h),
        ),
    };
    if ui.config.bar.scroll_actions.volume {
        ui.scroll(first_half, Action::VolumeStep(0));
    }
    if ui.config.bar.scroll_actions.brightness {
        ui.scroll(second_half, Action::BrightnessStep(monitor, 0));
    }

    state.app_tiles.clear();
    state.folder_tiles.clear();
    state.hidden.clear();
    state.add_folder = None;
    state.tray = None;
    state.network = None;
    state.bluetooth = None;
    state.keyboard = None;
    state.battery = None;
    state.power = None;
    state.logo_anchor = None;
    let mut jump_paint = None;
    // The items sit in the frame itself, whole or gathered in the middle:
    // the bar is one with it, with no pane, edge or island of its own.
    for (entry, slot) in entries.iter().zip(&slots) {
        let Some(slot) = *slot else { continue };
        let rect = along.rect(slot, (cross, inner));
        match entry {
            Entry::Logo => {
                let (anchor, paint) = logo(ui, rect, jump);
                state.logo_anchor = anchor;
                jump_paint = paint;
            }
            Entry::Workspaces => {
                workspaces(ui, rect, state, &apps, fit, along, monitor);
            }
            Entry::Spacer => {}
            Entry::ActiveWindow => active_window(ui, rect, along),
            Entry::Tray => {
                state.tray = Some(rect);
                tray(ui, rect);
            }
            Entry::Weather => super::weather::chip(ui, rect, vertical),
            Entry::Clock => clock(ui, rect, fit, along),
            Entry::StatusIcons => status_icons(ui, rect, state, along, false, true),
            Entry::GroupedStatus => status_icons(ui, rect, state, along, true, true),
            Entry::Power => status_icons(ui, rect, state, along, true, false),
            Entry::Music => music(ui, rect, along),
        }
    }
    jump_paint
}

/// The corners of the apps' group: squarer than a pill, so the tiles inside
/// read as tiles.
fn group_radius(t: &crate::tokens::Tokens, rect: Rect) -> f32 {
    t.rounding.medium.min(rect.w / 2.0)
}

/// How long the music item is: its cover, words and button along a top or
/// bottom bar; nothing on a side bar or while nothing plays.
fn music_length(ui: &Ui, vertical: bool, compact: bool) -> f32 {
    // Only on a top or bottom bar: a side bar has no room for it.
    if vertical || ui.state.media.is_none() {
        return 0.0;
    }
    // Room for previous, play/pause and next too.
    ui.t.bar_inner * if compact { 2.2 } else { 7.6 }
}

/// Three little bars dancing to what plays: the sound when it is analysed,
/// otherwise a gentle dance; still while paused.
pub fn equalizer(ui: &mut Ui, eq: Rect, main: Color, playing: bool) {
    const BARS: usize = 3;
    let sound = ui.state.spectrum;
    let clock = ui
        .now
        .duration_since(*EQ_START.get_or_init(Instant::now))
        .as_secs_f32();
    for k in 0..BARS {
        let v = if !playing {
            0.2
        } else if sound.level > 0.01 {
            sound.bands[[3, 14, 30][k]].clamp(0.15, 1.0)
        } else {
            0.35 + 0.3 * (clock * (5.0 + k as f32 * 1.7) + k as f32).sin().abs()
        };
        let bw = eq.w / (BARS as f32 * 1.6);
        let h = eq.h * v;
        let x = eq.x + k as f32 * bw * 1.6;
        ui.p.rect(Rect::new(x, eq.bottom() - h, bw, h), bw / 2.0, main);
    }
}

/// The song playing: its cover (with a little equalizer while it plays),
/// title and artist, play/pause, and its progress as a thin line. A click
/// on it brings the player forward.
fn music(ui: &mut Ui, rect: Rect, along: Along) {
    let Some(track) = ui.state.media.clone() else {
        return;
    };
    let t = *ui.t;
    let pal = *ui.pal;
    let now = ui.now;
    let main = ui.state.music_accent(pal.primary).unwrap_or(pal.primary);
    let progress = track
        .timeline
        .map(|line| line.position_at(now).as_secs_f32() / line.duration.as_secs_f32().max(1.0));
    let side = rect.w.min(rect.h);
    let cover = Rect::new(rect.x, rect.y + (rect.h - side) / 2.0, side, side);
    let radius = side * 0.28;
    let hovered = ui.hovered(rect);
    let draw_cover = |ui: &mut Ui, r: Rect| match track.artwork.as_ref() {
        Some(art) => ui.p.image(crate::media::artwork_key(Arc::as_ptr(art) as usize), art, r, radius),
        None => {
            ui.p.rect(r, radius, main.with_alpha(0.85));
            ui.p.icon(
                icons::MUSIC_NOTE,
                r.center().0,
                r.center().1,
                r.w * 0.5,
                1.0,
                pal.on_primary,
            );
        }
    };
    if matches!(along, Along::Vertical) {
        return;
    }
    // A narrow music pill retains both the original cover/player hit target
    // and play/pause. The full controls remain in the media widget/panel.
    // Test physical width too, so an interpolated dock cannot overlap hits.
    if rect.w < rect.h * 5.8 {
        if rect.w < rect.h * 1.8 { return; }
        ui.p.rect(rect, rect.h / 2.0, pal.on_surface.with_alpha(if hovered { 0.12 } else { 0.06 }));
        let art = cover.inset(side * 0.12);
        draw_cover(ui, art);
        let button = Rect::new(rect.right() - side, rect.y, side, side);
        ui.click(Rect::new(rect.x, rect.y, (button.x - rect.x).max(0.0), rect.h), Action::TogglePlayer);
        ui.p.icon(if track.playing { icons::PAUSE } else { icons::PLAY_ARROW },
            button.center().0, button.center().1, side * 0.55, 1.0, pal.on_surface);
        if track.toggle { ui.click(button, Action::Media(crate::media::Control::PlayPause)); }
        return;
    }
    // A soft glass pill under it all; it lights up under the pointer.
    let lit = if hovered { 0.12 } else { 0.06 };
    ui.p.rect(rect, rect.h / 2.0, pal.on_surface.with_alpha(lit));
    let art = cover.inset(side * 0.12);
    draw_cover(ui, art);
    // The equalizer beside the cover: the sound when it is analysed,
    // otherwise a gentle dance; still while paused.
    let eq_w = side * 0.32;
    let eq = Rect::new(
        art.right() + side * 0.18,
        rect.y + side * 0.3,
        eq_w,
        side * 0.4,
    );
    equalizer(ui, eq, main, track.playing);
    // The words, then previous, play/pause and next.
    let small = side * 0.78;
    let next = Rect::new(
        rect.right() - small - side * 0.12,
        rect.y + (side - small) / 2.0,
        small,
        small,
    );
    let button = Rect::new(next.x - side, rect.y, side, side);
    let previous = Rect::new(button.x - small, next.y, small, small);
    let text_x = eq.right() + side * 0.22;
    let text_w = (previous.x - text_x - 4.0).max(0.0);
    let two_lines = rect.h >= 30.0;
    if two_lines {
        let line = rect.h * 0.36;
        ui.p.text(
            &track.title,
            Rect::new(text_x, rect.y + rect.h * 0.13, text_w, line),
            TextStyle::new(t.font.small).weight(650.0),
            pal.on_surface,
        );
        ui.p.text(
            &track.artist,
            Rect::new(text_x, rect.y + rect.h * 0.13 + line, text_w, line),
            TextStyle::new(t.font.small * 0.92),
            pal.on_surface_variant,
        );
    } else {
        ui.p.text(
            &format!("{} · {}", track.title, track.artist),
            Rect::new(text_x, rect.y, text_w, rect.h),
            TextStyle::new(t.font.small).weight(600.0),
            pal.on_surface,
        );
    }
    ui.click(
        Rect::new(rect.x, rect.y, previous.x - rect.x, rect.h),
        Action::TogglePlayer,
    );
    // Skipping back and forward, dimmed when the player can't.
    for (r, glyph, can, control) in [
        (
            previous,
            icons::SKIP_PREVIOUS,
            track.previous,
            crate::media::Control::Previous,
        ),
        (
            next,
            icons::SKIP_NEXT,
            track.next,
            crate::media::Control::Next,
        ),
    ] {
        if can && ui.hovered(r) {
            ui.p.circle(
                r.center().0,
                r.center().1,
                r.w * 0.42,
                pal.on_surface.with_alpha(0.1),
            );
        }
        ui.p.icon(
            glyph,
            r.center().0,
            r.center().1,
            r.w * 0.55,
            1.0,
            pal.on_surface.with_alpha(if can { 0.9 } else { 0.3 }),
        );
        if can {
            ui.click(r, Action::Media(control));
        }
    }
    let button_hovered = ui.hovered(button);
    if button_hovered {
        ui.p.circle(
            button.center().0,
            button.center().1,
            side * 0.38,
            pal.on_surface.with_alpha(0.1),
        );
    }
    ui.p.icon(
        if track.playing {
            icons::PAUSE
        } else {
            icons::PLAY_ARROW
        },
        button.center().0,
        button.center().1,
        side * 0.55,
        1.0,
        pal.on_surface,
    );
    if track.toggle {
        ui.click(button, Action::Media(crate::media::Control::PlayPause));
    }
    // The progress, a thin line along the bottom of the pill.
    if let Some(progress) = progress {
        let inset = rect.h / 2.0;
        let y = rect.bottom() - 2.5;
        let w = rect.w - inset * 2.0;
        ui.p.rect(
            Rect::new(rect.x + inset, y, w, 1.5),
            0.75,
            pal.on_surface.with_alpha(0.12),
        );
        ui.p.rect(
            Rect::new(rect.x + inset, y, w * progress.clamp(0.0, 1.0), 1.5),
            0.75,
            main,
        );
    }
}

static EQ_START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();

/// Change only the artwork, not its reserved slot or hit region.
fn logo_scale(size: norbanner_config::BarLogoSize, hovered: bool, mewon: bool) -> f32 {
    use norbanner_config::BarLogoSize::*;
    // The mascot has more transparent space than the Windows artwork.
    // Its old Medium is now Small; its old Large is now Medium.
    // Keep Windows and custom artwork exactly as before.
    if mewon {
        return match (size, hovered) {
            (Small, false) => 0.70,
            (Small, true) => 0.70 * (0.92 / 0.82),
            (Medium, false) => 0.90,
            (Medium, true) => 0.98,
            (Large, false) => 0.97,
            (Large, true) => 1.0,
        };
    }
    let base = match size {
        Small => 0.55,
        Medium => 0.70,
        Large => 0.82,
    };
    if hovered { base * (0.92 / 0.82) } else { base }
}

/// Preserve the silhouette and antialiasing of transparent custom artwork.
fn tinted_logo(source: &IconImage, rgb: u32) -> IconImage {
    // A photo or other completely opaque image must not turn into a square.
    if !source.bgra.chunks_exact(4).any(|px| px[3] < 255) {
        return source.clone();
    }
    let mut image = source.clone();
    for px in image.bgra.chunks_exact_mut(4) {
        let alpha = u32::from(px[3]);
        for (channel, shift) in [0, 8, 16].into_iter().enumerate() {
            px[channel] = ((((rgb >> shift) & 255) * alpha + 127) / 255) as u8;
        }
    }
    image
}

struct CachedLogo {
    source: Arc<IconImage>,
    colour: Option<u32>,
    image: Arc<IconImage>,
    key: u64,
}

thread_local! {
    static LOGO_CACHE: RefCell<Option<CachedLogo>> = const { RefCell::new(None) };
}
static LOGO_GENERATION: AtomicU64 = AtomicU64::new(0);

fn cached_logo(source: Arc<IconImage>, colour: Option<u32>) -> (Arc<IconImage>, u64) {
    LOGO_CACHE.with(|slot| {
        let mut slot = slot.borrow_mut();
        if let Some(cached) = slot.as_ref()
            && Arc::ptr_eq(&source, &cached.source) && colour == cached.colour
        {
            return (Arc::clone(&cached.image), cached.key);
        }
        // A previous colour will never be drawn again under its generation.
        if let Some(previous) = slot.take() {
            crate::render::paint::forget_image(previous.key);
        }
        let image = match colour {
            Some(rgb) => Arc::new(tinted_logo(&source, rgb)),
            None => Arc::clone(&source),
        };
        let key = image_key(&format!("mewon-bar-logo:{}", LOGO_GENERATION.fetch_add(1, Ordering::Relaxed)));
        *slot = Some(CachedLogo { source, colour, image: Arc::clone(&image), key });
        (image, key)
    })
}

fn logo_colour(mode: BarLogoColorMode, custom: &str, playing: bool, cover: Option<Color>) -> Option<u32> {
    let rgb = |c: Color| {
        let channel = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
        (channel(c.r) << 16) | (channel(c.g) << 8) | channel(c.b)
    };
    match mode {
        // The original adaptive behaviour: white at rest, music colour only while playing.
        BarLogoColorMode::Adaptive => Some(if playing { cover.map_or(0xffffff, rgb) } else { 0xffffff }),
        BarLogoColorMode::White => Some(0xffffff),
        BarLogoColorMode::Custom => Some(norbanner_config::parse_hex(custom).unwrap_or(0xffffff)),
        BarLogoColorMode::Original => None,
    }
}

/// The logo, on its own (no background): the image set in `bar.logo`, or
/// Norbanner's. It grows a little under the pointer. Click: the launcher.
#[derive(Clone, Copy, Debug)]
pub(crate) struct LogoAnchor {
    pub rect: Rect,
    key: u64,
}
impl LogoAnchor {
    fn matches(self, other: Self) -> bool {
        self.key == other.key && (self.rect.x-other.rect.x).abs() < 0.25
            && (self.rect.y-other.rect.y).abs() < 0.25
            && (self.rect.w-other.rect.w).abs() < 0.25
            && (self.rect.h-other.rect.h).abs() < 0.25
    }
}

#[derive(Clone, Copy)]
pub(crate) struct JumpRequest {
    pub anchor: LogoAnchor,
    pub bounds: Rect,
    pub clip: Rect,
    pub t: f32,
}

pub(crate) struct JumpPaint {
    image: Arc<IconImage>,
    key: u64,
    pose: super::overlay::JumpPose,
}
impl JumpPaint {
    pub(crate) fn draw(self, p: &mut crate::render::paint::Painter) {
        let (cx, cy) = self.pose.rect.center();
        // Keep the original cached/tinted artwork, and rotate around its
        // actual centre (not the hat's upper tip). No off-screen bitmap.
        if self.pose.shadow > 0.0 {
            let size = self.pose.rect.w.max(self.pose.rect.h);
            p.faded(self.pose.shadow, |p| {
                p.radial(cx, cy + size*0.055, size*0.60, &[
                    (0.0, Color::rgba(0.09,0.035,0.16,0.25)),
                    (0.60, Color::rgba(0.09,0.035,0.16,0.16)),
                    (1.0, Color::rgba(0.09,0.035,0.16,0.0)),
                ]);
            });
        }
        p.rotated(self.pose.degrees, cx, cy, |p| {
            p.push_scale_xy(self.pose.sx, self.pose.sy, cx, cy);
            p.image_fit(self.key, &self.image, self.pose.rect);
            p.pop_transform();
        });
    }
}

fn logo(ui: &mut Ui, rect: Rect, jump: Option<JumpRequest>) -> (Option<LogoAnchor>, Option<JumpPaint>) {
    let hovered = ui.hovered(rect);
    ui.click(rect, Action::ToggleLauncher);
    let mewon = ui.config.bar.effective_logo_kind() == norbanner_config::BarLogoKind::Mewon;
    let side = rect.w.min(rect.h) * logo_scale(ui.config.bar.logo_size, hovered, mewon);
    let image = rect.centered(side, side);
    let colour = logo_colour(
        ui.config.bar.logo_color_mode,
        &ui.config.bar.logo_color,
        ui.state.media.as_ref().is_some_and(|track| track.playing),
        ui.state.music_accent(ui.pal.primary),
    );
    if let Some(logo) = ui.state.logo.clone() {
        let (logo, key) = cached_logo(logo, colour);
        let anchor = LogoAnchor { rect: image, key };
        if mewon && let Some(request) = jump
            && request.anchor.matches(anchor)
            && super::overlay::fully_inside(image, request.clip)
            && super::overlay::fully_inside(image, request.bounds)
        {
            // The same image and tint, painted once outside the bar's clip.
            let pose = super::overlay::jump_pose(image, request.bounds, ui.config.bar.side, request.t);
            return (Some(anchor), Some(JumpPaint { image: logo, key, pose }));
        }
        ui.p.image_fit(key, &logo, image);
        return (mewon.then_some(anchor), None);
    } else {
        let (cx, cy) = rect.center();
        let colour = colour.map_or(ui.pal.primary, Color::from_u32);
        ui.p.icon(icons::DEPLOYED_CODE, cx, cy, side * 0.8, 1.0, colour);
    }
    (None, None)
}

/// The workspaces holding windows, in order. A new one appears as soon as
/// something opens on it.
fn visible_desktops(apps: &Apps) -> Vec<usize> {
    apps.iter()
        .enumerate()
        .filter(|(_, apps)| !apps.is_empty())
        .map(|(i, _)| i)
        .collect()
}

/// Inset of only the app artwork within its existing clickable tile.
fn app_icon_inset(size: norbanner_config::BarAppIconSize, hovered: bool) -> f32 {
    use norbanner_config::BarAppIconSize::*;
    match (size, hovered) {
        (Small, false) => 0.19,
        (Small, true) => 0.15,
        (Medium, false) => 0.10,
        (Medium, true) => 0.06,
        (Large, false) => 0.025,
        (Large, true) => 0.0,
    }
}

/// Side of one app tile in a workspace.
fn app_cell(t: &crate::tokens::Tokens) -> f32 {
    (t.bar_inner * 0.72).round()
}

/// Allocate the shared tile budget first to the active workspace, then
/// other workspaces in their existing order. No pins or running apps disappear:
/// everything after the budget is sent to the already scrollable More panel.
fn tile_budget(lengths: impl Iterator<Item = usize> + Clone, current: usize, index: usize, max_tiles: usize) -> usize {
    let mut left = max_tiles;
    if index == current {
        return lengths.clone().nth(index).unwrap_or(0).min(left);
    }
    left = left.saturating_sub(lengths.clone().nth(current).unwrap_or(0));
    for (i, len) in lengths.enumerate() {
        if i == current { continue; }
        if i == index { return len.min(left); }
        left = left.saturating_sub(len);
    }
    0
}

fn apps_shown(ui: &Ui, apps: &Apps, index: usize, fit: Fit) -> usize {
    if !ui.config.bar.workspaces.show_windows { return 0; }
    tile_budget(apps.iter().map(Vec::len), ui.state.desktops.current, index, fit.max_tiles)
}

fn apps_hidden(ui: &Ui, apps: &Apps, fit: Fit) -> Vec<(usize, DesktopApp)> {
    if !ui.config.bar.workspaces.show_windows { return Vec::new(); }
    apps.iter().enumerate().flat_map(|(i, list)| {
        list.iter().skip(apps_shown(ui, apps, i, fit)).cloned().map(move |app| (i, app))
    }).collect()
}

fn item_height(ui: &Ui, apps: &Apps, index: usize, fit: Fit) -> f32 {
    let shown = apps_shown(ui, apps, index, fit) as f32;
    (shown * (app_cell(ui.t) + 2.0) - 2.0).max(0.0)
}

fn workspaces_height(ui: &Ui, apps: &Apps, fit: Fit) -> f32 {
    let t = ui.t;
    let groups: Vec<f32> = visible_desktops(apps)
        .iter()
        .map(|&i| item_height(ui, apps, i, fit))
        .filter(|&h| h > 0.0)
        .collect();
    // The app folders and the + after the apps, and the button for those
    // that do not fit.
    let more = ui.config.bar.workspaces.show_windows && apps.iter().enumerate().any(|(i, list)| list.len() > apps_shown(ui, apps, i, fit));
    let folders = folders_length(ui, more);
    if groups.is_empty() {
        return folders + t.padding.small * 2.0;
    }
    groups.iter().sum::<f32>()
        + group_gap(t) * groups.len() as f32
        + folders
        + t.padding.small * 2.0
}

/// The length the app folders, the + and (with `more`) the button of the
/// hidden apps take along the bar.
fn folders_length(ui: &Ui, more: bool) -> f32 {
    let n = ui.config.bar.folders.len() + 1 + usize::from(more);
    n as f32 * (app_cell(ui.t) + 2.0) - 2.0
}

/// Space between two workspaces' apps, with a divider in it.
fn group_gap(t: &crate::tokens::Tokens) -> f32 {
    t.spacing.medium
}

fn workspaces(
    ui: &mut Ui,
    rect: Rect,
    state: &mut BarState,
    apps: &Apps,
    fit: Fit,
    along: Along,
    monitor: isize,
) {
    let t = *ui.t;
    let pal = *ui.pal;
    let (a, b) = accents(ui);
    let scale = ui.config.appearance.anim();
    // Squarer than a pill, so the tiles inside read as tiles.
    ui.p.rect(rect, group_radius(&t, rect), ui.layer);
    if ui.config.bar.scroll_actions.workspaces {
        ui.scroll(rect, Action::StepDesktop(0));
    }
    let current = ui.state.desktops.current;
    let front = ui.state.active.as_ref().map(|w| w.hwnd);
    let side = app_cell(&t);
    let (cx, cy) = rect.center();
    let start = along.span(rect).0;

    // Lay out each workspace's apps, a divider between workspaces.
    let mut tiles: Vec<(usize, Rect, DesktopApp)> = Vec::new();
    let mut pos = start + t.padding.small;
    let mut first = true;
    for i in visible_desktops(apps) {
        let shown = apps_shown(ui, apps, i, fit);
        if shown == 0 {
            continue;
        }
        if !first {
            let gap = group_gap(&t);
            let divider = match along {
                Along::Vertical => {
                    Rect::new(cx - side * 0.3, pos + gap / 2.0 - 0.75, side * 0.6, 1.5)
                }
                Along::Horizontal => {
                    Rect::new(pos + gap / 2.0 - 0.75, cy - side * 0.3, 1.5, side * 0.6)
                }
            };
            ui.p.rect(divider, 0.75, pal.outline_variant);
            pos += gap;
        }
        first = false;
        for app in apps[i].iter().take(shown).cloned() {
            let tile = match along {
                Along::Vertical => Rect::new(cx - side / 2.0, pos, side, side),
                Along::Horizontal => Rect::new(pos, cy - side / 2.0, side, side),
            };
            tiles.push((i, tile, app));
            pos += side + 2.0;
        }
        pos -= 2.0;
    }
    state.hidden = apps_hidden(ui, apps, fit);
    let more = (!state.hidden.is_empty()).then_some(MORE);
    // The app folders and the +, after a divider, then the hidden apps'.
    let mut folder_tiles: Vec<(usize, Rect)> = Vec::new();
    {
        if !first {
            let gap = group_gap(&t);
            let divider = match along {
                Along::Vertical => {
                    Rect::new(cx - side * 0.3, pos + gap / 2.0 - 0.75, side * 0.6, 1.5)
                }
                Along::Horizontal => {
                    Rect::new(pos + gap / 2.0 - 0.75, cy - side * 0.3, 1.5, side * 0.6)
                }
            };
            ui.p.rect(divider, 0.75, pal.outline_variant);
            pos += gap;
        }
        for k in (0..=ui.config.bar.folders.len()).chain(more) {
            let tile = match along {
                Along::Vertical => Rect::new(cx - side / 2.0, pos, side, side),
                Along::Horizontal => Rect::new(pos, cy - side / 2.0, side, side),
            };
            folder_tiles.push((k, tile));
            pos += side + 2.0;
        }
    }

    // The selector slides to the app in front: a soft tinted square with a
    // short accent bar on the island's edge.
    let target = tiles
        .iter()
        .find(|(_, _, app)| front.is_some_and(|hwnd| app.windows.contains(&hwnd)))
        .map(|(_, tile, _)| *tile)
        .or_else(|| {
            // It is one of those with no room: their button.
            let hidden = |hwnd| state.hidden.iter().any(|(_, a)| a.windows.contains(&hwnd));
            let more = folder_tiles.last().filter(|(k, _)| *k == MORE)?;
            front.is_some_and(hidden).then_some(more.1)
        })
        .map(|tile| match along {
            Along::Vertical => tile.y - rect.y,
            Along::Horizontal => tile.x - rect.x,
        });
    match target {
        Some(at) if !state.selector_shown => {
            state.selector.snap(at);
            state.selector_shown = true;
        }
        Some(at) => state
            .selector
            .set(at, Curve::ExpressiveFastSpatial, scale, ui.now),
        None => state.selector_shown = false,
    }
    if state.selector_shown {
        let at = start + state.selector.value(ui.now);
        let square = match along {
            Along::Vertical => Rect::new(cx - side / 2.0, at, side, side),
            Along::Horizontal => Rect::new(at, cy - side / 2.0, side, side),
        };
        ui.p.rect(square, side * 0.24, a.with_alpha(0.22));
        let accent = match along {
            Along::Vertical => Rect::new(rect.x + 1.5, at + side * 0.25, 3.0, side * 0.5),
            Along::Horizontal => Rect::new(at + side * 0.25, rect.y + 1.5, side * 0.5, 3.0),
        };
        ui.p.rect_gradient(accent, 1.5, a, b);
    }

    // The numbers show on the bar whose apps the keys open.
    let numbers = ui.state.app_numbers && ui.state.numbers_on.is_none_or(|shown| shown == monitor);
    let mut number = 0;
    for (i, tile, app) in tiles {
        let here = i == current;
        let is_front = front.is_some_and(|hwnd| app.windows.contains(&hwnd));
        if here {
            state.app_tiles.push((tile, app.clone()));
        }
        // A pinned app with no window opens it.
        let action = app.action(i);
        let open = !app.windows.is_empty();
        // An open app stands on a tile of its own; a pinned one does not.
        if open && !is_front && here {
            ui.p.rect(tile, side * 0.24, pal.on_surface.with_alpha(0.07));
        }
        let hovered = ui.button(tile, side * 0.24, pal.on_surface, action);
        let icon = tile.inset(side * app_icon_inset(ui.config.bar.app_icon_size, hovered));
        // Pinned apps that are not open are dimmed a little, and those on
        // other workspaces more.
        let opacity = match (open, here) {
            _ if hovered => 1.0,
            (true, true) => 1.0,
            (false, _) => 0.65,
            (true, false) => 0.5,
        };
        if let Some(image) = ui.state.icons.get(&app.app_id) {
            ui.p.faded(opacity, |p| {
                p.image_fit(image_key(&app.app_id), &image, icon);
            });
        } else {
            let (tx, ty) = tile.center();
            ui.p.circle(tx, ty, side / 6.0, pal.outline);
        }
        // Open, not in front: a dot where the one in front has its line.
        if open && !is_front {
            let dot = match along {
                Along::Vertical => Rect::new(rect.x + 1.5, tile.center().1 - 2.5, 3.0, 5.0),
                Along::Horizontal => Rect::new(tile.center().0 - 2.5, rect.y + 1.5, 5.0, 3.0),
            };
            ui.p.rect(dot, 1.5, pal.on_surface_variant.with_alpha(opacity * 0.8));
        }
        // How many windows it has, unless the numbers of the keys show.
        if app.windows.len() > 1 && !numbers {
            let before = ui.p.opacity;
            ui.p.opacity = before * if here { 1.0 } else { 0.6 };
            windows_badge(ui, tile, app.windows.len());
            ui.p.opacity = before;
        }
        // The Windows key is held: the number that opens it.
        if here {
            number += 1;
            if numbers && number <= 9 {
                let ink = (pal.inverse_surface, pal.inverse_on_surface);
                corner_badge(ui.p, tile, Corner::Top, &number.to_string(), ink);
            }
        }
    }
    folders(ui, state, &folder_tiles, side, a, along);
}

/// What the badge of an app with `windows` windows says.
fn count_label(windows: usize) -> String {
    if windows > 9 {
        "9+".into()
    } else {
        windows.to_string()
    }
}

/// How many windows an app has, on its tile's lower corner.
pub(super) fn windows_badge(ui: &mut Ui, tile: Rect, windows: usize) {
    let ink = (ui.pal.primary, ui.pal.on_primary);
    corner_badge(ui.p, tile, Corner::Bottom, &count_label(windows), ink);
}

/// Which of a tile's right corners a badge sits on.
#[derive(Clone, Copy)]
enum Corner {
    Top,
    Bottom,
}

/// A small pill with a number on a corner of `tile`.
fn corner_badge(
    p: &mut crate::render::Painter,
    tile: Rect,
    corner: Corner,
    text: &str,
    (fill, ink): (Color, Color),
) {
    let h = (tile.h * 0.42).max(11.0);
    let style = TextStyle::new(h * 0.76).weight(700.0).center();
    let w = (p.measure(text, style).0 + h * 0.5).max(h);
    let y = match corner {
        Corner::Top => tile.y - 1.0,
        Corner::Bottom => tile.bottom() - h + 1.0,
    };
    let badge = Rect::new(tile.right() - w + 2.0, y, w, h);
    // A thin shade all around sets it off whatever icon is under it.
    p.rect(
        badge.inset(-1.25),
        h / 2.0 + 1.25,
        crate::modules::clocks::black(0.3),
    );
    p.rect(badge, h / 2.0, fill);
    p.text(text, badge, style, ink);
}

/// The button of the apps there is no room for: an arrow to where their
/// bubble comes out, and how many they are.
fn more_button(ui: &mut Ui, tile: Rect, side: f32, hidden: usize, along: Along) {
    let pal = *ui.pal;
    ui.button(tile, side * 0.24, pal.on_surface, Action::OpenFolder(MORE));
    ui.p.rect(
        tile.inset(side * 0.1),
        side * 0.22,
        pal.surface_container_highest.fade(0.85),
    );
    // Down is the arrow up turned: the font has only that one.
    let (glyph, turn) = match (along, ui.config.bar.side) {
        (Along::Vertical, norbanner_config::Side::Right) => (icons::CHEVRON_LEFT, false),
        (Along::Vertical, _) => (icons::CHEVRON_RIGHT, false),
        (Along::Horizontal, side) => (
            icons::EXPAND_LESS,
            matches!(side, norbanner_config::Side::Top),
        ),
    };
    let (x, y) = tile.center();
    let size = side * 0.62;
    ui.p.rotated(if turn { 180.0 } else { 0.0 }, x, y, |p| {
        p.icon(glyph, x, y, size, 0.0, pal.on_surface);
    });
    windows_badge(ui, tile, hidden);
}

/// The app folders' tiles (up to four of their apps' icons in a square)
/// and the + that makes one.
fn folders(
    ui: &mut Ui,
    state: &mut BarState,
    tiles: &[(usize, Rect)],
    side: f32,
    a: Color,
    along: Along,
) {
    let pal = *ui.pal;
    let count = ui.config.bar.folders.len();
    for &(k, tile) in tiles {
        if k == count {
            state.add_folder = Some(tile);
            ui.button(tile, side * 0.24, pal.on_surface, Action::NewFolder);
            let (x, y) = tile.center();
            ui.p.outline(
                tile.inset(side * 0.14),
                side * 0.2,
                1.2,
                pal.outline.with_alpha(0.6),
            );
            ui.p.icon(
                crate::icons::ADD,
                x,
                y,
                side * 0.5,
                0.0,
                pal.on_surface_variant,
            );
            continue;
        }
        state.folder_tiles.push((tile, k));
        if k == MORE {
            more_button(ui, tile, side, state.hidden.len(), along);
            continue;
        }
        let open = state.folder_open == Some(k) && ui.hovered(tile);
        ui.button(tile, side * 0.24, pal.on_surface, Action::OpenFolder(k));
        let square = tile.inset(side * 0.1);
        ui.p.rect(
            square,
            side * 0.22,
            if open {
                a.with_alpha(0.24)
            } else {
                pal.surface_container_highest.fade(0.85)
            },
        );
        let apps: Vec<String> = ui.config.bar.folders[k]
            .apps
            .iter()
            .take(4)
            .cloned()
            .collect();
        // A little gallery: four places in a square, filled with the first
        // apps' icons.
        let inner = square.inset(side * 0.1);
        let mini = inner.w / 2.0 - 1.0;
        for n in 0..4 {
            let (col, row) = ((n % 2) as f32, (n / 2) as f32);
            let at = Rect::new(
                inner.x + col * (mini + 2.0),
                inner.y + row * (mini + 2.0),
                mini,
                mini,
            );
            let Some(id) = apps.get(n) else {
                // Still empty. A group with no apps at all shows its four
                // places in the accent colour, so it reads as a gallery.
                let (colour, alpha) = if apps.is_empty() {
                    (a, 0.75)
                } else {
                    (pal.on_surface, 0.1)
                };
                ui.p.rect(at.inset(1.0), mini * 0.28, colour.with_alpha(alpha));
                continue;
            };
            if let Some(image) = ui.state.icons.get(id) {
                ui.p.image_fit(image_key(id), &image, at);
            } else {
                let (x, y) = at.center();
                ui.p.circle(x, y, mini / 3.0, pal.outline);
            }
        }
    }
}

/// The active app's name ("Antigravity IDE"), not its window title. Until
/// the name is known, the part of the title after the last " - ", which is
/// where most apps put their own name.
fn app_label(ui: &Ui, active: &crate::state::ActiveWindow) -> String {
    ui.state.icons.name(&active.app_id).unwrap_or_else(|| {
        active
            .title
            .rsplit(" - ")
            .next()
            .unwrap_or(&active.title)
            .trim()
            .to_string()
    })
}

/// What the active-window entry reads: the active app's name, or the
/// project's name on the bare desktop, so the bar is never left empty there.
fn active_label(ui: &Ui) -> String {
    ui.state
        .active
        .as_ref()
        .map_or_else(|| DESKTOP_LABEL.to_string(), |active| app_label(ui, active))
}

const DESKTOP_LABEL: &str = "Mewon";

fn active_window(ui: &mut Ui, rect: Rect, along: Along) {
    let active = ui.state.active.clone();
    let t = *ui.t;
    let (a, b) = accents(ui);
    // Just the app's name, reading along the bar in the accent gradient.
    let label = active_label(ui);
    let style = TextStyle::new(t.font.normal).weight(600.0);
    let (text_w, _) = ui.p.measure(&label, style);
    let shown = (text_w + 6.0).min(along.span(rect).1);
    if shown < 20.0 {
        return;
    }
    let line = t.font.normal * 1.5;
    match along {
        Along::Vertical => {
            let (cx, _) = rect.center();
            if let Some(active) = active {
                ui.click(
                    Rect::new(rect.x, rect.center().1 - shown / 2.0, rect.w, shown),
                    Action::FocusWindow(active.hwnd),
                );
            }
            // In the middle of its room (which is the name's own length,
            // or a whole gap at an end of the bar).
            let cy = rect.center().1;
            let text_rect = Rect::new(cx - shown / 2.0, cy - line / 2.0, shown, line);
            ui.p.rotated(90.0, cx, cy, |p| {
                p.text_gradient(&label, text_rect, style, a, b);
            });
        }
        Along::Horizontal => {
            let (_, cy) = rect.center();
            if let Some(active) = active {
                ui.click(
                    Rect::new(rect.center().0 - shown / 2.0, rect.y, shown, rect.h),
                    Action::FocusWindow(active.hwnd),
                );
            }
            let cx = rect.center().0;
            let text_rect = Rect::new(cx - shown / 2.0, cy - line / 2.0, shown, line);
            ui.p.text_gradient(&label, text_rect, style, a, b);
        }
    }
}

fn tray(ui: &mut Ui, rect: Rect) {
    let pal = *ui.pal;
    let t = *ui.t;
    let side = rect.w.min(rect.h) * 0.75;
    ui.icon_button(
        rect.centered(side, side),
        icons::EXPAND_LESS,
        t.icon.medium * 0.9,
        0.0,
        None,
        pal.outline,
        Action::ShowTrayBubble,
    );
}

fn digit_line(t: &crate::tokens::Tokens) -> f32 {
    t.font.large * 1.12
}

fn clock_height(ui: &Ui, fit: Fit) -> f32 {
    let t = ui.t;
    let c = &ui.config.bar.clock;
    let mut h = t.padding.small * 2.0 + digit_line(t) * 2.0 + t.spacing.extra_small;
    if c.show_icon && !fit.no_weekday {
        h += t.font.small * 1.25;
    }
    if c.show_date {
        h += t.font.normal * 1.4;
    }
    if c.show_seconds {
        h += t.font.normal * 1.2;
    }
    h
}

fn clock(ui: &mut Ui, rect: Rect, fit: Fit, along: Along) {
    let t = *ui.t;
    let pal = *ui.pal;
    let (a, b) = accents(ui);
    let c = ui.config.bar.clock.clone();
    let clock = ui.state.clock;
    ui.button(
        rect,
        t.rounding.large,
        pal.on_surface,
        Action::ToggleDashboard,
    );
    let mut pos = along.span(rect).0 + t.padding.small;
    // A piece of the clock, `len` long along the bar.
    let segment = |pos: &mut f32, len: f32| -> Rect {
        let r = match along {
            Along::Vertical => Rect::new(rect.x, *pos, rect.w, len),
            Along::Horizontal => Rect::new(*pos, rect.y, len, rect.h),
        };
        *pos += len;
        r
    };
    // A text piece's length along the bar: its line on a side bar, its
    // measured width (with slack, or the text is ellipsised) on a top or
    // bottom one.
    let fit_len = |measured: f32, line: f32| match along {
        Along::Vertical => line,
        Along::Horizontal => measured.max(line) + 8.0,
    };
    // Weekday, date and seconds only on a side bar: a horizontal one shows
    // the compact hour and minute.
    let stacked = matches!(along, Along::Vertical);
    if stacked && c.show_icon && !fit.no_weekday {
        let h = t.font.small * 1.25;
        let day = crate::state::format_date(clock.year, clock.month, clock.day, "ddd")
            .trim_end_matches('.')
            .to_uppercase();
        let short: String = day.chars().take(3).collect();
        let style = TextStyle::new(t.font.small * 0.85).weight(700.0).center();
        let (tw, _) = ui.p.measure(&short, style);
        ui.p.text(&short, segment(&mut pos, fit_len(tw, h)), style, b);
    }
    if c.show_date {
        let h = t.font.normal * 1.4;
        let date = clock.day.to_string();
        let style = TextStyle::new(t.font.normal).weight(500.0).center();
        let (tw, _) = ui.p.measure(&date, style);
        ui.p.text(
            &date,
            segment(&mut pos, fit_len(tw, h)),
            style,
            pal.on_surface_variant,
        );
    }
    // Big gradient hours over light minutes, with two dots between.
    let line = digit_line(&t);
    let twelve = ui.config.services.use_twelve_hour_clock;
    let size = t.font.large * 1.0;
    let hours = clock.hour_text(twelve);
    let style = TextStyle::new(size).weight(800.0).center();
    let (tw, _) = ui.p.measure(&hours, style);
    ui.p.text_gradient(&hours, segment(&mut pos, fit_len(tw, line)), style, a, b);
    let dots = segment(&mut pos, t.spacing.extra_small);
    let (cx, cy) = rect.center();
    match along {
        Along::Vertical => {
            let dot_y = dots.y + dots.h / 2.0;
            ui.p.circle(cx - 4.0, dot_y, 1.8, a);
            ui.p.circle(cx + 4.0, dot_y, 1.8, b);
        }
        Along::Horizontal => {
            let dot_x = dots.x + dots.w / 2.0;
            ui.p.circle(dot_x, cy - 4.0, 1.8, a);
            ui.p.circle(dot_x, cy + 4.0, 1.8, b);
        }
    }
    let minutes = format!("{:02}", clock.minute);
    let style = TextStyle::new(size).weight(300.0).center();
    let (tw, _) = ui.p.measure(&minutes, style);
    ui.p.text(
        &minutes,
        segment(&mut pos, fit_len(tw, line)),
        style,
        pal.on_surface,
    );
    if c.show_seconds {
        let seconds = format!("{:02}", clock.second);
        let style = TextStyle::new(t.font.normal).center();
        let (tw, _) = ui.p.measure(&seconds, style);
        ui.p.text(
            &seconds,
            segment(&mut pos, fit_len(tw, t.font.normal * 1.2)),
            style,
            pal.on_surface_variant,
        );
    }
}

#[derive(Clone, Copy)]
enum Status {
    Lock,
    Audio,
    Microphone,
    KbLayout,
    Network,
    Bluetooth,
    Battery,
}

// The capsule itself already owns the grouped action. Keep dedicated text
// input and microphone settings accessible without opening a second panel.
fn status_action(status: Status, grouped: bool) -> Option<Action> {
    match status {
        Status::KbLayout => Some(Action::ToggleKeyboard),
        Status::Microphone => Some(Action::OpenSoundSettings),
        Status::Lock => None,
        _ if grouped => None,
        Status::Audio => Some(Action::ToggleMute),
        Status::Network => Some(Action::ToggleWifi),
        Status::Bluetooth => Some(Action::ToggleBluetooth),
        Status::Battery => Some(Action::ToggleBattery),
    }
}

fn statuses(ui: &Ui) -> Vec<Status> {
    ui.config
        .bar
        .status_icons
        .iter()
        .filter(|e| e.enabled)
        .filter_map(|e| {
            Some(match e.id.as_str() {
                "lockStatus" if ui.state.caps_lock || ui.state.num_lock => Status::Lock,
                "audio" => Status::Audio,
                "microphone" => Status::Microphone,
                "kbLayout" if ui.state.keyboard.code().is_some() => Status::KbLayout,
                "network" => Status::Network,
                "bluetooth" if ui.state.bluetooth.is_some() => Status::Bluetooth,
                "battery" if ui.state.battery.is_some() => Status::Battery,
                _ => return None,
            })
        })
        .collect()
}

/// Height of one status row; the battery capsule is taller.
fn status_row(t: &crate::tokens::Tokens, status: Status, along: Along) -> f32 {
    match (status, along) {
        // Standing: the capsule with the percentage under it.
        (Status::Battery, Along::Vertical) => {
            t.icon.small * 1.1 + t.spacing.extra_small + t.font.small * 1.3
        }
        // Lying down: the capsule, its terminal, then the percentage.
        (Status::Battery, Along::Horizontal) => {
            t.icon.small * 1.1 + 3.0 + t.spacing.extra_small * 2.0 + t.font.small * 1.7
        }
        _ => t.icon.small + t.spacing.small,
    }
}

fn control_glyph_length(t: &crate::tokens::Tokens) -> f32 {
    t.icon.small + t.spacing.small
}

fn status_height(ui: &Ui, along: Along, grouped: bool) -> f32 {
    let t = ui.t;
    let shown = statuses(ui);
    if shown.is_empty() && !grouped {
        return 0.0;
    }
    let rows: f32 = shown.iter().map(|&s| status_row(t, s, along)).sum();
    let controls = if grouped { control_glyph_length(t) } else { 0.0 };
    (rows + controls).max(t.icon.small) + t.padding.medium * 2.0
}

pub fn network_icon(network: Option<Network>) -> char {
    match network {
        Some(Network::Ethernet) => icons::LAN,
        Some(Network::Wifi { bars, .. }) => match bars {
            0 => icons::SIGNAL_WIFI_0_BAR,
            1 => icons::NETWORK_WIFI_1_BAR,
            2 => icons::NETWORK_WIFI_2_BAR,
            3 => icons::NETWORK_WIFI_3_BAR,
            _ => icons::SIGNAL_WIFI_4_BAR,
        },
        Some(Network::Offline) | None => icons::WIFI_OFF,
    }
}

pub fn volume_icon(percent: f32, muted: bool) -> char {
    if muted {
        icons::VOLUME_OFF
    } else if percent >= 0.5 {
        icons::VOLUME_UP
    } else if percent > 0.0 {
        icons::VOLUME_DOWN
    } else {
        icons::VOLUME_MUTE
    }
}

/// A lightning bolt in a unit square, standing.
const BOLT: [(f32, f32); 6] = [
    (0.62, 0.0),
    (0.08, 0.58),
    (0.46, 0.58),
    (0.38, 1.0),
    (0.92, 0.40),
    (0.54, 0.40),
];

/// The battery as a capsule of liquid: standing on a vertical bar, with the
/// percentage under it; lying down on a horizontal one, with the percentage
/// beside it.
fn battery_capsule(ui: &mut Ui, area: Rect, percent: u8, charging: bool, along: Along) {
    let t = *ui.t;
    let pal = *ui.pal;
    let (a, b) = accents(ui);
    let low = percent <= 15 && !charging;
    let (from, to) = if low { (pal.error, pal.error) } else { (b, a) };
    let long = t.icon.small * 1.1;
    let thick = long * 0.58;
    let standing = along == Along::Vertical;
    let (cx, cy) = area.center();
    let (body, nub) = if standing {
        let body = Rect::new(
            cx - thick / 2.0,
            area.y + t.spacing.extra_small,
            thick,
            long,
        );
        let nub = Rect::new(cx - thick * 0.2, body.y - 2.5, thick * 0.4, 3.0);
        (body, nub)
    } else {
        let body = Rect::new(
            area.x + t.spacing.extra_small,
            cy - thick / 2.0,
            long,
            thick,
        );
        let nub = Rect::new(body.right() - 0.5, cy - thick * 0.2, 3.0, thick * 0.4);
        (body, nub)
    };
    // Terminal nub, shell, then the liquid.
    ui.p.rect(nub, 1.5, pal.outline);
    ui.p.rect(body, thick * 0.3, pal.surface_container_highest);
    let inner = body.inset(2.5);
    let fill = f32::from(percent.min(100)) / 100.0;
    let level = if standing { inner.h } else { inner.w } * fill;
    // The charger just plugged in or out: a few seconds of animation.
    let plug = crate::modules::battery::plug_phase(ui.state, ui.now);
    if let Some((plugged, t)) = plug {
        let fade = (1.0 - t).powf(0.6);
        let colour = if plugged { a } else { pal.outline };
        ui.p.glow(
            body,
            thick * 0.3,
            colour.with_alpha(0.55 * fade),
            6.0 + 4.0 * fade,
        );
    }
    if level > 0.5 {
        // Filling up from the bottom, or from the left.
        let liquid = if standing {
            Rect::new(inner.x, inner.bottom() - level, inner.w, level)
        } else {
            Rect::new(inner.x, inner.y, level, inner.h)
        };
        let radius = (inner.w.min(inner.h) * 0.3).min(level / 2.0);
        ui.p.rect_gradient(liquid, radius, from, to);
        // Plugged in: light runs along the liquid, twice.
        if let Some((true, t)) = plug {
            let run = (t * 2.0).fract();
            let clear = Color::rgba(1.0, 1.0, 1.0, 0.0);
            let light = Color::rgba(1.0, 1.0, 1.0, 0.55 * (1.0 - t));
            ui.p.clip(liquid);
            if standing {
                let band = inner.h * 0.35;
                let top = inner.bottom() - run * (inner.h + band);
                ui.p.rect_vgradient(Rect::new(inner.x, top, inner.w, band), 0.0, clear, light);
            } else {
                let band = inner.w * 0.35;
                let left = inner.x - band + run * (inner.w + band);
                ui.p.rect_gradient(Rect::new(left, inner.y, band, inner.h), 0.0, clear, light);
            }
            ui.p.unclip();
        }
    }
    // The bolt: beats in when plugged in, shrinks away when plugged out.
    let bolt = match plug {
        Some((true, t)) => Some(1.0 + 0.3 * (-((t - 0.08) * 14.0).powi(2)).exp()),
        Some((false, t)) => Some((1.0 - t * 3.0).max(0.0)),
        None => charging.then_some(1.0),
    };
    if let Some(scale) = bolt.filter(|s| *s > 0.01) {
        let (lx, ly) = body.center();
        // A small bolt lying along the battery, inside it, as light or dark
        // as what is under it asks.
        let tall = thick * 1.02 * scale;
        let points = BOLT.map(|(x, y)| {
            let (x, y) = ((x - 0.5) * tall * 0.72, (y - 0.5) * tall * 1.25);
            if standing {
                (lx + x, ly + y)
            } else {
                (lx + y, ly - x)
            }
        });
        // Dark on bright liquid, white on dark; where there is little
        // liquid, as the text.
        let light = 0.2126 * (from.r + to.r) + 0.7152 * (from.g + to.g) + 0.0722 * (from.b + to.b);
        let ink = if fill <= 0.5 {
            pal.on_surface
        } else if light > 0.9 {
            Color::rgba(0.06, 0.06, 0.07, 1.0)
        } else {
            Color::rgba(1.0, 1.0, 1.0, 1.0)
        };
        ui.p.shape(&points, ink, ink, None);
    }
    let label = if standing {
        Rect::new(area.x, body.bottom() + 2.0, area.w, t.font.small * 1.3)
    } else {
        let x = nub.right() + t.spacing.extra_small;
        Rect::new(x, area.y, (area.right() - x).max(0.0), area.h)
    };
    ui.p.text(
        &percent.to_string(),
        label,
        TextStyle::new(t.font.small * 0.85).weight(700.0).center(),
        if low { pal.error } else { pal.on_surface },
    );
}

fn status_icons(
    ui: &mut Ui, rect: Rect, state: &mut BarState, along: Along,
    grouped: bool, show_statuses: bool,
) {
    let t = *ui.t;
    let pal = *ui.pal;
    let (a, _) = accents(ui);
    ui.p.rect(rect, t.full, ui.layer);
    // Only an outline changes on hover: the glass keeps its normal tint.
    // Register the shared action first so the dedicated keyboard/mic
    // hits (registered below) take priority over it.
    if grouped {
        state.power = Some(rect);
        ui.click(rect, Action::ToggleSession);
    }
    let shown = if show_statuses { statuses(ui) } else { Vec::new() };
    let has_statuses = !shown.is_empty();
    let mut pos = along.span(rect).0 + t.padding.medium;
    for status in shown {
        let len = status_row(&t, status, along);
        let (cell, cx, cy) = match along {
            Along::Vertical => (
                Rect::new(rect.x, pos, rect.w, len),
                rect.center().0,
                pos + t.icon.small / 2.0,
            ),
            Along::Horizontal => (
                Rect::new(pos, rect.y, len, rect.h),
                pos + t.icon.small / 2.0,
                rect.center().1,
            ),
        };
        match status {
            Status::Lock => {
                ui.p.icon(icons::KEYBOARD_CAPSLOCK, cx, cy, t.icon.small, 1.0, a);
            }
            Status::Audio => {
                let (percent, muted) = ui
                    .state
                    .volume
                    .map_or((0.0, true), |v| (f32::from(v.percent) / 100.0, v.muted));
                ui.p.icon(volume_icon(percent, muted), cx, cy, t.icon.small, 1.0, a);
            }
            Status::Microphone => {
                ui.p.icon(icons::MIC, cx, cy, t.icon.small, 1.0, a);
            }
            Status::KbLayout => {
                let code = ui.state.keyboard.code().unwrap_or_default();
                // Three letters fit the same place as two.
                let size = if code.len() > 2 {
                    t.font.small * 0.95
                } else {
                    t.font.smaller
                };
                let style = TextStyle::new(size).weight(700.0).center();
                ui.p.text(code, cell, style, a);
                // The languages come out beside it.
                state.keyboard = Some(cell);
            }
            Status::Network => {
                let online = !matches!(ui.state.network, Some(Network::Offline) | None);
                let colour = if online { a } else { pal.outline };
                let icon = network_icon(ui.state.network);
                ui.p.icon(icon, cx, cy, t.icon.small, 1.0, colour);
                // The Wi-Fi panel comes out beside it.
                state.network = Some(cell);
            }
            Status::Bluetooth => {
                let (icon, colour) = if ui.state.bluetooth == Some(true) {
                    (icons::BLUETOOTH, a)
                } else {
                    (icons::BLUETOOTH_DISABLED, pal.outline)
                };
                ui.p.icon(icon, cx, cy, t.icon.small, 1.0, colour);
                // The Bluetooth panel comes out beside it.
                state.bluetooth = Some(cell);
            }
            Status::Battery => {
                if let Some(battery) = ui.state.battery {
                    battery_capsule(ui, cell, battery.percent, battery.charging, along);
                    state.battery = Some(cell);
                }
            }
        }
        if let Some(action) = status_action(status, grouped) {
            ui.click(cell, action);
            if grouped && ui.hovered(cell) {
                // Subtle click affordance; the outer capsule outline remains
                // continuous while the pointer crosses this dedicated cell.
                ui.p.outline(cell, t.full, 1.0, pal.on_surface.with_alpha(0.12));
            }
        }
        pos += len;
    }
    if grouped {
        if ui.hovered(rect) {
            ui.p.outline(rect, t.full, 1.0, pal.on_surface.with_alpha(0.24));
        }
        // The controls symbol is always present, even on a desktop PC or
        // with every status indicator hidden by the user's settings.
        let (cx, cy) = if !has_statuses {
            rect.center()
        } else {
            let centre = pos + control_glyph_length(&t) / 2.0;
            match along {
                Along::Vertical => (rect.center().0, centre),
                Along::Horizontal => (centre, rect.center().1),
            }
        };
        control_glyph(ui, cx, cy, t.icon.small, pal.on_surface);
    }
}

/// Two compact slider tracks, drawn directly instead of using a power icon.
/// The knobs and strokes share a single legible theme colour.
fn control_glyph(ui: &mut Ui, cx: f32, cy: f32, side: f32, ink: Color) {
    let length = side * 0.88;
    let stroke = (side * 0.105).max(1.0);
    let knob = side * 0.17;
    for (dy, dx) in [(-side * 0.23, -side * 0.18), (side * 0.23, side * 0.18)] {
        ui.p.rect(Rect::new(cx - length / 2.0, cy + dy - stroke / 2.0,
            length, stroke), stroke / 2.0, ink);
        ui.p.circle(cx + dx, cy + dy, knob, ink);
    }
}

/// The user's picture in a gradient ring, brighter under the pointer.
pub fn avatar(
    ui: &mut Ui,
    shape: Rect,
    picture: &norbanner_shell::icons::IconImage,
    (a, b): (Color, Color),
    hovered: bool,
) {
    let side = shape.w;
    ui.p.glow(
        shape,
        side / 2.0,
        a.with_alpha(if hovered { 0.75 } else { 0.2 }),
        if hovered { 12.0 } else { 5.0 },
    );
    ui.p.rect_gradient(shape, side / 2.0, a, b);
    let inner = shape.inset((side * 0.07).max(2.0));
    ui.p.image(
        crate::state::image_key("avatar"),
        picture,
        inner,
        inner.w / 2.0,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bar_logo_color_preserves_alpha_and_opaque_images() {
        let original = IconImage { width: 2, height: 1, bgra: vec![0, 0, 0, 0, 128, 128, 128, 128] };
        assert_eq!(tinted_logo(&original, 0xffcf24).bgra, vec![0, 0, 0, 0, 18, 104, 128, 128]);
        let opaque = IconImage { width: 1, height: 1, bgra: vec![12, 34, 56, 255] };
        assert_eq!(tinted_logo(&opaque, 0xffffff), opaque);
        assert_eq!(logo_colour(BarLogoColorMode::Adaptive, "", true, Some(Color::from_u32(0x123456))), Some(0x123456));
        assert_eq!(logo_colour(BarLogoColorMode::Adaptive, "", false, Some(Color::from_u32(0x123456))), Some(0xffffff));
        assert_eq!(logo_colour(BarLogoColorMode::Adaptive, "", true, None), Some(0xffffff));
        assert_eq!(logo_colour(BarLogoColorMode::Adaptive, "", false, None), Some(0xffffff));
        assert_eq!(logo_colour(BarLogoColorMode::White, "", true, None), Some(0xffffff));
        assert_eq!(logo_colour(BarLogoColorMode::Original, "", true, None), None);
    }

    #[test]
    fn bar_logo_color_cache_reuses_only_the_current_colour() {
        let source = Arc::new(IconImage { width: 1, height: 1, bgra: vec![0, 0, 0, 128] });
        let (_, first) = cached_logo(source.clone(), Some(0x123456));
        let (_, same) = cached_logo(source.clone(), Some(0x123456));
        let (_, changed) = cached_logo(source.clone(), Some(0x654321));
        let (_, returned) = cached_logo(source, Some(0x123456));
        assert_eq!(first, same);
        assert_ne!(first, changed);
        assert_ne!(first, returned);
    }

    #[test]
    fn bar_logo_color_matches_the_active_music_palette() {
        let primary = Color::from_u32(0xff8291);
        let cover = Color::from_u32(0xe60013);
        let mut state = crate::state::SystemState {
            cover_color: Some(cover),
            music_palette_active: true,
            ..Default::default()
        };
        assert_eq!(state.music_accent(primary), Some(primary));
        assert_eq!(logo_colour(BarLogoColorMode::Adaptive, "", true, state.music_accent(primary)), Some(0xff8291));
        assert_eq!(logo_colour(BarLogoColorMode::Adaptive, "", false, state.music_accent(primary)), Some(0xffffff));
        state.music_palette_active = false;
        assert_eq!(state.music_accent(primary), Some(cover));
        assert_eq!(logo_colour(BarLogoColorMode::Custom, "#123456", true, state.music_accent(primary)), Some(0x123456));
    }

    #[test]
    fn bar_logo_size_keeps_artwork_within_slot() {
        use norbanner_config::BarLogoSize::*;
        for hovered in [false, true] {
            for mewon in [false, true] {
                assert!(logo_scale(Small, hovered, mewon) < logo_scale(Medium, hovered, mewon));
                assert!(logo_scale(Medium, hovered, mewon) < logo_scale(Large, hovered, mewon));
                assert!(logo_scale(Large, hovered, mewon) <= 1.0);
            }
            assert_eq!(logo_scale(Small, hovered, true), logo_scale(Medium, hovered, false));
            assert!(logo_scale(Medium, hovered, true) > logo_scale(Medium, hovered, false));
            assert!(logo_scale(Large, hovered, true) > logo_scale(Large, hovered, false));
        }
        assert_eq!(logo_scale(Large, false, false), 0.82);
        assert_eq!(logo_scale(Medium, false, true), 0.90);
        assert_eq!(logo_scale(Large, false, true), 0.97);
    }

    #[test]
    fn bar_app_icon_sizes_preserve_medium_and_fit_the_tile() {
        use norbanner_config::BarAppIconSize::*;
        for hover in [false, true] {
            let small = app_icon_inset(Small, hover);
            let medium = app_icon_inset(Medium, hover);
            let large = app_icon_inset(Large, hover);
            assert!(small > medium && medium > large);
            assert!(large >= 0.0 && small < 0.5);
        }
        assert_eq!(app_icon_inset(Medium, false), 0.10);
        assert_eq!(app_icon_inset(Medium, true), 0.06);
    }

    #[test]
    fn control_centre_group_merges_without_changing_saved_order() {
        assert_eq!(
            group_control_entries(vec![Entry::Logo, Entry::Power, Entry::Clock,
                Entry::StatusIcons, Entry::Tray], true),
            vec![Entry::Logo, Entry::Clock, Entry::GroupedStatus, Entry::Tray]
        );
        assert_eq!(
            group_control_entries(vec![Entry::StatusIcons, Entry::Clock], true),
            vec![Entry::StatusIcons, Entry::Clock]
        );
        assert_eq!(
            group_control_entries(vec![Entry::Power], true),
            vec![Entry::Power]
        );
        assert_eq!(
            group_control_entries(vec![Entry::StatusIcons, Entry::Power], false),
            vec![Entry::StatusIcons]
        );
        assert_eq!(
            group_control_entries(vec![Entry::Power, Entry::StatusIcons, Entry::Power,
                Entry::StatusIcons], true),
            vec![Entry::GroupedStatus]
        );
    }

    #[test]
    fn control_centre_group_preserves_language_and_legacy_shortcuts() {
        for status in [Status::Network, Status::Audio, Status::Bluetooth, Status::Battery] {
            assert!(status_action(status, true).is_none());
            assert!(status_action(status, false).is_some());
        }
        assert_eq!(status_action(Status::KbLayout, true), Some(Action::ToggleKeyboard));
        assert_eq!(status_action(Status::Microphone, true), Some(Action::OpenSoundSettings));
    }

    #[test]
    fn many_windows_fit_the_badge() {
        assert_eq!(count_label(2), "2");
        assert_eq!(count_label(9), "9");
        assert_eq!(count_label(23), "9+");
    }

    #[test]
    fn the_axis_follows_the_bar_shape() {
        let tall = Rect::new(0.0, 0.0, 40.0, 800.0);
        let wide = Rect::new(0.0, 0.0, 800.0, 40.0);
        assert!(matches!(Along::of(tall), Along::Vertical));
        assert!(matches!(Along::of(wide), Along::Horizontal));
        assert_eq!(Along::Vertical.span(tall), (0.0, 800.0));
        assert_eq!(Along::Horizontal.span(wide), (0.0, 800.0));
    }

    #[test]
    fn custom_bar_spacing_expands_towards_screen_edges_without_overflow() {
        let mut config = norbanner_config::Config::first_run();
        config.bar.distribution = norbanner_config::BarDistribution::Custom;
        let tokens = crate::tokens::Tokens::new(&config);
        let fit = Fit::levels(3)[0];
        let items = [Item::fixed(44.0), Item::fixed(120.0), Item::fixed(24.0),
            Item::fixed(88.0), Item::fixed(124.0)];
        for width in [800.0, 1366.0, 1920.0, 2560.0] {
            let available = width - 70.0;
            config.bar.custom_spacing = 24.0;
            let base = bar_spacing(&config, &tokens, fit);
            let old = expanded_custom_gap(&config, fit, &items, available, base);
            assert_eq!(old, base);
            config.bar.custom_spacing = 62.0;
            let middle = expanded_custom_gap(&config, fit, &items, available, base);
            config.bar.custom_spacing = 100.0;
            let max = expanded_custom_gap(&config, fit, &items, available, base);
            assert!(max >= middle && middle >= old);
            assert!(layout::needed(&items, max) <= available + 0.1);
            assert!(layout::needed(&items, max) >= available * 0.93);
            let bar = Rect::new(0.0, 0.0, width, 60.0);
            let slots = layout::flex(&items, 35.0, available, max, Justify::Center);
            let pill = floating_bar_rect(bar, &slots).unwrap();
            assert!(pill.w >= width * 0.90 && pill.w < width * 0.98);
        }
        let crowded = Fit::levels(3)[1];
        let base = bar_spacing(&config, &tokens, crowded);
        assert_eq!(expanded_custom_gap(&config, crowded, &items, 440.0, base), base);
        assert_eq!(expanded_custom_gap(&config, fit, &[Item::fixed(44.0)], 1200.0, base), base);
    }

    #[test]
    fn fit_levels_keep_weather_and_reduce_optional_content() {
        let groups = [5, 17, 4];
        let budget = |i| tile_budget(groups.iter().copied(), 1, i, 10);
        assert_eq!([budget(0), budget(1), budget(2)], [0, 10, 0]);
        let budget = |i| tile_budget(groups.iter().copied(), 2, i, 10);
        assert_eq!([budget(0), budget(1), budget(2)], [5, 1, 4]);
        let levels = Fit::levels(3);
        assert_eq!(levels.len(), 5);
        assert_eq!(levels[0].max_tiles, 3);
        assert!(!levels[0].compact_music && !levels[0].compact_gaps);
        assert!(levels[1].compact_music && levels[1].compact_gaps);
        assert_eq!(levels.iter().skip(2).map(|fit| fit.max_tiles).collect::<Vec<_>>(), vec![2, 1, 0]);
        assert!(levels.iter().all(|fit| !fit.no_tray));
        let mut config = norbanner_config::Config::first_run();
        let tokens = crate::tokens::Tokens::new(&config);
        let balanced = bar_spacing(&config, &tokens, levels[0]);
        config.bar.distribution = norbanner_config::BarDistribution::Compact;
        assert!(bar_spacing(&config, &tokens, levels[0]) < balanced);
        config.bar.distribution = norbanner_config::BarDistribution::Custom;
        config.bar.custom_spacing = 24.0;
        assert!(bar_spacing(&config, &tokens, levels[1]) <= bar_spacing(&config, &tokens, levels[0]));
    }
}

#[cfg(test)]
mod floating_bar_tests {
    use super::*;

    #[test]
    fn floating_bar_geometry_hugs_visible_slots() {
        let strip = Rect::new(0.0, 700.0, 1000.0, 60.0);
        let slots = [Some((300.0, 50.0)), None, Some((370.0, 330.0))];
        let pill = floating_bar_rect(strip, &slots).unwrap();
        assert!(pill.x > 200.0 && pill.right() < 800.0);
        assert!(pill.y > strip.y && pill.bottom() < strip.bottom());
        assert!(floating_bar_contains(pill, 320.0, 730.0));
        assert!(!floating_bar_contains(pill, pill.x + 0.5, pill.y + 0.5));
        assert!(!floating_bar_contains(pill, 100.0, 730.0));
    }

    #[test]
    fn floating_bar_vertical_and_empty_slots() {
        let strip = Rect::new(0.0, 0.0, 60.0, 1000.0);
        let pill = floating_bar_rect(strip, &[None, Some((400.0, 200.0))]).unwrap();
        assert!(pill.x > 0.0 && pill.right() < strip.right());
        assert!(pill.y > 300.0 && pill.bottom() < 700.0);
        assert!(floating_bar_rect(strip, &[None, Some((0.0, 0.0))]).is_none());
    }
}

#[cfg(test)]
mod floating_bar_motion_tests {
    use super::*;

    #[test]
    fn floating_bar_outline_morphs_on_all_four_edges() {
        for strip in [
            Rect::new(0.0, 700.0, 1000.0, 60.0),
            Rect::new(0.0, 0.0, 1000.0, 60.0),
            Rect::new(0.0, 0.0, 60.0, 1000.0),
            Rect::new(940.0, 0.0, 60.0, 1000.0),
        ] {
            let pill = floating_bar_rect(strip, &[Some((300.0, 400.0))]).unwrap();
            let normal = floating_bar_shape(strip, pill, 0.0);
            let half = floating_bar_shape(strip, pill, 0.5);
            let compact = floating_bar_shape(strip, pill, 1.0);
            let along = Along::of(strip);
            assert_eq!(normal.rect, strip);
            assert_eq!(normal.radius, 0.0);
            assert_eq!(compact.rect, pill);
            assert_eq!(compact.radius, pill.w.min(pill.h) / 2.0);
            assert!(along.span(normal.rect).1 > along.span(half.rect).1);
            assert!(along.span(half.rect).1 > along.span(compact.rect).1);
            assert!((half.radius - compact.radius * 0.5).abs() < 0.01);
            let (cross, len) = along.cross(strip);
            let p = along.rect((500.0, 0.0), (cross + len / 2.0, 0.0));
            assert!(norbanner_core::sdf::rounded_box(p.x, p.y, &half.rect, half.radius) < 0.0);
        }
    }

    #[test]
    fn floating_bar_neon_has_no_new_seam_at_normal_screen_edge() {
        let strip = Rect::new(0.0, 700.0, 1000.0, 60.0);
        let extended = floating_bar_normal_outline(strip, norbanner_config::Side::Bottom);
        assert_eq!(extended.y, strip.y);
        assert!(extended.x < strip.x && extended.right() > strip.right());
        assert!(extended.bottom() > strip.bottom());
        let pill = floating_bar_rect(strip, &[Some((300.0, 400.0))]).unwrap();
        let nearly_normal = floating_bar_shape(extended, pill, 0.001);
        assert!(norbanner_core::sdf::rounded_box(500.0, 759.0,
            &nearly_normal.rect, nearly_normal.radius) < -10.0);
    }

    #[test]
    fn floating_bar_items_move_between_normal_and_compact_slots() {
        let normal = [Some((20.0, 40.0)), Some((900.0, 40.0))];
        let compact = [Some((400.0, 40.0)), Some((460.0, 40.0))];
        assert_eq!(floating_bar_interpolate_slots(&normal, &compact, 0.0), normal);
        assert_eq!(floating_bar_interpolate_slots(&normal, &compact, 1.0), compact);
        assert_eq!(floating_bar_interpolate_slots(&normal, &compact, 0.5),
            vec![Some((210.0, 40.0)), Some((680.0, 40.0))]);
    }
}

