//! Static desktop wallpapers and external wallpaper compatibility.

use std::{
    path::{Path, PathBuf},
    thread,
    time::Instant,
};

use norbanner_shell::wallpaper::{self, media};
use windows::Win32::{
    System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx},
};

use super::{App, Work, wake};
use crate::{
    picker::WallpaperPick,
    modules::{
        launcher::Status,
        notice::{Kind, Notice},
    },
    strings::word,
};

fn add_sources(paths: &mut norbanner_config::Paths, folder: bool, picked: &[String]) {
    use crate::modules::gallery::path_key;
    if !folder {
        let keys: std::collections::HashSet<_> = picked.iter().map(|p| path_key(p)).collect();
        paths.wallpaper_hidden.retain(|p| !keys.contains(&path_key(p)));
    }
    let existing = if folder { &mut paths.wallpaper_dirs } else { &mut paths.wallpaper_files };
    let mut known: std::collections::HashSet<_> = existing.iter().map(|p| path_key(p)).collect();
    if folder {
        known.insert(path_key(&paths.wallpaper_dir));
    }
    for path in picked {
        if path.is_empty() || !known.insert(path_key(path)) {
            continue;
        }
        if folder && paths.wallpaper_dir.is_empty() {
            paths.wallpaper_dir.clone_from(path);
        } else {
            existing.push(path.clone());
        }
    }
}

#[test]
fn gallery_lyrics_sources_append_without_replacing_or_duplicating() {
    let mut paths = norbanner_config::Paths::default();
    add_sources(&mut paths, true, &["A".into(), "B".into(), "a".into()]);
    add_sources(&mut paths, false, &["loose.jpg".into(), "LOOSE.jpg".into()]);
    assert_eq!(paths.wallpaper_dir, "A");
    assert_eq!(paths.wallpaper_dirs, ["B"]);
    assert_eq!(paths.wallpaper_files, ["loose.jpg"]);
    let original: norbanner_config::Paths = serde_json::from_str(r#"{"wallpaperDir":"old"}"#).unwrap();
    assert_eq!(original.wallpaper_dir, "old");
    assert!(original.wallpaper_files.is_empty() && original.wallpaper_dirs.is_empty());
    let json = serde_json::to_string(&paths).unwrap();
    assert_eq!(serde_json::from_str::<norbanner_config::Paths>(&json).unwrap(), paths);
}

impl App {
    /// Says what happened: in the launcher while it is open, and in a notice
    /// when it is not or there is more to say.
    pub(super) fn tell(&mut self, kind: Kind, title: &str, body: &str) {
        let open = self.screens.iter().any(|s| s.launcher.wanted);
        if open {
            self.launcher.set_status(match kind {
                Kind::Failed => Status::Failed(title.into()),
                Kind::Done | Kind::Info => Status::Done(title.into()),
            });
        } else {
            // What was being done is over: the launcher must not open on it.
            self.launcher.status = None;
        }
        if !open || !body.is_empty() {
            self.state.notice = Some(Notice {
                kind,
                title: title.into(),
                body: body.into(),
                at: Instant::now(),
            });
        }
        self.mark_all_dirty();
    }

    /// A low-priority one-shot timer runs after native popup input has been
    /// dispatched; the selection click must not dismiss the newly opened panel.
    pub(super) fn defer_wallpaper_gallery(&self) {
        // SAFETY: A timer on the shell's own control window.
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::SetTimer(
                Some(self.control), super::TIMER_WALLPAPER_GALLERY, 1, None,
            );
        }
    }

    /// Opens the launcher with `command` typed after its prefix.
    pub(super) fn open_launcher_at(&mut self, command: &str) {
        if !self.screens.iter().any(|s| s.launcher.wanted)
            && let Some(i) = self.pointer_screen()
        {
            self.open_keyboard_drawer(i, true);
        }
        self.launcher.clear();
        self.launcher.query = format!("{}{command}", self.config.launcher.action_prefix);
        self.refresh_launcher();
    }

    /// The launcher's rows again, and the pictures they need.
    pub(super) fn refresh_launcher(&mut self) {
        self.launcher.refresh(&self.state.apps, &self.config);
        self.request_wall_thumbs();
        self.request_visible_icons();
        self.mark_all_dirty();
    }

    /// Reads the pictures of the wallpapers near the ones shown, on a
    /// worker, a few at a time.
    pub(super) fn request_wall_thumbs(&mut self) {
        let Some(gallery) = &mut self.launcher.gallery else {
            return;
        };
        let wanted = gallery.wanted(&self.launcher.items, self.launcher.first);
        if wanted.is_empty() {
            return;
        }
        let tx = self.work_tx.clone();
        let control = self.control.0 as isize;
        let side = 320;
        let _ = thread::Builder::new()
            .name("wallpaper-thumbs".into())
            .spawn(move || {
                // SAFETY: COM for this worker thread only.
                let _com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
                    .is_ok().then(|| super::WallpaperCom);
                for path in wanted {
                    let image = wallpaper::preview(&path, side);
                    let _ = tx.send(Work::WallThumb(path, image));
                    wake(control);
                }
            });
    }

    /// The file the colours and the glass are made from: the picture being
    /// set, else what is seen.
    pub(super) fn wallpaper_files(&self) -> impl FnOnce() -> Vec<PathBuf> + Send + 'static {
        let setting = self.wall_setting.clone();
        let own = wallpaper::uses_shell_wallpaper(self.config.desktop.enabled, self.config.desktop.wallpaper);
        let selected = PathBuf::from(&self.config.desktop.wallpaper_path);
        let engine_preview = self.external_wallpaper.as_ref().is_some_and(|provider| provider.engine_folder.is_some());
        move || {
            // Never use a saved Mewon's image or an inactive provider's last
            // preview as the source of the native Windows wallpaper.
            if own {
                if let Some(path) = setting.filter(|path| path.is_file()) { return vec![path]; }
                if selected.is_file() { return vec![selected]; }
            }
            [engine_preview.then(wallpaper::engine).flatten(), wallpaper::current()].into_iter().flatten().collect()
        }
    }

    /// The legacy optional desktop sample never reads an external renderer.
    pub(super) fn samples_screen(&self) -> bool {
        self.config.desktop.sample_screen
            && !self.state.engine
            && !wallpaper::uses_shell_wallpaper(self.config.desktop.enabled, self.config.desktop.wallpaper)
            && self.wall_setting.is_none()
    }

    /// Puts a static picture on the desktop.
    pub(super) fn set_wallpaper(&mut self, path: PathBuf) {
        let failed = word("wall_failed");
        if media(&path).is_none() {
            return self.tell(Kind::Failed, failed, word("wall_unsupported_body"));
        }
        if !path.is_file() {
            return self.tell(Kind::Failed, failed, word("wall_missing_body"));
        }
        // A choice explicitly activates Mewon's image, including when an external
        // wallpaper is running. Do not change the actual Windows desktop.
        match norbanner_config::patch(&self.config_path, serde_json::json!({
            "desktop": { "wallpaper": true, "wallpaperPath": path.to_string_lossy() }
        })) {
            Ok(_) => {
                self.reload_config();
                if let Some(gallery) = &mut self.launcher.gallery { gallery.applied(&path); }
                self.tell(Kind::Done, word("wall_applied"), "");
            }
            Err(error) => {
                norbanner_shell::log::line(&format!("could not save wallpaper choice: {error}"));
                self.tell(Kind::Failed, failed, "");
            }
        }
    }

    /// Same preference as the Settings toggle; preserve the chosen file and
    /// leave Windows or an external wallpaper provider completely untouched.
    pub(super) fn clear_own_wallpaper(&mut self) {
        match norbanner_config::patch(&self.config_path, serde_json::json!({
            "desktop": { "wallpaper": false }
        })) {
            Ok(_) => self.reload_config(),
            Err(error) => {
                norbanner_shell::log::line(&format!("could not clear wallpaper choice: {error}"));
                self.tell(Kind::Failed, word("wall_failed"), "");
            }
        }
    }

    /// Windows answered: the static picture is set.
    pub(super) fn wallpaper_set(&mut self, path: &Path, ok: bool) {
        if self.wall_setting.as_deref() != Some(path) {
            // Another one was chosen since.
            return;
        }
        self.wall_setting = None;
        if !ok {
            self.read_wallpaper();
            return self.tell(Kind::Failed, word("wall_failed"), "");
        }
        self.wallpaper_stamp = super::wallpaper_stamp();
        if let Some(gallery) = &mut self.launcher.gallery {
            gallery.applied(path);
        }
        self.tell(Kind::Done, word("wall_applied"), "");
    }

    pub(super) fn pick_wallpaper_sources(&mut self, pick: WallpaperPick) {
        if self.wallpaper_picker.is_some() {
            return;
        }
        self.wallpaper_picker = Some((
            self.launcher.query.clone(),
            self.launcher.gallery.as_ref().is_some_and(|g| g.managing),
            self.launcher.selected,
            self.launcher.first,
        ));
        self.close_keyboard_drawers();
        for screen in &mut self.screens {
            screen.launcher.close_now();
            screen.update_transparency(None);
        }
        let tx = self.work_tx.clone();
        let control = self.control.0 as isize;
        let title = word(match pick {
            WallpaperPick::Folders => "wall_choose_folder",
            WallpaperPick::Files => "wall_library",
        }).to_owned();
        let started = thread::Builder::new().name("wallpaper-picker".into()).spawn(move || {
            // SAFETY: only this thread creates and uses the shell dialog.
            let com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
                .is_ok().then(|| super::WallpaperCom);
            let paths = com.and_then(|_guard| crate::picker::wallpapers(pick, &title).ok());
            let _ = tx.send(Work::WallpaperPicked(pick, paths));
            wake(control);
        });
        if started.is_err() {
            self.wallpaper_picked(pick, None);
        }
    }

    pub(super) fn wallpaper_picked(&mut self, pick: WallpaperPick, result: Option<Vec<String>>) {
        let Some((query, managing, selected, first)) = self.wallpaper_picker.take() else { return };
        let failed = result.is_none();
        let picked = result.unwrap_or_default();
        let folder = pick == WallpaperPick::Folders;
        let added = !picked.is_empty();
        if added {
            self.save_config(|c| add_sources(&mut c.paths, folder, &picked));
        }
        // Build the right tab before requesting thumbnails. Cancellation
        // should never start decoding previews for the opposite tab.
        if let Some(i) = self.pointer_screen() {
            self.open_keyboard_drawer(i, true);
            let mut gallery = crate::modules::gallery::Gallery::open(&self.config);
            if added {
                self.launcher.query = format!("{}wallpaper ", self.config.launcher.action_prefix);
            } else {
                self.launcher.query = query;
                self.launcher.selected = selected;
                self.launcher.first = first;
                gallery.managing = managing;
            }
            self.launcher.gallery = Some(gallery);
            self.refresh_launcher();
        }
        if failed {
            self.tell(Kind::Failed, word("wall_pick_error"), "");
        }
    }

    /// Cycle the same deduplicated library used by the picker.
    pub(super) fn next_wallpaper(&mut self) {
        let (_, files) = crate::modules::gallery::complete_library(&self.config);
        let now = self.wall_setting.clone().or_else(|| {
            (!self.config.desktop.wallpaper_path.is_empty()).then(|| PathBuf::from(&self.config.desktop.wallpaper_path))
        });
        match next_after(&files, now.as_deref()) {
            Some(path) => self.set_wallpaper(path.to_path_buf()),
            // Nothing to go to: the gallery says what is missing.
            None => self.open_launcher_at("wallpaper "),
        }
    }

}

/// The file after `now` in `files`, round again after the last; the first
/// when `now` is not among them. `None` when there is no other.
fn next_after<'a>(files: &'a [PathBuf], now: Option<&Path>) -> Option<&'a Path> {
    let at = now.and_then(|now| {
        files
            .iter()
            .position(|f| f.as_os_str().eq_ignore_ascii_case(now.as_os_str()))
    });
    match at {
        Some(_) if files.len() < 2 => None,
        Some(at) => files.get((at + 1) % files.len()),
        None => files.first(),
    }
    .map(PathBuf::as_path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_next_wallpaper_goes_round() {
        let files = ["C:/w/a.png", "C:/w/b.jpg", "C:/w/c.bmp"].map(PathBuf::from);
        let next = |now: &str| next_after(&files, Some(Path::new(now)));
        assert_eq!(next("c:/W/A.png"), Some(files[1].as_path()));
        assert_eq!(next("C:/w/c.bmp"), Some(files[0].as_path()));
        assert_eq!(next("C:/elsewhere.png"), Some(files[0].as_path()));
        assert_eq!(next_after(&files, None), Some(files[0].as_path()));
        assert_eq!(next_after(&files[..1], Some(&files[0])), None);
        assert_eq!(next_after(&[], None), None);
    }
}
