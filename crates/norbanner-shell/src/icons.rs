use std::mem::size_of;

use thiserror::Error;
use windows::{
    ApplicationModel::AppInfo,
    Foundation::Size,
    Storage::Streams::DataReader,
    Win32::{
        Foundation::{S_OK, SIZE},
        Graphics::Gdi::{
            BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC,
            GetDIBits, GetObjectW, HBITMAP, ReleaseDC,
        },
        UI::{
            Shell::{
                IShellItem, IShellItemImageFactory, SHCreateItemFromParsingName, SHDefExtractIconW,
                SIIGBF_ICONONLY, SIIGBF_THUMBNAILONLY,
            },
            WindowsAndMessaging::{DestroyIcon, GetIconInfo, HICON, ICONINFO},
        },
    },
    core::{HSTRING, Interface},
};

#[derive(Debug, Error)]
pub enum IconError {
    #[error("el shell no pudo generar el icono de `{name}`")]
    Shell {
        name: String,
        #[source]
        source: windows::core::Error,
    },
    #[error("no se pudieron leer los píxeles del icono de `{0}`")]
    Pixels(String),
}

/// Square BGRA icon with premultiplied alpha and top-to-bottom rows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IconImage {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

struct OwnedBitmap(HBITMAP);

impl Drop for OwnedBitmap {
    fn drop(&mut self) {
        // SAFETY: This HBITMAP is owned by us (returned by GetImage or
        // GetIconInfo) and is not used afterward.
        unsafe {
            let _ = DeleteObject(self.0.into());
        }
    }
}

struct OwnedIcon(HICON);

impl Drop for OwnedIcon {
    fn drop(&mut self) {
        // SAFETY: This HICON is owned by us (extracted from a file) and is not used afterward.
        unsafe {
            let _ = DestroyIcon(self.0);
        }
    }
}

/// Real pixels, not a corrupt or entirely transparent cache entry.
pub fn has_visible_pixels(image: &IconImage) -> bool {
    image.width > 0 && image.height > 0
        && (image.width as usize).checked_mul(image.height as usize)
            .and_then(|n| n.checked_mul(4)) == Some(image.bgra.len())
        && image.bgra.chunks_exact(4).any(|pixel| pixel[3] != 0)
}

pub fn load_icon(parsing_name: &str, size: u32) -> Result<IconImage, IconError> {
    recover_icon(parsing_name, load_original_icon(parsing_name, size),
        || native_item_icon(parsing_name, size))
}

/// Never replace a successfully loaded original. Only a genuine failure
/// (including an empty bitmap) tries the exact same item through Explorer.
fn recover_icon(
    name: &str, original: Result<IconImage, IconError>,
    fallback: impl FnOnce() -> Option<IconImage>,
) -> Result<IconImage, IconError> {
    let error = match original {
        Ok(image) if has_visible_pixels(&image) => return Ok(image),
        Ok(_) => IconError::Pixels(name.to_owned()),
        Err(error) => error,
    };
    fallback().filter(has_visible_pixels).ok_or(error)
}

fn load_original_icon(parsing_name: &str, size: u32) -> Result<IconImage, IconError> {
    // A program's icon comes from its own resources, as on the taskbar. The
    // shell's image factory gives a blank page instead for some valid icons:
    // one whose small sizes are PNG images, as some Electron tools write.
    if crate::tracker::is_program(parsing_name)
        && let Some(icon) = program_icon(parsing_name, size)
    {
        return Ok(icon);
    }

    if let Some(aumid) = packaged_aumid(parsing_name)
        && let Some(icon) = package_logo(aumid, size)
    {
        return Ok(icon);
    }

    let shell_error = |source| IconError::Shell {
        name: parsing_name.to_owned(),
        source,
    };
    let side = size as i32;

    // SAFETY: The strings and structures passed to each call remain alive for its duration.
    let bitmap = unsafe {
        let factory: IShellItemImageFactory =
            SHCreateItemFromParsingName(&HSTRING::from(parsing_name), None).map_err(shell_error)?;
        OwnedBitmap(
            factory
                .GetImage(SIZE { cx: side, cy: side }, SIIGBF_ICONONLY)
                .map_err(shell_error)?,
        )
    };

    read_pixels(&bitmap).ok_or_else(|| IconError::Pixels(parsing_name.to_owned()))
}

/// Read the same item's Windows system icon, without synthetic attributes,
/// guessing by label, altering shortcuts or selecting the target's brand.
/// SHGetFileInfo also handles the icon location configured on a .lnk/.url.
fn native_item_icon(parsing_name: &str, size: u32) -> Option<IconImage> {
    use windows::{
        Win32::{
            Storage::FileSystem::FILE_ATTRIBUTE_NORMAL,
            UI::Shell::{Common::ITEMIDLIST, ILFree, SHGetFileInfoW, SHParseDisplayName,
                SHFILEINFOW, SHGFI_ICON, SHGFI_PIDL, SHGFI_SMALLICON, SHGFI_LARGEICON},
        },
        core::PCWSTR,
    };
    let requested = if size <= 16 { SHGFI_SMALLICON } else { SHGFI_LARGEICON };
    let get = |name: PCWSTR, flags| {
        let mut info = SHFILEINFOW::default();
        // SAFETY: name is either a live UTF-16 path or PIDL as specified
        // by flags. A successful call yields an icon we own and release.
        let result = unsafe { SHGetFileInfoW(name, FILE_ATTRIBUTE_NORMAL,
            Some(&mut info), size_of::<SHFILEINFOW>() as u32, flags | SHGFI_ICON | requested) };
        if result == 0 || info.hIcon.is_invalid() { return None; }
        let icon = OwnedIcon(info.hIcon);
        icon_image(icon.0).filter(has_visible_pixels)
    };

    // A filesystem path is already an exact item. Do not pass
    // SHGFI_USEFILEATTRIBUTES, which would return a generic type icon.
    let path = std::path::Path::new(parsing_name);
    if path.is_absolute() && path.exists() {
        let name = HSTRING::from(path.as_os_str());
        if let Some(image) = get(PCWSTR(name.as_ptr()), SHGFI_LARGEICON) {
            return Some(image);
        }
    }

    // An AppsFolder/AUMID or other shell namespace item is resolved by
    // Windows itself. It must be the same parsing identifier.
    let mut list: *mut ITEMIDLIST = std::ptr::null_mut();
    let parsed = unsafe { SHParseDisplayName(&HSTRING::from(parsing_name),
        None, &mut list, 0, None) };
    let result = if parsed.is_ok() && !list.is_null() {
        get(PCWSTR(list.cast()), SHGFI_PIDL)
    } else { None };
    if !list.is_null() {
        // SAFETY: The Shell allocated the PIDL; the icon is independent.
        unsafe { ILFree(Some(list)); }
    }
    result.or_else(|| {
        // Some classic AppsFolder identifiers contain the original,
        // absolute file path itself. Only that exact existing file may
        // be used; never match another program by name or search the disk.
        let prefix = crate::tracker::APPS_FOLDER;
        let (head, entry) = parsing_name.split_at_checked(prefix.len())?;
        if !head.eq_ignore_ascii_case(prefix) { return None; }
        let file = std::path::Path::new(entry);
        if !file.is_absolute() || !file.is_file() { return None; }
        let name = HSTRING::from(file.as_os_str());
        get(PCWSTR(name.as_ptr()), SHGFI_LARGEICON)
    })
}

/// Only actual package AUMIDs, never an executable or arbitrary shell path.
fn packaged_aumid(name: &str) -> Option<&str> {
    let prefix = r"shell:AppsFolder\";
    let (head, id) = name.split_at_checked(prefix.len())?;
    if !head.eq_ignore_ascii_case(prefix) || id.contains(['/', '\\']) {
        return None;
    }
    let (family, app) = id.split_once('!')?;
    (family.contains('_') && !app.is_empty()).then_some(id)
}

/// Accept only artwork with visible ink and transparent edge pixels. Do not
/// remove blue (or any other colour): it could be part of the real icon.
fn transparent_logo(icon: &IconImage) -> bool {
    let w = icon.width as usize;
    let h = icon.height as usize;
    if w == 0 || h == 0 || icon.bgra.len() != w * h * 4 {
        return false;
    }
    let mut transparent_edge = false;
    let mut visible = false;
    for (i, px) in icon.bgra.chunks_exact(4).enumerate() {
        let (x, y) = (i % w, i / w);
        transparent_edge |= px[3] < 32 && (x == 0 || y == 0 || x == w - 1 || y == h - 1);
        visible |= px[3] > 128;
    }
    transparent_edge && visible
}

/// Ask the installed package for its own logo rather than the Shell's
/// coloured tile. Unsupported Windows versions or opaque assets fall back.
fn package_logo(aumid: &str, size: u32) -> Option<IconImage> {
    let info = AppInfo::GetFromAppUserModelId(&HSTRING::from(aumid)).ok()?;
    let logo = info.DisplayInfo().ok()?.GetLogo(Size { Width: size as f32, Height: size as f32 }).ok()?;
    let stream = logo.OpenReadAsync().ok()?.join().ok()?;
    let bytes = stream.Size().ok()?;
    if !(1..=8 * 1024 * 1024).contains(&bytes) {
        return None;
    }
    let input = stream.GetInputStreamAt(0).ok()?;
    let reader = DataReader::CreateDataReader(&input).ok()?;
    if reader.LoadAsync(bytes as u32).ok()?.join().ok()? != bytes as u32 {
        return None;
    }
    let mut bytes = vec![0; bytes as usize];
    reader.ReadBytes(&mut bytes).ok()?;
    let icon = crate::imagery::decode(&bytes, size, 4 * 1024 * 1024)?;
    transparent_logo(&icon).then_some(icon)
}

#[cfg(test)]
mod package_logo_tests {
    use super::*;

    #[test]
    fn package_logo_identifies_only_packaged_apps() {
        assert_eq!(packaged_aumid(r"shell:AppsFolder\Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"), Some("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"));
        assert_eq!(packaged_aumid(r"shell:AppsFolder\Microsoft.Windows.Explorer"), None);
        assert_eq!(packaged_aumid(r"C:\Program Files\App.exe"), None);
    }

    #[test]
    fn package_logo_preserves_real_transparency() {
        let opaque = IconImage { width: 2, height: 1, bgra: vec![255, 0, 0, 255, 255, 0, 0, 255] };
        assert!(!transparent_logo(&opaque));
        let transparent = IconImage { width: 2, height: 1, bgra: vec![0, 0, 0, 0, 255, 0, 0, 255] };
        assert!(transparent_logo(&transparent));
    }
}

/// Visible artwork bounds, excluding empty transparent canvas. A threshold
/// of 8 ignores almost-invisible noise; the crop keeps a small surrounding
/// margin for antialiasing. No RGB values are used to identify backgrounds.
#[derive(Clone, Copy)]
struct LauncherBounds {
    left: usize,
    top: usize,
    right: usize,
    bottom: usize,
}

impl LauncherBounds {
    fn span(self) -> usize {
        (self.right - self.left).max(self.bottom - self.top)
    }
}

fn launcher_bounds(image: &IconImage) -> Option<LauncherBounds> {
    let (w, h) = (image.width as usize, image.height as usize);
    if !(1..=512).contains(&w)
        || !(1..=512).contains(&h)
        || image.bgra.len() != w * h * 4
        || !transparent_logo(image)
    {
        return None;
    }
    let (mut left, mut top, mut right, mut bottom) = (w, h, 0, 0);
    for (i, px) in image.bgra.chunks_exact(4).enumerate() {
        if px[3] > 8 {
            let (x, y) = (i % w, i / w);
            left = left.min(x);
            top = top.min(y);
            right = right.max(x + 1);
            bottom = bottom.max(y + 1);
        }
    }
    (left < right && top < bottom).then_some(LauncherBounds {
        left, top, right, bottom,
    })
}

/// Leave icons with a normal visual footprint alone, as well as opaque
/// artwork, so that the optional launcher mode cannot remove real colours.
#[must_use]
pub fn launcher_icon_needs_normalization(image: &IconImage) -> bool {
    launcher_bounds(image).is_some_and(|bounds| {
        bounds.span() * 100 <= image.width.max(image.height) as usize * 82
    })
}

/// Detect the Windows blank-document fallback conservatively: a tall,
/// nearly solid neutral-white sheet. Real coloured artwork and square
/// or wide logos are not candidates for this repair.
fn blank_page_icon(image: &IconImage) -> bool {
    let Some(bounds) = launcher_bounds(image) else { return false; };
    let w = bounds.right - bounds.left;
    let h = bounds.bottom - bounds.top;
    if h < 10 || w * 5 > h * 4 || w * 2 < h { return false; }
    let mut solid = 0;
    let mut bright = 0;
    for y in bounds.top..bounds.bottom {
        for x in bounds.left..bounds.right {
            let p = (y * image.width as usize + x) * 4;
            let px = &image.bgra[p..p + 4];
            if px[3] < 200 { continue; }
            solid += 1;
            let low = *px[..3].iter().min().unwrap_or(&0) as u32;
            let high = *px[..3].iter().max().unwrap_or(&0) as u32;
            if low * 100 >= u32::from(px[3]) * 75 && high - low <= 24 {
                bright += 1;
            }
        }
    }
    solid * 100 >= w * h * 78 && bright * 100 >= solid * 90
}

/// Include the placeholder case even if its artwork fills the canvas.
#[must_use]
pub fn launcher_icon_needs_repair(image: &IconImage) -> bool {
    blank_page_icon(image) || launcher_icon_needs_normalization(image)
}

/// Prefer larger or missing artwork from an actual installed resource.
/// Never use the Shell's coloured tile as the larger Store app logo.

#[must_use]
pub fn launcher_high_res_icon(parsing_name: &str, original: &IconImage) -> Option<IconImage> {
    const SIDE: u32 = 128;
    let mut image = if let Some(aumid) = packaged_aumid(parsing_name) {
        package_logo(aumid, SIDE)?
    } else {
        let target = crate::pins::local_launcher_icon_target(parsing_name, blank_page_icon(original))?;
        program_icon(&target, SIDE)?
    };
    tidy(&mut image);
    Some(image)
}

/// A desktop shortcut may target a browser or updater. Don't replace a
/// real logo with a completely different target's brand merely because the
/// target has more pixels. Sample the opaque artwork rather than padding.
fn similar_launcher_art(a: &IconImage, b: &IconImage, ab: LauncherBounds, bb: LauncherBounds) -> bool {
    let aspect = |q: LauncherBounds| (q.right - q.left) as f32 / (q.bottom - q.top) as f32;
    let ratio = aspect(ab) / aspect(bb);
    if !(0.65..=1.55).contains(&ratio) { return false; }
    fn mean(image: &IconImage) -> Option<[f32; 3]> {
        let mut sum = [0u64; 3];
        let mut n = 0u64;
        for px in image.bgra.chunks_exact(4).filter(|px| px[3] >= 200) {
            for c in 0..3 { sum[c] += u64::from(px[c]) * 255 / u64::from(px[3]); }
            n += 1;
        }
        (n > 0).then(|| sum.map(|v| v as f32 / n as f32))
    }
    let (Some(a), Some(b)) = (mean(a), mean(b)) else { return false; };
    a.iter().zip(b).map(|(a, b)| (*a - b).abs()).sum::<f32>() <= 150.0
}

/// A launcher-only alternative, retaining the original alpha and colours.
/// The renderer scales the cropped image proportionally; keep roughly 8%
/// breathing room around the visible artwork. No work is done for normal
/// icons. A larger variant must offer more actual visible pixels.
#[must_use]
pub fn normalize_launcher_icon(
    original: &IconImage,
    higher: Option<&IconImage>,
) -> Option<IconImage> {
    let initial = launcher_bounds(original)?;
    // For a genuine blank-document fallback, only replace it with a
    // non-placeholder, transparent installed icon. No guessed branding.
    let placeholder = blank_page_icon(original);
    if !placeholder && !launcher_icon_needs_normalization(original) {
        return None;
    }
    let preferred = higher.and_then(|image| {
        let bounds = launcher_bounds(image)?;
        (!blank_page_icon(image) && (placeholder ||
            (bounds.span() > initial.span() && similar_launcher_art(original, image, initial, bounds))))
            .then_some((image, bounds))
    });
    let (source, bounds) = if placeholder {
        preferred?
    } else {
        preferred.unwrap_or((original, initial))
    };
    if !launcher_icon_needs_normalization(source) {
        return Some(source.clone());
    }
    let margin = bounds.span().div_ceil(12).max(1);
    let (width, height) = (
        bounds.right - bounds.left + 2 * margin,
        bounds.bottom - bounds.top + 2 * margin,
    );
    let mut bgra = vec![0; width * height * 4];
    let (origin_x, origin_y) = (
        bounds.left as isize - margin as isize,
        bounds.top as isize - margin as isize,
    );
    // Copy the padded source region, with transparent fill outside its
    // canvas. Keep the premultiplied BGRA bytes intact.
    for y in 0..height {
        let sy = origin_y + y as isize;
        if sy < 0 || sy >= source.height as isize {
            continue;
        }
        for x in 0..width {
            let sx = origin_x + x as isize;
            if sx < 0 || sx >= source.width as isize {
                continue;
            }
            let from = (sy as usize * source.width as usize + sx as usize) * 4;
            let to = (y * width + x) * 4;
            bgra[to..to + 4].copy_from_slice(&source.bgra[from..from + 4]);
        }
    }
    Some(IconImage { width: width as u32, height: height as u32, bgra })
}

#[cfg(test)]
mod launcher_icon_tests {
    use super::*;

    fn artwork(side: u32, left: u32, top: u32, w: u32, h: u32) -> IconImage {
        let mut image = IconImage {
            width: side,
            height: side,
            bgra: vec![0; (side * side * 4) as usize],
        };
        for y in top..top + h {
            for x in left..left + w {
                let i = ((y * side + x) * 4) as usize;
                // Real blue artwork must never be interpreted as a background.
                image.bgra[i..i + 4].copy_from_slice(&[220, 70, 20, 255]);
            }
        }
        image
    }

    #[test]
    fn smart_launcher_icons_trim_empty_padding_preserving_colour_and_aspect() {
        let original = artwork(64, 23, 25, 12, 8);
        let before = original.clone();
        let result = normalize_launcher_icon(&original, None).unwrap();
        assert_eq!((result.width, result.height), (14, 10));
        assert_eq!(result.bgra.chunks_exact(4).filter(|px| px[3] == 255).count(), 96);
        assert!(result.bgra.chunks_exact(4).all(|px| px == [0, 0, 0, 0] || px == [220, 70, 20, 255]));
        assert_eq!(original, before);
    }

    #[test]
    fn smart_launcher_icons_leave_large_opaque_empty_or_invalid_artwork_alone() {
        let already_good = artwork(64, 4, 4, 56, 56);
        let opaque = artwork(64, 0, 0, 64, 64);
        let empty = artwork(64, 0, 0, 0, 0);
        let invalid = IconImage { width: 64, height: 64, bgra: vec![0; 3] };
        for image in [already_good, opaque, empty, invalid] {
            assert!(!launcher_icon_needs_normalization(&image));
            assert!(normalize_launcher_icon(&image, None).is_none());
        }
    }

    #[test]
    fn smart_launcher_icons_prefer_larger_visible_art_and_reject_opaque_tiles() {
        let original = artwork(64, 23, 23, 12, 12);
        let higher = artwork(128, 44, 44, 40, 40);
        let tiny = artwork(128, 60, 60, 8, 8);
        let opaque = artwork(128, 0, 0, 128, 128);
        assert_eq!(normalize_launcher_icon(&original, Some(&higher)).unwrap().width, 48);
        let expected = normalize_launcher_icon(&original, None);
        assert_eq!(normalize_launcher_icon(&original, Some(&tiny)), expected);
        assert_eq!(normalize_launcher_icon(&original, Some(&opaque)), expected);
    }

    #[test]
    fn smart_launcher_icons_repair_blank_page_from_local_artwork() {
        let mut blank = artwork(64, 14, 5, 36, 54);
        for px in blank.bgra.chunks_exact_mut(4).filter(|px| px[3] == 255) {
            px[..3].fill(248);
        }
        assert!(blank_page_icon(&blank));
        assert!(launcher_icon_needs_repair(&blank));
        assert!(normalize_launcher_icon(&blank, None).is_none());
        assert!(normalize_launcher_icon(&blank, Some(&blank)).is_none());
        // Genuine colour and compact artwork replace the generic page.
        let real = artwork(128, 18, 18, 92, 92);
        assert!(!blank_page_icon(&real));
        let repaired = normalize_launcher_icon(&blank, Some(&real)).unwrap();
        assert_eq!(repaired.bgra.chunks_exact(4).filter(|p| p[3] == 255).count(), 92 * 92);
    }

    #[test]
    fn smart_launcher_icons_do_not_swap_real_brand_for_unrelated_target() {
        let original = artwork(64, 24, 24, 16, 16);
        let mut unrelated = artwork(128, 16, 16, 96, 96);
        for px in unrelated.bgra.chunks_exact_mut(4).filter(|px| px[3] == 255) {
            px[..3].copy_from_slice(&[10, 230, 240]);
        }
        let repaired = normalize_launcher_icon(&original, Some(&unrelated)).unwrap();
        assert!(repaired.bgra.chunks_exact(4).all(|p| p == [0,0,0,0] || p == [220,70,20,255]));
    }

    #[test]
    fn smart_launcher_icons_keep_real_translucent_pixels_near_edge() {
        let mut original = artwork(64, 0, 20, 12, 12);
        let i = ((20 * 64 + 12) * 4) as usize;
        original.bgra[i..i + 4].copy_from_slice(&[48, 10, 5, 64]);
        let result = normalize_launcher_icon(&original, None).unwrap();
        assert!(result.bgra.chunks_exact(4).any(|px| px == [48, 10, 5, 64]));
        assert_eq!(result.width, 17);
    }
}

/// The icon of a shell item (a file, a folder, a known folder) at `size`
/// pixels, as Explorer shows it.
#[must_use]
pub fn item_icon(item: &IShellItem, size: u32) -> Option<IconImage> {
    let side = size as i32;
    // SAFETY: The factory is the item's own; the bitmap is owned from here.
    let bitmap = unsafe {
        let factory: IShellItemImageFactory = item.cast().ok()?;
        OwnedBitmap(
            factory
                .GetImage(SIZE { cx: side, cy: side }, SIIGBF_ICONONLY)
                .ok()?,
        )
    };
    read_pixels(&bitmap)
}

/// The picture Explorer shows for a file (a video's frame), fitting
/// `side`×`side`; `None` when it has only an icon. Requires COM.
#[must_use]
pub fn file_thumbnail(path: &std::path::Path, side: u32) -> Option<IconImage> {
    let side = side as i32;
    // SAFETY: The path lives for the call; the bitmap is owned from here.
    let bitmap = unsafe {
        let factory: IShellItemImageFactory =
            SHCreateItemFromParsingName(&HSTRING::from(path.as_os_str()), None).ok()?;
        OwnedBitmap(
            factory
                .GetImage(SIZE { cx: side, cy: side }, SIIGBF_THUMBNAILONLY)
                .ok()?,
        )
    };
    read_pixels(&bitmap)
}

/// The first icon in a program's resources at `size` pixels; `None` when the
/// program has none, and the shell gives Windows' generic program icon.
fn program_icon(path: &str, size: u32) -> Option<IconImage> {
    icon_at(path, 0, size)
}

/// The icon at an icon location (`file,index`, as the registry writes them)
/// at `size` pixels. A negative `index` is a resource id, as in `DefaultIcon`.
pub fn load_icon_at(path: &str, index: i32, size: u32) -> Result<IconImage, IconError> {
    icon_at(path, index, size).ok_or_else(|| IconError::Pixels(format!("{path},{index}")))
}

fn icon_at(path: &str, index: i32, size: u32) -> Option<IconImage> {
    let mut icon = HICON::default();
    // SAFETY: The path lives for the call, which writes one icon handle we own.
    let result =
        unsafe { SHDefExtractIconW(&HSTRING::from(path), index, 0, Some(&mut icon), None, size) };
    // S_FALSE: the file has no icon.
    if result != S_OK || icon.is_invalid() {
        return None;
    }
    let icon = OwnedIcon(icon);
    icon_image(icon.0)
}

/// The pixels of `icon`, premultiplied; `None` for a monochrome icon. The
/// caller keeps the icon and destroys it.
#[must_use]
pub fn icon_image(icon: HICON) -> Option<IconImage> {
    let mut info = ICONINFO::default();
    // SAFETY: The caller passes a valid icon; GetIconInfo creates two
    // bitmaps, owned below.
    unsafe { GetIconInfo(icon, &mut info) }.ok()?;
    let (color, mask) = (OwnedBitmap(info.hbmColor), OwnedBitmap(info.hbmMask));
    // A monochrome icon has no color bitmap: left to the shell.
    if color.0.is_invalid() {
        return None;
    }
    let (width, height, mut bgra) = read_bits(&color)?;
    if bgra.as_chunks::<4>().0.iter().any(|px| px[3] != 0) {
        premultiply(&mut bgra);
    } else {
        // An icon without alpha: its mask tells which pixels are transparent.
        let (_, _, mask) = read_bits(&mask)?;
        if mask.len() != bgra.len() {
            return None;
        }
        for (px, bit) in bgra
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(mask.as_chunks::<4>().0)
        {
            if bit[0] == 0 {
                px[3] = 255;
            } else {
                *px = [0; 4];
            }
        }
    }
    Some(IconImage {
        width,
        height,
        bgra,
    })
}

/// Icons keep straight alpha; the dock draws premultiplied pixels.
fn premultiply(bgra: &mut [u8]) {
    for px in bgra.as_chunks_mut::<4>().0 {
        let alpha = u16::from(px[3]);
        for channel in &mut px[..3] {
            *channel = ((u16::from(*channel) * alpha + 127) / 255) as u8;
        }
    }
}

/// Makes an icon safe to draw over anything: colours never brighter than
/// their alpha allows (Windows hands some icons with such pixels, which
/// show as a glowing edge), and without the faint one-pixel ring the shell
/// draws around small icons it enlarges.
pub fn tidy(image: &mut IconImage) {
    let (w, h) = (image.width as usize, image.height as usize);
    if w < 3 || h < 3 || image.bgra.len() < w * h * 4 {
        return;
    }
    let ring: Vec<usize> = (0..w)
        .flat_map(|x| [x, (h - 1) * w + x])
        .chain((1..h - 1).flat_map(|y| [y * w, y * w + w - 1]))
        .collect();
    let faint = ring.iter().all(|&i| image.bgra[i * 4 + 3] <= 48)
        && ring.iter().filter(|&&i| image.bgra[i * 4 + 3] > 0).count() > ring.len() / 2;
    if faint {
        for &i in &ring {
            image.bgra[i * 4..i * 4 + 4].fill(0);
        }
    }
    for px in image.bgra.as_chunks_mut::<4>().0 {
        let a = px[3];
        px[0] = px[0].min(a);
        px[1] = px[1].min(a);
        px[2] = px[2].min(a);
    }
}

/// Windows' New submenu may use owner-drawn icons rather than HBITMAPs.
/// Resolve its common file types through the installed shell associations:
/// no template file is created or opened to get the picture.
fn menu_new_type_hint(label: &str) -> Option<&'static str> {
    let label = label.to_lowercase();
    let label = label.trim();
    if label.contains("winrar") { return Some(if label.contains("zip") { ".zip" } else { ".rar" }); }
    for (name, ext) in [
        ("word", ".docx"), ("excel", ".xlsx"), ("powerpoint", ".pptx"),
        ("project", ".mpp"), ("visio", ".vsdx"), ("bitmap", ".bmp"),
        ("mapa de bits", ".bmp"), ("texto enriquecido", ".rtf"),
        ("rich text", ".rtf"), ("documento de texto", ".txt"),
        ("text document", ".txt"), ("acceso directo", ".lnk"),
        ("shortcut", ".lnk"), ("carpeta", "/"), ("folder", "/"),
    ] {
        if label.contains(name) { return Some(ext); }
    }
    None
}

#[must_use]
pub fn new_menu_icon(label: &str) -> Option<IconImage> {
    use windows::Win32::{
        Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL},
        UI::Shell::{SHGetFileInfoW, SHFILEINFOW, SHGFI_ICON, SHGFI_SMALLICON, SHGFI_TYPENAME, SHGFI_USEFILEATTRIBUTES},
    };
    // Match the localized type name if the familiar labels differ. The
    // shortlist is only consulted for missing icons in the actual New menu.
    let extension = menu_new_type_hint(label).or_else(|| {
        [".docx", ".doc", ".xlsx", ".xls", ".pptx", ".ppt", ".mpp",
            ".vsdx", ".vsd", ".rar", ".zip", ".rtf", ".txt", ".bmp", ".lnk", ".url",
            ".odt", ".ods", ".odp", ".pdf", ".md", ".csv", ".html"].into_iter().find(|ext| {
            let mut info = SHFILEINFOW::default();
            // SAFETY: A synthetic filename and attributes, with no access to a real file.
            let ok = unsafe { SHGetFileInfoW(&HSTRING::from(format!("mewons{ext}")), FILE_ATTRIBUTE_NORMAL,
                Some(&mut info), size_of::<SHFILEINFOW>() as u32, SHGFI_TYPENAME | SHGFI_USEFILEATTRIBUTES) };
            ok != 0 && String::from_utf16_lossy(&info.szTypeName).trim_end_matches('\0').eq_ignore_ascii_case(label)
        })
    })?;
    let (name, attr) = if extension == "/" {
        ("mewons-folder".to_owned(), FILE_ATTRIBUTE_DIRECTORY)
    } else { (format!("mewons{extension}"), FILE_ATTRIBUTE_NORMAL) };
    let mut info = SHFILEINFOW::default();
    // SAFETY: The shell supplies an owned icon and we immediately take ownership.
    let ok = unsafe { SHGetFileInfoW(&HSTRING::from(name), attr, Some(&mut info),
        size_of::<SHFILEINFOW>() as u32, SHGFI_ICON | SHGFI_SMALLICON | SHGFI_USEFILEATTRIBUTES) };
    if ok == 0 || info.hIcon.is_invalid() { return None; }
    let icon = OwnedIcon(info.hIcon);
    icon_image(icon.0)
}

#[cfg(test)]
mod menu_new_type_tests {
    use super::*;
    #[test]
    fn menu_new_type_common_installed_associations() {
        for (label, extension) in [
            ("Documento de Microsoft Word", ".docx"), ("Microsoft Project Document", ".mpp"),
            ("Microsoft Visio Drawing", ".vsdx"), ("Hoja de cálculo de Microsoft Excel", ".xlsx"),
            ("Archivo WinRAR ZIP", ".zip"), ("Archivo WinRAR", ".rar"),
            ("Documento de texto", ".txt"), ("Formato de texto enriquecido", ".rtf"),
            ("Carpeta", "/"), ("Acceso directo", ".lnk"), ("Imagen de mapa de bits", ".bmp"),
        ] { assert_eq!(menu_new_type_hint(label), Some(extension)); }
        assert_eq!(menu_new_type_hint("Custom type"), None);
    }
}

/// The picture of a menu item (`hbmpItem`), which stays the menu's: it is
/// read, not freed. `None` for the system's placeholder values.
#[must_use]
pub fn menu_bitmap(handle: isize) -> Option<IconImage> {
    // HBMMENU_CALLBACK (-1) and HBMMENU_* (1..=11) are not bitmaps.
    if !(16..).contains(&handle) {
        return None;
    }
    let borrowed = std::mem::ManuallyDrop::new(OwnedBitmap(HBITMAP(handle as *mut _)));
    read_pixels(&borrowed)
}

fn read_pixels(bitmap: &OwnedBitmap) -> Option<IconImage> {
    let (width, height, mut bgra) = read_bits(bitmap)?;
    // Legacy icons without an alpha channel have an alpha value of 0 for every pixel.
    if bgra.as_chunks::<4>().0.iter().all(|px| px[3] == 0) {
        bgra.as_chunks_mut::<4>()
            .0
            .iter_mut()
            .for_each(|px| px[3] = 255);
    }
    Some(IconImage {
        width,
        height,
        bgra,
    })
}

/// The bitmap's pixels as 32-bit BGRA, rows from top to bottom.
fn read_bits(bitmap: &OwnedBitmap) -> Option<(u32, u32, Vec<u8>)> {
    let mut desc = BITMAP::default();
    // SAFETY: `desc` has the size specified in its size field.
    let written = unsafe {
        GetObjectW(
            bitmap.0.into(),
            size_of::<BITMAP>() as i32,
            Some((&raw mut desc).cast()),
        )
    };
    if written == 0 || desc.bmWidth <= 0 || desc.bmHeight <= 0 {
        return None;
    }
    let (width, height) = (desc.bmWidth as u32, desc.bmHeight as u32);

    let mut info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: desc.bmWidth,
            // A negative height specifies top-down rows.
            biHeight: -desc.bmHeight,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bgra = vec![0u8; (width * height * 4) as usize];
    // SAFETY: The buffer has `width * height * 4` bytes, the amount GetDIBits writes at 32 bpp.
    let lines = unsafe {
        let dc = GetDC(None);
        let lines = GetDIBits(
            dc,
            bitmap.0,
            0,
            height,
            Some(bgra.as_mut_ptr().cast()),
            &mut info,
            DIB_RGB_COLORS,
        );
        ReleaseDC(None, dc);
        lines
    };
    (lines != 0).then_some((width, height, bgra))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_recovery_preserves_success_and_recovers_only_missing_pixels() {
        let original = IconImage { width: 2, height: 1, bgra: vec![15, 30, 60, 255, 0, 0, 0, 0] };
        assert_eq!(recover_icon("exact item", Ok(original.clone()), || panic!("must not replace a valid icon")).unwrap(), original);
        let missing = IconImage { width: 1, height: 1, bgra: vec![0; 4] };
        assert!(!has_visible_pixels(&missing));
        assert_eq!(recover_icon("exact item", Ok(missing), || Some(original.clone())).unwrap(), original);
        assert!(recover_icon("missing item", Err(IconError::Pixels("missing item".into())), || None).is_err());
    }

    #[test]
    fn icon_recovery_reads_the_real_custom_shortcut_not_its_target() {
        // The Windows workflow supplies a temporary .lnk pointing to cmd.exe
        // with an explicitly different icon from shell32.dll. No installed
        // programs or user shortcuts are created/changed.
        let Some(link) = std::env::var_os("MEWONS_ICON_TEST_LINK") else { return; };
        use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};
        let initialized = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok();
        let name = link.to_string_lossy();
        let icon = recover_icon(&name, Err(IconError::Pixels(name.to_string())),
            || native_item_icon(&name, 64)).expect("actual Windows shortcut icon");
        let target = std::path::PathBuf::from(std::env::var_os("WINDIR").unwrap())
            .join("System32").join("cmd.exe");
        let target_icon = native_item_icon(&target.to_string_lossy(), 64).expect("target Windows icon");
        if initialized { unsafe { CoUninitialize(); } }
        assert!(has_visible_pixels(&icon));
        assert_ne!(icon, target_icon, "custom shortcut icon must not be replaced by its target");
    }

    #[test]
    fn tidy_removes_the_ring_and_bright_edges() {
        let mut bgra = Vec::new();
        for y in 0..4 {
            for x in 0..4 {
                let edge = x == 0 || y == 0 || x == 3 || y == 3;
                bgra.extend_from_slice(if edge {
                    &[85, 85, 85, 30]
                } else {
                    &[200, 10, 10, 100]
                });
            }
        }
        let mut image = IconImage {
            width: 4,
            height: 4,
            bgra,
        };
        tidy(&mut image);
        assert_eq!(&image.bgra[0..4], &[0, 0, 0, 0]);
        let middle = (4 + 1) * 4;
        assert_eq!(&image.bgra[middle..middle + 4], &[100, 10, 10, 100]);
    }

    #[test]
    fn premultiply_should_scale_colors_by_alpha() {
        let mut bgra = [200, 100, 50, 128, 10, 20, 30, 255, 90, 90, 90, 0];
        premultiply(&mut bgra);
        assert_eq!(bgra, [100, 50, 25, 128, 10, 20, 30, 255, 0, 0, 0, 0]);
    }

    #[test]
    #[ignore = "Reads a real program's icon; run explicitly"]
    fn program_icon_should_read_an_exe_icon_with_alpha() {
        let notepad = format!(
            r"{}\System32\notepad.exe",
            std::env::var("WINDIR").unwrap_or_default()
        );
        let icon = program_icon(&notepad, 256);
        assert_eq!(
            icon.as_ref().map(|icon| (icon.width, icon.height)),
            Some((256, 256))
        );
        assert!(icon.is_some_and(|icon| icon.bgra.as_chunks::<4>().0.iter().any(|px| px[3] == 0)));
    }
}
