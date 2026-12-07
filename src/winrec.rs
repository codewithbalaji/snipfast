//! Screen and region recording on Windows, in this process: Windows.Graphics.Capture gives one frame of the whole
//! monitor on the graphics card, the area is copied out of it (GPU copy into a staging texture, then into a Media
//! Foundation buffer) and a Media Foundation Sink Writer encodes H.264 into a fragmented MP4. With sound on, the default
//! microphone and/or the default output (loopback) are read through WASAPI on the same thread, mixed into one track and
//! encoded as AAC into the same file. One worker thread per recording; `Recorder` is the handle the bar holds. This is
//! the same seam as the Linux recorder in record.rs.
//!
//! All `unsafe` of the recorder is in this file (fourteen blocks, each with a SAFETY comment). Rules the code relies on:
//! - Every Media Foundation or Direct3D call takes `&Loaded`. Those DLLs are delay-loaded (build.rs), so a call made
//!   before `load()` would raise an SEH exception on Windows N (no Media Feature Pack) and end the process.
//! - The only WinRT class used is `Windows.Graphics.Capture` (guarded by `PLANTED`). No ApiInformation, no other
//!   `::new()` or statics: a class activation that is not registered would load a DLL from the program folder.
//! - Windows audio is reached only through `CoCreateInstance` of the system's MMDeviceEnumerator (a registered, System32
//!   class; no program-folder fallback exists for it) in this file.
//! - Nothing is logged or printed. Errors show only the Windows error number, and the file path is never shown.
#![deny(clippy::undocumented_unsafe_blocks)]

use crate::record::{Audio, FINISH_WAIT, Job};
use crate::shot::{MonRect, PxRect};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed, Ordering::SeqCst};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Once, OnceLock};
use std::thread;
use std::time::{Duration, Instant};
use windows::Foundation::TypedEventHandler;
use windows::Graphics::Capture::{
    Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::SizeInt32;
use windows::Win32::Foundation::{E_ACCESSDENIED, E_INVALIDARG, E_POINTER, HMODULE, POINT};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BOX, D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ,
    D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTONULL, MONITORINFO, MonitorFromPoint,
};
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_SILENT, AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR, AUDCLNT_E_DEVICE_IN_USE,
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM, AUDCLNT_STREAMFLAGS_LOOPBACK,
    AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY, IAudioCaptureClient, IAudioClient,
    IMMDeviceEnumerator, MMDeviceEnumerator, WAVE_FORMAT_PCM, WAVEFORMATEX, eCapture, eConsole,
    eRender,
};
use windows::Win32::Media::MediaFoundation::{
    IMFByteStream, IMFSinkWriter, MF_ACCESSMODE_WRITE, MF_E_TOPO_CODEC_NOT_FOUND, MF_FILE_OPENMODE,
    MF_FILEFLAGS_NONE, MF_MT_AUDIO_AVG_BYTES_PER_SECOND, MF_MT_AUDIO_BITS_PER_SAMPLE,
    MF_MT_AUDIO_BLOCK_ALIGNMENT, MF_MT_AUDIO_NUM_CHANNELS, MF_MT_AUDIO_SAMPLES_PER_SECOND,
    MF_MT_AVG_BITRATE, MF_MT_DEFAULT_STRIDE, MF_MT_FRAME_RATE, MF_MT_FRAME_SIZE,
    MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_MPEG2_PROFILE, MF_MT_PIXEL_ASPECT_RATIO,
    MF_MT_SUBTYPE, MF_MT_TRANSFER_FUNCTION, MF_MT_VIDEO_NOMINAL_RANGE, MF_MT_VIDEO_PRIMARIES,
    MF_MT_YUV_MATRIX, MF_OPENMODE_FAIL_IF_EXIST, MF_OPENMODE_RESET_IF_EXIST,
    MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, MF_SINK_WRITER_DISABLE_THROTTLING,
    MF_TRANSCODE_CONTAINERTYPE, MF_VERSION, MFAudioFormat_AAC, MFAudioFormat_PCM, MFCopyImage,
    MFCreateAttributes, MFCreateFile, MFCreateMediaType, MFCreateMemoryBuffer, MFCreateSample,
    MFCreateSinkWriterFromURL, MFMediaType_Audio, MFMediaType_Video, MFNominalRange_16_235,
    MFSTARTUP_LITE, MFShutdown, MFStartup, MFTranscodeContainerType_FMPEG4, MFVideoFormat_H264,
    MFVideoFormat_RGB32, MFVideoInterlace_Progressive, MFVideoPrimaries_BT709,
    MFVideoTransFunc_709, MFVideoTransferMatrix_BT601, MFVideoTransferMatrix_BT709,
    eAVEncH264VProfile_Main,
};
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoIncrementMTAUsage};
use windows::Win32::System::LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::core::{HRESULT, HSTRING, Interface, PCWSTR, w};

/// One frame at 30 fps, in 100 ns units (the sample duration).
const FRAME: i64 = 333_333;
/// At most one new frame per 33 ms (timed from the first written frame).
const MIN_GAP: i64 = 330_000;
/// A still screen: the last frame is written again after this long, so fragments keep coming (crash safety).
const REPEAT: i64 = 10_000_000;
/// shortcut: polls TryGetNextFrame; use FrameArrived if the CPU check shows the wakeups.
const POLL: Duration = Duration::from_millis(5);
/// DLL names windows-core's reg-free fallback would load from the exe's folder (LOAD_LIBRARY_SEARCH_DEFAULT_DIRS) if
/// Windows.Graphics.Capture were not registered.
const PLANTED: [&str; 3] = [
    "Windows.Graphics.Capture.dll",
    "Windows.Graphics.dll",
    "Windows.dll",
];
/// Loaded from System32 before the first call into them (the first two are the Media Feature Pack ones on Windows N).
const PRELOAD: [PCWSTR; 3] = [w!("mfplat.dll"), w!("mfreadwrite.dll"), w!("d3d11.dll")];

const TOO_SMALL: &str = "The selected area is too small";
const TOO_SMALL_REC: &str =
    "This area is too small to record on Windows (at least 64 x 64 px); choose a larger area";
/// Measured on one PC (Intel hardware encoder): 64 x 64 records, 48 x 48 and below fail in the encoder.
const MIN_SIDE: u32 = 64;
const TOO_BIG: &str = "This area is too large to record on Windows (at most 4096 x 2304 px or the same number of pixels); choose a smaller area";
const NO_EXE: &str = "Recording failed (program folder)";
const NO_MF: &str = "Recording needs Media Foundation, which Windows N leaves out: install the Media Feature Pack from Optional features in Settings, then try again.";
const NO_ENCODER: &str = "Recording needs the H.264 and AAC encoders that come with Windows (on Windows N: the Media Feature Pack).";
const MIC_OFF: &str =
    "Microphone access is off for desktop apps: Settings > Privacy & security > Microphone";
const NO_MIC: &str = "No microphone found: Windows has no default recording device";
const NO_OUTPUT: &str = "No sound output found to record system sound from";
const BUSY: &str = "Another app is using the microphone or sound output exclusively; close it or turn that sound off";
/// With sound on, a recording that made no progress for `MAX_GAP` (sleep, a hung writer) ends and keeps its file.
const STALLED: &str =
    "Recording stopped: SnipFast was paused for more than 10 s (sleep or a stall)";
/// Added to the Done line when a microphone or the output went away during the recording.
pub(crate) const LOST_NOTE: &str = " (the microphone or system sound stopped partway, for example a device was unplugged; the rest of it is silent)";
const NO_CURSOR_OFF: &str = "This version of Windows cannot hide the mouse cursor in recordings. Turn on Show the mouse cursor in Settings.";
const LAYOUT: &str =
    "The screen layout changed since the capture started; start the recording again";
const EXISTS: &str = "A file with that name already exists; choose another name";
const NOT_FILE: &str = "The output path is not a regular file";
const CANNOT_USE: &str = "Cannot use the output path";
const COLON: &str = "The file name cannot contain ':'";
const UNEXPECTED: &str = "The recorder stopped unexpectedly";
/// `kill()` sets this as the end: the UI stopped waiting. A string marker keeps `poll()` a plain `Result`.
pub const GAVE_UP: &str = "The recorder did not finish in time";

type R<T> = Result<T, String>;

fn hr(code: HRESULT) -> String {
    format!("Recording failed (Windows {:#010x})", code.0)
}

fn failed(e: &windows::core::Error) -> String {
    hr(e.code())
}

// ---- pure helpers ----------------------------------------------------------------------------------------------

/// `[left, top, right, bottom]` of `rect` inside a frame the size of `mon` (the D3D11 copy box). The size is floored to
/// even (H.264 4:2:0); None if `rect` is not inside `mon` or is under 2 px.
fn crop_box(rect: PxRect, mon: MonRect) -> Option<[u32; 4]> {
    let [l, t, r, b] = crate::record::crop_for_stream(rect, mon)?;
    Some([l, t, mon.w - r, mon.h - b]) // r and b are at most mon.w and mon.h (crop_for_stream checked)
}

/// `mon` (image px) as a desktop rect `[left, top, right, bottom]`: the stitched image starts at `origin` on the desktop.
fn monitor_rect(mon: MonRect, origin: (i32, i32)) -> Option<[i32; 4]> {
    let l = i32::try_from(mon.x).ok()?.checked_add(origin.0)?;
    let t = i32::try_from(mon.y).ok()?.checked_add(origin.1)?;
    let r = l.checked_add(i32::try_from(mon.w).ok()?)?;
    let b = t.checked_add(i32::try_from(mon.h).ok()?)?;
    Some([l, t, r, b])
}

/// Exact match: a monitor that merely has the same size at another place is not the one that was chosen.
fn same_rect(want: [i32; 4], got: [i32; 4]) -> bool {
    want == got
}

/// The middle of `[a, b]` (no overflow).
fn mid(a: i32, b: i32) -> Option<i32> {
    i32::try_from((i64::from(a) + i64::from(b)) / 2).ok()
}

/// Write a frame now? `now` and `last` are 100 ns since the first written frame. A new frame (`dirty`) at most every
/// `MIN_GAP`; the old one again after `REPEAT`. The very first frame goes out as soon as there is one.
fn due(now: i64, last: Option<i64>, dirty: bool) -> bool {
    let Some(last) = last else { return dirty };
    let gap = now.saturating_sub(last);
    (dirty && gap >= MIN_GAP) || gap >= REPEAT
}

/// Bits per second: 3 bits per pixel (6.2 Mb/s at 1080p), at least 1 Mb/s.
fn bitrate(w: u32, h: u32) -> u32 {
    u32::try_from(u64::from(w) * u64::from(h) * 3)
        .unwrap_or(u32::MAX)
        .max(1_000_000)
}

/// Media Foundation's colour converter (RGB to YUV, inside the sink writer) uses BT.709 for frames 720 px high or more
/// and BT.601 below that, whatever the output type says (measured on one PC with ffmpeg, 14 sizes). The tags must
/// match, or players decode the colours a little off (about 10 % at 1080p).
fn is_hd(h: u32) -> bool {
    h >= 720
}

/// Both sides at least `MIN_SIDE`: smaller areas make the encoder fail (not verified on other GPUs).
fn big_enough(w: u32, h: u32) -> bool {
    w >= MIN_SIDE && h >= MIN_SIDE
}

/// The H.264 level 5.1/5.2 frame size (36864 macroblocks, the area of 4096 x 2304) and 4096 px a side. The encoder's own
/// limit is not documented (the decoder's is 4096 x 2304): not verified, so refuse before a file is made.
fn fits_encoder(w: u32, h: u32) -> bool {
    w <= 4096 && h <= 4096 && u64::from(w.div_ceil(16)) * u64::from(h.div_ceil(16)) <= 36_864
}

/// How to open the output. A new name (always, if the name was appended) must not exist; the typed name the dialog
/// confirmed may be replaced, but only a regular file. A name with ':' is an NTFS alternate data stream: refused.
/// shortcut: same-user races: FAIL_IF_EXIST may follow a dangling link, RESET truncates a hard link (as Linux), the
/// no-frame delete goes by path.
fn output(path: &Path, appended: bool) -> R<MF_FILE_OPENMODE> {
    if path
        .file_name()
        .is_some_and(|n| n.to_string_lossy().contains(':'))
    {
        return Err(COLON.into());
    }
    match std::fs::symlink_metadata(path) {
        Ok(m) if !m.is_file() => Err(NOT_FILE.into()),
        Ok(_) if !appended => Ok(MF_OPENMODE_RESET_IF_EXIST),
        Ok(_) => Ok(MF_OPENMODE_FAIL_IF_EXIST),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(MF_OPENMODE_FAIL_IF_EXIST),
        Err(_) => Err(CANNOT_USE.into()),
    }
}

/// `count` ticks of a `freq` Hz counter in 100 ns units. i128: an i64 product overflows after about 10 days at 10 MHz.
fn hns(count: i64, freq: i64) -> i64 {
    i64::try_from(i128::from(count) * 10_000_000 / i128::from(freq.max(1))).unwrap_or(i64::MAX)
}

/// The one clock of a recording: QueryPerformanceCounter in 100 ns units, the clock Windows audio stamps its packets
/// with (the QPC position GetBuffer returns, same formula). 0 if Windows refuses (it never does on Windows XP or later).
fn qpc() -> i64 {
    static FREQ: OnceLock<i64> = OnceLock::new();
    // SAFETY: both calls get a pointer to a local `i64` that outlives the call; their results are not needed (a failure
    // leaves the local 0, which `hns` turns into 0, and `freq.max(1)` keeps the division safe).
    unsafe {
        let freq = *FREQ.get_or_init(|| {
            let mut f = 0i64;
            let _ = QueryPerformanceFrequency(&mut f);
            f
        });
        let mut c = 0i64;
        let _ = QueryPerformanceCounter(&mut c);
        hns(c, freq)
    }
}

/// The write time of a new frame that was captured at `shot` (all 100 ns since the first frame): inside
/// `[last + 1, now]`, so the times strictly rise and never lie in the future. (`min` after `max`: no panic if the
/// clock ran back and `now < last + 1`.)
fn stamp(shot: i64, last: Option<i64>, now: i64) -> i64 {
    shot.max(last.map_or(0, |l| l.saturating_add(1))).min(now)
}

// ---- sound: the pure core ---------------------------------------------------------------------------------------

/// Audio frames (one stereo sample pair) per second: 48 kHz, the rate the AAC track and every capture client use.
const RATE: i64 = 48_000;
/// Audio is written in pieces of this many frames (100 ms) while recording.
const CHUNK: usize = 4_800;
/// A source with no delivery for this long (100 ns units, 100 ms) is silent: its lane is filled with zeros up to
/// `now - QUIET` (loopback sends no packets while nothing plays; packets come every 10 to 30 ms otherwise).
const QUIET: i64 = 1_000_000;
/// Frames (20 ms): a packet this much off the end of its lane is jitter and just appended; more is a gap (zeros are
/// padded) or an overlap (the overlapping start is skipped).
const SLACK: i64 = 960;
/// Frames (10 s): with sound on, if the clock is this far ahead of what was written, the recording stalled.
const MAX_GAP: i64 = 480_000;

fn scaled(v: i64, num: i64, den: i64) -> i64 {
    i64::try_from(i128::from(v) * i128::from(num) / i128::from(den)).unwrap_or(i64::MAX)
}

/// The audio frame at `t` (100 ns).
fn frame_at(t: i64) -> i64 {
    scaled(t, RATE, 10_000_000)
}

/// The time (100 ns) of audio frame `f`, from the absolute count so that no rounding adds up.
fn time_of(f: i64) -> i64 {
    scaled(f, 10_000_000, RATE)
}

fn frames_in(lane: &[i16]) -> i64 {
    i64::try_from(lane.len() / 2).unwrap_or(i64::MAX)
}

/// Zeros until the lane (which starts at frame `written`) reaches frame `upto`; never shrinks it.
fn fill(lane: &mut Vec<i16>, written: i64, upto: i64) {
    let missing = upto.saturating_sub(written.saturating_add(frames_in(lane)));
    lane.resize(lane.len() + 2 * usize::try_from(missing).unwrap_or(0), 0);
}

/// Fill to `end` frames, then cut to it: the lane covers exactly `[written, end)`.
fn end_lane(lane: &mut Vec<i16>, written: i64, end: i64) {
    fill(lane, written, end);
    lane.truncate(2 * usize::try_from(end.saturating_sub(written).max(0)).unwrap_or(0));
}

/// A source with no delivery for longer than `QUIET` (`now`, `last`: 100 ns) is filled up to `now - QUIET`.
fn idle_fill(lane: &mut Vec<i16>, written: i64, now: i64, last: i64) {
    if now.saturating_sub(last) > QUIET {
        fill(lane, written, frame_at(now - QUIET));
    }
}

/// Put one delivery of `n` frames at frame `at` (already at most the clock's frame; None: Windows flagged its time
/// as wrong, so it just follows) into the lane. `pcm` None is silence. A gap over `SLACK` is padded with zeros and an
/// overlap over `SLACK` is skipped, so the track follows the clock but small jitter changes nothing.
fn place(lane: &mut Vec<i16>, written: i64, at: Option<i64>, pcm: Option<&[i16]>, n: usize) {
    let at = at.unwrap_or_else(|| written.saturating_add(frames_in(lane)));
    if at
        > written
            .saturating_add(frames_in(lane))
            .saturating_add(SLACK)
    {
        fill(lane, written, at);
    }
    let end = written.saturating_add(frames_in(lane));
    let skip = if at < end.saturating_sub(SLACK) {
        usize::try_from(end.saturating_sub(at)).unwrap_or(n).min(n)
    } else {
        0
    };
    match pcm {
        Some(p) => lane.extend_from_slice(p.get(2 * skip..).unwrap_or(&[])),
        None => lane.resize(lane.len() + 2 * (n - skip), 0),
    }
}

/// The first `n` frames of every lane summed (saturating) and removed from them, where `n` is the shortest lane, at
/// most `CHUNK`; None if that is under `min` (or there is no lane).
fn mix(lanes: &mut [&mut Vec<i16>], min: usize) -> Option<Vec<i16>> {
    let n = lanes.iter().map(|l| l.len() / 2).min()?.min(CHUNK);
    if n == 0 || n < min {
        return None;
    }
    let mut out = vec![0i16; 2 * n];
    for lane in lanes.iter_mut() {
        for (o, s) in out.iter_mut().zip(lane.drain(..2 * n)) {
            *o = o.saturating_add(s);
        }
    }
    Some(out)
}

/// The clock is more than `MAX_GAP` frames ahead of what was written.
fn stalled(now_f: i64, written: i64) -> bool {
    now_f.saturating_sub(written) > MAX_GAP
}

/// What the bar says when the microphone (`mic`) or the output could not be opened. Nothing was created yet.
fn sound_err(code: HRESULT, mic: bool) -> String {
    if mic && code == E_ACCESSDENIED {
        MIC_OFF.into()
    } else if code == HRESULT::from_win32(1168) {
        // ERROR_NOT_FOUND: no default device of that kind
        String::from(if mic { NO_MIC } else { NO_OUTPUT })
    } else if code == AUDCLNT_E_DEVICE_IN_USE {
        BUSY.into()
    } else {
        hr(code)
    }
}

/// The Done line, with `LOST_NOTE` if a sound source went away during the recording.
pub(crate) fn with_note(s: String, lost: bool) -> String {
    if lost { format!("{s}{LOST_NOTE}") } else { s }
}

fn pack(a: u32, b: u32) -> u64 {
    (u64::from(a) << 32) | u64::from(b)
}

// ---- Media Foundation and Direct3D (all unsafe is here) ---------------------------------------------------------

/// Proof that the DLLs are loaded and Media Foundation is started; its Drop shuts Media Foundation down.
struct Loaded(());

impl Drop for Loaded {
    fn drop(&mut self) {
        // SAFETY: MFShutdown takes no pointers and pairs the MFStartup in `load`, the only place that makes a `Loaded`.
        // Its result is ignored: there is nothing left to do about it.
        let _ = unsafe { MFShutdown() };
    }
}

/// Medium: a fresh process has none of these loaded. Called once per recording, on the worker thread.
fn load() -> R<Loaded> {
    static MTA: Once = Once::new();
    // SAFETY: the only pointers are the NUL-terminated wide literals from w!, valid for the whole program. Every
    // result is checked. CoIncrementMTAUsage makes this process's threads that never called CoInitialize members of
    // the implicit MTA (what the WinRT capture needs); its cookie is never released, as windows-core does itself.
    // LoadLibraryExW with LOAD_LIBRARY_SEARCH_SYSTEM32 finds the DLL by bare name in System32 only (never the program
    // folder); the handles are never freed, so the delay-load helper later finds exactly these modules. MFSTARTUP_LITE
    // sets up no network support. The `Loaded` made after MFStartup succeeded is what calls MFShutdown.
    unsafe {
        MTA.call_once(|| {
            let _ = CoIncrementMTAUsage(); // a failure shows later as the HRESULT of the first WinRT or MF call
        });
        for (i, dll) in PRELOAD.into_iter().enumerate() {
            LoadLibraryExW(dll, None, LOAD_LIBRARY_SEARCH_SYSTEM32).map_err(|e| {
                // ERROR_MOD_NOT_FOUND on mfplat or mfreadwrite: the Media Feature Pack is missing (Windows N).
                if i < 2 && e.code() == HRESULT::from_win32(126) {
                    NO_MF.to_string()
                } else {
                    failed(&e)
                }
            })?;
        }
        MFStartup(MF_VERSION, MFSTARTUP_LITE).map_err(|e| failed(&e))?;
    }
    Ok(Loaded(()))
}

/// A hardware Direct3D 11 device with BGRA support, and the same device for WinRT.
fn device(_l: &Loaded) -> R<(ID3D11Device, ID3D11DeviceContext, IDirect3DDevice)> {
    // SAFETY: the out-pointers are locals that outlive the calls; no adapter, a hardware driver type and no software
    // module are passed; the returned Options are unwrapped only after the call returned Ok. The IDXGIDevice for
    // CreateDirect3D11DeviceFromDXGIDevice is cast (checked) from the device just created.
    unsafe {
        let (mut dev, mut ctx) = (None, None);
        D3D11CreateDevice(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut dev),
            None,
            Some(&mut ctx),
        )
        .map_err(|e| failed(&e))?;
        let (Some(dev), Some(ctx)): (Option<ID3D11Device>, Option<ID3D11DeviceContext>) =
            (dev, ctx)
        else {
            return Err(hr(E_POINTER));
        };
        let dxgi = dev.cast::<IDXGIDevice>().map_err(|e| failed(&e))?;
        let rt: IDirect3DDevice = CreateDirect3D11DeviceFromDXGIDevice(&dxgi)
            .and_then(|i| i.cast())
            .map_err(|e| failed(&e))?;
        Ok((dev, ctx, rt))
    }
}

/// The capture item for the monitor at `want` (desktop rect), and only for that one: the monitor under the middle of
/// `want` must have exactly that rect, and the item must have the monitor's size `(w, h)`. Anything else means the layout
/// changed since the snip (fail closed, never a different monitor).
fn capture_item(_l: &Loaded, want: [i32; 4], size: SizeInt32) -> R<GraphicsCaptureItem> {
    let centre = POINT {
        x: mid(want[0], want[2]).ok_or(LAYOUT)?,
        y: mid(want[1], want[3]).ok_or(LAYOUT)?,
    };
    // SAFETY: MonitorFromPoint gets a plain POINT; with MONITOR_DEFAULTTONULL a null handle means no monitor there, which
    // is checked before use. MONITORINFO is zeroed with cbSize set to its real size, as GetMonitorInfoW requires, and its
    // result is checked. CreateForMonitor gets the handle that was just checked and fails with an error if it went away.
    let item = unsafe {
        let hm = MonitorFromPoint(centre, MONITOR_DEFAULTTONULL);
        if hm.0.is_null() {
            return Err(LAYOUT.into());
        }
        let mut mi = MONITORINFO {
            cbSize: size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(hm, &mut mi).as_bool() {
            return Err(LAYOUT.into());
        }
        let rc = mi.rcMonitor;
        if !same_rect(want, [rc.left, rc.top, rc.right, rc.bottom]) {
            return Err(LAYOUT.into());
        }
        let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()
            .map_err(|e| failed(&e))?;
        interop
            .CreateForMonitor::<GraphicsCaptureItem>(hm)
            .map_err(|e| failed(&e))?
    };
    let got = item.Size().map_err(|e| failed(&e))?;
    if got != size {
        return Err(LAYOUT.into());
    }
    Ok(item)
}

/// A CPU-readable BGRA texture of the recorded size.
fn staging(_l: &Loaded, dev: &ID3D11Device, w: u32, h: u32) -> R<ID3D11Texture2D> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: w,
        Height: h,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_STAGING,
        BindFlags: 0,
        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
        MiscFlags: 0,
    };
    let mut tex = None;
    // SAFETY: `desc` and the out-pointer are locals that outlive the call; no initial data is passed. The Option is
    // unwrapped only after the call returned Ok.
    unsafe { dev.CreateTexture2D(&desc, None, Some(&mut tex)) }.map_err(|e| failed(&e))?;
    tex.ok_or_else(|| hr(E_POINTER))
}

struct Writer {
    writer: IMFSinkWriter,
    stream: u32,
    /// The AAC stream, if sound was chosen.
    audio: Option<u32>,
    /// Dropped after the writer (field order).
    _bytes: IMFByteStream,
}

/// The output file and the encoder behind it. On its own failure the file this call created is removed (after the
/// writer and the byte stream are released).
fn open_writer(
    _l: &Loaded,
    path: &Path,
    mode: MF_FILE_OPENMODE,
    w: u32,
    h: u32,
    audio: bool,
) -> R<Writer> {
    let mut made = false; // MFCreateFile succeeded: the file exists from now on
    build(_l, path, mode, w, h, audio, &mut made).map_err(|e| {
        if made {
            let _ = std::fs::remove_file(path);
            return if e.code() == MF_E_TOPO_CODEC_NOT_FOUND {
                NO_ENCODER.to_string()
            } else {
                failed(&e)
            };
        }
        // ERROR_FILE_EXISTS / ERROR_ALREADY_EXISTS: the file that was not there at the check is there now.
        if e.code() == HRESULT::from_win32(80) || e.code() == HRESULT::from_win32(183) {
            EXISTS.to_string()
        } else {
            failed(&e)
        }
    })
}

fn build(
    _l: &Loaded,
    path: &Path,
    mode: MF_FILE_OPENMODE,
    w: u32,
    h: u32,
    audio: bool,
    made: &mut bool,
) -> windows::core::Result<Writer> {
    let url = HSTRING::from(path.as_os_str());
    // SAFETY: MF has been started (the caller holds a `Loaded`). `url` is a NUL-terminated string that outlives the
    // calls, and the byte stream made from it is kept alive in `Writer`. Every other argument is a plain value or a
    // reference to an object made here, and every result is checked. The sink writer gets no URL (null) and the byte
    // stream. `made` is set right after the file exists.
    unsafe {
        let bytes = MFCreateFile(MF_ACCESSMODE_WRITE, mode, MF_FILEFLAGS_NONE, &url)?;
        *made = true;
        let mut attrs = None;
        MFCreateAttributes(&mut attrs, 3)?;
        let attrs = attrs.ok_or_else(|| windows::core::Error::from(E_POINTER))?;
        attrs.SetGUID(
            &MF_TRANSCODE_CONTAINERTYPE,
            &MFTranscodeContainerType_FMPEG4,
        )?;
        // D9: DriverStore encoder helpers load under 0x800; never widen DependentLoadFlags; set this to 0 to turn hardware
        // encoding off.
        attrs.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)?;
        // A still screen writes video once a second while audio comes every 100 ms; without this the MP4 sink can block
        // audio writes and leave the microphone open. Only with sound: video-only keeps back-pressure (the writer's
        // memory can grow if the encoder is slower than real time).
        if audio {
            attrs.SetUINT32(&MF_SINK_WRITER_DISABLE_THROTTLING, 1)?;
        }
        let writer = MFCreateSinkWriterFromURL(PCWSTR::null(), &bytes, &attrs)?;

        let out = MFCreateMediaType()?;
        out.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        out.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
        out.SetUINT32(&MF_MT_AVG_BITRATE, bitrate(w, h))?;
        out.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        out.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_Main.0 as u32)?;
        out.SetUINT64(&MF_MT_FRAME_SIZE, pack(w, h))?;
        out.SetUINT64(&MF_MT_FRAME_RATE, pack(30, 1))?;
        out.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))?;
        // Colour tags that match what the converter produced: the screen is sRGB (BT.709 primaries and curve) at any
        // size, only the YUV matrix depends on the height (see `is_hd`); limited range.
        let matrix = if is_hd(h) {
            MFVideoTransferMatrix_BT709.0
        } else {
            MFVideoTransferMatrix_BT601.0
        };
        out.SetUINT32(&MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709.0 as u32)?;
        out.SetUINT32(&MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709.0 as u32)?;
        out.SetUINT32(&MF_MT_YUV_MATRIX, matrix as u32)?;
        out.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32)?;
        let stream = writer.AddStream(&out)?;

        let input = MFCreateMediaType()?;
        input.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
        input.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)?;
        input.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
        input.SetUINT32(&MF_MT_DEFAULT_STRIDE, w.saturating_mul(4))?; // positive: rows top to bottom
        input.SetUINT64(&MF_MT_FRAME_SIZE, pack(w, h))?;
        input.SetUINT64(&MF_MT_FRAME_RATE, pack(30, 1))?;
        input.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack(1, 1))?;
        writer.SetInputMediaType(stream, &input, None)?;
        // One AAC-LC track, 128 kb/s, 48 kHz stereo, from 16-bit PCM (values as measured in the POC).
        let audio = if audio {
            let out = MFCreateMediaType()?;
            out.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            out.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_AAC)?;
            out.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
            out.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, 48_000)?;
            out.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
            out.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 16_000)?;
            let s = writer.AddStream(&out)?;
            let input = MFCreateMediaType()?;
            input.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)?;
            input.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_PCM)?;
            input.SetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE, 16)?;
            input.SetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND, 48_000)?;
            input.SetUINT32(&MF_MT_AUDIO_NUM_CHANNELS, 2)?;
            input.SetUINT32(&MF_MT_AUDIO_BLOCK_ALIGNMENT, 4)?;
            input.SetUINT32(&MF_MT_AUDIO_AVG_BYTES_PER_SECOND, 192_000)?;
            writer.SetInputMediaType(s, &input, None)?;
            Some(s)
        } else {
            None
        };
        writer.BeginWriting()?;
        Ok(Writer {
            writer,
            stream,
            audio,
            _bytes: bytes,
        })
    }
}

/// Copy the `bx` area `[left, top, right, bottom]` of the captured frame into `staging` (on the graphics card).
fn copy(
    _l: &Loaded,
    ctx: &ID3D11DeviceContext,
    staging: &ID3D11Texture2D,
    frame: &Direct3D11CaptureFrame,
    bx: [u32; 4],
) -> R<()> {
    let access = frame
        .Surface()
        .and_then(|s| s.cast::<IDirect3DDxgiInterfaceAccess>())
        .map_err(|e| failed(&e))?;
    // SAFETY: GetInterface returns the frame's own texture, typed as ID3D11Texture2D (checked by the call). Before the
    // copy its GetDesc must show a BGRA8 texture at least as large as the box (right and bottom are exclusive), so the
    // box is inside the source; the staging texture was made BGRA8 with the box's size (`staging`), so format and
    // destination bounds match. The box is a local that outlives the call.
    unsafe {
        let tex: ID3D11Texture2D = access.GetInterface().map_err(|e| failed(&e))?;
        let mut d = D3D11_TEXTURE2D_DESC::default();
        tex.GetDesc(&mut d);
        if d.Format != DXGI_FORMAT_B8G8R8A8_UNORM || d.Width < bx[2] || d.Height < bx[3] {
            return Err(LAYOUT.into());
        }
        let b = D3D11_BOX {
            left: bx[0],
            top: bx[1],
            front: 0,
            right: bx[2],
            bottom: bx[3],
            back: 1,
        };
        ctx.CopySubresourceRegion(staging, 0, 0, 0, 0, &tex, 0, Some(&b));
    }
    Ok(())
}

/// Hand the staged frame to the encoder as a sample at `t` (100 ns).
fn write(
    _l: &Loaded,
    ctx: &ID3D11DeviceContext,
    staging: &ID3D11Texture2D,
    wr: &Writer,
    (w, h): (u32, u32),
    t: i64,
) -> R<()> {
    let row = w.checked_mul(4).ok_or(LAYOUT)?;
    let len = row.checked_mul(h).ok_or(LAYOUT)?;
    // SAFETY: `staging` is a CPU-readable BGRA texture and its GetDesc must be exactly w x h. The buffer is locked first
    // and must hold `len` = w*4*h bytes (Lock reports its maximum length); `dst` is used only between Lock and Unlock,
    // and Unlock runs on every path after a successful Lock. Map gives `pData` for RowPitch x h bytes until the Unmap,
    // which also runs on every path after a successful Map; RowPitch must be at least w*4 and both strides must fit
    // an i32 before MFCopyImage copies h rows of w*4 bytes from the mapped rows into the buffer. The sample then gets
    // the buffer; its length is set to exactly `len`.
    unsafe {
        let mut d = D3D11_TEXTURE2D_DESC::default();
        staging.GetDesc(&mut d);
        if (d.Width, d.Height) != (w, h) {
            return Err(LAYOUT.into());
        }
        let buf = MFCreateMemoryBuffer(len).map_err(|e| failed(&e))?;
        let (mut dst, mut max) = (std::ptr::null_mut::<u8>(), 0u32);
        buf.Lock(&mut dst, Some(&mut max), None)
            .map_err(|e| failed(&e))?;
        let copied: R<()> = 'copy: {
            if dst.is_null() || max < len {
                break 'copy Err(LAYOUT.into());
            }
            let mut m = D3D11_MAPPED_SUBRESOURCE::default();
            if let Err(e) = ctx.Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut m)) {
                break 'copy Err(failed(&e));
            }
            let strides = (i32::try_from(row), i32::try_from(m.RowPitch));
            let r = match strides {
                (Ok(ds), Ok(ss)) if !m.pData.is_null() && m.RowPitch >= row => {
                    MFCopyImage(dst, ds, m.pData as *const u8, ss, row, h).map_err(|e| failed(&e))
                }
                _ => Err(LAYOUT.into()),
            };
            ctx.Unmap(staging, 0);
            r
        };
        let unlocked = buf.Unlock();
        copied?;
        unlocked.map_err(|e| failed(&e))?;
        buf.SetCurrentLength(len).map_err(|e| failed(&e))?;
        let sample = MFCreateSample().map_err(|e| failed(&e))?;
        sample.AddBuffer(&buf).map_err(|e| failed(&e))?;
        sample.SetSampleTime(t).map_err(|e| failed(&e))?;
        sample.SetSampleDuration(FRAME).map_err(|e| failed(&e))?;
        wr.writer
            .WriteSample(wr.stream, &sample)
            .map_err(|e| failed(&e))
    }
}

/// Hand `pcm` (stereo i16, 48 kHz) to the encoder's audio stream as a sample at `t` lasting `dur` (100 ns).
fn write_audio(_l: &Loaded, wr: &Writer, pcm: &[i16], t: i64, dur: i64) -> R<()> {
    let stream = wr.audio.ok_or(UNEXPECTED)?;
    let len = u32::try_from(pcm.len().checked_mul(2).ok_or(UNEXPECTED)?).map_err(|_| UNEXPECTED)?;
    if dur <= 0 {
        return Err(UNEXPECTED.into());
    }
    // SAFETY: `pcm` is valid for `len` = 2 * its length bytes. The buffer is locked first and must hold `len` bytes
    // (Lock reports its maximum length); `dst` is used only between Lock and Unlock, and Unlock runs on every path after
    // a successful Lock. The two regions cannot overlap (one is ours, one is the new buffer). Windows is little-endian,
    // so the i16 samples are the PCM bytes. The sample then gets the buffer, its length is set to exactly `len`.
    unsafe {
        let buf = MFCreateMemoryBuffer(len).map_err(|e| failed(&e))?;
        let (mut dst, mut max) = (std::ptr::null_mut::<u8>(), 0u32);
        buf.Lock(&mut dst, Some(&mut max), None)
            .map_err(|e| failed(&e))?;
        let copied: R<()> = if dst.is_null() || max < len {
            Err(UNEXPECTED.into())
        } else {
            std::ptr::copy_nonoverlapping(pcm.as_ptr().cast::<u8>(), dst, len as usize);
            Ok(())
        };
        let unlocked = buf.Unlock();
        copied?;
        unlocked.map_err(|e| failed(&e))?;
        buf.SetCurrentLength(len).map_err(|e| failed(&e))?;
        let sample = MFCreateSample().map_err(|e| failed(&e))?;
        sample.AddBuffer(&buf).map_err(|e| failed(&e))?;
        sample.SetSampleTime(t).map_err(|e| failed(&e))?;
        sample.SetSampleDuration(dur).map_err(|e| failed(&e))?;
        wr.writer
            .WriteSample(stream, &sample)
            .map_err(|e| failed(&e))
    }
}

fn finalize(_l: &Loaded, wr: &Writer) -> R<()> {
    // SAFETY: Finalize takes no pointers; the writer is alive (borrowed) and was started with BeginWriting.
    unsafe { wr.writer.Finalize() }.map_err(|e| failed(&e))
}

// ---- sound: Windows audio (WASAPI) ---------------------------------------------------------------------------------

/// 48 kHz, 16-bit, stereo PCM: what every capture client is asked for (Windows converts, AUTOCONVERTPCM).
static FMT: WAVEFORMATEX = WAVEFORMATEX {
    wFormatTag: WAVE_FORMAT_PCM as u16,
    nChannels: 2,
    nSamplesPerSec: 48_000,
    nAvgBytesPerSec: 192_000,
    nBlockAlign: 4,
    wBitsPerSample: 16,
    cbSize: 0,
};

/// A started capture client. Dropping it stops the stream (and so the microphone indicator, not verified).
struct Source {
    client: IAudioClient,
    cap: IAudioCaptureClient,
    /// The client's buffer in frames: most one `pull` can return.
    size: u32,
}

impl Drop for Source {
    fn drop(&mut self) {
        // SAFETY: Stop takes no pointers and the client is alive (we own it). The result is ignored: the stream is being
        // given up either way.
        let _ = unsafe { self.client.Stop() };
    }
}

/// The default microphone (`mic`) or the default output as loopback, shared mode, started.
fn open_source(_l: &Loaded, mic: bool) -> R<Source> {
    let err = |e: windows::core::Error| sound_err(e.code(), mic);
    let (flow, flags) = if mic {
        (
            eCapture,
            AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
        )
    } else {
        (
            eRender,
            AUDCLNT_STREAMFLAGS_LOOPBACK
                | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM
                | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
        )
    };
    // SAFETY: the `&Loaded` proves CoIncrementMTAUsage ran (this thread is in the implicit MTA, which COM needs). Every
    // pointer argument is null, `None` or `&FMT`, a static that outlives the call (Initialize copies what it needs); no
    // audio session GUID is passed. Every result is checked and every interface is typed by the call that returned it.
    unsafe {
        let en: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_INPROC_SERVER).map_err(err)?;
        let dev = en.GetDefaultAudioEndpoint(flow, eConsole).map_err(err)?;
        let client: IAudioClient = dev.Activate(CLSCTX_INPROC_SERVER, None).map_err(err)?;
        client
            .Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 10_000_000, 0, &FMT, None)
            .map_err(err)?;
        let size = client.GetBufferSize().map_err(err)?;
        let cap: IAudioCaptureClient = client.GetService().map_err(err)?;
        client.Start().map_err(err)?;
        Ok(Source { client, cap, size })
    }
}

/// One delivery of a capture client: `n` frames at QPC time `at` (100 ns; None if Windows flags the time as wrong),
/// stereo i16 (`pcm` None: silent).
struct Packet {
    at: Option<i64>,
    pcm: Option<Vec<i16>>,
    n: usize,
}

/// The audio frame of a packet stamped `a` (QPC, 100 ns) on the timeline that starts at `t0`, never past the clock's
/// frame `now_f`: a wild timestamp cannot pad the lane far ahead.
fn packet_frame(a: Option<i64>, t0: i64, now_f: i64) -> Option<i64> {
    a.map(|a| frame_at(a.saturating_sub(t0)).min(now_f))
}

/// A packet with no usable time follows the lane. It is dropped if the lane already reaches past the clock, so a faulty
/// device that keeps sending such packets cannot make the lane grow.
fn follows(lane_end: i64, now_f: i64) -> bool {
    lane_end <= now_f.saturating_add(SLACK)
}

/// A packet of `frames` can be copied: at most the client's buffer (`size` frames), n * 4 bytes do not overflow, and
/// unless it is silent its data is not null.
fn packet_ok(frames: usize, size: usize, silent: bool, null: bool) -> bool {
    frames <= size && frames.checked_mul(4).is_some() && (silent || !null)
}

/// Everything the client has ready, copied out (at most its buffer size per call). GetBuffer until it reports an empty
/// buffer (n == 0); the POC used GetNextPacketSize. A bad packet is released and is an error.
fn pull(_l: &Loaded, src: &Source) -> windows::core::Result<Vec<Packet>> {
    let mut out = Vec::new();
    let mut room = src.size as usize;
    // SAFETY: GetBuffer gets pointers to locals that outlive it. With n > 0 the returned `data` holds n frames of
    // `FMT` (nBlockAlign 4) = n * 4 bytes, valid until the ReleaseBuffer of exactly that n, which runs on every path
    // after a GetBuffer with n > 0 and before any `?`. The bytes are copied into an owned Vec before it, and only if
    // `packet_ok` (n at most the buffer size, n * 4 does not overflow, `data` not null; a SILENT packet's data is
    // never read). The draining stops once the room (the buffer size) is used up, so one call returns at most that
    // many frames. With n == 0 nothing was handed out and nothing is released.
    unsafe {
        loop {
            let (mut data, mut n, mut flags, mut pos) =
                (std::ptr::null_mut::<u8>(), 0u32, 0u32, 0u64);
            src.cap
                .GetBuffer(&mut data, &mut n, &mut flags, None, Some(&mut pos))?;
            if n == 0 {
                return Ok(out);
            }
            let frames = n as usize;
            let silent = flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0;
            let ok = packet_ok(frames, src.size as usize, silent, data.is_null());
            let pcm = if ok && !silent {
                Some(
                    std::slice::from_raw_parts(data, frames * 4)
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|c| i16::from_le_bytes(*c))
                        .collect::<Vec<i16>>(),
                )
            } else {
                None
            };
            let released = src.cap.ReleaseBuffer(n);
            if !ok {
                return Err(E_INVALIDARG.into());
            }
            released?;
            room = room.saturating_sub(frames);
            let bad_time = flags & AUDCLNT_BUFFERFLAGS_TIMESTAMP_ERROR.0 as u32 != 0;
            out.push(Packet {
                at: if bad_time {
                    None
                } else {
                    i64::try_from(pos).ok()
                },
                pcm,
                n: frames,
            });
            // The buffer's worth is in: leave the rest for the next call (not an error).
            if room == 0 {
                return Ok(out);
            }
        }
    }
}

/// One chosen source: its client (None once it was lost), the audio waiting to be written, and when (100 ns since the
/// first video frame) it last delivered.
struct Input {
    src: Option<Source>,
    lane: Vec<i16>,
    last: i64,
}

/// The chosen sources (none: an empty Sound that never calls Windows audio) and how many frames were written.
struct Sound {
    inputs: Vec<Input>,
    written: i64,
}

impl Sound {
    /// Microphone first, then the output, each only if chosen. A refusal drops what was opened (the microphone stops).
    fn open(l: &Loaded, a: Audio) -> R<Sound> {
        let mut inputs = Vec::new();
        for (on, mic) in [(a.mic, true), (a.sys, false)] {
            if on {
                inputs.push(Input {
                    src: Some(open_source(l, mic)?),
                    lane: Vec::new(),
                    last: 0,
                });
            }
        }
        Ok(Sound { inputs, written: 0 })
    }

    /// Before the first frame there is no timeline: what the devices delivered is dropped.
    fn discard(&mut self, l: &Loaded, lost: &AtomicBool) {
        for inp in &mut self.inputs {
            if let Some(src) = &inp.src
                && pull(l, src).is_err()
            {
                inp.src = None;
                lost.store(true, SeqCst);
            }
        }
    }

    /// Pull every source, put the packets on the timeline (`t0` is the QPC time of the first frame, `now` is 100 ns
    /// since it) and fill the sources that have gone quiet. A failing source is lost: silent from then on.
    fn take(&mut self, l: &Loaded, t0: i64, now: i64, lost: &AtomicBool) {
        let now_f = frame_at(now);
        for inp in &mut self.inputs {
            if let Some(src) = &inp.src {
                match pull(l, src) {
                    Ok(packets) => {
                        for p in packets {
                            inp.last = now;
                            let at = packet_frame(p.at, t0, now_f);
                            let lane_end = self.written + frames_in(&inp.lane);
                            if at.is_none() && !follows(lane_end, now_f) {
                                continue;
                            }
                            place(&mut inp.lane, self.written, at, p.pcm.as_deref(), p.n);
                        }
                    }
                    Err(_) => {
                        inp.src = None;
                        lost.store(true, SeqCst);
                    }
                }
            }
            idle_fill(&mut inp.lane, self.written, now, inp.last);
        }
    }

    /// Mix and write what is ready: pieces of at least `min` frames, at most `CHUNK` each.
    fn flush(&mut self, l: &Loaded, wr: &Writer, min: usize) -> R<()> {
        let mut lanes: Vec<&mut Vec<i16>> = self.inputs.iter_mut().map(|i| &mut i.lane).collect();
        while let Some(pcm) = mix(&mut lanes, min) {
            let n = frames_in(&pcm);
            let t = time_of(self.written);
            write_audio(l, wr, &pcm, t, time_of(self.written + n) - t)?;
            self.written += n;
        }
        Ok(())
    }

    /// One turn of the loop after the first frame (`q` is QPC now).
    fn step(&mut self, l: &Loaded, wr: &Writer, q: i64, t0: i64, lost: &AtomicBool) -> R<()> {
        if self.inputs.is_empty() {
            return Ok(());
        }
        if stalled(frame_at(q - t0), self.written) {
            return Err(STALLED.into());
        }
        self.take(l, t0, q - t0, lost);
        self.flush(l, wr, CHUNK)
    }

    /// The end: a last pull, then every lane covers exactly up to `end` (100 ns since t0, where the video ends).
    fn end(&mut self, l: &Loaded, wr: &Writer, t0: i64, end: i64, lost: &AtomicBool) -> R<()> {
        if self.inputs.is_empty() {
            return Ok(());
        }
        // Same guard as `step`: an end far past what was written would pad up to hours of silence.
        if stalled(frame_at(end), self.written) {
            return Err(STALLED.into());
        }
        self.take(l, t0, end, lost);
        for inp in &mut self.inputs {
            end_lane(&mut inp.lane, self.written, frame_at(end));
        }
        self.flush(l, wr, 1)
    }

    /// Stop and release the devices (the microphone indicator goes off), before the file is finalized.
    fn close(&mut self) {
        for inp in &mut self.inputs {
            inp.src = None;
        }
    }
}

// ---- one recording ---------------------------------------------------------------------------------------------

/// Everything a running recording owns. Fields drop in this order: the capture, then the Direct3D objects, then the
/// writer and its stream, then `sound` (its devices are normally stopped by `close` long before), and `loaded`
/// (MFShutdown) last.
struct Session {
    session: GraphicsCaptureSession,
    pool: Direct3D11CaptureFramePool,
    item: GraphicsCaptureItem,
    /// Token of the item's Closed handler (removed before the item drops).
    token: i64,
    /// Set by the Closed handler (the monitor went away). The handler touches nothing else.
    closed: Arc<AtomicBool>,
    /// The bar's cancel (set while it says Starting): the recording ends and no file is kept, however far it got.
    cancel: Arc<AtomicBool>,
    staging: ID3D11Texture2D,
    ctx: ID3D11DeviceContext,
    writer: Writer,
    /// The microphone and/or output devices (stopped by `close` before the file is finalized, and when dropped).
    sound: Sound,
    path: PathBuf,
    /// The area `[left, top, right, bottom]` in the monitor frame.
    bx: [u32; 4],
    /// The recorded size (w, h) and the monitor's size.
    size: (u32, u32),
    mon: SizeInt32,
    loaded: Loaded,
}

fn discard(writer: Writer, path: &Path) {
    drop(writer);
    let _ = std::fs::remove_file(path);
}

/// Everything up to the first frame, in the order that creates the file last (a refusal before it leaves nothing behind).
fn open(job: &Job) -> R<Session> {
    let bx = crop_box(job.rect, job.mon).ok_or(TOO_SMALL)?;
    let size = (bx[2] - bx[0], bx[3] - bx[1]);
    if !big_enough(size.0, size.1) {
        return Err(TOO_SMALL_REC.into());
    }
    if !fits_encoder(size.0, size.1) {
        return Err(TOO_BIG.into());
    }
    // An unknown program folder fails closed, like a planted DLL in it.
    let exe = std::env::current_exe().map_err(|_| NO_EXE)?;
    let dir = exe.parent().ok_or(NO_EXE)?;
    // shortcut: TOCTOU against a file planted after the check; a registry pre-check needs unsafe or a new crate.
    if let Some(n) = crate::platform::planted(dir, &PLANTED) {
        return Err(format!(
            "Recording is off: remove {n} from the SnipFast folder"
        ));
    }
    let want = monitor_rect(job.mon, job.origin).ok_or(LAYOUT)?;
    let mon = SizeInt32 {
        Width: i32::try_from(job.mon.w).map_err(|_| LAYOUT)?,
        Height: i32::try_from(job.mon.h).map_err(|_| LAYOUT)?,
    };
    let loaded = load()?;
    let (dev, ctx, rt) = device(&loaded)?;
    let item = capture_item(&loaded, want, mon)?;
    let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
        &rt,
        DirectXPixelFormat::B8G8R8A8UIntNormalized,
        2,
        mon,
    )
    .map_err(|e| failed(&e))?;
    let session = pool.CreateCaptureSession(&item).map_err(|e| failed(&e))?;
    // The cursor is drawn by default, so a failure with it on changes nothing; with it off, an old Windows (before
    // 2004) cannot honour the setting and recording would show the cursor the user turned off: refuse.
    if session.SetIsCursorCaptureEnabled(job.cursor).is_err() && !job.cursor {
        return Err(NO_CURSOR_OFF.into());
    }
    let tex = staging(&loaded, &dev, size.0, size.1)?;
    // A cancel or a refused output path comes before the devices, so they are never turned on for nothing.
    if job.cancel.load(SeqCst) {
        return Err(crate::record::CANCELLED.into());
    }
    let mode = output(&job.path, job.appended)?;
    // The devices are opened (and refused) before the file exists, and the sound is dropped (stopped) on every return.
    let sound = Sound::open(&loaded, job.audio)?;
    if job.cancel.load(SeqCst) {
        return Err(crate::record::CANCELLED.into());
    }
    let writer = open_writer(&loaded, &job.path, mode, size.0, size.1, job.audio.any())?;
    let closed = Arc::new(AtomicBool::new(false));
    let flag = closed.clone();
    let handler =
        TypedEventHandler::<GraphicsCaptureItem, windows::core::IInspectable>::new(move |_, _| {
            flag.store(true, SeqCst);
            Ok(())
        });
    let token = match item.Closed(&handler) {
        Ok(t) => t,
        Err(e) => {
            discard(writer, &job.path);
            return Err(failed(&e));
        }
    };
    if let Err(e) = session.StartCapture() {
        let _ = item.RemoveClosed(token);
        discard(writer, &job.path);
        return Err(failed(&e));
    }
    Ok(Session {
        session,
        pool,
        item,
        token,
        closed,
        cancel: job.cancel.clone(),
        staging: tex,
        ctx,
        writer,
        sound,
        path: job.path.clone(),
        bx,
        size,
        mon,
        loaded,
    })
}

impl Session {
    /// Runs until Stop (or the sender is gone), the monitor goes away or changes size, or an error. Then it writes the
    /// last frame at the wall-clock time, closes the capture, finalizes, and removes the file if no frame was written.
    /// The first error is the result; the rest of the shutdown still runs. A cancel ends it without the last frame and
    /// removes the file (result `CANCELLED`).
    fn record(mut self, stop: &Receiver<()>, frames: &AtomicU64, lost: &AtomicBool) -> R<()> {
        let (w, h) = self.size;
        // t0 is the QPC time of the first written frame's capture; last is the time the last frame was written at.
        let (mut t0, mut last): (Option<i64>, Option<i64>) = (None, None);
        let (mut dirty, mut shot) = (false, 0i64);
        let mut res: R<()> = Ok(());
        let mut cancelled = false;
        let put = |t: i64| {
            write(
                &self.loaded,
                &self.ctx,
                &self.staging,
                &self.writer,
                (w, h),
                t,
            )
        };
        loop {
            // First, so a cancel that comes together with the stop wins (the bar sets cancel before it stops).
            if self.cancel.load(SeqCst) {
                cancelled = true;
                break;
            }
            // Anything but "nothing yet" (a message or a dropped sender) is a stop, so there is no invisible recording.
            if self.closed.load(SeqCst) || !matches!(stop.try_recv(), Err(TryRecvError::Empty)) {
                break;
            }
            let mut got = false;
            match self.pool.TryGetNextFrame() {
                Ok(frame) => {
                    got = true;
                    shot = qpc();
                    match frame.ContentSize() {
                        // The monitor changed size or rotated: the recording ends by itself and is saved.
                        Ok(s) if s != self.mon => break,
                        Ok(_) => {}
                        Err(e) => {
                            res = Err(failed(&e));
                            break;
                        }
                    }
                    let c = copy(&self.loaded, &self.ctx, &self.staging, &frame, self.bx);
                    let _ = frame.Close();
                    if let Err(e) = c {
                        res = Err(e);
                        break;
                    }
                    dirty = true;
                }
                // HRESULT 0 (a null result) is the only "no frame yet"; anything else is a real failure.
                Err(e) if e.code().0 == 0 => {}
                Err(e) => {
                    res = Err(failed(&e));
                    break;
                }
            }
            let q = qpc();
            let now = t0.map_or(0, |t| q - t);
            if due(now, last, dirty) {
                // A new frame is stamped with when it arrived; a repeat of the old one with the clock.
                let t = match (t0, dirty) {
                    (None, _) => 0,
                    (Some(t0), true) => stamp(shot - t0, last, now),
                    (Some(_), false) => now,
                };
                if let Err(e) = put(t) {
                    res = Err(e);
                    break;
                }
                t0.get_or_insert(if dirty { shot } else { q });
                (last, dirty) = (Some(t), false);
                frames.fetch_add(1, Relaxed);
            }
            // Sound has a timeline only once a frame was written; before that what the devices deliver is dropped.
            match t0 {
                Some(t0) => {
                    if let Err(e) = self.sound.step(&self.loaded, &self.writer, q, t0, lost) {
                        res = Err(e);
                        break;
                    }
                }
                None => self.sound.discard(&self.loaded, lost),
            }
            if !got {
                thread::sleep(POLL);
            }
        }
        cancelled |= self.cancel.load(SeqCst); // also one that came after the last check in the loop
        // Media Foundation fills still periods itself; this one extra frame makes the file end where the clock did.
        // `end` is where the video ends (100 ns since t0); the sound is cut to it.
        let end = if res.is_ok()
            && !cancelled
            && let (Some(t), Some(l)) = (t0, last)
        {
            let mut end = l + FRAME;
            let now = qpc() - t;
            if now.saturating_sub(l) >= MIN_GAP {
                res = put(now);
                end = now + FRAME;
            }
            Some((t, end))
        } else {
            None
        };
        if let Some((t, end)) = end
            && res.is_ok()
        {
            res = self.sound.end(&self.loaded, &self.writer, t, end, lost);
        }
        // Every way out: the devices are released before Finalize (the microphone indicator is off while "Saving...").
        self.sound.close();
        let _ = self.session.Close();
        let _ = self.item.RemoveClosed(self.token);
        let _ = self.pool.Close();
        if cancelled {
            // No Finalize: the file goes, and Finalize could take a while. The writer is dropped without it (that it
            // does not block is not verified).
            let Session { writer, path, .. } = self;
            discard(writer, &path);
            return Err(crate::record::CANCELLED.into());
        }
        let fin = finalize(&self.loaded, &self.writer);
        let wrote = last.is_some();
        // A recording without a frame has nothing to finalize: its error does not matter, the file goes.
        res = res.and(if wrote { fin } else { Ok(()) });
        let Session { writer, path, .. } = self;
        drop(writer);
        // No frame, or a file that is still empty (the encoder failed before the first fragment): nothing was recorded,
        // so no file is kept.
        let empty = std::fs::metadata(&path).is_ok_and(|m| m.len() == 0);
        if !wrote || empty {
            let _ = std::fs::remove_file(&path);
        }
        res
    }
}

// ---- the handle the bar holds -----------------------------------------------------------------------------------

/// A running recording. Dropping it stops it and waits (at most `FINISH_WAIT`) for the file to be finished.
pub struct Recorder {
    pub(crate) path: PathBuf,
    since: Instant,
    stop: Option<Sender<()>>,
    done: Receiver<R<()>>,
    end: Option<R<()>>,
    frames: Arc<AtomicU64>,
    /// Set by the worker when the microphone or the output went away during the recording.
    lost: Arc<AtomicBool>,
}

impl Recorder {
    /// Ask the worker to finish: dropping the sender is the signal.
    pub fn stop(&mut self) {
        self.stop = None;
    }

    /// The end of the recording once the worker is done: Ok (stopped, or ended by itself) or its first error.
    pub fn poll(&mut self) -> Option<R<()>> {
        if self.end.is_none() {
            match self.done.try_recv() {
                Ok(r) => self.end = Some(r),
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => self.end = Some(Err(UNEXPECTED.into())),
            }
        }
        self.end.clone()
    }

    /// 0 until the first frame is written, then the file's size (at least 1); 0 again if the file is gone.
    pub fn bytes(&self) -> u64 {
        if self.frames.load(Relaxed) == 0 {
            return 0;
        }
        std::fs::metadata(&self.path).map_or(0, |m| m.len().max(1))
    }

    pub fn elapsed(&self) -> Duration {
        self.since.elapsed()
    }

    /// A sound source went away during the recording (the rest of its sound is silence).
    pub(crate) fn lost(&self) -> bool {
        self.lost.load(Relaxed)
    }

    /// The bar stops waiting: the worker keeps finishing the file by itself.
    pub(crate) fn kill(&mut self) {
        self.end = Some(Err(GAVE_UP.into()));
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.stop = None;
        if self.end.is_none() {
            let _ = self.done.recv_timeout(FINISH_WAIT);
        }
    }
}

/// The worker: opens everything, hands the bar its `Recorder`, then records until told to stop. It never owns its
/// Recorder, so it never waits on itself.
fn run(job: Job, tx: Sender<R<Recorder>>) {
    let session = match open(&job) {
        Ok(s) => s,
        Err(e) => {
            let _ = tx.send(Err(e));
            return;
        }
    };
    let (stop_tx, stop_rx) = mpsc::channel();
    let (done_tx, done_rx) = mpsc::channel();
    let frames = Arc::new(AtomicU64::new(0));
    let lost = Arc::new(AtomicBool::new(false));
    let rec = Recorder {
        path: job.path.clone(),
        since: Instant::now(),
        stop: Some(stop_tx),
        done: done_rx,
        end: None,
        frames: frames.clone(),
        lost: lost.clone(),
    };
    if let Err(mpsc::SendError(Ok(rec))) = tx.send(Ok(rec)) {
        // The bar is gone: a reaper owns the Recorder (its Drop stops us and waits for `done`).
        thread::spawn(move || drop(rec));
    }
    let _ = done_tx.send(session.record(&stop_rx, &frames, &lost));
}

pub fn start_job(job: Job) -> Receiver<R<Recorder>> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || run(job, tx));
    rx
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(x: u32, y: u32, w: u32, h: u32) -> PxRect {
        PxRect { x, y, w, h }
    }
    fn m(x: u32, y: u32, w: u32, h: u32) -> MonRect {
        MonRect { x, y, w, h }
    }

    #[test]
    fn crop_box_rules() {
        let mon = m(0, 0, 1920, 1080);
        // 801 x 601 floors to 800 x 600.
        assert_eq!(
            crop_box(r(100, 50, 801, 601), mon),
            Some([100, 50, 900, 650])
        );
        // Second monitor: offsets are relative to it.
        assert_eq!(
            crop_box(r(2020, 50, 800, 600), m(1920, 0, 1920, 1080)),
            Some([100, 50, 900, 650])
        );
        assert_eq!(crop_box(r(0, 0, 1920, 1080), mon), Some([0, 0, 1920, 1080]));
        assert_eq!(crop_box(r(0, 0, 1, 1), mon), None);
        assert_eq!(crop_box(r(1900, 0, 100, 100), mon), None);
    }

    #[test]
    fn monitor_rect_rules() {
        // The stitched image starts at the desktop origin (here a monitor to the left of the primary).
        assert_eq!(
            monitor_rect(m(0, 0, 1920, 1080), (-1920, 0)),
            Some([-1920, 0, 0, 1080])
        );
        assert_eq!(
            monitor_rect(m(1920, 0, 1920, 1080), (-1920, 0)),
            Some([0, 0, 1920, 1080])
        );
        assert_eq!(monitor_rect(m(0, 5, 10, 10), (0, -3)), Some([0, 2, 10, 12]));
        assert_eq!(monitor_rect(m(i32::MAX as u32, 0, 10, 10), (1, 0)), None);
        assert_eq!(monitor_rect(m(u32::MAX, 0, 10, 10), (0, 0)), None);
        assert_eq!(monitor_rect(m(0, 0, 10, 10), (i32::MAX, 0)), None);
        assert_eq!(mid(-1920, 0), Some(-960));
        assert_eq!(mid(i32::MIN, i32::MAX), Some(0));
        // Two monitors of the same size side by side: only the second has the rect of the second.
        let (a, b) = ([0, 0, 1920, 1080], [1920, 0, 3840, 1080]);
        let want = monitor_rect(m(1920, 0, 1920, 1080), (0, 0)).unwrap();
        assert!(same_rect(want, b) && !same_rect(want, a));
    }

    #[test]
    fn due_rules() {
        assert!(due(0, None, true) && !due(0, None, false));
        assert!(!due(329_999, Some(0), true) && due(330_000, Some(0), true));
        // Nothing new: only the 1 s repeat.
        assert!(!due(9_999_999, Some(0), false) && due(10_000_000, Some(0), false));
        // The clock never runs backwards, but if it did nothing is written.
        assert!(!due(5, Some(1_000_000), true) && !due(5, Some(1_000_000), false));
    }

    #[test]
    fn hns_rules() {
        assert_eq!(hns(10_000_000, 10_000_000), 10_000_000);
        assert_eq!(hns(3_000_000, 3_000_000), 10_000_000);
        assert_eq!(hns(10i64.pow(15), 10_000_000), 10i64.pow(15));
        assert_eq!(hns(5, 0), 50_000_000, "freq 0 does not panic");
        assert_eq!(hns(i64::MAX, 1), i64::MAX, "saturates");
    }

    #[test]
    fn stamp_rules() {
        assert_eq!(stamp(500, Some(100), 900), 500, "inside");
        assert_eq!(stamp(50, Some(100), 900), 101, "not before the last frame");
        assert_eq!(stamp(5_000, Some(100), 900), 900, "not after now");
        assert_eq!(stamp(-5, None, 900), 0, "the first frame");
        assert_eq!(
            stamp(500, Some(100), 50),
            50,
            "the clock ran back: no panic"
        );
    }

    #[test]
    fn mix_saturates() {
        let (mut a, mut b) = (vec![30_000, -30_000, 100, 0], vec![10_000, -10_000, -50, 0]);
        let out = mix(&mut [&mut a, &mut b], 1).unwrap();
        assert_eq!(out, [32_767, -32_768, 50, 0]);
        assert!(a.is_empty() && b.is_empty(), "both lanes drained by n");
        // One lane passes through; the piece is at most CHUNK frames per call.
        let mut one = vec![7i16; 2 * (CHUNK + 10)];
        assert_eq!(mix(&mut [&mut one], 1).unwrap().len(), 2 * CHUNK);
        assert_eq!(one.len(), 20);
        // The shortest lane decides; under `min` nothing is taken.
        let (mut a, mut b) = (vec![1i16; 2 * CHUNK], vec![1i16; 2 * (CHUNK - 1)]);
        assert_eq!(mix(&mut [&mut a, &mut b], CHUNK), None);
        assert_eq!(
            (a.len(), b.len()),
            (2 * CHUNK, 2 * (CHUNK - 1)),
            "untouched"
        );
        assert_eq!(
            mix(&mut [&mut a, &mut b], 1).unwrap().len(),
            2 * (CHUNK - 1)
        );
        assert_eq!(mix(&mut [], 1), None);
    }

    #[test]
    fn place_rules() {
        let pcm: Vec<i16> = (1..=2 * 4_800).map(|x| (x % 100) as i16 + 1).collect();
        // A gap over SLACK is padded exactly.
        let mut l = Vec::new();
        place(&mut l, 0, Some(2_000), Some(&pcm), 4_800);
        assert_eq!(l.len(), 2 * (2_000 + 4_800));
        assert!(l[..4_000].iter().all(|&s| s == 0) && l[4_000..] == pcm[..]);
        // Jitter up to SLACK appends.
        let mut l = Vec::new();
        place(&mut l, 0, Some(500), Some(&pcm), 4_800);
        assert_eq!(l.len(), 2 * 4_800);
        // An overlap over SLACK skips the start of the packet.
        let mut l = vec![0i16; 2 * 10_000];
        place(&mut l, 0, Some(8_000), Some(&pcm), 4_800);
        assert_eq!(l.len(), 2 * (10_000 + 2_800));
        assert_eq!(l[2 * 10_000..], pcm[2 * 2_000..]);
        // A packet that lies entirely before what was written adds nothing.
        let mut l = vec![0i16; 2 * 10_000];
        place(&mut l, 0, Some(1_000), Some(&pcm), 4_800);
        assert_eq!(l.len(), 2 * 10_000);
        // Before the lane's start (written > 0): only the part after it is kept.
        let mut l = Vec::new();
        place(&mut l, 20_000, Some(18_000), Some(&pcm), 4_800);
        assert_eq!(l.len(), 2 * 2_800);
        // No usable time: it follows.
        let mut l = vec![0i16; 2 * 100];
        place(&mut l, 0, None, Some(&pcm), 4_800);
        assert_eq!(l.len(), 2 * 4_900);
        // Silent: zeros.
        let mut l = Vec::new();
        place(&mut l, 0, Some(0), None, 4_800);
        assert!(l.len() == 2 * 4_800 && l.iter().all(|&s| s == 0));
    }

    #[test]
    fn fill_rules() {
        let mut l = vec![5i16; 2 * 100];
        fill(&mut l, 0, 50);
        assert_eq!(l.len(), 2 * 100, "never shrinks");
        fill(&mut l, 0, 300);
        assert_eq!(l.len(), 2 * 300);
        assert!(l[200..].iter().all(|&s| s == 0));
        // Silent for longer than QUIET: filled to now - QUIET (here 2 s - 100 ms = 91 200 frames).
        let mut l = Vec::new();
        idle_fill(&mut l, 0, 20_000_000, 0);
        assert_eq!(l.len(), 2 * 91_200);
        // Delivered within QUIET (or exactly QUIET ago): not filled.
        let mut l = Vec::new();
        idle_fill(&mut l, 0, 20_000_000, 19_000_000);
        idle_fill(&mut l, 0, 20_000_000, 19_000_001);
        assert!(l.is_empty());
        // A source that delivered 150 ms ago is quiet: filled to its `now - QUIET`, not to now.
        idle_fill(&mut l, 0, 20_000_000, 18_500_000);
        assert_eq!(l.len(), 2 * 91_200);
    }

    #[test]
    fn end_lane_rules() {
        let mut short = vec![1i16; 2 * 100];
        end_lane(&mut short, 0, 1_000);
        assert_eq!(short.len(), 2 * 1_000);
        let mut long = vec![1i16; 2 * 5_000];
        end_lane(&mut long, 1_000, 3_000);
        assert_eq!(long.len(), 2 * 2_000, "covers [written, end)");
        // One frame recorded: the video ends FRAME after it, 33.3 ms = 1 599 audio frames (frame_at floors).
        let mut one = Vec::new();
        end_lane(&mut one, 0, frame_at(FRAME));
        assert_eq!(one.len() / 2, 1_599);
        let mut behind = vec![1i16; 2 * 10];
        end_lane(&mut behind, 500, 100);
        assert!(behind.is_empty(), "the end is before what was written");
    }

    #[test]
    fn lanes_stay_bounded() {
        // A packet stamped absurdly far ahead is clamped to the clock, so the lane is at most the clock's span.
        let now_f = MAX_GAP;
        let at = packet_frame(Some(i64::MAX / 2), 0, now_f);
        assert_eq!(at, Some(now_f));
        assert_eq!(packet_frame(Some(5_000_000), 0, now_f), Some(24_000));
        assert_eq!(packet_frame(None, 0, now_f), None);
        let mut lane = Vec::new();
        place(&mut lane, 0, at, None, 4_800);
        assert!(frames_in(&lane) <= MAX_GAP + 4_800);
        // A packet without a time is dropped once the lane reaches past the clock (by more than SLACK).
        assert!(follows(now_f + SLACK, now_f) && !follows(now_f + SLACK + 1, now_f));
        assert!(
            !follows(frames_in(&lane) + 4_800 + SLACK, now_f),
            "a faulty device cannot grow it"
        );
        // The end of a recording is guarded like the loop: an end 11 s past what was written is a stall.
        assert!(stalled(frame_at(110_000_000), 0) && !stalled(frame_at(100_000_000), 0));
        assert!(!stalled(MAX_GAP, 0) && stalled(MAX_GAP + 1, 0));
        assert!(!stalled(MAX_GAP + 5, 5));
    }

    #[test]
    fn timeline_math() {
        assert_eq!(frame_at(10_000_000), 48_000);
        assert_eq!(time_of(48_000), 10_000_000);
        assert_eq!(time_of(4_800), 1_000_000);
        // Chunk durations from absolute counts add up exactly.
        let total: i64 = (0..1_000)
            .map(|k| time_of((k + 1) * 4_800) - time_of(k * 4_800))
            .sum();
        assert_eq!(total, time_of(1_000 * 4_800));
        assert_eq!(frame_at(144_000_000_000), 691_200_000, "4 h, no overflow");
        assert_eq!(time_of(i64::MAX), i64::MAX, "saturates, no panic");
    }

    #[test]
    fn packet_rules() {
        assert!(packet_ok(480, 48_000, false, false));
        assert!(
            packet_ok(48_000, 48_000, false, false),
            "exactly the buffer"
        );
        assert!(
            !packet_ok(48_001, 48_000, false, false),
            "more than the buffer"
        );
        assert!(!packet_ok(480, 48_000, false, true), "data missing");
        assert!(
            packet_ok(480, 48_000, true, true),
            "silent data is never read"
        );
        assert!(
            !packet_ok(usize::MAX, usize::MAX, true, false),
            "n * 4 overflows"
        );
    }

    #[test]
    fn sound_err_rules() {
        assert_eq!(sound_err(E_ACCESSDENIED, true), MIC_OFF);
        assert_eq!(sound_err(HRESULT(0x8007_0490_u32 as i32), true), NO_MIC);
        assert_eq!(sound_err(HRESULT(0x8007_0490_u32 as i32), false), NO_OUTPUT);
        assert_eq!(sound_err(AUDCLNT_E_DEVICE_IN_USE, true), BUSY);
        assert_eq!(sound_err(AUDCLNT_E_DEVICE_IN_USE, false), BUSY);
        // The output has no privacy switch: access denied is a plain failure there.
        assert_eq!(
            sound_err(E_ACCESSDENIED, false),
            "Recording failed (Windows 0x80070005)"
        );
        assert_eq!(
            sound_err(HRESULT(0x8889_0004_u32 as i32), true),
            "Recording failed (Windows 0x88890004)"
        );
    }

    #[test]
    fn note_rules() {
        assert_eq!(with_note("Saved a.mp4".into(), false), "Saved a.mp4");
        assert_eq!(
            with_note("Saved a.mp4".into(), true),
            format!("Saved a.mp4{LOST_NOTE}")
        );
        assert!(LOST_NOTE.starts_with(" (") && LOST_NOTE.ends_with(')'));
    }

    #[test]
    fn bitrate_rules() {
        assert_eq!(bitrate(640, 360), 1_000_000);
        assert_eq!(bitrate(1920, 1080), 6_220_800);
        assert_eq!(bitrate(4096, 2304), 28_311_552);
    }

    #[test]
    fn hd_rule() {
        assert!(!is_hd(719) && is_hd(720) && is_hd(1080) && !is_hd(360));
    }

    #[test]
    fn min_size_rules() {
        assert!(big_enough(64, 64) && big_enough(1920, 1080) && big_enough(64, 4096));
        assert!(!big_enough(62, 64) && !big_enough(64, 62) && !big_enough(48, 48));
        assert!(!big_enough(20, 20) && !big_enough(2, 2) && !big_enough(0, 100));
    }

    #[test]
    fn encoder_size_rules() {
        assert!(fits_encoder(4096, 2304));
        assert!(!fits_encoder(4097, 100));
        assert!(!fits_encoder(5120, 1440));
        assert!(fits_encoder(1440, 2560));
        assert!(fits_encoder(2160, 3840));
        assert!(!fits_encoder(4096, 2320));
        assert!(fits_encoder(2, 2));
    }

    #[test]
    fn output_rules() {
        let d = std::env::temp_dir().join(format!("snipfast-winrec-out-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let f = d.join("a.mp4");
        assert_eq!(output(&f, false), Ok(MF_OPENMODE_FAIL_IF_EXIST));
        assert_eq!(output(&f, true), Ok(MF_OPENMODE_FAIL_IF_EXIST));
        std::fs::write(&f, b"x").unwrap();
        assert_eq!(output(&f, false), Ok(MF_OPENMODE_RESET_IF_EXIST));
        assert_eq!(output(&f, true), Ok(MF_OPENMODE_FAIL_IF_EXIST));
        assert_eq!(output(&d, false), Err(NOT_FILE.to_string()));
        assert_eq!(output(&d.join("a.mp4:s"), false), Err(COLON.to_string()));
        std::fs::remove_dir_all(&d).unwrap();
    }

    // ---- real screen and encoder: run with `cargo test winrec -- --ignored --test-threads=1` -----------------------
    // They capture monitor 0 for a moment. What is recorded exists only in an MP4 in a temp folder; `Tmp` deletes that
    // folder when the test ends, also when an assert fails. The CI runner is a server SKU without a desktop, so none of
    // them run by default.

    fn init() {
        static START: Once = Once::new();
        START.call_once(crate::platform::startup); // DPI awareness and DLL directories, as in main
    }

    /// A temp folder that is removed when this drops (declare it first in a test, so it drops last).
    struct Tmp(PathBuf);

    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn temp(tag: &str) -> Tmp {
        let d = std::env::temp_dir().join(format!("snipfast-winrec-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Tmp(d)
    }

    /// Monitor 0 as xcap sees it: (desktop x, desktop y, w, h).
    fn monitor0() -> (i32, i32, u32, u32) {
        let all = xcap::Monitor::all().unwrap();
        let mon = &all[0];
        (
            mon.x().unwrap(),
            mon.y().unwrap(),
            mon.width().unwrap(),
            mon.height().unwrap(),
        )
    }

    fn job(path: &Path, cursor: bool, appended: bool, cancel: bool) -> Job {
        let (x, y, w, h) = monitor0();
        Job {
            rect: r(100, 100, 320, 240),
            mon: m(0, 0, w, h),
            path: path.to_path_buf(),
            appended,
            audio: crate::record::Audio::default(),
            cursor,
            cancel: Arc::new(AtomicBool::new(cancel)),
            origin: (x, y),
        }
    }

    fn wait_end(rec: &mut Recorder) -> Option<R<()>> {
        let t = Instant::now();
        while t.elapsed() < FINISH_WAIT + Duration::from_secs(2) {
            if let Some(e) = rec.poll() {
                return Some(e);
            }
            thread::sleep(Duration::from_millis(20));
        }
        None
    }

    /// Records `secs` seconds and returns the file's bytes; a refusal at Start is the `Err`.
    fn record_for(secs: u64, cursor: bool, tag: &str, audio: Audio) -> R<Vec<u8>> {
        init();
        let d = temp(tag);
        let f = d.0.join("t.mp4");
        let mut j = job(&f, cursor, false, false);
        j.audio = audio;
        let rx = start_job(j);
        let mut rec = rx.recv_timeout(Duration::from_secs(15)).unwrap()?;
        let t = Instant::now();
        while rec.bytes() == 0 && t.elapsed() < Duration::from_secs(5) {
            thread::sleep(Duration::from_millis(20));
        }
        assert!(rec.bytes() > 0, "no frame within 5 s");
        thread::sleep(Duration::from_secs(secs));
        rec.stop();
        assert_eq!(wait_end(&mut rec), Some(Ok(())));
        let b = std::fs::read(&f).unwrap();
        assert_eq!(&b[4..8], b"ftyp");
        assert!(b.windows(4).any(|w| w == b"moof"), "not fragmented");
        drop(rec);
        Ok(b)
    }

    fn has(b: &[u8], tag: &[u8; 4]) -> bool {
        b.windows(4).any(|w| w == tag)
    }

    #[test]
    #[ignore = "records the real screen"]
    fn records_two_seconds() {
        let b = record_for(2, true, "two", Audio::default()).unwrap();
        assert!(!has(&b, b"mp4a"), "no sound was asked for");
    }

    #[test]
    #[ignore = "records the real screen"]
    fn cursor_off_records() {
        record_for(1, false, "nocur", Audio::default()).unwrap();
    }

    /// Opt-in: records the real screen and whatever this PC plays during 5 s (nothing is played by the test). The check
    /// comes before any setup, so a plain `--ignored` run touches no audio device: the test passes silently (without
    /// testing anything) unless SNIPFAST_RUN_SOUND_TEST=1 is set.
    #[test]
    #[ignore = "records the real screen and the system sound; needs SNIPFAST_RUN_SOUND_TEST=1"]
    fn records_with_system_sound() {
        if std::env::var("SNIPFAST_RUN_SOUND_TEST").as_deref() != Ok("1") {
            return;
        }
        let audio = Audio {
            mic: false,
            sys: true,
        };
        let b = record_for(5, true, "sys", audio).unwrap();
        assert!(has(&b, b"mp4a"), "no AAC track");
        let secs = mvhd_seconds(&b);
        assert!((5.0..6.0).contains(&secs), "duration {secs}");
    }

    /// Opt-in: opens the real microphone for 2 s. A PC without one, or with access off, refuses with its text. Passes
    /// silently (without testing anything) unless SNIPFAST_RUN_MIC_TEST=1 is set.
    #[test]
    #[ignore = "opens the microphone; needs SNIPFAST_RUN_MIC_TEST=1"]
    fn records_microphone_when_asked() {
        if std::env::var("SNIPFAST_RUN_MIC_TEST").as_deref() != Ok("1") {
            return;
        }
        let audio = Audio {
            mic: true,
            sys: false,
        };
        match record_for(2, true, "mic", audio) {
            Ok(b) => assert!(has(&b, b"mp4a"), "no AAC track"),
            Err(e) => assert!(e == NO_MIC || e == MIC_OFF, "{e}"),
        }
    }

    #[test]
    #[ignore = "uses the real screen's monitor list and Media Foundation"]
    fn appended_existing_is_refused() {
        init();
        let d = temp("exists");
        let f = d.0.join("t.mp4");
        std::fs::write(&f, b"keep").unwrap();
        let rx = start_job(job(&f, true, true, false));
        let res = rx.recv_timeout(Duration::from_secs(15)).unwrap();
        assert_eq!(res.err().as_deref(), Some(EXISTS));
        assert_eq!(std::fs::read(&f).unwrap(), b"keep");
    }

    #[test]
    #[ignore = "uses the real screen's monitor list and Direct3D"]
    fn cancel_before_start_leaves_no_file() {
        init();
        let d = temp("cancel");
        let f = d.0.join("t.mp4");
        let rx = start_job(job(&f, true, false, true));
        let res = rx.recv_timeout(Duration::from_secs(15)).unwrap();
        assert_eq!(res.err().as_deref(), Some(crate::record::CANCELLED));
        assert!(!f.exists());
    }

    /// The bar's cancel while it says Starting can arrive after the first frame: no file is kept.
    #[test]
    #[ignore = "records the real screen"]
    fn cancel_after_start_leaves_no_file() {
        init();
        let d = temp("cancel-after");
        let f = d.0.join("t.mp4");
        let j = job(&f, true, false, false);
        let cancel = j.cancel.clone();
        let rx = start_job(j);
        let mut rec = rx.recv_timeout(Duration::from_secs(15)).unwrap().unwrap();
        let t = Instant::now();
        while rec.bytes() == 0 && t.elapsed() < Duration::from_secs(5) {
            thread::sleep(Duration::from_millis(20));
        }
        assert!(rec.bytes() > 0, "no frame within 5 s");
        cancel.store(true, SeqCst);
        rec.stop();
        assert_eq!(
            wait_end(&mut rec),
            Some(Err(crate::record::CANCELLED.to_string()))
        );
        assert!(!f.exists(), "a cancelled recording left a file");
    }

    /// Duration in seconds from the mvhd box (version 0 or 1).
    fn mvhd_seconds(b: &[u8]) -> f64 {
        let i = b.windows(4).position(|w| w == b"mvhd").expect("no mvhd") + 4;
        let u32at = |o: usize| f64::from(u32::from_be_bytes(b[o..o + 4].try_into().unwrap()));
        if b[i] == 0 {
            u32at(i + 16) / u32at(i + 12)
        } else {
            let hi = u64::from_be_bytes(b[i + 24..i + 32].try_into().unwrap());
            hi as f64 / u32at(i + 20)
        }
    }

    /// No device, no capture: the real order of a still screen with sound (video at 0 to 4 s, audio every 100 ms to 5 s,
    /// silence). The AAC stream must not block the writer (Media Foundation may hold audio back until video catches up).
    /// If this times out: set MF_SINK_WRITER_DISABLE_THROTTLING to 1 on the attributes in `build` and run it once more.
    #[test]
    #[ignore = "uses Media Foundation, the GPU encoder and the AAC encoder"]
    fn writer_takes_aac() {
        init();
        let d = temp("aac");
        let f = d.0.join("a.mp4");
        let path = f.clone();
        let (tx, rx) = mpsc::channel();
        thread::spawn(move || {
            let run = || -> R<()> {
                let l = load()?;
                let (dev, ctx, _) = device(&l)?;
                let tex = staging(&l, &dev, 64, 64)?;
                let wr = open_writer(&l, &path, MF_OPENMODE_FAIL_IF_EXIST, 64, 64, true)?;
                let silence = vec![0i16; 2 * CHUNK];
                for i in 0..50i64 {
                    if i % 10 == 0 {
                        write(&l, &ctx, &tex, &wr, (64, 64), i * 1_000_000)?;
                    }
                    write_audio(&l, &wr, &silence, i * 1_000_000, 1_000_000)?;
                }
                finalize(&l, &wr)
            };
            let _ = tx.send(run());
        });
        let done = rx.recv_timeout(Duration::from_secs(20));
        assert_eq!(done, Ok(Ok(())), "the writer hung or failed");
        let b = std::fs::read(&f).unwrap();
        assert!(has(&b, b"mp4a"), "no AAC track");
        assert_eq!(b.windows(4).filter(|w| w == b"trak").count(), 2);
        let secs = mvhd_seconds(&b);
        assert!((5.0..5.1).contains(&secs), "duration {secs}");
    }

    /// No capture: a still screen is four frames over three seconds. Media Foundation must fill the gaps itself.
    #[test]
    #[ignore = "uses Media Foundation and the GPU encoder"]
    fn writer_fills_still_gaps() {
        init();
        let d = temp("gaps");
        let f = d.0.join("g.mp4");
        let l = load().unwrap();
        let (dev, ctx, _) = device(&l).unwrap();
        let tex = staging(&l, &dev, 64, 64).unwrap();
        let wr = open_writer(&l, &f, MF_OPENMODE_FAIL_IF_EXIST, 64, 64, false).unwrap();
        for s in 0..=3 {
            write(&l, &ctx, &tex, &wr, (64, 64), s * 10_000_000).unwrap();
        }
        finalize(&l, &wr).unwrap();
        drop(wr);
        let secs = mvhd_seconds(&std::fs::read(&f).unwrap());
        assert!((3.0..3.1).contains(&secs), "duration {secs}");
    }

    /// A writer that was opened and then given up: the file this call made must be gone (the byte stream is released
    /// first). If Media Foundation still held the file, remove_file would fail and an empty file would be left.
    #[test]
    #[ignore = "uses Media Foundation"]
    fn discard_removes_the_new_file() {
        init();
        let d = temp("discard");
        let f = d.0.join("d.mp4");
        let l = load().unwrap();
        let wr = open_writer(&l, &f, MF_OPENMODE_FAIL_IF_EXIST, 64, 64, false).unwrap();
        assert!(f.exists());
        discard(wr, &f);
        assert!(!f.exists(), "the file is still there");
    }

    /// The no-frame end of `record`: Finalize without samples (its result does not matter), release, remove.
    #[test]
    #[ignore = "uses Media Foundation"]
    fn finalize_without_samples_then_remove() {
        init();
        let d = temp("nosamples");
        let f = d.0.join("n.mp4");
        let l = load().unwrap();
        let wr = open_writer(&l, &f, MF_OPENMODE_FAIL_IF_EXIST, 64, 64, false).unwrap();
        let _ = finalize(&l, &wr);
        drop(wr);
        std::fs::remove_file(&f).expect("Media Foundation still holds the file");
        assert!(!f.exists());
    }

    // ---- the handle, with hand-made channels (no Media Foundation) -----------------------------------------------

    fn handle(path: PathBuf) -> (Recorder, Sender<R<()>>, Arc<AtomicU64>, Receiver<()>) {
        let (stop_tx, stop_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();
        let frames = Arc::new(AtomicU64::new(0));
        let rec = Recorder {
            path,
            since: Instant::now(),
            stop: Some(stop_tx),
            done: done_rx,
            end: None,
            frames: frames.clone(),
            lost: Arc::new(AtomicBool::new(false)),
        };
        (rec, done_tx, frames, stop_rx)
    }

    #[test]
    fn poll_follows_the_worker() {
        let (mut rec, done_tx, _, stop_rx) = handle(PathBuf::from("none.mp4"));
        assert_eq!(rec.poll(), None, "worker still running");
        assert!(matches!(stop_rx.try_recv(), Err(TryRecvError::Empty)));
        rec.stop();
        assert!(matches!(
            stop_rx.try_recv(),
            Err(TryRecvError::Disconnected)
        ));
        drop(done_tx); // the worker is gone without a result
        assert_eq!(rec.poll(), Some(Err(UNEXPECTED.to_string())));
        assert_eq!(rec.poll(), Some(Err(UNEXPECTED.to_string())), "kept");
        let (mut rec, done_tx, _, _) = handle(PathBuf::from("none.mp4"));
        done_tx.send(Ok(())).unwrap();
        assert_eq!(rec.poll(), Some(Ok(())));
    }

    #[test]
    fn kill_makes_drop_return_at_once() {
        let (mut rec, done_tx, _, _) = handle(PathBuf::from("none.mp4"));
        rec.kill();
        assert_eq!(rec.poll(), Some(Err(GAVE_UP.to_string())));
        let t = Instant::now();
        drop(rec); // the worker (done_tx) is still alive: Drop must not wait for it
        assert!(
            t.elapsed() < Duration::from_millis(100),
            "{:?}",
            t.elapsed()
        );
        drop(done_tx);
    }

    #[test]
    fn bytes_is_zero_until_a_frame_was_written() {
        let d = temp("bytes");
        let f = d.0.join("b.mp4");
        std::fs::write(&f, b"abcde").unwrap();
        let (rec, done_tx, frames, _) = handle(f.clone());
        drop(done_tx);
        assert_eq!(rec.bytes(), 0, "a file exists but no frame was written");
        frames.store(1, Relaxed);
        assert_eq!(rec.bytes(), 5);
        std::fs::write(&f, b"").unwrap();
        assert_eq!(rec.bytes(), 1, "at least 1 once a frame was written");
        std::fs::remove_file(&f).unwrap();
        assert_eq!(rec.bytes(), 0, "the file is gone");
    }
}
