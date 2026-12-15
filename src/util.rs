//! Small helpers with no UI: size/count/time formatting, drive enumeration, disk capacity, Explorer jumps.

use crate::i18n::{self, Text};
use std::path::{Path, PathBuf};

const KB: f64 = 1024.0;

pub fn fmt_size(bytes: u64) -> String {
    let b = bytes as f64;
    if bytes < 1024 {
        format!("{} B", bytes)
    } else if b < KB * KB {
        format!("{:.1} KB", b / KB)
    } else if b < KB * KB * KB {
        format!("{:.1} MB", b / KB / KB)
    } else if b < KB * KB * KB * KB {
        format!("{:.2} GB", b / KB / KB / KB)
    } else {
        format!("{:.2} TB", b / KB / KB / KB / KB)
    }
}

pub fn fmt_count(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as i64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// `seconds` are UTC seconds; `tz` is the local offset from UTC in seconds
pub fn fmt_time(secs_utc: u64, tz: i64) -> String {
    if secs_utc == 0 {
        return "—".to_string();
    }
    let local = secs_utc as i64 + tz;
    let days = local.div_euclid(86_400);
    let rem = local.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        y,
        m,
        d,
        rem / 3600,
        (rem % 3600) / 60
    )
}

pub fn shrink(text: &str, max_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_string();
    }
    let tail: String = text
        .chars()
        .skip(count - (max_chars.saturating_sub(1)))
        .collect();
    format!("…{}", tail)
}

/// Local time-zone offset from UTC in seconds (UTC+8 = 28800)
#[cfg(windows)]
pub fn tz_offset_secs() -> i64 {
    use windows_sys::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};
    let mut tz: TIME_ZONE_INFORMATION = unsafe { std::mem::zeroed() };
    let state = unsafe { GetTimeZoneInformation(&mut tz) };
    // UTC = local + Bias, so the local offset is -Bias
    let mut bias = tz.Bias as i64;
    if state == 2 {
        // TIME_ZONE_ID_DAYLIGHT
        bias += tz.DaylightBias as i64;
    }
    -(bias * 60)
}

#[cfg(not(windows))]
pub fn tz_offset_secs() -> i64 {
    0
}

/// Enumerate this machine's drives as "C:\\"
#[cfg(windows)]
pub fn drives() -> Vec<String> {
    use windows_sys::Win32::Storage::FileSystem::GetLogicalDrives;
    let mask = unsafe { GetLogicalDrives() };
    let mut out = Vec::new();
    for i in 0..26 {
        if mask & (1 << i) != 0 {
            let letter = (b'A' + i as u8) as char;
            out.push(format!("{}:\\", letter));
        }
    }
    out
}

#[cfg(not(windows))]
pub fn drives() -> Vec<String> {
    vec!["/".to_string()]
}

/// Returns (total bytes, free bytes)
#[cfg(windows)]
pub fn drive_info(path: &Path) -> Option<(u64, u64)> {
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    let target = drive_root(path);
    let mut w: Vec<u16> = target.to_string_lossy().encode_utf16().collect();
    w.push(0);
    let mut free_to_caller: u64 = 0;
    let mut total: u64 = 0;
    let mut free_total: u64 = 0;
    let ok = unsafe {
        GetDiskFreeSpaceExW(w.as_ptr(), &mut free_to_caller, &mut total, &mut free_total)
    };
    if ok != 0 {
        Some((total, free_total))
    } else {
        None
    }
}

#[cfg(windows)]
fn drive_root(path: &Path) -> PathBuf {
    for comp in path.components() {
        if let std::path::Component::Prefix(p) = comp {
            return PathBuf::from(format!("{}\\", p.as_os_str().to_string_lossy()));
        }
    }
    path.to_path_buf()
}

#[cfg(not(windows))]
pub fn drive_info(_path: &Path) -> Option<(u64, u64)> {
    None
}

/// The folder's (or file's) own LastWriteTime in seconds; detects "something outside touched this folder".
pub fn dir_mtime(path: &Path) -> Option<u64> {
    std::fs::metadata(path)
        .ok()
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
}

/// Show the system "browse for folder" dialog so the user can pick a folder (no typing paths).
/// Returns None when the user cancels. Must be called on the UI thread.
pub fn pick_folder(title: &str) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Com::CoTaskMemFree;
        use windows_sys::Win32::UI::Shell::{
            BIF_NEWDIALOGSTYLE, BIF_RETURNONLYFSDIRS, BROWSEINFOW, SHBrowseForFolderW,
            SHGetPathFromIDListW,
        };
        let mut title_w: Vec<u16> = title.encode_utf16().collect();
        title_w.push(0);
        let mut name_buf = [0u16; 260];
        // pidlRoot / hwndOwner are null: no fixed root, not owned by a window, the system positions it
        let mut bi = BROWSEINFOW {
            hwndOwner: std::ptr::null_mut(),
            pidlRoot: std::ptr::null_mut(),
            pszDisplayName: name_buf.as_mut_ptr(),
            lpszTitle: title_w.as_ptr(),
            ulFlags: BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE,
            lpfn: None,
            lParam: 0,
            iImage: 0,
        };
        unsafe {
            let pidl = SHBrowseForFolderW(&mut bi);
            if pidl.is_null() {
                return None; // cancelled
            }
            let mut buf = [0u16; 32768];
            let ok = SHGetPathFromIDListW(pidl, buf.as_mut_ptr());
            CoTaskMemFree(pidl as *const core::ffi::c_void);
            if ok == 0 {
                return None;
            }
            let len = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
            let s = String::from_utf16_lossy(&buf[..len]);
            if s.is_empty() {
                None
            } else {
                Some(PathBuf::from(s))
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = title;
        None
    }
}

/// Open a URL in the default browser (used by the author's Gitee / GitHub page)
pub fn open_url(url: &str) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut cmd = std::process::Command::new("cmd.exe");
        cmd.args(["/c", "start", "", url]);
        cmd.creation_flags(CREATE_NO_WINDOW);
        let _ = cmd.spawn();
    }
    #[cfg(not(windows))]
    {
        let _ = url;
    }
}

/// Open a folder in Explorer, or select a specific file
pub fn open_in_explorer(path: &Path, select: bool) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let mut cmd = std::process::Command::new("explorer.exe");
        if select {
            cmd.arg(format!("/select,{}", path.display()));
        } else {
            cmd.arg(path);
        }
        cmd.creation_flags(CREATE_NO_WINDOW);
        let _ = cmd.spawn();
    }
    #[cfg(not(windows))]
    {
        let _ = (path, select);
    }
}

/// Delete a set of paths: `permanent = false` sends them to the Recycle Bin (restorable), true deletes.
/// Returns (success count, failure notes).
pub fn delete_paths(paths: &[PathBuf], permanent: bool) -> (usize, Vec<String>) {
    let mut ok = 0usize;
    let mut errs: Vec<String> = Vec::new();
    if permanent {
        for p in paths {
            let r = if p.is_dir() {
                std::fs::remove_dir_all(p)
            } else {
                // Read-only files can be deleted too
                let _ = clear_readonly(p);
                std::fs::remove_file(p)
            };
            match r {
                Ok(()) => ok += 1,
                Err(e) => errs.push(format!("{}: {}", p.display(), e)),
            }
        }
        return (ok, errs);
    }

    #[cfg(windows)]
    {
        if let Some(err) = recycle(paths) {
            // A batch failure in the Recycle Bin (e.g. a file larger than the bin allows) falls back to one by one
            for p in paths {
                match recycle(std::slice::from_ref(p)) {
                    None => ok += 1,
                    Some(e) => errs.push(format!("{}: {}", p.display(), e)),
                }
            }
            if ok == 0 && errs.is_empty() {
                errs.push(err);
            }
            return (ok, errs);
        }
        return (paths.len(), errs);
    }

    #[cfg(not(windows))]
    {
        let _ = (paths, permanent);
        (ok, errs)
    }
}

#[cfg(windows)]
fn clear_readonly(p: &Path) -> std::io::Result<()> {
    use windows_sys::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_READONLY, GetFileAttributesW, INVALID_FILE_ATTRIBUTES, SetFileAttributesW,
    };
    let wide: Vec<u16> = p
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let a = GetFileAttributesW(wide.as_ptr());
        if a == INVALID_FILE_ATTRIBUTES {
            return Ok(());
        }
        if a & FILE_ATTRIBUTE_READONLY != 0 {
            SetFileAttributesW(wide.as_ptr(), a & !FILE_ATTRIBUTE_READONLY);
        }
    }
    Ok(())
}

#[cfg(windows)]
use std::os::windows::ffi::OsStrExt;

/// Call SHFileOperationW to move files to the Recycle Bin (FOF_ALLOWUNDO).
/// None means success, Some(explanation) means failure.
#[cfg(windows)]
fn recycle(paths: &[PathBuf]) -> Option<String> {
    use windows_sys::Win32::UI::Shell::{
        FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, SHFILEOPSTRUCTW,
        SHFileOperationW,
    };
    if paths.is_empty() {
        return None;
    }
    // pFrom wants every path NUL-terminated, and the whole list NUL-terminated again
    let mut buf: Vec<u16> = Vec::new();
    for p in paths {
        let s: Vec<u16> = p.as_os_str().encode_wide().collect();
        buf.extend(s);
        buf.push(0);
    }
    buf.push(0);
    let mut op: SHFILEOPSTRUCTW = unsafe { std::mem::zeroed() };
    op.wFunc = FO_DELETE as u32;
    op.pFrom = buf.as_ptr();
    op.fFlags = (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI) as u16;
    let rc = unsafe { SHFileOperationW(&mut op) };
    let lang = crate::i18n::current();
    if rc != 0 {
        return Some(format!(
            "{} 0x{rc:X}",
            crate::i18n::t(lang, Text::SystemErrorCode)
        ));
    }
    if op.fAnyOperationsAborted != 0 {
        return Some(crate::i18n::t(lang, Text::OperationCancelled).to_string());
    }
    None
}

/// May this path be deleted at all?
///
/// WhoBig refuses these even when run as administrator:
/// a drive root, the system folders directly on a drive root, anything inside `\Windows`, the system files
/// at a drive root (pagefile.sys / bootmgr and friends), and the directory chain the program lives in.
pub fn delete_guard(p: &Path) -> Result<(), String> {
    use crate::i18n::current;
    let lang = current();

    if !p.is_absolute() {
        return Err(i18n::t(lang, Text::NotAbsolutePath).into());
    }
    let mut depth = 0usize;
    for c in p.components() {
        match c {
            std::path::Component::Prefix(_) | std::path::Component::RootDir => {}
            _ => depth += 1,
        }
    }
    if depth == 0 {
        return Err(i18n::t(lang, Text::DriveRootProtected)
        .into());
    }

    let name = p
        .file_name()
        .map(|s| s.to_string_lossy().to_lowercase())
        .unwrap_or_default();

    // System folders sitting directly on a drive root
    const PROTECTED_DIRS: [&str; 17] = [
        "windows",
        "program files",
        "program files (x86)",
        "programdata",
        "users",
        "$recycle.bin",
        "system volume information",
        "boot",
        "efi",
        "recovery",
        "perflogs",
        "$sysreset",
        "$winreagent",
        "$windows.~bt",
        "$windows.~ws",
        "config.msi",
        "msocache",
    ];
    if depth == 1 && PROTECTED_DIRS.contains(&name.as_str()) {
        return Err(format!(
            "{} · {}",
            name,
            i18n::t(lang, Text::ProtectedSystemFolder)
        ));
    }

    // System files at a drive root
    const PROTECTED_FILES: [&str; 17] = [
        "pagefile.sys",
        "hiberfil.sys",
        "swapfile.sys",
        "bootmgr",
        "bootnxt",
        "bootmgr.efi",
        "bootsect.bak",
        "ntldr",
        "ntdetect.com",
        "boot.ini",
        "bootfont.bin",
        "bcd",
        "dumpstack.log.tmp",
        // Boot files left by older systems; the machine would not start without them
        "io.sys",
        "msdos.sys",
        "command.com",
        "autoexec.bat",
    ];
    if depth == 1 && PROTECTED_FILES.contains(&name.as_str()) {
        return Err(format!(
            "{} · {}",
            name,
            i18n::t(lang, Text::ProtectedSystemFile)
        ));
    }

    // Anything inside \Windows (any drive), plus whatever %SystemRoot% points at
    let first_seg = p
        .components()
        .find_map(|c| match c {
            std::path::Component::Normal(s) => Some(s.to_string_lossy().to_lowercase()),
            _ => None,
        })
        .unwrap_or_default();
    if first_seg == "windows" {
        return Err(i18n::t(lang, Text::InsideWindowsFolder)
        .into());
    }
    if let Some(root) = std::env::var_os("SystemRoot") {
        let root = PathBuf::from(root);
        if !root.as_os_str().is_empty() && p.starts_with(&root) {
            return Err(i18n::t(lang, Text::InsideSystemRoot)
            .into());
        }
    }

    // Nothing inside System Volume Information either (shadow copies, USN journal)
    let has_svi = p.components().any(|c| match c {
        std::path::Component::Normal(s) => s
            .to_string_lossy()
            .eq_ignore_ascii_case("System Volume Information"),
        _ => false,
    });
    if has_svi {
        return Err(i18n::t(lang, Text::SystemVolumeInformation)
        .into());
    }

    // The program itself: its exe folder and every folder above it
    if let Ok(exe) = std::env::current_exe()
        && exe.starts_with(p)
    {
        return Err(i18n::t(lang, Text::RunningExeHere)
        .into());
    }

    if !p.exists() {
        return Err(i18n::t(lang, Text::TargetGone).into());
    }
    Ok(())
}
