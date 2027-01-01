//! Drawing: one Direct3D 11 device shared by every screen. Each screen's
//! window shows a DirectComposition swap chain; a frame is the surface
//! shader (frame + drawers as one distance field) followed by Direct2D for
//! everything on it (text, icons, images).

mod blob;
mod fonts;
pub mod gel;
mod outline;
pub mod paint;

use std::cell::RefCell;

use anyhow::{Context, Result};
use norbanner_shell::icons::IconImage;
use windows::{
    Win32::{
        Foundation::{HMODULE, HWND, RECT},
        Graphics::{
            Direct2D::{
                Common::{D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_PIXEL_FORMAT},
                D2D1_BITMAP_OPTIONS_CANNOT_DRAW, D2D1_BITMAP_OPTIONS_TARGET,
                D2D1_BITMAP_PROPERTIES1, D2D1_DEBUG_LEVEL_NONE, D2D1_DEVICE_CONTEXT_OPTIONS_NONE,
                D2D1_FACTORY_OPTIONS, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1CreateFactory,
                ID2D1Bitmap1, ID2D1DeviceContext, ID2D1Factory1,
            },
            Direct3D::{D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP},
            Direct3D11::{
                D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
                D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext,
                ID3D11RenderTargetView, ID3D11ShaderResourceView, ID3D11Texture2D,
                D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_TEXTURE2D_DESC,
                D3D11_USAGE_DEFAULT,
            },
            DirectComposition::{
                DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget,
                IDCompositionVisual,
            },
            DirectWrite::{DWRITE_FACTORY_TYPE_SHARED, DWriteCreateFactory, IDWriteFactory6},
            Dxgi::{
                Common::{
                    DXGI_ALPHA_MODE_PREMULTIPLIED, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_UNKNOWN,
                    DXGI_SAMPLE_DESC,
                },
                CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, DXGI_PRESENT,
                DXGI_PRESENT_PARAMETERS, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1,
                DXGI_SWAP_CHAIN_FLAG, DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
                DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIDevice, IDXGIDevice3, IDXGIFactory2,
                IDXGISurface, IDXGISwapChain1,
            },
        },
    },
    core::Interface,
};

pub use blob::{BlobScene, Liquid, Picture};
pub use fonts::Fonts;
pub use paint::Painter;

struct StillWallpaper {
    generation: u32,
    key: u64,
    view: ID3D11ShaderResourceView,
    bitmap: Option<ID2D1Bitmap1>,
}

/// The device and everything created from it once.
pub struct Gpu {
    pub d3d: ID3D11Device,
    pub ctx: ID3D11DeviceContext,
    hardware: bool,
    dxgi_factory: IDXGIFactory2,
    pub d2d_factory: ID2D1Factory1,
    pub dc: ID2D1DeviceContext,
    pub dcomp: IDCompositionDevice,
    pub dwrite: IDWriteFactory6,
    pub fonts: Fonts,
    blob: blob::Pipeline,
    /// The liquid that drips; `None` inside: it could not be made.
    gel: std::cell::OnceCell<Option<gel::Pipeline>>,
    /// The sharp wallpaper for liquid glass, and its generation.
    wallpaper: RefCell<Option<StillWallpaper>>,
    /// What the frame being drawn goes to, for lenses among Direct2D's.
    target: RefCell<Option<(ID3D11RenderTargetView, u32, u32)>>,
}

fn create_device(driver: D3D_DRIVER_TYPE) -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    // Video support lets the graphics card decode a video wallpaper; a
    // device without it still draws everything else.
    create_device_with(
        driver,
        D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
    )
    .or_else(|_| create_device_with(driver, D3D11_CREATE_DEVICE_BGRA_SUPPORT))
}

fn create_device_with(
    driver: D3D_DRIVER_TYPE,
    flags: windows::Win32::Graphics::Direct3D11::D3D11_CREATE_DEVICE_FLAG,
) -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    let mut device = None;
    let mut context = None;
    // SAFETY: Out-pointers are valid locals.
    unsafe {
        D3D11CreateDevice(
            None,
            driver,
            HMODULE::default(),
            flags,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )?;
    }
    Ok((
        device.context("no Direct3D device")?,
        context.context("no Direct3D context")?,
    ))
}

/// Waits, up to ten seconds, for a graphics card to draw with.
pub fn wait_for_hardware() {
    for _ in 0..20 {
        if create_device(D3D_DRIVER_TYPE_HARDWARE).is_ok() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
}

impl Gpu {
    pub fn new() -> Result<Self> {
        let (d3d, ctx, hardware) = create_device(D3D_DRIVER_TYPE_HARDWARE)
            .map(|(d3d, ctx)| (d3d, ctx, true))
            .or_else(|error| {
                norbanner_shell::log::line(&format!(
                    "no graphics card to draw with ({error:#}); using the processor"
                ));
                create_device(D3D_DRIVER_TYPE_WARP).map(|(d3d, ctx)| (d3d, ctx, false))
            })
            .context("could not create a Direct3D 11 device")?;
        let dxgi: IDXGIDevice = d3d.cast()?;
        // SAFETY: Plain factory and device creation on this thread.
        unsafe {
            let dxgi_factory: IDXGIFactory2 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0))?;
            let d2d_factory: ID2D1Factory1 = D2D1CreateFactory(
                D2D1_FACTORY_TYPE_SINGLE_THREADED,
                Some(&D2D1_FACTORY_OPTIONS {
                    debugLevel: D2D1_DEBUG_LEVEL_NONE,
                }),
            )?;
            let dc = d2d_factory
                .CreateDevice(&dxgi)?
                .CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            let dcomp: IDCompositionDevice = DCompositionCreateDevice(&dxgi)?;
            let dwrite: IDWriteFactory6 = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let fonts = Fonts::load(&dwrite);
            let blob = blob::Pipeline::new(&d3d)?;
            Ok(Self {
                d3d,
                ctx,
                hardware,
                dxgi_factory,
                d2d_factory,
                dc,
                dcomp,
                dwrite,
                fonts,
                blob,
                gel: std::cell::OnceCell::new(),
                wallpaper: RefCell::new(None),
                target: RefCell::new(None),
            })
        }
    }

    /// A swap chain shown in `hwnd`, sized `width`×`height` physical pixels.
    pub fn surface(&self, hwnd: HWND, width: u32, height: u32) -> Result<Surface> {
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: width.max(1),
            Height: height.max(1),
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
            AlphaMode: DXGI_ALPHA_MODE_PREMULTIPLIED,
            ..Default::default()
        };
        // SAFETY: The device, window and descriptor are valid; the
        // composition objects are kept alive by the returned surface.
        unsafe {
            let swapchain = self
                .dxgi_factory
                .CreateSwapChainForComposition(&self.d3d, &desc, None)?;
            let target = self.dcomp.CreateTargetForHwnd(hwnd, true)?;
            let visual = self.dcomp.CreateVisual()?;
            visual.SetContent(&swapchain)?;
            target.SetRoot(&visual)?;
            self.dcomp.Commit()?;
            let mut surface = Surface {
                swapchain,
                _target: target,
                _visual: visual,
                views: None,
                widget_layer: None,
                widget_cache_retry: None,
                width: desc.Width,
                height: desc.Height,
                steady: 0,
                parts: Vec::new(),
                steady_at: std::time::Instant::now(),
            };
            surface.create_views(self)?;
            Ok(surface)
        }
    }

    /// Draws one frame: the surface shape, then `content` with Direct2D
    /// at `dpi` (so it works in logical pixels), then presents.
    pub fn frame(
        &self,
        surface: &mut Surface,
        scene: &BlobScene,
        dpi: f32,
        parts: Option<&[RECT]>,
        content: impl FnOnce(&mut Painter),
    ) -> Result<()> {
        self.frame_over(surface, Some(scene), dpi, parts, content)
    }

    /// Draws one frame of `content` alone over a transparent surface (the
    /// desktop's widgets), then presents.
    pub fn frame_clear(
        &self,
        surface: &mut Surface,
        dpi: f32,
        content: impl FnOnce(&mut Painter),
    ) -> Result<()> {
        self.frame_over(surface, None, dpi, None, content)
    }

    /// As `frame_clear`, with only `parts` changed: the rest keeps what it
    /// has, and `content` wipes and draws those (see `Surface::in_parts`).
    pub fn frame_parts(
        &self,
        surface: &mut Surface,
        dpi: f32,
        parts: &[RECT],
        content: impl FnOnce(&mut Painter),
    ) -> Result<()> {
        self.frame_over(surface, None, dpi, Some(parts), content)
    }

    fn frame_over(
        &self,
        surface: &mut Surface,
        scene: Option<&BlobScene>,
        dpi: f32,
        parts: Option<&[RECT]>,
        content: impl FnOnce(&mut Painter),
    ) -> Result<()> {
        if surface.views.is_none() {
            surface.create_views(self)?;
        }
        let Some(views) = &surface.views else {
            return Ok(());
        };
        match scene {
            Some(scene) => {
                self.blob.draw(
                    &self.ctx,
                    &views.rtv,
                    surface.width,
                    surface.height,
                    scene,
                    parts,
                )?;
            }
            // SAFETY: Clears our own render target to transparent.
            None if parts.is_none() => unsafe {
                self.ctx.ClearRenderTargetView(&views.rtv, &[0.0; 4])
            },
            None => {}
        }
        // SAFETY: The target bitmap belongs to this device; it is unset
        // before the swap chain can be resized.
        unsafe {
            self.dc.SetTarget(&views.target);
            self.dc.SetDpi(dpi, dpi);
            self.dc.BeginDraw();
        }
        *self.target.borrow_mut() = Some((views.rtv.clone(), surface.width, surface.height));
        {
            let mut painter = Painter::new(self, dpi);
            content(&mut painter);
        }
        *self.target.borrow_mut() = None;
        // SAFETY: Ends the draw begun above.
        let drawn = unsafe { self.dc.EndDraw(None, None) };
        // SAFETY: Releases the target so ResizeBuffers can succeed.
        unsafe { self.dc.SetTarget(None) };
        drawn.context("Direct2D could not draw")?;
        let sync = u32::from(!cfg!(test));
        let shown = match parts {
            Some(parts) => {
                let mut rects = parts.to_vec();
                let changed = DXGI_PRESENT_PARAMETERS {
                    DirtyRectsCount: rects.len() as u32,
                    pDirtyRects: rects.as_mut_ptr(),
                    ..Default::default()
                };
                // SAFETY: The rectangles outlive the call.
                unsafe { surface.swapchain.Present1(sync, DXGI_PRESENT(0), &changed) }
            }
            // SAFETY: Presents the frame just drawn.
            None => unsafe { surface.swapchain.Present(sync, DXGI_PRESENT(0)) },
        };
        shown.ok().context("could not present")?;
        Ok(())
    }

    /// No full-screen overlay bitmap in software mode; that would use RAM
    /// and make the CPU render both layers. Never downscale the cached UI.
    pub fn hardware_widget_cache(&self) -> bool {
        self.hardware
    }

    /// One GPU-native premultiplied target for an idle desktop's widgets.
    /// It has no staging texture, no CPU pixels, and no second swap chain.
    fn create_widget_layer(&self, width: u32, height: u32) -> Result<WidgetLayer> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        // SAFETY: All resources belong to our rendering device, on its UI thread.
        unsafe {
            let mut texture = None;
            self.d3d.CreateTexture2D(&desc, None, Some(&mut texture))?;
            let texture = texture.context("no widget target texture")?;
            let mut rtv = None;
            self.d3d.CreateRenderTargetView(&texture, None, Some(&mut rtv))?;
            let dxgi: IDXGISurface = texture.cast()?;
            let bitmap = self.dc.CreateBitmapFromDxgiSurface(&dxgi, Some(&D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET,
                ..Default::default()
            }))?;
            Ok(WidgetLayer {
                rtv: rtv.context("no widget render target view")?,
                bitmap,
                valid: false,
                used: std::time::Instant::now(),
            })
        }
    }

    /// Rebuild the transparent widgets only when their own state changed.
    /// Custom glass shaders use the same target and the original pixel size.
    /// The layer is drawn onto, never sampled while bound as the target.
    pub fn draw_widget_layer(
        &self, surface: &mut Surface, dpi: f32, now: std::time::Instant,
        content: impl FnOnce(&mut Painter),
    ) -> Result<ID2D1Bitmap1> {
        if surface.widget_layer.is_none() {
            surface.widget_layer = Some(self.create_widget_layer(surface.width, surface.height)?);
        }
        let layer = surface.widget_layer.as_mut().context("no widget layer")?;
        self.render_widget_layer(layer, surface.width, surface.height, dpi, now, content)
    }

    fn render_widget_layer(
        &self, layer: &mut WidgetLayer, width: u32, height: u32, dpi: f32,
        now: std::time::Instant, content: impl FnOnce(&mut Painter),
    ) -> Result<ID2D1Bitmap1> {
        layer.valid = false;
        unsafe {
            self.ctx.ClearRenderTargetView(&layer.rtv, &[0.0; 4]);
            self.dc.SetTarget(&layer.bitmap);
            self.dc.SetDpi(dpi, dpi);
            self.dc.BeginDraw();
        }
        *self.target.borrow_mut() = Some((layer.rtv.clone(), width, height));
        {
            let mut painter = Painter::new(self, dpi);
            content(&mut painter);
        }
        *self.target.borrow_mut() = None;
        let result = unsafe { self.dc.EndDraw(None, None) };
        unsafe { self.dc.SetTarget(None); }
        result.context("could not render widget layer")?;
        layer.valid = true;
        layer.used = now;
        Ok(layer.bitmap.clone())
    }

    /// Drop the sharp *still* wallpaper lens as soon as a moving wallpaper
    /// has a real frame. The CPU poster still exists for seamless handover.
    /// Do not flush the shared D3D device or touch the decoder.
    pub fn release_still_lens(&self) {
        drop(self.wallpaper.borrow_mut().take());
    }

    pub fn reclaim_cold_ui_images(&self) {
        // Release drawing scratch resources between frames without resetting
        // the immediate D3D context that the decoder is currently using.
        paint::with_cache(paint::Cache::rest);
        unsafe {
            if let Ok(device) = self.dc.GetDevice() {
                device.ClearResources(0);
            }
        }
    }

    /// Direct2D can sample the top mip of the existing sharp glass texture.
    /// On an adapter without subresource surfaces the regular bitmap path
    /// remains available, with exactly the same pixel format and DPI.
    fn wallpaper_bitmap(&self, view: &ID3D11ShaderResourceView) -> Option<ID2D1Bitmap1> {
        use windows::Win32::Graphics::Dxgi::IDXGIResource1;
        // SAFETY: this view and the D2D context belong to the same D3D device.
        unsafe {
            let resource: IDXGIResource1 = view.GetResource().ok()?.cast().ok()?;
            let surface: IDXGISurface = resource.CreateSubresourceSurface(0).ok()?.cast().ok()?;
            self.dc.CreateBitmapFromDxgiSurface(&surface, Some(&D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                ..Default::default()
            })).ok()
        }
    }

    fn shared_wallpaper(&self, key: u64) -> Option<ID2D1Bitmap1> {
        self.wallpaper.try_borrow().ok()?.as_ref()
            .filter(|entry| entry.key == key)?.bitmap.clone()
    }

    /// The sharp wallpaper over a `w`×`h` target, for liquid glass.
    pub fn wallpaper_picture(
        &self,
        wallpaper: &Option<(u32, std::sync::Arc<IconImage>)>,
        w: u32,
        h: u32,
    ) -> Option<Picture> {
        let (generation, image) = wallpaper.as_ref()?;
        let mut cached = self.wallpaper.borrow_mut();
        if cached.as_ref().is_none_or(|made| made.generation != *generation) {
            let view = blob::mipped(&self.d3d, &self.ctx, image).ok()?;
            let key = crate::state::image_key(&format!("desk-wallpaper:{generation}"));
            let bitmap = self.wallpaper_bitmap(&view);
            if bitmap.is_some() { paint::forget_image(key); }
            *cached = Some(StillWallpaper { generation: *generation, key, view, bitmap });
        }
        let view = cached.as_ref()?.view.clone();
        Some(Picture {
            view,
            cover: blob::cover(image.width, image.height, w, h),
        })
    }

    /// `image` as a picture covering a `w`×`h` target.
    pub fn picture(&self, image: &IconImage, w: u32, h: u32) -> Option<Picture> {
        Some(Picture {
            view: blob::mipped(&self.d3d, &self.ctx, image).ok()?,
            cover: blob::cover(image.width, image.height, w, h),
        })
    }

    /// Retire an obsolete cover from both drawing pipelines, even when the
    /// music widgets are hidden and won't draw another frame yet.
    pub fn forget_media_cover(&self, key: u64) {
        paint::forget_image(key);
        if let Some(Some(gel)) = self.gel.get() {
            gel.forget_cover(key);
        }
    }

    /// Once a live wallpaper is gone, its sharp texture and formerly uploaded
    /// pictures are disposable. The renderer recreates just what is visible.
    pub fn retire_wallpaper_resources(&self) {
        drop(self.wallpaper.borrow_mut().take());
        paint::with_cache(paint::Cache::release_images);
        self.rest();
    }

    /// Gives back what Direct2D and the driver keep only to be quicker next
    /// time. The next frame makes again the little it needs.
    pub fn rest(&self) {
        paint::with_cache(paint::Cache::rest);
        // SAFETY: Between frames, on the thread that draws; nothing is bound
        // after `ClearState`, and every frame binds what it uses.
        unsafe {
            if let Ok(device) = self.dc.GetDevice() {
                device.ClearResources(0);
            }
            self.ctx.ClearState();
            self.ctx.Flush();
            if let Ok(device) = self.d3d.cast::<IDXGIDevice3>() {
                device.Trim();
            }
        }
    }

    /// Width and height `text` takes in `style`, in logical pixels, outside
    /// any frame (to size a window before drawing it).
    pub fn measure(&self, text: &str, style: paint::TextStyle) -> (f32, f32) {
        Painter::new(self, 96.0).measure(text, style)
    }

    /// Runs `work` and returns the milliseconds the graphics card took.
    #[cfg(test)]
    pub fn timed(&self, work: impl FnOnce()) -> f64 {
        use windows::Win32::Graphics::Direct3D11::{
            D3D11_QUERY_DATA_TIMESTAMP_DISJOINT, D3D11_QUERY_DESC, D3D11_QUERY_TIMESTAMP,
            D3D11_QUERY_TIMESTAMP_DISJOINT,
        };
        let query = |kind| {
            let mut query = None;
            // SAFETY: Plain device call with a valid out-pointer.
            let _ = unsafe {
                self.d3d.CreateQuery(
                    &D3D11_QUERY_DESC {
                        Query: kind,
                        MiscFlags: 0,
                    },
                    Some(&mut query),
                )
            };
            query
        };
        let (Some(span), Some(from), Some(to)) = (
            query(D3D11_QUERY_TIMESTAMP_DISJOINT),
            query(D3D11_QUERY_TIMESTAMP),
            query(D3D11_QUERY_TIMESTAMP),
        ) else {
            return 0.0;
        };
        let (mut a, mut b) = (0_u64, 0_u64);
        let mut rate = D3D11_QUERY_DATA_TIMESTAMP_DISJOINT::default();
        // SAFETY: The queries are this device's; each result has its
        // query's size.
        unsafe {
            self.ctx.Begin(&span);
            self.ctx.End(&from);
            work();
            self.ctx.End(&to);
            self.ctx.End(&span);
            let wait = |query: &_, data: *mut core::ffi::c_void, size: usize| {
                for _ in 0..2000 {
                    let _ = self.ctx.GetData(query, Some(data), size as u32, 0);
                    if std::slice::from_raw_parts(data.cast::<u8>(), 8) != [0; 8] {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_micros(200));
                }
            };
            wait(&span, (&raw mut rate).cast(), size_of_val(&rate));
            wait(&from, (&raw mut a).cast(), 8);
            wait(&to, (&raw mut b).cast(), 8);
        }
        if rate.Frequency == 0 {
            return 0.0;
        }
        b.saturating_sub(a) as f64 * 1000.0 / rate.Frequency as f64
    }

    /// Whether the device still works (it is lost when the driver resets).
    pub fn is_lost(&self) -> bool {
        // SAFETY: Read-only status query.
        unsafe { self.d3d.GetDeviceRemovedReason() }.is_err()
    }
}

struct Views {
    rtv: ID3D11RenderTargetView,
    target: ID2D1Bitmap1,
}

/// No CPU pixel copy or additional composition window.
struct WidgetLayer {
    rtv: ID3D11RenderTargetView,
    bitmap: ID2D1Bitmap1,
    valid: bool,
    used: std::time::Instant,
}

/// One screen's swap chain.
pub struct Surface {
    swapchain: IDXGISwapChain1,
    _target: IDCompositionTarget,
    _visual: IDCompositionVisual,
    views: Option<Views>,
    widget_layer: Option<WidgetLayer>,
    widget_cache_retry: Option<std::time::Instant>,
    pub width: u32,
    pub height: u32,
    /// How many whole frames in a row hold the same still content, the
    /// parts that move over it, and when the last one was drawn.
    steady: u32,
    parts: Vec<RECT>,
    steady_at: std::time::Instant,
}

impl Surface {
    pub fn widget_cache_available(&self, now: std::time::Instant) -> bool {
        self.widget_cache_retry.is_none_or(|at| now >= at)
    }

    pub fn widget_cache_failed(&mut self, now: std::time::Instant) {
        self.discard_widget_layer();
        // An unsupported device or allocation pressure must not cause
        // repeated allocation attempts on every video frame.
        self.widget_cache_retry = Some(now + std::time::Duration::from_secs(30));
    }

    pub fn cached_widget_layer(&mut self, now: std::time::Instant) -> Option<ID2D1Bitmap1> {
        let layer = self.widget_layer.as_mut().filter(|layer| layer.valid)?;
        layer.used = now;
        Some(layer.bitmap.clone())
    }

    /// Short animations can reuse the allocation after they end, but no
    /// stale pixels may be presented. Drop it if the desktop stays dynamic.
    pub fn invalidate_widget_layer(&mut self, now: std::time::Instant) {
        if let Some(layer) = &mut self.widget_layer {
            layer.valid = false;
            if now.saturating_duration_since(layer.used) >= std::time::Duration::from_secs(5) {
                self.widget_layer = None;
            }
        }
    }

    pub fn discard_widget_layer(&mut self) {
        self.widget_layer = None;
    }

    /// Whether the next frame can draw only `parts`, the rest being what
    /// it was. `fresh`: something else changed too. There are two buffers,
    /// used in turns: both must hold the still content first, drawn at
    /// nearly the same moment.
    pub fn in_parts(&mut self, fresh: bool, parts: &[RECT]) -> bool {
        let now = std::time::Instant::now();
        if fresh || parts.is_empty() || self.parts != parts {
            self.steady = 0;
            self.parts = parts.to_vec();
        }
        if self.steady >= 2 {
            return true;
        }
        if now.duration_since(self.steady_at).as_millis() > 100 {
            self.steady = 0;
        }
        self.steady += 1;
        self.steady_at = now;
        false
    }

    fn create_views(&mut self, gpu: &Gpu) -> Result<()> {
        // SAFETY: Buffer 0 of a flip-model swap chain is always the current
        // back buffer in Direct3D 11; the views keep it alive.
        unsafe {
            let texture: ID3D11Texture2D = self.swapchain.GetBuffer(0)?;
            let mut rtv = None;
            gpu.d3d
                .CreateRenderTargetView(&texture, None, Some(&mut rtv))?;
            let dxgi: IDXGISurface = texture.cast()?;
            let target = gpu.dc.CreateBitmapFromDxgiSurface(
                &dxgi,
                Some(&D2D1_BITMAP_PROPERTIES1 {
                    pixelFormat: D2D1_PIXEL_FORMAT {
                        format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                    },
                    dpiX: 96.0,
                    dpiY: 96.0,
                    bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
                    ..Default::default()
                }),
            )?;
            self.views = Some(Views {
                rtv: rtv.context("no render target view")?,
                target,
            });
        }
        Ok(())
    }

    /// The last frame's pixels (premultiplied), for pictures of the shell.
    #[cfg(test)]
    pub fn pixels(&self, gpu: &Gpu) -> Result<IconImage> {
        use windows::Win32::Graphics::Direct3D11::{
            D3D11_CPU_ACCESS_READ, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_TEXTURE2D_DESC,
            D3D11_USAGE_STAGING,
        };
        // SAFETY: Copies our own back buffer to a texture the processor can
        // read, and reads each row within its pitch.
        unsafe {
            let buffer: ID3D11Texture2D = self.swapchain.GetBuffer(0)?;
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            buffer.GetDesc(&mut desc);
            desc.Usage = D3D11_USAGE_STAGING;
            desc.BindFlags = 0;
            desc.MiscFlags = 0;
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            let mut staging = None;
            gpu.d3d.CreateTexture2D(&desc, None, Some(&mut staging))?;
            let staging = staging.context("no staging texture")?;
            gpu.ctx.CopyResource(&staging, &buffer);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            gpu.ctx
                .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            let mut bgra = Vec::with_capacity((desc.Width * desc.Height * 4) as usize);
            for y in 0..desc.Height {
                let row = mapped
                    .pData
                    .cast::<u8>()
                    .add((y * mapped.RowPitch) as usize);
                bgra.extend_from_slice(std::slice::from_raw_parts(row, (desc.Width * 4) as usize));
            }
            gpu.ctx.Unmap(&staging, 0);
            Ok(IconImage {
                width: desc.Width,
                height: desc.Height,
                bgra,
            })
        }
    }

    pub fn resize(&mut self, gpu: &Gpu, width: u32, height: u32) -> Result<()> {
        let (width, height) = (width.max(1), height.max(1));
        if (width, height) == (self.width, self.height) {
            return Ok(());
        }
        self.views = None;
        self.discard_widget_layer();
        self.widget_cache_retry = None;
        self.steady = 0;
        // SAFETY: Every view of the old buffers was just released.
        unsafe {
            gpu.ctx.ClearState();
            self.swapchain.ResizeBuffers(
                0,
                width,
                height,
                DXGI_FORMAT_UNKNOWN,
                DXGI_SWAP_CHAIN_FLAG(0),
            )?;
        }
        self.width = width;
        self.height = height;
        self.create_views(gpu)
    }
}

#[cfg(test)]
#[test]
fn live_widget_cache_composite_matches_combined_rendering() -> Result<()> {
    use norbanner_config::SystemMaterial;
    use norbanner_core::geom::Rect;
    use norbanner_theme::Color;
    use windows::Win32::{
        Graphics::Direct3D11::{
            D3D11_CPU_ACCESS_READ, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE,
            D3D11_USAGE_STAGING,
        },
        System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx},
    };

    // This is an offscreen test; it never attaches to or replaces Explorer.
    let _ = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    let gpu = Gpu::new()?;
    let (w, h) = (96, 64);
    let now = std::time::Instant::now();
    let mut layer = gpu.create_widget_layer(w, h)?;
    let mut combined = gpu.create_widget_layer(w, h)?;
    let mut separated = gpu.create_widget_layer(w, h)?;
    let bounds = Rect::new(0.0, 0.0, w as f32, h as f32);
    let background = |p: &mut Painter| {
        p.rect(bounds, 0.0, Color::rgba(0.3, 0.6, 0.8, 1.0));
        p.rect(Rect::new(0.0, 0.0, 48.0, 64.0), 0.0, Color::rgba(0.7, 0.15, 0.5, 1.0));
    };
    let widgets = |p: &mut Painter| {
        p.glass = crate::ui::material_glass(
            SystemMaterial::Liquid, 0.75, Color::rgba(0.08, 0.08, 0.1, 1.0),
        );
        assert!(p.lens(Rect::new(12.0, 8.0, 72.0, 46.0), 8.0));
        p.rect(Rect::new(25.0, 23.0, 36.0, 10.0), 3.0, Color::rgba(0.9, 0.8, 0.9, 0.85));
    };
    gpu.render_widget_layer(&mut combined, w, h, 96.0, now, |p| {
        background(p);
        widgets(p);
    })?;
    let overlay = gpu.render_widget_layer(&mut layer, w, h, 96.0, now, widgets)?;
    gpu.render_widget_layer(&mut separated, w, h, 96.0, now, |p| {
        background(p);
        p.bitmap_cover(&overlay, bounds);
    })?;

    let read = |layer: &WidgetLayer| -> Result<Vec<u8>> {
        // Staging readback is only used in this test, never at runtime.
        unsafe {
            let texture: ID3D11Texture2D = layer.rtv.GetResource()?.cast()?;
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            texture.GetDesc(&mut desc);
            desc.Usage = D3D11_USAGE_STAGING;
            desc.BindFlags = 0;
            desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            desc.MiscFlags = 0;
            let mut staging = None;
            gpu.d3d.CreateTexture2D(&desc, None, Some(&mut staging))?;
            let staging = staging.context("no test readback texture")?;
            gpu.ctx.CopyResource(&staging, &texture);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            gpu.ctx.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
            let mut pixels = Vec::with_capacity((w * h * 4) as usize);
            for y in 0..h {
                let row = mapped.pData.cast::<u8>().add((y * mapped.RowPitch) as usize);
                pixels.extend_from_slice(std::slice::from_raw_parts(row, (w * 4) as usize));
            }
            gpu.ctx.Unmap(&staging, 0);
            Ok(pixels)
        }
    };
    let reference = read(&combined)?;
    let actual = read(&separated)?;
    assert!(reference.chunks_exact(4).all(|pixel| pixel[3] == 255));
    let max_difference = reference.iter().zip(&actual)
        .map(|(a, b)| a.abs_diff(*b)).max().unwrap_or(0);
    // Premultiplied 8-bit layers can differ by a few rounding units.
    assert!(max_difference <= 3, "pixel difference: {max_difference}");

    // Compare the original D2D upload and the lens-backed texture at 1:1.
    let still = std::sync::Arc::new(IconImage { width: w, height: h, bgra: reference });
    let key = crate::state::image_key("desk-wallpaper:123");
    let paint_still = |p: &mut Painter| p.image(key, &still, bounds, 0.0);
    gpu.render_widget_layer(&mut combined, w, h, 96.0, now, paint_still)?;
    let expected = read(&combined)?;
    let _picture = gpu.wallpaper_picture(&Some((123, still.clone())), w, h).context("missing lens")?;
    println!("Shared wallpaper texture available: {}", gpu.shared_wallpaper(key).is_some());
    gpu.render_widget_layer(&mut separated, w, h, 96.0, now, paint_still)?;
    assert!(read(&separated)? == expected, "wallpaper pixels changed");
    gpu.release_still_lens();
    assert!(gpu.shared_wallpaper(key).is_none());
    paint::forget_image(key);
    Ok(())
}
