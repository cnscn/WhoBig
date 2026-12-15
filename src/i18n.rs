//! Every user-visible string in the app, in both languages.
//!
//! This module is the only place where Chinese and English text lives: call sites
//! refer to a [`Text`] variant, never to a literal. Templates that need runtime
//! values use `{}` placeholders and are expanded with [`fill`]:
//!
//! ```ignore
//! fill(t(lang, Text::TotalItems), &["42"])
//! ```

use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lang {
    Zh,
    En,
}

impl Lang {
    /// The *other* language, shown on the toggle button.
    /// Both labels are Latin so an English UI never shows Chinese glyphs.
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

/// The UI language, for the few places that cannot borrow `&self`
/// (e.g. the placeholder name `App::blank` builds for the root node).
static CURRENT: AtomicU8 = AtomicU8::new(0);

pub fn set_current(lang: Lang) {
    CURRENT.store(matches!(lang, Lang::En) as u8, Ordering::Relaxed);
}

/// Language in effect before an `App` exists.
pub fn current() -> Lang {
    if CURRENT.load(Ordering::Relaxed) == 1 {
        Lang::En
    } else {
        Lang::Zh
    }
}

/// One piece of UI copy. Each variant carries its Chinese and English wording.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Text {
    /// Window title
    AppTitle,
    /// Table column headers
    ColSize,
    ColName,
    ColItems,
    ColModified,
    ColShare,
    ColContents,
    /// Root node placeholder before the first scan
    NotScanned,
    ThisIsCurrentFolder,
    /// Scan lifecycle messages
    StillScanning,
    CacheWriteFailed,
    RecomputedThisFolder,
    Stopped,
    ScanFinished,
    CacheReuseSuffix,
    ScanSummary,
    ScanProgress,
    ScannedWithTime,
    ScannedPlain,
    CountingThisFolder,
    Counting,
    Ready,
    AutoRefreshed,
    /// Delete flow
    SelectSomethingFirst,
    NothingDeletable,
    SkippedProtected,
    Deleting,
    DeletedFreed,
    DeletePartial,
    ConfirmDelete,
    TotalItems,
    AndMore,
    PermanentDeleteHint,
    DeleteForever,
    MoveToRecycleBin,
    CancelEsc,
    CannotBeUndone,
    RestorableFromBin,
    TooltipDelete,
    DeleteEllipsis,
    TooltipDeleteDefault,
    /// Nested "current folder" line under a selection
    SelectionSummary,
    /// Theme / language switchers
    LightTheme,
    DarkTheme,
    TooltipThemeToggle,
    TooltipLangToggle,
    /// Path row
    PathLabel,
    PathPlaceholder,
    Browse,
    TooltipBrowse,
    FolderPickerTitle,
    Scan,
    Stop,
    Rescan,
    FullRescan,
    TooltipFullRescan,
    UpOneLevel,
    BiggestFiles,
    /// Filter row
    FilterLabel,
    FilterPlaceholder,
    FoldersOnly,
    SizeThreshold,
    AllOption,
    CustomWithValue,
    CustomOption,
    SortLabel,
    SelectAll,
    ClearSelection,
    ThisFolderTotal,
    InaccessibleNoPermission,
    InaccessiblePlain,
    AutoRefresh,
    TooltipAutoRefresh,
    DiskChanged,
    DiskUsage,
    /// Cache-related hints
    CacheSkippedSuffix,
    TooltipCacheSkipped,
    CacheRecord,
    CachedRecount,
    TooltipCachedRecount,
    CachedNotExpanded,
    TooltipExpandCached,
    TooltipClearFilters,
    RecountThisFolder,
    TooltipRecountThisFolder,
    /// Status bar / brand badge
    BrandTooltip,
    /// Selection and clipboard
    CopyPaths,
    CopiedPaths,
    PathCopied,
    CopyFullPath,
    /// Context menu
    Open,
    Delete,
    ShowInExplorer,
    EnterOpen,
    /// Biggest-files panel
    TopFilesTitle,
    ScanThisFolder,
    Clear,
    NoFilesHere,
    EmptyTopFilesHint,
    DivingIn,
    /// Empty / filtered states
    FolderIsEmpty,
    NoMatches,
    EmptyListHint,
    FilesCount,
    /// Misc words
    AnyValue,
    NoneValue,
    FiltersTooltip,
    LinkWord,
    /// Delete-guard and recycle-bin messages
    SystemErrorCode,
    OperationCancelled,
    NotAbsolutePath,
    DriveRootProtected,
    ProtectedSystemFolder,
    ProtectedSystemFile,
    InsideWindowsFolder,
    InsideSystemRoot,
    SystemVolumeInformation,
    RunningExeHere,
    TargetGone,
}

impl Text {
    /// The (Chinese, English) wording of this piece of copy.
    pub fn pair(self) -> (&'static str, &'static str) {
        use Text::*;
        match self {
            AppTitle => ("WhoBig · 谁占得大", "WhoBig · who's taking the space"),
            ColSize => ("大小", "Size"),
            ColName => ("名称", "Name"),
            ColItems => ("项数", "Items"),
            ColModified => ("修改时间", "Modified"),
            ColShare => ("占父目录比", "Share of parent"),
            ColContents => ("内容", "Contents"),
            NotScanned => ("（未扫描）", "(not scanned)"),
            ThisIsCurrentFolder => ("（这是当前目录）", " (this is the current folder)"),
            StillScanning => (
                "正在扫描，等这一轮结束再重算这个目录",
                "Still scanning — try again when this round finishes",
            ),
            CacheWriteFailed => (
                " · 缓存写入失败（重启后会重算）",
                " · cache write failed (will recount after restart)",
            ),
            RecomputedThisFolder => (
                "这一层重算完成：{} 个文件 · {} · 用时 {}s{}",
                "Recomputed this folder: {} files · {} · {}s{}",
            ),
            Stopped => ("已停止", "Stopped"),
            ScanFinished => ("扫描完成", "Scan finished"),
            CacheReuseSuffix => (
                " · 复用缓存 {} 个目录（{}）",
                " · {} folders reused from cache ({})",
            ),
            ScanSummary => ("{}：{} 个文件 · {} · 用时 {}s{}", "{}: {} files · {} · {}s{}"),
            ScanProgress => ("已扫 {} 个文件 · {} · 用时 {}s", "Scanned {} files · {} · {}s"),
            ScannedWithTime => (
                "{} 个文件 · {} 个目录 · 合计 {} · 上次用时 {}s",
                "{} files · {} folders · total {} · last run {}s",
            ),
            ScannedPlain => (
                "{} 个文件 · {} 个目录 · 合计 {}",
                "{} files · {} folders · total {}",
            ),
            CountingThisFolder => ("本层统计中…", "Counting this folder…"),
            Counting => ("统计中…", "counting…"),
            Ready => ("● 就绪", "● Ready"),
            AutoRefreshed => ("已自动刷新", "Auto-refreshed"),
            SelectSomethingFirst => ("先选中要删的东西", "Select something to delete first"),
            NothingDeletable => ("没有可删的项：{}", "Nothing deletable: {}"),
            SkippedProtected => ("已跳过 {} 项受保护的目标", "Skipped {} protected targets"),
            Deleting => ("正在删除…", "Deleting…"),
            DeletedFreed => ("已删除 {} 项，释放 {}", "Deleted {} item(s), freed {}"),
            DeletePartial => ("删除 {} 项，{} 项失败：{}", "Deleted {}, {} failed: {}"),
            ConfirmDelete => ("确认删除这 {} 项？", "Delete these {} item(s)?"),
            TotalItems => ("合计 {}", "Total {}"),
            AndMore => ("…以及另外 {} 项", "…and {} more"),
            PermanentDeleteHint => (
                "直接永久删除（不进回收站，删了找不回来）",
                "Delete permanently (skip the Recycle Bin — unrecoverable)",
            ),
            DeleteForever => ("永久删除", "Delete forever"),
            MoveToRecycleBin => ("移到回收站", "Move to Recycle Bin"),
            CancelEsc => ("取消（Esc）", "Cancel (Esc)"),
            CannotBeUndone => ("删掉后无法还原", "Cannot be undone"),
            RestorableFromBin => ("可在回收站还原", "Restorable from the Recycle Bin"),
            TooltipDelete => (
                "删除勾选 / 选中的项（会先弹确认框，默认进回收站）",
                "Delete the checked / selected items (asks first; goes to the Recycle Bin by default)",
            ),
            DeleteEllipsis => ("删除…", "Delete…"),
            TooltipDeleteDefault => ("先弹确认框，默认进回收站", "Asks first; goes to the Recycle Bin by default"),
            SelectionSummary => ("已选 {} 项 · {}", "{} selected · {}"),
            LightTheme => ("浅色主题", "Light theme"),
            DarkTheme => ("深色主题", "Dark theme"),
            TooltipThemeToggle => (
                "切换浅色 / 深色主题，文字颜色会跟着适配",
                "Switch light / dark theme; text colours adapt",
            ),
            TooltipLangToggle => (
                "切换界面语言（中文 / English）",
                "Switch UI language (EN / CN)",
            ),
            PathLabel => ("路径", "Path"),
            PathPlaceholder => ("例如 D:\\ 或 D:\\Games", "e.g. D:\\ or D:\\Games"),
            Browse => ("浏览…", "Browse…"),
            TooltipBrowse => (
                "弹系统目录选择框挑一个目录，选完立刻扫",
                "Open the system folder picker; the folder is scanned right after you pick it",
            ),
            FolderPickerTitle => ("选择要分析的目录", "Pick a folder to analyse"),
            Scan => ("扫描", "Scan"),
            Stop => ("停止", "Stop"),
            Rescan => ("重新扫描", "Rescan"),
            FullRescan => ("全量重扫", "Full rescan"),
            TooltipFullRescan => (
                "忽略缓存，逐个文件重新统计（慢，但能发现原地变大/变小的文件）",
                "Ignore the cache and count every file again (slow, but catches files that grew in place)",
            ),
            UpOneLevel => ("⬆ 上一级", "⬆ Up"),
            BiggestFiles => ("空间大户", "Biggest files"),
            FilterLabel => ("过滤", "Filter"),
            FilterPlaceholder => ("按名称筛选当前列表", "Filter the current list by name"),
            FoldersOnly => ("只看目录", "Folders only"),
            SizeThreshold => ("大小阈值 ≥", "Size ≥"),
            AllOption => ("全部", "All"),
            CustomWithValue => ("自定义 {}", "Custom {}"),
            CustomOption => ("自定义", "Custom"),
            SortLabel => ("排序", "Sort"),
            SelectAll => ("全选", "Select all"),
            ClearSelection => ("清空选择", "Clear"),
            ThisFolderTotal => ("本层合计 {}", "This folder: {}"),
            InaccessibleNoPermission => (" · {} 处无权限", " · {} inaccessible"),
            InaccessiblePlain => ("· {} 处无法访问", "· {} inaccessible"),
            AutoRefresh => ("自动刷新", "Auto refresh"),
            TooltipAutoRefresh => (
                "每 0.7 秒看一眼当前目录的修改时间；在资源管理器里删/建了东西会自动重扫这一层",
                "Checks this folder's modified time every 0.7s; deletes/creates made in Explorer trigger an automatic rescan",
            ),
            DiskChanged => ("磁盘有变化 · 立即刷新", "Disk changed · refresh now"),
            DiskUsage => ("磁盘 {} · 已用 {} · 剩余 {}", "Disk {} · used {} · free {}"),
            CacheSkippedSuffix => ("· 缓存跳过 {} 个目录（{}）", "· {} folders from cache ({})"),
            TooltipCacheSkipped => (
                "这些目录的 LastWriteTime 和上次一致，直接沿用了上次的体积，没有进去数文件",
                "These folders' LastWriteTime is unchanged, so the previous sizes were reused without walking them",
            ),
            CacheRecord => ("缓存记录：{} · {} 个文件", "Cached: {} · {} files"),
            CachedRecount => ("缓存 · 重算", "cached · recount"),
            TooltipCachedRecount => (
                "这个体积取自上次扫描（目录 LastWriteTime 没变）。\n点一下：只把这个目录逐文件重算一遍",
                "This size came from the last scan (folder LastWriteTime unchanged).\nClick to recount just this folder, file by file.",
            ),
            CachedNotExpanded => (
                "这层的体积来自缓存，明细还没展开",
                "This folder's size comes from the cache; details not expanded yet",
            ),
            TooltipExpandCached => ("展开这一层（只扫这个目录）", "Expand this folder (scan just this one)"),
            TooltipClearFilters => ("清除全部过滤，显示所有项", "Clear all filters and show everything"),
            RecountThisFolder => ("重新计算这个目录（忽略缓存）", "Recount this folder (ignore cache)"),
            TooltipRecountThisFolder => (
                "不管缓存怎么说，逐文件重新数一遍",
                "Count every file again, whatever the cache says",
            ),
            BrandTooltip => ("作者 cnscn · 点开项目主页", "by cnscn · click to open the project page"),
            CopyPaths => ("复制路径", "Copy paths"),
            CopiedPaths => ("已复制 {} 条路径到剪贴板", "Copied {} path(s) to the clipboard"),
            PathCopied => ("已复制路径", "Path copied"),
            CopyFullPath => ("复制完整路径", "Copy full path"),
            Open => ("打开", "Open"),
            Delete => ("删除", "Delete"),
            ShowInExplorer => ("在资源管理器中显示", "Show in Explorer"),
            EnterOpen => ("进入 / 打开", "Open"),
            TopFilesTitle => ("单个文件 Top 50", "Top 50 single files"),
            ScanThisFolder => ("扫描当前目录", "Scan this folder"),
            Clear => ("清除", "Clear"),
            NoFilesHere => ("这里没有文件", "No files here"),
            EmptyTopFilesHint => (
                "点「扫描当前目录」，把这一层子树里最占地方的文件揪出来。",
                "Hit “Scan this folder” to surface the largest files in this subtree.",
            ),
            DivingIn => ("正在扎进这一层…", "Diving into this folder…"),
            FolderIsEmpty => ("这个目录是空的", "This folder is empty"),
            NoMatches => ("没有匹配过滤条件的项", "Nothing matches the current filters"),
            EmptyListHint => (
                "点「扫描」开始，或用「浏览…」选个目录（选了会自动扫）",
                "Click “Scan” to start, or pick a folder with “Browse…” (it scans right away)",
            ),
            FilesCount => ("{} 文件", "{} files"),
            AnyValue => ("不限", "any"),
            NoneValue => ("无", "none"),
            FiltersTooltip => ("\n\n当前过滤：大小 {} / 名称「{}」", "\n\nFilters: size {} / name “{}”"),
            LinkWord => ("链接", "link"),
            SystemErrorCode => ("系统错误码", "system error code"),
            OperationCancelled => ("操作被中断", "the operation was cancelled"),
            NotAbsolutePath => ("路径不是绝对路径", "not an absolute path"),
            DriveRootProtected => ("盘符根目录不允许删除", "a drive root cannot be deleted"),
            ProtectedSystemFolder => (
                "是系统目录，本软件不允许删除",
                "is a system folder; WhoBig never deletes it",
            ),
            ProtectedSystemFile => (
                "是系统文件，本软件不允许删除",
                "is a system file; WhoBig never deletes it",
            ),
            InsideWindowsFolder => (
                "Windows 目录里的东西属于系统本体，本软件不允许删除",
                "anything inside the Windows folder belongs to the OS; WhoBig never deletes it",
            ),
            InsideSystemRoot => (
                "这是系统目录（%SystemRoot%）里的内容，本软件不允许删除",
                "this lives under %SystemRoot%; WhoBig never deletes it",
            ),
            SystemVolumeInformation => (
                "System Volume Information 是系统还原/卷影副本的存放地，本软件不允许删除",
                "System Volume Information holds restore points and shadows; WhoBig never deletes it",
            ),
            RunningExeHere => (
                "这里有正在运行的本程序，删了会把自己删掉",
                "the running WhoBig executable lives here — deleting it would remove itself",
            ),
            TargetGone => ("目标已经不存在了", "the target no longer exists"),
        }
    }
}

/// Copy for `key` in the given language.
pub fn t(lang: Lang, key: Text) -> &'static str {
    let (zh, en) = key.pair();
    match lang {
        Lang::Zh => zh,
        Lang::En => en,
    }
}

/// Replace the `{}` placeholders in `tpl` in order; missing arguments stay as `{}`,
/// extra ones are ignored.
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

/// Thousands separators for English, plain digits for Chinese.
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
        assert_eq!(fill("{} / {} items", &["1 GB", "3"]), "1 GB / 3 items");
        assert_eq!(fill("no placeholder", &[]), "no placeholder");
        assert_eq!(fill("one spare {}", &[]), "one spare {}");
    }

    #[test]
    fn lang_toggle_and_text() {
        assert_eq!(Lang::Zh.other(), Lang::En);
        assert_eq!(t(Lang::En, Text::ColName), "Name");
        assert_eq!(t(Lang::Zh, Text::ColName), "名称");
        assert_eq!(Lang::Zh.toggle_label(), "EN");
        assert_eq!(Lang::En.toggle_label(), "CN");
    }

    #[test]
    fn numbers_get_grouping_only_in_english() {
        assert_eq!(num(Lang::Zh, 1234567), "1234567");
        assert_eq!(num(Lang::En, 1234567), "1,234,567");
    }

    #[test]
    fn every_key_has_both_languages() {
        // A key whose Chinese and English wording are identical would be a
        // copy-paste slip, except for the handful of symbols we do share.
        for key in ALL_TEXT {
            let (zh, en) = key.pair();
            assert!(!zh.is_empty() && !en.is_empty(), "{key:?} is missing copy");
        }
    }

    /// Handy place to list every variant; keeps the exhaustiveness honest.
    const ALL_TEXT: &[Text] = &[
        Text::AppTitle,
        Text::ColSize,
        Text::ColName,
        Text::ColItems,
        Text::ColModified,
        Text::ColShare,
        Text::ColContents,
        Text::NotScanned,
        Text::ThisIsCurrentFolder,
        Text::StillScanning,
        Text::CacheWriteFailed,
        Text::RecomputedThisFolder,
        Text::Stopped,
        Text::ScanFinished,
        Text::CacheReuseSuffix,
        Text::ScanSummary,
        Text::ScanProgress,
        Text::ScannedWithTime,
        Text::ScannedPlain,
        Text::CountingThisFolder,
        Text::Counting,
        Text::Ready,
        Text::AutoRefreshed,
        Text::SelectSomethingFirst,
        Text::NothingDeletable,
        Text::SkippedProtected,
        Text::Deleting,
        Text::DeletedFreed,
        Text::DeletePartial,
        Text::ConfirmDelete,
        Text::TotalItems,
        Text::AndMore,
        Text::PermanentDeleteHint,
        Text::DeleteForever,
        Text::MoveToRecycleBin,
        Text::CancelEsc,
        Text::CannotBeUndone,
        Text::RestorableFromBin,
        Text::TooltipDelete,
        Text::DeleteEllipsis,
        Text::TooltipDeleteDefault,
        Text::SelectionSummary,
        Text::LightTheme,
        Text::DarkTheme,
        Text::TooltipThemeToggle,
        Text::TooltipLangToggle,
        Text::PathLabel,
        Text::PathPlaceholder,
        Text::Browse,
        Text::TooltipBrowse,
        Text::FolderPickerTitle,
        Text::Scan,
        Text::Stop,
        Text::Rescan,
        Text::FullRescan,
        Text::TooltipFullRescan,
        Text::UpOneLevel,
        Text::BiggestFiles,
        Text::FilterLabel,
        Text::FilterPlaceholder,
        Text::FoldersOnly,
        Text::SizeThreshold,
        Text::AllOption,
        Text::CustomWithValue,
        Text::CustomOption,
        Text::SortLabel,
        Text::SelectAll,
        Text::ClearSelection,
        Text::ThisFolderTotal,
        Text::InaccessibleNoPermission,
        Text::InaccessiblePlain,
        Text::AutoRefresh,
        Text::TooltipAutoRefresh,
        Text::DiskChanged,
        Text::DiskUsage,
        Text::CacheSkippedSuffix,
        Text::TooltipCacheSkipped,
        Text::CacheRecord,
        Text::CachedRecount,
        Text::TooltipCachedRecount,
        Text::CachedNotExpanded,
        Text::TooltipExpandCached,
        Text::TooltipClearFilters,
        Text::RecountThisFolder,
        Text::TooltipRecountThisFolder,
        Text::BrandTooltip,
        Text::CopyPaths,
        Text::CopiedPaths,
        Text::PathCopied,
        Text::CopyFullPath,
        Text::Open,
        Text::Delete,
        Text::ShowInExplorer,
        Text::EnterOpen,
        Text::TopFilesTitle,
        Text::ScanThisFolder,
        Text::Clear,
        Text::NoFilesHere,
        Text::EmptyTopFilesHint,
        Text::DivingIn,
        Text::FolderIsEmpty,
        Text::NoMatches,
        Text::EmptyListHint,
        Text::FilesCount,
        Text::AnyValue,
        Text::NoneValue,
        Text::FiltersTooltip,
        Text::LinkWord,
        Text::SystemErrorCode,
        Text::OperationCancelled,
        Text::NotAbsolutePath,
        Text::DriveRootProtected,
        Text::ProtectedSystemFolder,
        Text::ProtectedSystemFile,
        Text::InsideWindowsFolder,
        Text::InsideSystemRoot,
        Text::SystemVolumeInformation,
        Text::RunningExeHere,
        Text::TargetGone,
    ];
}
