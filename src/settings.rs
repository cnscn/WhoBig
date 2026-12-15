//! 界面偏好（默认语言 / 主题）的落盘记忆。
//!
//! 用户切过一次语言或主题，下次启动就应该还是那样。
//! 文件放在 `%LOCALAPPDATA%\whobig\settings.txt`，纯 key=value，只认下面两行：
//!
//! ```text
//! lang=en
//! theme=dark
//! ```
//!
//! 解析是宽容的：读不到、写坏了、键名不认识，一律当「没有记忆」，回落到编译期默认值。

use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    /// 界面默认语言是否英文
    pub english: bool,
    /// 是否深色主题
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

/// 设置文件位置；`WHOBIG_SETTINGS` 可以覆盖（测试和便携使用都方便）
pub fn path() -> PathBuf {
    if let Some(p) = std::env::var_os("WHOBIG_SETTINGS") {
        return PathBuf::from(p);
    }
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("whobig").join("settings.txt")
}

/// 读默认位置的设置；没有记忆时返回 None
pub fn load() -> Option<Settings> {
    load_from(&path())
}

/// 从指定文件读设置；文件不存在或两个键都没认出来时返回 None
pub fn load_from(path: &Path) -> Option<Settings> {
    let text = std::fs::read_to_string(path).ok()?;
    parse(&text)
}

/// 写到默认位置；失败就算了（不打扰用户）
pub fn save(settings: &Settings) {
    let _ = save_to(&path(), settings);
}

/// 写到指定文件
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

/// 解析设置文本；一个可识别的键都没有时返回 None（区别于「有记忆但都是默认值」）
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
            parse("# 注释\nlang=EN\ntheme=Dark\n"),
            Some(Settings {
                english: true,
                dark: true
            })
        );
        // 只认出一个键时，另一个键保持默认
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
