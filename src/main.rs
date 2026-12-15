//! WhoBig 谁占得大
//!
//! Rust + egui 实现的目录体积分析器：
//! * 选中任意盘符/目录，后台线程异步遍历，边扫边出结果
//! * 逐层进入子目录，随时看到该层的体积排行
//! * 勾选框 + Ctrl 点选（增删）+ Shift 点选（连选）批量操作
//! * 「空间大户」侧栏一键找出子树里最大的单个文件

// 发行版是 GUI 程序：双击不弹黑色控制台窗口。
// （debug 构建保留控制台，方便看 println 的调试输出）
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod cache;
mod i18n;
mod model;
mod scan;
mod settings;
mod util;

use eframe::egui;
use egui::{Align, Color32, CornerRadius, Key, Layout, RichText, Sense, TextStyle};
use egui_extras::{Column, TableBuilder};
use i18n::{Lang, fill, t};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use model::{Node, Tree};
use scan::{Cancel, Done, Item, Msg};
use util::{
    delete_guard, delete_paths, drive_info, drives, fmt_count, fmt_size, fmt_time,
    open_in_explorer, open_url, pick_folder, shrink, tz_offset_secs,
};

const DIM: Color32 = Color32::from_rgb(144, 152, 164);
const ACCENT: Color32 = Color32::from_rgb(102, 170, 255);
const WARN: Color32 = Color32::from_rgb(255, 122, 108);
const OK: Color32 = Color32::from_rgb(120, 210, 150);

/// 程序图标（卡通胖子抱着装满的硬盘），同样是内嵌的
const ICON_PNG: &[u8] = include_bytes!("../assets/icon256.png");

/// 把内嵌 PNG 解成 egui 的图标数据
fn load_icon() -> Option<std::sync::Arc<egui::IconData>> {
    let img = image::load_from_memory(ICON_PNG).ok()?.to_rgba8();
    let (w, h) = (img.width(), img.height());
    Some(std::sync::Arc::new(egui::IconData {
        rgba: img.into_raw(),
        width: w,
        height: h,
    }))
}

fn main() -> eframe::Result<()> {
    // 无界面模式：whobig.exe --cli C:\  （只打印排行，不弹窗）
    let args: Vec<String> = std::env::args().collect();
    if let Some(pos) = args.iter().position(|a| a == "--cli") {
        let target = args
            .get(pos + 1)
            .cloned()
            .unwrap_or_else(|| "C:\\".to_string());
        let use_cache = !args.iter().any(|a| a == "--no-cache");
        cli_scan(PathBuf::from(target), use_cache);
        return Ok(());
    }

    // 界面语言先定下来：窗口标题要用，App 里的占位文案也要用
    // 优先级：命令行 --en / --zh > 上次记住的选择 > 编译特性 default-en
    let lang = lang_from_args(&args, settings::load().map(|s| s.english));
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1340.0, 850.0])
        .with_min_inner_size([960.0, 620.0])
        .with_title(t(
            lang,
            "WhoBig · 谁占得大",
            "WhoBig · who's taking the space",
        ));
    if let Some(icon) = load_icon() {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        "WhoBig",
        options,
        Box::new(|cc| {
            install_fonts(&cc.egui_ctx);
            install_style(&cc.egui_ctx);
            Ok(Box::new(App::new()))
        }),
    )
}

/// 界面语言的优先级：命令行 `--en` / `--zh` > 上次记住的选择 > 编译特性 `default-en` > 中文
fn lang_from_args(args: &[String], remembered: Option<bool>) -> Lang {
    if args.iter().any(|a| a == "--en" || a == "--english") {
        Lang::En
    } else if args.iter().any(|a| a == "--zh" || a == "--chinese") {
        Lang::Zh
    } else if let Some(english) = remembered {
        if english { Lang::En } else { Lang::Zh }
    } else {
        default_lang()
    }
}

/// 状态栏 `By Cnscn` 徽章点开去哪：默认 GitHub，Gitee 发行版用 `gitee-link` 特性指回 Gitee
#[cfg(feature = "gitee-link")]
const BADGE_URL: &str = "https://gitee.com/cnscn/whobig";
#[cfg(not(feature = "gitee-link"))]
const BADGE_URL: &str = "https://github.com/cnscn/WhoBig";

/// 深色主题的优先级：命令行 `--dark` > 上次记住的选择（`--light` 可临时压掉记忆）
fn dark_from_args(args: &[String], remembered: Option<bool>) -> bool {
    args.iter().any(|a| a == "--dark")
        || (remembered.unwrap_or(false) && !args.iter().any(|a| a == "--light"))
}

/// 没有任何输入（命令行与记忆都没有）时的语言：由编译特性 `default-en` 决定
fn default_lang() -> Lang {
    if cfg!(feature = "default-en") {
        Lang::En
    } else {
        Lang::Zh
    }
}

fn cli_scan(path: PathBuf, use_cache: bool) {
    // release 版是没有控制台的 GUI 子系统程序，--cli 时得先挂到启动它的控制台，
    // 否则 println! 没地方输出。
    #[cfg(all(windows, not(debug_assertions)))]
    unsafe {
        unsafe extern "system" {
            fn AttachConsole(dw_process_id: u32) -> i32;
        }
        const ATTACH_PARENT_PROCESS: u32 = 0xFFFF_FFFF;
        AttachConsole(ATTACH_PARENT_PROCESS);
    }

    let mut app = App::blank();
    app.start_scan_opt(path, use_cache);
    while app.scanning {
        app.drain(200);
        if app.scanning {
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    let root = app.tree.get(0);
    let total = root.size.max(1);
    println!("target  : {}", root.name);
    println!(
        "total   : {} / {} files / {} folders / {} inaccessible",
        fmt_size(root.size),
        fmt_count(root.files),
        fmt_count(root.dirs),
        fmt_count(root.errors as u64)
    );
    println!("elapsed : {:.2}s", app.stats.elapsed_ms as f64 / 1000.0);
    if app.cache_hits > 0 {
        println!(
            "cache   : skipped {} folders, saved {} of per-file counting",
            fmt_count(app.cache_hits),
            fmt_size(app.cache_bytes)
        );
    }
    if let Some((cap, free)) = app.disk {
        println!(
            "disk    : capacity {} / used {} / free {}",
            fmt_size(cap),
            fmt_size(cap.saturating_sub(free)),
            fmt_size(free)
        );
    }
    println!();

    let mut rows: Vec<u32> = root.children.clone();
    rows.sort_by_key(|id| std::cmp::Reverse(app.tree.get(*id).size));
    println!("{:<44} {:>12} {:>8}  {}", "name", "size", "share", "files");
    println!("{}", "-".repeat(84));
    for id in rows.iter().take(25) {
        let n = app.tree.get(*id);
        let name = app.tree.path_of(*id).display().to_string();
        println!(
            "{:<44} {:>12} {:>7.1}%  {}",
            shrink(&name, 44),
            fmt_size(n.size),
            n.size as f64 / total as f64 * 100.0,
            fmt_count(n.files)
        );
    }
}

/// 把系统中的中文字体塞进 egui，否则中文全是豆腐块
fn install_fonts(ctx: &egui::Context) {
    const CANDIDATES: [&str; 5] = [
        "C:\\Windows\\Fonts\\msyh.ttc",
        "C:\\Windows\\Fonts\\msyhbd.ttc",
        "C:\\Windows\\Fonts\\simhei.ttf",
        "C:\\Windows\\Fonts\\Deng.ttf",
        "C:\\Windows\\Fonts\\simsun.ttc",
    ];
    for path in CANDIDATES {
        let Ok(bytes) = std::fs::read(path) else {
            continue;
        };
        let mut fonts = egui::FontDefinitions::default();
        fonts.font_data.insert(
            "cjk".to_owned(),
            std::sync::Arc::new(egui::FontData::from_owned(bytes)),
        );
        for family in [egui::FontFamily::Proportional, egui::FontFamily::Monospace] {
            fonts
                .families
                .entry(family)
                .or_default()
                .insert(0, "cjk".to_owned());
        }
        ctx.set_fonts(fonts);
        return;
    }
}

fn light_visuals() -> egui::Visuals {
    let mut v = egui::Visuals::light();
    v.panel_fill = Color32::from_rgb(246, 248, 252);
    v.window_fill = Color32::from_rgb(255, 255, 255);
    v.extreme_bg_color = Color32::from_rgb(255, 255, 255);
    v.faint_bg_color = Color32::from_rgb(238, 241, 247);
    v.selection.bg_fill = Color32::from_rgb(178, 210, 248);
    v.selection.stroke = egui::Stroke::new(1.0, Color32::from_rgb(20, 92, 176));
    v.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0, Color32::from_rgb(214, 219, 228));
    v.widgets.inactive.bg_stroke = egui::Stroke::new(1.0, Color32::from_rgb(198, 204, 214));
    v.striped = true;
    v
}

fn dark_visuals() -> egui::Visuals {
    let mut v = egui::Visuals::dark();
    v.panel_fill = Color32::from_rgb(22, 24, 28);
    v.window_fill = Color32::from_rgb(30, 33, 39);
    v.extreme_bg_color = Color32::from_rgb(17, 19, 23);
    v.faint_bg_color = Color32::from_rgb(28, 31, 36);
    v.selection.bg_fill = Color32::from_rgb(48, 92, 158);
    v.selection.stroke = egui::Stroke::new(1.0, Color32::from_rgb(120, 180, 255));
    v.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0, Color32::from_rgb(44, 48, 56));
    v.striped = true;
    v
}

fn install_style(ctx: &egui::Context) {
    // egui 0.35 起样式分「浅色 / 深色」两套，两套都装好，运行时按开关切换即可。
    ctx.set_visuals_of(egui::Theme::Light, light_visuals());
    ctx.set_visuals_of(egui::Theme::Dark, dark_visuals());

    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = egui::vec2(8.0, 6.0);
        style.spacing.button_padding = egui::vec2(9.0, 3.0);
        style
            .text_styles
            .insert(TextStyle::Body, egui::FontId::proportional(14.0));
        style
            .text_styles
            .insert(TextStyle::Button, egui::FontId::proportional(13.5));
        style
            .text_styles
            .insert(TextStyle::Heading, egui::FontId::proportional(18.0));
        style
            .text_styles
            .insert(TextStyle::Small, egui::FontId::proportional(12.0));
        style
            .text_styles
            .insert(TextStyle::Monospace, egui::FontId::monospace(13.5));
    });
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SortKey {
    Size,
    Name,
    Count,
    Modified,
}

impl SortKey {
    fn idx(self) -> u8 {
        match self {
            SortKey::Size => 0,
            SortKey::Name => 1,
            SortKey::Count => 2,
            SortKey::Modified => 3,
        }
    }
    fn title(self, lang: Lang) -> &'static str {
        match self {
            SortKey::Size => t(lang, "大小", "Size"),
            SortKey::Name => t(lang, "名称", "Name"),
            SortKey::Count => t(lang, "项数", "Items"),
            SortKey::Modified => t(lang, "修改时间", "Modified"),
        }
    }
    fn default_desc(self) -> bool {
        !matches!(self, SortKey::Name)
    }
}

#[derive(PartialEq, Eq)]
struct CacheKey {
    current: u32,
    rev: u64,
    sort: u8,
    desc: bool,
    dirs_only: bool,
    filter: String,
    min_size: u64,
}

struct RowCache {
    key: CacheKey,
    rows: Vec<u32>,
}

#[derive(Clone, Default)]
struct Stats {
    files: u64,
    dirs: u64,
    bytes: u64,
    errors: u64,
    current: String,
    elapsed_ms: u64,
}

struct App {
    tree: Tree,
    current: u32,
    view_rev: u64,

    sort_key: SortKey,
    sort_desc: bool,
    filter: String,
    dirs_only: bool,
    /// 只显示不小于该字节数的项（0 = 全部）
    min_size: u64,
    cache: Option<RowCache>,

    sel: HashSet<u32>,
    anchor: Option<u32>,

    rx: Option<Receiver<Msg>>,
    cancel: Option<Cancel>,
    scanning: bool,
    /// 是否已经至少扫过一次（false 时列表是空的，界面提示用户点「扫描」）
    started: bool,
    /// 状态栏里「By cnscn」的范围，用来做悬停高亮
    brand_rect: egui::Rect,
    scan_started: Instant,
    stats: Stats,

    path_input: String,
    drives: Vec<String>,
    disk: Option<(u64, u64)>,
    tz: i64,

    show_top: bool,
    top_files: Option<(u32, Vec<(u64, u32)>)>,

    message: String,
    message_until: Option<Instant>,
    /// false = 浅色主题（默认），true = 深色主题
    dark_mode: bool,
    /// 「上一级」退回根目录时记下刚离开的目录名，扫描出该节点后自动选中
    pending_select: Option<String>,
    /// 是否使用磁盘缓存（关闭后是「全量重扫」）
    cache_enabled: bool,
    dir_cache: Option<std::sync::Arc<std::collections::HashMap<String, cache::Entry>>>,
    cache_file: Option<PathBuf>,
    cache_hits: u64,
    cache_bytes: u64,
    /// 正在展开某个缓存目录（只扫这一层子树，不覆盖整体统计）
    expanding: bool,
    expand_target: Option<u32>,
    /// 重算子目录前的 (体积, 文件数, 目录数)，用于把差额补到祖先上
    expand_old: Option<(u64, u64, u64)>,
    /// 等待用户确认的删除（确认框还没点「删除」）
    pending_delete: Option<DeleteReq>,
    /// 后台线程正在删，删完通过 channel 回报
    delete_job: Option<Receiver<DeleteDone>>,

    /// 当前目录在磁盘上的 mtime 基线：用来发现「在资源管理器里删/建了东西」
    watch_mtime: Option<u64>,
    watch_checked: Instant,
    stale: bool,
    stale_since: Option<Instant>,
    /// 发现磁盘变化后自动重扫当前目录（默认开）
    auto_refresh: bool,
    /// 上一次自动刷新发生的时间，用来在状态栏闪一下「已自动刷新」
    refreshed_at: Option<Instant>,
    /// 重扫后按名字恢复的选择
    restore_sel: Option<Vec<String>>,
    /// 界面语言（中 / 英），工具栏右上角切换
    lang: Lang,
    /// 窗口标题已经按哪个语言设置过（切换语言时用来只发一次 ViewportCommand）
    title_lang: Option<Lang>,
}

/// 待确认的删除请求
struct DeleteReq {
    items: Vec<(PathBuf, u64)>,
    total: u64,
    permanent: bool,
}

struct DeleteDone {
    ok: usize,
    freed: u64,
    errors: Vec<String>,
}

impl App {
    /// 只有界面状态、没有扫描任务的最小实例（也方便单测）
    fn blank() -> Self {
        let mut tree = Tree::new();
        let mut root = Node::new(
            i18n::t(i18n::current(), "（未扫描）", "(not scanned)").to_string(),
            None,
            true,
        );
        root.done = true;
        tree.push(root);
        App {
            tree,
            current: 0,
            view_rev: 0,
            sort_key: SortKey::Size,
            sort_desc: true,
            filter: String::new(),
            dirs_only: false,
            min_size: 10 * 1024 * 1024,
            cache: None,
            sel: HashSet::new(),
            anchor: None,
            rx: None,
            cancel: None,
            scanning: false,
            started: false,
            brand_rect: egui::Rect::NOTHING,
            scan_started: Instant::now(),
            stats: Stats::default(),
            path_input: String::new(),
            drives: drives(),
            disk: None,
            tz: tz_offset_secs(),
            show_top: false,
            top_files: None,
            message: String::new(),
            message_until: None,
            dark_mode: false,
            pending_select: None,
            cache_enabled: true,
            dir_cache: None,
            cache_file: None,
            cache_hits: 0,
            cache_bytes: 0,
            expanding: false,
            expand_target: None,
            expand_old: None,
            pending_delete: None,
            delete_job: None,
            watch_mtime: None,
            watch_checked: Instant::now(),
            stale: false,
            stale_since: None,
            auto_refresh: true,
            refreshed_at: None,
            restore_sel: None,
            lang: Lang::Zh,
            title_lang: None,
        }
    }

    fn new() -> Self {
        let args: Vec<String> = std::env::args().skip(1).collect();
        // 上次记住的语言 / 主题（用户切过一次就存下来了）
        let remembered = settings::load();
        // 界面语言：命令行 --en / --zh 优先，其次上次的选择，再其次编译特性
        // （要在造 App 之前定下来，占位文案用得到）
        let lang = lang_from_args(&args, remembered.map(|s| s.english));
        i18n::set_current(lang);
        let mut app = App::blank();
        app.lang = lang;
        // 主题：--dark 优先，否则沿用上次的选择
        app.dark_mode = dark_from_args(&args, remembered.map(|s| s.dark));
        let no_cache = args.iter().any(|a| a == "--no-cache");
        let drives = app.drives.clone();
        // 默认路径：C 盘根目录（「C 盘满了」是最常见的场景），没有 C 就用第一个盘
        let default_root = drives
            .iter()
            .find(|d| d.eq_ignore_ascii_case("C:\\"))
            .or_else(|| drives.first())
            .cloned()
            .unwrap_or_else(|| ".".to_string());
        match args.iter().find(|a| !a.starts_with("--")) {
            // 命令行给了目录：直接开扫（--cli / 截图脚本都靠这个）
            Some(arg) => app.start_scan_opt(PathBuf::from(arg), !no_cache),
            // 没给：只把默认盘符填进路径栏、摆一个空根节点，等用户点「扫描」或选目录再动手
            None => {
                let mut root = Node::new(default_root.clone(), None, true);
                root.done = false;
                app.tree.push(root);
                app.disk = drive_info(Path::new(&default_root));
                app.path_input = default_root;
            }
        }
        // 自测/截图用：直接弹一个假目标的删除确认框，不碰真实文件
        if args.iter().any(|a| a == "--demo-delete") {
            let items = vec![
                (
                    PathBuf::from("C:\\Windows\\Temp\\dump-core-2026.pdb"),
                    12 * 1024 * 1024 * 1024,
                ),
                (
                    PathBuf::from("C:\\Windows\\SoftwareDistribution\\Download"),
                    3_400_000_000,
                ),
                (
                    PathBuf::from("C:\\Windows\\Logs\\CBS\\old-cab"),
                    812_000_000,
                ),
            ];
            let total = items.iter().map(|(_, s)| *s).sum();
            app.pending_delete = Some(DeleteReq {
                items,
                total,
                permanent: false,
            });
        }
        app
    }

    // ---------------- 扫描生命周期 ----------------

    fn start_scan(&mut self, path: PathBuf) {
        self.start_scan_opt(path, true);
    }

    /// `use_cache` = false 时忽略磁盘缓存，老老实实数每个文件（「全量重扫」）
    fn start_scan_opt(&mut self, path: PathBuf, use_cache: bool) {
        self.start_scan_full(path, use_cache, None);
    }

    /// `cache_file` 为 None 时用默认缓存位置；测试里传自己的临时文件，避免污染用户缓存
    fn start_scan_full(&mut self, path: PathBuf, use_cache: bool, cache_file: Option<PathBuf>) {
        if self.scanning {
            if let Some(c) = &self.cancel {
                c.cancel();
            }
        }
        let display = path.display().to_string();
        self.tree.clear();
        let mut root = Node::new(display.clone(), None, true);
        root.done = false;
        self.tree.push(root);

        self.current = 0;
        self.view_rev += 1;
        self.sel.clear();
        self.anchor = None;
        self.cache = None;
        self.top_files = None;
        self.stats = Stats::default();
        self.disk = drive_info(&path);
        self.path_input = display;
        self.scanning = true;
        self.started = true;
        self.scan_started = Instant::now();
        self.pending_select = None;
        self.expanding = false;

        // 缓存文件总是读进来（既做命中来源，也做落盘时的合并基底）；
        // use_cache 只决定「能不能用缓存跳过子树」。
        let mut plan = scan::plan_plain();
        let file = cache_file.clone().unwrap_or_else(cache::cache_path);
        let map = cache::load(&file);
        let arc = std::sync::Arc::new(map);
        self.dir_cache = Some(arc.clone());
        self.cache_file = Some(file.clone());
        plan.cache = Some(arc);
        plan.use_cache = use_cache;
        plan.save_to = Some(file);
        self.cache_enabled = use_cache;

        let (rx, cancel) = scan::spawn_scan(path, plan);
        self.rx = Some(rx);
        self.cancel = Some(cancel);
    }

    /// 把一个「体积来自缓存、明细还没列」的目录展开：只扫这一层子树，结果并入当前树
    fn expand_dir(&mut self, id: u32) {
        self.scan_subtree(id, true);
    }

    /// 单目录「对冲缓存」：不管缓存说什么，把这个目录逐文件重新数一遍
    fn recompute_dir(&mut self, id: u32) {
        self.scan_subtree(id, false);
    }

    /// 只扫某个目录这一层子树，结果并入当前树。
    /// `use_cache` = true 时子目录仍可走缓存（展开），false 时全部重算（对冲）。
    fn scan_subtree(&mut self, id: u32, use_cache: bool) {
        if self.scanning {
            self.flash(t(
                self.lang,
                "正在扫描，等这一轮结束再重算这个目录",
                "Still scanning — try again when this round finishes",
            ));
            return;
        }
        if !self.tree.get(id).is_dir {
            return;
        }
        let path = self.tree.path_of(id);
        // 旧子项全部作废（悬挂节点留在 arena 里，索引不变，不影响其它节点）
        {
            let n = &mut self.tree.nodes[id as usize];
            n.children.clear();
            n.done = false;
            n.cached = false;
            self.expand_old = Some((n.size, n.files, n.dirs));
        }
        self.view_rev += 1;
        self.cache = None;
        self.top_files = None;
        self.sel.clear();
        self.anchor = None;
        self.scanning = true;
        self.expanding = true;
        self.expand_target = Some(id);
        self.scan_started = Instant::now();
        self.stats = Stats::default();

        let mut plan = scan::plan_plain();
        plan.first_id = self.tree.len() as u32;
        plan.root_id = id;
        plan.use_cache = use_cache && self.cache_enabled;
        plan.cache = self.dir_cache.clone(); // 即使不用它命中，也要作为落盘合并的基底
        plan.save_to = self.cache_file.clone();
        let (rx, cancel) = scan::spawn_scan(path, plan);
        self.rx = Some(rx);
        self.cancel = Some(cancel);
    }

    /// 单个目录的体积变了，把它往上所有祖先的体积/计数一起修正，
    /// 否则父目录的占比和合计会停在旧值上。
    fn add_delta_up(&mut self, id: u32, db: i64, df: i64, dd: i64) {
        let mut cur = self.tree.get(id).parent;
        while let Some(p) = cur {
            let n = &mut self.tree.nodes[p as usize];
            n.size = (n.size as i64 + db).max(0) as u64;
            n.files = (n.files as i64 + df).max(0) as u64;
            n.dirs = (n.dirs as i64 + dd).max(0) as u64;
            cur = self.tree.nodes[p as usize].parent;
        }
    }

    fn stop_scan(&mut self) {
        if let Some(c) = &self.cancel {
            c.cancel();
        }
    }

    /// 消费扫描线程消息；用时间预算保证单帧不会被百万条消息卡死
    fn drain(&mut self, budget_ms: u128) {
        let Some(rx) = self.rx.take() else {
            return;
        };
        let start = Instant::now();
        let mut finished: Option<Done> = None;
        loop {
            if start.elapsed().as_millis() >= budget_ms {
                break;
            }
            match rx.try_recv() {
                Ok(Msg::Items(items)) => {
                    for item in items {
                        self.apply_item(item);
                    }
                }
                Ok(Msg::Done(d)) => {
                    finished = Some(d);
                    break;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.scanning = false;
                    self.cancel = None;
                    return;
                }
            }
        }
        match finished {
            Some(d) => self.finish(d),
            None => self.rx = Some(rx),
        }
    }

    fn apply_item(&mut self, item: Item) {
        match item {
            Item::Node {
                id,
                parent,
                name,
                is_dir,
                size,
                mtime,
                link,
                done,
                cached,
            } => {
                // 扫描线程按序分配 id，正常情况下必然相等
                if id as usize != self.tree.len() {
                    return;
                }
                let mut node = Node::new(name, Some(parent), is_dir);
                node.size = size;
                node.mtime = mtime;
                node.link = link;
                node.done = done;
                node.cached = cached;
                self.tree.push(node);
                let hit = parent == self.current
                    && self.pending_select.as_deref()
                        == Some(self.tree.nodes[id as usize].name.as_str());
                if hit {
                    self.sel.clear();
                    self.sel.insert(id);
                    self.anchor = Some(id);
                    self.pending_select = None;
                }
                if parent == self.current {
                    self.view_rev += 1;
                }
            }
            Item::Size {
                id,
                size,
                files,
                dirs,
                errors,
                cached,
            } => {
                if let Some(n) = self.tree.nodes.get_mut(id as usize) {
                    n.size = size;
                    n.files = files;
                    n.dirs = dirs;
                    n.errors = errors;
                    n.done = true;
                    if cached {
                        n.cached = true;
                    }
                    let parent = n.parent;
                    if parent == Some(self.current) {
                        self.view_rev += 1;
                    }
                }
            }
            Item::Progress {
                files,
                dirs,
                bytes,
                errors,
                current,
                elapsed_ms,
            } => {
                self.stats.files = files;
                self.stats.dirs = dirs;
                self.stats.bytes = bytes;
                self.stats.errors = errors;
                self.stats.current = current;
                self.stats.elapsed_ms = elapsed_ms;
            }
        }
    }

    fn finish(&mut self, d: Done) {
        self.scanning = false;
        self.cancel = None;
        self.rx = None;
        self.stats.files = d.files;
        self.stats.dirs = d.dirs;
        self.stats.bytes = d.bytes;
        self.stats.errors = d.errors;
        self.stats.elapsed_ms = d.elapsed_ms;
        self.cache_hits = d.cache_hits;
        self.cache_bytes = d.cache_bytes;
        // 扫描线程已经把这一轮量到的体积并进缓存文件了，这里重新读一遍，
        // 让内存里的命中表跟磁盘一致。不重读的话，单独「重算」出来的新值
        // 在下次刷新/重开时又会被旧的内存表盖回去。
        if let Some(f) = self.cache_file.clone() {
            self.dir_cache = Some(std::sync::Arc::new(cache::load(&f)));
        }
        let cache_warn = if d.cache_saved {
            ""
        } else {
            t(
                self.lang,
                " · 缓存写入失败（重启后会重算）",
                " · cache write failed (will recount after restart)",
            )
        };
        let lang_now = self.lang;

        if self.expanding {
            self.expanding = false;
            if let Some(id) = self.expand_target.take() {
                let old = self.expand_old.take();
                {
                    let n = self.tree.nodes.get_mut(id as usize);
                    if let Some(n) = n {
                        n.done = true;
                        n.cached = false;
                    }
                }
                // 重算后体积可能变了，把差额补到所有祖先上，保证合计和占比不飘
                if let Some((os, of, od)) = old {
                    let (ns, nf, nd) = {
                        let n = self.tree.get(id);
                        (n.size, n.files, n.dirs)
                    };
                    self.add_delta_up(
                        id,
                        ns as i64 - os as i64,
                        nf as i64 - of as i64,
                        nd as i64 - od as i64,
                    );
                }
            }
            self.view_rev += 1;
            self.cache = None;
            let lang = lang_now;
            self.flash(fill(
                t(
                    lang,
                    "这一层重算完成：{} 个文件 · {} · 用时 {}s{}",
                    "Recomputed this folder: {} files · {} · {}s{}",
                ),
                &[
                    &i18n::num(lang, d.files),
                    &fmt_size(d.bytes),
                    &format!("{:.2}", d.elapsed_ms as f64 / 1000.0),
                    cache_warn,
                ],
            ));
            return;
        }

        self.view_rev += 1;
        self.watch_baseline();
        if let Some(names) = self.restore_sel.take() {
            let kids = self.tree.get(self.current).children.clone();
            self.sel.clear();
            for c in kids {
                if names.iter().any(|n| *n == self.tree.get(c).name) {
                    self.sel.insert(c);
                }
            }
        }
        let lang = self.lang;
        let what = if d.cancelled {
            t(lang, "已停止", "Stopped")
        } else {
            t(lang, "扫描完成", "Scan finished")
        };
        let tail = if d.cache_hits > 0 {
            fill(
                t(
                    lang,
                    " · 复用缓存 {} 个目录（{}）",
                    " · {} folders reused from cache ({})",
                ),
                &[&i18n::num(lang, d.cache_hits), &fmt_size(d.cache_bytes)],
            )
        } else {
            String::new()
        };
        let tail = format!("{}{}", tail, cache_warn);
        self.flash(fill(
            t(
                lang,
                "{}：{} 个文件 · {} · 用时 {}s{}",
                "{}: {} files · {} · {}s{}",
            ),
            &[
                what,
                &i18n::num(lang, d.files),
                &fmt_size(d.bytes),
                &format!("{:.1}", d.elapsed_ms as f64 / 1000.0),
                &tail,
            ],
        ));
    }

    fn flash(&mut self, msg: impl Into<String>) {
        self.message = msg.into();
        self.message_until = Some(Instant::now() + Duration::from_secs(4));
    }

    /// 把当前的语言 / 主题记到磁盘，下次启动沿用
    fn save_prefs(&self) {
        settings::save(&settings::Settings {
            english: self.lang == Lang::En,
            dark: self.dark_mode,
        });
    }

    // ---------------- 磁盘变化监视 ----------------

    /// 记下当前目录此刻的 mtime 作为基线
    fn watch_baseline(&mut self) {
        let p = self.tree.path_of(self.current);
        self.watch_mtime = util::dir_mtime(&p);
        self.watch_checked = Instant::now();
        self.stale = false;
        self.stale_since = None;
    }

    /// 每 700ms 看一眼当前目录的 mtime 有没有变（一次 stat，代价可以忽略）。
    /// 变了就说明外面（资源管理器 / 别的程序）在这一层增删了东西。
    fn poll_disk_change(&mut self) {
        if self.scanning || self.delete_job.is_some() {
            return;
        }
        if self.watch_checked.elapsed() < Duration::from_millis(700) {
            return;
        }
        self.watch_checked = Instant::now();
        self.check_disk_change();
    }

    /// 真的去 stat 一次（测试直接调这个，跳过 0.7s 节流）
    fn check_disk_change(&mut self) {
        let p = self.tree.path_of(self.current);
        let now = util::dir_mtime(&p);
        if self.watch_mtime.is_none() {
            self.watch_mtime = now;
            return;
        }
        if now != self.watch_mtime {
            self.stale = true;
            if self.stale_since.is_none() {
                self.stale_since = Some(Instant::now());
            }
        }
    }

    /// 变化稳定 0.8s 之后自动重扫当前目录（用缓存，没变动的子树直接跳过，很快）
    fn maybe_auto_refresh(&mut self) {
        if !self.stale || self.scanning || self.pending_delete.is_some() {
            return;
        }
        let settled = self
            .stale_since
            .map(|t| t.elapsed() >= Duration::from_millis(800))
            .unwrap_or(false);
        if !self.auto_refresh || !settled {
            return;
        }
        self.refresh_current(true);
        self.refreshed_at = Some(Instant::now());
    }

    /// 重扫当前目录；`use_cache = false` 就是全量重数一遍
    fn refresh_current(&mut self, use_cache: bool) {
        let p = self.tree.path_of(self.current);
        let keep: Vec<String> = self
            .sel
            .iter()
            .map(|id| self.tree.get(*id).name.clone())
            .collect();
        self.restore_sel = if keep.is_empty() { None } else { Some(keep) };
        self.start_scan_full(p, use_cache, None);
    }

    // ---------------- 导航 / 选择 ----------------

    fn go_up(&mut self) {
        if let Some(p) = self.tree.get(self.current).parent {
            self.go_to(p);
            return;
        }
        if let Some((dir, name)) = self.root_parent_target() {
            self.start_scan(dir);
            self.pending_select = name;
        }
    }

    /// 当前停在扫描根上时，「上一级」应该去磁盘上的哪个目录（以及进去后要选中谁）。
    /// 已经在盘符根（C:\）或没有父目录时返回 None。
    fn root_parent_target(&self) -> Option<(PathBuf, Option<String>)> {
        let root = self.tree.path_of(self.current);
        let parent = root.parent()?;
        if parent.as_os_str().is_empty() {
            return None;
        }
        let name = root
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .filter(|s| !s.is_empty());
        Some((parent.to_path_buf(), name))
    }

    fn go_to(&mut self, id: u32) {
        if !self.tree.get(id).is_dir {
            return;
        }
        self.current = id;
        self.view_rev += 1;
        self.cache = None;
        self.sel.clear();
        self.anchor = None;
        self.top_files = None;
        // 换了一层，监视基线跟着换
        self.watch_baseline();
    }

    fn enter_or_open(&mut self, id: u32) {
        let n = self.tree.get(id);
        if n.is_dir {
            // 体积来自缓存、明细还没列：进去的同时后台把这一层展开
            let need_expand = n.cached || (!n.done && n.children.is_empty());
            self.go_to(id);
            if need_expand && self.tree.get(id).children.is_empty() {
                self.expand_dir(id);
            }
        } else {
            let p = self.tree.path_of(id);
            open_in_explorer(&p, true);
        }
    }

    /// 跳到一个文件：切到它的父目录并选中它
    fn jump_to_file(&mut self, id: u32) {
        if let Some(p) = self.tree.get(id).parent {
            self.current = p;
            self.view_rev += 1;
            self.cache = None;
            self.sel.clear();
            self.sel.insert(id);
            self.anchor = Some(id);
        }
    }

    fn apply_click(&mut self, id: u32, is_checkbox: bool, mods: egui::Modifiers) {
        if is_checkbox {
            if !self.sel.remove(&id) {
                self.sel.insert(id);
            }
            self.anchor = Some(id);
            return;
        }
        if mods.shift {
            if let Some(anchor) = self.anchor {
                let rows: Vec<u32> = self
                    .cache
                    .as_ref()
                    .map(|c| c.rows.clone())
                    .unwrap_or_default();
                let a = rows.iter().position(|x| *x == anchor);
                let b = rows.iter().position(|x| *x == id);
                if let (Some(a), Some(b)) = (a, b) {
                    let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
                    self.sel.clear();
                    for r in &rows[lo..=hi] {
                        self.sel.insert(*r);
                    }
                    return;
                }
            }
            self.sel.clear();
            self.sel.insert(id);
            self.anchor = Some(id);
            return;
        }
        if mods.ctrl || mods.command {
            if !self.sel.remove(&id) {
                self.sel.insert(id);
            }
            self.anchor = Some(id);
            return;
        }
        self.sel.clear();
        self.sel.insert(id);
        self.anchor = Some(id);
    }

    fn select_all_visible(&mut self) {
        let rows = self.rows_for_view();
        self.sel = rows.into_iter().collect();
    }

    fn selection_summary(&self) -> (usize, u64) {
        let total = self
            .sel
            .iter()
            .map(|id| self.tree.get(*id).size)
            .sum::<u64>();
        (self.sel.len(), total)
    }

    // ---------------- 删除 ----------------

    /// 弹确认框（不会真删）。ids 里不合法 / 受保护的会被剔掉并提示。
    fn ask_delete(&mut self, ids: Vec<u32>) {
        let lang = self.lang;
        if ids.is_empty() {
            self.flash(t(
                lang,
                "先选中要删的东西",
                "Select something to delete first",
            ));
            return;
        }
        let cur = self.tree.path_of(self.current);
        let mut items: Vec<(PathBuf, u64)> = Vec::new();
        let mut blocked: Vec<String> = Vec::new();
        for id in ids {
            let p = self.tree.path_of(id);
            // 正在看的这一层不能被自己删掉
            if cur.starts_with(&p) {
                blocked.push(format!(
                    "{}{}",
                    p.display(),
                    t(lang, "（这是当前目录）", " (this is the current folder)")
                ));
                continue;
            }
            match delete_guard(&p) {
                Ok(()) => items.push((p, self.tree.get(id).size)),
                Err(e) => blocked.push(format!("{}（{e}）", p.display())),
            }
        }
        if items.is_empty() {
            self.flash(fill(
                t(lang, "没有可删的项：{}", "Nothing deletable: {}"),
                &[&blocked.join("; ")],
            ));
            return;
        }
        let total = items.iter().map(|(_, s)| *s).sum();
        self.pending_delete = Some(DeleteReq {
            items,
            total,
            permanent: false,
        });
        if !blocked.is_empty() {
            self.flash(fill(
                t(
                    lang,
                    "已跳过 {} 项受保护的目标",
                    "Skipped {} protected targets",
                ),
                &[&i18n::num(lang, blocked.len() as u64)],
            ));
        }
    }

    fn confirm_delete(&mut self) {
        let Some(req) = self.pending_delete.take() else {
            return;
        };
        let (tx, rx) = std::sync::mpsc::channel();
        let paths: Vec<PathBuf> = req.items.iter().map(|(p, _)| p.clone()).collect();
        let permanent = req.permanent;
        std::thread::Builder::new()
            .name("whobig-delete".into())
            .spawn(move || {
                let (ok, errors) = delete_paths(&paths, permanent);
                let _ = tx.send(DeleteDone {
                    ok,
                    freed: req.total,
                    errors,
                });
            })
            .ok();
        self.delete_job = Some(rx);
        self.flash(t(self.lang, "正在删除…", "Deleting…"));
    }

    /// 每帧看一眼删除线程有没有干完
    fn poll_delete(&mut self) {
        let Some(rx) = &self.delete_job else {
            return;
        };
        match rx.try_recv() {
            Ok(done) => {
                self.delete_job = None;
                self.sel.clear();
                let lang = self.lang;
                if done.errors.is_empty() {
                    self.flash(fill(
                        t(
                            lang,
                            "已删除 {} 项，释放 {}",
                            "Deleted {} item(s), freed {}",
                        ),
                        &[&i18n::num(lang, done.ok as u64), &fmt_size(done.freed)],
                    ));
                } else {
                    self.flash(fill(
                        t(
                            lang,
                            "删除 {} 项，{} 项失败：{}",
                            "Deleted {}, {} failed: {}",
                        ),
                        &[
                            &i18n::num(lang, done.ok as u64),
                            &i18n::num(lang, done.errors.len() as u64),
                            &shrink(&done.errors[0], 80),
                        ],
                    ));
                }
                // 删完重新统计当前目录，让数字立刻对上
                let p = self.tree.path_of(self.current);
                self.start_scan_opt(p, true);
            }
            Err(TryRecvError::Disconnected) => {
                self.delete_job = None;
            }
            Err(TryRecvError::Empty) => {}
        }
    }

    /// 删除确认框（模态，挡住其它输入）
    fn confirm_dialog(&mut self, ctx: &egui::Context) {
        let Some(req) = &self.pending_delete else {
            return;
        };
        let mut permanent = req.permanent;
        let mut do_delete = false;
        let mut cancel = false;
        let items = req.items.clone();
        let total = req.total;
        let lang = self.lang;
        egui::Modal::new(egui::Id::new("delete_confirm")).show(ctx, |ui| {
            ui.set_width(460.0);
            ui.label(
                RichText::new(fill(
                    t(lang, "确认删除这 {} 项？", "Delete these {} item(s)?"),
                    &[&i18n::num(lang, items.len() as u64)],
                ))
                .strong()
                .size(15.0)
                .color(fg_warn(ui)),
            );
            ui.label(
                RichText::new(fill(t(lang, "合计 {}", "Total {}"), &[&fmt_size(total)]))
                    .size(12.5)
                    .color(fg_dim(ui)),
            );
            ui.add_space(6.0);
            egui::ScrollArea::vertical()
                .max_height(180.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for (p, s) in items.iter().take(200) {
                        ui.label(
                            RichText::new(format!(
                                "{}   {}",
                                fmt_size(*s),
                                shrink(&p.display().to_string(), 62)
                            ))
                            .monospace()
                            .size(11.5)
                            .color(fg_name(ui, false)),
                        );
                    }
                    if items.len() > 200 {
                        ui.label(
                            RichText::new(fill(
                                t(lang, "…以及另外 {} 项", "…and {} more"),
                                &[&i18n::num(lang, (items.len() - 200) as u64)],
                            ))
                            .size(11.5)
                            .color(fg_dim(ui)),
                        );
                    }
                });
            ui.add_space(6.0);
            ui.checkbox(
                &mut permanent,
                t(
                    lang,
                    "直接永久删除（不进回收站，删了找不回来）",
                    "Delete permanently (skip the Recycle Bin — unrecoverable)",
                ),
            );
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let label = if permanent {
                    t(lang, "永久删除", "Delete forever")
                } else {
                    t(lang, "移到回收站", "Move to Recycle Bin")
                };
                if ui
                    .add(
                        egui::Button::new(RichText::new(label).color(Color32::WHITE).strong())
                            .fill(Color32::from_rgb(200, 66, 54)),
                    )
                    .clicked()
                {
                    do_delete = true;
                }
                if ui.button(t(lang, "取消（Esc）", "Cancel (Esc)")).clicked() {
                    cancel = true;
                }
                ui.label(
                    RichText::new(if permanent {
                        t(lang, "删掉后无法还原", "Cannot be undone")
                    } else {
                        t(lang, "可在回收站还原", "Restorable from the Recycle Bin")
                    })
                    .size(11.5)
                    .color(fg_dim(ui)),
                );
            });
        });
        if let Some(req) = &mut self.pending_delete {
            req.permanent = permanent;
        }
        if do_delete {
            self.confirm_delete();
        } else if cancel || ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.pending_delete = None;
        }
    }

    // ---------------- 列表生成 ----------------

    /// 当前层用来算「占父目录比」的分母。
    /// 扫描进行中父目录自身的总量还没回传（后序汇总），此时改用已知子项之和，
    /// 否则所有行都会算成 100%。
    fn view_denominator(&self, id: u32) -> u64 {
        let node = self.tree.get(id);
        let mut total = node.size;
        if !node.done {
            let mut sum = 0u64;
            for c in &node.children {
                sum = sum.saturating_add(self.tree.get(*c).size);
            }
            if sum > total {
                total = sum;
            }
        }
        total.max(1)
    }

    fn rows_for_view(&mut self) -> Vec<u32> {
        let key = CacheKey {
            current: self.current,
            rev: self.view_rev,
            sort: self.sort_key.idx(),
            desc: self.sort_desc,
            dirs_only: self.dirs_only,
            filter: self.filter.to_lowercase(),
            min_size: self.min_size,
        };
        if let Some(c) = &self.cache {
            if c.key == key {
                return c.rows.clone();
            }
        }

        let nodes = &self.tree.nodes;
        let mut rows: Vec<u32> = nodes[self.current as usize].children.clone();
        if self.dirs_only {
            rows.retain(|id| nodes[*id as usize].is_dir);
        }
        if !key.filter.is_empty() {
            rows.retain(|id| {
                nodes[*id as usize]
                    .name
                    .to_lowercase()
                    .contains(&key.filter)
            });
        }
        if self.min_size > 0 {
            // 还没统计完的目录先留着，否则会「先消失再冒出来」
            rows.retain(|id| {
                let n = &nodes[*id as usize];
                n.is_pending_dir() || n.size >= self.min_size
            });
        }

        let desc = self.sort_desc;
        match self.sort_key {
            SortKey::Name => {
                rows.sort_by(|a, b| {
                    nodes[*a as usize]
                        .name
                        .to_lowercase()
                        .cmp(&nodes[*b as usize].name.to_lowercase())
                });
                if desc {
                    rows.reverse();
                }
            }
            SortKey::Size => {
                rows.sort_by(|a, b| {
                    let na = &nodes[*a as usize];
                    let nb = &nodes[*b as usize];
                    na.is_pending_dir().cmp(&nb.is_pending_dir()).then_with(|| {
                        if desc {
                            nb.size.cmp(&na.size)
                        } else {
                            na.size.cmp(&nb.size)
                        }
                    })
                });
            }
            SortKey::Count => {
                rows.sort_by(|a, b| {
                    let na = &nodes[*a as usize];
                    let nb = &nodes[*b as usize];
                    let (ca, cb) = (na.files + na.dirs, nb.files + nb.dirs);
                    na.is_pending_dir()
                        .cmp(&nb.is_pending_dir())
                        .then_with(|| if desc { cb.cmp(&ca) } else { ca.cmp(&cb) })
                });
            }
            SortKey::Modified => {
                rows.sort_by(|a, b| {
                    let (na, nb) = (&nodes[*a as usize], &nodes[*b as usize]);
                    if desc {
                        nb.mtime.cmp(&na.mtime)
                    } else {
                        na.mtime.cmp(&nb.mtime)
                    }
                });
            }
        }

        self.cache = Some(RowCache {
            key,
            rows: rows.clone(),
        });
        rows
    }

    // ---------------- 空间大户 ----------------

    fn compute_top(&mut self) {
        let root = self.current;
        let mut stack = vec![root];
        let mut files: Vec<(u64, u32)> = Vec::new();
        while let Some(id) = stack.pop() {
            for c in &self.tree.get(id).children {
                let n = self.tree.get(*c);
                if n.is_dir {
                    stack.push(*c);
                } else {
                    files.push((n.size, *c));
                }
            }
        }
        files.sort_unstable_by(|a, b| b.0.cmp(&a.0));
        files.truncate(50);
        self.top_files = Some((root, files));
    }

    // ---------------- 快捷键 ----------------

    fn handle_keys(&mut self, ctx: &egui::Context) {
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        // 确认框开着时，键盘只管确认框
        if self.pending_delete.is_some() {
            return;
        }
        let (up, back, enter, all, esc, del, f5, full) = ctx.input(|i| {
            (
                i.modifiers.alt && i.key_pressed(Key::ArrowUp),
                i.key_pressed(Key::Backspace),
                i.key_pressed(Key::Enter),
                (i.modifiers.ctrl || i.modifiers.command) && i.key_pressed(Key::A),
                i.key_pressed(Key::Escape),
                i.key_pressed(Key::Delete),
                i.key_pressed(Key::F5),
                (i.modifiers.ctrl || i.modifiers.command) && i.key_pressed(Key::F5),
            )
        });
        if full {
            self.refresh_current(false);
        } else if f5 {
            self.refresh_current(true);
        }
        if del && !self.sel.is_empty() {
            let ids: Vec<u32> = self.sel.iter().copied().collect();
            self.ask_delete(ids);
        }
        if up || back {
            self.go_up();
        }
        if esc {
            self.sel.clear();
        }
        if all {
            self.select_all_visible();
        }
        if enter {
            if let Some(id) = self.sel.iter().next().copied() {
                self.enter_or_open(id);
            }
        }
    }

    // ---------------- 界面 ----------------

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        let lang = self.lang;
        egui::Panel::top("toolbar").show(ui, |ui| {
            ui.add_space(3.0);
            ui.horizontal(|ui| {
                // 名字和图标交给窗口标题栏；盘符快捷按钮也不用了，路径行里直接输入或点「浏览」
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let theme_label = if self.dark_mode {
                        t(lang, "浅色主题", "Light theme")
                    } else {
                        t(lang, "深色主题", "Dark theme")
                    };
                    if ui
                        .button(theme_label)
                        .on_hover_text(t(
                            lang,
                            "切换浅色 / 深色主题，文字颜色会跟着适配",
                            "Switch light / dark theme; text colours adapt",
                        ))
                        .clicked()
                    {
                        self.dark_mode = !self.dark_mode;
                        self.save_prefs();
                    }
                    // 语言切换：按钮上写的是「另一个语言」
                    if ui
                        .button(lang.toggle_label())
                        .on_hover_text(t(
                            lang,
                            "切换界面语言（中文 / English）",
                            "Switch UI language (EN / CN)",
                        ))
                        .clicked()
                    {
                        let next = lang.other();
                        self.lang = next;
                        i18n::set_current(next);
                        self.save_prefs();
                    }
                });
            });

            ui.horizontal(|ui| {
                ui.label(t(lang, "路径", "Path"));
                let width = (ui.available_width() - 560.0).max(160.0);
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut self.path_input)
                        .desired_width(width)
                        .hint_text(t(lang, "例如 D:\\ 或 D:\\Games", "e.g. D:\\ or D:\\Games")),
                );
                let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                if ui
                    .button(t(lang, "浏览…", "Browse…"))
                    .on_hover_text(t(
                        lang,
                        "弹系统目录选择框挑一个目录，选完立刻扫",
                        "Open the system folder picker; the folder is scanned right after you pick it",
                    ))
                    .clicked()
                    && let Some(p) = pick_folder(t(lang, "选择要分析的目录", "Pick a folder to analyse"))
                {
                    // 选完就直接扫：只填路径框会让下面的列表还停在旧目录上
                    self.path_input = p.display().to_string();
                    self.start_scan(p);
                }
                let mut go = false;
                if ui.button(t(lang, "扫描", "Scan")).clicked() || enter {
                    go = true;
                }
                if go {
                    let p = PathBuf::from(self.path_input.trim());
                    self.start_scan(p);
                }
                if self.scanning {
                    if ui.button(t(lang, "停止", "Stop")).clicked() {
                        self.stop_scan();
                    }
                } else if ui.button(t(lang, "重新扫描", "Rescan")).clicked() {
                    let p = PathBuf::from(self.path_input.trim());
                    self.start_scan(p);
                }
                if !self.scanning
                    && ui
                        .button(t(lang, "全量重扫", "Full rescan"))
                        .on_hover_text(t(
                            lang,
                            "忽略缓存，逐个文件重新统计（慢，但能发现原地变大/变小的文件）",
                            "Ignore the cache and count every file again (slow, but catches files that grew in place)",
                        ))
                        .clicked()
                {
                    let p = PathBuf::from(self.path_input.trim());
                    self.start_scan_opt(p, false);
                }
                ui.separator();
                if ui.button(t(lang, "⬆ 上一级", "⬆ Up")).clicked() {
                    self.go_up();
                }
                ui.toggle_value(&mut self.show_top, t(lang, "空间大户", "Biggest files"));
            });

            ui.horizontal(|ui| {
                ui.label(t(lang, "过滤", "Filter"));
                ui.add(
                    egui::TextEdit::singleline(&mut self.filter)
                        .desired_width(220.0)
                        .hint_text(t(
                            lang,
                            "按名称筛选当前列表",
                            "Filter the current list by name",
                        )),
                );
                ui.checkbox(&mut self.dirs_only, t(lang, "只看目录", "Folders only"));
                ui.separator();
                ui.label(t(lang, "大小阈值 ≥", "Size ≥"));
                const MB: u64 = 1024 * 1024;
                let presets: [(u64, &str); 9] = [
                    (0, t(lang, "全部", "All")),
                    (1 * MB, "1 MB"),
                    (5 * MB, "5 MB"),
                    (10 * MB, "10 MB"),
                    (50 * MB, "50 MB"),
                    (100 * MB, "100 MB"),
                    (500 * MB, "500 MB"),
                    (1024 * MB, "1 GB"),
                    (5 * 1024 * MB, "5 GB"),
                ];
                let cur = presets
                    .iter()
                    .find(|(b, _)| *b == self.min_size)
                    .map(|(_, l)| l.to_string())
                    .unwrap_or_else(|| {
                        fill(
                            t(lang, "自定义 {}", "Custom {}"),
                            &[&fmt_size(self.min_size)],
                        )
                    });
                let mut chosen: Option<u64> = None;
                egui::ComboBox::from_id_salt("min_size_combo")
                    .selected_text(cur)
                    .width(104.0)
                    .show_ui(ui, |ui| {
                        for (bytes, label) in presets {
                            if ui
                                .selectable_label(self.min_size == bytes, label)
                                .clicked()
                            {
                                chosen = Some(bytes);
                            }
                        }
                        ui.separator();
                        ui.horizontal(|ui| {
                            ui.label(t(lang, "自定义", "Custom"));
                            let mut mb = (self.min_size / MB) as u32;
                            if ui
                                .add(
                                    egui::DragValue::new(&mut mb)
                                        .speed(1.0)
                                        .range(0..=1_000_000u32)
                                        .suffix(" MB"),
                                )
                                .changed()
                            {
                                chosen = Some(mb as u64 * MB);
                            }
                        });
                    });
                if let Some(v) = chosen {
                    if v != self.min_size {
                        self.min_size = v;
                        self.cache = None;
                    }
                }
                ui.separator();
                ui.label(t(lang, "排序", "Sort"));
                for key in [
                    SortKey::Size,
                    SortKey::Name,
                    SortKey::Count,
                    SortKey::Modified,
                ] {
                    let arrow = if self.sort_key == key {
                        if self.sort_desc { " ▼" } else { " ▲" }
                    } else {
                        ""
                    };
                    if ui
                        .selectable_label(
                            self.sort_key == key,
                            format!("{}{}", key.title(lang), arrow),
                        )
                        .clicked()
                    {
                        if self.sort_key == key {
                            self.sort_desc = !self.sort_desc;
                        } else {
                            self.sort_key = key;
                            self.sort_desc = key.default_desc();
                        }
                        self.cache = None;
                    }
                }
                ui.separator();
                if ui.button(t(lang, "全选", "Select all")).clicked() {
                    self.select_all_visible();
                }
                if ui.button(t(lang, "清空选择", "Clear")).clicked() {
                    self.sel.clear();
                    self.anchor = None;
                }
            });
            ui.add_space(3.0);
        });
    }

    fn breadcrumb_bar(&mut self, ui: &mut egui::Ui) {
        let lang = self.lang;
        egui::Panel::top("crumb").show(ui, |ui| {
            ui.horizontal(|ui| {
                let mut chain: Vec<u32> = Vec::new();
                let mut id = self.current;
                loop {
                    chain.push(id);
                    match self.tree.get(id).parent {
                        Some(p) => id = p,
                        None => break,
                    }
                }
                chain.reverse();

                let mut target: Option<u32> = None;
                let skip = chain.len().saturating_sub(7);
                if skip > 0 {
                    ui.label(RichText::new("… /").color(fg_dim(ui)));
                }
                for (i, nid) in chain.iter().enumerate().skip(skip) {
                    let name = self.tree.get(*nid).name.clone();
                    let is_cur = *nid == self.current;
                    let text = RichText::new(name).color(if is_cur {
                        ui.visuals().strong_text_color()
                    } else {
                        ACCENT
                    });
                    if ui.add(egui::Button::new(text).frame(false)).clicked() && !is_cur {
                        target = Some(*nid);
                    }
                    if i + 1 < chain.len() {
                        ui.label(RichText::new("/").color(fg_dim(ui)));
                    }
                }
                if let Some(t) = target {
                    self.go_to(t);
                }

                let txt = {
                    let node = self.tree.get(self.current);
                    let mut s = fill(
                        t(lang, "本层合计 {}", "This folder: {}"),
                        &[&fmt_size(node.size)],
                    );
                    if node.is_pending_dir() {
                        s = t(lang, "本层统计中…", "Counting this folder…").to_string();
                    } else if node.errors > 0 {
                        s.push_str(&fill(
                            t(lang, " · {} 处无权限", " · {} inaccessible"),
                            &[&i18n::num(lang, node.errors as u64)],
                        ));
                    }
                    s
                };
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(RichText::new(txt).color(fg_dim(ui)).size(12.5));
                    ui.separator();
                    ui.checkbox(&mut self.auto_refresh, t(lang, "自动刷新", "Auto refresh"))
                        .on_hover_text(t(
                            lang,
                            "每 0.7 秒看一眼当前目录的修改时间；在资源管理器里删/建了东西会自动重扫这一层",
                            "Checks this folder's modified time every 0.7s; deletes/creates made in Explorer trigger an automatic rescan",
                        ));
                    if self.stale && !self.scanning {
                        if ui
                            .add(
                                egui::Button::new(RichText::new(t(
                                    lang,
                                    "磁盘有变化 · 立即刷新",
                                    "Disk changed · refresh now",
                                ))
                                .color(fg_warn(ui)))
                                .frame(false),
                            )
                            .clicked()
                        {
                            self.refresh_current(true);
                        }
                    } else if self
                        .refreshed_at
                        .map(|t| t.elapsed() < Duration::from_secs(3))
                        .unwrap_or(false)
                    {
                        ui.label(
                            RichText::new(t(lang, "已自动刷新", "Auto-refreshed"))
                                .color(fg_ok(ui))
                                .size(12.0),
                        );
                    }
                });
            });
        });
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        let lang = self.lang;
        egui::Panel::bottom("status").show(ui, |ui| {
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                if self.scanning {
                    ui.spinner();
                    let frac = self.progress_fraction();
                    progress_bar(ui, 170.0, frac);
                    ui.label(
                        RichText::new(fill(
                            t(
                                lang,
                                "已扫 {} 个文件 · {} · 用时 {}s",
                                "Scanned {} files · {} · {}s",
                            ),
                            &[
                                &i18n::num(lang, self.stats.files),
                                &fmt_size(self.stats.bytes),
                                &format!("{:.1}", self.scan_started.elapsed().as_secs_f64()),
                            ],
                        ))
                        .color(fg_dim(ui)),
                    );
                } else {
                    ui.label(
                        RichText::new(t(lang, "● 就绪", "● Ready"))
                            .color(fg_ok(ui))
                            .size(12.5),
                    );
                    // 合计/文件数/目录数一律取「当前这一层」的节点，
                    // 不能用 self.stats —— 那是「最近一次扫描运行」的口径，
                    // 回上一层、或单独重算某个子目录之后，两者会差很多，看着像算错了。
                    let cur = self.tree.get(self.current);
                    let (cf, cd, cs, ce) = (cur.files, cur.dirs, cur.size, cur.errors);
                    let st = &self.stats;
                    let text = if st.elapsed_ms > 0 {
                        fill(
                            t(
                                lang,
                                "{} 个文件 · {} 个目录 · 合计 {} · 上次用时 {}s",
                                "{} files · {} folders · total {} · last run {}s",
                            ),
                            &[
                                &i18n::num(lang, cf),
                                &i18n::num(lang, cd),
                                &fmt_size(cs),
                                &format!("{:.1}", st.elapsed_ms as f64 / 1000.0),
                            ],
                        )
                    } else {
                        fill(
                            t(
                                lang,
                                "{} 个文件 · {} 个目录 · 合计 {}",
                                "{} files · {} folders · total {}",
                            ),
                            &[&i18n::num(lang, cf), &i18n::num(lang, cd), &fmt_size(cs)],
                        )
                    };
                    ui.label(RichText::new(text).color(fg_dim(ui)));
                    if ce > 0 {
                        ui.label(
                            RichText::new(fill(
                                t(lang, "· {} 处无法访问", "· {} inaccessible"),
                                &[&i18n::num(lang, ce as u64)],
                            ))
                            .color(fg_warn(ui))
                            .size(12.0),
                        );
                    }
                }
                if self.cache_hits > 0 {
                    ui.label(
                        RichText::new(fill(
                            t(
                                lang,
                                "· 缓存跳过 {} 个目录（{}）",
                                "· {} folders from cache ({})",
                            ),
                            &[
                                &i18n::num(lang, self.cache_hits),
                                &fmt_size(self.cache_bytes),
                            ],
                        ))
                        .color(fg_accent(ui))
                        .size(12.0),
                    )
                    .on_hover_text(t(
                        lang,
                        "这些目录的 LastWriteTime 和上次一致，直接沿用了上次的体积，没有进去数文件",
                        "These folders' LastWriteTime is unchanged, so the previous sizes were reused without walking them",
                    ));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    // 状态栏最右边一个小徽章：C 方块 + By Cnscn，悬停变亮，点开项目主页
                    let accent = fg_accent(ui);
                    let hovered = ui
                        .ctx()
                        .pointer_hover_pos()
                        .map(|p| self.brand_rect.contains(p))
                        .unwrap_or(false);
                    let (bg, border) = if hovered {
                        (accent.gamma_multiply(0.28), accent)
                    } else {
                        (accent.gamma_multiply(0.13), accent.gamma_multiply(0.55))
                    };
                    let inner = egui::Frame::new()
                        .fill(bg)
                        .stroke(egui::Stroke::new(1.0, border))
                        .corner_radius(9)
                        .inner_margin(egui::Margin::symmetric(6, 2))
                        .show(ui, |ui| {
                            // 这里的 ui 继承外层的 right_to_left：先加文字（落最右），
                            // 再加 C 方块（自动落到文字左侧），拼出来就是 [C] By Cnscn
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                ui.label(RichText::new("By Cnscn").size(12.0).color(accent).strong());
                                // 小方块里一个白色的 C，当作简易 logo
                                let (box_rect, _) = ui.allocate_exact_size(
                                    egui::vec2(13.0, 13.0),
                                    egui::Sense::hover(),
                                );
                                ui.painter().rect_filled(box_rect, 3.0, accent);
                                ui.painter().text(
                                    box_rect.center(),
                                    egui::Align2::CENTER_CENTER,
                                    "C",
                                    egui::FontId::proportional(9.5),
                                    egui::Color32::WHITE,
                                );
                            });
                        });
                    let rect = inner.response.rect.expand2(egui::vec2(1.0, 1.0));
                    self.brand_rect = rect;
                    let brand = ui
                        .interact(rect, ui.id().with("by_cnscn"), egui::Sense::click())
                        .on_hover_text(t(
                            lang,
                            "作者 cnscn · 点开项目主页",
                            "by cnscn · click to open the project page",
                        ))
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    if hovered {
                        // 光标在徽章上时逐帧重绘，进出时不会有延迟
                        ui.ctx().request_repaint();
                    }
                    if brand.clicked() {
                        open_url(BADGE_URL);
                    }
                    if let Some((total, free)) = self.disk {
                        ui.label(
                            RichText::new(fill(
                                t(
                                    lang,
                                    "磁盘 {} · 已用 {} · 剩余 {}",
                                    "Disk {} · used {} · free {}",
                                ),
                                &[
                                    &fmt_size(total),
                                    &fmt_size(total.saturating_sub(free)),
                                    &fmt_size(free),
                                ],
                            ))
                            .color(fg_dim(ui))
                            .size(12.0),
                        );
                    }
                });
            });

            ui.horizontal(|ui| {
                let path = self.tree.path_of(self.current).display().to_string();
                ui.label(
                    RichText::new(shrink(&path, 70))
                        .monospace()
                        .color(fg_dim(ui))
                        .size(12.0),
                );
                if self.scanning && !self.stats.current.is_empty() {
                    ui.label(
                        RichText::new(format!("▸ {}", shrink(&self.stats.current, 34)))
                            .color(fg_dim(ui))
                            .size(11.5),
                    );
                }
                ui.separator();
                let (count, total) = self.selection_summary();
                ui.label(
                    RichText::new(fill(
                        t(lang, "已选 {} 项 · {}", "{} selected · {}"),
                        &[&i18n::num(lang, count as u64), &fmt_size(total)],
                    ))
                    .color(if count > 0 { fg_accent(ui) } else { fg_dim(ui) })
                    .size(12.5),
                );
                if count > 0 {
                    if ui.button(t(lang, "复制路径", "Copy paths")).clicked() {
                        let mut paths: Vec<String> = self
                            .sel
                            .iter()
                            .map(|id| self.tree.path_of(*id).display().to_string())
                            .collect();
                        paths.sort();
                        ui.ctx().copy_text(paths.join("\r\n"));
                        let msg = fill(
                            t(
                                lang,
                                "已复制 {} 条路径到剪贴板",
                                "Copied {} path(s) to the clipboard",
                            ),
                            &[&i18n::num(lang, paths.len() as u64)],
                        );
                        self.flash(msg);
                    }
                    if ui.button(t(lang, "打开", "Open")).clicked() {
                        if let Some(id) = self.sel.iter().next().copied() {
                            let p = self.tree.path_of(id);
                            let is_dir = self.tree.get(id).is_dir;
                            open_in_explorer(&p, !is_dir);
                        }
                    }
                    let btn = egui::Button::new(
                        RichText::new(t(lang, "删除", "Delete"))
                            .color(Color32::WHITE)
                            .size(12.5),
                    )
                    .fill(Color32::from_rgb(196, 62, 52));
                    if ui
                        .add(btn)
                        .on_hover_text(t(
                            lang,
                            "删除勾选 / 选中的项（会先弹确认框，默认进回收站）",
                            "Delete the checked / selected items (asks first; goes to the Recycle Bin by default)",
                        ))
                        .clicked()
                    {
                        let ids: Vec<u32> = self.sel.iter().copied().collect();
                        self.ask_delete(ids);
                    }
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if let Some(until) = self.message_until {
                        if Instant::now() < until {
                            ui.label(
                                RichText::new(&self.message)
                                    .color(fg_ok(ui))
                                    .size(12.0),
                            );
                        }
                    }
                });
            });
            ui.add_space(2.0);
        });
    }

    fn progress_fraction(&self) -> f32 {
        if !self.scanning {
            return 1.0;
        }
        match self.disk {
            Some((total, free)) if total > free => {
                let used = (total - free) as f32;
                (self.stats.bytes as f32 / used).clamp(0.0, 1.0)
            }
            _ => 0.0,
        }
    }

    fn side_panel(&mut self, ui: &mut egui::Ui) {
        let lang = self.lang;
        egui::Panel::right("top_files")
            .default_size(430.0)
            .resizable(true)
            .show(ui, |ui| {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(t(lang, "空间大户", "Biggest files"))
                            .strong()
                            .size(15.0),
                    );
                    ui.label(
                        RichText::new(t(lang, "单个文件 Top 50", "Top 50 single files"))
                            .size(12.0)
                            .color(fg_dim(ui)),
                    );
                });
                ui.horizontal(|ui| {
                    if ui
                        .button(t(lang, "扫描当前目录", "Scan this folder"))
                        .clicked()
                    {
                        self.compute_top();
                    }
                    if self.top_files.is_some() && ui.button(t(lang, "清除", "Clear")).clicked() {
                        self.top_files = None;
                    }
                });
                ui.separator();

                let mut jump: Option<u32> = None;
                let mut copy: Option<String> = None;
                if let Some((root_id, list)) = &self.top_files {
                    let root_path = self.tree.path_of(*root_id);
                    if list.is_empty() {
                        ui.label(
                            RichText::new(t(lang, "这里没有文件", "No files here"))
                                .color(fg_dim(ui)),
                        );
                    }
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            for (rank, item) in list.iter().enumerate() {
                                let (size, id) = *item;
                                let path = self.tree.path_of(id);
                                let rel = path
                                    .strip_prefix(&root_path)
                                    .unwrap_or(&path)
                                    .display()
                                    .to_string();
                                let text =
                                    format!("{:>2}. {:>10}  {}", rank + 1, fmt_size(size), rel);
                                let resp = ui.add(
                                    egui::Label::new(
                                        RichText::new(shrink(&text, 76))
                                            .monospace()
                                            .size(12.0)
                                            .color(size_tint(ui, size)),
                                    )
                                    .sense(Sense::click()),
                                );
                                if resp.clicked() {
                                    jump = Some(id);
                                }
                                if resp.secondary_clicked() {
                                    copy = Some(path.display().to_string());
                                }
                            }
                        });
                } else {
                    ui.label(
                        RichText::new(t(
                            lang,
                            "点「扫描当前目录」，把这一层子树里最占地方的文件揪出来。",
                            "Hit “Scan this folder” to surface the largest files in this subtree.",
                        ))
                        .color(fg_dim(ui))
                        .size(12.0),
                    );
                }
                if let Some(id) = jump {
                    self.jump_to_file(id);
                }
                if let Some(p) = copy {
                    ui.ctx().copy_text(p);
                    self.flash(t(lang, "已复制路径", "Path copied"));
                }
                ui.add_space(2.0);
            });
    }

    fn central(&mut self, ui: &mut egui::Ui) {
        let lang = self.lang;
        egui::CentralPanel::default().show(ui, |ui| {
            let rows = self.rows_for_view();
            let cur_node = self.tree.get(self.current);
            let pending = cur_node.is_pending_dir();
            let empty_dir = cur_node.children.is_empty();
            let cached_here = cur_node.is_dir && cur_node.cached && empty_dir;
            let cur_size = cur_node.size;
            let mut expand_clicked: Option<u32> = None;
            if rows.is_empty() {
                ui.vertical_centered(|ui| {
                    ui.add_space(70.0);
                    let text = if !self.started {
                        t(
                            lang,
                            "点「扫描」开始，或用「浏览…」选个目录（选了会自动扫）",
                            "Click “Scan” to start, or pick a folder with “Browse…” (it scans right away)",
                        )
                    } else if cached_here {
                        t(
                            lang,
                            "这层的体积来自缓存，明细还没展开",
                            "This folder's size comes from the cache; details not expanded yet",
                        )
                    } else if pending && self.scanning {
                        t(lang, "正在扎进这一层…", "Diving into this folder…")
                    } else if empty_dir {
                        t(lang, "这个目录是空的", "This folder is empty")
                    } else {
                        t(lang, "没有匹配过滤条件的项", "Nothing matches the current filters")
                    };
                    let mut txt = text.to_string();
                    if !self.scanning && !empty_dir {
                        let size_txt = if self.min_size > 0 {
                            format!("≥ {}", fmt_size(self.min_size))
                        } else {
                            t(lang, "不限", "any").to_string()
                        };
                        let name_txt = if self.filter.is_empty() {
                            t(lang, "无", "none")
                        } else {
                            &self.filter
                        };
                        txt.push_str(&fill(
                            t(
                                lang,
                                "\n\n当前过滤：大小 {} / 名称「{}」",
                                "\n\nFilters: size {} / name “{}”",
                            ),
                            &[&size_txt, name_txt],
                        ));
                    }
                    ui.label(RichText::new(txt).size(15.0).color(fg_dim(ui)));
                    if cached_here {
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new(fill(
                                t(
                                    lang,
                                    "缓存记录：{} · {} 个文件",
                                    "Cached: {} · {} files",
                                ),
                                &[
                                    &fmt_size(cur_size),
                                    &i18n::num(lang, self.tree.get(self.current).files),
                                ],
                            ))
                            .size(12.5)
                            .color(fg_dim(ui)),
                        );
                        ui.add_space(4.0);
                        if ui
                            .button(t(
                                lang,
                                "展开这一层（只扫这个目录）",
                                "Expand this folder (scan just this one)",
                            ))
                            .clicked()
                        {
                            expand_clicked = Some(self.current);
                        }
                    }
                    if !self.scanning
                        && !empty_dir
                        && (self.min_size > 0 || !self.filter.is_empty() || self.dirs_only)
                    {
                        if ui
                            .button(t(
                                lang,
                                "清除全部过滤，显示所有项",
                                "Clear all filters and show everything",
                            ))
                            .clicked()
                        {
                            self.min_size = 0;
                            self.filter.clear();
                            self.dirs_only = false;
                            self.cache = None;
                        }
                    }
                });
                if let Some(id) = expand_clicked.take() {
                    self.expand_dir(id);
                }
                return;
            }

            let parent_size = self.view_denominator(self.current);
            let mods_now = ui.input(|i| i.modifiers);
            let mut click: Option<(u32, bool, egui::Modifiers)> = None;
            let mut dbl: Option<u32> = None;
            let mut menu_enter: Option<u32> = None;
            let mut menu_reveal: Option<u32> = None;
            let mut menu_copy: Option<u32> = None;
            let mut menu_delete: Option<u32> = None;
            let mut recompute: Option<u32> = None;
            let mut toggle_sort: Option<SortKey> = None;

            {
                let nodes = &self.tree.nodes;
                let sel = &self.sel;
                let tz = self.tz;
                let sort_key = self.sort_key;
                let sort_desc = self.sort_desc;

                let table = TableBuilder::new(ui)
                    .striped(true)
                    .resizable(true)
                    .cell_layout(Layout::left_to_right(Align::Center))
                    .sense(Sense::click())
                    .column(Column::remainder().at_least(220.0).clip(true))
                    .column(Column::initial(112.0).at_least(90.0))
                    .column(Column::initial(210.0).at_least(130.0))
                    .column(Column::initial(140.0).at_least(90.0))
                    .column(Column::initial(172.0).at_least(120.0));

                let table = table.header(26.0, |mut header| {
                    header.col(|ui| {
                        let arrow = if sort_key == SortKey::Name {
                            if sort_desc { " ▼" } else { " ▲" }
                        } else {
                            ""
                        };
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(format!("{}{}", t(lang, "名称", "Name"), arrow))
                                        .strong()
                                        .size(13.0),
                                )
                                .frame(false),
                            )
                            .clicked()
                        {
                            toggle_sort = Some(SortKey::Name);
                        }
                    });
                    header.col(|ui| {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let arrow = if sort_key == SortKey::Size {
                                if sort_desc { " ▼" } else { " ▲" }
                            } else {
                                ""
                            };
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new(format!("{}{}", t(lang, "大小", "Size"), arrow))
                                            .strong()
                                            .size(13.0),
                                    )
                                    .frame(false),
                                )
                                .clicked()
                            {
                                toggle_sort = Some(SortKey::Size);
                            }
                        });
                    });
                    header.col(|ui| {
                        ui.label(
                            RichText::new(t(lang, "占父目录比", "Share of parent"))
                                .strong()
                                .size(13.0),
                        );
                    });
                    header.col(|ui| {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let arrow = if sort_key == SortKey::Count {
                                if sort_desc { " ▼" } else { " ▲" }
                            } else {
                                ""
                            };
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new(format!("{}{}", t(lang, "内容", "Contents"), arrow))
                                            .strong()
                                            .size(13.0),
                                    )
                                    .frame(false),
                                )
                                .clicked()
                            {
                                toggle_sort = Some(SortKey::Count);
                            }
                        });
                    });
                    header.col(|ui| {
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let arrow = if sort_key == SortKey::Modified {
                                if sort_desc { " ▼" } else { " ▲" }
                            } else {
                                ""
                            };
                            if ui
                                .add(
                                    egui::Button::new(
                                        RichText::new(format!(
                                            "{}{}",
                                            t(lang, "修改时间", "Modified"),
                                            arrow
                                        ))
                                        .strong()
                                        .size(13.0),
                                    )
                                    .frame(false),
                                )
                                .clicked()
                            {
                                toggle_sort = Some(SortKey::Modified);
                            }
                        });
                    });
                });

                table.body(|body| {
                    body.rows(23.0, rows.len(), |mut row| {
                        let idx = row.index();
                        let id = rows[idx];
                        let n = &nodes[id as usize];
                        let selected = sel.contains(&id);
                        row.set_selected(selected);

                        let mut cb_hit = false;

                        row.col(|ui| {
                            ui.add_space(2.0);
                            let mut checked = selected;
                            if ui.checkbox(&mut checked, "").clicked() {
                                cb_hit = true;
                                click = Some((id, true, mods_now));
                            }
                            paint_icon(ui, n.is_dir, n.link);
                            let color = fg_name(ui, n.is_dir);
                            ui.label(RichText::new(&n.name).color(color).size(13.5));
                            if n.link {
                                ui.label(
                                    RichText::new(t(lang, "链接", "link"))
                                        .size(11.0)
                                        .color(fg_dim(ui)),
                                );
                            }
                            // 「缓存 · 重算」贴到名称列右边缘：跟着名字走的话，
                            // 名字短的目录（Users / Windows）标签就落在行名区里，
                            // 想点这一行会误触发重算。
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if n.cached {
                                    let tag = ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new(t(
                                                    lang,
                                                    "缓存 · 重算",
                                                    "cached · recount",
                                                ))
                                                .size(10.5)
                                                .color(fg_accent(ui)),
                                            )
                                            .frame(false),
                                        )
                                        .on_hover_text(t(
                                            lang,
                                            "这个体积取自上次扫描（目录 LastWriteTime 没变）。\n点一下：只把这个目录逐文件重算一遍",
                                            "This size came from the last scan (folder LastWriteTime unchanged).\nClick to recount just this folder, file by file.",
                                        ));
                                    if tag.clicked() {
                                        recompute = Some(id);
                                    }
                                }
                                if n.errors > 0 {
                                    ui.label(
                                        RichText::new(format!("⚠{}", n.errors))
                                            .size(11.0)
                                            .color(fg_warn(ui)),
                                    );
                                }
                            });
                        });

                        row.col(|ui| {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let text = if n.is_pending_dir() {
                                    RichText::new(t(lang, "统计中…", "counting…"))
                                        .size(12.5)
                                        .color(fg_dim(ui))
                                } else {
                                    RichText::new(fmt_size(n.size))
                                        .monospace()
                                        .size(13.0)
                                        .color(size_tint(ui, n.size))
                                };
                                ui.label(text);
                            });
                        });

                        row.col(|ui| {
                            let frac =
                                (n.size as f64 / parent_size as f64).clamp(0.0, 1.0) as f32;
                            let width = (ui.available_width() - 56.0).max(24.0);
                            let (rect, _) =
                                ui.allocate_exact_size(egui::vec2(width, 9.0), Sense::hover());
                            let painter = ui.painter();
                            painter.rect_filled(
                                rect,
                                CornerRadius::same(4),
                                bar_track(ui),
                            );
                            if frac > 0.0 {
                                let bar = egui::Rect::from_min_size(
                                    rect.min,
                                    egui::vec2((rect.width() * frac).max(2.0), rect.height()),
                                );
                                paint_glossy(painter, bar, heat(frac));
                            }
                            ui.label(
                                RichText::new(format!("{:>5.1}%", frac * 100.0))
                                    .monospace()
                                    .size(11.5)
                                    .color(fg_dim(ui)),
                            );
                        });

                        row.col(|ui| {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if n.is_dir {
                                    let txt = if n.is_pending_dir() {
                                        "—".to_string()
                                    } else {
                                        fill(
                                            t(lang, "{} 文件", "{} files"),
                                            &[&i18n::num(lang, n.files)],
                                        )
                                    };
                                    ui.label(RichText::new(txt).size(12.0).color(fg_dim(ui)));
                                } else {
                                    let ext = std::path::Path::new(&n.name)
                                        .extension()
                                        .map(|e| e.to_string_lossy().to_uppercase())
                                        .unwrap_or_default();
                                    if !ext.is_empty() {
                                        ui.label(RichText::new(ext).size(11.0).color(fg_dim(ui)));
                                    }
                                }
                            });
                        });

                        row.col(|ui| {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(
                                    RichText::new(fmt_time(n.mtime, tz))
                                        .monospace()
                                        .size(11.5)
                                        .color(fg_dim(ui)),
                                );
                            });
                        });

                        let resp = row.response();
                        if resp.clicked() && !cb_hit {
                            click = Some((id, false, mods_now));
                        }
                        if resp.double_clicked() {
                            dbl = Some(id);
                        }
                        resp.context_menu(|ui| {
                            if ui.button(t(lang, "进入 / 打开", "Open")).clicked() {
                                menu_enter = Some(id);
                                ui.close();
                            }
                            if n.is_dir
                                && ui
                                    .button(t(
                                        lang,
                                        "重新计算这个目录（忽略缓存）",
                                        "Recount this folder (ignore cache)",
                                    ))
                                    .on_hover_text(t(
                                        lang,
                                        "不管缓存怎么说，逐文件重新数一遍",
                                        "Count every file again, whatever the cache says",
                                    ))
                                    .clicked()
                            {
                                recompute = Some(id);
                                ui.close();
                            }
                            if ui
                                .button(t(
                                    lang,
                                    "在资源管理器中显示",
                                    "Show in Explorer",
                                ))
                                .clicked()
                            {
                                menu_reveal = Some(id);
                                ui.close();
                            }
                            if ui.button(t(lang, "复制完整路径", "Copy full path")).clicked() {
                                menu_copy = Some(id);
                                ui.close();
                            }
                            ui.separator();
                            if ui
                                .button(
                                    RichText::new(t(lang, "删除…", "Delete…")).color(fg_warn(ui)),
                                )
                                .on_hover_text(t(
                                    lang,
                                    "先弹确认框，默认进回收站",
                                    "Asks first; goes to the Recycle Bin by default",
                                ))
                                .clicked()
                            {
                                menu_delete = Some(id);
                                ui.close();
                            }
                        });
                    });
                });
            }

            if let Some(key) = toggle_sort {
                if self.sort_key == key {
                    self.sort_desc = !self.sort_desc;
                } else {
                    self.sort_key = key;
                    self.sort_desc = key.default_desc();
                }
                self.cache = None;
            }
            if let Some((id, is_checkbox, mods)) = click {
                self.apply_click(id, is_checkbox, mods);
            }
            if let Some(id) = dbl {
                self.enter_or_open(id);
            }
            if let Some(id) = menu_enter {
                self.enter_or_open(id);
            }
            if let Some(id) = menu_reveal {
                let p = self.tree.path_of(id);
                let is_dir = self.tree.get(id).is_dir;
                open_in_explorer(&p, !is_dir);
            }
            if let Some(id) = menu_copy {
                let p = self.tree.path_of(id).display().to_string();
                ui.ctx().copy_text(p);
                self.flash(t(lang, "已复制路径", "Path copied"));
            }
            if let Some(id) = recompute {
                self.recompute_dir(id);
            }
            if let Some(id) = menu_delete {
                self.ask_delete(vec![id]);
            }
        });
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let want = if self.dark_mode {
            egui::Theme::Dark
        } else {
            egui::Theme::Light
        };
        if ctx.theme() != want {
            ctx.set_theme(want);
        }
        // 标题跟着语言走（启动时那个标题只是中文版的默认值）
        if self.title_lang != Some(self.lang) {
            self.title_lang = Some(self.lang);
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(
                t(
                    self.lang,
                    "WhoBig · 谁占得大",
                    "WhoBig · who's taking the space",
                )
                .to_string(),
            ));
        }
        self.drain(6);
        self.poll_delete();
        self.poll_disk_change();
        self.maybe_auto_refresh();
        if self.scanning {
            ctx.request_repaint_after(Duration::from_millis(70));
        } else if self.auto_refresh || self.delete_job.is_some() {
            // 空闲时也要有节拍：不然用户在外面删了东西，界面永远等不到下一帧
            ctx.request_repaint_after(Duration::from_millis(300));
        }
        self.handle_keys(&ctx);
        self.toolbar(ui);
        self.breadcrumb_bar(ui);
        self.status_bar(ui);
        if self.show_top {
            self.side_panel(ui);
        }
        self.central(ui);
        self.confirm_dialog(&ctx);
    }
}

fn paint_icon(ui: &mut egui::Ui, is_dir: bool, link: bool) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(12.0, 12.0), Sense::hover());
    let dark = is_dark(ui);
    let painter = ui.painter();
    let color = if is_dir {
        if link {
            if dark {
                Color32::from_rgb(120, 150, 190)
            } else {
                Color32::from_rgb(104, 116, 136)
            }
        } else if dark {
            Color32::from_rgb(108, 176, 255)
        } else {
            Color32::from_rgb(46, 112, 194)
        }
    } else if dark {
        Color32::from_rgb(126, 132, 144)
    } else {
        Color32::from_rgb(104, 112, 124)
    };
    painter.rect_filled(rect, CornerRadius::same(2), color);
    if is_dir {
        let tab = egui::Rect::from_min_size(rect.min, egui::vec2(rect.width() * 0.6, 3.0));
        painter.rect_filled(tab, CornerRadius::same(1), Color32::from_rgb(160, 208, 255));
    }
}

fn size_color(bytes: u64) -> Color32 {
    const MB: u64 = 1024 * 1024;
    const GB: u64 = 1024 * MB;
    if bytes >= 10 * GB {
        Color32::from_rgb(255, 104, 104)
    } else if bytes >= GB {
        Color32::from_rgb(255, 156, 84)
    } else if bytes >= 100 * MB {
        Color32::from_rgb(240, 200, 96)
    } else if bytes >= 10 * MB {
        Color32::from_rgb(158, 206, 128)
    } else {
        Color32::from_rgb(150, 158, 170)
    }
}

fn heat(frac: f32) -> Color32 {
    let f = frac.clamp(0.0, 1.0);
    let (r, g) = if f < 0.5 {
        ((f / 0.5 * 255.0) as u8, 190u8)
    } else {
        (255u8, (190.0 * (1.0 - (f - 0.5) / 0.5)) as u8)
    };
    Color32::from_rgb(r, g, 96)
}

// ---- 进度条：绿色渐变 + 高光/暗边，做出一点立体感 ----

/// 给任意色块加一点「圆柱」感：上半段提亮、下半段压暗、顶部一条高光线
fn paint_glossy(painter: &egui::Painter, rect: egui::Rect, base: Color32) {
    let r = CornerRadius::same(3);
    painter.rect_filled(rect, r, shade(base, 0.82));
    if rect.height() >= 6.0 && rect.width() >= 4.0 {
        let upper = egui::Rect::from_min_max(
            rect.min,
            egui::pos2(rect.max.x, rect.min.y + rect.height() * 0.55),
        );
        painter.rect_filled(
            upper,
            CornerRadius {
                nw: 3,
                ne: 3,
                sw: 0,
                se: 0,
            },
            base,
        );
        let top = egui::Rect::from_min_max(
            egui::pos2(rect.min.x + 1.0, rect.min.y + 0.8),
            egui::pos2((rect.max.x - 1.0).max(rect.min.x + 2.0), rect.min.y + 1.8),
        );
        painter.rect_filled(
            top,
            CornerRadius::ZERO,
            Color32::from_rgba_unmultiplied(255, 255, 255, 70),
        );
    }
}

fn shade(c: Color32, k: f32) -> Color32 {
    Color32::from_rgb(
        (c.r() as f32 * k) as u8,
        (c.g() as f32 * k) as u8,
        (c.b() as f32 * k) as u8,
    )
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t) as u8;
    Color32::from_rgb(m(a.r(), b.r()), m(a.g(), b.g()), m(a.b(), b.b()))
}

fn progress_bar(ui: &mut egui::Ui, width: f32, frac: f32) {
    let frac = frac.clamp(0.0, 1.0);
    let (rect, _) = ui.allocate_exact_size(egui::vec2(width, 15.0), Sense::hover());
    let p = ui.painter();
    let radius = CornerRadius::same(7);

    // 凹槽：外深内浅，看起来像嵌进去的槽
    let track = if is_dark(ui) {
        Color32::from_rgb(26, 32, 28)
    } else {
        Color32::from_rgb(219, 226, 221)
    };
    p.rect_filled(rect, radius, track);
    p.rect_stroke(
        rect,
        radius,
        egui::Stroke::new(
            1.0,
            if is_dark(ui) {
                Color32::from_rgb(14, 18, 16)
            } else {
                Color32::from_rgb(198, 206, 201)
            },
        ),
        egui::StrokeKind::Inside,
    );

    let fill = egui::Rect::from_min_size(
        rect.min + egui::vec2(1.0, 1.0),
        egui::vec2(((rect.width() - 2.0) * frac).max(0.0), rect.height() - 2.0),
    );
    if fill.width() > 1.5 {
        // 竖向渐变：顶部亮绿 → 中段正绿 → 底部深绿，用横向色带逼近渐变，
        // 首末带单独给圆角，这样填充块整体还是个药丸形，不会在圆角处露出方角。
        const BANDS: usize = 14;
        let top_c = Color32::from_rgb(158, 228, 156);
        let mid_c = Color32::from_rgb(58, 172, 86);
        let bot_c = Color32::from_rgb(22, 102, 46);
        let radius = CornerRadius::same(5);
        for i in 0..BANDS {
            let t0 = i as f32 / BANDS as f32;
            let t1 = (i + 1) as f32 / BANDS as f32;
            let y0 = fill.min.y + fill.height() * t0;
            let y1 = if i + 1 == BANDS {
                fill.max.y
            } else {
                fill.min.y + fill.height() * t1 + 0.7
            };
            let band =
                egui::Rect::from_min_max(egui::pos2(fill.min.x, y0), egui::pos2(fill.max.x, y1));
            let c = if t0 < 0.5 {
                lerp_color(top_c, mid_c, t0 * 2.0)
            } else {
                lerp_color(mid_c, bot_c, (t0 - 0.5) * 2.0)
            };
            let cr = if i == 0 {
                CornerRadius {
                    nw: 5,
                    ne: 5,
                    sw: 0,
                    se: 0,
                }
            } else if i + 1 == BANDS {
                CornerRadius {
                    nw: 0,
                    ne: 0,
                    sw: 5,
                    se: 5,
                }
            } else {
                CornerRadius::ZERO
            };
            p.rect_filled(band, cr, c);
        }
        let _ = radius;
        // 顶部一条白色高光线：立体感主要来自这里
        let shine = egui::Rect::from_min_max(
            egui::pos2(fill.min.x + 3.0, fill.min.y + 1.4),
            egui::pos2((fill.max.x - 3.0).max(fill.min.x + 4.0), fill.min.y + 2.6),
        );
        p.rect_filled(
            shine,
            CornerRadius::same(1),
            Color32::from_rgba_unmultiplied(255, 255, 255, 130),
        );
        // 右端一道暗边，做出「凸起」的收口
        if fill.width() > 8.0 {
            let edge = egui::Rect::from_min_max(
                egui::pos2(fill.max.x - 1.4, fill.min.y + 2.0),
                egui::pos2(fill.max.x, fill.max.y - 2.0),
            );
            p.rect_filled(
                edge,
                CornerRadius::ZERO,
                Color32::from_rgba_unmultiplied(0, 60, 20, 70),
            );
        }
    }

    // 百分比文字：填充过半用白字，否则用普通文字色
    let pct = format!("{:.0}%", frac * 100.0);
    let text_color = if frac > 0.55 {
        Color32::WHITE
    } else if is_dark(ui) {
        Color32::from_rgb(196, 204, 198)
    } else {
        Color32::from_rgb(64, 72, 68)
    };
    p.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        pct,
        egui::FontId::proportional(11.5),
        text_color,
    );
}

// ---- 颜色全部按当前主题推导，浅色主题下不会出现「浅底 + 浅字」 ----

fn is_dark(ui: &egui::Ui) -> bool {
    ui.visuals().dark_mode
}

fn fg_name(ui: &egui::Ui, is_dir: bool) -> Color32 {
    if is_dark(ui) {
        if is_dir {
            Color32::from_rgb(226, 234, 246)
        } else {
            Color32::from_rgb(192, 198, 210)
        }
    } else if is_dir {
        Color32::from_rgb(20, 28, 40)
    } else {
        Color32::from_rgb(56, 62, 72)
    }
}

fn fg_dim(ui: &egui::Ui) -> Color32 {
    if is_dark(ui) {
        DIM
    } else {
        Color32::from_rgb(96, 103, 114)
    }
}

fn fg_accent(ui: &egui::Ui) -> Color32 {
    if is_dark(ui) {
        ACCENT
    } else {
        Color32::from_rgb(20, 92, 176)
    }
}

fn fg_warn(ui: &egui::Ui) -> Color32 {
    if is_dark(ui) {
        WARN
    } else {
        Color32::from_rgb(190, 42, 36)
    }
}

fn fg_ok(ui: &egui::Ui) -> Color32 {
    if is_dark(ui) {
        OK
    } else {
        Color32::from_rgb(24, 128, 70)
    }
}

fn bar_track(ui: &egui::Ui) -> Color32 {
    if is_dark(ui) {
        Color32::from_rgb(40, 44, 52)
    } else {
        Color32::from_rgb(226, 231, 238)
    }
}

fn size_tint(ui: &egui::Ui, bytes: u64) -> Color32 {
    if is_dark(ui) {
        size_color(bytes)
    } else {
        const MB: u64 = 1024 * 1024;
        const GB: u64 = 1024 * MB;
        if bytes >= 10 * GB {
            Color32::from_rgb(190, 34, 34)
        } else if bytes >= GB {
            Color32::from_rgb(186, 84, 10)
        } else if bytes >= 100 * MB {
            Color32::from_rgb(146, 106, 0)
        } else if bytes >= 10 * MB {
            Color32::from_rgb(58, 122, 42)
        } else {
            Color32::from_rgb(92, 99, 110)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 语言优先级：命令行 > 上次记忆 > 编译特性，且记忆能被命令行显式覆盖
    #[test]
    fn language_priority_prefers_args_then_memory() {
        let none = vec![];
        let en = vec!["--en".to_string()];
        let zh = vec!["--zh".to_string()];

        // 记忆优先于编译特性
        assert_eq!(lang_from_args(&none, None), default_lang());
        assert_eq!(lang_from_args(&none, Some(true)), Lang::En);
        assert_eq!(lang_from_args(&none, Some(false)), Lang::Zh);

        // 命令行压过记忆
        assert_eq!(lang_from_args(&en, Some(false)), Lang::En);
        assert_eq!(lang_from_args(&zh, Some(true)), Lang::Zh);
    }

    /// 记住的主题能跨启动生效，且 --light 能临时压掉它
    #[test]
    fn remembered_theme_is_restored_and_can_be_overridden() {
        let args = |items: &[&str]| items.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(!dark_from_args(&args(&[]), None));
        assert!(dark_from_args(&args(&[]), Some(true)));
        assert!(!dark_from_args(&args(&["--light"]), Some(true)));
        assert!(dark_from_args(&args(&["--dark"]), Some(false)));
    }

    /// 切换语言 / 主题后写盘，下一次读回来就是刚才的选择
    #[test]
    fn toggling_writes_settings_and_survives_reload() {
        let dir = std::env::temp_dir().join(format!("whobig-prefs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let file = dir.join("settings.txt");
        std::fs::create_dir_all(&dir).unwrap();
        // 用 WHOBIG_SETTINGS 把落盘位置指到临时目录，别碰用户真实配置
        unsafe { std::env::set_var("WHOBIG_SETTINGS", &file) };

        let mut app = App::blank();
        app.dark_mode = false;
        assert_eq!(app.lang, Lang::Zh);
        app.dark_mode = true;
        app.lang = Lang::En;
        app.save_prefs();

        let back = settings::load().expect("应该能读回刚存的选择");
        assert!(back.english);
        assert!(back.dark);
        assert_eq!(lang_from_args(&[], Some(back.english)), Lang::En);
        assert!(dark_from_args(&[], Some(back.dark)));

        unsafe { std::env::remove_var("WHOBIG_SETTINGS") };
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 构造一棵固定的小树：
    /// 0 根
    /// ├─ 1 big_dir     (dir, 1000, 已统计)
    /// ├─ 2 mid_dir     (dir,  500, 已统计)
    /// ├─ 3 small_file  (file,  30)
    /// └─ 4 tiny_file   (file,  10)
    /// 1 下面挂 5 (file, 400)
    fn mock_app() -> App {
        let mut app = App::blank();
        app.min_size = 0; // 测试用小体积数据，关掉阀值
        app.tree.clear();
        let root = Node::new("C:\\demo".to_string(), None, true);
        app.tree.push(root);

        for (name, is_dir, size) in [
            ("big_dir", true, 1000u64),
            ("mid_dir", true, 500),
            ("small_file", false, 30),
            ("tiny_file", false, 10),
        ] {
            let mut n = Node::new(name.to_string(), Some(0), is_dir);
            n.size = size;
            n.files = if is_dir { 3 } else { 0 };
            n.done = true;
            app.tree.push(n);
        }
        let mut child = Node::new("inner.bin".to_string(), Some(1), false);
        child.size = 400;
        app.tree.push(child);
        app
    }

    fn pump(app: &mut App) {
        for _ in 0..20000 {
            app.drain(40);
            if !app.scanning && app.rx.is_none() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    fn ctrl() -> egui::Modifiers {
        egui::Modifiers {
            ctrl: true,
            ..Default::default()
        }
    }

    fn shift() -> egui::Modifiers {
        egui::Modifiers {
            shift: true,
            ..Default::default()
        }
    }

    fn sel_vec(app: &App) -> Vec<u32> {
        let mut v: Vec<u32> = app.sel.iter().copied().collect();
        v.sort();
        v
    }

    #[test]
    fn plain_click_replaces_selection() {
        let mut app = mock_app();
        app.rows_for_view();
        app.apply_click(1, false, egui::Modifiers::default());
        assert_eq!(sel_vec(&app), vec![1]);
        app.apply_click(3, false, egui::Modifiers::default());
        assert_eq!(sel_vec(&app), vec![3]);
    }

    #[test]
    fn ctrl_click_toggles_items() {
        let mut app = mock_app();
        app.rows_for_view();
        app.apply_click(1, false, egui::Modifiers::default());
        app.apply_click(2, false, ctrl());
        assert_eq!(sel_vec(&app), vec![1, 2]);
        app.apply_click(2, false, ctrl()); // 再点一次取消
        assert_eq!(sel_vec(&app), vec![1]);
    }

    #[test]
    fn checkbox_toggles_without_clearing_others() {
        let mut app = mock_app();
        app.rows_for_view();
        app.apply_click(3, true, egui::Modifiers::default());
        app.apply_click(4, true, egui::Modifiers::default());
        assert_eq!(sel_vec(&app), vec![3, 4]);
        app.apply_click(3, true, egui::Modifiers::default());
        assert_eq!(sel_vec(&app), vec![4]);
    }

    #[test]
    fn shift_click_selects_range_in_view_order() {
        let mut app = mock_app();
        // 默认按大小倒序：1(1000), 2(500), 3(30), 4(10)
        let rows = app.rows_for_view();
        assert_eq!(rows, vec![1, 2, 3, 4]);

        app.apply_click(1, false, egui::Modifiers::default()); // 锚点
        app.apply_click(3, false, shift()); // 连选 1..3
        assert_eq!(sel_vec(&app), vec![1, 2, 3]);

        // 反向连选
        app.apply_click(4, false, egui::Modifiers::default());
        app.apply_click(2, false, shift());
        assert_eq!(sel_vec(&app), vec![2, 3, 4]);
    }

    #[test]
    fn selection_total_sums_sizes() {
        let mut app = mock_app();
        app.rows_for_view();
        app.apply_click(1, false, egui::Modifiers::default());
        app.apply_click(3, false, ctrl());
        assert_eq!(app.selection_summary(), (2, 1030));
    }

    #[test]
    fn drill_down_and_back_up() {
        let mut app = mock_app();
        app.enter_or_open(1);
        assert_eq!(app.current, 1);
        assert_eq!(app.rows_for_view(), vec![5]);
        app.go_up();
        assert_eq!(app.current, 0);
        // 文件不会改变当前目录
        app.enter_or_open(1);
        app.enter_or_open(5);
        assert_eq!(app.current, 1);
    }

    #[test]
    fn sorting_and_filters() {
        let mut app = mock_app();
        app.sort_key = SortKey::Name;
        app.sort_desc = false;
        assert_eq!(app.rows_for_view(), vec![1, 2, 3, 4]); // big,mid,small,tiny 字典序

        app.sort_key = SortKey::Size;
        app.sort_desc = true;
        assert_eq!(app.rows_for_view(), vec![1, 2, 3, 4]);

        app.dirs_only = true;
        app.cache = None;
        assert_eq!(app.rows_for_view(), vec![1, 2]);

        app.dirs_only = false;
        app.filter = "file".to_string();
        app.cache = None;
        assert_eq!(app.rows_for_view(), vec![3, 4]);
    }

    #[test]
    fn go_up_from_root_goes_to_fs_parent() {
        let mut app = App::blank();
        app.min_size = 0;
        app.tree.clear();
        let mut root = Node::new("C:\\Windows\\System32".to_string(), None, true);
        root.done = true;
        app.tree.push(root);

        let (dir, name) = app
            .root_parent_target()
            .expect("should resolve the parent folder");
        assert_eq!(dir.display().to_string(), "C:\\Windows");
        assert_eq!(name.as_deref(), Some("System32"));

        // 盘符根上就没有上一层了
        app.tree.nodes[0].name = "C:\\".to_string();
        assert!(app.root_parent_target().is_none());
    }

    #[test]
    fn go_up_from_root_rescans_parent_end_to_end() {
        let base = std::env::temp_dir().join("whobig_up_test");
        let _ = std::fs::remove_dir_all(&base);
        let inner = base.join("outer").join("inner");
        std::fs::create_dir_all(&inner).unwrap();
        std::fs::write(inner.join("f.bin"), vec![0u8; 100]).unwrap();

        let mut app = App::blank();
        app.min_size = 0;
        let cache_file = base.join("up-test.cache");
        app.start_scan_full(inner.clone(), true, Some(cache_file.clone()));
        pump(&mut app);
        assert_eq!(app.path_input, inner.display().to_string());
        assert!(app.tree.get(0).parent.is_none());

        // 停在扫描根上点「上一级」：应该退到磁盘上的父目录并重新扫描
        app.go_up();
        let outer = base.join("outer");
        assert_eq!(app.path_input, outer.display().to_string());
        pump(&mut app);
        // 刚离开的 inner 目录应被自动选中，方便继续往上找
        let picked: Vec<String> = app
            .sel
            .iter()
            .map(|i| app.tree.get(*i).name.clone())
            .collect();
        assert_eq!(picked, vec!["inner".to_string()]);
    }

    #[test]
    fn cache_reuse_across_scans() {
        let base = std::env::temp_dir().join("whobig_cache_test");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("a").join("b")).unwrap();
        std::fs::create_dir_all(base.join("a").join("c")).unwrap();
        std::fs::write(base.join("a").join("b").join("x.bin"), vec![0u8; 1000]).unwrap();
        std::fs::write(base.join("a").join("c").join("y.bin"), vec![0u8; 2000]).unwrap();
        std::fs::write(base.join("a").join("z.bin"), vec![0u8; 500]).unwrap();

        let cache_file = base.with_extension("cache");
        let _ = std::fs::remove_file(&cache_file);

        let mut first = App::blank();
        first.min_size = 0;
        first.start_scan_full(base.clone(), true, Some(cache_file.clone()));
        pump(&mut first);
        let size1 = first.tree.get(0).size;
        assert_eq!(size1, 3500);
        assert_eq!(first.cache_hits, 0, "no cache available on the first run");
        assert!(
            cache_file.exists(),
            "the first scan should write a cache file"
        );
        assert_eq!(first.tree.get(0).files, 3);

        // 第二次：目录 mtime 全都没变，应该整棵子树都走缓存
        let mut second = App::blank();
        second.min_size = 0;
        second.start_scan_full(base.clone(), true, Some(cache_file.clone()));
        pump(&mut second);
        assert!(second.cache_hits > 0, "the second run should hit the cache");
        assert_eq!(
            second.tree.get(0).size,
            size1,
            "size must match when the cache is reused"
        );
        assert_eq!(second.tree.get(0).files, 3);
        // 根下的 a 目录应该是「体积已知、明细未展开」的缓存节点
        let a_id = second.tree.get(0).children[0];
        let a = second.tree.get(a_id);
        assert!(a.cached, "a should be marked as cached");
        assert!(
            a.children.is_empty(),
            "cache-hit nodes keep their children lazy"
        );

        // 展开它：只扫这一层，明细应补上
        second.expand_dir(a_id);
        pump(&mut second);
        assert!(
            !second.tree.get(a_id).children.is_empty(),
            "children should appear after expanding"
        );
        assert!(!second.tree.get(a_id).cached);
    }

    fn dir_size(p: &std::path::Path) -> u64 {
        let mut total = 0;
        let Ok(rd) = std::fs::read_dir(p) else {
            return 0;
        };
        for e in rd.flatten() {
            let path = e.path();
            match std::fs::metadata(&path) {
                Ok(m) if m.is_dir() => total += dir_size(&path),
                Ok(m) => total += m.len(),
                Err(_) => {}
            }
        }
        total
    }

    #[test]
    fn external_delete_is_detected_and_auto_refreshed() {
        let base = std::env::temp_dir().join("whobig_watch_test");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("big")).unwrap();
        std::fs::create_dir_all(base.join("keep")).unwrap();
        std::fs::write(base.join("big").join("x.bin"), vec![0u8; 4096]).unwrap();
        std::fs::write(base.join("keep").join("y.bin"), vec![0u8; 128]).unwrap();
        let cache_file = base.with_extension("watchcache");
        let _ = std::fs::remove_file(&cache_file);

        let mut app = App::blank();
        app.min_size = 0;
        app.auto_refresh = true;
        app.start_scan_full(base.clone(), true, Some(cache_file));
        pump(&mut app);
        let names: Vec<String> = app
            .tree
            .get(app.current)
            .children
            .iter()
            .map(|c| app.tree.get(*c).name.clone())
            .collect();
        assert!(names.contains(&"big".to_string()), "{names:?}");

        // 目录 mtime 是秒级的：先等一秒，再「在资源管理器里」删掉 big
        std::thread::sleep(Duration::from_millis(1200));
        std::fs::remove_dir_all(base.join("big")).unwrap();

        app.check_disk_change();
        assert!(app.stale, "deleting a folder should be noticed");

        // 变化稳定一会儿后自动重扫
        app.stale_since = Some(Instant::now() - Duration::from_secs(2));
        app.maybe_auto_refresh();
        assert!(app.scanning, "should trigger an auto refresh");
        pump(&mut app);

        let names: Vec<String> = app
            .tree
            .get(app.current)
            .children
            .iter()
            .map(|c| app.tree.get(*c).name.clone())
            .collect();
        assert!(
            !names.contains(&"big".to_string()),
            "the deleted folder should be gone: {names:?}"
        );
        assert!(names.contains(&"keep".to_string()));
        assert_eq!(app.tree.get(app.current).size, 128);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn delete_guard_blocks_roots_and_system_dirs() {
        assert!(
            delete_guard(std::path::Path::new("C:\\")).is_err(),
            "a drive root must not be deletable"
        );
        assert!(
            delete_guard(std::path::Path::new("C:\\Windows")).is_err(),
            "system folders must be blocked"
        );
        assert!(
            delete_guard(std::path::Path::new("relative\\x")).is_err(),
            "relative paths must be blocked"
        );
        assert!(
            delete_guard(std::path::Path::new("C:\\__no_such_path_9f3__")).is_err(),
            "missing paths must be blocked"
        );
        // Windows 里面的任何东西都不许删
        assert!(
            delete_guard(std::path::Path::new("C:\\Windows\\System32")).is_err(),
            "System32 must not be deletable"
        );
        assert!(
            delete_guard(std::path::Path::new("C:\\Windows\\Temp\\a.txt")).is_err(),
            "files under Windows must not be deletable"
        );
        // 盘符根下的系统文件
        assert!(
            delete_guard(std::path::Path::new("C:\\pagefile.sys")).is_err(),
            "the page file must not be deletable"
        );
        assert!(
            delete_guard(std::path::Path::new("C:\\bootmgr")).is_err(),
            "boot files must not be deletable"
        );
        // 程序自己所在的目录链
        let exe = std::env::current_exe().unwrap();
        assert!(
            delete_guard(exe.parent().unwrap()).is_err(),
            "the folder holding the executable must not be deletable"
        );
    }

    #[test]
    fn delete_request_refuses_current_dir() {
        let base = std::env::temp_dir().join("whobig_delete_guard_test");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("inner")).unwrap();
        std::fs::write(base.join("inner").join("a.bin"), vec![0u8; 64]).unwrap();
        let cache_file = base.with_extension("delcache");
        let _ = std::fs::remove_file(&cache_file);

        let mut app = App::blank();
        app.min_size = 0;
        app.start_scan_full(base.clone(), true, Some(cache_file));
        pump(&mut app);

        // 当前目录本身不许删
        let cur = app.current;
        app.ask_delete(vec![cur]);
        assert!(
            app.pending_delete.is_none(),
            "the current folder must not reach the confirm dialog"
        );

        // 子项可以进确认框
        let child = app.tree.get(cur).children[0];
        app.ask_delete(vec![child]);
        let req = app
            .pending_delete
            .as_ref()
            .expect("a confirm dialog should appear");
        assert_eq!(req.items.len(), 1);
        assert_eq!(req.items[0].0, base.join("inner"));
        app.pending_delete = None;
    }

    #[test]
    fn permanent_delete_removes_files_and_dirs() {
        let base = std::env::temp_dir().join("whobig_delete_real_test");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("d")).unwrap();
        std::fs::write(base.join("d").join("x.bin"), vec![0u8; 128]).unwrap();
        std::fs::write(base.join("f.bin"), vec![0u8; 128]).unwrap();

        let (ok, errs) = util::delete_paths(&[base.join("d"), base.join("f.bin")], true);
        assert_eq!(ok, 2, "everything should be deleted: {errs:?}");
        assert!(errs.is_empty());
        assert!(!base.join("d").exists());
        assert!(!base.join("f.bin").exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn dir_size_helper_still_works() {
        let base = std::env::temp_dir().join("whobig_dirsize_test");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("sub")).unwrap();
        std::fs::write(base.join("sub").join("a.bin"), vec![0u8; 321]).unwrap();
        assert_eq!(dir_size(&base), 321);
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn recompute_dir_fixes_size_and_ancestors() {
        let base = std::env::temp_dir().join("whobig_recompute_test");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("a")).unwrap();
        std::fs::write(base.join("a").join("x.bin"), vec![0u8; 1000]).unwrap();
        let cache_file = base.with_extension("recomputecache");
        let _ = std::fs::remove_file(&cache_file);

        let mut app = App::blank();
        app.min_size = 0;
        app.start_scan_full(base.clone(), true, Some(cache_file.clone()));
        pump(&mut app);
        assert_eq!(app.tree.get(0).size, 1000);

        // 在 a 里加个 500 字节的文件（a 的 LastWriteTime 会变，但根节点不变）
        std::fs::write(base.join("a").join("y.bin"), vec![0u8; 500]).unwrap();
        let a_id = app.tree.get(0).children[0];

        // 单目录「对冲缓存」：忽略缓存重算 a
        app.recompute_dir(a_id);
        pump(&mut app);
        assert_eq!(
            app.tree.get(a_id).size,
            1500,
            "a should carry the new size after recount"
        );
        assert_eq!(
            app.tree.get(0).size,
            1500,
            "the root total must follow the delta"
        );
        assert_eq!(app.tree.get(a_id).files, 2);
        assert!(!app.tree.get(a_id).cached);
        // 新值应该已经写回缓存
        let map = cache::load(&cache_file);
        let key = cache::key(&base.join("a"));
        assert_eq!(map.get(&key).map(|e| e.size), Some(1500));
    }

    #[test]
    fn cancelled_scan_never_caches_unfinished_dirs() {
        let base = std::env::temp_dir().join("whobig_cancel_test");
        let _ = std::fs::remove_dir_all(&base);
        for i in 0..4 {
            let d = base.join(format!("d{}", i)).join("inner");
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("f.bin"), vec![0u8; 2000 + i]).unwrap();
        }
        let cache_file = base.with_extension("cancelcache");
        let _ = std::fs::remove_file(&cache_file);

        let mut app = App::blank();
        app.min_size = 0;
        app.start_scan_full(base.clone(), true, Some(cache_file.clone()));
        if let Some(c) = &app.cancel {
            c.cancel(); // 立刻取消，模拟「扫到一半被关掉」
        }
        pump(&mut app);

        // 缓存里每一条都必须等于磁盘上的真实体积 —— 也就是只可能是「算完了的目录」
        for (k, e) in cache::load(&cache_file) {
            let p = std::path::PathBuf::from(&k);
            if p.exists() {
                assert_eq!(
                    e.size,
                    dir_size(&p),
                    "an unfinished folder leaked into the cache: {}",
                    k
                );
            }
        }
    }

    #[test]
    fn progress_bar_renders_without_panic() {
        let ctx = egui::Context::default();
        install_fonts(&ctx);
        for frac in [0.0, 0.02, 0.5, 0.99, 1.0] {
            let out = ctx.run_ui(Default::default(), |ui| {
                progress_bar(ui, 170.0, frac);
                let painter = ui.painter().clone();
                paint_glossy(
                    &painter,
                    egui::Rect::from_min_size(ui.cursor().min, egui::vec2(120.0, 9.0)),
                    heat(frac),
                );
            });
            assert!(
                !out.shapes.is_empty(),
                "the progress bar should emit shapes"
            );
        }
    }

    #[test]
    fn denominator_uses_children_sum_while_pending() {
        let mut app = mock_app();
        app.tree.nodes[0].done = false; // 根目录还在统计，自身 size 仍是 0
        app.tree.nodes[0].size = 0;
        // 子项 big_dir 1000 + mid_dir 500 + small_file 30 + tiny_file 10 = 1540
        assert_eq!(app.view_denominator(0), 1540);

        app.tree.nodes[0].done = true;
        app.tree.nodes[0].size = 1540;
        assert_eq!(app.view_denominator(0), 1540);
    }

    #[test]
    fn min_size_threshold_hides_small_items() {
        let mut app = mock_app();
        app.min_size = 100;
        app.cache = None;
        // big_dir(1000) / mid_dir(500) 留下；small_file(30) / tiny_file(10) 被隐藏
        assert_eq!(app.rows_for_view(), vec![1, 2]);

        app.min_size = 0;
        app.cache = None;
        assert_eq!(app.rows_for_view(), vec![1, 2, 3, 4]);
    }

    #[test]
    fn pending_dirs_bypass_threshold() {
        let mut app = mock_app();
        app.min_size = 100_000;
        app.tree.nodes[2].done = false; // mid_dir 仍在统计，体积还是 500
        app.cache = None;
        assert_eq!(app.rows_for_view(), vec![2]);
    }

    #[test]
    fn pending_dirs_sort_last() {
        let mut app = mock_app();
        app.tree.nodes[2].done = false; // mid_dir 还在统计
        app.cache = None;
        let rows = app.rows_for_view();
        assert_eq!(*rows.last().unwrap(), 2);
    }

    #[test]
    fn top_files_ranks_by_size() {
        let mut app = mock_app();
        app.compute_top();
        let (root, list) = app.top_files.clone().unwrap();
        assert_eq!(root, 0);
        assert_eq!(list.len(), 3);
        assert_eq!(list[0], (400, 5));
        assert_eq!(list[2], (10, 4));
    }

    #[test]
    fn path_of_rebuilds_full_path() {
        let app = mock_app();
        assert_eq!(
            app.tree.path_of(5).display().to_string(),
            "C:\\demo\\big_dir\\inner.bin"
        );
    }

    #[test]
    fn fonts_load_and_cjk_layout() {
        let ctx = egui::Context::default();
        install_fonts(&ctx);
        let output = ctx.run_ui(Default::default(), |ui| {
            ui.label("CJK font render test 125.6 GB");
        });
        assert!(!output.shapes.is_empty());
    }

    #[test]
    fn scan_counts_total_size() {
        let dir = std::env::temp_dir().join("whobig_test_tree");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("a/b")).unwrap();
        std::fs::write(dir.join("f1.bin"), vec![0u8; 1000]).unwrap();
        std::fs::write(dir.join("a/f2.bin"), vec![0u8; 2000]).unwrap();
        std::fs::write(dir.join("a/b/f3.bin"), vec![0u8; 500]).unwrap();

        let (rx, _cancel) = scan::spawn_scan(dir.clone(), scan::plan_plain());
        let mut total = None;
        while let Ok(msg) = rx.recv() {
            match msg {
                Msg::Items(items) => {
                    for item in items {
                        if let Item::Size {
                            id: 0, size, files, ..
                        } = item
                        {
                            total = Some((size, files));
                        }
                    }
                }
                Msg::Done(_) => break,
            }
        }
        assert_eq!(total, Some((3500, 3)));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
