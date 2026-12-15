//! Folder-size cache: stores "the size each folder had last time" as path -> (mtime, size, files...).
//!
//! Reuse has exactly one condition: the folder's own LastWriteTime is unchanged.
//! On NTFS a folder's LastWriteTime moves whenever an entry inside is added, removed or renamed,
//! so an unchanged mtime means the subtree's **structure** did not move: reuse the old size.
//! The honest cost: a file already inside that grows or shrinks in place (logs, VM images, databases)
//! never touches the parent's LastWriteTime; only a full rescan or a structural change reveals it.
//! That is why cached sizes are marked in the UI and a full-rescan button is kept around.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

const HEADER: &str = "whobig-cache v1";
/// File header written by earlier names; still accepted so a rename does not look like corruption
const LEGACY_HEADERS: [&str; 2] = ["whofat-cache v1", "whomax-cache v1"];

#[derive(Clone, Debug, Default)]
pub struct Entry {
    /// The folder's own LastWriteTime (unix seconds)
    pub mtime: u64,
    pub size: u64,
    pub files: u64,
    pub dirs: u64,
    pub errors: u32,
}

/// Cache keys use lower-case paths so C:\Windows and c:\windows are the same folder
pub fn key(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

pub fn cache_path() -> PathBuf {
    // Can be overridden by an environment variable (handy for tests and portable setups); old names still work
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
    // The previous names were whofat / whomax; migrating the cache file saves a full rescan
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

/// Returns whether the write really reached the disk.
/// Failures used to be silent: an antivirus or another process holding the file makes `rename` fail,
/// leaving "recounted but the cache still has the old value", which looks like a broken cache.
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
    // Write a temp file then rename, so a power cut cannot leave a half-written cache
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, &out).is_err() {
        // Not even the temp file could be written: try overwriting the real file once
        return std::fs::write(path, &out).is_ok();
    }
    for _ in 0..3 {
        if std::fs::rename(&tmp, path).is_ok() {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(80));
    }
    // The rename stayed blocked: fall back to overwriting (not atomic, but better than losing this round)
    let ok = std::fs::write(path, &out).is_ok();
    let _ = std::fs::remove_file(&tmp);
    ok
}
