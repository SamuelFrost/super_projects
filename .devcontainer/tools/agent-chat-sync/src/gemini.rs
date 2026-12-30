use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::cli::default_home;
use crate::grok::{compute_canonical_turns_sha256, normalize_turn_text};
use crate::hub_db::{HubCanonicalTurn, SyncProvenance};
use crate::util::{
    abspath_lossy, atomic_write_file, file_mtime_secs, hex_encode, is_path_recently_modified,
    iso_from_mtime, now_epoch_secs, parse_iso_epoch, summarize_one_line,
};

#[derive(Debug, Clone)]
pub struct GeminiSessionRecord {
    pub session_id: String,
    pub file_path: PathBuf,
    pub cwd: String,
    pub title: String,
    pub title_is_explicit: bool,
    pub created_at: String,
    pub updated_at: String,
    pub updated_epoch: f64,
    pub turns: Vec<HubCanonicalTurn>,
    pub canonical_sha256: String,
    pub native_sha256: String,
    pub is_active: bool,
    pub is_subagent: bool,
    pub provenance: Option<SyncProvenance>,
}

#[derive(Debug, Clone)]
pub struct GeminiWriteSpec<'a> {
    pub session_id: &'a str,
    pub cwd: &'a str,
    pub title: &'a str,
    pub created_at: &'a str,
    pub updated_at: &'a str,
    pub turns: &'a [HubCanonicalTurn],
    pub provenance: Option<&'a SyncProvenance>,
}

#[derive(Debug, Clone)]
pub struct GeminiWriteResult {
    pub file_path: PathBuf,
    pub native_sha256: String,
}

pub fn default_gemini_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("AGENT_CHAT_SYNC_GEMINI_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(dir);
    }
    if let Some(home) = std::env::var_os("GEMINI_CLI_HOME").filter(|v| !v.is_empty()) {
        let p = PathBuf::from(home);
        if p.file_name().and_then(|n| n.to_str()) == Some(".gemini") {
            return p;
        }
        return p.join(".gemini");
    }
    default_home().join(".gemini")
}

pub fn gemini_project_hash(project_root: &str) -> String {
    let abs = abspath_lossy(project_root);
    let mut h = Sha256::new();
    h.update(abs.as_bytes());
    hex_encode(&h.finalize())
}

fn sha256_bytes(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    hex_encode(&h.finalize())
}

fn extract_gemini_content_text(val: Option<&Value>) -> String {
    let Some(v) = val else {
        return String::new();
    };
    match v {
        Value::String(s) => s.clone(),
        Value::Array(arr) => {
            let mut parts = Vec::new();
            for item in arr {
                if let Some(s) = item.as_str() {
                    if !s.trim().is_empty() {
                        parts.push(s.trim().to_string());
                    }
                } else if let Some(obj) = item.as_object()
                    && let Some(t) = obj.get("text").and_then(Value::as_str)
                    && !t.trim().is_empty()
                {
                    parts.push(t.trim().to_string());
                }
            }
            parts.join("\n")
        }
        Value::Object(obj) => obj
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        _ => String::new(),
    }
}

fn load_gemini_projects_registry(gemini_dir: &Path) -> BTreeMap<String, String> {
    let mut path_to_slug = BTreeMap::new();
    let reg_path = gemini_dir.join("projects.json");
    if let Ok(text) = fs::read_to_string(&reg_path)
        && let Ok(val) = serde_json::from_str::<Value>(&text)
        && let Some(projs) = val.get("projects").and_then(Value::as_object)
    {
        for (p, slug_v) in projs {
            if let Some(slug) = slug_v.as_str()
                && !p.is_empty()
                && !slug.is_empty()
            {
                path_to_slug.insert(p.clone(), slug.to_string());
            }
        }
    }
    path_to_slug
}

fn slugify_project_basename(project_root: &str) -> String {
    let base = Path::new(project_root)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("project");
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in base.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "project".to_string()
    } else {
        trimmed
    }
}

/// Resolve or register a project's slug under `<gemini_dir>/projects.json` and
/// `<gemini_dir>/tmp/<slug>/.project_root`, matching Gemini CLI's `ProjectRegistry`.
fn ensure_gemini_project_slug(gemini_dir: &Path, project_root: &str) -> Result<String, String> {
    let abs = abspath_lossy(project_root);
    let mut path_to_slug = load_gemini_projects_registry(gemini_dir);
    let tmp_dir = gemini_dir.join("tmp");

    if let Some(existing_slug) = path_to_slug.get(&abs).cloned() {
        let marker = tmp_dir.join(&existing_slug).join(".project_root");
        let conflict = fs::read_to_string(&marker)
            .ok()
            .is_some_and(|owner| abspath_lossy(owner.trim()) != abs);
        if !conflict {
            fs::create_dir_all(tmp_dir.join(&existing_slug))
                .map_err(|e| format!("create gemini tmp slug dir: {e}"))?;
            if !marker.is_file() {
                let _ = atomic_write_file(&marker, abs.as_bytes(), 0o600);
            }
            return Ok(existing_slug);
        }
    }

    // Check if an existing tmp/<slug>/.project_root already points to `abs`.
    if let Ok(entries) = fs::read_dir(&tmp_dir) {
        let mut dirs: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        dirs.sort();
        for d in dirs {
            if !d.is_dir() {
                continue;
            }
            let marker = d.join(".project_root");
            if let Ok(owner) = fs::read_to_string(&marker)
                && abspath_lossy(owner.trim()) == abs
                && let Some(slug) = d.file_name().and_then(|n| n.to_str())
            {
                path_to_slug.insert(abs.clone(), slug.to_string());
                save_gemini_projects_registry(gemini_dir, &path_to_slug)?;
                return Ok(slug.to_string());
            }
        }
    }

    // Pick a clean non-colliding slug.
    let base_slug = slugify_project_basename(&abs);
    let used_slugs: HashMap<String, String> = path_to_slug
        .iter()
        .map(|(p, s)| (s.clone(), p.clone()))
        .collect();
    let mut slug = base_slug.clone();
    let mut suffix = 2usize;
    loop {
        let owned_by_other = used_slugs.get(&slug).is_some_and(|owner| owner != &abs)
            || fs::read_to_string(tmp_dir.join(&slug).join(".project_root"))
                .ok()
                .is_some_and(|owner| abspath_lossy(owner.trim()) != abs);
        if !owned_by_other {
            break;
        }
        slug = format!("{base_slug}-{suffix}");
        suffix += 1;
    }

    let slug_dir = tmp_dir.join(&slug);
    fs::create_dir_all(&slug_dir)
        .map_err(|e| format!("create gemini slug dir {}: {e}", slug_dir.display()))?;
    atomic_write_file(&slug_dir.join(".project_root"), abs.as_bytes(), 0o600)?;
    path_to_slug.insert(abs, slug.clone());
    save_gemini_projects_registry(gemini_dir, &path_to_slug)?;
    Ok(slug)
}

fn save_gemini_projects_registry(
    gemini_dir: &Path,
    path_to_slug: &BTreeMap<String, String>,
) -> Result<(), String> {
    let mut proj_map = Map::new();
    for (p, s) in path_to_slug {
        proj_map.insert(p.clone(), Value::String(s.clone()));
    }
    let payload = json!({ "projects": Value::Object(proj_map) });
    let mut bytes = serde_json::to_string_pretty(&payload)
        .map_err(|e| format!("serialize gemini projects.json: {e}"))?
        .into_bytes();
    bytes.push(b'\n');
    atomic_write_file(&gemini_dir.join("projects.json"), &bytes, 0o600)
}

fn parse_gemini_session_file(
    file_path: &Path,
    default_cwd: &str,
    recent_write_window_s: f64,
) -> Option<GeminiSessionRecord> {
    let raw_bytes = fs::read(file_path).ok()?;
    let native_sha256 = sha256_bytes(&raw_bytes);
    let text = String::from_utf8_lossy(&raw_bytes);

    let mut session_id = String::new();
    let mut created_at = String::new();
    let mut updated_at = String::new();
    let mut summary_title = String::new();
    let mut kind = String::new();
    let mut cwd = default_cwd.to_string();
    let mut provenance: Option<SyncProvenance> = None;

    // Ordered message map preserving `$rewindTo` and `$patch` semantics.
    let mut msg_order: Vec<String> = Vec::new();
    let mut msg_map: HashMap<String, (String, String, String)> = HashMap::new(); // id -> (role, text, timestamp)

    let ext = file_path.extension().and_then(|e| e.to_str()).unwrap_or("");
    let parsed_as_legacy = if ext == "json" {
        if let Ok(obj) = serde_json::from_str::<Value>(&text) {
            if let Some(m) = obj.as_object() {
                if let Some(id) = m.get("sessionId").and_then(Value::as_str) {
                    session_id = id.to_string();
                }
                if let Some(s) = m.get("startTime").and_then(Value::as_str) {
                    created_at = s.to_string();
                }
                if let Some(u) = m.get("lastUpdated").and_then(Value::as_str) {
                    updated_at = u.to_string();
                }
                if let Some(sum) = m.get("summary").and_then(Value::as_str)
                    && !sum.trim().is_empty()
                {
                    summary_title = summarize_one_line(sum, 140);
                }
                if let Some(k) = m.get("kind").and_then(Value::as_str) {
                    kind = k.to_string();
                }
                if cwd.is_empty()
                    && let Some(first_dir) = m
                        .get("directories")
                        .and_then(Value::as_array)
                        .and_then(|a| a.first())
                        .and_then(Value::as_str)
                    && !first_dir.is_empty()
                {
                    cwd = first_dir.to_string();
                }
                if let Some(pv) = m.get("agentChatSync").or_else(|| m.get("agent_chat_sync"))
                    && let Ok(p) = serde_json::from_value::<SyncProvenance>(pv.clone())
                {
                    provenance = Some(p);
                }
                if let Some(msgs) = m.get("messages").and_then(Value::as_array) {
                    for (idx, msg) in msgs.iter().enumerate() {
                        let Some(mo) = msg.as_object() else {
                            continue;
                        };
                        let mid = mo
                            .get("id")
                            .and_then(Value::as_str)
                            .map(ToString::to_string)
                            .unwrap_or_else(|| format!("m-{idx}"));
                        let mtype = mo.get("type").and_then(Value::as_str).unwrap_or("");
                        let role = match mtype {
                            "user" => "user",
                            "gemini" | "assistant" | "model" => "assistant",
                            _ => continue,
                        };
                        let content =
                            normalize_turn_text(&extract_gemini_content_text(mo.get("content")));
                        let ts = mo
                            .get("timestamp")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        if !msg_map.contains_key(&mid) {
                            msg_order.push(mid.clone());
                        }
                        msg_map.insert(mid, (role.to_string(), content, ts));
                    }
                }
                true
            } else {
                false
            }
        } else {
            false
        }
    } else {
        false
    };

    if !parsed_as_legacy {
        for line in text.lines() {
            if line.trim().is_empty() {
                continue;
            }
            let Ok(val) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            let Some(obj) = val.as_object() else {
                continue;
            };
            if let Some(rewind_id) = obj.get("$rewindTo").and_then(Value::as_str) {
                if let Some(pos) = msg_order.iter().position(|id| id == rewind_id) {
                    for removed in msg_order.drain(pos..) {
                        msg_map.remove(&removed);
                    }
                } else {
                    msg_order.clear();
                    msg_map.clear();
                }
                continue;
            }
            if let Some(patch_obj) = obj.get("$patch").and_then(Value::as_object) {
                let apply_patch =
                    |p: &Map<String, Value>,
                     map: &mut HashMap<String, (String, String, String)>| {
                        if let Some(pid) = p.get("id").and_then(Value::as_str)
                            && let Some(entry) = map.get_mut(pid)
                            && let Some(cval) = p.get("content")
                        {
                            entry.1 = normalize_turn_text(&extract_gemini_content_text(Some(cval)));
                        }
                    };
                if patch_obj.contains_key("id") {
                    apply_patch(patch_obj, &mut msg_map);
                }
                if let Some(updates) = patch_obj.get("updates").and_then(Value::as_array) {
                    for u in updates {
                        if let Some(uo) = u.as_object() {
                            apply_patch(uo, &mut msg_map);
                        }
                    }
                }
                if let Some(rem_ids) = patch_obj.get("removeIds").and_then(Value::as_array) {
                    for rid in rem_ids.iter().filter_map(Value::as_str) {
                        msg_order.retain(|id| id != rid);
                        msg_map.remove(rid);
                    }
                }
                if let Some(order_ids) = patch_obj.get("orderIds").and_then(Value::as_array) {
                    let order_vec: Vec<String> = order_ids
                        .iter()
                        .filter_map(Value::as_str)
                        .map(ToString::to_string)
                        .collect();
                    let mut new_order: Vec<String> = msg_order
                        .iter()
                        .filter(|id| !order_vec.contains(id))
                        .cloned()
                        .collect();
                    for id in order_vec {
                        if msg_map.contains_key(&id) {
                            new_order.push(id);
                        }
                    }
                    msg_order = new_order;
                }
                continue;
            }
            if let Some(set_obj) = obj.get("$set").and_then(Value::as_object) {
                if let Some(u) = set_obj.get("lastUpdated").and_then(Value::as_str)
                    && !u.is_empty()
                {
                    updated_at = u.to_string();
                }
                if let Some(sum) = set_obj.get("summary").and_then(Value::as_str)
                    && !sum.trim().is_empty()
                {
                    summary_title = summarize_one_line(sum, 140);
                }
                if let Some(id) = set_obj.get("sessionId").and_then(Value::as_str)
                    && !id.is_empty()
                {
                    session_id = id.to_string();
                }
                if let Some(k) = set_obj.get("kind").and_then(Value::as_str)
                    && !k.is_empty()
                {
                    kind = k.to_string();
                }
                continue;
            }
            if obj.get("sessionId").and_then(Value::as_str).is_some()
                && obj.get("projectHash").and_then(Value::as_str).is_some()
            {
                if let Some(id) = obj.get("sessionId").and_then(Value::as_str) {
                    session_id = id.to_string();
                }
                if let Some(s) = obj.get("startTime").and_then(Value::as_str)
                    && !s.is_empty()
                {
                    created_at = s.to_string();
                }
                if let Some(u) = obj.get("lastUpdated").and_then(Value::as_str)
                    && !u.is_empty()
                {
                    updated_at = u.to_string();
                }
                if let Some(sum) = obj.get("summary").and_then(Value::as_str)
                    && !sum.trim().is_empty()
                {
                    summary_title = summarize_one_line(sum, 140);
                }
                if let Some(k) = obj.get("kind").and_then(Value::as_str) {
                    kind = k.to_string();
                }
                if cwd.is_empty()
                    && let Some(first_dir) = obj
                        .get("directories")
                        .and_then(Value::as_array)
                        .and_then(|a| a.first())
                        .and_then(Value::as_str)
                    && !first_dir.is_empty()
                {
                    cwd = first_dir.to_string();
                }
                if provenance.is_none()
                    && let Some(pv) = obj
                        .get("agentChatSync")
                        .or_else(|| obj.get("agent_chat_sync"))
                    && let Ok(p) = serde_json::from_value::<SyncProvenance>(pv.clone())
                {
                    provenance = Some(p);
                }
                continue;
            }
            if let Some(mid) = obj.get("id").and_then(Value::as_str) {
                let mtype = obj.get("type").and_then(Value::as_str).unwrap_or("");
                let role = match mtype {
                    "user" => "user",
                    "gemini" | "assistant" | "model" => "assistant",
                    _ => continue,
                };
                let content = normalize_turn_text(&extract_gemini_content_text(obj.get("content")));
                let ts = obj
                    .get("timestamp")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                if !msg_map.contains_key(mid) {
                    msg_order.push(mid.to_string());
                }
                msg_map.insert(mid.to_string(), (role.to_string(), content, ts));
            }
        }
    }

    if session_id.is_empty() {
        session_id = file_path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
    }
    if session_id.is_empty() {
        return None;
    }

    let mut turns = Vec::new();
    for mid in msg_order {
        if let Some((role, text, ts)) = msg_map.remove(&mid)
            && !text.is_empty()
        {
            turns.push(HubCanonicalTurn {
                role,
                text,
                timestamp: ts,
            });
        }
    }

    let mtime = file_mtime_secs(file_path).unwrap_or(0.0);
    if created_at.is_empty() {
        created_at = iso_from_mtime(mtime);
    }
    if updated_at.is_empty() {
        updated_at = iso_from_mtime(mtime);
    }
    let updated_epoch = parse_iso_epoch(Some(&updated_at))
        .map(|e| e.max(mtime))
        .unwrap_or(mtime);

    let title_is_explicit = !summary_title.is_empty();
    let title = if title_is_explicit {
        summary_title
    } else {
        turns
            .iter()
            .find(|t| t.role == "user")
            .map(|t| summarize_one_line(&t.text, 80))
            .unwrap_or_else(|| "(untitled)".to_string())
    };
    let canonical_sha256 = compute_canonical_turns_sha256(&turns);
    let is_active = is_path_recently_modified(file_path, recent_write_window_s);
    let is_subagent = kind.eq_ignore_ascii_case("subagent");

    Some(GeminiSessionRecord {
        session_id,
        file_path: file_path.to_path_buf(),
        cwd,
        title,
        title_is_explicit,
        created_at,
        updated_at,
        updated_epoch,
        turns,
        canonical_sha256,
        native_sha256,
        is_active,
        is_subagent,
        provenance,
    })
}

pub fn has_gemini_cli_chats_dir(gemini_dir: &Path) -> bool {
    let tmp_dir = gemini_dir.join("tmp");
    let Ok(entries) = fs::read_dir(&tmp_dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let chats = entry.path().join("chats");
        if chats.is_dir() {
            return true;
        }
    }
    false
}

pub fn discover_gemini_sessions(
    gemini_dir: &Path,
    recent_write_window_s: f64,
) -> Vec<GeminiSessionRecord> {
    let tmp_dir = gemini_dir.join("tmp");
    if !tmp_dir.is_dir() {
        return Vec::new();
    }

    let path_to_slug = load_gemini_projects_registry(gemini_dir);
    let mut slug_to_path: HashMap<String, String> = HashMap::new();
    let mut hash_to_path: HashMap<String, String> = HashMap::new();
    for (p, slug) in &path_to_slug {
        slug_to_path.insert(slug.clone(), p.clone());
        hash_to_path.insert(gemini_project_hash(p), p.clone());
    }

    let mut by_sid: BTreeMap<String, GeminiSessionRecord> = BTreeMap::new();
    let Ok(entries) = fs::read_dir(&tmp_dir) else {
        return Vec::new();
    };
    let mut proj_dirs: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    proj_dirs.sort();

    for proj_dir in proj_dirs {
        if !proj_dir.is_dir() {
            continue;
        }
        let chats_dir = proj_dir.join("chats");
        if !chats_dir.is_dir() {
            continue;
        }
        let dir_name = proj_dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let default_cwd = fs::read_to_string(proj_dir.join(".project_root"))
            .ok()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| slug_to_path.get(&dir_name).cloned())
            .or_else(|| hash_to_path.get(&dir_name).cloned())
            .unwrap_or_default();

        let Ok(chat_entries) = fs::read_dir(&chats_dir) else {
            continue;
        };
        let mut files: Vec<PathBuf> = chat_entries.flatten().map(|e| e.path()).collect();
        files.sort();
        for file_path in files {
            if !file_path.is_file() {
                continue;
            }
            let Some(ext) = file_path.extension().and_then(|e| e.to_str()) else {
                continue;
            };
            if ext != "jsonl" && ext != "json" {
                continue;
            }
            let Some(rec) =
                parse_gemini_session_file(&file_path, &default_cwd, recent_write_window_s)
            else {
                continue;
            };
            if rec.is_subagent {
                continue;
            }
            let replace = match by_sid.get(&rec.session_id) {
                None => true,
                Some(prev) => {
                    let prev_jsonl =
                        prev.file_path.extension().and_then(|e| e.to_str()) == Some("jsonl");
                    let new_jsonl =
                        rec.file_path.extension().and_then(|e| e.to_str()) == Some("jsonl");
                    (new_jsonl && !prev_jsonl)
                        || (new_jsonl == prev_jsonl && rec.turns.len() > prev.turns.len())
                        || (new_jsonl == prev_jsonl
                            && rec.turns.len() == prev.turns.len()
                            && rec.updated_epoch > prev.updated_epoch)
                }
            };
            if replace {
                by_sid.insert(rec.session_id.clone(), rec);
            }
        }
    }

    by_sid.into_values().collect()
}

pub fn find_gemini_session_by_id(
    gemini_dir: &Path,
    session_id: &str,
) -> Option<GeminiSessionRecord> {
    discover_gemini_sessions(gemini_dir, 0.0)
        .into_iter()
        .find(|r| r.session_id == session_id)
}

fn find_existing_gemini_session_file(chats_dir: &Path, session_id: &str) -> Option<PathBuf> {
    let short8: String = session_id.chars().take(8).collect();
    let entries = fs::read_dir(chats_dir).ok()?;
    let mut files: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    files.sort();
    for p in files {
        if p.extension().and_then(|e| e.to_str()) != Some("jsonl") {
            continue;
        }
        let fname = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if !short8.is_empty() && fname.ends_with(&format!("-{short8}.jsonl")) {
            return Some(p);
        }
        if let Ok(text) = fs::read_to_string(&p)
            && let Some(first) = text.lines().next()
            && let Ok(val) = serde_json::from_str::<Value>(first)
            && val.get("sessionId").and_then(Value::as_str) == Some(session_id)
        {
            return Some(p);
        }
    }
    None
}

pub fn write_gemini_session(
    gemini_dir: &Path,
    spec: &GeminiWriteSpec<'_>,
) -> Result<GeminiWriteResult, String> {
    let ws = if spec.cwd.trim().is_empty() {
        "/workspaces"
    } else {
        spec.cwd.trim()
    };
    let abs_ws = abspath_lossy(ws);
    let slug = ensure_gemini_project_slug(gemini_dir, &abs_ws)?;
    let chats_dir = gemini_dir.join("tmp").join(&slug).join("chats");
    fs::create_dir_all(&chats_dir)
        .map_err(|e| format!("create gemini chats dir {}: {e}", chats_dir.display()))?;

    let created_ep = parse_iso_epoch(Some(spec.created_at)).unwrap_or_else(now_epoch_secs);
    let updated_ep = parse_iso_epoch(Some(spec.updated_at)).unwrap_or(created_ep);
    let start_iso = if !spec.created_at.is_empty() {
        spec.created_at.to_string()
    } else {
        iso_from_mtime(created_ep)
    };
    let updated_iso = if !spec.updated_at.is_empty() {
        spec.updated_at.to_string()
    } else {
        iso_from_mtime(updated_ep)
    };

    let file_path =
        find_existing_gemini_session_file(&chats_dir, spec.session_id).unwrap_or_else(|| {
            // Format `session-YYYY-MM-DDTHH-MM-<short8>.jsonl` matching Gemini CLI conventions.
            let iso_prefix = iso_from_mtime(created_ep);
            let stamp = if iso_prefix.len() >= 16 {
                iso_prefix[..16].replace(':', "-")
            } else {
                "2026-01-01T00-00".to_string()
            };
            let short8: String = spec.session_id.chars().take(8).collect();
            chats_dir.join(format!("session-{stamp}-{short8}.jsonl"))
        });

    let mut meta = Map::new();
    meta.insert(
        "sessionId".to_string(),
        Value::String(spec.session_id.to_string()),
    );
    meta.insert(
        "projectHash".to_string(),
        Value::String(gemini_project_hash(&abs_ws)),
    );
    meta.insert("startTime".to_string(), Value::String(start_iso.clone()));
    meta.insert(
        "lastUpdated".to_string(),
        Value::String(updated_iso.clone()),
    );
    meta.insert("kind".to_string(), Value::String("main".to_string()));
    meta.insert("directories".to_string(), json!([abs_ws]));
    if !spec.title.trim().is_empty() {
        meta.insert(
            "summary".to_string(),
            Value::String(summarize_one_line(spec.title, 140)),
        );
    }
    if let Some(prov) = spec.provenance
        && let Ok(pv) = serde_json::to_value(prov)
    {
        meta.insert("agentChatSync".to_string(), pv);
    }

    let mut lines = Vec::with_capacity(spec.turns.len() + 1);
    lines.push(Value::Object(meta).to_string());

    for (idx, t) in spec.turns.iter().enumerate() {
        let msg_id = Uuid::new_v5(
            &Uuid::NAMESPACE_OID,
            format!("gemini-turn:{}:{idx}", spec.session_id).as_bytes(),
        )
        .to_string();
        let ts = if !t.timestamp.is_empty() {
            t.timestamp.clone()
        } else {
            updated_iso.clone()
        };
        if t.role.eq_ignore_ascii_case("user") {
            lines.push(
                json!({
                    "id": msg_id,
                    "timestamp": ts,
                    "type": "user",
                    "content": [{ "text": t.text }],
                })
                .to_string(),
            );
        } else {
            lines.push(
                json!({
                    "id": msg_id,
                    "timestamp": ts,
                    "type": "gemini",
                    "content": t.text,
                })
                .to_string(),
            );
        }
    }

    let mut bytes = lines.join("\n").into_bytes();
    bytes.push(b'\n');
    atomic_write_file(&file_path, &bytes, 0o600)?;

    Ok(GeminiWriteResult {
        file_path,
        native_sha256: sha256_bytes(&bytes),
    })
}
