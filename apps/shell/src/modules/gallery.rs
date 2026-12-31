//! The launcher's wallpaper gallery (`>wallpaper `): the pictures, GIFs and
//! videos of the wallpapers folder as a grid of cards. Arrows select;
//! the wheel moves the viewport independently. Pictures are read as their rows come
//! near and let go once they are far, so a folder of hundreds costs no more
//! than one of ten.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::Arc,
    time::Instant,
};

use norbanner_config::{Config, GalleryStyle};
use norbanner_core::{fuzzy, geom::Rect};
use norbanner_shell::{
    icons::IconImage,
    wallpaper::{self, Folder, Media, media},
};

use super::launcher::{Item, Kind, LauncherState};
use crate::{
    actions::{Action, WallpaperLibraryEdit},
    icons,
    render::paint::{TextStyle, forget_image},
    state,
    strings::{text, word},
    ui::Ui,
};

pub const COLUMNS: usize = 4;
pub const ROWS: usize = 3;
pub const SOURCE_ROWS: usize = 7;
const SHOWN: usize = COLUMNS * ROWS;
/// Rows over and under the ones shown whose pictures are read ahead.
const AHEAD: usize = 2;
/// Rows past which pictures are let go.
const KEPT: usize = 6;

/// A card's picture.
enum Thumb {
    Loading,
    Ready(Arc<IconImage>),
    Failed,
}

pub struct Gallery {
    /// Where the wallpapers come from, and the setting it was read from.
    pub folder: Folder,
    configured: norbanner_config::Paths,
    pub animated: bool,
    pub managing: bool,
    files: Vec<PathBuf>,
    /// The wallpaper on the desktop now, marked in the grid.
    pub current: Option<PathBuf>,
    /// An animated wallpaper plays: setting a picture takes it off.
    live: bool,
    thumbs: HashMap<PathBuf, Thumb>,
    selected_changed: Option<Instant>,
}

impl Drop for Gallery {
    fn drop(&mut self) {
        for path in self.thumbs.keys() {
            forget_image(thumb_key(path));
        }
    }
}

fn thumb_key(path: &Path) -> u64 {
    state::image_key(&format!("wallpaper-preview:{}", path.display()))
}

fn same_file(a: &Path, b: &Path) -> bool {
    a.as_os_str().eq_ignore_ascii_case(b.as_os_str())
}

pub fn path_key(p: &str) -> String {
    p.replace('/', "\\").trim_end_matches('\\').to_lowercase()
}

/// Resolve the legacy default only until the user removes it.
pub fn primary_folder(paths: &norbanner_config::Paths) -> Folder {
    if paths.wallpaper_dir.is_empty() && paths.wallpaper_default_disabled {
        Folder::None
    } else {
        wallpaper::folder(&paths.wallpaper_dir)
    }
}

/// Collect paths only. Hidden entries stay off both tabs and next-wallpaper.
pub fn library(config: &Config) -> (Folder, Vec<PathBuf>) {
    let paths = &config.paths;
    let folder = primary_folder(paths);
    let mut files = folder.path().map(wallpaper::list).unwrap_or_default();
    for dir in &paths.wallpaper_dirs {
        files.extend(wallpaper::list(Path::new(dir)));
    }
    files.extend(paths.wallpaper_files.iter().map(PathBuf::from)
        .filter(|p| media(p).is_some()));
    let mut seen = std::collections::HashSet::new();
    let hidden: std::collections::HashSet<_> = paths.wallpaper_hidden.iter().map(|p| path_key(p)).collect();
    files.retain(|p| {
        let key = path_key(&p.to_string_lossy());
        !hidden.contains(&key) && p.is_file() && seen.insert(key)
    });
    (folder, files)
}

/// These commands change only library references; never filesystem media.
pub fn edit_sources(paths: &mut norbanner_config::Paths, edit: &WallpaperLibraryEdit) {
    use WallpaperLibraryEdit::*;
    match edit {
        DefaultFolder(on) => {
            if paths.wallpaper_dir.is_empty() {
                paths.wallpaper_default_disabled = !on;
            }
        }
        RemoveFolder(path) => {
            let key = path_key(path);
            if path_key(&paths.wallpaper_dir) == key {
                paths.wallpaper_dir.clear();
                if !paths.wallpaper_dirs.is_empty() {
                    paths.wallpaper_dir = paths.wallpaper_dirs.remove(0);
                } else {
                    paths.wallpaper_default_disabled = true;
                }
            }
            paths.wallpaper_dirs.retain(|p| path_key(p) != key);
        }
        RemoveFile(path) => {
            let key = path_key(path);
            paths.wallpaper_files.retain(|p| path_key(p) != key);
        }
        Hide(path) => {
            let key = path_key(path);
            if !paths.wallpaper_hidden.iter().any(|p| path_key(p) == key) {
                paths.wallpaper_hidden.push(path.clone());
            }
        }
        Restore(path) => {
            let key = path_key(path);
            paths.wallpaper_hidden.retain(|p| path_key(p) != key);
        }
    }
    // Do not keep names of hidden media from removed sources. Independently
    // registered files, including those in another source, stay registered.
    if matches!(edit, RemoveFolder(_) | RemoveFile(_) | DefaultFolder(false)) {
        let mut folders = paths.wallpaper_dirs.clone();
        if let Some(path) = primary_folder(paths).path() {
            folders.push(path.to_string_lossy().into_owned());
        } else if !paths.wallpaper_dir.is_empty() {
            folders.push(paths.wallpaper_dir.clone());
        }
        let files: std::collections::HashSet<_> = paths.wallpaper_files.iter().map(|p| path_key(p)).collect();
        let folders: std::collections::HashSet<_> = folders.iter().map(|p| path_key(p)).collect();
        paths.wallpaper_hidden.retain(|p| {
            files.contains(&path_key(p)) ||
            Path::new(p).parent().is_some_and(|parent| folders.contains(&path_key(&parent.to_string_lossy())))
        });
    }
}

fn initial_tab(files: &[PathBuf], live: bool) -> bool {
    let has = |moves| files.iter().any(|p| media(p).is_some_and(|m| m.moves() == moves));
    has(true) && (live || !has(false))
}

impl Gallery {
    /// Lists the wallpapers folder of `config`.
    pub fn open(config: &Config) -> Self {
        let (folder, files) = library(config);
        let live = &config.desktop.live_wallpaper;
        Self {
            folder,
            configured: config.paths.clone(),
            animated: initial_tab(&files, !live.is_empty()),
            managing: false,
            files,
            current: if live.is_empty() {
                wallpaper::current()
            } else {
                Some(PathBuf::from(live))
            },
            live: !live.is_empty(),
            thumbs: HashMap::new(),
            selected_changed: None,
        }
    }

    /// Prefer the user's tab in mixed imports, and switch when necessary.
    pub fn tab_for_sources(&self, folder: bool, picked: &[String], preferred: bool) -> bool {
        let keys: std::collections::HashSet<_> = picked.iter().map(|s| s.to_lowercase()).collect();
        let mut available = [false; 2];
        for path in &self.files {
            let key = if folder { path.parent() } else { Some(path.as_path()) };
            if let Some(key) = key && keys.contains(&key.to_string_lossy().to_lowercase())
                && let Some(kind) = media(path)
            {
                available[kind.moves() as usize] = true;
            }
        }
        match available {
            [true, false] => false,
            [false, true] => true,
            _ => preferred,
        }
    }

    /// Whether it was listed from the folder `config` names now.
    pub fn is_of(&self, config: &Config) -> bool {
        self.configured == config.paths
    }

    /// `path` is on the desktop now.
    pub fn applied(&mut self, path: &Path) {
        self.live = media(path).is_some_and(Media::moves);
        self.current = Some(path.to_path_buf());
    }

    /// A failed animated selection is no longer the current wallpaper.
    pub fn stopped(&mut self) {
        self.live = false;
        self.current = wallpaper::current();
    }

    /// Keep both source buttons available even when a tab is empty.
    pub fn items(&self, filter: &str) -> Vec<Item> {
        if self.managing {
            return self.source_items(filter);
        }
        let query = fuzzy::fold(filter.trim());
        self.files
            .iter()
            .filter_map(|path| {
                if media(path)?.moves() != self.animated {
                    return None;
                }
                let name = path.file_stem()?.to_string_lossy().to_string();
                fuzzy::score(&query, &fuzzy::fold(&name))?;
                Some(Item {
                    kind: Kind::Run(Action::SetWallpaper(path.clone())),
                    title: name,
                    subtitle: String::new(),
                    glyph: icons::IMAGE,
                    tag: "",
                    group: 0,
                })
            })
            .collect()
    }

    fn source_items(&self, filter: &str) -> Vec<Item> {
        use WallpaperLibraryEdit::*;
        let query = fuzzy::fold(filter.trim());
        let p = &self.configured;
        let mut rows = Vec::new();
        let mut add = |label: &str, path: &str, glyph, edit| {
            let name = Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned())
                .filter(|n| !n.is_empty()).unwrap_or_else(|| label.to_owned());
            let detail = if path.is_empty() { label.to_owned() } else { format!("{label} · {path}") };
            if fuzzy::score(&query, &fuzzy::fold(&format!("{name} {detail}"))).is_some() {
                rows.push(Item { kind: Kind::Run(Action::EditWallpaperLibrary(edit)), title: name,
                    subtitle: detail, glyph, tag: "", group: 0 });
            }
        };
        if p.wallpaper_dir.is_empty() {
            let path = self.folder.path().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
            add(word("wall_default_folder"), &path, icons::FOLDER, DefaultFolder(p.wallpaper_default_disabled));
        } else {
            add(word("wall_source_folder"), &p.wallpaper_dir, icons::FOLDER, RemoveFolder(p.wallpaper_dir.clone()));
        }
        for path in &p.wallpaper_dirs {
            add(word("wall_source_folder"), path, icons::FOLDER, RemoveFolder(path.clone()));
        }
        for path in &p.wallpaper_files {
            add(word("wall_source_file"), path, icons::IMAGE, RemoveFile(path.clone()));
        }
        for path in &p.wallpaper_hidden {
            add(word("wall_source_hidden"), path, icons::IMAGE, Restore(path.clone()));
        }
        rows
    }

    /// Where among `items` the wallpaper set now is.
    pub fn current_index(&self, items: &[Item]) -> Option<usize> {
        let current = self.current.as_deref()?;
        items
            .iter()
            .position(|item| path_of(item).is_some_and(|path| same_file(path, current)))
    }

    /// What is wrong with the folder, if something is.
    fn notice(&self) -> Option<String> {
        if !self.files.is_empty() {
            return None;
        }
        match &self.folder {
            Folder::Missing(path) => {
                Some(word("wall_folder_missing").replace("{}", &path.to_string_lossy()))
            }
            Folder::None => Some(word("wall_folder_unset").into()),
            Folder::Chosen(path) | Folder::Pictures(path) if self.files.is_empty() => {
                Some(word("wall_folder_empty").replace("{}", &path.to_string_lossy()))
            }
            Folder::Pictures(_) => Some(word("wall_folder_unset").into()),
            Folder::Chosen(_) => None,
        }
    }

    /// The pictures to read now: those of the rows shown and the next ones,
    /// nearest first; they are marked as loading, and the far ones let go.
    /// None while the last ones asked for are still being read.
    pub fn wanted(&mut self, items: &[Item], first: usize) -> Vec<PathBuf> {
        if self.managing { return Vec::new(); }
        let keep = first.saturating_sub(KEPT * COLUMNS)..first + SHOWN + KEPT * COLUMNS;
        if self.thumbs.len() > keep.len() {
            let near: std::collections::HashSet<&Path> = items
                .iter()
                .skip(keep.start)
                .take(keep.len())
                .filter_map(path_of)
                .collect();
            self.thumbs.retain(|path, _| {
                let keep = near.contains(path.as_path());
                if !keep {
                    forget_image(thumb_key(path));
                }
                keep
            });
        }
        if self.thumbs.values().any(|t| matches!(t, Thumb::Loading)) {
            return Vec::new();
        }
        let from = first.saturating_sub(AHEAD * COLUMNS);
        let shown = first..first + SHOWN + AHEAD * COLUMNS;
        let wanted: Vec<PathBuf> = shown
            .chain(from..first)
            .filter_map(|index| items.get(index).and_then(path_of))
            .filter(|path| !self.thumbs.contains_key(*path))
            // A row at a time, so scrolling on is followed at once.
            .take(COLUMNS * 2)
            .map(Path::to_path_buf)
            .collect();
        for path in &wanted {
            self.thumbs.insert(path.clone(), Thumb::Loading);
        }
        wanted
    }

    /// A picture asked for with [`Self::wanted`]; one let go since is
    /// dropped.
    pub fn arrived(&mut self, path: &Path, image: Option<IconImage>) {
        if let Some(thumb) = self.thumbs.get_mut(path) {
            *thumb = image.map_or(Thumb::Failed, |image| Thumb::Ready(Arc::new(image)));
        }
    }

    /// The selection moved: the card grows again.
    pub fn touched(&mut self) {
        // The management list is static. It only needs one repaint when
        // the selection changes, never a card-growth animation.
        self.selected_changed = (!self.managing).then(Instant::now);
    }

    /// A wheel movement only pans the gallery; it never starts an animation.
    pub fn scrolled(&mut self) {
        self.selected_changed = None;
    }

    /// Whether the selected card is still growing.
    pub fn moving(&self, now: Instant) -> bool {
        !self.managing && self.selected_changed
            .is_some_and(|at| now.saturating_duration_since(at).as_secs_f32() < 0.25)
    }

    /// How much larger and higher the selected card shows.
    fn emphasis(&self, now: Instant, style: GalleryStyle, animation: bool) -> (f32, f32) {
        let (scale, lift) = match style {
            GalleryStyle::Minimal => (0.02, 0.0),
            GalleryStyle::Cinematic => (0.07, 3.0),
            GalleryStyle::Neon => (0.08, 2.0),
        };
        let t = match self.selected_changed {
            Some(changed) if animation => {
                let elapsed = now.saturating_duration_since(changed).as_secs_f32();
                1.0 - (1.0 - (elapsed / 0.2).clamp(0.0, 1.0)).powi(3)
            }
            _ => 1.0,
        };
        (1.0 + scale * t, lift * t)
    }
}

fn path_of(item: &Item) -> Option<&Path> {
    match &item.kind {
        Kind::Run(Action::SetWallpaper(path)) => Some(path),
        _ => None,
    }
}

/// The gallery's height for a launcher whose sizes are `d` times the
/// designed ones, without the search field and the account strip. Moving
/// the actions to their own footer keeps the former overall height.
pub fn height(d: f32) -> f32 {
    (HEADER + FOOTER + ROWS as f32 * (CARD_H + GAP)) * d
}

const HEADER: f32 = 42.0;
const FOOTER: f32 = 36.0;
const NOTE_H: f32 = 26.0;
const CARD_H: f32 = 112.0;
const GAP: f32 = 10.0;

fn grid_area(area: Rect, d: f32, has_note: bool) -> Rect {
    let header = (HEADER + if has_note { NOTE_H } else { 0.0 }) * d;
    Rect::new(area.x, area.y + header, area.w, area.h - header - FOOTER * d)
}

fn footer_area(area: Rect, d: f32) -> Rect {
    Rect::new(area.x, area.bottom() - FOOTER * d, area.w, FOOTER * d)
}

pub fn draw(ui: &mut Ui, area: Rect, d: f32, launcher: &LauncherState, gallery: &Gallery) {
    let t = *ui.t;
    let pal = *ui.pal;
    let note = gallery_note(ui, gallery);
    header(ui, Rect::new(area.x, area.y + 4.0 * d, area.w, 28.0 * d), d, launcher, gallery);
    if let Some((note, ink)) = &note {
        ui.p.text(
            note,
            Rect::new(area.x + 2.0*d, area.y + HEADER*d, area.w - 4.0*d, NOTE_H*d),
            TextStyle::new(t.font.small).weight(600.0),
            *ink,
        );
    }
    // The action bar stays visible even with no files or sources and is
    // outside the scrolling region.
    footer(ui, footer_area(area, d), d, gallery);
    let grid = grid_area(area, d, note.is_some());
    ui.scroll(grid, Action::LauncherSelect(usize::MAX));
    if gallery.managing {
        draw_sources(ui, grid, d, launcher);
        return;
    }
    if launcher.items.is_empty() {
        ui.p.text(
            text().no_results,
            Rect::new(grid.x, grid.y, grid.w, 44.0 * d),
            TextStyle::new(t.font.smaller).center(),
            pal.on_surface_variant,
        );
        return;
    }
    let gap = GAP * d;
    // Room on the right for the scroll mark; an important warning can
    // take one line without losing any of the three rows.
    let card_w = (grid.w - 10.0 * d - gap * (COLUMNS - 1) as f32) / COLUMNS as f32;
    let card_h = grid.h / ROWS as f32 - gap;
    let first = launcher.first;
    let mut chosen = None;
    for (place, index) in (first..launcher.items.len()).take(SHOWN).enumerate() {
        let card = Rect::new(
            grid.x + (place % COLUMNS) as f32 * (card_w + gap),
            grid.y + (place / COLUMNS) as f32 * (card_h + gap),
            card_w,
            card_h,
        );
        ui.click(card, Action::LauncherRun(index));
        if index == launcher.selected {
            // Last, over its neighbours: it grows past its place.
            chosen = Some((card, index));
        } else {
            draw_card(ui, card, d, gallery, &launcher.items[index], false);
        }
    }
    if let Some((card, index)) = chosen {
        draw_card(ui, card, d, gallery, &launcher.items[index], true);
    }
    super::launcher::scroll_mark(
        ui,
        grid,
        first / COLUMNS,
        ROWS,
        launcher.items.len().div_ceil(COLUMNS),
    );
}

/// Categories and count only. The stop button remains available when a
/// live wallpaper is playing; the import and manage actions are below.
fn header(ui: &mut Ui, r: Rect, d: f32, launcher: &LauncherState, gallery: &Gallery) {
    let t = *ui.t;
    let pal = *ui.pal;
    let style = TextStyle::new(t.font.small).weight(600.0);
    let gap = 4.0 * d;
    let cell = 114.0 * d;
    ui.p.rect(Rect::new(r.x, r.y, cell * 2.0 + gap, r.h), r.h / 2.0, pal.primary.with_alpha(0.10));
    for (i, (label, active, action)) in [
        ("wall_stills", !gallery.managing && !gallery.animated, Action::FilterWallpapers(false)),
        ("wall_motion", !gallery.managing && gallery.animated, Action::FilterWallpapers(true)),
    ].into_iter().enumerate() {
        let button = Rect::new(r.x + i as f32 * (cell + gap), r.y, cell, r.h);
        let ink = if active { pal.on_primary } else { pal.on_surface_variant };
        if active {
            ui.p.rect(button, r.h / 2.0, pal.primary);
        }
        ui.button(button, r.h / 2.0, ink, action);
        ui.p.text(word(label), button, style.center(), ink);
    }
    let count_key = match (gallery.managing, launcher.items.len()) {
        (true, 1) => "wall_source_count_one",
        (true, _) => "wall_source_count",
        (false, 1) => "wall_count_one",
        (false, _) => "wall_count",
    };
    let count = word(count_key).replace("{}", &launcher.items.len().to_string());
    let (cw, _) = ui.p.measure(&count, style);
    let count_r = Rect::new(r.right() - cw - 6.0 * d, r.y, cw + 4.0 * d, r.h);
    ui.p.text(&count, count_r, style, pal.on_surface_variant);
    if !gallery.managing && !ui.config.desktop.live_wallpaper.is_empty() {
        let label = word("wall_stop");
        let (w, _) = ui.p.measure(label, style);
        let stop = Rect::new(count_r.x - w - 24.0 * d, r.y, w + 16.0 * d, r.h);
        ui.p.rect(stop, r.h / 2.0, pal.primary.with_alpha(0.12));
        ui.button(stop, r.h / 2.0, pal.primary, Action::StopLiveWallpaper);
        ui.p.text(label, stop, style.center(), pal.primary);
    }
}

/// Only show useful notices, not a description of the selected tab.
fn gallery_note(ui: &Ui, gallery: &Gallery) -> Option<(String, norbanner_theme::Color)> {
    let pal = *ui.pal;
    if gallery.managing {
        Some((word("wall_source_hint").to_owned(), pal.on_surface_variant))
    } else if ui.state.engine {
        Some((word("wall_engine").to_owned(), pal.error))
    } else if gallery.animated && !ui.config.desktop.enabled {
        Some((word("wall_needs_desktop").to_owned(), pal.error))
    } else if let Some(problem) = gallery.notice() {
        Some((problem, pal.tertiary))
    } else if gallery.live && !gallery.animated {
        Some((word("wall_takes_live_off").to_owned(), pal.tertiary))
    } else {
        None
    }
}

/// The independent library actions, immediately above the account strip.
fn footer(ui: &mut Ui, r: Rect, d: f32, gallery: &Gallery) {
    let t = *ui.t;
    let p = *ui.pal;
    let style = TextStyle::new(t.font.small).weight(600.0);
    ui.p.rect(Rect::new(r.x, r.y, r.w, 1.0), 0.0, p.outline_variant.fade(0.45));
    let h = 30.0 * d;
    let y = r.y + (r.h - h) / 2.0;
    let label = word("wall_add");
    let (w, _) = ui.p.measure(label, style);
    let add = Rect::new(r.x, y, w + 66.0*d, h);
    ui.p.rect(add, h / 2.0, p.primary);
    ui.button(add, h / 2.0, p.on_primary, Action::OpenWallpaperAddMenu);
    ui.p.icon(icons::ADD, add.x + 16.0*d, add.center().1, 18.0*d, 1.0, p.on_primary);
    ui.p.text(label, Rect::new(add.x + 31.0*d, y, w + 4.0*d, h), style, p.on_primary);
    ui.p.text("▾", Rect::new(add.right() - 29.0*d, y, 20.0*d, h), style.center(), p.on_primary);

    let label = word("wall_manage");
    let (w, _) = ui.p.measure(label, style);
    let manage = Rect::new(r.right() - w - 46.0*d, y, w + 46.0*d, h);
    let ink = if gallery.managing { p.on_primary } else { p.on_surface };
    if gallery.managing {
        ui.p.rect(manage, h / 2.0, p.primary);
    }
    ui.button(manage, h / 2.0, ink, Action::ManageWallpaperSources(!gallery.managing));
    ui.p.icon(icons::FOLDER, manage.x + 17.0*d, manage.center().1, 18.0*d, 1.0, ink);
    ui.p.text(label, Rect::new(manage.x + 32.0*d, y, w + 4.0*d, h), style, ink);
}

/// Container roles in liquid glass are almost-white highlights, not an
/// actual background. Use the theme's real surface, tinted very gently.
fn source_row_fill(p: &norbanner_theme::Palette, selected: bool) -> norbanner_theme::Color {
    let (tint, opacity) = if selected { (0.13, 0.88) } else { (0.04, 0.75) };
    p.surface.mix(p.primary, tint).with_alpha(opacity)
}

fn draw_sources(ui: &mut Ui, area: Rect, d: f32, launcher: &LauncherState) {
    use WallpaperLibraryEdit::*;
    let p = *ui.pal;
    let t = *ui.t;
    let height = area.h / SOURCE_ROWS as f32;
    let gap = 6.0 * d;
    let first = launcher.first;
    if launcher.items.is_empty() {
        ui.p.text(text().no_results, Rect::new(area.x, area.y, area.w, height),
            TextStyle::new(t.font.normal).center(), p.on_surface_variant);
    }
    for (n, item) in launcher.items.iter().skip(first).take(SOURCE_ROWS).enumerate() {
        let row = Rect::new(area.x, area.y + n as f32 * height, area.w - 10.0*d, height-gap);
        let at = first+n;
        let selected = at == launcher.selected;
        ui.p.rect(row, t.rounding.small, source_row_fill(&p, selected));
        if selected {
            ui.p.outline(row, t.rounding.small, 1.0 * d, p.primary.with_alpha(0.62));
        }
        // The entire row selects, but only its action button removes or
        // restores the source. Register the button last so it wins clicks.
        ui.click(row, Action::LauncherSelect(at));
        let action = match &item.kind {
            Kind::Run(Action::EditWallpaperLibrary(edit)) => match edit {
                DefaultFolder(true) => word("wall_source_enable"),
                Restore(_) => word("wall_source_restore"),
                _ => word("wall_source_remove"),
            },
            _ => continue,
        };
        let style = TextStyle::new(t.font.small).weight(600.0);
        let (w, _) = ui.p.measure(action, style);
        let button = Rect::new(row.right() - w - 28.0*d, row.y + 7.0*d, w + 20.0*d, row.h - 14.0*d);
        ui.p.icon(item.glyph, row.x + 18.0*d, row.center().1, 20.0*d, 1.0, p.on_surface_variant);
        let x = row.x + 38.0*d;
        let width = (button.x - x - 8.0*d).max(1.0);
        ui.p.text(&item.title, Rect::new(x, row.y, width, row.h*0.52), style, p.on_surface);
        ui.p.text(&item.subtitle, Rect::new(x, row.y+row.h*0.48, width, row.h*0.48),
            TextStyle::new(t.font.smaller), p.on_surface_variant);
        ui.p.rect(button, button.h / 2.0, p.primary.with_alpha(0.13));
        ui.click(button, Action::LauncherRun(at));
        if selected {
            ui.state_layer(button, button.h / 2.0, p.primary);
        }
        ui.p.text(action, button, style.center(), p.primary);
    }
    super::launcher::scroll_mark(ui, area, first, SOURCE_ROWS, launcher.items.len());
}

fn draw_card(ui: &mut Ui, card: Rect, d: f32, gallery: &Gallery, item: &Item, selected: bool) {
    let t = *ui.t;
    let pal = *ui.pal;
    let radius = t.rounding.small;
    let style = ui.config.launcher.gallery_style;
    let (scale, lift) = if selected {
        gallery.emphasis(ui.now, style, ui.config.launcher.gallery_animation)
    } else {
        (1.0, 0.0)
    };
    let card = Rect::new(
        card.center().0 - card.w * scale / 2.0,
        card.center().1 - card.h * scale / 2.0 - lift * d,
        card.w * scale,
        card.h * scale,
    );
    if selected {
        let glow = match style {
            GalleryStyle::Minimal => None,
            GalleryStyle::Cinematic => Some((0.24, 7.0)),
            GalleryStyle::Neon => Some((0.5, 12.0)),
        };
        if let Some((alpha, reach)) = glow {
            ui.p.glow(card, radius, pal.primary.with_alpha(alpha), reach * d);
        }
        ui.p.rect(card, radius, pal.surface_container_high);
    }
    ui.p.rect(
        card,
        radius,
        if selected {
            pal.primary.with_alpha(0.3)
        } else {
            pal.surface_container_high.fade(0.48)
        },
    );
    if selected {
        ui.p.outline(card, radius, 1.5 * d, pal.primary);
    }
    let pad = 6.0 * d;
    let name_h = 22.0 * d;
    let picture = Rect::new(
        card.x + pad,
        card.y + pad,
        card.w - pad * 2.0,
        card.h - pad - name_h,
    );
    let path = path_of(item);
    match path.and_then(|path| gallery.thumbs.get(path).map(|thumb| (path, thumb))) {
        Some((path, Thumb::Ready(image))) => {
            ui.p.image(thumb_key(path), image, picture, radius * 0.7);
        }
        found => {
            ui.p.rect(picture, radius * 0.7, pal.on_surface.with_alpha(0.05));
            let failed = matches!(found, Some((_, Thumb::Failed)));
            let (cx, cy) = picture.center();
            ui.p.icon(
                if failed { icons::ERROR } else { icons::IMAGE },
                cx,
                cy,
                picture.h * 0.35,
                1.0,
                pal.on_surface_variant.fade(0.6),
            );
        }
    }
    // What it is (it plays) and whether it is the one set now.
    let mut x = picture.right() - 4.0 * d;
    let side = 20.0 * d;
    let mut mark = |ui: &mut Ui, glyph: char, back, ink| {
        let r = Rect::new(x - side, picture.y + 4.0 * d, side, side);
        ui.p.rect(r, side / 2.0, back);
        ui.p.icon(glyph, r.center().0, r.center().1, side * 0.66, 1.0, ink);
        x -= side + 4.0 * d;
    };
    if let (Some(path), Some(current)) = (path, gallery.current.as_deref())
        && same_file(path, current)
    {
        mark(ui, icons::CHECK, pal.primary, pal.on_primary);
    }
    if path.and_then(media).is_some_and(Media::moves) {
        mark(
            ui,
            icons::PLAY_ARROW,
            pal.surface_container.fade(0.85),
            pal.on_surface,
        );
    }
    ui.p.text(
        &item.title,
        Rect::new(
            card.x + pad,
            card.bottom() - name_h,
            card.w - pad * 2.0,
            name_h,
        ),
        TextStyle::new(t.font.small)
            .center()
            .weight(if selected { 600.0 } else { 500.0 }),
        pal.on_surface,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gallery_footer_is_outside_grid_at_every_scale() {
        for d in [0.6, 1.0, 1.5, 2.0] {
            for has_note in [false, true] {
                let area = Rect::new(20.0, 100.0, 596.0*d, height(d));
                let grid = grid_area(area, d, has_note);
                let footer = footer_area(area, d);
                assert!((grid.bottom() - footer.y).abs() < 0.01);
                assert!((footer.bottom() - area.bottom()).abs() < 0.01);
                assert!(grid.h / ROWS as f32 - GAP*d >= 100.0*d);
                assert!(grid.y >= area.y + 32.0*d);
            }
        }
    }

    #[test]
    fn gallery_source_rows_follow_theme_and_keep_text_readable() {
        use norbanner_theme::{Color, Theme, Variant};
        let luma = |c: Color| {
            let linear = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
            0.2126*linear(c.r) + 0.7152*linear(c.g) + 0.0722*linear(c.b)
        };
        for dark in [true, false] {
            for source in [0x9038e8, 0xeb9825, 0x3ebc78, 0x3e88eb] {
                let base = Theme::from_source(source, dark, Variant::TonalSpot).palette;
                for p in [base, base.liquid(dark)] {
                    for selected in [false, true] {
                        let fill = source_row_fill(&p, selected);
                        // Even if the wallpaper under the row is the
                        // opposite brightness, labels retain contrast.
                        let behind = Color::from_u32(if dark { 0xffffff } else { 0 });
                        let visible = behind.mix(fill, fill.a);
                        let a = luma(visible);
                        let b = luma(p.on_surface);
                        assert_eq!(luma(fill) < 0.5, dark);
                        assert!((a.max(b) + 0.05) / (a.min(b) + 0.05) >= 4.5);
                    }
                    assert_ne!(source_row_fill(&p, true), source_row_fill(&p, false));
                }
            }
        }
    }

    fn gallery(count: usize) -> (Gallery, Vec<Item>) {
        let gallery = Gallery {
            folder: Folder::Chosen(PathBuf::from("C:/walls")),
            configured: Default::default(),
            animated: false,
            managing: false,
            files: (0..count)
                .map(|i| PathBuf::from(format!("C:/walls/wall-{i:03}.jpg")))
                .collect(),
            current: None,
            live: false,
            thumbs: HashMap::new(),
            selected_changed: None,
        };
        let items = gallery.items("");
        (gallery, items)
    }

    fn pixel() -> Option<IconImage> {
        Some(IconImage {
            width: 1,
            height: 1,
            bgra: vec![0, 0, 0, 255],
        })
    }

    #[test]
    fn pictures_are_read_near_the_rows_shown_and_let_go_far_from_them() {
        let (mut gallery, items) = gallery(200);
        let first = gallery.wanted(&items, 0);
        assert_eq!(first[0], gallery.files[0]);
        // Nothing more until those are read.
        assert!(gallery.wanted(&items, 0).is_empty());
        for at in (0..200).step_by(COLUMNS) {
            loop {
                for path in first.iter().chain(&gallery.files.clone()) {
                    if matches!(gallery.thumbs.get(path), Some(Thumb::Loading)) {
                        gallery.arrived(path, pixel());
                    }
                }
                if gallery.wanted(&items, at).is_empty() {
                    break;
                }
            }
            let shown = &gallery.files[at..(at + SHOWN).min(200)];
            assert!(
                shown
                    .iter()
                    .all(|p| matches!(gallery.thumbs.get(p), Some(Thumb::Ready(_))))
            );
            assert!(gallery.thumbs.len() <= SHOWN + 2 * KEPT * COLUMNS);
        }
    }

    #[test]
    fn a_picture_that_cannot_be_read_is_not_asked_for_again() {
        let (mut gallery, items) = gallery(1);
        for path in gallery.wanted(&items, 0) {
            gallery.arrived(&path, None);
        }
        assert!(gallery.wanted(&items, 0).is_empty());
    }

    #[test]
    fn the_wallpaper_set_now_is_found_whatever_the_case() {
        let (mut gallery, items) = gallery(5);
        gallery.applied(Path::new("c:/WALLS/wall-003.JPG"));
        assert_eq!(gallery.current_index(&items), Some(3));
        assert!(!gallery.live);
        gallery.applied(Path::new("C:/walls/sea.mp4"));
        assert!(gallery.live);
    }

    #[test]
    fn an_empty_or_missing_folder_keeps_the_toolbar() {
        let (mut gallery, _) = gallery(0);
        for folder in [
            Folder::Chosen(PathBuf::from("C:/walls")),
            Folder::Missing(PathBuf::from("D:/gone")),
            Folder::None,
        ] {
            gallery.folder = folder;
            let items = gallery.items("");
            assert!(items.is_empty());
            assert!(gallery.notice().is_some());
        }
    }

    #[test]
    fn gallery_sources_remove_hide_restore_without_touching_disk() -> std::io::Result<()> {
        use WallpaperLibraryEdit::*;
        let root = std::env::temp_dir().join(format!("mewons-sources-{}", std::process::id()));
        let a = root.join("personal");
        let b = root.join("wallpapers");
        std::fs::create_dir_all(&a)?;
        std::fs::create_dir_all(&b)?;
        let image = a.join("personal.png");
        let movie = a.join("personal.mp4");
        let wall = b.join("wall.png");
        for p in [&image, &movie, &wall] { std::fs::write(p, b"x")?; }
        let as_string = |p: &Path| p.to_string_lossy().into_owned();
        let mut config = Config::default();
        config.paths.wallpaper_dir = as_string(&a);
        config.paths.wallpaper_dirs.push(as_string(&b));
        assert_eq!(library(&config).1.len(), 3);
        edit_sources(&mut config.paths, &Hide(as_string(&image)));
        assert_eq!(library(&config).1.len(), 2);
        let mut gallery = Gallery::open(&config);
        gallery.managing = true;
        assert_eq!(gallery.items("").len(), 3);
        assert!(gallery.wanted(&gallery.items(""), 0).is_empty());
        edit_sources(&mut config.paths, &Restore(as_string(&image)));
        assert_eq!(library(&config).1.len(), 3);
        edit_sources(&mut config.paths, &Hide(as_string(&movie)));
        edit_sources(&mut config.paths, &RemoveFolder(as_string(&a)));
        assert_eq!(config.paths.wallpaper_dir, as_string(&b));
        assert!(config.paths.wallpaper_hidden.is_empty());
        assert_eq!(library(&config).1, vec![wall.clone()]);
        edit_sources(&mut config.paths, &RemoveFolder(as_string(&b)));
        assert!(config.paths.wallpaper_default_disabled);
        assert!(library(&config).1.is_empty());
        config.paths.wallpaper_files.push(as_string(&image));
        assert_eq!(library(&config).1, vec![image.clone()]);
        edit_sources(&mut config.paths, &RemoveFile(as_string(&image)));
        assert!(library(&config).1.is_empty());
        assert!(image.is_file() && movie.is_file() && wall.is_file());
        std::fs::remove_dir_all(root)
    }

    #[test]
    fn gallery_lyrics_mixed_sources_and_search() -> std::io::Result<()> {
        let root = std::env::temp_dir().join(format!("mewons-mixed-{}", std::process::id()));
        let second = root.join("other");
        std::fs::create_dir_all(&second)?;
        for file in ["blue.png", "other/red.GIF", "other/blue.MP4", "skip.txt"] {
            std::fs::write(root.join(file), b"x")?;
        }
        let mut config = Config::default();
        config.paths.wallpaper_dir = root.to_string_lossy().into_owned();
        config.paths.wallpaper_dirs.push(second.to_string_lossy().into_owned());
        config.paths.wallpaper_files.push(root.join("blue.png").to_string_lossy().into_owned());
        let (_, files) = library(&config);
        assert_eq!(files.len(), 3);
        assert!(!initial_tab(&files, false));
        assert!(initial_tab(&files, true));
        assert!(initial_tab(&[PathBuf::from("a.gif")], false));
        let (mut grid, _) = gallery(0);
        grid.files = files;
        assert!(grid.tab_for_sources(true, &config.paths.wallpaper_dirs, false));
        assert!(!grid.tab_for_sources(false, &config.paths.wallpaper_files, true));
        assert_eq!(grid.items("").len(), 1);
        grid.animated = true;
        assert_eq!(grid.items("").len(), 2);
        assert_eq!(grid.items("blue").len(), 1);
        std::fs::remove_dir_all(root)
    }
}
