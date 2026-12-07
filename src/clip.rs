//! Clipboard hand-off. `Clip` is created in `main`, outside `run_native`, so it outlives the window (R1).
//!
//! Linux: each copy runs `Clipboard::new()?.set().wait().image(..)` on its own thread. `wait()` serves the selection
//! until another app takes it, so `wait_exit` can keep the (windowless) process alive for that long.
//! Windows: the clipboard keeps the data without us, so copying is synchronous and `wait_exit` does nothing.
use arboard::{Clipboard, ImageData};
use image::RgbaImage;
use std::borrow::Cow;
use std::num::NonZeroU32;

#[cfg(target_os = "linux")]
type Serving = std::thread::JoinHandle<Result<(), String>>;

#[derive(Default)]
pub struct Clip {
    #[cfg(target_os = "linux")]
    serving: Vec<Serving>,
    /// First error from a serving thread that already ended, until `take_error` hands it out.
    #[cfg(target_os = "linux")]
    failed: Option<String>,
    /// The last copy was OCR text. Automatic image copies must not replace it (`owns` is false until the next image copy).
    /// Linux: set when the thread starts; a text thread that fails leaves `owns` false, which is the safe side.
    /// Windows: set only after the copy succeeded.
    text_last: bool,
    /// Windows: the clipboard sequence number just after our last successful copy. `owns` compares it with the current one.
    #[cfg(windows)]
    seq: Option<NonZeroU32>,
}

#[cfg_attr(not(windows), allow(dead_code))]
const CHANGED: &str =
    "The clipboard changed in another app, so the snip was not copied. Press Copy to copy it.";

/// Data of the private marker formats (cloud / history / monitor exclusions). Must be 4 bytes: clipboard-win writes
/// nothing for empty data, which would leave the format unmarked.
#[cfg_attr(not(windows), allow(dead_code))]
const MARK: [u8; 4] = 0u32.to_le_bytes();

/// What a copy puts on the clipboard.
enum Payload {
    Image(ImageData<'static>),
    Text(String),
}

/// Owned input moves its bytes; borrowed input is copied once.
fn image_data(img: Cow<RgbaImage>) -> ImageData<'static> {
    ImageData {
        width: img.width() as usize,
        height: img.height() as usize,
        bytes: img.into_owned().into_raw().into(),
    }
}

/// Set the payload and, on Linux, block serving it until another app replaces it.
/// `history == false` asks clipboard managers (Linux) / Windows clipboard history not to keep it.
/// Windows cloud sync is always excluded (S1). Windows images go through `set_image_windows` instead, so on
/// Windows `set` only receives text.
fn set(p: Payload, history: bool) -> Result<(), String> {
    let mut cb = Clipboard::new().map_err(|e| e.to_string())?;
    #[cfg(target_os = "linux")]
    let set = {
        use arboard::SetExtLinux;
        let s = cb.set().wait();
        if history { s } else { s.exclude_from_history() }
    };
    #[cfg(windows)]
    let set = {
        use arboard::SetExtWindows;
        // arboard skips a marker whose format cannot be registered; register first and fail closed (as images do).
        // shortcut: arboard writes the text before the markers, so a marker write that fails after it (a logic error
        // per arboard) leaves the text unmarked; switch to our own writer like set_image_windows if that is ever reported.
        format_id("CanUploadToCloudClipboard")?;
        if !history {
            format_id("CanIncludeInClipboardHistory")?;
            format_id("ExcludeClipboardContentFromMonitorProcessing")?;
        }
        let s = cb.set().exclude_from_cloud();
        if history {
            s
        } else {
            s.exclude_from_history().exclude_from_monitoring()
        }
    };
    match p {
        Payload::Image(data) => set.image(data),
        Payload::Text(t) => set.text(t),
    }
    .map_err(|e| e.to_string())
}

/// Registers (or looks up) a clipboard format by name.
#[cfg(windows)]
fn format_id(n: &str) -> Result<u32, String> {
    clipboard_win::register_format(n)
        .map(NonZeroU32::get)
        .ok_or_else(|| format!("Could not register the {n} clipboard format"))
}

/// Windows image copy in one clipboard session. arboard's image path writes no exclusion markers and opens the
/// clipboard twice, so Win+V and cloud sync would see the snip. `expect` (automatic copies): only replace the
/// clipboard if its sequence number is still ours, checked with the clipboard open so nobody can change it meanwhile.
#[cfg(windows)]
fn set_image_windows(
    d: &ImageData,
    history: bool,
    expect: Option<NonZeroU32>,
) -> Result<(), String> {
    use image::{ExtendedColorType, ImageEncoder, codecs::png::PngEncoder};
    // Everything that can fail without touching the clipboard happens before it is opened.
    let mut marks = vec![format_id("CanUploadToCloudClipboard")?];
    if !history {
        marks.push(format_id("CanIncludeInClipboardHistory")?);
        marks.push(format_id("ExcludeClipboardContentFromMonitorProcessing")?);
    }
    let png_f = format_id("PNG")?;
    let (w, h) = (
        u32::try_from(d.width).map_err(|_| "The image is too large for the clipboard.")?,
        u32::try_from(d.height).map_err(|_| "The image is too large for the clipboard.")?,
    );
    let mut png = Vec::new();
    PngEncoder::new(&mut png)
        .write_image(&d.bytes, w, h, ExtendedColorType::Rgba8)
        .map_err(|e| format!("Could not encode the image: {e}"))?;
    let dib = dibv5(w, h, &d.bytes).ok_or("The image is too large for the clipboard.")?;

    let _open = clipboard_win::Clipboard::new_attempts(5)
        .map_err(|e| format!("The clipboard is busy: {e}"))?;
    if expect.is_some() && clipboard_win::raw::seq_num() != expect {
        return Err(CHANGED.into());
    }
    // Markers first: if a data write and the cleanup after it both fail, the image cannot be left on the clipboard
    // unmarked. PNG before CF_DIBV5 as arboard does. The markers are private registered formats; consumers that
    // read formats by position are not verified.
    // shortcut: our own writer instead of arboard's; delete it once an arboard release marks images (upstream issue).
    let write = || -> clipboard_win::SysResult<()> {
        clipboard_win::raw::empty()?;
        for f in &marks {
            clipboard_win::raw::set_without_clear(*f, &MARK)?;
        }
        clipboard_win::raw::set_without_clear(png_f, &png)?;
        clipboard_win::raw::set_without_clear(clipboard_win::formats::CF_DIBV5, &dib)
    };
    write().map_err(|e| {
        let _ = clipboard_win::raw::empty();
        format!("Copy failed: {e}")
    })
}

/// BITMAPV5HEADER + bottom-up BGRA rows, the same bytes arboard writes for CF_DIBV5. None if the size does not fit.
#[cfg_attr(not(windows), allow(dead_code))]
fn dibv5(w: u32, h: u32, rgba: &[u8]) -> Option<Vec<u8>> {
    // Zero would panic in chunks_exact below; the header fields are signed, so w and h must fit i32.
    if w == 0 || h == 0 || i32::try_from(w).is_err() || i32::try_from(h).is_err() {
        return None;
    }
    let len = (w as usize).checked_mul(h as usize)?.checked_mul(4)?;
    if rgba.len() != len {
        return None;
    }
    let size = u32::try_from(len).ok()?;
    #[rustfmt::skip]
    let header: [u32; 31] = [
        124, w, h, 0x0020_0001, // size, width, +height (bottom-up), planes 1 | 32 bpp
        3, size, 0, 0, 0, 0,                    // BI_BITFIELDS, image size, pels per meter x2, colors used, important
        0x00ff_0000, 0x0000_ff00, 0x0000_00ff, 0xff00_0000, // R G B A masks
        0x7352_4742,                            // LCS_sRGB
        0, 0, 0, 0, 0, 0, 0, 0, 0,              // endpoints (ignored for sRGB)
        0, 0, 0,                                // gamma
        4, 0, 0, 0,                             // LCS_GM_IMAGES, profile data, profile size, reserved
    ];
    let mut o = Vec::with_capacity(124 + len);
    o.extend(header.iter().flat_map(|x| x.to_le_bytes()));
    for row in rgba.chunks_exact(w as usize * 4).rev() {
        for px in row.as_chunks::<4>().0 {
            o.extend([px[2], px[1], px[0], px[3]]);
        }
    }
    Some(o)
}

/// Whether the clipboard is still the one our last copy made: not text, we copied, and nothing changed it since.
#[cfg_attr(not(windows), allow(dead_code))]
fn owned(text_last: bool, ours: Option<NonZeroU32>, now: Option<NonZeroU32>) -> bool {
    !text_last && ours.is_some() && ours == now
}

impl Clip {
    /// Track a new serving thread. Errors from older, ended copies are dropped: they must not mark this one failed.
    #[cfg(target_os = "linux")]
    fn start(&mut self, text: bool, h: Serving) {
        drain_finished(&mut self.serving, &mut self.failed);
        self.failed = None;
        self.text_last = text;
        self.serving.push(h);
    }

    /// Linux: starts a serving thread and returns at once. Earlier threads stay in the list: arboard may end either
    /// one first when we set again in-process, and `wait_exit` must join whichever still serves.
    /// Failures show up later through `take_error`.
    /// Windows: synchronous. `auto` (idle and flush copies) may only replace our own last copy; otherwise Err(CHANGED).
    /// The first copy and the explicit Copy pass false. Linux ignores it (`owns` is checked by the caller).
    pub fn copy(&mut self, img: Cow<RgbaImage>, history: bool, auto: bool) -> Result<(), String> {
        self.copy_payload(Payload::Image(image_data(img)), history, auto)
    }

    /// Same rules as `copy` for text (clipboard history, Windows cloud exclusion). Never logged (S15).
    pub fn copy_text(&mut self, text: String, history: bool) -> Result<(), String> {
        self.copy_payload(Payload::Text(text), history, false)
    }

    fn copy_payload(&mut self, p: Payload, history: bool, auto: bool) -> Result<(), String> {
        let text = matches!(p, Payload::Text(_));
        #[cfg(target_os = "linux")]
        {
            // shortcut: Linux has the same narrow check-then-set gap; close it if a user reports an overwrite.
            let _ = auto;
            self.start(text, std::thread::spawn(move || set(p, history)));
            Ok(())
        }
        #[cfg(windows)]
        {
            // Automatic copies only replace our own last copy; checked again with the clipboard open (locked).
            let expect = if auto {
                Some(self.seq.ok_or_else(|| CHANGED.to_string())?)
            } else {
                None
            };
            match p {
                Payload::Image(d) => set_image_windows(&d, history, expect)?,
                Payload::Text(_) => set(p, history)?, // arboard's text path applies the exclusions
            }
            self.text_last = text;
            // shortcut: read just after CloseClipboard, so a copy elsewhere in that instant would count as ours; recheck if reported.
            self.seq = clipboard_win::raw::seq_num();
            Ok(())
        }
    }

    /// Some(err) if a serving thread already ended with an error (e.g. no display). Other end states give None.
    pub fn take_error(&mut self) -> Option<String> {
        #[cfg(target_os = "linux")]
        {
            drain_finished(&mut self.serving, &mut self.failed);
            self.failed.take()
        }
        #[cfg(windows)]
        None
    }

    /// True while a copy of ours is still the clipboard owner (Linux: a serving thread has not ended, which happens
    /// when another app takes the clipboard). Automatic copies check this so they never overwrite something the user
    /// copied elsewhere, and false after a text copy so they never replace OCR text. Windows: true while the clipboard
    /// sequence number is still the one our last copy left.
    pub fn owns(&mut self) -> bool {
        #[cfg(target_os = "linux")]
        {
            drain_finished(&mut self.serving, &mut self.failed);
            !self.text_last && !self.serving.is_empty()
        }
        #[cfg(windows)]
        owned(self.text_last, self.seq, clipboard_win::raw::seq_num())
    }

    /// After `run_native`: keep serving the last copy until another app takes the clipboard.
    /// `max_mins > 0` gives up after that long (process exit then drops the clipboard; nothing is cleared).
    pub fn wait_exit(&mut self, max_mins: u32) {
        #[cfg(target_os = "linux")]
        {
            use std::time::{Duration, Instant};
            // One deadline for all threads, not one per thread.
            let deadline = (max_mins > 0)
                .then(|| Instant::now() + Duration::from_secs(u64::from(max_mins) * 60));
            for h in self.serving.drain(..) {
                let left = deadline.map(|d| d.saturating_duration_since(Instant::now()));
                if let Some(Err(e)) = join_within(h, left) {
                    eprintln!("snipfast: clipboard: {e}");
                }
            }
        }
        #[cfg(windows)]
        let _ = max_mins;
    }
}

/// Join the finished threads and drop them from the list; remember the first error.
#[cfg(target_os = "linux")]
fn drain_finished(serving: &mut Vec<Serving>, failed: &mut Option<String>) {
    let (done, running) = std::mem::take(serving)
        .into_iter()
        .partition(|h| h.is_finished());
    *serving = running;
    for h in done {
        if let Some(Err(e)) = join_within(h, None) {
            failed.get_or_insert(e);
        }
    }
}

/// Join `h`. With a limit, poll and give up when it passes (None). A panicked thread counts as an error.
#[cfg(target_os = "linux")]
fn join_within(h: Serving, limit: Option<std::time::Duration>) -> Option<Result<(), String>> {
    use std::time::{Duration, Instant};
    if let Some(limit) = limit {
        let deadline = Instant::now() + limit;
        while !h.is_finished() {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return None;
            }
            std::thread::sleep(left.min(Duration::from_millis(250)));
        }
    }
    Some(
        h.join()
            .unwrap_or_else(|_| Err("the clipboard thread panicked".into())),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_data_keeps_size_and_pixels() {
        let img = RgbaImage::from_fn(3, 2, |x, y| image::Rgba([x as u8, y as u8, 7, 255]));
        let d = image_data(Cow::Borrowed(&img));
        assert_eq!((d.width, d.height), (3, 2));
        assert_eq!(&d.bytes[..], img.as_raw().as_slice());
    }

    #[test]
    fn image_data_moves_owned_bytes() {
        let img = RgbaImage::new(3, 2);
        let ptr = img.as_raw().as_ptr();
        let d = image_data(Cow::Owned(img));
        assert_eq!(
            d.bytes.as_ptr(),
            ptr,
            "an owned (cropped) image is not cloned"
        );
    }

    #[test]
    fn dibv5_header_and_rows() {
        let rgba: Vec<u8> = (0..16).collect(); // 2x2: row 0 = px 0,1; row 1 = px 2,3
        let d = dibv5(2, 2, &rgba).unwrap();
        let u32_at = |i: usize| u32::from_le_bytes(d[i..i + 4].try_into().unwrap());
        assert_eq!(d.len(), 140);
        assert_eq!((u32_at(0), u32_at(4), u32_at(8)), (124, 2, 2)); // size, width, height (+ = bottom-up)
        assert_eq!(&d[12..16], &[1, 0, 32, 0]); // planes 1, bpp 32
        assert_eq!((u32_at(16), u32_at(20)), (3, 16)); // BI_BITFIELDS, image size
        assert_eq!(
            [u32_at(40), u32_at(44), u32_at(48), u32_at(52)],
            [0x00ff_0000, 0x0000_ff00, 0x0000_00ff, 0xff00_0000]
        );
        assert_eq!(u32_at(56), 0x7352_4742); // LCS_sRGB
        assert_eq!(u32_at(108), 4); // intent
        assert_eq!(&d[124..128], &[10, 9, 8, 11]); // first output row = source bottom row, BGRA
        assert_eq!(&d[132..136], &[2, 1, 0, 3]);
        assert_eq!(dibv5(2, 2, &[0; 15]), None);
        assert_eq!(dibv5(0, 1, &[]), None);
        assert_eq!(dibv5(1, 0, &[]), None);
    }

    #[test]
    fn mark_is_a_four_byte_zero_dword() {
        assert_eq!(MARK, [0, 0, 0, 0]);
    }

    #[cfg(windows)]
    #[test]
    fn format_id_registers_a_marker() {
        assert!(format_id("CanUploadToCloudClipboard").is_ok());
    }

    #[test]
    fn owned_needs_our_number_unchanged() {
        let n = |v| NonZeroU32::new(v);
        assert!(owned(false, n(5), n(5)));
        assert!(!owned(false, n(5), n(6)), "changed since our copy");
        assert!(!owned(true, n(5), n(5)), "text was last");
        assert!(!owned(false, None, None), "no copy yet");
        assert!(!owned(false, n(5), None), "no access to the number");
    }

    #[cfg(target_os = "linux")]
    mod join {
        use super::super::*;
        use std::sync::mpsc;
        use std::time::{Duration, Instant};

        #[test]
        fn returns_the_thread_result() {
            let ok = std::thread::spawn(|| Ok(()));
            assert_eq!(join_within(ok, None), Some(Ok(())));
            let bad = std::thread::spawn(|| Err("no display".to_string()));
            assert_eq!(
                join_within(bad, Some(Duration::from_secs(5))),
                Some(Err("no display".into()))
            );
        }

        #[test]
        fn gives_up_after_the_limit_and_leaves_the_thread_alone() {
            let (tx, rx) = mpsc::channel::<()>();
            let h = std::thread::spawn(move || rx.recv().map_err(|e| e.to_string()));
            let t = Instant::now();
            assert_eq!(join_within(h, Some(Duration::from_millis(100))), None);
            assert!(t.elapsed() < Duration::from_secs(2));
            drop(tx); // let the detached thread end
        }

        #[test]
        fn drain_keeps_running_threads_and_the_first_error() {
            let (tx, rx) = mpsc::channel::<()>();
            let running = std::thread::spawn(move || rx.recv().map_err(|e| e.to_string()));
            let bad = std::thread::spawn(|| Err("first".to_string()));
            let bad2 = std::thread::spawn(|| Err("second".to_string()));
            while !(bad.is_finished() && bad2.is_finished()) {
                std::thread::sleep(Duration::from_millis(5));
            }
            let (mut serving, mut failed) = (vec![bad, running, bad2], None);
            drain_finished(&mut serving, &mut failed);
            assert_eq!((serving.len(), failed.as_deref()), (1, Some("first")));
            drop(tx);
            let h = serving.pop().unwrap();
            assert!(join_within(h, Some(Duration::from_secs(5))).is_some());
        }

        #[test]
        fn start_drops_an_older_copys_error() {
            let bad = std::thread::spawn(|| Err("old".to_string()));
            while !bad.is_finished() {
                std::thread::sleep(Duration::from_millis(5));
            }
            let mut clip = Clip {
                serving: vec![bad],
                ..Default::default()
            };
            let (tx, rx) = mpsc::channel::<()>();
            clip.start(
                false,
                std::thread::spawn(move || rx.recv().map_err(|e| e.to_string())),
            );
            assert_eq!((clip.serving.len(), clip.take_error()), (1, None));
            drop(tx);
            clip.wait_exit(1);
        }

        #[test]
        fn owns_while_a_serving_thread_runs_and_keeps_its_error() {
            let mut clip = Clip::default();
            assert!(!clip.owns());
            let (tx, rx) = mpsc::channel::<()>();
            clip.start(
                false,
                std::thread::spawn(move || rx.recv().map_err(|e| e.to_string())),
            );
            assert!(clip.owns());
            drop(tx); // the thread ends (and fails, as the sender is gone): another app took the clipboard
            let t = Instant::now();
            while clip.owns() && t.elapsed() < Duration::from_secs(5) {
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(!clip.owns());
            assert!(
                clip.take_error().is_some(),
                "owns() must not swallow the error take_error reports"
            );
        }

        #[test]
        fn owns_is_false_after_a_text_copy() {
            // Fake serving threads only: no real clipboard.
            let mut clip = Clip::default();
            let (tx, rx) = mpsc::channel::<()>();
            clip.start(
                true,
                std::thread::spawn(move || rx.recv().map_err(|e| e.to_string())),
            );
            assert!(
                !clip.owns(),
                "text must not be replaced by an automatic copy"
            );
            let (tx2, rx2) = mpsc::channel::<()>();
            clip.start(
                false,
                std::thread::spawn(move || rx2.recv().map_err(|e| e.to_string())),
            );
            assert!(clip.owns(), "a later image copy owns the clipboard again");
            drop((tx, tx2));
            clip.wait_exit(1);
        }

        #[test]
        fn a_panic_is_an_error() {
            let h = std::thread::spawn(|| -> Result<(), String> { panic!("boom") });
            assert!(matches!(join_within(h, None), Some(Err(_))));
        }
    }
}
