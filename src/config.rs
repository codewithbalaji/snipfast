//! Optional TOML config. Written only by `set`, which only the Settings card calls (S-CONFIG, docs/configuration.md);
//! the one other write is the one-time copy from the old "snip" folder. Reads are capped and plain-file only.
use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};

/// Settings card: Appearance. System follows the desktop; `SNIPFAST_THEME` still wins over it.
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemePref {
    #[default]
    System,
    Light,
    Dark,
}

impl ThemePref {
    pub fn egui(self) -> eframe::egui::ThemePreference {
        use eframe::egui::ThemePreference as T;
        match self {
            ThemePref::System => T::System,
            ThemePref::Light => T::Light,
            ThemePref::Dark => T::Dark,
        }
    }

    /// Fixed strings; the only form in which a theme is ever written.
    pub fn as_str(self) -> &'static str {
        match self {
            ThemePref::System => "system",
            ThemePref::Light => "light",
            ThemePref::Dark => "dark",
        }
    }
}

/// The daemon's key when `hotkey` is not set or invalid. Windows reserves Win+Shift+S and PrintScreen (Snipping Tool).
pub const DEFAULT_HOTKEY: &str = if cfg!(windows) {
    "Ctrl+Shift+Print"
} else {
    "Super+Shift+S"
};

#[derive(serde::Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Config {
    /// Copy every snip to the clipboard as soon as it is selected.
    pub auto_copy: bool,
    /// false = ask clipboard managers / Windows clipboard history not to keep snips.
    pub clipboard_history: bool,
    /// Linux: stop serving the clipboard after N minutes. 0 = no limit.
    pub clipboard_linger_max_mins: u32,
    /// Daemon only: the key that starts a snip. "" = none. On Wayland GNOME only takes it as a suggestion.
    pub hotkey: String,
    /// Daemon only: the mode of snips the daemon starts (hotkey, tray).
    pub default_mode: crate::Mode,
    /// Light, dark or follow the desktop.
    pub theme: ThemePref,
    /// Linux: draw the mouse cursor into recordings.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub record_cursor: bool,
    /// Set by `load` when an existing file could not be used; shown in the editor status.
    #[serde(skip)]
    pub warning: Option<String>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            auto_copy: true,
            clipboard_history: true,
            clipboard_linger_max_mins: 0,
            hotkey: DEFAULT_HOTKEY.into(),
            default_mode: crate::Mode::Rect,
            theme: ThemePref::System,
            record_cursor: true,
            warning: None,
        }
    }
}

/// Linux: `$XDG_CONFIG_HOME/snipfast/config.toml`, else `$HOME/.config/snipfast/config.toml`.
/// Windows: `%APPDATA%\snipfast\config.toml`.
pub fn config_path() -> Option<PathBuf> {
    #[cfg(windows)]
    let base = abs(std::env::var_os("APPDATA"));
    #[cfg(not(windows))]
    let base = base_dir(
        std::env::var_os("XDG_CONFIG_HOME"),
        std::env::var_os("HOME"),
    );
    base.map(|d| d.join("snipfast").join("config.toml"))
}

/// Empty or relative values are ignored (the XDG spec says to ignore a relative XDG_CONFIG_HOME).
pub fn abs(v: Option<OsString>) -> Option<PathBuf> {
    v.map(PathBuf::from).filter(|p| p.is_absolute())
}

#[cfg(not(windows))]
fn base_dir(xdg: Option<OsString>, home: Option<OsString>) -> Option<PathBuf> {
    abs(xdg).or_else(|| abs(home).map(|h| h.join(".config")))
}

pub fn parse(s: &str) -> Result<Config, toml::de::Error> {
    toml::from_str(s)
}

/// Defaults when the file is missing. An existing file that cannot be read or parsed is not trusted: fail closed with
/// nothing copied or kept in history, and say so in `warning`.
fn invalid() -> Config {
    Config {
        auto_copy: false,
        clipboard_history: false,
        warning: Some("Config invalid, using safe defaults".into()),
        ..Config::default()
    }
}

/// A folder SnipFast creates for its config is private to the user (0700 on Unix).
fn make_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)
    }
    #[cfg(not(unix))]
    std::fs::create_dir_all(dir)
}

/// One-time, best effort: the app was called "snip" before; copy its config if the new folder does not exist yet.
/// State, lock and token files are not migrated (they start fresh).
fn migrate_old_config(path: &Path) {
    let (Some(dir), Some(base)) = (path.parent(), path.parent().and_then(Path::parent)) else {
        return;
    };
    let old = base.join("snip").join("config.toml");
    if old.is_file() && !dir.exists() && make_dir(dir).is_ok() {
        let _ = std::fs::copy(&old, path);
    }
}

/// Larger files are refused (a real config is a few hundred bytes).
const CONFIG_MAX: u64 = 64 << 10;

/// Why the Settings card cannot change the file. Fixed texts: never file content.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Why {
    /// A link or another user's file: still read (a dotfiles tool may own it), never changed.
    Link,
    /// Not a plain file, too large, unreadable or invalid: SnipFast runs on safe defaults.
    Bad,
    NoFolder,
}

impl Why {
    pub fn title(self) -> &'static str {
        match self {
            Why::Link => "config.toml is a link or belongs to another user",
            Why::Bad => "config.toml cannot be used",
            Why::NoFolder => "No config folder",
        }
    }

    pub fn note(self) -> &'static str {
        match self {
            Why::Link => "SnipFast reads it but never changes it. Edit it by hand.",
            Why::Bad => "SnipFast uses safe defaults. Fix it by hand or delete it.",
            Why::NoFolder => "Set HOME (or APPDATA on Windows).",
        }
    }
}

/// `read_text` errors for a link or a file of another user.
const E_LINK: &str = "is a link or not yours";

fn why(read_err: &str) -> Why {
    if read_err == E_LINK {
        Why::Link
    } else {
        Why::Bad
    }
}

const LAYOUT: &str = "SnipFast cannot edit this config layout; edit it by hand";

/// Only files of ours may be rewritten.
#[cfg(target_os = "linux")]
fn owner_ok(file_uid: u32, my_uid: Option<u32>) -> bool {
    my_uid == Some(file_uid)
}

/// Ok(None) = no file. `write` is the Settings path: no link and our uid. A plain read may follow a dotfile link.
/// Errors are fixed strings, never file content.
fn read_text(path: &Path, write: bool) -> Result<Option<String>, &'static str> {
    let meta = match if write {
        std::fs::symlink_metadata(path)
    } else {
        std::fs::metadata(path)
    } {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("cannot be read"),
    };
    if write && meta.file_type().is_symlink() {
        return Err(E_LINK);
    }
    // Before open: a FIFO or device would block or never end.
    if !meta.is_file() {
        return Err("not a regular file");
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::fs::MetadataExt;
        if write && !owner_ok(meta.uid(), crate::child::my_uid()) {
            return Err(E_LINK);
        }
    }
    let f = std::fs::File::open(path).map_err(|_| "cannot be read")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let h = f.metadata().map_err(|_| "cannot be read")?;
        if (h.dev(), h.ino()) != (meta.dev(), meta.ino()) {
            return Err("changed while opening");
        }
    }
    let mut s = String::new();
    f.take(CONFIG_MAX + 1)
        .read_to_string(&mut s)
        .map_err(|_| "cannot be read")?;
    if s.len() as u64 > CONFIG_MAX {
        return Err("larger than 64 KiB");
    }
    Ok(Some(s))
}

/// The error's message and line number only. toml's `Display` prints the source line, and the file may be
/// somebody else's (a link): never `{e}` or `{e:?}` on a `toml::de::Error`. The message itself can echo the offending
/// value (`invalid type: string "..."`), so it is cut at its first quote or backtick, then reduced to plain words
/// (letters, digits, space and ` ,:()-`) of at most 80 characters.
fn describe(text: &str, e: &toml::de::Error) -> String {
    let line = e
        .span()
        .and_then(|s| text.get(..s.start))
        .map(|t| t.matches('\n').count() + 1);
    let msg: String = e
        .message()
        .split(['"', '`'])
        .next()
        .unwrap_or("")
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || " ,:()-".contains(*c))
        .take(80)
        .collect();
    let msg = msg.trim_end();
    match line {
        Some(n) => format!("{msg} (line {n})"),
        None => msg.to_string(),
    }
}

pub fn load() -> Config {
    let Some(path) = config_path() else {
        return Config::default();
    };
    migrate_old_config(&path);
    let text = match read_text(&path, false) {
        Ok(Some(t)) => t,
        Ok(None) => return Config::default(),
        Err(m) => {
            eprintln!("snipfast: ignoring config: {m}");
            return invalid();
        }
    };
    parse(&text).unwrap_or_else(|e| {
        eprintln!("snipfast: ignoring config: {}", describe(&text, &e));
        invalid()
    })
}

/// For the daemon, once per trigger: no output, no migration. None when the file is unusable.
pub fn load_quiet() -> Option<Config> {
    match read_text(&config_path()?, false) {
        Ok(None) => Some(Config::default()),
        Ok(Some(t)) => parse(&t).ok(),
        Err(_) => None,
    }
}

/// What a write may put in the file: only `bool`, `u32` and `as_str()` values, as TOML source text. Free-text values
/// (hotkey, folders) need a reviewed TOML string escaper and a sentinel pass first.
fn values(c: &Config) -> [(&'static str, String); 6] {
    [
        ("auto_copy", c.auto_copy.to_string()),
        ("clipboard_history", c.clipboard_history.to_string()),
        (
            "clipboard_linger_max_mins",
            c.clipboard_linger_max_mins.to_string(),
        ),
        ("default_mode", format!("\"{}\"", c.default_mode.as_str())),
        ("theme", format!("\"{}\"", c.theme.as_str())),
        ("record_cursor", c.record_cursor.to_string()),
    ]
}

const HEADER: &str = "# SnipFast settings. Settings writes only the keys you change; you can also edit this file (docs/configuration.md).";

/// A line without its leading blanks and byte order mark (a Notepad file starts with one; it is kept in the output).
fn lead(l: &str) -> &str {
    l.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
}

/// Index of the first line that starts a table (the end of the top-level keys).
fn top_end(lines: &[String]) -> usize {
    lines
        .iter()
        .position(|l| lead(l).starts_with('['))
        .unwrap_or(lines.len())
}

/// The line starts a multi-line array, inline table or string: the key's value goes on after it.
fn opens_value(l: &str) -> bool {
    let v = l.split_once('=').map_or("", |(_, v)| v).trim_end();
    v.ends_with(['[', '{', ',']) || v.contains("\"\"\"") || v.contains("'''")
}

/// `text` with only the keys that differ between `old` and `new` set; everything else stays byte for byte (comments,
/// order, unknown keys), except that line endings become one style and the file ends with one. The result must parse
/// to exactly `new` and its table must equal the old one with only those keys changed, or nothing is returned.
pub fn patch(text: &str, old: &Config, new: &Config) -> Result<String, &'static str> {
    let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    if lines.is_empty() {
        lines.push(HEADER.into());
    }
    let mut changed = Vec::new();
    for ((k, a), (_, b)) in values(old).into_iter().zip(values(new)) {
        if a == b {
            continue;
        }
        let end = top_end(&lines);
        let at = lines[..end].iter().position(|l| {
            l.split_once('=')
                .is_some_and(|(key, _)| lead(key).trim_end() == k)
        });
        match at {
            Some(i) => {
                let l = &lines[i];
                let indent = &l[..l.len() - lead(l).len()];
                // Patchable values never contain '#', so the first one after '=' starts the comment.
                let rest = l.split_once('=').map_or("", |(_, r)| r);
                let note = rest
                    .find('#')
                    .map_or(String::new(), |p| format!(" {}", &rest[p..]));
                lines[i] = format!("{indent}{k} = {b}{note}");
            }
            None => {
                // After the last top-level key, but past the end of a multi-line value it opens (else before the table).
                let after = lines[..end]
                    .iter()
                    .rposition(|l| !lead(l).starts_with('#') && l.contains('='))
                    .filter(|&i| !opens_value(&lines[i]))
                    .map_or(end, |i| i + 1);
                lines.insert(after, format!("{k} = {b}"));
            }
        }
        changed.push((k, b));
    }
    let mut out = lines.join(eol);
    out.push_str(eol);
    // Guard 1: exactly the intended Config. Guard 2: the TOML table is the old one with only these keys changed
    // (catches quoted or dotted keys and key-like lines inside multi-line strings).
    let mut want: toml::Table = toml::from_str(text).map_err(|_| LAYOUT)?;
    for (k, v) in changed {
        want.extend(toml::from_str::<toml::Table>(&format!("{k} = {v}")).map_err(|_| LAYOUT)?);
    }
    let got = toml::from_str::<toml::Table>(&out).map_err(|_| LAYOUT)?;
    if parse(&out).ok().as_ref() != Some(new) || got != want {
        return Err(LAYOUT);
    }
    Ok(out)
}

/// Can the file be changed? Used when the Settings card opens: Err says why, for its banner.
pub fn check_at(path: &Path) -> Result<Config, Why> {
    match read_text(path, true) {
        Ok(None) => Ok(Config::default()),
        Ok(Some(t)) => parse(&t).map_err(|_| Why::Bad),
        Err(e) => Err(why(e)),
    }
}

pub fn check() -> Result<Config, Why> {
    check_at(&config_path().ok_or(Why::NoFolder)?)
}

/// The words for a failed write: fixed, no path and no file content.
fn io_words(e: &std::io::Error) -> &'static str {
    use std::io::ErrorKind::*;
    match e.kind() {
        PermissionDenied => "permission denied",
        ReadOnlyFilesystem => "the disk is read-only",
        StorageFull => "the disk is full",
        _ => "the file could not be written",
    }
}

/// Read the current file, let `f` change one field, write only that key. The only writer of config.toml: called only
/// from the Settings card. Nothing is written when nothing changed or the file cannot be used.
pub fn set_at(path: &Path, f: impl FnOnce(&mut Config)) -> Result<Config, String> {
    let text = read_text(path, true).map_err(|e| why(e).title())?;
    let old = match &text {
        None => Config::default(),
        Some(t) => parse(t).map_err(|_| Why::Bad.title())?,
    };
    let mut new = old.clone();
    f(&mut new);
    if new == old {
        return Ok(new);
    }
    let out = patch(text.as_deref().unwrap_or(""), &old, &new)?;
    if let Some(dir) = path.parent().filter(|d| !d.exists()) {
        make_dir(dir)
            .map_err(|e| format!("Could not create the config folder: {}.", io_words(&e)))?;
    }
    crate::export::save_atomic_io(path, out.as_bytes(), 0o600)
        .map_err(|e| format!("Could not save config.toml: {}.", io_words(&e)))?;
    Ok(new)
}

pub fn set(f: impl FnOnce(&mut Config)) -> Result<Config, String> {
    set_at(&config_path().ok_or(Why::NoFolder.title())?, f)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_config_is_copied_once() {
        let base = std::env::temp_dir().join(format!("snipfast-cfg-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        private_dir(&base);
        std::fs::create_dir(base.join("snip")).unwrap();
        std::fs::write(base.join("snip").join("config.toml"), "auto_copy = false\n").unwrap();
        let new = base.join("snipfast").join("config.toml");
        migrate_old_config(&new);
        assert_eq!(
            std::fs::read_to_string(&new).unwrap(),
            "auto_copy = false\n"
        );
        std::fs::write(&new, "auto_copy = true\n").unwrap();
        migrate_old_config(&new); // the folder exists now: never overwrites
        assert_eq!(std::fs::read_to_string(&new).unwrap(), "auto_copy = true\n");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn config_defaults() {
        assert_eq!(
            Config::default(),
            Config {
                auto_copy: true,
                clipboard_history: true,
                clipboard_linger_max_mins: 0,
                hotkey: DEFAULT_HOTKEY.into(),
                default_mode: crate::Mode::Rect,
                theme: ThemePref::System,
                record_cursor: true,
                warning: None
            }
        );
        assert_eq!(parse("").unwrap(), Config::default());
        assert_eq!(Config::default().hotkey, DEFAULT_HOTKEY);
    }

    #[test]
    fn daemon_keys() {
        assert_eq!(
            parse("default_mode = \"full\"").unwrap().default_mode,
            crate::Mode::Full
        );
        assert_eq!(
            parse("default_mode = \"video\"").unwrap().default_mode,
            crate::Mode::Video
        );
        assert_eq!(parse("hotkey = \"\"").unwrap().hotkey, "");
        assert!(parse("default_mode = \"FULL\"").is_err());
        assert!(parse("default_mode = \"bogus\"").is_err());
        assert!(parse("hotkey = 5").is_err());
    }

    #[test]
    fn config_partial_and_unknown_keys() {
        let c = parse("auto_copy = false\nfuture_key = \"x\"\n").unwrap();
        assert_eq!(
            c,
            Config {
                auto_copy: false,
                ..Config::default()
            }
        );
        let c = parse("clipboard_history = false\nclipboard_linger_max_mins = 5").unwrap();
        assert_eq!(
            c,
            Config {
                auto_copy: true,
                clipboard_history: false,
                clipboard_linger_max_mins: 5,
                ..Config::default()
            }
        );
    }

    #[test]
    fn invalid_config_fails_closed() {
        let c = invalid();
        assert!((c.auto_copy, c.clipboard_history) == (false, false));
        assert_eq!(
            c.warning.as_deref(),
            Some("Config invalid, using safe defaults")
        );
    }

    #[test]
    fn config_invalid_values_rejected() {
        assert!(parse("auto_copy = \"yes\"").is_err());
        assert!(parse("clipboard_linger_max_mins = -1").is_err());
        assert!(parse("auto_copy = ").is_err());
    }

    /// A new, empty, private (0700 on Unix) folder; panics if the path already exists.
    fn private_dir(d: &Path) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new().mode(0o700).create(d).unwrap();
        }
        #[cfg(not(unix))]
        std::fs::create_dir(d).unwrap();
    }

    /// A fresh temp folder per test (never the real config path), removed on drop.
    struct Tmp(PathBuf);
    impl Tmp {
        fn new(tag: &str) -> Self {
            let d =
                std::env::temp_dir().join(format!("snipfast-cfgset-{}-{tag}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            private_dir(&d); // create_dir, not _all: a planted path makes the test fail instead of being used
            Tmp(d)
        }
        fn file(&self) -> PathBuf {
            self.0.join("config.toml")
        }
    }
    impl Drop for Tmp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn with(f: impl FnOnce(&mut Config)) -> Config {
        let mut c = Config::default();
        f(&mut c);
        c
    }

    /// `text` patched from the config it parses to into `new`.
    fn patched(text: &str, new: &Config) -> Result<String, &'static str> {
        patch(text, &parse(text).unwrap(), new)
    }

    #[test]
    fn patch_changes_only_the_target_line() {
        let text = "# mine\nauto_copy = true\n\nfuture = \"x\"\nclipboard_history=true\n";
        let out = patched(text, &with(|c| c.auto_copy = false)).unwrap();
        assert_eq!(
            out,
            "# mine\nauto_copy = false\n\nfuture = \"x\"\nclipboard_history=true\n"
        );
        // `key=value` (no spaces) is found too.
        let out = patched(text, &with(|c| c.clipboard_history = false)).unwrap();
        assert_eq!(
            out,
            "# mine\nauto_copy = true\n\nfuture = \"x\"\nclipboard_history = false\n"
        );
    }

    #[test]
    fn patch_ignores_commented_keys_and_keeps_trailing_comments() {
        let out = patched("# auto_copy = true\n", &with(|c| c.auto_copy = false)).unwrap();
        assert_eq!(out, "# auto_copy = true\nauto_copy = false\n");
        let out = patched("auto_copy = true # note\n", &with(|c| c.auto_copy = false)).unwrap();
        assert_eq!(out, "auto_copy = false # note\n");
    }

    #[test]
    fn patch_inserts_after_the_last_top_level_key_and_before_tables() {
        let text = "auto_copy = false\n# c\n\n[later]\nx = 1\n";
        let new = Config {
            auto_copy: false,
            clipboard_history: false,
            ..Config::default()
        };
        assert_eq!(
            patched(text, &new).unwrap(),
            "auto_copy = false\nclipboard_history = false\n# c\n\n[later]\nx = 1\n"
        );
        // an indented table header still ends the top level; only comments above: insert before the table
        let text = "# only a comment\n  [t]\nauto_copy = 1\n";
        assert_eq!(
            patched(text, &with(|c| c.theme = ThemePref::Dark)).unwrap(),
            "# only a comment\ntheme = \"dark\"\n  [t]\nauto_copy = 1\n"
        );
        // a key inside a table is not the top-level key
        let text = "[t]\nauto_copy = false\n";
        assert_eq!(
            patched(text, &with(|c| c.auto_copy = false)).unwrap(),
            "auto_copy = false\n[t]\nauto_copy = false\n"
        );
    }

    #[test]
    fn patch_new_file_has_header_and_only_the_changed_key() {
        let out = patch(
            "",
            &Config::default(),
            &with(|c| c.default_mode = crate::Mode::Full),
        )
        .unwrap();
        assert_eq!(out, format!("{HEADER}\ndefault_mode = \"full\"\n"));
    }

    #[test]
    fn patch_line_endings_and_final_newline() {
        let out = patched("a = 1", &with(|c| c.auto_copy = false)).unwrap();
        assert_eq!(out, "a = 1\nauto_copy = false\n");
        let out = patched(
            "a = 1\r\nauto_copy = true\r\nb = 2\r\n",
            &with(|c| c.auto_copy = false),
        )
        .unwrap();
        assert_eq!(out, "a = 1\r\nauto_copy = false\r\nb = 2\r\n");
        // mixed: one style (CRLF), never a partial mix
        let out = patched(
            "a = 1\nauto_copy = true\r\nb = 2\n",
            &with(|c| c.auto_copy = false),
        )
        .unwrap();
        assert_eq!(out, "a = 1\r\nauto_copy = false\r\nb = 2\r\n");
    }

    #[test]
    fn patch_keeps_a_bom_and_edits_the_line_after_it() {
        let c = with(|c| c.auto_copy = false);
        // BOM then a comment: the BOM stays.
        let t = "\u{feff}# c\n";
        let out = patch(t, &parse(t).expect("parses"), &c).unwrap();
        assert_eq!(out, "\u{feff}# c\nauto_copy = false\n");
        // BOM on the key's own line (Notepad): the key is found and edited, the BOM stays.
        let t = "\u{feff}auto_copy = true\nx = 1\n";
        let out = patch(t, &parse(t).expect("parses"), &c).unwrap();
        assert_eq!(out, "\u{feff}auto_copy = false\nx = 1\n");
        // BOM on a table header: the key would go above it and push the BOM off the start: refused, never mangled.
        let t = "\u{feff}[t]\nx = 1\n";
        assert_eq!(patch(t, &parse(t).expect("parses"), &c), Err(LAYOUT));
    }

    #[test]
    fn patch_adds_a_key_after_a_multi_line_value() {
        let c = with(|c| c.auto_copy = false);
        for (t, want) in [
            (
                "x = [\n  1,\n  2,\n]\n",
                "x = [\n  1,\n  2,\n]\nauto_copy = false\n",
            ),
            (
                "x = [\n  1,\n]\n[t]\ny = 1\n",
                "x = [\n  1,\n]\nauto_copy = false\n[t]\ny = 1\n",
            ),
            (
                "x = \"\"\"\na\nb\"\"\"\n",
                "x = \"\"\"\na\nb\"\"\"\nauto_copy = false\n",
            ),
        ] {
            assert_eq!(
                patch(t, &parse(t).expect("parses"), &c).as_deref(),
                Ok(want),
                "{t:?}"
            );
        }
    }

    #[test]
    fn patch_guards_refuse_odd_layouts() {
        let off = with(|c| c.auto_copy = false);
        for text in [
            "\"auto_copy\" = true\n",                 // quoted key
            "x = \"\"\"\nauto_copy = true\n\"\"\"\n", // key-like line inside a multi-line string
            "x = \"\"\"\nauto_copy = true\n\"\"\"\nauto_copy = true\n",
            "x = [\n  1,\n[2],\n]\n", // array line starting with [
            "x = \"\"\"\nclipboard_history = true\n\"\"\"\n", // key absent, string holds another key
        ] {
            let old = parse(text).expect("parses");
            assert_eq!(patch(text, &old, &off), Err(LAYOUT), "{text:?}");
        }
        // a dotted key is a different key (a table `a`): left alone, the real key is added
        let dotted = "a.auto_copy = true\n";
        assert_eq!(
            patched(dotted, &off).unwrap(),
            "a.auto_copy = true\nauto_copy = false\n"
        );
        // a duplicate key does not even parse
        assert!(parse("auto_copy = true\nauto_copy = false\n").is_err());
    }

    #[test]
    fn values_are_only_bool_digits_or_lowercase_strings() {
        use crate::Mode::*;
        for m in [Rect, Window, Free, Full, Video] {
            for t in [ThemePref::System, ThemePref::Light, ThemePref::Dark] {
                let c = Config {
                    default_mode: m,
                    theme: t,
                    ..Config::default()
                };
                assert_eq!(parse(&values_text(&c)).unwrap(), c);
                for (_, v) in values(&c) {
                    let word = v.strip_prefix('"').and_then(|x| x.strip_suffix('"'));
                    let ok = v == "true"
                        || v == "false"
                        || v.chars().all(|ch| ch.is_ascii_digit())
                        || word.is_some_and(|w| w.chars().all(|ch| ch.is_ascii_lowercase()));
                    assert!(ok, "{v}");
                }
            }
        }
        let big = with(|c| c.clipboard_linger_max_mins = u32::MAX);
        assert_eq!(parse(&values_text(&big)).unwrap(), big);
    }

    fn values_text(c: &Config) -> String {
        values(c)
            .iter()
            .map(|(k, v)| format!("{k} = {v}\n"))
            .collect()
    }

    #[test]
    fn describe_gives_message_and_line_not_the_source() {
        let text = "ok = 1\nauto_copy = 5 # PLANTED-MARKER\n";
        let e = parse(text).unwrap_err();
        let d = describe(text, &e);
        assert!(d.contains("line 2"), "{d}");
        assert!(!d.contains("PLANTED-MARKER"), "{d}");
        for text in [
            "auto_copy = \"PLANTED-MARKER\"\n",
            "default_mode = \"PLANTED-MARKER\"\n",
        ] {
            let d = describe(text, &parse(text).unwrap_err());
            assert!(!d.contains("PLANTED-MARKER") && d.contains("line 1"), "{d}");
        }
        let text = "PLANTED-MARKER = = 1\n";
        let d = describe(text, &parse(text).unwrap_err());
        assert!(!d.contains("PLANTED-MARKER"), "{d}");
        assert!(d.contains("line 1"), "{d}");
    }

    #[test]
    fn read_text_caps_and_refuses_non_files() {
        let d = Tmp::new("read");
        let f = d.file();
        assert_eq!(read_text(&f, true), Ok(None));
        std::fs::write(&f, vec![b' '; CONFIG_MAX as usize]).unwrap();
        assert!(read_text(&f, true).unwrap().is_some());
        std::fs::write(&f, vec![b' '; CONFIG_MAX as usize + 1]).unwrap();
        assert!(read_text(&f, true).is_err());
        assert!(read_text(&d.0, false).is_err(), "a folder");
        std::fs::write(&f, [0xff, 0xfe]).unwrap();
        assert!(read_text(&f, false).is_err(), "not UTF-8");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn read_text_refuses_a_fifo_without_blocking() {
        let d = Tmp::new("fifo");
        let p = d.0.join("pipe");
        let made = std::process::Command::new("mkfifo").arg(&p).status();
        if !made.is_ok_and(|s| s.success()) {
            return; // no mkfifo here: skipped
        }
        assert!(read_text(&p, true).is_err());
        assert!(read_text(&p, false).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn read_text_links_follow_only_for_reads() {
        let d = Tmp::new("link");
        let target = d.0.join("real.toml");
        std::fs::write(&target, "auto_copy = false\n").unwrap();
        let link = d.file();
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert_eq!(
            read_text(&link, false).unwrap().as_deref(),
            Some("auto_copy = false\n")
        );
        assert!(read_text(&link, true).is_err());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn only_our_own_uid_may_be_written() {
        assert!(owner_ok(1000, Some(1000)));
        assert!(!owner_ok(0, Some(1000)));
        assert!(!owner_ok(1000, None));
    }

    #[test]
    fn check_and_set_on_a_missing_file_make_a_private_file_in_a_private_folder() {
        let d = Tmp::new("new");
        let f = d.0.join("snipfast").join("config.toml");
        assert_eq!(check_at(&f), Ok(Config::default()));
        let c = set_at(&f, |c| c.auto_copy = false).unwrap();
        assert!(!c.auto_copy);
        let text = std::fs::read_to_string(&f).unwrap();
        assert_eq!(text, format!("{HEADER}\nauto_copy = false\n"));
        assert_eq!(check_at(&f), Ok(c));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&f) & !0o600, 0);
            assert_eq!(mode(f.parent().unwrap()) & !0o700, 0);
        }
    }

    #[test]
    fn set_with_no_change_writes_nothing() {
        let d = Tmp::new("nochange");
        let f = d.file();
        set_at(&f, |c| c.auto_copy = true).unwrap();
        assert!(!f.exists());
        std::fs::write(&f, "# mine\r\n").unwrap();
        set_at(&f, |c| c.auto_copy = true).unwrap();
        assert_eq!(std::fs::read(&f).unwrap(), b"# mine\r\n");
    }

    #[cfg(unix)]
    #[test]
    fn set_keeps_the_mode_and_other_edits() {
        use std::os::unix::fs::PermissionsExt;
        let d = Tmp::new("keep");
        let f = d.file();
        std::fs::write(&f, "auto_copy = true # hi\nfuture = 1\n").unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o640)).unwrap();
        set_at(&f, |c| c.auto_copy = false).unwrap();
        // an outside edit of another key between two Settings changes is kept
        let t = std::fs::read_to_string(&f).unwrap();
        std::fs::write(&f, t.replace("future = 1", "future = 2")).unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o640)).unwrap();
        set_at(&f, |c| c.clipboard_linger_max_mins = 5).unwrap();
        assert_eq!(
            std::fs::read_to_string(&f).unwrap(),
            "auto_copy = false # hi\nfuture = 2\nclipboard_linger_max_mins = 5\n"
        );
        assert_eq!(
            std::fs::metadata(&f).unwrap().permissions().mode() & 0o777,
            0o640
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_link_is_refused_and_its_target_untouched() {
        let d = Tmp::new("linkset");
        let target = d.0.join("real.toml");
        std::fs::write(&target, "auto_copy = true\n").unwrap();
        let link = d.file();
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert_eq!(check_at(&link), Err(Why::Link));
        assert_eq!(
            set_at(&link, |c| c.auto_copy = false),
            Err(Why::Link.title().to_string())
        );
        assert_eq!(
            std::fs::read_to_string(&target).unwrap(),
            "auto_copy = true\n"
        );
        assert!(
            std::fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }

    #[test]
    fn an_invalid_file_is_refused_and_byte_equal() {
        let d = Tmp::new("invalid");
        let f = d.file();
        for text in ["auto_copy = \"yes\"\n", "auto_copy = \n", "[[\n"] {
            std::fs::write(&f, text).unwrap();
            assert_eq!(check_at(&f), Err(Why::Bad));
            assert!(set_at(&f, |c| c.auto_copy = false).is_err());
            assert_eq!(std::fs::read_to_string(&f).unwrap(), text);
        }
        // an odd layout is refused too, with its own fixed message
        let text = "\"auto_copy\" = true\n";
        std::fs::write(&f, text).unwrap();
        assert_eq!(set_at(&f, |c| c.auto_copy = false), Err(LAYOUT.to_string()));
        assert_eq!(std::fs::read_to_string(&f).unwrap(), text);
    }

    #[cfg(unix)]
    #[test]
    fn new_config_folders_are_0700() {
        use std::os::unix::fs::PermissionsExt;
        let d = Tmp::new("mig");
        std::fs::create_dir_all(d.0.join("snip")).unwrap();
        std::fs::write(d.0.join("snip").join("config.toml"), "auto_copy = false\n").unwrap();
        migrate_old_config(&d.0.join("snipfast").join("config.toml"));
        let m = std::fs::metadata(d.0.join("snipfast"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(m & 0o777 & !0o700, 0);
    }

    #[test]
    fn banner_texts_and_save_errors_are_short_fixed_words() {
        use std::io::{Error, ErrorKind};
        assert_eq!(why(E_LINK), Why::Link);
        assert_eq!(why("larger than 64 KiB"), Why::Bad);
        for w in [Why::Link, Why::Bad, Why::NoFolder] {
            assert!(!w.title().is_empty() && !w.note().is_empty());
        }
        assert_eq!(
            io_words(&Error::from(ErrorKind::PermissionDenied)),
            "permission denied"
        );
        assert_eq!(
            io_words(&Error::from(ErrorKind::ReadOnlyFilesystem)),
            "the disk is read-only"
        );
        assert_eq!(
            io_words(&Error::from(ErrorKind::StorageFull)),
            "the disk is full"
        );
        assert_eq!(
            io_words(&Error::other("/secret/path")),
            "the file could not be written"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_save_names_no_path() {
        use std::os::unix::fs::PermissionsExt;
        let d = Tmp::new("rofolder");
        std::fs::write(d.file(), "auto_copy = true\n").unwrap();
        std::fs::set_permissions(&d.0, std::fs::Permissions::from_mode(0o500)).unwrap();
        let r = set_at(&d.file(), |c| c.auto_copy = false);
        std::fs::set_permissions(&d.0, std::fs::Permissions::from_mode(0o700)).unwrap();
        // root can write into a 0500 folder: then there is no error to check
        if let Err(e) = r {
            assert_eq!(e, "Could not save config.toml: permission denied.");
        }
    }

    #[test]
    fn theme_and_cursor_keys() {
        assert_eq!(parse("theme = \"dark\"").unwrap().theme, ThemePref::Dark);
        assert!(parse("theme = \"Dark\"").is_err());
        assert!(!parse("record_cursor = false").unwrap().record_cursor);
        assert!(Config::default().record_cursor);
    }

    #[cfg(not(windows))]
    #[test]
    fn config_base_dir_order() {
        let s = |v: &str| Some(OsString::from(v));
        assert_eq!(base_dir(s("/x"), s("/h")), Some(PathBuf::from("/x")));
        assert_eq!(base_dir(None, s("/h")), Some(PathBuf::from("/h/.config")));
        assert_eq!(base_dir(s(""), s("/h")), Some(PathBuf::from("/h/.config")));
        assert_eq!(
            base_dir(s("rel"), s("/h")),
            Some(PathBuf::from("/h/.config"))
        );
        assert_eq!(base_dir(None, None), None);
    }
}
