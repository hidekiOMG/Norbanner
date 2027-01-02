//! The apps pinned to the bar: Windows' taskbar pins until the bar has a
//! list of its own (see `bar.pins`), then that list.
//!
//! Desktop pins are shortcuts in `%APPDATA%\Microsoft\Internet Explorer\
//! Quick Launch\User Pinned\TaskBar`; Store app pins only appear, by their
//! AppUserModelID, inside the `Favorites` value of the `Taskband` key.

use std::path::{Path, PathBuf};

use windows::{
    Win32::{
        Storage::{
            EnhancedStorage::{PKEY_AppUserModel_ID, PKEY_Link_TargetParsingPath},
            FileSystem::GetDriveTypeW,
        },
        System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_BINARY, RegGetValueW},
        UI::Shell::{
            IShellItem, SHCreateItemFromParsingName,
            PropertiesSystem::{GPS_DEFAULT, IPropertyStore, SHGetPropertyStoreFromParsingName},
        },
    },
    core::{HSTRING, w},
};

use crate::{apps::App, tracker::APPS_FOLDER};

/// An app pinned to the taskbar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pin {
    /// Its id among the apps (as in [`App::id`]): opens it and finds its
    /// icon and name.
    pub id: String,
    /// Lowercase ids its windows may have (see `tracker`): the AppsFolder
    /// id, the shortcut's AppUserModelID, the program it starts.
    keys: Vec<String>,
}

impl Pin {
    /// A pin for the app `id`: a `shell:AppsFolder\…` id or a program's
    /// path. Its windows are found by the app's AppUserModelID and the
    /// program its shortcut starts. Requires COM.
    #[must_use]
    pub fn new(id: &str) -> Self {
        let mut keys = vec![id.to_lowercase()];
        if let Some(rest) = id.strip_prefix(APPS_FOLDER) {
            let aumid = shortcut_property(id, &PKEY_AppUserModel_ID);
            if aumid
                .as_deref()
                .unwrap_or(rest)
                .eq_ignore_ascii_case("Microsoft.Windows.Explorer")
            {
                keys.extend(explorer());
            }
            if let Some(aumid) = aumid {
                keys.push(format!("{APPS_FOLDER}{aumid}").to_lowercase());
            }
            if let Some(target) = shortcut_property(id, &PKEY_Link_TargetParsingPath) {
                keys.push(target.to_lowercase());
            }
        }
        let mut unique: Vec<String> = Vec::new();
        for key in keys {
            if !unique.contains(&key) {
                unique.push(key);
            }
        }
        Self {
            id: id.to_string(),
            keys: unique,
        }
    }

    /// Whether a window's app id (from the tracker) is this pin's app.
    #[must_use]
    pub fn owns(&self, window_app: &str) -> bool {
        let id = window_app.to_lowercase();
        self.keys.contains(&id)
    }
}

/// The taskbar's pinned apps found among `apps`, desktop shortcuts first,
/// then Store apps. Requires COM.
#[must_use]
pub fn taskbar(apps: &[App]) -> Vec<Pin> {
    let favorites = taskbar_favorites();
    let mut pins: Vec<Pin> = Vec::new();
    let mut positions = Vec::new();
    let mut push = |id: Option<String>, mut extra: Vec<String>, hints: &[String]| {
        let Some(id) = id else { return };
        if pins.iter().any(|p| p.id == id) {
            return;
        }
        extra.push(id.to_lowercase());
        extra.retain(|k| !k.is_empty());
        positions.push(unique_favorite_position(&favorites, hints));
        pins.push(Pin { id, keys: extra });
    };
    for shortcut in shortcuts() {
        let name = shortcut
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        let path = shortcut.to_string_lossy();
        let aumid = shortcut_property(&path, &PKEY_AppUserModel_ID);
        let target = shortcut_property(&path, &PKEY_Link_TargetParsingPath);
        let found = aumid
            .as_deref()
            .and_then(|aumid| by_aumid(apps, aumid))
            .or_else(|| by_name(apps, &name));
        let mut keys = Vec::new();
        // File Explorer's shortcut points at a shell item, not a program;
        // its windows belong to explorer.exe.
        if aumid
            .as_deref()
            .is_some_and(|a| a.eq_ignore_ascii_case("Microsoft.Windows.Explorer"))
        {
            keys.extend(explorer());
        }
        if let Some(ref aumid) = aumid {
            keys.push(format!("{APPS_FOLDER}{aumid}").to_lowercase());
        }
        if let Some(target) = target {
            keys.push(target.to_lowercase());
        }
        let mut hints = vec![path.to_string(), format!("{name}.lnk")];
        if let Some(aumid) = aumid { hints.push(aumid); }
        push(found, keys, &hints);
    }
    for aumid in aumids_in(&favorites) {
        let key = format!("{APPS_FOLDER}{aumid}").to_lowercase();
        push(by_aumid(apps, &aumid), vec![key], &[aumid]);
    }
    // Favorites is Explorer-private binary data. A unique complete ordering
    // is only a best-effort hint; never write to it or guess missing positions.
    if positions.iter().all(Option::is_some) {
        let mut paired: Vec<_> = positions.into_iter().zip(pins.iter().cloned()).collect();
        paired.sort_by_key(|(position, _)| *position);
        if paired.windows(2).all(|pair| pair[0].0 != pair[1].0) {
            return paired.into_iter().map(|(_, pin)| pin).collect();
        }
    }
    pins
}

/// The bar's own pins, `ids` in order. Requires COM.
#[must_use]
pub fn configured(ids: &[String]) -> Vec<Pin> {
    let mut pins: Vec<Pin> = Vec::new();
    for id in ids {
        if !id.is_empty() && !pins.iter().any(|p| p.id.eq_ignore_ascii_case(id)) {
            pins.push(Pin::new(id));
        }
    }
    pins
}

/// Pins that no longer have a usable launch target. Only call with a
/// successfully enumerated catalogue. A second independent observation is
/// required by the caller before writing any removal to the configuration.
#[must_use]
pub fn missing_configured(ids: &[String], apps: &[App]) -> Vec<String> {
    missing_with(ids, apps, missing_fixed_path, |id| {
        // SAFETY: COM is initialized on the catalogue worker.
        unsafe { SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(id), None).is_err() }
    }, |id| shortcut_property(id, &PKEY_Link_TargetParsingPath))
}

fn apps_entry(id: &str) -> Option<&str> {
    id.get(..APPS_FOLDER.len())
        .filter(|prefix| prefix.eq_ignore_ascii_case(APPS_FOLDER))
        .map(|_| &id[APPS_FOLDER.len()..])
}

fn missing_with(
    ids: &[String],
    apps: &[App],
    path_missing: impl Fn(&str) -> bool,
    shell_missing: impl Fn(&str) -> bool,
    shortcut_target: impl Fn(&str) -> Option<String>,
) -> Vec<String> {
    // An empty/suspect enumeration is never proof of an uninstalled app.
    if apps.is_empty() {
        return Vec::new();
    }
    ids.iter().filter(|id| {
        if let Some(entry) = apps_entry(id) {
            if entry.eq_ignore_ascii_case("Microsoft.Windows.Explorer") {
                return false;
            }
            // A deleted program can leave a Start menu shortcut behind.
            if let Some(target) = shortcut_target(id) {
                if Path::new(&target).is_absolute() {
                    return path_missing(&target);
                }
            }
            if apps.iter().any(|app| app.id.eq_ignore_ascii_case(id)) {
                return false;
            }
            // An AppsFolder parsing id can itself be a file path. Do not
            // mistake a temporarily unavailable removable/network drive
            // for an uninstall.
            if Path::new(entry).is_absolute() {
                return path_missing(entry);
            }
            // Some running apps have an AUMID but no Start menu entry;
            // keep those if the shell can still resolve the parsing name.
            return shell_missing(id);
        }
        if Path::new(id).is_absolute() {
            // For an explicitly pinned .lnk, also check the executable it
            // points to when Windows can resolve a filesystem target.
            return path_missing(id) || (crate::tracker::is_shortcut(id)
                && shortcut_target(id).is_some_and(|target| path_missing(&target)));
        }
        false
    }).cloned().collect()
}

/// Only a NotFound result on an available fixed drive is evidence of
/// deletion. Never discard a network, removable or inaccessible path.
pub fn missing_fixed_path(id: &str) -> bool {
    let path = Path::new(id);
    if !path.is_absolute() {
        return false;
    }
    let Some(root) = path.ancestors().last() else { return false };
    // GetDriveTypeW returns 3 (DRIVE_FIXED) for a local fixed drive.
    // SAFETY: A rooted, NUL-terminated path lives through the call.
    if unsafe { GetDriveTypeW(&HSTRING::from(root.to_string_lossy().as_ref())) } != 3 {
        return false;
    }
    matches!(std::fs::metadata(path), Err(error) if error.kind() == std::io::ErrorKind::NotFound)
}

/// What to pin for a window of the app `window_app` (an id from the
/// tracker): its entry among `apps` when it has one, so the pin is named
/// and opens as in Start, else the id itself. Requires COM; resolves
/// shortcuts, so call it off the UI thread.
#[must_use]
pub fn app_for_window(apps: &[App], window_app: &str) -> String {
    if let Some(app) = apps.iter().find(|a| a.id.eq_ignore_ascii_case(window_app)) {
        return app.id.clone();
    }
    apps.iter()
        .find(|app| Pin::new(&app.id).owns(window_app))
        .map_or_else(|| window_app.to_string(), |app| app.id.clone())
}

/// File Explorer's windows belong to explorer.exe, while its pin points at
/// a shell item.
fn explorer() -> Option<String> {
    let windir = std::env::var_os("WINDIR")?;
    Some(
        PathBuf::from(windir)
            .join("explorer.exe")
            .to_string_lossy()
            .to_lowercase(),
    )
}

fn by_aumid(apps: &[App], aumid: &str) -> Option<String> {
    apps.iter()
        .find(|app| {
            app.id
                .strip_prefix(APPS_FOLDER)
                .is_some_and(|id| id.eq_ignore_ascii_case(aumid))
        })
        .map(|app| app.id.clone())
}

fn by_name(apps: &[App], name: &str) -> Option<String> {
    apps.iter()
        .find(|app| app.name.eq_ignore_ascii_case(name))
        .map(|app| app.id.clone())
}

/// The pinned shortcuts, by name.
fn shortcuts() -> Vec<PathBuf> {
    let Some(appdata) = std::env::var_os("APPDATA") else {
        return Vec::new();
    };
    let folder = PathBuf::from(appdata)
        .join("Microsoft")
        .join("Internet Explorer")
        .join("Quick Launch")
        .join("User Pinned")
        .join("TaskBar");
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut list: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lnk")))
        .collect();
    list.sort();
    list
}

/// Find the actual installed executable for an AppsFolder entry or shortcut
/// using Windows' existing metadata. Only accept an absolute file on a fixed
/// local drive; do not resolve a network location, run a command, or fetch an
/// icon from the internet.
pub(crate) fn local_launcher_icon_target(id: &str, search_menu: bool) -> Option<String> {
    fn fixed_path(path: &Path) -> bool {
        if !path.is_absolute() { return false; }
        let Some(root) = path.ancestors().last() else { return false; };
        // SAFETY: The root string lives for the drive-type query.
        unsafe { GetDriveTypeW(&HSTRING::from(root.to_string_lossy().as_ref())) == 3 }
    }
    fn local_file(path: &str) -> bool {
        let path = Path::new(path);
        fixed_path(path) && path.is_file()
    }
    fn executable(path: &str) -> bool {
        crate::tracker::is_program(path) && local_file(path)
    }
    if executable(id) { return Some(id.to_owned()); }
    let entry = apps_entry(id);
    if let Some(entry) = entry {
        if executable(entry) { return Some(entry.to_owned()); }
    } else if !crate::tracker::is_shortcut(id) || !local_file(id) {
        return None;
    }
    if let Some(target) = shortcut_property(id, &PKEY_Link_TargetParsingPath).filter(|p| executable(p)) {
        return Some(target);
    }
    // Only for a generic placeholder whose AppsFolder item has no executable
    // property: match an exact Start-menu shortcut name. Reject ambiguity
    // instead of guessing. The scan is bounded and never leaves local folders.
    if !search_menu || entry.is_none() { return None; }
    use std::os::windows::fs::MetadataExt;
    let name = crate::names::display_name(id);
    if name.trim().is_empty() { return None; }
    let mut pending: Vec<_> = crate::apps::start_menu_folders().into_iter()
        .filter(|p| fixed_path(p)).map(|p| (p, 0u8)).collect();
    let mut visited = 0usize;
    let mut found: Option<String> = None;
    while let Some((folder, depth)) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(folder) else { continue; };
        for item in entries {
            visited += 1;
            if visited > 4096 { return None; } // cannot establish uniqueness
            let Ok(item) = item else { continue; };
            let Ok(meta) = item.metadata() else { continue; };
            // Do not traverse junctions, symlinks or other reparse points.
            if meta.file_attributes() & 0x400 != 0 { continue; }
            let path = item.path();
            if meta.is_dir() && depth < 8 {
                pending.push((path, depth + 1));
            } else if meta.is_file() && path.extension().is_some_and(|e| e.eq_ignore_ascii_case("lnk"))
                && path.file_stem().is_some_and(|stem| stem.to_string_lossy().eq_ignore_ascii_case(&name)) {
                let Some(target) = shortcut_property(&path.to_string_lossy(), &PKEY_Link_TargetParsingPath)
                    .filter(|p| executable(p)) else { continue; };
                if found.as_ref().is_some_and(|previous| !previous.eq_ignore_ascii_case(&target)) {
                    return None;
                }
                found = Some(target);
            }
        }
    }
    found
}

/// A text property of a shortcut or an app (its AppUserModelID, its
/// target), by parsing name.
fn shortcut_property(path: &str, key: &windows::Win32::Foundation::PROPERTYKEY) -> Option<String> {
    // SAFETY: COM call with a path string alive for its duration.
    let value = unsafe {
        let store: IPropertyStore =
            SHGetPropertyStoreFromParsingName(&HSTRING::from(path), None, GPS_DEFAULT).ok()?;
        store.GetValue(key).ok()?
    };
    let text = value.to_string();
    (!text.is_empty()).then_some(text)
}

/// Store apps' AppUserModelIDs in the taskbar's `Favorites` value.
fn taskbar_favorites() -> Vec<u8> {
    let mut size = 0u32;
    let key = w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Taskband");
    // SAFETY: A size query, then a read into a buffer of that size.
    unsafe {
        if RegGetValueW(
            HKEY_CURRENT_USER,
            key,
            w!("Favorites"),
            RRF_RT_REG_BINARY,
            None,
            None,
            Some(&mut size),
        )
        .is_err()
        {
            return Vec::new();
        }
        if size > 2 * 1024 * 1024 { return Vec::new(); }
        let mut bytes = vec![0u8; size as usize];
        if RegGetValueW(
            HKEY_CURRENT_USER,
            key,
            w!("Favorites"),
            RRF_RT_REG_BINARY,
            None,
            Some(bytes.as_mut_ptr().cast()),
            Some(&mut size),
        )
        .is_err()
        {
            return Vec::new();
        }
        bytes.truncate(size as usize);
        bytes
    }
}

/// Match only a unique UTF-16 occurrence of the most specific available
/// identifier. Ambiguous or missing identifiers leave the old order intact.
fn unique_favorite_position(bytes: &[u8], hints: &[String]) -> Option<usize> {
    for hint in hints.iter().filter(|hint| !hint.is_empty()) {
        let encoded: Vec<u8> = hint.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let mut found = bytes.windows(encoded.len()).enumerate()
            .filter(|(_, window)| *window == encoded.as_slice()).map(|(i, _)| i);
        let Some(first) = found.next() else { continue; };
        if found.next().is_none() { return Some(first); }
    }
    None
}

/// Finds `Name_publisherid!App` ids among the UTF-16 strings of a blob.
fn aumids_in(bytes: &[u8]) -> Vec<String> {
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c))
        .collect();
    let text = String::from_utf16_lossy(&units);
    let mut found: Vec<String> = Vec::new();
    for token in text.split(|c: char| !(c.is_ascii_alphanumeric() || "._-!".contains(c))) {
        let Some((family, app)) = token.split_once('!') else {
            continue;
        };
        let publisher = family.rsplit_once('_').map(|(_, p)| p);
        let looks_right = !app.is_empty()
            && publisher.is_some_and(|p| {
                p.len() == 13
                    && p.chars()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
            });
        if looks_right && !found.iter().any(|f| f == token) {
            found.push(token.to_string());
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utf16(text: &str) -> Vec<u8> {
        text.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }

    #[test]
    fn pin_order_uses_only_unique_favorite_hints() {
        let bytes = utf16("Z.lnk\0Alpha.lnk\0Z.lnk\0");
        assert!(unique_favorite_position(&bytes, &["Alpha.lnk".into()]).is_some());
        assert_eq!(unique_favorite_position(&bytes, &["Z.lnk".into()]), None);
        assert_eq!(unique_favorite_position(&bytes, &["Missing.lnk".into()]), None);
    }

    #[test]
    fn finds_store_ids_in_a_blob() {
        let mut blob = vec![0u8, 1, 2, 3];
        blob.extend(utf16(
            "\0\u{1}Microsoft.WindowsStore_8wekyb3d8bbwe!App\0junk!x\0",
        ));
        blob.extend(utf16(
            "C:\\path\\file.lnk\0Microsoft.WindowsStore_8wekyb3d8bbwe!App",
        ));
        assert_eq!(
            aumids_in(&blob),
            ["Microsoft.WindowsStore_8wekyb3d8bbwe!App"]
        );
    }

    #[test]
    fn matches_by_id_then_name() {
        let app = |id: &str, name: &str| App {
            id: format!("{APPS_FOLDER}{id}"),
            name: name.into(),
            search: name.to_lowercase(),
        };
        let apps = [
            app("Microsoft.Windows.Explorer", "Explorador de archivos"),
            app("Brave", "Brave"),
        ];
        assert_eq!(
            by_aumid(&apps, "microsoft.windows.explorer").as_deref(),
            Some(format!("{APPS_FOLDER}Microsoft.Windows.Explorer").as_str())
        );
        assert_eq!(
            by_name(&apps, "brave").as_deref(),
            Some(format!("{APPS_FOLDER}Brave").as_str())
        );
        assert_eq!(by_name(&apps, "Edge"), None);
    }

    #[test]
    fn a_pin_owns_its_windows_by_any_key() {
        let pin = Pin {
            id: format!("{APPS_FOLDER}Brave"),
            keys: vec![
                format!("{APPS_FOLDER}brave").to_lowercase(),
                r"c:\program files\brave\brave.exe".into(),
            ],
        };
        assert!(pin.owns(r"C:\Program Files\Brave\brave.exe"));
        assert!(pin.owns(&format!("{APPS_FOLDER}Brave")));
        assert!(!pin.owns(r"c:\windows\explorer.exe"));
    }
}

#[cfg(test)]
mod pin_uninstall_tests {
    use super::*;

    #[test]
    fn missing_pins_are_distinguished_from_valid_and_unavailable_targets() {
        let ids = [
            r"shell:AppsFolder\Removed",
            r"shell:AppsFolder\Reinstalled",
            r"shell:AppsFolder\Hidden",
            r"shell:AppsFolder\BrokenShortcut",
            r"C:\Program Files\Removed\app.exe",
            r"E:\portable.exe",
            r"shell:AppsFolder\Microsoft.Windows.Explorer",
        ].map(String::from);
        let apps = [
            App { id: ids[1].clone(), name: "New".into(), search: "new".into() },
            App { id: ids[3].clone(), name: "Broken".into(), search: "broken".into() },
        ];
        let missing = missing_with(&ids, &apps,
            |path| path == ids[4],
            |id| id == ids[0],
            |id| (id == ids[3]).then(|| ids[4].clone()));
        assert_eq!(missing, vec![ids[0].clone(), ids[3].clone(), ids[4].clone()]);
        assert!(missing_with(&ids, &[], |_| true, |_| true, |_| None).is_empty());
    }
}
