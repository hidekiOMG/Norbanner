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
#[derive(Clone, Copy, Default, Debug)]
struct Rect { left: i32, top: i32, right: i32, bottom: i32 }

#[repr(C)]
struct MonitorInfo { size: u32, monitor: Rect, work: Rect, flags: u32 }

#[link(name = "user32")]
unsafe extern "system" {
    fn IsWindow(hwnd: Handle) -> Bool;
    fn IsZoomed(hwnd: Handle) -> Bool;
    fn IsIconic(hwnd: Handle) -> Bool;
    fn GetWindowThreadProcessId(hwnd: Handle, process_id: *mut u32) -> u32;
    fn GetWindowRect(hwnd: Handle, rect: *mut Rect) -> Bool;
    fn GetWindowRgn(hwnd: Handle, region: Handle) -> i32;
    fn SetWindowRgn(hwnd: Handle, region: Handle, redraw: Bool) -> i32;
    fn MonitorFromWindow(hwnd: Handle, flags: u32) -> Handle;
    fn GetMonitorInfoW(monitor: Handle, info: *mut MonitorInfo) -> Bool;
    fn GetDpiForWindow(hwnd: Handle) -> u32;
}
#[link(name = "gdi32")]
unsafe extern "system" {
    fn CreateRectRgn(left: i32, top: i32, right: i32, bottom: i32) -> Handle;
    fn CreateRoundRectRgn(left: i32, top: i32, right: i32, bottom: i32, width: i32, height: i32) -> Handle;
    fn EqualRgn(first: Handle, second: Handle) -> Bool;
    fn DeleteObject(object: Handle) -> Bool;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Shape { width: i32, height: i32, diameter: i32 }

/// Created handles are ours until SetWindowRgn succeeds. Then the OS owns
/// them; they must NOT be deleted by us.
struct Region(Handle);
impl Region {
    fn empty() -> Option<Self> {
        let value = unsafe { CreateRectRgn(0, 0, 0, 0) };
        (!value.is_null()).then_some(Self(value))
    }
    fn rounded(shape: Shape) -> Option<Self> {
        let value = unsafe {
            CreateRoundRectRgn(0, 0, shape.width, shape.height, shape.diameter, shape.diameter)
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
    let Some(expected) = Region::rounded(shape) else { return Observed::Unavailable; };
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
    // A slightly larger native envelope around the compositor's 14-DIP
    // anti-aliased curve. The fallback region alone has subtle 11-DIP corners.
    // The native region must not cut through the antialiased edge.
    let diameter = ((22 * dpi + 48) / 96) as i32;
    Some(Shape { width: w, height: h, diameter: diameter.min(w).min(h) })
}

fn desired(hwnd: Handle) -> Option<Shape> {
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
    round_shape(rect, info.monitor, info.work, dpi, unsafe { IsZoomed(hwnd) } != 0)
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
        let wanted = enabled.then(|| desired(hwnd)).flatten();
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
                if Region::rounded(shape).is_some_and(|region| region.transfer(hwnd)) {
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
            controller.owned.is_some() && !controller.yielded
        } else { return; };
        // Only notify on changes of state, never every resize/move frame.
        if self.0.applied.swap(applied, Ordering::AcqRel) != applied {
            let _ = app.emit_to("main", "settings-corners-shape", applied);
        }
    }
}

pub fn attach(window: &WebviewWindow, state: SettingsCorners) {
    if window.label() != "main" || state.0.system_managed { return; }
    let Ok(hwnd) = window.hwnd() else { return; };
    let id = hwnd.0 as isize;
    let initial = state.clone();
    let app = window.app_handle().clone();
    let initial_app = app.clone();
    let _ = window.run_on_main_thread(move || initial.refresh(id, &initial_app));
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

/// The WebGL glass already draws an opaque, blurred wallpaper. Only then,
/// and only while our own region is applied, remove redundant native blur
/// so the compositor's transparent antialiased corner pixels stay clear.
/// If the lens is unavailable, immediately retain/restore native blur.
#[tauri::command]
pub async fn set_settings_soft_corners(window: WebviewWindow, state: State<'_, SettingsCorners>, enabled: bool) -> Result<bool, String> {
    if window.label() != "main" || state.0.system_managed { return Ok(false); }
    let active = enabled && state.0.enabled.load(Ordering::Acquire) && state.0.applied.load(Ordering::Acquire);
    if active != state.0.soft_active.load(Ordering::Acquire) {
        let effects: Option<tauri::utils::config::WindowEffectsConfig> = if active {
            None
        } else {
            Some(tauri::window::EffectsBuilder::new().effect(tauri::window::Effect::Blur).build())
        };
        window.set_effects(effects).map_err(|e| e.to_string())?;
        state.0.soft_active.store(active, Ordering::Release);
    }
    Ok(active)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(left: i32, top: i32, right: i32, bottom: i32) -> Rect { Rect { left, top, right, bottom } }

    #[test]
    fn ordinary_maximized_fullscreen_and_tiled_geometry() {
        let monitor = r(0, 0, 1920, 1080);
        let work = r(0, 0, 1920, 1040);
        assert_eq!(round_shape(r(40, 60, 820, 620), monitor, work, 96, false),
            Some(Shape { width: 780, height: 560, diameter: 22 }));
        assert_eq!(round_shape(r(40, 60, 820, 620), monitor, work, 144, false).map(|s| s.diameter), Some(33));
        assert_eq!(round_shape(work, monitor, work, 96, true), None);
        assert_eq!(round_shape(monitor, monitor, work, 96, false), None);
        assert_eq!(round_shape(r(0, 0, 960, 1040), monitor, work, 96, false), None);
        assert_eq!(round_shape(r(960, 0, 1920, 520), monitor, work, 96, false), None);
        let secondary = r(-1920, 0, 0, 1080);
        assert!(round_shape(r(-1800, 100, -1020, 660), secondary, r(-1920, 0, 0, 1040), 96, false).is_some());
    }

    #[test]
    fn never_replace_or_clear_foreign_regions() {
        let one = Shape { width: 780, height: 560, diameter: 28 };
        let two = Shape { width: 800, height: 600, diameter: 28 };
        assert_eq!(decide(None, Observed::Absent, Some(one)), Action::Apply(one));
        assert_eq!(decide(Some(one), Observed::Ours, Some(two)), Action::Apply(two));
        assert_eq!(decide(Some(one), Observed::Ours, None), Action::Clear);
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
        let shape = Shape { width: 780, height: 560, diameter: 28 };
        assert_eq!(observe(hwnd, None), Observed::Absent);
        assert!(Region::rounded(shape).is_some_and(|region| region.transfer(hwnd)));
        assert_eq!(observe(hwnd, Some(shape)), Observed::Ours);
        assert_eq!(observe(hwnd, None), Observed::Foreign);
        assert_ne!(unsafe { SetWindowRgn(hwnd, ptr::null_mut(), 1) }, 0);
        assert_eq!(observe(hwnd, None), Observed::Absent);
    }
}
