//! One monitor's shell: a click-through, always-on-top window covering the
//! monitor, the frame and bar drawn around its edge and the drawers that
//! grow out of it.
//!
//! Input reaches the window only where the surface is: everywhere else the
//! window is made transparent to the mouse (`WS_EX_TRANSPARENT`), so
//! clicks go straight to the applications underneath.

use std::time::Instant;

use anyhow::Result;
use norbanner_config::{Config, Side};
use norbanner_core::{
    anim::{Anim, Curve},
    geom::Rect,
    sdf::{Blob, Scene},
};
use norbanner_theme::Palette;
use windows::{
    Win32::{
        Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::Gdi::HMONITOR,
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Input::KeyboardAndMouse::{
                GetKeyState, ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT,
                TrackMouseEvent, VK_CONTROL, VK_LWIN, VK_RWIN, VK_SHIFT,
            },
            WindowsAndMessaging::{
                CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow,
                GWL_EXSTYLE, GetWindowLongPtrW, HWND_TOPMOST, IDC_ARROW, LWA_ALPHA, LoadCursorW,
                MA_NOACTIVATE, RegisterClassW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE,
                SetLayeredWindowAttributes, SetWindowLongPtrW, SetWindowPos, ShowWindow,
                WA_INACTIVE, WM_ACTIVATE, WM_CAPTURECHANGED, WM_CHAR, WM_CLOSE, WM_DPICHANGED, WM_KEYDOWN, WM_LBUTTONDOWN,
                WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_RBUTTONDOWN,
                WM_RBUTTONUP, WM_SYSKEYDOWN, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
                WS_EX_NOREDIRECTIONBITMAP, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT,
                WS_POPUP,
            },
        },
    },
    core::w,
};

use crate::{
    events::{self, Event},
    modules::{
        Drawer, Edge, Placement,
        bar::{self, BarState},
        battery, bluetooth,
        dashboard::{self, DashState},
        launcher::{self, LauncherState},
        lyrics, mixer,
        osd::{self, OsdState},
        place,
        session::{self, SessionState},
        tray, update, wifi, window_list,
    },
    render::{BlobScene, Gpu, Liquid, Painter, Picture, Surface},
    state::SystemState,
    tokens::Tokens,
    ui::{Ctx, Hit, HitKind, Ui},
};

/// A conservative rounded cutout, not the panel's rectangular bounds.
/// At most nine disjoint strips: the desktop's existing rectangular
/// clear/paint path stays cheap and does not wipe the visible outer corners.
fn rounded_glass_mask(blob: Blob, inner: Rect) -> Vec<Rect> {
    const BANDS: usize = 4;
    let r = blob.rect;
    if r.w <= 1.0 || r.h <= 1.0 {
        return Vec::new();
    }
    let radius = blob.radius.min(r.w * 0.5).min(r.h * 0.5).max(0.0);
    let mut out = Vec::with_capacity(2 * BANDS + 1);
    let mut strip = |left: f32, top: f32, right: f32, bottom: f32| {
        let x = left.max(inner.x);
        let y = top.max(inner.y);
        let w = right.min(inner.right()) - x;
        let h = bottom.min(inner.bottom()) - y;
        if w > 0.0 && h > 0.0 {
            out.push(Rect::new(x, y, w, h));
        }
    };
    // Full-width middle, then paired conservative corner strips.
    strip(r.x, r.y + radius, r.right(), r.bottom() - radius);
    if radius > 0.0 {
        let step = radius / BANDS as f32;
        for i in 0..BANDS {
            let near = i as f32 * step;
            let far = (i + 1) as f32 * step;
            let dy = radius - near;
            let inset = radius - (radius * radius - dy * dy).max(0.0).sqrt();
            strip(r.x + inset, r.y + near, r.right() - inset, r.y + far);
            strip(r.x + inset, r.bottom() - far, r.right() - inset, r.bottom() - near);
        }
    }
    out
}

pub(crate) const CLASS: windows::core::PCWSTR = w!("NorbannerShellSurface");
/// Not in `WindowsAndMessaging` (it lives with the common controls).
const WM_MOUSELEAVE: u32 = 0x02A3;

fn lo(lparam: LPARAM) -> i32 {
    i32::from((lparam.0 & 0xffff) as u16 as i16)
}

fn hi(lparam: LPARAM) -> i32 {
    i32::from(((lparam.0 >> 16) & 0xffff) as u16 as i16)
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let id = hwnd.0 as isize;
    // Windows' own context menus (Open with, Send to) fill their submenus
    // from messages to their owner.
    if let Some(result) = crate::menu::forward(msg, wparam, lparam) {
        return result;
    }
    match msg {
        // Both shell and desktop layers use this class. Their rectangle is
        // the monitor, not the suggested rect of an ordinary application.
        // Synchronize once from the main event loop, outside the wndproc.
        WM_DPICHANGED => {
            events::push(Event::DisplayChange);
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let mut track = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            // SAFETY: Asks for WM_MOUSELEAVE on this window.
            unsafe {
                let _ = TrackMouseEvent(&mut track);
            }
            events::push(Event::MouseMove {
                hwnd: id,
                x: lo(lparam),
                y: hi(lparam),
            });
            LRESULT(0)
        }
        WM_LBUTTONDOWN | WM_RBUTTONDOWN => {
            // SAFETY: Keeps receiving the drag outside the window.
            unsafe { SetCapture(hwnd) };
            events::push(Event::MouseDown {
                hwnd: id,
                x: lo(lparam),
                y: hi(lparam),
                right: msg == WM_RBUTTONDOWN,
            });
            LRESULT(0)
        }
        WM_LBUTTONUP | WM_RBUTTONUP => {
            // Queue the legitimate release before WM_CAPTURECHANGED, which
            // Windows may deliver synchronously during ReleaseCapture.
            events::push(Event::MouseUp {
                hwnd: id,
                x: lo(lparam),
                y: hi(lparam),
                right: msg == WM_RBUTTONUP,
            });
            // SAFETY: Ends the capture begun on button down.
            unsafe { let _ = ReleaseCapture(); }
            LRESULT(0)
        }
        WM_CAPTURECHANGED => {
            events::push(Event::CaptureLost { hwnd: id });
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            events::push(Event::Wheel {
                hwnd: id,
                x: lo(lparam),
                y: hi(lparam),
                delta: i32::from(((wparam.0 >> 16) & 0xffff) as u16 as i16),
            });
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            events::push(Event::MouseLeave { hwnd: id });
            LRESULT(0)
        }
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_KEYDOWN | WM_SYSKEYDOWN => {
            // SAFETY: Reads modifier state for this key message.
            let (ctrl, shift, win) = unsafe {
                (
                    GetKeyState(i32::from(VK_CONTROL.0)) < 0,
                    GetKeyState(i32::from(VK_SHIFT.0)) < 0,
                    GetKeyState(i32::from(VK_LWIN.0)) < 0 || GetKeyState(i32::from(VK_RWIN.0)) < 0,
                )
            };
            events::push(Event::Key {
                vk: wparam.0 as u16,
                ctrl,
                shift,
                win,
            });
            LRESULT(0)
        }
        WM_CHAR => {
            if let Some(c) = char::from_u32(wparam.0 as u32)
                && !c.is_control()
            {
                events::push(Event::Char(c));
            }
            LRESULT(0)
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xffff) as u32 == WA_INACTIVE {
                events::push(Event::Deactivated { hwnd: id });
            }
            LRESULT(0)
        }
        // Alt+F4 on a focused drawer must not close the shell.
        WM_CLOSE => LRESULT(0),
        // SAFETY: Default handling for everything else.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

pub fn register_class() -> Result<()> {
    // SAFETY: Registers a window class with a static name and procedure.
    unsafe {
        let instance = GetModuleHandleW(None)?;
        let class = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wndproc),
            hInstance: instance.into(),
            lpszClassName: CLASS,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        };
        RegisterClassW(&class);
    }
    Ok(())
}

/// A drag in progress on a slider.
#[derive(Clone, Copy, Debug)]
pub struct Drag {
    pub rect: Rect,
    pub slider: crate::ui::Slider,
    /// The value follows the pointer's x instead of its y.
    pub horizontal: bool,
}

/// Where something dragged over the bar lands when let go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BarDrop {
    /// Beside the pinned apps.
    Pins,
    /// In the app folder at this place.
    Folder(usize),
}

/// Resolve the preferred lateral edge without ever sharing a vertical taskbar's edge.
#[must_use]
pub fn indicator_edge(bar: Side, preferred: &str) -> Edge {
    match bar {
        Side::Right => Edge::Left,
        Side::Left => Edge::Right,
        _ if preferred == "left" => Edge::Left,
        _ => Edge::Right,
    }
}

/// An app being dragged from the launcher, to be dropped on the bar.
#[derive(Clone, Debug)]
pub struct LaunchDrag {
    pub app_id: String,
    /// Where the press started, and where the pointer is now.
    pub from: (f32, f32),
    pub at: (f32, f32),
    /// Past the threshold: a drag, not a click.
    pub moving: bool,
}

/// A file pressed on the dashboard's shelf: moved a little, it is dragged
/// out of Norbanner.
#[derive(Clone, Debug)]
pub struct ShelfDrag {
    pub path: std::path::PathBuf,
    pub from: (f32, f32),
}

/// A pinned app being dragged along the bar to a new place.
#[derive(Clone, Copy, Debug)]
pub struct PinDrag {
    /// Its place among the bar's pins, as it moves.
    pub index: usize,
    /// Where the press started.
    pub from: (f32, f32),
    /// Past the threshold: a drag, not a click.
    pub moving: bool,
}

/// The backdrop decision is cached across frames, not across Windows'
/// foreground/visibility changes. No extra capture timer or bitmap cache.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum BackdropMode {
    #[default]
    Closed,
    Snapshot,
    Wallpaper,
    Live(f32),
}

#[derive(Clone, Copy, Debug, Default)]
struct PanelBackdrop {
    mode: BackdropMode,
    invalidated: bool,
    wallpaper_changed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BackdropChange {
    Keep,
    Capture,
    Release,
}

impl PanelBackdrop {
    /// Coalesce incoming window events until the next real panel frame.
    fn invalidate(&mut self) -> bool {
        if self.mode == BackdropMode::Closed || self.invalidated {
            return false;
        }
        self.invalidated = true;
        true
    }

    /// Distinguish a new wallpaper from ordinary focus/visibility events.
    /// Even if a window event is already queued, discard the old snapshot.
    fn invalidate_wallpaper(&mut self) -> bool {
        if self.mode == BackdropMode::Closed {
            return false;
        }
        self.wallpaper_changed = true;
        self.invalidate()
    }

    fn veil(self) -> Option<f32> {
        match self.mode {
            BackdropMode::Live(veil) => Some(veil),
            _ => None,
        }
    }

    /// Only opening or invalidation can query Windows. Capturing an
    /// already visible panel would bake its own text and rim into the new
    /// image; when returning from live glass, use the existing wallpaper
    /// texture instead until a fresh opening.
    fn update(&mut self, visible: bool, probe: impl FnOnce() -> Option<f32>) -> BackdropChange {
        if !visible {
            *self = Self::default();
            return BackdropChange::Release;
        }
        let opening = self.mode == BackdropMode::Closed;
        if !opening && !self.invalidated {
            return BackdropChange::Keep;
        }
        self.invalidated = false;
        let wallpaper_changed = std::mem::take(&mut self.wallpaper_changed);
        if let Some(veil) = probe() {
            self.mode = BackdropMode::Live(veil);
            BackdropChange::Release
        } else if opening {
            self.mode = BackdropMode::Snapshot;
            BackdropChange::Capture
        } else if wallpaper_changed || matches!(self.mode, BackdropMode::Live(_)) {
            self.mode = BackdropMode::Wallpaper;
            BackdropChange::Release
        } else {
            // Still the same uncovered desktop; leave its existing picture
            // in place (including after an unrelated window event).
            BackdropChange::Keep
        }
    }
}

pub struct Screen {
    pub hwnd: HWND,
    pub monitor: isize,
    /// The monitor in physical virtual-screen pixels.
    pub rect: RECT,
    /// Physical pixels per logical pixel.
    pub scale: f32,
    surface: Surface,
    /// What was behind the window when a panel opened, for liquid glass.
    behind: Option<Picture>,
    /// Cached classification; invalidated by existing window events.
    panel_backdrop: PanelBackdrop,
    pub dashboard: Drawer,
    pub launcher: Drawer,
    pub session: Drawer,
    pub osd: Drawer,
    /// The volume mixer, out of the OSD's side.
    pub mixer: Drawer,
    /// The small lyrics island at the top.
    pub lyrics: Drawer,
    /// The background apps bubble beside the tray button.
    pub tray: Drawer,
    /// The bubble about a newer version, at the bar's lower end.
    pub update: Drawer,
    /// The Wi-Fi panel beside the bar's network icon.
    pub wifi: Drawer,
    /// The Bluetooth panel beside the bar's Bluetooth icon.
    pub bluetooth: Drawer,
    /// The battery panel beside the bar's battery icon.
    pub battery: Drawer,
    /// The keyboard languages beside the bar's indicator.
    pub keyboard: Drawer,
    /// Until when that bubble stays with the pointer elsewhere.
    pub keyboard_until: Option<Instant>,
    /// The panel listing an app's windows, beside its tile.
    pub windows: Drawer,
    /// Which app that panel lists, and the height it opens at.
    pub window_app: Option<(Rect, crate::state::DesktopApp)>,
    /// The bubble of an app folder, beside its tile.
    pub folder: Drawer,
    /// Click-open dashboard stays until a click outside or an explicit toggle.
    pub dashboard_pinned: bool,
    /// A dismissed dashboard cannot reopen from the same edge until it is left.
    pub dashboard_dismissed: bool,
    /// When the pointer entered the closed dashboard's activation strip.
    pub dashboard_dwell: Option<Instant>,
    /// The session bubble was opened by a click or a shortcut: it stays
    /// when the pointer leaves it.
    pub session_pinned: bool,
    pub session_dismissed: bool,
    /// When a hover-open centre last lost the pointer, for its brief grace.
    pub session_left_since: Option<Instant>,
    /// A maximized window is on this screen.
    pub filled: bool,
    /// The visible window preventing desktop mode, only when the dock is enabled.
    /// None means the desktop layer is unobstructed.
    pub desktop_bar_blocker: Option<String>,
    /// The screen's colour beside each corner of the windows' hole.
    pub corners: [[f32; 4]; 4],
    /// The intro or the Game Over covers the screen last frame.
    pub covered: bool,
    /// Last real launcher rect; the farewell starts here, not at a guessed corner.
    animation_logo: Option<Rect>,
    // Unlike the farewell's remembered hit slot, this anchor only lives for
    // one successful startup jump and is invalidated on geometry/art changes.
    startup_jump_anchor: Option<bar::LogoAnchor>,
    pub(crate) startup_jump_drawn: bool,
    pub bar_state: BarState,
    pub dash_state: DashState,
    pub osd_state: OsdState,
    /// Another monitor continues past this edge: the pointer crosses it on
    /// its way there, so only resting on it opens something.
    pub right_shared: bool,
    pub left_shared: bool,
    /// Since when the pointer rests on the shared edge the sliders use.
    pub osd_dwell: Option<Instant>,
    pub top_shared: bool,
    /// The bar's width while it slides in and out (non-persistent bar).
    bar_width: Anim,
    /// Single transition for the frame, capsule, panel shapes and bar layout.
    dock_morph: Anim,
    pub bar_hovered: bool,
    /// 1 while a full-screen app is in front: the frame folds away.
    fullscreen: Anim,
    pub is_fullscreen: bool,
    pub hits: Vec<Hit>,
    /// The strips reserved along this monitor's edges.
    pub exclusive: crate::exclusive::Exclusive,
    /// Last frame's surface, in logical pixels, for hit testing.
    pub scene: Scene,
    pub placements: Placements,
    pub pointer: Option<(f32, f32)>,
    pub pressed: Option<crate::actions::Action>,
    pub drag: Option<Drag>,
    pub pin_drag: Option<PinDrag>,
    pub launch_drag: Option<LaunchDrag>,
    /// A file pressed on the shelf.
    pub shelf_drag: Option<ShelfDrag>,
    /// Something is held over the bar or a folder, which lights up.
    pub bar_drop: Option<BarDrop>,
    /// The desktop item held over the bar, and the pointer: it is drawn
    /// here, as the desktop itself is behind the bar.
    pub desk_ghost: Option<(String, (f32, f32))>,
    pub dirty: bool,
    /// Only what follows the music (the neon frame, the bar) has to be
    /// drawn again.
    pub tick: bool,
    transparent: bool,
    activatable: bool,
    hidden: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Placements {
    pub dashboard: Placement,
    pub launcher: Placement,
    pub session: Placement,
    pub osd: Placement,
    pub mixer: Placement,
    pub lyrics: Placement,
    pub tray: Placement,
    pub update: Placement,
    pub wifi: Placement,
    pub bluetooth: Placement,
    pub battery: Placement,
    pub keyboard: Placement,
    pub windows: Placement,
    pub folder: Placement,
    /// Where each drawer would be fully open (for hover triggers).
    pub dashboard_open: Rect,
    pub osd_open: Rect,
    pub mixer_open: Rect,
    pub bar_width: f32,
    pub floating_bar: bool,
    /// 0 is the normal frame bar, 1 is the desktop capsule.
    pub dock_progress: f32,
    /// Geometry for drawers and notices, independent of the floating frame.
    pub layout_inner: Rect,
    pub border: f32,
    pub size: (f32, f32),
}

/// The measured design tokens and the rectangle they fit in. Keep these
/// together: resizing only the rectangle clips text and makes hit targets lie.
#[derive(Clone, Copy)]
struct PanelFit {
    tokens: Tokens,
    size: (f32, f32),
}

fn fit_panel(ctx: &Ctx, room: Rect, measure: impl Fn(&Ctx) -> (f32, f32)) -> PanelFit {
    let mut tokens = *ctx.t;
    if room.w <= 1.0 || room.h <= 1.0 {
        return PanelFit { tokens, size: (0.0, 0.0) };
    }
    // Most panels fit on the first measurement. Iteration also handles
    // non-linear measurements (rounded grid cells and variable list rows).
    for _ in 0..8 {
        let (w, h) = measure(&Ctx { t: &tokens, ..*ctx });
        if w <= room.w && h <= room.h {
            return PanelFit { tokens, size: (w, h) };
        }
        let factor = (room.w / w.max(1.0)).min(room.h / h.max(1.0)).min(0.99);
        let density = (tokens.bar_inner / 44.0 * factor * 0.995).max(0.005);
        tokens = Tokens::with_density(ctx.config, density);
    }
    let (w, h) = measure(&Ctx { t: &tokens, ..*ctx });
    PanelFit { tokens, size: (w.min(room.w), h.min(room.h)) }
}

struct PanelFits {
    dashboard: PanelFit,
    launcher: PanelFit,
    session: PanelFit,
    osd: PanelFit,
    mixer: PanelFit,
    lyrics: PanelFit,
    tray: PanelFit,
    wifi: PanelFit,
    bluetooth: PanelFit,
    battery: PanelFit,
    keyboard: PanelFit,
    update: PanelFit,
    windows: PanelFit,
    folder: PanelFit,
}

impl Screen {
    /// Whether a point (logical) is over the bar's edge strip, where a
    /// dragged app is pinned. A bar that slides away still takes drops on
    /// its edge.
    pub fn over_bar(&self, x: f32, y: f32, side: norbanner_config::Side) -> bool {
        if self.placements.dock_progress >= 0.999 {
            if let Some(pill) = self.bar_state.floating_rect {
                return bar::floating_bar_contains(pill, x, y);
            }
        }
        let (w, h) = self.placements.size;
        let depth = self.placements.bar_width.max(32.0);
        match side {
            norbanner_config::Side::Left => x < depth,
            norbanner_config::Side::Right => x > w - depth,
            norbanner_config::Side::Top => y < depth,
            norbanner_config::Side::Bottom => y > h - depth,
        }
    }

    /// Where something let go at a logical point lands: a folder when over
    /// its tile or its open gallery, else the bar's pins.
    pub fn drop_at(&self, x: f32, y: f32, side: Side) -> Option<BarDrop> {
        let tile = self
            .bar_state
            .folder_tiles
            .iter()
            .find(|(r, k)| *k != bar::MORE && r.inset(-4.0).contains(x, y))
            .map(|(_, k)| *k);
        let gallery = self.bar_state.folder_open.filter(|&k| {
            k != bar::MORE && self.folder.wanted && self.placements.folder.clip.contains(x, y)
        });
        tile.or(gallery)
            .map(BarDrop::Folder)
            .or_else(|| self.over_bar(x, y, side).then_some(BarDrop::Pins))
    }

    pub fn new(gpu: &Gpu, monitor: isize, rect: RECT, scale: f32) -> Result<Self> {
        // One pixel short on the right edge of the primary monitor only
        // (the one at the virtual screen's origin). A window covering it
        // exactly makes Windows report a full-screen app
        // (SHQueryUserNotificationState), and wallpaper programs such as
        // Wallpaper Engine pause themselves for that; measured, only the
        // primary monitor decides it. `rect` itself stays the monitor's for
        // everything that maps coordinates or reserves space.
        let primary = rect.left == 0 && rect.top == 0;
        let width = rect.right - rect.left - i32::from(primary);
        let height = rect.bottom - rect.top;
        // SAFETY: Creates a top-level popup of our registered class; the
        // handle is destroyed in Drop.
        let hwnd = unsafe {
            let instance = GetModuleHandleW(None)?;
            let hwnd = CreateWindowExW(
                WS_EX_NOREDIRECTIONBITMAP
                    | WS_EX_TOOLWINDOW
                    | WS_EX_TOPMOST
                    | WS_EX_NOACTIVATE
                    | WS_EX_LAYERED
                    | WS_EX_TRANSPARENT,
                CLASS,
                w!("Norbanner"),
                WS_POPUP,
                rect.left,
                rect.top,
                width,
                height,
                None,
                None,
                Some(instance.into()),
                None,
            )?;
            // Layered (needed for click-through) at full opacity: what
            // shows is the composition swap chain's own alpha.
            SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA)?;
            hwnd
        };
        let surface = gpu.surface(hwnd, width as u32, height as u32)?;
        crate::dragdrop::register(hwnd);
        // SAFETY: Shows the window without taking the focus.
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        }
        Ok(Self {
            hwnd,
            monitor,
            rect,
            scale,
            surface,
            behind: None,
            panel_backdrop: PanelBackdrop::default(),
            dashboard: Drawer::default(),
            launcher: Drawer::default(),
            session: Drawer::default(),
            osd: Drawer::default(),
            mixer: Drawer::default(),
            wifi: Drawer::default(),
            bluetooth: Drawer::default(),
            battery: Drawer::default(),
            keyboard: Drawer::default(),
            keyboard_until: None,
            lyrics: Drawer::default(),
            tray: Drawer::default(),
            update: Drawer::default(),
            windows: Drawer::default(),
            folder: Drawer::default(),
            window_app: None,
            dashboard_pinned: false,
            dashboard_dismissed: false,
            dashboard_dwell: None,
            session_pinned: false,
            session_dismissed: false,
            session_left_since: None,
            filled: false,
            desktop_bar_blocker: Some("not checked".into()),
            corners: [[0.0; 4]; 4],
            covered: false,
            animation_logo: None,
            startup_jump_anchor: None,
            startup_jump_drawn: false,
            bar_state: BarState::default(),
            dash_state: DashState::default(),
            osd_state: OsdState::default(),
            right_shared: false,
            left_shared: false,
            osd_dwell: None,
            top_shared: false,
            bar_width: Anim::new(-1.0),
            dock_morph: Anim::new(-1.0),
            bar_hovered: false,
            fullscreen: Anim::new(0.0),
            is_fullscreen: false,
            hits: Vec::new(),
            exclusive: crate::exclusive::Exclusive::default(),
            scene: Scene::default(),
            placements: Placements::default(),
            pointer: None,
            pressed: None,
            drag: None,
            pin_drag: None,
            launch_drag: None,
            shelf_drag: None,
            bar_drop: None,
            desk_ghost: None,
            dirty: true,
            tick: false,
            transparent: true,
            activatable: false,
            hidden: false,
        })
    }

    pub fn id(&self) -> isize {
        self.hwnd.0 as isize
    }

    /// Moves to a new monitor rectangle and scale.
    pub fn relocate(&mut self, gpu: &Gpu, rect: RECT, scale: f32) -> Result<()> {
        self.rect = rect;
        self.scale = scale;
        // Match new(): an exact primary-monitor cover is mistaken for a
        // fullscreen app by Windows and can pause wallpaper programs.
        let primary = rect.left == 0 && rect.top == 0;
        let (w, h) = (rect.right - rect.left - i32::from(primary), rect.bottom - rect.top);
        self.hits.clear();
        self.pointer = None;
        self.pressed = None;
        self.drag = None;
        self.pin_drag = None;
        self.launch_drag = None;
        self.shelf_drag = None;
        self.bar_drop = None;
        self.desk_ghost = None;
        self.bar_state = BarState::default();
        self.session_left_since = None;
        self.folder.close_now();
        self.windows.close_now();
        self.window_app = None;
        self.scene = Scene::default();
        self.placements = Placements::default();
        self.bar_width = Anim::new(-1.0);
        self.behind = None;
        self.panel_backdrop = PanelBackdrop::default();
        // SAFETY: Moves our own window.
        unsafe {
            SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                rect.left,
                rect.top,
                w,
                h,
                SWP_NOACTIVATE,
            )?;
        }
        self.surface.resize(gpu, w as u32, h as u32)?;
        self.dirty = true;
        Ok(())
    }

    pub fn logical_size(&self) -> (f32, f32) {
        (
            (self.rect.right - self.rect.left) as f32 / self.scale,
            (self.rect.bottom - self.rect.top) as f32 / self.scale,
        )
    }

    /// Converts a point in this window's client pixels to logical pixels.
    pub fn to_logical(&self, x: i32, y: i32) -> (f32, f32) {
        (x as f32 / self.scale, y as f32 / self.scale)
    }

    pub fn set_fullscreen(&mut self, fullscreen: bool) {
        if self.is_fullscreen == fullscreen {
            return;
        }
        self.is_fullscreen = fullscreen;
        self.fullscreen.snap(fullscreen_level(fullscreen));
        if fullscreen {
            self.dashboard_dwell = None;
            self.session_pinned = false;
            self.session_dismissed = false;
            self.session_left_since = None;
            self.dashboard.close_now();
            self.launcher.close_now();
            self.session.close_now();
            self.osd.close_now();
            self.mixer.close_now();
            self.lyrics.close_now();
            self.tray.close_now();
            self.update.close_now();
            self.wifi.close_now();
            self.bluetooth.close_now();
            self.battery.close_now();
            self.keyboard.close_now();
            self.keyboard_until = None;
            self.windows.close_now();
            self.folder.close_now();
            self.hits.clear();
            self.behind = None;
            self.panel_backdrop = PanelBackdrop::default();
            crate::dragdrop::set_zone(self.hwnd, None);
            // No animated slide, and no waiting for unrelated panel or dock
            // animations. Hide the actual overlay immediately.
            unsafe { let _ = ShowWindow(self.hwnd, SW_HIDE); }
            self.hidden = true;
        } else {
            // Draw the correct bar shape for the current desktop/app before
            // showing the window, rather than exposing an old frame.
            self.bar_width.snap(-1.0);
            self.dock_morph.snap(-1.0);
        }
        self.dirty = true;
    }

    pub(crate) fn arm_startup_jump(&mut self) -> bool {
        if self.rect.left != 0 || self.rect.top != 0 || self.is_fullscreen || self.hidden {
            return false;
        }
        self.startup_jump_anchor = self.bar_state.logo_anchor;
        self.startup_jump_anchor.is_some()
    }

    pub(crate) fn clear_startup_jump(&mut self) {
        self.startup_jump_anchor = None;
        self.startup_jump_drawn = false;
    }

    /// Show the independent lifecycle layer above normal windows without
    /// activating it. Real fullscreen applications keep their existing priority.
    pub fn raise_lifecycle(&self) {
        if self.is_fullscreen { return; }
        use windows::Win32::UI::WindowsAndMessaging::{SWP_NOMOVE, SWP_NOSIZE};
        // SAFETY: Reorders only our own topmost window, never foreground focus.
        unsafe {
            let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }

    pub fn animating(&self, now: Instant) -> bool {
        if self.is_fullscreen { return false; }
        self.dashboard.animating(now)
            || self.launcher.animating(now)
            || self.session.animating(now)
            || self.osd.animating(now)
            || self.mixer.animating(now)
            || self.lyrics.animating(now)
            || self.tray.animating(now)
            || self.update.animating(now)
            || self.wifi.animating(now)
            || self.bluetooth.animating(now)
            || self.battery.animating(now)
            || self.keyboard.animating(now)
            || self.windows.animating(now)
            || self.folder.animating(now)
            || self.dash_state.animating(now)
            || self.bar_width.animating(now)
            || self.dock_morph.animating(now)
            || (self.dock_morph.target() >= 0.0
                && (self.dock_morph.value(now) - self.placements.dock_progress).abs() > 0.0001)
            || self.fullscreen.animating(now)
            || self.bar_state.animating(now)
    }

    /// The transient grouping panel shares our shell HWND. Repair its
    /// topmost placement only while it is explicitly open, without focus
    /// theft, revealing hidden layers or interfering with fullscreen apps.
    pub fn ensure_window_picker_front(&self, foreground: isize, opening: bool) {
        if !self.windows.wanted || self.window_app.is_none()
            || self.is_fullscreen || self.covered || self.hidden {
            return;
        }
        let front = HWND(foreground as *mut _);
        // Process-name lookup for the capture overlay is only needed when
        // a reorder would actually happen, never on ordinary hover polls.
        if crate::previews::picker_needs_raise(self.hwnd, front, opening)
            && !norbanner_shell::tracker::foreground_is_capture_overlay() {
            let _ = crate::previews::ensure_picker_above(self.hwnd, front, opening);
        }
    }

    /// Whether logical `(x, y)` is on the bare frame (see
    /// [`norbanner_core::sdf::Scene::on_bare_frame`]).
    pub fn scene_bare_frame(&self, x: f32, y: f32) -> bool {
        !self.is_fullscreen && !self.covered
            && self.scene.on_bare_frame(x, y)
            && !self.hits.iter().any(|h| h.rect.contains(x, y))
    }

    /// The point just inside the frame's hole nearest to logical `(x, y)`.
    pub fn scene_into_hole(&self, x: f32, y: f32) -> (f32, f32) {
        self.scene.into_hole(x, y, 3.0)
    }

    /// Whether the pointer at logical `(x, y)` belongs to the shell.
    pub fn owns(&self, x: f32, y: f32) -> bool {
        if self.is_fullscreen { return false; }
        // The intro or the Game Over covers the whole screen.
        self.covered
            || owns_frame_pixel(&self.scene, self.placements.border, x, y)
            || (self.placements.floating_bar && self.bar_state.floating_rect
                .is_some_and(|r| norbanner_core::sdf::rounded_box(x, y, &r, self.bar_state.floating_radius) <= 0.0))
            || self.hits.iter().any(|h| h.rect.contains(x, y))
    }

    /// Lets the mouse through everywhere except where the shell is.
    pub fn update_transparency(&mut self, cursor: Option<(f32, f32)>) {
        let owned = self.drag.is_some()
            || self.pressed.is_some()
            || cursor.is_some_and(|(x, y)| self.owns(x, y));
        let transparent = !owned;
        if transparent == self.transparent {
            return;
        }
        self.transparent = transparent;
        self.apply_styles();
    }

    /// Lets the window take the keyboard while the launcher or session
    /// menu is open.
    pub fn set_activatable(&mut self, activatable: bool) {
        if self.activatable == activatable {
            return;
        }
        self.activatable = activatable;
        self.apply_styles();
    }

    fn apply_styles(&self) {
        let mut style =
            WS_EX_NOREDIRECTIONBITMAP.0 | WS_EX_TOOLWINDOW.0 | WS_EX_TOPMOST.0 | WS_EX_LAYERED.0;
        if self.transparent {
            style |= WS_EX_TRANSPARENT.0;
        }
        if !self.activatable {
            style |= WS_EX_NOACTIVATE.0;
        }
        // SAFETY: Changes our own window's extended style.
        unsafe {
            if GetWindowLongPtrW(self.hwnd, GWL_EXSTYLE) as u32 != style {
                SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, style as isize);
            }
        }
    }

    /// Computes where everything goes this frame (logical pixels).
    fn layout(&mut self, ctx: &Ctx, launcher_state: &LauncherState, now: Instant) -> PanelFits {
        let config = ctx.config;
        let t = ctx.t;
        let (w, h) = self.logical_size();
        let fs = self.fullscreen.value(now).clamp(0.0, 1.0);
        let border = config.border.thickness * (1.0 - fs);
        let full_bar = bar::width(t.bar_inner, config.border.thickness, t.padding.small);
        let bar_target = if config.bar.persistent || self.bar_hovered {
            full_bar
        } else {
            config.border.thickness
        } * (1.0 - fs);
        if self.bar_width.target() < 0.0 {
            self.bar_width.snap(bar_target);
        } else {
            let curve = if bar_target > self.bar_width.target() {
                Curve::ExpressiveDefaultSpatial
            } else {
                Curve::Emphasized
            };
            self.bar_width
                .set(bar_target, curve, config.appearance.anim(), now);
        }
        let bar_w = self.bar_width.value(now).max(border);
        // Panels never affect the target. Only desktop visibility, full
        // screen and the explicit option can change the shape of the bar.
        let dock_target = if config.bar.floating_desktop
            && self.desktop_bar_blocker.is_none() && !self.is_fullscreen {
            1.0
        } else {
            0.0
        };
        if self.dock_morph.target() < 0.0 || config.appearance.anim() == 0.0
            || self.is_fullscreen
        {
            self.dock_morph.snap(dock_target);
        } else {
            self.dock_morph.set(dock_target, Curve::Standard, config.appearance.anim() * 0.65, now);
        }
        let dock_progress = self.dock_morph.value(now).clamp(0.0, 1.0);
        let inner = match config.bar.side {
            Side::Left => Rect::new(
                bar_w,
                border,
                (w - bar_w - border).max(0.0),
                (h - border * 2.0).max(0.0),
            ),
            Side::Right => Rect::new(
                border,
                border,
                (w - bar_w - border).max(0.0),
                (h - border * 2.0).max(0.0),
            ),
            Side::Top => Rect::new(
                border,
                bar_w,
                (w - border * 2.0).max(0.0),
                (h - bar_w - border).max(0.0),
            ),
            Side::Bottom => Rect::new(
                border,
                border,
                (w - border * 2.0).max(0.0),
                (h - bar_w - border).max(0.0),
            ),
        };
        let radius = t.rounding.extra_large;
        let k = config.border.smoothing;
        let bar_edge = Edge::from(config.bar.side);
        // `along` is a y on the left and right edges and an x on top and
        // bottom, so the middle of the hole flips axes with the bar.
        let center_along = match bar_edge {
            Edge::Left | Edge::Right => inner.y + inner.h / 2.0,
            Edge::Top | Edge::Bottom => inner.x + inner.w / 2.0,
        };
        // Keeps a bubble of `size` at `along` inside the frame, hugging the
        // hole's edges.
        let hug_along = |along: f32, size: f32| match bar_edge {
            Edge::Left | Edge::Right => hug_edges(inner, along, size, radius),
            Edge::Top | Edge::Bottom => hug_range(inner.x, inner.right(), along, size, radius),
        };
        let along_of = |r: Rect| match bar_edge {
            Edge::Left | Edge::Right => r.center().1,
            Edge::Top | Edge::Bottom => r.center().0,
        };
        let hug = |r: Rect, size: f32| hug_along(along_of(r), size);
        // A bubble's extent along the bar: its height on a side bar, its
        // width on a top or bottom one.
        let across = |vertical: f32, horizontal: f32| match bar_edge {
            Edge::Left | Edge::Right => vertical,
            Edge::Top | Edge::Bottom => horizontal,
        };

        // The dashboard has its own size (Settings → Panels).
        let dash_base = Tokens::with_density(config, t.bar_inner / 44.0 * config.dashboard.scale);
        let dash_ctx = Ctx { t: &dash_base, ..*ctx };
        let dashboard = fit_panel(&dash_ctx, inner, |c| dashboard::animated_size(c, &self.dash_state, now));
        let launcher = fit_panel(ctx, inner, |c| launcher::size(c, launcher_state));
        let session = fit_panel(ctx, inner, |c| session::size(c, inner.h));
        let lyrics = fit_panel(ctx, Rect::new(inner.x, inner.y, inner.w * 0.6, inner.h), lyrics::size);
        let tray = fit_panel(ctx, inner, tray::size);
        let wifi = fit_panel(ctx, inner, |c| wifi::size(c, inner.h));
        let bluetooth = fit_panel(ctx, inner, |c| bluetooth::size(c, inner.h));
        let battery = fit_panel(ctx, inner, battery::size);
        let keyboard = fit_panel(ctx, inner, crate::modules::keyboard::size);
        let update = fit_panel(ctx, inner, update::size);
        let windows = fit_panel(ctx, inner, |c| window_list::size(c, self.window_app.as_ref().map(|(_, app)| app)));
        let folder_apps = match self.bar_state.folder_open {
            Some(bar::MORE) => self.bar_state.hidden.len(),
            Some(k) => config.bar.folders.get(k).map_or(0, |f| f.apps.len()),
            None => 0,
        };
        let folder = fit_panel(ctx, inner, |c| crate::modules::folder::size(c, folder_apps));
        let (dw, dh) = dashboard.size;
        let (lw, lh) = launcher.size;
        let (sw, sh) = session.size;
        let (yw, yh) = lyrics.size;
        let center_x = inner.x + inner.w / 2.0;
        let center_y = inner.y + inner.h / 2.0;
        let session_p = self.session.progress(now);
        // The session bubble comes out beside the control capsule; without one
        // in the bar, on the edge the sliders use.
        let side_edge = indicator_edge(config.bar.side, &config.osd.side);
        let session_edge = indicator_edge(config.bar.side, "auto");
        let (session_place, session_apart) = match self.bar_state.power {
            Some(button) => {
                let along = hug(button, across(sh, sw));
                (
                    melt_into_frame(
                        place(inner, bar_edge, along, sw, sh, session_p, radius, k),
                        inner,
                    ),
                    false,
                )
            }
            None => (
                place(inner, session_edge, center_y, sw, sh, session_p, radius, k),
                true,
            ),
        };
        // The OSD sits beside a session menu on that edge when both are open.
        let session_room = if session_apart && session_edge == side_edge {
            sw * session_p.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let on_left = side_edge == Edge::Left;
        let osd_inner = Rect::new(
            if on_left {
                inner.x + session_room
            } else {
                inner.x
            },
            inner.y,
            (inner.w - session_room).max(0.0),
            inner.h,
        );
        let osd = fit_panel(ctx, osd_inner, |c| osd::size(c, self.monitor));
        let (ow, oh) = osd.size;
        // The OSD, then the mixer out of its side toward the middle.
        // Where along the edge the sliders come out (the mixer beside them).
        let osd_y = match config.osd.position.as_str() {
            "top" => (inner.y + inner.h * 0.06 + oh / 2.0).min(center_y),
            "bottom" => (inner.bottom() - inner.h * 0.06 - oh / 2.0).max(center_y),
            _ => center_y,
        };
        let osd_place = place(
            osd_inner,
            side_edge,
            osd_y,
            ow,
            oh,
            self.osd.progress(now),
            radius,
            k,
        );
        let osd_shown = if osd_place.blob.is_some() {
            osd_place.clip.w
        } else {
            0.0
        };
        let mixer_inner = Rect::new(
            if on_left {
                osd_inner.x + osd_shown
            } else {
                osd_inner.x
            },
            osd_inner.y,
            (osd_inner.w - osd_shown).max(0.0),
            osd_inner.h,
        );
        // Use the fully open OSD's width so the mixer does not breathe in
        // and out with the OSD's animation.
        let mixer_room = Rect::new(inner.x, inner.y, (osd_inner.w - ow).max(0.0), inner.h);
        let mixer = fit_panel(ctx, mixer_room, mixer::size);
        let (mw, mh) = mixer.size;
        let mixer_place = place(
            mixer_inner,
            side_edge,
            osd_y,
            mw,
            mh,
            self.mixer.progress(now),
            radius,
            k,
        );
        self.placements = Placements {
            dashboard: {
                let edge = Edge::from(config.dashboard.side);
                let along = match edge {
                    Edge::Top | Edge::Bottom => center_x,
                    Edge::Left | Edge::Right => center_y,
                };
                place(
                    inner,
                    edge,
                    along,
                    dw,
                    dh,
                    self.dashboard.progress(now),
                    radius,
                    k,
                )
            },
            launcher: {
                let edge = Edge::from(config.launcher.side);
                let along = match edge {
                    Edge::Top | Edge::Bottom => center_x,
                    Edge::Left | Edge::Right => center_y,
                };
                place(
                    inner,
                    edge,
                    along,
                    lw,
                    lh,
                    self.launcher.progress(now),
                    radius,
                    k,
                )
            },
            session: session_place,
            tray: {
                let (tw, th) = tray.size;
                let along = hug_along(
                    self.bar_state.tray.map_or(center_along, along_of),
                    across(th, tw),
                );
                melt_into_frame(
                    place(
                        inner,
                        bar_edge,
                        along,
                        tw,
                        th,
                        self.tray.progress(now),
                        radius,
                        k,
                    ),
                    inner,
                )
            },
            wifi: {
                let (fw, fh) = wifi.size;
                let along = hug_along(
                    self.bar_state
                        .network
                        .or(self.bar_state.power)
                        .map_or(center_along, along_of),
                    across(fh, fw),
                );
                melt_into_frame(
                    place(
                        inner,
                        bar_edge,
                        along,
                        fw,
                        fh,
                        self.wifi.progress(now),
                        radius,
                        k,
                    ),
                    inner,
                )
            },
            bluetooth: {
                let (bw, bh) = bluetooth.size;
                let along = hug_along(
                    self.bar_state
                        .bluetooth
                        .or(self.bar_state.power)
                        .map_or(center_along, along_of),
                    across(bh, bw),
                );
                melt_into_frame(
                    place(
                        inner,
                        bar_edge,
                        along,
                        bw,
                        bh,
                        self.bluetooth.progress(now),
                        radius,
                        k,
                    ),
                    inner,
                )
            },
            battery: {
                let (bw, bh) = battery.size;
                let along = hug_along(
                    self.bar_state.battery.or(self.bar_state.power).map_or(center_along, along_of),
                    across(bh, bw),
                );
                melt_into_frame(
                    place(
                        inner,
                        bar_edge,
                        along,
                        bw,
                        bh,
                        self.battery.progress(now),
                        radius,
                        k,
                    ),
                    inner,
                )
            },
            keyboard: {
                let (kw, kh) = keyboard.size;
                let along = hug_along(
                    self.bar_state.keyboard.map_or(center_along, along_of),
                    across(kh, kw),
                );
                melt_into_frame(
                    place(
                        inner,
                        bar_edge,
                        along,
                        kw,
                        kh,
                        self.keyboard.progress(now),
                        radius,
                        k,
                    ),
                    inner,
                )
            },
            update: {
                let (uw, uh) = update.size;
                // At the bar's far end, clear of the frame's corner.
                let along = match bar_edge {
                    Edge::Left | Edge::Right => inner.bottom() - radius - uh / 2.0,
                    Edge::Top | Edge::Bottom => inner.right() - radius - uw / 2.0,
                };
                place(
                    inner,
                    bar_edge,
                    along,
                    uw,
                    uh,
                    self.update.progress(now),
                    radius,
                    k,
                )
            },
            lyrics: place(
                inner,
                Edge::Top,
                center_x,
                yw,
                yh,
                self.lyrics.progress(now),
                yh / 2.0,
                k,
            ),
            windows: {
                let (ww, wh) = windows.size;
                let along = match bar_edge {
                    Edge::Left | Edge::Right => {
                        self.window_app
                            .as_ref()
                            .map_or(center_along, |(r, _)| r.center().1)
                            - ctx.t.bar_inner * 0.4
                            + wh / 2.0
                    }
                    // The panel's near edge lines up with the tile.
                    Edge::Top | Edge::Bottom => {
                        self.window_app
                            .as_ref()
                            .map_or(center_along, |(r, _)| r.center().0)
                            - ctx.t.bar_inner * 0.4
                            + ww / 2.0
                    }
                };
                place(
                    inner,
                    bar_edge,
                    along,
                    ww,
                    wh,
                    self.windows.progress(now),
                    radius,
                    k,
                )
            },
            folder: {
                let open = self.bar_state.folder_open;
                let anchor = open.and_then(|k| {
                    self.bar_state
                        .folder_tiles
                        .iter()
                        .find(|(_, n)| *n == k)
                        .map(|(r, _)| *r)
                });
                let (fw, fh) = folder.size;
                let along = match bar_edge {
                    Edge::Left | Edge::Right => {
                        anchor.map_or(center_along, |r| r.center().1) - ctx.t.bar_inner * 0.4
                            + fh / 2.0
                    }
                    Edge::Top | Edge::Bottom => {
                        anchor.map_or(center_along, |r| r.center().0) - ctx.t.bar_inner * 0.4
                            + fw / 2.0
                    }
                };
                place(
                    inner,
                    bar_edge,
                    along,
                    fw,
                    fh,
                    self.folder.progress(now),
                    radius,
                    k,
                )
            },
            osd: osd_place,
            mixer: mixer_place,
            dashboard_open: match Edge::from(config.dashboard.side) {
                Edge::Top => Rect::new(center_x - dw / 2.0, inner.y, dw, dh),
                Edge::Bottom => Rect::new(center_x - dw / 2.0, inner.bottom() - dh, dw, dh),
                Edge::Left => Rect::new(inner.x, center_y - dh / 2.0, dw, dh),
                Edge::Right => Rect::new(inner.right() - dw, center_y - dh / 2.0, dw, dh),
            },
            osd_open: Rect::new(
                if on_left { inner.x } else { inner.right() - ow },
                osd_y - oh / 2.0,
                ow,
                oh,
            ),
            mixer_open: Rect::new(
                if on_left {
                    inner.x + ow
                } else {
                    inner.right() - ow - mw
                },
                (osd_y - mh / 2.0).clamp(inner.y, (inner.bottom() - mh).max(inner.y)),
                mw,
                mh,
            ),
            bar_width: bar_w,
            floating_bar: dock_progress > 0.0,
            dock_progress,
            layout_inner: inner,
            border,
            size: (w, h),
        };
        // A bar-facing panel ends at its own visible clip instead of
        // extending through the dock to the outer screen edge. Its contents,
        // animation, hover corridor and hit regions are unchanged.
        for p in [
            &mut self.placements.tray, &mut self.placements.update,
            &mut self.placements.wifi, &mut self.placements.bluetooth,
            &mut self.placements.battery, &mut self.placements.keyboard,
            &mut self.placements.windows, &mut self.placements.folder,
        ] {
            detach_dock_panel(p, dock_progress);
        }
        if self.bar_state.power.is_some() {
            detach_dock_panel(&mut self.placements.session, dock_progress);
        }
        if config.launcher.side == config.bar.side {
            detach_dock_panel(&mut self.placements.launcher, dock_progress);
        }
        if config.dashboard.side == config.bar.side {
            detach_dock_panel(&mut self.placements.dashboard, dock_progress);
        }
        if config.bar.side == Side::Top {
            detach_dock_panel(&mut self.placements.lyrics, dock_progress);
        }
        // The indicator edge can coincide with a vertical bar.
        if side_edge == bar_edge {
            detach_dock_panel(&mut self.placements.osd, dock_progress);
            detach_dock_panel(&mut self.placements.mixer, dock_progress);
            if self.bar_state.power.is_none() {
                detach_dock_panel(&mut self.placements.session, dock_progress);
            }
        }
        let blobs: Vec<Blob> = [
            self.placements.dashboard,
            self.placements.launcher,
            self.placements.session,
            self.placements.osd,
            self.placements.mixer,
            self.placements.lyrics,
            self.placements.tray,
            self.placements.update,
            self.placements.wifi,
            self.placements.bluetooth,
            self.placements.battery,
            self.placements.keyboard,
            self.placements.windows,
            self.placements.folder,
        ]
        .iter()
        .filter_map(|p| p.blob)
        .collect();
        // The screen frame stays put. During the morph the bar itself is
        // a single independently sized shape in the same surface shader.
        // Keep the original normal frame exactly at the normal endpoint.
        let scene_inner = if dock_progress > 0.0 && bar_w > config.border.thickness + 1.0 {
            Rect::new(border, border, (w - 2.0 * border).max(0.0), (h - 2.0 * border).max(0.0))
        } else {
            inner
        };
        self.scene = Scene {
            screen: Rect::new(0.0, 0.0, w, h),
            inner: scene_inner,
            // A zero-width frame must not cover the window's square corners.
            // The saved radius is restored automatically at nonzero thickness.
            inner_radius: if config.border.thickness > 0.0 {
                config.border.rounding * (1.0 - fs)
            } else {
                0.0
            },
            smoothing: k,
            blobs,
        };
        PanelFits { dashboard, launcher, session, osd, mixer, lyrics, tray, wifi,
            bluetooth, battery, keyboard, update, windows, folder }
    }

    /// Draws a frame.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        gpu: &Gpu,
        config: &Config,
        tokens: &Tokens,
        palette: &Palette,
        state: &SystemState,
        launcher_state: &LauncherState,
        session_state: &SessionState,
        now: Instant,
    ) -> Result<()> {
        self.startup_jump_drawn = false;
        // Never retain a previous frame's logo when this draw omits the bar.
        self.bar_state.logo_anchor = None;
        if self.is_fullscreen {
            self.dirty = false;
            self.tick = false;
            return Ok(());
        }
        // When nothing but the mascot is visible, bypass the frame shader,
        // glass/backdrop capture, bar layout, and panel rendering altogether.
        if let Some(overlay) = state.overlay && overlay.shell_visibility(now) <= 0.001 {
            let (w, h) = self.logical_size();
            let mut hits = Vec::new();
            let pointer = self.pointer;
            let pressed = self.pressed.is_some();
            let logo = self.animation_logo;
            gpu.frame_clear(&mut self.surface, 96.0 * self.scale, |p| {
                let mut ui = Ui { p, pal: palette, t: tokens, config, state, hits: &mut hits,
                    pointer, pressed, now, layer: palette.surface_container };
                crate::modules::overlay::draw(&mut ui, Rect::new(0.0, 0.0, w, h), overlay, now, logo);
            })?;
            self.hits = hits;
            self.dirty = false;
            self.tick = false;
            if self.hidden {
                unsafe { let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE); }
                self.hidden = false;
            }
            return Ok(());
        }
        let ctx = Ctx {
            t: tokens,
            config,
            state,
        };
        let panels = self.layout(&ctx, launcher_state, now);
        let fresh = self.dirty;
        self.dirty = false;
        self.tick = false;
        // Files can be let go anywhere on the open dashboard.
        let zone = self.placements.dashboard.clip.scale(self.scale);
        let (left, top) = (self.rect.left, self.rect.top);
        crate::dragdrop::set_zone(
            self.hwnd,
            (self.dashboard.wanted && zone.w > 1.0 && zone.h > 1.0).then(|| {
                [
                    left + zone.x as i32,
                    top + zone.y as i32,
                    left + zone.right() as i32,
                    top + zone.bottom() as i32,
                ]
            }),
        );

        let fs = self.fullscreen.value(now);
        let lifecycle = state.overlay;
        let visibility = lifecycle.map_or(1.0, |o| o.shell_visibility(now));
        let transparency = &config.appearance.transparency;
        let unified = config.theme.material.is_some();
        let surface_alpha = if unified { 1.0 } else if transparency.enabled {
            transparency.base
        } else {
            1.0
        };
        let surface = palette.surface.with_alpha(surface_alpha);
        let mut glass = crate::ui::glass(config, palette);
        let moving = crate::ui::desktop_moves(config, state);
        self.look_behind(gpu, glass.is_some(), moving);
        if let Some((look, _)) = &mut glass
            && crate::ui::still_wallpaper(config, state)
        {
            look.wallpaper =
                gpu.wallpaper_picture(&state.wallpaper, self.surface.width, self.surface.height);
        }
        let layer = if unified {
            if glass.is_some() {
                // The background is already the shared glass. Controls are a
                // subtle state layer, not another opaque coating.
                let fill = norbanner_config::material_fill(config.theme.material_transparency);
                palette.surface_container_high.with_alpha(0.12 + 0.24 * fill)
            } else { palette.surface_container }
        } else if glass.is_some() {
            palette.surface_container_high
        } else if state.backdrop.is_some() {
            // Cards over the glass let it through.
            palette.surface_container_highest.fade(0.45)
        } else if transparency.enabled {
            palette
                .surface_container
                .fade(transparency.layers.max(surface_alpha * 0.6))
        } else {
            palette.surface_container
        };
        let placements = self.placements;
        let (w, h) = placements.size;
        let bar_rect = match config.bar.side {
            Side::Left => Rect::new(0.0, 0.0, placements.bar_width, h),
            Side::Right => Rect::new(w - placements.bar_width, 0.0, placements.bar_width, h),
            Side::Top => Rect::new(0.0, 0.0, w, placements.bar_width),
            Side::Bottom => Rect::new(0.0, h - placements.bar_width, w, placements.bar_width),
        };
        let full = bar::width(tokens.bar_inner, config.border.thickness, tokens.padding.small);
        let reveal = ((placements.bar_width - config.border.thickness)
            / (full - config.border.thickness).max(1.0)).clamp(0.0, 1.0);
        let full_rect = match config.bar.side {
            Side::Left => Rect::new(placements.bar_width - full, 0.0, full, h),
            Side::Right => Rect::new(w - placements.bar_width, 0.0, full, h),
            Side::Top => Rect::new(0.0, placements.bar_width - full, w, full),
            Side::Bottom => Rect::new(0.0, h - placements.bar_width, w, full),
        };
        let mut bar_plan = if placements.bar_width > config.border.thickness + 1.0 {
            let mut p = Painter::measurement(gpu);
            let mut hits = Vec::new();
            let mut ui = Ui {
                p: &mut p, pal: palette, t: tokens, config, state, hits: &mut hits,
                pointer: self.pointer, pressed: self.pressed.is_some() || self.drag.is_some(),
                now, layer,
            };
            Some(bar::plan(&mut ui, full_rect, self.monitor, placements.dock_progress))
        } else {
            None
        };
        let s = self.scale;
        let dock = bar_plan.as_ref().and_then(|plan| plan.shape).map(|b| (
            Blob { rect: b.rect.scale(s), radius: b.radius * s },
            placements.dock_progress,
        ));
        let physical = Scene {
            screen: self.scene.screen.scale(s),
            inner: self.scene.inner.scale(s),
            inner_radius: self.scene.inner_radius * s,
            smoothing: self.scene.smoothing * s,
            blobs: self
                .scene
                .blobs
                .iter()
                .map(|b| Blob {
                    rect: b.rect.scale(s),
                    radius: b.radius * s,
                })
                .collect(),
        };
        let blob_scene = BlobScene {
            scene: physical,
            dock,
            color: surface,
            shadow: palette.shadow,
            shadow_size: 14.0 * s,
            // With no physical frame, avoid casting a dark frame-shaped
            // shadow into applications. Neon remains an optional visual glow.
            shadow_alpha: if config.border.thickness > 0.0 { 0.55 * (1.0 - fs) } else { 0.0 },
            // Frosted glass: the blurred wallpaper under the theme's surface.
            glass: if !unified && config.appearance.glass() && glass.is_none() {
                state.backdrop.clone()
            } else {
                None
            },
            tint: 0.6,
            // A dark surface melts into dark windows and wallpapers: its edge
            // gets a thin line (light themes stand out on their own).
            outline: if is_dark(palette) {
                palette.outline_variant.fade(1.0 - fs)
            } else {
                palette.outline_variant.fade(0.0)
            },
            outline_width: (1.5 * s).max(1.0),
            neon: norbanner_theme::Color::rgba(0.0, 0.0, 0.0, 0.0),
            neon_width: 0.0,
            neon_reach: 0.0,
            filled: self.filled && self.placements.dock_progress < 0.999,
            corners: self.corners,
            liquid: glass.as_ref().map(|(look, _)| Liquid {
                behind: self.behind.clone(),
                veil: self.panel_backdrop.veil().unwrap_or(0.0),
                // The base frame and floating bar keep their own glass.
                // Only the drawer and its local junction use its backdrop.
                shared: 0.0,
                bezel: look.bezel * s,
                depth: look.depth * s,
                blur: look.blur * s,
                ..look.clone()
            }),
        };
        // The monitor perimeter is a visual effect in the shader, not a
        // physical frame. No neon follows the internal seam of an attached
        // bar; only drawer geometry and the morphing dock can add an outline.
        // Both disappear with fullscreen apps and paused music.
        let mut blob_scene = blob_scene;
        if visibility < 0.999 {
            blob_scene.color = blob_scene.color.fade(visibility);
            blob_scene.shadow_alpha *= visibility;
            blob_scene.outline = blob_scene.outline.fade(visibility);
            blob_scene.glass = None;
            blob_scene.liquid = None;
            blob_scene.filled = false;
        }
        if let Some(light) = crate::modules::neon::light(config, state, now, palette.primary)
            && self.scene.inner.w > 0.0
        {
            blob_scene.neon = light.colour.fade((1.0 - fs) * visibility);
            blob_scene.neon_width = (light.width * s).max(1.0);
            blob_scene.neon_reach = light.reach * s;
        }
        let parts = self.music_parts(config, state, &blob_scene, now);
        let in_parts = self.surface.in_parts(fresh, &parts);
        // The main monitor sits at the virtual screen's origin.
        let primary = self.rect.left == 0 && self.rect.top == 0;
        // The area inside the frame, in logical pixels.
        let scene_inner = placements.layout_inner;
        let pointer = self.pointer;
        let pressed = self.pressed.is_some() || self.drag.is_some();
        let mut hits = Vec::new();
        let bar_state = &mut self.bar_state;
        let dash_state = &self.dash_state;
        let monitor = self.monitor;
        let mixer_open = self.mixer.wanted;
        let window_app = self.window_app.clone();
        let open_folder = bar_state
            .folder_open
            .and_then(|k| config.bar.folders.get(k).cloned());
        let drop_hint = self.bar_drop;
        let ghost = self
            .launch_drag
            .as_ref()
            .filter(|d| d.moving)
            .map(|d| (d.app_id.clone(), d.at))
            .or_else(|| self.desk_ghost.clone());
        let only = (in_parts && !matches!(lifecycle, Some(crate::modules::overlay::Overlay::Habitual(_)))).then_some(parts.as_slice());
        let animation_logo = self.animation_logo;
        let bounds = Rect::new(0.0, 0.0, w, h);
        let jump = self.startup_jump_anchor.and_then(|anchor| {
            if !primary || reveal < 0.999 || visibility < 0.999
                || !config.appearance.mascot_startup_animation || config.appearance.anim() <= 0.0 {
                return None;
            }
            crate::modules::overlay::jump_progress(lifecycle?, now)
                .map(|t| bar::JumpRequest { anchor, bounds, clip: bar_rect, t })
        });
        let mut jump_drawn = false;
        let content = |p: &mut Painter| {
            p.glass = glass;
            let mut ui = Ui {
                p,
                pal: palette,
                t: tokens,
                config,
                state,
                hits: &mut hits,
                pointer,
                pressed,
                now,
                layer,
            };
            let original_opacity = ui.p.opacity;
            ui.p.opacity *= visibility;
            bar_state.floating_rect = None;
            bar_state.floating_radius = 0.0;
            let mut jump_paint = None;
            if let Some(plan) = bar_plan.take() {
                ui.p.clip(bar_rect);
                let before = ui.p.opacity;
                ui.p.opacity = before * reveal;
                let first_hit = ui.hits.len();
                let travel = (1.0 - visibility) * full;
                let shifted = match config.bar.side {
                    Side::Left => Rect::new(full_rect.x - travel, full_rect.y, full_rect.w, full_rect.h),
                    Side::Right => Rect::new(full_rect.x + travel, full_rect.y, full_rect.w, full_rect.h),
                    Side::Top => Rect::new(full_rect.x, full_rect.y - travel, full_rect.w, full_rect.h),
                    Side::Bottom => Rect::new(full_rect.x, full_rect.y + travel, full_rect.w, full_rect.h),
                };
                jump_paint = bar::draw(&mut ui, shifted, bar_state, monitor, placements.dock_progress, plan, jump);
                if reveal < 0.999 || visibility < 0.999
                    || bar_state.logo_anchor.is_some_and(|anchor|
                        !crate::modules::overlay::fully_inside(anchor.rect, bar_rect)) {
                    bar_state.logo_anchor = None;
                }
                clip_hits(&mut ui.hits[first_hit..], bar_rect);
                ui.p.opacity = before;
                ui.p.unclip();
            }
            // An app held over the bar: the bar lights up where it lands.
            if drop_hint == Some(BarDrop::Pins) {
                let lit = bar_state.floating_rect.unwrap_or(bar_rect).inset(3.0);
                let radius = if bar_state.floating_rect.is_some() {
                    (bar_state.floating_radius - 3.0).max(0.0)
                } else {
                    lit.w.min(lit.h) / 2.0
                };
                ui.p.glow(lit, radius, palette.primary.with_alpha(0.55), 14.0);
                ui.p.rect(lit, radius, palette.primary.with_alpha(0.14));
            }
            fitted_drawer(&mut ui, &placements.lyrics, &panels.lyrics, lyrics::draw);
            fitted_drawer(&mut ui, &placements.dashboard, &panels.dashboard, |ui, r| {
                dashboard::draw(ui, r, dash_state);
            });
            if let Some(blob) = placements.launcher.blob {
                if placements.dock_progress > 0.0 && config.launcher.side == config.bar.side {
                    ui.p.clip(placements.launcher.clip);
                    with_panel_tokens(&mut ui, &panels.launcher.tokens, |ui| {
                        launcher::backdrop(ui, blob, placements.launcher.content)
                    });
                    ui.p.unclip();
                } else {
                    with_panel_tokens(&mut ui, &panels.launcher.tokens, |ui| {
                        launcher::backdrop(ui, blob, placements.launcher.content)
                    });
                }
            }
            fitted_drawer(&mut ui, &placements.launcher, &panels.launcher, |ui, r| {
                launcher::draw(ui, r, launcher_state)
            });
            fitted_drawer(&mut ui, &placements.session, &panels.session, |ui, r| {
                session::draw(ui, r, session_state, monitor);
            });
            fitted_drawer(&mut ui, &placements.osd, &panels.osd, |ui, r| {
                osd::draw(ui, r, monitor, mixer_open);
            });
            fitted_drawer(&mut ui, &placements.mixer, &panels.mixer, mixer::draw);
            fitted_drawer(&mut ui, &placements.update, &panels.update, update::draw);
            fitted_drawer(&mut ui, &placements.tray, &panels.tray, tray::draw);
            fitted_drawer(&mut ui, &placements.wifi, &panels.wifi, wifi::draw);
            fitted_drawer(&mut ui, &placements.bluetooth, &panels.bluetooth, bluetooth::draw);
            fitted_drawer(&mut ui, &placements.battery, &panels.battery, battery::draw);
            fitted_drawer(
                &mut ui,
                &placements.keyboard,
                &panels.keyboard,
                crate::modules::keyboard::draw,
            );
            let window_app = window_app.as_ref().map(|(_, app)| app);
            fitted_drawer(&mut ui, &placements.windows, &panels.windows, |ui, r| {
                window_list::draw(ui, r, window_app, monitor);
            });
            fitted_drawer(&mut ui, &placements.folder, &panels.folder, |ui, r| {
                if bar_state.folder_open == Some(bar::MORE) {
                    crate::modules::folder::draw_more(ui, r, &bar_state.hidden);
                } else {
                    crate::modules::folder::draw(ui, r, open_folder.as_ref());
                }
            });
            // Held over a folder: its tile and its gallery light up.
            if let Some(BarDrop::Folder(k)) = drop_hint {
                if let Some((tile, _)) = bar_state.folder_tiles.iter().find(|(_, n)| *n == k) {
                    let radius = tile.w * 0.24;
                    ui.p.glow(*tile, radius, palette.primary.with_alpha(0.7), 10.0);
                    ui.p.outline(*tile, radius, 2.0, palette.primary);
                }
                if bar_state.folder_open == Some(k) {
                    let area = placements.folder.clip.inset(5.0);
                    let radius = tokens.rounding.large;
                    ui.p.rect(area, radius, palette.primary.with_alpha(0.12));
                    ui.p.outline(area, radius, 1.5, palette.primary.with_alpha(0.8));
                }
            }
            // The charger's notice, in the lower right corner of the main
            // screen.
            if primary {
                battery::plug_notice(&mut ui, scene_inner, now);
                session::timer_notice(&mut ui, scene_inner);
                // A notice goes over them while they show.
                let plugged = state
                    .plug
                    .is_some_and(|(_, at)| at.elapsed() < battery::PLUG_SHOWN);
                let lift = if state.timer_done.is_some() {
                    tokens.font.normal * 3.2 * 2.1 + 12.0
                } else if plugged {
                    tokens.font.normal * 2.9 + 12.0
                } else {
                    0.0
                };
                crate::modules::notice::draw(&mut ui, scene_inner, lift, now);
            }
            // The app dragged out of the launcher follows the pointer.
            if let Some((app_id, (x, y))) = &ghost
                && let Some(image) = ui.state.icons.get(app_id)
            {
                let side = 44.0;
                let rect = Rect::new(x - side / 2.0, y - side / 2.0, side, side);
                ui.p.faded(0.85, |p| {
                    p.image_fit(crate::state::image_key(app_id), &image, rect);
                });
            }
            ui.p.opacity = original_opacity;
            if let Some(paint) = jump_paint {
                paint.draw(ui.p);
                jump_drawn = true;
            }
            if let Some(overlay) = lifecycle {
                crate::modules::overlay::draw(&mut ui, Rect::new(0.0, 0.0, w, h), overlay, now, animation_logo);
            }
        };
        let result = gpu.frame(&mut self.surface, &blob_scene, 96.0 * s, only, content);
        if result.is_err() {
            self.bar_state.logo_anchor = None;
        }
        result?;
        self.startup_jump_drawn = jump_drawn;
        if lifecycle.is_none() {
            self.animation_logo = hits.iter()
                .find(|h| matches!(&h.kind, HitKind::Click(crate::actions::Action::ToggleLauncher)))
                .map(|h| h.rect)
                .or(self.animation_logo);
        }
        self.hits = hits;
        if self.hidden {
            // SAFETY: Present the freshly drawn frame without taking focus.
            unsafe { let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE); }
            self.hidden = false;
        }
        Ok(())
    }

    /// The parts of the screen that follow the music, in physical pixels:
    /// the bar, and the frame's edge when its neon light is on. None while
    /// anything else shows or moves: then the whole screen is drawn.
    fn music_parts(
        &self,
        config: &Config,
        state: &SystemState,
        scene: &BlobScene,
        now: Instant,
    ) -> Vec<RECT> {
        let p = &self.placements;
        let busy = !self.scene.blobs.is_empty()
            // Preserve the entire picker while music redraws the bar,
            // including the frame before its detached geometry is settled.
            || self.windows.wanted || self.windows.progress(now) > 0.0
            || self.animating(now)
            || self.fullscreen.value(now) > 0.0
            || self.bar_drop.is_some()
            || self.desk_ghost.is_some()
            || self.launch_drag.is_some()
            || state.overlay.is_some()
            || state.notice.is_some()
            || state.timer_done.is_some()
            || state
                .plug
                .is_some_and(|(_, at)| at.elapsed() < battery::PLUG_SHOWN * 2)
            || p.bar_width <= config.border.thickness + 1.0;
        if busy {
            return Vec::new();
        }
        let (w, h) = p.size;
        let (wide, tall) = (self.surface.width as i32, self.surface.height as i32);
        let s = self.scale;
        // How far from the hole's edge the light reaches, to both sides.
        let clear = scene.liquid.as_ref().is_some_and(|l| l.clear);
        let light = if scene.neon.a <= 0.0 {
            None
        } else {
            // Use the maximum configured reach, not the current beat:
            // every pixel lit by the previous beat must be cleared too.
            let max_reach = (6.0 + 10.0 * config.appearance.neon_expand.clamp(0.0, 3.0))
                * config.appearance.neon_height.clamp(0.25, 4.0) * s;
            Some(neon_redraw_band(scene.neon_width, max_reach, clear) / s)
        };
        let inner = self.scene.inner;
        // Include the capsule's exterior light/shadow in partial redraws,
        // not just the pixels inside the previous strip.
        let bar = p.bar_width.ceil() + if p.floating_bar { light.unwrap_or(0.0).max(16.0) } else { 0.0 };
        let side = config.bar.side;
        // Each edge's strip, the round corners included.
        let deep = |outer: f32, edge: Side| {
            let lit = light.map_or(0.0, |l| outer + l + self.scene.inner_radius * 0.3 + 1.0);
            lit.max(if side == edge { bar } else { 0.0 })
        };
        let left = deep(inner.x, Side::Left);
        let top = deep(inner.y, Side::Top);
        let right = deep(w - inner.right(), Side::Right);
        let bottom = deep(h - inner.bottom(), Side::Bottom);
        let px = |v: f32| (v * s).ceil() as i32;
        let (l, t) = (px(left).min(wide), px(top).min(tall));
        let (r, b) = ((wide - px(right)).max(l), (tall - px(bottom)).max(t));
        let rect = |left, top, right, bottom| RECT {
            left,
            top,
            right,
            bottom,
        };
        [
            rect(0, 0, wide, t),
            rect(0, b, wide, tall),
            rect(0, t, l, b),
            rect(r, t, wide, b),
        ]
        .into_iter()
        .filter(|r| r.right > r.left && r.bottom > r.top)
        .collect()
    }

    /// A Windows window event may change what is behind an existing panel
    /// even when its hover state stays exactly the same.
    pub fn invalidate_panel_backdrop(&mut self) {
        if self.panel_backdrop.invalidate() {
            self.dirty = true;
        }
    }

    /// The new wallpaper texture is ready. Never keep an old snapshot over it.
    pub fn invalidate_panel_wallpaper(&mut self) {
        if self.panel_backdrop.invalidate_wallpaper() {
            self.dirty = true;
        }
    }

    /// Snapshot a still desktop only on opening. Over an application use
    /// real transparency, selected again after a window event. Never
    /// capture an already displayed panel or run a background capture loop.
    fn look_behind(&mut self, gpu: &Gpu, liquid: bool, moving: bool) {
        let visible = liquid && !self.is_fullscreen && self.open_panels().next().is_some();
        let mut backdrop = self.panel_backdrop;
        let change = backdrop.update(visible, || {
            // One backdrop is shared by the drawers on this monitor; an
            // app under any visible drawer takes precedence over wallpaper.
            self.open_panels()
                .filter_map(|panel| crate::ui::live_veil(moving, self.settled(panel.content)))
                .max_by(f32::total_cmp)
        });
        self.panel_backdrop = backdrop;
        match change {
            BackdropChange::Keep => {}
            BackdropChange::Capture => {
                self.behind = norbanner_shell::wallpaper::snapshot(self.rect)
                    .and_then(|image| gpu.picture(&image, image.width, image.height));
            }
            BackdropChange::Release => self.behind = None,
        }
    }

    /// The panels that show now, closing ones too.
    fn open_panels(&self) -> impl Iterator<Item = &Placement> {
        let p = &self.placements;
        [
            &p.dashboard,
            &p.launcher,
            &p.session,
            &p.osd,
            &p.mixer,
            &p.tray,
            &p.wifi,
            &p.bluetooth,
            &p.battery,
            &p.windows,
            &p.folder,
            &p.keyboard,
        ]
        .into_iter()
        .filter(|p| p.blob.is_some())
    }

    /// Where the open panels show live what is behind them, in logical
    /// pixels: the desktop keeps its icons and widgets out of there, so
    /// their words do not mix with the panel's.
    pub fn see_through(&self) -> Vec<Rect> {
        if self.panel_backdrop.veil().is_none() {
            return Vec::new();
        }
        let inner = self.scene.inner;
        self.open_panels()
            .filter_map(|p| p.blob)
            .flat_map(|blob| rounded_glass_mask(blob, inner))
            .collect()
    }

    /// Where a panel that is still coming out of the frame ends up, in screen
    /// pixels.
    fn settled(&self, panel: Rect) -> RECT {
        let inner = self.scene.inner;
        let (w, h) = (panel.w.min(inner.w), panel.h.min(inner.h));
        let x = panel.x.clamp(inner.x, (inner.right() - w).max(inner.x));
        let y = panel.y.clamp(inner.y, (inner.bottom() - h).max(inner.y));
        let at = Rect::new(x, y, w, h).scale(self.scale);
        RECT {
            left: self.rect.left + at.x as i32,
            top: self.rect.top + at.y as i32,
            right: self.rect.left + at.right() as i32,
            bottom: self.rect.top + at.bottom() as i32,
        }
    }

    /// The topmost hit region under the pointer.
    pub fn hit_at(&self, x: f32, y: f32, want: impl Fn(&HitKind) -> bool) -> Option<&Hit> {
        self.hits
            .iter()
            .rev()
            .find(|h| h.rect.contains(x, y) && want(&h.kind))
    }
}

/// Physical pixels needed for the widest possible perimeter light, including
/// its inset and subpixel fringe. Mirrors the shader's tube/halo limits.
fn neon_redraw_band(width: f32, reach: f32, clear: bool) -> f32 {
    let inset = (width * 0.5).clamp(1.0, 2.0);
    let halo = if clear { 0.0 } else { reach.max(1.0) * 5.5 };
    inset + width.max(0.5).max(halo) + 2.0
}

/// The anti-alias fringe of a zero-width edge has no interactive surface.
fn owns_frame_pixel(scene: &Scene, border: f32, x: f32, y: f32) -> bool {
    if border <= 0.0 {
        scene.screen.contains(x, y) && scene.distance(x, y) < 0.0
    } else {
        scene.contains(x, y)
    }
}

/// Whether the theme is dark (its surface is), however the mode was chosen.
fn is_dark(palette: &Palette) -> bool {
    let s = palette.surface;
    0.2126 * s.r + 0.7152 * s.g + 0.0722 * s.b < 0.5
}

/// Keeps a side bubble of height `h` centred at `along` inside the frame
/// vertically; near the top or bottom it goes all the way, to melt into that
/// edge.
fn hug_edges(inner: Rect, along: f32, h: f32, radius: f32) -> f32 {
    hug_range(inner.y, inner.bottom(), along, h, radius)
}

/// `along` kept inside [`start`, `end`] with room for `size`, melting into an
/// edge near its ends.
fn hug_range(start: f32, end: f32, along: f32, size: f32, radius: f32) -> f32 {
    let low = start + size / 2.0;
    let high = end - size / 2.0;
    if low > high {
        return start + (end - start) / 2.0;
    }
    let along = along.clamp(low, high);
    if along > high - radius * 1.5 {
        high
    } else if along < low + radius * 1.5 {
        low
    } else {
        along
    }
}

/// A side bubble that reaches the frame's top or bottom continues into it,
/// so the surface joins them with a smooth curve instead of a cut.
fn melt_into_frame(mut placement: Placement, inner: Rect) -> Placement {
    const REACH: f32 = 200.0;
    if let Some(blob) = &mut placement.blob {
        if blob.rect.bottom() >= inner.bottom() - 0.5 {
            blob.rect.h += REACH;
        }
        if blob.rect.y <= inner.y + 0.5 {
            blob.rect.y -= REACH;
            blob.rect.h += REACH;
        }
    }
    placement
}

/// Shared, monotonic geometry interpolation. Exact endpoints preserve the
/// original non-floating scene byte-for-byte, without a work-area change.
fn interpolate_dock_rect(from: Rect, to: Rect, progress: f32) -> Rect {
    let t = progress.clamp(0.0, 1.0);
    if t == 0.0 { return from; }
    if t == 1.0 { return to; }
    let lerp = |a: f32, b: f32| a + (b - a) * t;
    Rect::new(lerp(from.x, to.x), lerp(from.y, to.y), lerp(from.w, to.w), lerp(from.h, to.h))
}

fn detach_dock_panel(placement: &mut Placement, progress: f32) {
    if progress <= 0.0 { return; }
    if let Some(blob) = &mut placement.blob {
        // The clip is the actually visible slice of the animated drawer.
        // A detached bubble cannot paint over the dock strip below it.
        blob.rect = interpolate_dock_rect(blob.rect, placement.clip, progress);
    }
}

fn with_panel_tokens(ui: &mut Ui, tokens: &Tokens, f: impl FnOnce(&mut Ui)) {
    let mut fitted = Ui {
        p: &mut *ui.p, pal: ui.pal, t: tokens, config: ui.config, state: ui.state,
        hits: &mut *ui.hits, pointer: ui.pointer, pressed: ui.pressed,
        now: ui.now, layer: ui.layer,
    };
    f(&mut fitted);
}

fn fitted_drawer(ui: &mut Ui, placement: &Placement, panel: &PanelFit, f: impl FnOnce(&mut Ui, Rect)) {
    with_panel_tokens(ui, &panel.tokens, |ui| drawer(ui, placement, f));
}

fn drawer(ui: &mut Ui, placement: &Placement, f: impl FnOnce(&mut Ui, Rect)) {
    if placement.blob.is_none() || placement.clip.w < 1.0 || placement.clip.h < 1.0 {
        return;
    }
    ui.p.clip(placement.clip);
    let hits_before = ui.hits.len();
    f(ui, placement.content);
    // Only what shows can be clicked.
    clip_hits(&mut ui.hits[hits_before..], placement.clip);
    ui.p.unclip();
}

fn clip_hits(hits: &mut [Hit], clip: Rect) {
    for hit in hits {
        let r = hit.rect;
        let x = r.x.max(clip.x);
        let y = r.y.max(clip.y);
        let right = r.right().min(clip.right());
        let bottom = r.bottom().min(clip.bottom());
        hit.rect = Rect::new(x, y, (right - x).max(0.0), (bottom - y).max(0.0));
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        crate::dragdrop::unregister(self.hwnd);
        // SAFETY: Destroys our own window.
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

fn fullscreen_level(fullscreen: bool) -> f32 {
    if fullscreen { 1.0 } else { 0.0 }
}

#[cfg(test)]
#[test]
fn fullscreen_snap_never_animates_even_during_an_existing_animation() {
    let now = Instant::now();
    let mut transition = Anim::new(0.5);
    transition.set(0.8, Curve::Standard, 3.0, now);
    for fullscreen in [true, false, true, false] {
        transition.snap(fullscreen_level(fullscreen));
        assert_eq!(transition.value(now), if fullscreen { 1.0 } else { 0.0 });
        assert!(!transition.animating(now));
    }
}

/// The HMONITOR as an isize key.
pub fn monitor_key(monitor: HMONITOR) -> isize {
    monitor.0 as isize
}

#[cfg(test)]
mod perf;

#[cfg(test)]
mod preview;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn responsive_display_panels_fit_at_multiple_resolutions_and_scales() {
        let config = Config::default();
        let state = SystemState::default();
        let launcher_state = LauncherState::default();
        let matrix = [
            (1024.0, 600.0, 1.0), (1280.0, 720.0, 1.25),
            (1366.0, 768.0, 1.0), (1366.0, 768.0, 1.5),
            (1920.0, 1080.0, 1.25), (2560.0, 1440.0, 1.5),
            (3840.0, 2160.0, 2.0), (1080.0, 1920.0, 1.5),
            (768.0, 1024.0, 1.25),
        ];
        for (pw, ph, dpi) in matrix {
            let (w, h) = (pw / dpi, ph / dpi);
            let tokens = Tokens::for_viewport(&config, dpi, (w, h));
            let ctx = Ctx { t: &tokens, config: &config, state: &state };
            let bar = bar::width(tokens.bar_inner, config.border.thickness, tokens.padding.small);
            for edge in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
                let inner = match edge {
                    Edge::Top => Rect::new(0.0, bar, w, h - bar),
                    Edge::Bottom => Rect::new(0.0, 0.0, w, h - bar),
                    Edge::Left => Rect::new(bar, 0.0, w - bar, h),
                    Edge::Right => Rect::new(0.0, 0.0, w - bar, h),
                };
                let panels = [
                    fit_panel(&ctx, inner, |c| launcher::size(c, &launcher_state)),
                    fit_panel(&ctx, inner, dashboard::size),
                    fit_panel(&ctx, inner, |c| session::size(c, inner.h)),
                    fit_panel(&ctx, inner, |c| wifi::size(c, inner.h)),
                    fit_panel(&ctx, inner, |c| bluetooth::size(c, inner.h)),
                    fit_panel(&ctx, inner, |c| osd::size(c, 0)),
                    fit_panel(&ctx, inner, mixer::size),
                    fit_panel(&ctx, inner, tray::size),
                    fit_panel(&ctx, inner, battery::size),
                    fit_panel(&ctx, inner, crate::modules::keyboard::size),
                    fit_panel(&ctx, inner, update::size),
                    fit_panel(&ctx, inner, |c| window_list::size(c, None)),
                    fit_panel(&ctx, inner, |c| crate::modules::folder::size(c, 60)),
                    fit_panel(&ctx, inner, lyrics::size),
                ];
                for panel in panels {
                    let (pw, ph) = panel.size;
                    assert!(pw > 0.0 && ph > 0.0 && pw <= inner.w && ph <= inner.h,
                        "{w}x{h} at {dpi}, {edge:?}: {pw}x{ph} in {inner:?}");
                    let along = match edge {
                        Edge::Top | Edge::Bottom => inner.center().0,
                        _ => inner.center().1,
                    };
                    for progress in [0.25, 1.0, 1.15] {
                        let placed = place(inner, edge, along, pw, ph, progress, 20.0, 8.0);
                        let r = placed.clip;
                        assert!(r.x >= inner.x - 0.01 && r.y >= inner.y - 0.01
                            && r.right() <= inner.right() + 0.01 && r.bottom() <= inner.bottom() + 0.01);
                    }
                }
            }
        }
    }

    #[test]
    fn responsive_display_preserves_normal_launcher_and_fits_small_launcher_tokens() {
        let config = Config::default();
        let state = SystemState::default();
        let launcher_state = LauncherState::default();
        let tokens = Tokens::new(&config);
        let ctx = Ctx { t: &tokens, config: &config, state: &state };
        let natural = launcher::size(&ctx, &launcher_state);
        let large = fit_panel(&ctx, Rect::new(0.0, 0.0, 1366.0, 708.0), |c| launcher::size(c, &launcher_state));
        assert_eq!(large.tokens.bar_inner, tokens.bar_inner);
        assert_eq!(large.size, natural);
        let tiny = fit_panel(&ctx, Rect::new(0.0, 0.0, 480.0, 400.0), |c| launcher::size(c, &launcher_state));
        assert!(tiny.tokens.bar_inner < tokens.bar_inner);
        let same = launcher::size(&Ctx { t: &tiny.tokens, ..ctx }, &launcher_state);
        assert_eq!(tiny.size, same);
        assert!(same.0 <= 480.0 && same.1 <= 400.0);
    }

    #[test]
    fn neon_perimeter_redraw_covers_the_tube_and_maximum_halo() {
        assert_eq!(neon_redraw_band(1.6, 6.0, false), 36.0);
        assert_eq!(neon_redraw_band(8.0, 2.0, true), 12.0);
        assert!(neon_redraw_band(8.0, 2.0, false) >= 12.0);
        // At higher DPI the whole ring is included in every edge strip;
        // a disabled glow never changes the scene's hit testing.
        assert!(neon_redraw_band(2.4, 30.0, false) >= 167.0);
    }

    #[test]
    fn borderless_mode_releases_corners_but_not_the_bar_or_drawers() {
        let mut scene = Scene {
            screen: Rect::new(0.0, 0.0, 1366.0, 768.0),
            inner: Rect::new(0.0, 0.0, 1366.0, 708.0),
            inner_radius: 0.0,
            smoothing: 20.0,
            blobs: Vec::new(),
        };
        assert!(!owns_frame_pixel(&scene, 0.0, 0.0, 0.0));
        assert!(!owns_frame_pixel(&scene, 0.0, 1365.0, 0.0));
        assert!(!owns_frame_pixel(&scene, 0.0, 0.0, 300.0));
        assert!(owns_frame_pixel(&scene, 0.0, 683.0, 740.0));
        scene.blobs.push(Blob { rect: Rect::new(480.0, 0.0, 400.0, 250.0), radius: 20.0 });
        assert!(owns_frame_pixel(&scene, 0.0, 683.0, 50.0));
        assert!(!owns_frame_pixel(&scene, 0.0, 1365.0, 0.0));
    }

    #[test]
    fn a_bubble_hugs_the_edges_of_its_axis() {
        // In the middle it stays; near an end it melts into the edge.
        assert_eq!(hug_range(0.0, 100.0, 50.0, 20.0, 10.0), 50.0);
        assert_eq!(hug_range(0.0, 100.0, 2.0, 20.0, 10.0), 10.0);
        assert_eq!(hug_range(0.0, 100.0, 98.0, 20.0, 10.0), 90.0);
        // A bubble bigger than the axis is centred.
        assert_eq!(hug_range(0.0, 100.0, 50.0, 200.0, 10.0), 50.0);
    }
}

#[cfg(test)]
mod floating_bar_stability_tests {
    use super::*;

    #[test]
    fn floating_bar_panels_stay_out_of_the_dock_strip_on_every_edge() {
        let inner = Rect::new(60.0, 60.0, 1200.0, 640.0);
        for edge in [Edge::Left, Edge::Right, Edge::Top, Edge::Bottom] {
            let along = if matches!(edge, Edge::Left | Edge::Right) { 380.0 } else { 660.0 };
            for open in [0.15, 0.5, 1.0] {
                let original = place(inner, edge, along, 300.0, 240.0, open, 20.0, 20.0);
                let mut panel = original;
                detach_dock_panel(&mut panel, 0.0);
                assert_eq!(panel.blob, original.blob);
                detach_dock_panel(&mut panel, 1.0);
                assert_eq!(panel.blob.unwrap().rect, original.clip);
                assert_eq!(panel.content, original.content);
                assert_eq!(panel.clip, original.clip);
                let blob = panel.blob.unwrap().rect;
                assert!(blob.x >= inner.x - 0.01 && blob.right() <= inner.right() + 0.01);
                assert!(blob.y >= inner.y - 0.01 && blob.bottom() <= inner.bottom() + 0.01);
            }
        }
    }

    #[test]
    fn floating_bar_panel_interpolation_has_exact_endpoints_and_middle() {
        let normal = Rect::new(0.0, 0.0, 1366.0, 708.0);
        let desktop = Rect::new(0.0, 0.0, 1366.0, 768.0);
        assert_eq!(interpolate_dock_rect(normal, desktop, 0.0), normal);
        assert_eq!(interpolate_dock_rect(normal, desktop, 1.0), desktop);
        assert_eq!(interpolate_dock_rect(normal, desktop, 0.5).h, 738.0);
    }
}

#[cfg(test)]
mod panel_backdrop_events_tests {
    use super::*;

    #[test]
    fn panel_backdrop_events_desktop_to_app_without_hover_exit() {
        let mut state = PanelBackdrop::default();
        assert_eq!(state.update(true, || None), BackdropChange::Capture);
        assert_eq!(state.mode, BackdropMode::Snapshot);
        assert_eq!(state.update(true, || panic!("idle frame queried Windows")), BackdropChange::Keep);
        assert!(state.invalidate());
        assert!(!state.invalidate()); // burst is coalesced
        assert_eq!(state.update(true, || Some(crate::ui::VEIL_APP)), BackdropChange::Release);
        assert_eq!(state.veil(), Some(crate::ui::VEIL_APP));
        assert_eq!(state.update(true, || panic!("live frame queried Windows")), BackdropChange::Keep);
        assert!(state.invalidate());
        assert_eq!(state.update(true, || Some(crate::ui::VEIL_APP)), BackdropChange::Release);
        assert_eq!(state.veil(), Some(crate::ui::VEIL_APP));
    }

    #[test]
    fn panel_backdrop_events_return_to_desktop_without_capturing_visible_panel() {
        let mut state = PanelBackdrop::default();
        assert_eq!(state.update(true, || Some(crate::ui::VEIL_APP)), BackdropChange::Release);
        assert!(state.invalidate());
        assert_eq!(state.update(true, || None), BackdropChange::Release);
        assert_eq!(state.mode, BackdropMode::Wallpaper);
        assert_eq!(state.veil(), None);
        assert_eq!(state.update(true, || panic!("idle wallpaper queried Windows")), BackdropChange::Keep);
        assert!(state.invalidate());
        assert_eq!(state.update(true, || None), BackdropChange::Keep);
        assert_eq!(state.update(false, || panic!("closed panel queried Windows")), BackdropChange::Release);
        assert_eq!(state.mode, BackdropMode::Closed);
        assert_eq!(state.update(true, || None), BackdropChange::Capture);
    }

    #[test]
    fn panel_backdrop_events_closed_and_unaffected_monitor_do_not_capture() {
        let mut closed = PanelBackdrop::default();
        let mut other = PanelBackdrop::default();
        assert!(!closed.invalidate());
        assert_eq!(closed.update(false, || panic!("closed panel queried Windows")), BackdropChange::Release);
        assert_eq!(other.update(true, || None), BackdropChange::Capture);
        assert!(other.invalidate());
        // Other monitor is still on the desktop: keep its original image.
        assert_eq!(other.update(true, || None), BackdropChange::Keep);
        assert_eq!(other.mode, BackdropMode::Snapshot);
    }

    #[test]
    fn panel_backdrop_events_static_wallpaper_replaced_while_panel_open() {
        let mut state = PanelBackdrop::default();
        assert_eq!(state.update(true, || None), BackdropChange::Capture);
        assert!(state.invalidate()); // a pending window event must not mask the update
        assert!(!state.invalidate_wallpaper());
        assert_eq!(state.update(true, || None), BackdropChange::Release);
        assert_eq!(state.mode, BackdropMode::Wallpaper);
        assert_eq!(state.update(true, || panic!("idle frame queried Windows")), BackdropChange::Keep);
    }

    #[test]
    fn panel_backdrop_events_switch_still_video_and_back() {
        let mut state = PanelBackdrop::default();
        assert!(!state.invalidate_wallpaper()); // no work for closed panels
        assert_eq!(state.update(true, || None), BackdropChange::Capture);
        assert!(state.invalidate_wallpaper());
        assert_eq!(state.update(true, || Some(crate::ui::VEIL)), BackdropChange::Release);
        assert_eq!(state.veil(), Some(crate::ui::VEIL));
        assert!(state.invalidate_wallpaper());
        assert_eq!(state.update(true, || None), BackdropChange::Release);
        assert_eq!(state.mode, BackdropMode::Wallpaper);
        assert_eq!(state.update(false, || panic!("closed")), BackdropChange::Release);
        assert_eq!(state.update(true, || None), BackdropChange::Capture);
    }

    #[test]
    fn panel_backdrop_events_live_desktop_to_app_and_back() {
        let mut state = PanelBackdrop::default();
        assert_eq!(state.update(true, || Some(crate::ui::VEIL)), BackdropChange::Release);
        assert_eq!(state.veil(), Some(crate::ui::VEIL));
        assert!(state.invalidate());
        assert_eq!(state.update(true, || Some(crate::ui::VEIL_APP)), BackdropChange::Release);
        assert_eq!(state.veil(), Some(crate::ui::VEIL_APP));
        assert!(state.invalidate());
        assert_eq!(state.update(true, || Some(crate::ui::VEIL)), BackdropChange::Release);
        assert_eq!(state.veil(), Some(crate::ui::VEIL));
    }
}

#[cfg(test)]
mod rounded_glass_mask_tests {
    use super::*;

    #[test]
    fn rounded_glass_mask_preserves_visible_outer_corners() {
        let blob = Blob { rect: Rect::new(20.0, 30.0, 200.0, 160.0), radius: 24.0 };
        let inner = Rect::new(0.0, 0.0, 400.0, 400.0);
        let parts = rounded_glass_mask(blob, inner);
        assert!(parts.len() <= 9);
        assert!(parts.iter().any(|p| p.contains(120.0, 100.0)));
        assert!(!parts.iter().any(|p| p.contains(21.0, 31.0)));
        for p in parts {
            for (x, y) in [(p.x, p.y), (p.right(), p.y), (p.x, p.bottom()), (p.right(), p.bottom())] {
                assert!(norbanner_core::sdf::rounded_box(x, y, &blob.rect, blob.radius) <= 0.01);
            }
        }
    }

    #[test]
    fn rounded_glass_mask_clips_and_handles_square_panels() {
        let blob = Blob { rect: Rect::new(0.0, 0.0, 100.0, 80.0), radius: 0.0 };
        let inner = Rect::new(10.0, 10.0, 80.0, 60.0);
        assert_eq!(rounded_glass_mask(blob, inner), vec![inner]);
    }
}

#[cfg(test)]
#[test]
fn osd_side_resolves_all_bar_positions() {
    for preference in ["auto", "left", "right"] {
        assert_eq!(indicator_edge(Side::Left, preference), Edge::Right);
        assert_eq!(indicator_edge(Side::Right, preference), Edge::Left);
        for bar in [Side::Top, Side::Bottom] {
            assert_eq!(indicator_edge(bar, preference), if preference == "left" { Edge::Left } else { Edge::Right });
        }
    }
}

