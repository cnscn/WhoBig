//! WhoBig — who's taking the space
//!
//! A folder-size analyser built with Rust + egui:
//! * pick any drive or folder; a background thread walks it and streams results in
//! * drill into sub-folders and see that layer's size ranking at any time
//! * batch work with checkboxes, Ctrl-click (toggle) and Shift-click (range)
//! * the "Biggest files" panel surfaces the largest single files in a subtree

// The release build is a GUI program: double-clicking it shows no console window.
// (debug builds keep the console so println! output is visible)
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
use i18n::{Lang, Text, fill, t};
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

/// App icon (a chubby cartoon figure hugging a full disk), also compiled in
const ICON_PNG: &[u8] = include_bytes!("../assets/icon256.png");

/// Decode the embedded PNG into egui's icon data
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
    // Headless mode: whobig.exe --cli C:\  (prints the ranking, no window)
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

    // Settle the UI language first: the window title and App placeholders need it
    // Priority: --en / --zh on the command line > remembered choice > the default-en feature
    let lang = lang_from_args(&args, settings::load().map(|s| s.english));
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1340.0, 850.0])
        .with_min_inner_size([960.0, 620.0])
        .with_title(t(lang, Text::AppTitle));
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

/// UI language priority: `--en` / `--zh` > remembered choice > the `default-en` feature > Chinese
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

/// Where the status-bar `By Cnscn` badge leads: GitHub by default, Gitee when built with `gitee-link`
#[cfg(feature = "gitee-link")]
const BADGE_URL: &str = "https://gitee.com/cnscn/whobig";
#[cfg(not(feature = "gitee-link"))]
const BADGE_URL: &str = "https://github.com/cnscn/WhoBig";

/// Dark theme priority: `--dark` > remembered choice (`--light` temporarily overrides the memory)
fn dark_from_args(args: &[String], remembered: Option<bool>) -> bool {
    args.iter().any(|a| a == "--dark")
        || (remembered.unwrap_or(false) && !args.iter().any(|a| a == "--light"))
}

/// Language when neither the command line nor the memory says anything: decided by `default-en`
fn default_lang() -> Lang {
    if cfg!(feature = "default-en") {
        Lang::En
    } else {
        Lang::Zh
    }
}

fn cli_scan(path: PathBuf, use_cache: bool) {
    // The release build is a GUI-subsystem program with no console, so --cli first
    // attaches to the console that launched it; otherwise println! has nowhere to go.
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

/// Inject the system CJK fonts into egui; without them every Chinese glyph is a tofu box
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
    // Since egui 0.35 the style has separate light / dark visuals: install both, flip at runtime.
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
            SortKey::Size => t(lang, Text::ColSize),
            SortKey::Name => t(lang, Text::ColName),
            SortKey::Count => t(lang, Text::ColItems),
            SortKey::Modified => t(lang, Text::ColModified),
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
    /// Hide items smaller than this many bytes (0 = show everything)
    min_size: u64,
    cache: Option<RowCache>,

    sel: HashSet<u32>,
    anchor: Option<u32>,

    rx: Option<Receiver<Msg>>,
    cancel: Option<Cancel>,
    scanning: bool,
    /// Whether at least one scan has run (false leaves the list empty and shows the hint)
    started: bool,
    /// Rect of the "By Cnscn" badge in the status bar, used for the hover highlight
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
    /// false = light theme (default), true = dark theme
    dark_mode: bool,
    /// When "Up" leaves the scan root, remember the folder we just left so it can be re-selected
    pending_select: Option<String>,
    /// Whether disk caching is on (off means a full rescan)
    cache_enabled: bool,
    dir_cache: Option<std::sync::Arc<std::collections::HashMap<String, cache::Entry>>>,
    cache_file: Option<PathBuf>,
    cache_hits: u64,
    cache_bytes: u64,
    /// A cached folder is being expanded (scans just that subtree, keeps the global totals)
    expanding: bool,
    expand_target: Option<u32>,
    /// (size, files, folders) before recounting a child, used to push the delta to its ancestors
    expand_old: Option<(u64, u64, u64)>,
    /// A delete waiting for confirmation (the dialog has not been accepted yet)
    pending_delete: Option<DeleteReq>,
    /// The background thread is deleting; it reports back over a channel
    delete_job: Option<Receiver<DeleteDone>>,

    /// mtime baseline of the current folder on disk: detects "something was deleted/created in Explorer"
    watch_mtime: Option<u64>,
    watch_checked: Instant,
    stale: bool,
    stale_since: Option<Instant>,
    /// Rescan the current folder automatically after a disk change (on by default)
    auto_refresh: bool,
    /// When the last auto refresh happened, used to flash "Auto-refreshed" in the status bar
    refreshed_at: Option<Instant>,
    /// Selection to restore by name after a rescan
    restore_sel: Option<Vec<String>>,
    /// UI language (Chinese / English), toggled in the top-right corner of the toolbar
    lang: Lang,
    /// Which language the window title was last set to (avoids repeating the ViewportCommand)
    title_lang: Option<Lang>,
}

/// A delete request waiting for confirmation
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
    /// Minimal instance with UI state only and no scan task (handy for unit tests)
    fn blank() -> Self {
        let mut tree = Tree::new();
        let mut root = Node::new(
            i18n::t(i18n::current(), Text::NotScanned).to_string(),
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
        // Language / theme remembered from the last run (saved once the user toggles)
        let remembered = settings::load();
        // UI language: --en / --zh first, then the remembered choice, then the compile feature
        // (must be decided before the App exists: the placeholder copy needs it)
        let lang = lang_from_args(&args, remembered.map(|s| s.english));
        i18n::set_current(lang);
        let mut app = App::blank();
        app.lang = lang;
        // Theme: --dark first, otherwise the remembered choice
        app.dark_mode = dark_from_args(&args, remembered.map(|s| s.dark));
        let no_cache = args.iter().any(|a| a == "--no-cache");
        let drives = app.drives.clone();
        // Default path: the C: root ("C: is full" is the common case); fall back to the first drive
        let default_root = drives
            .iter()
            .find(|d| d.eq_ignore_ascii_case("C:\\"))
            .or_else(|| drives.first())
            .cloned()
            .unwrap_or_else(|| ".".to_string());
        match args.iter().find(|a| !a.starts_with("--")) {
            // A folder was given on the command line: scan it right away (--cli and the screenshot script rely on this)
            Some(arg) => app.start_scan_opt(PathBuf::from(arg), !no_cache),
            // Nothing given: fill the path box with the default drive, seed an empty root node, wait for Scan or Browse
            None => {
                let mut root = Node::new(default_root.clone(), None, true);
                root.done = false;
                app.tree.push(root);
                app.disk = drive_info(Path::new(&default_root));
                app.path_input = default_root;
            }
        }
        // Self-test / screenshot helper: opens the delete dialog for fake targets without touching real files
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

    // ---------------- Scan lifecycle ----------------

    fn start_scan(&mut self, path: PathBuf) {
        self.start_scan_opt(path, true);
    }

    /// `use_cache` = false ignores the disk cache and counts every file (a "full rescan")
    fn start_scan_opt(&mut self, path: PathBuf, use_cache: bool) {
        self.start_scan_full(path, use_cache, None);
    }

    /// `cache_file` = None uses the default cache path; tests pass a temp file so the user cache stays clean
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

        // Always load the cache file: it is both the hit source and the merge base when writing back;
        // use_cache only decides whether a hit may skip a subtree.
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

    /// Expand a folder whose size came from the cache but whose details are not listed yet
    fn expand_dir(&mut self, id: u32) {
        self.scan_subtree(id, true);
    }

    /// Recount one folder ignoring the cache: count every file again, whatever the cache says
    fn recompute_dir(&mut self, id: u32) {
        self.scan_subtree(id, false);
    }

    /// Scan one folder's own layer and merge the result into the current tree.
    /// With `use_cache` = true children may still come from the cache (expand); false recounts everything.
    fn scan_subtree(&mut self, id: u32, use_cache: bool) {
        if self.scanning {
            self.flash(t(self.lang, Text::StillScanning));
            return;
        }
        if !self.tree.get(id).is_dir {
            return;
        }
        let path = self.tree.path_of(id);
        // Drop all old children (orphan nodes stay in the arena; indices are stable, other nodes unaffected)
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
        plan.cache = self.dir_cache.clone(); // even when it yields no hit, it is the merge base for the write-back
        plan.save_to = self.cache_file.clone();
        let (rx, cancel) = scan::spawn_scan(path, plan);
        self.rx = Some(rx);
        self.cancel = Some(cancel);
    }

    /// A folder's size changed: fix the size and counts of every ancestor,
    /// otherwise parent shares and totals stay stuck on the old value.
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

    /// Drain scan-thread messages within a time budget so one frame cannot stall on millions of them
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
                // The scan thread hands out ids in order, so these normally match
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
        // The scan thread already merged this round's sizes into the cache file, so re-read it here
        // to keep the in-memory hit table in step with the disk. Without the re-read, a value
        // produced by a single recount would be overwritten by the stale table on the next refresh.
        if let Some(f) = self.cache_file.clone() {
            self.dir_cache = Some(std::sync::Arc::new(cache::load(&f)));
        }
        let cache_warn = if d.cache_saved {
            ""
        } else {
            t(self.lang, Text::CacheWriteFailed)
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
                // The size may have changed: push the delta to every ancestor so totals and shares stay put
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
                t(lang, Text::RecomputedThisFolder),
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
            t(lang, Text::Stopped)
        } else {
            t(lang, Text::ScanFinished)
        };
        let tail = if d.cache_hits > 0 {
            fill(
                t(lang, Text::CacheReuseSuffix),
                &[&i18n::num(lang, d.cache_hits), &fmt_size(d.cache_bytes)],
            )
        } else {
            String::new()
        };
        let tail = format!("{}{}", tail, cache_warn);
        self.flash(fill(
            t(lang, Text::ScanSummary),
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

    /// Persist the current language / theme so the next launch keeps them
    fn save_prefs(&self) {
        settings::save(&settings::Settings {
            english: self.lang == Lang::En,
            dark: self.dark_mode,
        });
    }

    // ---------------- Disk change watch ----------------

    /// Record the current folder's mtime as the baseline
    fn watch_baseline(&mut self) {
        let p = self.tree.path_of(self.current);
        self.watch_mtime = util::dir_mtime(&p);
        self.watch_checked = Instant::now();
        self.stale = false;
        self.stale_since = None;
    }

    /// Every 700ms, check whether the current folder's mtime moved (one stat, negligible cost).
    /// If it moved, something outside (Explorer / another program) added or removed entries here.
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

    /// Do the actual stat (tests call this directly, skipping the 0.7s throttle)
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

    /// Rescan the current folder once the change has been stable for 0.8s (cache on: untouched subtrees are skipped)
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

    /// Rescan the current folder; `use_cache` = false means a full recount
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

    // ---------------- Navigation / selection ----------------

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

    /// While parked on the scan root, which folder on disk "Up" should go to (and what to select there).
    /// Returns None at a drive root (C:\) or when there is no parent folder.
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
        // Different layer, so the watch baseline moves along
        self.watch_baseline();
    }

    fn enter_or_open(&mut self, id: u32) {
        let n = self.tree.get(id);
        if n.is_dir {
            // Size from the cache with no details listed: expand this layer in the background while entering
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

    /// Jump to a file: switch to its parent folder and select it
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

    // ---------------- Delete ----------------

    /// Show the confirmation dialog (nothing is deleted yet). Invalid / protected ids are dropped with a notice.
    fn ask_delete(&mut self, ids: Vec<u32>) {
        let lang = self.lang;
        if ids.is_empty() {
            self.flash(t(lang, Text::SelectSomethingFirst));
            return;
        }
        let cur = self.tree.path_of(self.current);
        let mut items: Vec<(PathBuf, u64)> = Vec::new();
        let mut blocked: Vec<String> = Vec::new();
        for id in ids {
            let p = self.tree.path_of(id);
            // The layer being viewed cannot be deleted from under itself
            if cur.starts_with(&p) {
                blocked.push(format!(
                    "{}{}",
                    p.display(),
                    t(lang, Text::ThisIsCurrentFolder)
                ));
                continue;
            }
            match delete_guard(&p) {
                Ok(()) => items.push((p, self.tree.get(id).size)),
                Err(e) => blocked.push(format!("{} ({e})", p.display())),
            }
        }
        if items.is_empty() {
            self.flash(fill(
                t(lang, Text::NothingDeletable),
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
                t(lang, Text::SkippedProtected),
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
        self.flash(t(self.lang, Text::Deleting));
    }

    /// Check once per frame whether the delete thread finished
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
                        t(lang, Text::DeletedFreed),
                        &[&i18n::num(lang, done.ok as u64), &fmt_size(done.freed)],
                    ));
                } else {
                    self.flash(fill(
                        t(lang, Text::DeletePartial),
                        &[
                            &i18n::num(lang, done.ok as u64),
                            &i18n::num(lang, done.errors.len() as u64),
                            &shrink(&done.errors[0], 80),
                        ],
                    ));
                }
                // Recount the current folder afterwards so the numbers line up immediately
                let p = self.tree.path_of(self.current);
                self.start_scan_opt(p, true);
            }
            Err(TryRecvError::Disconnected) => {
                self.delete_job = None;
            }
            Err(TryRecvError::Empty) => {}
        }
    }

    /// Delete confirmation dialog (modal, blocks other input)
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
                    t(lang, Text::ConfirmDelete),
                    &[&i18n::num(lang, items.len() as u64)],
                ))
                .strong()
                .size(15.0)
                .color(fg_warn(ui)),
            );
            ui.label(
                RichText::new(fill(t(lang, Text::TotalItems), &[&fmt_size(total)]))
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
                                t(lang, Text::AndMore),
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
                t(lang, Text::PermanentDeleteHint),
            );
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let label = if permanent {
                    t(lang, Text::DeleteForever)
                } else {
                    t(lang, Text::MoveToRecycleBin)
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
                if ui.button(t(lang, Text::CancelEsc)).clicked() {
                    cancel = true;
                }
                ui.label(
                    RichText::new(if permanent {
                        t(lang, Text::CannotBeUndone)
                    } else {
                        t(lang, Text::RestorableFromBin)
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

    // ---------------- List building ----------------

    /// Denominator for "share of parent" at the current layer.
    /// While a scan runs the parent's own total has not arrived yet (post-order), so use the
    /// sum of the known children; otherwise every row would read 100%.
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
            // Keep folders that are still being counted, otherwise they vanish and reappear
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

    // ---------------- Biggest files ----------------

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

    // ---------------- Keyboard ----------------

    fn handle_keys(&mut self, ctx: &egui::Context) {
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        // While the dialog is open, the keyboard belongs to the dialog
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

    // ---------------- UI ----------------

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        let lang = self.lang;
        egui::Panel::top("toolbar").show(ui, |ui| {
            ui.add_space(3.0);
            ui.horizontal(|ui| {
                // Name and icon belong to the title bar; the drive shortcuts are gone, type a path or hit Browse
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let theme_label = if self.dark_mode {
                        t(lang, Text::LightTheme)
                    } else {
                        t(lang, Text::DarkTheme)
                    };
                    if ui
                        .button(theme_label)
                        .on_hover_text(t(lang, Text::TooltipThemeToggle))
                        .clicked()
                    {
                        self.dark_mode = !self.dark_mode;
                        self.save_prefs();
                    }
                    // Language toggle: the button shows the *other* language
                    if ui
                        .button(lang.toggle_label())
                        .on_hover_text(t(lang, Text::TooltipLangToggle))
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
                ui.label(t(lang, Text::PathLabel));
                let width = (ui.available_width() - 560.0).max(160.0);
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut self.path_input)
                        .desired_width(width)
                        .hint_text(t(lang, Text::PathPlaceholder)),
                );
                let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                if ui
                    .button(t(lang, Text::Browse))
                    .on_hover_text(t(lang, Text::TooltipBrowse))
                    .clicked()
                    && let Some(p) = pick_folder(t(lang, Text::FolderPickerTitle))
                {
                    // Scan right after picking: filling only the path box would leave the list on the old folder
                    self.path_input = p.display().to_string();
                    self.start_scan(p);
                }
                let mut go = false;
                if ui.button(t(lang, Text::Scan)).clicked() || enter {
                    go = true;
                }
                if go {
                    let p = PathBuf::from(self.path_input.trim());
                    self.start_scan(p);
                }
                if self.scanning {
                    if ui.button(t(lang, Text::Stop)).clicked() {
                        self.stop_scan();
                    }
                } else if ui.button(t(lang, Text::Rescan)).clicked() {
                    let p = PathBuf::from(self.path_input.trim());
                    self.start_scan(p);
                }
                if !self.scanning
                    && ui
                        .button(t(lang, Text::FullRescan))
                        .on_hover_text(t(lang, Text::TooltipFullRescan))
                        .clicked()
                {
                    let p = PathBuf::from(self.path_input.trim());
                    self.start_scan_opt(p, false);
                }
                ui.separator();
                if ui.button(t(lang, Text::UpOneLevel)).clicked() {
                    self.go_up();
                }
                ui.toggle_value(&mut self.show_top, t(lang, Text::BiggestFiles));
            });

            ui.horizontal(|ui| {
                ui.label(t(lang, Text::FilterLabel));
                ui.add(
                    egui::TextEdit::singleline(&mut self.filter)
                        .desired_width(220.0)
                        .hint_text(t(lang, Text::FilterPlaceholder)),
                );
                ui.checkbox(&mut self.dirs_only, t(lang, Text::FoldersOnly));
                ui.separator();
                ui.label(t(lang, Text::SizeThreshold));
                const MB: u64 = 1024 * 1024;
                let presets: [(u64, &str); 9] = [
                    (0, t(lang, Text::AllOption)),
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
                            t(lang, Text::CustomWithValue),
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
                            ui.label(t(lang, Text::CustomOption));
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
                ui.label(t(lang, Text::SortLabel));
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
                if ui.button(t(lang, Text::SelectAll)).clicked() {
                    self.select_all_visible();
                }
                if ui.button(t(lang, Text::ClearSelection)).clicked() {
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
                        t(lang, Text::ThisFolderTotal),
                        &[&fmt_size(node.size)],
                    );
                    if node.is_pending_dir() {
                        s = t(lang, Text::CountingThisFolder).to_string();
                    } else if node.errors > 0 {
                        s.push_str(&fill(
                            t(lang, Text::InaccessibleNoPermission),
                            &[&i18n::num(lang, node.errors as u64)],
                        ));
                    }
                    s
                };
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(RichText::new(txt).color(fg_dim(ui)).size(12.5));
                    ui.separator();
                    ui.checkbox(&mut self.auto_refresh, t(lang, Text::AutoRefresh))
                        .on_hover_text(t(lang, Text::TooltipAutoRefresh));
                    if self.stale && !self.scanning {
                        if ui
                            .add(
                                egui::Button::new(RichText::new(t(lang, Text::DiskChanged))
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
                            RichText::new(t(lang, Text::AutoRefreshed))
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
                            t(lang, Text::ScanProgress),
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
                        RichText::new(t(lang, Text::Ready))
                            .color(fg_ok(ui))
                            .size(12.5),
                    );
                    // Totals / file counts / folder counts always come from the node of the current layer,
                    // not from self.stats — that is "the last scan run" and would disagree
                    // after going up a level or recounting one sub-folder, looking like a bug.
                    let cur = self.tree.get(self.current);
                    let (cf, cd, cs, ce) = (cur.files, cur.dirs, cur.size, cur.errors);
                    let st = &self.stats;
                    let text = if st.elapsed_ms > 0 {
                        fill(
                            t(lang, Text::ScannedWithTime),
                            &[
                                &i18n::num(lang, cf),
                                &i18n::num(lang, cd),
                                &fmt_size(cs),
                                &format!("{:.1}", st.elapsed_ms as f64 / 1000.0),
                            ],
                        )
                    } else {
                        fill(
                            t(lang, Text::ScannedPlain),
                            &[&i18n::num(lang, cf), &i18n::num(lang, cd), &fmt_size(cs)],
                        )
                    };
                    ui.label(RichText::new(text).color(fg_dim(ui)));
                    if ce > 0 {
                        ui.label(
                            RichText::new(fill(
                                t(lang, Text::InaccessiblePlain),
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
                            t(lang, Text::CacheSkippedSuffix),
                            &[
                                &i18n::num(lang, self.cache_hits),
                                &fmt_size(self.cache_bytes),
                            ],
                        ))
                        .color(fg_accent(ui))
                        .size(12.0),
                    )
                    .on_hover_text(t(lang, Text::TooltipCacheSkipped));
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    // Small badge at the far right of the status bar: a C square + By Cnscn, brighter on hover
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
                            // This ui inherits the outer right_to_left layout: add the text first (lands rightmost),
                            // then the C square (lands to its left), which reads as [C] By Cnscn
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 4.0;
                                ui.label(RichText::new("By Cnscn").size(12.0).color(accent).strong());
                                // A white C in the small square, as a minimal logo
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
                        .on_hover_text(t(lang, Text::BrandTooltip))
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    if hovered {
                        // Repaint every frame while the cursor is on the badge, so hover in/out has no delay
                        ui.ctx().request_repaint();
                    }
                    if brand.clicked() {
                        open_url(BADGE_URL);
                    }
                    if let Some((total, free)) = self.disk {
                        ui.label(
                            RichText::new(fill(
                                t(lang, Text::DiskUsage),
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
                        t(lang, Text::SelectionSummary),
                        &[&i18n::num(lang, count as u64), &fmt_size(total)],
                    ))
                    .color(if count > 0 { fg_accent(ui) } else { fg_dim(ui) })
                    .size(12.5),
                );
                if count > 0 {
                    if ui.button(t(lang, Text::CopyPaths)).clicked() {
                        let mut paths: Vec<String> = self
                            .sel
                            .iter()
                            .map(|id| self.tree.path_of(*id).display().to_string())
                            .collect();
                        paths.sort();
                        ui.ctx().copy_text(paths.join("\r\n"));
                        let msg = fill(
                            t(lang, Text::CopiedPaths),
                            &[&i18n::num(lang, paths.len() as u64)],
                        );
                        self.flash(msg);
                    }
                    if ui.button(t(lang, Text::Open)).clicked() {
                        if let Some(id) = self.sel.iter().next().copied() {
                            let p = self.tree.path_of(id);
                            let is_dir = self.tree.get(id).is_dir;
                            open_in_explorer(&p, !is_dir);
                        }
                    }
                    let btn = egui::Button::new(
                        RichText::new(t(lang, Text::Delete))
                            .color(Color32::WHITE)
                            .size(12.5),
                    )
                    .fill(Color32::from_rgb(196, 62, 52));
                    if ui
                        .add(btn)
                        .on_hover_text(t(lang, Text::TooltipDelete))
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
                        RichText::new(t(lang, Text::BiggestFiles))
                            .strong()
                            .size(15.0),
                    );
                    ui.label(
                        RichText::new(t(lang, Text::TopFilesTitle))
                            .size(12.0)
                            .color(fg_dim(ui)),
                    );
                });
                ui.horizontal(|ui| {
                    if ui
                        .button(t(lang, Text::ScanThisFolder))
                        .clicked()
                    {
                        self.compute_top();
                    }
                    if self.top_files.is_some() && ui.button(t(lang, Text::Clear)).clicked() {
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
                            RichText::new(t(lang, Text::NoFilesHere))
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
                        RichText::new(t(lang, Text::EmptyTopFilesHint))
                        .color(fg_dim(ui))
                        .size(12.0),
                    );
                }
                if let Some(id) = jump {
                    self.jump_to_file(id);
                }
                if let Some(p) = copy {
                    ui.ctx().copy_text(p);
                    self.flash(t(lang, Text::PathCopied));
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
                        t(lang, Text::EmptyListHint)
                    } else if cached_here {
                        t(lang, Text::CachedNotExpanded)
                    } else if pending && self.scanning {
                        t(lang, Text::DivingIn)
                    } else if empty_dir {
                        t(lang, Text::FolderIsEmpty)
                    } else {
                        t(lang, Text::NoMatches)
                    };
                    let mut txt = text.to_string();
                    if !self.scanning && !empty_dir {
                        let size_txt = if self.min_size > 0 {
                            format!("≥ {}", fmt_size(self.min_size))
                        } else {
                            t(lang, Text::AnyValue).to_string()
                        };
                        let name_txt = if self.filter.is_empty() {
                            t(lang, Text::NoneValue)
                        } else {
                            &self.filter
                        };
                        txt.push_str(&fill(
                            t(lang, Text::FiltersTooltip),
                            &[&size_txt, name_txt],
                        ));
                    }
                    ui.label(RichText::new(txt).size(15.0).color(fg_dim(ui)));
                    if cached_here {
                        ui.add_space(8.0);
                        ui.label(
                            RichText::new(fill(
                                t(lang, Text::CacheRecord),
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
                            .button(t(lang, Text::TooltipExpandCached))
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
                            .button(t(lang, Text::TooltipClearFilters))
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
                                    RichText::new(format!("{}{}", t(lang, Text::ColName), arrow))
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
                                        RichText::new(format!("{}{}", t(lang, Text::ColSize), arrow))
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
                            RichText::new(t(lang, Text::ColShare))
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
                                        RichText::new(format!("{}{}", t(lang, Text::ColContents), arrow))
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
                                            t(lang, Text::ColModified),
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
                                    RichText::new(t(lang, Text::LinkWord))
                                        .size(11.0)
                                        .color(fg_dim(ui)),
                                );
                            }
                            // The "cached · recount" chip hugs the right edge of the name column: following the name
                            // would drop the chip of short folders (Users / Windows) inside the row label area,
                            // so clicking the row would trigger a recount by mistake.
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if n.cached {
                                    let tag = ui
                                        .add(
                                            egui::Button::new(
                                                RichText::new(t(lang, Text::CachedRecount))
                                                .size(10.5)
                                                .color(fg_accent(ui)),
                                            )
                                            .frame(false),
                                        )
                                        .on_hover_text(t(lang, Text::TooltipCachedRecount));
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
                                    RichText::new(t(lang, Text::Counting))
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
                                            t(lang, Text::FilesCount),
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
                            if ui.button(t(lang, Text::EnterOpen)).clicked() {
                                menu_enter = Some(id);
                                ui.close();
                            }
                            if n.is_dir
                                && ui
                                    .button(t(lang, Text::RecountThisFolder))
                                    .on_hover_text(t(lang, Text::TooltipRecountThisFolder))
                                    .clicked()
                            {
                                recompute = Some(id);
                                ui.close();
                            }
                            if ui
                                .button(t(lang, Text::ShowInExplorer))
                                .clicked()
                            {
                                menu_reveal = Some(id);
                                ui.close();
                            }
                            if ui.button(t(lang, Text::CopyFullPath)).clicked() {
                                menu_copy = Some(id);
                                ui.close();
                            }
                            ui.separator();
                            if ui
                                .button(
                                    RichText::new(t(lang, Text::DeleteEllipsis)).color(fg_warn(ui)),
                                )
                                .on_hover_text(t(lang, Text::TooltipDeleteDefault))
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
                self.flash(t(lang, Text::PathCopied));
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
        // The title follows the language (the one set at startup is only the Chinese default)
        if self.title_lang != Some(self.lang) {
            self.title_lang = Some(self.lang);
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(
                t(self.lang, Text::AppTitle)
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
            // Keep a beat even when idle: otherwise a delete made in Explorer never reaches the next frame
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

// ---- Progress bar: green gradient plus highlight / dark edge, for a little depth ----

/// Give any filled block a "cylinder" feel: brighter top half, darker bottom half, a highlight line on top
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

    // Groove: darker outside, lighter inside, so it reads as a slot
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
        // Vertical gradient: bright green on top, solid in the middle, deep green at the bottom,
        // approximated with horizontal bands. First and last bands get the rounding so the pill shape holds.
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
        // A white highlight line on top: most of the depth comes from here
        let shine = egui::Rect::from_min_max(
            egui::pos2(fill.min.x + 3.0, fill.min.y + 1.4),
            egui::pos2((fill.max.x - 3.0).max(fill.min.x + 4.0), fill.min.y + 2.6),
        );
        p.rect_filled(
            shine,
            CornerRadius::same(1),
            Color32::from_rgba_unmultiplied(255, 255, 255, 130),
        );
        // A dark edge at the right end to close the raised shape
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

    // Percentage text: white once the fill passes halfway, the normal text colour otherwise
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

// ---- All colours derive from the current theme, so light mode never pairs pale on pale ----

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

    /// Language priority: command line > remembered choice > compile feature, and the command line wins
    #[test]
    fn language_priority_prefers_args_then_memory() {
        let none = vec![];
        let en = vec!["--en".to_string()];
        let zh = vec!["--zh".to_string()];

        // the memory beats the compile feature
        assert_eq!(lang_from_args(&none, None), default_lang());
        assert_eq!(lang_from_args(&none, Some(true)), Lang::En);
        assert_eq!(lang_from_args(&none, Some(false)), Lang::Zh);

        // the command line beats the memory
        assert_eq!(lang_from_args(&en, Some(false)), Lang::En);
        assert_eq!(lang_from_args(&zh, Some(true)), Lang::Zh);
    }

    /// A remembered theme survives a restart, and --light can override it
    #[test]
    fn remembered_theme_is_restored_and_can_be_overridden() {
        let args = |items: &[&str]| items.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(!dark_from_args(&args(&[]), None));
        assert!(dark_from_args(&args(&[]), Some(true)));
        assert!(!dark_from_args(&args(&["--light"]), Some(true)));
        assert!(dark_from_args(&args(&["--dark"]), Some(false)));
    }

    /// Toggling language / theme writes the file, and the next load returns the same choice
    #[test]
    fn toggling_writes_settings_and_survives_reload() {
        let dir = std::env::temp_dir().join(format!("whobig-prefs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let file = dir.join("settings.txt");
        std::fs::create_dir_all(&dir).unwrap();
        // Point the settings file at a temp dir via WHOBIG_SETTINGS so the real config is untouched
        unsafe { std::env::set_var("WHOBIG_SETTINGS", &file) };

        let mut app = App::blank();
        app.dark_mode = false;
        assert_eq!(app.lang, Lang::Zh);
        app.dark_mode = true;
        app.lang = Lang::En;
        app.save_prefs();

        let back = settings::load().expect("settings just written should load back");
        assert!(back.english);
        assert!(back.dark);
        assert_eq!(lang_from_args(&[], Some(back.english)), Lang::En);
        assert!(dark_from_args(&[], Some(back.dark)));

        unsafe { std::env::remove_var("WHOBIG_SETTINGS") };
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Build a fixed little tree:
    /// 0 root
    /// ├─ 1 big_dir     (dir, 1000, counted)
    /// ├─ 2 mid_dir     (dir,  500, counted)
    /// ├─ 3 small_file  (file,  30)
    /// └─ 4 tiny_file   (file,  10)
    /// 1 also holds 5 (file, 400)
    fn mock_app() -> App {
        let mut app = App::blank();
        app.min_size = 0; // tiny test sizes: disable the threshold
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
        app.apply_click(2, false, ctrl()); // click again to deselect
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
        // Default order is size descending: 1(1000), 2(500), 3(30), 4(10)
        let rows = app.rows_for_view();
        assert_eq!(rows, vec![1, 2, 3, 4]);

        app.apply_click(1, false, egui::Modifiers::default()); // anchor
        app.apply_click(3, false, shift()); // range 1..3
        assert_eq!(sel_vec(&app), vec![1, 2, 3]);

        // Reverse range selection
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
        // A file never changes the current folder
        app.enter_or_open(1);
        app.enter_or_open(5);
        assert_eq!(app.current, 1);
    }

    #[test]
    fn sorting_and_filters() {
        let mut app = mock_app();
        app.sort_key = SortKey::Name;
        app.sort_desc = false;
        assert_eq!(app.rows_for_view(), vec![1, 2, 3, 4]); // big,mid,small,tiny lexicographic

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

        // A drive root has no level above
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

        // Pressing Up on the scan root should go to the parent folder on disk and rescan it
        app.go_up();
        let outer = base.join("outer");
        assert_eq!(app.path_input, outer.display().to_string());
        pump(&mut app);
        // The inner folder we just left should be selected, so the user can keep walking up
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

        // Second pass: no mtime changed, so the whole subtree comes from the cache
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
        // Folder a under the root should be a cache node with a known size and no details
        let a_id = second.tree.get(0).children[0];
        let a = second.tree.get(a_id);
        assert!(a.cached, "a should be marked as cached");
        assert!(
            a.children.is_empty(),
            "cache-hit nodes keep their children lazy"
        );

        // Expand it: only this layer is scanned and the details should appear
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

        // Folder mtimes are second-granular: wait a second, then delete big "in Explorer"
        std::thread::sleep(Duration::from_millis(1200));
        std::fs::remove_dir_all(base.join("big")).unwrap();

        app.check_disk_change();
        assert!(app.stale, "deleting a folder should be noticed");

        // Once the change is stable for a moment it rescans automatically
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
        // Nothing inside Windows may be deleted
        assert!(
            delete_guard(std::path::Path::new("C:\\Windows\\System32")).is_err(),
            "System32 must not be deletable"
        );
        assert!(
            delete_guard(std::path::Path::new("C:\\Windows\\Temp\\a.txt")).is_err(),
            "files under Windows must not be deletable"
        );
        // System files at a drive root
        assert!(
            delete_guard(std::path::Path::new("C:\\pagefile.sys")).is_err(),
            "the page file must not be deletable"
        );
        assert!(
            delete_guard(std::path::Path::new("C:\\bootmgr")).is_err(),
            "boot files must not be deletable"
        );
        // The directory chain the program itself lives in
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

        // The current folder itself cannot be deleted
        let cur = app.current;
        app.ask_delete(vec![cur]);
        assert!(
            app.pending_delete.is_none(),
            "the current folder must not reach the confirm dialog"
        );

        // Children may go into the confirmation dialog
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

        // Add a 500-byte file inside a (a's LastWriteTime changes, the root's does not)
        std::fs::write(base.join("a").join("y.bin"), vec![0u8; 500]).unwrap();
        let a_id = app.tree.get(0).children[0];

        // Recount one folder ignoring the cache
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
        // The new value should already be written back to the cache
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
            c.cancel(); // cancel immediately, simulating "closed mid-scan"
        }
        pump(&mut app);

        // Every cache entry must equal the real size on disk — i.e. only fully counted folders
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
        app.tree.nodes[0].done = false; // the root is still counting, its own size is still 0
        app.tree.nodes[0].size = 0;
        // children: big_dir 1000 + mid_dir 500 + small_file 30 + tiny_file 10 = 1540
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
        // big_dir(1000) / mid_dir(500) stay; small_file(30) / tiny_file(10) are hidden
        assert_eq!(app.rows_for_view(), vec![1, 2]);

        app.min_size = 0;
        app.cache = None;
        assert_eq!(app.rows_for_view(), vec![1, 2, 3, 4]);
    }

    #[test]
    fn pending_dirs_bypass_threshold() {
        let mut app = mock_app();
        app.min_size = 100_000;
        app.tree.nodes[2].done = false; // mid_dir is still counting, size stays 500
        app.cache = None;
        assert_eq!(app.rows_for_view(), vec![2]);
    }

    #[test]
    fn pending_dirs_sort_last() {
        let mut app = mock_app();
        app.tree.nodes[2].done = false; // mid_dir still counting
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
