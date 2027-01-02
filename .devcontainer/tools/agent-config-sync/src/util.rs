use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fs;
use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

pub fn next_temp_suffix() -> String {
    let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    format!("{}.{}", std::process::id(), seq)
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

pub fn hash_directory(dir: &Path) -> Result<String, String> {
    if !dir.is_dir() {
        return Err(format!("Expected directory for hashing: {}", dir.display()));
    }
    let mut files = Vec::new();
    collect_files_sorted(dir, dir, &mut files)?;
    files.sort();
    let mut hasher = Sha256::new();
    for rel in files {
        hasher.update(rel.as_bytes());
        hasher.update([0u8]);
        let full = dir.join(&rel);
        let bytes = fs::read(&full)
            .map_err(|err| format!("Failed to read {} for hashing: {err}", full.display()))?;
        hasher.update(&bytes);
        hasher.update([0u8]);
    }
    let digest = hasher.finalize();
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    Ok(out)
}

fn collect_files_sorted(root: &Path, current: &Path, out: &mut Vec<String>) -> Result<(), String> {
    let mut entries: Vec<PathBuf> = fs::read_dir(current)
        .map_err(|err| format!("Failed to read directory {}: {err}", current.display()))?
        .filter_map(|e| e.ok().map(|entry| entry.path()))
        .collect();
    entries.sort();
    for path in entries {
        let meta = fs::symlink_metadata(&path)
            .map_err(|err| format!("Failed to stat {}: {err}", path.display()))?;
        if meta.file_type().is_symlink() {
            continue;
        }
        if meta.is_dir() {
            collect_files_sorted(root, &path, out)?;
        } else if meta.is_file() {
            let rel = path
                .strip_prefix(root)
                .map_err(|err| format!("Failed to compute relative path: {err}"))?
                .to_string_lossy()
                .replace('\\', "/");
            out.push(rel);
        }
    }
    Ok(())
}

pub fn is_symlink(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false)
}

pub fn ensure_safe_dir(path: &Path) -> Result<(), String> {
    if is_symlink(path) {
        return Err(format!(
            "Refusing to operate through symlinked directory: {}",
            path.display()
        ));
    }
    fs::create_dir_all(path)
        .map_err(|err| format!("Failed to create directory {}: {err}", path.display()))
}

pub fn atomic_write_text(path: &Path, content: &str, mode: u32) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| format!("Path has no parent directory: {}", path.display()))?;
    ensure_safe_dir(parent)?;
    if is_symlink(path) {
        return Err(format!("Refusing to overwrite symlink: {}", path.display()));
    }
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("tmpfile");
    let tmp_path = parent.join(format!(".{file_name}.tmp.{}", next_temp_suffix()));
    let write_res = (|| -> Result<(), String> {
        let mut file = fs::File::create(&tmp_path)
            .map_err(|err| format!("Failed to create {}: {err}", tmp_path.display()))?;
        file.write_all(content.as_bytes())
            .map_err(|err| format!("Failed to write {}: {err}", tmp_path.display()))?;
        file.sync_all()
            .map_err(|err| format!("Failed to sync {}: {err}", tmp_path.display()))?;
        fs::set_permissions(&tmp_path, fs::Permissions::from_mode(mode))
            .map_err(|err| format!("Failed to chmod {}: {err}", tmp_path.display()))?;
        fs::rename(&tmp_path, path).map_err(|err| {
            format!(
                "Failed to rename {} to {}: {err}",
                tmp_path.display(),
                path.display()
            )
        })?;
        Ok(())
    })();
    if write_res.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    write_res
}

pub fn atomic_write_json<T: Serialize>(path: &Path, value: &T, mode: u32) -> Result<(), String> {
    let mut serialized = serde_json::to_string_pretty(value)
        .map_err(|err| format!("Failed to serialize JSON for {}: {err}", path.display()))?;
    serialized.push('\n');
    atomic_write_text(path, &serialized, mode)
}

pub fn remove_path_if_exists(path: &Path) -> Result<(), String> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(err) => return Err(format!("Failed to stat {}: {err}", path.display())),
    };
    if meta.file_type().is_symlink() || meta.is_file() {
        fs::remove_file(path)
            .map_err(|err| format!("Failed to remove file {}: {err}", path.display()))?;
    } else if meta.is_dir() {
        fs::remove_dir_all(path)
            .map_err(|err| format!("Failed to remove directory {}: {err}", path.display()))?;
    }
    Ok(())
}

pub fn copy_directory_replacing(
    src: &Path,
    dest: &Path,
    exclude_top_level: &BTreeSet<&str>,
) -> Result<(), String> {
    if is_symlink(dest) {
        return Err(format!(
            "Refusing to overwrite symlinked directory: {}",
            dest.display()
        ));
    }
    let parent = dest
        .parent()
        .ok_or_else(|| format!("Destination has no parent directory: {}", dest.display()))?;
    ensure_safe_dir(parent)?;
    let dest_name = dest.file_name().and_then(|n| n.to_str()).unwrap_or("dir");
    let suffix = next_temp_suffix();
    let tmp_dir = parent.join(format!(".{dest_name}.tmp.{suffix}"));
    ensure_safe_dir(&tmp_dir)?;

    let copy_res = copy_dir_contents_recursive(src, &tmp_dir, true, exclude_top_level);
    if let Err(err) = copy_res {
        let _ = fs::remove_dir_all(&tmp_dir);
        return Err(err);
    }

    let backup_dir = if dest.exists() {
        let backup = parent.join(format!(".{dest_name}.old.{suffix}"));
        if backup.exists() {
            let _ = fs::remove_dir_all(&backup);
        }
        fs::rename(dest, &backup).map_err(|err| {
            let _ = fs::remove_dir_all(&tmp_dir);
            format!("Failed to stage backup for {}: {err}", dest.display())
        })?;
        Some(backup)
    } else {
        None
    };

    if let Err(err) = fs::rename(&tmp_dir, dest) {
        if let Some(ref backup) = backup_dir {
            let _ = fs::rename(backup, dest);
        }
        let _ = fs::remove_dir_all(&tmp_dir);
        return Err(format!(
            "Failed to swap {} into place: {err}",
            dest.display()
        ));
    }

    if let Some(backup) = backup_dir {
        let _ = fs::remove_dir_all(&backup);
    }
    Ok(())
}

fn copy_dir_contents_recursive(
    src: &Path,
    dest: &Path,
    is_top_level: bool,
    exclude_top_level: &BTreeSet<&str>,
) -> Result<(), String> {
    let mut entries: Vec<PathBuf> = fs::read_dir(src)
        .map_err(|err| format!("Failed to read {}: {err}", src.display()))?
        .filter_map(|e| e.ok().map(|entry| entry.path()))
        .collect();
    entries.sort();

    for entry in entries {
        let name = entry
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| format!("Non-UTF-8 path entry: {}", entry.display()))?;
        if is_top_level && exclude_top_level.contains(name) {
            continue;
        }
        let meta = fs::symlink_metadata(&entry)
            .map_err(|err| format!("Failed to stat {}: {err}", entry.display()))?;
        if meta.file_type().is_symlink() {
            continue;
        }
        let dst_entry = dest.join(name);
        if meta.is_dir() {
            ensure_safe_dir(&dst_entry)?;
            copy_dir_contents_recursive(&entry, &dst_entry, false, exclude_top_level)?;
        } else if meta.is_file() {
            fs::copy(&entry, &dst_entry).map_err(|err| {
                format!(
                    "Failed to copy {} to {}: {err}",
                    entry.display(),
                    dst_entry.display()
                )
            })?;
            let mode = meta.permissions().mode() & 0o777;
            let _ = fs::set_permissions(&dst_entry, fs::Permissions::from_mode(mode));
        }
    }
    Ok(())
}

pub fn strip_jsonc_comments(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len());
    let mut idx = 0;
    let mut in_string = false;
    let mut escaped = false;

    while idx < chars.len() {
        let ch = chars[idx];
        if in_string {
            out.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            idx += 1;
            continue;
        }

        if ch == '"' {
            in_string = true;
            out.push(ch);
            idx += 1;
            continue;
        }

        if ch == '/' && idx + 1 < chars.len() && chars[idx + 1] == '/' {
            idx += 2;
            while idx < chars.len() && chars[idx] != '\n' {
                idx += 1;
            }
            continue;
        }

        if ch == '/' && idx + 1 < chars.len() && chars[idx + 1] == '*' {
            idx += 2;
            while idx + 1 < chars.len() && !(chars[idx] == '*' && chars[idx + 1] == '/') {
                if chars[idx] == '\n' {
                    out.push('\n');
                }
                idx += 1;
            }
            idx = (idx + 2).min(chars.len());
            continue;
        }

        out.push(ch);
        idx += 1;
    }

    strip_trailing_commas(&out)
}

fn strip_trailing_commas(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len());
    let mut idx = 0;
    let mut in_string = false;
    let mut escaped = false;

    while idx < chars.len() {
        let ch = chars[idx];
        if in_string {
            out.push(ch);
            if escaped {
                escaped = false;
            } else if ch == '\\' {
                escaped = true;
            } else if ch == '"' {
                in_string = false;
            }
            idx += 1;
            continue;
        }
        if ch == '"' {
            in_string = true;
            out.push(ch);
            idx += 1;
            continue;
        }
        if ch == ',' {
            let mut look = idx + 1;
            while look < chars.len() && chars[look].is_whitespace() {
                look += 1;
            }
            if look < chars.len() && (chars[look] == '}' || chars[look] == ']') {
                idx += 1;
                continue;
            }
        }
        out.push(ch);
        idx += 1;
    }
    out
}

pub fn load_json_object_if_present(
    path: &Path,
) -> Result<Option<serde_json::Map<String, Value>>, String> {
    if is_symlink(path) {
        return Err(format!(
            "Refusing to read symlinked JSON file: {}",
            path.display()
        ));
    }
    if !path.is_file() {
        return Ok(None);
    }
    let raw = fs::read_to_string(path)
        .map_err(|err| format!("Failed to read {}: {err}", path.display()))?;
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(Some(serde_json::Map::new()));
    }
    let parsed: Value = serde_json::from_str(trimmed)
        .or_else(|_| serde_json::from_str(&strip_jsonc_comments(trimmed)))
        .map_err(|err| format!("Failed to parse JSON in {}: {err}", path.display()))?;
    match parsed {
        Value::Object(map) => Ok(Some(map)),
        _ => Err(format!(
            "Expected top-level JSON object in {}",
            path.display()
        )),
    }
}

pub fn validate_safe_relative_name(name: &str, label: &str) -> Result<(), String> {
    if name.is_empty() || name == "." || name == ".." || name.contains('/') || name.contains('\\') {
        return Err(format!("Invalid {label} name: {name:?}"));
    }
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return Err(format!("Empty {label} name"));
    };
    if !first.is_ascii_alphanumeric() {
        return Err(format!(
            "Invalid {label} name {name:?}: must start with ASCII letter or digit"
        ));
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')) {
        return Err(format!(
            "Invalid {label} name {name:?}: contains unsupported characters"
        ));
    }
    Ok(())
}

pub fn is_valid_package_name(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_lowercase()
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

pub fn sanitize_package_name(raw: &str) -> String {
    let mut out = String::new();
    for ch in raw.chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_lowercase() || lower.is_ascii_digit() {
            out.push(lower);
        } else if !out.ends_with('_') && !out.is_empty() {
            out.push('_');
        }
    }
    let trimmed = out.trim_matches('_').to_string();
    if trimmed.is_empty() {
        "local_item".to_string()
    } else if !trimmed.chars().next().unwrap().is_ascii_lowercase() {
        format!("local_{trimmed}")
    } else {
        trimmed
    }
}

pub fn is_valid_namespace(ns: &str) -> bool {
    if ns.is_empty() {
        return false;
    }
    ns.split('-').all(|seg| {
        !seg.is_empty()
            && seg
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
    })
}

pub fn is_within_root(target: &Path, root_real: &Path) -> bool {
    if !target.exists() {
        return false;
    }
    match fs::canonicalize(target) {
        Ok(resolved) => resolved.starts_with(root_real),
        Err(_) => false,
    }
}

pub fn normalize_posix_path(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    let is_abs = path.starts_with('/');
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                if let Some(last) = parts.last() {
                    if *last != ".." {
                        parts.pop();
                    } else if !is_abs {
                        parts.push("..");
                    }
                } else if !is_abs {
                    parts.push("..");
                }
            }
            other => parts.push(other),
        }
    }
    let joined = parts.join("/");
    if is_abs {
        format!("/{joined}")
    } else if joined.is_empty() {
        ".".to_string()
    } else {
        joined
    }
}

pub fn posix_relpath(target: &str, from_dir: &str) -> String {
    let target_norm = normalize_posix_path(target);
    let from_norm = normalize_posix_path(from_dir);
    let target_parts: Vec<&str> = if target_norm == "." {
        Vec::new()
    } else {
        target_norm.split('/').collect()
    };
    let from_parts: Vec<&str> = if from_norm == "." {
        Vec::new()
    } else {
        from_norm.split('/').collect()
    };
    let mut common = 0;
    while common < target_parts.len()
        && common < from_parts.len()
        && target_parts[common] == from_parts[common]
    {
        common += 1;
    }
    let mut rel = vec![".."; from_parts.len() - common];
    for part in &target_parts[common..] {
        rel.push(*part);
    }
    if rel.is_empty() {
        ".".to_string()
    } else {
        rel.join("/")
    }
}

pub fn clean_path_components(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

pub fn managed_section_markers(section_id: &str) -> (String, String) {
    (
        format!("<!-- super_projects:managed:{section_id}:start -->"),
        format!("<!-- super_projects:managed:{section_id}:end -->"),
    )
}

pub fn upsert_managed_markdown_section(
    path: &Path,
    section_id: &str,
    body: &str,
) -> Result<(), String> {
    let (start_marker, end_marker) = managed_section_markers(section_id);
    let existing = if path.is_file() {
        if is_symlink(path) {
            return Err(format!(
                "Refusing to modify symlinked file: {}",
                path.display()
            ));
        }
        fs::read_to_string(path)
            .map_err(|err| format!("Failed to read {}: {err}", path.display()))?
    } else {
        String::new()
    };

    let block = format!("{start_marker}\n{}\n{end_marker}", body.trim_end());
    let updated = if let Some(start_idx) = existing.find(&start_marker) {
        if let Some(rel_end) = existing[start_idx..].find(&end_marker) {
            let end_idx = start_idx + rel_end + end_marker.len();
            format!(
                "{}{}{}",
                &existing[..start_idx],
                block,
                &existing[end_idx..]
            )
        } else {
            format!("{}\n\n{}\n", existing.trim_end(), block)
        }
    } else if existing.trim().is_empty() {
        format!("{block}\n")
    } else {
        format!("{}\n\n{}\n", existing.trim_end(), block)
    };

    atomic_write_text(path, &updated, 0o644)
}

pub fn remove_managed_markdown_section(path: &Path, section_id: &str) -> Result<(), String> {
    if !path.is_file() || is_symlink(path) {
        return Ok(());
    }
    let (start_marker, end_marker) = managed_section_markers(section_id);
    let existing = fs::read_to_string(path)
        .map_err(|err| format!("Failed to read {}: {err}", path.display()))?;
    let Some(start_idx) = existing.find(&start_marker) else {
        return Ok(());
    };
    let Some(rel_end) = existing[start_idx..].find(&end_marker) else {
        return Ok(());
    };
    let end_idx = start_idx + rel_end + end_marker.len();
    let before = existing[..start_idx].trim_end();
    let after = existing[end_idx..].trim_start();
    let remaining = match (before.is_empty(), after.is_empty()) {
        (true, true) => String::new(),
        (false, true) => format!("{before}\n"),
        (true, false) => format!("{after}\n"),
        (false, false) => format!("{before}\n\n{after}\n"),
    };
    if remaining.is_empty() {
        remove_path_if_exists(path)
    } else {
        atomic_write_text(path, &remaining, 0o644)
    }
}
