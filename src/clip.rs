//! Clipboard hand-off. `Clip` is created in `main`, outside `run_native`, so it outlives the window (R1).
//!
//! Linux: each copy runs `Clipboard::new()?.set().wait().image(..)` on its own thread. `wait()` serves the selection
//! until another app takes it, so `wait_exit` can keep the (windowless) process alive for that long.
//! Windows: the clipboard keeps the data without us, so copying is synchronous and `wait_exit` does nothing.
use arboard::{Clipboard, ImageData};
use image::RgbaImage;

#[cfg(target_os = "linux")]
type Serving = std::thread::JoinHandle<Result<(), String>>;

#[derive(Default)]
pub struct Clip {
    #[cfg(target_os = "linux")]
    serving: Option<Serving>,
}

fn image_data(img: &RgbaImage) -> ImageData<'static> {
    ImageData { width: img.width() as usize, height: img.height() as usize, bytes: img.as_raw().clone().into() }
}

/// Set the image and, on Linux, block serving it until another app replaces it.
/// `history == false` asks clipboard managers (Linux) / Windows clipboard history not to keep it.
/// Windows cloud sync is always excluded (S1).
fn set_image(data: ImageData<'static>, history: bool) -> Result<(), String> {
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
    set.image(data).map_err(|e| e.to_string())
}

impl Clip {
    /// Linux: starts the serving thread and returns at once. The previous thread is detached; arboard wakes it when we
    /// set again in-process. Failures show up later through `take_error`.
    pub fn copy(&mut self, img: &RgbaImage, history: bool) -> Result<(), String> {
        let data = image_data(img);
        #[cfg(target_os = "linux")]
        {
            self.serving = Some(std::thread::spawn(move || set_image(data, history)));
            Ok(())
        }
        #[cfg(windows)]
        set_image(data, history)
    }

    /// Some(err) if the serving thread already ended with an error (e.g. no display). Other end states give None.
    pub fn take_error(&mut self) -> Option<String> {
        #[cfg(target_os = "linux")]
        if self.serving.as_ref().is_some_and(|h| h.is_finished()) {
            return match self.serving.take()?.join() {
                Ok(r) => r.err(),
                Err(_) => Some("the clipboard thread panicked".into()),
            };
        }
        None
    }

    /// After `run_native`: keep serving the last copy until another app takes the clipboard.
    /// `max_mins > 0` gives up after that long (process exit then drops the clipboard; nothing is cleared).
    pub fn wait_exit(&mut self, max_mins: u32) {
        #[cfg(target_os = "linux")]
        if let Some(h) = self.serving.take() {
            let limit = (max_mins > 0).then(|| std::time::Duration::from_secs(u64::from(max_mins) * 60));
            if let Some(Err(e)) = join_within(h, limit) {
                eprintln!("snip: clipboard: {e}");
            }
        }
        #[cfg(windows)]
        let _ = max_mins;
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
    Some(h.join().unwrap_or_else(|_| Err("the clipboard thread panicked".into())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_data_keeps_size_and_pixels() {
        let img = RgbaImage::from_fn(3, 2, |x, y| image::Rgba([x as u8, y as u8, 7, 255]));
        let d = image_data(&img);
        assert_eq!((d.width, d.height), (3, 2));
        assert_eq!(&d.bytes[..], img.as_raw().as_slice());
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
            assert_eq!(join_within(bad, Some(Duration::from_secs(5))), Some(Err("no display".into())));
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
        fn a_panic_is_an_error() {
            let h = std::thread::spawn(|| -> Result<(), String> { panic!("boom") });
            assert!(matches!(join_within(h, None), Some(Err(_))));
        }
    }
}
