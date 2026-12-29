//! Data model for the first native Settings build. Uses the very same config
//! patches as the web Settings, not a shadow copy or a second schema.
use norbanner_config::{Config, Language};
use norbanner_shell::system::{self, UiLanguage};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section { Wallpaper, Style, Effects, Desktop, Bar, Panels, Sound, Shortcuts, Performance, Plugins, General, About }
pub const SECTIONS: [Section;12] = [Section::Wallpaper,Section::Style,Section::Effects,Section::Desktop,Section::Bar,Section::Panels,Section::Sound,Section::Shortcuts,Section::Performance,Section::Plugins,Section::General,Section::About];
impl Section {
    pub fn key(self) -> &'static str {
        match self {
            Self::Wallpaper=>"navWallpaper", Self::Style=>"navStyle", Self::Effects=>"navLook",
            Self::Desktop=>"desktop", Self::Bar=>"navBar", Self::Panels=>"navPanels", Self::Sound=>"navSound",
            Self::Shortcuts=>"navShortcuts", Self::Performance=>"performance", Self::Plugins=>"navPlugins",
            Self::General=>"navGeneral", Self::About=>"navAbout",
        }
    }
}

pub struct Texts { data: Value, en: Value, pub spanish: bool }
impl Texts {
    pub fn new(language: Language) -> Self {
        use Language::*;
        let (source, spanish) = match (language, system::ui_language()) {
            (Es,_)|(System,UiLanguage::Spanish)=>(include_str!("../../../../settings/src/i18n/es.json"),true),
            (Fr,_)|(System,UiLanguage::French)=>(include_str!("../../../../settings/src/i18n/fr.json"),false),
            (Pt,_)|(System,UiLanguage::Portuguese)=>(include_str!("../../../../settings/src/i18n/pt.json"),false),
            (Zh,_)|(System,UiLanguage::Chinese)=>(include_str!("../../../../settings/src/i18n/zh.json"),false),
            (Hi,_)|(System,UiLanguage::Hindi)=>(include_str!("../../../../settings/src/i18n/hi.json"),false),
            (Ar,_)|(System,UiLanguage::Arabic)=>(include_str!("../../../../settings/src/i18n/ar.json"),false),
            (Bn,_)|(System,UiLanguage::Bengali)=>(include_str!("../../../../settings/src/i18n/bn.json"),false),
            _=>(include_str!("../../../../settings/src/i18n/en.json"),false),
        };
        let read = |s| serde_json::from_str(s).unwrap_or(Value::Null);
        Self { data:read(source), en:read(include_str!("../../../../settings/src/i18n/en.json")), spanish }
    }
    pub fn wallpaper_name(&self,i:usize)->&str{
        self.data.get("wallpaperNames").and_then(|v|v.get(i)).and_then(Value::as_str)
            .or_else(||self.en.get("wallpaperNames").and_then(|v|v.get(i)).and_then(Value::as_str)).unwrap_or("—")
    }
    pub fn get<'a>(&'a self, key: &'a str) -> &'a str {
        if self.spanish{match key{
            "navLook"=>return "Marco y efectos",
            "navBar"=>return "Barra de tareas",
            "navShortcuts"=>return "Atajos de teclado",
            "colourSource"=>return "Color de acento",
            "startupAnimation"=>return "Animación al iniciar",
            "shutdownAnimation"=>return "Animación al salir",
            _=>{}
        }}
        self.data.get(key).and_then(Value::as_str).or_else(||self.en.get(key).and_then(Value::as_str)).unwrap_or(key)
    }
    pub fn local<'a>(&self, es:&'a str, en:&'a str) -> &'a str { if self.spanish {es} else {en} }
}
#[derive(Clone, Copy, Debug)]
pub enum Kind {
    Toggle,
    Choice(&'static [(&'static str,&'static str)]),
    Range { min: f64, max: f64, step: f64, unit: &'static str, integer: bool },
}
#[derive(Clone, Copy, Debug)]
pub struct Row { pub section: Section, pub path: &'static str, pub label: &'static str, pub hint: &'static str, pub kind: Kind, pub requires: &'static str }
use Section::*;
macro_rules! toggle {
    ($s:ident,$p:literal,$l:literal,$h:literal) => { Row{section:$s,path:$p,label:$l,hint:$h,kind:Kind::Toggle,requires:""} };
    ($s:ident,$p:literal,$l:literal,$h:literal,$r:literal) => { Row{section:$s,path:$p,label:$l,hint:$h,kind:Kind::Toggle,requires:$r} };
}
macro_rules! choice {
    ($s:ident,$p:literal,$l:literal,$h:literal,$items:expr) => { Row{section:$s,path:$p,label:$l,hint:$h,kind:Kind::Choice($items),requires:""} };
}
macro_rules! range {
    ($s:ident,$p:literal,$l:literal,$h:literal,$min:expr,$max:expr,$step:expr,$unit:literal,$int:expr,$req:literal) => { Row{section:$s,path:$p,label:$l,hint:$h,kind:Kind::Range{min:$min,max:$max,step:$step,unit:$unit,integer:$int},requires:$req} };
}
const SIDES:&[(&str,&str)] = &[("left","barSideLeft"),("right","barSideRight"),("top","barSideTop"),("bottom","barSideBottom")];
const SIZES:&[(&str,&str)] = &[("small","barLogoSizeSmall"),("medium","barLogoSizeMedium"),("large","barLogoSizeLarge")];
const PERF:&[(&str,&str)] = &[("max","performanceMax"),("balanced","performanceBalanced"),("visual","performanceVisual")];
pub const ROWS:&[Row] = &[
    choice!(Wallpaper,"/desktop/liveWallpaperQuality","wallpaperQuality","wallpaperQualityHint", &[("performance","wallpaperQualityPerformance"),("balanced","wallpaperQualityBalanced"),("original","wallpaperQualityOriginal")]),
    choice!(Wallpaper,"/launcher/galleryStyle","galleryStyle","", &[("cinematic","galleryCinematic"),("minimal","galleryMinimal"),("neon","galleryNeon")]),
    toggle!(Wallpaper,"/launcher/galleryAnimation","galleryAnimation",""),
    choice!(Style,"/theme/mode","mode","", &[("dark","modeDark"),("light","modeLight"),("system","modeSystem")]),
    choice!(Style,"/theme/source","colourSource","colourSourceHint", &[("wallpaper","sourceWallpaper"),("accent","sourceAccent"),("custom","sourceCustom")]),
    toggle!(Style,"/theme/musicPalette","musicPalette","musicPaletteHint"),
    toggle!(Style,"/theme/liquidGlass","liquidGlass","liquidGlassHint"),
    range!(Style,"/theme/glassTint","glassTint","",0.0,1.0,0.05,"",false,"/theme/liquidGlass"),
    choice!(Style,"/theme/glassFrame","glassFrame","", &[("soft","glassFrameSoft"),("clear","glassFrameClear"),("pane","glassFramePane")]),
    range!(Style,"/theme/frameTransparency","frameTransparency","",0.0,1.0,0.05,"",false,"/theme/liquidGlass"),
    toggle!(Style,"/appearance/transparency/enabled","transparency","transparencyHint"),
    range!(Style,"/appearance/transparency/base","transparencyBase","",0.0,1.0,0.05,"",false,"/appearance/transparency/enabled"),
    range!(Style,"/appearance/transparency/layers","transparencyLayers","",0.0,1.0,0.05,"",false,"/appearance/transparency/enabled"),
    range!(Style,"/appearance/rounding/scale","scaleRounding","",0.5,2.0,0.1,"x",false,""),
    range!(Style,"/appearance/spacing/scale","scaleSpacing","",0.5,2.0,0.1,"x",false,""),
    range!(Style,"/appearance/padding/scale","scalePadding","",0.5,2.0,0.1,"x",false,""),
    range!(Style,"/appearance/font/size/scale","scaleFont","",0.5,2.0,0.1,"x",false,""),
    range!(Effects,"/border/thickness","borderThickness","",0.0,60.0,1.0,"px",false,""),
    range!(Effects,"/border/rounding","borderRounding","",0.0,80.0,1.0,"px",false,""),
    range!(Effects,"/border/smoothing","borderSmoothing","borderSmoothingHint",0.0,80.0,1.0,"px",false,""),
    toggle!(Effects,"/border/keepDuringCapture","keepDuringCapture","keepDuringCaptureHint"),
    toggle!(Effects,"/appearance/neonFrame","neonFrame","neonFrameHint"),
    range!(Effects,"/appearance/neonSpeed","neonSpeed","",0.25,4.0,0.25,"x",false,"/appearance/neonFrame"),
    range!(Effects,"/appearance/neonWidth","neonWidth","",0.25,4.0,0.25,"x",false,"/appearance/neonFrame"),
    range!(Effects,"/appearance/neonHeight","neonHeight","",0.25,4.0,0.25,"x",false,"/appearance/neonFrame"),
    range!(Effects,"/appearance/neonExpand","neonExpand","",0.0,3.0,0.1,"x",false,"/appearance/neonFrame"),
    range!(Effects,"/appearance/neonIntensity","neonIntensity","",0.2,2.0,0.1,"x",false,"/appearance/neonFrame"),
    range!(Effects,"/appearance/animScale","animations","animationsHint",0.0,5.0,0.25,"x",false,""),
    toggle!(Effects,"/appearance/mascotStartupAnimation","startupAnimation","startupAnimationHint"),
    toggle!(Effects,"/appearance/mascotExitAnimation","shutdownAnimation","shutdownAnimationHint"),
    toggle!(Desktop,"/desktop/enabled","desktop","desktopHint"),
    toggle!(Desktop,"/desktop/wallpaper","desktopWallpaper","","/desktop/enabled"),
    toggle!(Desktop,"/desktop/icons","desktopIcons","","/desktop/enabled"),
    choice!(Desktop,"/desktop/iconSize","iconSize","iconSizeHint", &[("small","iconSizeSmall"),("medium","iconSizeMedium"),("large","iconSizeLarge"),("custom","iconSizeCustom")]),
    range!(Desktop,"/desktop/customIconSize","iconSizeCustom","",16.0,64.0,1.0,"px",true,""),
    toggle!(Desktop,"/desktop/themedFolders","folderStyle",""),
    toggle!(Desktop,"/desktop/glassFolders","liquidGlass","","/desktop/themedFolders"),
    choice!(Bar,"/bar/side","barSide","",SIDES),
    toggle!(Bar,"/bar/persistent","barPersistent","barPersistentHint"),
    toggle!(Bar,"/bar/centered","barCentered","barCenteredHint"),
    toggle!(Bar,"/bar/floatingDesktop","barFloatingDesktop","barFloatingDesktopHint"),
    choice!(Bar,"/bar/logoSize","barLogoSize","",SIZES),
    choice!(Bar,"/bar/logoColorMode","barLogoColor","barLogoColorHint", &[("adaptive","barLogoColorAdaptive"),("white","barLogoColorWhite"),("custom","barLogoColorCustom"),("original","barLogoColorOriginal")]),
    toggle!(Bar,"/bar/clock/showSeconds","clockSeconds",""),
    toggle!(Bar,"/bar/clock/showDate","clockDate",""),
    toggle!(Bar,"/bar/clock/showIcon","clockIcon",""),
    toggle!(Bar,"/bar/workspaces/showWindows","workspacesShowWindows",""),
    toggle!(Bar,"/bar/workspaces/perMonitor","workspacesPerMonitor",""),
    toggle!(Bar,"/bar/scrollActions/volume","scrollVolume",""),
    toggle!(Bar,"/bar/scrollActions/brightness","scrollBrightness",""),
    toggle!(Panels,"/dashboard/enabled","dashboard","dashboardHint"),
    toggle!(Panels,"/dashboard/showOnHover","showOnHover","","/dashboard/enabled"),
    range!(Panels,"/dashboard/hoverDelayMs","dashboardHoverDelay","",0.0,1200.0,50.0,"ms",true,"/dashboard/enabled"),
    range!(Panels,"/dashboard/scale","dashboardSize","",0.6,1.5,0.05,"x",false,"/dashboard/enabled"),
    toggle!(Panels,"/dashboard/lyrics","lyricsIsland","lyricsIslandHint","/dashboard/enabled"),
    toggle!(Panels,"/launcher/enabled","launcher","launcherHint"),
    toggle!(Panels,"/launcher/showOnHover","showOnHover","","/launcher/enabled"),
    toggle!(Panels,"/launcher/enableCalculator","calculator","","/launcher/enabled"),
    toggle!(Panels,"/launcher/smartIcons","smartLauncherIcons","smartLauncherIconsHint","/launcher/enabled"),
    toggle!(Panels,"/session/enabled","session","sessionHint"),
    toggle!(Sound,"/osd/enabled","osd","osdHint"),
    toggle!(Sound,"/osd/enableMixer","mixer","mixerHint","/osd/enabled"),
    toggle!(Sound,"/osd/enableBrightness","brightness","","/osd/enabled"),
    choice!(Sound,"/osd/side","osdSide","osdSideHint", &[("auto","osdAuto"),("left","osdLeft"),("right","osdRight")]),
    choice!(Sound,"/osd/position","osdPosition","osdPositionHint", &[("top","osdTop"),("center","osdCenter"),("bottom","osdBottom")]),
    range!(Sound,"/osd/hideDelay","hideDelay","",500.0,5000.0,100.0,"ms",true,"/osd/enabled"),
    range!(Sound,"/services/maxVolume","maxVolume","",0.1,1.0,0.05,"",false,""),
    choice!(Shortcuts,"/launcher/hotkey","launcher","", &[("super","hotkeySuper"),("alt+space","Alt + Space"),("ctrl+space","Ctrl + Space"),("none","hotkeyNone")]),
    choice!(Performance,"/appearance/performance","performance","performanceHint",PERF),
    choice!(General,"/general/language","language","", &[("system","languageSystem"),("es","Español"),("en","English"),("fr","Français"),("pt","Português"),("zh","中文"),("hi","हिन्दी"),("ar","العربية"),("bn","বাংলা")]),
    toggle!(General,"/general/replaceTaskbar","replaceTaskbar","replaceTaskbarHint"),
    toggle!(General,"/general/reserveSpace","reserveSpace","reserveSpaceHint"),
    toggle!(General,"/services/useTwelveHourClock","clock12",""),
    choice!(Desktop,"/desktop/hoverEffect","hoverEffect","", &[("lift","hoverLift"),("glow","hoverGlow"),("tile","hoverTile"),("none","hoverNone")]),
    toggle!(Desktop,"/desktop/sampleScreen","desktopSampleScreen","","/desktop/enabled"),
    choice!(Bar,"/bar/logoKind","barLogo","barLogoHint",&[("mewon","Mewon's"),("windows","Windows"),("custom","logoCustom")]),
    toggle!(Bar,"/bar/showOnHover","showOnHover",""),
    range!(Bar,"/bar/workspaces/shown","workspaces","",1.0,20.0,1.0,"",true,""),
    toggle!(Bar,"/bar/scrollActions/workspaces","scrollWorkspaces",""),
    choice!(Panels,"/dashboard/side","side","",SIDES),
    choice!(Panels,"/dashboard/mediaStyle","mediaStyle","",&[("front","mediaFront"),("classic","mediaClassic")]),
    choice!(Panels,"/dashboard/lyricsAnimation","lyricsAnimation","",&[("sweep","lyricsSweep"),("word","lyricsWord"),("line","lyricsLine"),("fade","lyricsFade"),("beautiful","lyricsBeautiful")]),
    choice!(Panels,"/dashboard/performanceStyle","performanceLayout","performanceLayoutHint",&[("rings","performanceOrbit"),("tiles","performanceTiles"),("caelestia","performanceCaelestia")]),
    choice!(Panels,"/launcher/side","side","",SIDES),
    range!(Sound,"/services/audioIncrement","audioStep","",0.01,0.25,0.01,"",false,""),
    range!(Sound,"/services/brightnessIncrement","brightnessStep","",0.01,0.25,0.01,"",false,""),

];
pub fn visible(row:&Row,value:&Value)->bool { row.requires.is_empty() || value.pointer(row.requires).and_then(Value::as_bool).unwrap_or(false) }
pub fn search(raw:&str)->String {
    raw.to_lowercase().chars().map(|c|match c {'á'|'à'|'ä'|'â'=>'a','é'|'è'|'ë'|'ê'=>'e','í'|'ì'|'ï'|'î'=>'i','ó'|'ò'|'ö'|'ô'=>'o','ú'|'ù'|'ü'|'û'=>'u',_=>c}).collect()
}
pub fn matched(section:Section,query:&str,value:&Value,text:&Texts)->Vec<usize> {
    let query=search(query.trim());
    ROWS.iter().enumerate().filter(|(_,row)|visible(row,value) && if query.is_empty() {row.section==section} else {
        let synonyms=match row.path{"/appearance/mascotStartupAnimation"=>"encendido inicio arranque","/appearance/mascotExitAnimation"=>"despedida apagar cierre salida","/theme/source"=>"origen color personalizar","/bar/side"=>"posicion barra tareas dock",_=>""};
        let content=search(&format!("{} {} {} {} {}",text.get(row.section.key()),text.get(row.label),text.get(row.hint),row.path,synonyms));
        query.split_whitespace().all(|q|content.contains(q))
    }).map(|(n,_)|n).collect()
}
pub fn patch_for(path:&str,value:Value)->Value {
    path.trim_start_matches('/').rsplit('/').fold(value,|v,key| {
        let mut map=serde_json::Map::new();
        map.insert(key.to_owned(),v);
        Value::Object(map)
    })
}
pub fn range_value(kind:Kind,ratio:f64)->Option<Value> {
    let Kind::Range{min,max,step,integer,..}=kind else{return None};
    let val=(min+((max-min)*ratio.clamp(0.0,1.0)/step).round()*step).clamp(min,max);
    Some(if integer {json!(val.round() as u32)} else {json!((val*1000.0).round()/1000.0)})
}
pub fn next_value(row:&Row,current:&Value,direction:i32)->Option<Value> {
    match row.kind {
        Kind::Toggle=>Some(json!(!current.as_bool()?)),
        Kind::Choice(choices)=>{
            let index=choices.iter().position(|(key,_)|Some(*key)==current.as_str());
            let next=index.map_or(0,|i|(i as i32+direction).rem_euclid(choices.len() as i32) as usize);
            Some(json!(choices[next].0))
        }
        Kind::Range{min,max,step,..}=>range_value(row.kind,((current.as_f64()?+step*f64::from(direction))-min)/(max-min)),
    }
}
pub fn save(path:&Path,row:&Row,new:Value)->Result<Config,String>{
    norbanner_config::patch(path,patch_for(row.path,new)).map_err(|e|e.to_string())
}
pub fn current_path()->PathBuf { norbanner_config::default_path() }
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_schema_matches_the_real_config(){
        let value=serde_json::to_value(Config::default()).unwrap();
        for row in ROWS{
            let v=value.pointer(row.path).unwrap_or_else(||panic!("missing {}",row.path));
            if !row.requires.is_empty(){assert!(value.pointer(row.requires).unwrap().is_boolean());}
            let valid=next_value(row,v,1).unwrap_or_else(||panic!("bad kind {}",row.path));
            let p=patch_for(row.path,valid.clone());
            assert_eq!(p.pointer(row.path),Some(&valid));
            let mut clone=value.clone();
            *clone.pointer_mut(row.path).unwrap()=valid;
            let config:Config=serde_json::from_value(clone).unwrap();
            let saved=serde_json::to_value(config.sanitized()).unwrap();
            assert!(saved.pointer(row.path).is_some());
        }
    }
    #[test]
    fn native_config_patch_preserves_unrelated_preferences(){
        let path=std::env::temp_dir().join(format!("mewons-native-test-{}",std::process::id())).join("shell.json");
        let mut c=Config::default();
        c.bar.logo="my-custom.png".into();
        norbanner_config::save(&path,&c).unwrap();
        let row=ROWS.iter().find(|r|r.path=="/theme/liquidGlass").unwrap();
        let changed=save(&path,row,json!(true)).unwrap();
        assert!(changed.theme.liquid_glass);
        assert_eq!(changed.bar.logo,"my-custom.png");
        assert_eq!(changed.desktop,c.desktop);
        let _=std::fs::remove_dir_all(path.parent().unwrap());
    }
    #[test]
    fn native_search_and_slider(){
        let v=serde_json::to_value(Config::default()).unwrap();
        let t=Texts::new(Language::Es);
        assert!(matched(Section::General,"animacion al iniciar",&v,&t).iter().any(|&i|ROWS[i].path=="/appearance/mascotStartupAnimation"));
        assert!(matched(Section::General,"animacion encendido",&v,&t).iter().any(|&i|ROWS[i].path=="/appearance/mascotStartupAnimation"));
        let row=ROWS.iter().find(|r|r.path=="/desktop/customIconSize").unwrap();
        assert_eq!(range_value(row.kind,-1.0),Some(json!(16)));
        assert_eq!(range_value(row.kind,2.0),Some(json!(64)));
    }
}
