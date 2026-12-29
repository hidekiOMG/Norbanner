//! Small pictures of windows for the windows panel, taken when it opens.
//!
//! `PrintWindow` with full-content rendering asks each window to draw
//! itself (GPU-drawn apps included) into a bitmap, which is scaled down to
//! a thumbnail. It runs on a worker thread: a window that does not answer
//! delays only its own picture, never the shell.

use norbanner_shell::icons::IconImage;
use windows::Win32::{
    Foundation::{HWND, RECT},
    Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleBitmap, CreateCompatibleDC,
        CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, HALFTONE, HGDIOBJ,
        ReleaseDC, SRCCOPY, SelectObject, SetStretchBltMode, StretchBlt,
    },
    Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow},
    UI::WindowsAndMessaging::{GetWindowRect, IsIconic, PW_RENDERFULLCONTENT},
};

/// Thumbnails are at most this wide and tall, in pixels.
const MAX_W: i32 = 360;
const MAX_H: i32 = 220;

/// A picture of `hwnd`, or `None` if it is minimized or cannot draw itself.
pub fn capture(hwnd: isize) -> Option<IconImage> {
    let window = HWND(hwnd as *mut _);
    // SAFETY: Plain GDI on objects created and released here; `bits` points
    // into the DIB section, which lives until it is deleted below.
    unsafe {
        if IsIconic(window).as_bool() {
            return None;
        }
        let mut rect = RECT::default();
        GetWindowRect(window, &raw mut rect).ok()?;
        let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
        // Bound the temporary full-sized GDI surface (including 8K monitors).
        if w < 8 || h < 8 || w > 16_384 || h > 16_384 || i64::from(w) * i64::from(h) > 36_000_000 {
            return None;
        }
        let scale = (MAX_W as f32 / w as f32)
            .min(MAX_H as f32 / h as f32)
            .min(1.0);
        let (tw, th) = (
            ((w as f32 * scale) as i32).max(1),
            ((h as f32 * scale) as i32).max(1),
        );

        let screen = GetDC(None);
        if screen.is_invalid() { return None; }
        let full_dc = CreateCompatibleDC(Some(screen));
        let full = CreateCompatibleBitmap(screen, w, h);
        let small_dc = CreateCompatibleDC(Some(screen));
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: tw,
                // Negative: rows top to bottom.
                biHeight: -th,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits = std::ptr::null_mut();
        let small = CreateDIBSection(
            Some(screen),
            &raw const info,
            DIB_RGB_COLORS,
            &raw mut bits,
            None,
            0,
        ).ok();

        let mut image = None;
        if let Some(small) = small
            && !full.is_invalid()
            && !full_dc.is_invalid() && !small_dc.is_invalid()
            && !bits.is_null()
        {
            let old_full = SelectObject(full_dc, HGDIOBJ(full.0));
            let old_small = SelectObject(small_dc, HGDIOBJ(small.0));
            if PrintWindow(window, full_dc, PRINT_WINDOW_FLAGS(PW_RENDERFULLCONTENT)).as_bool() {
                SetStretchBltMode(small_dc, HALFTONE);
                if StretchBlt(small_dc, 0, 0, tw, th, Some(full_dc), 0, 0, w, h, SRCCOPY).as_bool()
                {
                    let len = (tw * th * 4) as usize;
                    let mut bgra = std::slice::from_raw_parts(bits.cast::<u8>(), len).to_vec();
                    // GDI leaves alpha undefined; a window is opaque.
                    for px in bgra.as_chunks_mut::<4>().0 {
                        px[3] = 255;
                    }
                    // A window that drew nothing comes back all black.
                    if bgra
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .any(|px| px[0] | px[1] | px[2] != 0)
                    {
                        image = Some(IconImage {
                            width: tw as u32,
                            height: th as u32,
                            bgra,
                        });
                    }
                }
            }
            SelectObject(full_dc, old_full);
            SelectObject(small_dc, old_small);
        }
        // Even if the other allocation failed, release the DIB we did get.
        if let Some(small) = small { let _ = DeleteObject(HGDIOBJ(small.0)); }
        if !full.is_invalid() {
            let _ = DeleteObject(HGDIOBJ(full.0));
        }
        let _ = DeleteDC(small_dc);
        let _ = DeleteDC(full_dc);
        ReleaseDC(None, screen);
        image
    }
}


// ---- Live window peek ---------------------------------------------------
//
// Keep the real source's focus, position and minimized state untouched.
// The compositor owns the live thumbnail; unlike the small row pictures it
// needs no recurring PrintWindow calls or bitmap allocations.

use std::time::{Duration, Instant};
use windows::{
    Win32::{
        Foundation::{LPARAM, LRESULT, SIZE, WPARAM},
        Graphics::Dwm::{
            DWM_THUMBNAIL_PROPERTIES, DWM_TNP_OPACITY, DWM_TNP_RECTDESTINATION,
            DWM_TNP_RECTSOURCE, DWM_TNP_SOURCECLIENTAREAONLY, DWM_TNP_VISIBLE, DwmQueryThumbnailSourceSize,
            DwmRegisterThumbnail, DwmUnregisterThumbnail, DwmUpdateThumbnailProperties,
        },
        System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, DestroyWindow, IsWindow, IsWindowVisible,
            GetWindow, GetWindowLongPtrW, GetWindowPlacement, GWL_EXSTYLE, GW_HWNDPREV, HWND_TOPMOST,
            MA_NOACTIVATE, RegisterClassW, SetWindowPos, SWP_NOACTIVATE, SWP_NOMOVE,
            SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_SHOWWINDOW,
            WM_MOUSEACTIVATE, WM_NCHITTEST, WNDCLASSW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
            WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP, WINDOWPLACEMENT, WPF_RESTORETOMAXIMIZED,
        },
    },
    core::{BOOL, w},
};

const PEEK_DELAY: Duration = Duration::from_millis(300);
// While a peek exists, verify its lifetime even with a stationary pointer.
const PEEK_CHECK: Duration = Duration::from_millis(120);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PeekKey {
    source: isize,
    shell: isize,
}

#[derive(Clone, Copy)]
pub struct PeekRequest {
    pub source: isize,
    pub shell: HWND,
    /// Available area in virtual-screen physical pixels.
    pub work: RECT,
    /// Full monitor bounds, independent of Mewon’s visual inset.
    pub screen: RECT,
}

impl PeekRequest {
    fn key(self) -> PeekKey {
        PeekKey { source: self.source, shell: self.shell.0 as isize }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PeekDecision {
    Hide,
    Wait(Duration),
    Show,
    Keep,
}

#[derive(Default)]
struct PeekDwell {
    target: Option<PeekKey>,
    entered: Option<Instant>,
    fired: bool,
}

impl PeekDwell {
    fn update(&mut self, target: Option<PeekKey>, now: Instant) -> PeekDecision {
        if target != self.target {
            *self = Self { target, entered: target.map(|_| now), fired: false };
        }
        let Some(entered) = self.entered else { return PeekDecision::Hide };
        if self.fired {
            return PeekDecision::Keep;
        }
        let left = PEEK_DELAY.saturating_sub(now.saturating_duration_since(entered));
        if !left.is_zero() {
            return PeekDecision::Wait(left);
        }
        self.fired = true;
        PeekDecision::Show
    }
}

/// One preview per shell, with a new dwell for a different thumbnail.
#[derive(Default)]
pub struct Peek {
    dwell: PeekDwell,
    live: Option<LivePeek>,
}

impl Peek {
    pub fn update(&mut self, request: Option<PeekRequest>, now: Instant) -> Option<Duration> {
        let key = request.map(PeekRequest::key);
        if key != self.dwell.target {
            self.live = None;
        }
        match self.dwell.update(key, now) {
            PeekDecision::Hide => self.live = None,
            PeekDecision::Wait(left) => return Some(left),
            PeekDecision::Show => self.live = request.and_then(LivePeek::show),
            PeekDecision::Keep => {
                if self.live.as_ref().is_some_and(|p| !p.valid(request) || !p.keep_above_foreground()) {
                    self.live = None;
                }
            }
        }
        // This timer runs only while the compositor preview is visible.
        self.live.as_ref().map(|_| PEEK_CHECK)
    }

    /// On click, focus change or another action do not peek again until the
    /// pointer leaves the row (or picks a different row).
    pub fn suppress(&mut self) {
        self.live = None;
        if self.dwell.target.is_some() {
            self.dwell.fired = true;
        }
    }

    pub fn remove_missing(&mut self, exists: impl Fn(isize) -> bool) {
        if self.dwell.target.is_some_and(|key| !exists(key.source)) {
            self.suppress();
        }
    }

    pub fn foreground_changed(&mut self, front: isize) {
        if self.live.as_ref().is_some_and(|p| p.foreground != front) {
            self.suppress();
        }
    }
}

// Some borderless full-screen windows don't use Windows' maximize flag.
// If the compositor reports a screen-sized source but the saved rectangle
// is substantially smaller, do not shrink that source to its restore size.
// Only use this fallback for minimized windows; normal visible windows keep
// their exact recorded geometry. The actual drawing still preserves aspect.
fn minimized_peek_bounds(saved: RECT, size: SIZE, work: RECT) -> RECT {
    let ww = i64::from(work.right) - i64::from(work.left);
    let wh = i64::from(work.bottom) - i64::from(work.top);
    let sw = i64::from(saved.right) - i64::from(saved.left);
    let sh = i64::from(saved.bottom) - i64::from(saved.top);
    let nw = i64::from(size.cx);
    let nh = i64::from(size.cy);
    if ww > 0 && wh > 0 && sw > 0 && sh > 0
        && nw * 100 >= ww * 96 && nh * 100 >= wh * 96
        && (sw + 32 < nw.min(ww) || sh + 32 < nh.min(wh)) {
        work
    } else {
        saved
    }
}

// Keep the aspect ratio even on another monitor or a screen with a
// different scale. Use the original normal position when available.
fn peek_rect(source: RECT, size: SIZE, work: RECT) -> Option<RECT> {
    let sw = source.right.checked_sub(source.left)?;
    let sh = source.bottom.checked_sub(source.top)?;
    let ww = work.right.checked_sub(work.left)?;
    let wh = work.bottom.checked_sub(work.top)?;
    if [sw, sh, ww, wh, size.cx, size.cy].into_iter().any(|v| v <= 0) {
        return None;
    }
    let scale = (sw as f64 / size.cx as f64)
        .min(sh as f64 / size.cy as f64)
        .min(ww as f64 / size.cx as f64)
        .min(wh as f64 / size.cy as f64);
    let w = ((size.cx as f64 * scale).round() as i32).clamp(1, ww);
    let h = ((size.cy as f64 * scale).round() as i32).clamp(1, wh);
    let x = source.left.saturating_add((sw - w) / 2).clamp(work.left, work.right - w);
    let y = source.top.saturating_add((sh - h) / 2).clamp(work.top, work.bottom - h);
    Some(RECT { left: x, top: y, right: x + w, bottom: y + h })
}

/// A maximized window occupies its actual visible desktop rectangle, not
/// the shell's inset layout. If DWM includes the invisible resize frame,
/// crop that part of the source rather than shrinking the entire window.
fn maximized_peek_geometry(whole: RECT, visible: RECT, size: SIZE, screen: RECT, work: RECT)
    -> Option<(RECT, RECT)>
{
    let (vw, vh) = (visible.right.checked_sub(visible.left)?, visible.bottom.checked_sub(visible.top)?);
    let (ww, wh) = (whole.right.checked_sub(whole.left)?, whole.bottom.checked_sub(whole.top)?);
    if [vw, vh, ww, wh, size.cx, size.cy].into_iter().any(|v| v <= 0) {
        return None;
    }
    let mut crop = RECT { left: 0, top: 0, right: size.cx, bottom: size.cy };
    if size.cx == ww && size.cy == wh && visible.left >= whole.left
        && visible.top >= whole.top && visible.right <= whole.right && visible.bottom <= whole.bottom {
        crop = RECT {
            left: visible.left - whole.left, top: visible.top - whole.top,
            right: visible.right - whole.left, bottom: visible.bottom - whole.top,
        };
    }
    // Allow a DWM fallback rect to extend slightly past the physical screen,
    // but don't enlarge a window from a different monitor.
    let clipped = RECT {
        left: visible.left.max(screen.left), top: visible.top.max(screen.top),
        right: visible.right.min(screen.right), bottom: visible.bottom.min(screen.bottom),
    };
    if clipped.right > clipped.left && clipped.bottom > clipped.top
        && vw - (clipped.right - clipped.left) <= 32 && vh - (clipped.bottom - clipped.top) <= 32 {
        // Match clipping at the edge of this monitor, including a fallback
        // to GetWindowRect if the compositor's extended bounds failed.
        let cw = crop.right - crop.left;
        let ch = crop.bottom - crop.top;
        crop = RECT {
            left: crop.left + ((clipped.left - visible.left) as f64 * cw as f64 / vw as f64).round() as i32,
            top: crop.top + ((clipped.top - visible.top) as f64 * ch as f64 / vh as f64).round() as i32,
            right: crop.right - ((visible.right - clipped.right) as f64 * cw as f64 / vw as f64).round() as i32,
            bottom: crop.bottom - ((visible.bottom - clipped.bottom) as f64 * ch as f64 / vh as f64).round() as i32,
        };
        if crop.right <= crop.left || crop.bottom <= crop.top { return None; }
        Some((clipped, crop))
    } else {
        let cropped_size = SIZE { cx: crop.right - crop.left, cy: crop.bottom - crop.top };
        Some((peek_rect(visible, cropped_size, work)?, crop))
    }
}

unsafe extern "system" fn peek_proc(
    hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_NCHITTEST => LRESULT(-1), // HTTRANSPARENT
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

struct LivePeek {
    host: HWND,
    source: HWND,
    thumbnail: Option<isize>,
    foreground: isize,
    shell: HWND,
    work: RECT,
    screen: RECT,
    rect: RECT,
}

fn same_bounds(a: RECT, b: RECT) -> bool {
    (a.left, a.top, a.right, a.bottom) == (b.left, b.top, b.right, b.bottom)
}

/// A transient preview shares the topmost band so a topmost application
/// cannot obscure it. It must still be below our own shell controls.
fn safe_peek_stack(shell_topmost: bool, host_topmost: bool, shell_above_host: bool) -> bool {
    shell_topmost && host_topmost && shell_above_host
}

fn is_topmost(hwnd: HWND) -> bool {
    // SAFETY: This only queries the window style.
    unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0 }
}

/// Check z-order without activating or changing another application's window.
fn is_above(above: HWND, below: HWND) -> bool {
    if above == below { return false; }
    let mut current = below;
    // Bounded traversal: windows may be created/destroyed between queries.
    for _ in 0..4096 {
        // SAFETY: Read-only sibling query. The returned HWND is not owned.
        let Ok(prev) = (unsafe { GetWindow(current, GW_HWNDPREV) }) else { return false; };
        if prev == above { return true; }
        if prev == current || prev.is_invalid() { return false; }
        current = prev;
    }
    false
}

/// Raise only our own non-activating shell surface. A topmost style flag
/// alone does not repair its actual position inside the topmost band.
fn raise_picker_surface(shell: HWND) -> bool {
    // SAFETY: The caller supplies our own shell HWND, never the other app.
    unsafe {
        SetWindowPos(shell, Some(HWND_TOPMOST), 0, 0, 0, 0,
            SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_NOMOVE | SWP_NOSIZE).is_ok()
    }
}

pub(crate) fn picker_needs_raise(shell: HWND, front: HWND, opening: bool) -> bool {
    opening || !is_topmost(shell)
        || (!front.is_invalid() && front != shell && is_above(front, shell))
}

/// The app grouping bubble is part of the shell surface itself; it needs
/// its own z-order repair even before any independent DWM peek exists.
/// Do not repeatedly raise an already correctly stacked surface.
pub(crate) fn ensure_picker_above(shell: HWND, front: HWND, opening: bool) -> bool {
    if !picker_needs_raise(shell, front, opening) { return true; }
    if !raise_picker_surface(shell) { return false; }
    is_topmost(shell) && (front.is_invalid() || front == shell || !is_above(front, shell))
}

/// Put our own overlay above the preview, and both above normal or topmost
/// apps. Never raise the source window or activate the shell/preview.
fn place_peek(host: HWND, shell: HWND, rect: RECT, show: bool) -> bool {
    // SAFETY: Only our own windows are repositioned on the UI thread.
    unsafe {
        let no_focus = SWP_NOACTIVATE | SWP_NOOWNERZORDER;
        if !raise_picker_surface(shell) { return false; }
        let flags = if show { no_focus | SWP_SHOWWINDOW } else { no_focus };
        let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
        // Inserting immediately after a topmost shell keeps the host in
        // its z-band without covering the bar or the window picker.
        SetWindowPos(host, Some(shell), rect.left, rect.top, w, h, flags).is_ok()
            && safe_peek_stack(is_topmost(shell), is_topmost(host), is_above(shell, host))
    }
}

/// Restore both relative relationships, even if the shell and host were
/// separated but the foreground app is still below the host.
fn repair_peek_stack(host: HWND, shell: HWND, front: HWND, rect: RECT) -> bool {
    let front_above = || !front.is_invalid() && front != shell && front != host
        && is_above(front, host);
    let safe = safe_peek_stack(is_topmost(shell), is_topmost(host), is_above(shell, host));
    if safe && !front_above() { return true; }
    place_peek(host, shell, rect, true) && !front_above()
}

impl LivePeek {
    fn valid(&self, request: Option<PeekRequest>) -> bool {
        let Some(request) = request else { return false };
        if norbanner_shell::tracker::foreground_window() != self.foreground {
            return false;
        }
        if request.shell != self.shell || request.source != self.source.0 as isize
            || !same_bounds(request.work, self.work) || !same_bounds(request.screen, self.screen) {
            return false;
        }
        // SAFETY: Read-only window lifetime checks. Relative stacking is
        // repaired separately so a transient reorder doesn't discard a peek.
        unsafe {
            IsWindow(Some(self.source)).as_bool() && IsWindowVisible(self.source).as_bool()
                && IsWindow(Some(self.host)).as_bool() && IsWindowVisible(self.host).as_bool()
                && IsWindow(Some(self.shell)).as_bool() && IsWindowVisible(self.shell).as_bool()
        }
    }

    fn keep_above_foreground(&self) -> bool {
        // If a foreground app remains ahead of the preview in the z-order
        // (for example, a topmost browser), repair the two owned windows'
        // order only when necessary. Don't raise periodically otherwise.
        let front = HWND(self.foreground as *mut _);
        repair_peek_stack(self.host, self.shell, front, self.rect)
    }

    fn show(request: PeekRequest) -> Option<Self> {
        use norbanner_shell::tracker;
        let source = HWND(request.source as *mut _);
        // rcNormalPosition records the *unmaximized* position, even after
        // minimizing a maximized window. Use the same restore-to-maximized
        // geometry as the window transition code instead.
        let screen_rect = tracker::screen_rect(request.source);
        let visible = tracker::visible_rect(request.source);
        let saved = if visible.is_none() { tracker::rect_before_minimize(request.source, None) } else { None };
        let original = visible.or_else(|| saved.map(|(_, shown)| shown))
            .or_else(|| tracker::normal_rect(request.source))?;
        // A minimized maximized window still has the restore-to-maximized flag.
        let maximized = if let Some((_, maximized)) = screen_rect {
            maximized
        } else {
            let mut placement = WINDOWPLACEMENT {
                length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default()
            };
            // SAFETY: Read-only placement query into an initialized structure.
            unsafe { GetWindowPlacement(source, &mut placement) }.is_ok()
                && placement.flags.0 & WPF_RESTORETOMAXIMIZED.0 != 0
        };
        let whole = screen_rect.map(|(whole, _)| whole)
            .or_else(|| saved.map(|(whole, _)| whole)).unwrap_or(original);
        // SAFETY: Create a private, nonactivating top-level tool window on
        // the shell's UI thread. No source window mutations are involved.
        unsafe {
            if source == request.shell || !IsWindow(Some(source)).as_bool()
                || !IsWindowVisible(source).as_bool()
                || !IsWindow(Some(request.shell)).as_bool() {
                return None;
            }
            let module = GetModuleHandleW(None).ok()?;
            let class = w!("NorbannerWindowPeek");
            static REGISTER: std::sync::Once = std::sync::Once::new();
            REGISTER.call_once(|| {
                RegisterClassW(&WNDCLASSW {
                    lpfnWndProc: Some(peek_proc),
                    hInstance: module.into(),
                    lpszClassName: class,
                    ..Default::default()
                });
            });
            let host = CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                class, w!(""), WS_POPUP,
                request.work.left, request.work.top, 1, 1,
                None, None, Some(module.into()), None,
            ).ok()?;
            let mut live = Self {
                host,
                source,
                thumbnail: None,
                foreground: tracker::foreground_window(),
                shell: request.shell,
                work: request.work,
                screen: request.screen,
                rect: request.work,
            };
            let thumb = DwmRegisterThumbnail(host, source).ok()?;
            live.thumbnail = Some(thumb);
            let size = DwmQueryThumbnailSourceSize(thumb).ok()?;
            let original = if visible.is_none() {
                minimized_peek_bounds(original, size, request.work)
            } else {
                original
            };
            let (rect, source_crop) = if maximized {
                let shown = visible.or_else(|| saved.map(|(_, shown)| shown)).unwrap_or(original);
                let (rect, crop) = maximized_peek_geometry(whole, shown, size, request.screen, request.work)?;
                (rect, Some(crop))
            } else {
                (peek_rect(original, size, request.work)?, None)
            };
            let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
            live.rect = rect;
            if !place_peek(host, request.shell, rect, false) { return None; }
            let mut properties = DWM_THUMBNAIL_PROPERTIES {
                dwFlags: DWM_TNP_RECTDESTINATION | DWM_TNP_OPACITY
                    | DWM_TNP_VISIBLE | DWM_TNP_SOURCECLIENTAREAONLY,
                rcDestination: RECT { left: 0, top: 0, right: w, bottom: h },
                opacity: 255,
                fVisible: BOOL(1),
                fSourceClientAreaOnly: BOOL(0),
                ..Default::default()
            };
            if let Some(crop) = source_crop {
                properties.dwFlags |= DWM_TNP_RECTSOURCE;
                properties.rcSource = crop;
            }
            DwmUpdateThumbnailProperties(thumb, &properties).ok()?;
            if !place_peek(host, request.shell, rect, true) { return None; }
            (live.valid(Some(request)) && live.keep_above_foreground()).then_some(live)
        }
    }
}

impl Drop for LivePeek {
    fn drop(&mut self) {
        // SAFETY: Both resources were created here and remain on the UI thread.
        unsafe {
            if let Some(thumb) = self.thumbnail.take() {
                let _ = DwmUnregisterThumbnail(thumb);
            }
            let _ = DestroyWindow(self.host);
        }
    }
}

#[cfg(test)]
mod window_peek_tests {
    use super::*;

    #[test]
    fn window_peek_topmost_only_below_shell_controls() {
        assert!(safe_peek_stack(true, true, true));
        assert!(!safe_peek_stack(true, true, false));
        assert!(!safe_peek_stack(true, false, true));
        assert!(!safe_peek_stack(false, true, true));
        assert!(!safe_peek_stack(false, false, true));
        let work = RECT { left: -1280, top: 0, right: 0, bottom: 720 };
        assert!(same_bounds(work, work));
        assert!(!same_bounds(work, RECT { bottom: 700, ..work }));
    }

    // Exercise real z-band ordering with private invisible tool windows.
    // No DWM thumbnails are required, and no app or desktop is activated.
    #[test]
    fn window_peek_orders_host_between_shell_and_topmost_app() {
        struct Window(HWND);
        impl Drop for Window {
            fn drop(&mut self) { unsafe { let _ = DestroyWindow(self.0); } }
        }
        fn hidden() -> Window {
            // SAFETY: Built-in static class; private nonactivating window.
            Window(unsafe {
                CreateWindowExW(WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST,
                    w!("STATIC"), w!(""), WS_POPUP, 0, 0, 10, 10,
                    None, None, None, None).unwrap()
            })
        }
        let shell = hidden();
        let host = hidden();
        let blocker = hidden();
        // SAFETY: These three windows belong to this test thread.
        unsafe {
            SetWindowPos(blocker.0, Some(HWND_TOPMOST), 0, 0, 0, 0,
                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE).unwrap();
        }
        assert!(place_peek(host.0, shell.0, RECT { left: 0, top: 0, right: 10, bottom: 10 }, false));
        assert!(is_above(shell.0, host.0));
        assert!(is_above(host.0, blocker.0));
        assert!(is_topmost(blocker.0), "do not demote another app");

        // The grouping bubble must also work before the independent
        // preview exists. Simulate another topmost app being raised.
        unsafe {
            SetWindowPos(blocker.0, Some(HWND_TOPMOST), 0, 0, 0, 0,
                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE).unwrap();
        }
        assert!(picker_needs_raise(shell.0, blocker.0, false));
        assert!(ensure_picker_above(shell.0, blocker.0, false));
        assert!(is_above(shell.0, blocker.0));
        assert!(!picker_needs_raise(shell.0, blocker.0, false));
        assert!(is_topmost(blocker.0));

        // A reorder between the shell and peek must be repaired rather
        // than discarding the preview until the mouse is moved away.
        unsafe {
            SetWindowPos(host.0, Some(HWND_TOPMOST), 0, 0, 0, 0,
                SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE).unwrap();
        }
        assert!(is_above(host.0, shell.0));
        assert!(repair_peek_stack(host.0, shell.0, blocker.0,
            RECT { left: 0, top: 0, right: 10, bottom: 10 }));
        assert!(is_above(shell.0, host.0));
        assert!(is_above(host.0, blocker.0));
    }

    #[test]
    fn window_peek_dwell_cancels_switches_and_fires_once() {
        let start = Instant::now();
        let mut dwell = PeekDwell::default();
        let a = PeekKey { source: 1, shell: 10 };
        let b = PeekKey { source: 2, shell: 10 };
        assert_eq!(dwell.update(Some(a), start), PeekDecision::Wait(PEEK_DELAY));
        let middle = start + Duration::from_millis(150);
        assert_eq!(dwell.update(None, middle), PeekDecision::Hide);
        assert_eq!(dwell.update(Some(b), middle), PeekDecision::Wait(PEEK_DELAY));
        let ready = middle + PEEK_DELAY;
        assert_eq!(dwell.update(Some(b), ready), PeekDecision::Show);
        assert_eq!(dwell.update(Some(b), ready), PeekDecision::Keep);
        assert_eq!(dwell.update(Some(a), ready), PeekDecision::Wait(PEEK_DELAY));
    }

    #[test]
    fn window_peek_geometry_fits_negative_monitor_without_distorting() {
        let source = RECT { left: 0, top: 0, right: 1920, bottom: 1080 };
        let work = RECT { left: -1280, top: 0, right: 0, bottom: 720 };
        let size = SIZE { cx: 1920, cy: 1080 };
        let r = peek_rect(source, size, work).unwrap();
        assert_eq!((r.left, r.top, r.right, r.bottom), (-1280, 0, 0, 720));
        let small = RECT { left: -900, top: 50, right: -500, bottom: 275 };
        let r = peek_rect(small, size, work).unwrap();
        assert_eq!((r.left, r.top, r.right, r.bottom), (-900, 50, -500, 275));
        assert!(peek_rect(small, SIZE { cx: 0, cy: 1080 }, work).is_none());
    }

    #[test]
    fn window_peek_maximized_ignores_visual_inset_and_crops_frame() {
        let screen = RECT { left: 0, top: 0, right: 1366, bottom: 768 };
        let visible = RECT { bottom: 710, ..screen };
        let whole = RECT { left: -8, top: -8, right: 1374, bottom: 718 };
        let inner = RECT { left: 8, top: 8, right: 1358, bottom: 702 };
        let (r, crop) = maximized_peek_geometry(whole, visible, SIZE { cx: 1382, cy: 726 }, screen, inner).unwrap();
        assert!(same_bounds(r, visible));
        assert!(same_bounds(crop, RECT { left: 8, top: 8, right: 1374, bottom: 718 }));
        // Some composition paths already return the visible frame.
        let (r, crop) = maximized_peek_geometry(whole, visible, SIZE { cx: 1366, cy: 710 }, screen, inner).unwrap();
        assert!(same_bounds(r, visible));
        assert!(same_bounds(crop, visible));
        // A different monitor still uses fitted geometry, not stretched.
        let other = RECT { left: -1280, top: 0, right: 0, bottom: 720 };
        let (r, _) = maximized_peek_geometry(whole, visible, SIZE { cx: 1366, cy: 710 }, other, other).unwrap();
        assert!(r.left >= other.left && r.right <= other.right && r.bottom <= other.bottom);
        assert_eq!(r.right - r.left, 1280);
        // Negative virtual-screen coordinates are valid local positions.
        let old = RECT { left: -1288, top: -8, right: 8, bottom: 698 };
        let shown = RECT { bottom: 690, ..other };
        let (r, _) = maximized_peek_geometry(old, shown, SIZE { cx: 1296, cy: 706 }, other, other).unwrap();
        assert!(same_bounds(r, shown));
    }

    #[test]
    fn window_peek_minimized_maximized_fills_work_area() {
        let work = RECT { left: 0, top: 0, right: 1366, bottom: 710 };
        let restore = RECT { left: 70, top: 234, right: 594, bottom: 506 };
        let size = SIZE { cx: 1366, cy: 710 };
        // The maximized placement from the tracker already covers the area.
        let r = peek_rect(minimized_peek_bounds(work, size, work), size, work).unwrap();
        assert_eq!((r.left, r.top, r.right, r.bottom), (0, 0, 1366, 710));
        // A borderless app with a much smaller restore position may not
        // advertise a maximize flag; its full native thumbnail still fits.
        let r = peek_rect(minimized_peek_bounds(restore, size, work), size, work).unwrap();
        assert_eq!((r.left, r.top, r.right, r.bottom), (0, 0, 1366, 710));
        // A genuinely small window must not be enlarged.
        let small_size = SIZE { cx: 524, cy: 272 };
        let r = peek_rect(minimized_peek_bounds(restore, small_size, work), small_size, work).unwrap();
        assert_eq!((r.left, r.top, r.right, r.bottom), (70, 234, 594, 506));
        // Still preserve aspect when the source is the full physical screen.
        let full_size = SIZE { cx: 1366, cy: 768 };
        let r = peek_rect(minimized_peek_bounds(restore, full_size, work), full_size, work).unwrap();
        assert_eq!(r.bottom - r.top, 710);
        assert!((r.right - r.left - 1263).abs() <= 1);
    }
}
