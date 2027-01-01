//! Native lifecycle animation. The mascot uses the actual adaptive brand
//! outline and transparent face cutouts, not a video or a second renderer.
use std::{f32::consts::{PI, TAU}, path::Path, time::Instant};
use norbanner_core::geom::Rect;
use norbanner_theme::Color;
use crate::{actions::Action, render::paint::{Painter, TextStyle}, ui::Ui};


#[derive(Clone, Copy, Debug)]
pub enum Overlay {
    Greeting(Instant),
    Wake(Instant),
    Landing(Instant, Pose),
    Habitual(Instant),
    Bye(Instant),
}
#[derive(Clone, Copy, Debug)]
pub struct Pose {
    y: f32,
    scale: f32,
    stretch: f32,
    eye: f32,
    tilt: f32,
    mouth: f32,
    alpha: f32,
}

pub fn welcome_seen(config: &Path) -> bool {
    config.with_file_name("mewons-welcome-v1.seen").is_file()
}

pub fn mark_welcome_seen(config: &Path) {
    let marker = config.with_file_name("mewons-welcome-v1.seen");
    if let Some(dir) = marker.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Err(error) = std::fs::write(marker, b"1\n") {
        norbanner_shell::log::line(&format!("Could not remember Mewon's welcome: {error}"));
    }
}

const HABITUAL_DURATION: f32 = 1.08;
const FAREWELL_DURATION: f32 = 1.25;

impl Overlay {
    /// First-run welcome preserves its expressive beats; routine startup and
    /// exit follow wall time so a dropped frame cannot delay the desktop.
    pub fn frame_clock(self, previous: Option<Instant>, now: Instant) -> Self {
        if previous.is_some() && matches!(self, Self::Habitual(_) | Self::Bye(_)) {
            return self;
        }
        let shift = previous.map(|p| now.saturating_duration_since(p)
            .saturating_sub(std::time::Duration::from_millis(80)));
        let start = |s: Instant| match shift {
            None => now,
            Some(d) => s.checked_add(d).unwrap_or(now).min(now),
        };
        match self {
            Self::Greeting(s) => Self::Greeting(start(s)),
            Self::Wake(s) => Self::Wake(start(s)),
            Self::Landing(s, p) => Self::Landing(start(s), p),
            Self::Habitual(s) => Self::Habitual(start(s)),
            Self::Bye(s) => Self::Bye(start(s)),
        }
    }
    pub fn elapsed(self, now: Instant) -> f32 {
        let start = match self {
            Self::Greeting(s) | Self::Wake(s) | Self::Landing(s, _) | Self::Habitual(s) | Self::Bye(s) => s,
        };
        now.saturating_duration_since(start).as_secs_f32()
    }
    fn timeline(self, now: Instant) -> f32 {
        let t = self.elapsed(now);
        match self {
            Self::Habitual(_) => t * (2.30 / HABITUAL_DURATION),
            Self::Bye(_) => t * (1.68 / FAREWELL_DURATION),
            _ => t,
        }
    }
    pub fn waiting(self, now: Instant) -> bool {
        match self {
            Self::Greeting(_) => self.elapsed(now) >= 0.85,
            Self::Wake(_) => self.elapsed(now) >= 2.44,
            _ => false,
        }
    }
    pub fn advance(self, now: Instant) -> Self {
        if !self.waiting(now) { return self; }
        match self {
            Self::Greeting(_) => Self::Wake(now),
            Self::Wake(_) => Self::Landing(now, wake(self.elapsed(now))),
            _ => self,
        }
    }
    pub fn done(self, now: Instant) -> bool {
        let t = self.timeline(now);
        match self {
            Self::Landing(..) => t >= 1.43,
            Self::Habitual(_) => t >= 2.30,
            Self::Bye(_) => t >= 1.68,
            _ => false,
        }
    }
    pub fn is_welcome(self) -> bool {
        matches!(self, Self::Greeting(_) | Self::Wake(_) | Self::Landing(..))
    }
    pub fn shell_visibility(self, now: Instant) -> f32 {
        let t = self.timeline(now);
        match self {
            Self::Greeting(_) | Self::Wake(_) => 0.0,
            Self::Landing(..) => ramp(t, 0.98, 1.43),
            // Routine mascot is decorative over an already-presented desktop.
            Self::Habitual(_) => 1.0,
            Self::Bye(_) => 1.0 - ramp(t, 0.0, 0.50),
        }
    }
}

fn ramp(t: f32, a: f32, b: f32) -> f32 {
    let x = ((t-a)/(b-a)).clamp(0.0,1.0);
    x*x*(3.0-2.0*x)
}
fn out(x: f32) -> f32 { 1.0-(1.0-x.clamp(0.0,1.0)).powi(3) }
fn mix(a: f32,b: f32,t: f32) -> f32 { a+(b-a)*t }
fn beat(t: f32,a: f32,b: f32) -> f32 {
    if t<=a || t>=b { 0.0 } else { (PI*(t-a)/(b-a)).sin().powi(2) }
}
fn pop(t: f32,start: f32,length: f32) -> f32 {
    let u=((t-start)/length).clamp(0.0,1.0);
    -(TAU*u).sin()*(PI*u).sin()*(-0.48*u).exp()
}
fn wake(t: f32) -> Pose {
    let a=out(t/0.48);
    let p=pop(t,0.23,0.62);
    let dip=beat(t,0.85,1.27);
    let rise=beat(t,1.12,1.84);
    let back=beat(t,1.65,1.95);
    let bow=beat(t,1.82,2.42);
    let straighten=beat(t,2.35,2.81);
    let idle=(t-3.41).max(0.0);
    let floating=ramp(t,2.81,3.41);
    let periodic=if t>=3.41 { pop(idle%3.5,1.3,0.62) } else { 0.0 };
    Pose {
        y:mix(450.0,407.0,a)-34.0*p+17.0*dip-23.0*rise+7.0*back+29.0*bow-8.0*straighten
            -5.0*(idle*TAU/3.5).sin()*floating-34.0*periodic,
        scale:mix(3.9,0.595,a),
        stretch:1.0+0.23*p-0.055*dip+0.072*rise-0.018*back-0.088*bow+0.034*straighten+0.23*periodic,
        eye:ramp(t,1.91,2.24)+ramp(t,2.84,3.41),
        tilt:-0.40*ramp(t,0.9,1.50)-0.27*ramp(t,1.50,1.91)+0.67*ramp(t,1.91,2.24),
        mouth:beat(t,1.07,1.92),
        alpha:1.0,
    }
}
fn landing(t:f32,initial:Pose)->Pose {
    let s=pop(t,0.36,0.60);
    let drop=ramp(t,0.64,0.99);
    Pose {y:mix(initial.y,1060.0,drop)-38.0*s,
        scale:initial.scale*(1.0-0.25*drop),
        stretch:mix(initial.stretch,1.0,ramp(t,0.0,0.29))+0.30*s+0.14*drop,
        eye:initial.eye*(1.0-ramp(t,0.0,0.43)),
        tilt:initial.tilt*(1.0-ramp(t,0.0,0.43)),
        mouth:0.0,alpha:1.0-ramp(t,0.90,1.04)}
}
/// Progress for the routine jump, independent of the welcome/farewell clocks.
pub(crate) fn jump_progress(overlay: Overlay, now: Instant) -> Option<f32> {
    match overlay {
        Overlay::Habitual(_) => Some((overlay.elapsed(now) / HABITUAL_DURATION).clamp(0.0, 1.0)),
        _ => None,
    }
}

/// The real logo's square, in logical monitor coordinates. Its transparent
/// padding and fitted aspect ratio are preserved by drawing the same bitmap.
#[derive(Clone, Copy, Debug)]
pub(crate) struct JumpPose {
    pub rect: Rect,
    pub sx: f32,
    pub sy: f32,
    pub degrees: f32,
    pub shadow: f32,
}

pub(crate) fn fully_inside(rect: Rect, bounds: Rect) -> bool {
    rect.w > 0.0 && rect.h > 0.0 && rect.x >= bounds.x - 0.01
        && rect.y >= bounds.y - 0.01 && rect.right() <= bounds.right() + 0.01
        && rect.bottom() <= bounds.bottom() + 0.01
}

/// Smooth interpolation between the approved millisecond keyframes.
fn jump_key(t: f32, keys: &[(f32, f32)]) -> f32 {
    for pair in keys.windows(2) {
        let (start, from) = pair[0];
        let (end, to) = pair[1];
        if t <= end {
            return mix(from, to, ramp(t, start, end));
        }
    }
    keys.last().map_or(0.0, |&(_, value)| value)
}

/// The on-screen trajectory is the approved 1.08-second preview: enter from
/// the monitor's lower edge, grow to the original near-bar apex, turn around
/// the artwork's own centre, return to the measured button, and rebound once.
/// The entire pose is analytic; no frame buffers, video or extra process.
pub(crate) fn jump_pose(anchor: Rect, bounds: Rect, side: norbanner_config::Side, t: f32) -> JumpPose {
    use norbanner_config::Side;
    if t >= 1.0 {
        return JumpPose { rect: anchor, sx: 1.0, sy: 1.0, degrees: 0.0, shadow: 0.0 };
    }
    let t = t.clamp(0.0, 1.0) * 1080.0;
    let (ox, oy) = anchor.center();
    let size = anchor.w.max(anchor.h).max(1.0);
    let span = bounds.w.min(bounds.h).max(1.0);
    // These are the original startup jump's scale and distance limits.
    let max_scale = (span * 0.23 / size).clamp(1.0, 3.2);
    let peak = size * max_scale;
    let travel = (span * 0.22).min(size * 5.5);
    let (ax, ay) = match side {
        Side::Left => (ox + travel, oy),
        Side::Right => (ox - travel, oy),
        Side::Top => (ox, oy + travel),
        Side::Bottom => (ox, oy - travel),
    };
    let keep_inside = |v: f32, start: f32, span: f32, half: f32| {
        if half * 2.0 >= span { start + span * 0.5 }
        else { v.clamp(start + half, start + span - half) }
    };
    // Keep the rotating apex clear of edges even on narrow displays or
    // when the logo is next to a corner. No horizontal drift on the ordinary
    // bottom bar. The entry is still from the monitor's lower edge for every side.
    let half_safe = peak * 0.66;
    let ax = keep_inside(ax, bounds.x, bounds.w, half_safe);
    let ay = keep_inside(ay, bounds.y, bounds.h, half_safe);
    // Scale the small overshoots by the real icon size instead of DPI pixels.
    let q = size / 24.0;
    let (cx, cy, scale, sx, sy, degrees, shadow) = if t < 260.0 {
        let u = t / 260.0;
        let p = 1.0 - (1.0 - u).powi(2);
        let y = mix(bounds.bottom() + peak * 0.20 + 4.0*q, ay, p);
        (ax, y, max_scale * mix(0.40, 1.0, p),
            1.0 - 0.055*(PI*u).sin(), 1.0 + 0.09*(PI*u).sin(),
            mix(0.0, -14.0, ramp(u, 0.0, 1.0)), p)
    } else if t < 620.0 {
        (ax, ay + q*jump_key(t, &[(260.0,0.0),(320.0,4.0),(420.0,-3.0),(515.0,2.0),(620.0,0.0)]),
            max_scale*jump_key(t, &[(260.0,1.0),(340.0,1.025),(420.0,0.995),(515.0,1.006),(620.0,1.0)]),
            jump_key(t, &[(260.0,1.0),(320.0,1.045),(400.0,0.98),(490.0,1.025),(550.0,1.0),(620.0,1.0)]),
            jump_key(t, &[(260.0,1.0),(320.0,0.955),(400.0,1.02),(490.0,0.975),(550.0,1.0),(620.0,1.0)]),
            jump_key(t, &[(260.0,-14.0),(350.0,14.0),(450.0,-8.5),(535.0,4.0),(620.0,0.0)]), 1.0)
    } else if t < 900.0 {
        let u = (t-620.0)/280.0;
        let p = ramp(t, 620.0, 900.0);
        (mix(ax, ox, p), mix(ay, oy, p), mix(max_scale, 1.0, p),
            1.0 - 0.02*(PI*u).sin(), 1.0 + 0.05*(PI*u).sin(), 0.0, 1.0-p)
    } else {
        // A single small 5.5px-equivalent bounce, in the direction away
        // from the actual bar; the bottom bar matches the approved preview.
        let bounce = q*jump_key(t, &[(900.0,0.0),(925.0,2.0),(978.0,-5.5),(1042.0,0.8),(1080.0,0.0)]);
        let (dx,dy) = match side {
            Side::Bottom => (0.0,bounce), Side::Top => (0.0,-bounce),
            Side::Left => (-bounce,0.0), Side::Right => (bounce,0.0),
        };
        let across = jump_key(t, &[(900.0,1.0),(925.0,1.16),(978.0,0.97),(1042.0,1.04),(1080.0,1.0)]);
        let normal = jump_key(t, &[(900.0,1.0),(925.0,0.83),(978.0,1.06),(1042.0,0.96),(1080.0,1.0)]);
        let (sx,sy) = match side {
            Side::Top | Side::Bottom => (across,normal), Side::Left | Side::Right => (normal,across),
        };
        (ox+dx, oy+dy,
            jump_key(t, &[(900.0,1.0),(925.0,0.99),(978.0,1.04),(1042.0,0.995),(1080.0,1.0)]),
            sx, sy, 0.0, 0.0)
    };
    let (w,h) = (anchor.w * scale, anchor.h * scale);
    // Match the draw order (scale then rotate), and clamp the rotated
    // footprint. Only the deliberate rising entrance may be below the screen.
    let (sin,cos) = degrees.to_radians().sin_cos();
    let hw = (w*sx*cos.abs() + h*sy*sin.abs()) * 0.5;
    let hh = (w*sx*sin.abs() + h*sy*cos.abs()) * 0.5;
    let cx = keep_inside(cx, bounds.x, bounds.w, hw);
    let cy = if t < 260.0 { cy.max(bounds.y + hh) }
        else { keep_inside(cy, bounds.y, bounds.h, hh) };
    JumpPose { rect: Rect::new(cx-w*0.5, cy-h*0.5, w,h), sx,sy,degrees,shadow }
}

fn rgba(r:f32,g:f32,b:f32,a:f32)->Color { Color::rgba(r,g,b,a) }
fn white(a:f32)->Color {rgba(0.956,0.963,1.0,a)}
fn unit(r:Rect)->f32 { (r.w/1600.0).min(r.h/900.0) }
fn eye_points(a:&[(f32,f32)],b:&[(f32,f32)],c:&[(f32,f32)],expr:f32,angle:f32)->Vec<(f32,f32)> {
    let (a,b,t)=if expr<=1.0 {(a,b,expr)} else {(b,c,expr-1.0)};
    let mut v:Vec<_>=a.iter().zip(b).map(|(a,b)|(mix(a.0,b.0,t),mix(a.1,b.1,t))).collect();
    let (cx,cy)=v.iter().fold((0.0,0.0),|(x,y),p|(x+p.0,y+p.1));
    let (cx,cy)=(cx/v.len() as f32,cy/v.len() as f32);
    let (sin,cos)=angle.sin_cos();
    for p in &mut v {
        let x=p.0-cx;let y=p.1-cy;
        *p=(cx+x*cos-y*sin,cy+x*sin+y*cos);
    }
    v
}
fn mascot(p:&mut Painter, at:(f32,f32), pose:Pose, u:f32) {
    if pose.alpha<=0.003 || pose.scale<=0.0 { return; }
    let sx=pose.scale*u/pose.stretch.sqrt();
    let sy=pose.scale*u*pose.stretch;
    let transform=|(x,y):(f32,f32)|(at.0+(x-518.1)*sx,at.1+(y-517.35)*sy);
    let mut contours=vec![BODY.iter().copied().map(transform).collect::<Vec<_>>()];
    contours.push(eye_points(CLOSED_L,OPEN_L,SMILE_L,pose.eye,pose.tilt).into_iter().map(transform).collect());
    contours.push(eye_points(CLOSED_R,OPEN_R,SMILE_R,pose.eye,-pose.tilt).into_iter().map(transform).collect());
    if pose.mouth>0.015 {
        contours.push((0..48).map(|j| {
            let a=j as f32*TAU/48.0;
            transform((518.0+56.0*pose.mouth.sqrt()*a.cos(),829.0+44.0*pose.mouth*a.sin()))
        }).collect());
    }
    p.animation_contours(&contours,white(pose.alpha));
}

/// The same wallpaper source the desktop and its frosted panels use.
/// A video or an external wallpaper engine stays visible through clear
/// glass: a thumbnail of a moving wallpaper is never painted over it.
struct LifecycleGlass<'a> {
    sharp: Option<(u64, &'a norbanner_shell::icons::IconImage)>,
    blurred: Option<(u64, &'a norbanner_shell::icons::IconImage)>,
    tint: Color,
}
fn uses_still_glass(config: &norbanner_config::Config, state: &crate::state::SystemState) -> bool {
    crate::ui::still_wallpaper(config, state)
        && !state.engine
        && !(config.desktop.sample_screen && !config.desktop.wallpaper)
}
impl<'a> LifecycleGlass<'a> {
    fn from_ui(ui: &Ui<'a, '_>) -> Self {
        let state: &'a crate::state::SystemState = ui.state;
        let still = uses_still_glass(ui.config, state);
        let sharp = if still {
            state.wallpaper.as_ref().map(|(n, image)| (
                crate::state::image_key(&format!("desk-wallpaper:{n}")), image.as_ref(),
            ))
        } else { None };
        let blurred = if still {
            state.backdrop.as_ref().map(|(n, image)| (
                crate::state::image_key(&format!("desk-glass:{n}")), image.as_ref(),
            ))
        } else { None };
        // A restrained neutral version of the active theme, rather than the
        // blue mockup. The shade keeps the unchanged white/lime ink readable
        // even when the desktop is bright. Nothing is made completely opaque.
        let surface = ui.pal.surface;
        let tint = rgba(
            0.018 + 0.16 * surface.r,
            0.018 + 0.16 * surface.g,
            0.018 + 0.16 * surface.b,
            0.32,
        );
        Self { sharp, blurred, tint }
    }

    /// Draw against the real desktop. The cached small blurred texture
    /// is reused, never decoded, captured or blurred again per frame.
    /// `projected` is its virtual position while the scene contracts;
    /// the caller's silhouette clip determines the glass' visible outline.
    fn paint(&self, p: &mut Painter, bounds: Rect, projected: Rect, alpha: f32, t: f32) {
        p.faded(alpha, |p| {
            if let Some((key, image)) = self.sharp {
                p.faded(0.72, |p| p.image_window(key, image, projected, bounds, 0.0));
            }
            if let Some((key, image)) = self.blurred {
                p.faded(0.66, |p| p.image_window(key, image, projected, bounds, 0.0));
            }
            // Moving wallpaper (and the brief period before wallpaper
            // assets arrive) uses the same live translucent veil as panels.
            p.rect(bounds, 0.0, self.tint);
            p.rect_vgradient(bounds, 0.0, white(0.045), rgba(0.0, 0.0, 0.0, 0.09));
            let (cx, cy) = projected.center();
            let reach = projected.w.hypot(projected.h) * 0.65;
            p.radial(
                cx + projected.w * 0.25 * (t * 0.45).cos(),
                cy - projected.h * 0.30,
                reach,
                &[(0.0, white(0.065)), (0.52, white(0.018)), (1.0, white(0.0))],
            );
        });
    }
}

fn glass_rect(r: Rect, at: (f32, f32), scale: f32) -> Rect {
    Rect::new(at.0 - r.w * scale * 0.5, at.1 - r.h * scale * 0.5,
        r.w * scale, r.h * scale)
}

/// While the mascot waits, the glass fills the display. When it jumps
/// toward the bar the real wallpaper contracts in a circular iris, not
/// a rectangular layer, then becomes the unobstructed desktop.
fn welcome_glass(glass: &LifecycleGlass, p: &mut Painter, r: Rect, t: f32, collapse: f32) {
    let alpha = ramp(t, 0.0, 0.72) * (1.0 - ramp(collapse, 0.46, 1.0));
    if alpha <= 0.003 { return; }
    if collapse <= 0.001 {
        glass.paint(p, r, r, alpha, t);
        return;
    }
    let (cx, cy) = r.center();
    let k = mix(1.0, 0.025, collapse);
    let rx = r.w * 0.76 * k;
    let ry = r.h * 0.76 * k;
    let mask: Vec<_> = (0..96).map(|j| {
        let a = j as f32 * TAU / 96.0;
        (cx + rx * a.cos(), cy + ry * a.sin())
    }).collect();
    let projected = glass_rect(r, (cx, cy), (1.52 * k).clamp(0.04, 1.0));
    p.animation_mask(&mask, r, |p| glass.paint(p, r, projected, alpha, t));
}

pub fn draw(ui:&mut Ui,r:Rect,overlay:Overlay,now:Instant,logo:Option<Rect>) {
    // The regular bar renders its own jump outside its clip. No full-screen
    // glass, additional texture, or modal hit layer for routine startup.
    if matches!(overlay, Overlay::Habitual(_)) { return; }
    let t=overlay.timeline(now);
    let (cx,cy)=r.center();
    let u=unit(r);
    let glass = LifecycleGlass::from_ui(ui);
    let (title,sub,prompt,touch)=match crate::strings::language() {
        1=>("Bienvenido","a Mewon's","Presiona en cualquier lugar para continuar","¡Tócame!"),
        2=>("Bienvenue","dans Mewon's","Cliquez n'importe où pour continuer","Touchez-moi !"),
        3=>("Bem-vindo","ao Mewon's","Clique em qualquer lugar para continuar","Toque em mim!"),
        _=>("Welcome","to Mewon's","Click anywhere to continue","Touch me!"),
    };
    match overlay {
        Overlay::Greeting(_) => {
            welcome_glass(&glass,ui.p,r,t,0.0);
            let a=ramp(t,0.36,0.95);
            let y=cy-35.0*u+30.0*u*(1.0-a);
            let face=if crate::render::paint::faces().iter().any(|x|x=="Cooper Black") {"Cooper Black"} else {"Georgia"};
            ui.p.text(title,Rect::new(r.x,y-120.0*u,r.w,160.0*u),TextStyle::new(132.0*u).face(face).weight(800.0).center(),rgba(0.85,0.98,0.16,a));
            let b=ramp(t,0.62,1.12);
            ui.p.text(sub,Rect::new(r.x,y+22.0*u+16.0*u*(1.0-b),r.w,48.0*u),TextStyle::new(35.0*u).weight(600.0).center(),white(b));
            ui.p.text(prompt,Rect::new(r.x,y+108.0*u,r.w,38.0*u),TextStyle::new(18.0*u).center(),white(ramp(t,0.87,1.35)*0.76));
        }
        Overlay::Wake(_) => {
            welcome_glass(&glass,ui.p,r,t+1.5,0.0);
            let p=wake(t);
            mascot(ui.p,(cx,r.y+p.y/900.0*r.h),p,u);
            let a=ramp(t,2.44,2.74);
            ui.p.text(touch,Rect::new(r.x,r.y+0.80*r.h+13.0*u*(1.0-a),r.w,42.0*u),TextStyle::new(23.0*u).weight(600.0).center(),white(a));
        }
        Overlay::Landing(_,initial) => {
            welcome_glass(&glass,ui.p,r,t+2.0,ramp(t,0.15,0.72));
            let p=landing(t,initial);
            mascot(ui.p,(cx,r.y+p.y/900.0*r.h),p,u);
        }
        Overlay::Habitual(_) => {}
        Overlay::Bye(_) => {
            let target=logo.unwrap_or(Rect::new(r.x+r.w*0.14,r.bottom()-42.0*u,42.0*u,42.0*u));
            let (ox,oy)=target.center();
            let hop=ramp(t,0.0,0.52);
            let x=mix(ox,cx,hop);
            let y=mix(oy,cy,hop)-26.0*u*beat(t,0.0,0.52);
            let squeeze=pop(t,0.40,0.58);
            let end=ramp(t,1.03,1.68);
            let absorb=ramp(t,0.17,1.04);
            let scale=mix(target.w.min(target.h)/(848.0*u).max(1.0),0.595,hop)*(1.0-end).max(0.003);
            let p=Pose {y:450.0,scale,stretch:1.0+0.22*squeeze,eye:ramp(t,0.30,0.58)*(1.0-ramp(t,0.70,1.02)),tilt:0.0,mouth:0.0,alpha:1.0-ramp(t,1.36,1.68)};
            // The actual wallpaper's glass is pulled into the silhouette,
            // rather than introducing a second coloured or rectangular scene.
            let k=mix(r.w.hypot(r.h)/550.0,0.595*u,absorb);
            let (mx,my)=(mix(cx,x,absorb),mix(cy,y,absorb));
            let mask:Vec<_>=BODY.iter().map(|&(px,py)|(mx+(px-518.1)*k,my+(py-517.35)*k)).collect();
            let a=(1.0-ramp(t,0.76,1.12))*ramp(t,0.0,0.18);
            if a>0.003 {
                let cover=(848.0*k/r.w).max(765.0*k/r.h).clamp(0.10,1.0);
                let projected=glass_rect(r,(mx,my),cover);
                ui.p.animation_mask(&mask,r,|p| glass.paint(p,r,projected,a,t));
            }
            mascot(ui.p,(x,y),p,u);
        }
    }
    // The routine pop is decorative. Keep the underlying desktop hit targets;
    // first-run welcome and the intentional exit remain modal.
    if !matches!(overlay, Overlay::Habitual(_)) {
        ui.hits.clear();
        if overlay.waiting(now) {ui.click(r,Action::StarPlay);}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    #[test]
    fn welcome_waits_for_two_clicks() {
        let start=Instant::now();
        let later=start+Duration::from_secs(60);
        let greeting=Overlay::Greeting(start);
        assert!(!greeting.done(later));
        let waking=greeting.advance(later);
        assert!(matches!(waking,Overlay::Wake(_)));
        assert!(!waking.waiting(later));
        let idle=later+Duration::from_secs(15);
        assert!(waking.waiting(idle));
        let landing=waking.advance(idle);
        assert!(landing.is_welcome() && landing.done(idle+Duration::from_secs(2)));
    }
    #[test]
    fn lifecycle_clock_anchors_first_frame_but_automatic_phases_use_wall_time() {
        let start=Instant::now();
        let first=start+Duration::from_secs(5);
        let intro=Overlay::Habitual(start).frame_clock(None,first);
        assert_eq!(intro.elapsed(first),0.0);
        assert!(!intro.done(first));
        let later=first+Duration::from_secs(4);
        let intro=intro.frame_clock(Some(first),later);
        assert!(intro.done(later));
        let greeting=Overlay::Greeting(first).frame_clock(Some(first),later);
        assert!(greeting.elapsed(later) <= 0.081);
        let bye=Overlay::Bye(first).frame_clock(None,later);
        assert_eq!(bye.shell_visibility(later),1.0);
        let after=later+Duration::from_secs(2);
        assert!(bye.frame_clock(Some(later),after).done(after));
    }
    #[test]
    fn habitual_and_manual_exit_are_finite() {
        let start=Instant::now();
        let fast=start+Duration::from_millis(1100);
        let exit=start+Duration::from_millis(1260);
        assert!(!Overlay::Bye(start).done(start+Duration::from_millis(1200)));
        assert_eq!(Overlay::Habitual(start).shell_visibility(start),1.0);
        assert_eq!(Overlay::Habitual(start).shell_visibility(start+Duration::from_millis(500)),1.0);
        assert!(!Overlay::Habitual(start).done(start+Duration::from_millis(700)));
        assert!(Overlay::Habitual(start).done(fast));
        assert!(Overlay::Bye(start).done(exit));
        assert_eq!(Overlay::Habitual(start).shell_visibility(fast),1.0);
        assert_eq!(Overlay::Bye(start).shell_visibility(exit),0.0);
    }
    #[test]
    fn external_wallpaper_stays_live_under_glass() {
        let mut config = norbanner_config::Config::default();
        config.desktop.sample_screen = false;
        let mut state = crate::state::SystemState::default();
        assert!(uses_still_glass(&config, &state));
        state.engine = true;
        assert!(!uses_still_glass(&config, &state));
        state.engine = false;
        assert!(uses_still_glass(&config, &state));
    }

    #[test]
    fn frame_rust_external_wallpaper_never_uses_a_still_glass_snapshot() {
        let mut config = norbanner_config::Config::default();
        let mut state = crate::state::SystemState::default();
        for wallpaper in [true, false] {
            for sample in [true, false] {
                config.desktop.wallpaper = wallpaper;
                config.desktop.sample_screen = sample;
                state.engine = true;
                state.frame_rust = true;
                assert!(!crate::ui::still_wallpaper(&config, &state));
                assert!(!uses_still_glass(&config, &state));
                state.engine = false;
                state.frame_rust = false;
                assert!(crate::ui::still_wallpaper(&config, &state));
            }
        }
    }
    #[test]
    fn startup_jump_lands_exactly_and_stays_inside_each_edge() {
        use norbanner_config::Side;
        for bounds in [Rect::new(0.0,0.0,1366.0,768.0),
            Rect::new(0.0,0.0,640.0,360.0), Rect::new(0.0,0.0,480.0,800.0),
            Rect::new(-1200.0,-300.0,1200.0,675.0)] {
            for size in [22.0,36.0,52.0] {
                for (side, anchor) in [
                    (Side::Left, Rect::new(bounds.x+4.0,bounds.y+5.0,size,size)),
                    (Side::Right, Rect::new(bounds.right()-size-4.0,bounds.y+5.0,size,size)),
                    (Side::Top, Rect::new(bounds.x+4.0,bounds.y+5.0,size,size)),
                    (Side::Bottom, Rect::new(bounds.x+4.0,bounds.bottom()-size-5.0,size,size)),
                ] {
                    let begin = jump_pose(anchor,bounds,side,0.0);
                    assert!(begin.rect.y >= bounds.bottom());
                    let end = jump_pose(anchor,bounds,side,1.0);
                    assert_eq!((end.rect.x,end.rect.y,end.rect.w,end.rect.h,end.sx,end.sy,end.degrees),
                        (anchor.x,anchor.y,anchor.w,anchor.h,1.0,1.0,0.0));
                    let mid = jump_pose(anchor,bounds,side,0.45);
                    assert!(mid.rect.w > anchor.w);
                    for step in 0..=216 {
                        let p = jump_pose(anchor,bounds,side,step as f32/216.0);
                        let (x,y) = p.rect.center();
                        let (sin,cos) = p.degrees.to_radians().sin_cos();
                        let w = p.rect.w*p.sx*cos.abs()+p.rect.h*p.sy*sin.abs();
                        let h = p.rect.w*p.sx*sin.abs()+p.rect.h*p.sy*cos.abs();
                        let rect = Rect::new(x-w/2.0,y-h/2.0,w,h);
                        assert!(rect.x>=bounds.x-0.01 && rect.right()<=bounds.right()+0.01);
                        assert!(rect.y>=bounds.y-0.01);
                        if step>=52 { assert!(fully_inside(rect,bounds)); }
                    }
                }
            }
        }
    }

    #[test]
    fn startup_jump_matches_approved_bottom_bar_keyframes() {
        use norbanner_config::Side;
        let b = Rect::new(0.0,0.0,720.0,405.0);
        let a = Rect::new(168.0,372.0,24.0,24.0);
        let at = |ms: f32| jump_pose(a,b,Side::Bottom,ms/1080.0);
        let rise = at(260.0);
        assert!((rise.rect.center().0-180.0).abs()<0.01);
        assert!((rise.rect.center().1-294.9).abs()<0.01);
        assert!((rise.rect.w-76.8).abs()<0.01);
        assert!((rise.degrees+14.0).abs()<0.01);
        assert!((at(350.0).degrees-14.0).abs()<0.01);
        assert!((at(450.0).degrees+8.5).abs()<0.01);
        assert!(at(978.0).rect.center().1 < a.center().1-5.0);
        assert_eq!(at(1080.0).degrees,0.0);
        assert!((HABITUAL_DURATION-1.08).abs()<0.001);
    }
    #[test]
    fn pop_rebounds_and_settles() {
        assert!(pop(0.37,0.23,0.62)<0.0);
        assert!(pop(0.70,0.23,0.62)>0.0);
        assert!(pop(1.0,0.23,0.62).abs()<0.001);
    }
}

const BODY: &[(f32, f32)] = &[
    (299.50, 337.60),     (301.77, 324.30),     (304.28, 311.05),     (307.83, 298.03),
    (311.88, 285.17),     (316.67, 272.55),     (322.25, 260.28),     (328.25, 248.19),
    (335.33, 236.71),     (342.74, 225.44),     (351.00, 214.77),     (359.82, 204.58),
    (369.12, 194.80),     (379.25, 185.90),     (389.68, 177.35),     (400.79, 169.70),
    (412.32, 162.71),     (424.18, 156.28),     (436.60, 151.01),     (449.19, 146.20),
    (462.17, 142.49),     (475.32, 139.54),     (488.62, 137.29),     (502.06, 136.23),
    (515.54, 135.52),     (529.01, 136.27),     (542.46, 137.27),     (555.77, 139.50),
    (568.96, 142.24),     (581.95, 145.90),     (594.67, 150.36),     (607.19, 155.39),
    (619.21, 161.51),     (631.06, 167.96),     (642.23, 175.53),     (653.08, 183.52),
    (663.39, 192.23),     (673.05, 201.63),     (682.37, 211.39),     (690.63, 222.05),
    (698.53, 232.98),     (705.51, 244.53),     (711.74, 256.47),     (717.39, 268.73),
    (721.78, 281.48),     (725.72, 294.38),     (728.39, 307.60),     (730.33, 320.94),
    (731.40, 334.39),     (741.33, 337.32),     (754.81, 336.78),     (768.29, 337.31),
    (781.69, 338.91),     (794.92, 341.54),     (807.90, 345.18),     (820.55, 349.88),
    (832.78, 355.57),     (844.60, 362.08),     (855.97, 369.33),     (866.83, 377.35),
    (877.21, 385.97),     (887.05, 395.19),     (896.29, 405.02),     (904.88, 415.42),
    (912.74, 426.39),     (919.76, 437.91),     (925.96, 449.89),     (931.26, 462.29),
    (935.63, 475.06),     (938.89, 488.15),     (940.97, 501.47),     (941.89, 514.93),
    (941.61, 528.41),     (940.38, 541.84),     (938.10, 555.14),     (934.72, 568.19),
    (930.19, 580.89),     (924.52, 593.13),     (917.74, 604.79),     (909.90, 615.76),
    (901.02, 625.93),     (891.31, 635.29),     (880.86, 643.82),     (869.79, 651.52),
    (858.19, 658.42),     (846.28, 664.75),     (834.81, 671.85),     (824.67, 680.71),
    (816.77, 691.61),     (811.47, 704.00),     (808.29, 717.10),     (806.42, 730.46),
    (805.23, 743.90),     (804.03, 757.34),     (802.29, 770.73),     (799.72, 783.97),
    (796.14, 796.98),     (791.63, 809.69),     (786.30, 822.08),     (779.83, 833.91),
    (772.24, 845.05),     (763.59, 855.40),     (753.96, 864.84),     (743.41, 873.25),
    (732.01, 880.46),     (719.96, 886.50),     (707.37, 891.35),     (694.39, 895.00),
    (681.13, 897.47),     (667.72, 898.80),     (654.23, 899.20),     (640.73, 899.20),
    (627.24, 899.20),     (613.74, 899.20),     (600.25, 899.20),     (586.75, 899.20),
    (573.26, 899.20),     (559.76, 899.20),     (546.27, 899.20),     (532.77, 899.20),
    (519.28, 899.20),     (505.78, 899.20),     (492.28, 899.20),     (478.79, 899.20),
    (465.29, 899.20),     (451.80, 899.20),     (438.30, 899.20),     (424.81, 899.20),
    (411.31, 899.20),     (397.82, 899.20),     (384.32, 899.20),     (370.83, 899.20),
    (357.33, 899.07),     (343.86, 898.38),     (330.51, 896.42),     (317.38, 893.39),
    (304.55, 889.27),     (292.13, 884.02),     (280.25, 877.64),     (269.05, 870.11),
    (258.74, 861.41),     (249.34, 851.74),     (240.96, 841.19),     (233.68, 829.85),
    (227.57, 817.85),     (222.65, 805.30),     (218.93, 792.33),     (216.66, 779.02),
    (215.64, 765.58),     (215.28, 752.10),     (215.01, 738.60),     (213.95, 725.16),
    (211.29, 711.95),     (206.18, 699.49),     (198.45, 688.47),     (188.73, 679.14),
    (177.93, 671.06),     (166.97, 663.19),     (156.46, 654.72),     (146.49, 645.63),
    (137.14, 635.91),     (128.48, 625.56),     (120.63, 614.59),     (113.66, 603.04),
    (107.67, 590.96),     (102.72, 578.42),     (98.88, 565.49),     (96.17, 552.27),
    (94.64, 538.87),     (94.26, 525.38),     (94.87, 511.91),     (96.48, 498.51),
    (99.08, 485.28),     (102.68, 472.28),     (107.25, 459.59),     (112.77, 447.28),
    (119.18, 435.42),     (126.44, 424.05),     (134.49, 413.22),     (143.27, 402.98),
    (152.73, 393.35),     (162.82, 384.39),     (173.43, 376.06),     (184.53, 368.39),
    (196.03, 361.32),     (207.97, 355.05),     (220.28, 349.54),     (232.94, 344.86),
    (245.93, 341.22),     (259.15, 338.54),     (272.55, 337.04),     (286.04, 336.74),
 
];
const CLOSED_L: &[(f32, f32)] = &[
    (289.10, 719.90),     (291.89, 714.18),     (296.63, 709.97),     (302.61, 707.77),
    (308.98, 707.37),     (315.31, 708.25),     (321.45, 710.03),     (327.54, 712.00),
    (333.63, 713.98),     (339.72, 715.95),     (345.81, 717.92),     (351.90, 719.89),
    (357.99, 721.86),     (364.08, 723.82),     (370.17, 725.79),     (376.26, 727.76),
    (382.35, 729.72),     (388.44, 731.69),     (394.54, 733.65),     (400.63, 735.62),
    (406.72, 737.58),     (412.81, 739.55),     (418.91, 741.51),     (425.00, 743.47),
    (431.09, 745.43),     (437.18, 747.39),     (443.28, 749.35),     (449.37, 751.31),
    (455.44, 753.34),     (461.28, 755.94),     (466.56, 759.53),     (470.20, 764.70),
    (470.07, 770.97),     (467.00, 776.52),     (461.57, 779.77),     (455.25, 780.63),
    (448.88, 780.16),     (442.55, 779.21),     (436.23, 778.20),     (429.92, 777.12),
    (423.62, 775.97),     (417.33, 774.78),     (411.06, 773.52),     (404.79, 772.23),
    (398.53, 770.89),     (392.28, 769.49),     (386.04, 768.07),     (379.82, 766.57),
    (373.60, 765.04),     (367.40, 763.46),     (361.21, 761.82),     (355.04, 760.15),
    (348.88, 758.38),     (342.74, 756.58),     (336.63, 754.69),     (330.54, 752.72),
    (324.47, 750.67),     (318.46, 748.49),     (312.50, 746.16),     (306.61, 743.65),
    (300.99, 740.60),     (295.83, 736.82),     (291.55, 732.09),     (289.03, 726.25),
 
];
const CLOSED_R: &[(f32, f32)] = &[
    (565.40, 767.10),     (568.73, 761.69),     (573.88, 757.96),     (579.76, 755.45),
    (585.80, 753.35),     (591.86, 751.29),     (597.91, 749.23),     (603.97, 747.16),
    (610.02, 745.10),     (616.08, 743.04),     (622.14, 740.98),     (628.19, 738.93),
    (634.25, 736.88),     (640.31, 734.83),     (646.37, 732.78),     (652.43, 730.74),
    (658.50, 728.70),     (664.56, 726.66),     (670.63, 724.63),     (676.69, 722.60),
    (682.76, 720.57),     (688.83, 718.55),     (694.90, 716.53),     (700.97, 714.52),
    (707.05, 712.52),     (713.12, 710.52),     (719.20, 708.54),     (725.41, 707.01),
    (731.77, 706.55),     (737.97, 707.95),     (742.68, 712.13),     (744.55, 718.17),
    (743.83, 724.48),     (741.02, 730.19),     (736.83, 735.01),     (731.88, 739.04),
    (726.47, 742.45),     (720.77, 745.36),     (714.89, 747.86),     (708.94, 750.21),
    (702.94, 752.44),     (696.90, 754.52),     (690.83, 756.53),     (684.74, 758.49),
    (678.61, 760.35),     (672.48, 762.17),     (666.34, 763.94),     (660.17, 765.65),
    (654.00, 767.33),     (647.81, 768.95),     (641.62, 770.54),     (635.41, 772.09),
    (629.19, 773.60),     (622.97, 775.08),     (616.73, 776.50),     (610.49, 777.90),
    (604.24, 779.25),     (597.98, 780.55),     (591.71, 781.81),     (585.42, 783.01),
    (579.07, 783.61),     (572.83, 782.33),     (567.49, 778.93),     (564.55, 773.36),
 
];
const OPEN_L: &[(f32, f32)] = &[
    (276.48, 701.45),     (279.55, 693.10),     (283.22, 685.00),     (287.49, 677.20),
    (292.40, 669.78),     (298.08, 662.93),     (304.43, 656.70),     (311.54, 651.37),
    (319.39, 647.20),     (327.87, 644.59),     (336.62, 642.94),     (345.41, 641.60),
    (354.28, 640.86),     (363.18, 640.76),     (372.06, 641.36),     (380.88, 642.53),
    (389.60, 644.25),     (398.20, 646.52),     (406.65, 649.31),     (414.91, 652.62),
    (422.91, 656.53),     (430.66, 660.91),     (438.11, 665.75),     (445.25, 671.06),
    (452.03, 676.82),     (458.40, 683.03),     (464.37, 689.62),     (469.82, 696.66),
    (474.36, 704.31),     (477.61, 712.58),     (479.13, 721.33),     (478.54, 730.18),
    (475.67, 738.58),     (471.39, 746.37),     (465.76, 753.24),     (459.13, 759.16),
    (451.85, 764.28),     (444.15, 768.74),     (436.16, 772.66),     (427.96, 776.12),
    (419.62, 779.23),     (411.20, 782.11),     (402.67, 784.63),     (394.04, 786.80),
    (385.33, 788.63),     (376.56, 790.12),     (367.73, 791.26),     (358.86, 792.02),
    (349.97, 792.36),     (341.08, 792.25),     (332.20, 791.63),     (323.39, 790.41),
    (314.70, 788.49),     (306.27, 785.65),     (298.47, 781.40),     (291.46, 775.95),
    (285.57, 769.29),     (280.67, 761.87),     (276.98, 753.78),     (274.33, 745.30),
    (272.71, 736.55),     (272.20, 727.67),     (272.64, 718.79),     (274.00, 710.00),
 
];
const OPEN_R: &[(f32, f32)] = &[
    (556.46, 730.18),     (555.87, 721.33),     (557.39, 712.58),     (560.64, 704.31),
    (565.18, 696.66),     (570.63, 689.62),     (576.60, 683.03),     (582.97, 676.82),
    (589.75, 671.06),     (596.89, 665.75),     (604.34, 660.91),     (612.09, 656.53),
    (620.09, 652.62),     (628.35, 649.31),     (636.80, 646.52),     (645.40, 644.25),
    (654.12, 642.53),     (662.94, 641.36),     (671.82, 640.76),     (680.72, 640.86),
    (689.59, 641.60),     (698.38, 642.94),     (707.13, 644.59),     (715.61, 647.20),
    (723.46, 651.37),     (730.57, 656.70),     (736.92, 662.93),     (742.60, 669.78),
    (747.51, 677.20),     (751.78, 685.00),     (755.45, 693.10),     (758.52, 701.45),
    (761.00, 710.00),     (762.36, 718.79),     (762.80, 727.67),     (762.29, 736.55),
    (760.67, 745.30),     (758.02, 753.78),     (754.33, 761.87),     (749.43, 769.29),
    (743.54, 775.95),     (736.53, 781.40),     (728.73, 785.65),     (720.30, 788.49),
    (711.61, 790.41),     (702.80, 791.63),     (693.92, 792.25),     (685.03, 792.36),
    (676.14, 792.02),     (667.27, 791.26),     (658.44, 790.12),     (649.67, 788.63),
    (640.96, 786.80),     (632.33, 784.63),     (623.80, 782.11),     (615.38, 779.23),
    (607.04, 776.12),     (598.84, 772.66),     (590.85, 768.74),     (583.15, 764.28),
    (575.87, 759.16),     (569.24, 753.24),     (563.61, 746.37),     (559.33, 738.58),
 
];
const SMILE_L: &[(f32, f32)] = &[
    (281.94, 722.28),     (285.89, 716.11),     (290.42, 710.36),     (295.45, 705.03),
    (300.92, 700.16),     (306.82, 695.81),     (313.04, 691.94),     (319.53, 688.56),
    (326.27, 685.69),     (333.24, 683.44),     (340.32, 681.60),     (347.51, 680.18),
    (354.79, 679.32),     (362.10, 678.90),     (369.42, 678.87),     (376.74, 679.20),
    (384.02, 680.04),     (391.24, 681.27),     (398.40, 682.83),     (405.48, 684.72),
    (412.41, 687.10),     (419.22, 689.80),     (425.89, 692.82),     (432.42, 696.15),
    (438.68, 699.95),     (444.75, 704.05),     (450.59, 708.47),     (456.19, 713.19),
    (461.36, 718.38),     (466.09, 723.98),     (470.02, 730.15),     (472.10, 737.12),
    (470.12, 744.00),     (464.18, 747.95),     (456.90, 748.25),     (449.70, 746.94),
    (442.68, 744.85),     (435.77, 742.40),     (428.95, 739.73),     (422.15, 736.99),
    (415.34, 734.28),     (408.50, 731.67),     (401.58, 729.26),     (394.56, 727.16),
    (387.42, 725.51),     (380.20, 724.27),     (372.92, 723.46),     (365.60, 723.10),
    (358.28, 723.19),     (350.98, 723.72),     (343.72, 724.70),     (336.53, 726.13),
    (329.45, 727.99),     (322.49, 730.28),     (315.69, 733.00),     (309.07, 736.13),
    (302.67, 739.69),     (296.51, 743.66),     (290.38, 747.67),     (283.57, 750.30),
    (276.46, 749.62),     (275.00, 743.00),     (276.45, 735.83),     (278.80, 728.89),
 
];
const SMILE_R: &[(f32, f32)] = &[
    (562.90, 737.12),     (564.98, 730.15),     (568.91, 723.98),     (573.64, 718.38),
    (578.81, 713.19),     (584.41, 708.47),     (590.25, 704.05),     (596.32, 699.95),
    (602.58, 696.15),     (609.11, 692.82),     (615.78, 689.80),     (622.59, 687.10),
    (629.52, 684.72),     (636.60, 682.83),     (643.76, 681.27),     (650.98, 680.04),
    (658.26, 679.20),     (665.58, 678.87),     (672.90, 678.90),     (680.21, 679.32),
    (687.49, 680.18),     (694.68, 681.60),     (701.76, 683.44),     (708.73, 685.69),
    (715.47, 688.56),     (721.96, 691.94),     (728.18, 695.81),     (734.08, 700.16),
    (739.55, 705.03),     (744.58, 710.36),     (749.11, 716.11),     (753.06, 722.28),
    (756.20, 728.89),     (758.55, 735.83),     (760.00, 743.00),     (758.54, 749.62),
    (751.43, 750.30),     (744.62, 747.67),     (738.49, 743.66),     (732.33, 739.69),
    (725.93, 736.13),     (719.31, 733.00),     (712.51, 730.28),     (705.55, 727.99),
    (698.47, 726.13),     (691.28, 724.70),     (684.02, 723.72),     (676.72, 723.19),
    (669.40, 723.10),     (662.08, 723.46),     (654.80, 724.27),     (647.58, 725.51),
    (640.44, 727.16),     (633.42, 729.26),     (626.50, 731.67),     (619.66, 734.28),
    (612.85, 736.99),     (606.05, 739.73),     (599.23, 742.40),     (592.32, 744.85),
    (585.30, 746.94),     (578.10, 748.25),     (570.82, 747.95),     (564.88, 744.00),
 
];

