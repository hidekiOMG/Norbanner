//! Right-click menus, drawn by Norbanner (see `popup`): its own entries
//! and, for files and the desktop, Windows' own commands (Open with, Send
//! to, New, Paste…) read from the menu Windows builds for them.

use std::sync::Arc;

use norbanner_theme::Palette;
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM},
        UI::{
            Shell::{
                BHID_SFUIObject, CMF_CANRENAME, CMF_NORMAL, CMIC_MASK_PTINVOKE,
                CMINVOKECOMMANDINFOEX, GCS_VERBW, IContextMenu, IContextMenu2, IContextMenu3,
                IShellItem, SHCreateItemFromParsingName, SHGetDesktopFolder,
            },
            WindowsAndMessaging::{
                CreatePopupMenu, DestroyMenu, GetMenuItemCount, GetMenuItemInfoW, HMENU,
                MENUITEMINFOW, MFS_CHECKED, MFS_DEFAULT, MFS_DISABLED, MFT_SEPARATOR, MIIM_BITMAP,
                MIIM_FTYPE, MIIM_ID, MIIM_STATE, MIIM_STRING, MIIM_SUBMENU, SW_SHOWNORMAL,
            },
        },
    },
    core::{HSTRING, Interface, PCSTR, PCWSTR, PSTR, PWSTR},
};

use crate::{
    popup::{self, Look, Node},
    render::Gpu,
};

/// One line of a simple menu; `None` draws a separator.
pub type Item<'a> = Option<(u32, &'a str)>;

/// A line of a menu with submenus, check marks and icons.
pub enum Entry {
    Item(u32, String),
    /// An item with a Material Symbols icon.
    Icon(u32, String, char),
    /// An item with a check mark when `true`.
    Check(u32, String, bool),
    /// A toggle with its own icon as well as the check mark.
    CheckIcon(u32, String, bool, char),
    /// An unavailable command, visually present but not selectable.
    DisabledIcon(String, char),
    Separator,
    /// A submenu with an icon.
    SubIcon(String, char, Vec<Entry>),
}

/// What a menu needs to draw itself: the renderer and the theme.
#[derive(Clone, Copy)]
pub struct Ctx<'a> {
    pub gpu: &'a Gpu,
    pub palette: Palette,
    /// The same global surface as the bar and the widgets.
    pub material: norbanner_config::SystemMaterial,
    pub transparency: f32,
    /// The desktop moves: the glass shows it live.
    pub moving: bool,
}

/// Shows the menu at the screen point (`x`, `y`) and waits for a choice:
/// the chosen item's id, or `None` if the menu was dismissed.
pub fn show(ctx: Ctx, owner: HWND, x: i32, y: i32, items: &[Item]) -> Option<u32> {
    let entries: Vec<Entry> = items
        .iter()
        .map(|item| match item {
            Some((id, label)) => Entry::Item(*id, (*label).to_string()),
            None => Entry::Separator,
        })
        .collect();
    show_entries(ctx, owner, x, y, &entries)
}

/// As `show`, with submenus, check marks and icons.
pub fn show_entries(ctx: Ctx, owner: HWND, x: i32, y: i32, entries: &[Entry]) -> Option<u32> {
    let nodes = nodes(entries, 0);
    popup::run(
        ctx.gpu,
        owner,
        x,
        y,
        nodes,
        Look {
            palette: ctx.palette,
            material: ctx.material,
            transparency: ctx.transparency,
            moving: ctx.moving,
        },
        &mut |_| Vec::new(),
    )
}

/// `entries` as the menu draws them, their ids moved up by `offset`.
fn nodes(entries: &[Entry], offset: u32) -> Vec<Node> {
    entries
        .iter()
        .map(|entry| match entry {
            Entry::Item(id, label) => Node::item(id + offset, label.clone()),
            Entry::Icon(id, label, glyph) => Node {
                glyph: Some(*glyph),
                ..Node::item(id + offset, label.clone())
            },
            Entry::Check(id, label, on) => Node {
                checked: *on,
                ..Node::item(id + offset, label.clone())
            },
            Entry::CheckIcon(id, label, on, glyph) => Node {
                checked: *on,
                glyph: Some(*glyph),
                ..Node::item(id + offset, label.clone())
            },
            Entry::DisabledIcon(label, glyph) => Node {
                disabled: true,
                glyph: Some(*glyph),
                ..Node::item(0, label.clone())
            },
            Entry::Separator => Node::separator(),
            Entry::SubIcon(label, glyph, children) => Node {
                glyph: Some(*glyph),
                children: nodes(children, offset),
                ..Node::item(0, label.clone())
            },
        })
        .collect()
}

/// What Windows' own menu is for.
pub enum ShellTarget<'a> {
    /// A file, folder or shell item, by parsing name.
    Item(&'a str),
    /// Several files or folders at once.
    Items(&'a [String]),
    /// The Desktop folder's background (New, Paste, Display settings…).
    Background,
}

/// What came of a menu with Windows' own commands.
#[derive(Debug, PartialEq, Eq)]
pub enum ShellChoice {
    /// Dismissed, or a Windows command that ran by itself.
    Done,
    /// An explicit native New/Paste command successfully invoked.
    Created,
    /// One of our own entries.
    Ours(u32),
    /// "Rename": the caller handles it.
    Rename,
}

thread_local! {
    /// The Windows menu being shown, so its submenus can fill in.
    static ACTIVE: std::cell::RefCell<Option<IContextMenu2>> = const { std::cell::RefCell::new(None) };
}

/// Hands menu messages a Windows context menu needs to it while one is
/// shown (some shell extensions draw their own items). Called first by the
/// shell's window procedure.
pub fn forward(msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
    const WM_DRAWITEM: u32 = 0x002B;
    const WM_MEASUREITEM: u32 = 0x002C;
    const WM_INITMENUPOPUP: u32 = 0x0117;
    const WM_MENUCHAR: u32 = 0x0120;
    if !matches!(
        msg,
        WM_DRAWITEM | WM_MEASUREITEM | WM_INITMENUPOPUP | WM_MENUCHAR
    ) {
        return None;
    }
    ACTIVE.with(|active| {
        let active = active.borrow();
        let menu = active.as_ref()?;
        Some(handle(menu, msg, wparam, lparam))
    })
}

fn handle(menu: &IContextMenu2, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let mut result = LRESULT(0);
    // SAFETY: Hands a menu message to the menu that owns it.
    unsafe {
        if let Ok(menu3) = menu.cast::<IContextMenu3>() {
            let _ = menu3.HandleMenuMsg2(msg, wparam, lparam, Some(&mut result));
        } else {
            let _ = menu.HandleMenuMsg(msg, wparam, lparam);
        }
    }
    result
}

/// Shows Windows' own commands for `target` (as Explorer does) in
/// Norbanner's menu, with `ours` on top, and runs the Windows command
/// chosen.
pub fn show_shell(
    ctx: Ctx,
    owner: HWND,
    x: i32,
    y: i32,
    target: &ShellTarget,
    ours: &[Entry],
    can_rename: bool,
) -> ShellChoice {
    const OURS: u32 = 0x8000;
    // SAFETY: Documented shell calls; the Windows menu and the shell's
    // menu object live until the end of this function.
    unsafe {
        let shell: Option<IContextMenu> = match target {
            ShellTarget::Item(id) => {
                SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(*id), None)
                    .and_then(|item| item.BindToHandler(None, &BHID_SFUIObject))
                    .ok()
            }
            ShellTarget::Items(ids) => several(ids),
            ShellTarget::Background => SHGetDesktopFolder()
                .and_then(|folder| folder.CreateViewObject(owner))
                .ok(),
        };
        let mut items = nodes(ours, OURS);
        let windows_menu = CreatePopupMenu().ok();
        let mut new_submenu = None;
        let mut new_ids = Vec::new();
        if let (Some(shell), Some(menu)) = (&shell, windows_menu) {
            let flags = if can_rename {
                CMF_NORMAL | CMF_CANRENAME
            } else {
                CMF_NORMAL
            };
            let _ = shell.QueryContextMenu(menu, 0, 1, OURS - 1, flags);
            ACTIVE.with(|active| *active.borrow_mut() = shell.cast::<IContextMenu2>().ok());
            let mut theirs = read(menu);
            // Keep native artwork; only add glyphs for known Windows verbs
            // when Windows did not supply an image.
            for node in &mut theirs {
                if node.image.is_none() && node.glyph.is_none() && !node.separator {
                    if node.lazy.is_some() && is_new_label(&node.label) {
                        node.glyph = Some(crate::icons::ADD);
                    } else if node.id > 0 && node.id < OURS && node.lazy.is_none() {
                        node.glyph = command_verb(shell, (node.id - 1) as usize)
                            .as_deref().and_then(native_verb_icon);
                    }
                }
            }
            if matches!(target, ShellTarget::Background) {
                new_submenu = theirs.iter().find(|node| node.lazy.is_some() &&
                    is_new_label(&node.label)).and_then(|node| node.lazy);
            } else if ours.iter().any(|entry| matches!(entry, Entry::Icon(701, _, _))) {
                // The physical-item menu already has a visible recycle action.
                // Keep the rest of Windows' own commands, including extensions.
                theirs.retain(|node| node.id == 0 || node.id >= OURS || node.lazy.is_some()
                    || node.separator || command_verb(shell, (node.id - 1) as usize).as_deref() != Some("delete"));
            }
            if !items.is_empty() && !theirs.is_empty() {
                items.push(Node::separator());
            }
            items.extend(theirs);
        }
        let chosen = popup::run(
            ctx.gpu,
            owner,
            x,
            y,
            items,
            Look {
                palette: ctx.palette,
                material: ctx.material,
            transparency: ctx.transparency,
                moving: ctx.moving,
            },
            &mut |sub| {
                // A Windows submenu fills in as it opens ("Open with").
                ACTIVE.with(|active| {
                    if let Some(menu) = active.borrow().as_ref() {
                        handle(menu, 0x0117, WPARAM(sub as usize), LPARAM(0));
                    }
                });
                let mut rows = read(HMENU(sub as *mut _));
                if Some(sub) == new_submenu {
                    new_ids.extend(rows.iter().filter(|row| row.id > 0 && row.id < OURS).map(|row| row.id));
                    for row in rows.iter_mut().filter(|row| !row.separator) {
                        let missing = row.image.as_ref().is_none_or(|image| image.bgra.chunks_exact(4)
                            .all(|px| px[3] == 0 || px[..3] == [0, 0, 0]));
                        if missing {
                            row.image = norbanner_shell::icons::new_menu_icon(&row.label).map(Arc::new);
                            if row.image.is_none() { row.glyph = Some(crate::icons::CONTENT_PASTE); }
                        }
                    }
                }
                rows
            },
        );
        ACTIVE.with(|active| *active.borrow_mut() = None);
        let result = match (chosen, &shell) {
            (None, _) | (Some(0), _) => ShellChoice::Done,
            (Some(id), _) if id >= OURS => ShellChoice::Ours(id - OURS),
            (Some(id), Some(shell)) => {
                let created = matches!(target, ShellTarget::Background)
                    && (new_ids.contains(&id) || command_verb(shell, (id - 1) as usize).as_deref() == Some("paste"));
                invoke(shell, owner, id - 1, POINT { x, y }, created)
            },
            (Some(_), None) => ShellChoice::Done,
        };
        if let Some(menu) = windows_menu {
            let _ = DestroyMenu(menu);
        }
        result
    }
}

/// The shell's menu for several items together.
unsafe fn several(ids: &[String]) -> Option<IContextMenu> {
    use windows::Win32::UI::Shell::{
        Common::ITEMIDLIST, ILFree, IShellItemArray, SHCreateShellItemArrayFromIDLists,
        SHParseDisplayName,
    };
    // SAFETY: Each ID list comes from the shell and is freed once the
    // array (which copies them) is made.
    unsafe {
        let mut lists: Vec<*const ITEMIDLIST> = Vec::new();
        for id in ids {
            let mut list: *mut ITEMIDLIST = std::ptr::null_mut();
            if SHParseDisplayName(&HSTRING::from(id.as_str()), None, &mut list, 0, None).is_ok()
                && !list.is_null()
            {
                lists.push(list);
            }
        }
        let array: Option<IShellItemArray> = SHCreateShellItemArrayFromIDLists(&lists).ok();
        for list in lists {
            ILFree(Some(list));
        }
        array?.BindToHandler(None, &BHID_SFUIObject).ok()
    }
}

fn is_new_label(label: &str) -> bool {
    matches!(label.trim().to_lowercase().as_str(),
        "new" | "nuevo" | "nouveau" | "novo" | "neu" | "nuovo" | "新建" | "جديد" | "新規作成" | "नया" | "নতুন")
}

fn native_verb_icon(verb: &str) -> Option<char> {
    use crate::icons;
    Some(match verb {
        "open" => icons::OPEN_IN_NEW,
        "rename" => icons::EDIT,
        "paste" => icons::CONTENT_PASTE,
        "delete" => icons::DELETE,
        "properties" => icons::SETTINGS,
        "refresh" => icons::CACHED,
        "link" => icons::OPEN_IN_NEW,
        _ => return None,
    })
}

unsafe fn command_verb(shell: &IContextMenu, command: usize) -> Option<String> {
    let mut verb = [0u16; 64];
    // SAFETY: The buffer has the length passed; the command is the shell's.
    unsafe { shell.GetCommandString(command, GCS_VERBW, None, PSTR(verb.as_mut_ptr().cast()), verb.len() as u32) }.ok()?;
    Some(String::from_utf16_lossy(&verb[..verb.iter().position(|&c| c == 0).unwrap_or(verb.len())]).to_lowercase())
}

/// Runs a Windows command (its offset in the shell's menu).
unsafe fn invoke(shell: &IContextMenu, owner: HWND, command: u32, at: POINT, created: bool) -> ShellChoice {
    let command = command as usize;
    // SAFETY: This command is from the active Windows shell menu.
    unsafe {
        if command_verb(shell, command).as_deref() == Some("rename") {
            return ShellChoice::Rename;
        }
        let info = CMINVOKECOMMANDINFOEX {
            cbSize: size_of::<CMINVOKECOMMANDINFOEX>() as u32,
            // CMIC_MASK_UNICODE | CMIC_MASK_PTINVOKE
            fMask: 0x4000 | CMIC_MASK_PTINVOKE,
            hwnd: owner,
            lpVerb: PCSTR(command as *const u8),
            lpVerbW: PCWSTR(command as *const u16),
            nShow: SW_SHOWNORMAL.0,
            ptInvoke: at,
            ..Default::default()
        };
        if shell.InvokeCommand((&raw const info).cast()).is_ok() && created {
            return ShellChoice::Created;
        }
    }
    ShellChoice::Done
}

/// The lines of a Windows menu as Norbanner's menu shows them: labels
/// without their `&` keys, icons, check marks, submenus to fill on opening.
unsafe fn read(menu: HMENU) -> Vec<Node> {
    let mut items: Vec<Node> = Vec::new();
    // SAFETY: Reads a menu this thread owns; buffers have the sizes passed.
    unsafe {
        let count = GetMenuItemCount(Some(menu)).max(0) as u32;
        for i in 0..count {
            let mut info = MENUITEMINFOW {
                cbSize: size_of::<MENUITEMINFOW>() as u32,
                fMask: MIIM_FTYPE | MIIM_STATE | MIIM_ID | MIIM_SUBMENU | MIIM_STRING | MIIM_BITMAP,
                ..Default::default()
            };
            if GetMenuItemInfoW(menu, i, true, &mut info).is_err() {
                continue;
            }
            if info.fType.0 & MFT_SEPARATOR.0 != 0 {
                if items.last().is_some_and(|last| !last.separator) {
                    items.push(Node::separator());
                }
                continue;
            }
            let mut text = vec![0u16; info.cch as usize + 1];
            info.cch += 1;
            info.dwTypeData = PWSTR(text.as_mut_ptr());
            if GetMenuItemInfoW(menu, i, true, &mut info).is_err() {
                continue;
            }
            let label = clean(&String::from_utf16_lossy(
                &text[..text.iter().position(|&c| c == 0).unwrap_or(0)],
            ));
            if label.is_empty() {
                continue;
            }
            let state = info.fState.0;
            items.push(Node {
                id: info.wID,
                label,
                image: norbanner_shell::icons::menu_bitmap(info.hbmpItem.0 as isize).map(Arc::new),
                checked: state & MFS_CHECKED.0 != 0,
                disabled: state & MFS_DISABLED.0 != 0,
                bold: state & MFS_DEFAULT.0 != 0,
                lazy: (!info.hSubMenu.is_invalid()).then_some(info.hSubMenu.0 as isize),
                ..Node::default()
            });
        }
    }
    while items.last().is_some_and(|last| last.separator) {
        items.pop();
    }
    items
}

/// A menu label as shown: `&` keys removed (`&&` is a real `&`), and no
/// shortcut text after a tab.
fn clean(label: &str) -> String {
    let label = label.split('\t').next().unwrap_or_default();
    let mut out = String::with_capacity(label.len());
    let mut chars = label.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '&' {
            if chars.peek() == Some(&'&') {
                out.push('&');
                chars.next();
            }
            continue;
        }
        out.push(c);
    }
    out.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_layout_lock_menu_icons_and_checks() {
        let list = nodes(&[
            Entry::CheckIcon(5, "Icons".into(), true, crate::icons::APPS),
            Entry::CheckIcon(11, "Neon".into(), false, crate::icons::SCREENSHOT_REGION),
            Entry::DisabledIcon("Organize".into(), crate::icons::SORT_BY_ALPHA),
        ], 100);
        assert_eq!(list[0].id, 105);
        assert!(list[0].checked && list[0].glyph == Some(crate::icons::APPS));
        assert!(!list[1].checked && list[1].glyph.is_some());
        assert!(list[2].disabled && list[2].glyph.is_some());
        assert!(is_new_label("Nuevo"));
        assert_eq!(native_verb_icon("rename"), Some(crate::icons::EDIT));
        assert_eq!(native_verb_icon("unknown_extension"), None);
    }
    #[test]
    fn labels_lose_their_keys_and_shortcuts() {
        assert_eq!(clean("&Abrir"), "Abrir");
        assert_eq!(clean("Copiar\tCtrl+C"), "Copiar");
        assert_eq!(clean("Tom && Jerry"), "Tom & Jerry");
    }
}
