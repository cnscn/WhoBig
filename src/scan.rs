//! 异步扫描器：单线程深度优先遍历，边扫边把「节点创建 / 子树完成 / 进度」分批推给 UI。
//!
//! 设计要点：
//! * 扫描线程独占一棵「逻辑上的树」，节点 id 由自增计数器分配，UI 侧按到达顺序追加，
//!   因此两边 id 天然一致，不需要额外映射表。
//! * 消息按批发送（Vec<Item>），避免百万级单条 send 的开销。
//! * 目录大小采用后序累积：子树扫完才上报一次 Size，UI 立刻能看到这一层的排行。

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use crate::cache::{self, Entry};

const FLUSH_MS: u64 = 120;
const FLUSH_ITEMS: usize = 16384;
const PROGRESS_MS: u64 = 180;

#[derive(Debug)]
pub enum Item {
    Node {
        id: u32,
        parent: u32,
        name: String,
        is_dir: bool,
        size: u64,
        mtime: u64,
        link: bool,
        done: bool,
        cached: bool,
    },
    Size {
        id: u32,
        size: u64,
        files: u64,
        dirs: u64,
        errors: u32,
        cached: bool,
    },
    Progress {
        files: u64,
        dirs: u64,
        bytes: u64,
        errors: u64,
        current: String,
        elapsed_ms: u64,
    },
}

#[derive(Debug, Clone, Default)]
pub struct Done {
    pub files: u64,
    pub dirs: u64,
    pub bytes: u64,
    pub errors: u64,
    pub elapsed_ms: u64,
    pub cancelled: bool,
    /// 直接复用缓存体积、没有进去数的目录数
    pub cache_hits: u64,
    /// 这些目录一共省下的字节数
    pub cache_bytes: u64,
    /// 这一轮的缓存是否写成功（写失败要让用户知道，不然重算白跑）
    pub cache_saved: bool,
}

pub enum Msg {
    Items(Vec<Item>),
    Done(Done),
}

#[derive(Clone)]
pub struct Cancel {
    flag: Arc<AtomicBool>,
}

impl Cancel {
    pub fn cancel(&self) {
        self.flag.store(true, Ordering::Relaxed);
    }
}

/// 一次扫描的参数。
pub struct Plan {
    /// 第一个可分配的节点 id（整树扫描是 1，根节点由 UI 自己建）
    pub first_id: u32,
    /// 根目录在 UI 树里的 id（子节点都挂到它下面）
    pub root_id: u32,
    /// 上次的体积缓存（既用来命中，也用来做落盘时的合并基底）
    pub cache: Option<Arc<HashMap<String, Entry>>>,
    /// 是否允许用缓存跳过子树（false = 逐文件重算，但仍会把结果合并回缓存文件）
    pub use_cache: bool,
    /// 扫描结束后把更新后的缓存写到哪里（None = 不落盘）
    pub save_to: Option<PathBuf>,
}

/// 默认计划：新建整棵树，不读缓存、不落盘。
pub fn plan_plain() -> Plan {
    Plan {
        first_id: 1,
        root_id: 0,
        cache: None,
        use_cache: false,
        save_to: None,
    }
}

/// 启动一次完整扫描。调用前 UI 必须已经在 tree 中建好 id=0 的根节点。
pub fn spawn_scan(root: PathBuf, plan: Plan) -> (Receiver<Msg>, Cancel) {
    let (tx, rx) = channel();
    let flag = Arc::new(AtomicBool::new(false));
    let worker_flag = flag.clone();
    std::thread::Builder::new()
        .name("whobig-scan".into())
        .stack_size(16 * 1024 * 1024)
        .spawn(move || run(root, tx, worker_flag, plan))
        .expect("failed to spawn the scan thread");
    (rx, Cancel { flag })
}

#[derive(Default)]
struct Totals {
    files: u64,
    dirs: u64,
    bytes: u64,
    errors: u64,
}

struct Frame {
    id: u32,
    path: PathBuf,
    /// 该目录自身的 LastWriteTime，用来做缓存键
    mtime: u64,
    /// 目录是否真的能读出来；读失败（无权限/被占用）的目录体积不可信，不写缓存
    opened: bool,
    own_bytes: u64,
    acc_bytes: u64,
    own_files: u64,
    acc_files: u64,
    own_dirs: u64,
    acc_dirs: u64,
    own_errors: u32,
    acc_errors: u32,
    /// 待进入的子目录（id, 路径, 目录自身的 mtime）
    pending: Vec<(u32, PathBuf, u64)>,
    next: usize,
}

impl Frame {
    fn new(id: u32, path: PathBuf, mtime: u64) -> Self {
        Self {
            id,
            path,
            mtime,
            opened: false,
            own_bytes: 0,
            acc_bytes: 0,
            own_files: 0,
            acc_files: 0,
            own_dirs: 0,
            acc_dirs: 0,
            own_errors: 0,
            acc_errors: 0,
            pending: Vec::new(),
            next: 0,
        }
    }
}

fn flush(tx: &Sender<Msg>, batch: &mut Vec<Item>) {
    if batch.is_empty() {
        return;
    }
    let items = std::mem::replace(batch, Vec::with_capacity(FLUSH_ITEMS / 2));
    let _ = tx.send(Msg::Items(items));
}

fn run(root: PathBuf, tx: Sender<Msg>, cancel: Arc<AtomicBool>, plan: Plan) {
    let start = Instant::now();
    let mut batch: Vec<Item> = Vec::with_capacity(FLUSH_ITEMS);
    let mut totals = Totals::default();
    let mut next_id: u32 = plan.first_id;
    let mut stack: Vec<Frame> = Vec::with_capacity(128);
    let mut last_flush = Instant::now();
    let mut last_progress = Instant::now();
    let mut current_path = root.display().to_string();
    let mut cancelled = false;
    let mut ticks: u32 = 0;
    let mut hits: u64 = 0;
    let mut hit_bytes: u64 = 0;
    let mut recorded: Vec<(PathBuf, Entry)> = Vec::new();

    // 根目录自身也要有 mtime：整树扫描时 UI 已经建好根节点，这里只用来记录缓存
    let root_mtime = std::fs::metadata(&root)
        .map(|m| mtime_secs(&m))
        .unwrap_or(0);
    push_frame(
        &mut stack,
        plan.root_id,
        root,
        root_mtime,
        &mut next_id,
        &mut batch,
        &mut totals,
        if plan.use_cache {
            plan.cache.as_deref()
        } else {
            None
        },
        &mut hits,
        &mut hit_bytes,
    );

    loop {
        // 周期性检查取消标志（每 64 次迭代一次，减少原子操作开销）
        if ticks & 0x3F == 0 && cancel.load(Ordering::Relaxed) {
            cancelled = true;
            break;
        }
        ticks = ticks.wrapping_add(1);

        let next_job = match stack.last_mut() {
            None => break,
            Some(top) => {
                if top.next < top.pending.len() {
                    let job = top.pending[top.next].clone();
                    top.next += 1;
                    Some(job)
                } else {
                    None
                }
            }
        };

        match next_job {
            Some((cid, cpath, cmtime)) => {
                current_path = cpath.display().to_string();
                push_frame(
                    &mut stack,
                    cid,
                    cpath,
                    cmtime,
                    &mut next_id,
                    &mut batch,
                    &mut totals,
                    if plan.use_cache {
                        plan.cache.as_deref()
                    } else {
                        None
                    },
                    &mut hits,
                    &mut hit_bytes,
                );
            }
            None => {
                let f = stack.pop().expect("frame");
                let size = f.own_bytes + f.acc_bytes;
                let files = f.own_files + f.acc_files;
                let dirs = f.own_dirs + f.acc_dirs;
                let errors = f.own_errors + f.acc_errors;
                totals.errors += f.own_errors as u64;
                batch.push(Item::Size {
                    id: f.id,
                    size,
                    files,
                    dirs,
                    errors,
                    cached: false,
                });
                // 只有「整棵子树都数完了」的目录才进缓存：
                // 帧是后序弹出的，弹出即代表这一层及其所有子孙都已统计完毕；
                // 扫描被中途取消时，还压在栈上的目录根本不会走到这里，
                // 所以不会出现「缓存了但没算完」的值。
                // 目录本身读不出来（无权限）的也不写，否则会把 0 当成真值缓存下来。
                if f.opened {
                    recorded.push((
                        f.path,
                        Entry {
                            mtime: f.mtime,
                            size,
                            files,
                            dirs,
                            errors,
                        },
                    ));
                }
                if let Some(p) = stack.last_mut() {
                    p.acc_bytes += size;
                    p.acc_files += files;
                    p.acc_dirs += dirs;
                    p.acc_errors += errors;
                }
            }
        }

        if batch.len() >= FLUSH_ITEMS || last_flush.elapsed() >= Duration::from_millis(FLUSH_MS) {
            flush(&tx, &mut batch);
            last_flush = Instant::now();
        }

        if last_progress.elapsed() >= Duration::from_millis(PROGRESS_MS) {
            batch.push(Item::Progress {
                files: totals.files,
                dirs: totals.dirs,
                bytes: totals.bytes,
                errors: totals.errors,
                current: current_path.clone(),
                elapsed_ms: start.elapsed().as_millis() as u64,
            });
            flush(&tx, &mut batch);
            last_flush = Instant::now();
            last_progress = Instant::now();
        }
    }

    flush(&tx, &mut batch);
    let elapsed_ms = start.elapsed().as_millis() as u64;

    // 落盘：把这次量到的目录体积合并进上一份缓存（其它盘的条目保留）
    let mut cache_saved = true;
    if let Some(path) = &plan.save_to {
        let mut map = match &plan.cache {
            Some(c) => (**c).clone(),
            None => HashMap::new(),
        };
        for (dir, e) in &recorded {
            map.insert(cache::key(dir), e.clone());
        }
        cache_saved = cache::save(path, &map);
    }

    let _ = tx.send(Msg::Done(Done {
        files: totals.files,
        dirs: totals.dirs,
        bytes: totals.bytes,
        errors: totals.errors,
        elapsed_ms,
        cancelled,
        cache_hits: hits,
        cache_bytes: hit_bytes,
        cache_saved,
    }));
}

#[allow(clippy::too_many_arguments)]
fn push_frame(
    stack: &mut Vec<Frame>,
    id: u32,
    path: PathBuf,
    dir_mtime: u64,
    next_id: &mut u32,
    batch: &mut Vec<Item>,
    totals: &mut Totals,
    cache: Option<&HashMap<String, Entry>>,
    hits: &mut u64,
    hit_bytes: &mut u64,
) {
    let mut f = Frame::new(id, path.clone(), dir_mtime);

    match std::fs::read_dir(&path) {
        Ok(entries) => {
            f.opened = true;
            for entry in entries {
                let entry = match entry {
                    Ok(e) => e,
                    Err(_) => {
                        f.own_errors += 1;
                        continue;
                    }
                };
                let name_os = entry.file_name();
                let name = name_os.to_string_lossy().into_owned();
                // Windows 上 metadata()/file_type() 复用 FindFirstFile/FindNextFile 的缓存，
                // 不会为每个文件额外发起系统调用。
                let meta = entry.metadata();
                let (is_dir, size, mtime, link) = match &meta {
                    Ok(m) => (
                        m.is_dir(),
                        if m.is_dir() { 0 } else { m.len() },
                        mtime_secs(m),
                        is_reparse(m),
                    ),
                    Err(_) => (false, 0, 0, false),
                };
                if meta.is_err() {
                    f.own_errors += 1;
                }

                if is_dir {
                    let cid = *next_id;
                    // 目录的 LastWriteTime 没变 → 上次的体积仍然有效，整棵子树都不用进去
                    if !link && let (Some(c), false) = (cache, mtime == 0) {
                        let child_path = path.join(&name_os);
                        if let Some(e) = c.get(&cache::key(&child_path)) {
                            if e.mtime == mtime {
                                *next_id = next_id.wrapping_add(1);
                                f.own_dirs += 1 + e.dirs;
                                f.own_files += e.files;
                                f.own_bytes += e.size;
                                f.own_errors += e.errors;
                                totals.dirs += 1 + e.dirs;
                                totals.files += e.files;
                                totals.bytes += e.size;
                                *hits += 1;
                                *hit_bytes += e.size;
                                batch.push(Item::Node {
                                    id: cid,
                                    parent: id,
                                    name,
                                    is_dir: true,
                                    size: e.size,
                                    mtime,
                                    link: false,
                                    done: true,
                                    cached: true,
                                });
                                // 文件数/目录数也一并带上，否则列表里会显示 0 个文件
                                batch.push(Item::Size {
                                    id: cid,
                                    size: e.size,
                                    files: e.files,
                                    dirs: e.dirs,
                                    errors: e.errors,
                                    cached: true,
                                });
                                continue;
                            }
                        }
                    }
                }

                let cid = *next_id;
                *next_id = next_id.wrapping_add(1);

                if is_dir {
                    f.own_dirs += 1;
                    totals.dirs += 1;
                    // 符号链接/目录联接不跟进：避免环和重复计数
                    batch.push(Item::Node {
                        id: cid,
                        parent: id,
                        name: name.clone(),
                        is_dir: true,
                        size: 0,
                        mtime,
                        link,
                        done: link,
                        cached: false,
                    });
                    if !link {
                        f.pending.push((cid, path.join(&name_os), mtime));
                    }
                } else {
                    f.own_files += 1;
                    f.own_bytes += size;
                    totals.files += 1;
                    totals.bytes += size;
                    batch.push(Item::Node {
                        id: cid,
                        parent: id,
                        name,
                        is_dir: false,
                        size,
                        mtime,
                        link: false,
                        done: true,
                        cached: false,
                    });
                }
            }
        }
        Err(_) => {
            f.own_errors += 1;
        }
    }

    stack.push(f);
}

fn mtime_secs(m: &std::fs::Metadata) -> u64 {
    m.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[cfg(windows)]
fn is_reparse(m: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
fn is_reparse(_m: &std::fs::Metadata) -> bool {
    false
}
