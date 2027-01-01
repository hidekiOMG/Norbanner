//! A video-only path for ordinary SDR hardware-decoded wallpapers.
//! The worker owns its COM apartment, source reader and samples. Only D3D11
//! textures cross threads. The UI consumes ready samples without blocking.
//! Never request RGB output / software video processing from the reader.
use std::{
    collections::VecDeque, mem::ManuallyDrop, path::Path, sync::{Arc, atomic::{AtomicBool, Ordering}, mpsc},
    thread, time::{Duration, Instant},
};
use anyhow::{Context, Result, anyhow, bail, ensure};
use windows::{
    Win32::{
        Foundation::RECT,
        Graphics::{
            Direct3D11::*,
            Dxgi::Common::*,
        },
        Media::MediaFoundation::*,
        System::{
            Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize, StructuredStorage::{
                PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0,
            }},
            Variant::VT_I8,
        },
    },
    core::{GUID, HSTRING, Interface},
};
use super::{Gpu, MediaFoundation};

// Decoder surfaces, not allocated CPU frames. Demand always comes from
// presentation. Hidden desktops have no way to keep the worker running.
const AHEAD: usize = 2;
const HNS: i64 = 10_000_000;
const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;

#[derive(Clone, Copy, Debug, PartialEq)]
struct Format {
    w: u32,
    h: u32,
    rate: (u32, u32),
    color: DXGI_COLOR_SPACE_TYPE,
}

fn unpack(n: u64) -> (u32, u32) { ((n >> 32) as u32, n as u32) }

fn sdr_space(matrix: u32, range: u32, h: u32) -> Result<DXGI_COLOR_SPACE_TYPE> {
    let hd = match matrix {
        0 => h >= 720,
        1 => true,  // BT.709
        2 => false, // BT.601
        _ => bail!("unsupported video matrix"),
    };
    Ok(match (hd, range) {
        (true, 1) => DXGI_COLOR_SPACE_YCBCR_FULL_G22_LEFT_P709,
        (false, 1) => DXGI_COLOR_SPACE_YCBCR_FULL_G22_LEFT_P601,
        (true, 0 | 2) => DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709,
        (false, 0 | 2) => DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P601,
        _ => bail!("unsupported video range"),
    })
}

impl Format {
    fn from_types(native: &IMFMediaType, decoded: &IMFMediaType) -> Result<Self> {
        // SAFETY: Both types belong to this thread; blobs are length checked.
        unsafe {
            ensure!(decoded.GetGUID(&MF_MT_SUBTYPE)? == MFVideoFormat_NV12, "not NV12");
            let (w, h) = unpack(native.GetUINT64(&MF_MT_FRAME_SIZE)?);
            ensure!((2..=8192).contains(&w) && (2..=8192).contains(&h), "invalid dimensions");
            let rate = unpack(native.GetUINT64(&MF_MT_FRAME_RATE).unwrap_or((30u64 << 32) | 1));
            ensure!(rate.1 > 0 && rate.0 > 0 && rate.0 <= rate.1.saturating_mul(240), "invalid rate");
            for mt in [native, decoded] {
                let attr = |key: &GUID| mt.GetUINT32(key).unwrap_or(0);
                ensure!(attr(&MF_MT_VIDEO_ROTATION) == 0 && attr(&MF_MT_PAN_SCAN_ENABLED) == 0, "rotated or pan-scan");
                ensure!(matches!(attr(&MF_MT_INTERLACE_MODE), 0 | 2 | 7), "non-progressive video");
                ensure!(!matches!(attr(&MF_MT_TRANSFER_FUNCTION), 15 | 16) &&
                    attr(&MF_MT_VIDEO_PRIMARIES) != 9, "HDR / BT.2020 requires media engine");
                if let Ok(par) = mt.GetUINT64(&MF_MT_PIXEL_ASPECT_RATIO) {
                    let (horizontal, vertical) = unpack(par);
                    ensure!(horizontal == vertical, "non-square pixels");
                }
                for key in [MF_MT_GEOMETRIC_APERTURE, MF_MT_MINIMUM_DISPLAY_APERTURE] {
                    if let Ok(length) = mt.GetBlobSize(&key) {
                        let mut bytes = [0u8; size_of::<MFVideoArea>()];
                        ensure!(length as usize == bytes.len(), "unknown aperture");
                        mt.GetBlob(&key, &mut bytes, None)?;
                        let area = std::ptr::read_unaligned(bytes.as_ptr().cast::<MFVideoArea>());
                        ensure!(area.OffsetX.value == 0 && area.OffsetX.fract == 0 &&
                            area.OffsetY.value == 0 && area.OffsetY.fract == 0 &&
                            area.Area.cx == w as i32 && area.Area.cy == h as i32, "cropped video");
                    }
                }
            }
            let attr = |key: &GUID| decoded.GetUINT32(key).ok().filter(|n| *n != 0)
                .or_else(|| native.GetUINT32(key).ok()).unwrap_or(0);
            let color = sdr_space(attr(&MF_MT_YUV_MATRIX), attr(&MF_MT_VIDEO_NOMINAL_RANGE), h)?;
            Ok(Self { w, h, rate, color })
        }
    }

    fn duration(self) -> i64 {
        (HNS * i64::from(self.rate.1) / i64::from(self.rate.0)).max(1)
    }
}

fn seek(reader: &IMFSourceReader, at: i64) -> Result<()> {
    let position = PROPVARIANT {
        Anonymous: PROPVARIANT_0 {
            Anonymous: ManuallyDrop::new(PROPVARIANT_0_0 {
                vt: VT_I8,
                Anonymous: PROPVARIANT_0_0_0 { hVal: at },
                ..Default::default()
            }),
        },
    };
    // SAFETY: An inline signed 64-bit presentation time in 100 ns units.
    unsafe { reader.SetCurrentPosition(&GUID::zeroed(), &position)?; }
    Ok(())
}

fn configure(path: &Path, attrs: &IMFAttributes, device: Option<&ID3D11VideoDevice>)
    -> Result<(IMFSourceReader, Format)>
{
    // SAFETY: All reader calls and media type queries stay on the COM worker.
    unsafe {
        let reader = MFCreateSourceReaderFromURL(&HSTRING::from(path.as_os_str()), attrs)?;
        reader.SetStreamSelection(MF_SOURCE_READER_ALL_STREAMS.0 as u32, false)?;
        reader.SetStreamSelection(VIDEO, true)?;
        let native = reader.GetNativeMediaType(VIDEO, 0)?;
        let subtype = native.GetGUID(&MF_MT_SUBTYPE)?;
        let profile = if subtype == MFVideoFormat_H264 {
            ensure!(native.GetUINT32(&MF_MT_MPEG2_PROFILE).unwrap_or(0) <= 100, "high bit depth");
            D3D11_DECODER_PROFILE_H264_VLD_NOFGT
        } else if subtype == MFVideoFormat_HEVC {
            ensure!(native.GetUINT32(&MF_MT_MPEG2_PROFILE).unwrap_or(0) <= 1, "HEVC Main10");
            D3D11_DECODER_PROFILE_HEVC_VLD_MAIN
        } else { bail!("codec needs media engine") };
        if let Some(device) = device {
            ensure!(device.CheckVideoDecoderFormat(&profile, DXGI_FORMAT_NV12)?.as_bool(), "decoder unavailable");
        }
        let request = MFCreateMediaType()?;
        request.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        request.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
        reader.SetCurrentMediaType(VIDEO, None, &request)?;
        let format = Format::from_types(&native, &reader.GetCurrentMediaType(VIDEO)?)?;
        Ok((reader, format))
    }
}

struct Frame {
    texture: ID3D11Texture2D,
    slice: u32,
    format: Format,
    at: i64,
    position: i64,
}

impl Frame {
    fn from_sample(sample: &IMFSample, format: Format, at: i64, position: i64) -> Result<Self> {
        // SAFETY: GetResource returns an AddRef'd D3D texture. The worker
        // additionally holds the IMFSample until the last GPU command using
        // this array slice is submitted, to prevent decoder pool recycling.
        unsafe {
            ensure!(sample.GetUINT32(&MFSampleExtension_Interlaced).unwrap_or(0) == 0, "interlaced sample");
            let buffer: IMFDXGIBuffer = sample.GetBufferByIndex(0)?.cast()?;
            let slice = buffer.GetSubresourceIndex()?;
            let mut ptr = std::ptr::null_mut();
            buffer.GetResource(&ID3D11Texture2D::IID, &mut ptr)?;
            ensure!(!ptr.is_null(), "no GPU texture");
            let texture = ID3D11Texture2D::from_raw(ptr);
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            texture.GetDesc(&mut desc);
            ensure!(desc.Format == DXGI_FORMAT_NV12 && desc.MipLevels == 1 &&
                slice < desc.ArraySize && desc.Width >= format.w && desc.Height >= format.h &&
                desc.BindFlags & D3D11_BIND_DECODER.0 as u32 != 0, "not a native decoder surface");
            Ok(Self { texture, slice, format, at, position })
        }
    }
}

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: Created only for a successful initialization on this thread.
        unsafe { CoUninitialize(); }
    }
}

fn read_one(reader: &IMFSourceReader) -> Result<(u32, i64, Option<IMFSample>)> {
    let mut flags = 0u32;
    let mut pts = 0i64;
    let mut sample = None;
    // SAFETY: All outputs are live locals and the reader is synchronous.
    unsafe { reader.ReadSample(VIDEO, 0, None, Some(&mut flags), Some(&mut pts), Some(&mut sample))?; }
    ensure!(flags & MF_SOURCE_READERF_ERROR.0 as u32 == 0, "reader failed");
    Ok((flags, pts, sample))
}

fn produce(
    path: &Path, gpu: ID3D11Device, resume: i64,
    frames: &mpsc::SyncSender<Frame>, consumed: mpsc::Receiver<i64>, cancel: &AtomicBool,
) -> Result<()> {
    // SAFETY: A private MTA worker owns all Media Foundation interfaces.
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()?; }
    let _apartment = Apartment;
    let _foundation = MediaFoundation::start()?;
    let video: ID3D11VideoDevice = gpu.cast()?;
    let (reader, format, _manager) = unsafe {
        let mut token = 0;
        let mut manager = None;
        MFCreateDXGIDeviceManager(&mut token, &mut manager)?;
        let manager = manager.context("no DXGI manager")?;
        manager.ResetDevice(&gpu, token)?;
        let mut attrs = None;
        MFCreateAttributes(&mut attrs, 3)?;
        let attrs = attrs.context("no source reader attributes")?;
        attrs.SetUnknown(&MF_SOURCE_READER_D3D_MANAGER, &manager)?;
        attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
        attrs.SetUINT32(&MF_SOURCE_READER_DISABLE_DXVA, 0)?;
        let (reader, format) = configure(path, &attrs, Some(&video))?;
        (reader, format, manager)
    };
    if resume > 0 { seek(&reader, resume)?; }
    let mut held = VecDeque::with_capacity(AHEAD);
    let mut offset = 0i64;
    let mut origin = None;
    let mut previous = None;
    let mut next_loop = 0i64;
    let mut floor = 0i64;
    let mut discard_before = resume;
    let mut empty = 0u32;
    let mut at_end = false;
    let mut sent = false;
    // Read only on demand. The UI never waits for I/O, decoding or a seek.
    while !cancel.load(Ordering::Acquire) {
        if held.len() == AHEAD {
            let Ok(time) = consumed.recv() else { break };
            floor = time;
            held.pop_front();
        }
        if cancel.load(Ordering::Acquire) { break; }
        if at_end {
            ensure!(sent && next_loop > offset, "empty or invalid loop");
            seek(&reader, 0)?;
            offset = next_loop;
            origin = None;
            previous = None;
            discard_before = 0;
            at_end = false;
            sent = false;
        }
        let (flags, position, sample) = read_one(&reader)?;
        at_end = flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0;
        if flags & (MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 | MF_SOURCE_READERF_NATIVEMEDIATYPECHANGED.0) as u32 != 0 {
            let current = unsafe { Format::from_types(&reader.GetNativeMediaType(VIDEO, 0)?,
                &reader.GetCurrentMediaType(VIDEO)?)? };
            ensure!(current == format, "mid-stream format change");
        }
        let Some(sample) = sample else {
            empty += 1;
            ensure!(empty <= 64, "no samples");
            continue;
        };
        empty = 0;
        let duration = unsafe { sample.GetSampleDuration() }.ok().filter(|d| *d > 0)
            .unwrap_or_else(|| format.duration());
        // A seek may land on the preceding key frame.
        if position.saturating_add(duration) <= discard_before { continue; }
        let start = *origin.get_or_insert(position);
        let at = offset.saturating_add(position.saturating_sub(start));
        ensure!(previous.is_none_or(|t| at > t), "non-monotonic timestamp");
        previous = Some(at);
        next_loop = at.saturating_add(duration);
        // Catch up with the existing presentation timer, without blitting expired frames.
        if next_loop <= floor && sent && !at_end { continue; }
        let frame = Frame::from_sample(&sample, format, at, position)?;
        held.push_back(sample);
        if frames.send(frame).is_err() { break; }
        sent = true;
    }
    Ok(())
}

/// All video processor calls run on the same UI thread as Direct2D.
/// One reusable output texture also supplies the last frame on suspend.
struct Processor {
    device: ID3D11VideoDevice,
    context: ID3D11VideoContext1,
    enumerator: ID3D11VideoProcessorEnumerator,
    pipeline: ID3D11VideoProcessor,
    output: ID3D11VideoProcessorOutputView,
    index: u32,
}

impl Processor {
    fn new(gpu: &Gpu, format: Format, target: &ID3D11Texture2D, w: u32, h: u32) -> Result<Self> {
        let device: ID3D11VideoDevice = gpu.d3d.cast()?;
        let context: ID3D11VideoContext1 = gpu.ctx.cast()?;
        let rate = DXGI_RATIONAL { Numerator: format.rate.0, Denominator: format.rate.1 };
        let desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
            InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
            InputFrameRate: rate,
            InputWidth: format.w,
            InputHeight: format.h,
            OutputFrameRate: rate,
            OutputWidth: w,
            OutputHeight: h,
            Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
        };
        // SAFETY: Views and processors share the rendering device. Rectangles
        // use visible video dimensions, excluding decoder alignment padding.
        unsafe {
            let enumerator = device.CreateVideoProcessorEnumerator(&desc)?;
            let pipeline = device.CreateVideoProcessor(&enumerator, 0)?;
            let mut output = None;
            device.CreateVideoProcessorOutputView(target, &enumerator, &D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                    Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
                },
            }, Some(&mut output))?;
            let output = output.context("no output view")?;
            let src = RECT { left: 0, top: 0, right: format.w as i32, bottom: format.h as i32 };
            let dst = RECT { left: 0, top: 0, right: w as i32, bottom: h as i32 };
            context.VideoProcessorSetStreamFrameFormat(&pipeline, 0, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE);
            context.VideoProcessorSetStreamSourceRect(&pipeline, 0, true, Some(&src));
            context.VideoProcessorSetStreamDestRect(&pipeline, 0, true, Some(&dst));
            context.VideoProcessorSetOutputTargetRect(&pipeline, true, Some(&dst));
            context.VideoProcessorSetStreamAutoProcessingMode(&pipeline, 0, false);
            context.VideoProcessorSetStreamColorSpace1(&pipeline, 0, format.color);
            context.VideoProcessorSetOutputColorSpace1(&pipeline, DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709);
            context.VideoProcessorSetOutputAlphaFillMode(&pipeline, D3D11_VIDEO_PROCESSOR_ALPHA_FILL_MODE_OPAQUE, 0);
            Ok(Self { device, context, enumerator, pipeline, output, index: 0 })
        }
    }

    fn blit(&mut self, frame: &Frame) -> Result<()> {
        // SAFETY: The frame is held until submission. The COM pointer in
        // the ABI stream is released on both successful and failed blits.
        unsafe {
            let mut input = None;
            self.device.CreateVideoProcessorInputView(&frame.texture, &self.enumerator,
                &D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                    FourCC: 0,
                    ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                    Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                        Texture2D: D3D11_TEX2D_VPIV { MipSlice: 0, ArraySlice: frame.slice },
                    },
                }, Some(&mut input))?;
            ensure!(input.is_some(), "missing input view");
            let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                pInputSurface: ManuallyDrop::new(input),
                ..Default::default()
            };
            let result = self.context.VideoProcessorBlt(&self.pipeline, &self.output, self.index,
                std::slice::from_ref(&stream));
            ManuallyDrop::drop(&mut stream.pInputSurface);
            result?;
        }
        self.index = self.index.wrapping_add(1);
        Ok(())
    }
}

fn ticks(time: Duration) -> i64 {
    (time.as_nanos() / 100).min(i64::MAX as u128) as i64
}

#[derive(Default)]
struct Clock {
    anchor: Option<Instant>,
    paused: Option<Instant>,
}

impl Clock {
    fn pause(&mut self, paused: bool, now: Instant) {
        if paused {
            self.paused.get_or_insert(now);
        } else if let Some(since) = self.paused.take() && let Some(t) = &mut self.anchor {
            *t += now.saturating_duration_since(since);
        }
    }

    fn position(&self, now: Instant) -> i64 {
        self.anchor.map_or(0, |start| ticks(self.paused.unwrap_or(now).saturating_duration_since(start)))
    }
}

pub(super) struct Reader {
    stop: Arc<AtomicBool>,
    consumed: mpsc::SyncSender<i64>,
    frames: mpsc::Receiver<Frame>,
    pending: Option<Frame>,
    processor: Option<Processor>,
    clock: Clock,
    waiting: Instant,
    position: f64,
}

impl Drop for Reader {
    fn drop(&mut self) {
        // Dropping both channel endpoints unblocks a parked worker. File I/O
        // and COM shutdown never block the desktop window procedure.
        self.stop.store(true, Ordering::Release);
    }
}

impl Reader {
    pub(super) fn open(path: &Path, gpu: &Gpu, position: f64) -> Result<Self> {
        ensure!(gpu.hardware_widget_cache(), "software adapter");
        let ext = path.extension().and_then(|s| s.to_str()).unwrap_or_default();
        ensure!(["mp4", "m4v", "mov", "mkv"].iter().any(|e| ext.eq_ignore_ascii_case(e)), "other container");
        let _: ID3D11VideoDevice = gpu.d3d.cast()?;
        let _: ID3D11VideoContext1 = gpu.ctx.cast()?;
        let protect: ID3D11Multithread = gpu.ctx.cast()?;
        // SAFETY: Media Foundation may use our device on its decoder threads.
        unsafe { let _ = protect.SetMultithreadProtected(true); }
        let gpu = gpu.d3d.clone();
        let path = path.to_path_buf();
        let stop = Arc::new(AtomicBool::new(false));
        let cancel = stop.clone();
        let (tx, frames) = mpsc::sync_channel(AHEAD);
        let (consumed, rx) = mpsc::sync_channel(AHEAD);
        let resume = (position * HNS as f64) as i64;
        thread::Builder::new().name("wallpaper-dxva".into()).spawn(move || {
            if let Err(err) = produce(&path, gpu, resume, &tx, rx, &cancel)
                && !cancel.load(Ordering::Acquire) {
                norbanner_shell::log::line(&format!("wallpaper reader: {err:#}"));
            }
        })?;
        Ok(Self {
            stop, consumed, frames, pending: None, processor: None, clock: Clock::default(),
            waiting: Instant::now(), position,
        })
    }

    pub(super) fn position(&self) -> f64 { self.position }

    pub(super) fn pause(&mut self, paused: bool, now: Instant) {
        self.clock.pause(paused, now);
        self.waiting = now;
    }

    pub(super) fn poll(&mut self, video: &mut super::Video, gpu: &Gpu, now: Instant) -> Result<bool> {
        let time = self.clock.position(now);
        let mut show = None;
        for _ in 0..AHEAD {
            if self.pending.is_none() {
                match self.frames.try_recv() {
                    Ok(frame) => self.pending = Some(frame),
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => bail!("reader unavailable"),
                }
            }
            if self.pending.as_ref().is_some_and(|frame| frame.at > time) {
                ensure!(self.pending.as_ref().is_some_and(|v| v.at.saturating_sub(time) <= 3 * HNS), "timestamp gap");
                self.waiting = now;
                break;
            }
            if show.is_some() {
                // Superseded before display. No blit or CPU conversion.
                self.consumed.try_send(time).map_err(|_| anyhow!("reader closed"))?;
            }
            show = self.pending.take();
        }
        let Some(frame) = show else {
            ensure!(now.saturating_duration_since(self.waiting) < Duration::from_secs(3), "reader stalled");
            return Ok(false);
        };
        let (w,h) = super::frame_size(frame.format.w, frame.format.h, video.side);
        if self.processor.is_none() {
            video.ensure_texture(gpu, w, h).context("no video texture")?;
            let texture = &video.texture.as_ref().context("missing output")?.0;
            self.processor = Some(Processor::new(gpu, frame.format, texture, w, h)?);
        }
        self.processor.as_mut().context("missing processor")?.blit(&frame)?;
        video.bitmap = video.texture.as_ref().map(|t| t.1.clone());
        video.waiting = None;
        self.position = frame.position.max(0) as f64 / HNS as f64;
        self.waiting = now;
        if self.clock.anchor.is_none() {
            self.clock.anchor = Some(now);
            norbanner_shell::log::line(&format!(
                "wallpaper backend: DXVA NV12 video-only {}x{} -> {w}x{h}, queue={AHEAD}",
                frame.format.w, frame.format.h));
        }
        self.consumed.try_send(time).map_err(|_| anyhow!("reader closed"))?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clock_stops_while_covered() {
        let start = Instant::now();
        let mut clock = Clock { anchor: Some(start), paused: None };
        clock.pause(true, start + Duration::from_secs(1));
        clock.pause(true, start + Duration::from_secs(2));
        assert_eq!(clock.position(start + Duration::from_secs(4)), HNS);
        clock.pause(false, start + Duration::from_secs(4));
        assert_eq!(clock.position(start + Duration::from_secs(5)), 2 * HNS);
    }

    #[test]
    fn preserves_video_range_and_matrix() {
        assert_eq!(sdr_space(1, 2, 1080).unwrap(), DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709);
        assert_eq!(sdr_space(2, 1, 480).unwrap(), DXGI_COLOR_SPACE_YCBCR_FULL_G22_LEFT_P601);
        assert!(sdr_space(4, 2, 1080).is_err());
        assert!(sdr_space(1, 3, 1080).is_err());
    }

    #[test]
    fn windows_h264_reads_all_frames_and_seeks() -> Result<()> {
        // Exercise the actual reader and timestamp/seek plumbing on Windows.
        // No hardware or desktop takeover required. Only this test asks for
        // system-memory samples. Production requires native DXGI surfaces.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).ok()?; }
        let _apartment = Apartment;
        let _foundation = MediaFoundation::start()?;
        let path = std::env::temp_dir().join(format!("mewons native {}.mp4", std::process::id()));
        std::fs::write(&path, include_bytes!("test.mp4"))?;
        let mut attrs = None;
        unsafe { MFCreateAttributes(&mut attrs, 1)?; }
        let (reader, format) = configure(&path, &attrs.context("no attributes")?, None)?;
        assert_eq!((format.w, format.h), (160, 96));
        let mut times = Vec::new();
        for _ in 0..64 {
            let (flags, time, sample) = read_one(&reader)?;
            if sample.is_some() { times.push(time); }
            if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 { break; }
        }
        assert_eq!(times.len(), 24);
        assert!(times.windows(2).all(|v| v[0] < v[1]));
        seek(&reader, 0)?;
        let mut first = None;
        for _ in 0..16 {
            let (_, time, sample) = read_one(&reader)?;
            if sample.is_some() { first = Some(time); break; }
        }
        assert_eq!(first, Some(times[0]));
        println!("H264 NV12 decoded {} frames, loop seek OK: {format:?}", times.len());
        drop(reader);
        let _ = std::fs::remove_file(path);
        Ok(())
    }
}
