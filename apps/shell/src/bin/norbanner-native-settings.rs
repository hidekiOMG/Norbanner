//! Experimental independent native Settings. No WebView, no shell takeover,
//! no watchdog and no changes to the user's startup task. This binary reuses
//! the real Direct3D/DirectComposition renderer and config crate of Mewon's.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#[path = "../render/mod.rs"]
mod render;
#[path = "../backdrop.rs"]
mod backdrop;
#[path = "native_settings/model.rs"]
mod model;
#[path = "native_settings/gallery.rs"]
mod gallery;
#[path = "native_settings/lifecycle.rs"]
mod lifecycle;

use anyhow::{Context, Result};
use model::{Kind, ROWS, SECTIONS, Section, Texts};
use norbanner_config::{Config, Mode, SchemeSource};
use norbanner_core::geom::Rect;
use norbanner_shell::{icons::IconImage, imagery, shell_link, system, wallpaper};
use norbanner_theme::{Color, Palette, Theme, Variant};
use render::{Gpu, Liquid, Painter, Picture, Surface, paint::TextStyle};
use serde_json::Value;
use std::{
    cell::RefCell, path::PathBuf, process::Command,
    sync::{Arc, mpsc::{self, Receiver}},
    time::{Duration, Instant},
};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM, ERROR_ALREADY_EXISTS, GetLastError},
        Graphics::Gdi::{BeginPaint, EndPaint, PAINTSTRUCT, InvalidateRect, ClientToScreen, ScreenToClient,
            GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow},
        System::{Com::{CoInitializeEx,CoUninitialize,COINIT_APARTMENTTHREADED},
            LibraryLoader::GetModuleHandleW, Threading::CreateMutexW},
        UI::{
            HiDpi::{GetDpiForWindow, SetProcessDpiAwarenessContext, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2},
            Input::KeyboardAndMouse::{GetKeyState,SetCapture,ReleaseCapture,VK_CONTROL,VK_ESCAPE,VK_RETURN,VK_SPACE,
                VK_TAB,VK_UP,VK_DOWN,VK_LEFT,VK_RIGHT,VK_SHIFT},
            WindowsAndMessaging::{
                CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetClientRect,
                GetMessageW, GetWindowRect, IDC_ARROW, IsIconic, KillTimer, LoadCursorW,
                MessageBoxW, MB_ICONERROR, MB_OK, MSG, PostMessageW, PostQuitMessage, RegisterClassW,
                SetTimer, SetWindowPos, ShowWindow, SetForegroundWindow, FindWindowW,
                SW_SHOW, SW_RESTORE, SW_MINIMIZE, SW_HIDE, SWP_NOACTIVATE, SWP_NOZORDER,
                TranslateMessage, WNDCLASSW, WM_APP, WM_ACTIVATE, WM_CAPTURECHANGED, WM_CHAR,
                WM_CLOSE, WM_DESTROY, WM_DPICHANGED, WM_ENTERSIZEMOVE, WM_ERASEBKGND,
                WM_EXITSIZEMOVE, WM_KEYDOWN, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOVE, WM_MOUSEMOVE,
                WM_MOUSEWHEEL, WM_NCCALCSIZE, WM_NCHITTEST, WM_PAINT, WM_SETTINGCHANGE,
                WM_SIZE, WM_TIMER, WS_EX_APPWINDOW, WS_EX_NOREDIRECTIONBITMAP,
                WS_MINIMIZEBOX, WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
                HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCAPTION, HTCLIENT, HTLEFT, HTRIGHT, HTTOP,
                HTTOPLEFT, HTTOPRIGHT, WM_GETMINMAXINFO, MINMAXINFO,
            },
        },
    },
    core::{HSTRING, Owned, w},
};

const CLASS: windows::core::PCWSTR = w!("Mewons.NativeSettings");
const WINDOW_TITLE: windows::core::PCWSTR = w!("Mewon's — Ajustes");
const WALL_READY: u32 = WM_APP + 81;
const GALLERY_READY:u32=WM_APP+82;
const JOB_READY:u32=WM_APP+83;
const MOVING_TIMER: usize = 7;
const REST_TIMER: usize = 8;
const ROW_H: f32 = 78.0;
const TOP: f32 = 84.0;
const NAV: f32 = 202.0;
const MARGIN: f32 = 14.0;
const LOGO_KEY:u64=0x4d45_574f_4e53;

#[derive(Clone,Copy,Debug)]
enum Action {
    Nav(Section), Search, ClearSearch, Classic, Refresh, EditDesktop, Job(gallery::Job),
    Toggle(usize), Choice(usize,Rect), Pick(usize,usize), Dismiss,
    Slider(usize,Rect), Minimize, Close,
}
#[derive(Clone,Copy,Debug)]
struct Hit { rect:Rect, action:Action }
#[derive(Clone,Copy)]
struct Popup { row:usize, anchor:Rect }
struct Drag { row:usize, area:Rect, value:Value }
struct WallResult { generation:u32, monitor:isize, image:Option<IconImage>, source:Option<u32> }
struct WallRequest { generation:u32, monitor:isize, rx:Receiver<WallResult> }
struct Ui {
    hwnd:HWND, gpu:Gpu, surface:Surface,
    path:PathBuf, config:Config, value:Value, texts:Texts,
    palette:Palette, dark:bool, source:Option<u32>,
    logo:Option<IconImage>, wallpaper:Option<(u32,Arc<IconImage>)>,
    wall_monitor:isize, generation:u32, request:Option<WallRequest>,
    gallery:Vec<Option<IconImage>>, gallery_rx:Option<Receiver<Vec<Option<IconImage>>>>,
    job:Option<Receiver<Result<bool,String>>>, selected:Option<u8>, shell_status:lifecycle::ShellState,
    section:Section, query:String, searching:bool,
    scroll:f32, max_scroll:f32, hits:Vec<Hit>, pointer:Option<(f32,f32)>, focus:Option<usize>,
    popup:Option<Popup>, drag:Option<Drag>, notice:Option<String>,
    dirty:bool, moving:bool, last_present:Instant, rested:bool,
}
thread_local! { static UI:RefCell<Option<Ui>>=const{RefCell::new(None)}; }

fn size(hwnd:HWND)->(u32,u32,f32) {
    let mut r=RECT::default();
    // SAFETY: Query the client area and dpi of our own valid window.
    unsafe {let _=GetClientRect(hwnd,&mut r);}
    let dpi=unsafe{GetDpiForWindow(hwnd)}.max(96) as f32;
    ((r.right-r.left).max(0) as u32,(r.bottom-r.top).max(0) as u32,dpi/96.0)
}
fn location(hwnd:HWND)->Option<(isize,RECT,POINT)>{
    unsafe{
        let monitor=MonitorFromWindow(hwnd,MONITOR_DEFAULTTONEAREST);
        let mut info=MONITORINFO{cbSize:std::mem::size_of::<MONITORINFO>() as u32,..Default::default()};
        let mut origin=POINT::default();
        if !GetMonitorInfoW(monitor,&mut info).as_bool() || !ClientToScreen(hwnd,&mut origin).as_bool(){return None;}
        Some((monitor.0 as isize,info.rcMonitor,origin))
    }
}
fn point(l:LPARAM)->POINT{
    POINT{x:(l.0 as u16 as i16) as i32,y:((l.0>>16) as u16 as i16) as i32}
}
fn logical(hwnd:HWND,l:LPARAM)->(f32,f32){
    let p=point(l);
    let dpi=size(hwnd).2;
    (p.x as f32/dpi,p.y as f32/dpi)
}
fn contains(r:Rect,p:(f32,f32))->bool {
    p.0>=r.x && p.0<r.right() && p.1>=r.y && p.1<r.bottom()
}
fn intersect(r:Rect, clip:Rect)->Option<Rect>{
    let x=r.x.max(clip.x); let y=r.y.max(clip.y);
    let w=r.right().min(clip.right())-x; let h=r.bottom().min(clip.bottom())-y;
    (w>0.0&&h>0.0).then(||Rect::new(x,y,w,h))
}
fn theme(config:&Config,wall:Option<u32>)->(Palette,bool){
    let dark=match config.theme.mode {Mode::Dark=>true,Mode::Light=>false,Mode::System=>!system::uses_light_theme()};
    let accent=system::accent_color().map(|[r,g,b]|(u32::from(r)<<16)|(u32::from(g)<<8)|u32::from(b));
    let custom=u32::from_str_radix(config.theme.source_color.trim_start_matches('#'),16).ok();
    let source=match config.theme.source {SchemeSource::Custom=>custom,SchemeSource::Accent=>accent,SchemeSource::Wallpaper=>wall.or(accent)}.unwrap_or(0x9ccbfb);
    let variant=Variant::ALL.into_iter().find(|v|v.id()==config.theme.variant.as_str()).unwrap_or_default();
    let p=Theme::from_source(source,dark,variant).palette;
    (p,dark)
}
fn button(p:&mut Painter,r:Rect,label:&str,pal:Palette,active:bool){
    p.rect(r,10.0,if active{pal.primary.with_alpha(0.24)}else{pal.surface.with_alpha(0.36)});
    p.outline(r,10.0,0.8,pal.outline.with_alpha(0.56));
    p.text(label,Rect::new(r.x+7.0,r.y,r.w-14.0,r.h),TextStyle::new(13.0).weight(550.0).center(),pal.on_surface);
}
fn pane(p:&mut Painter,r:Rect,rad:f32,pal:Palette,glass:bool){
    // One moving refractive backdrop, with restrained translucent panes above it.
    // Avoid re-bending the same texture in every row, which produced dark streaks.
    p.rect(r,rad,pal.surface_container.with_alpha(if glass{0.43}else{0.96}));
    p.outline(r,rad,1.0,pal.outline.with_alpha(0.58));
    p.outline(Rect::new(r.x+1.6,r.y+1.6,(r.w-3.2).max(0.0),(r.h-3.2).max(0.0)),(rad-1.6).max(0.0),0.8,Color::rgba(1.0,1.0,1.0,0.14));
}
fn row_label(texts:&Texts,i:usize,v:&Value)->String{
    let row=&ROWS[i];
    match row.kind {
        Kind::Choice(choices)=>choices.iter().find(|(id,_)|Some(*id)==v.as_str()).map(|(_,name)|texts.get(name).to_owned()).unwrap_or_else(||v.as_str().unwrap_or("—").to_owned()),
        Kind::Range{integer,unit,..}=>if integer {format!("{:.0} {unit}",v.as_f64().unwrap_or(0.0))} else if unit.is_empty(){format!("{:.0}%",v.as_f64().unwrap_or(0.0)*100.0)}else{format!("{:.2}{unit}",v.as_f64().unwrap_or(0.0))},
        Kind::Toggle=>String::new(),
    }
}

impl Ui {
    fn new(hwnd:HWND)->Result<Self>{
        let path=model::current_path();
        // A corrupt existing configuration is never overwritten by this experiment.
        let config=norbanner_config::load(&path)?.unwrap_or_default();
        let value=serde_json::to_value(&config)?;
        let texts=Texts::new(config.general.language);
        let (palette,dark)=theme(&config,None);
        let gpu=Gpu::new()?;
        let (w,h,_)=size(hwnd);
        let surface=gpu.surface(hwnd,w.max(1),h.max(1))?;
        let logo=imagery::decode(include_bytes!("../../../../assets/brand/mewon-1024.png"),96,2_000_000);
        let mut ui=Self{hwnd,gpu,surface,path,config,value,texts,palette,dark,
            source:None,logo,wallpaper:None,wall_monitor:0,generation:0,request:None,
            gallery:Vec::new(),gallery_rx:None,job:None,selected:None,shell_status:lifecycle::status(),
            section:Section::Wallpaper,query:String::new(),searching:false,
            scroll:0.0,max_scroll:0.0,hits:Vec::new(),pointer:None,focus:None,popup:None,drag:None,notice:None,
            dirty:true,moving:false,last_present:Instant::now()-Duration::from_secs(1),rested:false};
        ui.request_wallpaper();
        ui.request_gallery();
        ui.selected=gallery::selected();
        Ok(ui)
    }
    fn change_config(&mut self,config:Config){
        let language_changed=self.config.general.language!=config.general.language;
        let appearance_changed=self.config.theme!=config.theme;
        let live_changed=self.config.desktop.live_wallpaper!=config.desktop.live_wallpaper;
        self.config=config;
        self.value=serde_json::to_value(&self.config).unwrap_or(Value::Null);
        if language_changed {self.texts=Texts::new(self.config.general.language);}
        if appearance_changed { (self.palette,self.dark)=theme(&self.config,self.source); }
        if live_changed { self.request_wallpaper(); }
        self.popup=None;
    }
    fn refresh(&mut self){
        match norbanner_config::load(&self.path){
            Ok(Some(c))=>{self.change_config(c);self.notice=None;}
            Ok(None)=>{self.notice=None;}
            Err(e)=>{self.notice=Some(e.to_string());}
        }
        self.invalidate();
    }
    fn apply(&mut self,row:usize,new:Value){
        if let Some(spec)=ROWS.get(row){
            match model::save(&self.path,spec,new){
                Ok(c)=>{self.change_config(c);shell_link::notify_config_changed();self.notice=None;}
                Err(e)=>{self.notice=Some(e);}
            }
        }
        self.invalidate();
    }
    fn classic(&mut self){
        unsafe{let _=ShowWindow(self.hwnd,SW_HIDE);}
        match legacy_exe().and_then(|exe|Command::new(&exe).spawn()){
            Ok(_)=>unsafe{let _=PostMessageW(Some(self.hwnd),WM_CLOSE,WPARAM(0),LPARAM(0));},
            Err(e)=>{unsafe{let _=ShowWindow(self.hwnd,SW_SHOW);}self.notice=Some(e.to_string());self.invalidate();}
        }
    }
    fn request_gallery(&mut self){
        if !self.gallery.is_empty()||self.gallery_rx.is_some(){return}
        let hwnd=self.hwnd.0 as isize;
        let (tx,rx)=mpsc::channel();
        self.gallery_rx=Some(rx);
        if std::thread::Builder::new().name("settings-gallery-preview".into()).spawn(move||{
            let thumbs=gallery::thumbnails();
            if tx.send(thumbs).is_ok(){unsafe{let _=PostMessageW(Some(HWND(hwnd as *mut _)),GALLERY_READY,WPARAM(0),LPARAM(0));}}
        }).is_err(){self.gallery_rx=None;}
    }
    fn accept_gallery(&mut self){
        if let Some(thumbs)=self.gallery_rx.as_ref().and_then(|rx|rx.try_recv().ok()){
            self.gallery=thumbs;self.gallery_rx=None;self.invalidate();
        }
    }
    fn start_job(&mut self,job:gallery::Job){
        if self.job.is_some(){return}
        let hwnd=self.hwnd.0 as isize;
        let config=self.path.clone();
        let (tx,rx)=mpsc::channel();
        self.job=Some(rx);
        self.notice=None;
        let started=std::thread::Builder::new().name("settings-action".into()).spawn(move||{
            let result=gallery::perform(job,hwnd,&config);
            if tx.send(result).is_ok(){unsafe{let _=PostMessageW(Some(HWND(hwnd as *mut _)),JOB_READY,WPARAM(0),LPARAM(0));}}
        });
        if let Err(e)=started{self.job=None;self.notice=Some(e.to_string());}
        self.activity();
    }
    fn accept_job(&mut self){
        if let Some(result)=self.job.as_ref().and_then(|rx|rx.try_recv().ok()){
            self.job=None;
            match result{
                Ok(true)=>{self.refresh();self.selected=gallery::selected();self.request_wallpaper();}
                Ok(false)=>{}
                Err(e)=>{self.notice=Some(e);}
            }
            self.shell_status=lifecycle::status();
            self.activity();
        }
    }
    fn request_wallpaper(&mut self){
        let Some((monitor,_,_))=location(self.hwnd) else{return};
        self.generation=self.generation.wrapping_add(1);
        let generation=self.generation;
        let hwnd=self.hwnd.0 as isize;
        let live=!self.config.desktop.live_wallpaper.is_empty();
        let (tx,rx)=mpsc::channel();
        if self.wall_monitor!=monitor {self.wallpaper=None;}
        self.wall_monitor=monitor;
        self.request=Some(WallRequest{generation,monitor,rx});
        // Read only the wallpaper; never record apps/screen pixels or videos.
        let spawned=std::thread::Builder::new().name("native-settings-wallpaper".into()).spawn(move||{
            let image=if live || wallpaper::engine_showing().is_some(){None}else{imagery::wallpaper_behind(hwnd,1280)};
            let source=image.as_ref().and_then(|image| {
                let palette=backdrop::shrink(image,128);
                norbanner_theme::source_from_pixels(&wallpaper::pixels_of(&palette))
            });
            if tx.send(WallResult{generation,monitor,image,source}).is_ok(){
                // SAFETY: Sends a data-free notification to our own window;
                // stale results are discarded by generation and monitor.
                unsafe{let _=PostMessageW(Some(HWND(hwnd as *mut _)),WALL_READY,WPARAM(0),LPARAM(0));}
            }
        });
        if spawned.is_err(){self.request=None;}
    }
    fn accept_wallpaper(&mut self){
        let result=self.request.as_ref().and_then(|r|r.rx.try_recv().ok());
        if let Some(result)=result {
            let matches=self.request.as_ref().is_some_and(|r|r.generation==result.generation&&r.monitor==result.monitor);
            if matches{
                self.wallpaper=result.image.map(|im|(result.generation,Arc::new(im)));
                self.source=result.source;
                self.request=None;
                (self.palette,self.dark)=theme(&self.config,self.source);
                self.invalidate();
            }
        }
    }
    fn picture(&self)->Option<Picture>{
        let (monitor,r,origin)=location(self.hwnd)?;
        if monitor!=self.wall_monitor{return None;}
        let mut picture=self.gpu.wallpaper_picture(&self.wallpaper,(r.right-r.left).max(1) as u32,(r.bottom-r.top).max(1) as u32)?;
        picture.cover[2]+=(origin.x-r.left) as f32*picture.cover[0];
        picture.cover[3]+=(origin.y-r.top) as f32*picture.cover[1];
        Some(picture)
    }
    fn invalidate(&mut self){
        self.dirty=true;
        // Only invalidates this window. During native move the 16ms timer
        // coalesces position updates; no timers run while idle after rest.
        unsafe{let _=InvalidateRect(Some(self.hwnd),None,false);}
    }
    fn activity(&mut self){
        self.rested=false;
        unsafe{let _=SetTimer(Some(self.hwnd),REST_TIMER,1800,None);}
        self.invalidate();
    }
    fn scroll_by(&mut self,d:f32){
        self.scroll=(self.scroll+d).clamp(0.0,self.max_scroll);
        self.popup=None;self.focus=None;self.activity();
    }
    fn activate(&mut self,action:Action,at:Option<(f32,f32)>){
        match action {
            Action::Nav(s)=>{self.section=s;self.query.clear();self.searching=false;self.scroll=0.0;self.popup=None;self.focus=None;if s==Section::General{self.shell_status=lifecycle::status();}if s==Section::Wallpaper{self.request_gallery();self.selected=gallery::selected();}self.activity();}
            Action::Search=>{self.searching=true;self.popup=None;self.activity();}
            Action::ClearSearch=>{self.query.clear();self.searching=true;self.scroll=0.0;self.activity();}
            Action::Classic=>self.classic(),
            Action::Job(job)=>self.start_job(job),
            Action::Refresh=>{self.refresh();self.request_wallpaper();}
            Action::EditDesktop=>{shell_link::send("desktop edit on");self.notice=Some(self.texts.local("Edición del escritorio solicitada.","Desktop edit requested.").into());self.activity();}
            Action::Toggle(i)=>{if let Some(v)=self.value.pointer(ROWS[i].path).and_then(|v|model::next_value(&ROWS[i],v,1)){self.apply(i,v);}}
            Action::Choice(i,anchor)=>{self.popup=Some(Popup{row:i,anchor});self.searching=false;self.focus=None;self.activity();}
            Action::Pick(i,n)=>{if let Kind::Choice(choices)=ROWS[i].kind{if let Some((id,_))=choices.get(n){self.apply(i,Value::String((*id).into()));}}self.popup=None;self.activity();}
            Action::Dismiss=>{self.popup=None;self.activity();}
            Action::Slider(i,area)=>{
                if let Some((x,_))=at{
                    if let Some(value)=model::range_value(ROWS[i].kind,f64::from((x-area.x)/area.w)){
                        self.drag=Some(Drag{row:i,area,value});
                        unsafe{let _=SetCapture(self.hwnd);}
                        self.activity();
                    }
                }else if let Some(v)=self.value.pointer(ROWS[i].path).and_then(|v|model::next_value(&ROWS[i],v,1)){self.apply(i,v);}
            }
            Action::Minimize=>unsafe{let _=ShowWindow(self.hwnd,SW_MINIMIZE);},
            Action::Close=>unsafe{let _=PostMessageW(Some(self.hwnd),WM_CLOSE,WPARAM(0),LPARAM(0));},
        }
    }
    fn pointer_move(&mut self,at:(f32,f32)){
        let mut changed=false;
        if let Some(drag)=self.drag.as_mut(){
            if let Some(v)=model::range_value(ROWS[drag.row].kind,f64::from((at.0-drag.area.x)/drag.area.w)){
                if v!=drag.value{drag.value=v;changed=true;}
            }
        }else{
            let hover=|p:Option<(f32,f32)>| p.and_then(|p|self.hits.iter().rposition(|h|contains(h.rect,p)));
            changed=hover(self.pointer)!=hover(Some(at));
        }
        self.pointer=Some(at);
        if changed{self.activity();}
    }
    fn end_drag(&mut self){
        if let Some(drag)=self.drag.take(){
            unsafe{let _=ReleaseCapture();}
            self.apply(drag.row,drag.value);
        }
    }
    fn key(&mut self,key:u16){
        let ctrl=unsafe{GetKeyState(VK_CONTROL.0 as i32)}<0;
        if ctrl && key==b'K' as u16{self.searching=true;self.focus=None;self.activity();return;}
        if key==VK_ESCAPE.0{
            if self.popup.take().is_some(){self.activity();}
            else if self.searching||!self.query.is_empty(){self.query.clear();self.searching=false;self.scroll=0.0;self.activity();}
            return;
        }
        if key==VK_TAB.0 || (!self.searching && (key==VK_DOWN.0||key==VK_UP.0)){
            let back=key==VK_UP.0||unsafe{GetKeyState(VK_SHIFT.0 as i32)}<0;
            if !self.hits.is_empty(){
                let n=self.hits.len();
                self.focus=Some(match self.focus{Some(k)=>if back{(k+n-1)%n}else{(k+1)%n},None=>if back{n-1}else{0}});
                self.searching=false;self.activity();
            }
        }else if key==VK_RETURN.0||(!self.searching && key==VK_SPACE.0){
            if self.searching{
                self.searching=false;
                self.focus=self.hits.iter().position(|h|matches!(h.action,Action::Toggle(_)|Action::Choice(_,_)|Action::Slider(_,_)));
                self.activity();
            }else if let Some(action)=self.focus.and_then(|n|self.hits.get(n)).map(|h|h.action){self.activate(action,None);}
        }else if !self.searching&&(key==VK_LEFT.0||key==VK_RIGHT.0){
            if let Some(Action::Slider(i,_)|Action::Choice(i,_))=self.focus.and_then(|n|self.hits.get(n)).map(|h|h.action){
                let direction=if key==VK_LEFT.0{-1}else{1};
                if let Some(v)=self.value.pointer(ROWS[i].path).and_then(|v|model::next_value(&ROWS[i],v,direction)){self.apply(i,v);}
            }
        }
    }
    fn character(&mut self,ch:u16){
        if !self.searching{return;}
        if ch==8{self.query.pop();}
        else if let Some(c)=char::from_u32(u32::from(ch)){if !c.is_control()&&self.query.chars().count()<96{self.query.push(c);}else{return;}}
        else{return;}
        self.scroll=0.0;self.popup=None;self.focus=None;self.activity();
    }
    fn draw(&mut self)->Result<()>{
        if !self.dirty || unsafe{IsIconic(self.hwnd)}.as_bool(){return Ok(());}
        let (width,height,scale)=size(self.hwnd);
        if width==0||height==0{return Ok(());}
        if self.surface.width!=width||self.surface.height!=height{
            self.surface.resize(&self.gpu,width,height)?;
        }
        let w=width as f32/scale;let h=height as f32/scale;
        let nav_w=NAV.min(w*0.33);
        let left=nav_w+2.0*MARGIN;
        let content=Rect::new(left,TOP,w-left-MARGIN,(h-TOP-36.0).max(0.0));
        let rows=model::matched(self.section,&self.query,&self.value,&self.texts);
        let front=self.query.is_empty()&&self.section==Section::Wallpaper;
        let general=self.query.is_empty()&&self.section==Section::General;
        let extra=if front{520.0}else if general{100.0}else if self.query.is_empty()&&matches!(self.section,Section::Desktop|Section::Performance|Section::About|Section::Plugins){100.0}else{0.0};
        let total=rows.len() as f32*ROW_H+extra+12.0;
        self.max_scroll=(total-content.h).max(0.0);
        self.scroll=self.scroll.clamp(0.0,self.max_scroll);
        let pic=self.picture();
        let pal=self.palette;
        let glass=self.config.theme.liquid_glass;
        let liquid=Liquid{wallpaper:pic.clone(),bezel:14.0,depth:10.0,blur:24.0,tint:(self.config.theme.glass_tint*0.55+0.08).clamp(0.09,0.58),dark:self.dark,frame:0.65,veil:if pic.is_none(){0.70}else{0.0},..Default::default()};
        let title=if self.query.is_empty(){self.texts.get(self.section.key())}else{self.texts.get("searchSections")};
        let strings=&self.texts;
        let value=&self.value;
        let mut hits=Vec::new();
        let searching=self.searching;
        let popup=self.popup;
        let pointer=self.pointer;
        let scroll=self.scroll;
        let focus=self.focus;
        let notice=self.notice.as_deref();
        self.gpu.frame_clear(&mut self.surface,scale*96.0,|p|{
            let bounds=Rect::new(0.0,0.0,w,h);
            // Native refractive glass from the same shader as widgets. A
            // cached, monitor-aligned texture follows native window motion.
            if glass&&pic.is_some(){
                p.glass=Some((liquid.clone(),pal.surface));
                if !p.lens(bounds,20.0){p.rect(bounds,20.0,pal.surface.with_alpha(0.94));}
                p.rect(bounds,20.0,pal.surface.with_alpha(0.13));
            }else{p.rect(bounds,20.0,pal.surface.with_alpha(if glass{0.94}else{1.0}));}
            p.outline(Rect::new(0.5,0.5,w-1.0,h-1.0),20.0,1.0,pal.outline.with_alpha(0.5));
            p.glass=None;
            let nav=Rect::new(MARGIN,MARGIN,nav_w,h-2.0*MARGIN);
            pane(p,nav,21.0,pal,glass);
            if let Some(logo)=&self.logo{p.image_fit(LOGO_KEY,logo,Rect::new(nav.x+12.0,nav.y+13.0,38.0,38.0));}
            p.text("Mewon's",Rect::new(nav.x+57.0,nav.y+10.0,nav.w-65.0,25.0),TextStyle::new(17.0).weight(750.0),pal.on_surface);
            p.text(strings.local("Ajustes de la shell","Shell settings"),Rect::new(nav.x+57.0,nav.y+34.0,nav.w-65.0,20.0),TextStyle::new(11.0),pal.on_surface_variant);
            let nav_height=((h-108.0)/12.0).clamp(23.0,37.0);
            let icons=['\u{e3f4}','\u{e40a}','\u{e429}','\u{e30c}','\u{e30e}','\u{e871}','\u{e050}','\u{e312}','\u{e9e4}','\u{e87b}','\u{e8b8}','\u{e88e}'];
            for (i,section) in SECTIONS.into_iter().enumerate(){
                let r=Rect::new(nav.x+9.0,nav.y+67.0+i as f32*nav_height,nav.w-18.0,nav_height-2.0);
                let action=Action::Nav(section);
                let hover=pointer.is_some_and(|pt|contains(r,pt));
                if section==self.section&&self.query.is_empty() || hover{p.rect(r,12.0,pal.primary.with_alpha(if section==self.section{0.25}else{0.10}));if section==self.section{p.outline(r,12.0,1.1,pal.primary.with_alpha(0.62));}}
                p.icon(icons[i],r.x+18.5,r.y+r.h/2.0,17.0,0.0,pal.on_surface_variant);
                p.text(strings.get(section.key()),Rect::new(r.x+34.0,r.y,r.w-42.0,r.h),TextStyle::new(13.5).weight(if section==self.section{650.0}else{450.0}),pal.on_surface);
                hits.push(Hit{rect:r,action});
            }
            // Header: drag the free strip freely, search remains interactive.
            p.text("M E W O N ’ S",Rect::new(left,10.0,130.0,20.0),TextStyle::new(10.0).weight(700.0),pal.on_surface_variant);
            p.text(title,Rect::new(left,30.0,(w-left)*0.45,38.0),TextStyle::new(25.0).weight(750.0),pal.on_surface);
            let search_w=((w-left-115.0)*0.47).clamp(126.0,275.0);
            let sr=Rect::new(w-search_w-88.0,25.0,search_w,40.0);
            p.rect(sr,19.0,pal.surface.with_alpha(0.31));p.outline(sr,19.0,if searching{1.6}else{1.0},if searching{pal.primary}else{pal.outline.with_alpha(0.70)});
            let query=if self.query.is_empty(){strings.get("searchPlaceholder")}else{&self.query};
            p.text("⌕",Rect::new(sr.x+8.0,sr.y,22.0,sr.h),TextStyle::new(17.0).center(),pal.on_surface_variant);
            p.text(query,Rect::new(sr.x+31.0,sr.y,sr.w-56.0,sr.h),TextStyle::new(13.0),if self.query.is_empty(){pal.on_surface_variant}else{pal.on_surface});
            hits.push(Hit{rect:sr,action:Action::Search});
            if !self.query.is_empty(){
                let clear=Rect::new(sr.right()-25.0,sr.y,25.0,sr.h);
                p.text("×",clear,TextStyle::new(16.0).center(),pal.on_surface_variant);
                hits.push(Hit{rect:clear,action:Action::ClearSearch});
            }
            for (r,label,action) in [(Rect::new(w-80.0,25.0,31.0,40.0),"−",Action::Minimize),(Rect::new(w-44.0,25.0,31.0,40.0),"×",Action::Close)]{
                if pointer.is_some_and(|pt|contains(r,pt)){p.rect(r,9.0,pal.surface_container_high.with_alpha(0.90));}
                p.text(label,r,TextStyle::new(22.0).center(),pal.on_surface);
                hits.push(Hit{rect:r,action});
            }
            p.clip(content);
            let mut y=content.y-scroll+4.0;
            if front{
                draw_wallpaper_home(p,content,y,&self.texts,&self.config,&self.wallpaper,&self.gallery,self.selected,self.job.is_some(),pal,glass,&mut hits);
                y+=extra;
            }else if extra>0.0{
                let r=Rect::new(content.x+3.0,y,content.w-14.0,86.0);
                if intersect(r,content).is_some(){
                    pane(p,r,18.0,pal,glass);
                    let (label,hint,action)=match self.section{
                        Section::Desktop=>(strings.get("editDesktop"),strings.get("desktopHint"),Action::EditDesktop),
                        Section::Performance=>(strings.local("Perfil de rendimiento","Performance profile"),strings.get("performanceIntro"),Action::Refresh),
                        Section::Plugins=>(strings.get("pluginsMine"),strings.local("El gestor de plugins aún se abre como función avanzada.","Plugin manager is still an advanced feature."),Action::Classic),
                        Section::General=>{
                            let state=match self.shell_status{lifecycle::ShellState::Running=>"shellRunning",lifecycle::ShellState::Stopped=>"shellStopped",lifecycle::ShellState::Busy=>"shellBusy",lifecycle::ShellState::Other=>"shellOther"};
                            (strings.get("shellControl"),strings.get(state),Action::Job(gallery::Job::ShellToggle))
                        },
                        _=>("Mewon's 0.2.10",strings.local("Versión experimental · Rust / Direct3D 11","Experimental native build · Rust / Direct3D 11"),Action::Classic),
                    };
                    p.text(label,Rect::new(r.x+15.0,r.y+6.0,r.w-30.0,25.0),TextStyle::new(15.5).weight(700.0),pal.on_surface);
                    let bw=if general{165.0}else{108.0};
                    let br=Rect::new(r.right()-bw-12.0,r.y+40.0,bw,32.0);
                    p.text(hint,Rect::new(r.x+15.0,r.y+34.0,r.w-bw-32.0,44.0),TextStyle::new(12.0).wrap(),pal.on_surface_variant);
                    let label=if general{if self.job.is_some(){strings.get("shellBusy")}else if self.shell_status==lifecycle::ShellState::Running{strings.get("shellStop")}else{strings.get("shellStart")}}else if self.section==Section::Performance{strings.local("Actualizar","Refresh")}else if self.section==Section::About{strings.local("Avanzado","Advanced")}else{strings.local("Abrir","Open")};
                    button(p,br,label,pal,false);
                    if !general||self.job.is_none()&&matches!(self.shell_status,lifecycle::ShellState::Running|lifecycle::ShellState::Stopped){if let Some(rect)=intersect(br,content){hits.push(Hit{rect,action});}}
                }
                y+=extra;
            }
            for &i in &rows{
                let row=&ROWS[i];let r=Rect::new(content.x+3.0,y,content.w-14.0,ROW_H-8.0);y+=ROW_H;
                if intersect(r,content).is_none(){continue;}
                pane(p,r,17.0,pal,glass);
                let v=self.drag.as_ref().filter(|d|d.row==i).map(|d|&d.value).or_else(||value.pointer(row.path)).unwrap_or(&Value::Null);
                let ctl_w= if matches!(row.kind,Kind::Toggle){58.0}else{(r.w*0.40).clamp(118.0,230.0)};
                let tx=Rect::new(r.x+14.0,r.y+8.0,(r.w-ctl_w-37.0).max(50.0),24.0);
                p.text(strings.get(row.label),tx,TextStyle::new(14.0).weight(650.0),pal.on_surface);
                let hint=if !self.query.is_empty(){strings.get(row.section.key())}else{strings.get(row.hint)};
                if !hint.is_empty(){p.text(hint,Rect::new(tx.x,r.y+34.0,tx.w,29.0),TextStyle::new(11.0).wrap(),pal.on_surface_variant);}
                match row.kind {
                    Kind::Toggle=>{
                        let on=v.as_bool().unwrap_or(false);
                        let track=Rect::new(r.right()-63.0,r.y+23.0,46.0,25.0);
                        p.rect(track,13.0,if on{pal.primary.with_alpha(0.80)}else{pal.surface_container_highest.with_alpha(0.82)});
                        p.outline(track,13.0,0.8,pal.outline_variant);
                        let x=if on{track.right()-12.5}else{track.x+12.5};
                        p.circle(x,track.y+12.5,9.0,if on{pal.on_primary}else{pal.on_surface_variant});
                        if let Some(rect)=intersect(r,content){hits.push(Hit{rect,action:Action::Toggle(i)});}
                    }
                    Kind::Choice(_)=>{
                        let br=Rect::new(r.right()-ctl_w-15.0,r.y+19.0,ctl_w,32.0);
                        button(p,br,&row_label(strings,i,v),pal,false);
                        p.text("⌄",Rect::new(br.right()-19.0,br.y,16.0,br.h),TextStyle::new(12.0).center(),pal.on_surface_variant);
                        if let Some(rect)=intersect(br,content){hits.push(Hit{rect,action:Action::Choice(i,br)});}
                    }
                    Kind::Range{min,max,..}=>{
                        let bar=Rect::new(r.right()-ctl_w-16.0,r.y+44.0,ctl_w,5.0);
                        let ratio=((v.as_f64().unwrap_or(min)-min)/(max-min)).clamp(0.0,1.0) as f32;
                        p.text(&row_label(strings,i,v),Rect::new(bar.x,r.y+5.0,bar.w,26.0),TextStyle::new(12.0).weight(650.0).center(),pal.on_surface);
                        p.rect(bar,3.0,pal.surface_container_highest);
                        p.rect(Rect::new(bar.x,bar.y,bar.w*ratio,bar.h),3.0,pal.primary);
                        p.circle(bar.x+bar.w*ratio,bar.y+bar.h/2.0,8.0,pal.primary);
                        let target=Rect::new(bar.x-8.0,r.y+28.0,bar.w+16.0,36.0);
                        if let Some(rect)=intersect(target,content){hits.push(Hit{rect,action:Action::Slider(i,bar)});}
                    }
                }
            }
            if rows.is_empty()&&extra==0.0{
                let message=if self.query.is_empty(){strings.local("Las opciones avanzadas están disponibles en Acerca de.","Advanced options are available in About.")}else{strings.get("searchNoResults")};
                p.text(message,Rect::new(content.x+12.0,content.y+20.0,content.w-24.0,70.0),TextStyle::new(15.0).wrap(),pal.on_surface);
            }
            p.unclip();
            if self.max_scroll>0.0{
                let thumb=(content.h*content.h/total).max(24.0).min(content.h);
                let y=content.y+scroll/self.max_scroll*(content.h-thumb);
                p.rect(Rect::new(content.right()-5.0,y,3.0,thumb),1.5,pal.on_surface_variant.with_alpha(0.56));
            }
            let status=notice.unwrap_or(if self.job.is_some(){strings.get("wallpaperApplying")}else{""});
            p.text(status,Rect::new(content.x,h-32.0,content.w,22.0),TextStyle::new(11.0),if notice.is_some(){pal.error}else{pal.on_surface_variant});
            if let Some(popup)=popup{
                if let Kind::Choice(options)=ROWS[popup.row].kind{
                    let ph=options.len() as f32*32.0+12.0;
                    let pw=popup.anchor.w.max(170.0).min(w-MARGIN*2.0);
                    let x=(popup.anchor.right()-pw).clamp(MARGIN,w-pw-MARGIN);
                    let y=if popup.anchor.bottom()+ph<h-12.0{popup.anchor.bottom()+5.0}else{(popup.anchor.y-ph-5.0).max(12.0)};
                    let pr=Rect::new(x,y,pw,ph);
                    p.rect(bounds,20.0,Color::rgba(0.0,0.0,0.0,0.10));pane(p,pr,15.0,pal,glass);
                    // Modal hit list, so clicking outside dismisses rather
                    // than toggling another setting underneath the popup.
                    hits.clear();hits.push(Hit{rect:bounds,action:Action::Dismiss});
                    for (n,(id,label)) in options.iter().enumerate(){
                        let r=Rect::new(x+6.0,y+6.0+n as f32*32.0,pw-12.0,30.0);
                        if value.pointer(ROWS[popup.row].path).and_then(Value::as_str)==Some(*id)||pointer.is_some_and(|pt|contains(r,pt)){p.rect(r,9.0,pal.primary.with_alpha(0.25));}
                        p.text(strings.get(label),Rect::new(r.x+8.0,r.y,r.w-16.0,r.h),TextStyle::new(12.0),pal.on_surface);
                        hits.push(Hit{rect:r,action:Action::Pick(popup.row,n)});
                    }
                }
            }
            if let Some(hit)=focus.and_then(|i|hits.get(i)){p.outline(hit.rect,8.0,1.7,pal.primary);}
        })?;
        self.hits=hits;
        self.dirty=false;self.last_present=Instant::now();
        Ok(())
    }
}


// Same visual entry point as the original Settings: wallpaper preview, Material
// palette and the six real offline gallery images. The images decode once, off
// the UI thread; only the visible card geometry is redrawn when moving.
#[allow(clippy::too_many_arguments)]
fn draw_wallpaper_home(p:&mut Painter,clip:Rect,y:f32,t:&Texts,cfg:&Config,wall:&Option<(u32,Arc<IconImage>)>,thumbs:&[Option<IconImage>],selected:Option<u8>,busy:bool,pal:Palette,glass:bool,hits:&mut Vec<Hit>){
    let x=clip.x+3.0;
    let w=clip.w-14.0;
    let hero=Rect::new(x,y,w,128.0);
    if intersect(hero,clip).is_some(){
        pane(p,hero,19.0,pal,glass);
        let image=Rect::new(x+14.0,y+12.0,w*0.43,104.0);
        if let Some((generation,im))=wall{p.image(0x4845524f_00000000+u64::from(*generation),im,image,13.0);}
        else{p.rect_vgradient(image,13.0,pal.primary_container,pal.surface);}
        let sw=28.0_f32.min((w*0.43-22.0)/4.0);
        let cols=[pal.primary,pal.secondary,pal.tertiary,pal.primary_container,pal.secondary_container,pal.tertiary_container,pal.surface,pal.error];
        let cx=x+w*0.72-((sw+7.0)*4.0-7.0)/2.0;
        let cy=y+64.0-(sw*2.0+7.0)/2.0;
        let boxr=Rect::new(cx-9.0,cy-9.0,4.0*(sw+7.0)+11.0,sw*2.0+25.0);
        pane(p,boxr,14.0,pal,glass);
        for (n,color) in cols.into_iter().enumerate(){p.rect(Rect::new(cx+(n%4) as f32*(sw+7.0),cy+(n/4) as f32*(sw+7.0),sw,sw),7.0,color);}
    }
    let header=Rect::new(x+8.0,y+140.0,w-16.0,23.0);
    if intersect(header,clip).is_some(){p.text(t.get("wallpaperGalleryTitle"),header,TextStyle::new(13.0).weight(700.0),pal.primary);}
    let gal=Rect::new(x,y+170.0,w,236.0);
    if intersect(gal,clip).is_some(){
        pane(p,gal,19.0,pal,glass);
        p.text(t.get("wallpaperGalleryHint"),Rect::new(x+12.0,gal.y+7.0,w-24.0,22.0),TextStyle::new(11.5),pal.on_surface_variant);
        let cw=(w-40.0)/3.0;
        for i in 0..6{
            let card=Rect::new(x+12.0+(i%3) as f32*(cw+8.0),gal.y+34.0+(i/3) as f32*84.0,cw,77.0);
            if intersect(card,clip).is_none(){continue}
            if let Some(Some(im))=thumbs.get(i){p.image(0x47414c00+i as u64,im,card,12.0);}
            else{p.rect_vgradient(card,12.0,pal.secondary_container,pal.surface);}
            p.rect_vgradient(Rect::new(card.x,card.bottom()-28.0,card.w,28.0),7.0,Color::rgba(0.0,0.0,0.0,0.0),Color::rgba(0.0,0.0,0.0,0.76));
            p.text(t.wallpaper_name(i),Rect::new(card.x+7.0,card.bottom()-23.0,card.w-14.0,20.0),TextStyle::new(11.0).weight(550.0),Color::rgba(1.0,1.0,1.0,1.0));
            if selected==Some(i as u8+1)&&cfg.desktop.live_wallpaper.is_empty(){p.outline(card,12.0,2.2,pal.primary);}
            if !busy{if let Some(rect)=intersect(card,clip){hits.push(Hit{rect,action:Action::Job(gallery::Job::Gallery(i as u8+1))});}}
        }
        let btn=Rect::new(x+12.0,gal.bottom()-33.0,(w-32.0)*0.55,26.0);
        let clear=Rect::new(btn.right()+8.0,btn.y,w-24.0-btn.w-8.0,26.0);
        for (r,label,job) in [(btn,t.get("wallpaperFromPc"),gallery::Job::File),(clear,t.get("wallpaperOff"),gallery::Job::Clear)]{
            button(p,r,label,pal,false);if !busy{if let Some(rect)=intersect(r,clip){hits.push(Hit{rect,action:Action::Job(job)});}}
        }
    }
    let folder=Rect::new(x,y+416.0,w,92.0);
    if intersect(folder,clip).is_some(){
        pane(p,folder,17.0,pal,glass);
        let label=if cfg.desktop.live_wallpaper.is_empty(){t.get("wallpaperDir")}else{t.get("wallpaperAnimated")};
        let hint=if cfg.desktop.live_wallpaper.is_empty(){if cfg.paths.wallpaper_dir.is_empty(){t.get("wallpaperDirHint")}else{cfg.paths.wallpaper_dir.as_str()}}else{cfg.desktop.live_wallpaper.as_str()};
        p.text(label,Rect::new(x+13.0,folder.y+5.0,w-26.0,23.0),TextStyle::new(14.0).weight(650.0),pal.on_surface);
        p.text(hint,Rect::new(x+13.0,folder.y+26.0,w-26.0,23.0),TextStyle::new(11.0),pal.on_surface_variant);
        let r1=Rect::new(x+13.0,folder.y+55.0,(w-34.0)/2.0,28.0);
        let r2=Rect::new(r1.right()+8.0,r1.y,r1.w,r1.h);
        let options=if cfg.desktop.live_wallpaper.is_empty(){[(r1,t.get("folderChoose"),gallery::Job::Folder),(r2,t.get("folderDefault"),gallery::Job::DefaultFolder)]}else{[(r1,t.get("wallpaperAnimatedChoose"),gallery::Job::File),(r2,t.get("wallpaperAnimatedOff"),gallery::Job::StopAnimated)]};
        for (r,label,job) in options{button(p,r,label,pal,false);if !busy{if let Some(rect)=intersect(r,clip){hits.push(Hit{rect,action:Action::Job(job)});}}}
    }
}

fn use_ui(f:impl FnOnce(&mut Ui)){UI.with(|cell|{if let Ok(mut borrow)=cell.try_borrow_mut(){if let Some(ui)=borrow.as_mut(){f(ui);}}});}
fn redrawn(ui:&mut Ui){
    if let Err(e)=ui.draw(){
        norbanner_shell::log::line(&format!("native settings draw: {e:#}"));
        // Close only the experimental window if its GPU surface fails.
        unsafe{let _=PostMessageW(Some(ui.hwnd),WM_CLOSE,WPARAM(0),LPARAM(0));}
    }
}
unsafe extern "system" fn wndproc(hwnd:HWND,msg:u32,wp:WPARAM,lp:LPARAM)->LRESULT{
    match msg {
        WM_NCCALCSIZE=>return LRESULT(0),
        WM_ERASEBKGND=>return LRESULT(1),
        WM_PAINT=>{
            let mut ps=PAINTSTRUCT::default();
            unsafe{let _=BeginPaint(hwnd,&mut ps);}
            use_ui(|ui|{if !ui.moving||ui.last_present.elapsed()>=Duration::from_millis(15){redrawn(ui);}});
            unsafe{let _=EndPaint(hwnd,&ps);}
            return LRESULT(0)
        }
        WM_NCHITTEST=>{
            let mut pt=point(lp);unsafe{let _=ScreenToClient(hwnd,&mut pt);}
            let (pw,ph,scale)=size(hwnd);let x=pt.x as f32/scale;let y=pt.y as f32/scale;let w=pw as f32/scale;let h=ph as f32/scale;
            let left=x<6.0;let right=x>w-6.0;let top=y<6.0;let bottom=y>h-6.0;
            let hit=match(left,right,top,bottom){
                (true,_,true,_)=>HTTOPLEFT,(_,true,true,_)=>HTTOPRIGHT,(true,_,_,true)=>HTBOTTOMLEFT,(_,true,_,true)=>HTBOTTOMRIGHT,
                (true,_,_,_)=>HTLEFT,(_,true,_,_)=>HTRIGHT,(_,_,true,_)=>HTTOP,(_,_,_,true)=>HTBOTTOM,
                _=>{
                    let nav=NAV.min(w*0.33);
                    let search_w=((w-nav-2.0*MARGIN-115.0)*0.47).clamp(126.0,275.0);
                    if (y<70.0 && x<w-search_w-92.0 && x>nav+MARGIN) || (y<64.0&&x<nav+MARGIN) {HTCAPTION}else{HTCLIENT}
                }
            };
            return LRESULT(hit as isize)
        }
        WM_GETMINMAXINFO=>{
            if lp.0!=0{
                let (_,_,s)=size(hwnd);
                // SAFETY: Windows owns a writable MINMAXINFO for this message.
                let info=unsafe{&mut *(lp.0 as *mut MINMAXINFO)};
                info.ptMinTrackSize.x=(710.0*s) as i32;
                info.ptMinTrackSize.y=(475.0*s) as i32;
            }
            return LRESULT(0)
        }
        WM_MOVE|WM_SIZE=>{use_ui(|ui|ui.invalidate());}
        WM_DPICHANGED=>{
            if lp.0!=0{
                let r=unsafe{*(lp.0 as *const RECT)};
                unsafe{let _=SetWindowPos(hwnd,None,r.left,r.top,r.right-r.left,r.bottom-r.top,SWP_NOZORDER|SWP_NOACTIVATE);}
            }
            use_ui(|ui|ui.invalidate());return LRESULT(0)
        }
        WM_ENTERSIZEMOVE=>{use_ui(|ui|{ui.moving=true;ui.popup=None;ui.activity();});unsafe{let _=SetTimer(Some(hwnd),MOVING_TIMER,16,None);}return LRESULT(0);}
        WM_EXITSIZEMOVE=>{
            unsafe{let _=KillTimer(Some(hwnd),MOVING_TIMER);}
            use_ui(|ui|{
                ui.moving=false;
                if location(hwnd).is_some_and(|(monitor,_,_)|monitor!=ui.wall_monitor){ui.request_wallpaper();}
                ui.activity();
            });return LRESULT(0)
        }
        WM_TIMER=>{
            if wp.0==MOVING_TIMER{use_ui(|ui|{if ui.last_present.elapsed()>=Duration::from_millis(15){redrawn(ui);}});}
            if wp.0==REST_TIMER{
                use_ui(|ui|{
                    if !ui.moving&&ui.drag.is_none(){
                        unsafe{let _=KillTimer(Some(hwnd),REST_TIMER);}
                        if !ui.rested{ui.gpu.rest();ui.rested=true;}
                    }
                });
            }
            return LRESULT(0)
        }
        WALL_READY=>{use_ui(Ui::accept_wallpaper);return LRESULT(0)}
        GALLERY_READY=>{use_ui(Ui::accept_gallery);return LRESULT(0)}
        JOB_READY=>{use_ui(Ui::accept_job);return LRESULT(0)}
        WM_SETTINGCHANGE=>{use_ui(|ui|{ui.refresh();if wp.0==20 && ui.request.is_none(){ui.request_wallpaper();}});}
        WM_ACTIVATE=>if wp.0&0xffff!=0{use_ui(|ui|{if ui.job.is_none(){ui.refresh();}if ui.section==Section::General{ui.shell_status=lifecycle::status();}if location(hwnd).is_some_and(|(m,_,_)|m!=ui.wall_monitor){ui.request_wallpaper();}});}
        WM_LBUTTONDOWN=>{
            let pt=logical(hwnd,lp);
            use_ui(|ui|{
                ui.pointer=Some(pt);
                ui.focus=ui.hits.iter().rposition(|hit|contains(hit.rect,pt));
                if let Some(action)=ui.focus.and_then(|f|ui.hits.get(f)).map(|h|h.action) {
                    if !matches!(action,Action::Search|Action::ClearSearch){ui.searching=false;}
                    ui.activate(action,Some(pt));
                }else{ui.searching=false;ui.popup=None;ui.activity();}
            });return LRESULT(0)
        }
        WM_MOUSEMOVE=>{use_ui(|ui|ui.pointer_move(logical(hwnd,lp)));return LRESULT(0)}
        WM_LBUTTONUP=>{use_ui(Ui::end_drag);return LRESULT(0)}
        WM_CAPTURECHANGED=>{use_ui(|ui|{if ui.drag.take().is_some(){ui.activity();}});return LRESULT(0)}
        WM_MOUSEWHEEL=>{
            let delta=((wp.0>>16) as u16 as i16) as f32;
            use_ui(|ui|ui.scroll_by(-delta/120.0*ROW_H*1.5));return LRESULT(0)
        }
        WM_KEYDOWN=>{use_ui(|ui|ui.key(wp.0 as u16));return LRESULT(0)}
        WM_CHAR=>{use_ui(|ui|ui.character(wp.0 as u16));return LRESULT(0)}
        WM_CLOSE=>{unsafe{let _=DestroyWindow(hwnd);}return LRESULT(0)}
        WM_DESTROY=>{unsafe{PostQuitMessage(0);}return LRESULT(0)}
        _=>{}
    }
    unsafe{DefWindowProcW(hwnd,msg,wp,lp)}
}
fn legacy_exe()->std::io::Result<PathBuf>{
    let current=std::env::current_exe()?;
    let saved=current.with_file_name("norbanner-settings-legacy.exe");
    if saved.is_file(){return Ok(saved)}
    let old=current.with_file_name("norbanner-settings.exe");
    if old.is_file()&&!old.to_string_lossy().eq_ignore_ascii_case(&current.to_string_lossy()){return Ok(old)}
    Err(std::io::Error::new(std::io::ErrorKind::NotFound,"Legacy Settings backup not found"))
}
fn run()->Result<()>{
    // Never attach the launcher, alter the taskbar or enable autostart.
    // Use the adjacent portable config, just like the existing Settings.
    if std::env::var_os("NORBANNER_CONFIG").is_none()
        && let Ok(exe)=std::env::current_exe()
        && let Some(path)=norbanner_config::adjacent_config(&exe){
        unsafe{std::env::set_var("NORBANNER_CONFIG",path);}
    }
    // Keep the legacy updater entry points intact, even when this EXE is the default Settings.
    let args:Vec<_>=std::env::args_os().skip(1).collect();
    if args.iter().any(|a|a=="--update"||a=="--install-update"){
        Command::new(legacy_exe()?).args(args).spawn()?;return Ok(())
    }
    if let Ok(old)=legacy_exe() {if shell_link::is_executable_running(&old){Command::new(old).spawn()?;return Ok(())}}
    unsafe{
        let _=SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let instance=GetModuleHandleW(None)?;
        let mutex=Owned::new(CreateMutexW(None,true,w!("Local\\Mewons.NativeSettings"))?);
        if GetLastError()==ERROR_ALREADY_EXISTS{
            if let Ok(existing)=FindWindowW(CLASS,windows::core::PCWSTR::null()){let _=ShowWindow(existing,SW_RESTORE);let _=SetForegroundWindow(existing);}
            return Ok(())
        }
        CoInitializeEx(None,COINIT_APARTMENTTHREADED).ok()?;
        struct Com;impl Drop for Com{fn drop(&mut self){unsafe{CoUninitialize();}}}
        let _com=Com;
        let class=WNDCLASSW{lpfnWndProc:Some(wndproc),hInstance:instance.into(),lpszClassName:CLASS,hCursor:LoadCursorW(None,IDC_ARROW)?,..Default::default()};
        if RegisterClassW(&class)==0{return Err(anyhow::anyhow!("could not register native Settings window"));}
        let m=system::primary_monitor().context("no monitor")?;
        let ww=(830.0*m.scale) as i32;
        let wh=(575.0*m.scale) as i32;
        let width=ww.min((m.work_right-m.work_left-24).max(400));
        let height=wh.min((m.work_bottom-m.work_top-24).max(300));
        let hwnd=CreateWindowExW(WS_EX_NOREDIRECTIONBITMAP|WS_EX_APPWINDOW,CLASS,WINDOW_TITLE,
            WS_POPUP|WS_SYSMENU|WS_THICKFRAME|WS_MINIMIZEBOX,
            m.work_left+(m.work_right-m.work_left-width)/2,m.work_top+(m.work_bottom-m.work_top-height)/2,
            width,height,None,None,Some(instance.into()),None)?;
        let made=Ui::new(hwnd);
        let mut ui=match made{Ok(u)=>u,Err(e)=>{let _=DestroyWindow(hwnd);return Err(e);}};
        ui.draw()?;
        UI.with(|cell|*cell.borrow_mut()=Some(ui));
        let _=ShowWindow(hwnd,SW_SHOW);
        let _=SetForegroundWindow(hwnd);
        use_ui(|ui|ui.activity());
        let mut message=MSG::default();
        loop{
            let status=GetMessageW(&mut message,None,0,0).0;
            if status<=0{break;}
            let _=TranslateMessage(&message);
            DispatchMessageW(&message);
        }
        UI.with(|cell|{cell.borrow_mut().take();});
        drop(mutex);
    }
    Ok(())
}
fn main(){
    if let Err(e)=run(){
        let msg=HSTRING::from(format!("Mewon's — Native Settings\n{e:#}\n\nOpen the backed-up Settings with norbanner-settings-legacy.exe."));
        unsafe{let _=MessageBoxW(None,&msg,WINDOW_TITLE,MB_OK|MB_ICONERROR);}
    }
}
