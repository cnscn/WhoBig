//! Async scanner: a single-threaded depth-first walk that streams node creation, subtree completion and progress to the UI in batches.
//!
//! Design notes:
//! * the scan thread owns a logical copy of the tree and hands out ids from a counter; the UI appends
//!   in arrival order, so both sides agree on ids without an extra map.
//! * messages are batched (Vec<Item>) to avoid the cost of millions of individual sends.
//! * folder sizes accumulate post-order: a subtree is reported once it is done, so that layer ranks immediately.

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
    /// Folders whose size came from the cache without being walked
    pub cache_hits: u64,
    /// Bytes saved by those folders in total
    pub cache_bytes: u64,
    /// Whether this round's cache write succeeded (a failure must be surfaced, or the recount was wasted)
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

/// Parameters for one scan.
pub struct Plan {
    /// First id the scan may hand out (1 for a whole-tree scan; the UI builds the root itself)
    pub first_id: u32,
    /// Id of the root in the UI tree (children hang below it)
    pub root_id: u32,
    /// Previous size cache (used both for hits and as the merge base when writing back)
    pub cache: Option<Arc<HashMap<String, Entry>>>,
    /// Whether the cache may skip subtrees (false = count every file, still merge into the cache file)
    pub use_cache: bool,
    /// Where to write the updated cache afterwards (None = do not persist)
    pub save_to: Option<PathBuf>,
}

/// Default plan: build a fresh tree, no cache read, no write back.
pub fn plan_plain() -> Plan {
    Plan {
        first_id: 1,
        root_id: 0,
        cache: None,
        use_cache: false,
        save_to: None,
    }
}

/// Start a full scan. The UI must already have built the id=0 root node.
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
    /// The folder's own LastWriteTime, used as the cache key
    mtime: u64,
    /// Whether the folder could be read at all; unreadable folders (no permission / locked) are not cached
    opened: bool,
    own_bytes: u64,
    acc_bytes: u64,
    own_files: u64,
    acc_files: u64,
    own_dirs: u64,
    acc_dirs: u64,
    own_errors: u32,
    acc_errors: u32,
    /// Sub-folders still to enter (id, path, the folder's own mtime)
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

    // The root needs an mtime too: on a whole-tree scan the UI built it already, this is just for the cache record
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
        // Check the cancel flag periodically (every 64 iterations, to keep atomic traffic low)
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
                // Only folders whose whole subtree was counted go into the cache:
                // frames pop post-order, so popping means this layer and all its descendants are done;
                // a cancelled scan never reaches here for folders still on the stack,
                // so a "cached but unfinished" value cannot appear.
                // Unreadable folders (no permission) are skipped too, otherwise 0 would be cached as real.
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

    // Write back: merge this round's sizes into the previous cache (entries from other drives are kept)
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
                // On Windows metadata()/file_type() reuse FindFirstFile/FindNextFile's buffer,
                // so there is no extra system call per file.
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
                    // Folder mtime unchanged -> the previous size still holds, the whole subtree can be skipped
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
                                // Carry the file / folder counts too, otherwise the row would read 0 files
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
                    // Symlinks / junctions are not followed: avoids cycles and double counting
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
