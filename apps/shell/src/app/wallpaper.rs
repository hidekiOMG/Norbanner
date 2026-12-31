//! What is on the desktop. One wallpaper shows at a time: Wallpaper
//! Engine's while it has one, else the animated one (a GIF or a video the
//! shell plays), else the picture set in Windows. Setting one takes the
//! other off, and a notice says what was replaced or why it could not be.

use std::{
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

use norbanner_shell::wallpaper::{self, Media, media};
use windows::Win32::{
    System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx},
};

use super::{App, Work, wake, wallpaper_proxy::{Choice, Notice as ProxyNotice}};
use crate::{
    live_wallpaper::Live,
    picker::WallpaperPick,
    modules::{
        launcher::Status,
        notice::{Kind, Notice},
    },
    strings::word,
};

/// How long the animated wallpaper waits for the picture that replaces it
/// to be read, so nothing else shows in between.
const HANDOVER: Duration = Duration::from_secs(3);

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
        if !self.config.launcher.enabled {
            return;
        }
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
        let side = if self.config.desktop.live_wallpaper_quality == norbanner_config::LiveWallpaperQuality::Performance { 224 } else { 320 };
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
        let live = self.live_path().to_string();
        move || setting.map_or_else(|| wallpaper::visible(&live), |path| vec![path])
    }

    /// Whether the colours and the glass come from a picture of the screen:
    /// a wallpaper program draws what no file has.
    pub(super) fn samples_screen(&self) -> bool {
        self.config.desktop.sample_screen
            && !self.config.desktop.wallpaper
            && self.wall_setting.is_none()
            && self.live_path().is_empty()
    }

    /// The animated wallpaper, if one can show: it needs Norbanner's
    /// desktop.
    fn live_path(&self) -> &str {
        if self.config.desktop.enabled {
            &self.config.desktop.live_wallpaper
        } else {
            ""
        }
    }

    /// Puts `path` on the desktop: a picture through Windows, a GIF or a
    /// video played by the shell.
    pub(super) fn set_wallpaper(&mut self, path: PathBuf) {
        let failed = word("wall_failed");
        let Some(kind) = media(&path) else {
            return self.tell(Kind::Failed, failed, word("wall_unsupported_body"));
        };
        if !path.is_file() {
            return self.tell(Kind::Failed, failed, word("wall_missing_body"));
        }
        if wallpaper::engine_showing().is_some() {
            return self.tell(Kind::Failed, word("wall_engine"), word("wall_engine_body"));
        }
        if kind.moves() && self.config.desktop.enabled {
            return self.play_wallpaper(&path);
        }
        if kind == Media::Video {
            return self.tell(Kind::Failed, failed, word("wall_needs_desktop"));
        }
        self.launcher
            .set_status(Status::Working(word("wall_applying").into()));
        // Windows takes its time: the new picture is already being read for
        // the desktop meanwhile.
        self.wall_setting = Some(path.clone());
        self.read_wallpaper();
        let tx = self.work_tx.clone();
        let control = self.control.0 as isize;
        let _ = thread::Builder::new()
            .name("set-wallpaper".into())
            .spawn(move || {
                // SAFETY: COM for this worker thread only, balanced on exit.
                let _com = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }
                    .is_ok().then(|| super::WallpaperCom);
                let result = wallpaper::set(&path);
                if let Err(error) = &result {
                    norbanner_shell::log::line(&format!("could not set the wallpaper: {error}"));
                }
                let _ = tx.send(Work::WallpaperSet(path, result.is_ok()));
                wake(control);
            });
    }

    /// Windows answered: the picture is set, and an animated wallpaper
    /// makes way for it.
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
        let live = !self.config.desktop.live_wallpaper.is_empty();
        if live {
            self.save_live(String::new());
            // Cancel an in-flight optimized copy now, not on the next desktop
            // tick. sync_live keeps the prior frame during a pending handover.
            self.sync_live();
        }
        self.tell(
            Kind::Done,
            word("wall_applied"),
            if live { word("wall_took_live_off") } else { "" },
        );
    }

    /// Plays a GIF or a video as the wallpaper.
    fn play_wallpaper(&mut self, path: &Path) {
        // A picture on its way to Windows loses to what was chosen last.
        self.wall_setting = None;
        let first = self.config.desktop.live_wallpaper.is_empty();
        self.save_live(path.to_string_lossy().into_owned());
        if let Some(gallery) = &mut self.launcher.gallery {
            gallery.applied(path);
        }
        // Its still shows, and gives the colours, until the first frame.
        self.read_wallpaper();
        self.sync_live();
        // Optimized videos announce preparation/completion themselves.
        if self.live.is_some() {
            self.tell(
                Kind::Done,
                word("wall_live_on"),
                if first { word("wall_live_on_body") } else { "" },
            );
        }
    }

    /// Takes the animated wallpaper off: Windows' shows again.
    pub(super) fn stop_live_wallpaper(&mut self) {
        if self.config.desktop.live_wallpaper.is_empty() {
            return;
        }
        self.save_live(String::new());
        if let Some(gallery) = &mut self.launcher.gallery {
            gallery.stopped();
        }
        self.read_wallpaper();
        self.sync_live();
        self.tell(
            Kind::Done,
            word("wall_live_off"),
            word("wall_live_off_body"),
        );
    }

    /// The animated wallpaper cannot go on: says why, and Windows' comes
    /// back.
    fn live_failed(&mut self, why: &str) {
        self.discard_failed_live();
        self.tell(Kind::Failed, word("wall_live_failed"), word(why));
    }

    /// Recover to the Windows still when the selected video cannot be prepared
    /// or played. A late error must not erase a newer choice made in Settings.
    fn discard_failed_live(&mut self) {
        self.drop_live_decoder();
        self.live_proxy.clear();
        let failed = std::mem::take(&mut self.config.desktop.live_wallpaper);
        let quality = self.config.desktop.live_wallpaper_quality;
        if !failed.is_empty() {
            if let Err(error) = norbanner_config::update(&self.config_path, |mut saved| {
                clear_failed_selection(&mut saved, &failed, quality);
                saved
            }) {
                norbanner_shell::log::line(&format!("could not clear failed live wallpaper: {error}"));
            }
        }
        if let Some(gallery) = &mut self.launcher.gallery {
            gallery.stopped();
        }
        self.state.live = false;
        self.read_wallpaper();
        self.mark_all_dirty();
    }

    fn save_live(&mut self, path: String) {
        self.config.desktop.live_wallpaper.clone_from(&path);
        self.save_config(|c| c.desktop.live_wallpaper = path);
    }

    pub(super) fn pick_wallpaper_sources(&mut self, pick: WallpaperPick) {
        if self.wallpaper_picker.is_some() {
            return;
        }
        self.wallpaper_picker = Some((
            self.launcher.query.clone(),
            self.launcher.gallery.as_ref().is_some_and(|g| g.animated),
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
            WallpaperPick::PlayVideo => "live_wallpaper",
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
        let Some((query, animated, managing, selected, first)) = self.wallpaper_picker.take() else { return };
        let failed = result.is_none();
        let picked = result.unwrap_or_default();
        if pick == WallpaperPick::PlayVideo {
            if let Some(path) = picked.first() {
                self.set_wallpaper(PathBuf::from(path));
            } else if failed {
                self.tell(Kind::Failed, word("wall_pick_error"), "");
            }
            return;
        }
        let folder = pick == WallpaperPick::Folders;
        let added = !picked.is_empty();
        if added {
            self.save_config(|c| add_sources(&mut c.paths, folder, &picked));
        }
        // Build the right tab before requesting thumbnails. Cancellation
        // should never start decoding previews for the opposite tab.
        if self.config.launcher.enabled && let Some(i) = self.pointer_screen() {
            self.open_keyboard_drawer(i, true);
            let mut gallery = crate::modules::gallery::Gallery::open(&self.config);
            if added {
                self.launcher.query = format!("{}wallpaper ", self.config.launcher.action_prefix);
                gallery.animated = gallery.tab_for_sources(folder, &picked, animated);
            } else {
                self.launcher.query = query;
                self.launcher.selected = selected;
                self.launcher.first = first;
                gallery.animated = animated;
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
        let (_, files) = crate::modules::gallery::library(&self.config);
        let now = self.wall_setting.clone().or_else(|| {
            if self.config.desktop.live_wallpaper.is_empty() {
                wallpaper::current()
            } else {
                Some(PathBuf::from(&self.config.desktop.live_wallpaper))
            }
        });
        match next_after(&files, now.as_deref()) {
            Some(path) => self.set_wallpaper(path.to_path_buf()),
            // Nothing to go to: the gallery says what is missing.
            None => self.open_launcher_at("wallpaper "),
        }
    }

    fn proxy_notice(&mut self) {
        if let Some(notice) = self.live_proxy.take_notice() {
            if matches!(notice, ProxyNotice::Ready | ProxyNotice::Failed | ProxyNotice::TooHeavy) {
                // The transcoder has finished; release its unused allocations
                // before opening the new decoder, not only after panel closure.
                if self.live.is_none() {
                    self.gpu.rest();
                }
                norbanner_shell::power::release_heap();
            }
            let (kind, title, body) = match notice {
                ProxyNotice::Preparing => (Kind::Info, "wall_proxy_preparing", "wall_proxy_preparing_body"),
                ProxyNotice::Ready => (Kind::Done, "wall_proxy_ready", "wall_proxy_ready_body"),
                ProxyNotice::Failed => (Kind::Failed, "wall_proxy_failed", "wall_proxy_failed_body"),
                ProxyNotice::TooHeavy => (Kind::Failed, "wall_proxy_heavy", "wall_proxy_heavy_body"),
            };
            self.tell(kind, word(title), word(body));
        }
    }

    fn drop_live_decoder(&mut self) {
        if let Some(live) = self.live.take() {
            log_wallpaper_memory("before decoder shutdown");
            drop(live);
            self.state.live = false;
            self.gpu.rest();
            norbanner_shell::power::release_heap();
            log_wallpaper_memory("after decoder shutdown");
            self.wallpaper_cleanup_at = Some(Instant::now() + WALLPAPER_CLEANUP_DELAY);
            self.mark_desks_dirty();
        }
    }

    /// The decoder and optional transcode worker may retire asynchronously.
    /// Give the graphics driver, preview worker and COM servers time to release
    /// references, then reclaim caches once with the static desktop stable.
    pub(super) fn retire_wallpaper_if_idle(&mut self, now: Instant, panel_open: bool) {
        let busy = panel_open || self.live.is_some() || self.live_proxy.is_preparing()
            || self.wall_reading.is_some_and(|since| now.saturating_duration_since(since) < HANDOVER);
        if !wallpaper_retire_due(self.wallpaper_cleanup_at, now, busy) {
            return;
        }
        self.wallpaper_cleanup_at = None;
        log_wallpaper_memory("before idle resource release");
        self.drop_old_wallpaper();
        self.gpu.retire_wallpaper_resources();
        // SAFETY: Called on the initialized UI COM apartment after the video
        // and its preparation worker exit. Only servers reporting themselves
        // unused can be unloaded; no DLL is forcibly unloaded.
        unsafe { windows::Win32::System::Com::CoFreeUnusedLibraries(); }
        norbanner_shell::power::release_heap();
        log_wallpaper_memory("after idle resource release");
    }

    /// Keep the original selection in the config. Only the actual playback
    /// path may be a finished optimized copy; no decoder runs while it is prepared.
    pub(super) fn sync_live(&mut self) {
        let path = self.live_path().to_string();
        if path.is_empty() {
            if self.live_proxy.is_preparing() && self.wallpaper_cleanup_at.is_none() {
                self.wallpaper_cleanup_at = Some(Instant::now() + WALLPAPER_CLEANUP_DELAY);
            }
            self.live_proxy.clear();
            let waits = self.wall_reading.is_some_and(|since| since.elapsed() < HANDOVER)
                && self.config.desktop.wallpaper;
            if !waits {
                self.drop_live_decoder();
            }
            return;
        }
        if self.state.engine || self.desks.is_empty() {
            self.live_proxy.clear();
            self.drop_live_decoder();
            return;
        }
        let source = Path::new(&path);
        if !source.is_file() {
            self.drop_live_decoder();
            return self.live_failed("wall_live_gone_body");
        }
        let covered = self.desks.iter().all(|d| d.covered && !d.raised());
        let side = self.desks.iter()
            .map(|d| (d.rect.right - d.rect.left).max(d.rect.bottom - d.rect.top))
            .max().unwrap_or(1920).max(2) as u32;
        let choice = self.live_proxy.choose(source, self.config.desktop.live_wallpaper_quality, side, !covered);
        self.proxy_notice();
        let actual = match choice {
            Choice::Ready(path) => path,
            Choice::Pending => {
                self.drop_live_decoder();
                return;
            }
            Choice::Failed => {
                self.discard_failed_live();
                return;
            }
        };
        let optimized = actual.as_path() != source;
        if self.live.as_ref().is_some_and(|l| l.path() != actual.as_path()) {
            self.drop_live_decoder();
        }
        if self.live.is_none() && covered {
            return;
        }
        if self.live.is_none() {
            self.live = Live::open(&actual.to_string_lossy(), side, &self.gpu);
            if self.live.is_none() {
                if optimized {
                    self.live_proxy.fail_output(&actual);
                    self.proxy_notice();
                    self.discard_failed_live();
                    return;
                }
                return self.live_failed("wall_live_failed_body");
            }
        }
        if self.live.as_ref().is_some_and(Live::failed) {
            self.drop_live_decoder();
            if optimized {
                self.live_proxy.fail_output(&actual);
                self.proxy_notice();
                self.discard_failed_live();
                return;
            }
            return self.live_failed("wall_live_failed_body");
        }
        if let Some(live) = self.live.as_mut() {
            // A new video must not trigger the old video's full cache retirement.
            self.wallpaper_cleanup_at = None;
            if live.set_paused(covered) {
                // The video decoder is now gone. Release only unused graphics
                // caches and free heap allocations, not the retained last frame.
                self.gpu.rest();
                norbanner_shell::power::release_heap();
            }
        }
    }

    /// The animated wallpaper's newest frame, once for every layer. Whether
    /// the picture changed.
    pub(super) fn advance_live(&mut self, now: Instant) -> bool {
        let Some(live) = self.live.as_mut() else {
            return false;
        };
        let changed = live.advance(&self.gpu, now);
        self.state.live = live.shown();
        changed
    }
}

const WALLPAPER_CLEANUP_DELAY: Duration = Duration::from_secs(12);

fn wallpaper_retire_due(at: Option<Instant>, now: Instant, busy: bool) -> bool {
    !busy && at.is_some_and(|at| now >= at)
}

/// Diagnostic only: report working set AND actual private committed bytes.
/// Do not empty the working set just to make Task Manager show a smaller number.
fn log_wallpaper_memory(stage: &str) {
    use windows::Win32::System::{
        ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS_EX},
        Threading::GetCurrentProcess,
    };
    let mut counters = PROCESS_MEMORY_COUNTERS_EX::default();
    counters.cb = std::mem::size_of_val(&counters) as u32;
    let size = counters.cb;
    // SAFETY: The extended structure's size is supplied and belongs to this process.
    if unsafe { GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut counters).cast(), size) }.is_ok() {
        norbanner_shell::log::line(&format!(
            "wallpaper memory {stage}: working_set={} MiB, private={} MiB",
            counters.WorkingSetSize / (1024 * 1024), counters.PrivateUsage / (1024 * 1024)
        ));
    }
}

/// A late failure may only clear the exact selection and quality it belongs to.
fn clear_failed_selection(config: &mut norbanner_config::Config, failed: &str, quality: norbanner_config::LiveWallpaperQuality) {
    if config.desktop.live_wallpaper == failed && config.desktop.live_wallpaper_quality == quality {
        config.desktop.live_wallpaper.clear();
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
    fn wallpaper_proxy_retirement_waits_for_idle_and_delay() {
        let now = Instant::now();
        let due = now + WALLPAPER_CLEANUP_DELAY;
        assert!(!wallpaper_retire_due(None, due, false));
        assert!(!wallpaper_retire_due(Some(due), now, false));
        assert!(!wallpaper_retire_due(Some(due), due, true));
        assert!(wallpaper_retire_due(Some(due), due, false));
    }

    #[test]
    fn wallpaper_proxy_recovery_does_not_erase_a_newer_selection() {
        use norbanner_config::{Config, LiveWallpaperQuality::*};
        let mut config = Config::default();
        config.desktop.live_wallpaper = "new.mp4".into();
        config.desktop.live_wallpaper_quality = Balanced;
        clear_failed_selection(&mut config, "old.mp4", Balanced);
        assert_eq!(config.desktop.live_wallpaper, "new.mp4");
        clear_failed_selection(&mut config, "new.mp4", Performance);
        assert_eq!(config.desktop.live_wallpaper, "new.mp4");
        clear_failed_selection(&mut config, "new.mp4", Balanced);
        assert!(config.desktop.live_wallpaper.is_empty());
    }

    #[test]
    fn the_next_wallpaper_goes_round() {
        let files = ["C:/w/a.png", "C:/w/b.mp4", "C:/w/c.gif"].map(PathBuf::from);
        let next = |now: &str| next_after(&files, Some(Path::new(now)));
        assert_eq!(next("c:/W/A.png"), Some(files[1].as_path()));
        assert_eq!(next("C:/w/c.gif"), Some(files[0].as_path()));
        assert_eq!(next("C:/elsewhere.png"), Some(files[0].as_path()));
        assert_eq!(next_after(&files, None), Some(files[0].as_path()));
        assert_eq!(next_after(&files[..1], Some(&files[0])), None);
        assert_eq!(next_after(&[], None), None);
    }
}
