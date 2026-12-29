use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};

use crate::cli::default_home;
use crate::hub_db::{HubCanonicalTurn, SyncProvenance};
use crate::util::{
    atomic_write_file, file_mtime_secs, hex_encode, is_path_recently_modified, is_symlink,
    iso_from_mtime, now_epoch_secs, parse_iso_epoch, percent_decode, percent_encode_query,
    summarize_one_line,
};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GrokSessionRecord {
    pub session_id: String,
    pub session_dir: PathBuf,
    pub cwd: String,
    pub title: String,
    pub title_is_manual: bool,
    pub created_at: String,
    pub updated_at: String,
    pub updated_epoch: f64,
    pub turns: Vec<HubCanonicalTurn>,
    pub canonical_sha256: String,
    pub native_sha256: String,
    pub is_active: bool,
    pub is_hidden_or_subagent: bool,
    pub provenance: Option<SyncProvenance>,
}

pub struct GrokWriteSpec<'a> {
    pub session_id: &'a str,
    pub cwd: &'a str,
    pub title: &'a str,
    pub created_at: &'a str,
    pub updated_at: &'a str,
    pub turns: &'a [HubCanonicalTurn],
    pub provenance: Option<&'a SyncProvenance>,
}

pub struct GrokWrittenResult {
    pub session_dir: PathBuf,
    pub native_sha256: String,
    pub canonical_sha256: String,
    pub turn_count: usize,
}

pub fn default_grok_dir() -> PathBuf {
    std::env::var_os("GROK_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| default_home().join(".grok"))
}

/// Match Grok Build CLI's bucket naming: `urllib.parse.quote(cwd, safe="")` (falling back to
/// slug + hash + `.cwd` sidecar when the percent-encoded name exceeds 255 bytes).
pub fn grok_bucket_name(cwd: &str) -> String {
    let encoded = percent_encode_query(cwd);
    if encoded.len() <= 255 {
        return encoded;
    }
    let mut h = Sha256::new();
    h.update(cwd.as_bytes());
    let digest = hex_encode(&h.finalize());
    let prefix: String = cwd
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .take(64)
        .collect();
    format!("{prefix}-{}", &digest[..16])
}

pub fn compute_canonical_turns_sha256(turns: &[HubCanonicalTurn]) -> String {
    let mut hasher = Sha256::new();
    for t in turns {
        let role = t.role.trim().to_ascii_lowercase();
        let text = normalize_turn_text(&t.text);
        hasher.update(role.as_bytes());
        hasher.update(b"\x1f");
        hasher.update(text.as_bytes());
        hasher.update(b"\x1e");
    }
    hex_encode(&hasher.finalize())
}

pub fn normalize_turn_text(text: &str) -> String {
    text.replace("\r\n", "\n").trim().to_string()
}

fn parse_grok_timestamp(val: Option<&Value>) -> Option<f64> {
    let v = val?;
    if let Some(s) = v.as_str() {
        return parse_iso_epoch(Some(s));
    }
    if let Some(n) = v.as_f64() {
        // Distinguish milliseconds vs seconds.
        return Some(if n > 1e12 { n / 1000.0 } else { n });
    }
    if let Some(obj) = v.as_object()
        && let Some(secs) = obj.get("secs_since_epoch").and_then(Value::as_f64)
    {
        let nanos = obj
            .get("nanos_since_epoch")
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        return Some(secs + nanos * 1e-9);
    }
    None
}

fn read_active_grok_session_ids(grok_dir: &Path) -> HashSet<String> {
    let mut active = HashSet::new();
    let path = grok_dir.join("active_sessions.json");
    let Ok(text) = fs::read_to_string(&path) else {
        return active;
    };
    let Ok(val) = serde_json::from_str::<Value>(&text) else {
        return active;
    };
    let entries: Vec<&Value> = match &val {
        Value::Array(arr) => arr.iter().collect(),
        Value::Object(map) => {
            if let Some(arr) = map.get("sessions").and_then(Value::as_array) {
                arr.iter().collect()
            } else {
                map.values().collect()
            }
        }
        _ => Vec::new(),
    };
    for entry in entries {
        let Some(obj) = entry.as_object() else {
            continue;
        };
        let sid = obj
            .get("session_id")
            .or_else(|| obj.get("sessionId"))
            .or_else(|| obj.get("id"))
            .and_then(Value::as_str);
        let Some(sid) = sid.filter(|s| !s.is_empty()) else {
            continue;
        };
        // If PID is recorded, verify the process is still alive (kill -0).
        if let Some(pid) = obj.get("pid").and_then(Value::as_i64)
            && pid > 0
        {
            let alive = unsafe { libc::kill(pid as libc::pid_t, 0) == 0 }
                || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM);
            if !alive {
                continue;
            }
        }
        active.insert(sid.to_string());
    }
    active
}

fn grok_block_text(content: Option<&Value>) -> String {
    let Some(val) = content else {
        return String::new();
    };
    match val {
        Value::String(s) => s.clone(),
        Value::Array(arr) => arr
            .iter()
            .filter_map(|item| {
                let s = grok_block_text(Some(item));
                if s.is_empty() { None } else { Some(s) }
            })
            .collect::<Vec<_>>()
            .join("\n"),
        Value::Object(obj) => {
            let block_type = obj.get("type").and_then(Value::as_str).unwrap_or("");
            match block_type {
                "text" => obj
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
                "resource" => {
                    let res = obj.get("resource").and_then(Value::as_object);
                    let uri = res
                        .and_then(|r| r.get("uri"))
                        .and_then(Value::as_str)
                        .unwrap_or("unknown");
                    if let Some(txt) = res.and_then(|r| r.get("text")).and_then(Value::as_str) {
                        format!("[resource: {uri}]\n{txt}")
                    } else {
                        format!("[resource: {uri}]")
                    }
                }
                _ => obj
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string(),
            }
        }
        _ => String::new(),
    }
}

fn clean_grok_user_text(raw: &str) -> Option<String> {
    // Extract <user_query>...</user_query> if present.
    if let Some(start) = raw.find("<user_query>")
        && let Some(end_rel) = raw[start + 12..].find("</user_query>")
    {
        let inner = raw[start + 12..start + 12 + end_rel].trim();
        return if inner.is_empty() {
            None
        } else {
            Some(inner.to_string())
        };
    }
    let stripped = raw.trim_start();
    const BLOCKED: [&str; 8] = [
        "<user_info",
        "<rules",
        "<environment_context",
        "<system-reminder",
        "<system_reminder",
        "<fork-context",
        "<resume-context",
        "<background_context",
    ];
    if BLOCKED.iter().any(|p| stripped.starts_with(p)) {
        return None;
    }
    let cleaned = raw.trim();
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned.to_string())
    }
}

fn grok_update_parts(record: &Value) -> (bool, Option<&Map<String, Value>>) {
    let method = record.get("method").and_then(Value::as_str);
    if let Some(m) = method
        && m != "session/update"
        && m != "_x.ai/session/update"
    {
        return (false, None);
    }
    let params = record.get("params").and_then(Value::as_object);
    let update = params
        .and_then(|p| p.get("update"))
        .or_else(|| record.get("update"))
        .and_then(Value::as_object);
    (method == Some("_x.ai/session/update"), update)
}

fn parse_grok_updates_jsonl(path: &Path) -> Vec<HubCanonicalTurn> {
    let Ok(fh) = File::open(path) else {
        return Vec::new();
    };
    let reader = BufReader::new(fh);
    let mut records = Vec::new();
    for line in reader.lines().map_while(Result::ok) {
        if line.trim().is_empty() {
            continue;
        }
        if let Ok(val) = serde_json::from_str::<Value>(&line)
            && val.is_object()
        {
            records.push(val);
        }
    }

    // Apply /rewind filter mirroring Grok CLI's replay semantics.
    let mut filtered: Vec<Value> = Vec::with_capacity(records.len());
    let mut prompt_starts: Vec<usize> = Vec::new();
    let mut seen_marker = false;
    let mut in_user = false;
    let mut current_pidx: Option<u64> = None;

    for rec in records {
        let (is_xai, update_opt) = grok_update_parts(&rec);
        let Some(update) = update_opt else {
            continue;
        };
        let tag = update
            .get("sessionUpdate")
            .and_then(Value::as_str)
            .unwrap_or("");
        let meta = update.get("_meta").and_then(Value::as_object);
        if is_xai
            && tag == "rewind_marker"
            && let Some(target) = update.get("target_prompt_index").and_then(Value::as_u64)
        {
            let target_idx = target as usize;
            let cut = if target_idx < prompt_starts.len() {
                prompt_starts[target_idx]
            } else {
                filtered.len()
            };
            filtered.truncate(cut);
            prompt_starts.truncate(target_idx);
            in_user = false;
            current_pidx = None;
            continue;
        }
        if !is_xai
            && tag == "user_message_chunk"
            && !meta
                .and_then(|m| m.get("hostTurn"))
                .and_then(Value::as_bool)
                .unwrap_or(false)
        {
            let pidx = meta
                .and_then(|m| m.get("promptIndex"))
                .and_then(Value::as_u64);
            if pidx.is_some() {
                seen_marker = true;
            }
            let counts = if seen_marker { pidx.is_some() } else { true };
            let new_run = !in_user || ((seen_marker || pidx.is_some()) && pidx != current_pidx);
            if new_run {
                current_pidx = pidx;
                if counts {
                    prompt_starts.push(filtered.len());
                }
            }
            in_user = true;
        } else {
            in_user = false;
            current_pidx = None;
        }
        filtered.push(rec);
    }

    // Reconstruct contiguous user and assistant turns.
    let mut turns: Vec<HubCanonicalTurn> = Vec::new();
    let mut cur_role: Option<&'static str> = None;
    let mut cur_buf = String::new();
    let mut cur_ts = String::new();
    let mut cur_prompt_idx: Option<u64> = None;

    let flush = |turns: &mut Vec<HubCanonicalTurn>,
                 cur_role: &mut Option<&'static str>,
                 cur_buf: &mut String,
                 cur_ts: &mut String| {
        if let Some(role) = cur_role.take() {
            let text = if role == "user" {
                clean_grok_user_text(cur_buf)
            } else {
                let t = cur_buf.trim();
                if t.is_empty() {
                    None
                } else {
                    Some(t.to_string())
                }
            };
            if let Some(text) = text {
                turns.push(HubCanonicalTurn {
                    role: role.to_string(),
                    text,
                    timestamp: std::mem::take(cur_ts),
                });
            }
            cur_buf.clear();
            cur_ts.clear();
        }
    };

    for rec in &filtered {
        let (is_xai, Some(update)) = grok_update_parts(rec) else {
            continue;
        };
        if is_xai {
            let tag = update
                .get("sessionUpdate")
                .and_then(Value::as_str)
                .unwrap_or("");
            if tag == "turn_completed" {
                flush(&mut turns, &mut cur_role, &mut cur_buf, &mut cur_ts);
                cur_prompt_idx = None;
            }
            continue;
        }
        let tag = update
            .get("sessionUpdate")
            .and_then(Value::as_str)
            .unwrap_or("");
        let meta = update.get("_meta").and_then(Value::as_object);
        let ts_iso = rec
            .get("timestamp")
            .and_then(Value::as_f64)
            .map(iso_from_mtime)
            .or_else(|| {
                meta.and_then(|m| m.get("agentTimestampMs"))
                    .and_then(Value::as_f64)
                    .map(|ms| iso_from_mtime(ms / 1000.0))
            })
            .unwrap_or_default();

        match tag {
            "user_message_chunk" => {
                if meta
                    .and_then(|m| m.get("hostTurn"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                {
                    continue;
                }
                let pidx = meta
                    .and_then(|m| m.get("promptIndex"))
                    .and_then(Value::as_u64);
                let chunk = grok_block_text(update.get("content"));
                if chunk.is_empty() {
                    continue;
                }
                if cur_role != Some("user")
                    || (pidx.is_some() && cur_prompt_idx.is_some() && pidx != cur_prompt_idx)
                {
                    flush(&mut turns, &mut cur_role, &mut cur_buf, &mut cur_ts);
                    cur_role = Some("user");
                    cur_ts = ts_iso;
                    cur_prompt_idx = pidx;
                }
                cur_buf.push_str(&chunk);
            }
            "agent_message_chunk" => {
                let chunk = grok_block_text(update.get("content"));
                if chunk.is_empty() {
                    continue;
                }
                if cur_role != Some("assistant") {
                    flush(&mut turns, &mut cur_role, &mut cur_buf, &mut cur_ts);
                    cur_role = Some("assistant");
                    cur_ts = ts_iso;
                    cur_prompt_idx = None;
                }
                cur_buf.push_str(&chunk);
            }
            _ => {}
        }
    }
    flush(&mut turns, &mut cur_role, &mut cur_buf, &mut cur_ts);
    turns
}

fn parse_grok_chat_history_jsonl(path: &Path) -> Vec<HubCanonicalTurn> {
    let Ok(fh) = File::open(path) else {
        return Vec::new();
    };
    let reader = BufReader::new(fh);
    let mut turns = Vec::new();
    for line in reader.lines().map_while(Result::ok) {
        if line.trim().is_empty() {
            continue;
        }
        let Ok(obj) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let kind = obj
            .get("type")
            .or_else(|| obj.get("role"))
            .and_then(Value::as_str)
            .unwrap_or("");
        match kind {
            "user" => {
                let reason = obj
                    .get("synthetic_reason")
                    .and_then(Value::as_str)
                    .unwrap_or("human");
                if reason != "human" {
                    continue;
                }
                let raw = grok_block_text(obj.get("content"));
                if let Some(txt) = clean_grok_user_text(&raw) {
                    turns.push(HubCanonicalTurn {
                        role: "user".to_string(),
                        text: txt,
                        timestamp: String::new(),
                    });
                }
            }
            "assistant" => {
                let txt = grok_block_text(obj.get("content")).trim().to_string();
                if !txt.is_empty() {
                    turns.push(HubCanonicalTurn {
                        role: "assistant".to_string(),
                        text: txt,
                        timestamp: String::new(),
                    });
                }
            }
            _ => {}
        }
    }
    turns
}

fn hash_grok_session_files(session_dir: &Path) -> String {
    let mut hasher = Sha256::new();
    for name in ["summary.json", "updates.jsonl", "chat_history.jsonl"] {
        hasher.update(name.as_bytes());
        hasher.update(b"\x00");
        if let Ok(bytes) = fs::read(session_dir.join(name)) {
            hasher.update(&bytes);
        }
        hasher.update(b"\x01");
    }
    hex_encode(&hasher.finalize())
}

pub fn read_grok_session(
    session_dir: &Path,
    bucket_name: &str,
    active_ids: &HashSet<String>,
    recent_write_window_s: f64,
) -> Option<GrokSessionRecord> {
    if is_symlink(session_dir) || !session_dir.is_dir() {
        return None;
    }
    let dir_sid = session_dir
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    if dir_sid.is_empty() {
        return None;
    }

    let summary_path = session_dir.join("summary.json");
    let updates_path = session_dir.join("updates.jsonl");
    let history_path = session_dir.join("chat_history.jsonl");
    if !summary_path.is_file() && !updates_path.is_file() && !history_path.is_file() {
        return None;
    }

    let summary_val: Option<Value> = fs::read_to_string(&summary_path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok());
    let summary = summary_val.as_ref().and_then(Value::as_object);

    let info = summary
        .and_then(|s| s.get("info"))
        .and_then(Value::as_object);
    let session_id = info
        .and_then(|i| i.get("id").or_else(|| i.get("sessionId")))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .unwrap_or(dir_sid);

    let kind = summary
        .and_then(|s| s.get("session_kind"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let hidden = summary
        .and_then(|s| s.get("hidden"))
        .and_then(Value::as_bool)
        .unwrap_or_else(|| kind.starts_with("subagent"));
    let is_hidden_or_subagent = hidden
        || kind == "headless"
        || kind.contains("subagent")
        || session_dir
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            == Some("subagents");

    let cwd_from_summary = info
        .and_then(|i| i.get("cwd"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    let cwd = cwd_from_summary
        .or_else(|| {
            session_dir
                .parent()
                .and_then(|b| fs::read_to_string(b.join(".cwd")).ok())
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| percent_decode(bucket_name));

    let mut turns = if updates_path.is_file() {
        parse_grok_updates_jsonl(&updates_path)
    } else {
        Vec::new()
    };
    if turns.is_empty() && history_path.is_file() {
        turns = parse_grok_chat_history_jsonl(&history_path);
    }

    let raw_title = summary
        .and_then(|s| {
            s.get("generated_title")
                .or_else(|| s.get("session_summary"))
                .and_then(Value::as_str)
        })
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| summarize_one_line(s, 140));
    let title = raw_title
        .or_else(|| {
            turns
                .iter()
                .find(|t| t.role == "user")
                .map(|t| summarize_one_line(&t.text, 80))
        })
        .unwrap_or_else(|| "(untitled)".to_string());
    let title_is_manual = summary
        .and_then(|s| s.get("title_is_manual"))
        .and_then(Value::as_bool)
        .unwrap_or(false);

    let fallback_mtime = [
        updates_path.as_path(),
        history_path.as_path(),
        summary_path.as_path(),
    ]
    .iter()
    .filter_map(|p| file_mtime_secs(p))
    .fold(0.0_f64, f64::max);

    let created_epoch = summary
        .and_then(|s| {
            parse_grok_timestamp(s.get("created_at"))
                .or_else(|| info.and_then(|i| parse_grok_timestamp(i.get("created_at"))))
        })
        .unwrap_or(fallback_mtime);
    let updated_epoch = summary
        .and_then(|s| {
            parse_grok_timestamp(s.get("last_active_at"))
                .or_else(|| parse_grok_timestamp(s.get("updated_at")))
        })
        .map(|ep| ep.max(fallback_mtime))
        .unwrap_or(fallback_mtime);

    let provenance: Option<SyncProvenance> = summary
        .and_then(|s| s.get("agent_chat_sync"))
        .and_then(|v| serde_json::from_value(v.clone()).ok());

    let is_active = active_ids.contains(&session_id)
        || is_path_recently_modified(&updates_path, recent_write_window_s)
        || is_path_recently_modified(&history_path, recent_write_window_s)
        || is_path_recently_modified(&summary_path, recent_write_window_s);

    let canonical_sha256 = compute_canonical_turns_sha256(&turns);
    let native_sha256 = hash_grok_session_files(session_dir);

    Some(GrokSessionRecord {
        session_id,
        session_dir: session_dir.to_path_buf(),
        cwd,
        title,
        title_is_manual,
        created_at: iso_from_mtime(created_epoch),
        updated_at: iso_from_mtime(updated_epoch),
        updated_epoch,
        turns,
        canonical_sha256,
        native_sha256,
        is_active,
        is_hidden_or_subagent,
        provenance,
    })
}

pub fn discover_grok_sessions(
    grok_dir: &Path,
    recent_write_window_s: f64,
) -> Vec<GrokSessionRecord> {
    let sessions_root = grok_dir.join("sessions");
    if is_symlink(&sessions_root) || !sessions_root.is_dir() {
        return Vec::new();
    }
    let active_ids = read_active_grok_session_ids(grok_dir);
    let mut by_id: HashMap<String, GrokSessionRecord> = HashMap::new();
    let Ok(buckets) = fs::read_dir(&sessions_root) else {
        return Vec::new();
    };
    let mut bucket_paths: Vec<PathBuf> = buckets.flatten().map(|e| e.path()).collect();
    bucket_paths.sort();

    for bucket_dir in bucket_paths {
        if is_symlink(&bucket_dir) || !bucket_dir.is_dir() {
            continue;
        }
        let bucket_name = bucket_dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let Ok(sessions) = fs::read_dir(&bucket_dir) else {
            continue;
        };
        let mut sess_paths: Vec<PathBuf> = sessions.flatten().map(|e| e.path()).collect();
        sess_paths.sort();
        for sdir in sess_paths {
            if let Some(rec) =
                read_grok_session(&sdir, &bucket_name, &active_ids, recent_write_window_s)
            {
                if rec.is_hidden_or_subagent {
                    continue;
                }
                let replace = by_id
                    .get(&rec.session_id)
                    .is_none_or(|prev| rec.updated_epoch > prev.updated_epoch);
                if replace {
                    by_id.insert(rec.session_id.clone(), rec);
                }
            }
        }
    }

    let mut out: Vec<GrokSessionRecord> = by_id.into_values().collect();
    out.sort_by(|a, b| {
        b.updated_at
            .cmp(&a.updated_at)
            .then_with(|| a.session_id.cmp(&b.session_id))
    });
    out
}

pub fn find_grok_session_by_id(grok_dir: &Path, session_id: &str) -> Option<GrokSessionRecord> {
    discover_grok_sessions(grok_dir, 0.0)
        .into_iter()
        .find(|s| s.session_id == session_id)
}

pub fn write_grok_session(
    grok_dir: &Path,
    spec: &GrokWriteSpec<'_>,
) -> Result<GrokWrittenResult, String> {
    let cwd = if spec.cwd.trim().is_empty() {
        "/workspaces"
    } else {
        spec.cwd.trim()
    };
    let bucket = grok_bucket_name(cwd);
    let bucket_dir = grok_dir.join("sessions").join(&bucket);
    let session_dir = bucket_dir.join(spec.session_id);
    fs::create_dir_all(&session_dir)
        .map_err(|e| format!("create grok session dir {}: {e}", session_dir.display()))?;

    // Write `.cwd` marker when long paths required slug+hash bucketing.
    if percent_encode_query(cwd).len() > 255 {
        let cwd_file = bucket_dir.join(".cwd");
        if !cwd_file.exists() {
            let _ = atomic_write_file(&cwd_file, format!("{cwd}\n").as_bytes(), 0o600);
        }
    }

    let now_s = now_epoch_secs().floor() as u64;
    let created_ep = parse_iso_epoch(Some(spec.created_at))
        .map(|e| e.max(1.0) as u64)
        .unwrap_or(now_s);
    let updated_ep = parse_iso_epoch(Some(spec.updated_at))
        .map(|e| e.max(1.0) as u64)
        .unwrap_or(now_s);
    let created_iso = if spec.created_at.is_empty() {
        iso_from_mtime(created_ep as f64)
    } else {
        spec.created_at.to_string()
    };
    let updated_iso = if spec.updated_at.is_empty() {
        iso_from_mtime(updated_ep as f64)
    } else {
        spec.updated_at.to_string()
    };

    // 1. updates.jsonl (authoritative ACP update stream read by `grok export` & `grok --resume`)
    let mut updates_lines: Vec<String> = Vec::with_capacity(spec.turns.len() * 2);
    let mut history_lines: Vec<String> = Vec::with_capacity(spec.turns.len());
    let mut event_seq: u64 = 0;
    let mut prompt_index: u64 = 0;

    for (idx, turn) in spec.turns.iter().enumerate() {
        let turn_ts = parse_iso_epoch(Some(&turn.timestamp))
            .map(|e| e.max(1.0) as u64)
            .unwrap_or(created_ep.saturating_add(idx as u64));
        event_seq += 1;
        let ts_us = turn_ts.saturating_mul(1_000_000).saturating_add(event_seq);
        let ts_ms = turn_ts.saturating_mul(1000);

        if turn.role.eq_ignore_ascii_case("user") {
            let ev = json!({
                "timestamp": turn_ts,
                "timestamp_us": ts_us,
                "method": "session/update",
                "params": {
                    "sessionId": spec.session_id,
                    "update": {
                        "sessionUpdate": "user_message_chunk",
                        "content": { "type": "text", "text": turn.text },
                        "_meta": {
                            "promptIndex": prompt_index,
                            "eventId": format!("{}-{event_seq}", spec.session_id),
                            "agentTimestampMs": ts_ms,
                        }
                    }
                }
            });
            updates_lines.push(ev.to_string());
            let hist = json!({
                "type": "user",
                "role": "user",
                "content": [{ "type": "text", "text": turn.text }],
                "prompt_index": prompt_index,
            });
            history_lines.push(hist.to_string());
            prompt_index += 1;
        } else {
            let ev = json!({
                "timestamp": turn_ts,
                "timestamp_us": ts_us,
                "method": "session/update",
                "params": {
                    "sessionId": spec.session_id,
                    "update": {
                        "sessionUpdate": "agent_message_chunk",
                        "content": { "type": "text", "text": turn.text },
                        "_meta": {
                            "eventId": format!("{}-{event_seq}", spec.session_id),
                            "agentTimestampMs": ts_ms,
                        }
                    }
                }
            });
            updates_lines.push(ev.to_string());
            event_seq += 1;
            let done_ev = json!({
                "timestamp": turn_ts,
                "timestamp_us": turn_ts.saturating_mul(1_000_000).saturating_add(event_seq),
                "method": "_x.ai/session/update",
                "params": {
                    "sessionId": spec.session_id,
                    "update": {
                        "sessionUpdate": "turn_completed",
                        "stop_reason": "end_turn"
                    }
                }
            });
            updates_lines.push(done_ev.to_string());
            let hist = json!({
                "type": "assistant",
                "role": "assistant",
                "content": [{ "type": "text", "text": turn.text }],
            });
            history_lines.push(hist.to_string());
        }
    }

    let mut updates_bytes = updates_lines.join("\n").into_bytes();
    if !updates_bytes.is_empty() {
        updates_bytes.push(b'\n');
    }
    let mut history_bytes = history_lines.join("\n").into_bytes();
    if !history_bytes.is_empty() {
        history_bytes.push(b'\n');
    }

    let title = if spec.title.trim().is_empty() {
        spec.turns
            .iter()
            .find(|t| t.role == "user")
            .map(|t| summarize_one_line(&t.text, 80))
            .unwrap_or_else(|| "(untitled)".to_string())
    } else {
        summarize_one_line(spec.title, 140)
    };

    let mut summary_map = Map::new();
    summary_map.insert(
        "info".to_string(),
        json!({
            "id": spec.session_id,
            "cwd": cwd,
            "created_at": created_iso,
        }),
    );
    summary_map.insert("generated_title".to_string(), Value::String(title.clone()));
    summary_map.insert("session_summary".to_string(), Value::String(title));
    summary_map.insert("title_is_manual".to_string(), Value::Bool(true));
    summary_map.insert(
        "session_kind".to_string(),
        Value::String("interactive".to_string()),
    );
    summary_map.insert("chat_format_version".to_string(), json!(1));
    summary_map.insert("num_messages".to_string(), json!(updates_lines.len()));
    summary_map.insert("num_chat_messages".to_string(), json!(history_lines.len()));
    summary_map.insert("created_at".to_string(), Value::String(created_iso));
    summary_map.insert("updated_at".to_string(), Value::String(updated_iso.clone()));
    summary_map.insert("last_active_at".to_string(), Value::String(updated_iso));
    summary_map.insert("hidden".to_string(), Value::Bool(false));
    if let Some(prov) = spec.provenance
        && let Ok(v) = serde_json::to_value(prov)
    {
        summary_map.insert("agent_chat_sync".to_string(), v);
    }

    let mut summary_bytes = serde_json::to_string_pretty(&Value::Object(summary_map))
        .map_err(|e| format!("serialize grok summary.json: {e}"))?
        .into_bytes();
    summary_bytes.push(b'\n');

    atomic_write_file(&session_dir.join("updates.jsonl"), &updates_bytes, 0o600)?;
    atomic_write_file(
        &session_dir.join("chat_history.jsonl"),
        &history_bytes,
        0o600,
    )?;
    atomic_write_file(&session_dir.join("summary.json"), &summary_bytes, 0o600)?;

    let native_sha256 = hash_grok_session_files(&session_dir);
    let canonical_sha256 = compute_canonical_turns_sha256(spec.turns);

    Ok(GrokWrittenResult {
        session_dir,
        native_sha256,
        canonical_sha256,
        turn_count: spec.turns.len(),
    })
}
