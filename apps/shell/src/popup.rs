//! Norbanner's own right-click menu: rounded, in the theme's colours, with
//! a soft shadow, icons, a hover highlight, a short fade-in, submenus and
//! the keyboard. Windows' own commands (Open with, Send to, New…) are read
//! from the menu Windows builds and shown the same way.
//!
//! `run` is modal, like Windows' `TrackPopupMenu`: it pumps messages until
//! an item is chosen or the menu is dismissed, then returns.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use norbanner_core::geom::Rect;
use norbanner_shell::icons::IconImage;
use norbanner_theme::Palette;
use windows::{
    Win32::{
        Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
            Input::KeyboardAndMouse::{
                GetCapture, ReleaseCapture, SetCapture, VK_DOWN, VK_ESCAPE, VK_LEFT, VK_RETURN,
                VK_RIGHT, VK_SPACE, VK_UP,
            },
            WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
                GetForegroundWindow, IDC_ARROW, LWA_ALPHA, LoadCursorW, MSG,
                MsgWaitForMultipleObjects, PM_REMOVE, PeekMessageW, QS_ALLINPUT, RegisterClassW,
                SW_SHOWNOACTIVATE, SetLayeredWindowAttributes, ShowWindow, TranslateMessage,
                WM_KEYDOWN, WM_LBUTTONDBLCLK, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDBLCLK,
                WM_MBUTTONDOWN, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_QUIT, WM_RBUTTONDBLCLK, WM_RBUTTONDOWN,
                WM_RBUTTONUP, WM_SYSKEYDOWN, WNDCLASSW, WS_EX_LAYERED,
                WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
            },
        },
    },
    core::w,
};

use crate::render::{Gpu, Liquid, Picture, Surface, paint::TextStyle};

/// One line of a menu.
#[derive(Clone, Default)]
pub struct Node {
    pub id: u32,
    pub label: String,
    pub glyph: Option<char>,
    pub image: Option<Arc<IconImage>>,
    pub checked: bool,
    pub disabled: bool,
    /// The default command (Open), in bold as Explorer shows it.
    pub bold: bool,
    pub separator: bool,
    pub children: Vec<Node>,
    /// A Windows submenu still to be filled in (it fills when it opens).
    pub lazy: Option<isize>,
}

impl Node {
    pub fn item(id: u32, label: impl Into<String>) -> Self {
        Self {
            id,
            label: label.into(),
            ..Self::default()
        }
    }

    pub fn separator() -> Self {
        Self {
            separator: true,
            ..Self::default()
        }
    }

    fn opens(&self) -> bool {
        !self.children.is_empty() || self.lazy.is_some()
    }

    fn selectable(&self) -> bool {
        !self.separator && !self.disabled
    }
}

// Sizes in logical pixels.
const SHADOW: f32 = 18.0;
const PAD: f32 = 6.0;
const ROW: f32 = 34.0;
const GAP: f32 = 9.0;
const SCROLL_EDGE: f32 = 22.0;
const RADIUS: f32 = 14.0;
const FONT: f32 = 13.0;
const MIN_W: f32 = 210.0;
const MAX_W: f32 = 380.0;
const FADE: Duration = Duration::from_millis(130);
const SUBMENU_DELAY: Duration = Duration::from_millis(180);

struct Level {
    hwnd: HWND,
    surface: Surface,
    /// What was behind the menu as it opened, for liquid glass.
    behind: Option<Picture>,
    /// The glass's veil where that shows live instead.
    veil: f32,
    items: Vec<Node>,
    /// The menu's card on screen, in physical pixels (the window adds the
    /// shadow around it).
    card: RECT,
    scale: f32,
    hover: Option<usize>,
    /// First displayed row. A long menu stays within the monitor.
    first: usize,
    scrolling: bool,
    /// The row in the preceding level whose submenu this actually is.
    /// Hover can move to a different row before this child closes.
    parent_row: Option<usize>,
    opened: Instant,
    dirty: bool,
}

impl Drop for Level {
    fn drop(&mut self) {
        // SAFETY: Destroys our own window.
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

const CLASS: windows::core::PCWSTR = w!("NorbannerMenu");

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // Everything is handled by the menu's own loop; the rest is default.
    // SAFETY: Default handling of a message to our own window.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

fn register() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        // SAFETY: Registers a window class with a static name and procedure.
        unsafe {
            let Ok(instance) = GetModuleHandleW(None) else {
                return;
            };
            let class = WNDCLASSW {
                lpfnWndProc: Some(wndproc),
                hInstance: instance.into(),
                lpszClassName: CLASS,
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                ..Default::default()
            };
            RegisterClassW(&class);
        }
    });
}

/// Colours of the menu, from the theme.
#[derive(Clone, Copy)]
pub struct Look {
    pub palette: Palette,
    pub material: norbanner_config::SystemMaterial,
    pub transparency: f32,
    /// The desktop moves: the glass shows it live, not a still picture.
    pub moving: bool,
}

thread_local! {
    static POPUP_ACTIVE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// While a context menu takes the mouse, it handles its own dismissal.
pub(crate) fn active() -> bool {
    POPUP_ACTIVE.with(|active| active.get())
}

/// Shows `items` at the screen point (`x`, `y`) and waits: the chosen
/// item's id, or `None` when dismissed. `fill` fills a Windows submenu the
/// first time it opens.
pub fn run(
    gpu: &Gpu,
    owner: HWND,
    x: i32,
    y: i32,
    items: Vec<Node>,
    look: Look,
    fill: &mut dyn FnMut(isize) -> Vec<Node>,
) -> Option<u32> {
    register();
    let mut menu = Menu {
        gpu,
        look,
        levels: Vec::new(),
        pending: None,
    };
    menu.open(items, POINT { x, y }, None)?;
    // The first level takes the keyboard (borrowing the front app's input,
    // as Windows may refuse a plain request and the menu would close at
    // once); the mouse goes to it wherever it is, so a click elsewhere
    // closes the menu.
    let root = menu.levels[0].hwnd;
    POPUP_ACTIVE.with(|active| active.set(true));
    crate::app::take_focus(root);
    // SAFETY: Our own window.
    unsafe { SetCapture(root) };
    let result = menu.pump(owner, fill);
    // SAFETY: Releases the capture taken above.
    unsafe {
        let _ = ReleaseCapture();
    }
    menu.levels.clear();
    POPUP_ACTIVE.with(|active| active.set(false));
    result
}

struct Menu<'a> {
    gpu: &'a Gpu,
    look: Look,
    levels: Vec<Level>,
    /// A submenu to open once the pointer has rested on its item.
    pending: Option<(SubmenuTarget, Instant)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SubmenuTarget {
    Open { level: usize, row: usize },
    Close { level: usize },
}

/// Hover is not the owner of an open child. Children remember their real
/// parent row, so moving to a sibling always starts a new dwell.
fn submenu_target(level: usize, row: Option<usize>, opens: bool, child: Option<usize>) -> Option<SubmenuTarget> {
    match (row, opens, child) {
        (Some(row), true, Some(owner)) if row == owner => None,
        (Some(row), true, _) => Some(SubmenuTarget::Open { level, row }),
        (_, _, Some(_)) => Some(SubmenuTarget::Close { level }),
        _ => None,
    }
}

/// Moving within the same row must not restart its timer. A move into a
/// child or out of the menu cancels a pending operation on another level.
fn schedule_submenu(pending: &mut Option<(SubmenuTarget, Instant)>, target: Option<SubmenuTarget>, now: Instant) {
    if pending.as_ref().map(|(old, _)| *old) != target {
        *pending = target.map(|target| (target, now));
    }
}

fn due_submenu(pending: &mut Option<(SubmenuTarget, Instant)>, now: Instant) -> Option<SubmenuTarget> {
    if pending.as_ref().is_some_and(|(_, since)| now.saturating_duration_since(*since) >= SUBMENU_DELAY) {
        pending.take().map(|(target, _)| target)
    } else {
        None
    }
}

/// How the pointer or a key changed the menu.
enum Step {
    Stay,
    Close,
    Choose(u32),
}

impl Menu<'_> {
    /// Opens a level showing `items`: at `at` for the first, beside
    /// `parent` (its item's rectangle on screen) for a submenu.
    fn open(&mut self, items: Vec<Node>, at: POINT, parent: Option<(RECT, usize)>) -> Option<()> {
        // SAFETY: Read-only monitor queries.
        let (work, scale) = unsafe {
            let monitor = MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST);
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            let _ = GetMonitorInfoW(monitor, &mut info);
            let (mut dpi, mut dpi_y) = (96u32, 96u32);
            let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y);
            (info.rcWork, dpi as f32 / 96.0)
        };
        let (w, h) = self.measure(&items);
        let cw = ((w * scale).round() as i32).min((work.right - work.left).max(1));
        let full_height = (h * scale).round() as i32;
        // Reserve a little space so the shadow stays inside the work area.
        let ch = full_height.min((work.bottom - work.top - (SHADOW * scale * 2.0) as i32).max(1));
        let scrolling = full_height > ch;
        // Place the card: below-right of the point, or beside the parent
        // item; flipped where the screen ends.
        let (mut left, mut top) = match parent {
            None => (at.x, at.y),
            Some((item, _)) => (
                item.right - (4.0 * scale) as i32,
                item.top - (PAD * scale) as i32,
            ),
        };
        if left + cw > work.right {
            left = match parent {
                None => at.x - cw,
                Some((item, _)) => item.left - cw + (4.0 * scale) as i32,
            };
        }
        if top + ch > work.bottom {
            top = match parent {
                None => at.y - ch,
                Some(_) => work.bottom - ch,
            };
        }
        left = left.clamp(work.left, (work.right - cw).max(work.left));
        top = top.clamp(work.top, (work.bottom - ch).max(work.top));
        let card = RECT {
            left,
            top,
            right: left + cw,
            bottom: top + ch,
        };
        let margin = (SHADOW * scale).round() as i32;
        let (ww, wh) = (cw + margin * 2, ch + margin * 2);
        // SAFETY: A popup of our class; destroyed when its level drops.
        let hwnd = unsafe {
            let instance = GetModuleHandleW(None).ok()?;
            let hwnd = CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_TOPMOST | WS_EX_LAYERED,
                CLASS,
                w!("Norbanner menu"),
                WS_POPUP,
                left - margin,
                top - margin,
                ww,
                wh,
                None,
                None,
                Some(instance.into()),
                None,
            )
            .ok()?;
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
            hwnd
        };
        let surface = match self.gpu.surface(hwnd, ww as u32, wh as u32) {
            Ok(surface) => surface,
            Err(_) => {
                // SAFETY: Our own window, never shown.
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                return None;
            }
        };
        let glass = self.look.material != norbanner_config::SystemMaterial::Solid && self.look.transparency > 0.0;
        let live = if glass { crate::ui::live_veil(self.look.moving, card) } else { None };
        let behind = (glass && live.is_none()).then_some(()).and_then(|_| {
            let image = norbanner_shell::wallpaper::snapshot(RECT {
                left: left - margin,
                top: top - margin,
                right: left - margin + ww,
                bottom: top - margin + wh,
            })?;
            self.gpu.picture(&image, image.width, image.height)
        });
        let mut level = Level {
            hwnd,
            surface,
            behind,
            // Keep the desktop's own glass tone; only an actual app
            // behind the menu needs the stronger readability veil.
            veil: live.unwrap_or(0.0),
            items,
            card,
            scale,
            hover: None,
            first: 0,
            scrolling,
            parent_row: parent.map(|(_, row)| row),
            opened: Instant::now(),
            dirty: true,
        };
        draw(self.gpu, self.look, &mut level);
        // SAFETY: Shows our own window without taking the focus.
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        self.levels.push(level);
        Some(())
    }

    /// The card's size for `items`, in logical pixels.
    fn measure(&self, items: &[Node]) -> (f32, f32) {
        let style = TextStyle::new(FONT).weight(500.0);
        let mut widest: f32 = 0.0;
        let mut height = PAD * 2.0;
        for item in items {
            if item.separator {
                height += GAP;
                continue;
            }
            height += ROW;
            widest = widest.max(self.gpu.measure(&item.label, style).0);
        }
        // Icon, gap, text, gap, arrow or check.
        let width =
            (14.0 + 20.0 + 12.0 + widest + 16.0 + 20.0 + 14.0 + PAD * 2.0).clamp(MIN_W, MAX_W);
        (width, height)
    }

    /// Visible complete rows, with their actual item indices. Drawing and
    /// hit testing use the same viewport, never the hidden rows.
    fn rows(level: &Level) -> Vec<(usize, RECT)> {
        let s = level.scale;
        let edge = if level.scrolling { SCROLL_EDGE } else { 0.0 };
        let available = ((level.card.bottom - level.card.top) as f32 / s - PAD * 2.0 - edge * 2.0).max(ROW);
        let mut y = level.card.top as f32 + (PAD + edge) * s;
        visible_rows(&level.items, level.first, available).map(|i| {
            let h = row_height(&level.items[i]) * s;
            let r = RECT { left: level.card.left + (PAD * s) as i32, top: y as i32,
                right: level.card.right - (PAD * s) as i32, bottom: (y + h) as i32 };
            y += h;
            (i, r)
        }).collect()
    }

    fn available(level: &Level) -> f32 {
        ((level.card.bottom - level.card.top) as f32 / level.scale
            - PAD * 2.0 - if level.scrolling { SCROLL_EDGE * 2.0 } else { 0.0 }).max(ROW)
    }

    fn scroll_edge(level: &Level, point: POINT) -> i32 {
        if !level.scrolling { return 0; }
        let margin = ((PAD + SCROLL_EDGE) * level.scale) as i32;
        if point.y < level.card.top + margin { -1 }
        else if point.y >= level.card.bottom - margin { 1 }
        else { 0 }
    }

    fn scroll(&mut self, depth: usize, by: i32) {
        let level = &mut self.levels[depth];
        if !level.scrolling { return; }
        let last = last_page_start(&level.items, Self::available(level));
        let first = (level.first as i64 + i64::from(by)).clamp(0, last as i64) as usize;
        if first != level.first {
            level.first = first;
            level.hover = None; // a wheel does not select a different action
            level.dirty = true;
            self.pending = None;
            self.levels.truncate(depth + 1);
        }
    }

    fn reveal_row(&mut self, depth: usize, row: usize) {
        let level = &mut self.levels[depth];
        if !level.scrolling { return; }
        let available = Self::available(level);
        let previous = level.first;
        if row < level.first { level.first = row; }
        while !visible_rows(&level.items, level.first, available).contains(&row) && level.first < row {
            level.first += 1;
        }
        level.first = level.first.min(last_page_start(&level.items, available));
        if previous != level.first { level.dirty = true; }
    }

}

fn row_height(item: &Node) -> f32 { if item.separator { GAP } else { ROW } }

fn visible_rows(items: &[Node], start: usize, available: f32) -> std::ops::Range<usize> {
    let start = start.min(items.len());
    let mut height = 0.0;
    let mut end = start;
    while end < items.len() {
        let row = row_height(&items[end]);
        if end > start && height + row > available + 0.01 { break; }
        height += row;
        end += 1;
    }
    start..end
}

fn last_page_start(items: &[Node], available: f32) -> usize {
    let mut height = 0.0;
    let mut first = items.len();
    while first > 0 {
        let row = row_height(&items[first - 1]);
        if first < items.len() && height + row > available + 0.01 { break; }
        height += row;
        first -= 1;
    }
    first
}


fn draw(gpu: &Gpu, look: Look, level: &mut Level) {
    level.dirty = false;
    let s = level.scale;
    let pal = look.palette;
    let margin = SHADOW;
    let card = Rect::new(
        margin,
        margin,
        (level.card.right - level.card.left) as f32 / s,
        (level.card.bottom - level.card.top) as f32 / s,
    );
    // Fades in while sliding down a little.
    let t = (level.opened.elapsed().as_secs_f32() / FADE.as_secs_f32()).clamp(0.0, 1.0);
    let ease = 1.0 - (1.0 - t).powi(3);
    let shift = (1.0 - ease) * -6.0;
    let items = level.items.clone();
    let hover = level.hover;
    let scrolling = level.scrolling;
    let visible = visible_rows(&items, level.first, Menu::available(level));
    let has_before = visible.start > 0;
    let has_after = visible.end < items.len();
    let glass = crate::ui::material_glass(look.material, look.transparency, pal.surface)
        .map(|(material, colour)| {
            (Liquid { behind: level.behind.clone(), veil: level.veil, ..material }, colour)
        });
    let _ = gpu.frame_clear(&mut level.surface, 96.0 * s, |p| {
        p.glass = glass;
        p.faded(ease, |p| {
            let card = Rect::new(card.x, card.y + shift, card.w, card.h);
            if !p.lens(card, RADIUS) {
                p.glow(card, RADIUS, pal.shadow.with_alpha(0.55), SHADOW * 0.9);
                let opacity = match look.material {
                    norbanner_config::SystemMaterial::Solid => 1.0,
                    norbanner_config::SystemMaterial::Glass => norbanner_config::frosted_material_tint(look.transparency),
                    norbanner_config::SystemMaterial::Liquid => {
                        let fill = norbanner_config::material_fill(look.transparency);
                        0.26 * (1.0 - fill) + fill
                    }
                };
                p.rect(card, RADIUS, pal.surface_container.with_alpha(opacity));
                // A hairline edge, lighter at the top: depth on dark themes.
                p.rect_vgradient(
                    card,
                    RADIUS,
                    pal.on_surface.with_alpha(0.07),
                    pal.on_surface.with_alpha(0.0),
                );
            }
            let edge = if scrolling { SCROLL_EDGE } else { 0.0 };
            let mut y = card.y + PAD + edge;
            for i in visible.clone() {
                let item = &items[i];
                if item.separator {
                    p.rect(
                        Rect::new(card.x + 14.0, y + GAP / 2.0 - 0.5, card.w - 28.0, 1.0),
                        0.5,
                        pal.outline_variant.fade(0.7),
                    );
                    y += GAP;
                    continue;
                }
                let row = Rect::new(card.x + PAD, y, card.w - PAD * 2.0, ROW);
                let hovered = hover == Some(i) && !item.disabled;
                if hovered {
                    p.rect(row, 9.0, pal.primary.with_alpha(0.16));
                }
                let ink = if item.disabled {
                    pal.on_surface.with_alpha(0.38)
                } else if hovered {
                    pal.on_surface
                } else {
                    pal.on_surface.with_alpha(0.92)
                };
                let icon_x = row.x + 8.0;
                let (_, cy) = row.center();
                if let Some(image) = &item.image {
                    let key =
                        crate::state::image_key(&format!("menu:{}:{}", item.label, image.width));
                    p.image_fit(key, image, Rect::new(icon_x, cy - 9.0, 18.0, 18.0));
                } else if let Some(glyph) = item.glyph {
                    let tint = if hovered {
                        pal.primary
                    } else {
                        pal.on_surface_variant
                    };
                    p.icon(
                        glyph,
                        icon_x + 9.0,
                        cy,
                        19.0,
                        if hovered { 1.0 } else { 0.0 },
                        tint,
                    );
                }
                let text_x = icon_x + 20.0 + 12.0;
                let style = TextStyle::new(FONT).weight(if item.bold { 650.0 } else { 500.0 });
                p.text(
                    &item.label,
                    Rect::new(text_x, y, row.right() - text_x - 30.0, ROW),
                    style,
                    ink,
                );
                let right = row.right() - 14.0;
                if item.opens() {
                    p.icon(
                        crate::icons::CHEVRON_RIGHT,
                        right,
                        cy,
                        18.0,
                        0.0,
                        pal.on_surface_variant,
                    );
                } else if item.checked {
                    // A check mark in the accent.
                    p.line((right - 6.0, cy), (right - 2.0, cy + 4.0), 2.0, pal.primary);
                    p.line(
                        (right - 2.0, cy + 4.0),
                        (right + 5.0, cy - 4.5),
                        2.0,
                        pal.primary,
                    );
                }
                y += ROW;
            }
            if scrolling {
                let x = card.center().0;
                let top = card.y + PAD + SCROLL_EDGE / 2.0;
                let bottom = card.bottom() - PAD - SCROLL_EDGE / 2.0;
                for (cy, up, enabled) in [(top, true, has_before), (bottom, false, has_after)] {
                    let ink = pal.on_surface_variant.with_alpha(if enabled { 0.95 } else { 0.22 });
                    let sign = if up { -1.0 } else { 1.0 };
                    p.line((x - 5.0, cy - 2.5 * sign), (x, cy + 2.5 * sign), 1.75, ink);
                    p.line((x, cy + 2.5 * sign), (x + 5.0, cy - 2.5 * sign), 1.75, ink);
                }
            }
        });
    });
}

impl Menu<'_> {
    /// The level and row under a screen point.
    fn at(&self, point: POINT) -> Option<(usize, Option<usize>)> {
        for (l, level) in self.levels.iter().enumerate().rev() {
            let c = level.card;
            if point.x >= c.left && point.x < c.right && point.y >= c.top && point.y < c.bottom {
                let row = Self::rows(level)
                    .iter()
                    .find(|(_, r)| point.y >= r.top && point.y < r.bottom)
                    .map(|(i, _)| *i)
                    .filter(|&i| level.items[i].selectable());
                return Some((l, row));
            }
        }
        None
    }

    fn set_hover(&mut self, level: usize, row: Option<usize>) {
        if self.levels[level].hover != row {
            self.levels[level].hover = row;
            self.levels[level].dirty = true;
        }
    }

    /// Opens the submenu of a row, closing deeper ones.
    fn open_sub(&mut self, level: usize, row: usize, fill: &mut dyn FnMut(isize) -> Vec<Node>) {
        self.set_hover(level, Some(row));
        // Double-clicking the same parent must not recreate its child or
        // disturb the selection and dwell of an already open branch.
        if self.levels.get(level + 1).and_then(|child| child.parent_row) == Some(row) {
            return;
        }
        self.levels.truncate(level + 1);
        let item = &mut self.levels[level].items[row];
        if let Some(handle) = item.lazy.take() {
            item.children = fill(handle);
        }
        let children = item.children.clone();
        if children.is_empty() {
            return;
        }
        let Some((_, rect)) = Self::rows(&self.levels[level]).into_iter().find(|(i, _)| *i == row) else { return; };
        let _ = self.open(
            children,
            POINT {
                x: rect.right,
                y: rect.top,
            },
            Some((rect, row)),
        );
    }

    fn pointer(&mut self, msg: u32, point: POINT, fill: &mut dyn FnMut(isize) -> Vec<Node>) -> Step {
        let hit = self.at(point);
        match msg {
            WM_MOUSEMOVE => {
                let target = hit.and_then(|(level, row)| {
                    // A pointer returning to an open child restores the
                    // highlight of its real parent, not a pending sibling.
                    for depth in 1..=level {
                        if let Some(owner) = self.levels[depth].parent_row {
                            self.set_hover(depth - 1, Some(owner));
                        }
                    }
                    self.set_hover(level, row);
                    let opens = row.is_some_and(|r| self.levels[level].items[r].opens());
                    let child = self.levels.get(level + 1).and_then(|child| child.parent_row);
                    submenu_target(level, row, opens, child)
                });
                schedule_submenu(&mut self.pending, target, Instant::now());
                Step::Stay
            }
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN |
            WM_LBUTTONDBLCLK | WM_RBUTTONDBLCLK | WM_MBUTTONDBLCLK => {
                self.pending = None;
                if hit.is_none() {
                    Step::Close
                } else {
                    Step::Stay
                }
            }
            WM_LBUTTONUP | WM_RBUTTONUP => {
                self.pending = None;
                if let Some((level, None)) = hit {
                    let direction = Self::scroll_edge(&self.levels[level], point);
                    if direction != 0 { self.scroll(level, direction * 3); return Step::Stay; }
                }
                match hit {
                    Some((level, Some(row))) => {
                        self.set_hover(level, Some(row));
                        let item = &self.levels[level].items[row];
                        if item.opens() {
                            self.open_sub(level, row, fill);
                            Step::Stay
                        } else {
                            Step::Choose(item.id)
                        }
                    }
                    _ => Step::Stay,
                }
            }
            _ => Step::Stay,
        }
    }

    fn key(&mut self, vk: u16, fill: &mut dyn FnMut(isize) -> Vec<Node>) -> Step {
        self.pending = None;
        let vk = windows::Win32::UI::Input::KeyboardAndMouse::VIRTUAL_KEY(vk);
        let level = self.levels.len() - 1;
        let count = self.levels[level].items.len();
        let step = |from: Option<usize>, down: bool, items: &[Node]| -> Option<usize> {
            for n in 1..=count {
                let i = match from {
                    None if down => n - 1,
                    None => count - n,
                    Some(at) if down => (at + n) % count,
                    Some(at) => (at + count * 2 - n) % count,
                };
                if items[i].selectable() {
                    return Some(i);
                }
            }
            None
        };
        match vk {
            VK_ESCAPE | VK_LEFT if level > 0 => {
                self.levels.truncate(level);
                Step::Stay
            }
            VK_ESCAPE => Step::Close,
            VK_DOWN | VK_UP => {
                let current = self.levels[level].hover;
                let next = step(current, vk == VK_DOWN, &self.levels[level].items);
                if let Some(row) = next { self.reveal_row(level, row); }
                self.set_hover(level, next);
                Step::Stay
            }
            VK_RIGHT | VK_RETURN | VK_SPACE => {
                let Some(row) = self.levels[level].hover else {
                    return Step::Stay;
                };
                if self.levels[level].items[row].opens() {
                    self.open_sub(level, row, fill);
                    let deeper = self.levels.len() - 1;
                    if deeper > level {
                        let first = step(None, true, &self.levels[deeper].items);
                        if let Some(row) = first { self.reveal_row(deeper, row); }
                        self.set_hover(deeper, first);
                    }
                    Step::Stay
                } else if vk == VK_RIGHT {
                    Step::Stay
                } else {
                    Step::Choose(self.levels[level].items[row].id)
                }
            }
            _ => Step::Stay,
        }
    }

    fn ours(&self, hwnd: HWND) -> bool {
        self.levels.iter().any(|l| l.hwnd == hwnd)
    }

    /// The menu's loop: input, the submenu timer and the fade-in.
    fn pump(&mut self, owner: HWND, fill: &mut dyn FnMut(isize) -> Vec<Node>) -> Option<u32> {
        let _ = owner;
        loop {
            let mut msg = MSG::default();
            // SAFETY: Standard message pump on this thread.
            while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
                if msg.message == WM_QUIT {
                    // Leave the quit for the shell's own loop.
                    // SAFETY: Re-posts the quit message.
                    unsafe {
                        windows::Win32::UI::WindowsAndMessaging::PostQuitMessage(
                            msg.wParam.0 as i32,
                        )
                    };
                    return None;
                }
                let step = match msg.message {
                    m @ (WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_RBUTTONDOWN
                    | WM_RBUTTONUP | WM_MBUTTONDOWN | WM_LBUTTONDBLCLK
                    | WM_RBUTTONDBLCLK | WM_MBUTTONDBLCLK)
                        if self.ours(msg.hwnd) =>
                    {
                        // Use the queued event's screen position, not the
                        // latest cursor position for every older message.
                        Some(self.pointer(m, msg.pt, fill))
                    }
                    WM_MOUSEWHEEL if self.ours(msg.hwnd) => {
                        if let Some((depth, _)) = self.at(msg.pt) {
                            let delta = (msg.wParam.0 >> 16) as i16 as i32;
                            if delta != 0 { self.scroll(depth, -delta.signum() * ((delta.abs() / 120).max(1) * 3)); }
                        }
                        Some(Step::Stay)
                    }
                    WM_KEYDOWN | WM_SYSKEYDOWN if self.ours(msg.hwnd) => {
                        Some(self.key(msg.wParam.0 as u16, fill))
                    }
                    _ => None,
                };
                match step {
                    Some(Step::Close) => return None,
                    Some(Step::Choose(id)) => return Some(id),
                    Some(Step::Stay) => {}
                    None => {
                        // SAFETY: Everything else goes on as usual.
                        unsafe {
                            let _ = TranslateMessage(&msg);
                            DispatchMessageW(&msg);
                        }
                    }
                }
            }
            // Focus or capture went elsewhere (another app, Alt+Tab): close.
            // SAFETY: Read-only window queries.
            unsafe {
                let front = GetForegroundWindow();
                if !self.ours(front) || !self.ours(GetCapture()) {
                    return None;
                }
            }
            if let Some(target) = due_submenu(&mut self.pending, Instant::now()) {
                match target {
                    SubmenuTarget::Open { level, row } if level < self.levels.len()
                        && self.levels[level].hover == Some(row) => {
                        self.open_sub(level, row, fill);
                    }
                    SubmenuTarget::Close { level } if level < self.levels.len() => {
                        self.levels.truncate(level + 1);
                    }
                    _ => {}
                }
            }
            let mut animating = false;
            for i in 0..self.levels.len() {
                let fading = self.levels[i].opened.elapsed() < FADE + Duration::from_millis(20);
                if self.levels[i].dirty || fading {
                    draw(self.gpu, self.look, &mut self.levels[i]);
                }
                animating |= fading;
            }
            if !animating {
                // Wait for input or the hover deadline, rather than
                // spinning a CPU core while the pointer rests on a row.
                let wait_ms = self.pending.as_ref().map_or(50, |(_, since)| {
                    SUBMENU_DELAY.saturating_sub(since.elapsed()).as_millis().clamp(1, 50) as u32
                });
                // SAFETY: Waits for the next message.
                unsafe {
                    MsgWaitForMultipleObjects(None, false, wait_ms, QS_ALLINPUT);
                }
            }
        }
    }
}

#[cfg(test)]
mod submenu_hover_tests {
    use super::*;

    #[test]
    fn sibling_hover_switches_an_existing_child_without_clicking() {
        assert_eq!(submenu_target(0, Some(4), true, Some(2)),
            Some(SubmenuTarget::Open { level: 0, row: 4 }));
        assert_eq!(submenu_target(0, Some(2), true, Some(2)), None);
        assert_eq!(submenu_target(0, Some(3), false, Some(2)),
            Some(SubmenuTarget::Close { level: 0 }));
        assert_eq!(submenu_target(0, Some(3), false, None), None);
    }

    #[test]
    fn moving_within_the_same_row_does_not_restart_dwell() {
        let now = Instant::now();
        let target = Some(SubmenuTarget::Open { level: 0, row: 4 });
        let mut pending = None;
        schedule_submenu(&mut pending, target, now);
        schedule_submenu(&mut pending, target, now + Duration::from_millis(90));
        assert_eq!(due_submenu(&mut pending, now + Duration::from_millis(179)), None);
        assert_eq!(due_submenu(&mut pending, now + SUBMENU_DELAY), target);
        assert!(pending.is_none());
    }

    #[test]
    fn moving_to_another_row_or_child_cancels_old_dwell() {
        let now = Instant::now();
        let first = Some(SubmenuTarget::Open { level: 0, row: 4 });
        let second = Some(SubmenuTarget::Open { level: 0, row: 5 });
        let mut pending = None;
        schedule_submenu(&mut pending, first, now);
        schedule_submenu(&mut pending, second, now + Duration::from_millis(100));
        assert_eq!(due_submenu(&mut pending, now + SUBMENU_DELAY), None);
        assert_eq!(due_submenu(&mut pending, now + Duration::from_millis(100) + SUBMENU_DELAY), second);

        // Moving from an ordinary parent row into its still-open child
        // prevents a delayed truncation from destroying that child.
        schedule_submenu(&mut pending, Some(SubmenuTarget::Close { level: 0 }), now);
        let child_target = submenu_target(1, Some(1), false, None);
        schedule_submenu(&mut pending, child_target, now + Duration::from_millis(50));
        assert_eq!(due_submenu(&mut pending, now + SUBMENU_DELAY), None);
    }
}

#[cfg(test)]
mod menu_scroll_tests {
    use super::*;
    #[test]
    fn desktop_menu_scroll_reaches_last_commands_without_partial_rows() {
        let mut items = (1..=28).map(|id| Node::item(id, id.to_string())).collect::<Vec<_>>();
        items.insert(3, Node::separator());
        let available = ROW * 9.0 + GAP;
        assert_eq!(visible_rows(&items, 0, available), 0..10);
        let end = last_page_start(&items, available);
        let last = visible_rows(&items, end, available);
        assert_eq!(last.end, items.len());
        assert_eq!(items[last.end - 1].id, 28);
        for start in 0..=end {
            let view = visible_rows(&items, start, available);
            assert!(view.map(|i| row_height(&items[i])).sum::<f32>() <= available + 0.01);
        }
    }
}
