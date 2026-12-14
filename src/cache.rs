//! 目录体积缓存：把「上次扫到的目录体积」按 路径 -> (目录最后写入时间, 体积, 文件数…) 存盘。
//!
//! 复用的判定只有一个：目录自身的 LastWriteTime 没变。
//! NTFS 上目录的 LastWriteTime 在「目录里新增/删除/改名任何条目」时都会变，
//! 所以没变就说明这棵子树的**结构**没动，可以直接拿上次的体积，不用进去数文件。
//! 代价（诚实说明）：目录里已有文件被原地写大/写小（日志、虚拟机镜像、数据库文件）
//! 不会改父目录的 LastWriteTime，这种变化只能靠「全量重扫」或等目录本身变更才能发现。
//! 因此界面上会把「来自缓存的体积」标出来，并保留一个全量重扫按钮。

use std::collections::HashMap;
use std::path::{Path, PathBuf};

const HEADER: &str = "whobig-cache v1";
/// 老名字写过的文件头，读到也认（改名后不至于把老缓存当成损坏）
const LEGACY_HEADERS: [&str; 2] = ["whofat-cache v1", "whomax-cache v1"];

#[derive(Clone, Debug, Default)]
pub struct Entry {
    /// 目录自身的 LastWriteTime（unix 秒）
    pub mtime: u64,
    pub size: u64,
    pub files: u64,
    pub dirs: u64,
    pub errors: u32,
}

/// 缓存键统一用小写路径，避免 C:\Windows 与 c:\windows 被当成两个目录
pub fn key(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

pub fn cache_path() -> PathBuf {
    // 允许用环境变量指定（测试、便携部署都方便）；老名字的变量还认
    if let Some(p) = std::env::var_os("WHOBIG_CACHE_FILE")
        .or_else(|| std::env::var_os("WHOFAT_CACHE_FILE"))
        .or_else(|| std::env::var_os("WHOMAX_CACHE_FILE"))
    {
        return PathBuf::from(p);
    }
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let new = base.join("whobig").join("foldersize.cache");
    // 前两代叫 whofat / whomax，缓存文件搬一次家，省得重新全量扫
    if !new.exists() {
        for old_name in ["whofat", "whomax"] {
            let old = base.join(old_name).join("foldersize.cache");
            if old.exists() {
                if let Some(dir) = new.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                let _ = std::fs::copy(&old, &new);
                break;
            }
        }
    }
    new
}

pub fn load(path: &Path) -> HashMap<String, Entry> {
    let mut map = HashMap::new();
    let Ok(text) = std::fs::read_to_string(path) else {
        return map;
    };
    let mut lines = text.lines();
    let Some(first) = lines.next() else {
        return map;
    };
    if first != HEADER && !LEGACY_HEADERS.contains(&first) {
        return map;
    }
    for line in lines {
        let mut it = line.splitn(6, '\t');
        let (Some(m), Some(s), Some(f), Some(d), Some(e), Some(p)) = (
            it.next(),
            it.next(),
            it.next(),
            it.next(),
            it.next(),
            it.next(),
        ) else {
            continue;
        };
        let (Ok(m), Ok(s), Ok(f), Ok(d), Ok(e)) = (
            m.parse::<u64>(),
            s.parse::<u64>(),
            f.parse::<u64>(),
            d.parse::<u64>(),
            e.parse::<u32>(),
        ) else {
            continue;
        };
        map.insert(
            p.to_string(),
            Entry {
                mtime: m,
                size: s,
                files: f,
                dirs: d,
                errors: e,
            },
        );
    }
    map
}

/// 返回是否真的落盘成功。
/// 原来失败是静默的：杀软/别的进程临时占着文件时 `rename` 会失败，
/// 结果「重算完了但缓存还是旧值」，下次刷新又打回原样，看着像缓存坏了。
pub fn save(path: &Path, map: &HashMap<String, Entry>) -> bool {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let mut out = String::with_capacity(map.len() * 72 + 32);
    out.push_str(HEADER);
    out.push('\n');
    for (k, e) in map {
        if k.contains('\t') || k.contains('\n') {
            continue;
        }
        out.push_str(&format!(
            "{}\t{}\t{}\t{}\t{}\t{}\n",
            e.mtime, e.size, e.files, e.dirs, e.errors, k
        ));
    }
    // 先写临时文件再改名，避免写一半断电留下坏缓存
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, &out).is_err() {
        // 连临时文件都写不了，直接覆盖原文件试一次
        return std::fs::write(path, &out).is_ok();
    }
    for _ in 0..3 {
        if std::fs::rename(&tmp, path).is_ok() {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(80));
    }
    // 改名一直被占用：退化成直接覆盖（非原子，但总比丢掉这一轮的统计好）
    let ok = std::fs::write(path, &out).is_ok();
    let _ = std::fs::remove_file(&tmp);
    ok
}
