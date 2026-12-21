//! The Wi-Fi panel: a bubble out of the bar beside the network icon, opened
//! by a click on it. The radio's switch and a refresh button on top, the
//! networks around (signal, name, whether it is saved or open, a padlock),
//! and under the chosen one its buttons, with a password field when the
//! network asks for one. A link to Windows' network settings at the foot.

use norbanner_core::geom::Rect;
use norbanner_shell::wifi::{Network, Outcome};
use norbanner_theme::Color;

use crate::{
    actions::Action,
    icons,
    render::paint::TextStyle,
    strings::word,
    tokens::Tokens,
    ui::{Ctx, Ui},
};

/// Limit visible rows, never the number of available networks.
const MAX_ROWS: usize = 7;

fn width(t: &Tokens) -> f32 {
    t.osd_slider_width * 23.0
}

fn header_height(t: &Tokens) -> f32 {
    t.osd_slider_width * 3.0
}

fn row_height(t: &Tokens) -> f32 {
    t.osd_slider_width * 3.3
}

fn field_height(t: &Tokens) -> f32 {
    t.osd_slider_width * 2.8
}

fn button_height(t: &Tokens) -> f32 {
    t.osd_slider_width * 2.5
}

fn note_height(t: &Tokens) -> f32 {
    t.font.smaller * 1.7
}

fn footer_height(t: &Tokens) -> f32 {
    t.osd_slider_width * 2.8
}

/// What shows instead of the list, if anything.
fn message(ctx: &Ctx) -> Option<(&'static str, Option<(&'static str, Action)>)> {
    let view = &ctx.state.wifi;
    let Some(report) = &view.report else {
        return Some((word("wifi_scanning"), None));
    };
    if !report.adapter {
        return Some((word("wifi_no_adapter"), None));
    }
    if !report.on {
        return Some((word("wifi_off"), None));
    }
    if report.networks.is_empty() {
        if !report.location {
            return Some((
                word("wifi_location"),
                Some((word("wifi_open_location"), Action::OpenLocationSettings)),
            ));
        }
        return Some((
            if view.scanning {
                word("wifi_scanning")
            } else {
                word("wifi_none")
            },
            None,
        ));
    }
    None
}

/// The height of the chosen network's part under its row.
fn detail_height(ctx: &Ctx, network: &Network) -> f32 {
    let t = ctx.t;
    let view = &ctx.state.wifi;
    let gap = t.spacing.small;
    if view.joining.as_deref() == Some(network.ssid.as_str()) {
        return note_height(t) + gap;
    }
    let mut h = button_height(t) + gap * 2.0;
    if !network.connected && view.asks_password {
        h += field_height(t) + gap;
    }
    if view.problem.is_some() {
        h += note_height(t);
    }
    h
}

fn networks<'a>(ctx: &Ctx<'a>) -> &'a [Network] {
    ctx.state.wifi.report.as_ref().map(|r| r.networks.as_slice()).unwrap_or_default()
}

#[derive(Debug, PartialEq, Eq)]
struct ListWindow {
    first: usize,
    rows: usize,
    total: usize,
}

fn wifi_list_window(total: usize, first: usize, capacity: usize, selected: Option<usize>) -> ListWindow {
    let rows = total.min(capacity.max(1));
    let mut first = first.min(total.saturating_sub(rows));
    // Keep controls visible after a scan or when expanding a password field.
    if let Some(selected) = selected.filter(|i| *i < total) {
        if selected < first { first = selected; }
        else if selected >= first + rows { first = selected + 1 - rows; }
    }
    ListWindow { first, rows, total }
}

fn navigation_height(t: &Tokens) -> f32 {
    button_height(t) + t.spacing.small * 2.0
}

fn list_layout(ctx: &Ctx, height: f32) -> (ListWindow, f32) {
    let t = ctx.t;
    let list = networks(ctx);
    let selected = ctx.state.wifi.selected.as_deref()
        .and_then(|ssid| list.iter().position(|n| n.ssid == ssid));
    let detail = selected.map_or(0.0, |i| detail_height(ctx, &list[i]));
    let available = height - header_height(t) - footer_height(t) - t.padding.medium * 2.0 - detail;
    let capacity = |space: f32| (((space + 0.01) / row_height(t)).floor() as usize).clamp(1, MAX_ROWS);
    let cap = capacity(available);
    let cap = if list.len() > cap { capacity(available - navigation_height(t)) } else { cap };
    (wifi_list_window(list.len(), ctx.state.wifi.first, cap, selected), detail)
}

pub fn size(ctx: &Ctx, available_height: f32) -> (f32, f32) {
    let t = ctx.t;
    let body = if let Some((_, button)) = message(ctx) {
        row_height(t) * 1.4 + if button.is_some() { button_height(t) + t.spacing.medium } else { 0.0 }
    } else {
        let (window, detail) = list_layout(ctx, available_height);
        row_height(t) * window.rows as f32 + detail
            + if window.total > window.rows { navigation_height(t) } else { 0.0 }
    };
    (
        width(t) + t.padding.medium * 2.0,
        header_height(t) + body + footer_height(t) + t.padding.medium * 2.0,
    )
}

pub fn draw(ui: &mut Ui, rect: Rect) {
    let t = *ui.t;
    let pal = *ui.pal;
    let area = rect.inset(t.padding.medium);
    let msg = message(&ui.ctx());
    let (window, _) = list_layout(&ui.ctx(), rect.h);
    let list: Vec<Network> = networks(&ui.ctx()).iter()
        .skip(window.first).take(window.rows).cloned().collect();
    let report_on = ui.state.wifi.report.as_ref().is_some_and(|r| r.on);
    let adapter = ui.state.wifi.report.as_ref().is_none_or(|r| r.adapter);
    let busy = ui.state.wifi.scanning || ui.state.wifi.joining.is_some();

    // Header: the title, refresh, and the radio's switch.
    let head = Rect::new(area.x, area.y, area.w, header_height(&t));
    let (_, hcy) = head.center();
    ui.p.text(
        "Wi-Fi",
        Rect::new(head.x + t.spacing.small, head.y, head.w / 2.0, head.h),
        TextStyle::new(t.font.normal * 1.15).weight(700.0),
        pal.on_surface,
    );
    let switch_w = t.osd_slider_width * 3.2;
    let switch_h = t.osd_slider_width * 1.8;
    let switch = Rect::new(
        head.right() - switch_w - t.spacing.small,
        hcy - switch_h / 2.0,
        switch_w,
        switch_h,
    );
    if adapter {
        toggle(ui, switch, report_on);
        ui.click(switch.inset(-4.0), Action::WifiRadio(!report_on));
    }
    let refresh = t.icon.small * 1.5;
    let r = Rect::new(
        switch.x - t.spacing.medium - refresh,
        hcy - refresh / 2.0,
        refresh,
        refresh,
    );
    if ui.hovered(r) {
        ui.p.rect(r, refresh / 2.0, pal.on_surface.with_alpha(0.1));
    }
    ui.click(r, Action::WifiRefresh);
    let (rcx, rcy) = r.center();
    let turn = if busy { spin(ui) } else { 0.0 };
    ui.p.rotated(turn, rcx, rcy, |p| {
        p.icon(
            icons::CACHED,
            rcx,
            rcy,
            t.icon.small,
            0.0,
            pal.on_surface_variant,
        );
    });

    let mut y = head.bottom();
    if let Some((text, button)) = msg {
        let h = row_height(&t) * 1.4;
        ui.p.text(
            text,
            Rect::new(
                area.x + t.spacing.small,
                y,
                area.w - t.spacing.small * 2.0,
                h,
            ),
            TextStyle::new(t.font.small).wrap(),
            pal.on_surface_variant,
        );
        y += h;
        if let Some((label, action)) = button {
            let b = Rect::new(
                area.x + t.spacing.small,
                y,
                area.w * 0.55,
                button_height(&t),
            );
            pill(ui, b, label, true, action);
        }
    } else {
        let selected = ui.state.wifi.selected.clone();
        if window.total > window.rows {
            let scroll_area = Rect::new(area.x, y, area.w, (area.bottom() - footer_height(&t) - y).max(0.0));
            ui.scroll(scroll_area, Action::WifiListScroll { first: window.first, rows: window.rows });
        }
        for network in list {
            let row = Rect::new(area.x, y, area.w, row_height(&t));
            let open = selected.as_deref() == Some(network.ssid.as_str());
            network_row(ui, row, &network, open);
            y += row.h;
            if open {
                let h = detail_height(&ui.ctx(), &network);
                detail(ui, Rect::new(area.x, y, area.w, h), &network);
                y += h;
            }
        }
        if window.total > window.rows {
            let nav = Rect::new(area.x, y, area.w, navigation_height(&t));
            draw_navigation(ui, nav, &window);
        }
    }

    // Foot: Windows' own network settings.
    let foot = Rect::new(
        area.x,
        area.bottom() - footer_height(&t),
        area.w,
        footer_height(&t),
    );
    ui.p.rect(
        Rect::new(
            foot.x + t.spacing.small,
            foot.y,
            foot.w - t.spacing.small * 2.0,
            1.0,
        ),
        0.0,
        pal.outline_variant,
    );
    let style = TextStyle::new(t.font.smaller).weight(600.0);
    let label = word("wifi_settings");
    let (lw, _) = ui.p.measure(label, style);
    let link = Rect::new(
        foot.x + t.spacing.small,
        foot.y + t.spacing.small,
        lw + t.icon.small * 1.6,
        foot.h - t.spacing.small * 1.5,
    );
    ui.p.rect(link, link.h / 2.0, ui.layer);
    ui.p.outline(link, link.h / 2.0, 1.0, pal.primary.with_alpha(0.35));
    ui.button(link, link.h / 2.0, pal.primary, Action::OpenNetworkSettings);
    let (_, lcy) = link.center();
    ui.p.icon(
        icons::SETTINGS,
        link.x + t.icon.small * 0.6,
        lcy,
        t.icon.small * 0.8,
        0.0,
        pal.primary,
    );
    ui.p.text(
        label,
        Rect::new(link.x + t.icon.small * 1.3, link.y, lw + 4.0, link.h),
        style,
        pal.primary,
    );
}

/// Visible, clickable alternative to the wheel.
fn draw_navigation(ui: &mut Ui, nav: Rect, window: &ListWindow) {
    let t = *ui.t;
    let pal = *ui.pal;
    let h = button_height(&t);
    let w = h * 1.8;
    let y = nav.y + t.spacing.small;
    let prev = Rect::new(nav.x + t.spacing.small, y, w, h);
    let next = Rect::new(nav.right() - t.spacing.small - w, y, w, h);
    let end = window.first + window.rows;
    let max_first = window.total - window.rows;
    for (button, label, enabled, first) in [
        (prev, "↑", window.first > 0, window.first.saturating_sub(window.rows)),
        (next, "↓", end < window.total, (window.first + window.rows).min(max_first)),
    ] {
        if enabled {
            pill(ui, button, label, true, Action::WifiListScroll { first, rows: window.rows });
        } else {
            ui.p.text(label, button, TextStyle::new(t.font.small).center(), pal.on_surface_variant.with_alpha(0.35));
        }
    }
    let range = format!("{}–{} / {}", window.first + 1, end, window.total);
    ui.p.text(
        &range,
        Rect::new(prev.right(), y, (next.x - prev.right()).max(0.0), h),
        TextStyle::new(t.font.smaller).center(),
        pal.on_surface_variant,
    );
}

/// Degrees for a spinning icon, a turn a second.
pub(crate) fn spin(ui: &Ui) -> f32 {
    static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    let start = *START.get_or_init(|| ui.now);
    (ui.now.duration_since(start).as_secs_f32() * 360.0) % 360.0
}

fn bars_icon(bars: u8) -> char {
    match bars {
        0 => icons::SIGNAL_WIFI_0_BAR,
        1 => icons::NETWORK_WIFI_1_BAR,
        2 => icons::NETWORK_WIFI_2_BAR,
        3 => icons::NETWORK_WIFI_3_BAR,
        _ => icons::SIGNAL_WIFI_4_BAR,
    }
}

fn network_row(ui: &mut Ui, row: Rect, network: &Network, open: bool) {
    let t = *ui.t;
    let pal = *ui.pal;
    let over = ui.hovered(row);
    if open || over {
        ui.p.rect(row, t.rounding.medium, ui.layer);
    }
    ui.click(row, Action::WifiSelect(network.ssid.clone()));
    let (_, cy) = row.center();
    // Signal, in the accent when connected.
    let ix = row.x + t.spacing.small + t.icon.small * 0.7;
    let well = t.icon.small * 1.5;
    if network.connected {
        ui.p.circle(ix, cy, well / 2.0, pal.primary);
    }
    ui.p.icon(
        bars_icon(network.bars),
        ix,
        cy,
        t.icon.small,
        1.0,
        if network.connected {
            pal.on_primary
        } else {
            pal.on_surface
        },
    );
    // Name, and under it what it is.
    let x = ix + well / 2.0 + t.spacing.medium;
    let lock_w = if network.secured {
        t.icon.small * 1.4
    } else {
        0.0
    };
    let w = (row.right() - x - lock_w - t.spacing.small).max(0.0);
    let name_h = t.font.small * 1.5;
    let top = cy - name_h * 0.9;
    ui.p.text(
        &network.ssid,
        Rect::new(x, top, w, name_h),
        TextStyle::new(t.font.small).weight(if network.connected { 700.0 } else { 550.0 }),
        pal.on_surface,
    );
    let kind = if network.connected {
        word("wifi_connected")
    } else if network.saved {
        word("wifi_saved")
    } else if network.secured {
        word("wifi_secured")
    } else {
        word("wifi_open_network")
    };
    ui.p.text(
        kind,
        Rect::new(x, top + name_h, w, t.font.smaller * 1.4),
        TextStyle::new(t.font.smaller),
        if network.connected {
            pal.primary
        } else {
            pal.on_surface_variant
        },
    );
    if network.secured {
        ui.p.icon(
            icons::LOCK,
            row.right() - t.spacing.small - t.icon.small * 0.6,
            cy,
            t.icon.small * 0.8,
            0.0,
            pal.on_surface_variant,
        );
    }
}

/// The chosen network's part: what is happening, the password field, the
/// buttons.
fn detail(ui: &mut Ui, rect: Rect, network: &Network) {
    let t = *ui.t;
    let pal = *ui.pal;
    let view = ui.state.wifi.light();
    let gap = t.spacing.small;
    let x = rect.x + t.spacing.medium;
    let w = rect.w - t.spacing.medium * 2.0;
    let mut y = rect.y + gap;
    if view.joining.as_deref() == Some(network.ssid.as_str()) {
        ui.p.text(
            word("wifi_joining"),
            Rect::new(x, rect.y, w, note_height(&t)),
            TextStyle::new(t.font.smaller).weight(600.0),
            pal.primary,
        );
        return;
    }
    if !network.connected && view.asks_password {
        password_field(ui, Rect::new(x, y, w, field_height(&t)), &view);
        y += field_height(&t) + gap;
    }
    if let Some(problem) = view.problem {
        let text = match problem {
            Outcome::WrongPassword => word("wifi_wrong"),
            Outcome::Unavailable => word("wifi_unavailable"),
            _ => word("wifi_failed"),
        };
        ui.p.text(
            text,
            Rect::new(x, y - gap * 0.5, w, note_height(&t)),
            TextStyle::new(t.font.smaller).weight(600.0),
            pal.error,
        );
        y += note_height(&t);
    }
    let bh = button_height(&t);
    let half = (w - gap) / 2.0;
    if network.connected {
        pill(
            ui,
            Rect::new(x, y, half, bh),
            word("wifi_disconnect"),
            false,
            Action::WifiDisconnect,
        );
        pill(
            ui,
            Rect::new(x + half + gap, y, half, bh),
            word("wifi_forget"),
            false,
            Action::WifiForget(network.ssid.clone()),
        );
    } else if network.saved {
        pill(
            ui,
            Rect::new(x, y, half, bh),
            word("wifi_connect"),
            true,
            Action::WifiConnect,
        );
        pill(
            ui,
            Rect::new(x + half + gap, y, half, bh),
            word("wifi_forget"),
            false,
            Action::WifiForget(network.ssid.clone()),
        );
    } else {
        pill(
            ui,
            Rect::new(x, y, w, bh),
            word("wifi_connect"),
            true,
            Action::WifiConnect,
        );
    }
}

/// The password field: dots (or the text when shown), a caret, and an eye
/// to show or hide it.
fn password_field(ui: &mut Ui, r: Rect, view: &crate::state::WifiLight) {
    let t = *ui.t;
    let pal = *ui.pal;
    ui.p.rect(r, r.h / 2.0, ui.layer);
    ui.p.outline(r, r.h / 2.0, 1.5, pal.primary);
    let eye = r.h * 0.8;
    let eye_rect = Rect::new(
        r.right() - eye - r.h * 0.15,
        r.y + (r.h - eye) / 2.0,
        eye,
        eye,
    );
    let text_x = r.x + r.h * 0.45;
    let text_w = (eye_rect.x - text_x - t.spacing.small).max(0.0);
    let style = TextStyle::new(t.font.small);
    if view.length == 0 {
        ui.p.text(
            word("wifi_password"),
            Rect::new(text_x, r.y, text_w, r.h),
            style,
            pal.on_surface_variant.with_alpha(0.7),
        );
    }
    let shown = if view.reveal {
        view.shown.clone()
    } else {
        "•".repeat(view.length)
    };
    let (tw, _) = ui.p.measure(&shown, style);
    // Long passwords scroll: the end (where the caret is) stays in sight.
    let offset = (tw - text_w + 4.0).max(0.0);
    ui.p.clip(Rect::new(text_x, r.y, text_w, r.h));
    ui.p.text(
        &shown,
        Rect::new(text_x - offset, r.y, tw + 4.0, r.h),
        style,
        pal.on_surface,
    );
    let caret_x = text_x - offset + if view.length == 0 { 0.0 } else { tw } + 1.0;
    ui.p.rect(
        Rect::new(caret_x, r.y + r.h * 0.25, 1.5, r.h * 0.5),
        0.0,
        pal.primary,
    );
    ui.p.unclip();
    if ui.hovered(eye_rect) {
        ui.p.rect(eye_rect, eye / 2.0, pal.on_surface.with_alpha(0.1));
    }
    ui.click(eye_rect, Action::WifiReveal);
    let (ecx, ecy) = eye_rect.center();
    eye_glyph(
        ui,
        ecx,
        ecy,
        eye * 0.55,
        pal.on_surface_variant,
        view.reveal,
    );
}

/// An eye, drawn: an almond, its pupil, and a stroke through it while the
/// password is hidden.
fn eye_glyph(ui: &mut Ui, cx: f32, cy: f32, size: f32, c: Color, open: bool) {
    let w = size;
    let h = size * 0.55;
    let stroke = (size * 0.1).max(1.4);
    // The almond: its outline, point by point (pointed at both ends).
    let steps = 24;
    let point = |i: usize| {
        let a = i as f32 / steps as f32 * std::f32::consts::TAU;
        let (sin, cos) = a.sin_cos();
        // A lens: the height thins towards the corners.
        (
            cx + cos * w / 2.0,
            cy + sin * h / 2.0 * (1.0 - 0.35 * cos * cos),
        )
    };
    for i in 0..steps {
        ui.p.line(point(i), point(i + 1), stroke, c);
    }
    ui.p.circle(cx, cy, h * 0.32, c);
    if !open {
        ui.p.line(
            (cx - w * 0.5, cy + h * 0.75),
            (cx + w * 0.5, cy - h * 0.75),
            stroke,
            c,
        );
    }
}

/// A switch: a track and a knob, on to the right in the accent.
pub(crate) fn toggle(ui: &mut Ui, r: Rect, on: bool) {
    let pal = *ui.pal;
    let knob = r.h * 0.36;
    if on {
        ui.p.rect(r, r.h / 2.0, pal.primary);
        ui.p.circle(r.right() - r.h / 2.0, r.y + r.h / 2.0, knob, pal.on_primary);
    } else {
        ui.p.rect(r, r.h / 2.0, ui.layer);
        ui.p.outline(r, r.h / 2.0, 1.5, pal.outline);
        ui.p.circle(r.x + r.h / 2.0, r.y + r.h / 2.0, knob * 0.75, pal.outline);
    }
}

/// A pill button: filled in the accent, or tonal.
pub(crate) fn pill(ui: &mut Ui, r: Rect, label: &str, primary: bool, action: Action) {
    let t = *ui.t;
    let pal = *ui.pal;
    let over = ui.hovered(r);
    let (fill, ink) = if primary {
        (ui.layer, pal.primary)
    } else {
        (ui.layer, pal.on_surface)
    };
    if over {
        ui.p.glow(r, r.h / 2.0, fill.with_alpha(0.35), 6.0);
    }
    ui.p.rect(r, r.h / 2.0, fill);
    ui.p.outline(r, r.h / 2.0, 1.0, pal.primary.with_alpha(0.35));
    if over {
        ui.p.rect(r, r.h / 2.0, ink.with_alpha(0.08));
    }
    ui.click(r, action);
    ui.p.text(
        label,
        r,
        TextStyle::new(t.font.smaller).weight(650.0).center(),
        ink,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wifi_list_reaches_every_network_and_keeps_rows_bounded() {
        for total in [0, 1, 7, 8, 17, 51] {
            for capacity in [1, 3, MAX_ROWS] {
                let mut covered = vec![false; total];
                for requested in 0..=total {
                    let w = wifi_list_window(total, requested, capacity, None);
                    assert!(w.rows <= capacity);
                    assert!(w.first + w.rows <= total);
                    covered[w.first..w.first + w.rows].fill(true);
                }
                assert!(covered.into_iter().all(|seen| seen));
            }
        }
    }

    #[test]
    fn wifi_list_keeps_selected_row_visible_after_resize_or_scan() {
        assert_eq!(wifi_list_window(20, 0, 7, Some(19)).first, 13);
        assert_eq!(wifi_list_window(20, 10, 3, Some(3)).first, 3);
        assert_eq!(wifi_list_window(20, 10, 3, Some(12)).first, 10);
        assert_eq!(wifi_list_window(2, 12, 7, None).first, 0);
    }
}
