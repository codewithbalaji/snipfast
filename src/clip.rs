//! Clipboard hand-off. `Clip` is created in `main`, outside `run_native`, so it outlives the window (R1).
//!
//! Linux: each copy runs `Clipboard::new()?.set().wait().image(..)` on its own thread. `wait()` serves the selection
//! until another app takes it, so `wait_exit` can keep the (windowless) process alive for that long.
//! Windows: the clipboard keeps the data without us, so copying is synchronous and `wait_exit` does nothing.
use arboard::{Clipboard, ImageData};
use image::RgbaImage;
use std::borrow::Cow;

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
}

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
/// Windows cloud sync is always excluded (S1).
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
        let s = cb.set().exclude_from_cloud();
        if history { s } else { s.exclude_from_history() }
    };
    match p {
        Payload::Image(data) => set.image(data),
        Payload::Text(t) => set.text(t),
    }
    .map_err(|e| e.to_string())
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
    pub fn copy(&mut self, img: Cow<RgbaImage>, history: bool) -> Result<(), String> {
        self.copy_payload(Payload::Image(image_data(img)), history)
    }

    /// Same rules as `copy` for text (clipboard history, Windows cloud exclusion). Never logged (S15).
    pub fn copy_text(&mut self, text: String, history: bool) -> Result<(), String> {
        self.copy_payload(Payload::Text(text), history)
    }

    fn copy_payload(&mut self, p: Payload, history: bool) -> Result<(), String> {
        let text = matches!(p, Payload::Text(_));
        #[cfg(target_os = "linux")]
        {
            self.start(text, std::thread::spawn(move || set(p, history)));
            Ok(())
        }
        #[cfg(windows)]
        {
            set(p, history)?;
            self.text_last = text;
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
    /// copied elsewhere, and false after a text copy so they never replace OCR text. Windows: otherwise always true
    /// (not tracked; M3 replaces it with the clipboard sequence number).
    pub fn owns(&mut self) -> bool {
        #[cfg(target_os = "linux")]
        {
            drain_finished(&mut self.serving, &mut self.failed);
            !self.text_last && !self.serving.is_empty()
        }
        #[cfg(windows)]
        !self.text_last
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
