//! One bounded, cancellable video preparation job. The input is never
//! changed; the decoder subsequently opens the prepared H.264 file.
use std::{
    collections::hash_map::DefaultHasher,
    fs,
    hash::{Hash, Hasher},
    path::{Path, PathBuf},
    os::windows::io::AsRawHandle,
    process::Command,
    sync::{Arc, atomic::{AtomicBool, Ordering}, mpsc},
    thread,
    time::{Duration, Instant, SystemTime},
};

use anyhow::{Context, Result, bail};
use norbanner_config::LiveWallpaperQuality;
use norbanner_shell::wallpaper::{media, Media};
use windows::{
    Media::{
        MediaProperties::{AudioEncodingProperties, MediaEncodingProfile, VideoEncodingQuality},
        Transcoding::MediaTranscoder,
    },
    Storage::StorageFile,
    Win32::{
        Foundation::HANDLE,
        System::{
            JobObjects::{AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
                JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, SetInformationJobObject},
            WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED},
        },
    },
    core::{HSTRING, Owned, PCWSTR},
};
use windows_future::AsyncStatus;

const CACHE_PREFIX: &str = "norbanner-video-v2-";
const PREVIOUS_CACHE_PREFIX: &str = "norbanner-video-v1-";
const PERFORMANCE_LONG: u32 = 960;
const PERFORMANCE_SHORT: u32 = 540;
const CACHE_BYTES: u64 = 512 * 1024 * 1024;
const MAX_COPIES: usize = 4;
const MAX_SOURCE_PIXELS: u64 = 4096 * 2304;
const MAX_PREPARE: Duration = Duration::from_secs(20 * 60);
pub(crate) const WORKER_FLAG: &str = "--prepare-wallpaper";
const WORKER_SOURCE: i32 = 0;
const WORKER_PROXY: i32 = 10;
const WORKER_LIMIT: i32 = 11;
const WORKER_FAILED: i32 = 12;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Key {
    source: PathBuf,
    length: u64,
    modified: Option<SystemTime>,
    quality: LiveWallpaperQuality,
    side: u32,
}
impl Key {
    fn new(source: &Path, quality: LiveWallpaperQuality, screen: u32) -> std::io::Result<Self> {
        let metadata = fs::metadata(source)?;
        Ok(Self {
            source: source.to_path_buf(),
            length: metadata.len(),
            modified: metadata.modified().ok(),
            quality,
            side: screen.max(2).min(if quality == LiveWallpaperQuality::Performance { PERFORMANCE_LONG } else { 1920 }),
        })
    }
    fn filename(&self) -> String {
        let mut hash = DefaultHasher::new();
        self.hash(&mut hash);
        format!("{CACHE_PREFIX}{:016x}.mp4", hash.finish())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Target {
    width: u32,
    height: u32,
    fps: u32,
    bitrate: u32,
}

fn target(w: u32, h: u32, side: u32, quality: LiveWallpaperQuality) -> Option<Target> {
    if w < 2 || h < 2 || u64::from(w) * u64::from(h) > MAX_SOURCE_PIXELS
        || w.max(h) > 4096 {
        return None;
    }
    let performance = quality == LiveWallpaperQuality::Performance;
    let long = side.min(if performance { PERFORMANCE_LONG } else { 1920 });
    let short = if performance { PERFORMANCE_SHORT } else { 1080 };
    let scale = (f64::from(long) / f64::from(w.max(h)))
        .min(f64::from(short) / f64::from(w.min(h))).min(1.0);
    // H.264 requires even dimensions; never upscale.
    let even = |v: u32| (((f64::from(v) * scale) as u32 / 2) * 2).max(2);
    let width = even(w);
    let height = even(h);
    let fps = if performance { 24 } else { 30 };
    let bitrate = ((u64::from(width) * u64::from(height) * u64::from(fps)) / 10)
        .clamp(500_000, if performance { 1_400_000 } else { 5_000_000 }) as u32;
    Some(Target { width, height, fps, bitrate })
}

fn fits_cache(duration_ticks: i64, bitrate: u32) -> bool {
    // 100 ns units. Allow a safety margin for the container and codec.
    duration_ticks > 0
        && u128::from(duration_ticks as u64) * u128::from(bitrate)
            < u128::from(CACHE_BYTES * 3 / 4) * 8 * 10_000_000
}

#[derive(Clone, Copy)]
pub(super) enum Notice {
    Preparing,
    Ready,
    Failed,
    TooHeavy,
}

pub(super) enum Choice {
    Pending,
    Ready(PathBuf),
    Failed,
}

enum Failure { TooHeavy, Failed(String), Cancelled }

struct Job {
    key: Key,
    cancel: Arc<AtomicBool>,
    rx: mpsc::Receiver<std::result::Result<PathBuf, Failure>>,
}

#[derive(Default)]
pub(super) struct ProxyState {
    key: Option<Key>,
    job: Option<Job>,
    result: Option<std::result::Result<PathBuf, Failure>>,
    notice: Option<Notice>,
}

impl Drop for ProxyState {
    fn drop(&mut self) {
        if let Some(job) = &self.job {
            job.cancel.store(true, Ordering::Relaxed);
        }
    }
}

impl ProxyState {
    pub(super) fn clear(&mut self) {
        self.key = None;
        self.result = None;
        self.notice = None;
        if let Some(job) = &self.job {
            job.cancel.store(true, Ordering::Relaxed);
        }
        self.poll();
    }

    fn poll(&mut self) {
        let Some(job) = self.job.as_ref() else { return };
        let result = match job.rx.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Err(Failure::Failed("preparation worker stopped".into())),
        };
        let Some(job) = self.job.take() else { return };
        if self.key.as_ref() != Some(&job.key) || job.cancel.load(Ordering::Relaxed) {
            return;
        }
        self.notice = match &result {
            Ok(path) if path == &job.key.source => None,
            Ok(_) => Some(Notice::Ready),
            Err(Failure::TooHeavy) => Some(Notice::TooHeavy),
            Err(Failure::Failed(reason)) => {
                norbanner_shell::log::line(&format!("live wallpaper optimization failed: {reason}"));
                Some(Notice::Failed)
            },
            Err(Failure::Cancelled) => None,
        };
        self.result = Some(result);
    }

    pub(super) fn choose(&mut self, source: &Path, quality: LiveWallpaperQuality, side: u32, visible: bool) -> Choice {
        if quality == LiveWallpaperQuality::Original || media(source) != Some(Media::Video) {
            self.clear();
            return Choice::Ready(source.to_path_buf());
        }
        let Ok(key) = Key::new(source, quality, side) else {
            self.clear();
            self.notice = Some(Notice::Failed);
            return Choice::Failed;
        };
        if self.key.as_ref() != Some(&key) {
            self.clear();
            self.key = Some(key.clone());
        }
        self.poll();
        if let Some(result) = &self.result {
            return match result {
                Ok(path) => Choice::Ready(path.clone()),
                Err(_) => Choice::Failed,
            };
        }
        // A cancelled job must finish before the next one begins. This keeps
        // repeated settings changes from starting multiple encoders.
        if self.job.is_some() || !visible {
            return Choice::Pending;
        }
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = cancel.clone();
        let worker_key = key.clone();
        let started = thread::Builder::new().name("wallpaper-optimize".into()).spawn(move || {
            let result = prepare_isolated(&worker_key, &worker_cancel);
            let _ = tx.send(result);
        });
        if started.is_err() {
            self.result = Some(Err(Failure::Failed("could not start worker".into())));
            self.notice = Some(Notice::Failed);
            return Choice::Failed;
        }
        self.job = Some(Job { key, cancel, rx });
        self.notice = Some(Notice::Preparing);
        Choice::Pending
    }

    pub(super) fn is_preparing(&self) -> bool { self.job.is_some() }

    pub(super) fn take_notice(&mut self) -> Option<Notice> { self.notice.take() }

    pub(super) fn fail_output(&mut self, path: &Path) {
        if self.key.as_ref().is_some_and(|key| key.source != path)
            && let Some(Ok(output)) = self.result.as_ref()
            && output == path {
            // Only a file generated and selected by this optimizer.
            let _ = fs::remove_file(output);
            self.result = Some(Err(Failure::Failed("prepared video could not play".into())));
            self.notice = Some(Notice::Failed);
        }
    }
}

// MediaTranscoder can load codec runtimes and large driver caches into its
// process even after its COM objects drop. Keep those allocations out of the
// long-lived desktop shell. A private job object bounds the worker lifetime;
// it cannot survive a shell crash or an intentional shutdown.
fn worker_job() -> Result<Owned<HANDLE>> {
    // SAFETY: Unnamed, non-inherited job owned solely by this shell process.
    unsafe {
        let job = Owned::new(CreateJobObjectW(None, PCWSTR::null())?);
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        SetInformationJobObject(
            *job, JobObjectExtendedLimitInformation,
            (&raw const limits).cast(), std::mem::size_of_val(&limits) as u32,
        )?;
        Ok(job)
    }
}

fn staging_path(cache: &Path, key: &Key, pid: u32) -> PathBuf {
    cache.join(format!("{}-{pid}.pending.mp4", key.filename()))
}

fn worker_quality(quality: LiveWallpaperQuality) -> Option<&'static str> {
    match quality {
        LiveWallpaperQuality::Performance => Some("performance"),
        LiveWallpaperQuality::Balanced => Some("balanced"),
        LiveWallpaperQuality::Original => None,
    }
}

/// The child accepts only a source, bounded profile and matching cache key.
/// It cannot be made to overwrite an arbitrary destination.
pub(crate) fn worker_main(args: &[String]) -> i32 {
    let [source, profile, side, expected] = args else { return WORKER_FAILED; };
    let quality = match profile.as_str() {
        "performance" => LiveWallpaperQuality::Performance,
        "balanced" => LiveWallpaperQuality::Balanced,
        _ => return WORKER_FAILED,
    };
    let Ok(side) = side.parse::<u32>() else { return WORKER_FAILED; };
    let source = Path::new(source);
    if media(source) != Some(Media::Video) || !source.is_file() {
        return WORKER_FAILED;
    }
    let Ok(key) = Key::new(source, quality, side) else { return WORKER_FAILED; };
    if key.filename() != *expected { return WORKER_FAILED; }
    match prepare(&key, &AtomicBool::new(false)) {
        Ok(path) if path == key.source => WORKER_SOURCE,
        Ok(_) => WORKER_PROXY,
        Err(Failure::TooHeavy) => WORKER_LIMIT,
        Err(Failure::Failed(reason)) => {
            norbanner_shell::log::line(&format!("isolated wallpaper preparation failed: {reason}"));
            WORKER_FAILED
        }
        Err(Failure::Cancelled) => WORKER_FAILED,
    }
}

fn prepare_isolated(key: &Key, cancel: &AtomicBool) -> std::result::Result<PathBuf, Failure> {
    if cancel.load(Ordering::Relaxed) { return Err(Failure::Cancelled); }
    // Restricted environments can refuse job assignment. Retain the previous
    // bounded in-process path only if the isolated worker cannot be started.
    let job = match worker_job() {
        Ok(job) => job,
        Err(error) => {
            norbanner_shell::log::line(&format!("wallpaper worker job unavailable: {error:#}"));
            return prepare(key, cancel);
        }
    };
    let Some(profile) = worker_quality(key.quality) else { return Ok(key.source.clone()); };
    let Ok(exe) = std::env::current_exe() else {
        return prepare(key, cancel);
    };
    let cache = cache_dir().map_err(|e| Failure::Failed(e.to_string()))?;
    let mut child = match Command::new(exe)
        .arg(WORKER_FLAG).arg(&key.source).arg(profile)
        .arg(key.side.to_string()).arg(key.filename()).spawn()
    {
        Ok(child) => child,
        Err(error) => {
            norbanner_shell::log::line(&format!("wallpaper worker could not start: {error}"));
            return prepare(key, cancel);
        }
    };
    let staging = staging_path(&cache, key, child.id());
    // SAFETY: The process handle belongs to this exact child and is valid
    // while Child lives. No other process is terminated or manipulated.
    if let Err(error) = unsafe { AssignProcessToJobObject(*job, HANDLE(child.as_raw_handle())) } {
        let _ = child.kill();
        let _ = child.wait();
        let _ = fs::remove_file(&staging);
        norbanner_shell::log::line(&format!("wallpaper worker containment unavailable: {error}"));
        return prepare(key, cancel);
    }
    let started = Instant::now();
    let code = loop {
        if cancel.load(Ordering::Relaxed)
            || started.elapsed() >= MAX_PREPARE + Duration::from_secs(60)
            || fs::metadata(&staging).is_ok_and(|m| m.len() > CACHE_BYTES) {
            let _ = child.kill();
            let _ = child.wait();
            let _ = fs::remove_file(&staging);
            return Err(if cancel.load(Ordering::Relaxed) { Failure::Cancelled } else { Failure::TooHeavy });
        }
        match child.try_wait() {
            Ok(Some(status)) => break status.code(),
            Ok(None) => thread::sleep(Duration::from_millis(100)),
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                let _ = fs::remove_file(&staging);
                return Err(Failure::Failed(error.to_string()));
            }
        }
    };
    // The encoder's process has actually exited; Windows has reclaimed its
    // heaps and COM/codec libraries before the shell opens the video.
    let _ = fs::remove_file(&staging);
    if cancel.load(Ordering::Relaxed)
        || !Key::new(&key.source, key.quality, key.side).is_ok_and(|new| new == *key) {
        return Err(Failure::Cancelled);
    }
    match code {
        Some(WORKER_SOURCE) => Ok(key.source.clone()),
        Some(WORKER_PROXY) => {
            let path = cache.join(key.filename());
            if fs::metadata(&path).is_ok_and(|m| m.is_file() && m.len() > 0 && m.len() <= CACHE_BYTES) {
                Ok(path)
            } else {
                Err(Failure::Failed("worker produced no valid cache file".into()))
            }
        }
        Some(WORKER_LIMIT) => Err(Failure::TooHeavy),
        _ => Err(Failure::Failed(format!("wallpaper worker exited with {code:?}"))),
    }
}

struct WinRt;
impl WinRt {
    fn start() -> windows::core::Result<Self> {
        // SAFETY: This is a newly spawned, dedicated worker, no UI apartment.
        unsafe { RoInitialize(RO_INIT_MULTITHREADED)?; }
        Ok(Self)
    }
}
impl Drop for WinRt {
    fn drop(&mut self) {
        // SAFETY: Balanced on the same thread after WinRT objects are dropped.
        unsafe { RoUninitialize(); }
    }
}

fn cache_dir() -> Result<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA").context("LOCALAPPDATA is missing")?;
    let dir = PathBuf::from(base).join("Norbanner").join("wallpaper-cache");
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn prepare(key: &Key, cancel: &AtomicBool) -> std::result::Result<PathBuf, Failure> {
    let result = prepare_inner(key, cancel);
    match result {
        Ok(path) if !cancel.load(Ordering::Relaxed) => Ok(path),
        _ if cancel.load(Ordering::Relaxed) => Err(Failure::Cancelled),
        Err(error) if error.to_string().starts_with("limit:") => Err(Failure::TooHeavy),
        Err(error) => Err(Failure::Failed(format!("{error:#}"))),
        Ok(_) => Err(Failure::Cancelled),
    }
}

// A nonempty MP4 is not necessarily a usable video. Ask Windows to read the
// container and stream metadata before publishing or reusing a prepared copy.
// Playback itself still has a separate first-frame/error check.
fn validate_copy(path: &Path, key: &Key) -> Result<()> {
    let bytes = fs::metadata(path)?.len();
    if bytes == 0 || bytes > CACHE_BYTES { bail!("limit: invalid output size"); }
    let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(path.to_string_lossy().as_ref()))?.join()?;
    let props = file.Properties()?.GetVideoPropertiesAsync()?.join()?;
    if props.Duration()?.Duration <= 0 { bail!("prepared video has no duration"); }
    let profile = MediaEncodingProfile::CreateFromFileAsync(&file)?.join()?;
    let video = profile.Video()?;
    let (width, height) = (video.Width()?, video.Height()?);
    let expected = target(width, height, key.side, key.quality).context("invalid prepared dimensions")?;
    let rate = video.FrameRate()?;
    let (n, d) = (rate.Numerator()?, rate.Denominator()?);
    if width != expected.width || height != expected.height || n == 0 || d == 0
        || u64::from(n) > u64::from(expected.fps) * u64::from(d)
        || !video.Subtype()?.to_string().eq_ignore_ascii_case("H264") {
        bail!("prepared video does not match the selected playback profile");
    }
    Ok(())
}

fn prepare_inner(key: &Key, cancel: &AtomicBool) -> Result<PathBuf> {
    let cache = cache_dir()?;
    let output = cache.join(key.filename());
    if output.as_os_str().eq_ignore_ascii_case(key.source.as_os_str())
        || fs::canonicalize(&output).ok().zip(fs::canonicalize(&key.source).ok())
            .is_some_and(|(a, b)| a.as_os_str().eq_ignore_ascii_case(b.as_os_str())) {
        bail!("refusing to replace the input");
    }
    let _apartment = WinRt::start()?;
    if output.is_file() {
        if validate_copy(&output, key).is_ok() {
            return Ok(output);
        }
        // Only a generated cache file, never the input selected by the user.
        fs::remove_file(&output)?;
    }
    if cancel.load(Ordering::Relaxed) { bail!("cancelled"); }
    let source = StorageFile::GetFileFromPathAsync(&HSTRING::from(key.source.to_string_lossy().as_ref()))?.join()?;
    let properties = source.Properties()?.GetVideoPropertiesAsync()?.join()?;
    let source_encoding = MediaEncodingProfile::CreateFromFileAsync(&source)?.join()?;
    let video = source_encoding.Video()?;
    let width = video.Width()?;
    let height = video.Height()?;
    let target = target(width, height, key.side, key.quality).context("limit: unsupported video dimensions")?;
    let duration = properties.Duration()?.Duration;
    let ratio = video.FrameRate()?;
    let source_n = ratio.Numerator()?;
    let source_d = ratio.Denominator()?;
    let known_fps = source_n > 0 && source_d > 0;
    let under_fps = known_fps && u64::from(source_n) <= u64::from(target.fps) * u64::from(source_d);
    let source_bitrate = video.Bitrate().unwrap_or(0);
    let h264 = video.Subtype()?.to_string().eq_ignore_ascii_case("H264");
    // Keep a video that already fits; size on disk alone is not a reason to re-encode.
    // Strip audio in memory-saving mode even when the video already fits.
    let silent_or_balanced = key.quality != LiveWallpaperQuality::Performance
        || source_encoding.Audio().is_err();
    if h264 && width == target.width && height == target.height && under_fps
        && source_bitrate > 0 && source_bitrate <= target.bitrate && silent_or_balanced {
        return Ok(key.source.clone());
    }
    // Reject excessive output/unknown duration rather than repeatedly allocating or filling the disk.
    if !fits_cache(duration, target.bitrate) { bail!("limit: video duration or estimated output size"); }
    if cancel.load(Ordering::Relaxed) { bail!("cancelled"); }

    let profile = MediaEncodingProfile::CreateMp4(VideoEncodingQuality::HD720p)?;
    let encoded = profile.Video()?;
    encoded.SetWidth(target.width)?;
    encoded.SetHeight(target.height)?;
    let rate = encoded.FrameRate()?;
    rate.SetNumerator(if under_fps { source_n } else { target.fps })?;
    rate.SetDenominator(if under_fps { source_d } else { 1 })?;
    encoded.SetBitrate(if source_bitrate > 0 { target.bitrate.min(source_bitrate).max(100_000) } else { target.bitrate })?;
    profile.SetVideo(&encoded)?;
    // The wallpaper is always muted; do not retain or decode its audio track.
    profile.SetAudio(None::<&AudioEncodingProperties>)?;

    // The output is a separate staging file; only a completed video is published.
    let temp = staging_path(&cache, key, std::process::id());
    let _ = fs::remove_file(&temp);
    // Never truncate an existing pathname if the stale staging file could not be removed.
    fs::OpenOptions::new().write(true).create_new(true).open(&temp)?;
    let outcome = (|| -> Result<()> {
        let destination = StorageFile::GetFileFromPathAsync(&HSTRING::from(temp.to_string_lossy().as_ref()))?.join()?;
        let mut transcoder = MediaTranscoder::new()?;
        transcoder.SetHardwareAccelerationEnabled(true)?;
        transcoder.SetAlwaysReencode(true)?;
        let mut prepared = transcoder.PrepareFileTranscodeAsync(&source, &destination, &profile)?.join()?;
        // Some drivers reject a small or portrait profile. Try the system
        // software encoder once if preparation (not playback) is refused.
        if !prepared.CanTranscode()? && !cancel.load(Ordering::Relaxed) {
            transcoder = MediaTranscoder::new()?;
            transcoder.SetHardwareAccelerationEnabled(false)?;
            transcoder.SetAlwaysReencode(true)?;
            prepared = transcoder.PrepareFileTranscodeAsync(&source, &destination, &profile)?.join()?;
        }
        if !prepared.CanTranscode()? { bail!("Windows cannot transcode the video: {:?}", prepared.FailureReason()?); }
        if cancel.load(Ordering::Relaxed) { bail!("cancelled"); }
        let action = prepared.TranscodeAsync()?;
        let started = Instant::now();
        let mut cancelled = false;
        let mut too_heavy = false;
        while action.Status()? == AsyncStatus::Started {
            if !cancelled && (cancel.load(Ordering::Relaxed) || started.elapsed() >= MAX_PREPARE
                || fs::metadata(&temp).is_ok_and(|m| m.len() > CACHE_BYTES)) {
                too_heavy = !cancel.load(Ordering::Relaxed);
                let _ = action.Cancel();
                cancelled = true;
            }
            thread::sleep(Duration::from_millis(250));
        }
        if too_heavy { bail!("limit: preparation time or output size"); }
        if cancelled { bail!("cancelled"); }
        action.GetResults()?;
        Ok(())
    })();
    if let Err(error) = outcome {
        let _ = fs::remove_file(&temp);
        return Err(error);
    }
    if cancel.load(Ordering::Relaxed) || !Key::new(&key.source, key.quality, key.side).is_ok_and(|new| new == *key) {
        let _ = fs::remove_file(&temp);
        bail!("cancelled or source changed");
    }
    if let Err(error) = validate_copy(&temp, key) {
        let _ = fs::remove_file(&temp);
        return Err(error);
    }
    let bytes = fs::metadata(&temp)?.len();
    if output.exists() { let _ = fs::remove_file(&output); }
    if let Err(error) = fs::rename(&temp, &output) {
        let _ = fs::remove_file(&temp);
        return Err(error.into());
    }
    norbanner_shell::log::line(&format!("live wallpaper optimized: {width}x{height} -> {}x{}, <= {} fps, {bytes} bytes", target.width, target.height, target.fps));
    trim_cache(&cache, &output, bytes);
    Ok(output)
}

fn trim_cache(dir: &Path, keep: &Path, bytes: u64) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    let mut copies: Vec<_> = entries.flatten().filter_map(|entry| {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_str()?;
        let text = name.strip_prefix(CACHE_PREFIX).or_else(|| name.strip_prefix(PREVIOUS_CACHE_PREFIX))?.strip_suffix(".mp4")?;
        if text.len() != 16 || !text.bytes().all(|c| c.is_ascii_hexdigit()) || path == keep { return None; }
        let meta = entry.metadata().ok()?;
        if !meta.is_file() { return None; }
        Some((meta.modified().ok(), meta.len(), path))
    }).collect();
    copies.sort_by_key(|c| std::cmp::Reverse(c.0));
    let mut used = bytes;
    for (i, (_, size, path)) in copies.into_iter().enumerate() {
        if i + 1 >= MAX_COPIES || used.saturating_add(size) > CACHE_BYTES {
            let _ = fs::remove_file(path);
        } else {
            used += size;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use LiveWallpaperQuality::*;
    #[test]
    fn wallpaper_proxy_worker_is_bounded_to_optimized_profiles() {
        assert_eq!(worker_quality(Performance), Some("performance"));
        assert_eq!(worker_quality(Balanced), Some("balanced"));
        assert_eq!(worker_quality(Original), None);
        assert_eq!(worker_main(&[]), WORKER_FAILED);
        assert_eq!(worker_main(&["unused.mp4".into(), "original".into(), "960".into(), "bad".into()]), WORKER_FAILED);
    }

    #[test]
    fn wallpaper_proxy_caps_source_without_upscaling() {
        let t = target(3840, 2160, 1366, Balanced).unwrap();
        assert_eq!((t.width, t.height, t.fps), (1366, 768, 30));
        let t = target(3840, 2160, 3840, Performance).unwrap();
        assert_eq!((t.width, t.height, t.fps), (960, 540, 24));
        assert!(t.bitrate <= 1_400_000);
        let t = target(1080, 1920, 3840, Performance).unwrap();
        assert_eq!((t.width, t.height, t.fps), (540, 960, 24));
        let t = target(640, 360, 1920, Performance).unwrap();
        assert_eq!((t.width, t.height), (640, 360));
        let t = target(1080, 1920, 1920, Balanced).unwrap();
        assert_eq!((t.width, t.height), (1080, 1920));
        let t = target(640, 360, 1920, Balanced).unwrap();
        assert_eq!((t.width, t.height), (640, 360));
        assert!(target(16384, 8192, 1920, Balanced).is_none());
        assert!(target(0, 0, 1920, Balanced).is_none());
    }

    #[test]
    fn wallpaper_proxy_budget_and_cache_key() {
        assert!(fits_cache(30 * 10_000_000, 5_000_000));
        assert!(!fits_cache(3600 * 10_000_000, 5_000_000));
        assert!(!fits_cache(0, 5_000_000));
        let mut key = Key { source: PathBuf::from("sample.mp4"), length: 100, modified: None, quality: Balanced, side: 1366 };
        let first = key.filename();
        key.quality = Performance;
        assert_ne!(first, key.filename());
        key.quality = Balanced;
        key.length += 1;
        assert_ne!(first, key.filename());
    }

    #[test]
    fn wallpaper_proxy_discard_late_result_after_static_selection() {
        let key = Key { source: PathBuf::from("old.mp4"), length: 100, modified: None, quality: Balanced, side: 1366 };
        let (tx, rx) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let mut state = ProxyState {
            key: Some(key.clone()),
            job: Some(Job { key, cancel: cancel.clone(), rx }),
            result: None,
            notice: Some(Notice::Preparing),
        };
        state.clear();
        assert!(cancel.load(Ordering::Relaxed));
        assert!(state.take_notice().is_none());
        assert!(tx.send(Ok(PathBuf::from("old-optimized.mp4"))).is_ok());
        state.poll();
        assert!(state.job.is_none());
        assert!(state.result.is_none());
        assert!(state.take_notice().is_none());
    }
}
