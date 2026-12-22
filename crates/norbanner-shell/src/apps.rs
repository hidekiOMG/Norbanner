//! Every app the Start menu lists, for the launcher.
//!
//! `shell:AppsFolder` is the virtual folder behind Start's "All apps": it
//! merges Start menu shortcuts and Store/packaged apps and already hides
//! uninstallers and duplicates. Each item opens with
//! `shell:AppsFolder\<id>`, which [`crate::launcher::open`] understands.

use windows::{
    Win32::{
        System::Com::CoTaskMemFree,
        UI::Shell::{
            BHID_EnumItems, FOLDERID_CommonStartMenu, FOLDERID_StartMenu, IEnumShellItems,
            IShellItem, KF_FLAG_DEFAULT, SHCreateItemFromParsingName, SHGetKnownFolderPath,
            SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEPARSING,
        },
    },
    core::{PWSTR, w},
};

use crate::tracker::APPS_FOLDER;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct App {
    /// Shell id: `shell:AppsFolder\<AppUserModelID or path>`.
    pub id: String,
    pub name: String,
    /// `name` lowercased without accents, for searching.
    pub search: String,
}

unsafe fn take(text: PWSTR) -> Option<String> {
    if text.is_null() {
        return None;
    }
    // SAFETY: Guaranteed by the caller: a CoTaskMem string from the shell.
    unsafe {
        let value = text.to_string().ok();
        CoTaskMemFree(Some(text.0 as *const core::ffi::c_void));
        value.filter(|v| !v.is_empty())
    }
}

/// Windows may redirect either Start menu to another location. Watch the
/// known folders, including their subfolders, instead of assuming a path.
#[must_use]
pub fn start_menu_folders() -> Vec<std::path::PathBuf> {
    [FOLDERID_StartMenu, FOLDERID_CommonStartMenu]
        .iter()
        .filter_map(|id| {
            // SAFETY: The returned string is copied, then freed.
            unsafe {
                let path = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
                take(path).map(std::path::PathBuf::from)
            }
        })
        .collect()
}

/// Lists the apps, sorted by name. Takes tens of milliseconds: call it off
/// the UI thread or once at startup. Requires COM on the calling thread.
#[must_use]
pub fn list() -> Vec<App> {
    try_list().unwrap_or_default()
}

/// Unlike an empty catalogue, an unavailable shell namespace must not
/// erase a catalogue which has already been populated.
#[must_use]
pub fn try_list() -> Option<Vec<App>> {
    let mut apps = Vec::new();
    // SAFETY: Shell enumeration through documented interfaces; every string
    // is copied and freed.
    unsafe {
        let Ok(folder) =
            SHCreateItemFromParsingName::<_, _, IShellItem>(w!("shell:AppsFolder"), None)
        else {
            return None;
        };
        let Ok(items) = folder.BindToHandler::<_, IEnumShellItems>(None, &BHID_EnumItems) else {
            return None;
        };
        loop {
            let mut item = [None];
            let mut fetched = 0;
            if items.Next(&mut item, Some(&mut fetched)).is_err() {
                return None;
            }
            if fetched == 0 {
                break;
            }
            let Some(item) = item[0].take() else { break };
            let Some(name) = item
                .GetDisplayName(SIGDN_NORMALDISPLAY)
                .ok()
                .and_then(|t| take(t))
            else {
                continue;
            };
            let Some(parsing) = item
                .GetDisplayName(SIGDN_PARENTRELATIVEPARSING)
                .ok()
                .and_then(|t| take(t))
            else {
                continue;
            };
            apps.push(App {
                id: format!("{APPS_FOLDER}{parsing}"),
                search: norbanner_fold(&name),
                name,
            });
        }
    }
    // The plugins installed in Norbanner open like any other app.
    for plugin in crate::plugins::list() {
        if !plugin.path.is_empty()
            && std::path::Path::new(&plugin.path).is_file()
            && !apps.iter().any(|a| a.name == plugin.name)
        {
            apps.push(App {
                search: norbanner_fold(&plugin.name),
                name: plugin.name,
                id: plugin.path,
            });
        }
    }
    apps.sort_by(|a, b| a.search.cmp(&b.search));
    apps.dedup_by(|a, b| a.id == b.id);
    Some(apps)
}

/// Same folding as the launcher's search (`norbanner_core::fuzzy::fold`),
/// duplicated here so this crate does not depend on the core crate.
fn norbanner_fold(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'á' | 'à' | 'â' | 'ä' | 'ã' | 'å' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ó' | 'ò' | 'ô' | 'ö' | 'õ' => 'o',
            'ú' | 'ù' | 'û' | 'ü' => 'u',
            'ñ' => 'n',
            'ç' => 'c',
            other => other,
        })
        .collect()
}
