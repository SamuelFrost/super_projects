use std::ffi::CString;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::io::AsRawFd;
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rusqlite::backup::Backup;
use rusqlite::types::ValueRef;
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::cli::default_home;

pub fn expand_tilde(raw: &str) -> PathBuf {
    if raw == "~" {
        return default_home();
    }
    if let Some(rest) = raw.strip_prefix("~/") {
        return default_home().join(rest);
    }
    PathBuf::from(raw)
}

pub fn lexical_clean(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Prefix(p) => out.push(p.as_os_str()),
            Component::RootDir => out.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            Component::Normal(c) => out.push(c),
        }
    }
    if out.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        out
    }
}

pub fn abspath_lossy(raw: &str) -> String {
    let p = Path::new(raw);
    let abs = if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("/"))
            .join(p)
    };
    lexical_clean(&abs).to_string_lossy().into_owned()
}

pub fn realpath_lossy(raw: &str) -> String {
    let p = Path::new(raw);
    if let Ok(canon) = fs::canonicalize(p) {
        return canon.to_string_lossy().into_owned();
    }
    // Resolve the deepest existing ancestor, then append remaining components.
    let abs = PathBuf::from(abspath_lossy(raw));
    let mut tail = Vec::new();
    let mut cur = abs.as_path();
    while let Some(parent) = cur.parent() {
        if let Some(name) = cur.file_name() {
            tail.push(name.to_os_string());
        }
        if let Ok(canon) = fs::canonicalize(parent) {
            let mut out = canon;
            for seg in tail.into_iter().rev() {
                out.push(seg);
            }
            return out.to_string_lossy().into_owned();
        }
        cur = parent;
    }
    abs.to_string_lossy().into_owned()
}

pub fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(h), Some(l)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push((h << 4) | l);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn percent_encode_query(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX_UPPER[(b >> 4) as usize] as char);
            out.push(HEX_UPPER[(b & 0xf) as usize] as char);
        }
    }
    out
}

const HEX_LOWER: &[u8; 16] = b"0123456789abcdef";
const HEX_UPPER: &[u8; 16] = b"0123456789ABCDEF";

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

pub fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX_LOWER[(b >> 4) as usize] as char);
        out.push(HEX_LOWER[(b & 0xf) as usize] as char);
    }
    out
}

pub fn hex_decode(s: &str) -> Option<Vec<u8>> {
    let b = s.as_bytes();
    if !b.len().is_multiple_of(2) {
        return None;
    }
    let mut out = Vec::with_capacity(b.len() / 2);
    let mut i = 0;
    while i < b.len() {
        let hi = hex_val(b[i])?;
        let lo = hex_val(b[i + 1])?;
        out.push((hi << 4) | lo);
        i += 2;
    }
    Some(out)
}

pub fn file_uri_to_path(uri: &str) -> Option<String> {
    let rest = uri.strip_prefix("file://")?;
    let decoded = percent_decode(rest);
    if decoded.is_empty() {
        None
    } else {
        Some(decoded)
    }
}

pub fn which(bin: &str) -> bool {
    if bin.contains('/') {
        return is_executable_file(Path::new(bin));
    }
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    for dir in std::env::split_paths(&path_var) {
        if is_executable_file(&dir.join(bin)) {
            return true;
        }
    }
    false
}

fn is_executable_file(p: &Path) -> bool {
    let Ok(meta) = fs::metadata(p) else {
        return false;
    };
    meta.is_file() && (meta.permissions().mode() & 0o111) != 0
}

pub fn now_epoch_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// Howard Hinnant's days-from-civil algorithm (exact for all proleptic Gregorian dates).
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m = month as u64;
    let d = day as u64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + (doe as i64) - 719_468
}

/// Howard Hinnant's civil-from-days algorithm.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    (year, m as u32, d as u32)
}

/// Parse RFC3339 or SQLite/Go UTC timestamps into epoch seconds.
pub fn parse_iso_epoch(ts: Option<&str>) -> Option<f64> {
    let s = ts?.trim();
    if s.len() < 19 {
        return None;
    }
    let bytes = s.as_bytes();
    if bytes[4] != b'-' || bytes[7] != b'-' || (bytes[10] != b'T' && bytes[10] != b' ') {
        return None;
    }
    if bytes[13] != b':' || bytes[16] != b':' {
        return None;
    }
    let year: i64 = s[0..4].parse().ok()?;
    let month: u32 = s[5..7].parse().ok()?;
    let day: u32 = s[8..10].parse().ok()?;
    let hour: u32 = s[11..13].parse().ok()?;
    let min: u32 = s[14..16].parse().ok()?;
    let sec: u32 = s[17..19].parse().ok()?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || min > 59 || sec > 60 {
        return None;
    }

    let mut rest = &s[19..];
    let mut frac_secs = 0.0_f64;
    if let Some(after_dot) = rest.strip_prefix('.') {
        let digits_len = after_dot.bytes().take_while(|b| b.is_ascii_digit()).count();
        if digits_len > 0 {
            let frac_digits = &after_dot[..digits_len.min(9)];
            if let Ok(n) = frac_digits.parse::<u64>() {
                frac_secs = (n as f64) / 10_f64.powi(frac_digits.len() as i32);
            }
        }
        rest = &after_dot[digits_len..];
    }

    let mut tz_offset_secs: i64 = 0;
    let rest = rest.trim();
    if !rest.is_empty() && rest != "Z" && rest != "z" {
        let (sign, tz_body) = if let Some(r) = rest.strip_prefix('+') {
            (1_i64, r)
        } else {
            let r = rest.strip_prefix('-')?;
            (-1_i64, r)
        };
        let (tz_h, tz_m) = if let Some((h, m)) = tz_body.split_once(':') {
            (h.parse::<i64>().ok()?, m.parse::<i64>().ok()?)
        } else if tz_body.len() == 4 {
            (
                tz_body[0..2].parse::<i64>().ok()?,
                tz_body[2..4].parse::<i64>().ok()?,
            )
        } else if tz_body.len() == 2 {
            (tz_body.parse::<i64>().ok()?, 0)
        } else {
            return None;
        };
        tz_offset_secs = sign * (tz_h * 3600 + tz_m * 60);
    }

    let days = days_from_civil(year, month, day);
    let secs =
        days * 86_400 + (hour as i64) * 3600 + (min as i64) * 60 + (sec as i64) - tz_offset_secs;
    Some((secs as f64) + frac_secs)
}

pub fn iso_from_mtime(mtime_secs: f64) -> String {
    let whole = mtime_secs.floor() as i64;
    let days = whole.div_euclid(86_400);
    let rem = whole.rem_euclid(86_400) as u32;
    let (year, month, day) = civil_from_days(days);
    let hour = rem / 3600;
    let min = (rem % 3600) / 60;
    let sec = rem % 60;
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{min:02}:{sec:02}Z")
}

pub fn file_mtime_secs(path: &Path) -> Option<f64> {
    let meta = fs::metadata(path).ok()?;
    let sec = meta.mtime() as f64;
    let nsec = meta.mtime_nsec() as f64;
    Some(sec + nsec * 1e-9)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DbFileStat {
    pub mtime_ns: i64,
    pub size: u64,
    pub wal_mtime_ns: i64,
    pub wal_size: u64,
    /// SQLite header bytes 24..28 (`File change counter`), incremented on every commit
    /// even when file size and mtime remain unchanged.
    pub sqlite_change_counter: u32,
}

fn read_sqlite_change_counter(db_path: &Path) -> u32 {
    let Ok(mut fh) = File::open(db_path) else {
        return 0;
    };
    let mut hdr = [0u8; 28];
    if fh.read_exact(&mut hdr).is_ok() && &hdr[..16] == b"SQLite format 3\0" {
        u32::from_be_bytes([hdr[24], hdr[25], hdr[26], hdr[27]])
    } else {
        0
    }
}

pub fn stat_sqlite_db(db_path: &Path) -> Option<DbFileStat> {
    let meta = fs::metadata(db_path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let mtime_ns = meta
        .mtime()
        .saturating_mul(1_000_000_000)
        .saturating_add(meta.mtime_nsec());
    let size = meta.size();
    let wal_path = append_suffix(db_path, "-wal");
    let (wal_mtime_ns, wal_size) = match fs::metadata(&wal_path) {
        Ok(wm) if wm.is_file() && wm.size() > 0 => (
            wm.mtime()
                .saturating_mul(1_000_000_000)
                .saturating_add(wm.mtime_nsec()),
            wm.size(),
        ),
        _ => (0, 0),
    };
    let sqlite_change_counter = read_sqlite_change_counter(db_path);
    Some(DbFileStat {
        mtime_ns,
        size,
        wal_mtime_ns,
        wal_size,
        sqlite_change_counter,
    })
}

pub fn append_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut os = path.as_os_str().to_os_string();
    os.push(suffix);
    PathBuf::from(os)
}

pub fn is_path_recently_modified(path: &Path, window_s: f64) -> bool {
    if window_s <= 0.0 {
        return false;
    }
    let now = now_epoch_secs();
    let wal = append_suffix(path, "-wal");
    for (idx, candidate) in [path, wal.as_path()].iter().enumerate() {
        let Ok(meta) = fs::metadata(candidate) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        if idx == 1 && meta.size() == 0 {
            continue;
        }
        let mtime = (meta.mtime() as f64) + (meta.mtime_nsec() as f64) * 1e-9;
        if (now - mtime) < window_s {
            return true;
        }
    }
    false
}

pub fn preserve_db_mtime(src_db: &Path, dst_db: &Path) {
    let Ok(st) = fs::metadata(src_db) else {
        return;
    };
    set_path_times_ns(
        dst_db,
        st.atime(),
        st.atime_nsec(),
        st.mtime(),
        st.mtime_nsec(),
    );
}

pub fn set_path_times_ns(path: &Path, atime_s: i64, atime_ns: i64, mtime_s: i64, mtime_ns: i64) {
    let Ok(c_path) = CString::new(path.as_os_str().as_bytes()) else {
        return;
    };
    let times = [
        libc::timespec {
            tv_sec: atime_s,
            tv_nsec: atime_ns,
        },
        libc::timespec {
            tv_sec: mtime_s,
            tv_nsec: mtime_ns,
        },
    ];
    unsafe {
        libc::utimensat(libc::AT_FDCWD, c_path.as_ptr(), times.as_ptr(), 0);
    }
}

pub fn is_symlink(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
}

pub fn atomic_write_file(path: &Path, bytes: &[u8], mode: u32) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create dir {}: {e}", parent.display()))?;
    }
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_string());
    let tmp = path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(format!(".{file_name}.tmp.{}", std::process::id()));

    let write_res = (|| -> Result<(), String> {
        let mut fh = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(mode)
            .open(&tmp)
            .map_err(|e| format!("open temp {}: {e}", tmp.display()))?;
        fh.write_all(bytes)
            .map_err(|e| format!("write temp {}: {e}", tmp.display()))?;
        fh.flush()
            .map_err(|e| format!("flush temp {}: {e}", tmp.display()))?;
        drop(fh);
        let _ = fs::set_permissions(&tmp, fs::Permissions::from_mode(mode));
        fs::rename(&tmp, path)
            .map_err(|e| format!("rename {} -> {}: {e}", tmp.display(), path.display()))?;
        Ok(())
    })();

    if write_res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    write_res
}

pub struct FileLock {
    file: File,
}

impl FileLock {
    pub fn acquire(lock_path: &Path, shared: bool, timeout_secs: f64) -> Result<Self, String> {
        if let Some(parent) = lock_path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("create lock dir {}: {e}", parent.display()))?;
        }
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(lock_path)
            .map_err(|e| format!("open lock {}: {e}", lock_path.display()))?;
        let fd = file.as_raw_fd();
        unsafe {
            libc::fchmod(fd, 0o600);
        }
        let op = if shared {
            libc::LOCK_SH | libc::LOCK_NB
        } else {
            libc::LOCK_EX | libc::LOCK_NB
        };
        let deadline = Instant::now() + Duration::from_secs_f64(timeout_secs.max(0.1));
        loop {
            let rc = unsafe { libc::flock(fd, op) };
            if rc == 0 {
                return Ok(Self { file });
            }
            let err = std::io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::EWOULDBLOCK)
                || err.raw_os_error() == Some(libc::EAGAIN)
                || err.raw_os_error() == Some(libc::EINTR)
            {
                if Instant::now() >= deadline {
                    return Err(format!(
                        "Timed out after {timeout_secs:.0}s waiting for another `agent-chat-sync` run (lock: {}).",
                        lock_path.display()
                    ));
                }
                std::thread::sleep(Duration::from_millis(100));
                continue;
            }
            return Err(format!("flock {}: {err}", lock_path.display()));
        }
    }
}

impl Drop for FileLock {
    fn drop(&mut self) {
        unsafe {
            libc::flock(self.file.as_raw_fd(), libc::LOCK_UN);
        }
    }
}

pub fn open_sqlite_ro(path: &Path) -> Result<Connection, rusqlite::Error> {
    let con = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    con.busy_timeout(Duration::from_secs(5))?;
    Ok(con)
}

pub fn open_sqlite_rw(path: &Path, timeout_secs: u64) -> Result<Connection, rusqlite::Error> {
    let con = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    con.busy_timeout(Duration::from_secs(timeout_secs))?;
    Ok(con)
}

pub fn sqlite_backup_conn(src: &Connection, dst: &mut Connection) -> Result<(), String> {
    let backup = Backup::new(src, dst).map_err(|e| format!("sqlite backup init: {e}"))?;
    backup
        .run_to_completion(256, Duration::from_millis(5), None)
        .map_err(|e| format!("sqlite backup run: {e}"))?;
    Ok(())
}

/// Copy a SQLite database safely: in-place via SQLite backup if `dst_db` exists, atomic replace if new.
pub fn sqlite_backup_copy(src_db: &Path, dst_db: &Path) -> Result<(), String> {
    if let Some(parent) = dst_db.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create dir {}: {e}", parent.display()))?;
    }
    if dst_db.exists() && !is_symlink(dst_db) {
        let src_con =
            open_sqlite_ro(src_db).map_err(|e| format!("open src {}: {e}", src_db.display()))?;
        let mut dst_con = open_sqlite_rw(dst_db, 10)
            .map_err(|e| format!("open dst {}: {e}", dst_db.display()))?;
        sqlite_backup_conn(&src_con, &mut dst_con)?;
        let _ = dst_con.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)");
        drop(dst_con);
        drop(src_con);
        let _ = fs::set_permissions(dst_db, fs::Permissions::from_mode(0o600));
        preserve_db_mtime(src_db, dst_db);
        return Ok(());
    }

    let file_name = dst_db
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "db".to_string());
    let tmp_db = dst_db
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(format!(".{file_name}.tmp.{}", std::process::id()));

    let res = (|| -> Result<(), String> {
        let src_con =
            open_sqlite_ro(src_db).map_err(|e| format!("open src {}: {e}", src_db.display()))?;
        let mut tmp_con = open_sqlite_rw(&tmp_db, 10)
            .map_err(|e| format!("open tmp {}: {e}", tmp_db.display()))?;
        sqlite_backup_conn(&src_con, &mut tmp_con)?;
        drop(tmp_con);
        drop(src_con);
        let _ = fs::set_permissions(&tmp_db, fs::Permissions::from_mode(0o600));
        fs::rename(&tmp_db, dst_db)
            .map_err(|e| format!("rename {} -> {}: {e}", tmp_db.display(), dst_db.display()))?;
        preserve_db_mtime(src_db, dst_db);
        Ok(())
    })();

    if res.is_err() {
        let _ = fs::remove_file(&tmp_db);
    }
    res
}

/// Update SHA-256 hasher with a SQLite value matching Python's `str(col).encode('utf-8') + b'\x00'`
/// (or raw bytes for BLOB) so existing watermarks match byte-for-byte.
pub fn hash_sqlite_value(hasher: &mut Sha256, val: ValueRef<'_>) {
    match val {
        ValueRef::Null => hasher.update(b"None"),
        ValueRef::Integer(i) => hasher.update(i.to_string().as_bytes()),
        ValueRef::Real(f) => {
            if f.fract() == 0.0 && f.is_finite() {
                hasher.update(format!("{f:.1}").as_bytes());
            } else {
                hasher.update(f.to_string().as_bytes());
            }
        }
        ValueRef::Text(bytes) => hasher.update(bytes),
        ValueRef::Blob(bytes) => hasher.update(bytes),
    }
    hasher.update(b"\x00");
}

pub fn summarize_one_line(text: &str, max_len: usize) -> String {
    let mut collapsed = String::new();
    for word in text.split_whitespace() {
        if !collapsed.is_empty() {
            collapsed.push(' ');
        }
        collapsed.push_str(word);
    }
    if collapsed.chars().count() <= max_len {
        return collapsed;
    }
    let keep = max_len.saturating_sub(3);
    let prefix: String = collapsed.chars().take(keep).collect();
    format!("{}...", prefix.trim_end())
}

fn strip_xml_block(mut text: String, open_tag: &str, close_tag: &str) -> String {
    while let Some(start) = text.find(open_tag) {
        let search_from = start + open_tag.len();
        let Some(rel_end) = text[search_from..].find(close_tag) else {
            break;
        };
        let end = search_from + rel_end + close_tag.len();
        text.replace_range(start..end, "");
    }
    text
}

fn extract_xml_inner(text: &str, open_tag: &str, close_tag: &str) -> Option<String> {
    let start = text.find(open_tag)?;
    let body_start = start + open_tag.len();
    let rel_end = text[body_start..].find(close_tag)?;
    Some(text[body_start..body_start + rel_end].trim().to_string())
}

fn strip_t3_wrapper_blocks(mut text: String) -> String {
    // Strip <t3_code_*>...</t3_code_*>, <runtime_info>...</runtime_info>, <pull_request_linking>...</pull_request_linking>
    text = strip_xml_block(text, "<runtime_info>", "</runtime_info>");
    text = strip_xml_block(text, "<pull_request_linking>", "</pull_request_linking>");
    while let Some(start) = text.find("<t3_code_") {
        let rest = &text[start + 1..];
        let Some(gt) = rest.find('>') else {
            break;
        };
        let tag_name = &rest[..gt];
        if !tag_name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        {
            break;
        }
        let close = format!("</{tag_name}>");
        let after_open = start + 1 + gt + 1;
        let Some(rel_end) = text[after_open..].find(&close) else {
            break;
        };
        let end = after_open + rel_end + close.len();
        text.replace_range(start..end, "");
    }
    text
}

pub fn clean_antigravity_user_text(text: &str) -> String {
    let mut cleaned = strip_xml_block(
        text.to_string(),
        "<ADDITIONAL_METADATA>",
        "</ADDITIONAL_METADATA>",
    );
    cleaned = strip_xml_block(cleaned, "<USER_SETTINGS_CHANGE>", "</USER_SETTINGS_CHANGE>");
    if let Some(inner) = extract_xml_inner(&cleaned, "<USER_REQUEST>", "</USER_REQUEST>") {
        cleaned = inner;
    }
    if let Some(inner) = extract_xml_inner(&cleaned, "<user_request>", "</user_request>") {
        return inner;
    }
    strip_t3_wrapper_blocks(cleaned).trim().to_string()
}

pub fn clean_cursor_user_text(text: &str) -> String {
    let mut cleaned = strip_xml_block(text.to_string(), "<timestamp>", "</timestamp>");
    if let Some(inner) = extract_xml_inner(&cleaned, "<user_query>", "</user_query>") {
        cleaned = inner;
    }
    if let Some(inner) = extract_xml_inner(&cleaned, "<user_request>", "</user_request>") {
        return inner;
    }
    strip_t3_wrapper_blocks(cleaned).trim().to_string()
}

pub fn extract_folder_uris(val: &Value) -> Vec<String> {
    let mut out = Vec::new();
    match val {
        Value::Object(map) => {
            for (k, v) in map {
                if k == "folderUri"
                    && let Some(s) = v.as_str()
                    && s.starts_with("file://")
                {
                    out.push(s.to_string());
                } else {
                    out.extend(extract_folder_uris(v));
                }
            }
        }
        Value::Array(arr) => {
            for item in arr {
                out.extend(extract_folder_uris(item));
            }
        }
        _ => {}
    }
    out
}

pub fn extract_text_blocks(content: Option<&Value>) -> String {
    let Some(val) = content else {
        return String::new();
    };
    match val {
        Value::String(s) => s.trim().to_string(),
        Value::Array(arr) => {
            let mut parts = Vec::new();
            for item in arr {
                if let Some(s) = item.as_str() {
                    parts.push(s.to_string());
                } else if let Some(obj) = item.as_object() {
                    let txt = obj
                        .get("text")
                        .or_else(|| obj.get("content"))
                        .and_then(|v| v.as_str());
                    if let Some(t) = txt {
                        let trimmed = t.trim();
                        if !trimmed.is_empty() {
                            parts.push(trimmed.to_string());
                        }
                    }
                }
            }
            parts.join("\n").trim().to_string()
        }
        _ => String::new(),
    }
}

/// Return index of the unique strict prefix superset item (all shorter sequences are exact prefixes of it), or None.
pub fn find_unique_prefix_superset<T>(items: &[(T, Vec<String>)]) -> Option<usize> {
    if items.is_empty() {
        return None;
    }
    let max_len = items.iter().map(|(_, seq)| seq.len()).max().unwrap_or(0);
    if max_len == 0 {
        return None;
    }
    let longest: Vec<usize> = items
        .iter()
        .enumerate()
        .filter(|(_, (_, seq))| seq.len() == max_len)
        .map(|(i, _)| i)
        .collect();
    // Require at least one strictly shorter copy so differing equal-length copies are not resolved arbitrarily.
    if longest.len() == items.len() {
        return None;
    }
    let ref_seq = &items[longest[0]].1;
    if longest[1..].iter().any(|&i| &items[i].1 != ref_seq) {
        return None;
    }
    for (_, seq) in items {
        if &ref_seq[..seq.len()] != seq.as_slice() {
            return None;
        }
    }
    Some(longest[0])
}

pub fn truncate_chars(s: &str, max_chars: usize) -> String {
    s.chars().take(max_chars).collect()
}

/// Run a pure mapping function across items in parallel using a bounded thread pool
/// (zero external dependencies via `std::thread::scope`).
pub fn parallel_map<T, R, F>(items: Vec<T>, f: F) -> Vec<R>
where
    T: Send,
    R: Send,
    F: Fn(T) -> R + Sync,
{
    let total = items.len();
    if total <= 1 {
        return items.into_iter().map(f).collect();
    }
    let workers = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .min(total)
        .min(8);
    if workers <= 1 {
        return items.into_iter().map(f).collect();
    }

    let queue = Mutex::new(items.into_iter().enumerate());
    let results: Mutex<Vec<(usize, R)>> = Mutex::new(Vec::with_capacity(total));

    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    let next = {
                        let mut guard = queue.lock().unwrap();
                        guard.next()
                    };
                    let Some((idx, item)) = next else {
                        break;
                    };
                    let out = f(item);
                    results.lock().unwrap().push((idx, out));
                }
            });
        }
    });

    let mut collected = results.into_inner().unwrap();
    collected.sort_by_key(|(idx, _)| *idx);
    collected.into_iter().map(|(_, r)| r).collect()
}
