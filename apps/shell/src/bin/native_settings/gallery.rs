//! Native wallpaper gallery and Settings actions; original catalog assets and checked COM operations.
use std::{env,fs,io::{self,Read,Write},path::{Path,PathBuf},sync::atomic::{AtomicU64,Ordering}};
use norbanner_shell::{icons::IconImage, imagery, wallpaper, shell_link};
use serde_json::json;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::UI::WindowsAndMessaging::{SPI_SETDESKWALLPAPER, SPIF_SENDCHANGE, SPIF_UPDATEINIFILE,SystemParametersInfoW};
struct Wallpaper { name:&'static str, bytes:&'static [u8] }
macro_rules! wallpaper { ($name:literal)=>{Wallpaper{name:$name,bytes:include_bytes!(concat!("../../../../settings/wallpapers/",$name))}}; }
static CATALOG:[Wallpaper;6]=[wallpaper!("desktop-01.jpg"),wallpaper!("desktop-02.jpg"),wallpaper!("desktop-03.jpg"),wallpaper!("desktop-04.jpg"),wallpaper!("desktop-05.jpg"),wallpaper!("desktop-06.jpg")];
static TEMPORARY:AtomicU64=AtomicU64::new(0);
struct Apartment;
impl Apartment {
  fn new()->Result<Self,String>{
    unsafe{CoInitializeEx(None,COINIT_APARTMENTTHREADED)}.ok().map_err(|e|e.to_string())?;
    Ok(Self)
  }
}
impl Drop for Apartment{fn drop(&mut self){unsafe{CoUninitialize();}}}
fn cache_dir()->Result<PathBuf,String>{env::var_os("LOCALAPPDATA").map(|r|PathBuf::from(r).join("Norbanner").join("Wallpapers")).ok_or_else(||"Local application data unavailable".into())}
fn entry(id:u8)->Result<&'static Wallpaper,String>{id.checked_sub(1).and_then(|i|CATALOG.get(usize::from(i))).ok_or_else(||"Unknown wallpaper".into())}
fn materialize(asset: &Wallpaper, root: &Path) -> Result<PathBuf, String> {
    fs::create_dir_all(root).map_err(|error| error.to_string())?;
    let destination = root.join(asset.name);
    // Bound reads even if someone replaced our cached file with a larger one.
    if let Ok(file) = fs::File::open(&destination)
        && file
            .metadata()
            .is_ok_and(|metadata| metadata.len() == asset.bytes.len() as u64)
    {
        let mut bytes = Vec::with_capacity(asset.bytes.len());
        if file
            .take(asset.bytes.len() as u64 + 1)
            .read_to_end(&mut bytes)
            .is_ok()
            && bytes == asset.bytes
        {
            return Ok(destination);
        }
    }
    let temporary = root.join(format!(
        ".{}-{}-{}.tmp",
        asset.name,
        std::process::id(),
        TEMPORARY.fetch_add(1, Ordering::Relaxed)
    ));
    let result = (|| -> std::io::Result<()> {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        file.write_all(asset.bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, &destination)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result.map_err(|error| error.to_string())?;
    Ok(destination)
}

fn apply_at(
    id: u8,
    root: &Path,
    set: impl FnOnce(&Path) -> Result<(), String>,
) -> Result<(), String> {
    let asset = entry(id)?;
    let path = materialize(asset, root)?;
    set(&path)
}


pub fn thumbnails()->Vec<Option<IconImage>>{
 let Ok(_com)=Apartment::new() else{return Vec::new()};
 CATALOG.iter().map(|asset|imagery::decode(asset.bytes,320,40_000_000)).collect()
}
pub fn selected()->Option<u8>{
 let current=wallpaper::current()?;
 let root=cache_dir().ok()?;
 CATALOG.iter().position(|a|root.join(a.name).to_string_lossy().eq_ignore_ascii_case(&current.to_string_lossy())).map(|i|i as u8+1)
}
#[derive(Clone,Copy,Debug)]
pub enum Job { Gallery(u8), File, Folder, DefaultFolder, StopAnimated, Clear, ShellToggle }
pub fn perform(job:Job,hwnd:isize,config_path:&Path)->Result<bool,String>{
 let _com=Apartment::new()?;
 match job {
  Job::Gallery(id)=>{apply_at(id,&cache_dir()?,|path|wallpaper::set(path).map_err(|e|e.to_string()))?;write_patch(config_path,json!({"desktop":{"liveWallpaper":""}}))?;}
  Job::File=>{
   let Some(file)=pick_path(hwnd,Some(("Images / GIF / video","*.png;*.jpg;*.jpeg;*.bmp;*.webp;*.gif;*.mp4;*.webm;*.mov;*.mkv;*.avi;*.wmv")))else{return Ok(false)};
   let path=PathBuf::from(&file);
   if !path.is_absolute()||!path.is_file()||std::fs::metadata(&path).map_err(|e|e.to_string())?.len()==0{return Err("Invalid wallpaper file".into())}
   let kind=wallpaper::media(&path).ok_or("Unsupported wallpaper")?;
   if kind.moves(){write_patch(config_path,json!({"desktop":{"liveWallpaper":file}}))?;}
   else{wallpaper::set(&path).map_err(|e|e.to_string())?;write_patch(config_path,json!({"desktop":{"liveWallpaper":""}}))?;}
  }
  Job::Folder=>{let Some(folder)=pick_path(hwnd,None)else{return Ok(false)};if !Path::new(&folder).is_dir(){return Err("Invalid folder".into())}write_patch(config_path,json!({"paths":{"wallpaperDir":folder}}))?;}
  Job::DefaultFolder=>write_patch(config_path,json!({"paths":{"wallpaperDir":""}}))?,
  Job::StopAnimated=>write_patch(config_path,json!({"desktop":{"liveWallpaper":""}}))?,
  Job::Clear=>{let mut empty=[0u16];unsafe{SystemParametersInfoW(SPI_SETDESKWALLPAPER,0,Some(empty.as_mut_ptr().cast()),SPIF_UPDATEINIFILE|SPIF_SENDCHANGE)}.map_err(|e|e.to_string())?;write_patch(config_path,json!({"desktop":{"liveWallpaper":""}}))?;}
  Job::ShellToggle=>{super::lifecycle::toggle()?;}
 }
 Ok(true)
}
fn write_patch(path:&Path,patch:serde_json::Value)->Result<(),String>{
 norbanner_config::patch(path,patch).map_err(|e|e.to_string())?;
 shell_link::notify_config_changed();Ok(())
}
fn pick_path(owner: isize, filter: Option<(&str, &str)>) -> Option<String> {
    use windows::{
        Win32::{
            Foundation::HWND,
            System::Com::{
                CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
                CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize,
            },
            UI::Shell::{
                Common::COMDLG_FILTERSPEC, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS, FileOpenDialog,
                IFileOpenDialog, SIGDN_FILESYSPATH,
            },
        },
        core::{HSTRING, PCWSTR},
    };
    let filter = filter.map(|(name, patterns)| (HSTRING::from(name), HSTRING::from(patterns)));
    // SAFETY: COM on this worker thread only, balanced by CoUninitialize; the
    // strings outlive the dialog, and the returned path is freed once read.
    unsafe {
        let initialized =
            CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).is_ok();
        let picked = (|| {
            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
            if let Some((name, patterns)) = &filter {
                let types = [COMDLG_FILTERSPEC {
                    pszName: PCWSTR(name.as_ptr()),
                    pszSpec: PCWSTR(patterns.as_ptr()),
                }];
                dialog.SetFileTypes(&types).ok()?;
            } else {
                let options = dialog.GetOptions().ok()?;
                dialog
                    .SetOptions(options | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM)
                    .ok()?;
            }
            dialog.Show(Some(HWND(owner as *mut _))).ok()?;
            let path = dialog
                .GetResult()
                .ok()?
                .GetDisplayName(SIGDN_FILESYSPATH)
                .ok()?;
            let text = path.to_string().ok();
            CoTaskMemFree(Some(path.0 as *const _));
            text
        })();
        if initialized {
            CoUninitialize();
        }
        picked
    }
}


#[cfg(test)]
mod tests{
 use super::*;
 #[test] fn native_gallery_assets_and_bounds(){let thumbs=thumbnails();assert_eq!(thumbs.len(),6);assert!(thumbs.iter().all(|im|im.as_ref().is_some_and(|im|im.width<=320&&im.height<=320)));assert!(entry(0).is_err());assert!(entry(7).is_err());}
}
