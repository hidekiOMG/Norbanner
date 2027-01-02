//! Sample only a wallpaper renderer nested in the Windows desktop. Never
//! capture the monitor, foreground apps, desktop icons, or Mewon's itself.
use std::sync::atomic::{AtomicBool, Ordering};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, RECT},
        Graphics::Gdi::{BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleBitmap,
            CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject,
            GetDC, GetMonitorInfoW, HALFTONE, HGDIOBJ, MONITORINFO, MONITOR_DEFAULTTONEAREST,
            BLACKNESS, PatBlt,
            MonitorFromWindow, ReleaseDC, SRCCOPY, SelectObject, SetStretchBltMode, StretchBlt},
        Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow},
        UI::{HiDpi::{DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
            SetThreadDpiAwarenessContext}, WindowsAndMessaging::{EnumChildWindows, EnumWindows,
            GetClassNameW, GetParent, GetWindowRect, GetWindowTextW, IsWindowVisible, IsIconic,
            GetWindowThreadProcessId, PW_RENDERFULLCONTENT}},
    },
    core::BOOL,
};

static CAPTURING: AtomicBool = AtomicBool::new(false);
struct CaptureGuard;
impl Drop for CaptureGuard {
    fn drop(&mut self) { CAPTURING.store(false, Ordering::Release); }
}
struct DpiGuard(DPI_AWARENESS_CONTEXT);
impl DpiGuard {
    fn new() -> Self {
        // SAFETY: Changes only this worker's context, restored on drop.
        Self(unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) })
    }
}
impl Drop for DpiGuard {
    fn drop(&mut self) {
        if !self.0.0.is_null() { unsafe { SetThreadDpiAwarenessContext(self.0); } }
    }
}
fn class(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    let count = unsafe { GetClassNameW(hwnd, &mut buf) }.max(0) as usize;
    String::from_utf16_lossy(&buf[..count])
}

#[derive(Clone, Copy)]
struct Target { hwnd: HWND, window: RECT, monitor: RECT, priority: u8 }
struct Search { monitor: RECT, host: HWND, host_pid: u32, found: Option<Target> }

fn wallpaper_class(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    !lower.contains("norbanner") && !lower.contains("mewon") && !lower.contains("menio")
        && (norbanner_shell::wallpaper::is_frame_rust_wallpaper_class(name)
            || lower.contains("wallpaper") || lower.contains("lively"))
}
fn covers(window: RECT, monitor: RECT) -> bool {
    // Require the whole display, not a preview, icon, or small wallpaper tool.
    window.left <= monitor.left && window.top <= monitor.top
        && window.right >= monitor.right && window.bottom >= monitor.bottom
}
unsafe extern "system" fn child(hwnd: HWND, arg: LPARAM) -> BOOL {
    // SAFETY: EnumChildWindows is synchronous; the search stays on this stack.
    let search = unsafe { &mut *(arg.0 as *mut Search) };
    let name = class(hwnd);
    let lower = name.to_ascii_lowercase();
    if lower.contains("norbanner") || lower.contains("mewon") || lower.contains("menio") {
        return true.into();
    }
    if !wallpaper_class(&name) {
        let mut title = [0u16; 256];
        let len = unsafe { GetWindowTextW(hwnd, &mut title) }.max(0) as usize;
        if !wallpaper_class(&String::from_utf16_lossy(&title[..len])) { return true.into(); }
    }
    let mut pid = 0;
    let mut rect = RECT::default();
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 || pid == search.host_pid || pid == std::process::id()
            || !IsWindowVisible(hwnd).as_bool() || GetWindowRect(hwnd, &mut rect).is_err()
            || !covers(rect, search.monitor) { return true.into(); }
        // Generic wallpaper renderers must be direct children of the desktop
        // host. FrameRust's explicit renderer class also supports nesting.
        let frame_rust = norbanner_shell::wallpaper::is_frame_rust_wallpaper_class(&name);
        if !frame_rust && GetParent(hwnd).ok() != Some(search.host) { return true.into(); }
        let priority = if frame_rust { 2 } else { 1 };
        if search.found.is_none_or(|previous| priority > previous.priority) {
            search.found = Some(Target { hwnd, window: rect, monitor: search.monitor, priority });
        }
    }
    true.into()
}
unsafe extern "system" fn desktop(hwnd: HWND, arg: LPARAM) -> BOOL {
    if matches!(class(hwnd).as_str(), "Progman" | "WorkerW") {
        let search = unsafe { &mut *(arg.0 as *mut Search) };
        search.host = hwnd;
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut search.host_pid));
            let _ = EnumChildWindows(Some(hwnd), Some(child), arg);
        }
    }
    true.into()
}
fn target(owner: HWND) -> Option<Target> {
    let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe {
        if !GetMonitorInfoW(MonitorFromWindow(owner, MONITOR_DEFAULTTONEAREST), &mut info).as_bool() {
            return None;
        }
        let mut search = Search { monitor: info.rcMonitor, host: HWND::default(), host_pid: 0, found: None };
        let _ = EnumWindows(Some(desktop), LPARAM(&raw mut search as isize));
        search.found
    }
}
pub fn exists(owner: isize) -> bool {
    let _dpi = DpiGuard::new();
    target(HWND(owner as *mut _)).is_some()
}

/// At most 800 pixels on the longest axis, only while Settings requests it.
pub fn picture(owner: isize) -> Option<Vec<u8>> {
    if CAPTURING.swap(true, Ordering::AcqRel) { return None; }
    let _guard = CaptureGuard;
    let _dpi = DpiGuard::new();
    let owner = HWND(owner as *mut _);
    if unsafe { IsIconic(owner).as_bool() || !IsWindowVisible(owner).as_bool() } { return None; }
    let target = target(owner)?;
    // Capture specifically the wallpaper window, not the screen. PrintWindow
    // is isolated on a blocking thread, never on the shell or webview thread.
    // A GPU-backed wallpaper can decline PrintWindow or return a blank bitmap.
    // Prefer compositor capture for FrameRust; GDI remains the compatibility
    // path for other renderers. Both are scoped to the same verified HWND.
    if target.priority == 2 {
        graphics_capture(target).or_else(|| capture(target))
    } else {
        capture(target).or_else(|| graphics_capture(target))
    }
}
fn capture(target: Target) -> Option<Vec<u8>> {
    let (w, h) = (target.window.right - target.window.left, target.window.bottom - target.window.top);
    let (mw, mh) = (target.monitor.right - target.monitor.left, target.monitor.bottom - target.monitor.top);
    if w <= 0 || h <= 0 || mw <= 0 || mh <= 0 || w > 8192 || h > 8192
        || i64::from(w) * i64::from(h) > 16_777_216 { return None; }
    let scale = (800.0 / mw.max(mh) as f32).min(1.0);
    let (tw, th) = ((mw as f32 * scale).round().max(1.0) as i32,
        (mh as f32 * scale).round().max(1.0) as i32);
    unsafe {
        let screen = GetDC(None);
        if screen.is_invalid() { return None; }
        let full_dc = CreateCompatibleDC(Some(screen));
        let full = CreateCompatibleBitmap(screen, w, h);
        let small_dc = CreateCompatibleDC(Some(screen));
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: tw, biHeight: -th, biPlanes: 1, biBitCount: 32,
                biCompression: BI_RGB.0, ..Default::default() },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let small = CreateDIBSection(Some(screen), &raw const info, DIB_RGB_COLORS,
            &raw mut bits, None, 0).ok();
        let mut result = None;
        if let Some(small) = small
            && !full.is_invalid() && !full_dc.is_invalid() && !small_dc.is_invalid() && !bits.is_null()
        {
            let old_full = SelectObject(full_dc, HGDIOBJ(full.0));
            let old_small = SelectObject(small_dc, HGDIOBJ(small.0));
            let _ = PatBlt(full_dc, 0, 0, w, h, BLACKNESS);
            if PrintWindow(target.hwnd, full_dc, PRINT_WINDOW_FLAGS(PW_RENDERFULLCONTENT)).as_bool() {
                SetStretchBltMode(small_dc, HALFTONE);
                if StretchBlt(small_dc, 0, 0, tw, th, Some(full_dc),
                    target.monitor.left - target.window.left, target.monitor.top - target.window.top,
                    mw, mh, SRCCOPY).as_bool()
                {
                    let pixels = std::slice::from_raw_parts(bits.cast::<u8>(), (tw * th * 4) as usize);
                    if pixels.as_chunks::<4>().0.iter().any(|p| p[0] | p[1] | p[2] != 0) {
                        let mut bytes = Vec::with_capacity(pixels.len() + 8);
                        bytes.extend((tw as u32).to_le_bytes());
                        bytes.extend((th as u32).to_le_bytes());
                        for [b, g, r, _] in pixels.as_chunks::<4>().0 { bytes.extend([*r, *g, *b, 255]); }
                        result = Some(bytes);
                    }
                }
            }
            SelectObject(full_dc, old_full);
            SelectObject(small_dc, old_small);
        }
        if let Some(small) = small { let _ = DeleteObject(HGDIOBJ(small.0)); }
        if !full.is_invalid() { let _ = DeleteObject(HGDIOBJ(full.0)); }
        let _ = DeleteDC(small_dc);
        let _ = DeleteDC(full_dc);
        ReleaseDC(None, screen);
        result
    }
}

/// One-shot compositor capture, never a monitor capture. The session and D3D
/// resources are closed/released before returning a small RGBA sample.
fn graphics_capture(target: Target) -> Option<Vec<u8>> {
    use std::time::{Duration, Instant};
    use windows::{
        Graphics::{Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession},
            DirectX::{DirectXPixelFormat, Direct3D11::IDirect3DDevice}},
        Win32::{
            Foundation::HMODULE,
            Graphics::{Direct3D::D3D_DRIVER_TYPE_HARDWARE, Direct3D11::{
                D3D11CreateDevice, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION,
                ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D, D3D11_TEXTURE2D_DESC,
                D3D11_CPU_ACCESS_READ, D3D11_USAGE_STAGING, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ,
            }, Dxgi::IDXGIDevice},
            System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED,
                Graphics::Capture::IGraphicsCaptureItemInterop,
                Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess}},
        },
        core::{Interface, factory},
    };
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) { unsafe { RoUninitialize(); } }
    }
    struct Pool(Direct3D11CaptureFramePool);
    impl Drop for Pool {
        fn drop(&mut self) { let _ = self.0.Close(); }
    }
    struct Session(GraphicsCaptureSession);
    impl Drop for Session {
        fn drop(&mut self) { let _ = self.0.Close(); }
    }
    let w = target.window.right - target.window.left;
    let h = target.window.bottom - target.window.top;
    if w <= 0 || h <= 0 || w > 8192 || h > 8192 || i64::from(w) * i64::from(h) > 16_777_216 {
        return None;
    }
    unsafe {
        RoInitialize(RO_INIT_MULTITHREADED).ok()?;
        let _apartment = Apartment;
        if !GraphicsCaptureSession::IsSupported().ok()? { return None; }
        let interop = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>().ok()?;
        let item: GraphicsCaptureItem = interop.CreateForWindow(target.hwnd).ok()?;
        let size = item.Size().ok()?;
        // Reject any unexpected surface (e.g. a host rather than the wallpaper).
        if size.Width != w || size.Height != h { return None; }
        let mut device: Option<ID3D11Device> = None;
        let mut context: Option<ID3D11DeviceContext> = None;
        D3D11CreateDevice(None, D3D_DRIVER_TYPE_HARDWARE, HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT, None, D3D11_SDK_VERSION,
            Some(&mut device), None, Some(&mut context)).ok()?;
        let device = device?;
        let context = context?;
        let dxgi = device.cast::<IDXGIDevice>().ok()?;
        let capture_device = CreateDirect3D11DeviceFromDXGIDevice(&dxgi).ok()?.cast::<IDirect3DDevice>().ok()?;
        let pool = Pool(Direct3D11CaptureFramePool::CreateFreeThreaded(
            &capture_device, DirectXPixelFormat::B8G8R8A8UIntNormalized, 1, size).ok()?);
        let session = Session(pool.0.CreateCaptureSession(&item).ok()?);
        let _ = session.0.SetIsCursorCaptureEnabled(false);
        session.0.StartCapture().ok()?;
        let deadline = Instant::now() + Duration::from_millis(450);
        loop {
            if let Ok(frame) = pool.0.TryGetNextFrame() {
                let bytes = (|| {
                    let content = frame.ContentSize().ok()?;
                    if content.Width != w || content.Height != h { return None; }
                    let access = frame.Surface().ok()?.cast::<IDirect3DDxgiInterfaceAccess>().ok()?;
                    let source = access.GetInterface::<ID3D11Texture2D>().ok()?;
                    let mut desc = D3D11_TEXTURE2D_DESC::default();
                    source.GetDesc(&mut desc);
                    if desc.Width != w as u32 || desc.Height != h as u32 { return None; }
                    desc.Usage = D3D11_USAGE_STAGING;
                    desc.BindFlags = 0;
                    desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
                    desc.MiscFlags = 0;
                    let mut staging = None;
                    device.CreateTexture2D(&desc, None, Some(&mut staging)).ok()?;
                    let staging = staging?;
                    context.CopyResource(&staging, &source);
                    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
                    context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)).ok()?;
                    let result = (|| {
                        let pitch = mapped.RowPitch as usize;
                        if mapped.pData.is_null() || pitch < w as usize * 4 { return None; }
                        let (mw, mh) = (target.monitor.right - target.monitor.left,
                            target.monitor.bottom - target.monitor.top);
                        let (x0, y0) = (target.monitor.left - target.window.left,
                            target.monitor.top - target.window.top);
                        let scale = (800.0 / mw.max(mh) as f32).min(1.0);
                        let (tw, th) = ((mw as f32 * scale).round().max(1.0) as usize,
                            (mh as f32 * scale).round().max(1.0) as usize);
                        let pixels = std::slice::from_raw_parts(mapped.pData.cast::<u8>(), pitch.checked_mul(h as usize)?);
                        let mut bytes = Vec::with_capacity(tw * th * 4 + 8);
                        bytes.extend((tw as u32).to_le_bytes());
                        bytes.extend((th as u32).to_le_bytes());
                        let mut nonblack = false;
                        for y in 0..th {
                            let sy = y0 as usize + y * mh as usize / th;
                            for x in 0..tw {
                                let sx = x0 as usize + x * mw as usize / tw;
                                let index = sy * pitch + sx * 4;
                                let [b, g, r, _] = <[u8; 4]>::try_from(pixels.get(index..index+4)?).ok()?;
                                nonblack |= b | g | r != 0;
                                bytes.extend([r, g, b, 255]);
                            }
                        }
                        nonblack.then_some(bytes)
                    })();
                    context.Unmap(&staging, 0);
                    result
                })();
                let _ = frame.Close();
                if bytes.is_some() { return bytes; }
            }
            if Instant::now() >= deadline { return None; }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn external_wallpaper_targets_only_desktop_renderers() {
        for name in ["FrameRustWallpaperWindow_1", "LivelyWallpaper", "Wallpaper Engine"] {
            assert!(wallpaper_class(name));
        }
        for name in ["Norbanner Wallpaper", "Mewon's wallpaper", "Menio Wallpaper", "Chrome_WidgetWin_1", "SysListView32"] {
            assert!(!wallpaper_class(name));
        }
        let monitor = RECT { left: -1920, top: 0, right: 0, bottom: 1080 };
        assert!(covers(monitor, monitor));
        assert!(!covers(RECT { right: -200, ..monitor }, monitor));
    }
}
