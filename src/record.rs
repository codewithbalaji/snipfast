//! Screen and region recording: the bar (this file, shared) and the recorder behind it. On Windows that recorder
//! lives in src/winrec.rs (in-process). The rest of this doc and everything marked Linux is the Linux recorder (M6): the
//! system `gst-launch-1.0` runs as a hardened child (same pattern as the
//! M5 tesseract call): SnipFast does the ScreenCast portal itself, hands the child the PipeWire remote on stdin and the
//! MP4 file on stdout, and never links GStreamer. A recorder thread spawns the child under `setpriv --pdeathsig INT`
//! and parks, so any end of SnipFast (even SIGKILL) makes the kernel SIGINT the child, which then finishes the file.
//! The output path, restore token and node id are never logged (S15) and the path never reaches GStreamer (S13).
#[cfg(target_os = "linux")]
use crate::child;
#[cfg(target_os = "linux")]
use crate::daemon::{private_dir, valid_token};
use crate::recbar::{self, Geo};
use crate::shot::{MonRect, PxRect};
use crate::ui;
#[cfg(windows)]
use crate::winrec::{Recorder, start_job};
use eframe::egui::{self, ViewportCommand as VC};
#[cfg(target_os = "linux")]
use std::ffi::OsString;
use std::fs;
#[cfg(target_os = "linux")]
use std::fs::{File, OpenOptions};
#[cfg(target_os = "linux")]
use std::io;
#[cfg(target_os = "linux")]
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
#[cfg(target_os = "linux")]
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, mpsc};
#[cfg(target_os = "linux")]
use std::thread;
use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
const NO_X264: &str =
    "Recording needs the x264 encoder: sudo apt install gstreamer1.0-plugins-ugly";
/// Measured cheapest (build-m6.md): ultrafast on one thread, about a quarter of the encoder CPU of veryfast on two.
/// S2 (pending): `superfast` is variant D if the scrolling-text recording shows blocking.
#[cfg(target_os = "linux")]
const ENCODER: &str = "x264enc speed-preset=ultrafast tune=zerolatency threads=1 key-int-max=60 pass=qual quantizer=21";
// The Wayland source head, one piece per S2 variant so the winner is a one-line switch. Now variant B: exactly what
// GNOME's own recorder does (no videorate; mutter itself sends at most 30 fps), a plain queue before the encoder.
// A (old M6): PW_PROPS without do-timestamp/resend-last, PW_RATE = "video/x-raw ! videorate drop-only=true max-rate=30"
// (and add `videorate` to the element check), PW_CONVERT = "videoconvert". B2: QUEUE = "queue max-size-buffers=2
// leaky=downstream". C: add `always-copy=true` to PW_PROPS.
#[cfg(target_os = "linux")]
const PW_PROPS: &str = "do-timestamp=true resend-last=true keepalive-time=1000 on-disconnect=eos";
#[cfg(target_os = "linux")]
const PW_RATE: &str = "video/x-raw,max-framerate=30/1";
#[cfg(target_os = "linux")]
const PW_CONVERT: &str = "videoconvert chroma-mode=none dither=none matrix-mode=output-only";
#[cfg(target_os = "linux")]
const QUEUE: &str = "queue";
#[cfg(target_os = "linux")]
const INSTALL: &str = "Recording needs: sudo apt install gstreamer1.0-tools gstreamer1.0-pipewire gstreamer1.0-plugins-good gstreamer1.0-plugins-bad gstreamer1.0-plugins-ugly";
pub const CANCELLED: &str = "Recording cancelled";
#[cfg(target_os = "linux")]
const NO_RUNTIME: &str =
    "Sound needs XDG_RUNTIME_DIR to be a private folder owned by you (mode 0700)";
#[cfg(target_os = "linux")]
const MISMATCH: &str = "Share the screen that has the selected area, then try again";
/// `gst-inspect-1.0` without arguments prints about 67 KB.
#[cfg(target_os = "linux")]
const LISTING_MAX: usize = 256 << 10;
#[cfg(target_os = "linux")]
const LISTING_TIMEOUT: Duration = Duration::from_secs(5);
/// Stop stays disabled until the file has its first byte or this long has passed: a SIGINT before the pipeline
/// runs makes gst-launch exit 2 with an empty file (spike).
const STOP_AFTER: Duration = Duration::from_secs(1);
/// Still 0 bytes this long after the start: no video is coming (a missing PipeWire remote hangs silently).
const NO_VIDEO_AFTER: Duration = Duration::from_secs(5);
pub(crate) const FINISH_WAIT: Duration = Duration::from_secs(5);
#[cfg(target_os = "linux")]
const TOKEN_MAX: u64 = 4096;
/// Backstop if SnipFast dies: pipewiresrc counts source buffers (about 4 h at 60 Hz, longer on a still screen), ximagesrc
/// is 4 h at 30 fps. The live limit is `MAX_RECORDING`.
const MAX_RECORDING: Duration = Duration::from_secs(4 * 3600);
#[cfg(target_os = "linux")]
const PW_BUFFERS: u32 = 864_000;
#[cfg(target_os = "linux")]
const X11_BUFFERS: u32 = 432_000;
/// pulsesrc buffers are `latency-time` long (set to 10 ms below), so this is 4 h. The portal's session is the live
/// limit; this is the backstop that ends the audio branch (mp4mux only finishes when every pad has ended) if SnipFast dies.
/// The server may enlarge the segment (`actual-latency-time`, logged by the S3 probe): not verified, resize after S3.
#[cfg(target_os = "linux")]
const AUDIO_BUFFERS: u32 = 1_440_000;
/// Gap between the bar and the recorded area, in X px.
const BAR_GAP: u32 = 8;

/// What to record besides the screen. Both off by default, never remembered (consent is per recording).
#[derive(Clone, Copy, PartialEq, Default, Debug)]
pub struct Audio {
    pub mic: bool,
    pub sys: bool,
}

impl Audio {
    pub(crate) fn any(self) -> bool {
        self.mic || self.sys
    }
}

/// Where the frames come from. `Wayland.node` is filled in after the portal answers.
#[cfg(target_os = "linux")]
#[derive(Clone, Copy, PartialEq)]
pub enum Source {
    Wayland {
        node: u32,
    },
    X11,
    #[cfg(test)]
    Test,
}

#[cfg(target_os = "linux")]
impl Source {
    /// The one the running session needs.
    pub fn for_session() -> Self {
        if crate::platform::wayland() {
            Source::Wayland { node: 0 }
        } else {
            Source::X11
        }
    }

    fn element(self) -> &'static str {
        match self {
            Source::Wayland { .. } => "pipewiresrc",
            Source::X11 => "ximagesrc",
            #[cfg(test)]
            Source::Test => "videotestsrc",
        }
    }
}

// ---- pure helpers ----------------------------------------------------------------------------------------------

/// `gst-inspect-1.0` lists `<plugin>:  <element>: <description>`: only an exact element name counts, so the plugin
/// name `x264` is not the element `x264enc`.
#[cfg(target_os = "linux")]
fn has_element(listing: &str, name: &str) -> bool {
    listing.lines().any(|l| {
        l.split_once(':')
            .and_then(|(_, rest)| rest.trim_start().split(':').next())
            .is_some_and(|e| e == name)
    })
}

/// x264 and I420 need even sizes: floor to even, None below 2.
fn even(v: u32) -> Option<u32> {
    (v >= 2).then_some(v & !1)
}

/// `[left, top, right, bottom]` crop of `rect` out of a frame the size of `mon` (checked math, None if `rect` is not
/// inside `mon` or is under 2 px). The size is floored to even.
pub(crate) fn crop_for_stream(rect: PxRect, mon: MonRect) -> Option<[u32; 4]> {
    let (l, t) = (rect.x.checked_sub(mon.x)?, rect.y.checked_sub(mon.y)?);
    let (w, h) = (even(rect.w)?, even(rect.h)?);
    let r = mon.w.checked_sub(l.checked_add(w)?)?;
    let b = mon.h.checked_sub(t.checked_add(h)?)?;
    Some([l, t, r, b])
}

/// The audio chains (empty if both are off), each ending in `mux.`; they come before the video chain in the
/// gst-launch line and refer forward to `mux` and `mix`. pulsesrc takes the Settings defaults through fixed device
/// literals (S13): no device name from the user or the server reaches argv.
#[cfg(target_os = "linux")]
fn audio_branch(src: Source, a: Audio) -> String {
    const CONV: &str =
        "audio/x-raw ! queue ! audioconvert ! audioresample ! audio/x-raw,rate=48000,channels=2";
    const ENC: &str = "audioconvert ! voaacenc bitrate=128000 ! queue ! mux.";
    let one = |mic: bool| match src {
        #[cfg(test)]
        Source::Test => format!(
            "audiotestsrc is-live=true freq={} samplesperbuffer=480 num-buffers={AUDIO_BUFFERS}",
            if mic { 440 } else { 880 }
        ),
        _ => format!(
            "pulsesrc device=@DEFAULT_{}@ latency-time=10000 num-buffers={AUDIO_BUFFERS}",
            if mic { "SOURCE" } else { "MONITOR" }
        ),
    };
    match (a.mic, a.sys) {
        (false, false) => String::new(),
        (true, true) => format!(
            "{m} ! {CONV} ! mix. {s} ! {CONV} ! mix. audiomixer name=mix ! {ENC} ",
            m = one(true),
            s = one(false)
        ),
        (mic, _) => format!("{} ! {CONV} ! {ENC} ", one(mic)),
    }
}

/// Elements the pipeline needs, besides x264enc (own message) and `queue` (core GStreamer).
#[cfg(target_os = "linux")]
fn needed_elements(src: Source, a: Audio) -> Vec<&'static str> {
    let mut v = vec![
        src.element(),
        "videoconvert",
        "h264parse",
        "mp4mux",
        "fdsink",
    ];
    if matches!(src, Source::Wayland { .. }) {
        v.extend(["videoscale", "videocrop"]);
    }
    if a.any() {
        v.extend([
            match src {
                #[cfg(test)]
                Source::Test => "audiotestsrc",
                _ => "pulsesrc",
            },
            "audioconvert",
            "audioresample",
            "voaacenc",
        ]);
    }
    if a.mic && a.sys {
        v.push("audiomixer");
    }
    v
}

/// The gst-launch arguments after `-q -e`. Every token is a fixed word or a number we computed: no user string
/// (S13), none starts with `-`. None = degenerate area.
#[cfg(target_os = "linux")]
fn pipeline(
    src: Source,
    rect: PxRect,
    mon: MonRect,
    audio: Audio,
    cursor: bool,
) -> Option<Vec<String>> {
    let head = match src {
        // fd=0 is the portal's PipeWire remote. The caps right after the source keep DMA-BUF away from the CPU
        // elements. The frame is physical px like `mon` (the compositor-logical size from the portal is not used),
        // so the videoscale is a no-op unless the sizes differ.
        Source::Wayland { node } => {
            let [l, t, r, b] = crop_for_stream(rect, mon)?;
            format!(
                "pipewiresrc fd=0 path={node} {PW_PROPS} num-buffers={PW_BUFFERS} ! {PW_RATE} \
                 ! videoscale ! video/x-raw,width={},height={},pixel-aspect-ratio=1/1 \
                 ! videocrop left={l} top={t} right={r} bottom={b} \
                 ! {PW_CONVERT} ! video/x-raw,format=I420",
                mon.w, mon.h
            )
        }
        Source::X11 => {
            let (w, h) = (even(rect.w)?, even(rect.h)?);
            let (ex, ey) = (
                rect.x.checked_add(w)?.checked_sub(1)?,
                rect.y.checked_add(h)?.checked_sub(1)?,
            );
            // A literal chosen here: the setting never reaches the command line as text.
            let pointer = if cursor {
                "show-pointer=true"
            } else {
                "show-pointer=false"
            };
            format!(
                "ximagesrc startx={} starty={} endx={ex} endy={ey} use-damage=false {pointer} num-buffers={X11_BUFFERS} \
                 ! video/x-raw,framerate=30/1 ! videoconvert ! video/x-raw,format=I420",
                rect.x, rect.y
            )
        }
        #[cfg(test)]
        Source::Test => {
            "videotestsrc is-live=true ! video/x-raw,width=320,height=240,framerate=30/1 \
                         ! videoconvert ! video/x-raw,format=I420"
                .to_string()
        }
    };
    // mp4mux: a plain MP4 after a clean stop (moov last) needs a seekable output; the file on fd 1 is one. After a
    // SIGKILL it is still readable to the last fragment.
    // With audio the video chain ends in `mux.` and the muxer is a named chain of its own.
    let audio_chains = audio_branch(src, audio);
    let (join, mux) = if audio.any() {
        (" ! queue ! mux. ", "mp4mux name=mux")
    } else {
        (" ! ", "mp4mux")
    };
    let all = format!(
        "{audio_chains}{head} ! {QUEUE} ! {ENCODER} ! h264parse{join}{mux} fragment-duration=1000 fragment-mode=first-moov-then-finalise ! fdsink fd=1"
    );
    Some(all.split_whitespace().map(String::from).collect())
}

/// The portal reports the stream size in compositor-logical px, optional and rounded, so only the aspect ratio can
/// be compared with the monitor in screenshot px (1 % tolerance). `position_matches` adds the position.
#[cfg(target_os = "linux")]
fn aspect_matches(stream: (i32, i32), mon: MonRect) -> bool {
    let (sw, sh) = (i64::from(stream.0), i64::from(stream.1));
    let (mw, mh) = (i64::from(mon.w), i64::from(mon.h));
    if sw <= 0 || sh <= 0 || mw <= 0 || mh <= 0 {
        return false;
    }
    let close = |a: i64, b: i64| (a - b).abs() * 100 <= a.max(b);
    close(sw * mh, mw * sh)
}

/// Is the portal's stream the monitor we cut from?
#[cfg(target_os = "linux")]
#[derive(Clone, Copy, PartialEq, Debug)]
enum Shared {
    Yes,
    /// No position from the portal, and another monitor has the same aspect: cannot tell.
    Ambiguous,
    No,
}

/// `pos` and `size` are the stream's compositor-logical position and size; `mon` and `all` are RandR rects in X px.
/// The aspect must match. With a position, `mon` (relative to the top-left of all monitors) divided by the single
/// scale `mon.w / size.w` must land within 2 px of it; a mixed-scale layout can fail that check, which refuses (fails
/// closed), and a logical origin that is not the top-left corner is not verified either. Without a position only the
/// aspect is known: that is `Yes` only if no other monitor has the same aspect.
#[cfg(target_os = "linux")]
fn position_matches(
    pos: Option<(i32, i32)>,
    size: (i32, i32),
    mon: MonRect,
    all: &[MonRect],
) -> Shared {
    if !aspect_matches(size, mon) {
        return Shared::No;
    }
    let Some((px, py)) = pos else {
        let twin = all.iter().any(|m| *m != mon && aspect_matches(size, *m));
        return if twin { Shared::Ambiguous } else { Shared::Yes };
    };
    let scale = f64::from(mon.w) / f64::from(size.0); // aspect_matches ruled out size <= 0
    let origin = |f: fn(&MonRect) -> u32, own: u32| all.iter().map(f).min().unwrap_or(own);
    let near = |phys: u32, org: u32, p: i32| {
        ((f64::from(phys) - f64::from(org)) / scale - f64::from(p)).abs() <= 2.0
    };
    let (ox, oy) = (origin(|m| m.x, mon.x), origin(|m| m.y, mon.y));
    if near(mon.x, ox, px) && near(mon.y, oy, py) {
        Shared::Yes
    } else {
        Shared::No
    }
}

#[cfg(target_os = "linux")]
#[derive(Clone, Copy, PartialEq, Debug)]
enum Next {
    /// Record and keep the restore token.
    Store,
    /// Record, but never store the token (the grant may be for the other monitor).
    RecordUnstored,
    /// The token was used and cannot be trusted: delete it and ask again without it.
    AskAgain,
    Refuse,
}

#[cfg(target_os = "linux")]
fn next_step(check: Shared, token_used: bool) -> Next {
    match (check, token_used) {
        (Shared::Yes, _) => Next::Store,
        (Shared::Ambiguous, true) => Next::AskAgain,
        (Shared::Ambiguous, false) => Next::RecordUnstored,
        (Shared::No, _) => Next::Refuse,
    }
}

/// Where the floating bar goes: top-left in X px and whether it ends up inside the recorded area (so it is in the
/// video). Centred on the area, `BAR_GAP` above it if that fits on the monitor, else below, else inside its top
/// edge; always clamped to the monitor. Checked in u64, so no overflow at the u32 edge. The caller divides by the
/// pixels-per-point for `OuterPosition`.
pub fn bar_place(area: PxRect, mon: MonRect, bar: (u32, u32)) -> (u32, u32, bool) {
    let u = |v: u32| u64::from(v);
    let (bw, bh, gap) = (u(bar.0), u(bar.1), u64::from(BAR_GAP));
    let (mx, my, mr, mb) = (u(mon.x), u(mon.y), u(mon.x) + u(mon.w), u(mon.y) + u(mon.h));
    let fit = |v: u64, lo: u64, hi: u64, len: u64| v.min(hi.saturating_sub(len)).max(lo);
    let x = fit(
        (u(area.x) + u(area.w) / 2).saturating_sub(bw / 2),
        mx,
        mr,
        bw,
    );
    let above = u(area.y).checked_sub(bh + gap).filter(|y| *y >= my);
    let below = Some(u(area.y) + u(area.h) + gap).filter(|y| y + bh <= mb);
    let (y, in_video) = match above.or(below) {
        Some(y) => (y, false),
        None => (fit(u(area.y), my, mb, bh), true),
    };
    let px = |v: u64| u32::try_from(v).unwrap_or(u32::MAX);
    (px(x), px(y), in_video)
}

/// The child's only environment variable when audio is on: libpulse finds `pulse/native` through it. Absolute, a
/// directory, ours and closed to group and others, else None (the caller refuses audio). Same rule as the daemon's
/// private `runtime_dir_ok`.
#[cfg(target_os = "linux")]
fn audio_env(rt: Option<OsString>, uid: u32) -> Option<(&'static str, OsString)> {
    rt.filter(|d| {
        let d = Path::new(d);
        d.is_absolute()
            && fs::metadata(d).is_ok_and(|m| m.is_dir() && m.uid() == uid && m.mode() & 0o077 == 0)
    })
    .map(|d| ("XDG_RUNTIME_DIR", d))
}

/// ".mp4" is appended unless the extension is already mp4 (any case); the bool says it was. An appended name that
/// exists is refused: the save dialog confirmed an overwrite of the name the user typed, not of this one (S8).
fn video_path(p: PathBuf) -> Result<(PathBuf, bool), String> {
    let is_mp4 = p
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("mp4"));
    if is_mp4 {
        return Ok((p, false));
    }
    let mut s = p.into_os_string();
    s.push(".mp4");
    let p = PathBuf::from(s);
    if fs::symlink_metadata(&p).is_ok() {
        return Err("A file with that name plus .mp4 already exists; choose another name".into());
    }
    Ok((p, true))
}

fn fmt_elapsed(d: Duration) -> String {
    let s = d.as_secs();
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{:02}:{:02}", s / 60, s % 60)
    }
}

/// X11 child environment: DISPLAY, and the auth file (XAUTHORITY if absolute, else HOME for `~/.Xauthority`).
#[cfg(target_os = "linux")]
fn x11_env(
    display: Option<OsString>,
    xauth: Option<OsString>,
    home: Option<OsString>,
) -> Vec<(&'static str, OsString)> {
    let abs = |v: Option<OsString>| v.filter(|v| Path::new(v).is_absolute());
    let mut env: Vec<_> = display.map(|d| ("DISPLAY", d)).into_iter().collect();
    match (abs(xauth), abs(home)) {
        (Some(x), _) => env.push(("XAUTHORITY", x)),
        (None, Some(h)) => env.push(("HOME", h)),
        _ => {}
    }
    env
}

/// What the window says when the child has exited. `stopped`: we asked it to stop.
#[cfg(target_os = "linux")]
fn outcome(
    status: ExitStatus,
    bytes: u64,
    up: Duration,
    stopped: bool,
    name: &str,
) -> Result<String, String> {
    if bytes == 0 && stopped && up < NO_VIDEO_AFTER {
        return Err("Recording too short".into());
    }
    if bytes == 0 && up >= NO_VIDEO_AFTER {
        return Err("No video arrived from the screen".into());
    }
    // Our stop, then the forced kill: the file is kept (more than 0 bytes) and fragmented.
    if stopped && bytes > 0 && status.code().is_none() {
        return Ok(format!("Saved {name}, but the last second may be missing"));
    }
    if !status.success() {
        return Err(match status.code() {
            Some(n) => format!(
                "Recording failed (GStreamer exit {n}). Run snipfast from a terminal to see details."
            ),
            None => "Recording failed (GStreamer ended by a signal). Run snipfast from a terminal to see details.".into(),
        });
    }
    match (bytes, stopped) {
        (0, _) => Err("No video arrived from the screen".into()),
        (_, true) => Ok(format!("Saved {name}")),
        (_, false) => Ok(format!(
            "Recording stopped (time limit or GNOME stop). Saved {name}"
        )),
    }
}

// ---- restore token (S4) ----------------------------------------------------------------------------------------

/// `<state>/snipfast`: an absolute `$XDG_STATE_HOME`, else `$HOME/.local/state`.
#[cfg(target_os = "linux")]
pub(crate) fn snip_state_dir(state: Option<OsString>, home: Option<OsString>) -> Option<PathBuf> {
    let base = crate::config::abs(state)
        .or_else(|| crate::config::abs(home).map(|h| h.join(".local/state")))?;
    Some(base.join("snipfast"))
}

/// `<state>/snipfast/screencast-<i>.token`: a restore token grants one monitor, so each monitor has its own file.
#[cfg(target_os = "linux")]
fn token_path(
    state: Option<OsString>,
    home: Option<OsString>,
    mon_index: usize,
) -> Option<PathBuf> {
    Some(snip_state_dir(state, home)?.join(format!("screencast-{mon_index}.token")))
}

/// The pre-M6.1 single token: it may name any monitor, so it is never used again and is deleted.
#[cfg(target_os = "linux")]
fn old_token_path(state: Option<OsString>, home: Option<OsString>) -> Option<PathBuf> {
    Some(snip_state_dir(state, home)?.join("screencast.token"))
}

#[cfg(target_os = "linux")]
fn env_token_path(mon_index: usize) -> Option<PathBuf> {
    token_path(
        std::env::var_os("XDG_STATE_HOME"),
        std::env::var_os("HOME"),
        mon_index,
    )
}

#[cfg(target_os = "linux")]
fn capture_msg(e: crate::platform::CaptureError) -> String {
    use crate::platform::CaptureError;
    match e {
        CaptureError::Cancelled => CANCELLED.to_string(),
        CaptureError::Denied => crate::platform::DENIED_CAST.to_string(),
        CaptureError::Failed(m) => m,
    }
}

#[cfg(target_os = "linux")]
fn remove_old_token(state: Option<OsString>, home: Option<OsString>) {
    if let Some(p) = old_token_path(state, home) {
        let _ = fs::remove_file(p); // a symlink is removed itself, never its target
    }
}

/// The saved restore token, only if the file is ours, private, small and plain ASCII. Anything else is deleted.
#[cfg(target_os = "linux")]
fn read_token(p: &Path) -> Option<String> {
    read_private(p, TOKEN_MAX, valid_token)
}

/// Text of a file that is ours, private (no group/other bits), at most `cap` bytes, ASCII graphic only, and that
/// `valid` accepts. Anything else is deleted and gives None. Shared with the onboarding marker (S-MARKER).
#[cfg(target_os = "linux")]
pub(crate) fn read_private(
    p: &Path,
    cap: u64,
    valid: impl Fn(&str) -> Option<String>,
) -> Option<String> {
    let uid = child::my_uid()?;
    let m = fs::symlink_metadata(p).ok()?;
    // The handle must be the very file that was checked (no swap in between); the read is capped.
    let text = (m.is_file() && m.uid() == uid && m.mode() & 0o077 == 0 && m.len() <= cap)
        .then(|| File::open(p).ok())
        .flatten()
        .filter(|f| {
            f.metadata()
                .is_ok_and(|h| (h.dev(), h.ino()) == (m.dev(), m.ino()))
        })
        .and_then(|f| {
            let mut t = String::new();
            io::Read::read_to_string(&mut io::Read::take(f, cap + 1), &mut t).ok()?;
            Some(t)
        })
        .filter(|t| t.len() as u64 <= cap && t.bytes().all(|b| b.is_ascii_graphic()))
        .and_then(|t| valid(&t));
    if text.is_none() {
        let _ = fs::remove_file(p);
    }
    text
}

#[cfg(target_os = "linux")]
fn write_token(p: &Path, t: &str) -> io::Result<()> {
    write_private(p, t)
}

/// Folder 0700 (must then pass `private_dir`), temp file 0600 with `create_new`, sync, rename.
#[cfg(target_os = "linux")]
pub(crate) fn write_private(p: &Path, t: &str) -> io::Result<()> {
    use io::Write;
    let dir = p
        .parent()
        .ok_or_else(|| io::Error::other("no state folder"))?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    let uid = child::my_uid().ok_or_else(|| io::Error::other("no uid"))?;
    if !private_dir(&fs::symlink_metadata(dir)?, uid) {
        return Err(io::Error::other("the state folder is not private"));
    }
    let name = p.file_name().unwrap_or_default().to_string_lossy();
    let tmp = dir.join(format!("{name}.tmp-{}", std::process::id()));
    let res = (|| {
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        f.write_all(t.as_bytes())?;
        f.sync_all()?;
        fs::rename(&tmp, p)
    })();
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    res
}

// ---- output file -----------------------------------------------------------------------------------------------

/// Absent or a regular file (not a symlink, FIFO or device). A new file (always, if `appended`) is made with
/// `create_new` (O_EXCL: refuses a symlink planted meanwhile), 0644 minus umask. An existing file must be the one
/// just checked and ours, and keeps its mode (the dialog already confirmed the overwrite); it is truncated only then.
#[cfg(target_os = "linux")]
fn open_output(path: &Path, appended: bool) -> Result<File, String> {
    let checked = match fs::symlink_metadata(path) {
        Ok(m) if !m.is_file() => return Err("The output path is not a regular file".into()),
        Ok(m) => Some(m),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("Cannot use the output path: {e}")),
    };
    let mut o = OpenOptions::new();
    o.write(true).mode(0o644);
    let err = |e: io::Error| format!("Cannot create the video file: {e}");
    let Some(checked) = checked.filter(|_| !appended) else {
        return o.create_new(true).open(path).map_err(err);
    };
    let f = o.open(path).map_err(err)?;
    let h = f.metadata().map_err(err)?;
    if (h.dev(), h.ino()) != (checked.dev(), checked.ino()) || Some(h.uid()) != child::my_uid() {
        return Err("The output file changed or is not yours".into());
    }
    f.set_len(0).map_err(err)?;
    Ok(f)
}

/// Deletes `path` only if our handle says 0 bytes and the path still names that same file (dev, ino).
#[cfg(target_os = "linux")]
fn empty_cleanup(out: &File, path: &Path) {
    let (Ok(mine), Ok(now)) = (out.metadata(), fs::symlink_metadata(path)) else {
        return;
    };
    if mine.len() == 0 && (mine.dev(), mine.ino()) == (now.dev(), now.ino()) {
        let _ = fs::remove_file(path);
    }
}

// ---- recorder --------------------------------------------------------------------------------------------------

/// A running recording. Dropping it stops the child (SIGINT through the recorder thread), waits for the file, then
/// closes the portal session.
#[cfg(target_os = "linux")]
pub struct Recorder {
    child: Child,
    /// Our CLOEXEC handle on the output: size without the path, and the `empty_cleanup` identity check.
    out: File,
    path: PathBuf,
    since: Instant,
    stop: Option<mpsc::Sender<()>>,
    cast: Option<crate::platform::Cast>,
    exit: Option<ExitStatus>,
}

#[cfg(target_os = "linux")]
impl Recorder {
    /// Ask the child to finish: dropping the sender ends the recorder thread, and the kernel SIGINTs the child.
    pub fn stop(&mut self) {
        self.stop = None;
    }

    /// The exit status once the child has gone. The portal session is closed only now, never before.
    pub fn poll(&mut self) -> Option<ExitStatus> {
        if self.exit.is_none()
            && let Ok(Some(s)) = self.child.try_wait()
        {
            self.exit = Some(s);
            self.cast = None;
        }
        // GNOME's stop ends only the video branch (on-disconnect=eos); a running audio branch would keep the file
        // open and record headless, so the closed session stops the whole child the way our Stop does.
        if self.exit.is_none() && self.cast.as_ref().is_some_and(|c| c.closed.load(SeqCst)) {
            self.stop();
        }
        self.exit
    }

    pub fn bytes(&self) -> u64 {
        self.out.metadata().map_or(0, |m| m.len())
    }

    pub fn elapsed(&self) -> Duration {
        self.since.elapsed()
    }

    fn kill(&mut self) {
        let _ = self.child.kill();
    }

    #[cfg(test)]
    fn pid(&self) -> u32 {
        self.child.id()
    }
}

#[cfg(target_os = "linux")]
impl Drop for Recorder {
    fn drop(&mut self) {
        self.stop = None;
        let start = Instant::now();
        while self.exit.is_none() && start.elapsed() < FINISH_WAIT {
            match self.child.try_wait() {
                Ok(Some(s)) => self.exit = Some(s),
                Ok(None) => thread::sleep(Duration::from_millis(20)),
                Err(_) => break,
            }
        }
        if self.exit.is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
        self.cast = None;
        empty_cleanup(&self.out, &self.path);
    }
}

pub(crate) struct Job {
    #[cfg(target_os = "linux")]
    src: Source,
    pub(crate) rect: PxRect,
    pub(crate) mon: MonRect,
    pub(crate) path: PathBuf,
    /// ".mp4" was appended to the typed name: the file must not exist yet.
    pub(crate) appended: bool,
    pub(crate) audio: Audio,
    /// Draw the mouse cursor into the video (Settings > Show the mouse cursor).
    pub(crate) cursor: bool,
    pub(crate) cancel: Arc<AtomicBool>,
    /// Desktop position of the image's top-left corner (`Shot::origin`): `mon` + `origin` is where the monitor is.
    #[cfg(windows)]
    pub(crate) origin: (i32, i32),
}

/// Polls `/proc/<pid>/exe` until it is the trusted gst-launch. The recorder thread must not end (and a stop must
/// not be honoured) before setpriv has run its `prctl` and exec'd: until then the child has no pdeathsig.
#[cfg(target_os = "linux")]
fn wait_exec(child: &mut Child, want: &Path) -> bool {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(1) {
        if fs::read_link(format!("/proc/{}/exe", child.id())).is_ok_and(|p| p == want) {
            return true;
        }
        if matches!(child.try_wait(), Ok(Some(_))) {
            return false;
        }
        thread::sleep(Duration::from_millis(2));
    }
    false
}

/// Everything before the child exists, then the spawn. Runs on the recorder thread.
#[cfg(target_os = "linux")]
fn launch(job: &Job) -> Result<(Recorder, mpsc::Receiver<()>), String> {
    // 1. Executables and elements, before any portal call (no remote fd exists yet).
    let uid = child::my_uid().ok_or(INSTALL)?;
    let dirs = child::search_dirs(std::env::var_os("PATH").as_deref());
    let exe = |n: &str| child::find(dirs.clone(), n, uid).ok_or_else(|| INSTALL.to_string());
    let (setpriv, gst, inspect) = (
        exe("setpriv")?,
        exe("gst-launch-1.0")?,
        exe("gst-inspect-1.0")?,
    );
    let listing = child::capture(Command::new(&inspect), LISTING_MAX, LISTING_TIMEOUT)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .ok_or(INSTALL)?;
    let has = |n: &str| has_element(&listing, n);
    if needed_elements(job.src, job.audio).iter().any(|n| !has(n)) {
        return Err(INSTALL.into());
    }
    if !has("x264enc") {
        return Err(NO_X264.into());
    }
    // Audio needs the checked runtime dir for libpulse; without it, refuse before any portal call.
    let rt = match job.audio.any() {
        true => Some(audio_env(std::env::var_os("XDG_RUNTIME_DIR"), uid).ok_or(NO_RUNTIME)?),
        false => None,
    };
    // 2. Wayland: the portal (the GNOME picker on first use), then the stream must be the screen we cut from. A
    // token grants one monitor, so it is per monitor, and it is trusted only when the position says which one.
    let (mut src, mut cast) = (job.src, None);
    if matches!(job.src, Source::Wayland { .. }) {
        remove_old_token(std::env::var_os("XDG_STATE_HOME"), std::env::var_os("HOME"));
        let all = crate::platform::x11_monitors().map_err(capture_msg)?;
        // Without a matching monitor there is no file to name: no token is read or stored.
        let tp = all
            .iter()
            .position(|m| *m == job.mon)
            .and_then(env_token_path);
        let mut token = tp.as_deref().and_then(read_token);
        let drop_token = |tp: &Option<PathBuf>| {
            if let Some(p) = tp {
                let _ = fs::remove_file(p);
            }
        };
        let (c, store) = loop {
            let c = crate::platform::screencast(token.as_deref(), job.audio.any(), job.cursor)
                .map_err(capture_msg)?;
            match next_step(
                position_matches(c.pos, c.size, job.mon, &all),
                token.is_some(),
            ) {
                Next::Store => break (c, true),
                Next::RecordUnstored => break (c, false),
                Next::AskAgain => {
                    drop(c); // closes this session before the next one opens
                    drop_token(&tp);
                    token = None;
                }
                Next::Refuse => {
                    drop_token(&tp);
                    return Err(MISMATCH.into());
                }
            }
        };
        if let (true, Some(p), Some(t)) = (store, &tp, &c.token) {
            let _ = write_token(p, t);
        }
        src = Source::Wayland { node: c.node };
        cast = Some(c);
    }
    // 3. Last chance to cancel (the window was closed, or GNOME's stop came while the picker was open); nothing has
    // been opened yet.
    if job.cancel.load(SeqCst) || cast.as_ref().is_some_and(|c| c.closed.load(SeqCst)) {
        return Err(CANCELLED.into());
    }
    let toks = pipeline(src, job.rect, job.mon, job.audio, job.cursor)
        .ok_or("The selected area is too small")?;
    let out = open_output(&job.path, job.appended)?;
    let keep = out.try_clone().map_err(|e| {
        empty_cleanup(&out, &job.path);
        format!("Cannot use the video file: {e}")
    })?;
    let stdin = match cast.as_mut().and_then(|c| c.fd.take()) {
        Some(fd) => Stdio::from(fd),
        None => Stdio::null(),
    };
    let mut cmd = Command::new(&setpriv);
    cmd.args(["--pdeathsig", "INT", "--nnp", "--"])
        .arg(&gst)
        .args(["-q", "-e"])
        .args(&toks)
        .env_clear()
        .current_dir("/")
        .stdin(stdin)
        .stdout(Stdio::from(out))
        .stderr(Stdio::inherit());
    if let Some((k, v)) = rt {
        cmd.env(k, v); // the only variable the child gets for audio
    }
    if src == Source::X11 {
        cmd.envs(x11_env(
            std::env::var_os("DISPLAY"),
            std::env::var_os("XAUTHORITY"),
            std::env::var_os("HOME"),
        ));
    }
    let mut child = cmd.spawn().map_err(|e| {
        empty_cleanup(&keep, &job.path);
        format!("Could not start the recorder: {e}")
    })?;
    drop(cmd); // the Command still owns the fds it was given
    if !wait_exec(&mut child, &gst) {
        let _ = child.kill();
        let _ = child.wait();
        empty_cleanup(&keep, &job.path);
        return Err("The recorder did not start".into());
    }
    let (stop_tx, stop_rx) = mpsc::channel();
    let rec = Recorder {
        child,
        out: keep,
        path: job.path.clone(),
        since: Instant::now(),
        stop: Some(stop_tx),
        cast,
        exit: None,
    };
    Ok((rec, stop_rx))
}

/// The recorder thread: it is the pdeathsig parent of the child, so it spawns and then parks until the UI drops the
/// stop sender (or SnipFast dies). Returning ends the thread and the kernel sends SIGINT.
#[cfg(target_os = "linux")]
fn run_job(job: Job, tx: mpsc::Sender<Result<Recorder, String>>) {
    match launch(&job) {
        Ok((rec, stop_rx)) => match tx.send(Ok(rec)) {
            Ok(()) => {
                let _ = stop_rx.recv();
            }
            // The UI is gone: a reaper thread owns the Recorder, so this thread never waits on itself.
            Err(mpsc::SendError(Ok(rec))) => {
                thread::spawn(move || drop(rec));
            }
            Err(_) => {}
        },
        Err(e) => {
            let _ = tx.send(Err(e));
        }
    }
}

#[cfg(target_os = "linux")]
fn start_job(job: Job) -> mpsc::Receiver<Result<Recorder, String>> {
    let (tx, rx) = mpsc::channel();
    thread::spawn(move || run_job(job, tx));
    rx
}

// ---- bar ------------------------------------------------------------------------------------------------------

/// Where the bar is in its life. The area, the audio choice and the collapsed flag live in `RecState`, not here.
enum Step {
    /// `[Start] size | mic | sound | cancel`: nothing is recorded yet.
    Armed,
    /// Start was pressed: the save dialog is open (the bar stays).
    Path {
        rx: mpsc::Receiver<Option<PathBuf>>,
    },
    Starting {
        rx: mpsc::Receiver<Result<Recorder, String>>,
        cancel: Arc<AtomicBool>,
        close_after: bool,
    },
    Rec(Recorder),
    Finishing {
        rec: Recorder,
        since: Instant,
        close_after: bool,
        stopped: bool,
        /// The user closed the window while it was still Starting: report cancelled, not "too short".
        cancelled: bool,
    },
    Done(Result<String, String>),
}

/// The floating recorder bar: the area it belongs to, the sound choice (made while Armed, locked from Start on), and
/// whether it is shown as the small pill.
pub struct RecState {
    step: Step,
    geo: Geo,
    audio: Audio,
    /// From the config read at start: draw the mouse cursor. Not changed from the bar.
    cursor: bool,
    /// The answer to "can this desktop hide the cursor?", asked once when the bar opens with the cursor off.
    probe: Option<mpsc::Receiver<Result<(), String>>>,
    collapsed: bool,
    win: recbar::Win,
}

impl RecState {
    /// The bar for `geo`, Armed, with sound off (consent is per recording, never remembered).
    pub fn new(geo: Geo, cursor: bool) -> Self {
        Self::at(Step::Armed, geo, cursor)
    }

    fn at(step: Step, geo: Geo, cursor: bool) -> Self {
        RecState {
            step,
            geo,
            audio: Audio::default(),
            cursor,
            probe: None,
            // A whole monitor has no room outside the video: the bar is a pill there from the start of the recording.
            collapsed: false,
            win: recbar::Win::default(),
        }
    }

    /// Wayland with the cursor off: ask the portal now (on a thread), so a desktop that cannot hide the cursor is
    /// refused in the bar before Start and the save dialog. `launch` checks again. Never called by tests (no bus).
    pub fn probe_cursor(&mut self) {
        // Windows has nothing to ask: its capture refuses the setting at Start (winrec.rs).
        #[cfg(target_os = "linux")]
        {
            if self.cursor || !matches!(Source::for_session(), Source::Wayland { .. }) {
                return;
            }
            let (tx, rx) = mpsc::channel();
            thread::spawn(move || {
                let _ = tx.send(crate::platform::check_cursor_hidden().map_err(capture_msg));
            });
            self.probe = Some(rx);
        }
    }

    /// 0 saved, 3 failed, 1 anything else (cancelled before a recording ended).
    pub fn exit_code(&self) -> u8 {
        match &self.step {
            Step::Done(Ok(_)) => crate::EXIT_DONE,
            Step::Done(Err(m)) if m == CANCELLED => crate::EXIT_CANCELLED,
            Step::Done(Err(_)) => crate::EXIT_CAPTURE,
            _ => crate::EXIT_CANCELLED,
        }
    }

    /// The desktop position of the image's top-left corner (see `Geo::origin`).
    pub fn origin(&self) -> (i32, i32) {
        self.geo.origin
    }

    /// The dashed border around the area: while the bar is Armed or recording, never once it is saving or done.
    pub fn border(&self) -> Vec<PxRect> {
        match self.step {
            Step::Finishing { .. } | Step::Done(_) => Vec::new(),
            _ => recbar::border_strips(&self.geo),
        }
    }
}

/// Takes the cursor probe's answer once: a refusal ends an Armed bar with that message. True while still waiting.
fn poll_probe(step: &mut Step, probe: &mut Option<mpsc::Receiver<Result<(), String>>>) -> bool {
    let Some(rx) = probe else { return false };
    match rx.try_recv() {
        Ok(Err(msg)) => {
            *probe = None;
            if matches!(step, Step::Armed) {
                *step = Step::Done(Err(msg));
            }
            false
        }
        Ok(Ok(())) | Err(mpsc::TryRecvError::Disconnected) => {
            *probe = None;
            false
        }
        Err(mpsc::TryRecvError::Empty) => true,
    }
}

/// What Start launches: the area it was drawn for and the sound choice the bar showed when Start was pressed.
fn job_for(
    geo: &Geo,
    audio: Audio,
    cursor: bool,
    path: PathBuf,
    appended: bool,
    cancel: Arc<AtomicBool>,
) -> Job {
    Job {
        #[cfg(target_os = "linux")]
        src: Source::for_session(),
        rect: geo.rect,
        mon: geo.mon,
        path,
        appended,
        audio,
        cursor,
        cancel,
        #[cfg(windows)]
        origin: geo.origin,
    }
}

/// The save dialog's title says what the file will hold, because the dialog opens after the sound choice.
fn dialog_title(a: Audio) -> String {
    // shortcut: no sound on Windows until 4b, so the title does not mention it
    if cfg!(windows) {
        return "Save recording".into();
    }
    let s = |on: bool| if on { "ON" } else { "OFF" };
    format!(
        "Save recording (microphone {}, system sound {})",
        s(a.mic),
        s(a.sys)
    )
}

fn file_name(p: &Path) -> String {
    p.file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
}

#[cfg(target_os = "linux")]
fn finish(rec: &mut Recorder, status: ExitStatus, stopped: bool) -> Result<String, String> {
    outcome(
        status,
        rec.bytes(),
        rec.elapsed(),
        stopped,
        &file_name(&rec.path),
    )
}

/// Windows: `end` is what the worker reported (Ok also when the recording ended by itself, see D22).
#[cfg(windows)]
fn finish(rec: &mut Recorder, end: Result<(), String>, stopped: bool) -> Result<String, String> {
    ended(
        end,
        rec.bytes(),
        rec.elapsed(),
        stopped,
        &file_name(&rec.path),
    )
    .map(|s| crate::winrec::with_note(s, rec.lost()))
}

/// What the window says when the recorder has ended. `stopped`: we asked it to stop. `bytes` is 0 until a frame was
/// written, so 0 means the file was removed.
#[cfg(windows)]
fn ended(
    end: Result<(), String>,
    bytes: u64,
    up: Duration,
    stopped: bool,
    name: &str,
) -> Result<String, String> {
    use crate::winrec::GAVE_UP;
    if bytes == 0 {
        return Err(match end {
            // A real error first: it says more than "too short".
            // A failure of the running recording: the file is gone. Refusals (they never get here) keep their text.
            Err(e) if e.starts_with("Recording failed") => {
                format!("{}. No file was kept", e.trim_end_matches('.'))
            }
            Err(e) if e != GAVE_UP => e,
            Err(_) => "The recorder did not finish in time and no video had arrived yet".into(),
            Ok(()) if stopped && up < NO_VIDEO_AFTER => "Recording too short".into(),
            Ok(()) => "No video arrived from the screen".into(),
        });
    }
    match end {
        // The window stopped waiting: what was written is a fragmented file that still plays.
        Err(e) if e == GAVE_UP => Ok(format!(
            "Saved {name}, but the recorder did not finish in time; the last second may be missing"
        )),
        Err(e) => Err(format!(
            "{}. {name} keeps what was recorded before",
            e.trim_end_matches('.')
        )),
        Ok(()) if stopped => Ok(format!("Saved {name}")),
        Ok(()) => Ok(format!(
            "Recording stopped (the screen changed or was disconnected). Saved {name}"
        )),
    }
}

/// Longest line of text in the bar (a result or an error): it wraps here, so the window size does not depend on itself.
const TEXT_W: f32 = 340.0;

/// A status text in the bar: an optional spinner, then the words (wrapped at `TEXT_W`).
fn say(ui: &mut egui::Ui, busy: bool, text: &str) {
    if busy {
        ui.spinner();
    }
    ui.allocate_ui(egui::vec2(TEXT_W, 0.0), |ui| {
        ui.add(egui::Label::new(text).wrap());
    });
}

/// Draws the bar and moves the state along. True = close the window now. A close request (Alt+F4) never ends a
/// recording by itself: it stops it, waits for the finished file, then closes (S3).
pub fn ui(st: &mut RecState, ui: &mut egui::Ui) -> bool {
    let ctx = ui.ctx().clone();
    let close_req = ui.input(|i| i.viewport().close_requested());
    let esc = ui.input(|i| i.key_pressed(egui::Key::Escape));
    let RecState {
        step,
        geo,
        audio,
        cursor,
        probe,
        collapsed,
        win,
    } = st;
    if poll_probe(step, probe) {
        ctx.request_repaint_after(Duration::from_millis(100));
    }
    let recording = matches!(step, Step::Rec(_) | Step::Finishing { .. });
    if recording && ui.input(|i| i.viewport().minimized) == Some(true) {
        ctx.send_viewport_cmd(VC::Minimized(false)); // the bar is the visible indicator
    }
    let mut close = false;
    let hold = |ctx: &egui::Context| ctx.send_viewport_cmd(VC::CancelClose);
    let cur = std::mem::replace(step, Step::Done(Err(String::new())));
    *step = match cur {
        Step::Armed => {
            let (mut start, mut cancel) = (false, false);
            let hint = recbar::armed_hint(geo, win.in_video);
            recbar::bar(ui, win, geo, |ui| {
                start = ui::icon_text_button(
                    ui,
                    ui::RECORD,
                    Some(recbar::RED),
                    "Start",
                    "Start recording",
                )
                .clicked();
                let dim = ui::pal(ui.visuals()).text_dim;
                ui.label(egui::RichText::new(hint).size(12.0).color(dim));
                // shortcut: no sound on Windows until 4b
                if cfg!(target_os = "linux") {
                    ui::separator(ui);
                    recbar::toggle(
                        ui,
                        &mut audio.mic,
                        recbar::MIC,
                        (
                            "Microphone is on (click to turn off)",
                            "Microphone is off (click to record it)",
                        ),
                    );
                    recbar::toggle(
                        ui,
                        &mut audio.sys,
                        recbar::SPEAKER,
                        (
                            "System sound is on (click to turn off)",
                            "System sound is off (click to record it)",
                        ),
                    );
                }
                ui::separator(ui);
                cancel = ui::icon_button(ui, ui::DISMISS, "Cancel (Esc)").clicked();
            });
            if cancel || esc || close_req {
                close = true; // exit 1
                Step::Armed
            } else if start {
                *collapsed = geo.full;
                Step::Path {
                    rx: crate::export::spawn_video_dialog(&dialog_title(*audio)),
                }
            } else {
                Step::Armed
            }
        }
        Step::Path { rx } => match rx.try_recv() {
            Ok(Some(p)) => match video_path(p) {
                Ok((path, appended)) => {
                    let cancel = Arc::new(AtomicBool::new(false));
                    let rx = start_job(job_for(
                        geo,
                        *audio,
                        *cursor,
                        path,
                        appended,
                        cancel.clone(),
                    ));
                    Step::Starting {
                        rx,
                        cancel,
                        close_after: false,
                    }
                }
                Err(e) => Step::Done(Err(e)),
            },
            Err(mpsc::TryRecvError::Empty) => {
                if close_req {
                    hold(&ctx);
                }
                recbar::bar(ui, win, geo, |ui| {
                    say(ui, true, "Choose where to save the video");
                    if close_req {
                        say(ui, false, "Finish or cancel the save dialog first");
                    }
                });
                ctx.request_repaint_after(Duration::from_millis(100));
                Step::Path { rx }
            }
            _ => Step::Armed, // dialog cancelled: back to the bar, nothing was started
        },
        Step::Starting {
            rx,
            cancel,
            mut close_after,
        } => {
            let mut x = false;
            recbar::bar(ui, win, geo, |ui| {
                say(ui, true, "Starting...");
                x = ui::icon_button(ui, ui::DISMISS, "Cancel").clicked();
            });
            if close_req || x {
                if close_req {
                    hold(&ctx);
                }
                cancel.store(true, SeqCst);
                close_after = true;
            }
            ctx.request_repaint_after(Duration::from_millis(100));
            match rx.try_recv() {
                Ok(Ok(mut rec)) if close_after => {
                    rec.stop(); // arrived after the close request: stopped at once (safe after the exec wait)
                    Step::Finishing {
                        rec,
                        since: Instant::now(),
                        close_after,
                        stopped: true,
                        cancelled: true,
                    }
                }
                Ok(Ok(rec)) => Step::Rec(rec),
                Ok(Err(_)) if close_after => {
                    close = true;
                    Step::Armed
                }
                Ok(Err(e)) if e == CANCELLED => Step::Armed,
                Ok(Err(e)) => Step::Done(Err(e)),
                Err(mpsc::TryRecvError::Empty) => Step::Starting {
                    rx,
                    cancel,
                    close_after,
                },
                Err(_) => Step::Done(Err("The recorder stopped unexpectedly".into())),
            }
        }
        Step::Rec(mut rec) => {
            ctx.request_repaint_after(Duration::from_millis(250));
            if let Some(status) = rec.poll() {
                // Ended by itself: the time limit, or the GNOME top-bar stop.
                Step::Done(finish(&mut rec, status, false))
            } else if close_req {
                hold(&ctx);
                rec.stop();
                Step::Finishing {
                    rec,
                    since: Instant::now(),
                    close_after: true,
                    stopped: true,
                    cancelled: false,
                }
            } else {
                let can_stop = rec.bytes() > 0 || rec.elapsed() >= STOP_AFTER;
                let (mut stop, mut toggle, mut grab) = (false, false, false);
                let t = fmt_elapsed(rec.elapsed());
                let blink = (rec.elapsed().as_millis() / 500) % 2 == 0;
                let a = *audio;
                let pill = *collapsed;
                recbar::bar(ui, win, geo, |ui| {
                    if pill {
                        // ● 00:12 [icons] ■ : clicking the time shows the controls again
                        let g = ui
                            .horizontal(|ui| {
                                recbar::dot(ui, blink);
                                recbar::time(ui, &t);
                                if cfg!(target_os = "linux") {
                                    recbar::audio_icons(ui, a, true);
                                }
                            })
                            .response;
                        let r = ui
                            .interact(
                                g.rect,
                                ui.scope_id().with("snip-pill"),
                                egui::Sense::click_and_drag(),
                            )
                            .on_hover_cursor(egui::CursorIcon::PointingHand);
                        r.widget_info(|| {
                            egui::WidgetInfo::labeled(egui::Role::Button, true, "Show the controls")
                        });
                        toggle = r.clicked();
                        grab = r.drag_started();
                        ui.add_enabled_ui(can_stop, |ui| {
                            stop =
                                ui::icon_button_filled(ui, ui::STOP, recbar::RED, "Stop recording")
                                    .clicked();
                        });
                    } else {
                        ui.add_enabled_ui(can_stop, |ui| {
                            stop = ui::icon_text_button(
                                ui,
                                ui::STOP,
                                Some(recbar::RED),
                                "Stop",
                                "Stop and save the recording",
                            )
                            .clicked();
                        });
                        recbar::dot(ui, blink);
                        recbar::time(ui, &t);
                        if cfg!(target_os = "linux") {
                            recbar::audio_icons(ui, a, false); // shortcut: no sound on Windows until 4b
                        }
                        ui::separator(ui);
                        toggle = ui::icon_button(ui, ui::CHEVRON, "Make the bar small").clicked();
                    }
                });
                if toggle {
                    *collapsed = !*collapsed;
                }
                if grab {
                    win.drag(&ctx);
                }
                if stop
                    || rec.elapsed() >= MAX_RECORDING
                    || (rec.bytes() == 0 && rec.elapsed() > NO_VIDEO_AFTER)
                {
                    rec.stop();
                    Step::Finishing {
                        rec,
                        since: Instant::now(),
                        close_after: false,
                        stopped: true,
                        cancelled: false,
                    }
                } else {
                    Step::Rec(rec)
                }
            }
        }
        Step::Finishing {
            mut rec,
            since,
            mut close_after,
            stopped,
            cancelled,
        } => {
            if close_req {
                hold(&ctx);
                close_after = true;
            }
            recbar::bar(ui, win, geo, |ui| say(ui, true, "Saving..."));
            ctx.request_repaint_after(Duration::from_millis(100));
            if let Some(status) = rec.poll() {
                close = close_after;
                *collapsed = false; // the result needs room
                Step::Done(if cancelled && rec.bytes() == 0 {
                    Err(CANCELLED.into())
                } else {
                    finish(&mut rec, status, stopped)
                })
            } else {
                if since.elapsed() > FINISH_WAIT {
                    rec.kill(); // the file is fragmented but still plays
                }
                Step::Finishing {
                    rec,
                    since,
                    close_after,
                    stopped,
                    cancelled,
                }
            }
        }
        Step::Done(r) => {
            let mut x = false;
            recbar::bar(ui, win, geo, |ui| {
                if r.is_ok() {
                    let col = ui::pal(ui.visuals()).accent;
                    ui.label(
                        egui::RichText::new(ui::CHECKMARK.ch)
                            .font(ui::font(ui::CHECKMARK, 18.0))
                            .color(col),
                    );
                }
                let (Ok(m) | Err(m)) = &r;
                say(ui, false, m);
                x = ui::icon_button(ui, ui::DISMISS, "Close").clicked();
            });
            close = x || close_req || esc;
            Step::Done(r)
        }
    };
    close
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(target_os = "linux")]
    use std::os::unix::fs::PermissionsExt;
    #[cfg(target_os = "linux")]
    use std::os::unix::process::ExitStatusExt;

    fn r(x: u32, y: u32, w: u32, h: u32) -> PxRect {
        PxRect { x, y, w, h }
    }
    fn m(x: u32, y: u32, w: u32, h: u32) -> MonRect {
        MonRect { x, y, w, h }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn has_element_matches_exact_names() {
        let l = "x264:  x264enc: x264enc\npipewire:  pipewiresrc: Source/Video\nTotal count: 2 plugins\n";
        assert!(has_element(l, "x264enc") && has_element(l, "pipewiresrc"));
        assert!(!has_element(l, "x264"), "the plugin name is not an element");
        assert!(!has_element(l, "pipewire") && !has_element(l, "x264en"));
        assert!(!has_element(l, "Source/Video") && !has_element("", "x264enc"));
    }

    #[test]
    fn even_floors_and_rejects_tiny() {
        assert_eq!(
            [even(0), even(1), even(2), even(3), even(1281)],
            [None, None, Some(2), Some(2), Some(1280)]
        );
    }

    #[test]
    fn crop_offsets_and_edges() {
        let mon = m(0, 0, 1920, 1080);
        assert_eq!(
            crop_for_stream(r(100, 50, 800, 600), mon),
            Some([100, 50, 1020, 430])
        );
        // Second monitor at x = 1920: offsets are relative to it.
        assert_eq!(
            crop_for_stream(r(2020, 50, 800, 600), m(1920, 0, 1920, 1080)),
            Some([100, 50, 1020, 430])
        );
        // Odd size floors to even; right and bottom edge give 0.
        assert_eq!(
            crop_for_stream(r(0, 0, 1920, 1080), mon),
            Some([0, 0, 0, 0])
        );
        assert_eq!(
            crop_for_stream(r(1, 1, 1919, 1079), mon),
            Some([1, 1, 1, 1])
        );
        assert_eq!(
            crop_for_stream(r(0, 0, 3, 3), m(0, 0, 3, 3)),
            Some([0, 0, 1, 1])
        );
        assert_eq!(crop_for_stream(r(0, 0, 1, 1), m(0, 0, 3, 3)), None);
        // Outside the monitor, or overflowing sizes: None, no panic.
        assert_eq!(crop_for_stream(r(0, 0, 10, 10), m(5, 5, 100, 100)), None);
        assert_eq!(crop_for_stream(r(0, 0, 2000, 10), mon), None);
        assert_eq!(crop_for_stream(r(u32::MAX - 1, 0, u32::MAX, 4), mon), None);
        assert_eq!(crop_for_stream(r(0, 0, 4, 4), m(u32::MAX, 0, 4, 4)), None);
    }

    #[cfg(target_os = "linux")]
    const NO_AUDIO: Audio = Audio {
        mic: false,
        sys: false,
    };
    #[cfg(target_os = "linux")]
    const MIC: Audio = Audio {
        mic: true,
        sys: false,
    };
    #[cfg(target_os = "linux")]
    const SYS: Audio = Audio {
        mic: false,
        sys: true,
    };
    #[cfg(target_os = "linux")]
    const BOTH: Audio = Audio {
        mic: true,
        sys: true,
    };

    /// `@` is allowed only in the two exact device literals, never as a general character.
    #[cfg(target_os = "linux")]
    fn token_ok(t: &str) -> bool {
        matches!(t, "device=@DEFAULT_SOURCE@" | "device=@DEFAULT_MONITOR@")
            || t.chars()
                .all(|c| c.is_ascii_alphanumeric() || "_=/,.:!+-".contains(c))
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn pipeline_audio_branches() {
        // The cursor setting never changes the audio branches.
        for cursor in [true, false] {
            let mon = m(0, 0, 1920, 1080);
            let wl = |a| {
                pipeline(
                    Source::Wayland { node: 7 },
                    r(0, 0, 640, 480),
                    mon,
                    a,
                    cursor,
                )
                .unwrap()
            };
            let count = |t: &[String], w: &str| t.iter().filter(|x| x.as_str() == w).count();
            // No audio: nothing audio-shaped, the muxer is not named.
            let t = wl(NO_AUDIO);
            for w in ["pulsesrc", "audiomixer", "voaacenc", "mux."] {
                assert_eq!(count(&t, w), 0, "{w} without audio");
            }
            // Mic only: one pulsesrc on the default source, no mixer.
            let t = wl(MIC);
            assert_eq!(count(&t, "pulsesrc"), 1);
            assert_eq!(count(&t, "device=@DEFAULT_SOURCE@"), 1);
            assert_eq!(count(&t, "device=@DEFAULT_MONITOR@"), 0);
            assert_eq!(count(&t, "audiomixer"), 0);
            // System only: the default sink's monitor.
            let t = wl(SYS);
            assert_eq!(count(&t, "device=@DEFAULT_MONITOR@"), 1);
            assert_eq!(count(&t, "device=@DEFAULT_SOURCE@"), 0);
            // Both: two sources into the mixer, one encoder, both chains end in the named muxer.
            let t = wl(BOTH);
            assert_eq!(count(&t, "pulsesrc"), 2);
            assert_eq!(count(&t, "audiomixer"), 1);
            assert!(t.contains(&"name=mix".to_string()));
            assert_eq!(count(&t, "mix."), 2);
            assert_eq!(count(&t, "voaacenc"), 1);
            assert_eq!(count(&t, "mux."), 2, "audio and video chains end in mux.");
            assert!(t.contains(&"name=mux".to_string()));
            for a in [MIC, SYS, BOTH] {
                let t = wl(a);
                // 10 ms segments are set explicitly and every source is capped; 48 kHz stereo AAC.
                assert_eq!(count(&t, "latency-time=10000"), count(&t, "pulsesrc"));
                let cap = format!("num-buffers={AUDIO_BUFFERS}");
                assert_eq!(count(&t, &cap), count(&t, "pulsesrc"));
                assert!(t.contains(&"audio/x-raw,rate=48000,channels=2".to_string()));
                // The named muxer chain comes last, after the video chain's `mux.`.
                let v = t.iter().rposition(|x| x == "mux.").unwrap();
                assert_eq!(t[v + 1], "mp4mux");
                // No two `!` side by side, none first or last.
                let n = t.len();
                assert!(
                    t.iter().enumerate().all(|(i, x)| x != "!"
                        || (i > 0 && i + 1 < n && t[i + 1] != "!" && t[i - 1] != "!"))
                );
            }
            // The same fixed words on X11.
            let t = pipeline(Source::X11, r(0, 0, 64, 64), mon, MIC, true).unwrap();
            assert_eq!(count(&t, "device=@DEFAULT_SOURCE@"), 1);
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn every_pipeline_element_is_checked() {
        // Elements named in the line (chain starts and the word after `!`) are what launch() checks, plus
        // x264enc (own message) and queue (core).
        let mon = m(0, 0, 1920, 1080);
        for audio in [NO_AUDIO, MIC, SYS, BOTH] {
            for src in [Source::Wayland { node: 1 }, Source::X11, Source::Test] {
                let t = pipeline(src, r(0, 0, 640, 480), mon, audio, true).unwrap();
                let named: Vec<&String> = t
                    .iter()
                    .enumerate()
                    .filter(|(i, x)| {
                        let starts = *i == 0 || t[i - 1] == "!" || t[i - 1].ends_with('.');
                        starts && !x.contains(['/', '=', '.']) && *x != "!"
                    })
                    .map(|(_, x)| x)
                    .collect();
                let need = needed_elements(src, audio);
                for e in &named {
                    assert!(
                        need.contains(&e.as_str()) || ["x264enc", "queue"].contains(&e.as_str()),
                        "{e} is in the pipeline but not checked"
                    );
                }
                for e in &need {
                    assert!(t.contains(&e.to_string()), "{e} is checked but not used");
                }
            }
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn pipeline_tokens_are_fixed() {
        let mon = m(0, 0, 1920, 1080);
        for (audio, cursor) in [NO_AUDIO, MIC, SYS, BOTH]
            .into_iter()
            .flat_map(|a| [(a, true), (a, false)])
        {
            for (src, rect) in [
                (Source::Wayland { node: 42 }, r(10, 20, 801, 601)),
                (Source::X11, r(10, 20, 321, 241)),
                (Source::Test, r(0, 0, 4, 4)),
            ] {
                let t = pipeline(src, rect, mon, audio, cursor).unwrap();
                assert!(t.iter().all(|x| token_ok(x)), "bad token in {t:?}");
                assert!(t.iter().all(|x| !x.starts_with('-')), "dash token in {t:?}");
                assert_eq!(t[t.len() - 2..], ["fdsink", "fd=1"]);
            }
        }
        // The setting reaches X11 only as one of two literals.
        for (cursor, want, other) in [
            (true, "show-pointer=true", "show-pointer=false"),
            (false, "show-pointer=false", "show-pointer=true"),
        ] {
            let t = pipeline(Source::X11, r(10, 20, 321, 241), mon, NO_AUDIO, cursor).unwrap();
            assert!(
                t.contains(&want.to_string()) && !t.contains(&other.to_string()),
                "{t:?}"
            );
        }
        // `@` is no general character: only the two exact literals pass.
        assert!(!token_ok("device=@OTHER@") && !token_ok("@x") && !token_ok("a@b"));
        let t = pipeline(
            Source::Wayland { node: 42 },
            r(10, 20, 801, 601),
            mon,
            NO_AUDIO,
            true,
        )
        .unwrap();
        assert_eq!(t[..3], ["pipewiresrc", "fd=0", "path=42"]);
        assert!(t.contains(&format!("num-buffers={PW_BUFFERS}")));
        // GNOME-aligned head: timestamps from the stream, frame cap from mutter, no videorate, plain queue.
        for w in [
            "do-timestamp=true",
            "resend-last=true",
            "keepalive-time=1000",
            "on-disconnect=eos",
            "matrix-mode=output-only",
        ] {
            assert!(t.contains(&w.to_string()), "{w} missing");
        }
        assert!(!t.contains(&"videorate".to_string()));
        let i = t.iter().position(|x| x == "num-buffers=864000").unwrap();
        assert_eq!(
            t[i + 1..i + 3],
            ["!", "video/x-raw,max-framerate=30/1"],
            "frame-cap caps right after the source"
        );
        let q = t.iter().position(|x| x == "queue").unwrap();
        assert_eq!(t[q + 1..q + 3], ["!", "x264enc"]);
        assert!(t.contains(&"fragment-mode=first-moov-then-finalise".to_string()));
        assert!(!t.contains(&"mux.".to_string()) && !t.contains(&"name=mux".to_string()));
        // Even crop out of the physical frame: 800x600 at (10, 20) of 1920x1080.
        assert!(t.contains(&"videocrop".to_string()));
        for w in [
            "left=10",
            "top=20",
            "right=1110",
            "bottom=460",
            "width=1920",
            "height=1080",
        ] {
            assert!(t.iter().any(|x| x.contains(w)), "{w} missing");
        }
        // X11, odd area: floored to even, end = start + size - 1.
        let t = pipeline(Source::X11, r(10, 20, 321, 241), mon, NO_AUDIO, true).unwrap();
        assert!(t.contains(&"endx=329".into()) && t.contains(&"endy=259".into()));
        assert!(t.contains(&format!("num-buffers={X11_BUFFERS}")));
        // Degenerate areas.
        assert_eq!(
            pipeline(Source::X11, r(0, 0, 1, 50), mon, NO_AUDIO, true),
            None
        );
        assert_eq!(
            pipeline(Source::Wayland { node: 1 }, r(0, 0, 50, 1), mon, MIC, true),
            None
        );
        assert_eq!(
            pipeline(Source::X11, r(u32::MAX - 1, 0, 4, 4), mon, BOTH, true),
            None
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn position_rules() {
        let a = m(0, 0, 1920, 1080);
        let b = m(1920, 0, 1920, 1080); // same aspect, to the right
        let c = m(0, 1080, 1080, 1920); // portrait, below
        let all = [a, b, c];
        let sz = (1536, 864); // scale 1.25
        // Right monitor at the right place; the same-aspect neighbour at another x is refused.
        assert_eq!(position_matches(Some((0, 0)), sz, a, &all), Shared::Yes);
        assert_eq!(position_matches(Some((1536, 0)), sz, b, &all), Shared::Yes);
        assert_eq!(position_matches(Some((1536, 0)), sz, a, &all), Shared::No);
        assert_eq!(position_matches(Some((0, 0)), sz, b, &all), Shared::No);
        assert_eq!(
            position_matches(Some((1535, 1)), sz, b, &all),
            Shared::Yes,
            "2 px slack"
        );
        assert_eq!(position_matches(Some((1530, 0)), sz, b, &all), Shared::No);
        // Wrong aspect is refused with or without a position; so is a bad size.
        assert_eq!(
            position_matches(Some((0, 0)), (864, 1536), a, &all),
            Shared::No
        );
        assert_eq!(position_matches(None, (864, 1536), a, &all), Shared::No);
        assert_eq!(position_matches(Some((0, 0)), (0, 0), a, &all), Shared::No);
        // No position: ambiguous while another monitor has the same aspect, fine when it is alone in its aspect.
        assert_eq!(position_matches(None, sz, a, &all), Shared::Ambiguous);
        assert_eq!(position_matches(None, sz, b, &all), Shared::Ambiguous);
        assert_eq!(position_matches(None, sz, a, &[a, c]), Shared::Yes);
        assert_eq!(position_matches(None, sz, a, &[a]), Shared::Yes);
        assert_eq!(position_matches(None, sz, a, &[]), Shared::Yes);
        // Scale 1.75 (rounded logical size), second monitor at logical x 1097.
        assert_eq!(
            position_matches(Some((1097, 0)), (1097, 617), b, &[a, b]),
            Shared::Yes
        );
        // The grant is trusted only on a clear Yes: ambiguous with a token asks again, without one it never stores.
        assert_eq!(next_step(Shared::Yes, true), Next::Store);
        assert_eq!(next_step(Shared::Yes, false), Next::Store);
        assert_eq!(next_step(Shared::Ambiguous, true), Next::AskAgain);
        assert_eq!(next_step(Shared::Ambiguous, false), Next::RecordUnstored);
        assert_eq!(next_step(Shared::No, true), Next::Refuse);
        assert_eq!(next_step(Shared::No, false), Next::Refuse);
    }

    #[test]
    fn bar_placement() {
        let mon = m(0, 0, 1920, 1080);
        let bar = (300, 48);
        // Room above: centred, 8 px above the area.
        assert_eq!(
            bar_place(r(800, 400, 400, 300), mon, bar),
            (850, 344, false)
        );
        // No room above (area at the top): below, 8 px under it.
        assert_eq!(bar_place(r(800, 20, 400, 300), mon, bar), (850, 328, false));
        // Exactly fitting above (gap included) still goes above.
        assert_eq!(bar_place(r(800, 56, 400, 300), mon, bar), (850, 0, false));
        assert_eq!(bar_place(r(800, 55, 400, 300), mon, bar), (850, 363, false));
        // No room above or below: inside the top edge, flagged as in the video.
        assert_eq!(bar_place(r(800, 20, 400, 1040), mon, bar), (850, 20, true));
        // Full monitor: always in the video, at the top.
        assert_eq!(bar_place(r(0, 0, 1920, 1080), mon, bar), (810, 0, true));
        // Clamped at the left and right edge.
        assert_eq!(bar_place(r(0, 400, 100, 100), mon, bar), (0, 344, false));
        assert_eq!(
            bar_place(r(1820, 400, 100, 100), mon, bar),
            (1620, 344, false)
        );
        // On a second monitor everything is relative to that monitor.
        let m2 = m(1920, 100, 1280, 720);
        assert_eq!(
            bar_place(r(2000, 300, 200, 200), m2, bar),
            (1950, 244, false)
        );
        assert_eq!(
            bar_place(r(2000, 110, 200, 200), m2, bar),
            (1950, 318, false)
        );
        // A bar wider than the monitor sits at its left edge, no panic.
        assert_eq!(
            bar_place(r(10, 400, 100, 100), m(0, 0, 200, 1080), (300, 48)),
            (0, 344, false)
        );
        // Checked math at the u32 edge: no overflow, no panic, result inside u32.
        let far = m(u32::MAX - 100, u32::MAX - 100, 100, 100);
        let _ = bar_place(
            r(u32::MAX - 50, u32::MAX - 50, 40, 40),
            far,
            (u32::MAX, u32::MAX),
        );
        let _ = bar_place(r(u32::MAX, u32::MAX, u32::MAX, u32::MAX), far, (10, 10));
        assert_eq!(
            bar_place(r(0, 0, 10, 10), m(0, 0, 0, 0), (0, 0)),
            (0, 0, true)
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn audio_env_rules() {
        let uid = child::my_uid().unwrap();
        let d = tmp("rt");
        let o = |p: &Path| Some(p.as_os_str().to_owned());
        fs::set_permissions(&d, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(
            audio_env(o(&d), uid),
            Some(("XDG_RUNTIME_DIR", d.clone().into_os_string()))
        );
        // Group or others can enter: refused (a 0755 runtime dir is not private).
        for mode in [0o755, 0o710, 0o701] {
            fs::set_permissions(&d, fs::Permissions::from_mode(mode)).unwrap();
            assert_eq!(audio_env(o(&d), uid), None, "mode {mode:o}");
        }
        fs::set_permissions(&d, fs::Permissions::from_mode(0o700)).unwrap();
        // Not ours, relative, missing, a file, unset.
        assert_eq!(audio_env(o(&d), uid.wrapping_add(1)), None);
        assert_eq!(audio_env(Some("run/user/1".into()), uid), None);
        assert_eq!(audio_env(o(&d.join("nope")), uid), None);
        fs::write(d.join("f"), b"x").unwrap();
        assert_eq!(audio_env(o(&d.join("f")), uid), None);
        assert_eq!(audio_env(None, uid), None);
        fs::remove_dir_all(&d).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn aspect_rules() {
        let hd = m(0, 0, 1920, 1080);
        assert!(aspect_matches((1920, 1080), hd));
        assert!(aspect_matches((1536, 864), hd), "16:9 at 1.25");
        assert!(
            aspect_matches((1097, 617), hd),
            "rounded logical size at 1.75"
        );
        assert!(!aspect_matches((864, 1536), hd), "transposed");
        assert!(!aspect_matches((1920, 1200), hd), "16:10");
        assert!(!aspect_matches((0, 0), hd) && !aspect_matches((1920, 1080), m(0, 0, 0, 0)));
        assert!(!aspect_matches((-1, 1080), hd));
    }

    #[test]
    fn video_path_rules() {
        let dir = std::env::temp_dir().join(format!("snipfast-rec-vp-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let p = |n: &str| dir.join(n);
        assert_eq!(video_path(p("a.mp4")).unwrap(), (p("a.mp4"), false));
        assert_eq!(video_path(p("a.MP4")).unwrap(), (p("a.MP4"), false));
        assert_eq!(video_path(p("a b!c")).unwrap(), (p("a b!c.mp4"), true));
        assert_eq!(video_path(p("a.mkv")).unwrap(), (p("a.mkv.mp4"), true));
        fs::write(p("x.mp4"), b"1").unwrap();
        assert!(video_path(p("x")).is_err(), "appended name exists");
        assert!(
            video_path(p("x.mp4")).is_ok(),
            "typed name: the dialog confirmed"
        );
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn elapsed_format() {
        let f = |s| fmt_elapsed(Duration::from_secs(s));
        assert_eq!(
            [f(0), f(12), f(75), f(3600), f(3723)],
            ["00:00", "00:12", "01:15", "1:00:00", "1:02:03"]
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn x11_env_rules() {
        let o = |s: &str| Some(OsString::from(s));
        fn names(e: Vec<(&'static str, OsString)>) -> Vec<&'static str> {
            e.into_iter().map(|x| x.0).collect()
        }
        assert_eq!(
            names(x11_env(o(":0"), o("/x/auth"), o("/h"))),
            ["DISPLAY", "XAUTHORITY"]
        );
        assert_eq!(names(x11_env(o(":0"), None, o("/h"))), ["DISPLAY", "HOME"]);
        assert_eq!(names(x11_env(o(":0"), o("rel"), o("rel"))), ["DISPLAY"]);
        assert!(x11_env(None, None, None).is_empty());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn outcome_messages() {
        let ok = ExitStatus::from_raw(0);
        let bad = ExitStatus::from_raw(2 << 8);
        let s = Duration::from_secs;
        let o = |st, bytes, up, stopped| outcome(st, bytes, s(up), stopped, "a.mp4");
        assert_eq!(o(ok, 5, 9, true), Ok("Saved a.mp4".into()));
        assert!(o(ok, 5, 9, false).unwrap().starts_with("Recording stopped"));
        assert_eq!(o(bad, 0, 0, true), Err("Recording too short".into()));
        assert_eq!(o(ok, 0, 0, true), Err("Recording too short".into()));
        assert_eq!(
            o(ok, 0, 9, false),
            Err("No video arrived from the screen".into())
        );
        let none = Err("No video arrived from the screen".into());
        assert_eq!(o(bad, 0, 9, true), none);
        assert_eq!(o(ExitStatus::from_raw(9), 0, 5, true), none);
        assert!(o(bad, 5, 9, true).unwrap_err().contains("exit 2"));
        // The bar's text says how to get details (nobody launched from the app grid has a terminal open).
        let e = o(bad, 5, 9, true).unwrap_err();
        assert!(
            e.contains("Run snipfast from a terminal") && !e.contains("see terminal"),
            "{e}"
        );
        // Killed by a signal after our stop, with data: kept, exit 0.
        assert_eq!(
            o(ExitStatus::from_raw(9), 5, 9, true),
            Ok("Saved a.mp4, but the last second may be missing".into())
        );
        assert!(
            o(ExitStatus::from_raw(9), 5, 9, false)
                .unwrap_err()
                .contains("signal")
        );
    }

    #[cfg(windows)]
    #[test]
    fn ended_messages() {
        use crate::winrec::GAVE_UP;
        let s = Duration::from_secs;
        let e = |end: Result<(), String>, bytes, up, stopped| {
            ended(end, bytes, s(up), stopped, "a.mp4")
        };
        assert_eq!(e(Ok(()), 5, 9, true), Ok("Saved a.mp4".into()));
        assert!(
            e(Ok(()), 5, 9, false)
                .unwrap()
                .starts_with("Recording stopped")
        );
        // Nothing was written: too short if stopped early, else no video, a real error as it is.
        assert_eq!(e(Ok(()), 0, 0, true), Err("Recording too short".into()));
        assert_eq!(
            e(Ok(()), 0, 9, true),
            Err("No video arrived from the screen".into())
        );
        assert_eq!(
            e(Ok(()), 0, 9, false),
            Err("No video arrived from the screen".into())
        );
        let hr = "Recording failed (Windows 0x80004005)";
        assert_eq!(
            e(Err(hr.into()), 0, 9, true),
            Err(format!("{hr}. No file was kept"))
        );
        // A real error wins over "too short".
        assert_eq!(
            e(Err(hr.into()), 0, 0, true),
            Err(format!("{hr}. No file was kept"))
        );
        // Any other text (a refusal) is shown as it is, without a second full stop or a file remark.
        assert_eq!(
            e(Err("Needs the pack.".into()), 0, 9, true),
            Err("Needs the pack.".into())
        );
        // The window gave up waiting before any frame: its own text, not "no video".
        for up in [0, 9] {
            assert_eq!(
                e(Err(GAVE_UP.into()), 0, up, true),
                Err("The recorder did not finish in time and no video had arrived yet".into())
            );
        }
        // An error after data was written keeps the file; the window gave up waiting: still saved.
        assert_eq!(
            e(Err("boom.".into()), 5, 9, true),
            Err("boom. a.mp4 keeps what was recorded before".into())
        );
        assert_eq!(
            e(Err(GAVE_UP.into()), 5, 9, true),
            Ok(
                "Saved a.mp4, but the recorder did not finish in time; the last second may be missing"
                    .into()
            )
        );
    }

    #[test]
    fn exit_codes() {
        let g = Geo::new(r(0, 0, 10, 10), m(0, 0, 10, 10), None);
        let e = |res| RecState::at(Step::Done(res), g, true).exit_code();
        assert_eq!(e(Ok("x".into())), crate::EXIT_DONE);
        assert_eq!(e(Err("x".into())), crate::EXIT_CAPTURE);
        assert_eq!(e(Err(CANCELLED.into())), crate::EXIT_CANCELLED);
    }

    // ---- bar ----

    fn geo() -> Geo {
        Geo::new(r(100, 100, 400, 300), m(0, 0, 1920, 1080), None)
    }

    #[test]
    fn bar_starts_armed_with_sound_off_and_no_border_once_done() {
        let st = RecState::new(geo(), true);
        assert_eq!(st.audio, Audio::default(), "consent is per recording");
        assert!(matches!(st.step, Step::Armed) && !st.collapsed);
        assert_eq!(st.border().len(), 4);
        assert_eq!(st.exit_code(), crate::EXIT_CANCELLED);
        let done = RecState::at(Step::Done(Ok("x".into())), geo(), true);
        assert!(
            done.border().is_empty(),
            "no border once the recording is over"
        );
        // A whole screen has no border at all.
        let full = Geo::new(r(0, 0, 1920, 1080), m(0, 0, 1920, 1080), None);
        assert!(RecState::new(full, true).border().is_empty());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_bar_s_sound_choice_reaches_the_pipeline() {
        let go = |audio| {
            let j = job_for(
                &geo(),
                audio,
                true,
                PathBuf::from("/x.mp4"),
                false,
                Arc::default(),
            );
            assert_eq!((j.rect, j.mon, j.audio), (geo().rect, geo().mon, audio));
            pipeline(Source::X11, j.rect, j.mon, j.audio, j.cursor)
                .unwrap()
                .join(" ")
        };
        let off = go(Audio::default());
        assert!(!off.contains("pulsesrc"), "{off}");
        let mic = go(Audio {
            mic: true,
            sys: false,
        });
        assert!(
            mic.contains("device=@DEFAULT_SOURCE@") && !mic.contains("@DEFAULT_MONITOR@"),
            "{mic}"
        );
        let sys = go(Audio {
            mic: false,
            sys: true,
        });
        assert!(
            sys.contains("device=@DEFAULT_MONITOR@") && !sys.contains("@DEFAULT_SOURCE@"),
            "{sys}"
        );
        let both = go(Audio {
            mic: true,
            sys: true,
        });
        assert!(
            both.contains("audiomixer") && both.matches("pulsesrc").count() == 2,
            "{both}"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_cursor_setting_reaches_the_job_and_leaves_consent_alone() {
        for cursor in [true, false] {
            let st = RecState::new(geo(), cursor);
            assert_eq!((st.cursor, st.audio), (cursor, Audio::default()));
            let j = job_for(
                &geo(),
                st.audio,
                st.cursor,
                PathBuf::from("/x.mp4"),
                false,
                Arc::default(),
            );
            assert_eq!(j.cursor, cursor);
            let line = pipeline(Source::X11, j.rect, j.mon, j.audio, j.cursor)
                .unwrap()
                .join(" ");
            assert_eq!(line.contains("show-pointer=true"), cursor, "{line}");
        }
    }

    #[test]
    fn a_cursor_refusal_ends_the_armed_bar_before_start() {
        let (tx, rx) = mpsc::channel();
        let (mut step, mut probe) = (Step::Armed, Some(rx));
        assert!(poll_probe(&mut step, &mut probe), "still waiting");
        assert!(matches!(step, Step::Armed));
        tx.send(Err("This desktop cannot hide the mouse cursor.".into()))
            .unwrap();
        assert!(!poll_probe(&mut step, &mut probe));
        assert!(probe.is_none());
        assert!(matches!(&step, Step::Done(Err(m)) if m.contains("cannot hide")));
        // ok answer: nothing changes
        let (tx, rx) = mpsc::channel();
        let (mut step, mut probe) = (Step::Armed, Some(rx));
        tx.send(Ok(())).unwrap();
        poll_probe(&mut step, &mut probe);
        assert!(matches!(step, Step::Armed) && probe.is_none());
    }

    #[cfg(windows)]
    #[test]
    fn save_dialog_title_has_no_sound_on_windows() {
        assert_eq!(dialog_title(Audio::default()), "Save recording");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn save_dialog_title_states_the_sound_choice() {
        assert_eq!(
            dialog_title(Audio::default()),
            "Save recording (microphone OFF, system sound OFF)"
        );
        assert_eq!(
            dialog_title(Audio {
                mic: true,
                sys: false
            }),
            "Save recording (microphone ON, system sound OFF)"
        );
        assert_eq!(
            dialog_title(Audio {
                mic: false,
                sys: true
            }),
            "Save recording (microphone OFF, system sound ON)"
        );
    }

    // ---- token ----

    #[cfg(target_os = "linux")]
    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("snipfast-rec-{}-{tag}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn token_path_order() {
        let o = |s: &str| Some(OsString::from(s));
        assert_eq!(
            token_path(o("/st"), o("/h"), 0),
            Some("/st/snipfast/screencast-0.token".into())
        );
        assert_eq!(
            token_path(o("rel"), o("/h"), 2),
            Some("/h/.local/state/snipfast/screencast-2.token".into())
        );
        assert_eq!(token_path(None, None, 0), None);
        assert_eq!(token_path(o("rel"), o("rel"), 0), None);
        // One file per monitor, and never the old single-token name.
        assert_ne!(token_path(o("/st"), None, 0), token_path(o("/st"), None, 1));
        assert_eq!(
            old_token_path(o("/st"), None),
            Some("/st/snipfast/screencast.token".into())
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn old_token_is_deleted() {
        let base = tmp("oldtok");
        let dir = base.join("snipfast");
        fs::create_dir_all(&dir).unwrap();
        let (old, new, other) = (
            dir.join("screencast.token"),
            dir.join("screencast-0.token"),
            base.join("keep"),
        );
        for f in [&old, &new, &other] {
            fs::write(f, "tok").unwrap();
        }
        let st = Some(base.clone().into_os_string());
        remove_old_token(st.clone(), None);
        assert!(!old.exists() && new.exists() && other.exists());
        // A symlink is removed itself, never its target.
        std::os::unix::fs::symlink(&other, &old).unwrap();
        remove_old_token(st.clone(), None);
        assert!(!old.exists() && other.exists());
        remove_old_token(st, None); // already gone: fine
        remove_old_token(None, None);
        fs::remove_dir_all(&base).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn token_round_trip_and_rejections() {
        let base = tmp("tok");
        let p = base.join("snipfast").join("screencast.token");
        write_token(&p, "abc-123_DEF").unwrap();
        let mode = |q: &Path| fs::symlink_metadata(q).unwrap().mode() & 0o777;
        assert_eq!((mode(&p), mode(p.parent().unwrap())), (0o600, 0o700));
        assert_eq!(read_token(&p), Some("abc-123_DEF".into()));
        // Overwrite works (rename over the old file).
        write_token(&p, "second").unwrap();
        assert_eq!(read_token(&p), Some("second".into()));
        // Readable by others: rejected and deleted.
        fs::set_permissions(&p, fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(read_token(&p), None);
        assert!(!p.exists());
        // Symlink: rejected (the link is removed, never the target).
        let target = base.join("target");
        fs::write(&target, "tok").unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).unwrap();
        std::os::unix::fs::symlink(&target, &p).unwrap();
        assert_eq!(read_token(&p), None);
        assert!(target.exists());
        // Too big, NUL, space, empty.
        for bad in [vec![b'a'; 4097], b"a\0b".to_vec(), b"a b".to_vec(), vec![]] {
            fs::write(&p, &bad).unwrap();
            fs::set_permissions(&p, fs::Permissions::from_mode(0o600)).unwrap();
            assert_eq!(read_token(&p), None);
        }
        // A folder others can write to is refused.
        let dir = p.parent().unwrap();
        fs::set_permissions(dir, fs::Permissions::from_mode(0o777)).unwrap();
        assert!(write_token(&p, "x").is_err());
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
        fs::remove_dir_all(&base).unwrap();
    }

    // ---- output file ----

    #[cfg(target_os = "linux")]
    #[test]
    fn open_output_rules() {
        let d = tmp("out");
        let f = d.join("a.mp4");
        drop(open_output(&f, false).unwrap());
        assert_eq!(
            fs::metadata(&f).unwrap().mode() & 0o777 & !0o022,
            0o644 & !0o022
        );
        // An existing file is truncated and keeps its mode.
        fs::write(&f, b"old").unwrap();
        fs::set_permissions(&f, fs::Permissions::from_mode(0o600)).unwrap();
        drop(open_output(&f, false).unwrap());
        assert_eq!(fs::metadata(&f).unwrap().len(), 0);
        assert_eq!(fs::metadata(&f).unwrap().mode() & 0o777, 0o600);
        // A symlink or a folder is refused and nothing behind the link is touched.
        let t = d.join("t");
        fs::write(&t, b"keep").unwrap();
        std::os::unix::fs::symlink(&t, d.join("l.mp4")).unwrap();
        assert!(open_output(&d.join("l.mp4"), false).is_err());
        assert_eq!(fs::read(&t).unwrap(), b"keep");
        assert!(open_output(&d, false).is_err());
        // An appended name never reuses a file: an existing one (or a link) is refused and left alone.
        assert!(open_output(&f, true).is_err());
        assert!(open_output(&d.join("l.mp4"), true).is_err());
        assert_eq!(fs::read(&t).unwrap(), b"keep");
        let dangling = d.join("dangling.mp4");
        std::os::unix::fs::symlink(d.join("nowhere"), &dangling).unwrap();
        assert!(open_output(&dangling, true).is_err() && !d.join("nowhere").exists());
        drop(open_output(&d.join("new.mp4"), true).unwrap());
        assert!(d.join("new.mp4").is_file());
        fs::remove_dir_all(&d).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn empty_cleanup_rules() {
        let d = tmp("clean");
        let f = d.join("e.mp4");
        // 0 bytes, same file: deleted.
        let h = open_output(&f, false).unwrap();
        empty_cleanup(&h, &f);
        assert!(!f.exists());
        // 0 bytes but the path now names another file: kept.
        let h = open_output(&f, false).unwrap();
        fs::remove_file(&f).unwrap();
        fs::write(&f, b"someone else").unwrap();
        empty_cleanup(&h, &f);
        assert!(f.exists());
        // Non-empty: kept.
        let mut h = open_output(&d.join("n.mp4"), false).unwrap();
        io::Write::write_all(&mut h, b"x").unwrap();
        empty_cleanup(&h, &d.join("n.mp4"));
        assert!(d.join("n.mp4").exists());
        fs::remove_dir_all(&d).unwrap();
    }

    // ---- integration: the real setpriv + gst-launch, videotestsrc as the screen ----

    #[cfg(target_os = "linux")]
    fn have_tools() -> bool {
        have_tools_for(NO_AUDIO)
    }

    /// The real setpriv + gst-launch and every element of the test pipeline; with audio also a private
    /// `XDG_RUNTIME_DIR` (the same refusal as launch).
    /// A cold GStreamer registry (a fresh CI runner) makes the first gst call rescan every plugin, which can take
    /// longer than the short limits below. Do that scan once, with a generous limit and the same empty environment
    /// the product uses, before any test measures a deadline.
    #[cfg(target_os = "linux")]
    fn warm_registry() {
        static WARM: std::sync::Once = std::sync::Once::new();
        WARM.call_once(|| {
            let uid = child::my_uid().unwrap();
            let dirs = child::search_dirs(std::env::var_os("PATH").as_deref());
            if let Some(p) = child::find(dirs, "gst-inspect-1.0", uid) {
                let _ = child::capture(Command::new(p), LISTING_MAX, Duration::from_secs(120));
            }
        });
    }

    #[cfg(target_os = "linux")]
    fn have_tools_for(a: Audio) -> bool {
        warm_registry();
        let uid = child::my_uid().unwrap();
        let dirs = child::search_dirs(std::env::var_os("PATH").as_deref());
        let ok = ["setpriv", "gst-launch-1.0", "gst-inspect-1.0"]
            .iter()
            .all(|n| child::find(dirs.clone(), n, uid).is_some())
            && child::find(dirs.clone(), "gst-inspect-1.0", uid)
                .and_then(|p| child::capture(Command::new(p), LISTING_MAX, LISTING_TIMEOUT))
                .map(|b| String::from_utf8_lossy(&b).into_owned())
                .is_some_and(|l| {
                    let mut need = needed_elements(Source::Test, a);
                    need.push("x264enc");
                    need.iter().all(|n| has_element(&l, n))
                });
        if !ok {
            eprintln!("skipped: gst-launch, setpriv or an element (x264enc, audio) is missing");
        }
        let rt = !a.any() || audio_env(std::env::var_os("XDG_RUNTIME_DIR"), uid).is_some();
        if !rt {
            eprintln!("skipped: XDG_RUNTIME_DIR is not a private folder of ours");
        }
        ok && rt
    }

    #[cfg(target_os = "linux")]
    fn start_test(path: &Path) -> Recorder {
        start_with(path, NO_AUDIO)
    }

    #[cfg(target_os = "linux")]
    fn start_with(path: &Path, audio: Audio) -> Recorder {
        let rx = start_job(Job {
            src: Source::Test,
            rect: r(0, 0, 320, 240),
            mon: m(0, 0, 320, 240),
            path: path.to_path_buf(),
            appended: false,
            audio,
            cursor: true,
            cancel: Arc::new(AtomicBool::new(false)),
        });
        rx.recv_timeout(Duration::from_secs(10)).unwrap().unwrap()
    }

    #[cfg(target_os = "linux")]
    fn wait_exit(rec: &mut Recorder, secs: u64) -> Option<ExitStatus> {
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(secs) {
            if let Some(s) = rec.poll() {
                return Some(s);
            }
            thread::sleep(Duration::from_millis(10));
        }
        None
    }

    #[cfg(target_os = "linux")]
    fn boxes(p: &Path) -> Vec<String> {
        let b = fs::read(p).unwrap();
        let (mut i, mut out) = (0usize, vec![]);
        while i + 8 <= b.len() {
            let size = u32::from_be_bytes(b[i..i + 4].try_into().unwrap()) as usize;
            out.push(String::from_utf8_lossy(&b[i + 4..i + 8]).into_owned());
            if size < 8 {
                break;
            }
            i += size;
        }
        out
    }

    #[cfg(target_os = "linux")]
    fn gone(pid: u32) -> bool {
        fs::read_to_string(format!("/proc/{pid}/stat"))
            .map(|s| s.rsplit(") ").next().is_some_and(|r| r.starts_with('Z')))
            .unwrap_or(true)
    }

    #[cfg(target_os = "linux")]
    fn wait_until(secs: u64, f: impl Fn() -> bool) -> bool {
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(secs) {
            if f() {
                return true;
            }
            thread::sleep(Duration::from_millis(20));
        }
        f()
    }

    /// Box types inside the top-level moov: one `trak` per stream.
    #[cfg(target_os = "linux")]
    fn moov_children(p: &Path) -> Vec<String> {
        let b = fs::read(p).unwrap();
        let (mut i, mut out) = (0usize, vec![]);
        while i + 8 <= b.len() {
            let size = u32::from_be_bytes(b[i..i + 4].try_into().unwrap()) as usize;
            if &b[i + 4..i + 8] == b"moov" {
                let (mut j, end) = (i + 8, (i + size).min(b.len()));
                while j + 8 <= end {
                    let s = u32::from_be_bytes(b[j..j + 4].try_into().unwrap()) as usize;
                    out.push(String::from_utf8_lossy(&b[j + 4..j + 8]).into_owned());
                    if s < 8 {
                        break;
                    }
                    j += s;
                }
            }
            if size < 8 {
                break;
            }
            i += size;
        }
        out
    }

    /// A finished recording is a plain MP4: moov after mdat, no fragments.
    #[cfg(target_os = "linux")]
    fn assert_plain_mp4(p: &Path) {
        let b = boxes(p);
        assert!(
            b.contains(&"moov".into()) && b.contains(&"mdat".into()),
            "boxes {b:?}"
        );
        assert!(!b.contains(&"moof".into()), "fragmented: {b:?}");
    }

    /// Plain or fragmented: a moov (the first one, or the final one) and media data.
    #[cfg(target_os = "linux")]
    fn assert_readable_mp4(p: &Path) {
        let b = boxes(p);
        assert!(
            b.contains(&"moov".into()) && b.contains(&"mdat".into()),
            "boxes {b:?}"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn test_source_stop_finalises() {
        if !have_tools() {
            return;
        }
        let d = tmp("stop");
        let f = d.join("t.mp4");
        let mut rec = start_test(&f);
        assert!(wait_until(5, || rec.bytes() > 0), "no first byte");
        thread::sleep(Duration::from_secs(1));
        let t = Instant::now();
        rec.stop();
        let st = wait_exit(&mut rec, 2).expect("did not exit within 2 s");
        assert!(st.success(), "{st:?}");
        assert!(t.elapsed() < Duration::from_secs(2));
        assert_plain_mp4(&f);
        drop(rec);
        assert!(f.exists(), "a finished file must survive the drop");
        fs::remove_dir_all(&d).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn audio_test_source_stop_finalises() {
        for (tag, audio) in [("mic", MIC), ("sys", SYS), ("both", BOTH)] {
            if !have_tools_for(audio) {
                return;
            }
            let d = tmp(&format!("aud-{tag}"));
            let f = d.join("t.mp4");
            let mut rec = start_with(&f, audio);
            assert!(wait_until(5, || rec.bytes() > 0), "{tag}: no first byte");
            thread::sleep(Duration::from_secs(1));
            let t = Instant::now();
            rec.stop();
            let st = wait_exit(&mut rec, 3).unwrap_or_else(|| panic!("{tag}: no exit in 3 s"));
            assert!(
                st.success() && t.elapsed() < Duration::from_secs(3),
                "{tag}: {st:?}"
            );
            assert_plain_mp4(&f);
            let tracks = moov_children(&f).iter().filter(|b| *b == "trak").count();
            assert_eq!(tracks, 2, "{tag}: video and audio tracks");
            drop(rec);
            fs::remove_dir_all(&d).unwrap();
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn audio_env_reaches_the_child_only_when_asked() {
        if !have_tools_for(MIC) {
            return;
        }
        let d = tmp("audenv");
        let rt = std::env::var_os("XDG_RUNTIME_DIR").unwrap();
        for (audio, want) in [
            (MIC, format!("XDG_RUNTIME_DIR={}\0", rt.to_string_lossy())),
            (NO_AUDIO, String::new()),
        ] {
            let f = d.join(format!("t{}.mp4", audio.mic as u8));
            let mut rec = start_with(&f, audio);
            let pid = rec.pid();
            assert!(wait_until(5, || rec.bytes() > 0), "no first byte");
            assert_eq!(
                fs::read(format!("/proc/{pid}/environ")).unwrap(),
                want.as_bytes(),
                "environment with {audio:?}"
            );
            rec.stop();
            wait_exit(&mut rec, 3);
        }
        fs::remove_dir_all(&d).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn audio_stop_immediately_and_drop() {
        if !have_tools_for(BOTH) {
            return;
        }
        let d = tmp("audnow");
        let mut rec = start_with(&d.join("a.mp4"), BOTH);
        rec.stop(); // R1 regression, with audio: no orphan, a finished file or an empty one
        // No latency claim here (stopped before the pipeline runs, so a cold registry scan counts): it must just end.
        let st = wait_exit(&mut rec, 30).expect("did not exit within 30 s");
        assert!(st.success() || rec.bytes() == 0, "{st:?}");
        drop(rec);
        let f = d.join("b.mp4");
        let rec = start_with(&f, BOTH);
        assert!(wait_until(5, || rec.bytes() > 0), "no first byte");
        thread::sleep(Duration::from_millis(500));
        let pid = rec.pid();
        drop(rec); // stops, waits for the exit, reaps
        assert!(gone(pid));
        assert_plain_mp4(&f);
        fs::remove_dir_all(&d).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn stop_immediately_finalises() {
        if !have_tools() {
            return;
        }
        let d = tmp("now");
        let f = d.join("t.mp4");
        let mut rec = start_test(&f);
        rec.stop(); // R1 regression: right after the exec wait. No orphan, and either a finished file or an empty one.
        // No latency claim here (stopped before the pipeline runs, so a cold registry scan counts): it must just end.
        let st = wait_exit(&mut rec, 30).expect("did not exit within 30 s");
        assert!(
            st.success() || rec.bytes() == 0,
            "{st:?} with {} bytes",
            rec.bytes()
        );
        drop(rec);
        fs::remove_dir_all(&d).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn drop_finalises() {
        if !have_tools() {
            return;
        }
        let d = tmp("drop");
        let f = d.join("t.mp4");
        let rec = start_test(&f);
        assert!(wait_until(5, || rec.bytes() > 0), "no first byte");
        thread::sleep(Duration::from_millis(500));
        let pid = rec.pid();
        drop(rec); // stops, waits for the exit, reaps
        assert!(gone(pid));
        assert_plain_mp4(&f);
        fs::remove_dir_all(&d).unwrap();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn child_env_and_fds() {
        if !have_tools() {
            return;
        }
        let d = tmp("env");
        let marker = d.join("marker");
        let held = File::create(&marker).unwrap(); // an fd of ours that must not reach the child
        let f = d.join("t.mp4");
        let mut rec = start_test(&f);
        let pid = rec.pid();
        assert!(wait_until(5, || rec.bytes() > 0), "no first byte");
        assert_eq!(
            fs::read(format!("/proc/{pid}/environ")).unwrap(),
            b"",
            "environment not empty"
        );
        assert_eq!(
            fs::read_link(format!("/proc/{pid}/cwd")).unwrap(),
            Path::new("/")
        );
        let status = fs::read_to_string(format!("/proc/{pid}/status")).unwrap();
        assert!(
            status
                .lines()
                .any(|l| l.replace('\t', "") == "NoNewPrivs:1"),
            "no_new_privs not set"
        );
        let fd0 = fs::read_link(format!("/proc/{pid}/fd/0")).unwrap();
        assert_eq!(
            fd0,
            Path::new("/dev/null"),
            "stdin is null without a portal"
        );
        assert_eq!(
            fs::read_link(format!("/proc/{pid}/fd/1")).unwrap(),
            f.canonicalize().unwrap()
        );
        for e in fs::read_dir(format!("/proc/{pid}/fd")).unwrap().flatten() {
            if let Ok(t) = fs::read_link(e.path()) {
                assert_ne!(
                    t,
                    marker.canonicalize().unwrap(),
                    "our fd leaked into the child"
                );
            }
        }
        rec.stop();
        wait_exit(&mut rec, 3);
        drop((held, rec));
        fs::remove_dir_all(&d).unwrap();
    }

    /// Helper for `kill9_finalises`: runs only when the parent test sets the variable.
    #[cfg(target_os = "linux")]
    #[test]
    fn kill9_helper() {
        let Some(out) = std::env::var_os("SNIPFAST_REC_HELPER_OUT") else {
            return;
        };
        let audio = if std::env::var_os("SNIPFAST_REC_HELPER_AUDIO").is_some() {
            BOTH
        } else {
            NO_AUDIO
        };
        let rec = start_with(Path::new(&out), audio);
        println!("GST_PID {}", rec.pid());
        thread::sleep(Duration::from_secs(120));
        drop(rec);
    }

    /// Kills the helper (and so, through pdeathsig, its gst child) if an assert fails first.
    #[cfg(target_os = "linux")]
    struct KillOnDrop(std::process::Child);
    #[cfg(target_os = "linux")]
    impl Drop for KillOnDrop {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn kill9_finalises() {
        kill9_case(false);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn kill9_finalises_with_audio() {
        kill9_case(true);
    }

    #[cfg(target_os = "linux")]
    fn kill9_case(audio: bool) {
        use std::io::{BufRead, BufReader};
        if !have_tools_for(if audio { BOTH } else { NO_AUDIO }) {
            return;
        }
        let d = tmp(if audio { "kill9a" } else { "kill9" });
        let f = d.join("t.mp4");
        let mut helper = KillOnDrop(
            Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "record::tests::kill9_helper",
                    "--nocapture",
                    "--test-threads=1",
                ])
                .env("SNIPFAST_REC_HELPER_OUT", &f)
                .envs(audio.then_some(("SNIPFAST_REC_HELPER_AUDIO", "1")))
                .stdout(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let mut lines = BufReader::new(helper.0.stdout.take().unwrap()).lines();
        let pid: u32 = lines
            .find_map(|l| l.ok()?.split_once("GST_PID ")?.1.trim().parse().ok())
            .expect("helper did not report a pid");
        // Kill only once the muxer has written its first moov (fragment-duration is 1 s): before that no SIGINT can
        // leave a readable file, whatever the code does.
        assert!(
            wait_until(15, || boxes(&f).contains(&"moov".into())),
            "no first moov"
        );
        thread::sleep(Duration::from_millis(300));
        helper.0.kill().unwrap(); // SIGKILL: no destructor runs in the helper
        let _ = helper.0.wait();
        assert!(
            wait_until(5, || gone(pid)),
            "gst-launch outlived a SIGKILLed snipfast"
        );
        // Not assert_plain_mp4: the kernel repeats the parent-death signal each time the helper's parent thread dies
        // and the child is handed to another thread of the dying process. gst-launch drops its SIGINT handler after
        // the first one, so a second SIGINT (it depends on thread exit order and load) kills it mid-EOS: the file
        // then stays fragmented (first moov, then moof fragments), which plays up to the last fragment.
        assert_readable_mp4(&f);
        fs::remove_dir_all(&d).unwrap();
    }
}
