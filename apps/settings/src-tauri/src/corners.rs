//! The optional shape of Mewon's own Settings window, not any other HWND.
//! Windows 11 keeps the native compositor's geometry. On older Windows we
//! own at most one clipping region, and never replace a foreign region.
use std::{
    ffi::c_void,
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    ptr,
    sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}},
    time::{SystemTime, UNIX_EPOCH},
};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, WebviewWindow, WindowEvent, State};

type Handle = *mut c_void;
type Bool = i32;

#[repr(C)]
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
struct Rect { left: i32, top: i32, right: i32, bottom: i32 }

#[repr(C)]
#[derive(Default)]
struct Point { x: i32, y: i32 }

#[repr(C)]
struct MonitorInfo { size: u32, monitor: Rect, work: Rect, flags: u32 }

#[link(name = "user32")]
unsafe extern "system" {
    fn IsWindow(hwnd: Handle) -> Bool;
    fn IsZoomed(hwnd: Handle) -> Bool;
    fn IsIconic(hwnd: Handle) -> Bool;
    fn GetWindowThreadProcessId(hwnd: Handle, process_id: *mut u32) -> u32;
    fn GetWindowRect(hwnd: Handle, rect: *mut Rect) -> Bool;
    fn GetClientRect(hwnd: Handle, rect: *mut Rect) -> Bool;
    fn ClientToScreen(hwnd: Handle, point: *mut Point) -> Bool;
    fn GetWindowRgn(hwnd: Handle, region: Handle) -> i32;
    fn SetWindowRgn(hwnd: Handle, region: Handle, redraw: Bool) -> i32;
    fn MonitorFromWindow(hwnd: Handle, flags: u32) -> Handle;
    fn GetMonitorInfoW(monitor: Handle, info: *mut MonitorInfo) -> Bool;
    fn GetDpiForWindow(hwnd: Handle) -> u32;
    fn GetWindowLongPtrW(hwnd: Handle, index: i32) -> isize;
    fn SetWindowLongPtrW(hwnd: Handle, index: i32, value: isize) -> isize;
    fn SetWindowPos(hwnd: Handle, after: Handle, x: i32, y: i32, cx: i32, cy: i32, flags: u32) -> Bool;
}
#[link(name = "gdi32")]
unsafe extern "system" {
    fn CreateRectRgn(left: i32, top: i32, right: i32, bottom: i32) -> Handle;
    fn CreateRoundRectRgn(left: i32, top: i32, right: i32, bottom: i32, width: i32, height: i32) -> Handle;
    fn EqualRgn(first: Handle, second: Handle) -> Bool;
    fn DeleteObject(object: Handle) -> Bool;
}

// Native Windows 10 non-client handling. Keep the thick-frame capability
// (resize, Snap and maximize) but never let the classic caption/border paint.
type SubclassProc = unsafe extern "system" fn(Handle, u32, usize, isize, usize, usize) -> isize;
#[link(name = "comctl32")]
unsafe extern "system" {
    fn SetWindowSubclass(hwnd: Handle, proc: SubclassProc, id: usize, data: usize) -> Bool;
    fn RemoveWindowSubclass(hwnd: Handle, proc: SubclassProc, id: usize) -> Bool;
    fn DefSubclassProc(hwnd: Handle, message: u32, wparam: usize, lparam: isize) -> isize;
}
const FRAME_SUBCLASS: usize = 0x4d45574f;
const WS_CAPTION: isize = 0x00c0_0000;
const WS_THICKFRAME: isize = 0x0004_0000;
const GWL_STYLE: i32 = -16;
const WM_STYLECHANGING: u32 = 0x007c;
#[repr(C)]
struct StyleStruct { old_style: u32, new_style: u32 }
const WM_NCCALCSIZE: u32 = 0x0083;
const WM_NCHITTEST: u32 = 0x0084;
const WM_NCPAINT: u32 = 0x0085;
const WM_NCACTIVATE: u32 = 0x0086;
const WM_NCDESTROY: u32 = 0x0082;
const HTCLIENT: isize = 1;
fn frameless_style(style: isize) -> isize {
    style & !WS_CAPTION
}

fn resize_hit(rect: Rect, x: i32, y: i32, edge: i32) -> Option<isize> {
    if x < rect.left || x >= rect.right || y < rect.top || y >= rect.bottom { return None; }
    let l = x - rect.left < edge;
    let r = rect.right - x <= edge;
    let t = y - rect.top < edge;
    let b = rect.bottom - y <= edge;
    match (l, r, t, b) {
        (true, _, true, _) => Some(13), (_, true, true, _) => Some(14),
        (true, _, _, true) => Some(16), (_, true, _, true) => Some(17),
        (true, _, _, _) => Some(10), (_, true, _, _) => Some(11),
        (_, _, true, _) => Some(12), (_, _, _, true) => Some(15),
        _ => None,
    }
}

unsafe extern "system" fn settings_frame_proc(hwnd: Handle, message: u32, wparam: usize, lparam: isize, id: usize, _: usize) -> isize {
    // The subclass is installed only on our Settings HWND, on its GUI thread.
    // On maximize, defer geometry to Tao so the work-area insets stay correct.
    unsafe {
        match message {
            WM_STYLECHANGING if wparam as i32 == GWL_STYLE && lparam != 0 => {
                // Theme changes and Restore/Maximize can reapply native
                // styles. Constrain only the caption bits on this HWND.
                let style = &mut *(lparam as *mut StyleStruct);
                style.new_style = frameless_style(style.new_style as isize) as u32;
            }
            WM_NCCALCSIZE if IsZoomed(hwnd) == 0 => return 0,
            WM_NCPAINT => return 0,
            WM_NCACTIVATE => return DefSubclassProc(hwnd, message, wparam, -1),
            WM_NCDESTROY => { RemoveWindowSubclass(hwnd, settings_frame_proc, id); }
            WM_NCHITTEST => {
                let original = DefSubclassProc(hwnd, message, wparam, lparam);
                if original == HTCLIENT && IsZoomed(hwnd) == 0
                    && GetWindowLongPtrW(hwnd, GWL_STYLE) & WS_THICKFRAME != 0
                {
                    let mut rect = Rect::default();
                    let x = (lparam as u16 as i16) as i32;
                    let y = ((lparam >> 16) as u16 as i16) as i32;
                    let edge = (5 * GetDpiForWindow(hwnd).clamp(96, 480) / 96) as i32;
                    if GetWindowRect(hwnd, &mut rect) != 0 {
                        if let Some(hit) = resize_hit(rect, x, y, edge) { return hit; }
                    }
                }
                return original;
            }
            _ => {}
        }
        DefSubclassProc(hwnd, message, wparam, lparam)
    }
}

fn install_legacy_frame(hwnd: Handle) -> bool {
    if !our_window(hwnd) { return false; }
    unsafe {
        if SetWindowSubclass(hwnd, settings_frame_proc, FRAME_SUBCLASS, 0) == 0 { return false; }
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
        let new_style = frameless_style(style);
        if new_style != style { SetWindowLongPtrW(hwnd, GWL_STYLE, new_style); }
        // SWP_NOSIZE | NOMOVE | NOZORDER | NOACTIVATE | FRAMECHANGED.
        SetWindowPos(hwnd, ptr::null_mut(), 0, 0, 0, 0, 0x0037) != 0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Shape { left: i32, top: i32, width: i32, height: i32, diameter: i32 }

impl Shape {
    fn outer(width: i32, height: i32, diameter: i32) -> Self {
        Self { left: 0, top: 0, width, height, diameter }
    }
}

/// Created handles are ours until SetWindowRgn succeeds. Then the OS owns
/// them; they must NOT be deleted by us.
struct Region(Handle);
impl Region {
    fn empty() -> Option<Self> {
        let value = unsafe { CreateRectRgn(0, 0, 0, 0) };
        (!value.is_null()).then_some(Self(value))
    }
    fn for_shape(shape: Shape) -> Option<Self> {
        let right = shape.left.checked_add(shape.width)?;
        let bottom = shape.top.checked_add(shape.height)?;
        let value = unsafe {
            if shape.diameter == 0 {
                CreateRectRgn(shape.left, shape.top, right, bottom)
            } else {
                CreateRoundRectRgn(shape.left, shape.top, right, bottom, shape.diameter, shape.diameter)
            }
        };
        (!value.is_null()).then_some(Self(value))
    }
    fn transfer(self, hwnd: Handle) -> bool {
        if unsafe { SetWindowRgn(hwnd, self.0, 1) } == 0 {
            return false;
        }
        std::mem::forget(self);
        true
    }
}
impl Drop for Region {
    fn drop(&mut self) {
        if !self.0.is_null() { unsafe { DeleteObject(self.0); } }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Observed { Absent, Ours, Foreign, Unavailable }

fn observe(hwnd: Handle, previously_owned: Option<Shape>) -> Observed {
    let Some(current) = Region::empty() else { return Observed::Unavailable; };
    if unsafe { GetWindowRgn(hwnd, current.0) } == 0 { return Observed::Absent; }
    let Some(shape) = previously_owned else { return Observed::Foreign; };
    let Some(expected) = Region::for_shape(shape) else { return Observed::Unavailable; };
    if unsafe { EqualRgn(current.0, expected.0) } != 0 { Observed::Ours }
    else { Observed::Foreign }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action { Keep, Apply(Shape), Clear, Yield }

fn decide(owned: Option<Shape>, observed: Observed, wanted: Option<Shape>) -> Action {
    if matches!(observed, Observed::Foreign | Observed::Unavailable)
        || (owned.is_some() && observed == Observed::Absent)
    {
        return Action::Yield;
    }
    if wanted == owned { return Action::Keep; }
    match wanted {
        Some(shape) => Action::Apply(shape),
        None if owned.is_some() && observed == Observed::Ours => Action::Clear,
        None => Action::Keep,
    }
}

fn our_window(hwnd: Handle) -> bool {
    if hwnd.is_null() || unsafe { IsWindow(hwnd) } == 0 { return false; }
    let mut pid = 0;
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid); }
    pid == std::process::id()
}

fn round_shape(rect: Rect, monitor: Rect, work: Rect, dpi: u32, maximized: bool) -> Option<Shape> {
    if maximized { return None; }
    let w = rect.right.saturating_sub(rect.left);
    let h = rect.bottom.saturating_sub(rect.top);
    if w <= 0 || h <= 0 { return None; }
    let dpi = if dpi == 0 { 96 } else { dpi.clamp(48, 480) };
    let tolerance = (8 * dpi / 96) as i32;
    let near = |a: i32, b: i32| a.abs_diff(b) <= tolerance as u32;
    // Borderless full-screen windows and snapped layouts must stay square.
    let covers_monitor = rect.left <= monitor.left + tolerance &&
        rect.top <= monitor.top + tolerance &&
        rect.right >= monitor.right - tolerance &&
        rect.bottom >= monitor.bottom - tolerance;
    let left = near(rect.left, work.left);
    let right = near(rect.right, work.right);
    let top = near(rect.top, work.top);
    let bottom = near(rect.bottom, work.bottom);
    let full_width = left && right;
    let full_height = top && bottom;
    let half_width = near(w, (work.right - work.left) / 2);
    let half_height = near(h, (work.bottom - work.top) / 2);
    let tiled = (full_height && (left || right)) || (full_width && (top || bottom)) ||
        (half_width && half_height && (left || right) && (top || bottom));
    if covers_monitor || tiled { return None; }
    // Keep a one-DIP envelope around the compositor's existing 14-DIP
    // antialiased curve. A wider gap exposed stray native corner pixels.
    let diameter = ((26 * dpi + 48) / 96) as i32;
    Some(Shape::outer(w, h, diameter.min(w).min(h)))
}

/// A maximized frameless window can still have an invisible sizing frame.
/// Clip to its actual WebView/client area inside the available work area;
/// a square region excludes native white strips without resizing the window.
/// Do not install a region if the client already fills the entire window.
fn client_shape(window: Rect, client: Rect, work: Option<Rect>, diameter: i32) -> Option<Shape> {
    let mut clip = Rect {
        left: window.left.max(client.left), top: window.top.max(client.top),
        right: window.right.min(client.right), bottom: window.bottom.min(client.bottom),
    };
    if let Some(work) = work {
        clip.left = clip.left.max(work.left);
        clip.top = clip.top.max(work.top);
        clip.right = clip.right.min(work.right);
        clip.bottom = clip.bottom.min(work.bottom);
    }
    let width = clip.right.checked_sub(clip.left)?;
    let height = clip.bottom.checked_sub(clip.top)?;
    if width <= 0 || height <= 0 { return None; }
    if diameter == 0 && clip == window { return None; }
    Some(Shape {
        left: clip.left.checked_sub(window.left)?, top: clip.top.checked_sub(window.top)?,
        width, height, diameter: diameter.min(width).min(height),
    })
}

fn client_screen_rect(hwnd: Handle) -> Option<Rect> {
    let mut local = Rect::default();
    let mut origin = Point::default();
    if unsafe { GetClientRect(hwnd, &mut local) } == 0
        || unsafe { ClientToScreen(hwnd, &mut origin) } == 0 { return None; }
    let width = local.right.checked_sub(local.left)?;
    let height = local.bottom.checked_sub(local.top)?;
    if width <= 0 || height <= 0 { return None; }
    Some(Rect { left: origin.x, top: origin.y,
        right: origin.x.checked_add(width)?, bottom: origin.y.checked_add(height)? })
}

// Outer None means a query failed (keep the previous shape for now).
// Inner None is an intentional native/square no-clip state.
fn desired(hwnd: Handle) -> Option<Option<Shape>> {
    let mut rect = Rect::default();
    if unsafe { GetWindowRect(hwnd, &mut rect) } == 0 { return None; }
    let monitor = unsafe { MonitorFromWindow(hwnd, 2) }; // nearest monitor
    if monitor.is_null() { return None; }
    let mut info = MonitorInfo {
        size: std::mem::size_of::<MonitorInfo>() as u32,
        monitor: Rect::default(), work: Rect::default(), flags: 0,
    };
    if unsafe { GetMonitorInfoW(monitor, &mut info) } == 0 { return None; }
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if unsafe { IsZoomed(hwnd) } != 0 {
        return Some(client_shape(rect, client_screen_rect(hwnd)?, Some(info.work), 0));
    }
    let Some(shape) = round_shape(rect, info.monitor, info.work, dpi, false) else {
        // Snapped and fullscreen states keep their native square geometry.
        return Some(None);
    };
    Some(client_shape(rect, client_screen_rect(hwnd)?, None, shape.diameter))
}

#[derive(Default)]
struct Controller {
    hwnd: isize,
    owned: Option<Shape>,
    yielded: bool,
}
impl Controller {
    fn refresh(&mut self, id: isize, enabled: bool) {
        let hwnd = id as Handle;
        if !our_window(hwnd) { return; }
        if self.hwnd != id {
            *self = Self { hwnd: id, ..Self::default() };
        }
        if !enabled { self.yielded = false; }
        if self.yielded { return; }
        if enabled && unsafe { IsIconic(hwnd) } != 0 { return; }
        let wanted = if enabled {
            let Some(wanted) = desired(hwnd) else { return; };
            wanted
        } else { None };
        // Moving a normal window does not allocate a region or redraw it.
        if self.owned == wanted { return; }
        match decide(self.owned, observe(hwnd, self.owned), wanted) {
            Action::Keep => {}
            Action::Yield => {
                // Another component already controls the window, or removed
                // our region. Don't fight it on future resize/move events.
                self.owned = None;
                self.yielded = true;
            }
            Action::Clear => {
                if unsafe { SetWindowRgn(hwnd, ptr::null_mut(), 1) } != 0 {
                    self.owned = None;
                } else {
                    eprintln!("Mewon's Settings: could not restore the window region");
                }
            }
            Action::Apply(shape) => {
                if Region::for_shape(shape).is_some_and(|region| region.transfer(hwnd)) {
                    self.owned = Some(shape);
                } else {
                    // A failed resize must not leave an old-size clip behind.
                    if self.owned.is_some() && observe(hwnd, self.owned) == Observed::Ours
                        && unsafe { SetWindowRgn(hwnd, ptr::null_mut(), 1) } != 0
                    {
                        self.owned = None;
                    }
                    self.yielded = true;
                    eprintln!("Mewon's Settings: rounded region unavailable; keeping native geometry");
                }
            }
        }
    }
}

fn read_preference(path: &Path) -> bool {
    match fs::read_to_string(path) {
        Ok(value) => value.trim() == "on",
        Err(error) if error.kind() == io::ErrorKind::NotFound => true,
        Err(_) => false,
    }
}
fn write_preference(path: &Path, enabled: bool) -> io::Result<()> {
    let parent = path.parent().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Missing preference directory"))?;
    fs::create_dir_all(parent)?;
    let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
    let temp = parent.join(format!("settings-corners-{}-{stamp}.tmp", std::process::id()));
    let result = (|| {
        let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&temp)?;
        file.write_all(if enabled { b"on\n" } else { b"off\n" })?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, path)
    })();
    if result.is_err() { let _ = fs::remove_file(temp); }
    result
}

struct Inner {
    path: PathBuf,
    enabled: AtomicBool,
    system_managed: bool,
    controller: Mutex<Controller>,
    preference_write: Mutex<()>,
    applied: AtomicBool,
    soft_active: AtomicBool,
}
#[derive(Clone)]
pub struct SettingsCorners(Arc<Inner>);

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CornerPreference {
    enabled: bool,
    system_managed: bool,
    applied: bool,
}
impl SettingsCorners {
    pub fn new() -> Self {
        // Separate from shell.json: previous shell binaries cannot erase
        // this Settings-only preference while saving their configuration.
        let path = norbanner_config::default_path().with_file_name("settings-window-corners.txt");
        let enabled = read_preference(&path);
        Self(Arc::new(Inner {
            path, enabled: AtomicBool::new(enabled),
            system_managed: norbanner_shell::system::is_windows_11(),
            controller: Mutex::new(Controller::default()),
            preference_write: Mutex::new(()),
            applied: AtomicBool::new(false),
            soft_active: AtomicBool::new(false),
        }))
    }
    fn preference(&self) -> CornerPreference {
        CornerPreference {
            enabled: !self.0.system_managed && self.0.enabled.load(Ordering::Acquire),
            system_managed: self.0.system_managed,
            applied: self.0.applied.load(Ordering::Acquire),
        }
    }
    fn refresh(&self, hwnd: isize, app: &AppHandle) {
        // Windows 11 already provides its own corner policy. Never layer
        // a custom region or change its compositor preferences.
        if self.0.system_managed { return; }
        // SetWindowRgn can synchronously cause window events. Skip re-entry.
        let applied = if let Ok(mut controller) = self.0.controller.try_lock() {
            controller.refresh(hwnd, self.0.enabled.load(Ordering::Acquire));
            controller.owned.is_some_and(|shape| shape.diameter > 0) && !controller.yielded
        } else { return; };
        // Only notify on changes of state, never every resize/move frame.
        if self.0.applied.swap(applied, Ordering::AcqRel) != applied {
            let _ = app.emit_to("main", "settings-corners-shape", applied);
        }
    }
}

pub fn attach(window: &WebviewWindow, state: SettingsCorners) {
    if window.label() != "main" || state.0.system_managed { return; }
    let Ok(hwnd) = window.hwnd() else { let _ = window.show(); return; };
    let id = hwnd.0 as isize;
    let initial = state.clone();
    let app = window.app_handle().clone();
    let initial_app = app.clone();
    let show = window.clone();
    // The legacy HWND starts hidden: configure non-client geometry before
    // showing it, avoiding the flash of a Windows title bar.
    if window.run_on_main_thread(move || {
        if !install_legacy_frame(id as Handle) {
            norbanner_shell::log::line("could not install the Settings non-client frame handler");
        }
        initial.refresh(id, &initial_app);
        let _ = show.show();
    }).is_err() {
        let _ = window.show();
    }
    window.on_window_event(move |event| match event {
        WindowEvent::Resized(_) | WindowEvent::Moved(_) | WindowEvent::ScaleFactorChanged { .. } | WindowEvent::Focused(true) => {
            state.refresh(id, &app);
        }
        WindowEvent::Destroyed => {
            if let Ok(mut controller) = state.0.controller.try_lock() {
                if controller.hwnd == id {
                    *controller = Controller::default();
                    state.0.applied.store(false, Ordering::Release);
                    state.0.soft_active.store(false, Ordering::Release);
                }
            }
        }
        _ => {}
    });
}

#[tauri::command]
pub fn get_settings_corners(state: State<'_, SettingsCorners>) -> CornerPreference {
    state.preference()
}

#[tauri::command]
pub async fn set_settings_corners(window: WebviewWindow, state: State<'_, SettingsCorners>, enabled: bool) -> Result<CornerPreference, String> {
    if window.label() != "main" { return Err("Not the Settings window.".into()); }
    if state.0.system_managed { return Ok(state.preference()); }
    let hwnd = window.hwnd().map_err(|e| e.to_string())?.0 as isize;
    {
        let _lock = state.0.preference_write.lock().map_err(|e| e.to_string())?;
        write_preference(&state.0.path, enabled).map_err(|e| e.to_string())?;
        state.0.enabled.store(enabled, Ordering::Release);
    }
    let update = state.inner().clone();
    let app = window.app_handle().clone();
    window.run_on_main_thread(move || update.refresh(hwnd, &app)).map_err(|e| e.to_string())?;
    Ok(state.preference())
}

/// The lens owns the static material when available. Otherwise the WebView
/// itself draws translucent glass over the real wallpaper. On Windows 10
/// never restore native DWM blur: it can expose the classic caption/frame.
#[tauri::command]
pub async fn set_settings_soft_corners(window: WebviewWindow, state: State<'_, SettingsCorners>, enabled: bool) -> Result<bool, String> {
    if window.label() != "main" || state.0.system_managed { return Ok(false); }
    let active = enabled;
    state.0.soft_active.store(active, Ordering::Release);
    Ok(active)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(left: i32, top: i32, right: i32, bottom: i32) -> Rect { Rect { left, top, right, bottom } }

    #[test]
    fn native_caption_is_removed_without_losing_resizing() {
        assert_eq!(frameless_style(WS_CAPTION | WS_THICKFRAME | 0x80000), WS_THICKFRAME | 0x80000);
        let rect = r(-800, 10, -20, 570);
        assert_eq!(resize_hit(rect, -799, 11, 5), Some(13));
        assert_eq!(resize_hit(rect, -21, 568, 5), Some(17));
        assert_eq!(resize_hit(rect, -400, 100, 5), None);
        assert_eq!(resize_hit(rect, 1, 30, 5), None);
    }

    #[test]
    fn ordinary_maximized_fullscreen_and_tiled_geometry() {
        let monitor = r(0, 0, 1920, 1080);
        let work = r(0, 0, 1920, 1040);
        assert_eq!(round_shape(r(40, 60, 820, 620), monitor, work, 96, false),
            Some(Shape::outer(780, 560, 26)));
        assert_eq!(round_shape(r(40, 60, 820, 620), monitor, work, 144, false).map(|s| s.diameter), Some(39));
        assert_eq!(round_shape(work, monitor, work, 96, true), None);
        assert_eq!(round_shape(monitor, monitor, work, 96, false), None);
        assert_eq!(round_shape(r(0, 0, 960, 1040), monitor, work, 96, false), None);
        assert_eq!(round_shape(r(960, 0, 1920, 520), monitor, work, 96, false), None);
        let secondary = r(-1920, 0, 0, 1080);
        assert!(round_shape(r(-1800, 100, -1020, 660), secondary, r(-1920, 0, 0, 1040), 96, false).is_some());
    }

    #[test]
    fn maximized_client_stays_square_and_excludes_invisible_frame() {
        let window = r(-8, -8, 1374, 716);
        let work = r(0, 0, 1366, 708);
        let square = Shape { left: 8, top: 8, width: 1366, height: 708, diameter: 0 };
        assert_eq!(client_shape(window, work, Some(work), 0), Some(square));
        // No unnecessary native region on already exactly fitted windows.
        assert_eq!(client_shape(work, work, Some(work), 0), None);
        // Don't hide the reserved strip or the auto-hide activation edge.
        let inner = r(0, 0, 1366, 707);
        assert_eq!(client_shape(window, inner, Some(work), 0).unwrap().height, 707);
        // The actual client may fill the outer rect on a borderless window.
        assert_eq!(client_shape(window, window, Some(work), 0), Some(square));
        let secondary = r(-1920, 0, 0, 1040);
        assert_eq!(client_shape(r(-1932, -12, 12, 1052), secondary, Some(secondary), 0),
            Some(Shape { left: 12, top: 12, width: 1920, height: 1040, diameter: 0 }));
        let restored = r(293, 74, 1072, 634);
        assert_eq!(client_shape(restored, restored, None, 26), Some(Shape::outer(779, 560, 26)));
    }

    #[test]
    fn never_replace_or_clear_foreign_regions() {
        let one = Shape::outer(780, 560, 26);
        let two = Shape::outer(800, 600, 26);
        assert_eq!(decide(None, Observed::Absent, Some(one)), Action::Apply(one));
        assert_eq!(decide(Some(one), Observed::Ours, Some(two)), Action::Apply(two));
        assert_eq!(decide(Some(one), Observed::Ours, None), Action::Clear);
        let maximized = Shape { left: 8, top: 8, width: 1366, height: 708, diameter: 0 };
        assert_eq!(decide(Some(one), Observed::Ours, Some(maximized)), Action::Apply(maximized));
        assert_eq!(decide(Some(maximized), Observed::Ours, Some(one)), Action::Apply(one));
        assert_eq!(decide(Some(maximized), Observed::Foreign, Some(one)), Action::Yield);
        assert_eq!(decide(None, Observed::Foreign, Some(one)), Action::Yield);
        assert_eq!(decide(Some(one), Observed::Foreign, None), Action::Yield);
        assert_eq!(decide(Some(one), Observed::Absent, Some(two)), Action::Yield);
        assert_eq!(decide(None, Observed::Unavailable, Some(one)), Action::Yield);
    }

    #[test]
    fn preference_is_separate_persistent_and_defaults_safely() {
        let dir = std::env::temp_dir().join(format!("mewons-corners-test-{}", std::process::id()));
        let path = dir.join("settings-window-corners.txt");
        let _ = fs::remove_dir_all(&dir);
        assert!(read_preference(&path));
        assert!(write_preference(&path, false).is_ok());
        assert!(!read_preference(&path));
        assert!(write_preference(&path, true).is_ok());
        assert!(read_preference(&path));
        assert!(fs::write(&path, "corrupt").is_ok());
        assert!(!read_preference(&path));
        let _ = fs::remove_dir_all(dir);
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn CreateWindowExW(ex: u32, class: *const u16, title: *const u16, style: u32,
            x: i32, y: i32, w: i32, h: i32, parent: Handle, menu: Handle, instance: Handle, param: Handle) -> Handle;
        fn DestroyWindow(hwnd: Handle) -> Bool;
    }
    #[test]
    fn native_region_roundtrip_on_a_hidden_test_window() {
        // No hooks, no other processes, no visible desktop window.
        let class: Vec<u16> = "STATIC\0".encode_utf16().collect();
        let title: Vec<u16> = "Mewon's corner test\0".encode_utf16().collect();
        let hwnd = unsafe { CreateWindowExW(0, class.as_ptr(), title.as_ptr(), 0x00cf0000,
            120, 110, 780, 560, ptr::null_mut(), ptr::null_mut(), ptr::null_mut(), ptr::null_mut()) };
        assert!(!hwnd.is_null());
        struct TestWindow(Handle);
        impl Drop for TestWindow { fn drop(&mut self) { unsafe { DestroyWindow(self.0); } } }
        let _window = TestWindow(hwnd);
        assert!(our_window(hwnd));
        let shape = Shape::outer(780, 560, 26);
        assert_eq!(observe(hwnd, None), Observed::Absent);
        assert!(Region::for_shape(shape).is_some_and(|region| region.transfer(hwnd)));
        assert_eq!(observe(hwnd, Some(shape)), Observed::Ours);
        assert_eq!(observe(hwnd, None), Observed::Foreign);
        let square = Shape { left: 8, top: 8, width: 764, height: 544, diameter: 0 };
        assert!(Region::for_shape(square).is_some_and(|region| region.transfer(hwnd)));
        assert_eq!(observe(hwnd, Some(square)), Observed::Ours);
        assert!(Region::for_shape(shape).is_some_and(|region| region.transfer(hwnd)));
        assert_eq!(observe(hwnd, Some(shape)), Observed::Ours);
        assert_ne!(unsafe { SetWindowRgn(hwnd, ptr::null_mut(), 1) }, 0);
        assert_eq!(observe(hwnd, None), Observed::Absent);
    }
}
