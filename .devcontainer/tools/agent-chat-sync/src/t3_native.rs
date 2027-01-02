use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};
use uuid::Uuid;

use crate::hub_db::{HubDb, T3DedupDecision};
use crate::signal::TimeBudget;
use crate::t3_db::{
    T3ProviderThreadInfo, read_t3_projects, read_t3_provider_thread_info, read_t3_threads_snapshot,
};
use crate::util::{extract_text_blocks, file_mtime_secs, now_epoch_secs, realpath_lossy, which};
use crate::ws_rpc::LazyT3Rpc;

/// Conservative 32-day local scan window (T3 Code's `agentSessions.scan` uses 30 days).
const NATIVE_SCAN_WINDOW_SECS: f64 = 32.0 * 86_400.0;

#[derive(Debug, Clone)]
struct LocalNativeSession {
    driver: &'static str,
    session_id: String,
    cwd: String,
    mtime: f64,
}

fn find_claude_session_file(claude_dir: &Path, native_id: &str) -> Option<PathBuf> {
    let projects_dir = claude_dir.join("projects");
    let entries = fs::read_dir(projects_dir).ok()?;
    let target_name = format!("{native_id}.jsonl");
    for entry in entries.flatten() {
        let candidate = entry.path().join(&target_name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn collect_jsonl_recursive(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_dir() {
            collect_jsonl_recursive(&p, out);
        } else if p.extension().and_then(|e| e.to_str()) == Some("jsonl") {
            out.push(p);
        }
    }
}

fn find_codex_session_file(codex_dir: &Path, native_id: &str) -> Option<PathBuf> {
    let sessions_dir = codex_dir.join("sessions");
    if !sessions_dir.is_dir() {
        return None;
    }
    let mut files = Vec::new();
    collect_jsonl_recursive(&sessions_dir, &mut files);
    files.into_iter().find(|p| {
        p.file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|name| name.contains(native_id))
    })
}

/// Inspect just the first ~40 lines of a Claude JSONL to extract `cwd`.
fn read_claude_session_cwd(path: &Path) -> Option<String> {
    let fh = File::open(path).ok()?;
    let reader = BufReader::new(fh);
    for line in reader.lines().take(40).flatten() {
        if line.trim().is_empty() {
            continue;
        }
        if let Ok(obj) = serde_json::from_str::<Value>(&line)
            && let Some(cwd) = obj.get("cwd").and_then(Value::as_str)
            && !cwd.is_empty()
        {
            return Some(cwd.to_string());
        }
    }
    None
}

/// Inspect just the first ~20 lines of a Codex JSONL to extract `(session_id, cwd)`.
fn read_codex_session_meta(path: &Path) -> (String, Option<String>) {
    let mut sid = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut cwd = None;
    let Ok(fh) = File::open(path) else {
        return (sid, cwd);
    };
    let reader = BufReader::new(fh);
    for line in reader.lines().take(20).flatten() {
        if line.trim().is_empty() {
            continue;
        }
        if let Ok(obj) = serde_json::from_str::<Value>(&line)
            && obj.get("type").and_then(Value::as_str) == Some("session_meta")
            && let Some(payload) = obj.get("payload").and_then(Value::as_object)
        {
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
                cwd = Some(c.to_string());
            }
            break;
        }
    }
    (sid, cwd)
}

fn scan_recent_local_native_sessions(
    claude_dir: &Path,
    codex_dir: &Path,
    enabled_sources: &HashSet<String>,
) -> Vec<LocalNativeSession> {
    let cutoff = now_epoch_secs() - NATIVE_SCAN_WINDOW_SECS;
    let mut sessions = Vec::new();

    if enabled_sources.contains("claudeAgent") {
        let projects_dir = claude_dir.join("projects");
        if let Ok(proj_dirs) = fs::read_dir(projects_dir) {
            for proj_entry in proj_dirs.flatten() {
                if !proj_entry.path().is_dir() {
                    continue;
                }
                let Ok(files) = fs::read_dir(proj_entry.path()) else {
                    continue;
                };
                for file_entry in files.flatten() {
                    let p = file_entry.path();
                    if p.extension().and_then(|e| e.to_str()) != Some("jsonl") || !p.is_file() {
                        continue;
                    }
                    let Some(mtime) = file_mtime_secs(&p) else {
                        continue;
                    };
                    if mtime < cutoff {
                        continue;
                    }
                    let sid = p
                        .file_stem()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    if sid.is_empty() {
                        continue;
                    }
                    let cwd = read_claude_session_cwd(&p).unwrap_or_default();
                    sessions.push(LocalNativeSession {
                        driver: "claudeAgent",
                        session_id: sid,
                        cwd,
                        mtime,
                    });
                }
            }
        }
    }

    if enabled_sources.contains("codex") {
        let sessions_dir = codex_dir.join("sessions");
        if sessions_dir.is_dir() {
            let mut files = Vec::new();
            collect_jsonl_recursive(&sessions_dir, &mut files);
            for p in files {
                let Some(mtime) = file_mtime_secs(&p) else {
                    continue;
                };
                if mtime < cutoff {
                    continue;
                }
                let (sid, cwd_opt) = read_codex_session_meta(&p);
                if sid.is_empty() {
                    continue;
                }
                sessions.push(LocalNativeSession {
                    driver: "codex",
                    session_id: sid,
                    cwd: cwd_opt.unwrap_or_default(),
                    mtime,
                });
            }
        }
    }

    sessions
}

pub fn inspect_native_transcript_progress(
    driver: &str,
    native_id: &str,
    claude_dir: &Path,
    codex_dir: &Path,
) -> Option<(f64, usize)> {
    if native_id.is_empty() {
        return None;
    }
    match driver {
        "claudeAgent" => {
            let p = find_claude_session_file(claude_dir, native_id)?;
            let mtime = file_mtime_secs(&p)?;
            let fh = File::open(&p).ok()?;
            let reader = BufReader::new(fh);
            let mut cnt = 0usize;
            for line in reader.lines().map_while(Result::ok) {
                if line.trim().is_empty() {
                    continue;
                }
                let Ok(obj) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                if let Some(msg) = obj.get("message").and_then(Value::as_object) {
                    let role = msg.get("role").and_then(Value::as_str).unwrap_or("");
                    if (role == "user" || role == "assistant")
                        && !extract_text_blocks(msg.get("content")).is_empty()
                    {
                        cnt += 1;
                    }
                }
            }
            Some((mtime, cnt.min(200)))
        }
        "codex" => {
            let p = find_codex_session_file(codex_dir, native_id)?;
            let mtime = file_mtime_secs(&p)?;
            let fh = File::open(&p).ok()?;
            let reader = BufReader::new(fh);
            let mut cnt = 0usize;
            for line in reader.lines().map_while(Result::ok) {
                if line.trim().is_empty() {
                    continue;
                }
                let Ok(obj) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                if obj.get("type").and_then(Value::as_str) == Some("response_item")
                    && let Some(payload) = obj.get("payload").and_then(Value::as_object)
                    && payload.get("type").and_then(Value::as_str) == Some("message")
                {
                    let role = payload.get("role").and_then(Value::as_str).unwrap_or("");
                    if (role == "user" || role == "assistant")
                        && !extract_text_blocks(payload.get("content")).is_empty()
                    {
                        cnt += 1;
                    }
                }
            }
            Some((mtime, cnt.min(200)))
        }
        _ => None,
    }
}

pub struct NativeSyncOptions<'a> {
    pub claude_dir: &'a Path,
    pub codex_dir: &'a Path,
    pub enabled_sources: &'a HashSet<String>,
    pub allow_mixed_project_import: bool,
    pub create_projects: bool,
    pub workspace_filter: Option<&'a str>,
    pub dry_run: bool,
    pub hub_db_path: Option<&'a Path>,
    pub direct_t3_families: &'a HashSet<&'a str>,
    pub matrix: Option<&'a crate::config::SyncTargetMatrix>,
}

/// Run T3 Code's native `agentSessions.scan` and `agentSessions.import` RPCs (Claude, Codex),
/// with a fast local pre-check that avoids opening an RPC session when all recent transcripts
/// are already up to date in `statev2.sqlite`.
pub fn sync_t3_native_providers(
    base_dir: &Path,
    rpc: &mut LazyT3Rpc,
    budget: &TimeBudget,
    opts: &NativeSyncOptions<'_>,
) -> Value {
    let mut providers_sorted: Vec<String> = opts.enabled_sources.iter().cloned().collect();
    providers_sorted.sort();

    let mut warnings: Vec<String> = Vec::new();
    let mut candidates_out: Vec<Value> = Vec::new();
    let mut imported_threads: Vec<Value> = Vec::new();
    let mut refreshed_threads: Vec<Value> = Vec::new();
    let mut out_of_date_threads: Vec<Value> = Vec::new();
    let mut projects_added: Vec<String> = Vec::new();
    let mut imported_count: usize = 0;
    let mut refreshed_count: usize = 0;
    let mut out_of_date_count: usize = 0;
    let mut skipped_count: usize = 0;

    let build_result = |status: &str,
                        candidates: Vec<Value>,
                        imported_threads: Vec<Value>,
                        refreshed_threads: Vec<Value>,
                        out_of_date_threads: Vec<Value>,
                        imported: usize,
                        refreshed: usize,
                        out_of_date: usize,
                        skipped: usize,
                        projects_added: Vec<String>,
                        warnings: Vec<String>| {
        json!({
            "status": status,
            "providers": providers_sorted,
            "t3_to_provider_note": "T3 -> Claude Code / Codex is already native (T3 runs against ~/.claude and ~/.codex).",
            "candidates": candidates,
            "imported_threads": imported_threads,
            "refreshed_threads": refreshed_threads,
            "out_of_date_threads": out_of_date_threads,
            "imported": imported,
            "refreshed": refreshed,
            "out_of_date": out_of_date,
            "skipped": skipped,
            "projects_added": projects_added,
            "warnings": warnings,
        })
    };

    if opts.enabled_sources.is_empty() {
        return build_result(
            "skipped",
            candidates_out,
            imported_threads,
            refreshed_threads,
            out_of_date_threads,
            0,
            0,
            0,
            0,
            projects_added,
            warnings,
        );
    }
    if !which("t3") {
        warnings.push("`t3` CLI is not installed on PATH.".to_string());
        return build_result(
            "skipped",
            candidates_out,
            imported_threads,
            refreshed_threads,
            out_of_date_threads,
            0,
            0,
            0,
            0,
            projects_added,
            warnings,
        );
    }
    if !rpc.is_reachable() {
        warnings.push(
            "T3 Code server is not running locally; skipping Claude/Codex -> T3 RPC import."
                .to_string(),
        );
        return build_result(
            "skipped",
            candidates_out,
            imported_threads,
            refreshed_threads,
            out_of_date_threads,
            0,
            0,
            0,
            0,
            projects_added,
            warnings,
        );
    }

    let filter_real = opts.workspace_filter.map(realpath_lossy);
    let matches_filter = |path_str: &str| -> bool {
        match filter_real.as_deref() {
            None => true,
            Some(target) => !path_str.is_empty() && realpath_lossy(path_str) == target,
        }
    };

    let (t3_by_tid, t3_by_native) = read_t3_provider_thread_info(base_dir);
    let projects = read_t3_projects(base_dir);
    let proj_by_real: HashMap<String, (String, String)> = projects
        .iter()
        .map(|p| {
            (
                realpath_lossy(&p.workspace_root),
                (p.id.clone(), p.workspace_root.clone()),
            )
        })
        .collect();

    let hub_opt = opts
        .hub_db_path
        .filter(|p| p.is_file())
        .and_then(|p| HubDb::open(p).ok());

    // Fast local pre-check: inspect recent Claude/Codex JSONLs before opening an RPC session.
    let local_recent =
        scan_recent_local_native_sessions(opts.claude_dir, opts.codex_dir, opts.enabled_sources);
    let mut needs_rpc = false;
    let mut local_groups: BTreeMap<String, (Option<String>, BTreeSet<String>, usize, bool)> =
        BTreeMap::new();

    for sess in &local_recent {
        let store_id = if sess.driver == "claudeAgent" {
            "claude"
        } else {
            "codex"
        };
        if let Some(ref hub) = hub_opt {
            if hub.should_skip_t3_import_for_copy_with_policy(
                store_id,
                &sess.session_id,
                opts.direct_t3_families,
                opts.matrix,
            ) {
                continue;
            }
        } else if opts.matrix.is_some_and(|m| !m.allows(store_id, "t3")) {
            continue;
        }
        if sess.cwd.is_empty() {
            needs_rpc = true;
            break;
        }
        if !matches_filter(&sess.cwd) {
            continue;
        }
        let real_cwd = realpath_lossy(&sess.cwd);
        let proj = proj_by_real.get(&real_cwd);
        let owned = t3_by_native.get(&(sess.driver.to_string(), sess.session_id.clone()));

        let is_up_to_date = if let Some(info) = owned {
            info.updated_epoch
                .is_some_and(|t3_ep| sess.mtime <= t3_ep + 1.0)
        } else {
            false
        };

        if !is_up_to_date {
            needs_rpc = true;
            break;
        }
        if proj.is_none() && opts.create_projects {
            needs_rpc = true;
            break;
        }
        let display_path = proj
            .map(|(_, ws)| ws.clone())
            .unwrap_or_else(|| sess.cwd.clone());
        let entry = local_groups
            .entry(display_path)
            .or_insert_with(|| (proj.map(|(id, _)| id.clone()), BTreeSet::new(), 0, true));
        entry.1.insert(sess.driver.to_string());
        entry.2 += 1;
    }

    // Also verify no existing imported thread's file mtime is ahead of T3's updatedEpoch.
    if !needs_rpc {
        for info in t3_by_tid.values() {
            if !opts.enabled_sources.contains(&info.driver) {
                continue;
            }
            if info.running_runs > 0 || info.archived_at.is_some() {
                continue;
            }
            if !info.thread_id.starts_with("import:") {
                continue;
            }
            if !matches_filter(&info.project_path) {
                continue;
            }
            let file_opt = match info.driver.as_str() {
                "claudeAgent" => find_claude_session_file(opts.claude_dir, &info.native_id),
                "codex" => find_codex_session_file(opts.codex_dir, &info.native_id),
                _ => None,
            };
            if let Some(p) = file_opt
                && let Some(mtime) = file_mtime_secs(&p)
                && info.updated_epoch.is_none_or(|ep| mtime > ep + 1.0)
            {
                needs_rpc = true;
                break;
            }
        }
    }

    if !needs_rpc {
        for (path, (proj_id, sources_set, count, already_imp)) in local_groups {
            let sources_vec: Vec<String> = sources_set.into_iter().collect();
            candidates_out.push(json!({
                "path": path,
                "projectId": proj_id,
                "sources": sources_vec,
                "threadCount": count,
                "alreadyImported": already_imp,
            }));
        }
        return build_result(
            if opts.dry_run { "dry-run" } else { "ok" },
            candidates_out,
            imported_threads,
            refreshed_threads,
            out_of_date_threads,
            0,
            0,
            0,
            0,
            projects_added,
            warnings,
        );
    }

    if let Some(reason) = budget.stop_reason(3.0) {
        warnings.push(format!("Skipping Claude/Codex -> T3 import: {reason}"));
        return build_result(
            if opts.dry_run { "dry-run" } else { "ok" },
            candidates_out,
            imported_threads,
            refreshed_threads,
            out_of_date_threads,
            0,
            0,
            0,
            0,
            projects_added,
            warnings,
        );
    }

    let before_threads = if opts.dry_run {
        HashMap::new()
    } else {
        read_t3_threads_snapshot(base_dir)
    };
    let mut did_import = false;
    let mut stale_candidates: HashMap<String, (T3ProviderThreadInfo, usize)> = HashMap::new();

    let session = match rpc.get_or_open() {
        Ok(s) => s,
        Err(e) => {
            warnings.push(format!(
                "Could not open T3 RPC session for Claude/Codex import: {e}"
            ));
            return build_result(
                "skipped",
                candidates_out,
                imported_threads,
                refreshed_threads,
                out_of_date_threads,
                0,
                0,
                0,
                0,
                projects_added,
                warnings,
            );
        }
    };

    let scan = match session.call("agentSessions.scan", json!({})) {
        Ok(v) => v,
        Err(e) => {
            warnings.push(format!("Failed scanning Claude/Codex sessions: {e}"));
            return build_result(
                "skipped",
                candidates_out,
                imported_threads,
                refreshed_threads,
                out_of_date_threads,
                0,
                0,
                0,
                0,
                projects_added,
                warnings,
            );
        }
    };

    let mut candidates: Vec<Value> = scan
        .get("candidates")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter(|c| matches_filter(c.get("path").and_then(Value::as_str).unwrap_or("")))
        .collect();

    if opts.create_projects && !opts.dry_run {
        let mut added_any = false;
        for cand in &candidates {
            let cand_sources = extract_candidate_sources(cand);
            if cand_sources.is_disjoint(opts.enabled_sources) {
                continue;
            }
            if !cand_sources.is_subset(opts.enabled_sources) && !opts.allow_mixed_project_import {
                continue;
            }
            let has_pid = cand
                .get("projectId")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.is_empty());
            let path_str = cand.get("path").and_then(Value::as_str).unwrap_or("");
            if !has_pid && !path_str.is_empty() && Path::new(path_str).is_dir() {
                let out = Command::new("t3")
                    .args([
                        "project",
                        "add",
                        "--base-dir",
                        &base_dir.to_string_lossy(),
                        path_str,
                    ])
                    .output();
                match out {
                    Ok(o) if o.status.success() => {
                        projects_added.push(path_str.to_string());
                        added_any = true;
                    }
                    Ok(o) => {
                        let msg = String::from_utf8_lossy(&o.stderr).trim().to_string();
                        let msg = if msg.is_empty() {
                            String::from_utf8_lossy(&o.stdout).trim().to_string()
                        } else {
                            msg
                        };
                        warnings.push(format!("Could not register project {path_str}: {msg}"));
                    }
                    Err(e) => {
                        warnings.push(format!("Could not register project {path_str}: {e}"));
                    }
                }
            }
        }
        if added_any && let Ok(rescan) = session.call("agentSessions.scan", json!({})) {
            candidates = rescan
                .get("candidates")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .filter(|c| matches_filter(c.get("path").and_then(Value::as_str).unwrap_or("")))
                .collect();
        }
    }

    let matching_candidates: Vec<Value> = candidates
        .into_iter()
        .filter(|c| !extract_candidate_sources(c).is_disjoint(opts.enabled_sources))
        .collect();

    for c in &matching_candidates {
        candidates_out.push(json!({
            "path": c.get("path").cloned().unwrap_or(Value::Null),
            "projectId": c.get("projectId").cloned().unwrap_or(Value::Null),
            "sources": c.get("sources").cloned().unwrap_or_else(|| json!([])),
            "threadCount": c.get("threadCount").and_then(Value::as_u64).unwrap_or(0),
            "alreadyImported": c.get("alreadyImported").and_then(Value::as_bool).unwrap_or(false),
        }));
    }

    for cand in &matching_candidates {
        let project_id = cand
            .get("projectId")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty());
        let path_str = cand.get("path").and_then(Value::as_str).unwrap_or("");
        let cand_sources = extract_candidate_sources(cand);
        let mut disallowed: Vec<String> = cand_sources
            .difference(opts.enabled_sources)
            .cloned()
            .collect();
        disallowed.sort();
        if !disallowed.is_empty() && !opts.allow_mixed_project_import {
            let mut allowed: Vec<String> = cand_sources
                .intersection(opts.enabled_sources)
                .cloned()
                .collect();
            allowed.sort();
            warnings.push(format!(
                "Skipping {path_str}: project contains disabled provider(s) ({}) \
                 alongside enabled provider(s) ({}); \
                 T3 Code 0.1.17's agentSessions.import RPC does not filter by provider per project \
                 (pass --allow-mixed-t3-import to import all providers in that project).",
                disallowed.join(", "),
                allowed.join(", ")
            ));
            continue;
        }
        let Some(project_id) = project_id else {
            warnings.push(format!(
                "Skipping {path_str}: not registered as a T3 Code project yet (re-run with --create-projects or `t3 project add {path_str}`)."
            ));
            continue;
        };

        for info in t3_by_tid.values() {
            if info.project_id != project_id
                || !opts.enabled_sources.contains(&info.driver)
                || info.running_runs > 0
                || info.archived_at.is_some()
                || !info.thread_id.starts_with("import:")
            {
                continue;
            }
            let Some((file_mtime, native_msgs)) = inspect_native_transcript_progress(
                &info.driver,
                &info.native_id,
                opts.claude_dir,
                opts.codex_dir,
            ) else {
                continue;
            };
            if native_msgs > info.msg_count
                && info.updated_epoch.is_none_or(|ep| file_mtime > ep + 1.0)
            {
                stale_candidates.insert(info.thread_id.clone(), (info.clone(), native_msgs));
            }
        }

        if opts.dry_run {
            continue;
        }
        if let Some(reason) = budget.stop_reason(3.0) {
            warnings.push(format!(
                "Stopping Claude/Codex -> T3 import early: {reason}"
            ));
            break;
        }

        match session.call(
            "agentSessions.import",
            json!({
                "projectId": project_id,
                "expectedWorkspaceRoot": path_str,
            }),
        ) {
            Ok(imp) => {
                did_import = true;
                imported_count += imp
                    .get("importedCount")
                    .and_then(Value::as_u64)
                    .unwrap_or(0) as usize;
                skipped_count +=
                    imp.get("skippedCount").and_then(Value::as_u64).unwrap_or(0) as usize;
            }
            Err(e) => {
                warnings.push(format!(
                    "Failed importing Claude/Codex sessions for {path_str}: {e}"
                ));
            }
        }
    }

    if opts.dry_run {
        for (info, _) in stale_candidates.values() {
            if info.total_runs > 0 {
                out_of_date_threads.push(json!({
                    "threadId": info.thread_id,
                    "title": info.title,
                    "provider": info.driver,
                    "projectPath": info.project_path,
                    "reason": "Thread already has T3 runs; T3 protects it from automatic overwrite during agentSessions.import.",
                }));
            } else {
                refreshed_threads.push(json!({
                    "threadId": info.thread_id,
                    "title": info.title,
                    "provider": info.driver,
                    "projectPath": info.project_path,
                }));
            }
        }
        out_of_date_count = out_of_date_threads.len();
    } else if did_import {
        let after_threads = read_t3_threads_snapshot(base_dir);
        let (after_by_tid, _) = read_t3_provider_thread_info(base_dir);
        let mut newly_added_tids: Vec<String> = after_threads
            .keys()
            .filter(|tid| !before_threads.contains_key(*tid))
            .cloned()
            .collect();
        newly_added_tids.sort();

        // Single-T3-thread dedupe: if `agentSessions.import` imported a freshly-created 0-run
        // thread for a converted Claude/Codex copy whose logical conversation already owns a T3
        // thread (either pre-existing or just kept from a preferred store), delete ONLY that
        // brand-new duplicate shell via T3's official thread.delete command.
        let mut dedup_deleted_tids: HashSet<String> = HashSet::new();
        let mut claimed_logicals: HashSet<String> = HashSet::new();
        if let Some(ref hub) = hub_opt {
            for tid in &newly_added_tids {
                let Some(pinfo) = after_by_tid.get(tid) else {
                    continue;
                };
                if pinfo.total_runs > 0 || !tid.starts_with("import:") {
                    continue;
                }
                let store_id = if pinfo.driver == "claudeAgent" {
                    "claude"
                } else if pinfo.driver == "codex" {
                    "codex"
                } else {
                    continue;
                };
                let Ok(Some(copy)) = hub.find_copy_by_store_native(store_id, &pinfo.native_id)
                else {
                    continue;
                };
                let skip_for_policy = hub.should_skip_t3_import_for_copy_with_policy(
                    store_id,
                    &pinfo.native_id,
                    opts.direct_t3_families,
                    opts.matrix,
                );
                let duplicate = skip_for_policy
                    || (copy.sync_kind == "converted"
                        && claimed_logicals.contains(&copy.logical_id));
                if duplicate {
                    if session
                        .call(
                            "orchestration.dispatchCommand",
                            json!({
                                "type": "thread.delete",
                                "commandId": Uuid::new_v4().to_string(),
                                "threadId": tid,
                            }),
                        )
                        .is_ok()
                    {
                        dedup_deleted_tids.insert(tid.clone());
                        imported_count = imported_count.saturating_sub(1);
                        skipped_count += 1;
                    }
                } else {
                    claimed_logicals.insert(copy.logical_id.clone());
                    let _ = hub.record_t3_dedup(&T3DedupDecision {
                        logical_id: copy.logical_id,
                        preferred_store_id: store_id.to_string(),
                        preferred_native_id: pinfo.native_id.clone(),
                        t3_thread_id: tid.clone(),
                        updated_at: HubDb::now_iso(),
                    });
                }
            }
        }

        for tid in &newly_added_tids {
            if dedup_deleted_tids.contains(tid) {
                continue;
            }
            if let Some(info) = after_threads.get(tid) {
                imported_threads.push(json!({
                    "threadId": info.thread_id,
                    "title": info.title,
                    "provider": info.provider,
                    "projectPath": info.project_path,
                }));
            }
        }
        let mut refreshed_ids = HashSet::new();
        for (tid, after_info) in &after_by_tid {
            if let Some(before_info) = t3_by_tid.get(tid)
                && after_info.msg_count > before_info.msg_count
            {
                refreshed_ids.insert(tid.clone());
                refreshed_threads.push(json!({
                    "threadId": tid,
                    "title": after_info.title,
                    "provider": after_info.driver,
                    "projectPath": after_info.project_path,
                }));
            }
        }
        for (tid, (before_info, native_msgs)) in &stale_candidates {
            if refreshed_ids.contains(tid) {
                continue;
            }
            let after_info = after_by_tid.get(tid).unwrap_or(before_info);
            if after_info.msg_count >= *native_msgs {
                continue;
            }
            let reason = if after_info.total_runs > 0 {
                "Thread already has T3 runs; T3 does not overwrite it in place."
            } else {
                "Not updated by T3 agentSessions.import (session may be older than T3's 30-day scan window, beyond its 100-session import cap, or at its 200-message cap)."
            };
            out_of_date_threads.push(json!({
                "threadId": tid,
                "title": after_info.title,
                "provider": after_info.driver,
                "projectPath": after_info.project_path,
                "reason": reason,
            }));
        }
        refreshed_count = refreshed_threads.len();
        out_of_date_count = out_of_date_threads.len();
        if out_of_date_count > 0 {
            warnings.push(format!(
                "{out_of_date_count} imported Claude/Codex thread(s) have newer local messages that T3 \
                 did not refresh in place (threads were preserved without deletion)."
            ));
        }
    }

    build_result(
        if opts.dry_run { "dry-run" } else { "ok" },
        candidates_out,
        imported_threads,
        refreshed_threads,
        out_of_date_threads,
        imported_count,
        refreshed_count,
        out_of_date_count,
        skipped_count,
        projects_added,
        warnings,
    )
}

fn extract_candidate_sources(cand: &Value) -> HashSet<String> {
    cand.get("sources")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(Value::as_str)
                .map(ToString::to_string)
                .collect()
        })
        .unwrap_or_default()
}
