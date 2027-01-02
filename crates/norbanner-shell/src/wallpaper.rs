//! The desktop wallpaper: which one is set, its colours (the shell's
//! Material You source) and changing it from the launcher's switcher.

use std::{
    collections::HashSet,
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    sync::Mutex,
};

use windows::{
    Win32::{
        System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree},
        UI::{
            Shell::{DesktopWallpaper, IDesktopWallpaper},
            WindowsAndMessaging::{
                SPI_GETDESKWALLPAPER, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
            },
        },
    },
    core::{HSTRING, PCWSTR},
};

use crate::icons::IconImage;

const MAX_FILE: u64 = 64 * 1024 * 1024;
const IMAGE_EXTENSIONS: [&str; 9] = [
    "jpg", "jpeg", "png", "bmp", "webp", "jxr", "tif", "tiff", "jfif",
];

/// What a file is as a wallpaper.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Media {
    /// Set as Windows' own wallpaper.
    Image,
}

/// What `path` is as a wallpaper, by its extension; `None` for other files.
#[must_use]
pub fn media(path: &Path) -> Option<Media> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    IMAGE_EXTENSIONS.contains(&ext.as_str()).then_some(Media::Image)
}

/// The wallpaper file of the primary desktop. Windows names the file it was
/// set from, which may be gone, or no file at all (Spotlight, a picture per
/// screen): the copy it keeps of what it shows is used then.
#[must_use]
pub fn current() -> Option<PathBuf> {
    named().or_else(|| {
        let kept = PathBuf::from(std::env::var_os("APPDATA")?)
            .join("Microsoft\\Windows\\Themes\\TranscodedWallpaper");
        // An empty name is a plain colour: the kept copy is an old picture.
        (has_picture() && kept.is_file()).then_some(kept)
    })
}

/// Whether Windows shows a picture on the desktop, and not a plain colour.
fn has_picture() -> bool {
    // SAFETY: Documented shell object and a read-only call; the returned
    // string is freed once read.
    unsafe {
        let Ok(desktop) =
            CoCreateInstance::<_, IDesktopWallpaper>(&DesktopWallpaper, None, CLSCTX_ALL)
        else {
            return false;
        };
        let Ok(monitor) = desktop.GetMonitorDevicePathAt(0) else {
            return false;
        };
        let path = desktop.GetWallpaper(PCWSTR(monitor.0));
        CoTaskMemFree(Some(monitor.0.cast()));
        path.is_ok_and(|path| {
            let set = !path.is_null() && *path.0 != 0;
            CoTaskMemFree(Some(path.0.cast()));
            set
        })
    }
}

/// The file Windows was told to show, if it is still there.
fn named() -> Option<PathBuf> {
    let mut buffer = [0u16; 1024];
    // SAFETY: The buffer is valid for its length in characters.
    unsafe {
        SystemParametersInfoW(
            SPI_GETDESKWALLPAPER,
            buffer.len() as u32,
            Some(buffer.as_mut_ptr().cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .ok()?;
    }
    let len = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    let path = PathBuf::from(String::from_utf16_lossy(&buffer[..len]));
    path.is_file().then_some(path)
}

/// The wallpaper Wallpaper Engine shows, when it runs: its file for an image
/// wallpaper, or the project's preview for a scene or a video (which cannot
/// be decoded here). It is what the user sees, so it is the better colour
/// source than the static wallpaper behind it.
#[must_use]
pub fn engine() -> Option<PathBuf> {
    let dir = engine_folder()?;
    let config: serde_json::Value =
        serde_json::from_slice(&read_limited(&dir.join("config.json"))?).ok()?;
    engine_current(&config)
}

/// Wallpaper Engine's folder, from its running program.
pub fn engine_folder() -> Option<PathBuf> {
    engine_program()?.parent().map(Path::to_path_buf)
}

/// Wallpaper Engine's folder while it shows a wallpaper: the visible one is
/// its own then, and the desktop behind it must be left alone. Open with no
/// wallpaper chosen it shows nothing, and gets in nobody's way.
#[must_use]
pub fn engine_showing() -> Option<PathBuf> {
    let dir = engine_folder()?;
    let config = read_limited(&dir.join("config.json"))
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok());
    // Settings that cannot be read: it runs, so it most likely shows one.
    config
        .is_none_or(|config| engine_shows(&config))
        .then_some(dir)
}

/// A renderer that really occupies a Windows desktop host. The identity
/// includes its process so a recycled HWND cannot be mistaken for the old one.
#[derive(Clone, Copy, Debug)]
pub struct DesktopRenderer {
    pub hwnd: isize,
    pub pid: u32,
    pub bounds: windows::Win32::Foundation::RECT,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExternalWallpaper {
    pub renderers: Vec<(isize, u32)>,
    /// An optional preview-file watcher; never evidence of a visible provider.
    pub engine_folder: Option<PathBuf>,
}

/// Kept for the desktop's top-level fullscreen-window exclusion.
pub fn is_frame_rust_wallpaper_class(class: &str) -> bool {
    class.strip_prefix("FrameRustWallpaperWindow_").is_some_and(|id| {
        !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())
    })
}

fn desktop_host(class: &str) -> bool {
    matches!(class, "Progman" | "WorkerW")
}

fn excluded_desktop_class(class: &str) -> bool {
    let lower = class.to_ascii_lowercase();
    lower.contains("norbanner") || lower.contains("mewon") || lower.contains("menio")
        || matches!(lower.as_str(), "shelldll_defview" | "syslistview32" | "directuihwnd")
}

pub fn covers_display(window: windows::Win32::Foundation::RECT, monitor: windows::Win32::Foundation::RECT) -> bool {
    monitor.right > monitor.left && monitor.bottom > monitor.top
        && window.left <= monitor.left && window.top <= monitor.top
        && window.right >= monitor.right && window.bottom >= monitor.bottom
}

/// Only visible, foreign, full-display windows attached to Explorer's actual
/// desktop hosts qualify. An ordinary fullscreen app or Settings window does
/// not. No class/process allowlist, videos, frame capture, injection or timer.
pub fn desktop_renderers() -> Vec<DesktopRenderer> {
    use windows::{
        Win32::{
            Foundation::{HWND, LPARAM, RECT},
            Graphics::{Gdi::{GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONULL},
                Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED}},
            UI::{HiDpi::{DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
                SetThreadDpiAwarenessContext},
                WindowsAndMessaging::{EnumChildWindows, EnumWindows, GetClassNameW, GetParent,
                    GetShellWindow, GetWindowRect, GetWindowThreadProcessId, IsWindowVisible,
                    GetWindowLongPtrW, GetLayeredWindowAttributes, GWL_EXSTYLE, LWA_ALPHA, WS_EX_LAYERED}},
        },
        core::BOOL,
    };

    struct Dpi(DPI_AWARENESS_CONTEXT);
    impl Drop for Dpi {
        fn drop(&mut self) {
            if !self.0.0.is_null() {
                unsafe { SetThreadDpiAwarenessContext(self.0); }
            }
        }
    }
    struct Search { host: HWND, host_pid: u32, renderers: Vec<DesktopRenderer> }
    fn class(hwnd: HWND) -> String {
        let mut buf = [0u16; 128];
        let len = unsafe { GetClassNameW(hwnd, &mut buf) }.max(0) as usize;
        String::from_utf16_lossy(&buf[..len])
    }
    fn pid(hwnd: HWND) -> u32 {
        let mut value = 0;
        unsafe { GetWindowThreadProcessId(hwnd, Some(&mut value)); }
        value
    }
    fn monitor_covered(hwnd: HWND, rect: RECT) -> bool {
        let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL) };
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        (unsafe { GetMonitorInfoW(monitor, &mut info).as_bool() })
            && covers_display(rect, info.rcMonitor)
    }

    unsafe extern "system" fn child(hwnd: HWND, arg: LPARAM) -> BOOL {
        let search = unsafe { &mut *(arg.0 as *mut Search) };
        let owner = pid(hwnd);
        let mut rect = RECT::default();
        if owner == 0 || owner == search.host_pid || owner == std::process::id()
            || excluded_desktop_class(&class(hwnd))
            || !unsafe { IsWindowVisible(hwnd).as_bool() }
            || unsafe { GetWindowRect(hwnd, &mut rect) }.is_err()
            || !monitor_covered(hwnd, rect)
        {
            return true.into();
        }

        let mut cloaked = 0u32;
        if unsafe { DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, (&raw mut cloaked).cast(), size_of::<u32>() as u32) }.is_ok()
            && cloaked != 0 { return true.into(); }

        if unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32 & WS_EX_LAYERED.0 != 0 {
            let mut alpha = 255u8;
            let mut flags = Default::default();
            if unsafe { GetLayeredWindowAttributes(hwnd, None, Some(&mut alpha), Some(&mut flags)) }.is_ok()
                && flags.contains(LWA_ALPHA) && alpha == 0 { return true.into(); }
        }

        // Exclude desktop icons and our own descendants even when a child
        // (e.g. a webview) has a different process/class. Prefer the outer
        // full-display renderer to its nested rendering surfaces.
        let mut cursor = hwnd;
        for _ in 0..24 {
            let Ok(parent) = (unsafe { GetParent(cursor) }) else { return true.into(); };
            if parent == search.host {
                search.renderers.push(DesktopRenderer { hwnd: hwnd.0 as isize, pid: owner, bounds: rect });
                return true.into();
            }
            if excluded_desktop_class(&class(parent)) || pid(parent) == std::process::id() {
                return true.into();
            }
            if pid(parent) != search.host_pid {
                let mut parent_rect = RECT::default();
                if unsafe { GetWindowRect(parent, &mut parent_rect) }.is_ok() && monitor_covered(parent, parent_rect) {
                    return true.into();
                }
            }
            cursor = parent;
        }
        true.into()
    }

    unsafe extern "system" fn desktop(hwnd: HWND, arg: LPARAM) -> BOOL {
        let search = unsafe { &mut *(arg.0 as *mut Search) };
        if desktop_host(&class(hwnd)) && pid(hwnd) == search.host_pid {
            search.host = hwnd;
            unsafe { let _ = EnumChildWindows(Some(hwnd), Some(child), arg); }
        }
        true.into()
    }

    let _dpi = Dpi(unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) });
    let shell_pid = pid(unsafe { GetShellWindow() });
    if shell_pid == 0 { return Vec::new(); }
    let mut search = Search { host: HWND::default(), host_pid: shell_pid, renderers: Vec::new() };
    unsafe { let _ = EnumWindows(Some(desktop), LPARAM(&raw mut search as isize)); }
    // Preserve enumeration (Z) order for the Settings window's target.
    let mut seen = HashSet::new();
    search.renderers.retain(|r| seen.insert((r.hwnd, r.pid)));
    search.renderers
}

/// The desktop's own static layer is an explicit choice. It must not be
/// silently displaced by a running wallpaper app.
pub fn uses_shell_wallpaper(desktop_enabled: bool, wallpaper_enabled: bool) -> bool {
    desktop_enabled && wallpaper_enabled
}

/// The external application is visible only when the static layer is off.
pub fn external_visible(desktop_enabled: bool, wallpaper_enabled: bool) -> Option<ExternalWallpaper> {
    if uses_shell_wallpaper(desktop_enabled, wallpaper_enabled) {
        None
    } else {
        external_showing()
    }
}

/// Choose the same colour and image source for the shell and Settings.
pub fn selected_files(shell_wallpaper: bool) -> Vec<PathBuf> {
    if shell_wallpaper {
        current().into_iter().collect()
    } else {
        visible()
    }
}

/// A running program or its remembered configuration is not enough: only
/// an actual visible desktop renderer can keep external wallpaper mode alive.
pub fn external_showing() -> Option<ExternalWallpaper> {
    let mut renderers: Vec<_> = desktop_renderers().into_iter().map(|r| (r.hwnd, r.pid)).collect();
    renderers.sort_unstable();
    if renderers.is_empty() { return None; }
    // An optional Engine preview is permitted only when its own renderer is
    // among the detected windows. Do not scan every process in the system.
    let engine_folder = renderers.iter().find_map(|(_, pid)| {
        let path = process_path(*pid).filter(|path| is_engine(path))?;
        path.parent().map(Path::to_path_buf)
    });
    Some(ExternalWallpaper { renderers, engine_folder })
}

/// Whether a wallpaper is chosen in Wallpaper Engine's config. One without
/// the list (another version's) counts as chosen.
fn engine_shows(config: &serde_json::Value) -> bool {
    engine_selected(config).is_none_or(|selected| {
        selected.values().any(|monitor| {
            monitor
                .get("file")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|file| !file.is_empty())
        })
    })
}

/// The wallpapers chosen in Wallpaper Engine's config, one per monitor.
fn engine_selected(
    config: &serde_json::Value,
) -> Option<&serde_json::Map<String, serde_json::Value>> {
    // The file is per user: `<user>/general/wallpaperconfig/…`.
    let users = config.as_object()?;
    let me = std::env::var("USERNAME").unwrap_or_default();
    let general = users
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(&me))
        .or_else(|| users.iter().next())
        .and_then(|(_, user)| user.get("general"))?;
    general
        .get("wallpaperconfig")?
        .get("selectedwallpapers")?
        .as_object()
}

/// The current wallpaper in Wallpaper Engine's config, as a file that can be
/// decoded here.
fn engine_current(config: &serde_json::Value) -> Option<PathBuf> {
    let selected = engine_selected(config)?;
    // One wallpaper per monitor; the shell has a single colour scheme, so
    // the main monitor decides it, or the first one with a wallpaper.
    let file = PathBuf::from(
        selected
            .get("Monitor0")
            .and_then(|monitor| monitor.get("file"))
            .or_else(|| selected.values().find_map(|monitor| monitor.get("file")))?
            .as_str()?,
    );
    if (media(&file).is_some() || file.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("gif"))) && file.is_file() {
        return Some(file);
    }
    // A scene (`.pkg`) or a video has no image to decode: its project's
    // preview is what the folder shows in Wallpaper Engine's browser.
    let folder = file.parent()?;
    ["preview.jpg", "preview.png", "preview.gif", "preview.webp"]
        .into_iter()
        .map(|name| folder.join(name))
        .find(|path| path.is_file())
}

/// The path of Wallpaper Engine's running program, if it runs. Looked for
/// every few seconds: only the programs started since the last look are
/// asked their name, as asking all of them kept the processor busy.
fn engine_program() -> Option<PathBuf> {
    /// The programs that are not it, and the one that is.
    type Known = (HashSet<u32>, Option<(u32, PathBuf)>);
    static KNOWN: Mutex<Option<Known>> = Mutex::new(None);
    let running = processes()?;
    let mut known = KNOWN.lock().ok()?;
    let (others, engine) = known.get_or_insert_default();
    if engine.as_ref().is_some_and(|(id, _)| !running.contains(id)) {
        *engine = None;
    }
    others.retain(|id| running.contains(id));
    if engine.is_none() {
        for id in running {
            if others.contains(&id) {
                continue;
            }
            match process_path(id).filter(|path| is_engine(path)) {
                Some(path) => {
                    *engine = Some((id, path));
                    break;
                }
                None => {
                    others.insert(id);
                }
            }
        }
    }
    engine.as_ref().map(|(_, path)| path.clone())
}

fn is_engine(program: &Path) -> bool {
    program.file_name().is_some_and(|name| {
        ["wallpaper64.exe", "wallpaper32.exe"]
            .iter()
            .any(|engine| name.eq_ignore_ascii_case(engine))
    })
}

/// The number of every running program.
fn processes() -> Option<HashSet<u32>> {
    use windows::Win32::System::ProcessStatus::K32EnumProcesses;
    let mut ids = vec![0_u32; 1024];
    loop {
        let size = size_of_val(ids.as_slice()) as u32;
        let mut filled = 0;
        // SAFETY: The buffer's size in bytes goes with it.
        unsafe { K32EnumProcesses(ids.as_mut_ptr(), size, &mut filled) }
            .ok()
            .ok()?;
        if filled < size {
            ids.truncate(filled as usize / size_of::<u32>());
            return Some(ids.into_iter().collect());
        }
        // There may be more than fit.
        ids.resize(ids.len() * 2, 0);
    }
}

/// The full path of a running program.
fn process_path(id: u32) -> Option<PathBuf> {
    use windows::{
        Win32::{
            Foundation::CloseHandle,
            System::Threading::{
                OpenProcess, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION,
                QueryFullProcessImageNameW,
            },
        },
        core::PWSTR,
    };
    let mut buffer = [0u16; 1024];
    let mut len = buffer.len() as u32;
    // SAFETY: The process handle is closed before returning; the buffer's
    // size goes with it.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, id).ok()?;
        let asked = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_FORMAT(0),
            PWSTR(buffer.as_mut_ptr()),
            &mut len,
        );
        let _ = CloseHandle(process);
        asked.ok()?;
    }
    Some(PathBuf::from(String::from_utf16_lossy(
        &buffer[..len as usize],
    )))
}

fn read_limited(path: &Path) -> Option<Vec<u8>> {
    let file = File::open(path).ok()?;
    if file.metadata().ok()?.len() > MAX_FILE {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(MAX_FILE + 1).read_to_end(&mut bytes).ok()?;
    // The file may grow after metadata() above; enforce the limit on the
    // bytes actually read as well.
    (bytes.len() as u64 <= MAX_FILE).then_some(bytes)
}

/// The visible external preview and Windows wallpaper.
#[must_use]
pub fn visible() -> Vec<PathBuf> {
    let preview = external_showing().and_then(|external| external.engine_folder).and_then(|_| engine());
    [preview, current()].into_iter().flatten().collect()
}

/// The image scaled to fit `side`×`side`; a video's is the one Explorer
/// shows for it. Requires COM on the thread.
#[must_use]
pub fn thumbnail(path: &Path, side: u32) -> Option<IconImage> {
    crate::imagery::decode(&read_limited(path)?, side, 200_000_000)
}

/// A small picture of the file for a list: the one Explorer keeps, if it can
/// give it (it does not read a whole 4K photo, nor download one that is only
/// in OneDrive), else the image itself. Requires COM on the thread.
#[must_use]
pub fn preview(path: &Path, side: u32) -> Option<IconImage> {
    crate::icons::file_thumbnail(path, side).or_else(|| thumbnail(path, side))
}

/// The image scaled to fit `side`×`side` (up to 8192), for showing it full
/// screen. Requires COM on the thread.
#[must_use]
pub fn full(path: &Path, side: u32) -> Option<IconImage> {
    crate::imagery::decode_large(&read_limited(path)?, side, 200_000_000)
}

/// The image's pixels as 0xRRGGBB, scaled to fit 128×128, for picking the
/// Material You source colour. Requires COM on the thread.
#[must_use]
pub fn pixels(path: &Path) -> Option<Vec<u32>> {
    thumbnail(path, 128).map(|image| pixels_of(&image))
}

/// The image's pixels as 0xRRGGBB, unscaling premultiplied alpha.
#[must_use]
pub fn pixels_of(image: &IconImage) -> Vec<u32> {
    image
        .bgra
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|px| px[3] > 0)
        .map(|px| {
            // Undo premultiplication for partly transparent images.
            let a = u32::from(px[3]);
            let un = |c: u8| (u32::from(c) * 255 / a).min(255);
            (un(px[2]) << 16) | (un(px[1]) << 8) | un(px[0])
        })
        .collect()
}

/// The screen's picture of `rect` (screen pixels) as it is, every pixel.
#[must_use]
pub fn snapshot(rect: windows::Win32::Foundation::RECT) -> Option<IconImage> {
    let side = (rect.right - rect.left).max(rect.bottom - rect.top);
    capture(rect, u32::try_from(side).ok()?)
}

/// The screen's picture of `rect` (screen pixels), scaled to `side`×`side`:
/// colours that match what is shown when a wallpaper program draws its own
/// wallpaper instead of setting Windows'.
#[must_use]
pub fn capture(rect: windows::Win32::Foundation::RECT, side: u32) -> Option<IconImage> {
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CAPTUREBLT, CreateCompatibleDC, CreateDIBSection,
        DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, HALFTONE, HGDIOBJ, ReleaseDC, SRCCOPY,
        SelectObject, SetStretchBltMode, StretchBlt,
    };
    let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
    if w <= 0 || h <= 0 || side == 0 {
        return None;
    }
    // Keep the screen's aspect: the glass draws the image over the whole
    // rect, so a square capture would be stretched and shifted there.
    let scale = side as f64 / w.max(h) as f64;
    let dw = ((w as f64) * scale).round().max(1.0) as i32;
    let dh = ((h as f64) * scale).round().max(1.0) as i32;
    // SAFETY: every GDI object made here is released before returning, and
    // the pixels are copied out of the DIB section while it is alive.
    unsafe {
        let screen = GetDC(None);
        let memory = CreateCompatibleDC(Some(screen));
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: dw,
                // Negative: rows top to bottom.
                biHeight: -dh,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let section = CreateDIBSection(
            Some(screen),
            &raw const info,
            DIB_RGB_COLORS,
            &raw mut bits,
            None,
            0,
        );
        let mut image = None;
        if let Ok(section) = section
            && !bits.is_null()
        {
            let old = SelectObject(memory, HGDIOBJ(section.0));
            SetStretchBltMode(memory, HALFTONE);
            if StretchBlt(
                memory,
                0,
                0,
                dw,
                dh,
                Some(screen),
                rect.left,
                rect.top,
                w,
                h,
                SRCCOPY | CAPTUREBLT,
            )
            .as_bool()
            {
                let len = (dw * dh * 4) as usize;
                let mut bgra = std::slice::from_raw_parts(bits.cast::<u8>(), len).to_vec();
                // GDI leaves alpha undefined; the screen is opaque.
                for px in bgra.as_chunks_mut::<4>().0 {
                    px[3] = 255;
                }
                image = Some(IconImage {
                    width: dw as u32,
                    height: dh as u32,
                    bgra,
                });
            }
            SelectObject(memory, old);
            let _ = DeleteObject(HGDIOBJ(section.0));
        }
        let _ = DeleteDC(memory);
        let _ = ReleaseDC(None, screen);
        image
    }
}

/// The average colour (0-1) the screen shows at these places; `None` when
/// all of them are off it.
#[must_use]
pub fn colour_at(places: &[(i32, i32)]) -> Option<[f32; 3]> {
    use windows::Win32::Graphics::Gdi::{CLR_INVALID, GetDC, GetPixel, ReleaseDC};
    let mut sum = [0.0f32; 3];
    let mut seen = 0.0f32;
    // SAFETY: The screen's own DC, only read and given back.
    unsafe {
        let screen = GetDC(None);
        for &(x, y) in places {
            let colour = GetPixel(screen, x, y).0;
            if colour == CLR_INVALID {
                continue;
            }
            for (n, total) in sum.iter_mut().enumerate() {
                *total += ((colour >> (8 * n)) & 0xff) as f32 / 255.0;
            }
            seen += 1.0;
        }
        let _ = ReleaseDC(None, screen);
    }
    (seen > 0.0).then(|| sum.map(|total| total / seen))
}

/// Sets `path` as the wallpaper of every monitor. Requires COM.
pub fn set(path: &Path) -> windows::core::Result<()> {
    // SAFETY: Documented shell object; the path outlives the call.
    unsafe {
        let desktop: IDesktopWallpaper = CoCreateInstance(&DesktopWallpaper, None, CLSCTX_ALL)?;
        desktop.SetWallpaper(PCWSTR::null(), &HSTRING::from(path.as_os_str()))
    }
}

/// Where the wallpapers the gallery lists come from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Folder {
    /// The folder chosen in the settings.
    Chosen(PathBuf),
    /// The folder chosen in the settings is not there (moved, a drive out).
    Missing(PathBuf),
    /// None chosen: `Wallpapers` in the user's pictures, or the pictures.
    Pictures(PathBuf),
    /// None chosen, and no pictures folder either.
    None,
}

impl Folder {
    /// The folder to read, if there is one.
    #[must_use]
    pub fn path(&self) -> Option<&Path> {
        match self {
            Self::Chosen(path) | Self::Pictures(path) => Some(path),
            Self::Missing(_) | Self::None => None,
        }
    }
}

/// The folder the gallery lists, as `configured` in the settings.
#[must_use]
pub fn folder(configured: &str) -> Folder {
    let configured = configured.trim();
    if !configured.is_empty() {
        let path = PathBuf::from(configured);
        return if path.is_dir() {
            Folder::Chosen(path)
        } else {
            Folder::Missing(path)
        };
    }
    let Some(pictures) = pictures() else {
        return Folder::None;
    };
    let wallpapers = pictures.join("Wallpapers");
    Folder::Pictures(if wallpapers.is_dir() {
        wallpapers
    } else {
        pictures
    })
}

/// The user's pictures folder, wherever Windows or OneDrive keeps it.
fn pictures() -> Option<PathBuf> {
    use windows::Win32::UI::Shell::{FOLDERID_Pictures, KF_FLAG_DEFAULT, SHGetKnownFolderPath};
    // SAFETY: A read-only query; the returned string is freed once read.
    let path = unsafe {
        let raw = SHGetKnownFolderPath(&FOLDERID_Pictures, KF_FLAG_DEFAULT, None).ok()?;
        let path = raw.to_string().ok();
        CoTaskMemFree(Some(raw.0.cast()));
        PathBuf::from(path?)
    };
    path.is_dir().then_some(path)
}

/// The wallpapers (pictures, GIFs and videos) directly inside `folder`,
/// sorted by name.
#[must_use]
pub fn list(folder: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| media(path).is_some())
        .collect();
    files.sort_by_cached_key(|path| {
        path.file_name()
            .map(|name| name.to_string_lossy().to_lowercase())
    });
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn running_programs_are_found_by_name() {
        let me = std::process::id();
        assert!(processes().is_some_and(|all| all.contains(&me)));
        let path = process_path(me);
        assert_eq!(path, std::env::current_exe().ok());
        assert!(path.is_some_and(|path| !is_engine(&path)));
        assert!(is_engine(Path::new(
            r"C:\Steam\wallpaper_engine\Wallpaper64.exe"
        )));
    }

    #[test]
    fn explicit_static_layer_takes_precedence_over_external_wallpaper() {
        assert!(uses_shell_wallpaper(true, true));
        assert!(!uses_shell_wallpaper(true, false));
        assert!(!uses_shell_wallpaper(false, true));
        assert!(!uses_shell_wallpaper(false, false));
        // The explicit static selection never queries a running provider.
        assert_eq!(external_visible(true, true), None);
    }

    #[test]
    fn external_wallpaper_detection_is_provider_independent() {
        use windows::Win32::Foundation::RECT;
        let display = RECT { left: -1920, top: 0, right: 0, bottom: 1080 };
        assert!(covers_display(display, display));
        assert!(covers_display(RECT { left: -3840, ..display }, display));
        assert!(!covers_display(RECT { right: -200, ..display }, display));
        assert!(!covers_display(RECT::default(), display));
        assert!(desktop_host("WorkerW"));
        assert!(desktop_host("Progman"));
        assert!(!desktop_host("Chrome_WidgetWin_1"));
        assert!(!excluded_desktop_class("ACompletelyNewWallpaperApp"));
        assert!(!excluded_desktop_class("FrameRustWallpaperWindow_1"));
        assert!(!excluded_desktop_class("LivelyWallpaper"));
        assert!(excluded_desktop_class("NorbannerShellSurface"));
        assert!(excluded_desktop_class("SHELLDLL_DefView"));
    }

    #[test]
    fn external_wallpaper_class_matches_frame_rust_renderers_only() {
        for name in ["FrameRustWallpaperWindow_1", "FrameRustWallpaperWindow_27"] {
            assert!(is_frame_rust_wallpaper_class(name));
        }
        for name in ["frame-rust", "FrameRustWallpaperWindow_", "FrameRustWallpaperWindow_x",
            "FrameRustSynthetic24h2_1", "Norbanner", "Progman", "WorkerW", "FrameRustWallpaperWindow_1_settings"] {
            assert!(!is_frame_rust_wallpaper_class(name));
        }
    }

    #[test]
    fn files_are_told_apart_by_what_shows_them() {
        assert_eq!(media(Path::new("C:/w/a.JPG")), Some(Media::Image));
        assert_eq!(media(Path::new("C:/w/a.gif")), None);
        assert_eq!(media(Path::new("C:/w/a.Mp4")), None);
        assert_eq!(media(Path::new("C:/w/a.txt")), None);
        assert_eq!(media(Path::new("C:/w/noext")), None);
    }

    #[test]
    fn the_folder_says_whether_it_was_chosen_and_lists_every_kind() -> std::io::Result<()> {
        let dir = std::env::temp_dir().join(format!("norbanner-walls-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        for name in ["b.png", "A.mp4", "c.gif", "notes.txt"] {
            std::fs::write(dir.join(name), b"x")?;
        }
        let chosen = folder(&format!("  {} ", dir.display()));
        let names: Vec<_> = list(&dir)
            .iter()
            .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            .collect();
        std::fs::remove_dir_all(&dir)?;
        assert_eq!(chosen, Folder::Chosen(dir.clone()));
        assert_eq!(names, ["b.png"]);
        let gone = folder(&dir.to_string_lossy());
        assert_eq!(gone, Folder::Missing(dir));
        assert_eq!(gone.path(), None);
        Ok(())
    }

    #[test]
    fn an_engine_without_a_wallpaper_owns_nothing() {
        let config = |selected: serde_json::Value| {
            serde_json::json!({ "someone": { "general": { "wallpaperconfig": {
                "selectedwallpapers": selected } } } })
        };
        assert!(!engine_shows(&config(serde_json::json!({}))));
        assert!(!engine_shows(&config(
            serde_json::json!({ "Monitor0": { "file": "" } })
        )));
        assert!(engine_shows(&config(
            serde_json::json!({ "Monitor1": { "file": "C:/w/scene.pkg" } })
        )));
        // Another version's settings: unknown, so it keeps its priority.
        assert!(engine_shows(&serde_json::json!({ "someone": {} })));
    }

    #[test]
    fn the_engine_wallpaper_prefers_a_decodable_file() -> std::io::Result<()> {
        let dir = std::env::temp_dir().join(format!("norbanner-we-{}", std::process::id()));
        std::fs::create_dir_all(&dir)?;
        let result = (|| -> std::io::Result<()> {
            let config = |file: &Path| {
                serde_json::json!({
                    "someone": {
                        "general": {
                            "wallpaperconfig": {
                                "selectedwallpapers": { "Monitor0": { "file": file.to_string_lossy() } }
                            }
                        }
                    }
                })
            };
            // An image wallpaper is used as it is.
            let image = dir.join("wallpaper.png");
            std::fs::write(&image, b"png")?;
            assert_eq!(engine_current(&config(&image)), Some(image.clone()));
            // A scene has no image: its project's preview is used.
            let scene = dir.join("scene.pkg");
            let preview = dir.join("preview.jpg");
            std::fs::write(&scene, b"pkg")?;
            std::fs::write(&preview, b"jpg")?;
            assert_eq!(engine_current(&config(&scene)), Some(preview.clone()));
            // Nothing to decode: nothing.
            std::fs::remove_file(&preview)?;
            assert_eq!(engine_current(&config(&scene)), None);
            Ok(())
        })();
        let _ = std::fs::remove_dir_all(&dir);
        result
    }
}
