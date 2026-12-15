//! On-disk memory for UI preferences (default language / theme).
//!
//! Once the user toggles the language or the theme, the next launch should look the same.
//! The file lives at `%LOCALAPPDATA%\whobig\settings.txt` as plain key=value, and only two keys count:
//!
//! ```text
//! lang=en
//! theme=dark
//! ```
//!
//! Parsing is forgiving: unreadable, corrupted or unknown keys simply mean "no memory", and the compile-time default wins.

use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    /// Whether English is the default UI language
    pub english: bool,
    /// Whether the dark theme is on
    pub dark: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            english: false,
            dark: false,
        }
    }
}

/// Settings file location; `WHOBIG_SETTINGS` overrides it (convenient for tests and portable use)
pub fn path() -> PathBuf {
    if let Some(p) = std::env::var_os("WHOBIG_SETTINGS") {
        return PathBuf::from(p);
    }
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("whobig").join("settings.txt")
}

/// Read the settings at the default location; None when nothing was remembered
pub fn load() -> Option<Settings> {
    load_from(&path())
}

/// Read settings from a specific file; None when the file is missing or no key was recognised
pub fn load_from(path: &Path) -> Option<Settings> {
    let text = std::fs::read_to_string(path).ok()?;
    parse(&text)
}

/// Write to the default location; failures are ignored (never bother the user)
pub fn save(settings: &Settings) {
    let _ = save_to(&path(), settings);
}

/// Write to a specific file
pub fn save_to(path: &Path, settings: &Settings) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let text = format!(
        "lang={}\ntheme={}\n",
        if settings.english { "en" } else { "zh" },
        if settings.dark { "dark" } else { "light" }
    );
    std::fs::write(path, text)
}

/// Parse settings text; None when not a single key was recognised (as opposed to remembered defaults)
pub fn parse(text: &str) -> Option<Settings> {
    let mut out: Option<Settings> = None;
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key.trim().to_ascii_lowercase().as_str() {
            "lang" => match value.to_ascii_lowercase().as_str() {
                "en" | "english" => out.get_or_insert_with(Settings::default).english = true,
                "zh" | "chinese" | "cn" => out.get_or_insert_with(Settings::default).english = false,
                _ => {}
            },
            "theme" => match value.to_ascii_lowercase().as_str() {
                "dark" => out.get_or_insert_with(Settings::default).dark = true,
                "light" => out.get_or_insert_with(Settings::default).dark = false,
                _ => {}
            },
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_through_a_file() {
        let dir = std::env::temp_dir().join(format!("whobig-settings-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let file = dir.join("settings.txt");
        let want = Settings {
            english: true,
            dark: true,
        };
        save_to(&file, &want).unwrap();
        assert_eq!(load_from(&file), Some(want));

        let want = Settings {
            english: false,
            dark: true,
        };
        save_to(&file, &want).unwrap();
        assert_eq!(load_from(&file), Some(want));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_file_means_no_memory() {
        let file = std::env::temp_dir().join("whobig-settings-does-not-exist.txt");
        let _ = std::fs::remove_file(&file);
        assert_eq!(load_from(&file), None);
    }

    #[test]
    fn garbage_and_unknown_keys_are_ignored() {
        assert_eq!(parse(""), None);
        assert_eq!(parse("hello world\nfoo=bar\n"), None);
        assert_eq!(
            parse("# comment\nlang=EN\ntheme=Dark\n"),
            Some(Settings {
                english: true,
                dark: true
            })
        );
        // When only one key is recognised, the other keeps its default
        assert_eq!(
            parse("theme=light\n"),
            Some(Settings {
                english: false,
                dark: false
            })
        );
        assert_eq!(parse("lang=xx\n"), None);
    }
}
