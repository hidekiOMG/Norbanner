//! The desktop's icons: where they go (as placed, or grouped in a box per
//! category), selecting several (a rectangle, Ctrl+click), moving them
//! together, sorting them and their menu.

use std::{path::PathBuf, time::Instant};

use norbanner_config::FenceSetting;
use norbanner_core::geom::Rect;
use norbanner_shell::desktop_items;
use windows::Win32::{
    System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx},
    UI::Input::KeyboardAndMouse::{GetDoubleClickTime, GetKeyState, VK_CONTROL},
};

use super::App;
use crate::{
    actions::Action,
    desktop::DesktopLayer,
    menu::Entry,
    modules::{
        categories::{DESK_GROUPS, DeskGroup, LOOSE_CATEGORY, desk_group, is_loose},
        widgets::{self, DeskIcon, FENCE_HEAD, Fence},
    },
    strings::word,
};

/// Only the free-standing bin is an active destination; a grouped
/// Recycle Bin remains an ordinary double-click-to-open icon.
pub(super) fn recycle_bin_rect(grouped: bool, icons: &[(String, Rect)]) -> Option<Rect> {
    if grouped {
        return None;
    }
    icons.iter().find(|(id, _)| id == desktop_items::RECYCLE_BIN).map(|(_, r)| *r)
}

#[cfg(test)]
#[test]
fn recycle_bin_target_is_only_the_visible_free_icon() {
    let rect = Rect::new(20.0, 40.0, 80.0, 96.0);
    let items = vec![(desktop_items::RECYCLE_BIN.to_string(), rect)];
    assert_eq!(recycle_bin_rect(false, &items), Some(rect));
    assert_eq!(recycle_bin_rect(true, &items), None);
    assert_eq!(recycle_bin_rect(false, &[]), None);
}

/// Desktop items held by the pointer.
#[derive(Clone, Debug)]
pub struct IconDrag {
    /// The item grabbed, and every item that moves with it.
    pub anchor: String,
    pub ids: Vec<String>,
    /// The layer they were picked on, and where.
    pub layer: usize,
    pub from: (f32, f32),
    /// It has moved far enough to be a drag rather than a click.
    pub moved: bool,
    /// A drag gesture while locked cancels the click, without any drop preview.
    pub cancelled: bool,
    /// When it became a drag (the drop places fade in from then).
    pub since: Option<Instant>,
}

impl IconDrag {
    /// Cancel a locked drag but keep small pointer movements as ordinary clicks.
    pub(super) fn locked_motion(&mut self, at: (f32, f32)) {
        let (dx, dy) = (at.0 - self.from.0, at.1 - self.from.1);
        self.cancelled |= dx * dx + dy * dy > 36.0;
    }
}

#[test]
fn desktop_layout_lock_icon_gesture_keeps_clicks_but_cancels_drag() {
    let mut drag = IconDrag {
        anchor: "file".into(), ids: vec!["file".into()], layer: 0,
        from: (10.0, 10.0), moved: false, cancelled: false, since: None,
    };
    drag.locked_motion((12.0, 11.0));
    assert!(!drag.cancelled && !drag.moved);
    drag.locked_motion((25.0, 10.0));
    assert!(drag.cancelled && !drag.moved && drag.since.is_none());
    drag.locked_motion((10.0, 10.0));
    assert!(drag.cancelled && !drag.moved);
}

/// The transient edit belongs to one desktop layer and one category.
pub(super) struct FenceRename {
    pub hwnd: isize,
    key: String,
    editor: widgets::FenceEdit,
    pressed: Option<u8>,
}

/// A category box held by the pointer.
#[derive(Clone, Debug)]
pub struct FenceDrag {
    pub key: String,
    pub layer: usize,
    pub from: (f32, f32),
    pub start: Rect,
    pub moved: bool,
    /// Sizing it from the corner instead of moving it.
    pub resize: bool,
    /// Locked boxes still accept title clicks, but cannot be moved.
    pub locked: bool,
}

/// A selection rectangle: its layer, its corners, and what was selected
/// before it began.
pub type Band = (usize, (f32, f32), (f32, f32), Vec<String>);

const FENCE_PAD: f32 = 8.0;
const FENCE_GAP: f32 = 12.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FencePress {
    Header,
    Resize,
}

/// The title always wins, including in a collapsed box whose resize
/// corner would otherwise overlap the title/arrow.
fn fence_press(rect: Rect, at: (f32, f32), size: u32, can_resize: bool) -> Option<FencePress> {
    if !rect.contains(at.0, at.1) {
        return None;
    }
    if widgets::category_header(rect, size).contains(at.0, at.1) {
        return Some(FencePress::Header);
    }
    let reach = 22.0 * widgets::category_hit_scale(size);
    (can_resize && at.0 > rect.right() - reach && at.1 > rect.bottom() - reach)
        .then_some(FencePress::Resize)
}

fn fence_click(drag: &FenceDrag, at: (f32, f32), size: u32) -> bool {
    let (dx, dy) = (at.0 - drag.from.0, at.1 - drag.from.1);
    !drag.resize && !drag.moved && dx * dx + dy * dy < 25.0
        && widgets::category_header(drag.start, size).contains(at.0, at.1)
}

/// Fit a rectangle without returning the old overlapping/offscreen fallback.
/// Candidate positions are the obstacle edges, the preferred anchor and the
/// work-area edges. This bounded search avoids repeatedly scanning a grid.
fn fence_spot(want: Rect, work: Rect, taken: &[Rect]) -> Option<Rect> {
    if want.w <= 0.0 || want.h <= 0.0 || want.w > work.w || want.h > work.h {
        return None;
    }
    let fit = |x: f32, y: f32| Rect::new(
        x.clamp(work.x, work.right() - want.w),
        y.clamp(work.y, work.bottom() - want.h),
        want.w, want.h,
    );
    let first = fit(want.x, want.y);
    if !widgets::overlaps(first, taken) {
        return Some(first);
    }
    let gap = widgets::GRID / 2.0 + 0.01;
    let mut xs = vec![first.x, work.x, work.right() - want.w];
    let mut ys = vec![first.y, work.y, work.bottom() - want.h];
    for r in taken {
        xs.extend([r.right() + gap, r.x - want.w - gap]);
        ys.extend([r.bottom() + gap, r.y - want.h - gap]);
    }
    let mut best: Option<(f32, Rect)> = None;
    for x in xs {
        for &y in &ys {
            let rect = fit(x, y);
            let distance = (rect.x - first.x).powi(2) + (rect.y - first.y).powi(2);
            if best.is_none_or(|(d, _)| distance < d) && !widgets::overlaps(rect, taken) {
                best = Some((distance, rect));
            }
        }
    }
    best.map(|(_, rect)| rect)
}

/// Reduce the visible rows (and then the columns) when a large category
/// will not fit. Its remaining items are still available by scrolling.
fn fit_fence(want: Rect, work: Rect, taken: &[Rect], cols: u32,
    cell: (f32, f32), head: f32, pad: f32, header_only: bool) -> Option<(Rect, u32)> {
    let max_cols = cols.min(((work.w - 2.0 * pad) / cell.0).floor().max(0.0) as u32);
    let max_rows = if header_only { 0 } else {
        (((want.h.min(work.h) - head - pad) / cell.1 + 0.001).floor().max(0.0) as u32).min(128)
    };
    let min_rows: u32 = if header_only { 0 } else { 1 };
    if max_cols == 0 || max_rows < min_rows {
        return None;
    }
    for c in (1..=max_cols).rev() {
        let width = if c == cols { want.w } else { (c as f32 * cell.0 + 2.0 * pad).max(120.0) };
        for rows in (min_rows..=max_rows).rev() {
            let height = head + if rows == 0 { 0.0 } else { rows as f32 * cell.1 + pad };
            let candidate = Rect::new(want.x, want.y, width.min(work.w), height);
            if let Some(rect) = fence_spot(candidate, work, taken) {
                return Some((rect, c));
            }
        }
    }
    None
}

/// Auto-hide changes only the visible height, not the reserved rectangle.
fn visible_fence_rect(reserved: Rect, rolled: bool, head: f32) -> Rect {
    if rolled { Rect::new(reserved.x, reserved.y, reserved.w, head.min(reserved.h)) } else { reserved }
}

fn ctrl_held() -> bool {
    // SAFETY: Reads the keyboard state of this thread.
    unsafe { GetKeyState(i32::from(VK_CONTROL.0)) < 0 }
}

/// Existing entries and manual assignments are never changed on refresh.
pub(super) fn new_loose_items(
    before: &std::collections::BTreeSet<String>,
    after: &std::collections::BTreeSet<String>,
    choices: &std::collections::BTreeMap<String, String>,
) -> Vec<String> {
    after.difference(before).filter(|id| !choices.contains_key(*id)).cloned().collect()
}

/// Keep as many loose items visible as possible on crowded desktops. Prefer
/// not moving previous categories, then spare widget-free cells, then
/// unused cells in front of widgets just as category boxes may do.
fn place_loose_cells(
    cols: u32, rows: u32, preferred: &[bool], widgets_only: &[bool],
    saved: &[Option<(u32, u32)>],
) -> Vec<Option<(u32, u32)>> {
    let mut placed = widgets::place_icons(cols, rows, preferred, saved);
    let all_open = vec![false; (cols * rows) as usize];
    for blocked in [widgets_only, all_open.as_slice()] {
        if placed.iter().all(Option::is_some) { break; }
        let mut blocked = blocked.to_vec();
        for (c, r) in placed.iter().flatten() {
            blocked[(c * rows + r) as usize] = true;
        }
        let rest: Vec<usize> = placed.iter().enumerate().filter_map(|(i, cell)| cell.is_none().then_some(i)).collect();
        let wishes: Vec<_> = rest.iter().map(|&i| saved[i]).collect();
        for (i, cell) in rest.into_iter().zip(widgets::place_icons(cols, rows, &blocked, &wishes)) {
            placed[i] = cell;
        }
    }
    placed
}

impl App {
    fn grouped(&self) -> bool {
        self.config.desktop.arrange == "categories"
    }

    /// Where each item goes on the main screen, and the category boxes when
    /// they are grouped.
    pub(super) fn icon_layout(&self, desk: &DesktopLayer) -> (Vec<DeskIcon>, Vec<Fence>) {
        if !self.config.desktop.icons && self.config.desktop.pinned_apps.is_empty() {
            return (Vec::new(), Vec::new());
        }
        let selected = |id: &str| self.desk_selected.iter().any(|s| s == id);
        if self.grouped() {
            return self.fence_layout(desk, &selected);
        }
        let work = self.icon_area(desk);
        let cell_size = widgets::icon_cell(self.config.desktop.icon_size_px());
        let cols = (work.w / cell_size.0).floor().max(1.0) as u32;
        let rows = (work.h / cell_size.1).floor().max(1.0) as u32;
        let blocked = self.widget_cells(desk, work, cols, rows);
        let saved: Vec<Option<(u32, u32)>> = self
            .desk_items
            .iter()
            .map(|item| {
                self.config
                    .desktop
                    .icon_cells
                    .get(&item.id.to_lowercase())
                    .map(|[c, r]| (*c, *r))
            })
            .collect();
        let cells = widgets::place_icons(cols, rows, &blocked, &saved);
        let icons = self
            .desk_items
            .iter()
            .zip(cells)
            .filter_map(|(item, cell)| {
                let (c, r) = cell?;
                Some(DeskIcon {
                    id: item.id.clone(),
                    name: item.name.clone(),
                    rect: cell_rect(work, cell_size, c, r),
                    selected: selected(&item.id),
                    folder: item.kind == desktop_items::Kind::Folder,
                })
            })
            .collect();
        (icons, Vec::new())
    }

    /// Items grouped in a glass box per category, the boxes flowing down
    /// and across the screen around the widgets.
    fn fence_layout(
        &self,
        desk: &DesktopLayer,
        selected: &dyn Fn(&str) -> bool,
    ) -> (Vec<DeskIcon>, Vec<Fence>) {
        let work = self.icon_area(desk);
        let size = self.config.desktop.icon_size_px();
        let scale = widgets::icon_scale(size);
        let category_scale = widgets::category_scale(size);
        let cell = widgets::icon_cell(size);
        let fence_head = FENCE_HEAD * category_scale;
        let fence_pad = FENCE_PAD * category_scale;
        let fence_gap = FENCE_GAP * category_scale;
        let (bounds, _) = self.widget_space(desk);
        let widget_rects = self.widget_obstacles(desk);
        let cols = (work.w / cell.0).floor().max(1.0) as u32;
        let rows = (work.h / cell.1).floor().max(1.0) as u32;
        let loose: Vec<_> = self.desk_items.iter()
            .filter(|item| is_loose(&item.id, &self.config.desktop.icon_categories)).collect();
        let saved: Vec<_> = loose.iter().map(|item| self.config.desktop.icon_cells
            .get(&item.id.to_lowercase()).map(|[c,r]| (*c,*r))).collect();
        let mut avoid = widget_rects.clone();
        avoid.extend(desk.fences.iter().map(|(_, rect)| *rect));
        let preferred = widgets::blocked_cells((work.x, work.y), cols, rows, &avoid, cell);
        let widget_cells = widgets::blocked_cells((work.x, work.y), cols, rows, &widget_rects, cell);
        // A manually chosen free cell should stay put even if an auto box
        // formerly occupied it: that box can flow around the loose icon.
        let preferred = if saved.iter().any(Option::is_some) {
            let mut preferred = preferred;
            for &(c,r) in saved.iter().flatten() {
                if c < cols && r < rows && !widget_cells[(c*rows+r) as usize] {
                    preferred[(c*rows+r) as usize] = false;
                }
            }
            preferred
        } else { preferred };
        let loose_icons: Vec<DeskIcon> = loose.into_iter()
            .zip(place_loose_cells(cols, rows, &preferred, &widget_cells, &saved))
            .filter_map(|(item, cell_at)| {
                let (c,r) = cell_at?;
                Some(DeskIcon { id: item.id.clone(), name: item.name.clone(),
                    rect: cell_rect(work, cell, c, r), selected: selected(&item.id),
                    folder: item.kind == desktop_items::Kind::Folder })
            }).collect();
        let loose_rects: Vec<Rect> = loose_icons.iter().map(|icon| icon.rect).collect();
        let mut taken = widget_rects.clone();
        taken.extend(loose_rects.iter().copied());
        // Each group's members and box size.
        struct Group<'a> {
            group: DeskGroup,
            members: Vec<&'a desktop_items::DesktopItem>,
            cols: u32,
            size: (f32, f32),
            setting: FenceSetting,
            /// Drawn as its title only this frame.
            rolled: bool,
        }
        let groups: Vec<Group> = DESK_GROUPS
            .into_iter()
            .filter_map(|group| {
                let members: Vec<_> = self
                    .desk_items
                    .iter()
                    .filter(|item| desk_group(item, &self.config.desktop.icon_categories) == group)
                    .collect();
                if members.is_empty() {
                    return None;
                }
                let setting = self
                    .config
                    .desktop
                    .fences
                    .get(group.key())
                    .cloned()
                    .unwrap_or_default();
                let n = members.len();
                let cols = if setting.columns > 0 {
                    setting.columns.max(1)
                } else {
                    (match n {
                        1..=2 => n,
                        3..=6 => 2,
                        _ => 3,
                    }) as u32
                };
                let rows = n.div_ceil(cols as usize) as u32;
                let w = (cols as f32 * cell.0 + fence_pad * 2.0)
                    .max(150.0 * scale)
                    .max(120.0);
                // A box that auto-hides rolls up unless the pointer is over
                // it (its place in the last frame decides that).
                let hovered = !self.desk_editing && desk.pointer.is_some_and(|(px, py)| {
                    desk.fences.iter().rev().find(|(_, r)| r.contains(px, py))
                        .is_some_and(|(key, _)| key == group.key())
                });
                let held = self.desk_fence_drag.as_ref().is_some_and(|d| d.key == group.key())
                    || self.desk_icon_drag.as_ref().is_some_and(|d| {
                        members.iter().any(|item| item.id == d.anchor)
                    });
                let rolled = setting.collapsed || (setting.auto_hide && !hovered && !held);
                // A full box stops at the screen and scrolls: the wheel over
                // it moves its rows.
                let max_h = (work.h - fence_pad * 2.0).max(fence_head + cell.1);
                // The user can stop a box at any number of rows (even with
                // room to spare): 0 fits the content.
                let shown_rows = if setting.rows > 0 { setting.rows } else { rows };
                // Even when auto-hidden, reserve the open footprint. A
                // hover must not move the header out from under the pointer.
                let h = if setting.collapsed {
                    fence_head
                } else {
                    (fence_head + shown_rows as f32 * cell.1 + fence_pad).min(max_h)
                };
                Some(Group {
                    group,
                    members,
                    cols,
                    size: (w, h),
                    setting,
                    rolled,
                })
            })
            .collect();
        let mut rects: Vec<Option<(Rect, u32)>> = vec![None; groups.len()];
        let mut reserved = loose_rects.clone();
        let (mut x, mut y, mut column_w) = (work.x + fence_pad, work.y + fence_pad, 0.0_f32);
        // Explicit placements get first choice. Automatic boxes follow.
        let order = (0..groups.len()).filter(|&n| groups[n].setting.x >= 0.0 && groups[n].setting.y >= 0.0)
            .chain((0..groups.len()).filter(|&n| groups[n].setting.x < 0.0 || groups[n].setting.y < 0.0));
        for n in order {
            let g = &groups[n];
            let manual = g.setting.x >= 0.0 && g.setting.y >= 0.0;
            let (w, h) = g.size;
            if !manual && y + h > work.bottom() - fence_pad && y > work.y + fence_pad {
                x += column_w.max(w) + fence_gap;
                y = work.y + fence_pad;
                column_w = 0.0;
            }
            let want = if manual {
                Rect::new(g.setting.x * bounds.w, g.setting.y * bounds.h, w, h)
            } else { Rect::new(x, y, w, h) };
            // Prefer free space around widgets, even if that requires
            // scrolling. Only when none is available, put the category in
            // front of a widget, never behind it or outside the screen.
            let fit = fit_fence(want, work, &taken, g.cols, cell, fence_head, fence_pad, g.setting.collapsed)
                .or_else(|| fit_fence(want, work, &reserved, g.cols, cell, fence_head, fence_pad, g.setting.collapsed));
            if let Some((rect, cols)) = fit {
                reserved.push(rect);
                taken.push(rect);
                rects[n] = Some((rect, cols));
                if !manual {
                    x = rect.x;
                    y = rect.bottom() + fence_gap;
                    column_w = column_w.max(rect.w);
                }
            }
        }
        // On crowded displays, give every category a compact scrollable
        // slot rather than letting earlier large boxes consume all space.
        if rects.iter().any(Option::is_none) {
            reserved = loose_rects.clone();
            taken = widget_rects;
            taken.extend(loose_rects.iter().copied());
            for (n, g) in groups.iter().enumerate() {
                let compact = Rect::new(work.x + fence_pad, work.y + fence_pad,
                    (cell.0 + 2.0 * fence_pad).max(120.0),
                    if g.setting.collapsed { fence_head } else { fence_head + cell.1 + fence_pad });
                let fit = fit_fence(compact, work, &taken, 1, cell, fence_head, fence_pad, g.setting.collapsed)
                    .or_else(|| fit_fence(compact, work, &reserved, 1, cell, fence_head, fence_pad, g.setting.collapsed));
                if let Some((rect, cols)) = fit {
                    reserved.push(rect);
                    taken.push(rect);
                    rects[n] = Some((rect, cols));
                } else {
                    // Extremely small work areas cannot hold every full box.
                    // Keep any available header on screen; never create a
                    // clickable invisible box underneath a widget.
                    let header = Rect::new(compact.x, compact.y, compact.w.min(work.w), fence_head.min(work.h));
                    rects[n] = fence_spot(header, work, &reserved).map(|r| {
                        reserved.push(r);
                        taken.push(r);
                        (r, 1)
                    });
                }
            }
        }
        let mut icons = loose_icons;
        let mut fences = Vec::new();
        for (g, rect) in groups.iter().zip(rects) {
            let Some((reserved_rect, cols)) = rect else { continue };
            let rolled = g.rolled || reserved_rect.h < fence_head + fence_pad + cell.1;
            let rect = visible_fence_rect(reserved_rect, rolled, fence_head);
            if !rolled {
                let view = Rect::new(
                    rect.x,
                    rect.y + fence_head,
                    rect.w,
                    (rect.h - fence_head - fence_pad).max(0.0),
                );
                let content = g.members.len().div_ceil(cols as usize) as f32 * cell.1;
                let offset = self
                    .fence_scroll
                    .get(g.group.key())
                    .copied()
                    .unwrap_or(0.0)
                    .min((content - view.h).max(0.0));
                for (k, item) in g.members.iter().enumerate() {
                    let (c, r) = (k as u32 % cols, k as u32 / cols);
                    let icon = Rect::new(
                        rect.x + fence_pad + c as f32 * cell.0,
                        rect.y + fence_head + r as f32 * cell.1 - offset,
                        cell.0,
                        cell.1,
                    );
                    // Only rows fully inside the box are drawn (and
                    // clickable): a half row would stick out of it.
                    if icon.y < view.y || icon.bottom() > view.bottom() {
                        continue;
                    }
                    icons.push(DeskIcon {
                        id: item.id.clone(),
                        name: item.name.clone(),
                        rect: icon,
                        selected: selected(&item.id),
                        folder: item.kind == desktop_items::Kind::Folder,
                    });
                }
            }
            fences.push(Fence {
                rect,
                title: g.group.display_label(Some(&g.setting)).to_string(),
                glyph: g.group.glyph(),
                key: g.group.key(),
                count: g.members.len(),
                // The arrow follows what is drawn: a box auto-hidden and
                // rolled up shows the "expand" chevron too.
                collapsed: rolled,
                background: g.setting.background.clone(),
                locked: g.setting.locked || self.config.desktop.layout_locked,
                auto_hide: g.setting.auto_hide,
                rename: self.fence_rename.as_ref().filter(|edit| edit.hwnd == desk.id() && edit.key == g.group.key())
                    .map(|edit| edit.editor.clone()),
            });
        }
        (icons, fences)
    }

    /// A press on a title may become a click (fold) or a drag (move).
    /// Only the visible bottom corner of a resizable box starts sizing.
    pub(super) fn press_fence(&mut self, i: usize, at: (f32, f32)) -> bool {
        let size = self.config.desktop.icon_size_px();
        let Some((key, rect, press, locked)) = self.desks[i]
            .fences
            .iter()
            .rev()
            .find_map(|(key, rect)| {
                let setting = self.config.desktop.fences.get(key);
                let locked = self.config.desktop.fence_locked(key);
                let can_resize = !locked && !setting.is_some_and(|f| f.collapsed || f.auto_hide);
                let press = fence_press(*rect, at, size, can_resize)?;
                Some((key.clone(), *rect, press, locked))
            })
        else {
            return false;
        };
        self.desk_fence_drag = Some(FenceDrag {
            key,
            layer: i,
            from: at,
            start: rect,
            moved: false,
            resize: press == FencePress::Resize,
            locked,
        });
        true
    }

    /// Moves a box being dragged.
    pub(super) fn drag_fence(&mut self, i: usize, at: (f32, f32)) -> bool {
        let scale = widgets::category_scale(self.config.desktop.icon_size_px());
        let cell = widgets::icon_cell(self.config.desktop.icon_size_px());
        let fence_head = FENCE_HEAD * scale;
        let fence_pad = FENCE_PAD * scale;
        let Some(drag) = self.desk_fence_drag.as_mut().filter(|d| d.layer == i) else {
            return false;
        };
        let (dx, dy) = (at.0 - drag.from.0, at.1 - drag.from.1);
        if !drag.moved && dx * dx + dy * dy < 25.0 {
            return true;
        }
        drag.moved = true;
        if drag.locked || self.config.desktop.layout_locked {
            return true;
        }
        let drag = drag.clone();
        if drag.resize {
            // Columns and rows from where the corner is dragged.
            let cols = (((at.0 - drag.start.x) - fence_pad * 2.0) / cell.0)
                .round()
                .clamp(1.0, 16.0) as u32;
            let rows = ((at.1 - drag.start.y - fence_head - fence_pad) / cell.1)
                .round()
                .max(1.0) as u32;
            let setting = self.config.desktop.fences.entry(drag.key).or_default();
            setting.columns = cols;
            setting.rows = rows;
            self.desks[i].dirty = true;
            return true;
        }
        let bounds = self.desks[i].bounds();
        let snap = |v: f32| (v / widgets::GRID).round() * widgets::GRID;
        let x = snap(drag.start.x + dx).clamp(0.0, (bounds.w - drag.start.w).max(0.0));
        let y = snap(drag.start.y + dy).clamp(0.0, (bounds.h - drag.start.h).max(0.0));
        let setting = self.config.desktop.fences.entry(drag.key).or_default();
        setting.x = x / bounds.w;
        setting.y = y / bounds.h;
        self.desks[i].dirty = true;
        true
    }

    /// Lets go: a click folds/unfolds the title; a drag saves the geometry.
    pub(super) fn drop_fence(&mut self, i: usize, at: (f32, f32)) -> bool {
        let Some(drag) = self.desk_fence_drag.take() else {
            return false;
        };
        let same_header = self.desks[i].fences.iter().rev()
            .find(|(_, r)| r.contains(at.0, at.1))
            .is_some_and(|(key, r)| key == &drag.key
                && widgets::category_header(*r, self.config.desktop.icon_size_px()).contains(at.0, at.1));
        if drag.layer == i && same_header && fence_click(&drag, at, self.config.desktop.icon_size_px()) {
            self.edit_fence(&drag.key, |f| f.collapsed = !f.collapsed);
        } else if drag.moved && !drag.locked {
            self.save_fences();
        }
        self.mark_desks_dirty();
        true
    }

    fn edit_fence(&mut self, key: &str, change: impl FnOnce(&mut FenceSetting)) {
        change(
            self.config
                .desktop
                .fences
                .entry(key.to_string())
                .or_default(),
        );
        self.save_fences();
        self.mark_desks_dirty();
    }

    pub(super) fn rename_fence(&mut self, key: &str, title: &str) {
        // Only known categories can be renamed. Their automatic grouping and
        // all existing icon assignments and positions are left unchanged.
        if DeskGroup::from_key(key).is_some() {
            self.edit_fence(key, |f| f.set_title(title));
        }
    }

    fn begin_fence_rename(&mut self, i: usize, key: &str) {
        let Some(group) = DeskGroup::from_key(key) else { return; };
        let title = group.display_label(self.config.desktop.fences.get(key)).to_string();
        self.finish_fence_rename(false);
        self.finish_note();
        let Some(desk) = self.desks.get_mut(i) else { return; };
        desk.set_activatable(true);
        let hwnd = desk.id();
        self.fence_rename = Some(FenceRename { hwnd, key: key.into(), editor: widgets::FenceEdit::new(&title), pressed: None });
        super::take_focus(desk.hwnd);
        if norbanner_shell::tracker::foreground_window() != hwnd {
            self.finish_fence_rename(false);
        }
        self.mark_desks_dirty();
    }

    pub(super) fn finish_fence_rename(&mut self, save: bool) {
        let Some(edit) = self.fence_rename.take() else { return; };
        if let Some(desk) = self.desks.iter_mut().find(|desk| desk.id() == edit.hwnd) {
            desk.set_activatable(false);
        }
        if save && edit.editor.valid() { self.rename_fence(&edit.key, &edit.editor.text); }
        self.mark_desks_dirty();
    }

    pub(super) fn cancel_empty_fence_edit(&mut self) {
        if self.fence_rename.as_ref().is_some_and(|edit| !self.desk_items.iter().any(|item|
            desk_group(item,&self.config.desktop.icon_categories).key() == edit.key)) {
            self.finish_fence_rename(false);
        }
    }

    pub(super) fn fence_rename_key(&mut self, vk: u16, ctrl: bool) -> bool {
        use windows::Win32::UI::Input::KeyboardAndMouse::*;
        let Some(edit) = &mut self.fence_rename else { return false; };
        let editor = &mut edit.editor;
        match VIRTUAL_KEY(vk) {
            VK_ESCAPE => { self.finish_fence_rename(false); return true; },
            VK_RETURN => { if editor.valid() { self.finish_fence_rename(true); } return true; },
            VK_BACK => editor.erase(true),
            VK_DELETE => editor.erase(false),
            VK_LEFT => editor.move_to(if editor.all { 0 } else { editor.cursor.saturating_sub(1) }),
            VK_RIGHT => editor.move_to(if editor.all { editor.text.chars().count() } else { editor.cursor + 1 }),
            VK_HOME => editor.move_to(0),
            VK_END => editor.move_to(editor.text.chars().count()),
            VK_A if ctrl => editor.all = true,
            VK_V if ctrl => {
                if let Some(pasted) = super::clipboard_text(self.control) { editor.insert(&pasted); }
            }
            VK_C if ctrl && editor.all => super::copy_to_clipboard(self.control, &editor.text),
            VK_X if ctrl && editor.all => { super::copy_to_clipboard(self.control, &editor.text); editor.erase(true); }
            _ => {}
        }
        self.mark_desks_dirty();
        true
    }

    pub(super) fn fence_rename_char(&mut self, c: char) -> bool {
        let Some(edit) = &mut self.fence_rename else { return false; };
        if !c.is_control() { edit.editor.insert(&c.to_string()); self.mark_desks_dirty(); }
        true
    }

    fn fence_rename_hit(&self, i: usize, at: (f32,f32)) -> Option<u8> {
        let edit = self.fence_rename.as_ref()?;
        let desk = self.desks.get(i).filter(|desk| desk.id() == edit.hwnd)?;
        let (_, rect) = desk.fences.iter().find(|(key, _)| *key == edit.key)?;
        let (field,ok,cancel) = widgets::fence_edit_rects(*rect,self.config.desktop.icon_size_px());
        if ok.contains(at.0,at.1) { Some(1) }
        else if cancel.contains(at.0,at.1) { Some(2) }
        else if field.contains(at.0,at.1) || widgets::category_header(*rect,self.config.desktop.icon_size_px()).contains(at.0,at.1) { Some(0) }
        else { None }
    }

    pub(super) fn fence_rename_down(&mut self, i: usize, at: (f32,f32), right: bool) -> bool {
        if self.fence_rename.is_none() { return false; }
        if right { self.finish_fence_rename(false); return false; }
        let hit = self.fence_rename_hit(i,at);
        if let Some(hit) = hit {
            if let Some(edit) = &mut self.fence_rename { edit.pressed = Some(hit); }
            return true;
        }
        // An outside click cancels silently, without applying a half-written name.
        self.finish_fence_rename(false);
        false
    }

    pub(super) fn fence_rename_up(&mut self, i: usize, at: (f32,f32), right: bool) -> bool {
        if right { return false; }
        let hit = self.fence_rename_hit(i,at);
        let Some(edit) = &mut self.fence_rename else { return false; };
        let Some(pressed) = edit.pressed.take() else { return false; };
        if hit == Some(pressed) {
            match pressed {
                1 if edit.editor.valid() => self.finish_fence_rename(true),
                2 => self.finish_fence_rename(false),
                0 => { edit.editor.move_to(edit.editor.text.chars().count()); self.mark_desks_dirty(); },
                _ => {},
            }
        }
        true
    }

    pub(super) fn fence_rename_capture_lost(&mut self, hwnd: isize) {
        if let Some(edit) = &mut self.fence_rename && edit.hwnd == hwnd { edit.pressed = None; }
    }

    pub(super) fn save_fences(&mut self) {
        let fences = self.config.desktop.fences.clone();
        self.save_config(|c| c.desktop.fences = fences);
    }

    /// Where dragged items could land on layer `i` (free cells, as boxes)
    /// and where they will (the cells under them), or the category box
    /// under the pointer when grouped.
    pub(super) fn drop_places(&self, i: usize) -> (Vec<Rect>, Vec<Rect>, Option<String>, f32) {
        if self.config.desktop.layout_locked { return (Vec::new(), Vec::new(), None, 0.0); }
        let Some(drag) = self
            .desk_icon_drag
            .as_ref()
            .filter(|d| d.moved && d.layer == i)
        else {
            return (Vec::new(), Vec::new(), None, 0.0);
        };
        let fade = drag.since.map_or(1.0, |since| {
            (since.elapsed().as_secs_f32() / 0.18).clamp(0.0, 1.0)
        });
        let Some(pointer) = self.desks[i].pointer else {
            return (Vec::new(), Vec::new(), None, fade);
        };
        // Over the free-standing Recycle Bin, show the same drop highlight.
        if let Some(r) = self.recycle_under(i, &drag.ids, pointer) {
            return (Vec::new(), vec![r], None, fade);
        }
        // Over a folder they go into it: it lights up, nothing else.
        if let Some((r, _)) = self.folder_under(i, &drag.ids, pointer) {
            return (Vec::new(), vec![r], None, fade);
        }
        if self.grouped() {
            let fence = self.desks[i]
                .fences
                .iter()
                .find(|(_, r)| r.contains(pointer.0, pointer.1))
                .map(|(key, _)| key.clone());
            if fence.is_some() {
                return (Vec::new(), Vec::new(), fence, fade);
            }
        }
        let work = self.icon_area(&self.desks[i]);
        let cell = widgets::icon_cell(self.config.desktop.icon_size_px());
        let cols = (work.w / cell.0).floor().max(1.0) as u32;
        let rows = (work.h / cell.1).floor().max(1.0) as u32;
        let mut free = self.free_desktop_cells(i, work, cols, rows, cell);
        let icons = &self.desks[i].icons;
        for (id, r) in icons {
            let (c, row) = cell_of_rect(work, cell, r);
            if (!self.grouped() || is_loose(id, &self.config.desktop.icon_categories))
                && !drag.ids.contains(id) && c < i64::from(cols) && row < i64::from(rows) {
                free[(c as u32 * rows + row as u32) as usize] = false;
            }
        }
        let slots = (0..cols * rows)
            .filter(|&n| free[n as usize])
            .map(|n| cell_rect(work, cell, n / rows, n % rows))
            .collect();
        let anchor = icons
            .iter()
            .find(|(id, _)| *id == drag.anchor)
            .map(|(_, r)| cell_of_rect(work, cell, r));
        let mut targets = Vec::new();
        if let Some(anchor) = anchor {
            let at = cell_at_point(work, cell, pointer, cols, rows);
            let delta = (at.0 - anchor.0, at.1 - anchor.1);
            for (id, r) in icons {
                if drag.ids.contains(id) {
                    let (c, row) = cell_of_rect(work, cell, r);
                    let c = (c + delta.0).clamp(0, i64::from(cols) - 1) as u32;
                    let row = (row + delta.1).clamp(0, i64::from(rows) - 1) as u32;
                    targets.push(cell_rect(work, cell, c, row));
                }
            }
        }
        (slots, targets, None, fade)
    }

    /// A box's menu: its columns, folding it, letting the shell place it
    /// again, and how the desktop is organized.
    pub(super) fn fence_menu(&mut self, i: usize, key: &str, at: (i32, i32)) {
        let setting = self
            .config
            .desktop
            .fences
            .get(key)
            .cloned()
            .unwrap_or_default();
        let locked = self.config.desktop.fence_locked(key);
        let columns: Vec<Entry> = (0..=5)
            .map(|n| {
                let label = if n == 0 {
                    word("columns_auto").to_string()
                } else {
                    n.to_string()
                };
                Entry::Check(900 + n, label, setting.columns == n)
            })
            .collect();
        let mut entries = vec![
            if locked { Entry::DisabledIcon(word("columns").into(), crate::icons::APPS) } else {
                Entry::SubIcon(word("columns").into(), crate::icons::APPS, columns)
            },
            Entry::SubIcon(
                word("background").into(),
                crate::icons::APPS,
                ["glass", "liquid", "frosted", "dark", "solid", "none"]
                    .iter()
                    .enumerate()
                    .map(|(n, name)| {
                        Entry::Check(
                            920 + n as u32,
                            word(name).to_string(),
                            setting.background == *name,
                        )
                    })
                    .collect(),
            ),
            Entry::Icon(
                910,
                word(if setting.collapsed {
                    "expand"
                } else {
                    "collapse"
                })
                .into(),
                crate::icons::EXPAND_LESS,
            ),
            if locked { Entry::DisabledIcon(word("place_automatically").into(), crate::icons::CACHED) } else {
                Entry::Icon(911, word("place_automatically").into(), crate::icons::CACHED)
            },
            Entry::Icon(
                912,
                word(if setting.locked { "unlock" } else { "lock" }).into(),
                crate::icons::LOCK,
            ),
            Entry::Icon(
                913,
                word(if setting.auto_hide {
                    "auto_hide_off"
                } else {
                    "auto_hide"
                })
                .into(),
                crate::icons::EXPAND_LESS,
            ),
            Entry::Separator,
            self.organize_entry(),
        ];
        entries.insert(0, Entry::Icon(914, word("folder_rename").into(), crate::icons::EDIT));
        if !setting.title.is_empty() {
            entries.insert(1, Entry::Icon(915, word("category_reset_name").into(), crate::icons::CACHED));
        }
        let Some(chosen) =
            crate::menu::show_entries(self.menu_ctx(), self.desks[i].hwnd, at.0, at.1, &entries)
        else {
            return;
        };
        match chosen {
            n @ 900..=905 if !locked => self.edit_fence(key, |f| f.columns = n - 900),
            910 => self.edit_fence(key, |f| f.collapsed = !f.collapsed),
            911 if !locked => self.edit_fence(key, |f| {
                f.x = -1.0;
                f.y = -1.0;
            }),
            912 => self.edit_fence(key, |f| f.locked = !f.locked),
            913 => self.edit_fence(key, |f| f.auto_hide = !f.auto_hide),
            914 => {
                self.begin_fence_rename(i, key);
            }
            915 => self.rename_fence(key, ""),
            n @ 920..=925 => self.edit_fence(key, |f| {
                f.background = ["glass", "liquid", "frosted", "dark", "solid", "none"]
                    [(n - 920) as usize]
                    .to_string();
            }),
            n => {
                self.organize(n);
            }
        }
    }

    /// A press on an item: picks it (Ctrl adds or removes it) and gets
    /// ready to move the selection.
    pub(super) fn press_icon(&mut self, i: usize, id: String, at: (f32, f32)) {
        if ctrl_held() {
            if let Some(n) = self.desk_selected.iter().position(|s| *s == id) {
                self.desk_selected.remove(n);
            } else {
                self.desk_selected.push(id.clone());
            }
        } else if !self.desk_selected.contains(&id) {
            self.desk_selected = vec![id.clone()];
        }
        self.mark_desks_dirty();
        if self.desk_selected.contains(&id) {
            self.desk_icon_drag = Some(IconDrag {
                anchor: id,
                ids: self.desk_selected.clone(),
                layer: i,
                from: at,
                moved: false,
                cancelled: false,
                since: None,
            });
        }
    }

    /// A press on bare desktop: clears the selection (unless Ctrl) and
    /// starts a selection rectangle.
    pub(super) fn press_empty(&mut self, i: usize, at: (f32, f32)) {
        if !ctrl_held() && !self.desk_selected.is_empty() {
            self.desk_selected.clear();
            self.mark_desks_dirty();
        }
        self.desk_band = Some((i, at, at, self.desk_selected.clone()));
    }

    /// The pointer moved while a rectangle is drawn: everything it touches
    /// is selected (with what was selected before, when Ctrl started it).
    pub(super) fn drag_band(&mut self, i: usize, at: (f32, f32)) -> bool {
        let Some((layer, from, _, before)) = self.desk_band.clone() else {
            return false;
        };
        if layer != i {
            return false;
        }
        self.desk_band = Some((layer, from, at, before.clone()));
        let band = band_rect(from, at);
        let mut chosen = before;
        for (id, r) in &self.desks[i].icons {
            let touches = r.x < band.right()
                && r.right() > band.x
                && r.y < band.bottom()
                && r.bottom() > band.y;
            if touches && !chosen.contains(id) {
                chosen.push(id.clone());
            }
        }
        self.desk_selected = chosen;
        self.desks[i].dirty = true;
        true
    }

    /// The selection rectangle being drawn, if any, on layer `i`.
    pub(super) fn band_on(&self, i: usize) -> Option<Rect> {
        self.desk_band
            .as_ref()
            .filter(|(layer, from, to, _)| {
                *layer == i && (from.0 - to.0).abs() + (from.1 - to.1).abs() > 4.0
            })
            .map(|(_, from, to, _)| band_rect(*from, *to))
    }

    /// A click on an item (no drag): a second one soon after opens it; a
    /// plain click keeps only it selected.
    pub(super) fn click_icon(&mut self, id: &str) {
        if !ctrl_held() {
            self.desk_selected = vec![id.to_string()];
            self.mark_desks_dirty();
        }
        let now = Instant::now();
        // SAFETY: Reads a system setting.
        let window = std::time::Duration::from_millis(u64::from(unsafe { GetDoubleClickTime() }));
        let double = self
            .desk_click
            .as_ref()
            .is_some_and(|(at, last)| last == id && now.duration_since(*at) <= window);
        if double {
            self.desk_click = None;
            if let Some(target) = norbanner_config::desktop_pin_target(id) {
                self.perform(Action::Launch(target.to_owned()));
            } else {
                super::desk::open_item(id.to_string());
            }
        } else {
            self.desk_click = Some((now, id.to_string()));
        }
    }

    /// The folder at `at` on layer `i` that the dragged items `ids` can go
    /// into: where it is drawn and its path. Never one of them.
    fn folder_under(&self, i: usize, ids: &[String], at: (f32, f32)) -> Option<(Rect, PathBuf)> {
        let (id, r) = self.desks[i]
            .icons
            .iter()
            .find(|(id, r)| r.contains(at.0, at.1) && !ids.contains(id))?;
        let item = self.desk_items.iter().find(|item| item.id == *id)?;
        if item.kind != desktop_items::Kind::Folder || self.files_of(ids).len() != ids.len() {
            return None;
        }
        // A shortcut to a folder leads to it.
        let folder = if item.target.is_empty() {
            item.path.clone()?
        } else {
            PathBuf::from(&item.target)
        };
        Some((*r, folder))
    }

    /// In free arrangement only, the visible Recycle Bin is a drop target.
    /// A selection that includes the bin or any virtual item cannot recycle.
    fn recycle_under(&self, i: usize, ids: &[String], at: (f32, f32)) -> Option<Rect> {
        let desk = &self.desks[i];
        if self.desk_editing || self.grouped() || ids.is_empty() || self.files_of(ids).len() != ids.len() {
            return None;
        }
        recycle_bin_rect(false, &desk.icons)
            .filter(|r| r.contains(at.0, at.1))
    }

    fn put_in_recycle_bin(&mut self, i: usize, ids: &[String]) {
        let paths = self.files_of(ids);
        if paths.len() != ids.len() || paths.is_empty() {
            return;
        }
        let owner = self.desks[i].id();
        self.desk_selected.clear();
        self.mark_desks_dirty();
        let _ = std::thread::Builder::new()
            .name("recycle-desktop-files".into())
            .spawn(move || {
                // SAFETY: COM belongs to this worker; release it on exit.
                if unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) }.is_ok() {
                    desktop_items::recycle_paths(owner, &paths);
                    unsafe { windows::Win32::System::Com::CoUninitialize() };
                }
            });
    }

    /// The files and folders among these items (the Recycle Bin is none).
    fn files_of(&self, ids: &[String]) -> Vec<PathBuf> {
        self.desk_items
            .iter()
            .filter(|item| ids.contains(&item.id))
            .filter_map(|item| item.path.clone())
            .collect()
    }

    /// Moves the dragged items into `folder`, off the UI thread: Windows may
    /// ask something, or take its time.
    fn put_in_folder(&mut self, ids: &[String], folder: PathBuf) {
        let files = self.files_of(ids);
        self.desk_selected.clear();
        self.mark_desks_dirty();
        let _ = std::thread::Builder::new()
            .name("move-files".into())
            .spawn(move || {
                // SAFETY: COM for this worker thread only.
                let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
                desktop_items::move_into(&files, &folder);
            });
    }

    /// Drops the dragged items: in a folder, they go into it; in a category box, they take its category;
    /// placed freely, they keep their arrangement around the item grabbed.
    pub(super) fn drop_icons(&mut self, i: usize, drag: &IconDrag, at: (f32, f32)) {
        if self.config.desktop.layout_locked { return; }
        if self.recycle_under(i, &drag.ids, at).is_some() {
            return self.put_in_recycle_bin(i, &drag.ids);
        }
        if let Some((_, folder)) = self.folder_under(i, &drag.ids, at) {
            return self.put_in_folder(&drag.ids, folder);
        }
        if self.grouped() {
            let fence = self.desks[i]
                .fences
                .iter()
                .find(|(_, r)| r.contains(at.0, at.1))
                .map(|(key, _)| key.clone());
            if let Some(key) = fence {
                self.set_category(&drag.ids, Some(&key));
                return;
            }
        }
        let work = self.icon_area(&self.desks[i]);
        let cell = widgets::icon_cell(self.config.desktop.icon_size_px());
        let cols = (work.w / cell.0).floor().max(1.0) as u32;
        let rows = (work.h / cell.1).floor().max(1.0) as u32;
        let current: Vec<(String, Rect)> = self.desks[i].icons.clone();
        let Some(anchor) = current
            .iter()
            .find(|(id, _)| *id == drag.anchor)
            .map(|(_, r)| cell_of_rect(work, cell, r))
        else {
            return;
        };
        let target = cell_at_point(work, cell, at, cols, rows);
        let delta = (target.0 - anchor.0, target.1 - anchor.1);
        // What stays put holds its cell; widgets hold theirs.
        let mut free = self.free_desktop_cells(i, work, cols, rows, cell);
        let index = |c: i64, r: i64| (c as u32 * rows + r as u32) as usize;
        for (id, r) in &current {
            if !drag.ids.contains(id) && (!self.grouped() || is_loose(id, &self.config.desktop.icon_categories)) {
                let (c, r) = cell_of_rect(work, cell, r);
                if c < i64::from(cols) && r < i64::from(rows) {
                    free[index(c, r)] = false;
                }
            }
        }
        let mut moving: Vec<(String, (i64, i64))> = current
            .iter()
            .filter(|(id, _)| drag.ids.contains(id))
            .map(|(id, r)| (id.clone(), cell_of_rect(work, cell, r)))
            .collect();
        moving.sort_by_key(|(_, (c, r))| (*c, *r));
        for (id, r) in &current {
            if self.grouped() && !is_loose(id, &self.config.desktop.icon_categories) { continue; }
            let (c, row) = cell_of_rect(work, cell, r);
            self.config
                .desktop
                .icon_cells
                .insert(id.to_lowercase(), [c as u32, row as u32]);
        }
        let mut detached = Vec::new();
        for (id, (c, r)) in moving {
            let want = (
                (c + delta.0).clamp(0, i64::from(cols) - 1),
                (r + delta.1).clamp(0, i64::from(rows) - 1),
            );
            let spot = if free[index(want.0, want.1)] {
                Some((want.0 as u32, want.1 as u32))
            } else {
                widgets::nearest_free((want.0 as u32, want.1 as u32), rows, &free)
            };
            if let Some((c, r)) = spot {
                detached.push(id.clone());
                free[(c * rows + r) as usize] = false;
                self.config
                    .desktop
                    .icon_cells
                    .insert(id.to_lowercase(), [c, r]);
            }
        }
        if self.grouped() && !detached.is_empty() {
            self.set_category(&detached, Some(LOOSE_CATEGORY));
        }
        self.save_icon_cells();
        self.mark_desks_dirty();
    }

    fn free_desktop_cells(&self, i: usize, work: Rect, cols: u32, rows: u32, cell: (f32, f32)) -> Vec<bool> {
        let mut obstacles = self.widget_obstacles(&self.desks[i]);
        if self.grouped() {
            obstacles.extend(self.desks[i].fences.iter().map(|(_, rect)| *rect));
        }
        widgets::blocked_cells((work.x, work.y), cols, rows, &obstacles, cell)
            .iter().map(|b| !b).collect()
    }

    /// Gives items a category (`None`: back to the guessed one).
    fn set_category(&mut self, ids: &[String], key: Option<&str>) {
        if self.config.desktop.layout_locked { return; }
        for id in ids {
            let lower = id.to_lowercase();
            match key {
                Some(key) => {
                    self.config
                        .desktop
                        .icon_categories
                        .insert(lower, key.to_string());
                }
                _ => {
                    self.config.desktop.icon_categories.remove(&lower);
                }
            }
        }
        let chosen = self.config.desktop.icon_categories.clone();
        self.save_config(|c| c.desktop.icon_categories = chosen);
        self.mark_desks_dirty();
    }

    /// Lays every item out again, column by column: by name, or by type
    /// (category, then name).
    fn sort_icons(&mut self, by_type: bool) {
        let mut order: Vec<usize> = (0..self.desk_items.len()).collect();
        if by_type {
            let chosen = self.config.desktop.icon_categories.clone();
            order.sort_by_key(|&n| {
                let item = &self.desk_items[n];
                let group = desk_group(item, &chosen);
                (
                    DESK_GROUPS
                        .iter()
                        .position(|g| *g == group)
                        .unwrap_or(usize::MAX),
                    item.name.to_lowercase(),
                )
            });
        }
        let Some(main) = (0..self.desks.len()).find(|&i| self.desk_number(i) == 0) else {
            return;
        };
        let work = self.icon_area(&self.desks[main]);
        let cell = widgets::icon_cell(self.config.desktop.icon_size_px());
        let cols = (work.w / cell.0).floor().max(1.0) as u32;
        let rows = (work.h / cell.1).floor().max(1.0) as u32;
        let blocked = self.widget_cells(&self.desks[main], work, cols, rows);
        let cells = widgets::place_icons(cols, rows, &blocked, &vec![None; order.len()]);
        self.config.desktop.icon_cells.clear();
        for (slot, &n) in order.iter().enumerate() {
            if let Some((c, r)) = cells[slot] {
                self.config
                    .desktop
                    .icon_cells
                    .insert(self.desk_items[n].id.to_lowercase(), [c, r]);
            }
        }
        self.set_arrange("free");
        self.save_icon_cells();
    }

    fn set_arrange(&mut self, arrange: &str) {
        self.finish_fence_rename(false);
        let arrange = arrange.to_string();
        self.save_config(|c| c.desktop.arrange = arrange);
        self.mark_desks_dirty();
    }

    /// The "Organize" submenu of the desktop's menu (ids 700…).
    pub(super) fn organize_entry(&self) -> Entry {
        if self.config.desktop.layout_locked {
            return Entry::DisabledIcon(word("organize").into(), crate::icons::SORT_BY_ALPHA);
        }
        Entry::SubIcon(
            word("organize").into(),
            crate::icons::SORT_BY_ALPHA,
            vec![
                Entry::Check(700, word("arrange_free").into(), !self.grouped()),
                Entry::Check(701, word("arrange_categories").into(), self.grouped()),
                Entry::Separator,
                Entry::Icon(702, word("sort_name").into(), crate::icons::SORT_BY_ALPHA),
                Entry::Icon(703, word("sort_type").into(), crate::icons::APPS),
            ],
        )
    }

    /// Runs a choice of the "Organize" submenu; `false` if it was not one.
    pub(super) fn organize(&mut self, chosen: u32) -> bool {
        if self.config.desktop.layout_locked { return (700..=703).contains(&chosen); }
        match chosen {
            700 => self.set_arrange("free"),
            701 => self.set_arrange("categories"),
            702 => self.sort_icons(false),
            703 => self.sort_icons(true),
            _ => return false,
        }
        true
    }

    /// Reuse the launcher's text editor; the target comes only from the
    /// menu of the selected physical item, never from arbitrary typed paths.
    fn start_desk_rename(&mut self, id: &str) {
        let Some(name) = self.desk_items.iter().find(|item| item.id == id)
            .and_then(|item| item.path.as_ref())
            .and_then(|path| path.file_name()).map(|name| name.to_string_lossy().to_string()) else { return; };
        if !self.config.launcher.enabled {
            // Explorer remains available if the user disabled our editor.
            if let Some(folder) = PathBuf::from(id).parent() {
                super::desk::open_item(folder.to_string_lossy().to_string());
            }
            return;
        }
        self.open_launcher_at(&format!("renamefile {name}"));
        self.desk_renaming = Some(id.to_string());
    }

    pub(super) fn finish_desk_rename(&mut self, name: &str) {
        let Some(id) = self.desk_renaming.take() else { return; };
        let Some(path) = self.desk_items.iter().find(|item| item.id == id)
            .and_then(|item| item.path.clone()) else { return; };
        if let Some(target) = desktop_items::rename_path(&path, name) {
            let old = id.to_lowercase();
            let new = target.to_string_lossy().to_lowercase();
            if old != new {
                self.save_config(|config| {
                    // The physical rename succeeded, so the identity is
                    // known: update only exact folder references, not icons.
                    crate::modules::launcher::migrate_folder_path(
                        &mut config.bar.folders, &id, target.to_string_lossy().as_ref(),
                    );
                    if let Some(category) = config.desktop.icon_categories.remove(&old) {
                        config.desktop.icon_categories.insert(new.clone(), category);
                    }
                    if let Some(cell) = config.desktop.icon_cells.remove(&old) {
                        config.desktop.icon_cells.insert(new.clone(), cell);
                    }
                });
                if let Some(known) = &mut self.desk_known {
                    known.remove(&old);
                    known.insert(new);
                }
            }
            self.close_keyboard_drawers();
            self.request_desk_items();
        } else {
            self.desk_renaming = Some(id);
            self.launcher.set_status(crate::modules::launcher::Status::Failed(word("desk_rename_failed").into()));
            self.mark_all_dirty();
        }
    }

    /// The menu of the selected items: Windows' own (Open with, Send to,
    /// Copy, Delete…), with "Move to category" when they are grouped.
    pub(super) fn icon_menu(&mut self, i: usize, at: (i32, i32)) {
        let ids = self.desk_selected.clone();
        if ids.is_empty() {
            return;
        }
        // Synthetic IDs are never passed to Explorer, even in a mixed selection.
        let virtual_ids: Vec<String> = ids.iter().filter(|id| norbanner_config::desktop_pin_target(id).is_some()).cloned().collect();
        if !virtual_ids.is_empty() {
            let mut entries = Vec::new();
            if ids.len() == 1 {
                entries.push(Entry::Icon(1, word("open_virtual_app").into(), crate::icons::OPEN_IN_NEW));
            }
            entries.push(Entry::Icon(2, word("unpin_desktop").into(), crate::icons::DELETE));
            match crate::menu::show_entries(self.menu_ctx(), self.desks[i].hwnd, at.0, at.1, &entries) {
                Some(1) if ids.len() == 1 => {
                    if let Some(target) = norbanner_config::desktop_pin_target(&ids[0]) {
                        self.perform(Action::Launch(target.to_owned()));
                    }
                }
                Some(2) => self.remove_desktop_pins(&virtual_ids),
                _ => {}
            }
            return;
        }
        let mut ours = Vec::new();
        const RECYCLE: u32 = 701;
        const REMOVE_CATEGORY: u32 = 898;
        let physical = self.files_of(&ids).len() == ids.len();
        if physical {
            ours.push(Entry::Icon(RECYCLE, word("delete").into(), crate::icons::DELETE));
        }
        if self.grouped() && !self.config.desktop.layout_locked {
            let mut groups: Vec<Entry> = DESK_GROUPS
                .iter()
                .enumerate()
                .map(|(n, g)| Entry::Icon(
                    800 + n as u32,
                    g.display_label(self.config.desktop.fences.get(g.key())).into(),
                    g.glyph(),
                ))
                .collect();
            groups.push(Entry::Separator);
            if ids.iter().any(|id| !is_loose(id, &self.config.desktop.icon_categories)) {
                groups.push(Entry::Icon(REMOVE_CATEGORY, word("remove_from_category").into(), crate::icons::OPEN_IN_NEW));
            }
            groups.push(Entry::Icon(
                899,
                word("guess_category").into(),
                crate::icons::CACHED,
            ));
            ours.push(Entry::SubIcon(
                word("move_to_category").into(),
                crate::icons::FOLDER,
                groups,
            ));
        }
        // A program or shortcut (a game's launcher) can join the bar.
        const PIN: u32 = 700;
        let pinnable = ids.len() == 1 && {
            let lower = ids[0].to_lowercase();
            [".exe", ".lnk", ".url", ".bat", ".cmd"]
                .iter()
                .any(|ext| lower.ends_with(ext))
        };
        if pinnable {
            ours.push(Entry::Icon(
                PIN,
                crate::strings::text().pin_to_bar.into(),
                crate::icons::ADD,
            ));
        }
        let target = if ids.len() == 1 {
            crate::menu::ShellTarget::Item(&ids[0])
        } else {
            crate::menu::ShellTarget::Items(&ids)
        };
        let choice = crate::menu::show_shell(
            self.menu_ctx(),
            self.desks[i].hwnd,
            at.0,
            at.1,
            &target,
            &ours,
            true,
        );
        match choice {
            crate::menu::ShellChoice::Rename if physical && ids.len() == 1 => self.start_desk_rename(&ids[0]),
            crate::menu::ShellChoice::Ours(RECYCLE) if physical => self.put_in_recycle_bin(i, &ids),
            crate::menu::ShellChoice::Ours(REMOVE_CATEGORY) => self.set_category(&ids, Some(LOOSE_CATEGORY)),
            crate::menu::ShellChoice::Ours(899) => self.set_category(&ids, None),
            crate::menu::ShellChoice::Ours(PIN) => self.pin_path(&ids[0]),
            crate::menu::ShellChoice::Ours(n)
                if (800..800 + DESK_GROUPS.len() as u32).contains(&n) =>
            {
                let key = DESK_GROUPS[(n - 800) as usize].key();
                self.set_category(&ids, Some(key));
            }
            _ => {}
        }
        // A copy, delete or rename shows in the folder within a moment.
        self.request_desk_items();
    }
}

fn cell_rect(work: Rect, cell: (f32, f32), c: u32, r: u32) -> Rect {
    Rect::new(
        work.x + c as f32 * cell.0,
        work.y + r as f32 * cell.1,
        cell.0,
        cell.1,
    )
}

fn cell_of_rect(work: Rect, cell: (f32, f32), rect: &Rect) -> (i64, i64) {
    (
        ((rect.x - work.x) / cell.0).round().max(0.0) as i64,
        ((rect.y - work.y) / cell.1).round().max(0.0) as i64,
    )
}

fn cell_at_point(
    work: Rect,
    cell: (f32, f32),
    point: (f32, f32),
    cols: u32,
    rows: u32,
) -> (i64, i64) {
    (
        (((point.0 - work.x) / cell.0).floor() as i64).clamp(0, i64::from(cols) - 1),
        (((point.1 - work.y) / cell.1).floor() as i64).clamp(0, i64::from(rows) - 1),
    )
}

fn band_rect(a: (f32, f32), b: (f32, f32)) -> Rect {
    Rect::new(
        a.0.min(b.0),
        a.1.min(b.1),
        (a.0 - b.0).abs(),
        (a.1 - b.1).abs(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fence_layout_fits_around_widgets_and_reduces_rows() {
        let work = Rect::new(0.0, 0.0, 500.0, 240.0);
        let widget = Rect::new(0.0, 0.0, 310.0, 240.0);
        let want = Rect::new(0.0, 0.0, 184.0, 234.0);
        let (rect, cols) = fit_fence(want, work, &[widget], 2, (84.0, 96.0), 34.0, 8.0, false).unwrap();
        assert_eq!(cols, 2);
        assert!(!widgets::overlaps(rect, &[widget]));
        assert!(rect.right() <= work.right() && rect.bottom() <= work.bottom());
        let small = Rect::new(0.0, 0.0, 220.0, 150.0);
        let (rect, _) = fit_fence(want, small, &[], 2, (84.0, 96.0), 34.0, 8.0, false).unwrap();
        assert_eq!(rect.h, 138.0);
        assert!(fence_spot(want, small, &[]).is_none());
        // A widget occupying every pixel is a deliberate, bounded fallback:
        // the normal desktop paints the category above it rather than hiding it.
        assert!(fit_fence(want, small, &[small], 2, (84.0, 96.0), 34.0, 8.0, false).is_none());
        assert!(fit_fence(want, small, &[], 2, (84.0, 96.0), 34.0, 8.0, false).is_some());
    }

    #[test]
    fn fence_layout_auto_hide_preserves_header_anchor() {
        let reserved = Rect::new(310.0, 250.0, 184.0, 234.0);
        let rolled = visible_fence_rect(reserved, true, 34.0);
        let opened = visible_fence_rect(reserved, false, 34.0);
        assert_eq!((rolled.x, rolled.y, rolled.w), (opened.x, opened.y, opened.w));
        assert_eq!(rolled.h, 34.0);
    }

    #[test]
    fn fence_header_click_has_priority_over_the_resize_corner() {
        for size in [16, 32, 46, 64] {
            let h = FENCE_HEAD * widgets::category_scale(size);
            let folded = Rect::new(10.0, 20.0, 160.0, h);
            assert_eq!(fence_press(folded, (12.0, 20.0 + h * 0.5), size, true), Some(FencePress::Header));
            assert_eq!(fence_press(folded, (168.0, folded.bottom() - 2.0), size, true), Some(FencePress::Header));
            let open = Rect::new(10.0, 20.0, 160.0, h + 100.0);
            assert_eq!(fence_press(open, (168.0, open.bottom() - 2.0), size, true), Some(FencePress::Resize));
            assert_eq!(fence_press(open, (168.0, open.bottom() - 2.0), size, false), None);
        }
    }

    #[test]
    fn fence_header_click_is_distinct_from_drag_and_resize_even_when_locked() {
        let mut drag = FenceDrag {
            key: "apps".into(),
            layer: 0,
            from: (50.0, 15.0),
            start: Rect::new(0.0, 0.0, 160.0, 34.0),
            moved: false,
            resize: false,
            locked: true,
        };
        assert!(fence_click(&drag, (51.0, 15.0), 46));
        assert!(!fence_click(&drag, (60.0, 15.0), 46));
        drag.moved = true;
        assert!(!fence_click(&drag, drag.from, 46));
        drag.moved = false;
        drag.resize = true;
        assert!(!fence_click(&drag, drag.from, 46));
    }

    #[test]
    fn drag_target_uses_the_selected_icon_cell_size() {
        let work = Rect::new(100.0, 50.0, 1200.0, 800.0);
        for size in [16, 32, 46, 64] {
            let cell = widgets::icon_cell(size);
            let point = (work.x + cell.0 * 1.5, work.y + cell.1 * 2.5);

            assert_eq!(cell_at_point(work, cell, point, 4, 4), (1, 2));
        }
    }

    #[test]
    fn drag_target_clamps_to_the_grid_edges() {
        let work = Rect::new(100.0, 50.0, 500.0, 400.0);
        let cell = widgets::icon_cell(32);

        assert_eq!(cell_at_point(work, cell, (0.0, 0.0), 4, 4), (0, 0));
        assert_eq!(cell_at_point(work, cell, (900.0, 900.0), 4, 4), (3, 3));
    }
}

#[cfg(test)]
mod desktop_new_tests {
    use super::*;
    #[test]
    fn desktop_new_only_marks_new_entries_without_an_explicit_choice() {
        let before = ["old.docx".to_string(), "oldfolder".to_string()].into_iter().collect();
        let after = ["old.docx".to_string(), "oldfolder".to_string(), "newfolder".to_string(), "manual.lnk".to_string(), "new.txt".to_string()].into_iter().collect();
        let choices = [("manual.lnk".to_string(), "games".to_string())].into_iter().collect();
        assert_eq!(new_loose_items(&before, &after, &choices), vec!["new.txt".to_string(), "newfolder".to_string()]);
    }
    #[test]
    fn desktop_new_loose_slots_do_not_overlap_and_recover_when_crowded() {
        let cells = place_loose_cells(2, 2, &[true, false, true, true], &[true, false, true, false], &[None, None, None]);
        assert_eq!(cells[0], Some((0,1)));
        assert_eq!(cells[1], Some((1,1)));
        assert!(cells[2].is_some());
        assert_ne!(cells[2], cells[0]);
        assert_ne!(cells[2], cells[1]);
    }
}
