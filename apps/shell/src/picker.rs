//! Windows' own file picker, for choosing a program or shortcut to pin to
//! the bar (a game's launcher, a script).

use windows::{
    Win32::{
        Foundation::HWND,
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree},
        UI::Shell::{
            Common::COMDLG_FILTERSPEC, FILEOPENDIALOGOPTIONS, FOS_FILEMUSTEXIST,
            FOS_FORCEFILESYSTEM, FOS_NODEREFERENCELINKS, FOS_PICKFOLDERS, FileOpenDialog,
            IFileOpenDialog, SIGDN_FILESYSPATH,
        },
    },
    core::{HSTRING, PCWSTR, w},
};

/// Asks for a program or shortcut (`.exe`, `.lnk`, `.url`, `.bat`, `.cmd`)
/// and returns its path, or `None` when cancelled. A shortcut is returned
/// as itself, not what it points to, so its own icon and arguments are
/// kept. Blocks until the picker closes; needs COM on this thread.
pub fn program(owner: HWND, title: &str) -> Option<String> {
    pick(
        owner,
        title,
        w!("Programs and shortcuts"),
        w!("*.exe;*.lnk;*.url;*.bat;*.cmd"),
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WallpaperPick {
    Folders,
    Files,
    PlayVideo,
}

/// An independent STA owns the entire dialog. Never disable or parent it
/// to the shell's invisible control window or its topmost launcher.
pub fn wallpapers(pick: WallpaperPick, title: &str) -> windows::core::Result<Vec<String>> {
    use windows::Win32::UI::Shell::FOS_ALLOWMULTISELECT;
    let title = HSTRING::from(title);
    // SAFETY: all interfaces live on this COM thread. Strings passed to
    // the shell outlive Show, and each allocated name is freed here.
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        let mode = if pick == WallpaperPick::Folders {
            FOS_PICKFOLDERS | FOS_ALLOWMULTISELECT
        } else {
            dialog.SetFileTypes(&[COMDLG_FILTERSPEC {
                pszName: w!("Wallpapers"),
                pszSpec: if pick == WallpaperPick::PlayVideo {
                    w!("*.gif;*.mp4;*.m4v;*.webm;*.mkv;*.mov;*.wmv;*.avi")
                } else {
                    w!("*.jpg;*.jpeg;*.png;*.bmp;*.webp;*.jxr;*.tif;*.tiff;*.jfif;*.gif;*.mp4;*.m4v;*.webm;*.mkv;*.mov;*.wmv;*.avi")
                },
            }])?;
            if pick == WallpaperPick::Files {
                FOS_FILEMUSTEXIST | FOS_ALLOWMULTISELECT
            } else {
                FOS_FILEMUSTEXIST
            }
        };
        dialog.SetOptions(dialog.GetOptions()? | mode | FOS_FORCEFILESYSTEM)?;
        dialog.SetTitle(PCWSTR(title.as_ptr()))?;
        if let Err(error) = dialog.Show(None) {
            // HRESULT_FROM_WIN32(ERROR_CANCELLED): X, Cancel and Escape.
            if error.code().0 as u32 == 0x800704C7 {
                return Ok(Vec::new());
            }
            return Err(error);
        }
        let items = dialog.GetResults()?;
        let mut paths = Vec::new();
        for i in 0..items.GetCount()? {
            let name = items.GetItemAt(i)?.GetDisplayName(SIGDN_FILESYSPATH)?;
            let path = name.to_string();
            CoTaskMemFree(Some(name.0 as _));
            if let Ok(path) = path && !path.is_empty() {
                paths.push(path);
            }
        }
        Ok(paths)
    }
}

fn pick(owner: HWND, title: &str, kind: PCWSTR, spec: PCWSTR) -> Option<String> {
    // SAFETY: COM calls on this (COM) thread; the filter's strings are
    // constants.
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let filters = [COMDLG_FILTERSPEC {
            pszName: kind,
            pszSpec: spec,
        }];
        dialog.SetFileTypes(&filters).ok()?;
        show(&dialog, owner, title, FOS_FILEMUSTEXIST)
    }
}

/// Shows `dialog` and returns the path chosen.
fn show(
    dialog: &IFileOpenDialog,
    owner: HWND,
    title: &str,
    extra: FILEOPENDIALOGOPTIONS,
) -> Option<String> {
    let title = HSTRING::from(title);
    // SAFETY: COM calls on this (COM) thread; the title outlives them and
    // the returned path is freed with CoTaskMemFree.
    unsafe {
        let options = dialog.GetOptions().ok()?;
        dialog
            .SetOptions(options | extra | FOS_FORCEFILESYSTEM | FOS_NODEREFERENCELINKS)
            .ok()?;
        dialog.SetTitle(PCWSTR(title.as_ptr())).ok()?;
        dialog.Show(Some(owner)).ok()?;
        let item = dialog.GetResult().ok()?;
        let name = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = name.to_string().ok();
        CoTaskMemFree(Some(name.0 as _));
        path.filter(|p| !p.is_empty())
    }
}

/// Run explicitly on a Windows desktop. Exercise the system close command
/// of our actual folder and file dialogs, rather than mocking Show().
#[test]
#[ignore = "opens the native Windows file chooser"]
fn wallpaper_picker_native_close() {
    use std::{sync::mpsc, thread, time::{Duration, Instant}};
    use windows::Win32::{
        Foundation::{LPARAM, WPARAM},
        System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED},
        UI::WindowsAndMessaging::{
            FindWindowW, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, SC_CLOSE, WM_SYSCOMMAND,
        },
    };
    for pick in [WallpaperPick::Folders, WallpaperPick::Files, WallpaperPick::PlayVideo] {
        let title = format!("Mewons picker test {} {pick:?}", std::process::id());
        let caption = HSTRING::from(title.as_str());
        let (tx, rx) = mpsc::channel();
        let worker = thread::spawn(move || {
            // SAFETY: COM is balanced on the same dedicated STA.
            unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.ok().unwrap();
            let result = wallpapers(pick, &title);
            unsafe { CoUninitialize() };
            tx.send(result.map_err(|error| error.to_string())).unwrap();
        });
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            assert!(Instant::now() < end, "Dialog did not appear: {pick:?}");
            assert!(!worker.is_finished(), "Picker failed before dismissal: {:?}", rx.try_recv());
            // SAFETY: check both caption and process before messaging our dialog.
            unsafe {
                if let Ok(window) = FindWindowW(w!("#32770"), PCWSTR(caption.as_ptr()))
                    && IsWindowVisible(window).as_bool()
                {
                    let mut pid = 0;
                    GetWindowThreadProcessId(window, Some(&mut pid));
                    assert_eq!(pid, std::process::id());
                    PostMessageW(Some(window), WM_SYSCOMMAND, WPARAM(SC_CLOSE as usize), LPARAM(0)).unwrap();
                    break;
                }
            }
            thread::sleep(Duration::from_millis(50));
        }
        let paths = rx.recv_timeout(Duration::from_secs(10)).unwrap().unwrap();
        assert!(paths.is_empty(), "Cancelling must not import anything");
        worker.join().unwrap();
    }
}
