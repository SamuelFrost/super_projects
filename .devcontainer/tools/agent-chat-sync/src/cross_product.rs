use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use md5::{Digest as Md5Digest, Md5};
use rusqlite::params;
use serde_json::{Map, Value, json};
use sha2::Sha256;
use uuid::Uuid;

use crate::antigravity::{
    AntigravityStore, SqlCell, is_antigravity_ide_store, read_antigravity_summaries,
    resolve_antigravity_title, update_agyhub_summaries_pb, write_antigravity_annotation,
};
use crate::config::SyncTargetMatrix;
use crate::cursor::{
    build_cursor_cwd_md5_map, build_cursor_desktop_workspace_map, build_cursor_project_slug_map,
    cursor_cwd_md5, cursor_sanitize_project_slug, decode_cursor_store_db,
    discover_cursor_desktop_sessions, has_cursor_desktop_db, has_cursor_ide_transcripts,
    has_cursor_sdk_stores, read_cursor_acp_meta, read_cursor_desktop_header_meta,
    read_cursor_jsonl_transcript,
};
use crate::gemini::{
    GeminiWriteSpec, discover_gemini_sessions, has_gemini_cli_chats_dir, write_gemini_session,
};
use crate::grok::{
    GrokWriteSpec, compute_canonical_turns_sha256, discover_grok_sessions, normalize_turn_text,
    write_grok_session,
};
use crate::hub_db::{
    HubCanonicalTurn, HubDb, LineageEdgeRow, LogicalConversationRow, StoreCopyRow, SyncProvenance,
    T3DedupDecision,
};
use crate::protobuf::{
    PbField, build_antigravity_planner_step_payload, build_antigravity_raw_summary,
    build_antigravity_step_meta, build_antigravity_trajectory_metadata_blob,
    build_antigravity_user_step_payload, derive_cli_cid, derive_converted_id, derive_fork_cid,
    derive_logical_id, derive_traj_id, encode_fields, extract_file_uris_from_blob,
    extract_step_planner_text, extract_step_user_text,
};
use crate::t3_db::{
    T3_TITLE_GEN_MARKER, extract_t3_handoff_thread_id_from_text, is_t3_ephemeral_workspace_uris,
    read_active_t3_runs, read_t3_provider_thread_info,
};
use crate::util::{
    atomic_write_file, clean_antigravity_user_text, extract_text_blocks, file_mtime_secs,
    file_uri_to_path, hex_decode, hex_encode, is_path_recently_modified, iso_from_mtime,
    now_epoch_secs, open_sqlite_ro, open_sqlite_rw, parse_iso_epoch, realpath_lossy,
    set_path_times_ns, summarize_one_line, which,
};

#[derive(Debug, Clone)]
pub struct LocalStoreRoots<'a> {
    pub base_dir: &'a Path,
    pub claude_dir: &'a Path,
    pub codex_dir: &'a Path,
    pub cursor_dir: &'a Path,
    pub cursor_desktop_dir: &'a Path,
    pub grok_dir: &'a Path,
    pub gemini_dir: &'a Path,
    pub ag_stores: &'a [AntigravityStore],
}

#[derive(Debug, Clone)]
pub struct DiscoveredConversation {
    pub store_id: String,
    pub provider_family: String,
    pub native_id: String,
    pub title: String,
    pub title_is_explicit: bool,
    pub workspace_path: String,
    pub created_at: String,
    pub updated_at: String,
    pub updated_epoch: f64,
    pub turns: Vec<HubCanonicalTurn>,
    pub canonical_sha256: String,
    pub native_sha256: String,
    pub is_active: bool,
    pub is_ephemeral: bool,
    pub provenance: Option<SyncProvenance>,
    pub linked_t3_native: Option<(String, String)>, // (provider_family, native_id) for T3 threads
    pub handoff_thread_id: Option<String>, // extracted from Antigravity step-0 handoff marker
}

#[derive(Debug, Clone)]
pub struct SessionWriteSpec<'a> {
    pub session_id: &'a str,
    pub cwd: &'a str,
    pub title: &'a str,
    pub created_at: &'a str,
    pub updated_at: &'a str,
    pub turns: &'a [HubCanonicalTurn],
    pub provenance: &'a SyncProvenance,
    pub source_epoch: f64,
    pub recent_write_window_s: f64,
}

#[derive(Debug, Clone)]
pub struct CrossProductOptions<'a> {
    pub from_stores: &'a BTreeSet<String>,
    pub to_stores: &'a BTreeSet<String>,
    pub matrix: &'a SyncTargetMatrix,
    pub direct_t3_families: &'a HashSet<&'a str>,
    pub workspace_filter: Option<&'a str>,
    pub include_empty: bool,
    pub recent_write_window_s: f64,
    pub dry_run: bool,
}

#[derive(Debug, Clone)]
pub struct CrossProductResult {
    pub summary: Value,
    pub wrote_antigravity: bool,
    pub wrote_cursor: bool,
    pub t3_bridge_stores: BTreeSet<String>,
}

pub fn store_family(store_id: &str) -> &'static str {
    if store_id == "claude" {
        "claude"
    } else if store_id == "codex" {
        "codex"
    } else if store_id == "grok" {
        "grok"
    } else if store_id.starts_with("cursor") {
        "cursor"
    } else if store_id.starts_with("antigravity") {
        "antigravity"
    } else if store_id == "gemini" {
        "gemini"
    } else if store_id == "t3" {
        "t3"
    } else {
        "unknown"
    }
}

/// Detect which local products/stores are actually installed or present on disk.
/// Also honors `AGENT_CHAT_SYNC_ENABLED_STORES` (set in `devcontainer` where
/// empty home-directory mountpoints are pre-created for disabled features).
pub fn detect_installed_stores(roots: &LocalStoreRoots<'_>) -> BTreeSet<String> {
    let mut installed = BTreeSet::new();
    let mut explicit_env_list = false;

    if let Ok(env_val) = std::env::var("AGENT_CHAT_SYNC_ENABLED_STORES") {
        let trimmed = env_val.trim();
        if !trimmed.is_empty() {
            explicit_env_list = true;
            for raw_tok in trimmed.split(',') {
                let tok = raw_tok.trim().to_ascii_lowercase();
                match tok.as_str() {
                    "" => {}
                    "claude" | "claude-code" | "claude_code" => {
                        installed.insert("claude".to_string());
                    }
                    "codex" => {
                        installed.insert("codex".to_string());
                    }
                    "grok" | "grok-build" | "grok_build" => {
                        installed.insert("grok".to_string());
                    }
                    "cursor" => {
                        installed.insert("cursor-cli".to_string());
                        if roots.cursor_dir.join("acp-sessions").is_dir() {
                            installed.insert("cursor-acp".to_string());
                        }
                        if has_cursor_ide_transcripts(roots.cursor_dir) {
                            installed.insert("cursor-ide".to_string());
                        }
                        if has_cursor_sdk_stores(roots.cursor_dir) {
                            installed.insert("cursor-sdk".to_string());
                        }
                        if has_cursor_desktop_db(roots.cursor_desktop_dir) {
                            installed.insert("cursor-desktop".to_string());
                        }
                    }
                    "cursor-cli" => {
                        installed.insert("cursor-cli".to_string());
                    }
                    "cursor-acp" => {
                        installed.insert("cursor-acp".to_string());
                    }
                    "cursor-ide" | "cursor-transcripts" => {
                        installed.insert("cursor-ide".to_string());
                    }
                    "cursor-sdk" => {
                        installed.insert("cursor-sdk".to_string());
                    }
                    "cursor-desktop" => {
                        installed.insert("cursor-desktop".to_string());
                    }
                    "antigravity" => {
                        let mut added = false;
                        for s in roots.ag_stores {
                            if s.root.join("conversations").is_dir() || s.root.is_dir() {
                                installed.insert(s.label.clone());
                                added = true;
                            }
                        }
                        if !added {
                            installed.insert("antigravity-cli".to_string());
                        }
                    }
                    "antigravity-ide" => {
                        installed.insert("antigravity-ide".to_string());
                    }
                    "antigravity-cli" => {
                        installed.insert("antigravity-cli".to_string());
                    }
                    "gemini" | "gemini-cli" | "gemini_cli" => {
                        installed.insert("gemini".to_string());
                    }
                    "t3" | "t3-code" | "t3_code" => {
                        installed.insert("t3".to_string());
                    }
                    other if other.starts_with("antigravity") => {
                        installed.insert(other.to_string());
                    }
                    _ => {}
                }
            }
        }
    }

    if explicit_env_list {
        // When `AGENT_CHAT_SYNC_ENABLED_STORES` is supplied (such as inside `devcontainer`
        // where mountpoints are pre-created empty for disabled features), avoid treating
        // empty directories for disabled features as installed stores; only add extra stores
        // when real session subdirectories/databases are actually present on disk.
        if roots.claude_dir.join("projects").is_dir() {
            installed.insert("claude".to_string());
        }
        if roots.codex_dir.join("sessions").is_dir() {
            installed.insert("codex".to_string());
        }
        if roots.grok_dir.join("sessions").is_dir() {
            installed.insert("grok".to_string());
        }
        if roots.cursor_dir.join("chats").is_dir() {
            installed.insert("cursor-cli".to_string());
        }
        if roots.cursor_dir.join("acp-sessions").is_dir() {
            installed.insert("cursor-acp".to_string());
        }
        if has_cursor_ide_transcripts(roots.cursor_dir) {
            installed.insert("cursor-ide".to_string());
        }
        if has_cursor_sdk_stores(roots.cursor_dir) {
            installed.insert("cursor-sdk".to_string());
        }
        if has_cursor_desktop_db(roots.cursor_desktop_dir) {
            installed.insert("cursor-desktop".to_string());
        }
        for s in roots.ag_stores {
            if s.root.join("conversations").is_dir() {
                installed.insert(s.label.clone());
            }
        }
        if has_gemini_cli_chats_dir(roots.gemini_dir) {
            installed.insert("gemini".to_string());
        }
        if roots
            .base_dir
            .join("userdata")
            .join("statev2.sqlite")
            .is_file()
        {
            installed.insert("t3".to_string());
        }
        return installed;
    }

    if roots.claude_dir.is_dir() || which("claude") {
        installed.insert("claude".to_string());
    }
    if roots.codex_dir.is_dir() || which("codex") {
        installed.insert("codex".to_string());
    }
    if roots.grok_dir.is_dir() || which("grok") {
        installed.insert("grok".to_string());
    }
    if roots.cursor_dir.join("chats").is_dir()
        || roots.cursor_dir.join("acp-sessions").is_dir()
        || roots.cursor_dir.is_dir()
    {
        if roots.cursor_dir.join("chats").is_dir() || roots.cursor_dir.is_dir() {
            installed.insert("cursor-cli".to_string());
        }
        if roots.cursor_dir.join("acp-sessions").is_dir() {
            installed.insert("cursor-acp".to_string());
        }
    }
    if has_cursor_ide_transcripts(roots.cursor_dir) {
        installed.insert("cursor-ide".to_string());
    }
    if has_cursor_sdk_stores(roots.cursor_dir) {
        installed.insert("cursor-sdk".to_string());
    }
    if has_cursor_desktop_db(roots.cursor_desktop_dir) {
        installed.insert("cursor-desktop".to_string());
    }
    for s in roots.ag_stores {
        if s.root.is_dir() {
            installed.insert(s.label.clone());
        }
    }
    if !installed.contains("antigravity-cli") && roots.gemini_dir.join("antigravity-cli").is_dir() {
        installed.insert("antigravity-cli".to_string());
    }
    if !installed.iter().any(|s| s.starts_with("antigravity")) && which("agy") {
        installed.insert("antigravity-cli".to_string());
    }
    if has_gemini_cli_chats_dir(roots.gemini_dir) || which("gemini") {
        installed.insert("gemini".to_string());
    }
    if roots
        .base_dir
        .join("userdata")
        .join("statev2.sqlite")
        .is_file()
        || which("t3")
    {
        installed.insert("t3".to_string());
    }
    installed
}

/// Expand a comma-separated store/provider selector (`all`, `claude`, `codex`, `grok`, `cursor`,
/// `cursor-cli`, `cursor-acp`, `cursor-ide`, `cursor-sdk`, `cursor-desktop`, `antigravity`,
/// `antigravity-ide`, `antigravity-cli`, `gemini`, `t3`, etc.) into concrete store IDs.
pub fn expand_store_selector(
    raw: &str,
    roots: &LocalStoreRoots<'_>,
    installed: &BTreeSet<String>,
) -> Result<BTreeSet<String>, String> {
    let mut out = BTreeSet::new();
    let tokens: Vec<String> = raw
        .split(',')
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    if tokens.is_empty() {
        return Ok(installed.clone());
    }
    for tok in tokens {
        match tok.as_str() {
            "all" => {
                out.extend(installed.iter().cloned());
            }
            "t3-native" | "t3_native" => {
                out.insert("claude".to_string());
                out.insert("codex".to_string());
                if installed.contains("t3") {
                    out.insert("t3".to_string());
                }
            }
            "claude" | "claude-code" | "claude_code" | "claudeagent" => {
                out.insert("claude".to_string());
            }
            "codex" => {
                out.insert("codex".to_string());
            }
            "grok" | "grok-build" | "grok_build" | "grok-cli" | "grok_build_cli" | "grokbot" => {
                out.insert("grok".to_string());
            }
            "cursor" | "cursor-agent" => {
                let mut added = false;
                for s in [
                    "cursor-cli",
                    "cursor-acp",
                    "cursor-ide",
                    "cursor-sdk",
                    "cursor-desktop",
                ] {
                    if installed.contains(s) {
                        out.insert(s.to_string());
                        added = true;
                    }
                }
                if !added {
                    out.insert("cursor-cli".to_string());
                }
            }
            "cursor-cli" | "cursor_cli" => {
                out.insert("cursor-cli".to_string());
            }
            "cursor-acp" | "cursor_acp" => {
                out.insert("cursor-acp".to_string());
            }
            "cursor-ide" | "cursor_ide" | "cursor-transcripts" | "cursor_transcripts" => {
                out.insert("cursor-ide".to_string());
            }
            "cursor-sdk" | "cursor_sdk" => {
                out.insert("cursor-sdk".to_string());
            }
            "cursor-desktop" | "cursor_desktop" => {
                out.insert("cursor-desktop".to_string());
            }
            "antigravity" => {
                let mut added = false;
                for s in roots.ag_stores {
                    if s.root.is_dir() {
                        out.insert(s.label.clone());
                        added = true;
                    }
                }
                if !added {
                    out.insert("antigravity-cli".to_string());
                }
            }
            "gemini" | "gemini-cli" | "gemini_cli" => {
                out.insert("gemini".to_string());
            }
            "t3" | "t3-code" | "t3_code" => {
                out.insert("t3".to_string());
            }
            other if other.starts_with("antigravity") => {
                out.insert(other.to_string());
            }
            other => {
                return Err(format!(
                    "Unknown store/provider {other:?}. Valid options: all, claude, codex, grok, cursor, cursor-cli, cursor-acp, cursor-ide, cursor-sdk, cursor-desktop, antigravity, antigravity-ide, antigravity-cli, gemini, t3"
                ));
            }
        }
    }
    Ok(out)
}

/// Match Claude Code's project folder slug: every non-alphanumeric character becomes `-`.
pub fn encode_claude_project_dir(cwd: &str) -> String {
    let trimmed = if cwd.trim().is_empty() {
        "/workspaces"
    } else {
        cwd.trim()
    };
    trimmed
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

fn collect_jsonl_recursive(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut children: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    children.sort();
    for p in children {
        if p.is_dir() {
            collect_jsonl_recursive(&p, out);
        } else if p.extension().and_then(|e| e.to_str()) == Some("jsonl") {
            out.push(p);
        }
    }
}

fn hash_bytes(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    hex_encode(&h.finalize())
}

fn read_claude_conversations(
    claude_dir: &Path,
    recent_write_window_s: f64,
) -> Vec<DiscoveredConversation> {
    let projects_dir = claude_dir.join("projects");
    if !projects_dir.is_dir() {
        return Vec::new();
    }
    let mut files = Vec::new();
    if let Ok(proj_entries) = fs::read_dir(&projects_dir) {
        let mut pdirs: Vec<PathBuf> = proj_entries.flatten().map(|e| e.path()).collect();
        pdirs.sort();
        for pdir in pdirs {
            if !pdir.is_dir() {
                continue;
            }
            if let Ok(fe) = fs::read_dir(&pdir) {
                let mut fpaths: Vec<PathBuf> = fe.flatten().map(|e| e.path()).collect();
                fpaths.sort();
                for p in fpaths {
                    if p.is_file() && p.extension().and_then(|e| e.to_str()) == Some("jsonl") {
                        let stem = p
                            .file_stem()
                            .map(|s| s.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        if stem.starts_with("agent-") {
                            continue;
                        }
                        files.push(p);
                    }
                }
            }
        }
    }

    let mut out = Vec::new();
    for p in files {
        let Ok(raw_bytes) = fs::read(&p) else {
            continue;
        };
        let native_sha256 = hash_bytes(&raw_bytes);
        let sid = p
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        if sid.is_empty() {
            continue;
        }
        let text = String::from_utf8_lossy(&raw_bytes);
        let mut cwd = String::new();
        let mut summary_title = String::new();
        let mut created_at = String::new();
        let mut updated_at = String::new();
        let mut provenance: Option<SyncProvenance> = None;
        let mut turns = Vec::new();
        let mut all_sidechain = true;

        for line in text.lines() {
            if line.trim().is_empty() {
                continue;
            }
            let Ok(obj) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            if provenance.is_none()
                && let Some(prov_val) = obj
                    .get("agentChatSync")
                    .or_else(|| obj.get("agent_chat_sync"))
                && let Ok(prov) = serde_json::from_value::<SyncProvenance>(prov_val.clone())
            {
                provenance = Some(prov);
            }
            if cwd.is_empty()
                && let Some(c) = obj.get("cwd").and_then(Value::as_str)
                && !c.is_empty()
            {
                cwd = c.to_string();
            }
            if let Some(ts) = obj.get("timestamp").and_then(Value::as_str)
                && !ts.is_empty()
            {
                if created_at.is_empty() {
                    created_at = ts.to_string();
                }
                updated_at = ts.to_string();
            }
            if obj.get("type").and_then(Value::as_str) == Some("summary")
                && let Some(s) = obj.get("summary").and_then(Value::as_str)
                && !s.trim().is_empty()
            {
                summary_title = summarize_one_line(s, 140);
                continue;
            }
            if obj
                .get("isSidechain")
                .and_then(Value::as_bool)
                .unwrap_or(false)
                || obj.get("isMeta").and_then(Value::as_bool).unwrap_or(false)
            {
                continue;
            }
            if let Some(msg) = obj.get("message").and_then(Value::as_object) {
                let role = msg.get("role").and_then(Value::as_str).unwrap_or("");
                if role == "user" || role == "assistant" {
                    all_sidechain = false;
                    let txt = normalize_turn_text(&extract_text_blocks(msg.get("content")));
                    if !txt.is_empty() {
                        let ts = obj
                            .get("timestamp")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        turns.push(HubCanonicalTurn {
                            role: role.to_string(),
                            text: txt,
                            timestamp: ts,
                        });
                    }
                }
            }
        }

        let mtime = file_mtime_secs(&p).unwrap_or(0.0);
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
        let is_active = is_path_recently_modified(&p, recent_write_window_s);

        out.push(DiscoveredConversation {
            store_id: "claude".to_string(),
            provider_family: "claude".to_string(),
            native_id: sid,
            title,
            title_is_explicit,
            workspace_path: cwd,
            created_at,
            updated_at,
            updated_epoch,
            is_ephemeral: turns.is_empty() || all_sidechain,
            turns,
            canonical_sha256,
            native_sha256,
            is_active,
            provenance,
            linked_t3_native: None,
            handoff_thread_id: None,
        });
    }
    out
}

fn read_codex_conversations(
    codex_dir: &Path,
    recent_write_window_s: f64,
) -> Vec<DiscoveredConversation> {
    let sessions_dir = codex_dir.join("sessions");
    if !sessions_dir.is_dir() {
        return Vec::new();
    }
    let mut index_titles: HashMap<String, String> = HashMap::new();
    let idx_file = codex_dir.join("session_index.jsonl");
    if let Ok(text) = fs::read_to_string(&idx_file) {
        for line in text.lines() {
            if line.trim().is_empty() {
                continue;
            }
            if let Ok(obj) = serde_json::from_str::<Value>(line)
                && let (Some(id), Some(name)) = (
                    obj.get("id").and_then(Value::as_str),
                    obj.get("thread_name").and_then(Value::as_str),
                )
                && !id.is_empty()
                && !name.trim().is_empty()
            {
                index_titles.insert(id.to_string(), summarize_one_line(name, 140));
            }
        }
    }

    let mut files = Vec::new();
    collect_jsonl_recursive(&sessions_dir, &mut files);
    let mut out = Vec::new();

    for p in files {
        let Ok(raw_bytes) = fs::read(&p) else {
            continue;
        };
        let native_sha256 = hash_bytes(&raw_bytes);
        let text = String::from_utf8_lossy(&raw_bytes);
        let mut sid = p
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut cwd = String::new();
        let mut created_at = String::new();
        let mut updated_at = String::new();
        let mut provenance: Option<SyncProvenance> = None;
        let mut is_subagent = false;
        let mut turns = Vec::new();

        for line in text.lines() {
            if line.trim().is_empty() {
                continue;
            }
            let Ok(obj) = serde_json::from_str::<Value>(line) else {
                continue;
            };
            if let Some(ts) = obj.get("timestamp").and_then(Value::as_str)
                && !ts.is_empty()
            {
                if created_at.is_empty() {
                    created_at = ts.to_string();
                }
                updated_at = ts.to_string();
            }
            let rec_type = obj.get("type").and_then(Value::as_str).unwrap_or("");
            let Some(payload) = obj.get("payload").and_then(Value::as_object) else {
                continue;
            };
            if rec_type == "session_meta" {
                if let Some(id) = payload
                    .get("id")
                    .or_else(|| payload.get("session_id"))
                    .and_then(Value::as_str)
                    && !id.is_empty()
                {
                    sid = id.to_string();
                }
                if let Some(c) = payload.get("cwd").and_then(Value::as_str)
                    && !c.is_empty()
                {
                    cwd = c.to_string();
                }
                if let Some(src_obj) = payload.get("source").and_then(Value::as_object)
                    && (src_obj.contains_key("subagent") || src_obj.contains_key("subAgent"))
                {
                    is_subagent = true;
                }
                if let Some(prov_val) = payload.get("agent_chat_sync")
                    && let Ok(prov) = serde_json::from_value::<SyncProvenance>(prov_val.clone())
                {
                    provenance = Some(prov);
                }
            } else if rec_type == "response_item"
                && payload.get("type").and_then(Value::as_str) == Some("message")
            {
                let role = payload.get("role").and_then(Value::as_str).unwrap_or("");
                if role == "user" || role == "assistant" {
                    let txt = normalize_turn_text(&extract_text_blocks(payload.get("content")));
                    if !txt.is_empty() {
                        let ts = obj
                            .get("timestamp")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        turns.push(HubCanonicalTurn {
                            role: role.to_string(),
                            text: txt,
                            timestamp: ts,
                        });
                    }
                }
            }
        }

        if sid.is_empty() || is_subagent {
            continue;
        }
        let mtime = file_mtime_secs(&p).unwrap_or(0.0);
        if created_at.is_empty() {
            created_at = iso_from_mtime(mtime);
        }
        if updated_at.is_empty() {
            updated_at = iso_from_mtime(mtime);
        }
        let updated_epoch = parse_iso_epoch(Some(&updated_at))
            .map(|e| e.max(mtime))
            .unwrap_or(mtime);

        let idx_title = index_titles.get(&sid).cloned();
        let title_is_explicit = idx_title.is_some();
        let title = idx_title
            .or_else(|| {
                turns
                    .iter()
                    .find(|t| t.role == "user")
                    .map(|t| summarize_one_line(&t.text, 80))
            })
            .unwrap_or_else(|| "(untitled)".to_string());
        let canonical_sha256 = compute_canonical_turns_sha256(&turns);
        let is_active = is_path_recently_modified(&p, recent_write_window_s);

        out.push(DiscoveredConversation {
            store_id: "codex".to_string(),
            provider_family: "codex".to_string(),
            native_id: sid,
            title,
            title_is_explicit,
            workspace_path: cwd,
            created_at,
            updated_at,
            updated_epoch,
            is_ephemeral: turns.is_empty(),
            turns,
            canonical_sha256,
            native_sha256,
            is_active,
            provenance,
            linked_t3_native: None,
            handoff_thread_id: None,
        });
    }
    out
}

fn read_grok_conversations(
    grok_dir: &Path,
    recent_write_window_s: f64,
) -> Vec<DiscoveredConversation> {
    discover_grok_sessions(grok_dir, recent_write_window_s)
        .into_iter()
        .map(|rec| DiscoveredConversation {
            store_id: "grok".to_string(),
            provider_family: "grok".to_string(),
            native_id: rec.session_id,
            title: rec.title,
            title_is_explicit: rec.title_is_manual,
            workspace_path: rec.cwd,
            created_at: rec.created_at,
            updated_at: rec.updated_at,
            updated_epoch: rec.updated_epoch,
            is_ephemeral: rec.turns.is_empty() || rec.is_hidden_or_subagent,
            turns: rec.turns,
            canonical_sha256: rec.canonical_sha256,
            native_sha256: rec.native_sha256,
            is_active: rec.is_active,
            provenance: rec.provenance,
            linked_t3_native: None,
            handoff_thread_id: None,
        })
        .collect()
}

fn read_cursor_meta_provenance(db_path: &Path) -> Option<SyncProvenance> {
    let con = open_sqlite_ro(db_path).ok()?;
    let raw_meta: String = con
        .query_row("SELECT value FROM meta WHERE key = '0'", [], |r| r.get(0))
        .ok()?;
    let meta_val: Value = hex_decode(raw_meta.trim())
        .and_then(|b| String::from_utf8(b).ok())
        .and_then(|s| serde_json::from_str(&s).ok())
        .or_else(|| serde_json::from_str(raw_meta.trim()).ok())?;
    let prov = meta_val.get("agent_chat_sync")?;
    serde_json::from_value(prov.clone()).ok()
}

fn read_cursor_conversations(
    cursor_dir: &Path,
    base_dir: &Path,
    store_id: &str,
    active_native_ids: &HashSet<String>,
    recent_write_window_s: f64,
) -> Vec<DiscoveredConversation> {
    let mut out = Vec::new();
    let md5_map = build_cursor_cwd_md5_map(base_dir, cursor_dir, None);

    let mut entries: Vec<(String, PathBuf)> = Vec::new();
    if store_id == "cursor-cli" {
        let chats_dir = cursor_dir.join("chats");
        if let Ok(ws_dirs) = fs::read_dir(&chats_dir) {
            let mut sorted_ws: Vec<PathBuf> = ws_dirs.flatten().map(|e| e.path()).collect();
            sorted_ws.sort();
            for ws_dir in sorted_ws {
                if !ws_dir.is_dir() {
                    continue;
                }
                let h = ws_dir
                    .file_name()
                    .map(|n| n.to_string_lossy().to_ascii_lowercase())
                    .unwrap_or_default();
                let ws_path = md5_map.get(&h).cloned().unwrap_or_default();
                if let Ok(s_dirs) = fs::read_dir(&ws_dir) {
                    let mut sorted_s: Vec<PathBuf> = s_dirs.flatten().map(|e| e.path()).collect();
                    sorted_s.sort();
                    for s_dir in sorted_s {
                        let db = s_dir.join("store.db");
                        if db.is_file() {
                            entries.push((ws_path.clone(), db));
                        }
                    }
                }
            }
        }
    } else if store_id == "cursor-acp" {
        let acp_dir = cursor_dir.join("acp-sessions");
        if let Ok(s_dirs) = fs::read_dir(&acp_dir) {
            let mut sorted_s: Vec<PathBuf> = s_dirs.flatten().map(|e| e.path()).collect();
            sorted_s.sort();
            for s_dir in sorted_s {
                let db = s_dir.join("store.db");
                if db.is_file() {
                    let meta = read_cursor_acp_meta(&s_dir);
                    let cwd = meta
                        .get("cwd")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    entries.push((cwd, db));
                }
            }
        }
    }

    for (ws_path, db_path) in entries {
        let Some(info) = decode_cursor_store_db(&db_path, true) else {
            continue;
        };
        if info.is_subagent {
            continue;
        }
        let provenance = read_cursor_meta_provenance(&db_path);
        let turns: Vec<HubCanonicalTurn> = info
            .turns
            .into_iter()
            .filter_map(|(r, t)| {
                let norm = normalize_turn_text(&t);
                if norm.is_empty() {
                    None
                } else {
                    Some(HubCanonicalTurn {
                        role: r,
                        text: norm,
                        timestamp: String::new(),
                    })
                }
            })
            .collect();
        let canonical_sha256 = compute_canonical_turns_sha256(&turns);
        let updated_epoch = parse_iso_epoch(Some(&info.updated_at))
            .unwrap_or_else(|| file_mtime_secs(&db_path).unwrap_or(0.0));
        let is_active = active_native_ids.contains(&info.id)
            || is_path_recently_modified(&db_path, recent_write_window_s);

        out.push(DiscoveredConversation {
            store_id: store_id.to_string(),
            provider_family: "cursor".to_string(),
            native_id: info.id,
            title: info.title,
            title_is_explicit: !info.raw_name.is_empty() && info.raw_name != "New Agent",
            workspace_path: ws_path,
            created_at: info.created_at,
            updated_at: info.updated_at,
            updated_epoch,
            is_ephemeral: turns.is_empty(),
            turns,
            canonical_sha256,
            native_sha256: info.blobs_sha256,
            is_active,
            provenance,
            linked_t3_native: None,
            handoff_thread_id: None,
        });
    }
    out
}

fn read_cursor_ide_conversations(
    cursor_dir: &Path,
    cursor_desktop_dir: &Path,
    base_dir: &Path,
    recent_write_window_s: f64,
) -> Vec<DiscoveredConversation> {
    let projects_dir = cursor_dir.join("projects");
    if !projects_dir.is_dir() {
        return Vec::new();
    }
    let mut slug_map = build_cursor_project_slug_map(base_dir, cursor_dir, None);
    for ws in build_cursor_desktop_workspace_map(cursor_desktop_dir).into_values() {
        let slug = cursor_sanitize_project_slug(&ws);
        if !slug.is_empty() {
            slug_map.entry(slug).or_insert(ws);
        }
    }
    let desktop_meta = read_cursor_desktop_header_meta(cursor_desktop_dir);

    let mut by_sid: BTreeMap<String, DiscoveredConversation> = BTreeMap::new();
    let Ok(projs) = fs::read_dir(&projects_dir) else {
        return Vec::new();
    };
    let mut proj_dirs: Vec<PathBuf> = projs.flatten().map(|e| e.path()).collect();
    proj_dirs.sort();

    for proj_dir in proj_dirs {
        if !proj_dir.is_dir() {
            continue;
        }
        let slug = proj_dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let ws_path = slug_map.get(&slug).cloned().unwrap_or_default();
        if is_t3_ephemeral_workspace_uris(Some(&ws_path))
            || slug.starts_with("tmp-")
            || slug == "empty-window"
        {
            continue;
        }
        let transcripts_root = proj_dir.join("agent-transcripts");
        let Ok(dirs) = fs::read_dir(&transcripts_root) else {
            continue;
        };
        let mut sess_dirs: Vec<PathBuf> = dirs.flatten().map(|e| e.path()).collect();
        sess_dirs.sort();
        for sdir in sess_dirs {
            if !sdir.is_dir() {
                continue;
            }
            let Ok(files) = fs::read_dir(&sdir) else {
                continue;
            };
            let mut fpaths: Vec<PathBuf> = files.flatten().map(|e| e.path()).collect();
            fpaths.sort();
            for p in fpaths {
                // Only direct JSONL transcripts inside `<uuid>/` (never recurse into `subagents/`).
                if !p.is_file() || p.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                    continue;
                }
                let sid = p
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default();
                if sid.is_empty() {
                    continue;
                }
                let Ok(raw_bytes) = fs::read(&p) else {
                    continue;
                };
                let native_sha256 = hash_bytes(&raw_bytes);
                let Ok((auto_title, raw_turns)) = read_cursor_jsonl_transcript(&p) else {
                    continue;
                };
                if raw_turns
                    .first()
                    .is_some_and(|(_, t)| t.contains(T3_TITLE_GEN_MARKER))
                {
                    continue;
                }
                let turns: Vec<HubCanonicalTurn> = raw_turns
                    .into_iter()
                    .filter_map(|(r, t)| {
                        let norm = normalize_turn_text(&t);
                        if norm.is_empty() {
                            None
                        } else {
                            Some(HubCanonicalTurn {
                                role: r,
                                text: norm,
                                timestamp: String::new(),
                            })
                        }
                    })
                    .collect();
                let canonical_sha256 = compute_canonical_turns_sha256(&turns);
                let mtime = file_mtime_secs(&p).unwrap_or(0.0);
                let updated_at = iso_from_mtime(mtime);
                let (explicit_title, desktop_ws) =
                    desktop_meta.get(&sid).cloned().unwrap_or((None, None));
                let title_is_explicit = explicit_title.is_some();
                let title = explicit_title.unwrap_or(auto_title);
                let resolved_ws = if !ws_path.is_empty() {
                    ws_path.clone()
                } else {
                    desktop_ws.unwrap_or_default()
                };
                let is_active = is_path_recently_modified(&p, recent_write_window_s);

                let conv = DiscoveredConversation {
                    store_id: "cursor-ide".to_string(),
                    provider_family: "cursor".to_string(),
                    native_id: sid.clone(),
                    title,
                    title_is_explicit,
                    workspace_path: resolved_ws,
                    created_at: updated_at.clone(),
                    updated_at,
                    updated_epoch: mtime,
                    is_ephemeral: turns.is_empty(),
                    turns,
                    canonical_sha256,
                    native_sha256,
                    is_active,
                    provenance: None,
                    linked_t3_native: None,
                    handoff_thread_id: None,
                };
                let replace = by_sid.get(&sid).is_none_or(|prev| {
                    conv.turns.len() > prev.turns.len()
                        || (conv.turns.len() == prev.turns.len()
                            && conv.updated_epoch > prev.updated_epoch)
                });
                if replace {
                    by_sid.insert(sid, conv);
                }
            }
        }
    }

    // Deduplicate identical-content checkpoint files within the same workspace, keeping the newest/richest copy.
    let mut by_content: BTreeMap<(String, String), DiscoveredConversation> = BTreeMap::new();
    let mut out = Vec::new();
    for conv in by_sid.into_values() {
        if conv.turns.is_empty() {
            out.push(conv);
            continue;
        }
        let key = (conv.workspace_path.clone(), conv.canonical_sha256.clone());
        let replace = by_content.get(&key).is_none_or(|prev| {
            u8::from(conv.title_is_explicit) > u8::from(prev.title_is_explicit)
                || (conv.title_is_explicit == prev.title_is_explicit
                    && conv.updated_epoch > prev.updated_epoch)
        });
        if replace {
            by_content.insert(key, conv);
        }
    }
    out.extend(by_content.into_values());
    out
}

fn read_cursor_sdk_conversations(
    cursor_dir: &Path,
    cursor_desktop_dir: &Path,
    base_dir: &Path,
    active_native_ids: &HashSet<String>,
    recent_write_window_s: f64,
) -> Vec<DiscoveredConversation> {
    let projects_dir = cursor_dir.join("projects");
    if !projects_dir.is_dir() {
        return Vec::new();
    }
    let mut slug_map = build_cursor_project_slug_map(base_dir, cursor_dir, None);
    for ws in build_cursor_desktop_workspace_map(cursor_desktop_dir).into_values() {
        let slug = cursor_sanitize_project_slug(&ws);
        if !slug.is_empty() {
            slug_map.entry(slug).or_insert(ws);
        }
    }
    let mut out = Vec::new();
    let Ok(projs) = fs::read_dir(&projects_dir) else {
        return out;
    };
    let mut proj_dirs: Vec<PathBuf> = projs.flatten().map(|e| e.path()).collect();
    proj_dirs.sort();
    for proj_dir in proj_dirs {
        let slug = proj_dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let ws_path = slug_map.get(&slug).cloned().unwrap_or_default();
        if is_t3_ephemeral_workspace_uris(Some(&ws_path)) {
            continue;
        }
        let sdk_root = proj_dir.join("sdk-agent-store");
        let Ok(stores) = fs::read_dir(&sdk_root) else {
            continue;
        };
        let mut store_dirs: Vec<PathBuf> = stores.flatten().map(|e| e.path()).collect();
        store_dirs.sort();
        for store_dir in store_dirs {
            let agents_dir = store_dir.join("agents");
            let Ok(agents) = fs::read_dir(&agents_dir) else {
                continue;
            };
            let mut agent_dirs: Vec<PathBuf> = agents.flatten().map(|e| e.path()).collect();
            agent_dirs.sort();
            for adir in agent_dirs {
                let db_path = adir.join("store.db");
                if !db_path.is_file() {
                    continue;
                }
                let Some(info) = decode_cursor_store_db(&db_path, true) else {
                    continue;
                };
                if info.is_subagent || info.first_user_prompt.contains(T3_TITLE_GEN_MARKER) {
                    continue;
                }
                let provenance = read_cursor_meta_provenance(&db_path);
                let turns: Vec<HubCanonicalTurn> = info
                    .turns
                    .into_iter()
                    .filter_map(|(r, t)| {
                        let norm = normalize_turn_text(&t);
                        if norm.is_empty() {
                            None
                        } else {
                            Some(HubCanonicalTurn {
                                role: r,
                                text: norm,
                                timestamp: String::new(),
                            })
                        }
                    })
                    .collect();
                let canonical_sha256 = compute_canonical_turns_sha256(&turns);
                let updated_epoch = parse_iso_epoch(Some(&info.updated_at))
                    .unwrap_or_else(|| file_mtime_secs(&db_path).unwrap_or(0.0));
                let is_active = active_native_ids.contains(&info.id)
                    || is_path_recently_modified(&db_path, recent_write_window_s);
                out.push(DiscoveredConversation {
                    store_id: "cursor-sdk".to_string(),
                    provider_family: "cursor".to_string(),
                    native_id: info.id,
                    title: info.title,
                    title_is_explicit: !info.raw_name.is_empty() && info.raw_name != "New Agent",
                    workspace_path: ws_path.clone(),
                    created_at: info.created_at,
                    updated_at: info.updated_at,
                    updated_epoch,
                    is_ephemeral: turns.is_empty(),
                    turns,
                    canonical_sha256,
                    native_sha256: info.blobs_sha256,
                    is_active,
                    provenance,
                    linked_t3_native: None,
                    handoff_thread_id: None,
                });
            }
        }
    }
    out
}

fn read_cursor_desktop_conversations(
    cursor_desktop_dir: &Path,
    recent_write_window_s: f64,
) -> Vec<DiscoveredConversation> {
    let db_path = cursor_desktop_dir
        .join("User")
        .join("globalStorage")
        .join("state.vscdb");
    let db_active = is_path_recently_modified(&db_path, recent_write_window_s);
    discover_cursor_desktop_sessions(cursor_desktop_dir)
        .into_iter()
        .filter_map(|sess| {
            if is_t3_ephemeral_workspace_uris(Some(&sess.workspace_path)) {
                return None;
            }
            let turns: Vec<HubCanonicalTurn> = sess
                .turns
                .into_iter()
                .filter_map(|(r, t, ts)| {
                    let norm = normalize_turn_text(&t);
                    if norm.is_empty() {
                        None
                    } else {
                        Some(HubCanonicalTurn {
                            role: r,
                            text: norm,
                            timestamp: ts,
                        })
                    }
                })
                .collect();
            if turns
                .first()
                .is_some_and(|t| t.text.contains(T3_TITLE_GEN_MARKER))
            {
                return None;
            }
            let canonical_sha256 = compute_canonical_turns_sha256(&turns);
            Some(DiscoveredConversation {
                store_id: "cursor-desktop".to_string(),
                provider_family: "cursor".to_string(),
                native_id: sess.composer_id,
                title: sess.title,
                title_is_explicit: sess.title_is_explicit,
                workspace_path: sess.workspace_path,
                created_at: sess.created_at,
                updated_at: sess.updated_at,
                updated_epoch: sess.updated_epoch,
                is_ephemeral: turns.is_empty(),
                turns,
                canonical_sha256,
                native_sha256: sess.native_sha256,
                is_active: db_active,
                provenance: None,
                linked_t3_native: None,
                handoff_thread_id: None,
            })
        })
        .collect()
}

fn read_gemini_conversations(
    gemini_dir: &Path,
    recent_write_window_s: f64,
) -> Vec<DiscoveredConversation> {
    discover_gemini_sessions(gemini_dir, recent_write_window_s)
        .into_iter()
        .map(|rec| DiscoveredConversation {
            store_id: "gemini".to_string(),
            provider_family: "gemini".to_string(),
            native_id: rec.session_id,
            title: rec.title,
            title_is_explicit: rec.title_is_explicit,
            workspace_path: rec.cwd,
            created_at: rec.created_at,
            updated_at: rec.updated_at,
            updated_epoch: rec.updated_epoch,
            is_ephemeral: rec.turns.is_empty() || rec.is_subagent,
            turns: rec.turns,
            canonical_sha256: rec.canonical_sha256,
            native_sha256: rec.native_sha256,
            is_active: rec.is_active,
            provenance: rec.provenance,
            linked_t3_native: None,
            handoff_thread_id: None,
        })
        .collect()
}

fn read_antigravity_turns_from_db(
    store: &AntigravityStore,
    cid: &str,
) -> (Vec<HubCanonicalTurn>, bool, String, Option<String>) {
    let db_path = store.root.join("conversations").join(format!("{cid}.db"));
    let mut turns = Vec::new();
    let mut is_ephemeral = false;
    let mut has_planner_response = false;
    let mut handoff_thread_id: Option<String> = None;
    let mut seen_first_user = false;
    let mut sig_hasher = Sha256::new();

    if let Ok(con) = open_sqlite_ro(&db_path)
        && let Ok(mut stmt) =
            con.prepare("SELECT idx, step_type, step_payload FROM steps ORDER BY idx ASC")
        && let Ok(rows) = stmt.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, Option<Vec<u8>>>(2)?,
            ))
        })
    {
        for r in rows.flatten() {
            let (idx, st, payload_opt) = r;
            let payload = payload_opt.unwrap_or_default();
            sig_hasher.update(idx.to_le_bytes());
            sig_hasher.update(st.to_le_bytes());
            sig_hasher.update(&payload);
            match st {
                14 => {
                    if let Some(raw_text) = extract_step_user_text(&payload) {
                        if raw_text.contains(T3_TITLE_GEN_MARKER) {
                            is_ephemeral = true;
                        }
                        if !seen_first_user {
                            seen_first_user = true;
                            handoff_thread_id = extract_t3_handoff_thread_id_from_text(&raw_text);
                        }
                        let cleaned = normalize_turn_text(&clean_antigravity_user_text(&raw_text));
                        if !cleaned.is_empty() {
                            turns.push(HubCanonicalTurn {
                                role: "user".to_string(),
                                text: cleaned,
                                timestamp: String::new(),
                            });
                        }
                    }
                }
                15 => {
                    has_planner_response = true;
                    if let Some(raw_text) = extract_step_planner_text(&payload) {
                        let cleaned = normalize_turn_text(&raw_text);
                        if !cleaned.is_empty() {
                            turns.push(HubCanonicalTurn {
                                role: "assistant".to_string(),
                                text: cleaned,
                                timestamp: String::new(),
                            });
                        }
                    }
                }
                _ => {}
            }
        }
    }

    // Fallback to transcript*.jsonl if steps didn't contain decoded text.
    if turns.is_empty() {
        let logs_dir = store
            .root
            .join("brain")
            .join(cid)
            .join(".system_generated")
            .join("logs");
        let full = logs_dir.join("transcript_full.jsonl");
        let tpath = if full.is_file() {
            full
        } else {
            logs_dir.join("transcript.jsonl")
        };
        if tpath.is_file()
            && let Ok(fh) = File::open(&tpath)
        {
            for line in BufReader::new(fh).lines().map_while(Result::ok) {
                if line.trim().is_empty() {
                    continue;
                }
                let Ok(obj) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                let st = obj.get("type").and_then(Value::as_str).unwrap_or("");
                let content = obj.get("content").and_then(Value::as_str).unwrap_or("");
                if st == "USER_INPUT" {
                    if content.contains(T3_TITLE_GEN_MARKER) {
                        is_ephemeral = true;
                    }
                    if !seen_first_user {
                        seen_first_user = true;
                        handoff_thread_id = extract_t3_handoff_thread_id_from_text(content);
                    }
                    let cleaned = normalize_turn_text(&clean_antigravity_user_text(content));
                    if !cleaned.is_empty() {
                        turns.push(HubCanonicalTurn {
                            role: "user".to_string(),
                            text: cleaned,
                            timestamp: String::new(),
                        });
                    }
                } else if st == "PLANNER_RESPONSE" {
                    has_planner_response = true;
                    let cleaned = normalize_turn_text(content);
                    if !cleaned.is_empty() {
                        turns.push(HubCanonicalTurn {
                            role: "assistant".to_string(),
                            text: cleaned,
                            timestamp: String::new(),
                        });
                    }
                }
            }
        }
    }

    // Rolled-back T3 handoff stub (user handoff prompt with zero planner responses) must be skipped
    // just like `antigravity.rs` `is_aborted_handoff`, never converted into other products.
    if handoff_thread_id.is_some() && !has_planner_response {
        is_ephemeral = true;
    }

    (
        turns,
        is_ephemeral,
        hex_encode(&sig_hasher.finalize()),
        handoff_thread_id,
    )
}

fn read_antigravity_conversations(
    store: &AntigravityStore,
    active_native_ids: &HashSet<String>,
    recent_write_window_s: f64,
) -> Vec<DiscoveredConversation> {
    let conv_dir = store.root.join("conversations");
    if !conv_dir.is_dir() {
        return Vec::new();
    }
    let sum_data = read_antigravity_summaries(store).ok();
    let mut cids = Vec::new();
    if let Ok(entries) = fs::read_dir(&conv_dir) {
        for e in entries.flatten() {
            let p = e.path();
            if p.is_file()
                && p.extension().and_then(|ex| ex.to_str()) == Some("db")
                && let Some(stem) = p.file_stem().map(|s| s.to_string_lossy().into_owned())
                && !stem.is_empty()
            {
                cids.push(stem);
            }
        }
    }
    cids.sort();

    let mut out = Vec::new();
    for cid in cids {
        let db_path = conv_dir.join(format!("{cid}.db"));
        let rec = sum_data.as_ref().and_then(|s| s.rows.get(&cid));
        let ws_raw = rec.and_then(|r| r.get("workspace_uris").and_then(SqlCell::as_str));
        if is_t3_ephemeral_workspace_uris(ws_raw) {
            continue;
        }

        let mut workspace_path = String::new();
        if let Some(raw) = ws_raw
            && let Ok(Value::Array(arr)) = serde_json::from_str::<Value>(raw)
            && let Some(first) = arr.first().and_then(Value::as_str)
            && let Some(path_str) = file_uri_to_path(first)
        {
            workspace_path = path_str;
        }
        if workspace_path.is_empty()
            && let Ok(con) = open_sqlite_ro(&db_path)
            && let Ok(blob) = con.query_row(
                "SELECT data FROM trajectory_metadata_blob LIMIT 1",
                [],
                |r| r.get::<_, Vec<u8>>(0),
            )
        {
            let uris = extract_file_uris_from_blob(&blob);
            if uris.iter().any(|u| is_t3_ephemeral_workspace_uris(Some(u))) {
                continue;
            }
            if let Some(first) = uris.first()
                && let Some(p) = file_uri_to_path(first)
            {
                workspace_path = p;
            }
        }

        let (turns, is_ephemeral_steps, native_sha256, handoff_thread_id) =
            read_antigravity_turns_from_db(store, &cid);
        if is_ephemeral_steps {
            continue;
        }

        let prov_path = store
            .root
            .join("brain")
            .join(&cid)
            .join(".agent-chat-sync.json");
        let provenance: Option<SyncProvenance> = fs::read_to_string(&prov_path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok());

        let raw_title = rec
            .and_then(|r| r.get("title").and_then(SqlCell::as_str))
            .map(str::trim)
            .unwrap_or("");
        let title = if !raw_title.is_empty() {
            raw_title.to_string()
        } else if let Some(r) = rec {
            resolve_antigravity_title(&[(store, r)], &cid, None)
        } else {
            turns
                .iter()
                .find(|t| t.role == "user")
                .map(|t| summarize_one_line(&t.text, 80))
                .unwrap_or_else(|| "(untitled)".to_string())
        };

        let mtime = file_mtime_secs(&db_path).unwrap_or(0.0);
        let updated_at = rec
            .and_then(|r| r.get("last_modified_time").and_then(SqlCell::as_str))
            .filter(|s| !s.is_empty())
            .map(ToString::to_string)
            .unwrap_or_else(|| iso_from_mtime(mtime));
        let updated_epoch = parse_iso_epoch(Some(&updated_at))
            .map(|e| e.max(mtime))
            .unwrap_or(mtime);

        let canonical_sha256 = compute_canonical_turns_sha256(&turns);
        let is_active = active_native_ids.contains(&cid)
            || is_path_recently_modified(&db_path, recent_write_window_s);

        out.push(DiscoveredConversation {
            store_id: store.label.clone(),
            provider_family: "antigravity".to_string(),
            native_id: cid,
            title,
            title_is_explicit: !raw_title.is_empty(),
            workspace_path,
            created_at: updated_at.clone(),
            updated_at,
            updated_epoch,
            is_ephemeral: is_ephemeral_steps || turns.is_empty(),
            turns,
            canonical_sha256,
            native_sha256,
            is_active,
            provenance,
            linked_t3_native: None,
            handoff_thread_id,
        });
    }
    out
}

fn read_t3_conversations(base_dir: &Path) -> Vec<DiscoveredConversation> {
    let db_path = base_dir.join("userdata").join("statev2.sqlite");
    if !db_path.is_file() {
        return Vec::new();
    }
    let Ok(con) = open_sqlite_ro(&db_path) else {
        return Vec::new();
    };
    let (by_tid, _) = read_t3_provider_thread_info(base_dir);
    let (active_tids, _) = read_active_t3_runs(base_dir);

    let Ok(mut stmt) = con.prepare(
        "SELECT t.thread_id, t.title, t.updated_at, p.workspace_root
         FROM orchestration_v2_projection_threads t
         LEFT JOIN projection_projects p ON p.project_id = t.project_id
         WHERE t.deleted_at IS NULL
         ORDER BY t.updated_at DESC",
    ) else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map([], |r| {
        Ok((
            r.get::<_, Option<String>>(0)?,
            r.get::<_, Option<String>>(1)?,
            r.get::<_, Option<String>>(2)?,
            r.get::<_, Option<String>>(3)?,
        ))
    }) else {
        return Vec::new();
    };

    let mut out = Vec::new();
    for r in rows.flatten() {
        let Some(tid) = r.0.filter(|s| !s.is_empty()) else {
            continue;
        };
        let title =
            r.1.map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "(untitled)".to_string());
        let updated_at = r.2.unwrap_or_default();
        let workspace_path = r.3.unwrap_or_default();

        let mut turns = Vec::new();
        if let Ok(mut mstmt) = con.prepare(
            "SELECT role, payload_json, created_at FROM orchestration_v2_projection_messages
             WHERE thread_id = ?1 ORDER BY created_at ASC",
        ) && let Ok(mrows) = mstmt.query_map([&tid], |mr| {
            Ok((
                mr.get::<_, String>(0)?,
                mr.get::<_, String>(1)?,
                mr.get::<_, Option<String>>(2)?,
            ))
        }) {
            for (role, payload_json, created_at) in mrows.flatten() {
                if role != "user" && role != "assistant" {
                    continue;
                }
                if let Ok(payload) = serde_json::from_str::<Value>(&payload_json)
                    && let Some(txt) = payload.get("text").and_then(Value::as_str)
                {
                    let norm = normalize_turn_text(txt);
                    if !norm.is_empty() {
                        turns.push(HubCanonicalTurn {
                            role,
                            text: norm,
                            timestamp: created_at.unwrap_or_default(),
                        });
                    }
                }
            }
        }

        let linked_t3_native = by_tid.get(&tid).and_then(|info| {
            if info.native_id.is_empty() {
                return None;
            }
            let fam = match info.driver.as_str() {
                "claudeAgent" => "claude",
                "codex" => "codex",
                "cursor" => "cursor",
                "acpRegistry" => {
                    if info
                        .provider_instance_id
                        .to_ascii_lowercase()
                        .contains("cursor")
                    {
                        "cursor"
                    } else {
                        "antigravity"
                    }
                }
                _ => return None,
            };
            Some((fam.to_string(), info.native_id.clone()))
        });

        let canonical_sha256 = compute_canonical_turns_sha256(&turns);
        let updated_epoch = parse_iso_epoch(Some(&updated_at)).unwrap_or(0.0);

        out.push(DiscoveredConversation {
            store_id: "t3".to_string(),
            provider_family: "t3".to_string(),
            native_id: tid.clone(),
            title,
            title_is_explicit: true,
            workspace_path,
            created_at: turns
                .first()
                .map(|t| t.timestamp.clone())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| updated_at.clone()),
            updated_at,
            updated_epoch,
            is_ephemeral: turns.is_empty(),
            turns,
            canonical_sha256: canonical_sha256.clone(),
            native_sha256: canonical_sha256,
            is_active: active_tids.contains(&tid),
            provenance: None,
            linked_t3_native,
            handoff_thread_id: None,
        });
    }
    out
}

fn backdate_to_source_epoch(path: &Path, source_epoch: f64, recent_write_window_s: f64) {
    let now = now_epoch_secs();
    let safe_max = (now - recent_write_window_s - 2.0).max(1.0);
    let target = if source_epoch > 1.0 {
        source_epoch.min(safe_max)
    } else {
        safe_max
    };
    let secs = target.floor() as i64;
    set_path_times_ns(path, secs, 0, secs, 0);
}

// ============================================================================
// Native Cross-Product Writers (Zero LLM calls!)
// ============================================================================

pub fn write_claude_session(
    claude_dir: &Path,
    spec: &SessionWriteSpec<'_>,
) -> Result<(PathBuf, String), String> {
    let session_id = spec.session_id;
    let cwd = spec.cwd;
    let title = spec.title;
    let created_at = spec.created_at;
    let updated_at = spec.updated_at;
    let turns = spec.turns;
    let provenance = spec.provenance;
    let source_epoch = spec.source_epoch;
    let recent_write_window_s = spec.recent_write_window_s;
    let ws = if cwd.trim().is_empty() {
        "/workspaces"
    } else {
        cwd.trim()
    };
    let proj_slug = encode_claude_project_dir(ws);
    let out_path = claude_dir
        .join("projects")
        .join(&proj_slug)
        .join(format!("{session_id}.jsonl"));

    // Reuse existing path if the session already exists under a different slug dir.
    let existing = fs::read_dir(claude_dir.join("projects"))
        .ok()
        .and_then(|entries| {
            let target = format!("{session_id}.jsonl");
            entries
                .flatten()
                .map(|e| e.path().join(&target))
                .find(|p| p.is_file())
        });
    let final_path = existing.unwrap_or(out_path);

    let fallback_ts = if !updated_at.is_empty() {
        updated_at.to_string()
    } else if !created_at.is_empty() {
        created_at.to_string()
    } else {
        iso_from_mtime(now_epoch_secs())
    };

    let mut lines = Vec::with_capacity(turns.len() + 1);
    let mut prev_uuid: Option<String> = None;
    for (idx, t) in turns.iter().enumerate() {
        let turn_uuid = Uuid::new_v5(
            &Uuid::NAMESPACE_OID,
            format!("claude-turn:{session_id}:{idx}").as_bytes(),
        )
        .to_string();
        let ts = if !t.timestamp.is_empty() {
            t.timestamp.clone()
        } else {
            fallback_ts.clone()
        };
        let role = if t.role.eq_ignore_ascii_case("user") {
            "user"
        } else {
            "assistant"
        };
        let mut obj = Map::new();
        obj.insert(
            "parentUuid".to_string(),
            prev_uuid
                .as_ref()
                .map(|u| Value::String(u.clone()))
                .unwrap_or(Value::Null),
        );
        obj.insert("isSidechain".to_string(), Value::Bool(false));
        obj.insert(
            "userType".to_string(),
            Value::String("external".to_string()),
        );
        obj.insert("cwd".to_string(), Value::String(ws.to_string()));
        obj.insert(
            "sessionId".to_string(),
            Value::String(session_id.to_string()),
        );
        obj.insert("version".to_string(), Value::String("2.1.0".to_string()));
        obj.insert("type".to_string(), Value::String(role.to_string()));
        obj.insert(
            "message".to_string(),
            json!({
                "role": role,
                "content": t.text,
            }),
        );
        obj.insert("uuid".to_string(), Value::String(turn_uuid.clone()));
        obj.insert("timestamp".to_string(), Value::String(ts));
        if idx == 0
            && let Ok(pv) = serde_json::to_value(provenance)
        {
            obj.insert("agentChatSync".to_string(), pv);
        }
        lines.push(Value::Object(obj).to_string());
        prev_uuid = Some(turn_uuid);
    }

    if let Some(leaf) = &prev_uuid
        && !title.trim().is_empty()
    {
        lines.push(
            json!({
                "type": "summary",
                "summary": summarize_one_line(title, 140),
                "leafUuid": leaf,
            })
            .to_string(),
        );
    }

    let mut bytes = lines.join("\n").into_bytes();
    bytes.push(b'\n');
    atomic_write_file(&final_path, &bytes, 0o600)?;
    backdate_to_source_epoch(&final_path, source_epoch, recent_write_window_s);
    Ok((final_path, hash_bytes(&bytes)))
}

fn find_existing_codex_rollout(codex_dir: &Path, session_id: &str) -> Option<PathBuf> {
    let mut files = Vec::new();
    collect_jsonl_recursive(&codex_dir.join("sessions"), &mut files);
    files.into_iter().find(|p| {
        p.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.contains(session_id))
    })
}

fn upsert_codex_session_index(
    codex_dir: &Path,
    session_id: &str,
    title: &str,
    updated_at: &str,
) -> Result<(), String> {
    let idx_path = codex_dir.join("session_index.jsonl");
    let mut kept_lines = Vec::new();
    if let Ok(text) = fs::read_to_string(&idx_path) {
        for line in text.lines() {
            if line.trim().is_empty() {
                continue;
            }
            if let Ok(obj) = serde_json::from_str::<Value>(line)
                && obj.get("id").and_then(Value::as_str) == Some(session_id)
            {
                continue;
            }
            kept_lines.push(line.to_string());
        }
    }
    kept_lines.push(
        json!({
            "id": session_id,
            "thread_name": summarize_one_line(title, 140),
            "updated_at": updated_at,
        })
        .to_string(),
    );
    let mut bytes = kept_lines.join("\n").into_bytes();
    bytes.push(b'\n');
    atomic_write_file(&idx_path, &bytes, 0o600)
}

struct CodexStateRow<'a> {
    session_id: &'a str,
    rollout_path: &'a Path,
    cwd: &'a str,
    title: &'a str,
    first_user_msg: &'a str,
    created_epoch: i64,
    updated_epoch: i64,
}

fn upsert_codex_state_sqlite_if_present(codex_dir: &Path, row: &CodexStateRow<'_>) {
    let session_id = row.session_id;
    let rollout_path = row.rollout_path;
    let cwd = row.cwd;
    let title = row.title;
    let first_user_msg = row.first_user_msg;
    let created_epoch = row.created_epoch;
    let updated_epoch = row.updated_epoch;
    let db_path = codex_dir.join("state_5.sqlite");
    if !db_path.is_file() {
        return;
    }
    let Ok(con) = open_sqlite_rw(&db_path, 5) else {
        return;
    };
    let cols: Vec<String> = con
        .prepare("PRAGMA table_info(threads)")
        .ok()
        .and_then(|mut st| {
            st.query_map([], |r| r.get::<_, String>(1))
                .ok()
                .map(|rows| rows.flatten().collect())
        })
        .unwrap_or_default();
    if cols.is_empty()
        || !cols.iter().any(|c| c == "id")
        || !cols.iter().any(|c| c == "rollout_path")
    {
        return;
    }
    let mut col_names: Vec<&str> = Vec::new();
    let mut vals: Vec<rusqlite::types::Value> = Vec::new();
    let push_str = |col_names: &mut Vec<&str>,
                    vals: &mut Vec<rusqlite::types::Value>,
                    col: &'static str,
                    v: String| {
        if cols.iter().any(|c| c == col) {
            col_names.push(col);
            vals.push(rusqlite::types::Value::Text(v));
        }
    };
    let push_int = |col_names: &mut Vec<&str>,
                    vals: &mut Vec<rusqlite::types::Value>,
                    col: &'static str,
                    v: i64| {
        if cols.iter().any(|c| c == col) {
            col_names.push(col);
            vals.push(rusqlite::types::Value::Integer(v));
        }
    };

    push_str(&mut col_names, &mut vals, "id", session_id.to_string());
    push_str(
        &mut col_names,
        &mut vals,
        "rollout_path",
        rollout_path.to_string_lossy().into_owned(),
    );
    push_int(&mut col_names, &mut vals, "created_at", created_epoch);
    push_int(&mut col_names, &mut vals, "updated_at", updated_epoch);
    push_str(&mut col_names, &mut vals, "source", "cli".to_string());
    push_str(
        &mut col_names,
        &mut vals,
        "model_provider",
        "openai".to_string(),
    );
    push_str(&mut col_names, &mut vals, "cwd", cwd.to_string());
    push_str(&mut col_names, &mut vals, "title", title.to_string());
    push_str(
        &mut col_names,
        &mut vals,
        "first_user_message",
        first_user_msg.to_string(),
    );
    push_str(
        &mut col_names,
        &mut vals,
        "sandbox_policy",
        "{}".to_string(),
    );
    push_str(
        &mut col_names,
        &mut vals,
        "approval_mode",
        "on-request".to_string(),
    );
    push_str(
        &mut col_names,
        &mut vals,
        "cli_version",
        "0.180.0".to_string(),
    );
    push_int(&mut col_names, &mut vals, "tokens_used", 0);
    push_int(&mut col_names, &mut vals, "has_user_event", 1);
    push_int(&mut col_names, &mut vals, "archived", 0);

    let placeholders: Vec<String> = (1..=col_names.len()).map(|i| format!("?{i}")).collect();
    let sql = format!(
        "INSERT INTO threads ({}) VALUES ({}) \
         ON CONFLICT(id) DO UPDATE SET rollout_path = excluded.rollout_path, updated_at = excluded.updated_at, title = excluded.title",
        col_names.join(", "),
        placeholders.join(", ")
    );
    let _ = con.execute(&sql, rusqlite::params_from_iter(vals));
}

pub fn write_codex_session(
    codex_dir: &Path,
    spec: &SessionWriteSpec<'_>,
) -> Result<(PathBuf, String), String> {
    let session_id = spec.session_id;
    let cwd = spec.cwd;
    let title = spec.title;
    let created_at = spec.created_at;
    let updated_at = spec.updated_at;
    let turns = spec.turns;
    let provenance = spec.provenance;
    let source_epoch = spec.source_epoch;
    let recent_write_window_s = spec.recent_write_window_s;
    let ws = if cwd.trim().is_empty() {
        "/workspaces"
    } else {
        cwd.trim()
    };
    let created_ep = parse_iso_epoch(Some(created_at)).unwrap_or_else(|| {
        if source_epoch > 1.0 {
            source_epoch
        } else {
            now_epoch_secs()
        }
    });
    let updated_ep = parse_iso_epoch(Some(updated_at)).unwrap_or_else(|| {
        if source_epoch > 1.0 {
            source_epoch
        } else {
            now_epoch_secs()
        }
    });
    let created_iso = if !created_at.is_empty() {
        created_at.to_string()
    } else {
        iso_from_mtime(created_ep)
    };
    let updated_iso = if !updated_at.is_empty() {
        updated_at.to_string()
    } else {
        iso_from_mtime(updated_ep)
    };

    let final_path = find_existing_codex_rollout(codex_dir, session_id).unwrap_or_else(|| {
        let date_str = iso_from_mtime(created_ep); // YYYY-MM-DDTHH:MM:SSZ
        let year = &date_str[0..4];
        let month = &date_str[5..7];
        let day = &date_str[8..10];
        let stamp = date_str.trim_end_matches('Z').replace(':', "-");
        codex_dir
            .join("sessions")
            .join(year)
            .join(month)
            .join(day)
            .join(format!("rollout-{stamp}-{session_id}.jsonl"))
    });

    let mut lines = Vec::with_capacity(turns.len() * 2 + 1);
    lines.push(
        json!({
            "timestamp": created_iso,
            "type": "session_meta",
            "payload": {
                "id": session_id,
                "session_id": session_id,
                "timestamp": created_iso,
                "cwd": ws,
                "originator": "agent-chat-sync",
                "cli_version": "0.180.0",
                "source": "cli",
                "agent_chat_sync": provenance,
            }
        })
        .to_string(),
    );

    let mut first_user_msg = String::new();
    for t in turns {
        let ts = if !t.timestamp.is_empty() {
            t.timestamp.clone()
        } else {
            updated_iso.clone()
        };
        if t.role.eq_ignore_ascii_case("user") {
            if first_user_msg.is_empty() {
                first_user_msg = t.text.clone();
            }
            lines.push(
                json!({
                    "timestamp": ts,
                    "type": "response_item",
                    "payload": {
                        "type": "message",
                        "role": "user",
                        "content": [{ "type": "input_text", "text": t.text }]
                    }
                })
                .to_string(),
            );
            lines.push(
                json!({
                    "timestamp": ts,
                    "type": "event_msg",
                    "payload": {
                        "type": "user_message",
                        "message": t.text,
                    }
                })
                .to_string(),
            );
        } else {
            lines.push(
                json!({
                    "timestamp": ts,
                    "type": "response_item",
                    "payload": {
                        "type": "message",
                        "role": "assistant",
                        "content": [{ "type": "output_text", "text": t.text }]
                    }
                })
                .to_string(),
            );
            lines.push(
                json!({
                    "timestamp": ts,
                    "type": "event_msg",
                    "payload": {
                        "type": "agent_message",
                        "message": t.text,
                    }
                })
                .to_string(),
            );
        }
    }

    let mut bytes = lines.join("\n").into_bytes();
    bytes.push(b'\n');
    atomic_write_file(&final_path, &bytes, 0o600)?;
    backdate_to_source_epoch(&final_path, source_epoch, recent_write_window_s);

    upsert_codex_session_index(codex_dir, session_id, title, &updated_iso)?;
    upsert_codex_state_sqlite_if_present(
        codex_dir,
        &CodexStateRow {
            session_id,
            rollout_path: &final_path,
            cwd: ws,
            title,
            first_user_msg: &first_user_msg,
            created_epoch: created_ep.floor() as i64,
            updated_epoch: updated_ep.floor() as i64,
        },
    );

    Ok((final_path, hash_bytes(&bytes)))
}

fn sha256_raw(bytes: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(bytes);
    let dig = h.finalize();
    let mut arr = [0u8; 32];
    arr.copy_from_slice(&dig);
    arr
}

pub fn write_cursor_session(
    cursor_dir: &Path,
    store_id: &str,
    spec: &SessionWriteSpec<'_>,
) -> Result<(PathBuf, String), String> {
    let session_id = spec.session_id;
    let cwd = spec.cwd;
    let title = spec.title;
    let created_at = spec.created_at;
    let turns = spec.turns;
    let provenance = spec.provenance;
    let source_epoch = spec.source_epoch;
    let recent_write_window_s = spec.recent_write_window_s;
    let ws = if cwd.trim().is_empty() {
        "/workspaces"
    } else {
        cwd.trim()
    };
    let db_path = if store_id == "cursor-acp" {
        cursor_dir
            .join("acp-sessions")
            .join(session_id)
            .join("store.db")
    } else {
        let md5_hex = cursor_cwd_md5(ws);
        cursor_dir
            .join("chats")
            .join(md5_hex)
            .join(session_id)
            .join("store.db")
    };
    if let Some(parent) = db_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("create cursor session dir {}: {e}", parent.display()))?;
    }

    // Build exact Cursor protobuf blob graph matching `decode_cursor_store_db`:
    // group consecutive (user, [assistant...]) pairs into turns.
    let mut blobs: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    let mut turn_hashes: Vec<[u8; 32]> = Vec::new();
    let mut i = 0usize;
    while i < turns.len() {
        let mut user_hash: Option<[u8; 32]> = None;
        if turns[i].role.eq_ignore_ascii_case("user") {
            let um_bytes = encode_fields(&[PbField {
                field_num: 1,
                wire_type: 2,
                raw: turns[i].text.as_bytes().to_vec(),
            }]);
            let h = sha256_raw(&um_bytes);
            blobs.insert(hex_encode(&h), um_bytes);
            user_hash = Some(h);
            i += 1;
        }
        let mut step_hashes: Vec<[u8; 32]> = Vec::new();
        while i < turns.len() && !turns[i].role.eq_ignore_ascii_case("user") {
            let asst_inner = encode_fields(&[PbField {
                field_num: 1,
                wire_type: 2,
                raw: turns[i].text.as_bytes().to_vec(),
            }]);
            let step_bytes = encode_fields(&[PbField {
                field_num: 1,
                wire_type: 2,
                raw: asst_inner,
            }]);
            let h = sha256_raw(&step_bytes);
            blobs.insert(hex_encode(&h), step_bytes);
            step_hashes.push(h);
            i += 1;
        }
        let mut at_fields = Vec::new();
        if let Some(uh) = user_hash {
            at_fields.push(PbField {
                field_num: 1,
                wire_type: 2,
                raw: uh.to_vec(),
            });
        }
        for sh in step_hashes {
            at_fields.push(PbField {
                field_num: 2,
                wire_type: 2,
                raw: sh.to_vec(),
            });
        }
        let agent_turn_bytes = encode_fields(&at_fields);
        let turn_bytes = encode_fields(&[PbField {
            field_num: 1,
            wire_type: 2,
            raw: agent_turn_bytes,
        }]);
        let th = sha256_raw(&turn_bytes);
        blobs.insert(hex_encode(&th), turn_bytes);
        turn_hashes.push(th);
    }

    let root_fields: Vec<PbField> = turn_hashes
        .iter()
        .map(|th| PbField {
            field_num: 8,
            wire_type: 2,
            raw: th.to_vec(),
        })
        .collect();
    let root_bytes = encode_fields(&root_fields);
    let root_hash = sha256_raw(&root_bytes);
    let root_hex = hex_encode(&root_hash);
    blobs.insert(root_hex.clone(), root_bytes);

    let created_ms = parse_iso_epoch(Some(created_at)).unwrap_or_else(|| {
        if source_epoch > 1.0 {
            source_epoch
        } else {
            now_epoch_secs()
        }
    }) * 1000.0;
    let meta_json = json!({
        "agentId": session_id,
        "latestRootBlobId": root_hex,
        "name": summarize_one_line(title, 140),
        "mode": "default",
        "createdAt": created_ms.round() as i64,
        "lastUsedModel": "default",
        "agent_chat_sync": provenance,
    });
    let meta_hex = hex_encode(meta_json.to_string().as_bytes());

    let tmp_db = db_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join(format!(".store.db.tmp.{}", std::process::id()));
    let _ = fs::remove_file(&tmp_db);
    let res = (|| -> Result<(), String> {
        let con = open_sqlite_rw(&tmp_db, 10)
            .map_err(|e| format!("create cursor tmp db {}: {e}", tmp_db.display()))?;
        con.execute_batch(
            "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT);
             CREATE TABLE blobs (id TEXT PRIMARY KEY, data BLOB);",
        )
        .map_err(|e| format!("cursor tmp schema: {e}"))?;
        con.execute(
            "INSERT INTO meta (key, value) VALUES ('0', ?1)",
            [&meta_hex],
        )
        .map_err(|e| format!("cursor insert meta: {e}"))?;
        for (bid, data) in &blobs {
            con.execute(
                "INSERT INTO blobs (id, data) VALUES (?1, ?2)",
                params![bid, data],
            )
            .map_err(|e| format!("cursor insert blob: {e}"))?;
        }
        drop(con);
        let _ = fs::set_permissions(&tmp_db, fs::Permissions::from_mode(0o600));
        fs::rename(&tmp_db, &db_path).map_err(|e| format!("rename cursor store.db: {e}"))?;
        Ok(())
    })();
    if let Err(err) = res {
        let _ = fs::remove_file(&tmp_db);
        return Err(err);
    }

    if store_id == "cursor-acp"
        && let Some(parent) = db_path.parent()
    {
        let acp_meta = json!({
            "cwd": ws,
            "title": summarize_one_line(title, 140),
        });
        let mut b = serde_json::to_string_pretty(&acp_meta)
            .unwrap_or_else(|_| "{}".to_string())
            .into_bytes();
        b.push(b'\n');
        let _ = atomic_write_file(&parent.join("meta.json"), &b, 0o600);
    }

    backdate_to_source_epoch(&db_path, source_epoch, recent_write_window_s);

    let sig = decode_cursor_store_db(&db_path, false)
        .map(|i| i.blobs_sha256)
        .unwrap_or_else(|| root_hex.clone());
    Ok((db_path, sig))
}

pub fn write_antigravity_session(
    store: &AntigravityStore,
    spec: &SessionWriteSpec<'_>,
) -> Result<(PathBuf, String), String> {
    let cid = spec.session_id;
    let cwd = spec.cwd;
    let title = spec.title;
    let created_at = spec.created_at;
    let updated_at = spec.updated_at;
    let turns = spec.turns;
    let provenance = spec.provenance;
    let source_epoch = spec.source_epoch;
    let recent_write_window_s = spec.recent_write_window_s;
    let conv_dir = store.root.join("conversations");
    fs::create_dir_all(&conv_dir)
        .map_err(|e| format!("create antigravity conversations dir: {e}"))?;
    let db_path = conv_dir.join(format!("{cid}.db"));

    let traj_id = derive_traj_id(cid);
    let is_ide = is_antigravity_ide_store(store);
    let ws = if cwd.trim().is_empty() {
        "/workspaces"
    } else {
        cwd.trim()
    };
    let ws_uri = if ws.starts_with("file://") {
        ws.to_string()
    } else {
        format!("file://{ws}")
    };
    let project_id = if is_ide { "" } else { "default-cli-project" };
    let created_ep = parse_iso_epoch(Some(created_at))
        .unwrap_or_else(|| {
            if source_epoch > 1.0 {
                source_epoch
            } else {
                now_epoch_secs()
            }
        })
        .max(1.0) as u64;
    let updated_ep = parse_iso_epoch(Some(updated_at))
        .unwrap_or_else(|| {
            if source_epoch > 1.0 {
                source_epoch
            } else {
                now_epoch_secs()
            }
        })
        .max(1.0) as u64;
    let updated_iso = if !updated_at.is_empty() {
        updated_at.to_string()
    } else {
        iso_from_mtime(updated_ep as f64)
    };

    let tmb = build_antigravity_trajectory_metadata_blob(cid, &ws_uri, project_id, created_ep);
    let mut last_user_step_idx = 0usize;
    let mut preview = String::new();
    let mut sig_hasher = Sha256::new();
    let mut transcript_lines = Vec::with_capacity(turns.len());

    let tmp_db = conv_dir.join(format!(".{cid}.db.tmp.{}", std::process::id()));
    let _ = fs::remove_file(&tmp_db);
    let build_res = (|| -> Result<(), String> {
        let con =
            open_sqlite_rw(&tmp_db, 10).map_err(|e| format!("open antigravity tmp db: {e}"))?;
        con.execute_batch(
            "PRAGMA user_version = 1;
             CREATE TABLE `trajectory_meta` (`trajectory_id` text,`cascade_id` text,`trajectory_type` integer,`source` integer,PRIMARY KEY (`trajectory_id`));
             CREATE TABLE `steps` (`idx` integer,`step_type` integer NOT NULL DEFAULT 0,`status` integer NOT NULL DEFAULT 0,`has_subtrajectory` numeric NOT NULL DEFAULT false,`metadata` blob,`error_details` blob,`permissions` blob,`task_details` blob,`render_info` blob,`step_payload` blob,`step_format` integer NOT NULL DEFAULT 0,PRIMARY KEY (`idx`));
             CREATE TABLE `gen_metadata` (`idx` integer,`data` blob,`size` integer NOT NULL DEFAULT 0,PRIMARY KEY (`idx`));
             CREATE TABLE `executor_metadata` (`idx` integer,`data` blob,PRIMARY KEY (`idx`));
             CREATE TABLE `parent_references` (`idx` integer,`data` blob,PRIMARY KEY (`idx`));
             CREATE TABLE `trajectory_metadata_blob` (`id` text DEFAULT \"main\",`data` blob,PRIMARY KEY (`id`));
             CREATE TABLE `battle_mode_infos` (`idx` integer,`data` blob,PRIMARY KEY (`idx`));",
        )
        .map_err(|e| format!("create antigravity schema: {e}"))?;
        let source_code: i64 = if is_ide { 1 } else { 17 };
        con.execute(
            "INSERT INTO trajectory_meta (trajectory_id, cascade_id, trajectory_type, source) VALUES (?1, ?2, 4, ?3)",
            params![traj_id, cid, source_code],
        )
        .map_err(|e| format!("insert trajectory_meta: {e}"))?;

        for (idx, t) in turns.iter().enumerate() {
            let step_ep = parse_iso_epoch(Some(&t.timestamp))
                .map(|e| e.max(1.0) as u64)
                .unwrap_or(created_ep.saturating_add(idx as u64));
            let step_meta = build_antigravity_step_meta(&traj_id, cid, step_ep);
            let (step_type, payload, log_type) = if t.role.eq_ignore_ascii_case("user") {
                last_user_step_idx = idx;
                if preview.is_empty() {
                    preview = summarize_one_line(&t.text, 160);
                }
                (
                    14_i64,
                    build_antigravity_user_step_payload(&step_meta, &t.text),
                    "USER_INPUT",
                )
            } else {
                (
                    15_i64,
                    build_antigravity_planner_step_payload(&step_meta, &t.text),
                    "PLANNER_RESPONSE",
                )
            };
            sig_hasher.update((idx as i64).to_le_bytes());
            sig_hasher.update(step_type.to_le_bytes());
            sig_hasher.update(&payload);
            con.execute(
                "INSERT INTO steps (idx, step_type, status, has_subtrajectory, metadata, step_payload, step_format)
                 VALUES (?1, ?2, 3, 0, ?3, ?4, 0)",
                params![idx as i64, step_type, step_meta, payload],
            )
            .map_err(|e| format!("insert step {idx}: {e}"))?;
            transcript_lines.push(
                json!({
                    "index": idx,
                    "type": log_type,
                    "content": t.text,
                })
                .to_string(),
            );
        }

        con.execute(
            "INSERT INTO trajectory_metadata_blob (id, data) VALUES ('main', ?1)",
            params![tmb],
        )
        .map_err(|e| format!("insert trajectory_metadata_blob: {e}"))?;
        drop(con);
        let _ = fs::set_permissions(&tmp_db, fs::Permissions::from_mode(0o600));
        fs::rename(&tmp_db, &db_path).map_err(|e| format!("rename antigravity db: {e}"))?;
        Ok(())
    })();
    if let Err(err) = build_res {
        let _ = fs::remove_file(&tmp_db);
        return Err(err);
    }

    // Write transcript.jsonl + provenance marker under brain/<cid>/.
    let logs_dir = store
        .root
        .join("brain")
        .join(cid)
        .join(".system_generated")
        .join("logs");
    fs::create_dir_all(&logs_dir).map_err(|e| format!("create antigravity brain logs: {e}"))?;
    let mut tbytes = transcript_lines.join("\n").into_bytes();
    if !tbytes.is_empty() {
        tbytes.push(b'\n');
    }
    atomic_write_file(&logs_dir.join("transcript.jsonl"), &tbytes, 0o600)?;

    let mut pbytes = serde_json::to_string_pretty(provenance)
        .map_err(|e| format!("serialize antigravity provenance: {e}"))?
        .into_bytes();
    pbytes.push(b'\n');
    atomic_write_file(
        &store
            .root
            .join("brain")
            .join(cid)
            .join(".agent-chat-sync.json"),
        &pbytes,
        0o600,
    )?;

    // Upsert conversation_summaries.db (create minimal table if store doesn't have one yet).
    let clean_title = summarize_one_line(title, 140);
    let raw_sum = build_antigravity_raw_summary(
        &clean_title,
        turns.len(),
        &traj_id,
        created_ep,
        updated_ep,
        last_user_step_idx,
        &tmb,
    );
    let sum_db = store.root.join("conversation_summaries.db");
    let scon =
        open_sqlite_rw(&sum_db, 10).map_err(|e| format!("open conversation_summaries.db: {e}"))?;
    let has_table: bool = scon
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type='table' AND name='conversation_summaries'",
            [],
            |_| Ok(true),
        )
        .unwrap_or(false);
    if !has_table {
        scon.execute_batch(
            "PRAGMA user_version = 3;
             CREATE TABLE conversation_summaries (
               conversation_id TEXT PRIMARY KEY,
               title TEXT,
               preview TEXT,
               step_count INTEGER,
               last_modified_time datetime,
               workspace_uris TEXT,
               status TEXT,
               source TEXT,
               project_id TEXT,
               last_user_input_time datetime,
               last_user_input_step_index INTEGER,
               app_data_dir TEXT,
               raw_summary BLOB
             );",
        )
        .map_err(|e| format!("create conversation_summaries table: {e}"))?;
    }
    let cols: Vec<String> = scon
        .prepare("PRAGMA table_info(conversation_summaries)")
        .ok()
        .and_then(|mut st| {
            st.query_map([], |r| r.get::<_, String>(1))
                .ok()
                .map(|rows| rows.flatten().collect())
        })
        .unwrap_or_default();

    let mut use_cols: Vec<String> = Vec::new();
    let mut use_vals: Vec<rusqlite::types::Value> = Vec::new();
    let mut add_col = |name: &str, v: rusqlite::types::Value| {
        if cols.iter().any(|c| c == name) {
            use_cols.push(name.to_string());
            use_vals.push(v);
        }
    };
    add_col(
        "conversation_id",
        rusqlite::types::Value::Text(cid.to_string()),
    );
    add_col("title", rusqlite::types::Value::Text(clean_title.clone()));
    add_col("preview", rusqlite::types::Value::Text(preview));
    add_col(
        "step_count",
        rusqlite::types::Value::Integer(turns.len() as i64),
    );
    add_col(
        "last_modified_time",
        rusqlite::types::Value::Text(updated_iso.clone()),
    );
    add_col(
        "workspace_uris",
        rusqlite::types::Value::Text(json!([ws_uri]).to_string()),
    );
    add_col("status", rusqlite::types::Value::Text("IDLE".to_string()));
    add_col(
        "source",
        rusqlite::types::Value::Text(if is_ide { "IDE" } else { "CLI" }.to_string()),
    );
    add_col(
        "project_id",
        rusqlite::types::Value::Text(project_id.to_string()),
    );
    add_col(
        "last_user_input_time",
        rusqlite::types::Value::Text(updated_iso.clone()),
    );
    add_col(
        "last_user_input_step_index",
        rusqlite::types::Value::Integer(last_user_step_idx as i64),
    );
    add_col(
        "app_data_dir",
        rusqlite::types::Value::Text(store.app_data_dir.clone()),
    );
    add_col("raw_summary", rusqlite::types::Value::Blob(raw_sum.clone()));

    if !use_cols.is_empty() {
        let ph: Vec<String> = (1..=use_cols.len()).map(|i| format!("?{i}")).collect();
        let sql = format!(
            "INSERT OR REPLACE INTO conversation_summaries ({}) VALUES ({})",
            use_cols.join(", "),
            ph.join(", ")
        );
        scon.execute(&sql, rusqlite::params_from_iter(use_vals))
            .map_err(|e| format!("upsert conversation_summaries: {e}"))?;
    }
    drop(scon);

    // Update annotations/<cid>.pbtxt and (for IDE) agyhub_summaries_proto.pb so IDE sidebar shows title immediately!
    let _ = write_antigravity_annotation(store, cid, &clean_title, &updated_iso);
    if is_ide {
        let mut updates = HashMap::new();
        updates.insert(cid.to_string(), raw_sum);
        let _ = update_agyhub_summaries_pb(store, &updates);
    }

    backdate_to_source_epoch(&db_path, source_epoch, recent_write_window_s);
    Ok((db_path, hex_encode(&sig_hasher.finalize())))
}

// ============================================================================
// Option A Hub Cross-Product Orchestrator
// ============================================================================

fn build_ag_link_pairs(sections: &Map<String, Value>) -> HashMap<String, String> {
    let mut pair_to_canonical: HashMap<String, String> = HashMap::new();
    let Some(links) = sections.get("antigravity_links").and_then(Value::as_object) else {
        return pair_to_canonical;
    };
    // `antigravity_links` maps `ide_cid -> cli_cid`. Map both IDs to the canonical `cli_cid`.
    for (ide_cid, cli_val) in links {
        if let Some(cli_cid) = cli_val.as_str().filter(|s| !s.is_empty()) {
            pair_to_canonical.insert(cli_cid.to_string(), cli_cid.to_string());
            pair_to_canonical.insert(ide_cid.clone(), cli_cid.to_string());
        }
    }
    pair_to_canonical
}

fn t3_driver_to_family(driver: &str, provider_instance_id: &str) -> Option<&'static str> {
    match driver {
        "claudeAgent" => Some("claude"),
        "codex" => Some("codex"),
        "cursor" => Some("cursor"),
        "acpRegistry" => {
            if provider_instance_id.to_ascii_lowercase().contains("cursor") {
                Some("cursor")
            } else {
                Some("antigravity")
            }
        }
        _ => None,
    }
}

fn find_antigravity_store<'a>(
    ag_stores: &'a [AntigravityStore],
    label: &str,
) -> Option<&'a AntigravityStore> {
    ag_stores.iter().find(|s| s.label == label)
}

/// Collapse multi-store target families into one canonical writable target store per family for
/// cross-product synthesis (same-family lossless sync handles intra-family mirroring).
fn canonical_cross_product_targets(
    to_stores: &BTreeSet<String>,
    ag_stores: &[AntigravityStore],
) -> Vec<(String, String)> {
    let mut by_family: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for s in to_stores {
        if matches!(
            s.as_str(),
            "t3" | "cursor-ide" | "cursor-sdk" | "cursor-desktop"
        ) {
            continue;
        }
        let fam = store_family(s).to_string();
        if fam == "unknown" {
            continue;
        }
        by_family.entry(fam).or_default().push(s.clone());
    }
    let mut out = Vec::new();
    for (fam, mut stores) in by_family {
        stores.sort();
        let chosen = match fam.as_str() {
            "antigravity" => {
                // Prefer antigravity-cli so same-family sync pairs it deterministically to IDE!
                if stores.iter().any(|s| s == "antigravity-cli") {
                    "antigravity-cli".to_string()
                } else if let Some(non_ide) = stores.iter().find(|s| {
                    find_antigravity_store(ag_stores, s)
                        .is_some_and(|st| !is_antigravity_ide_store(st))
                }) {
                    non_ide.clone()
                } else {
                    stores[0].clone()
                }
            }
            "cursor" => {
                if stores.iter().any(|s| s == "cursor-cli") {
                    "cursor-cli".to_string()
                } else {
                    stores[0].clone()
                }
            }
            _ => stores[0].clone(),
        };
        out.push((fam, chosen));
    }
    out
}

pub fn run_cross_product_sync(
    hub: &mut HubDb,
    roots: &LocalStoreRoots<'_>,
    opts: &CrossProductOptions<'_>,
) -> Result<CrossProductResult, String> {
    let mut all_scan_stores: BTreeSet<String> = opts.from_stores.clone();
    all_scan_stores.extend(opts.to_stores.iter().cloned());
    // Also include installed stores so we can resolve existing logical links & T3 dedup state accurately.
    let installed = detect_installed_stores(roots);
    all_scan_stores.extend(installed.iter().cloned());

    let (_, active_t3_native_ids) = read_active_t3_runs(roots.base_dir);
    let state_sections = hub.load_state_sections().unwrap_or_default();
    let ag_link_map = build_ag_link_pairs(&state_sections);
    let ag_forked_cli_set: HashSet<String> = state_sections
        .get("antigravity_forked_cli_cids")
        .and_then(Value::as_object)
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default();

    // 1. Discover all conversations across participating local stores.
    let mut discovered: Vec<DiscoveredConversation> = Vec::new();
    for store_id in &all_scan_stores {
        match store_id.as_str() {
            "claude" => discovered.extend(read_claude_conversations(
                roots.claude_dir,
                opts.recent_write_window_s,
            )),
            "codex" => discovered.extend(read_codex_conversations(
                roots.codex_dir,
                opts.recent_write_window_s,
            )),
            "grok" => discovered.extend(read_grok_conversations(
                roots.grok_dir,
                opts.recent_write_window_s,
            )),
            "cursor-cli" | "cursor-acp" => discovered.extend(read_cursor_conversations(
                roots.cursor_dir,
                roots.base_dir,
                store_id,
                &active_t3_native_ids,
                opts.recent_write_window_s,
            )),
            "cursor-ide" => discovered.extend(read_cursor_ide_conversations(
                roots.cursor_dir,
                roots.cursor_desktop_dir,
                roots.base_dir,
                opts.recent_write_window_s,
            )),
            "cursor-sdk" => discovered.extend(read_cursor_sdk_conversations(
                roots.cursor_dir,
                roots.cursor_desktop_dir,
                roots.base_dir,
                &active_t3_native_ids,
                opts.recent_write_window_s,
            )),
            "cursor-desktop" => discovered.extend(read_cursor_desktop_conversations(
                roots.cursor_desktop_dir,
                opts.recent_write_window_s,
            )),
            "gemini" => discovered.extend(read_gemini_conversations(
                roots.gemini_dir,
                opts.recent_write_window_s,
            )),
            "t3" => discovered.extend(read_t3_conversations(roots.base_dir)),
            other if other.starts_with("antigravity") => {
                if let Some(st) = find_antigravity_store(roots.ag_stores, other) {
                    discovered.extend(read_antigravity_conversations(
                        st,
                        &active_t3_native_ids,
                        opts.recent_write_window_s,
                    ));
                }
            }
            _ => {}
        }
    }

    // Build lookup for Antigravity derived IDE/CLI pairing even if `antigravity_links` isn't populated yet.
    let ag_native_set: HashSet<String> = discovered
        .iter()
        .filter(|d| d.provider_family == "antigravity")
        .map(|d| d.native_id.clone())
        .collect();

    let canonical_native_id = |family: &str, nid: &str| -> String {
        if family == "antigravity" {
            if let Some(mapped) = ag_link_map.get(nid) {
                mapped.clone()
            } else {
                let derived = derive_cli_cid(nid);
                if ag_native_set.contains(&derived) {
                    derived
                } else {
                    nid.to_string()
                }
            }
        } else {
            nid.to_string()
        }
    };

    // 2. Resolve each discovered conversation -> (logical_id, sync_kind, base_canonical_sha256, stored_copy_opt).
    // Build complete T3 ownership map across ALL current and historical/superseded native sessions
    // so multi-session T3 threads (e.g. after provider handoffs) unify into ONE logical conversation
    // instead of generating duplicate converted copies per historical segment.
    let mut non_t3: Vec<DiscoveredConversation> = Vec::new();
    let mut t3_only: Vec<DiscoveredConversation> = Vec::new();
    for d in discovered {
        if d.store_id == "t3" {
            t3_only.push(d);
        } else {
            non_t3.push(d);
        }
    }

    let live_t3_tids: HashSet<String> = t3_only.iter().map(|c| c.native_id.clone()).collect();
    let mut native_to_t3_tid: HashMap<(String, String), String> = HashMap::new();
    let mut t3_tid_to_natives: HashMap<String, Vec<(String, String)>> = HashMap::new();
    if !live_t3_tids.is_empty() {
        let (_, t3_by_native) = read_t3_provider_thread_info(roots.base_dir);
        let mut sorted_by_native: Vec<(&(String, String), &crate::t3_db::T3ProviderThreadInfo)> =
            t3_by_native.iter().collect();
        sorted_by_native.sort_by(|a, b| a.0.cmp(b.0));
        for ((_, raw_nid), info) in sorted_by_native {
            if !live_t3_tids.contains(&info.thread_id) {
                continue;
            }
            let Some(fam) = t3_driver_to_family(&info.driver, &info.provider_instance_id) else {
                continue;
            };
            let canon = canonical_native_id(fam, raw_nid);
            native_to_t3_tid
                .entry((fam.to_string(), raw_nid.clone()))
                .or_insert_with(|| info.thread_id.clone());
            native_to_t3_tid
                .entry((fam.to_string(), canon.clone()))
                .or_insert_with(|| info.thread_id.clone());
            t3_tid_to_natives
                .entry(info.thread_id.clone())
                .or_default()
                .push((fam.to_string(), canon));
        }
        if let Some(t3_acp) = state_sections.get("t3_acp").and_then(Value::as_object) {
            let mut keys: Vec<&String> = t3_acp.keys().collect();
            keys.sort();
            for cli_cid in keys {
                if let Some(tid) = t3_acp[cli_cid]
                    .get("thread_id")
                    .and_then(Value::as_str)
                    .filter(|t| live_t3_tids.contains(*t))
                {
                    let canon = canonical_native_id("antigravity", cli_cid);
                    native_to_t3_tid
                        .entry(("antigravity".to_string(), cli_cid.clone()))
                        .or_insert_with(|| tid.to_string());
                    native_to_t3_tid
                        .entry(("antigravity".to_string(), canon.clone()))
                        .or_insert_with(|| tid.to_string());
                    t3_tid_to_natives
                        .entry(tid.to_string())
                        .or_default()
                        .push(("antigravity".to_string(), canon));
                }
            }
        }
        for conv in &non_t3 {
            if conv.provider_family != "antigravity" || conv.provenance.is_some() {
                continue;
            }
            let Some(ref tid) = conv.handoff_thread_id else {
                continue;
            };
            if !live_t3_tids.contains(tid) {
                continue;
            }
            let canon = canonical_native_id("antigravity", &conv.native_id);
            // Forked branches (e.g. recovered IDE divergences) intentionally carry the parent's
            // step-0 handoff text while belonging to their own separate T3 thread.
            if ag_forked_cli_set.contains(&canon) || ag_forked_cli_set.contains(&conv.native_id) {
                continue;
            }
            native_to_t3_tid
                .entry(("antigravity".to_string(), conv.native_id.clone()))
                .or_insert_with(|| tid.clone());
            native_to_t3_tid
                .entry(("antigravity".to_string(), canon.clone()))
                .or_insert_with(|| tid.clone());
            t3_tid_to_natives
                .entry(tid.clone())
                .or_default()
                .push(("antigravity".to_string(), canon));
        }
    }

    // Choose ONE stable canonical `logical_id` per live T3 thread before resolving `non_t3`.
    let mut t3_tid_to_logical: HashMap<String, String> = HashMap::new();
    for conv in &t3_only {
        let existing_t3 = hub.find_copy_by_store_native("t3", &conv.native_id)?;
        let lid = if let Some(ref row) = existing_t3 {
            row.logical_id.clone()
        } else {
            let mut found: Option<String> = None;
            if let Some((ref fam, ref nid)) = conv.linked_t3_native {
                let canon = canonical_native_id(fam, nid);
                for candidate_store in match fam.as_str() {
                    "antigravity" => vec!["antigravity-cli", "antigravity-ide"],
                    "cursor" => vec!["cursor-acp", "cursor-cli"],
                    other => vec![other],
                } {
                    if let Ok(Some(row)) = hub.find_copy_by_store_native(candidate_store, nid) {
                        found = Some(row.logical_id);
                        break;
                    }
                    if canon != *nid
                        && let Ok(Some(row)) =
                            hub.find_copy_by_store_native(candidate_store, &canon)
                    {
                        found = Some(row.logical_id);
                        break;
                    }
                }
            }
            if found.is_none()
                && let Some(owned) = t3_tid_to_natives.get(&conv.native_id)
            {
                for (fam, nid) in owned {
                    for candidate_store in match fam.as_str() {
                        "antigravity" => vec!["antigravity-cli", "antigravity-ide"],
                        "cursor" => vec!["cursor-acp", "cursor-cli"],
                        other => vec![other],
                    } {
                        if let Ok(Some(row)) = hub.find_copy_by_store_native(candidate_store, nid) {
                            found = Some(row.logical_id);
                            break;
                        }
                    }
                    if found.is_some() {
                        break;
                    }
                }
            }
            found.unwrap_or_else(|| {
                if let Some((ref fam, ref nid)) = conv.linked_t3_native {
                    let canon = canonical_native_id(fam, nid);
                    derive_logical_id(fam, &canon)
                } else {
                    derive_logical_id("t3", &conv.native_id)
                }
            })
        };
        t3_tid_to_logical.insert(conv.native_id.clone(), lid);
    }

    struct ResolvedCopy {
        conv: DiscoveredConversation,
        logical_id: String,
        sync_kind: String, // "native" | "converted"
        base_canonical_sha256: String,
        base_units: usize,
        base_sha256: String,
    }

    let mut resolved: Vec<ResolvedCopy> = Vec::with_capacity(non_t3.len() + t3_only.len());
    let mut family_native_to_logical: HashMap<(String, String), String> = HashMap::new();

    for conv in non_t3 {
        let existing_copy = hub.find_copy_by_store_native(&conv.store_id, &conv.native_id)?;
        let canon = canonical_native_id(&conv.provider_family, &conv.native_id);
        let is_converted = existing_copy
            .as_ref()
            .is_some_and(|r| r.sync_kind == "converted")
            || conv.provenance.is_some();
        let unified_t3_logical = if !is_converted {
            native_to_t3_tid
                .get(&(conv.provider_family.clone(), conv.native_id.clone()))
                .or_else(|| native_to_t3_tid.get(&(conv.provider_family.clone(), canon.clone())))
                .and_then(|tid| t3_tid_to_logical.get(tid))
                .cloned()
        } else {
            None
        };

        let (logical_id, sync_kind, base_canon, base_units, base_sha) =
            if let Some(lid) = unified_t3_logical {
                (
                    lid,
                    "native".to_string(),
                    conv.canonical_sha256.clone(),
                    conv.turns.len(),
                    conv.native_sha256.clone(),
                )
            } else if let Some(ref row) = existing_copy {
                (
                    row.logical_id.clone(),
                    row.sync_kind.clone(),
                    row.base_canonical_sha256.clone(),
                    row.base_units,
                    row.base_sha256.clone(),
                )
            } else if let Some(ref prov) = conv.provenance {
                // Reconstruct link cleanly even if `sync.sqlite` was deleted!
                (
                    prov.logical_id.clone(),
                    "converted".to_string(),
                    prov.base_canonical_sha256.clone(),
                    conv.turns.len(),
                    conv.native_sha256.clone(),
                )
            } else {
                // Check same-family pairing (Antigravity IDE<->CLI links, Cursor CLI<->ACP shared ID).
                let lid = family_native_to_logical
                    .get(&(conv.provider_family.clone(), canon.clone()))
                    .cloned()
                    .unwrap_or_else(|| derive_logical_id(&conv.provider_family, &canon));
                (
                    lid,
                    "native".to_string(),
                    conv.canonical_sha256.clone(),
                    conv.turns.len(),
                    conv.native_sha256.clone(),
                )
            };

        family_native_to_logical.insert(
            (conv.provider_family.clone(), conv.native_id.clone()),
            logical_id.clone(),
        );
        if canon != conv.native_id {
            family_native_to_logical
                .insert((conv.provider_family.clone(), canon), logical_id.clone());
        }

        resolved.push(ResolvedCopy {
            conv,
            logical_id,
            sync_kind,
            base_canonical_sha256: base_canon,
            base_units,
            base_sha256: base_sha,
        });
    }

    // Bind T3 threads to their resolved unified logical conversations.
    for conv in t3_only {
        let logical_id = t3_tid_to_logical
            .get(&conv.native_id)
            .cloned()
            .unwrap_or_else(|| derive_logical_id("t3", &conv.native_id));

        // Record T3 dedup decision so we never import a second copy of this logical_id into T3!
        if !opts.dry_run
            && let Some((ref fam, ref nid)) = conv.linked_t3_native
        {
            let pref_store = match fam.as_str() {
                "antigravity" => "antigravity-cli",
                "cursor" => "cursor-acp",
                other => other,
            };
            let _ = hub.record_t3_dedup(&T3DedupDecision {
                logical_id: logical_id.clone(),
                preferred_store_id: pref_store.to_string(),
                preferred_native_id: nid.clone(),
                t3_thread_id: conv.native_id.clone(),
                updated_at: HubDb::now_iso(),
            });
        }

        resolved.push(ResolvedCopy {
            base_canonical_sha256: conv.canonical_sha256.clone(),
            base_units: conv.turns.len(),
            base_sha256: conv.native_sha256.clone(),
            conv,
            logical_id,
            sync_kind: "native".to_string(),
        });
    }

    // 3. Detect user continuations on `converted` copies -> fork cleanly into a new logical_id
    //    WITHOUT ever overwriting the lossless original native file!
    let mut forked_report: Vec<Value> = Vec::new();
    let now_iso = HubDb::now_iso();

    for rc in &mut resolved {
        if rc.sync_kind != "converted" {
            continue;
        }
        // If disk content equals what we wrote (or canonical turns match base), it's untouched!
        if rc.conv.canonical_sha256 == rc.base_canonical_sha256
            || (!rc.base_sha256.is_empty() && rc.conv.native_sha256 == rc.base_sha256)
        {
            continue;
        }
        // Genuine user continuation / edit in a converted copy!
        if rc.conv.turns.len() <= rc.base_units && rc.conv.turns.is_empty() {
            continue;
        }
        let parent_logical_id = rc.logical_id.clone();
        let fork_logical_id = derive_fork_cid(
            "cross-product-fork",
            &parent_logical_id,
            &format!("{}:{}", rc.conv.store_id, rc.conv.native_id),
        );
        let base_title = hub
            .get_logical_conversation(&parent_logical_id)?
            .map(|r| r.canonical_title)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| rc.conv.title.clone());
        let suffix = format!(" ({})", rc.conv.store_id);
        let fork_title = if base_title.ends_with(&suffix) {
            base_title.clone()
        } else {
            format!("{base_title}{suffix}")
        };

        forked_report.push(json!({
            "parent_logical_id": parent_logical_id,
            "new_logical_id": fork_logical_id,
            "from": rc.conv.store_id,
            "native_id": rc.conv.native_id,
            "title": fork_title,
            "turn_count": rc.conv.turns.len(),
            "reason": "converted_copy_continued",
        }));

        if !opts.dry_run {
            hub.upsert_logical_conversation(&LogicalConversationRow {
                logical_id: fork_logical_id.clone(),
                origin_family: rc.conv.provider_family.clone(),
                origin_store_id: rc.conv.store_id.clone(),
                origin_native_id: rc.conv.native_id.clone(),
                canonical_title: fork_title.clone(),
                title_authority: "explicit".to_string(),
                workspace_path: rc.conv.workspace_path.clone(),
                handoff_origin_thread_id: None,
                created_at: rc.conv.created_at.clone(),
                updated_at: rc.conv.updated_at.clone(),
                canonical_turns_sha256: rc.conv.canonical_sha256.clone(),
                canonical_turn_count: rc.conv.turns.len(),
            })?;
            hub.record_lineage_edge(&LineageEdgeRow {
                child_logical_id: fork_logical_id.clone(),
                parent_logical_id: parent_logical_id.clone(),
                fork_unit_index: rc.base_units,
                reason: "converted_copy_continued".to_string(),
                source_copy_id: format!("{}:{}", rc.conv.store_id, rc.conv.native_id),
                created_at: now_iso.clone(),
            })?;
            hub.mark_excluded_target(
                &parent_logical_id,
                &rc.conv.store_id,
                "forked_continuation",
                &now_iso,
            )?;
        }

        rc.logical_id = fork_logical_id;
        rc.sync_kind = "native".to_string();
        rc.conv.title = fork_title;
        rc.conv.title_is_explicit = true;
        rc.base_canonical_sha256 = rc.conv.canonical_sha256.clone();
        rc.base_units = rc.conv.turns.len();
        rc.base_sha256 = rc.conv.native_sha256.clone();
    }

    // 4. Group by logical_id, persist metadata + canonical turns + FTS5 index into HubDb.
    let mut by_logical: BTreeMap<String, Vec<ResolvedCopy>> = BTreeMap::new();
    for rc in resolved {
        by_logical
            .entry(rc.logical_id.clone())
            .or_default()
            .push(rc);
    }

    let filter_real = opts.workspace_filter.map(realpath_lossy);
    let matches_workspace = |ws: &str| -> bool {
        match filter_real.as_deref() {
            None => true,
            Some(target) => !ws.is_empty() && realpath_lossy(ws) == target,
        }
    };

    let target_specs = canonical_cross_product_targets(opts.to_stores, roots.ag_stores);
    let mut synced_report: Vec<Value> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    let mut up_to_date: usize = 0;
    let mut skipped_active: usize = 0;
    let mut skipped_empty: usize = 0;
    let mut wrote_antigravity = false;
    let mut wrote_cursor = false;
    let mut t3_bridge_stores: BTreeSet<String> = BTreeSet::new();

    for (logical_id, copies) in &by_logical {
        // Pick the authoritative source copy: prefer native copy (most turns, then newest updated_epoch).
        let Some(auth) = copies.iter().max_by(|a, b| {
            let a_native = u8::from(a.sync_kind == "native" && a.conv.store_id != "t3");
            let b_native = u8::from(b.sync_kind == "native" && b.conv.store_id != "t3");
            let a_non_t3 = u8::from(a.conv.store_id != "t3");
            let b_non_t3 = u8::from(b.conv.store_id != "t3");
            a_native
                .cmp(&b_native)
                .then_with(|| a_non_t3.cmp(&b_non_t3))
                .then_with(|| a.conv.turns.len().cmp(&b.conv.turns.len()))
                .then_with(|| {
                    a.conv
                        .updated_epoch
                        .partial_cmp(&b.conv.updated_epoch)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
        }) else {
            continue;
        };

        // Pick canonical turn source: prefer native copy (including T3 when it spans multiple
        // historical handoff segments and therefore holds the richest transcript).
        let canonical_source = copies
            .iter()
            .max_by(|a, b| {
                let a_nat = u8::from(a.sync_kind == "native");
                let b_nat = u8::from(b.sync_kind == "native");
                a_nat
                    .cmp(&b_nat)
                    .then_with(|| a.conv.turns.len().cmp(&b.conv.turns.len()))
                    .then_with(|| {
                        a.conv
                            .updated_epoch
                            .partial_cmp(&b.conv.updated_epoch)
                            .unwrap_or(std::cmp::Ordering::Equal)
                    })
            })
            .unwrap_or(auth);

        // Best workspace and title across all copies of this logical conversation.
        let workspace_path = if !auth.conv.workspace_path.is_empty() {
            auth.conv.workspace_path.clone()
        } else {
            copies
                .iter()
                .map(|c| c.conv.workspace_path.as_str())
                .find(|w| !w.is_empty())
                .unwrap_or("")
                .to_string()
        };
        let canonical_title = copies
            .iter()
            .find(|c| c.conv.store_id == "t3" && c.conv.title != "(untitled)")
            .or_else(|| {
                copies
                    .iter()
                    .find(|c| c.conv.title_is_explicit && c.conv.title != "(untitled)")
            })
            .map(|c| c.conv.title.clone())
            .unwrap_or_else(|| auth.conv.title.clone());

        if !opts.dry_run && !canonical_source.conv.is_ephemeral {
            let prev_sha = hub
                .get_logical_conversation(logical_id)?
                .map(|r| r.canonical_turns_sha256)
                .unwrap_or_default();
            hub.upsert_logical_conversation(&LogicalConversationRow {
                logical_id: logical_id.clone(),
                origin_family: auth.conv.provider_family.clone(),
                origin_store_id: auth.conv.store_id.clone(),
                origin_native_id: auth.conv.native_id.clone(),
                canonical_title: canonical_title.clone(),
                title_authority: if auth.conv.title_is_explicit {
                    "explicit".to_string()
                } else {
                    "auto".to_string()
                },
                workspace_path: workspace_path.clone(),
                handoff_origin_thread_id: None,
                created_at: canonical_source.conv.created_at.clone(),
                updated_at: canonical_source.conv.updated_at.clone(),
                canonical_turns_sha256: canonical_source.conv.canonical_sha256.clone(),
                canonical_turn_count: canonical_source.conv.turns.len(),
            })?;
            if prev_sha != canonical_source.conv.canonical_sha256 {
                hub.replace_canonical_turns_and_fts(
                    logical_id,
                    &canonical_title,
                    &workspace_path,
                    &canonical_source.conv.store_id,
                    &canonical_source.conv.turns,
                )?;
            }
            for c in copies {
                hub.upsert_store_copy(&StoreCopyRow {
                    copy_id: format!("{}:{}", c.conv.store_id, c.conv.native_id),
                    logical_id: logical_id.clone(),
                    store_id: c.conv.store_id.clone(),
                    provider_family: c.conv.provider_family.clone(),
                    native_id: c.conv.native_id.clone(),
                    sync_kind: c.sync_kind.clone(),
                    base_units: c.base_units,
                    base_sha256: c.base_sha256.clone(),
                    base_canonical_sha256: c.base_canonical_sha256.clone(),
                    last_units: c.conv.turns.len(),
                    last_sha256: c.conv.native_sha256.clone(),
                    mtime_ns: 0,
                    file_size: 0,
                    wal_mtime_ns: 0,
                    wal_size: 0,
                    sqlite_change_counter: 0,
                    is_active: c.conv.is_active,
                    is_run_backed: false,
                    is_current_native: true,
                    is_archived: false,
                    metadata_json: "{}".to_string(),
                })?;
            }
        }

        if !matches_workspace(&workspace_path) {
            continue;
        }

        // Cross-product synthesis requires at least 1 real non-ephemeral turn.
        if auth.conv.is_ephemeral || auth.conv.turns.is_empty() {
            if !opts.include_empty {
                skipped_empty += 1;
            }
            continue;
        }

        // Source eligibility: at least one native (or allowed) copy must be in `opts.from_stores`.
        let Some(src_copy) = copies
            .iter()
            .filter(|c| opts.from_stores.contains(&c.conv.store_id))
            .max_by(|a, b| {
                let a_nat = u8::from(a.sync_kind == "native");
                let b_nat = u8::from(b.sync_kind == "native");
                a_nat
                    .cmp(&b_nat)
                    .then_with(|| a.conv.turns.len().cmp(&b.conv.turns.len()))
            })
        else {
            continue;
        };

        // Never propagate backward from an untouched converted copy if its native origin isn't in from_stores
        // unless the user explicitly specified `--from <converted_store>`!
        if src_copy.sync_kind == "converted"
            && copies.iter().any(|c| c.sync_kind == "native")
            && opts.from_stores.len() > 1
            && copies
                .iter()
                .any(|c| c.sync_kind == "native" && !opts.from_stores.contains(&c.conv.store_id))
        {
            continue;
        }

        if copies
            .iter()
            .any(|c| c.sync_kind == "native" && c.conv.is_active)
            || (src_copy.conv.is_active
                && (src_copy.sync_kind == "native"
                    || src_copy.conv.native_sha256 != src_copy.base_sha256))
        {
            skipped_active += 1;
            continue;
        }

        let native_families: HashSet<&str> = copies
            .iter()
            .filter(|c| c.sync_kind == "native" && c.conv.store_id != "t3")
            .map(|c| c.conv.provider_family.as_str())
            .collect();
        let has_writable_cursor_copy = copies
            .iter()
            .any(|c| matches!(c.conv.store_id.as_str(), "cursor-cli" | "cursor-acp"));
        let has_t3_copy = copies.iter().any(|c| c.conv.store_id == "t3");

        // Determine per-conversation target list respecting `opts.matrix` + optional T3 bridge.
        let mut per_conv_targets: Vec<(String, String, bool)> = Vec::new(); // (family, store_id, is_t3_bridge)
        for (target_family, target_store_id) in &target_specs {
            let allow_readonly_cursor_to_writable = target_family == "cursor"
                && src_copy.conv.provider_family == "cursor"
                && matches!(
                    src_copy.conv.store_id.as_str(),
                    "cursor-ide" | "cursor-sdk" | "cursor-desktop"
                )
                && !has_writable_cursor_copy;

            if !allow_readonly_cursor_to_writable
                && (target_family == &src_copy.conv.provider_family
                    || native_families.contains(target_family.as_str()))
            {
                continue;
            }
            if !opts.matrix.allows(&src_copy.conv.store_id, target_store_id) {
                continue;
            }
            per_conv_targets.push((target_family.clone(), target_store_id.clone(), false));
        }

        // T3 Bridge Routing: if `<src> -> t3` is allowed, T3 has no copy yet, and no native copy
        // exists in `opts.direct_t3_families` (e.g. Cursor without Cursor ACP, Grok Build, or
        // Gemini CLI), ensure ONE deterministic T3-importable store carries a converted copy so
        // Phase 3 imports this conversation into T3 Code without duplicates.
        let mut chosen_t3_bridge_store: Option<String> = None;
        if opts.to_stores.contains("t3")
            && !has_t3_copy
            && opts.matrix.allows(&src_copy.conv.store_id, "t3")
            && !native_families
                .iter()
                .any(|f| opts.direct_t3_families.contains(f))
        {
            let bridge_priority = [
                ("antigravity", "antigravity-cli"),
                ("claude", "claude"),
                ("codex", "codex"),
                ("cursor", "cursor-acp"),
            ];
            // First prefer a T3-importable store already in `per_conv_targets`.
            for &(fam, sid) in &bridge_priority {
                if !opts.direct_t3_families.contains(fam) {
                    continue;
                }
                if per_conv_targets
                    .iter()
                    .any(|(tf, ts, _)| tf == fam && ts == sid)
                {
                    chosen_t3_bridge_store = Some(sid.to_string());
                    break;
                }
            }
            // Otherwise pick the highest-priority installed store in `opts.direct_t3_families`
            // (so e.g. `cursor -> t3` works even if `cursor -> antigravity` is turned off).
            if chosen_t3_bridge_store.is_none() {
                for &(fam, sid) in &bridge_priority {
                    if !opts.direct_t3_families.contains(fam) {
                        continue;
                    }
                    let available = match sid {
                        "antigravity-cli" => installed.iter().any(|s| s.starts_with("antigravity")),
                        other => installed.contains(other),
                    };
                    if available {
                        chosen_t3_bridge_store = Some(sid.to_string());
                        if !per_conv_targets.iter().any(|(_, ts, _)| ts == sid) {
                            per_conv_targets.push((fam.to_string(), sid.to_string(), true));
                        }
                        break;
                    }
                }
            }
            if let Some(ref bstore) = chosen_t3_bridge_store {
                t3_bridge_stores.insert(bstore.clone());
            }
        }

        let mut converted_to: Vec<String> = Vec::new();
        let mut any_up_to_date_here = false;

        for (target_family, target_store_id, is_t3_bridge) in &per_conv_targets {
            if hub.is_target_excluded(logical_id, target_store_id)? {
                continue;
            }

            let existing_target = copies.iter().find(|c| {
                if target_family == "cursor"
                    && matches!(
                        src_copy.conv.store_id.as_str(),
                        "cursor-ide" | "cursor-sdk" | "cursor-desktop"
                    )
                {
                    c.conv.store_id == *target_store_id
                } else {
                    c.conv.store_id == *target_store_id || c.conv.provider_family == *target_family
                }
            });

            if let Some(et) = existing_target {
                if et.sync_kind == "native" {
                    continue;
                }
                if et.conv.canonical_sha256 == src_copy.conv.canonical_sha256
                    && et.base_canonical_sha256 == src_copy.conv.canonical_sha256
                {
                    if !opts.dry_run {
                        if chosen_t3_bridge_store.as_deref() == Some(target_store_id.as_str())
                            && hub.get_t3_dedup(logical_id)?.is_none()
                        {
                            let _ = hub.record_t3_dedup(&T3DedupDecision {
                                logical_id: logical_id.clone(),
                                preferred_store_id: target_store_id.clone(),
                                preferred_native_id: et.conv.native_id.clone(),
                                t3_thread_id: String::new(),
                                updated_at: HubDb::now_iso(),
                            });
                        }
                        if !*is_t3_bridge
                            && let Ok(Some(mut existing_row)) =
                                hub.find_copy_by_store_native(target_store_id, &et.conv.native_id)
                            && existing_row.metadata_json.contains("t3_bridge_only")
                        {
                            existing_row.metadata_json = "{}".to_string();
                            let _ = hub.upsert_store_copy(&existing_row);
                            if target_family == "antigravity" {
                                wrote_antigravity = true;
                            } else if target_family == "cursor" {
                                wrote_cursor = true;
                            }
                        }
                    }
                    any_up_to_date_here = true;
                    continue;
                }
                if et.conv.is_active && et.conv.native_sha256 != et.base_sha256 {
                    skipped_active += 1;
                    continue;
                }
            }

            let target_native_id = existing_target
                .map(|et| et.conv.native_id.clone())
                .unwrap_or_else(|| derive_converted_id(logical_id, target_store_id));

            let provenance = SyncProvenance {
                logical_id: logical_id.clone(),
                origin_family: auth.conv.provider_family.clone(),
                origin_store_id: auth.conv.store_id.clone(),
                origin_native_id: auth.conv.native_id.clone(),
                base_canonical_sha256: src_copy.conv.canonical_sha256.clone(),
                source_store_id: src_copy.conv.store_id.clone(),
            };

            if opts.dry_run {
                let label = if *is_t3_bridge {
                    format!("{target_store_id} (t3-bridge)")
                } else {
                    target_store_id.clone()
                };
                converted_to.push(label);
                continue;
            }

            let write_spec = SessionWriteSpec {
                session_id: &target_native_id,
                cwd: &workspace_path,
                title: &canonical_title,
                created_at: &src_copy.conv.created_at,
                updated_at: &src_copy.conv.updated_at,
                turns: &src_copy.conv.turns,
                provenance: &provenance,
                source_epoch: src_copy.conv.updated_epoch,
                recent_write_window_s: opts.recent_write_window_s,
            };

            let write_res: Result<String, String> = match target_family.as_str() {
                "claude" => write_claude_session(roots.claude_dir, &write_spec).map(|(_, sha)| sha),
                "codex" => write_codex_session(roots.codex_dir, &write_spec).map(|(_, sha)| sha),
                "grok" => write_grok_session(
                    roots.grok_dir,
                    &GrokWriteSpec {
                        session_id: &target_native_id,
                        cwd: &workspace_path,
                        title: &canonical_title,
                        created_at: &src_copy.conv.created_at,
                        updated_at: &src_copy.conv.updated_at,
                        turns: &src_copy.conv.turns,
                        provenance: Some(&provenance),
                    },
                )
                .map(|w| {
                    for f in ["summary.json", "updates.jsonl", "chat_history.jsonl"] {
                        backdate_to_source_epoch(
                            &w.session_dir.join(f),
                            src_copy.conv.updated_epoch,
                            opts.recent_write_window_s,
                        );
                    }
                    w.native_sha256
                }),
                "gemini" => write_gemini_session(
                    roots.gemini_dir,
                    &GeminiWriteSpec {
                        session_id: &target_native_id,
                        cwd: &workspace_path,
                        title: &canonical_title,
                        created_at: &src_copy.conv.created_at,
                        updated_at: &src_copy.conv.updated_at,
                        turns: &src_copy.conv.turns,
                        provenance: Some(&provenance),
                    },
                )
                .map(|w| {
                    backdate_to_source_epoch(
                        &w.file_path,
                        src_copy.conv.updated_epoch,
                        opts.recent_write_window_s,
                    );
                    w.native_sha256
                }),
                "cursor" => write_cursor_session(roots.cursor_dir, target_store_id, &write_spec)
                    .map(|(_, sha)| {
                        if !*is_t3_bridge {
                            wrote_cursor = true;
                        }
                        sha
                    }),
                "antigravity" => {
                    let store_opt = find_antigravity_store(roots.ag_stores, target_store_id)
                        .cloned()
                        .or_else(|| {
                            // Allow writing to default ~/.gemini/antigravity-cli if explicitly targeted.
                            if target_store_id == "antigravity-cli" {
                                Some(AntigravityStore {
                                    label: "antigravity-cli".to_string(),
                                    root: roots.gemini_dir.join("antigravity-cli"),
                                    app_data_dir: "antigravity-cli".to_string(),
                                })
                            } else {
                                None
                            }
                        });
                    match store_opt {
                        Some(st) => write_antigravity_session(&st, &write_spec).map(|(_, sha)| {
                            if !*is_t3_bridge {
                                wrote_antigravity = true;
                            }
                            sha
                        }),
                        None => Err(format!("Antigravity store {target_store_id} not available")),
                    }
                }
                other => Err(format!("Unsupported cross-product target family: {other}")),
            };

            match write_res {
                Ok(written_sha) => {
                    hub.upsert_store_copy(&StoreCopyRow {
                        copy_id: format!("{target_store_id}:{target_native_id}"),
                        logical_id: logical_id.clone(),
                        store_id: target_store_id.clone(),
                        provider_family: target_family.clone(),
                        native_id: target_native_id.clone(),
                        sync_kind: "converted".to_string(),
                        base_units: src_copy.conv.turns.len(),
                        base_sha256: written_sha.clone(),
                        base_canonical_sha256: src_copy.conv.canonical_sha256.clone(),
                        last_units: src_copy.conv.turns.len(),
                        last_sha256: written_sha,
                        mtime_ns: 0,
                        file_size: 0,
                        wal_mtime_ns: 0,
                        wal_size: 0,
                        sqlite_change_counter: 0,
                        is_active: false,
                        is_run_backed: false,
                        is_current_native: true,
                        is_archived: false,
                        metadata_json: if *is_t3_bridge {
                            r#"{"t3_bridge_only":true}"#.to_string()
                        } else {
                            "{}".to_string()
                        },
                    })?;
                    if chosen_t3_bridge_store.as_deref() == Some(target_store_id.as_str())
                        && hub.get_t3_dedup(logical_id)?.is_none()
                    {
                        let _ = hub.record_t3_dedup(&T3DedupDecision {
                            logical_id: logical_id.clone(),
                            preferred_store_id: target_store_id.clone(),
                            preferred_native_id: target_native_id.clone(),
                            t3_thread_id: String::new(),
                            updated_at: HubDb::now_iso(),
                        });
                    }
                    let label = if *is_t3_bridge {
                        format!("{target_store_id} (t3-bridge)")
                    } else {
                        target_store_id.clone()
                    };
                    converted_to.push(label);
                }
                Err(e) => {
                    warnings.push(format!(
                        "Failed converting {}:{} -> {target_store_id}: {e}",
                        src_copy.conv.store_id, src_copy.conv.native_id
                    ));
                }
            }
        }

        if !converted_to.is_empty() {
            synced_report.push(json!({
                "logical_id": logical_id,
                "from": src_copy.conv.store_id,
                "source_id": src_copy.conv.native_id,
                "to": converted_to,
                "title": canonical_title,
                "turn_count": src_copy.conv.turns.len(),
                "workspace": workspace_path,
            }));
        } else if any_up_to_date_here {
            up_to_date += 1;
        }
    }

    let summary = json!({
        "status": if opts.dry_run { "dry-run" } else { "ok" },
        "from_stores": opts.from_stores.iter().cloned().collect::<Vec<_>>(),
        "to_stores": opts.to_stores.iter().cloned().collect::<Vec<_>>(),
        "converted": synced_report,
        "forked": forked_report,
        "up_to_date": up_to_date,
        "skipped_active": skipped_active,
        "skipped_empty": skipped_empty,
        "warnings": warnings,
    });

    Ok(CrossProductResult {
        summary,
        wrote_antigravity,
        wrote_cursor,
        t3_bridge_stores,
    })
}

/// Deterministic helper used in tests and diagnostics to compute MD5 workspace hash for Cursor.
pub fn cursor_workspace_md5(ws: &str) -> String {
    let mut h = Md5::new();
    h.update(ws.as_bytes());
    hex_encode(&h.finalize())
}
