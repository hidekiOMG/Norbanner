//! Resolve a browser's playing tab only when the user clicks the music widget.
use std::time::{Duration, Instant};
use windows::Win32::{
    Foundation::HWND,
    System::{Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize}, Variant::VARIANT},
    UI::Accessibility::{
        CUIAutomation8, IUIAutomation2, IUIAutomationElement, IUIAutomationSelectionItemPattern,
        IUIAutomationLegacyIAccessiblePattern, IUIAutomationTreeWalker, TreeScope_Descendants,
        UIA_ControlTypePropertyId, UIA_DocumentControlTypeId, UIA_TabItemControlTypeId,
        UIA_SelectionItemPatternId, UIA_LegacyIAccessiblePatternId,
    },
};

#[derive(Clone, Copy, Debug)]
pub(crate) struct Match {
    pub hwnd: isize,
    pub was_selected: bool,
}

fn tab_rank(name: &str, title: &str, playing: bool) -> u8 {
    let name = name.to_lowercase();
    let title = title.trim().to_lowercase();
    let title_match = title.chars().count() >= 4 && name.contains(&title);
    // Chromium adds the localized audio state to its tab accessibility label.
    let audio = playing && [
        "audio playing", "playing audio", "audio is playing", "reproduciendo audio",
        "audio en reproducción", "audio reproduciéndose", "audio en curso",
        "audio se está reproduciendo", "reproducción de audio",
    ].iter().any(|suffix| name.trim_end().ends_with(*suffix));
    match (title_match, audio) {
        (true, true) => 3,
        (true, false) => 2,
        (false, true) => 1,
        _ => 0,
    }
}

fn unique_best(ranks: impl IntoIterator<Item = u8>) -> Option<usize> {
    let mut best = 0;
    let mut index = None;
    for (i, rank) in ranks.into_iter().enumerate() {
        if rank > best {
            best = rank;
            index = Some(i);
        } else if rank == best {
            index = None;
        }
    }
    index
}

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: Created after successful COM initialization.
        unsafe { CoUninitialize() }
    }
}

// A web page can contain ARIA tabs too. Never select those.
fn browser_chrome(walker: &IUIAutomationTreeWalker, element: &IUIAutomationElement,
    root: &IUIAutomationElement, automation: &IUIAutomation2, deadline: Instant) -> bool {
    let mut current = element.clone();
    // SAFETY: Objects live in this worker's apartment.
    unsafe {
        for _ in 0..20 {
            if Instant::now() >= deadline { return false; }
            if automation.CompareElements(&current, root).is_ok_and(|b| b.as_bool()) {
                return true;
            }
            let Ok(kind) = current.CurrentControlType() else { return false; };
            if kind == UIA_DocumentControlTypeId { return false; }
            let Ok(parent) = walker.GetParentElement(&current) else { return false; };
            current = parent;
        }
    }
    false
}

/// Short-lived, bounded worker. Ambiguous or inaccessible tabs are left alone.
pub(crate) fn select(windows: &[isize], title: &str, playing: bool) -> Option<Match> {
    if windows.len() > 16 { return None; }
    let deadline = Instant::now() + Duration::from_millis(2200);
    // SAFETY: Fresh MTA thread, balanced initialization and local COM objects.
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok().ok()?;
        let _apartment = Apartment;
        let automation: IUIAutomation2 = CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER).ok()?;
        let _ = automation.SetConnectionTimeout(350);
        let _ = automation.SetTransactionTimeout(500);
        let _ = automation.SetAutoSetFocus(false);
        let walker = automation.ControlViewWalker().ok()?;
        let condition = automation.CreatePropertyCondition(
            UIA_ControlTypePropertyId, &VARIANT::from(UIA_TabItemControlTypeId.0)
        ).ok()?;
        let mut candidates = Vec::new();
        for &hwnd in windows {
            if Instant::now() >= deadline { return None; }
            let Ok(root) = automation.ElementFromHandle(HWND(hwnd as *mut _)) else { continue; };
            let Ok(tabs) = root.FindAll(TreeScope_Descendants, &condition) else { continue; };
            let count = tabs.Length().ok()?;
            if count > 256 { return None; }
            for i in 0..count {
                if Instant::now() >= deadline { return None; }
                let Ok(tab) = tabs.GetElement(i) else { continue; };
                let Ok(name) = tab.CurrentName() else { continue; };
                let rank = tab_rank(&name.to_string(), title, playing);
                if rank > 0 && browser_chrome(&walker, &tab, &root, &automation, deadline) {
                    candidates.push((rank, hwnd, tab));
                }
            }
        }
        let index = unique_best(candidates.iter().map(|c| c.0))?;
        if Instant::now() >= deadline { return None; }
        let (_, hwnd, tab) = &candidates[index];
        if let Ok(pattern) = tab.GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId) {
            let was_selected = pattern.CurrentIsSelected().ok()?.as_bool();
            if was_selected || pattern.Select().is_ok() {
                return Some(Match { hwnd: *hwnd, was_selected });
            }
        }
        // Older Chromium accessibility bridges can expose a default action.
        let legacy = tab.GetCurrentPatternAs::<IUIAutomationLegacyIAccessiblePattern>(
            UIA_LegacyIAccessiblePatternId
        ).ok()?;
        if Instant::now() >= deadline { return None; }
        legacy.DoDefaultAction().ok()?;
        Some(Match { hwnd: *hwnd, was_selected: false })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_player_tab_matches_audio_and_song() {
        assert_eq!(tab_rank("Documentation", "Canción", true), 0);
        assert_eq!(tab_rank("YouTube Music - Audio playing", "Canción", true), 1);
        assert_eq!(tab_rank("Canción - YouTube Music", "Canción", false), 2);
        assert_eq!(tab_rank("Canción - YouTube Music - Reproduciendo audio", "Canción", true), 3);
        assert_eq!(tab_rank("YouTube Music - Audio playing", "Canción", false), 0);
        assert_eq!(unique_best([0, 1, 3, 0]), Some(2));
        assert_eq!(unique_best([1, 0, 1]), None);
        assert_eq!(unique_best([0, 0]), None);
        assert_eq!(unique_best([3, 3, 1]), None);
        assert_eq!(unique_best([2, 1, 3]), Some(2));
    }
}
