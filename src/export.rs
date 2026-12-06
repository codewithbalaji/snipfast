use image::{
    ImageEncoder, RgbImage, RgbaImage, codecs::jpeg::JpegEncoder, codecs::png::PngEncoder,
};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Format {
    Png,
    Jpg,
}

/// From extension (case-insensitive). None/unknown -> Png with ".png" appended; `appended` is true then.
pub fn format_for(path: &Path) -> (Format, PathBuf, bool) {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    match ext.as_deref() {
        Some("png") => (Format::Png, path.to_path_buf(), false),
        Some("jpg" | "jpeg") => (Format::Jpg, path.to_path_buf(), false),
        _ => {
            let mut s = path.as_os_str().to_owned();
            s.push(".png");
            (Format::Png, PathBuf::from(s), true)
        }
    }
}

/// Composite over white, drop alpha.
pub fn flatten_on_white(img: &RgbaImage) -> RgbImage {
    RgbImage::from_fn(img.width(), img.height(), |x, y| {
        let [r, g, b, a] = img.get_pixel(x, y).0;
        let a = a as u32;
        let mix = |c: u8| ((c as u32 * a + 255 * (255 - a) + 127) / 255) as u8;
        image::Rgb([mix(r), mix(g), mix(b)])
    })
}

/// JPG quality 90, alpha flattened on white.
pub fn encode(img: &RgbaImage, f: Format) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    match f {
        Format::Png => PngEncoder::new(&mut out)
            .write_image(
                img.as_raw(),
                img.width(),
                img.height(),
                image::ExtendedColorType::Rgba8,
            )
            .map_err(|e| format!("PNG encode failed: {e}"))?,
        Format::Jpg => JpegEncoder::new_with_quality(&mut out, 90)
            .encode_image(&flatten_on_white(img))
            .map_err(|e| format!("JPEG encode failed: {e}"))?,
    }
    Ok(out)
}

static COUNTER: AtomicU32 = AtomicU32::new(0);

/// Atomic, symlink-safe write: O_EXCL temp in the same dir, sync, rename. Mode: an existing regular file keeps its
/// permission bits (no setuid/sticky); otherwise 0644 minus the umask.
pub fn save_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    save_atomic_mode(path, bytes, 0o644)
}

/// `save_atomic` with the mode of a new file (Unix; Windows ignores it). An existing file still keeps its own bits.
pub fn save_atomic_mode(path: &Path, bytes: &[u8], new_mode: u32) -> Result<(), String> {
    save_atomic_io(path, bytes, new_mode)
        .map_err(|e| format!("Could not save {}: {e}", path.display()))
}

/// `save_atomic_mode` with the raw io error, for callers that show their own short words (the Settings card).
/// The temp file is removed only when this call created it.
pub fn save_atomic_io(path: &Path, bytes: &[u8], new_mode: u32) -> std::io::Result<()> {
    #[cfg(not(unix))]
    let _ = new_mode;
    let name = path
        .file_name()
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "has no file name"))?;
    let dir = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut tmp_name = std::ffi::OsString::from(".");
    tmp_name.push(name);
    tmp_name.push(format!(".{}-{}.part", std::process::id(), n));
    let tmp = dir.join(tmp_name);

    #[cfg(unix)]
    let keep = existing_mode(path);
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    // Never wider than the final file; the kernel applies the umask.
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut opts, keep.unwrap_or(new_mode));
    let mut f = opts.open(&tmp)?; // failed (for example the name exists): not ours, nothing to remove
    let rest = (|| -> std::io::Result<()> {
        f.write_all(bytes)?;
        f.sync_all()?;
        #[cfg(unix)]
        if let Some(m) = keep {
            use std::os::unix::fs::PermissionsExt;
            f.set_permissions(fs::Permissions::from_mode(m))?; // undo the umask (fchmod: on the handle, not the path)
        }
        fs::rename(&tmp, path)
    })();
    if rest.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    rest
}

/// Permission bits (no setuid/sticky) of an existing regular file; None for a missing file, symlink or other type.
#[cfg(unix)]
fn existing_mode(path: &Path) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt;
    fs::symlink_metadata(path)
        .ok()
        .filter(|m| m.is_file())
        .map(|m| m.permissions().mode() & 0o777)
}

/// Opens the save dialog on its own thread so the event loop keeps running. Receives None if cancelled.
pub fn spawn_save_dialog() -> mpsc::Receiver<Option<PathBuf>> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let p = rfd::FileDialog::new()
            .add_filter("PNG", &["png"])
            .add_filter("JPEG", &["jpg", "jpeg"])
            .set_file_name("Screenshot.png")
            .save_file();
        let _ = tx.send(p);
    });
    rx
}

/// The save dialog for a recording (M6). Receives None if cancelled. `title` says what the file will hold.
#[cfg(target_os = "linux")]
pub fn spawn_video_dialog(title: &str) -> mpsc::Receiver<Option<PathBuf>> {
    let (tx, rx) = mpsc::channel();
    let title = title.to_owned();
    std::thread::spawn(move || {
        let p = rfd::FileDialog::new()
            .set_title(title)
            .add_filter("MP4 video", &["mp4"])
            .set_file_name("Recording.mp4")
            .save_file();
        let _ = tx.send(p);
    });
    rx
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    struct TmpDir(PathBuf);
    impl TmpDir {
        fn new(tag: &str) -> Self {
            let d =
                std::env::temp_dir().join(format!("snipfast-export-{}-{tag}", std::process::id()));
            fs::create_dir_all(&d).unwrap();
            TmpDir(d)
        }
        fn names(&self) -> Vec<std::ffi::OsString> {
            fs::read_dir(&self.0)
                .unwrap()
                .map(|e| e.unwrap().file_name())
                .collect()
        }
    }
    impl Drop for TmpDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn format_for_cases() {
        let f = |s: &str| format_for(Path::new(s));
        assert_eq!(f("/a/b.PNG"), (Format::Png, "/a/b.PNG".into(), false));
        assert_eq!(f("/a/b.JpEg"), (Format::Jpg, "/a/b.JpEg".into(), false));
        assert_eq!(f("/a/b.jpg"), (Format::Jpg, "/a/b.jpg".into(), false));
        assert_eq!(f("/a/notes"), (Format::Png, "/a/notes.png".into(), true));
        assert_eq!(f("/a/b.txt"), (Format::Png, "/a/b.txt.png".into(), true));
    }

    #[test]
    fn flatten_blends_with_white() {
        let img = RgbaImage::from_fn(3, 1, |x, _| match x {
            0 => Rgba([10, 20, 30, 255]),
            1 => Rgba([0, 0, 0, 0]),
            _ => Rgba([0, 0, 0, 128]),
        });
        let f = flatten_on_white(&img);
        assert_eq!(f.get_pixel(0, 0).0, [10, 20, 30]);
        assert_eq!(f.get_pixel(1, 0).0, [255, 255, 255]);
        assert_eq!(f.get_pixel(2, 0).0, [127, 127, 127]);
    }

    #[test]
    fn encode_roundtrip() {
        let img = RgbaImage::from_fn(8, 8, |x, _| {
            Rgba([x as u8 * 30, 0, 0, if x == 0 { 0 } else { 255 }])
        });
        let png = image::load_from_memory(&encode(&img, Format::Png).unwrap())
            .unwrap()
            .to_rgba8();
        assert_eq!(png, img, "PNG is lossless and keeps alpha");
        let jpg = image::load_from_memory(&encode(&img, Format::Jpg).unwrap())
            .unwrap()
            .to_rgba8();
        assert_eq!(jpg.dimensions(), (8, 8));
        assert!(jpg.pixels().all(|p| p.0[3] == 255));
        assert!(jpg.get_pixel(0, 4).0[0] > 240, "transparent area is white");
    }

    #[test]
    fn save_creates_and_leaves_no_part_file() {
        let d = TmpDir::new("new");
        let p = d.0.join("a.png");
        save_atomic(&p, b"hello").unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"hello");
        assert_eq!(d.names(), vec![std::ffi::OsString::from("a.png")]);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // 0644 minus whatever the umask removes, never more.
            assert_eq!(
                fs::metadata(&p).unwrap().permissions().mode() & 0o777 & !0o644,
                0
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn save_overwrite_keeps_mode() {
        use std::os::unix::fs::PermissionsExt;
        let d = TmpDir::new("over");
        let p = d.0.join("a.png");
        fs::write(&p, b"old").unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o4600)).unwrap(); // setuid must not be copied
        save_atomic(&p, b"new").unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"new");
        assert_eq!(
            fs::metadata(&p).unwrap().permissions().mode() & 0o7777,
            0o600
        );
    }

    #[cfg(unix)]
    #[test]
    fn save_mode_applies_to_new_files_only() {
        use std::os::unix::fs::PermissionsExt;
        let d = TmpDir::new("mode");
        let p = d.0.join("c.toml");
        save_atomic_mode(&p, b"one", 0o600).unwrap();
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o7777;
        assert_eq!(mode(&p) & !0o600, 0);
        // an existing file keeps its own bits (set on the open handle, so the umask cannot narrow them)
        fs::set_permissions(&p, fs::Permissions::from_mode(0o664)).unwrap();
        save_atomic_mode(&p, b"two", 0o600).unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"two");
        assert_eq!(mode(&p), 0o664);
    }

    #[cfg(unix)]
    #[test]
    fn temp_mode_is_never_wider_than_the_existing_file() {
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let d = TmpDir::new("tmpmode");
        let p = d.0.join("a.png");
        assert_eq!(existing_mode(&p), None);
        fs::write(&p, b"old").unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o4600)).unwrap();
        assert_eq!(existing_mode(&p), Some(0o600));
        // The temp file is created with this mode, so it is 0600 from the first byte (umask only removes bits).
        let t = d.0.join("t");
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(existing_mode(&p).unwrap())
            .open(&t)
            .unwrap();
        assert_eq!(
            fs::metadata(&t).unwrap().permissions().mode() & 0o777 & !0o600,
            0
        );
        let link = d.0.join("l");
        std::os::unix::fs::symlink(&p, &link).unwrap();
        assert_eq!(existing_mode(&link), None);
    }

    #[cfg(unix)]
    #[test]
    fn save_replaces_symlink_not_its_target() {
        let d = TmpDir::new("sym");
        let victim = d.0.join("victim");
        fs::write(&victim, b"keep").unwrap();
        let link = d.0.join("a.png");
        std::os::unix::fs::symlink(&victim, &link).unwrap();
        save_atomic(&link, b"new").unwrap();
        assert_eq!(fs::read(&victim).unwrap(), b"keep");
        assert_eq!(fs::read(&link).unwrap(), b"new");
    }

    #[test]
    fn save_error_leaves_no_temp_file() {
        let d = TmpDir::new("err");
        assert!(save_atomic(&d.0.join("missing-dir").join("a.png"), b"x").is_err());
        // Target is a directory: rename fails, temp must be cleaned up.
        let target = d.0.join("dir");
        fs::create_dir(&target).unwrap();
        assert!(save_atomic(&target, b"x").is_err());
        assert_eq!(d.names(), vec![std::ffi::OsString::from("dir")]);
    }
}
