//! Font-independent navigation pictograms, in an 18-DIP coordinate space.
use crate::{model::Section, render::Painter};
use norbanner_core::geom::Rect;
use norbanner_theme::Color;

#[derive(Clone,Copy)]
enum Mark { Line(f32,f32,f32,f32), Frame(f32,f32,f32,f32,f32), Dot(f32,f32,f32) }
use Mark::{Line as L,Frame as F,Dot as D};

// Ordered to match model::SECTIONS. Each glyph is drawn by Direct2D, not a font.
const ICONS: [&[Mark]; 12] = [
    &[F(2.,2.5,14.,13.,2.),D(12.5,6.,1.4),L(3.5,13.,7.,9.),L(7.,9.,10.,12.),L(10.,12.,12.,10.),L(12.,10.,15.,13.)],
    &[F(2.5,2.5,13.,13.,6.5),D(6.,6.5,1.2),D(10.,5.5,1.2),D(13.,9.,1.2),D(8.,13.,1.3)],
    &[L(2.,4.,16.,4.),L(2.,9.,16.,9.),L(2.,14.,16.,14.),D(6.,4.,2.),D(12.,9.,2.),D(8.,14.,2.)],
    &[F(2.,2.5,14.,10.,1.5),L(9.,12.5,9.,15.5),L(5.5,15.5,12.5,15.5)],
    &[F(2.,2.5,14.,13.,1.8),L(2.5,11.5,15.5,11.5),D(7.,13.6,0.7),D(9.,13.6,0.7),D(11.,13.6,0.7)],
    &[F(2.,2.,14.,14.,2.),L(9.,2.,9.,16.),L(9.,9.,16.,9.)],
    &[L(2.,6.5,5.5,6.5),L(5.5,6.5,9.5,3.5),L(9.5,3.5,9.5,14.5),L(9.5,14.5,5.5,11.5),L(5.5,11.5,2.,11.5),L(2.,11.5,2.,6.5),L(12.,6.,13.5,9.),L(13.5,9.,12.,12.),L(14.5,4.5,16.5,9.),L(16.5,9.,14.5,13.5)],
    &[F(1.5,4.,15.,10.,1.7),D(4.,7.,0.7),D(7.2,7.,0.7),D(10.4,7.,0.7),D(13.6,7.,0.7),D(4.,10.,0.7),L(7.,11.,13.,11.)],
    &[F(2.,2.,14.,14.,7.),L(9.,9.,12.6,5.6),D(9.,9.,1.2),D(5.,8.,0.7),D(9.,4.5,0.7),D(13.,10.,0.7)],
    &[F(4.5,5.5,9.,7.,2.),L(6.5,3.,6.5,5.5),L(11.5,3.,11.5,5.5),L(9.,12.5,9.,16.),L(3.,5.5,15.,5.5)],
    &[F(4.,4.,10.,10.,5.),F(7.,7.,4.,4.,2.),L(9.,1.5,9.,4.),L(9.,14.,9.,16.5),L(1.5,9.,4.,9.),L(14.,9.,16.5,9.),L(3.7,3.7,5.5,5.5),L(12.5,12.5,14.3,14.3),L(3.7,14.3,5.5,12.5),L(12.5,5.5,14.3,3.7)],
    &[F(2.,2.,14.,14.,7.),D(9.,6.,1.),L(9.,8.5,9.,12.5)],
];

fn index(section:Section)->usize {
    match section {
        Section::Wallpaper=>0, Section::Style=>1, Section::Effects=>2,
        Section::Desktop=>3, Section::Bar=>4, Section::Panels=>5, Section::Sound=>6,
        Section::Shortcuts=>7, Section::Performance=>8, Section::Plugins=>9,
        Section::General=>10, Section::About=>11,
    }
}
pub fn draw(p:&mut Painter<'_>,section:Section,cx:f32,cy:f32,c:Color) {
    let glyph=ICONS[index(section)];
    let x=cx-9.;let y=cy-9.;
    for mark in glyph {
        match *mark {
            L(a,b,d,e)=>p.line((x+a,y+b),(x+d,y+e),1.4,c),
            F(a,b,w,h,r)=>p.outline(Rect::new(x+a,y+b,w,h),r,1.4,c),
            D(a,b,r)=>p.circle(x+a,y+b,r,c),
        }
    }
}

#[cfg(test)]
#[test]
fn native_nav_pictograms_cover_all_sections(){
    assert_eq!(ICONS.len(),crate::model::SECTIONS.len());
    let mut seen=[false;12];
    for section in crate::model::SECTIONS {
        let i=index(section);
        assert!(!seen[i]);seen[i]=true;
        let glyph=ICONS[i];
        assert!(!glyph.is_empty(),"section {i}");
        for mark in glyph {
            let bounds=match *mark {
                L(a,b,c,d)=>[a,b,c,d],
                F(a,b,w,h,_)=>[a,b,a+w,b+h],
                D(a,b,r)=>[a-r,b-r,a+r,b+r],
            };
            assert!(bounds.iter().all(|v|(0.0..=18.0).contains(v)));
        }
    }
}
