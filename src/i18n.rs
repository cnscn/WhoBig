//! 界面文案的中英两套。
//!
//! 用法：`t(lang, "中文", "English")`，带占位符的用 `fill(t(lang, "合计 {}", "Total {}"), &[..])`。
//! 之所以不用 key → 表的写法：文案就地写在用到的地方，改一处就改一处，不会出现
//! 「表里有、界面上没人用」的僵尸条目。

use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lang {
    Zh,
    En,
}

impl Lang {
    /// 切换按钮上显示的「另一个语言」。
    /// 两边都用拉丁字母（EN / CN），英文界面里不会突然冒出中文。
    pub fn toggle_label(self) -> &'static str {
        match self {
            Lang::Zh => "EN",
            Lang::En => "CN",
        }
    }

    pub fn other(self) -> Lang {
        match self {
            Lang::Zh => Lang::En,
            Lang::En => Lang::Zh,
        }
    }
}

/// 全局当前语言（少数拿不到 `&self` 的地方用它，比如 `App::blank` 造节点时的占位名）
static CURRENT: AtomicU8 = AtomicU8::new(0);

pub fn set_current(lang: Lang) {
    CURRENT.store(matches!(lang, Lang::En) as u8, Ordering::Relaxed);
}

/// 当前语言（`App` 还没造出来时用，比如根节点的占位名）
pub fn current() -> Lang {
    if CURRENT.load(Ordering::Relaxed) == 1 {
        Lang::En
    } else {
        Lang::Zh
    }
}

/// 取当前语言的文案
pub fn t(lang: Lang, zh: &'static str, en: &'static str) -> &'static str {
    match lang {
        Lang::Zh => zh,
        Lang::En => en,
    }
}

/// 把模板里依次出现的 `{}` 换成实参（不够的留着，多的忽略）
pub fn fill(tpl: &str, args: &[&str]) -> String {
    let mut out = String::with_capacity(tpl.len() + 32);
    let mut rest = tpl;
    let mut i = 0;
    while let Some(pos) = rest.find("{}") {
        out.push_str(&rest[..pos]);
        if let Some(a) = args.get(i) {
            out.push_str(a);
        } else {
            out.push_str("{}");
        }
        i += 1;
        rest = &rest[pos + 2..];
    }
    out.push_str(rest);
    out
}

/// 千分位数字，英文界面里读着舒服一些；中文界面沿用原样
pub fn num(lang: Lang, n: u64) -> String {
    match lang {
        Lang::Zh => n.to_string(),
        Lang::En => {
            let s = n.to_string();
            let mut out = String::new();
            for (i, c) in s.chars().enumerate() {
                if i > 0 && (s.len() - i) % 3 == 0 {
                    out.push(',');
                }
                out.push(c);
            }
            out
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fill_replaces_in_order() {
        assert_eq!(fill("合计 {} / {} 项", &["1 GB", "3"]), "合计 1 GB / 3 项");
        assert_eq!(fill("没有占位符", &[]), "没有占位符");
        assert_eq!(fill("多一个 {}", &[]), "多一个 {}");
    }

    #[test]
    fn lang_toggle_and_text() {
        assert_eq!(Lang::Zh.other(), Lang::En);
        assert_eq!(t(Lang::En, "名称", "Name"), "Name");
        assert_eq!(t(Lang::Zh, "名称", "Name"), "名称");
        assert_eq!(Lang::Zh.toggle_label(), "EN");
        assert_eq!(Lang::En.toggle_label(), "CN");
    }

    #[test]
    fn numbers_get_grouping_only_in_english() {
        assert_eq!(num(Lang::Zh, 1234567), "1234567");
        assert_eq!(num(Lang::En, 1234567), "1,234,567");
    }
}
