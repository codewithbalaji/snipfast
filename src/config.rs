//! Optional TOML config. The file is only ever read (the one-time copy from the old "snip" folder aside), never written.
use std::ffi::OsString;
use std::path::{Path, PathBuf};

#[derive(serde::Deserialize, Debug, PartialEq)]
#[serde(default)]
pub struct Config {
    /// Copy every snip to the clipboard as soon as it is selected.
    pub auto_copy: bool,
    /// false = ask clipboard managers / Windows clipboard history not to keep snips.
    pub clipboard_history: bool,
    /// Linux: stop serving the clipboard after N minutes. 0 = no limit.
    pub clipboard_linger_max_mins: u32,
    /// Daemon only (Linux): the key that starts a snip. "" = none. On Wayland GNOME only takes it as a suggestion.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub hotkey: String,
    /// Daemon only: the mode of snips the daemon starts (hotkey, tray).
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    pub default_mode: crate::Mode,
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
            hotkey: "Super+Shift+S".into(),
            default_mode: crate::Mode::Rect,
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

/// One-time, best effort: the app was called "snip" before; copy its config if the new folder does not exist yet.
/// State, lock and token files are not migrated (they start fresh).
fn migrate_old_config(path: &Path) {
    let (Some(dir), Some(base)) = (path.parent(), path.parent().and_then(Path::parent)) else {
        return;
    };
    let old = base.join("snip").join("config.toml");
    if old.is_file() && !dir.exists() && std::fs::create_dir_all(dir).is_ok() {
        let _ = std::fs::copy(&old, path);
    }
}

pub fn load() -> Config {
    let Some(path) = config_path() else {
        return Config::default();
    };
    migrate_old_config(&path);
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Config::default(),
        Err(e) => {
            eprintln!("snipfast: ignoring config: {e}");
            return invalid();
        }
    };
    parse(&text).unwrap_or_else(|e| {
        eprintln!("snipfast: ignoring config: {e}");
        invalid()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_config_is_copied_once() {
        let base = std::env::temp_dir().join(format!("snipfast-cfg-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("snip")).unwrap();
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
                hotkey: "Super+Shift+S".into(),
                default_mode: crate::Mode::Rect,
                warning: None
            }
        );
        assert_eq!(parse("").unwrap(), Config::default());
        assert_eq!(Config::default().hotkey, "Super+Shift+S");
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
