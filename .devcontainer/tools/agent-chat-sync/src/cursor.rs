use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use md5::{Digest as Md5Digest, Md5};
use serde_json::{Map, Value, json};
use sha2::Sha256;
use uuid::Uuid;

use crate::cli::default_home;
use crate::protobuf::{decode_fields, derive_fork_cid};
use crate::signal::TimeBudget;
use crate::state::{CursorSigCacheEntry, SyncState};
use crate::t3_db::{
    T3_TITLE_GEN_MARKER, extract_t3_handoff_thread_id_from_text, is_t3_ephemeral_workspace_uris,
    is_t3_thread_currently_running, read_active_t3_runs, read_t3_local_provider_instances,
    read_t3_projects, read_t3_provider_thread_info,
};
use crate::util::{
    abspath_lossy, atomic_write_file, clean_cursor_user_text, extract_folder_uris, file_mtime_secs,
    file_uri_to_path, find_unique_prefix_superset, hex_decode, hex_encode,
    is_path_recently_modified, is_symlink, iso_from_mtime, open_sqlite_ro, open_sqlite_rw,
    parallel_map, preserve_db_mtime, realpath_lossy, sqlite_backup_conn, sqlite_backup_copy,
    stat_sqlite_db, summarize_one_line, truncate_chars, which,
};
use crate::ws_rpc::LazyT3Rpc;

#[derive(Debug, Clone)]
pub struct CursorStoreInfo {
    pub id: String,
    pub db_path: PathBuf,
    pub title: String,
    pub raw_name: String,
    pub is_subagent: bool,
    pub turn_count: usize,
    pub turn_blob_ids: Vec<String>,
    pub step_count: usize,
    pub blob_count: usize,
    pub latest_root_blob_id: String,
    pub blobs_sha256: String,
    pub mtime: f64,
    pub updated_at: String,
    pub created_at: String,
    pub last_used_model: String,
    pub turns: Vec<(String, String)>,
    pub first_user_prompt: String,
    pub last_user_prompt: String,
    pub cwd: String,
    pub cwd_md5: String,
}

pub fn cursor_cwd_md5(path_str: &str) -> String {
    let abs = abspath_lossy(path_str);
    let mut h = Md5::new();
    h.update(abs.as_bytes());
    hex_encode(&h.finalize())
}

pub fn build_cursor_cwd_md5_map(
    base_dir: &Path,
    cursor_dir: &Path,
    workspace_filter: Option<&str>,
) -> HashMap<String, String> {
    let mut candidates: Vec<String> = Vec::new();
    let mut add_candidate = |raw: Option<&str>| {
        let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
            return;
        };
        if Path::new(s).is_absolute() {
            candidates.push(s.to_string());
        }
    };

    if let Some(wf) = workspace_filter {
        let abs = abspath_lossy(wf);
        add_candidate(Some(&abs));
    }
    for proj in read_t3_projects(base_dir) {
        add_candidate(Some(&proj.workspace_root));
    }
    add_candidate(Some("/workspaces"));
    if let Ok(entries) = fs::read_dir("/workspaces") {
        let mut children: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        children.sort();
        for child in children {
            if child.is_dir()
                && !child
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with('.'))
            {
                let s = child.to_string_lossy().into_owned();
                add_candidate(Some(&s));
            }
        }
    }
    let home = default_home();
    let home_s = home.to_string_lossy().into_owned();
    add_candidate(Some(&home_s));
    if let Ok(cwd) = std::env::current_dir() {
        let s = cwd.to_string_lossy().into_owned();
        add_candidate(Some(&s));
    }

    let acp_root = cursor_dir.join("acp-sessions");
    if let Ok(entries) = fs::read_dir(&acp_root) {
        for entry in entries.flatten() {
            let meta_file = entry.path().join("meta.json");
            if let Ok(text) = fs::read_to_string(&meta_file)
                && let Ok(meta) = serde_json::from_str::<Value>(&text)
                && let Some(c) = meta.get("cwd").and_then(Value::as_str)
            {
                add_candidate(Some(c));
            }
        }
    }

    let cli_state_file = cursor_dir.join("agent-cli-state.json");
    if let Ok(text) = fs::read_to_string(&cli_state_file)
        && let Ok(val) = serde_json::from_str::<Value>(&text)
        && let Some(workers) = val.get("workerIdsByDisplayName").and_then(Value::as_object)
    {
        for key in workers.keys() {
            let ws_part = key.split(" @ ").next().unwrap_or("").trim();
            add_candidate(Some(ws_part));
        }
    }

    let projects_dir = home.join(".gemini").join("config").join("projects");
    if let Ok(entries) = fs::read_dir(&projects_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.extension().and_then(|e| e.to_str()) != Some("json") {
                continue;
            }
            if let Ok(text) = fs::read_to_string(&p)
                && let Ok(data) = serde_json::from_str::<Value>(&text)
                && let Some(res) = data.get("projectResources")
            {
                for uri in extract_folder_uris(res) {
                    if let Some(ps) = file_uri_to_path(&uri) {
                        add_candidate(Some(&ps));
                    }
                }
            }
        }
    }

    let mut md5_map = HashMap::new();
    for p in candidates {
        let abs_p = abspath_lossy(&p);
        let real_p = realpath_lossy(&p);
        let preferred = if Path::new(&real_p).is_dir() {
            real_p.clone()
        } else {
            abs_p.clone()
        };
        for variant in [&abs_p, &real_p] {
            let mut h = Md5::new();
            h.update(variant.as_bytes());
            let digest = hex_encode(&h.finalize());
            md5_map.entry(digest).or_insert_with(|| preferred.clone());
        }
    }
    md5_map
}

pub fn cursor_sanitize_project_slug(path_str: &str) -> String {
    let mut out = String::with_capacity(path_str.len());
    let mut prev_dash = false;
    for ch in path_str.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
            prev_dash = false;
        } else if !prev_dash {
            out.push('-');
            prev_dash = true;
        }
    }
    out.trim_matches('-').to_string()
}

pub fn build_cursor_project_slug_map(
    base_dir: &Path,
    cursor_dir: &Path,
    workspace_filter: Option<&str>,
) -> HashMap<String, String> {
    let mut slug_map = HashMap::new();
    let paths: HashSet<String> = build_cursor_cwd_md5_map(base_dir, cursor_dir, workspace_filter)
        .into_values()
        .collect();
    for path_str in paths {
        let slug = cursor_sanitize_project_slug(&path_str);
        if !slug.is_empty() {
            slug_map.entry(slug).or_insert(path_str);
        }
    }
    slug_map
}

pub fn decode_cursor_store_db(db_path: &Path, include_turns: bool) -> Option<CursorStoreInfo> {
    if !db_path.is_file() {
        return None;
    }
    let con = open_sqlite_ro(db_path).ok()?;
    let mut tables = HashSet::new();
    {
        let mut stmt = con
            .prepare("SELECT name FROM sqlite_master WHERE type='table'")
            .ok()?;
        let rows = stmt.query_map([], |r| r.get::<_, String>(0)).ok()?;
        for t in rows.flatten() {
            tables.insert(t);
        }
    }
    if !tables.contains("meta") || !tables.contains("blobs") {
        return None;
    }
    let raw_meta: String = con
        .query_row("SELECT value FROM meta WHERE key = '0'", [], |r| r.get(0))
        .ok()?;
    let raw_meta = raw_meta.trim();
    if raw_meta.is_empty() {
        return None;
    }
    let meta_val: Value = hex_decode(raw_meta)
        .and_then(|b| String::from_utf8(b).ok())
        .and_then(|s| serde_json::from_str(&s).ok())
        .or_else(|| serde_json::from_str(raw_meta).ok())?;
    let meta = meta_val.as_object()?;

    let agent_id = meta
        .get("agentId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
        .or_else(|| {
            db_path
                .parent()
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().into_owned())
        })
        .unwrap_or_default();
    let latest_root_hex = meta
        .get("latestRootBlobId")
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_default();
    let raw_name = meta
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("")
        .to_string();
    let created_ms = meta.get("createdAt").and_then(Value::as_f64);
    let is_subagent = meta
        .get("subagentInfo")
        .is_some_and(|v| !v.is_null() && v != &Value::Bool(false));

    let mut blobs: HashMap<String, Vec<u8>> = HashMap::new();
    let mut sig_hasher = Sha256::new();
    sig_hasher.update(latest_root_hex.as_bytes());
    sig_hasher.update(b"\n");

    {
        let mut stmt = con
            .prepare("SELECT id, data FROM blobs ORDER BY id ASC")
            .ok()?;
        let mut rows = stmt.query([]).ok()?;
        while let Some(row) = rows.next().ok()? {
            let bid_opt: Option<String> = row.get(0).ok()?;
            let data_opt: Option<Vec<u8>> = row.get(1).ok()?;
            let (Some(bid), Some(raw_bytes)) = (bid_opt, data_opt) else {
                continue;
            };
            if bid.is_empty() {
                continue;
            }
            let bid_lower = bid.to_ascii_lowercase();
            sig_hasher.update(bid_lower.as_bytes());
            sig_hasher.update(b":");
            let mut bh = Sha256::new();
            bh.update(&raw_bytes);
            sig_hasher.update(bh.finalize());
            sig_hasher.update(b"\n");
            blobs.insert(bid_lower, raw_bytes);
        }
    }

    let mut turns: Vec<(String, String)> = Vec::new();
    let mut first_user_prompt = String::new();
    let mut last_user_prompt = String::new();
    let mut turn_blob_ids = Vec::new();
    let mut turn_count = 0usize;
    let mut step_count = 0usize;

    if !latest_root_hex.is_empty()
        && let Some(root_bytes) = blobs.get(&latest_root_hex)
    {
        let root_fields = decode_fields(root_bytes).unwrap_or_default();
        turn_blob_ids = root_fields
            .iter()
            .filter(|f| f.field_num == 8 && f.wire_type == 2 && !f.raw.is_empty())
            .map(|f| hex_encode(&f.raw))
            .collect();
        turn_count = turn_blob_ids.len();

        for t_bid in &turn_blob_ids {
            let Some(t_bytes) = blobs.get(t_bid) else {
                continue;
            };
            let Ok(t_fields) = decode_fields(t_bytes) else {
                continue;
            };
            let agent_turn_raw = t_fields
                .iter()
                .find(|f| f.field_num == 1 && f.wire_type == 2)
                .map(|f| f.raw.as_slice());
            let shell_turn_raw = t_fields
                .iter()
                .find(|f| f.field_num == 2 && f.wire_type == 2)
                .map(|f| f.raw.as_slice());

            if let Some(at_raw) = agent_turn_raw {
                let at_fields = decode_fields(at_raw).unwrap_or_default();
                let um_bid = at_fields
                    .iter()
                    .find(|f| f.field_num == 1 && f.wire_type == 2 && !f.raw.is_empty())
                    .map(|f| hex_encode(&f.raw));
                let step_bids: Vec<String> = at_fields
                    .iter()
                    .filter(|f| f.field_num == 2 && f.wire_type == 2 && !f.raw.is_empty())
                    .map(|f| hex_encode(&f.raw))
                    .collect();

                if let Some(ref um_id) = um_bid
                    && let Some(um_bytes) = blobs.get(um_id)
                {
                    let um_fields = decode_fields(um_bytes).unwrap_or_default();
                    let mut um_text = um_fields
                        .iter()
                        .find(|f| f.field_num == 1 && f.wire_type == 2)
                        .map(|f| String::from_utf8_lossy(&f.raw).into_owned())
                        .unwrap_or_default();
                    if um_text.is_empty()
                        && let Some(text_bid) = um_fields
                            .iter()
                            .find(|f| f.field_num == 18 && f.wire_type == 2 && !f.raw.is_empty())
                            .map(|f| hex_encode(&f.raw))
                        && let Some(tb) = blobs.get(&text_bid)
                    {
                        um_text = String::from_utf8_lossy(tb).into_owned();
                    }
                    let cleaned_um = clean_cursor_user_text(&um_text);
                    if !cleaned_um.is_empty() {
                        step_count += 1;
                        if first_user_prompt.is_empty() {
                            first_user_prompt = cleaned_um.clone();
                        }
                        last_user_prompt = cleaned_um.clone();
                        if include_turns {
                            turns.push(("user".to_string(), cleaned_um));
                        }
                    }
                }

                for s_bid in step_bids {
                    let Some(s_bytes) = blobs.get(&s_bid) else {
                        continue;
                    };
                    let Ok(s_fields) = decode_fields(s_bytes) else {
                        continue;
                    };
                    let asst_raw = s_fields
                        .iter()
                        .find(|f| f.field_num == 1 && f.wire_type == 2)
                        .map(|f| f.raw.as_slice());
                    let tool_raw = s_fields
                        .iter()
                        .find(|f| f.field_num == 2 && f.wire_type == 2);
                    let think_raw = s_fields
                        .iter()
                        .find(|f| f.field_num == 3 && f.wire_type == 2);

                    if let Some(ar) = asst_raw {
                        let a_fields = decode_fields(ar).unwrap_or_default();
                        let a_text = a_fields
                            .iter()
                            .find(|f| f.field_num == 1 && f.wire_type == 2)
                            .map(|f| String::from_utf8_lossy(&f.raw).trim().to_string())
                            .unwrap_or_default();
                        if !a_text.is_empty() {
                            step_count += 1;
                            if include_turns {
                                turns.push(("assistant".to_string(), a_text));
                            }
                        }
                    } else if tool_raw.is_some() || think_raw.is_some() {
                        step_count += 1;
                    }
                }
            } else if shell_turn_raw.is_some() {
                step_count += 1;
            }
        }
    }

    let mut title = if !raw_name.is_empty() && raw_name != "New Agent" {
        raw_name.clone()
    } else {
        String::new()
    };
    if title.is_empty() && !last_user_prompt.is_empty() {
        let first_user = turns
            .iter()
            .find(|(r, _)| r == "user")
            .map(|(_, t)| t.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(if !first_user_prompt.is_empty() {
                &first_user_prompt
            } else {
                &last_user_prompt
            });
        let first_line = first_user.lines().next().unwrap_or("");
        title = truncate_chars(first_line, 80);
    }
    if title.is_empty() {
        title = "(untitled)".to_string();
    }

    let mtime = file_mtime_secs(db_path).unwrap_or(0.0);
    let created_at = created_ms
        .filter(|&ms| ms > 0.0)
        .map(|ms| iso_from_mtime(ms / 1000.0))
        .unwrap_or_default();

    Some(CursorStoreInfo {
        id: agent_id,
        db_path: db_path.to_path_buf(),
        title,
        raw_name,
        is_subagent,
        turn_count,
        turn_blob_ids,
        step_count,
        blob_count: blobs.len(),
        latest_root_blob_id: latest_root_hex,
        blobs_sha256: hex_encode(&sig_hasher.finalize()),
        mtime,
        updated_at: iso_from_mtime(mtime),
        created_at,
        last_used_model: meta
            .get("lastUsedModel")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        turns,
        first_user_prompt,
        last_user_prompt: if last_user_prompt.is_empty() {
            String::new()
        } else {
            summarize_one_line(&last_user_prompt, 200)
        },
        cwd: String::new(),
        cwd_md5: String::new(),
    })
}

fn decode_cursor_dbs_batch(
    paths: Vec<PathBuf>,
    sig_cache: &mut BTreeMap<String, CursorSigCacheEntry>,
    recent_write_window_s: f64,
) -> (HashMap<PathBuf, Option<CursorStoreInfo>>, bool) {
    let mut results = HashMap::with_capacity(paths.len());
    let mut misses = Vec::new();
    let mut dirty = false;

    for p in paths {
        let pkey = p.to_string_lossy().into_owned();
        let st_opt = stat_sqlite_db(&p);
        let recently_mod = is_path_recently_modified(&p, recent_write_window_s);
        if let Some(st) = st_opt
            && !recently_mod
            && let Some(c) = sig_cache.get(&pkey)
            && c.matches_stat(st)
        {
            let mtime = (st.mtime_ns as f64) * 1e-9;
            results.insert(
                p.clone(),
                Some(CursorStoreInfo {
                    id: c.id.clone(),
                    db_path: p,
                    title: c.title.clone(),
                    raw_name: c.raw_name.clone(),
                    is_subagent: c.is_subagent,
                    turn_count: c.turn_count,
                    turn_blob_ids: c.turn_blob_ids.clone(),
                    step_count: c.step_count,
                    blob_count: c.blob_count,
                    latest_root_blob_id: c.latest_root_blob_id.clone(),
                    blobs_sha256: c.blobs_sha256.clone(),
                    mtime,
                    updated_at: iso_from_mtime(mtime),
                    created_at: c.created_at.clone(),
                    last_used_model: c.last_used_model.clone(),
                    turns: Vec::new(),
                    first_user_prompt: c.first_user_prompt.clone(),
                    last_user_prompt: c.last_user_prompt.clone(),
                    cwd: String::new(),
                    cwd_md5: String::new(),
                }),
            );
            continue;
        }
        misses.push((p, pkey, st_opt, recently_mod));
    }

    if !misses.is_empty() {
        let computed = parallel_map(misses, |(p, pkey, st_opt, recently_mod)| {
            let info = decode_cursor_store_db(&p, false);
            (p, pkey, st_opt, recently_mod, info)
        });
        for (p, pkey, st_opt, recently_mod, info) in computed {
            if let (Some(st), Some(i)) = (st_opt, &info)
                && !recently_mod
            {
                sig_cache.insert(
                    pkey,
                    CursorSigCacheEntry {
                        mtime_ns: st.mtime_ns,
                        size: st.size,
                        wal_mtime_ns: st.wal_mtime_ns,
                        wal_size: st.wal_size,
                        sqlite_change_counter: st.sqlite_change_counter,
                        id: i.id.clone(),
                        title: i.title.clone(),
                        raw_name: i.raw_name.clone(),
                        is_subagent: i.is_subagent,
                        turn_count: i.turn_count,
                        turn_blob_ids: i.turn_blob_ids.clone(),
                        step_count: i.step_count,
                        blob_count: i.blob_count,
                        latest_root_blob_id: i.latest_root_blob_id.clone(),
                        blobs_sha256: i.blobs_sha256.clone(),
                        created_at: i.created_at.clone(),
                        last_used_model: i.last_used_model.clone(),
                        first_user_prompt: i.first_user_prompt.clone(),
                        last_user_prompt: i.last_user_prompt.clone(),
                    },
                );
                dirty = true;
            }
            results.insert(p, info);
        }
    }

    (results, dirty)
}

pub fn read_cursor_acp_meta(session_dir: &Path) -> Map<String, Value> {
    let meta_path = session_dir.join("meta.json");
    let Ok(text) = fs::read_to_string(meta_path) else {
        return Map::new();
    };
    serde_json::from_str::<Value>(&text)
        .ok()
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

fn write_cursor_acp_meta(session_dir: &Path, cwd: &str, title: Option<&str>) -> Result<(), String> {
    fs::create_dir_all(session_dir).map_err(|e| e.to_string())?;
    let mut payload = Map::new();
    payload.insert("schemaVersion".to_string(), json!(1));
    payload.insert("cwd".to_string(), Value::String(abspath_lossy(cwd)));
    if let Some(t) = title.map(str::trim)
        && !t.is_empty()
        && t != "(untitled)"
        && t != "New Agent"
    {
        payload.insert("title".to_string(), Value::String(t.to_string()));
    }
    let bytes = serde_json::to_vec(&Value::Object(payload)).map_err(|e| e.to_string())?;
    atomic_write_file(&session_dir.join("meta.json"), &bytes, 0o600)
}

pub fn read_cursor_jsonl_transcript(
    jsonl_path: &Path,
) -> Result<(String, Vec<(String, String)>), String> {
    let fh = File::open(jsonl_path).map_err(|e| e.to_string())?;
    let reader = BufReader::new(fh);
    let mut turns = Vec::new();
    let mut title = String::new();
    for line in reader.lines().map_while(Result::ok) {
        if line.trim().is_empty() {
            continue;
        }
        let Ok(obj) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let Some(map) = obj.as_object() else {
            continue;
        };
        let role = map.get("role").and_then(Value::as_str).unwrap_or("");
        if role != "user" && role != "assistant" {
            continue;
        }
        let Some(msg) = map.get("message").and_then(Value::as_object) else {
            continue;
        };
        let mut text_parts = Vec::new();
        match msg.get("content") {
            Some(Value::String(s)) => text_parts.push(s.clone()),
            Some(Value::Array(arr)) => {
                for block in arr {
                    if let Some(s) = block.as_str() {
                        text_parts.push(s.to_string());
                    } else if let Some(bobj) = block.as_object()
                        && bobj.get("type").and_then(Value::as_str) == Some("text")
                        && let Some(t) = bobj.get("text").and_then(Value::as_str)
                    {
                        let trimmed = t.trim();
                        if !trimmed.is_empty() {
                            text_parts.push(trimmed.to_string());
                        }
                    }
                }
            }
            _ => {}
        }
        let mut combined = text_parts.join("\n").trim().to_string();
        if role == "user" {
            combined = clean_cursor_user_text(&combined);
        }
        if !combined.is_empty() {
            if title.is_empty() && role == "user" {
                let first_line = combined.lines().next().unwrap_or("");
                title = truncate_chars(first_line, 80);
            }
            turns.push((role.to_string(), combined));
        }
    }
    Ok((
        if title.is_empty() {
            "(untitled)".to_string()
        } else {
            title
        },
        turns,
    ))
}

fn cursor_sig_value(info: &CursorStoreInfo) -> Value {
    json!({
        "turn_count": info.turn_count,
        "step_count": info.step_count,
        "latest_root_blob_id": info.latest_root_blob_id,
        "blobs_sha256": info.blobs_sha256,
    })
}

fn cursor_sig_matches(info: &CursorStoreInfo, wm: Option<&Value>) -> bool {
    let Some(obj) = wm.and_then(Value::as_object) else {
        return false;
    };
    obj.get("blobs_sha256")
        .and_then(Value::as_str)
        .unwrap_or("")
        == info.blobs_sha256
        && obj
            .get("latest_root_blob_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            == info.latest_root_blob_id
}

fn copy_cursor_store_db_with_id(
    src_db: &Path,
    dst_db: &Path,
    new_agent_id: &str,
    new_name: Option<&str>,
) -> Result<(), String> {
    if let Some(parent) = dst_db.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let fname = dst_db
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "store.db".to_string());
    let tmp_db = dst_db
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(format!(".{fname}.fork.{}", std::process::id()));

    let res = (|| -> Result<(), String> {
        let src_con = open_sqlite_ro(src_db).map_err(|e| e.to_string())?;
        let mut tmp_con = open_sqlite_rw(&tmp_db, 10).map_err(|e| e.to_string())?;
        sqlite_backup_conn(&src_con, &mut tmp_con)?;
        if let Ok(raw_meta) = tmp_con.query_row("SELECT value FROM meta WHERE key = '0'", [], |r| {
            r.get::<_, String>(0)
        }) {
            let trimmed = raw_meta.trim();
            let (hex_encoded, parsed) = if let Some(decoded) =
                hex_decode(trimmed).and_then(|b| String::from_utf8(b).ok())
            {
                (true, serde_json::from_str::<Value>(&decoded).ok())
            } else {
                (false, serde_json::from_str::<Value>(trimmed).ok())
            };
            if let Some(Value::Object(mut meta)) = parsed {
                meta.insert(
                    "agentId".to_string(),
                    Value::String(new_agent_id.to_string()),
                );
                if let Some(nm) = new_name {
                    meta.insert("name".to_string(), Value::String(nm.to_string()));
                }
                let encoded_json =
                    serde_json::to_string(&Value::Object(meta)).map_err(|e| e.to_string())?;
                let new_val = if hex_encoded {
                    hex_encode(encoded_json.as_bytes())
                } else {
                    encoded_json
                };
                tmp_con
                    .execute("UPDATE meta SET value = ?1 WHERE key = '0'", [&new_val])
                    .map_err(|e| e.to_string())?;
            }
        }
        if dst_db.exists() && !is_symlink(dst_db) {
            let mut dst_con = open_sqlite_rw(dst_db, 10).map_err(|e| e.to_string())?;
            sqlite_backup_conn(&tmp_con, &mut dst_con)?;
            let _ = dst_con.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)");
            drop(dst_con);
            drop(tmp_con);
            drop(src_con);
            let _ = fs::remove_file(&tmp_db);
            let _ = fs::set_permissions(dst_db, fs::Permissions::from_mode(0o600));
            preserve_db_mtime(src_db, dst_db);
            return Ok(());
        }
        drop(tmp_con);
        drop(src_con);
        let _ = fs::set_permissions(&tmp_db, fs::Permissions::from_mode(0o600));
        fs::rename(&tmp_db, dst_db).map_err(|e| e.to_string())?;
        preserve_db_mtime(src_db, dst_db);
        Ok(())
    })();

    if res.is_err() {
        let _ = fs::remove_file(&tmp_db);
    }
    res
}

fn is_cursor_session_active(
    info: &CursorStoreInfo,
    active_t3_native_ids: &HashSet<String>,
    recent_write_window_s: f64,
) -> Option<&'static str> {
    if active_t3_native_ids.contains(&info.id) {
        return Some("active run in T3 Code");
    }
    if is_path_recently_modified(&info.db_path, recent_write_window_s) {
        return Some("session database was just modified");
    }
    None
}

fn has_cursor_forked_title_suffix(title: &str) -> bool {
    let t = title.trim();
    t.ends_with(" (cursor-cli)") || t.ends_with(" (cursor-acp)")
}

pub struct CursorSyncOptions<'a> {
    pub direction: &'a str,
    pub workspace_filter: Option<&'a str>,
    pub include_empty: bool,
    pub recent_write_window_s: f64,
    pub dry_run: bool,
}

pub fn sync_cursor_stores(
    cursor_dir: &Path,
    base_dir: &Path,
    state_file: &Path,
    opts: &CursorSyncOptions<'_>,
) -> Result<Value, String> {
    let chats_root = cursor_dir.join("chats");
    let acp_root = cursor_dir.join("acp-sessions");
    let mut synced: Vec<Value> = Vec::new();
    let mut forked: Vec<Value> = Vec::new();
    let mut up_to_date = 0usize;
    let mut skipped_empty = 0usize;
    let skipped_internal = 0usize;
    let mut skipped_active = 0usize;
    let mut warnings: Vec<String> = Vec::new();

    let md5_map = build_cursor_cwd_md5_map(base_dir, cursor_dir, opts.workspace_filter);
    let target_ws = opts.workspace_filter.map(realpath_lossy);
    let mut unreadable_sids = HashSet::new();
    let (_, active_t3_native_ids) = read_active_t3_runs(base_dir);
    let (_, t3_by_native) = read_t3_provider_thread_info(base_dir);
    let mut t3_run_backed_sids: HashSet<String> = HashSet::new();
    let mut t3_native_titles: HashMap<String, String> = HashMap::new();
    for ((_, native_id), info) in &t3_by_native {
        if info.total_runs > 0 || !info.is_current_native {
            t3_run_backed_sids.insert(native_id.clone());
        }
        if info.is_current_native && !info.title.is_empty() && info.title != "(untitled)" {
            t3_native_titles
                .entry(native_id.clone())
                .or_insert_with(|| info.title.clone());
        }
    }
    for ((_, native_id), info) in &t3_by_native {
        if !info.is_current_native && !info.title.is_empty() && info.title != "(untitled)" {
            t3_native_titles
                .entry(native_id.clone())
                .or_insert_with(|| info.title.clone());
        }
    }

    let mut state = SyncState::load(state_file)?;
    let mut sig_cache = state.load_cursor_sig_cache();

    // Collect all candidate store.db paths first so we decode them in one parallel stat-cached pass!
    let mut cli_paths: Vec<(String, String, String, PathBuf)> = Vec::new();
    if let Ok(ws_entries) = fs::read_dir(&chats_root) {
        let mut ws_dirs: Vec<PathBuf> = ws_entries.flatten().map(|e| e.path()).collect();
        ws_dirs.sort();
        for ws_dir in ws_dirs {
            if !ws_dir.is_dir() {
                continue;
            }
            let ws_hash = ws_dir
                .file_name()
                .map(|n| n.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            let resolved_cwd = md5_map.get(&ws_hash).cloned().unwrap_or_default();
            if let Some(ref tws) = target_ws {
                if !resolved_cwd.is_empty() && realpath_lossy(&resolved_cwd) != *tws {
                    continue;
                }
                if resolved_cwd.is_empty() && ws_hash != cursor_cwd_md5(tws) {
                    continue;
                }
            }
            if let Ok(sess_entries) = fs::read_dir(&ws_dir) {
                let mut sess_dirs: Vec<PathBuf> =
                    sess_entries.flatten().map(|e| e.path()).collect();
                sess_dirs.sort();
                for sess_dir in sess_dirs {
                    if !sess_dir.is_dir() {
                        continue;
                    }
                    let db_path = sess_dir.join("store.db");
                    if db_path.is_file() {
                        let dir_name = sess_dir
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        cli_paths.push((ws_hash.clone(), resolved_cwd.clone(), dir_name, db_path));
                    }
                }
            }
        }
    }

    let mut acp_paths: Vec<(PathBuf, String, PathBuf)> = Vec::new();
    if let Ok(sess_entries) = fs::read_dir(&acp_root) {
        let mut sess_dirs: Vec<PathBuf> = sess_entries.flatten().map(|e| e.path()).collect();
        sess_dirs.sort();
        for sess_dir in sess_dirs {
            if !sess_dir.is_dir() {
                continue;
            }
            let db_path = sess_dir.join("store.db");
            if db_path.is_file() {
                let dir_name = sess_dir
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                acp_paths.push((sess_dir, dir_name, db_path));
            }
        }
    }

    let all_db_paths: Vec<PathBuf> = cli_paths
        .iter()
        .map(|(_, _, _, p)| p.clone())
        .chain(acp_paths.iter().map(|(_, _, p)| p.clone()))
        .collect();
    let (decoded_map, sig_cache_dirty) =
        decode_cursor_dbs_batch(all_db_paths, &mut sig_cache, opts.recent_write_window_s);

    let mut cli_sessions: HashMap<String, CursorStoreInfo> = HashMap::new();
    for (ws_hash, resolved_cwd, dir_name, db_path) in cli_paths {
        let Some(Some(mut info)) = decoded_map.get(&db_path).cloned() else {
            unreadable_sids.insert(dir_name);
            warnings.push(format!(
                "Skipping unreadable Cursor CLI database {}.",
                db_path.display()
            ));
            continue;
        };
        if info.is_subagent {
            continue;
        }
        info.cwd = resolved_cwd;
        info.cwd_md5 = ws_hash;
        let sid = info.id.clone();
        let replace = cli_sessions
            .get(&sid)
            .is_none_or(|prev| info.mtime > prev.mtime);
        if replace {
            cli_sessions.insert(sid, info);
        }
    }

    let mut acp_sessions: HashMap<String, CursorStoreInfo> = HashMap::new();
    for (sess_dir, dir_name, db_path) in acp_paths {
        let Some(Some(mut info)) = decoded_map.get(&db_path).cloned() else {
            unreadable_sids.insert(dir_name);
            warnings.push(format!(
                "Skipping unreadable Cursor ACP database {}.",
                db_path.display()
            ));
            continue;
        };
        if info.is_subagent {
            continue;
        }
        let meta = read_cursor_acp_meta(&sess_dir);
        let cwd = meta
            .get("cwd")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("")
            .to_string();
        if let Some(ref tws) = target_ws
            && (cwd.is_empty() || realpath_lossy(&cwd) != *tws)
        {
            continue;
        }
        info.cwd = cwd;
        let meta_title = meta
            .get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        if !meta_title.is_empty() && info.title == "(untitled)" {
            info.title = meta_title.to_string();
        }
        acp_sessions.insert(info.id.clone(), info);
    }

    let mut cursor_wm: Map<String, Value> = state
        .object_section("cursor_stores")
        .cloned()
        .unwrap_or_default();
    let mut cursor_forks: Map<String, Value> = state
        .object_section("cursor_forks")
        .cloned()
        .unwrap_or_default();
    let mut cursor_forked_acp: Map<String, Value> = state
        .object_section("cursor_forked_acp_sids")
        .cloned()
        .unwrap_or_default();
    let mut state_dirty = false;

    // Deterministic one-way fork recovery: even if state.json was deleted after a one-way
    // `from-t3` or `to-t3` fork, recognize the deterministic `derive_fork_cid` twin on disk so
    // a subsequent `two-way` sync resolves cleanly without creating a 3rd duplicate-of-duplicate.
    for (orig_sid, ai) in &acp_sessions {
        let cand_fork = derive_fork_cid("cursor-acp", orig_sid, &ai.blobs_sha256);
        if !acp_sessions.contains_key(&cand_fork)
            && cli_sessions
                .get(&cand_fork)
                .is_some_and(|ex| ex.blobs_sha256 == ai.blobs_sha256)
            && !cursor_forks.contains_key(&cand_fork)
        {
            cursor_forks.insert(
                cand_fork,
                json!({
                    "origin_sid": orig_sid,
                    "origin_side": "cursor-acp",
                    "origin_sha": ai.blobs_sha256,
                }),
            );
            state_dirty = true;
        }
    }
    for (orig_sid, ci) in &cli_sessions {
        let cand_fork = derive_fork_cid("cursor-cli", orig_sid, &ci.blobs_sha256);
        if !cli_sessions.contains_key(&cand_fork)
            && acp_sessions
                .get(&cand_fork)
                .is_some_and(|ex| ex.blobs_sha256 == ci.blobs_sha256)
            && !cursor_forks.contains_key(&cand_fork)
        {
            cursor_forks.insert(
                cand_fork,
                json!({
                    "origin_sid": orig_sid,
                    "origin_side": "cursor-cli",
                    "origin_sha": ci.blobs_sha256,
                }),
            );
            state_dirty = true;
        }
    }

    let mut all_sids: BTreeSet<String> = cli_sessions.keys().cloned().collect();
    all_sids.extend(acp_sessions.keys().cloned());
    let mut handled_sids: HashSet<String> = HashSet::new();

    for sid in all_sids {
        if unreadable_sids.contains(&sid) || handled_sids.contains(&sid) {
            continue;
        }
        let cli_info = cli_sessions.get(&sid);
        let acp_info = acp_sessions.get(&sid);
        let present: Vec<&CursorStoreInfo> = [cli_info, acp_info].into_iter().flatten().collect();
        if present.is_empty() {
            continue;
        }
        let max_turns = present.iter().map(|x| x.turn_count).max().unwrap_or(0);
        let best_title = present
            .iter()
            .find(|x| x.title != "(untitled)")
            .map(|x| x.title.as_str())
            .unwrap_or("(untitled)")
            .to_string();
        if !opts.include_empty && max_turns == 0 && best_title == "(untitled)" {
            skipped_empty += 1;
            continue;
        }

        if let Some(reason) = present.iter().find_map(|item| {
            is_cursor_session_active(item, &active_t3_native_ids, opts.recent_write_window_s)
        }) {
            skipped_active += 1;
            warnings.push(format!(
                "Skipping active Cursor session {sid} ({best_title}): {reason}."
            ));
            continue;
        }

        let wm_entry = cursor_wm.get(&sid).and_then(Value::as_object);
        let cli_wm = wm_entry.and_then(|m| m.get("cursor-cli"));
        let acp_wm = wm_entry.and_then(|m| m.get("cursor-acp"));

        let (winner_label, target_label): (&str, &str) = match (cli_info, acp_info) {
            (Some(ci), None) => {
                // Prevent duplicate-of-duplicate: if `sid` on cursor-cli was created by an earlier
                // one-way `from-t3` fork of `acp/origin_sid` and `acp/origin_sid` still holds the
                // same conversation, do NOT copy `sid` back onto cursor-acp.
                if let Some(fk) = cursor_forks.get(&sid).and_then(Value::as_object)
                    && fk.get("origin_side").and_then(Value::as_str) == Some("cursor-acp")
                    && let Some(orig) = fk.get("origin_sid").and_then(Value::as_str)
                    && let Some(orig_acp) = acp_sessions.get(orig)
                    && orig_acp.blobs_sha256 == ci.blobs_sha256
                {
                    up_to_date += 1;
                    continue;
                }
                if matches!(opts.direction, "two-way" | "to-t3") {
                    ("cursor-cli", "cursor-acp")
                } else {
                    up_to_date += 1;
                    continue;
                }
            }
            (None, Some(ai)) => {
                // Symmetrically, if `sid` on cursor-acp was created by an earlier one-way `to-t3`
                // fork of `cli/origin_sid` and `cli/origin_sid` still holds the same conversation,
                // do NOT copy `sid` back onto cursor-cli.
                if let Some(fk) = cursor_forks.get(&sid).and_then(Value::as_object)
                    && fk.get("origin_side").and_then(Value::as_str) == Some("cursor-cli")
                    && let Some(orig) = fk.get("origin_sid").and_then(Value::as_str)
                    && let Some(orig_cli) = cli_sessions.get(orig)
                    && orig_cli.blobs_sha256 == ai.blobs_sha256
                {
                    up_to_date += 1;
                    continue;
                }
                if matches!(opts.direction, "two-way" | "from-t3") {
                    ("cursor-acp", "cursor-cli")
                } else {
                    up_to_date += 1;
                    continue;
                }
            }
            (Some(ci), Some(ai)) => {
                if ci.blobs_sha256 == ai.blobs_sha256
                    && ci.latest_root_blob_id == ai.latest_root_blob_id
                {
                    if !opts.dry_run {
                        let new_wm = json!({
                            "cursor-cli": cursor_sig_value(ci),
                            "cursor-acp": cursor_sig_value(ai),
                        });
                        if cursor_wm.get(&sid) != Some(&new_wm) {
                            cursor_wm.insert(sid.clone(), new_wm);
                            state_dirty = true;
                        }
                    }
                    up_to_date += 1;
                    continue;
                }

                let both_wm = cli_wm
                    .and_then(Value::as_object)
                    .is_some_and(|m| !m.is_empty())
                    && acp_wm
                        .and_then(Value::as_object)
                        .is_some_and(|m| !m.is_empty());
                let cli_changed = !cursor_sig_matches(ci, cli_wm);
                let acp_changed = !cursor_sig_matches(ai, acp_wm);

                let resolved = if both_wm && cli_changed && !acp_changed {
                    Some(("cursor-cli", "cursor-acp"))
                } else if both_wm && acp_changed && !cli_changed {
                    Some(("cursor-acp", "cursor-cli"))
                } else {
                    let items = [
                        ("cursor-cli", ci.turn_blob_ids.clone()),
                        ("cursor-acp", ai.turn_blob_ids.clone()),
                    ];
                    match find_unique_prefix_superset(&items) {
                        Some(0) => Some(("cursor-cli", "cursor-acp")),
                        Some(1) => Some(("cursor-acp", "cursor-cli")),
                        _ => None,
                    }
                };

                // Do not overwrite a cursor-acp DB underneath a live T3 thread that already has T3
                // runs (`total_runs > 0`); fork the progressed cursor-cli copy instead so T3 keeps
                // its existing thread consistent and imports the CLI continuation as a second thread.
                let resolved = if opts.direction != "from-t3"
                    && resolved == Some(("cursor-cli", "cursor-acp"))
                    && t3_run_backed_sids.contains(&sid)
                {
                    None
                } else {
                    resolved
                };

                let Some((w, t)) = resolved else {
                    // Diverged Cursor session: keep BOTH copies under distinct UUIDs.
                    let cwd = if !ai.cwd.is_empty() {
                        ai.cwd.clone()
                    } else {
                        ci.cwd.clone()
                    };
                    if cwd.is_empty() {
                        warnings.push(format!(
                            "Skipping diverged Cursor session {sid} ({best_title}): workspace path is unknown; \
                             pass --workspace <path> to fork cleanly."
                        ));
                        continue;
                    }
                    if opts.direction == "from-t3" {
                        let fork_sid = derive_fork_cid("cursor-acp", &sid, &ai.blobs_sha256);
                        if cli_sessions
                            .get(&fork_sid)
                            .is_some_and(|existing| existing.blobs_sha256 == ai.blobs_sha256)
                        {
                            up_to_date += 1;
                            continue;
                        }
                        let fork_title = if ai.title.contains("(cursor-acp)") {
                            ai.title.clone()
                        } else {
                            format!("{} (cursor-acp)", ai.title)
                        };
                        let dst_cli_db = chats_root
                            .join(cursor_cwd_md5(&cwd))
                            .join(&fork_sid)
                            .join("store.db");
                        if !opts.dry_run {
                            if let Err(e) = copy_cursor_store_db_with_id(
                                &ai.db_path,
                                &dst_cli_db,
                                &fork_sid,
                                Some(&fork_title),
                            ) {
                                warnings.push(format!("Skipping Cursor session {sid}: {e}"));
                                continue;
                            }
                            cursor_forks.insert(
                                fork_sid.clone(),
                                json!({
                                    "origin_sid": sid,
                                    "origin_side": "cursor-acp",
                                    "origin_sha": ai.blobs_sha256,
                                }),
                            );
                            state_dirty = true;
                        }
                        forked.push(json!({
                            "original_conversation_id": sid,
                            "new_conversation_id": fork_sid,
                            "title": fork_title,
                            "from": "cursor-acp",
                            "to": ["cursor-cli"],
                            "turn_count": ai.turn_count,
                            "step_count": ai.step_count,
                        }));
                        continue;
                    }

                    let fork_sid = derive_fork_cid("cursor-cli", &sid, &ci.blobs_sha256);
                    if opts.direction == "to-t3"
                        && acp_sessions
                            .get(&fork_sid)
                            .is_some_and(|existing| existing.blobs_sha256 == ci.blobs_sha256)
                    {
                        up_to_date += 1;
                        continue;
                    }
                    let base_cli_title = if ci.title != "(untitled)" {
                        ci.title.clone()
                    } else {
                        t3_native_titles
                            .get(&sid)
                            .cloned()
                            .unwrap_or_else(|| ci.title.clone())
                    };
                    let fork_title = if base_cli_title.contains("(cursor-cli)") {
                        base_cli_title
                    } else {
                        format!("{base_cli_title} (cursor-cli)")
                    };
                    let acp_fork_dir = acp_root.join(&fork_sid);
                    let cli_fork_db = chats_root
                        .join(cursor_cwd_md5(&cwd))
                        .join(&fork_sid)
                        .join("store.db");
                    if !opts.dry_run {
                        if let Err(e) = copy_cursor_store_db_with_id(
                            &ci.db_path,
                            &acp_fork_dir.join("store.db"),
                            &fork_sid,
                            Some(&fork_title),
                        )
                        .and_then(|_| write_cursor_acp_meta(&acp_fork_dir, &cwd, Some(&fork_title)))
                        {
                            warnings.push(format!("Skipping Cursor session {sid}: {e}"));
                            continue;
                        }
                        cursor_forked_acp.insert(
                            fork_sid.clone(),
                            json!({
                                "origin_sid": sid,
                                "title": fork_title,
                            }),
                        );
                        if opts.direction == "two-way" {
                            if let Err(e) = copy_cursor_store_db_with_id(
                                &ci.db_path,
                                &cli_fork_db,
                                &fork_sid,
                                Some(&fork_title),
                            )
                            .and_then(|_| sqlite_backup_copy(&ai.db_path, &ci.db_path))
                            {
                                warnings.push(format!("Skipping Cursor session {sid}: {e}"));
                                continue;
                            }
                            // If a prior one-way `from-t3` run had already forked `acp/sid` onto CLI
                            // under `prior_acp_fork`, clean up that redundant one-way copy now that
                            // `cli/sid` holds `acp/sid` and `cli/fork_sid` holds `cli`'s branch.
                            let prior_acp_fork =
                                derive_fork_cid("cursor-acp", &sid, &ai.blobs_sha256);
                            if prior_acp_fork != fork_sid
                                && cursor_forks
                                    .get(&prior_acp_fork)
                                    .and_then(Value::as_object)
                                    .is_some_and(|fk| {
                                        fk.get("origin_sid").and_then(Value::as_str)
                                            == Some(sid.as_str())
                                            && fk.get("origin_side").and_then(Value::as_str)
                                                == Some("cursor-acp")
                                    })
                                && cli_sessions
                                    .get(&prior_acp_fork)
                                    .is_some_and(|ex| ex.blobs_sha256 == ai.blobs_sha256)
                            {
                                let _ = fs::remove_dir_all(
                                    chats_root.join(cursor_cwd_md5(&cwd)).join(&prior_acp_fork),
                                );
                                cursor_forks.remove(&prior_acp_fork);
                                handled_sids.insert(prior_acp_fork);
                            }
                            cursor_forks.remove(&fork_sid);
                            handled_sids.insert(fork_sid.clone());
                            let fork_sig =
                                decode_cursor_store_db(&acp_fork_dir.join("store.db"), false)
                                    .map(|i| cursor_sig_value(&i))
                                    .unwrap_or_else(|| cursor_sig_value(ci));
                            let acp_sig = cursor_sig_value(ai);
                            cursor_wm.insert(
                                fork_sid.clone(),
                                json!({ "cursor-cli": fork_sig, "cursor-acp": fork_sig }),
                            );
                            cursor_wm.insert(
                                sid.clone(),
                                json!({ "cursor-cli": acp_sig, "cursor-acp": acp_sig }),
                            );
                            state_dirty = true;
                        } else {
                            cursor_forks.insert(
                                fork_sid.clone(),
                                json!({
                                    "origin_sid": sid,
                                    "origin_side": "cursor-cli",
                                    "origin_sha": ci.blobs_sha256,
                                }),
                            );
                            state_dirty = true;
                        }
                    }
                    forked.push(json!({
                        "original_conversation_id": sid,
                        "new_conversation_id": fork_sid,
                        "title": fork_title,
                        "from": "cursor-cli",
                        "to": if opts.direction == "two-way" {
                            json!(["cursor-acp", "cursor-cli"])
                        } else {
                            json!(["cursor-acp"])
                        },
                        "turn_count": ci.turn_count,
                        "step_count": ci.step_count,
                    }));
                    continue;
                };

                if opts.direction == "to-t3" && t == "cursor-cli" {
                    up_to_date += 1;
                    continue;
                }
                if opts.direction == "from-t3" && t == "cursor-acp" {
                    up_to_date += 1;
                    continue;
                }
                (w, t)
            }
            (None, None) => continue,
        };

        let src_info = if winner_label == "cursor-cli" {
            cli_info.unwrap()
        } else {
            acp_info.unwrap()
        };
        let cwd = if !src_info.cwd.is_empty() {
            src_info.cwd.clone()
        } else if let Some(ai) = acp_info
            && !ai.cwd.is_empty()
        {
            ai.cwd.clone()
        } else if let Some(ci) = cli_info
            && !ci.cwd.is_empty()
        {
            ci.cwd.clone()
        } else {
            String::new()
        };

        if target_label == "cursor-acp" {
            if cwd.is_empty() {
                warnings.push(format!(
                    "Skipping Cursor CLI session {sid} ({best_title}): could not map workspace MD5 \
                     '{}' to an absolute path for ACP meta.json. \
                     Pass --workspace <path> or register the workspace in T3 Code.",
                    src_info.cwd_md5
                ));
                continue;
            }
            let dst_dir = acp_root.join(&sid);
            let dst_db = dst_dir.join("store.db");
            if !opts.dry_run
                && let Err(e) = sqlite_backup_copy(&src_info.db_path, &dst_db)
                    .and_then(|_| write_cursor_acp_meta(&dst_dir, &cwd, Some(&best_title)))
            {
                warnings.push(format!("Skipping Cursor session {sid}: {e}"));
                continue;
            }
        } else {
            if cwd.is_empty() {
                warnings.push(format!(
                    "Skipping Cursor ACP session {sid} ({best_title}): ACP meta.json is missing cwd."
                ));
                continue;
            }
            let dst_db = chats_root
                .join(cursor_cwd_md5(&cwd))
                .join(&sid)
                .join("store.db");
            if !opts.dry_run
                && let Err(e) = sqlite_backup_copy(&src_info.db_path, &dst_db)
            {
                warnings.push(format!("Skipping Cursor session {sid}: {e}"));
                continue;
            }
        }

        if !opts.dry_run {
            let sig = cursor_sig_value(src_info);
            cursor_wm.insert(sid.clone(), json!({ "cursor-cli": sig, "cursor-acp": sig }));
            state_dirty = true;
        }
        synced.push(json!({
            "conversation_id": sid,
            "title": best_title,
            "step_count": src_info.step_count,
            "turn_count": src_info.turn_count,
            "cwd": cwd,
            "from": winner_label,
            "to": [target_label],
        }));
    }

    if !opts.dry_run && (state_dirty || sig_cache_dirty) {
        state
            .root
            .insert("cursor_stores".to_string(), Value::Object(cursor_wm));
        if !cursor_forks.is_empty() || state.root.contains_key("cursor_forks") {
            state
                .root
                .insert("cursor_forks".to_string(), Value::Object(cursor_forks));
        }
        if !cursor_forked_acp.is_empty() || state.root.contains_key("cursor_forked_acp_sids") {
            state.root.insert(
                "cursor_forked_acp_sids".to_string(),
                Value::Object(cursor_forked_acp),
            );
        }
        state.save_cursor_sig_cache(&sig_cache);
        let _ = state.save(state_file);
    }

    Ok(json!({
        "status": if opts.dry_run { "dry-run" } else { "ok" },
        "stores": [
            {"label": "cursor-cli", "path": chats_root.to_string_lossy()},
            {"label": "cursor-acp", "path": acp_root.to_string_lossy()},
        ],
        "synced": synced,
        "forked": forked,
        "up_to_date": up_to_date,
        "skipped_empty": skipped_empty,
        "skipped_internal": skipped_internal,
        "skipped_active": skipped_active,
        "warnings": warnings,
    }))
}

pub fn is_cursor_acp_instance(instance_id: &str, cfg: &Map<String, Value>) -> bool {
    if cfg.get("driver").and_then(Value::as_str) != Some("acpRegistry")
        || !cfg.get("enabled").and_then(Value::as_bool).unwrap_or(false)
    {
        return false;
    }
    let inner = cfg.get("config").and_then(Value::as_object);
    let cmd_path = inner
        .and_then(|m| m.get("commandPath"))
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    let cmd_base = if cmd_path.is_empty() {
        String::new()
    } else {
        Path::new(cmd_path)
            .file_name()
            .map(|n| n.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default()
    };
    let agent_id = inner
        .and_then(|m| m.get("agentId"))
        .and_then(Value::as_str)
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_default();
    let display = cfg
        .get("displayName")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    let inst_lower = instance_id.to_ascii_lowercase();
    matches!(cmd_base.as_str(), "agent" | "cursor-agent")
        || matches!(agent_id.as_str(), "cursor" | "grok-build")
        || inst_lower.contains("cursor")
        || display.contains("cursor")
        || inst_lower.contains("grok-build")
        || display.contains("grok build")
}

fn collect_cursor_workspace_paths(cursor_dir: &Path, base_dir: &Path) -> Vec<String> {
    let home = default_home();
    let excluded: HashSet<String> = [
        realpath_lossy("/"),
        realpath_lossy("/tmp"),
        realpath_lossy("/var/tmp"),
        realpath_lossy(&home.to_string_lossy()),
    ]
    .into_iter()
    .collect();
    let mut paths = Vec::new();
    let mut seen = HashSet::new();
    let mut add_path = |p_opt: Option<&str>| {
        let Some(p) = p_opt.map(str::trim).filter(|s| !s.is_empty()) else {
            return;
        };
        if !Path::new(p).is_absolute() || !Path::new(p).is_dir() {
            return;
        }
        let real = realpath_lossy(p);
        if excluded.contains(&real) || !seen.insert(real) {
            return;
        }
        paths.push(p.to_string());
    };

    let acp_root = cursor_dir.join("acp-sessions");
    if let Ok(entries) = fs::read_dir(&acp_root) {
        let mut dirs: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        dirs.sort();
        for dir in dirs {
            if dir.is_dir() {
                let meta = read_cursor_acp_meta(&dir);
                add_path(meta.get("cwd").and_then(Value::as_str));
            }
        }
    }

    let md5_map = build_cursor_cwd_md5_map(base_dir, cursor_dir, None);
    let chats_root = cursor_dir.join("chats");
    if let Ok(entries) = fs::read_dir(&chats_root) {
        let mut dirs: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        dirs.sort();
        for dir in dirs {
            if dir.is_dir() {
                let h = dir
                    .file_name()
                    .map(|n| n.to_string_lossy().to_ascii_lowercase())
                    .unwrap_or_default();
                add_path(md5_map.get(&h).map(String::as_str));
            }
        }
    }
    paths
}

pub struct CursorT3ImportOptions<'a> {
    pub updated_acp_sids: &'a HashSet<String>,
    pub forked_acp_sids: &'a HashSet<String>,
    pub refresh_acp_threads: bool,
    pub create_projects: bool,
    pub include_empty: bool,
    pub workspace_filter: Option<&'a str>,
    pub dry_run: bool,
    pub limit: usize,
    pub direct_t3_families: &'a HashSet<&'a str>,
    pub matrix: Option<&'a crate::config::SyncTargetMatrix>,
}

#[derive(Debug, Clone)]
struct CursorAcpWorkItem {
    inst_id: String,
    project_id: String,
    project_path: String,
    session_id: String,
    title: String,
    updated_at: String,
    pending_history: bool,
    needs_refresh: bool,
    existing_tid: Option<String>,
    local_steps: Option<usize>,
    local_sha: Option<String>,
}

pub fn sync_t3_cursor_acp_sessions(
    base_dir: &Path,
    cursor_dir: &Path,
    state_file: &Path,
    rpc: &mut LazyT3Rpc,
    budget: &TimeBudget,
    opts: &CursorT3ImportOptions<'_>,
) -> Result<Value, String> {
    let mut instances_out: Vec<String> = Vec::new();
    let mut projects_out: Vec<String> = Vec::new();
    let mut projects_added: Vec<String> = Vec::new();
    let mut candidates_out: Vec<Value> = Vec::new();
    let mut imported_threads: Vec<Value> = Vec::new();
    let mut refreshed_threads: Vec<Value> = Vec::new();
    let mut out_of_date_threads: Vec<Value> = Vec::new();
    let mut imported = 0usize;
    let mut refreshed = 0usize;
    let mut out_of_date = 0usize;
    let mut already_imported = 0usize;
    let mut failed = 0usize;
    let mut warnings: Vec<String> = Vec::new();

    let make_report = |status: &str,
                       instances: Vec<String>,
                       projects: Vec<String>,
                       projects_added: Vec<String>,
                       candidates: Vec<Value>,
                       imported_threads: Vec<Value>,
                       refreshed_threads: Vec<Value>,
                       out_of_date_threads: Vec<Value>,
                       imported: usize,
                       refreshed: usize,
                       out_of_date: usize,
                       already_imported: usize,
                       failed: usize,
                       warnings: Vec<String>| {
        json!({
            "status": status,
            "instances": instances,
            "projects": projects,
            "projects_added": projects_added,
            "candidates": candidates,
            "imported_threads": imported_threads,
            "refreshed_threads": refreshed_threads,
            "out_of_date_threads": out_of_date_threads,
            "imported": imported,
            "refreshed": refreshed,
            "out_of_date": out_of_date,
            "already_imported": already_imported,
            "failed": failed,
            "warnings": warnings,
        })
    };

    if !which("t3") {
        warnings.push("`t3` CLI is not installed on PATH.".to_string());
        return Ok(make_report(
            "skipped",
            instances_out,
            projects_out,
            projects_added,
            candidates_out,
            imported_threads,
            refreshed_threads,
            out_of_date_threads,
            0,
            0,
            0,
            0,
            0,
            warnings,
        ));
    }
    if !rpc.is_reachable() {
        warnings.push(
            "T3 Code server is not running locally; skipping Cursor ACP -> T3 sidebar import."
                .to_string(),
        );
        return Ok(make_report(
            "skipped",
            instances_out,
            projects_out,
            projects_added,
            candidates_out,
            imported_threads,
            refreshed_threads,
            out_of_date_threads,
            0,
            0,
            0,
            0,
            0,
            warnings,
        ));
    }

    let filter_real = opts.workspace_filter.map(realpath_lossy);
    let matches_filter = |path_str: &str| -> bool {
        match filter_real.as_deref() {
            None => true,
            Some(target) => realpath_lossy(path_str) == target,
        }
    };

    let mut projects = read_t3_projects(base_dir);
    let mut known_roots: HashSet<String> = projects
        .iter()
        .map(|p| realpath_lossy(&p.workspace_root))
        .collect();

    if opts.create_projects && !opts.dry_run {
        let mut added_any = false;
        for ws_path in collect_cursor_workspace_paths(cursor_dir, base_dir) {
            if !matches_filter(&ws_path) {
                continue;
            }
            let real = realpath_lossy(&ws_path);
            if known_roots.contains(&real) {
                continue;
            }
            match Command::new("t3")
                .args([
                    "project",
                    "add",
                    "--base-dir",
                    &base_dir.to_string_lossy(),
                    &ws_path,
                ])
                .output()
            {
                Ok(o) if o.status.success() => {
                    projects_added.push(ws_path);
                    known_roots.insert(real);
                    added_any = true;
                }
                Ok(o) => {
                    let msg = String::from_utf8_lossy(&o.stderr).trim().to_string();
                    let msg = if msg.is_empty() {
                        String::from_utf8_lossy(&o.stdout).trim().to_string()
                    } else {
                        msg
                    };
                    warnings.push(format!("Could not register project {ws_path}: {msg}"));
                }
                Err(e) => warnings.push(format!("Could not register project {ws_path}: {e}")),
            }
        }
        if added_any {
            projects = read_t3_projects(base_dir);
        }
    }

    let matching_projects: Vec<_> = projects
        .into_iter()
        .filter(|p| matches_filter(&p.workspace_root) && Path::new(&p.workspace_root).is_dir())
        .collect();
    projects_out = matching_projects
        .iter()
        .map(|p| p.workspace_root.clone())
        .collect();
    if matching_projects.is_empty() {
        warnings.push(
            "No matching T3 Code project is registered yet (re-run with --create-projects or `t3 project add <path>`)."
                .to_string(),
        );
        return Ok(make_report(
            "skipped",
            instances_out,
            projects_out,
            projects_added,
            candidates_out,
            imported_threads,
            refreshed_threads,
            out_of_date_threads,
            0,
            0,
            0,
            0,
            0,
            warnings,
        ));
    }

    let mut state = SyncState::load(state_file)?;
    let mut sig_cache = state.load_cursor_sig_cache();

    let mut acp_paths = Vec::new();
    let acp_root = cursor_dir.join("acp-sessions");
    if let Ok(entries) = fs::read_dir(&acp_root) {
        let mut dirs: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        dirs.sort();
        for dir in dirs {
            if dir.is_dir() {
                let db = dir.join("store.db");
                if db.is_file() {
                    acp_paths.push((dir, db));
                }
            }
        }
    }
    let db_only: Vec<PathBuf> = acp_paths.iter().map(|(_, p)| p.clone()).collect();
    let (decoded_map, sig_cache_dirty) = decode_cursor_dbs_batch(db_only, &mut sig_cache, 5.0);

    let mut acp_info_by_sid: HashMap<String, CursorStoreInfo> = HashMap::new();
    for (dir, db_path) in acp_paths {
        let Some(Some(mut info)) = decoded_map.get(&db_path).cloned() else {
            continue;
        };
        if info.is_subagent {
            continue;
        }
        let meta = read_cursor_acp_meta(&dir);
        let meta_title = meta
            .get("title")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("");
        if !meta_title.is_empty() && info.title == "(untitled)" {
            info.title = meta_title.to_string();
        }
        info.cwd = meta
            .get("cwd")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or("")
            .to_string();
        acp_info_by_sid.insert(info.id.clone(), info);
    }

    // Fast local settings check: if no Cursor ACP provider is enabled, skip RPC completely!
    let local_pi = read_t3_local_provider_instances(base_dir);
    let cursor_instances: Vec<String> = if let Some(ref pi) = local_pi {
        let mut list: Vec<String> = pi
            .iter()
            .filter_map(|(inst_id, cfg)| {
                cfg.as_object()
                    .filter(|obj| is_cursor_acp_instance(inst_id, obj))
                    .map(|_| inst_id.clone())
            })
            .collect();
        list.sort();
        list
    } else {
        match rpc.get_or_open().and_then(|s| s.get_settings_cached()) {
            Ok(settings) => {
                let mut list: Vec<String> = settings
                    .get("providerInstances")
                    .and_then(Value::as_object)
                    .map(|pi| {
                        pi.iter()
                            .filter_map(|(inst_id, cfg)| {
                                cfg.as_object()
                                    .filter(|obj| is_cursor_acp_instance(inst_id, obj))
                                    .map(|_| inst_id.clone())
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                list.sort();
                list
            }
            Err(e) => {
                warnings.push(format!("Could not read T3 settings for Cursor ACP: {e}"));
                return Ok(make_report(
                    "skipped",
                    instances_out,
                    projects_out,
                    projects_added,
                    candidates_out,
                    imported_threads,
                    refreshed_threads,
                    out_of_date_threads,
                    0,
                    0,
                    0,
                    0,
                    0,
                    warnings,
                ));
            }
        }
    };

    instances_out = cursor_instances.clone();
    if cursor_instances.is_empty() {
        if !acp_info_by_sid.is_empty() {
            warnings.push(
                "No enabled Cursor/Grok ACP provider is configured in T3 Code settings; \
                 skipping legacy Cursor ACP sidebar import (built-in Grok Build `driver: \"cursor\"` threads live natively in T3 Code)."
                    .to_string(),
            );
        }
        return Ok(make_report(
            "skipped",
            instances_out,
            projects_out,
            projects_added,
            candidates_out,
            imported_threads,
            refreshed_threads,
            out_of_date_threads,
            0,
            0,
            0,
            0,
            0,
            warnings,
        ));
    }

    let (t3_by_tid, t3_by_native) = read_t3_provider_thread_info(base_dir);
    let mut t3_cursor_state: Map<String, Value> = state
        .object_section("t3_cursor_acp")
        .cloned()
        .unwrap_or_default();
    let cursor_forked_acp_state: Map<String, Value> = state
        .object_section("cursor_forked_acp_sids")
        .cloned()
        .unwrap_or_default();
    let mut state_dirty = false;

    let proj_by_real: HashMap<String, (&str, &str)> = matching_projects
        .iter()
        .map(|p| {
            (
                realpath_lossy(&p.workspace_root),
                (p.id.as_str(), p.workspace_root.as_str()),
            )
        })
        .collect();

    let mut work_queue: Vec<CursorAcpWorkItem> = Vec::new();
    for inst_id in &cursor_instances {
        for local_info in acp_info_by_sid.values() {
            let sid = &local_info.id;
            if is_t3_ephemeral_workspace_uris(Some(&local_info.cwd)) {
                continue;
            }
            if local_info.first_user_prompt.contains(T3_TITLE_GEN_MARKER) {
                continue;
            }
            if !opts.include_empty && local_info.turn_count == 0 && local_info.step_count == 0 {
                continue;
            }
            let db_owner = t3_by_native.get(&(inst_id.clone(), sid.clone()));
            let matched_proj = if !local_info.cwd.is_empty() {
                proj_by_real.get(&realpath_lossy(&local_info.cwd)).copied()
            } else {
                db_owner.and_then(|o| {
                    matching_projects
                        .iter()
                        .find(|p| p.id == o.project_id)
                        .map(|p| (p.id.as_str(), p.workspace_root.as_str()))
                })
            };
            let Some((proj_id, proj_path)) = matched_proj else {
                continue;
            };

            let handoff_tid = extract_t3_handoff_thread_id_from_text(&local_info.first_user_prompt);
            let handoff_owner = handoff_tid.as_deref().and_then(|h| t3_by_tid.get(h));
            let wm_existing = t3_cursor_state.get(sid).and_then(Value::as_object);
            let wm_tid = wm_existing
                .and_then(|m| m.get("thread_id"))
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            let wm_owner = if !wm_tid.is_empty() {
                t3_by_tid.get(wm_tid)
            } else {
                None
            };

            if let Some(owner) = db_owner
                && !owner.is_current_native
            {
                already_imported += 1;
                continue;
            }
            let is_forked_branch = opts.forked_acp_sids.contains(sid)
                || cursor_forked_acp_state.contains_key(sid)
                || has_cursor_forked_title_suffix(&local_info.title);
            let current_owner_tid = db_owner
                .filter(|o| o.is_current_native)
                .map(|o| o.thread_id.as_str());
            if !is_forked_branch
                && let Some(h_own) = handoff_owner
                && Some(h_own.thread_id.as_str()) != current_owner_tid
            {
                already_imported += 1;
                continue;
            }
            if current_owner_tid.is_none() && wm_owner.is_some() {
                already_imported += 1;
                continue;
            }

            let existing_tid = current_owner_tid.map(ToString::to_string);
            let t3_info = existing_tid.as_deref().and_then(|t| t3_by_tid.get(t));
            let pending_history = t3_info.is_some_and(|i| i.is_native_history_pending());

            let mut needs_refresh = false;
            if let Some(ref ex_tid) = existing_tid
                && !pending_history
            {
                if let Some(info) = t3_info
                    && info.running_runs == 0
                    && info.archived_at.is_none()
                {
                    let t3_epoch = info.updated_epoch;
                    if opts.updated_acp_sids.contains(sid) {
                        needs_refresh = true;
                    } else if let Some(wm) = wm_existing {
                        let wm_steps =
                            wm.get("step_count").and_then(Value::as_u64).unwrap_or(0) as usize;
                        if local_info.step_count > wm_steps
                            && t3_epoch.is_none_or(|te| local_info.mtime > te + 2.0)
                        {
                            needs_refresh = true;
                        }
                    } else if let Some(te) = t3_epoch
                        && local_info.mtime > te + 5.0
                    {
                        needs_refresh = true;
                    }
                }

                if !needs_refresh {
                    if !opts.dry_run && t3_info.is_none_or(|info| info.running_runs == 0) {
                        let wm_ok = wm_existing.is_some_and(|wm| {
                            wm.get("step_count").and_then(Value::as_u64)
                                == Some(local_info.step_count as u64)
                                && wm.get("thread_id").and_then(Value::as_str)
                                    == Some(ex_tid.as_str())
                        });
                        if !wm_ok {
                            t3_cursor_state.insert(
                                sid.clone(),
                                json!({
                                    "thread_id": ex_tid,
                                    "step_count": local_info.step_count,
                                    "blobs_sha256": local_info.blobs_sha256,
                                }),
                            );
                            state_dirty = true;
                        }
                    }
                    already_imported += 1;
                    continue;
                }
            }

            let mut title = String::new();
            if needs_refresh
                && let Some(info) = t3_info
                && info.title != "(untitled)"
            {
                title = info.title.clone();
            }
            if title.is_empty() && local_info.title != "(untitled)" {
                title = local_info.title.clone();
            }

            if needs_refresh && !opts.refresh_acp_threads {
                out_of_date += 1;
                out_of_date_threads.push(json!({
                    "sessionId": sid,
                    "threadId": existing_tid,
                    "title": if title.is_empty() { "(untitled)" } else { &title },
                    "projectPath": proj_path,
                    "instanceId": inst_id,
                }));
                continue;
            }

            work_queue.push(CursorAcpWorkItem {
                inst_id: inst_id.clone(),
                project_id: proj_id.to_string(),
                project_path: proj_path.to_string(),
                session_id: sid.clone(),
                title,
                updated_at: local_info.updated_at.clone(),
                pending_history,
                needs_refresh,
                existing_tid,
                local_steps: Some(local_info.step_count),
                local_sha: Some(local_info.blobs_sha256.clone()),
            });
        }
    }

    // Prioritize pending history first, then newest new imports, then refreshes.
    work_queue.sort_by(|a, b| {
        let rank = |x: &CursorAcpWorkItem| -> u8 {
            if x.pending_history {
                0
            } else if !x.needs_refresh {
                1
            } else {
                2
            }
        };
        rank(a)
            .cmp(&rank(b))
            .then_with(|| b.updated_at.cmp(&a.updated_at))
            .then_with(|| a.session_id.cmp(&b.session_id))
    });

    let hub_ro_pre = if state_file.is_file() {
        crate::hub_db::HubDb::open_readonly(state_file).ok()
    } else {
        None
    };
    let should_skip_cur_t3 = |sid: &str, hub_opt: Option<&crate::hub_db::HubDb>| -> bool {
        if let Some(hub) = hub_opt {
            hub.should_skip_t3_import_for_copy_with_policy(
                "cursor-acp",
                sid,
                opts.direct_t3_families,
                opts.matrix,
            ) || hub.should_skip_t3_import_for_copy_with_policy(
                "cursor-cli",
                sid,
                opts.direct_t3_families,
                opts.matrix,
            )
        } else {
            opts.matrix
                .is_some_and(|m| !m.allows("cursor-acp", "t3") && !m.allows("cursor-cli", "t3"))
        }
    };
    work_queue.retain(|item| {
        if should_skip_cur_t3(&item.session_id, hub_ro_pre.as_ref()) {
            already_imported += 1;
            false
        } else {
            true
        }
    });
    drop(hub_ro_pre);

    // FAST PATH: skip RPC completely when nothing needs importing or dry-run.
    if work_queue.is_empty() || opts.dry_run {
        for item in &work_queue {
            let mut cand = json!({
                "instanceId": item.inst_id,
                "projectId": item.project_id,
                "projectPath": item.project_path,
                "sessionId": item.session_id,
                "title": if item.title.is_empty() { "(untitled)" } else { &item.title },
                "updatedAt": if item.updated_at.is_empty() { Value::Null } else { Value::String(item.updated_at.clone()) },
                "action": if item.needs_refresh { "refresh" } else { "import" },
            });
            if item.needs_refresh
                && let Some(ref prev) = item.existing_tid
                && let Some(obj) = cand.as_object_mut()
            {
                obj.insert("previousThreadId".to_string(), Value::String(prev.clone()));
            }
            candidates_out.push(cand);
        }
        if out_of_date > 0 {
            warnings.push(format!(
                "{out_of_date} existing Cursor ACP thread(s) in T3 Code have newer local turns. \
                 Refreshing ACP threads requires deleting and re-importing them (which resets T3-only metadata like custom titles or pins), \
                 so they were left untouched. Re-run with --refresh-acp-threads to replace them."
            ));
        }
        if !opts.dry_run && (state_dirty || sig_cache_dirty) {
            state
                .root
                .insert("t3_cursor_acp".to_string(), Value::Object(t3_cursor_state));
            state.save_cursor_sig_cache(&sig_cache);
            let _ = state.save(state_file);
        }
        return Ok(make_report(
            if opts.dry_run { "dry-run" } else { "ok" },
            instances_out,
            projects_out,
            projects_added,
            candidates_out,
            imported_threads,
            refreshed_threads,
            out_of_date_threads,
            imported,
            refreshed,
            out_of_date,
            already_imported,
            failed,
            warnings,
        ));
    }

    let rpc_session = match rpc.get_or_open() {
        Ok(s) => s,
        Err(e) => {
            warnings.push(format!(
                "Could not connect to T3 Code RPC for Cursor ACP import: {e}"
            ));
            return Ok(make_report(
                "skipped",
                instances_out,
                projects_out,
                projects_added,
                candidates_out,
                imported_threads,
                refreshed_threads,
                out_of_date_threads,
                0,
                0,
                0,
                already_imported,
                0,
                warnings,
            ));
        }
    };

    let server_cfg = rpc_session.get_config_cached();
    let provider_status_by_id: HashMap<String, Value> = server_cfg
        .get("providers")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|p| {
                    p.get("instanceId")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .map(|id| (id.to_string(), p.clone()))
                })
                .collect()
        })
        .unwrap_or_default();

    let mut usable_instances = HashSet::new();
    for inst_id in &cursor_instances {
        let p_status = provider_status_by_id.get(inst_id);
        let auth_status = p_status
            .and_then(|p| p.get("auth"))
            .and_then(|a| a.get("status"))
            .and_then(Value::as_str);
        if auth_status == Some("unauthenticated") {
            warnings.push(format!(
                "Cursor Agent CLI (ACP) provider {inst_id} is not signed in yet; \
                 run `agent login` inside the container (or sign in via T3 Code Settings -> Providers -> Cursor Agent CLI (ACP)) to list and import Cursor ACP sessions."
            ));
            continue;
        }
        if p_status
            .and_then(|p| p.get("installed"))
            .and_then(Value::as_bool)
            == Some(false)
        {
            warnings.push(format!(
                "Cursor Agent CLI (ACP) provider {inst_id} binary is not installed; skipping T3 sidebar import."
            ));
            continue;
        }
        usable_instances.insert(inst_id.clone());
    }

    let mut imported_so_far = 0usize;
    let mut deferred_count = 0usize;
    let mut stop_msg: Option<String> = None;
    let hub_ro = if state_file.is_file() {
        crate::hub_db::HubDb::open_readonly(state_file).ok()
    } else {
        None
    };

    for (idx, item) in work_queue.iter().enumerate() {
        if !usable_instances.contains(&item.inst_id) {
            continue;
        }
        if should_skip_cur_t3(&item.session_id, hub_ro.as_ref()) {
            already_imported += 1;
            continue;
        }
        let mut cand = json!({
            "instanceId": item.inst_id,
            "projectId": item.project_id,
            "projectPath": item.project_path,
            "sessionId": item.session_id,
            "title": if item.title.is_empty() { "(untitled)" } else { &item.title },
            "updatedAt": if item.updated_at.is_empty() { Value::Null } else { Value::String(item.updated_at.clone()) },
            "action": if item.needs_refresh { "refresh" } else { "import" },
        });
        if item.needs_refresh
            && let Some(ref prev) = item.existing_tid
            && let Some(obj) = cand.as_object_mut()
        {
            obj.insert("previousThreadId".to_string(), Value::String(prev.clone()));
        }
        candidates_out.push(cand);

        if opts.limit > 0 && imported_so_far >= opts.limit {
            continue;
        }
        let reserve = budget.acp_import_reserve_secs(imported_so_far);
        if let Some(reason) = budget.stop_reason(reserve) {
            deferred_count = work_queue.len() - idx;
            stop_msg = Some(reason);
            break;
        }

        if item.needs_refresh
            && let Some(ref ex_tid) = item.existing_tid
            && opts.refresh_acp_threads
        {
            if is_t3_thread_currently_running(base_dir, ex_tid) {
                warnings.push(format!(
                    "Refusing to refresh Cursor thread {ex_tid} ({}): thread currently has an active run in T3 Code.",
                    if item.title.is_empty() { "untitled" } else { &item.title }
                ));
                continue;
            }
            if let Err(e) = rpc_session.call(
                "orchestration.dispatchCommand",
                json!({
                    "type": "thread.delete",
                    "commandId": Uuid::new_v4().to_string(),
                    "threadId": ex_tid,
                }),
            ) {
                failed += 1;
                warnings.push(format!(
                    "Failed removing stale T3 thread {ex_tid} before refreshing Cursor session {} ({}): {e}",
                    item.session_id,
                    if item.title.is_empty() { "untitled" } else { &item.title }
                ));
                continue;
            }
        }

        let mut imp_payload = Map::new();
        imp_payload.insert(
            "instanceId".to_string(),
            Value::String(item.inst_id.clone()),
        );
        imp_payload.insert(
            "projectId".to_string(),
            Value::String(item.project_id.clone()),
        );
        imp_payload.insert(
            "sessionId".to_string(),
            Value::String(item.session_id.clone()),
        );
        if !item.title.is_empty() {
            imp_payload.insert(
                "title".to_string(),
                Value::String(truncate_chars(&item.title, 1024)),
            );
        }
        if !item.updated_at.is_empty() {
            imp_payload.insert(
                "updatedAt".to_string(),
                Value::String(truncate_chars(&item.updated_at, 128)),
            );
        }

        let mut imp_res = None;
        let mut last_err = None;
        for attempt in 0..3 {
            match rpc_session.call(
                "server.importAcpRegistrySession",
                Value::Object(imp_payload.clone()),
            ) {
                Ok(v) => {
                    imp_res = Some(v);
                    break;
                }
                Err(e) => {
                    let transient = e.contains("session_resume_unsupported")
                        || e.contains("runner_unavailable")
                        || e.contains("instance_not_found");
                    if attempt < 2 && transient && budget.stop_reason(reserve + 2.5).is_none() {
                        std::thread::sleep(Duration::from_millis(2000));
                        continue;
                    }
                    last_err = Some(e);
                    break;
                }
            }
        }

        match imp_res {
            Some(res) => {
                let tid = res
                    .get("threadId")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let did_imp = res
                    .get("imported")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                if did_imp {
                    imported_so_far += 1;
                    let mut entry = json!({
                        "sessionId": item.session_id,
                        "threadId": tid,
                        "title": if item.title.is_empty() { "(untitled)" } else { &item.title },
                        "projectPath": item.project_path,
                        "instanceId": item.inst_id,
                    });
                    if item.needs_refresh {
                        if let Some(obj) = entry.as_object_mut() {
                            obj.insert(
                                "previousThreadId".to_string(),
                                item.existing_tid
                                    .clone()
                                    .map(Value::String)
                                    .unwrap_or(Value::Null),
                            );
                        }
                        refreshed += 1;
                        refreshed_threads.push(entry);
                    } else {
                        imported += 1;
                        imported_threads.push(entry);
                    }
                    if let (Some(steps), Some(sha)) = (item.local_steps, &item.local_sha) {
                        t3_cursor_state.insert(
                            item.session_id.clone(),
                            json!({
                                "thread_id": tid,
                                "step_count": steps,
                                "blobs_sha256": sha,
                            }),
                        );
                        state_dirty = true;
                    }
                    if let Ok(hub_rw) = crate::hub_db::HubDb::open(state_file)
                        && let Ok(Some(copy)) = hub_rw
                            .find_copy_by_store_native("cursor-acp", &item.session_id)
                            .or_else(|_| {
                                hub_rw.find_copy_by_store_native("cursor-cli", &item.session_id)
                            })
                    {
                        let _ = hub_rw.record_t3_dedup(&crate::hub_db::T3DedupDecision {
                            logical_id: copy.logical_id,
                            preferred_store_id: copy.store_id,
                            preferred_native_id: copy.native_id,
                            t3_thread_id: tid.clone(),
                            updated_at: crate::hub_db::HubDb::now_iso(),
                        });
                    }
                } else {
                    already_imported += 1;
                }
            }
            None => {
                failed += 1;
                warnings.push(format!(
                    "Failed importing Cursor ACP session {} ({}) into T3 Code: {}",
                    item.session_id,
                    if item.title.is_empty() {
                        "untitled"
                    } else {
                        &item.title
                    },
                    last_err.unwrap_or_else(|| "unknown error".to_string())
                ));
            }
        }
    }

    if let Some(reason) = stop_msg {
        warnings.push(format!(
            "Deferred {deferred_count} remaining Cursor ACP session(s) ({reason})."
        ));
    }
    if out_of_date > 0 {
        warnings.push(format!(
            "{out_of_date} existing Cursor ACP thread(s) in T3 Code have newer local turns. \
             Refreshing ACP threads requires deleting and re-importing them (which resets T3-only metadata like custom titles or pins), \
             so they were left untouched. Re-run with --refresh-acp-threads to replace them."
        ));
    }
    if state_dirty || sig_cache_dirty {
        state
            .root
            .insert("t3_cursor_acp".to_string(), Value::Object(t3_cursor_state));
        state.save_cursor_sig_cache(&sig_cache);
        let _ = state.save(state_file);
    }

    Ok(make_report(
        "ok",
        instances_out,
        projects_out,
        projects_added,
        candidates_out,
        imported_threads,
        refreshed_threads,
        out_of_date_threads,
        imported,
        refreshed,
        out_of_date,
        already_imported,
        failed,
        warnings,
    ))
}

// ============================================================================
// Cursor IDE (agent-transcripts), Cursor SDK, and Cursor Desktop (state.vscdb)
// ============================================================================

#[derive(Debug, Clone)]
pub struct CursorDesktopSession {
    pub composer_id: String,
    pub title: String,
    pub title_is_explicit: bool,
    pub workspace_path: String,
    pub created_at: String,
    pub updated_at: String,
    pub updated_epoch: f64,
    pub turns: Vec<(String, String, String)>, // (role, text, timestamp)
    pub native_sha256: String,
}

pub fn default_cursor_desktop_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("CURSOR_DESKTOP_DIR").filter(|v| !v.is_empty()) {
        return PathBuf::from(dir);
    }
    default_home().join(".config").join("Cursor")
}

pub fn has_cursor_ide_transcripts(cursor_dir: &Path) -> bool {
    let projects = cursor_dir.join("projects");
    let Ok(entries) = fs::read_dir(&projects) else {
        return false;
    };
    entries
        .flatten()
        .any(|e| e.path().join("agent-transcripts").is_dir())
}

pub fn has_cursor_sdk_stores(cursor_dir: &Path) -> bool {
    let projects = cursor_dir.join("projects");
    let Ok(entries) = fs::read_dir(&projects) else {
        return false;
    };
    entries
        .flatten()
        .any(|e| e.path().join("sdk-agent-store").is_dir())
}

pub fn has_cursor_desktop_db(cursor_desktop_dir: &Path) -> bool {
    cursor_desktop_dir
        .join("User")
        .join("globalStorage")
        .join("state.vscdb")
        .is_file()
}

fn percent_decode_path(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(hex_str) = std::str::from_utf8(&bytes[i + 1..i + 3])
            && let Ok(b) = u8::from_str_radix(hex_str, 16)
        {
            out.push(b);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_cursor_workspace_uri(uri: &str, is_workspace_file: bool) -> Option<String> {
    let trimmed = uri.trim();
    let path_str = if let Some(p) = file_uri_to_path(trimmed) {
        p
    } else if let Some(rest) = trimmed.strip_prefix("vscode-remote://") {
        let idx = rest.find('/')?;
        percent_decode_path(&rest[idx..])
    } else if trimmed.starts_with('/') {
        trimmed.to_string()
    } else {
        return None;
    };
    if path_str.is_empty() {
        return None;
    }
    if is_workspace_file || path_str.ends_with(".code-workspace") {
        Path::new(&path_str)
            .parent()
            .map(|p| p.to_string_lossy().into_owned())
    } else {
        Some(path_str)
    }
}

pub fn build_cursor_desktop_workspace_map(cursor_desktop_dir: &Path) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let ws_root = cursor_desktop_dir.join("User").join("workspaceStorage");
    let Ok(entries) = fs::read_dir(&ws_root) else {
        return map;
    };
    for entry in entries.flatten() {
        let ws_id = entry.file_name().to_string_lossy().into_owned();
        let wj = entry.path().join("workspace.json");
        let Ok(text) = fs::read_to_string(&wj) else {
            continue;
        };
        let Ok(val) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        if let Some(folder) = val.get("folder").and_then(Value::as_str)
            && let Some(p) = parse_cursor_workspace_uri(folder, false)
        {
            map.insert(ws_id, p);
        } else if let Some(ws) = val.get("workspace").and_then(Value::as_str)
            && let Some(p) = parse_cursor_workspace_uri(ws, true)
        {
            map.insert(ws_id, p);
        }
    }
    map
}

/// Read human-assigned composer titles and workspace paths from Cursor Desktop `state.vscdb`
/// (`composerId -> (title, workspace_path)`).
pub fn read_cursor_desktop_header_meta(
    cursor_desktop_dir: &Path,
) -> HashMap<String, (Option<String>, Option<String>)> {
    let mut out = HashMap::new();
    let db_path = cursor_desktop_dir
        .join("User")
        .join("globalStorage")
        .join("state.vscdb");
    if !db_path.is_file() {
        return out;
    }
    let Ok(con) = open_sqlite_ro(&db_path) else {
        return out;
    };
    let ws_map = build_cursor_desktop_workspace_map(cursor_desktop_dir);
    let Ok(mut stmt) = con.prepare(
        "SELECT composerId, workspaceId, value FROM composerHeaders WHERE COALESCE(isSubagent, 0) = 0",
    ) else {
        return out;
    };
    let Ok(rows) = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, Option<String>>(1)?,
            r.get::<_, Option<String>>(2)?,
        ))
    }) else {
        return out;
    };
    for (cid, ws_id_opt, val_opt) in rows.flatten() {
        let title = val_opt
            .as_deref()
            .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
            .and_then(|val| {
                val.get("name")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .map(ToString::to_string)
            })
            .filter(|s| !s.is_empty())
            .map(|s| summarize_one_line(&s, 140));
        let ws = ws_id_opt.and_then(|wid| ws_map.get(&wid).cloned());
        if title.is_some() || ws.is_some() {
            out.insert(cid, (title, ws));
        }
    }
    out
}

/// Read human-assigned composer titles from Cursor Desktop `state.vscdb` (`composerId -> title`).
pub fn read_cursor_desktop_titles(cursor_desktop_dir: &Path) -> HashMap<String, String> {
    read_cursor_desktop_header_meta(cursor_desktop_dir)
        .into_iter()
        .filter_map(|(cid, (title_opt, _))| title_opt.map(|t| (cid, t)))
        .collect()
}

/// Read non-subagent Cursor Desktop IDE conversations from
/// `~/.config/Cursor/User/globalStorage/state.vscdb` (`composerHeaders` + `cursorDiskKV`).
pub fn discover_cursor_desktop_sessions(cursor_desktop_dir: &Path) -> Vec<CursorDesktopSession> {
    let db_path = cursor_desktop_dir
        .join("User")
        .join("globalStorage")
        .join("state.vscdb");
    if !db_path.is_file() {
        return Vec::new();
    }
    let Ok(con) = open_sqlite_ro(&db_path) else {
        return Vec::new();
    };
    let has_kv: bool = con
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type='table' AND name='cursorDiskKV'",
            [],
            |_| Ok(true),
        )
        .unwrap_or(false);
    if !has_kv {
        return Vec::new();
    }

    let ws_map = build_cursor_desktop_workspace_map(cursor_desktop_dir);
    let db_mtime = file_mtime_secs(&db_path).unwrap_or(0.0);

    #[derive(Default)]
    struct HeaderMeta {
        workspace_id: String,
        created_ms: Option<i64>,
        updated_ms: Option<i64>,
        name: String,
        is_subagent: bool,
    }
    let mut headers: BTreeMap<String, HeaderMeta> = BTreeMap::new();

    if let Ok(mut stmt) = con.prepare(
        "SELECT composerId, workspaceId, createdAt, lastUpdatedAt, COALESCE(isSubagent, 0), value
         FROM composerHeaders",
    ) && let Ok(rows) = stmt.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, Option<String>>(1)?,
            r.get::<_, Option<i64>>(2)?,
            r.get::<_, Option<i64>>(3)?,
            r.get::<_, i64>(4)?,
            r.get::<_, Option<String>>(5)?,
        ))
    }) {
        for (cid, ws_id, c_ms, u_ms, is_sub, val_opt) in rows.flatten() {
            if cid.is_empty() || cid == "empty-state-draft" {
                continue;
            }
            let mut name = String::new();
            let mut sub = is_sub != 0;
            if let Some(raw) = val_opt
                && let Ok(v) = serde_json::from_str::<Value>(&raw)
            {
                if let Some(n) = v.get("name").and_then(Value::as_str) {
                    name = n.trim().to_string();
                }
                if v.get("isSubagent")
                    .and_then(Value::as_bool)
                    .unwrap_or(false)
                {
                    sub = true;
                }
            }
            headers.insert(
                cid,
                HeaderMeta {
                    workspace_id: ws_id.unwrap_or_default(),
                    created_ms: c_ms,
                    updated_ms: u_ms,
                    name,
                    is_subagent: sub,
                },
            );
        }
    }

    // Group bubbles by composerId in one single read-only scan of `bubbleId:*`.
    #[derive(Clone)]
    struct RawBubble {
        root_bubble_id: String,
        sub_order: i64,
        bubble_type: i64,
        created_at: String,
        text: String,
        key: String,
    }
    let mut bubbles_by_cid: HashMap<String, Vec<RawBubble>> = HashMap::new();
    if let Ok(mut stmt) =
        con.prepare("SELECT key, value FROM cursorDiskKV WHERE key LIKE 'bubbleId:%'")
        && let Ok(rows) = stmt.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
        })
    {
        for (key, val_opt) in rows.flatten() {
            let Some(rest) = key.strip_prefix("bubbleId:") else {
                continue;
            };
            let Some((cid, bubble_suffix)) = rest.split_once(':') else {
                continue;
            };
            if cid.is_empty() || cid == "empty-state-draft" {
                continue;
            }
            // Skip tool-call detail rows (`.../t:...`) — keep user bubbles (`<uuid>`) and step bubbles (`<uuid>/s:<n>`).
            if bubble_suffix.contains("/t:") {
                continue;
            }
            let (root_bid, sub_order) =
                if let Some((rb, step_part)) = bubble_suffix.split_once("/s:") {
                    let ord = step_part.parse::<i64>().unwrap_or(0) + 1;
                    (rb.to_string(), ord)
                } else {
                    (bubble_suffix.to_string(), 0)
                };
            let Some(raw) = val_opt else {
                continue;
            };
            let Ok(v) = serde_json::from_str::<Value>(&raw) else {
                continue;
            };
            let bubble_type = v.get("type").and_then(Value::as_i64).unwrap_or(0);
            if bubble_type != 1 && bubble_type != 2 {
                continue;
            }
            let raw_text = v
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string();
            let text = if bubble_type == 1 {
                clean_cursor_user_text(&raw_text)
            } else {
                raw_text
            };
            if text.is_empty() {
                continue;
            }
            let created_at = v
                .get("createdAt")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            bubbles_by_cid
                .entry(cid.to_string())
                .or_default()
                .push(RawBubble {
                    root_bubble_id: root_bid,
                    sub_order,
                    bubble_type,
                    created_at,
                    text,
                    key,
                });
        }
    }

    let mut out = Vec::new();
    for (cid, mut bubbles) in bubbles_by_cid {
        let meta = headers.get(&cid);
        if meta.is_some_and(|m| m.is_subagent) {
            continue;
        }
        if bubbles.is_empty() {
            continue;
        }

        // Group each root bubble's timestamp (using earliest createdAt among its entries) so
        // user bubble (sub_order 0) precedes its assistant steps (sub_order 1, 2, ...).
        let mut root_ts: HashMap<String, String> = HashMap::new();
        for b in &bubbles {
            if !b.created_at.is_empty() {
                root_ts
                    .entry(b.root_bubble_id.clone())
                    .and_modify(|prev| {
                        if b.created_at < *prev {
                            *prev = b.created_at.clone();
                        }
                    })
                    .or_insert_with(|| b.created_at.clone());
            }
        }
        bubbles.sort_by(|a, b| {
            let ta = root_ts
                .get(&a.root_bubble_id)
                .map(String::as_str)
                .unwrap_or("");
            let tb = root_ts
                .get(&b.root_bubble_id)
                .map(String::as_str)
                .unwrap_or("");
            ta.cmp(tb)
                .then_with(|| a.root_bubble_id.cmp(&b.root_bubble_id))
                .then_with(|| a.sub_order.cmp(&b.sub_order))
                .then_with(|| a.key.cmp(&b.key))
        });

        let mut sig_hasher = Sha256::new();
        let mut turns = Vec::with_capacity(bubbles.len());
        let mut first_ts = String::new();
        let mut last_ts = String::new();
        for b in bubbles {
            let role = if b.bubble_type == 1 {
                "user"
            } else {
                "assistant"
            };
            if first_ts.is_empty() && !b.created_at.is_empty() {
                first_ts = b.created_at.clone();
            }
            if !b.created_at.is_empty() {
                last_ts = b.created_at.clone();
            }
            sig_hasher.update(role.as_bytes());
            sig_hasher.update(b"\n");
            sig_hasher.update(b.text.as_bytes());
            sig_hasher.update(b"\n");
            turns.push((role.to_string(), b.text, b.created_at));
        }

        let workspace_path = meta
            .and_then(|m| ws_map.get(&m.workspace_id))
            .cloned()
            .unwrap_or_default();
        let explicit_name = meta.map(|m| m.name.as_str()).unwrap_or("").trim();
        let title_is_explicit = !explicit_name.is_empty();
        let title = if title_is_explicit {
            summarize_one_line(explicit_name, 140)
        } else {
            turns
                .iter()
                .find(|(r, _, _)| r == "user")
                .map(|(_, t, _)| summarize_one_line(t, 80))
                .unwrap_or_else(|| "(untitled)".to_string())
        };

        let created_epoch = meta
            .and_then(|m| m.created_ms)
            .filter(|&ms| ms > 0)
            .map(|ms| (ms as f64) / 1000.0);
        let updated_epoch = meta
            .and_then(|m| m.updated_ms.or(m.created_ms))
            .filter(|&ms| ms > 0)
            .map(|ms| (ms as f64) / 1000.0)
            .or_else(|| crate::util::parse_iso_epoch(Some(&last_ts)))
            .unwrap_or(db_mtime);
        let created_at = if !first_ts.is_empty() {
            first_ts
        } else if let Some(ce) = created_epoch {
            iso_from_mtime(ce)
        } else {
            iso_from_mtime(updated_epoch)
        };
        let updated_at = if !last_ts.is_empty() {
            last_ts
        } else {
            iso_from_mtime(updated_epoch)
        };

        out.push(CursorDesktopSession {
            composer_id: cid,
            title,
            title_is_explicit,
            workspace_path,
            created_at,
            updated_at,
            updated_epoch,
            turns,
            native_sha256: hex_encode(&sig_hasher.finalize()),
        });
    }
    out.sort_by(|a, b| a.composer_id.cmp(&b.composer_id));
    out
}
