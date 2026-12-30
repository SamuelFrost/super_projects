use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use serde_json::{Map, Value, json};

use agent_chat_sync::antigravity::{
    AntigravitySyncOptions, AntigravityT3ImportOptions, discover_antigravity_stores,
    is_antigravity_acp_instance, is_antigravity_ide_store,
    refresh_antigravity_watermarks_after_acp, sync_antigravity_stores,
    sync_t3_antigravity_acp_sessions,
};
use agent_chat_sync::cli::{Command, ParseOutcome, default_home, parse_args};
use agent_chat_sync::config::{SyncTargetMatrix, auto_discover_config_dir, load_config_bundle};
use agent_chat_sync::cross_product::{
    CrossProductOptions, LocalStoreRoots, detect_installed_stores, expand_store_selector,
    run_cross_product_sync, store_family,
};
use agent_chat_sync::cursor::{
    CursorSyncOptions, CursorT3ImportOptions, is_cursor_acp_instance, sync_cursor_stores,
    sync_t3_cursor_acp_sessions,
};
use agent_chat_sync::hub_db::HubDb;
use agent_chat_sync::inspect::{
    HandoffOptions, StoreRoots, collect_all_chats, format_transcript_markdown, handoff_chat,
    load_transcript_turns, search_chats,
};
use agent_chat_sync::signal::{TimeBudget, install_signal_handlers, stop_requested};
use agent_chat_sync::state::SyncState;
use agent_chat_sync::t3_db::{read_t3_local_provider_instances, read_t3_projects};
use agent_chat_sync::t3_native::{NativeSyncOptions, sync_t3_native_providers};
use agent_chat_sync::util::{
    FileLock, extract_folder_uris, file_uri_to_path, truncate_chars, which,
};
use agent_chat_sync::ws_rpc::{LazyT3Rpc, resolve_t3_origin, t3_server_reachable};

fn collect_workspace_scope_info(base_dir: &Path) -> Value {
    let t3_projects: Vec<String> = read_t3_projects(base_dir)
        .into_iter()
        .map(|p| p.workspace_root)
        .collect();
    let mut ag_projects: Vec<Value> = Vec::new();
    let projects_dir = default_home()
        .join(".gemini")
        .join("config")
        .join("projects");
    if let Ok(entries) = fs::read_dir(projects_dir) {
        let mut files: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("json"))
            .collect();
        files.sort();
        for p in files {
            let Ok(text) = fs::read_to_string(&p) else {
                continue;
            };
            let Ok(data) = serde_json::from_str::<Value>(&text) else {
                continue;
            };
            let Some(obj) = data.as_object() else {
                continue;
            };
            let pid = obj
                .get("id")
                .and_then(Value::as_str)
                .map(str::trim)
                .unwrap_or("");
            let name = obj
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(pid);
            let folders: Vec<String> = obj
                .get("projectResources")
                .map(extract_folder_uris)
                .unwrap_or_default()
                .into_iter()
                .filter_map(|u| file_uri_to_path(&u))
                .collect();
            ag_projects.push(json!({
                "id": pid,
                "name": name,
                "folders": folders,
            }));
        }
    }
    json!({
        "t3_projects": t3_projects,
        "antigravity_projects": ag_projects,
    })
}

fn build_direction_summary(
    summary: &Map<String, Value>,
    direction: &str,
    t3_native_sources: &HashSet<String>,
    run_cursor: bool,
    run_ag: bool,
    dry_run: bool,
) -> Vec<Value> {
    let mut directions: Vec<Value> = Vec::new();
    let t3_imp = summary.get("t3_native_import");
    let cur_sync = summary.get("cursor_sync");
    let cur_t3 = summary.get("cursor_t3_import");
    let ag_sync = summary.get("antigravity_sync");
    let ag_t3 = summary.get("antigravity_t3_import");
    let cross = summary.get("cross_product_sync");

    let provider_label = |prov: &str| -> String {
        match prov {
            "claudeAgent" => "Claude Code".to_string(),
            "codex" => "Codex".to_string(),
            "" => "T3 Native".to_string(),
            other => other.to_string(),
        }
    };

    if let Some(t3_imp) = t3_imp {
        if matches!(direction, "two-way" | "to-t3") {
            let mut imported_by_provider: HashMap<String, Vec<String>> = HashMap::new();
            if let Some(arr) = t3_imp.get("imported_threads").and_then(Value::as_array) {
                for th in arr {
                    let prov = th.get("provider").and_then(Value::as_str).unwrap_or("");
                    let label = provider_label(prov);
                    let proj = th.get("projectPath").and_then(Value::as_str).unwrap_or("");
                    let title = th
                        .get("title")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("(untitled)");
                    let entry = if proj.is_empty() {
                        title.to_string()
                    } else {
                        format!("{title} ({proj})")
                    };
                    imported_by_provider.entry(label).or_default().push(entry);
                }
            }
            if let Some(arr) = t3_imp.get("refreshed_threads").and_then(Value::as_array) {
                for th in arr {
                    let prov = th.get("provider").and_then(Value::as_str).unwrap_or("");
                    let label = provider_label(prov);
                    let proj = th.get("projectPath").and_then(Value::as_str).unwrap_or("");
                    let title = th
                        .get("title")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .unwrap_or("(untitled)");
                    let entry = if proj.is_empty() {
                        format!("{title} [updated]")
                    } else {
                        format!("{title} ({proj}) [updated]")
                    };
                    imported_by_provider.entry(label).or_default().push(entry);
                }
            }
            let mut sorted_srcs: Vec<&String> = t3_native_sources.iter().collect();
            sorted_srcs.sort();
            for src_key in sorted_srcs {
                let label = provider_label(src_key);
                let titles = imported_by_provider.remove(&label).unwrap_or_default();
                let mut notes = Vec::new();
                if dry_run {
                    let cand_count: u64 = t3_imp
                        .get("candidates")
                        .and_then(Value::as_array)
                        .map(|arr| {
                            arr.iter()
                                .filter(|c| {
                                    !c.get("alreadyImported")
                                        .and_then(Value::as_bool)
                                        .unwrap_or(false)
                                        && c.get("sources").and_then(Value::as_array).is_some_and(
                                            |s| {
                                                s.iter()
                                                    .any(|v| v.as_str() == Some(src_key.as_str()))
                                            },
                                        )
                                })
                                .map(|c| c.get("threadCount").and_then(Value::as_u64).unwrap_or(0))
                                .sum()
                        })
                        .unwrap_or(0);
                    if cand_count > 0 {
                        notes.push(
                            "T3 scan reports candidate threads in matching project(s); exact titles are recorded on live import."
                                .to_string(),
                        );
                    }
                }
                directions.push(json!({
                    "direction": format!("{label} -> T3 Code"),
                    "status": t3_imp.get("status").and_then(Value::as_str).unwrap_or("ok"),
                    "moved_count": titles.len(),
                    "titles": titles,
                    "notes": notes,
                }));
            }
        }
        if matches!(direction, "two-way" | "from-t3") {
            let mut native_labels = Vec::new();
            for k in ["claudeAgent", "codex"] {
                if t3_native_sources.contains(k) {
                    native_labels.push(provider_label(k));
                }
            }
            if !native_labels.is_empty() {
                let note = t3_imp
                    .get("t3_to_provider_note")
                    .and_then(Value::as_str)
                    .unwrap_or("Already native.");
                directions.push(json!({
                    "direction": format!("T3 Code -> {}", native_labels.join(" / ")),
                    "status": "native-only",
                    "moved_count": 0,
                    "titles": [],
                    "notes": [note],
                }));
            }
        }
    }

    if run_cursor && let Some(cur_sync) = cur_sync {
        let mut moved_cur: HashMap<(String, String), Vec<String>> = HashMap::new();
        if let Some(arr) = cur_sync.get("synced").and_then(Value::as_array) {
            for item in arr {
                let src = item.get("from").and_then(Value::as_str).unwrap_or("");
                let title = item
                    .get("title")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("(untitled)");
                let sid_short: String = item
                    .get("conversation_id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .chars()
                    .take(8)
                    .collect();
                let turns_n = item.get("turn_count").and_then(Value::as_u64).unwrap_or(0);
                if let Some(tos) = item.get("to").and_then(Value::as_array) {
                    for dst in tos.iter().filter_map(Value::as_str) {
                        moved_cur
                            .entry((src.to_string(), dst.to_string()))
                            .or_default()
                            .push(format!("{title} [{sid_short}, {turns_n} turns]"));
                    }
                }
            }
        }
        if let Some(arr) = cur_sync.get("forked").and_then(Value::as_array) {
            for item in arr {
                let src = item.get("from").and_then(Value::as_str).unwrap_or("");
                let title = item
                    .get("title")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("(untitled)");
                let sid_short: String = item
                    .get("new_conversation_id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .chars()
                    .take(8)
                    .collect();
                let turns_n = item.get("turn_count").and_then(Value::as_u64).unwrap_or(0);
                if let Some(tos) = item.get("to").and_then(Value::as_array) {
                    for dst in tos.iter().filter_map(Value::as_str) {
                        if dst != src {
                            moved_cur
                                .entry((src.to_string(), dst.to_string()))
                                .or_default()
                                .push(format!(
                                    "{title} [{sid_short}, {turns_n} turns, kept both diverged copies]"
                                ));
                        }
                    }
                }
            }
        }
        let mut expected_cur = Vec::new();
        if matches!(direction, "two-way" | "to-t3") {
            expected_cur.push(("cursor-cli", "cursor-acp"));
        }
        if matches!(direction, "two-way" | "from-t3") {
            expected_cur.push(("cursor-acp", "cursor-cli"));
        }
        for (src, dst) in expected_cur {
            let titles = moved_cur
                .remove(&(src.to_string(), dst.to_string()))
                .unwrap_or_default();
            directions.push(json!({
                "direction": format!("{src} -> {dst}"),
                "status": cur_sync.get("status").and_then(Value::as_str).unwrap_or("ok"),
                "moved_count": titles.len(),
                "titles": titles,
                "notes": [],
            }));
        }
    }

    if run_cursor && let Some(cur_t3) = cur_t3 {
        let cur_titles = format_acp_direction_titles(cur_t3, dry_run);
        directions.push(json!({
            "direction": "Cursor ACP -> T3 Code sidebar",
            "status": cur_t3.get("status").and_then(Value::as_str).unwrap_or("ok"),
            "moved_count": cur_titles.len(),
            "titles": cur_titles,
            "notes": [],
        }));
    }

    if run_ag && let Some(ag_sync) = ag_sync {
        let mut moved_by_pair: HashMap<(String, String), Vec<String>> = HashMap::new();
        let mut pair_order: Vec<(String, String)> = Vec::new();
        if let Some(arr) = ag_sync.get("synced").and_then(Value::as_array) {
            for item in arr {
                let src = item.get("from").and_then(Value::as_str).unwrap_or("");
                let title = item
                    .get("title")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("(untitled)");
                let cid_short: String = item
                    .get("conversation_id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .chars()
                    .take(8)
                    .collect();
                let steps = item.get("step_count").and_then(Value::as_u64).unwrap_or(0);
                if let Some(tos) = item.get("to").and_then(Value::as_array) {
                    for dst in tos.iter().filter_map(Value::as_str) {
                        let key = (src.to_string(), dst.to_string());
                        if !moved_by_pair.contains_key(&key) {
                            pair_order.push(key.clone());
                        }
                        moved_by_pair
                            .entry(key)
                            .or_default()
                            .push(format!("{title} [{cid_short}, {steps} steps]"));
                    }
                }
            }
        }
        if let Some(arr) = ag_sync.get("forked").and_then(Value::as_array) {
            for item in arr {
                let src = item.get("from").and_then(Value::as_str).unwrap_or("");
                let title = item
                    .get("title")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("(untitled)");
                let cid_short: String = item
                    .get("new_conversation_id")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .chars()
                    .take(8)
                    .collect();
                let steps = item.get("step_count").and_then(Value::as_u64).unwrap_or(0);
                if let Some(tos) = item.get("to").and_then(Value::as_array) {
                    for dst in tos.iter().filter_map(Value::as_str) {
                        if dst != src {
                            let key = (src.to_string(), dst.to_string());
                            if !moved_by_pair.contains_key(&key) {
                                pair_order.push(key.clone());
                            }
                            moved_by_pair.entry(key).or_default().push(format!(
                                "{title} [{cid_short}, {steps} steps, kept both diverged copies]"
                            ));
                        }
                    }
                }
            }
        }

        let stores = ag_sync
            .get("stores")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut ide_labels = Vec::new();
        let mut non_ide_labels = Vec::new();
        for s in &stores {
            let label = s
                .get("label")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let app = s.get("app_data_dir").and_then(Value::as_str).unwrap_or("");
            if matches!(app, "antigravity" | "antigravity-ide") {
                ide_labels.push(label);
            } else {
                non_ide_labels.push(label);
            }
        }
        let mut expected_pairs: Vec<(String, String)> = Vec::new();
        if matches!(direction, "two-way" | "to-t3") {
            for src in &ide_labels {
                for dst in &non_ide_labels {
                    expected_pairs.push((src.clone(), dst.clone()));
                }
            }
        }
        if matches!(direction, "two-way" | "from-t3") {
            for src in &non_ide_labels {
                for dst in &ide_labels {
                    expected_pairs.push((src.clone(), dst.clone()));
                }
            }
        }
        for pair in pair_order {
            if !expected_pairs.contains(&pair) {
                expected_pairs.push(pair);
            }
        }
        for (src, dst) in expected_pairs {
            let titles = moved_by_pair
                .remove(&(src.clone(), dst.clone()))
                .unwrap_or_default();
            directions.push(json!({
                "direction": format!("{src} -> {dst}"),
                "status": ag_sync.get("status").and_then(Value::as_str).unwrap_or("ok"),
                "moved_count": titles.len(),
                "titles": titles,
                "notes": [],
            }));
        }
    }

    if run_ag && let Some(ag_t3) = ag_t3 {
        let titles = format_acp_direction_titles(ag_t3, dry_run);
        directions.push(json!({
            "direction": "Antigravity -> T3 Code sidebar",
            "status": ag_t3.get("status").and_then(Value::as_str).unwrap_or("ok"),
            "moved_count": titles.len(),
            "titles": titles,
            "notes": [],
        }));
    }

    if let Some(cross) = cross {
        let mut moved_cross: HashMap<(String, String), Vec<String>> = HashMap::new();
        let mut order: Vec<(String, String)> = Vec::new();
        if let Some(arr) = cross.get("converted").and_then(Value::as_array) {
            for item in arr {
                let src = item.get("from").and_then(Value::as_str).unwrap_or("");
                let title = item
                    .get("title")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("(untitled)");
                let turns_n = item.get("turn_count").and_then(Value::as_u64).unwrap_or(0);
                if let Some(tos) = item.get("to").and_then(Value::as_array) {
                    for dst in tos.iter().filter_map(Value::as_str) {
                        let key = (src.to_string(), dst.to_string());
                        if !moved_cross.contains_key(&key) {
                            order.push(key.clone());
                        }
                        moved_cross
                            .entry(key)
                            .or_default()
                            .push(format!("{title} [{turns_n} turns, converted]"));
                    }
                }
            }
        }
        for (src, dst) in order {
            let titles = moved_cross
                .remove(&(src.clone(), dst.clone()))
                .unwrap_or_default();
            directions.push(json!({
                "direction": format!("{src} -> {dst} (cross-product)"),
                "status": cross.get("status").and_then(Value::as_str).unwrap_or("ok"),
                "moved_count": titles.len(),
                "titles": titles,
                "notes": [],
            }));
        }
    }

    directions
}

fn format_acp_direction_titles(section: &Value, dry_run: bool) -> Vec<String> {
    let mut titles = Vec::new();
    if dry_run {
        if let Some(arr) = section.get("candidates").and_then(Value::as_array) {
            for c in arr {
                let title = c
                    .get("title")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("(untitled)");
                let proj = c.get("projectPath").and_then(Value::as_str).unwrap_or("");
                let mut base = if proj.is_empty() {
                    title.to_string()
                } else {
                    format!("{title} ({proj})")
                };
                if c.get("action").and_then(Value::as_str) == Some("refresh") {
                    base.push_str(" [update]");
                }
                titles.push(base);
            }
        }
    } else {
        if let Some(arr) = section.get("imported_threads").and_then(Value::as_array) {
            for t in arr {
                let title = t
                    .get("title")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("(untitled)");
                let proj = t.get("projectPath").and_then(Value::as_str).unwrap_or("");
                titles.push(if proj.is_empty() {
                    title.to_string()
                } else {
                    format!("{title} ({proj})")
                });
            }
        }
        if let Some(arr) = section.get("refreshed_threads").and_then(Value::as_array) {
            for t in arr {
                let title = t
                    .get("title")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("(untitled)");
                let proj = t.get("projectPath").and_then(Value::as_str).unwrap_or("");
                titles.push(if proj.is_empty() {
                    format!("{title} [updated]")
                } else {
                    format!("{title} ({proj}) [updated]")
                });
            }
        }
    }
    titles
}

fn print_acp_section(heading: &str, sec: &Value) {
    let insts: Vec<&str> = sec
        .get("instances")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let inst_list = if insts.is_empty() {
        "none".to_string()
    } else {
        insts.join(", ")
    };
    let status = sec.get("status").and_then(Value::as_str).unwrap_or("");
    println!("[{heading}] status={status}");
    println!("  Instances: {inst_list}");
    let out_of_date = sec.get("out_of_date").and_then(Value::as_u64).unwrap_or(0);
    let already_imp = sec
        .get("already_imported")
        .and_then(Value::as_u64)
        .unwrap_or(0);
    if status == "dry-run" {
        let cands = sec
            .get("candidates")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let ready_new = cands
            .iter()
            .filter(|c| c.get("action").and_then(Value::as_str) != Some("refresh"))
            .count();
        let ready_upd = cands
            .iter()
            .filter(|c| c.get("action").and_then(Value::as_str) == Some("refresh"))
            .count();
        println!(
            "  Ready to import: {ready_new} | Ready to update: {ready_upd} | \
             Out of date (kept): {out_of_date} | Already up to date in T3: {already_imp}"
        );
        for cand in &cands {
            let tag = if cand.get("action").and_then(Value::as_str) == Some("refresh") {
                " [update]"
            } else {
                ""
            };
            println!(
                "    - {} ({}): {}{tag}",
                cand.get("sessionId").and_then(Value::as_str).unwrap_or(""),
                cand.get("projectPath")
                    .and_then(Value::as_str)
                    .unwrap_or(""),
                cand.get("title").and_then(Value::as_str).unwrap_or(""),
            );
        }
    } else {
        let imported = sec.get("imported").and_then(Value::as_u64).unwrap_or(0);
        let refreshed = sec.get("refreshed").and_then(Value::as_u64).unwrap_or(0);
        let failed = sec.get("failed").and_then(Value::as_u64).unwrap_or(0);
        println!(
            "  Imported: {imported} | Updated: {refreshed} | \
             Out of date (kept): {out_of_date} | Already up to date in T3: {already_imp} | Failed: {failed}"
        );
        if let Some(arr) = sec.get("imported_threads").and_then(Value::as_array) {
            for item in arr {
                println!(
                    "    + {} -> {} (session={})",
                    item.get("title").and_then(Value::as_str).unwrap_or(""),
                    item.get("threadId").and_then(Value::as_str).unwrap_or(""),
                    item.get("sessionId").and_then(Value::as_str).unwrap_or(""),
                );
            }
        }
        if let Some(arr) = sec.get("refreshed_threads").and_then(Value::as_array) {
            for item in arr {
                println!(
                    "    ~ {} -> {} (session={}) [updated]",
                    item.get("title").and_then(Value::as_str).unwrap_or(""),
                    item.get("threadId").and_then(Value::as_str).unwrap_or(""),
                    item.get("sessionId").and_then(Value::as_str).unwrap_or(""),
                );
            }
        }
    }
    if let Some(arr) = sec.get("out_of_date_threads").and_then(Value::as_array) {
        for item in arr {
            println!(
                "    ! {} -> {} (session={}) [out of date; pass --refresh-acp-threads to replace]",
                item.get("title").and_then(Value::as_str).unwrap_or(""),
                item.get("threadId").and_then(Value::as_str).unwrap_or(""),
                item.get("sessionId").and_then(Value::as_str).unwrap_or(""),
            );
        }
    }
    if let Some(arr) = sec.get("warnings").and_then(Value::as_array) {
        for w in arr.iter().filter_map(Value::as_str) {
            println!("  Note: {w}");
        }
    }
}

fn run() -> Result<(), String> {
    install_signal_handlers();

    let args = match parse_args(std::env::args().skip(1))? {
        ParseOutcome::Help(text) => {
            print!("{text}");
            return Ok(());
        }
        ParseOutcome::Parsed(a) => *a,
    };

    let hub_db_path = args.effective_db_path();
    let ag_stores =
        discover_antigravity_stores(&args.base_dir, args.antigravity_stores.as_deref())?;

    match args.command {
        Command::Sync(mut sync_args) => {
            let roots = LocalStoreRoots {
                base_dir: &args.base_dir,
                claude_dir: &args.claude_dir,
                codex_dir: &args.codex_dir,
                cursor_dir: &args.cursor_dir,
                cursor_desktop_dir: &args.cursor_desktop_dir,
                grok_dir: &args.grok_dir,
                gemini_dir: &args.gemini_dir,
                ag_stores: &ag_stores,
            };
            let installed = detect_installed_stores(&roots);

            let explicit_cli_scope =
                sync_args.from.is_some() || sync_args.to.is_some() || sync_args.mode.is_some();

            let config_bundle = if let Some(ref cfg_dir) = args.config_dir {
                Some(load_config_bundle(cfg_dir)?)
            } else if !args.no_config && !explicit_cli_scope {
                match auto_discover_config_dir() {
                    Some(dir) => Some(load_config_bundle(&dir)?),
                    None => None,
                }
            } else {
                None
            };

            // Apply config defaults for flags not explicitly passed on the CLI.
            if let Some(ref bundle) = config_bundle {
                if !sync_args.create_projects_explicit {
                    sync_args.create_projects = bundle.config.create_projects;
                }
                if !sync_args.time_budget_explicit && bundle.config.time_budget > 0.0 {
                    sync_args.time_budget = bundle.config.time_budget;
                }
                if !sync_args.wait_for_t3_explicit && bundle.config.wait_for_t3_seconds > 0.0 {
                    sync_args.wait_for_t3 = bundle.config.wait_for_t3_seconds;
                }
                if !sync_args.include_empty_explicit {
                    sync_args.include_empty = bundle.config.include_empty;
                }
                if !sync_args.refresh_acp_threads_explicit {
                    sync_args.refresh_acp_threads = bundle.config.refresh_acp_threads;
                }
                if !sync_args.allow_mixed_t3_import_explicit {
                    sync_args.allow_mixed_t3_import = bundle.config.allow_mixed_t3_import;
                }
                if sync_args.workspace.is_none() {
                    sync_args.workspace = bundle.config.workspace.clone();
                }
            }

            // Resolve SyncTargetMatrix + from_stores / to_stores uniformly across config-dir and CLI flags.
            let (from_stores, to_stores, effective_mode, matrix) =
                if !explicit_cli_scope && let Some(ref bundle) = config_bundle {
                    let m = bundle.matrix.clone();
                    let f = m.active_sources(&installed);
                    let t = m.active_targets(&installed);
                    (f, t, "configured".to_string(), m)
                } else {
                    let mut f = expand_store_selector(
                        sync_args.from.as_deref().unwrap_or("all"),
                        &roots,
                        &installed,
                    )?;
                    let mut t = expand_store_selector(
                        sync_args.to.as_deref().unwrap_or("all"),
                        &roots,
                        &installed,
                    )?;
                    let mode = sync_args.mode.clone().unwrap_or_else(|| {
                        if sync_args.from.is_some() && sync_args.to.is_some() && f != t {
                            "one-way".to_string()
                        } else {
                            "two-way".to_string()
                        }
                    });
                    if mode == "two-way" {
                        let union: BTreeSet<String> = f.union(&t).cloned().collect();
                        f = union.clone();
                        t = union;
                    }
                    let m = SyncTargetMatrix::from_store_sets(&f, &t);
                    (f, t, mode, m)
                };

            let all_selected: BTreeSet<String> = from_stores.union(&to_stores).cloned().collect();
            let direction = if effective_mode == "two-way" || effective_mode == "configured" {
                "two-way"
            } else if to_stores.contains("t3") && !from_stores.contains("t3") {
                "to-t3"
            } else if from_stores.contains("t3") && !to_stores.contains("t3") {
                "from-t3"
            } else {
                "one-way"
            };

            let t3_installed = installed.contains("t3");
            let t3_targeted = to_stores.contains("t3") && t3_installed && matrix.allows_any_to_t3();

            // Determine which provider families currently have a direct T3 Code import path.
            let local_t3_pi = read_t3_local_provider_instances(&args.base_dir);
            let mut direct_t3_families: HashSet<&str> = HashSet::new();
            if installed.contains("claude") || all_selected.contains("claude") {
                direct_t3_families.insert("claude");
            }
            if installed.contains("codex") || all_selected.contains("codex") {
                direct_t3_families.insert("codex");
            }
            if let Some(ref pi) = local_t3_pi {
                if pi.iter().any(|(id, cfg)| {
                    cfg.as_object()
                        .is_some_and(|o| is_antigravity_acp_instance(id, o))
                }) {
                    direct_t3_families.insert("antigravity");
                }
                if pi.iter().any(|(id, cfg)| {
                    cfg.as_object()
                        .is_some_and(|o| is_cursor_acp_instance(id, o))
                }) {
                    direct_t3_families.insert("cursor");
                }
            }

            let mut t3_native_sources = HashSet::new();
            if t3_targeted {
                if all_selected.contains("claude") && matrix.allows("claude", "t3") {
                    t3_native_sources.insert("claudeAgent".to_string());
                }
                if all_selected.contains("codex") && matrix.allows("codex", "t3") {
                    t3_native_sources.insert("codex".to_string());
                }
            }

            let cursor_same_family_dir = if !explicit_cli_scope && config_bundle.is_some() {
                matrix.cursor_same_family_direction()
            } else if all_selected.iter().any(|s| store_family(s) == "cursor") {
                if effective_mode == "two-way" {
                    Some("two-way")
                } else {
                    let cli_to_acp = from_stores.contains("cursor-cli")
                        && (to_stores.contains("cursor-acp") || to_stores.contains("t3"));
                    let acp_to_cli = (from_stores.contains("cursor-acp")
                        || from_stores.contains("t3"))
                        && to_stores.contains("cursor-cli");
                    match (cli_to_acp, acp_to_cli) {
                        (true, true) => Some("two-way"),
                        (true, false) => Some("to-t3"),
                        (false, true) => Some("from-t3"),
                        (false, false) => None,
                    }
                }
            } else {
                None
            };
            let run_cursor_same_family = cursor_same_family_dir.is_some()
                && all_selected.iter().any(|s| store_family(s) == "cursor");

            let ag_same_family_dir = if !explicit_cli_scope && config_bundle.is_some() {
                matrix.antigravity_same_family_direction()
            } else if all_selected
                .iter()
                .any(|s| store_family(s) == "antigravity")
            {
                if effective_mode == "two-way" {
                    Some("two-way")
                } else {
                    let ide_to_cli = from_stores.iter().any(|s| s == "antigravity-ide")
                        && (to_stores
                            .iter()
                            .any(|s| store_family(s) == "antigravity" && s != "antigravity-ide")
                            || to_stores.contains("t3"));
                    let cli_to_ide = (from_stores
                        .iter()
                        .any(|s| store_family(s) == "antigravity" && s != "antigravity-ide")
                        || from_stores.contains("t3"))
                        && to_stores.iter().any(|s| s == "antigravity-ide");
                    match (ide_to_cli, cli_to_ide) {
                        (true, true) => Some("two-way"),
                        (true, false) => Some("to-t3"),
                        (false, true) => Some("from-t3"),
                        (false, false) => None,
                    }
                }
            } else {
                None
            };
            let run_ag_same_family = ag_same_family_dir.is_some()
                && all_selected
                    .iter()
                    .any(|s| store_family(s) == "antigravity");

            // Check whether cross-product (or read-only Cursor -> writable Cursor / T3 bridge) conversion is needed.
            let has_cross_pair = from_stores.iter().any(|fs| {
                let ff = store_family(fs);
                let allows_writable_cross = to_stores.iter().any(|ts| {
                    let tf = store_family(ts);
                    ts.as_str() != "t3"
                        && matrix.allows(fs, ts)
                        && (tf != ff
                            || (ff == "cursor"
                                && matches!(
                                    fs.as_str(),
                                    "cursor-ide" | "cursor-sdk" | "cursor-desktop"
                                )
                                && matches!(ts.as_str(), "cursor-cli" | "cursor-acp")))
                });
                let needs_t3_bridge = t3_targeted
                    && ff != "t3"
                    && !direct_t3_families.contains(ff)
                    && matrix.allows(fs, "t3");
                allows_writable_cross || needs_t3_bridge
            });
            let run_cross_product = !sync_args.same_family_only && has_cross_pair;

            let budget = TimeBudget::new(sync_args.time_budget);
            let mut summary = Map::new();
            summary.insert(
                "direction".to_string(),
                Value::String(direction.to_string()),
            );
            summary.insert("mode".to_string(), Value::String(effective_mode));
            summary.insert(
                "hub_db".to_string(),
                Value::String(hub_db_path.to_string_lossy().into_owned()),
            );
            summary.insert(
                "installed_stores".to_string(),
                json!(installed.iter().cloned().collect::<Vec<_>>()),
            );
            if let Some(ref bundle) = config_bundle {
                summary.insert(
                    "config_dir".to_string(),
                    Value::String(bundle.config_dir.to_string_lossy().into_owned()),
                );
                summary.insert(
                    "sync_targets".to_string(),
                    json!(matrix.enabled_pairs_summary()),
                );
            }

            // Acquire advisory lock next to hub DB (never forces ~/.t3 to exist!).
            let lock_path = hub_db_path
                .parent()
                .unwrap_or_else(|| Path::new("."))
                .join(".agent-chat-sync.lock");
            let _lock = FileLock::acquire(&lock_path, sync_args.dry_run, 30.0)?;

            // Validate existing hub DB up front so corrupt state fails loudly before mutating stores.
            if hub_db_path.exists() {
                let _ = SyncState::load(&hub_db_path)?;
            }

            let mut shared_rpc = LazyT3Rpc::new(args.base_dir.clone(), Duration::from_secs(90));

            // ================================================================
            // Phase 1: Same-family lossless sync (Cursor CLI <-> ACP, Antigravity stores)
            // ================================================================
            let mut updated_acp_sids = HashSet::new();
            let mut forked_acp_sids = HashSet::new();
            if run_cursor_same_family {
                let cur_dir = cursor_same_family_dir.unwrap_or(direction);
                let cur_sync = sync_cursor_stores(
                    &args.cursor_dir,
                    &args.base_dir,
                    &hub_db_path,
                    &CursorSyncOptions {
                        direction: cur_dir,
                        workspace_filter: sync_args.workspace.as_deref(),
                        include_empty: sync_args.include_empty,
                        recent_write_window_s: 5.0,
                        dry_run: sync_args.dry_run,
                    },
                )?;
                if let Some(arr) = cur_sync.get("synced").and_then(Value::as_array) {
                    for item in arr {
                        if item
                            .get("to")
                            .and_then(Value::as_array)
                            .is_some_and(|a| a.iter().any(|v| v.as_str() == Some("cursor-acp")))
                            && let Some(cid) = item.get("conversation_id").and_then(Value::as_str)
                            && !cid.is_empty()
                        {
                            updated_acp_sids.insert(cid.to_string());
                        }
                    }
                }
                if let Some(arr) = cur_sync.get("forked").and_then(Value::as_array) {
                    for item in arr {
                        if item
                            .get("to")
                            .and_then(Value::as_array)
                            .is_some_and(|a| a.iter().any(|v| v.as_str() == Some("cursor-acp")))
                            && let Some(cid) =
                                item.get("new_conversation_id").and_then(Value::as_str)
                            && !cid.is_empty()
                        {
                            updated_acp_sids.insert(cid.to_string());
                            forked_acp_sids.insert(cid.to_string());
                        }
                    }
                }
                summary.insert("cursor_sync".to_string(), cur_sync);
            }

            let mut updated_cli_cids = HashSet::new();
            let mut forked_cli_cids = HashSet::new();
            let mut ag_sync_touched = HashSet::new();
            if run_ag_same_family {
                let ag_dir = ag_same_family_dir.unwrap_or(direction);
                let ag_sync = sync_antigravity_stores(
                    &ag_stores,
                    &hub_db_path,
                    &AntigravitySyncOptions {
                        base_dir: Some(&args.base_dir),
                        direction: ag_dir,
                        workspace_filter: sync_args.workspace.as_deref(),
                        include_empty: sync_args.include_empty,
                        recent_write_window_s: 5.0,
                        dry_run: sync_args.dry_run,
                    },
                )?;
                let non_ide_labels: HashSet<&str> = ag_stores
                    .iter()
                    .filter(|s| !is_antigravity_ide_store(s))
                    .map(|s| s.label.as_str())
                    .collect();
                if let Some(arr) = ag_sync.get("synced").and_then(Value::as_array) {
                    for item in arr {
                        if let Some(cid) = item.get("conversation_id").and_then(Value::as_str)
                            && !cid.is_empty()
                        {
                            ag_sync_touched.insert(cid.to_string());
                            if item.get("to").and_then(Value::as_array).is_some_and(|a| {
                                a.iter()
                                    .filter_map(Value::as_str)
                                    .any(|d| non_ide_labels.contains(d))
                            }) {
                                updated_cli_cids.insert(cid.to_string());
                            }
                        }
                    }
                }
                if let Some(arr) = ag_sync.get("forked").and_then(Value::as_array) {
                    for item in arr {
                        if let Some(cid) = item.get("cli_conversation_id").and_then(Value::as_str)
                            && !cid.is_empty()
                        {
                            ag_sync_touched.insert(cid.to_string());
                            if item.get("to").and_then(Value::as_array).is_some_and(|a| {
                                a.iter()
                                    .filter_map(Value::as_str)
                                    .any(|d| non_ide_labels.contains(d))
                            }) {
                                updated_cli_cids.insert(cid.to_string());
                                forked_cli_cids.insert(cid.to_string());
                            }
                        }
                    }
                }
                summary.insert("antigravity_sync".to_string(), ag_sync);
            }

            // ================================================================
            // Phase 2: Option A SQLite Hub Cross-Product Sync (Zero LLM calls!)
            // ================================================================
            let mut cross_t3_bridge_stores: BTreeSet<String> = BTreeSet::new();
            if run_cross_product {
                let mut hub = if sync_args.dry_run {
                    if hub_db_path.is_file() {
                        HubDb::open_readonly(&hub_db_path)?
                    } else {
                        HubDb::open_in_memory()?
                    }
                } else {
                    HubDb::open(&hub_db_path)?
                };
                let cross_res = run_cross_product_sync(
                    &mut hub,
                    &roots,
                    &CrossProductOptions {
                        from_stores: &from_stores,
                        to_stores: &to_stores,
                        matrix: &matrix,
                        direct_t3_families: &direct_t3_families,
                        workspace_filter: sync_args.workspace.as_deref(),
                        include_empty: sync_args.include_empty,
                        recent_write_window_s: 5.0,
                        dry_run: sync_args.dry_run,
                    },
                )?;
                cross_t3_bridge_stores = cross_res.t3_bridge_stores;
                summary.insert("cross_product_sync".to_string(), cross_res.summary);
                drop(hub);

                // Ensure any T3 bridge target selected in Phase 2 runs in Phase 3.
                if t3_targeted {
                    if cross_t3_bridge_stores.contains("claude") {
                        t3_native_sources.insert("claudeAgent".to_string());
                    }
                    if cross_t3_bridge_stores.contains("codex") {
                        t3_native_sources.insert("codex".to_string());
                    }
                }

                // If cross-product wrote new sessions into Antigravity CLI (or Cursor CLI) and sibling
                // stores in the same family are also enabled targets, mirror cleanly via lossless same-family sync!
                if !sync_args.dry_run
                    && cross_res.wrote_antigravity
                    && to_stores.iter().any(|s| s == "antigravity-ide")
                    && matrix.allows("antigravity-cli", "antigravity-ide")
                    && ag_stores.len() >= 2
                {
                    let _ = sync_antigravity_stores(
                        &ag_stores,
                        &hub_db_path,
                        &AntigravitySyncOptions {
                            base_dir: Some(&args.base_dir),
                            direction: "from-t3",
                            workspace_filter: sync_args.workspace.as_deref(),
                            include_empty: sync_args.include_empty,
                            recent_write_window_s: 0.0,
                            dry_run: false,
                        },
                    );
                }
                if !sync_args.dry_run
                    && cross_res.wrote_cursor
                    && to_stores.contains("cursor-acp")
                    && matrix.allows("cursor-cli", "cursor-acp")
                {
                    let _ = sync_cursor_stores(
                        &args.cursor_dir,
                        &args.base_dir,
                        &hub_db_path,
                        &CursorSyncOptions {
                            direction: "to-t3",
                            workspace_filter: sync_args.workspace.as_deref(),
                            include_empty: sync_args.include_empty,
                            recent_write_window_s: 0.0,
                            dry_run: false,
                        },
                    );
                }
            }

            // ================================================================
            // Phase 3: Optional T3 Code Spoke (skipped cleanly when T3 is absent or stopped!)
            // ================================================================
            if t3_targeted && sync_args.wait_for_t3 > 0.0 && which("t3") {
                let deadline =
                    std::time::Instant::now() + Duration::from_secs_f64(sync_args.wait_for_t3);
                while std::time::Instant::now() < deadline && !stop_requested() {
                    if resolve_t3_origin(&args.base_dir)
                        .as_deref()
                        .is_some_and(t3_server_reachable)
                    {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(500));
                }
            }

            let hub_path_for_t3 = if hub_db_path.is_file() {
                Some(hub_db_path.as_path())
            } else {
                None
            };

            if !t3_native_sources.is_empty() {
                let res = sync_t3_native_providers(
                    &args.base_dir,
                    &mut shared_rpc,
                    &budget,
                    &NativeSyncOptions {
                        claude_dir: &args.claude_dir,
                        codex_dir: &args.codex_dir,
                        enabled_sources: &t3_native_sources,
                        allow_mixed_project_import: sync_args.allow_mixed_t3_import,
                        create_projects: sync_args.create_projects,
                        workspace_filter: sync_args.workspace.as_deref(),
                        dry_run: sync_args.dry_run,
                        hub_db_path: hub_path_for_t3,
                        direct_t3_families: &direct_t3_families,
                        matrix: Some(&matrix),
                    },
                );
                summary.insert("t3_native_import".to_string(), res);
            }

            let run_cursor_t3 = t3_targeted
                && matches!(direction, "two-way" | "to-t3")
                && (run_cursor_same_family
                    || direct_t3_families.contains("cursor")
                    || cross_t3_bridge_stores.contains("cursor-acp"))
                && (cross_t3_bridge_stores.contains("cursor-acp")
                    || matrix.allows("cursor-acp", "t3")
                    || matrix.allows("cursor-cli", "t3")
                    || matrix.allows("cursor-ide", "t3")
                    || matrix.allows("cursor-desktop", "t3")
                    || matrix.allows("cursor-sdk", "t3"));

            if run_cursor_t3 {
                let cur_t3 = sync_t3_cursor_acp_sessions(
                    &args.base_dir,
                    &args.cursor_dir,
                    &hub_db_path,
                    &mut shared_rpc,
                    &budget,
                    &CursorT3ImportOptions {
                        updated_acp_sids: &updated_acp_sids,
                        forked_acp_sids: &forked_acp_sids,
                        refresh_acp_threads: sync_args.refresh_acp_threads,
                        create_projects: sync_args.create_projects,
                        include_empty: sync_args.include_empty,
                        workspace_filter: sync_args.workspace.as_deref(),
                        dry_run: sync_args.dry_run,
                        limit: sync_args.acp_import_limit,
                        direct_t3_families: &direct_t3_families,
                        matrix: Some(&matrix),
                    },
                )?;
                summary.insert("cursor_t3_import".to_string(), cur_t3);
            }

            let run_ag_t3 = t3_targeted
                && args.antigravity_stores.is_none()
                && matches!(direction, "two-way" | "to-t3")
                && (run_ag_same_family
                    || direct_t3_families.contains("antigravity")
                    || cross_t3_bridge_stores.contains("antigravity-cli"))
                && matrix.allows_any_to_t3();

            if run_ag_t3 {
                let ag_t3 = sync_t3_antigravity_acp_sessions(
                    &args.base_dir,
                    &ag_stores,
                    &hub_db_path,
                    &mut shared_rpc,
                    &budget,
                    &AntigravityT3ImportOptions {
                        updated_cli_cids: &updated_cli_cids,
                        forked_cli_cids: &forked_cli_cids,
                        refresh_acp_threads: sync_args.refresh_acp_threads,
                        create_projects: sync_args.create_projects,
                        include_empty: sync_args.include_empty,
                        workspace_filter: sync_args.workspace.as_deref(),
                        dry_run: sync_args.dry_run,
                        limit: sync_args.acp_import_limit,
                        direct_t3_families: &direct_t3_families,
                        matrix: Some(&matrix),
                    },
                )?;
                if !sync_args.dry_run {
                    let mut touched = ag_sync_touched;
                    for key in ["imported_threads", "refreshed_threads"] {
                        if let Some(arr) = ag_t3.get(key).and_then(Value::as_array) {
                            for item in arr {
                                if let Some(sid) = item.get("sessionId").and_then(Value::as_str)
                                    && !sid.is_empty()
                                {
                                    touched.insert(sid.to_string());
                                }
                            }
                        }
                    }
                    refresh_antigravity_watermarks_after_acp(&ag_stores, &hub_db_path, &touched);
                }
                summary.insert("antigravity_t3_import".to_string(), ag_t3);
            }

            if !t3_installed && to_stores.contains("t3") {
                summary.insert(
                    "t3_status".to_string(),
                    json!({
                        "status": "unavailable",
                        "note": "T3 Code is not installed locally; synced local agent products without T3 Code."
                    }),
                );
            }

            // Explicitly close & revoke the shared RPC session before releasing lock / printing output.
            drop(shared_rpc);
            drop(_lock);

            let directions = build_direction_summary(
                &summary,
                direction,
                &t3_native_sources,
                run_cursor_same_family,
                run_ag_same_family,
                sync_args.dry_run,
            );
            summary.insert("directions".to_string(), Value::Array(directions));
            summary.insert(
                "scopes".to_string(),
                collect_workspace_scope_info(&args.base_dir),
            );

            if sync_args.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&Value::Object(summary))
                        .map_err(|e| e.to_string())?
                );
                return Ok(());
            }

            let t3_imp = summary.get("t3_native_import");
            let cur_sync = summary.get("cursor_sync");
            let cur_t3 = summary.get("cursor_t3_import");
            let ag_sync = summary.get("antigravity_sync");
            let ag_t3 = summary.get("antigravity_t3_import");
            let cross = summary.get("cross_product_sync");

            if sync_args.quiet {
                let mut parts = vec![format!("direction={direction}")];
                if let Some(s) = cross {
                    parts.push(format!(
                        "cross-product(converted={}, forked={}, up_to_date={}, skipped_active={})",
                        s.get("converted")
                            .and_then(Value::as_array)
                            .map_or(0, Vec::len),
                        s.get("forked")
                            .and_then(Value::as_array)
                            .map_or(0, Vec::len),
                        s.get("up_to_date").and_then(Value::as_u64).unwrap_or(0),
                        s.get("skipped_active").and_then(Value::as_u64).unwrap_or(0),
                    ));
                }
                if let Some(s) = t3_imp {
                    parts.push(format!(
                        "t3-import(imported={}, updated={}, out_of_date={}, skipped={})",
                        s.get("imported").and_then(Value::as_u64).unwrap_or(0),
                        s.get("refreshed").and_then(Value::as_u64).unwrap_or(0),
                        s.get("out_of_date").and_then(Value::as_u64).unwrap_or(0),
                        s.get("skipped").and_then(Value::as_u64).unwrap_or(0),
                    ));
                }
                if let Some(s) = cur_sync {
                    parts.push(format!(
                        "cursor(synced={}, forked={}, up_to_date={}, skipped_active={})",
                        s.get("synced")
                            .and_then(Value::as_array)
                            .map_or(0, Vec::len),
                        s.get("forked")
                            .and_then(Value::as_array)
                            .map_or(0, Vec::len),
                        s.get("up_to_date").and_then(Value::as_u64).unwrap_or(0),
                        s.get("skipped_active").and_then(Value::as_u64).unwrap_or(0),
                    ));
                }
                if let Some(s) = cur_t3 {
                    parts.push(format!(
                        "cursor-t3(imported={}, updated={}, out_of_date={}, already_in_t3={}, failed={})",
                        s.get("imported").and_then(Value::as_u64).unwrap_or(0),
                        s.get("refreshed").and_then(Value::as_u64).unwrap_or(0),
                        s.get("out_of_date").and_then(Value::as_u64).unwrap_or(0),
                        s.get("already_imported").and_then(Value::as_u64).unwrap_or(0),
                        s.get("failed").and_then(Value::as_u64).unwrap_or(0),
                    ));
                }
                if let Some(s) = ag_sync {
                    parts.push(format!(
                        "antigravity(synced={}, forked={}, migrated={}, normalized={}, up_to_date={}, skipped_active={})",
                        s.get("synced").and_then(Value::as_array).map_or(0, Vec::len),
                        s.get("forked").and_then(Value::as_array).map_or(0, Vec::len),
                        s.get("migrated_collisions").and_then(Value::as_u64).unwrap_or(0),
                        s.get("metadata_normalized").and_then(Value::as_u64).unwrap_or(0),
                        s.get("up_to_date").and_then(Value::as_u64).unwrap_or(0),
                        s.get("skipped_active").and_then(Value::as_u64).unwrap_or(0),
                    ));
                }
                if let Some(s) = ag_t3 {
                    parts.push(format!(
                        "antigravity-t3(imported={}, updated={}, out_of_date={}, already_in_t3={}, failed={})",
                        s.get("imported").and_then(Value::as_u64).unwrap_or(0),
                        s.get("refreshed").and_then(Value::as_u64).unwrap_or(0),
                        s.get("out_of_date").and_then(Value::as_u64).unwrap_or(0),
                        s.get("already_imported").and_then(Value::as_u64).unwrap_or(0),
                        s.get("failed").and_then(Value::as_u64).unwrap_or(0),
                    ));
                }
                println!("agent-chat-sync: {}", parts.join(", "));
                return Ok(());
            }

            if let Some(s) = cross {
                let conv_arr = s
                    .get("converted")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let fork_arr = s
                    .get("forked")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                println!(
                    "[Cross-product hub sync] status={}",
                    s.get("status").and_then(Value::as_str).unwrap_or("")
                );
                println!(
                    "  Converted: {} | Forked (continued copies): {} | Up to date: {} | Skipped active: {} | Skipped empty: {}",
                    conv_arr.len(),
                    fork_arr.len(),
                    s.get("up_to_date").and_then(Value::as_u64).unwrap_or(0),
                    s.get("skipped_active").and_then(Value::as_u64).unwrap_or(0),
                    s.get("skipped_empty").and_then(Value::as_u64).unwrap_or(0),
                );
                for item in &conv_arr {
                    let tos: Vec<&str> = item
                        .get("to")
                        .and_then(Value::as_array)
                        .map(|a| a.iter().filter_map(Value::as_str).collect())
                        .unwrap_or_default();
                    println!(
                        "    - {} ({} turns): {} -> {} | {}",
                        item.get("source_id").and_then(Value::as_str).unwrap_or(""),
                        item.get("turn_count").and_then(Value::as_u64).unwrap_or(0),
                        item.get("from").and_then(Value::as_str).unwrap_or(""),
                        tos.join(", "),
                        item.get("title").and_then(Value::as_str).unwrap_or(""),
                    );
                }
                for item in &fork_arr {
                    println!(
                        "    + FORKED {} -> {} ({} turns, kept original intact): {} | {}",
                        item.get("parent_logical_id")
                            .and_then(Value::as_str)
                            .unwrap_or(""),
                        item.get("new_logical_id")
                            .and_then(Value::as_str)
                            .unwrap_or(""),
                        item.get("turn_count").and_then(Value::as_u64).unwrap_or(0),
                        item.get("from").and_then(Value::as_str).unwrap_or(""),
                        item.get("title").and_then(Value::as_str).unwrap_or(""),
                    );
                }
                if let Some(arr) = s.get("warnings").and_then(Value::as_array) {
                    for w in arr.iter().filter_map(Value::as_str) {
                        println!("  Note: {w}");
                    }
                }
            }

            if let Some(s) = t3_imp {
                println!(
                    "[T3 native import — Claude / Codex] status={} direction={direction}",
                    s.get("status").and_then(Value::as_str).unwrap_or("")
                );
                println!(
                    "  {}",
                    s.get("t3_to_provider_note")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                );
                let cands = s
                    .get("candidates")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                println!(
                    "  Candidates: {} | Imported: {} | Updated: {} | Out of date: {} | Skipped: {}",
                    cands.len(),
                    s.get("imported").and_then(Value::as_u64).unwrap_or(0),
                    s.get("refreshed").and_then(Value::as_u64).unwrap_or(0),
                    s.get("out_of_date").and_then(Value::as_u64).unwrap_or(0),
                    s.get("skipped").and_then(Value::as_u64).unwrap_or(0),
                );
                for c in &cands {
                    let srcs: Vec<&str> = c
                        .get("sources")
                        .and_then(Value::as_array)
                        .map(|a| a.iter().filter_map(Value::as_str).collect())
                        .unwrap_or_default();
                    println!(
                        "    - {} (sources={}, threads={}, projectId={})",
                        c.get("path").and_then(Value::as_str).unwrap_or(""),
                        srcs.join(","),
                        c.get("threadCount").and_then(Value::as_u64).unwrap_or(0),
                        c.get("projectId")
                            .and_then(Value::as_str)
                            .unwrap_or("unregistered"),
                    );
                }
                if let Some(arr) = s.get("imported_threads").and_then(Value::as_array) {
                    for th in arr {
                        println!(
                            "    + [{}] {} ({}) -> {}",
                            th.get("provider").and_then(Value::as_str).unwrap_or(""),
                            th.get("title").and_then(Value::as_str).unwrap_or(""),
                            th.get("projectPath").and_then(Value::as_str).unwrap_or(""),
                            th.get("threadId").and_then(Value::as_str).unwrap_or(""),
                        );
                    }
                }
                if let Some(arr) = s.get("refreshed_threads").and_then(Value::as_array) {
                    for th in arr {
                        println!(
                            "    ~ [{}] {} ({}) -> {} [updated]",
                            th.get("provider").and_then(Value::as_str).unwrap_or(""),
                            th.get("title").and_then(Value::as_str).unwrap_or(""),
                            th.get("projectPath").and_then(Value::as_str).unwrap_or(""),
                            th.get("threadId").and_then(Value::as_str).unwrap_or(""),
                        );
                    }
                }
                if let Some(arr) = s.get("out_of_date_threads").and_then(Value::as_array) {
                    for th in arr {
                        let reason = th
                            .get("reason")
                            .and_then(Value::as_str)
                            .filter(|r| !r.is_empty())
                            .map(|r| format!(" — {r}"))
                            .unwrap_or_default();
                        println!(
                            "    ! [{}] {} ({}) -> {} [out of date]{reason}",
                            th.get("provider").and_then(Value::as_str).unwrap_or(""),
                            th.get("title").and_then(Value::as_str).unwrap_or(""),
                            th.get("projectPath").and_then(Value::as_str).unwrap_or(""),
                            th.get("threadId").and_then(Value::as_str).unwrap_or(""),
                        );
                    }
                }
                if let Some(arr) = s.get("warnings").and_then(Value::as_array) {
                    for w in arr.iter().filter_map(Value::as_str) {
                        println!("  Note: {w}");
                    }
                }
            }

            if let Some(s) = cur_sync {
                let stores_str: Vec<String> = s
                    .get("stores")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .map(|st| {
                                format!(
                                    "{} ({})",
                                    st.get("label").and_then(Value::as_str).unwrap_or(""),
                                    st.get("path").and_then(Value::as_str).unwrap_or("")
                                )
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                println!(
                    "[Cursor store sync] status={} direction={direction}",
                    s.get("status").and_then(Value::as_str).unwrap_or("")
                );
                println!(
                    "  Stores: {}",
                    if stores_str.is_empty() {
                        "none".to_string()
                    } else {
                        stores_str.join(", ")
                    }
                );
                let synced_arr = s
                    .get("synced")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let forked_arr = s
                    .get("forked")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                println!(
                    "  Synced: {} | Forked (kept both): {} | Up to date: {} | Skipped active: {} | Skipped empty: {}",
                    synced_arr.len(),
                    forked_arr.len(),
                    s.get("up_to_date").and_then(Value::as_u64).unwrap_or(0),
                    s.get("skipped_active").and_then(Value::as_u64).unwrap_or(0),
                    s.get("skipped_empty").and_then(Value::as_u64).unwrap_or(0),
                );
                for item in &synced_arr {
                    let tos: Vec<&str> = item
                        .get("to")
                        .and_then(Value::as_array)
                        .map(|a| a.iter().filter_map(Value::as_str).collect())
                        .unwrap_or_default();
                    println!(
                        "    - {} ({} turns): {} -> {} | {}",
                        item.get("conversation_id")
                            .and_then(Value::as_str)
                            .unwrap_or(""),
                        item.get("turn_count").and_then(Value::as_u64).unwrap_or(0),
                        item.get("from").and_then(Value::as_str).unwrap_or(""),
                        tos.join(", "),
                        item.get("title").and_then(Value::as_str).unwrap_or(""),
                    );
                }
                for item in &forked_arr {
                    let tos: Vec<&str> = item
                        .get("to")
                        .and_then(Value::as_array)
                        .map(|a| a.iter().filter_map(Value::as_str).collect())
                        .unwrap_or_default();
                    println!(
                        "    + FORKED {} -> {} ({} turns, kept both): {} -> {} | {}",
                        item.get("original_conversation_id")
                            .and_then(Value::as_str)
                            .unwrap_or(""),
                        item.get("new_conversation_id")
                            .and_then(Value::as_str)
                            .unwrap_or(""),
                        item.get("turn_count").and_then(Value::as_u64).unwrap_or(0),
                        item.get("from").and_then(Value::as_str).unwrap_or(""),
                        tos.join(", "),
                        item.get("title").and_then(Value::as_str).unwrap_or(""),
                    );
                }
                if let Some(arr) = s.get("warnings").and_then(Value::as_array) {
                    for w in arr.iter().filter_map(Value::as_str) {
                        println!("  Note: {w}");
                    }
                }
            }

            if let Some(s) = cur_t3 {
                print_acp_section("T3 sidebar import — Cursor ACP", s);
            }

            if let Some(s) = ag_sync {
                let stores_str: Vec<String> = s
                    .get("stores")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .map(|st| {
                                format!(
                                    "{} ({})",
                                    st.get("label").and_then(Value::as_str).unwrap_or(""),
                                    st.get("path").and_then(Value::as_str).unwrap_or("")
                                )
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                println!(
                    "[Antigravity store sync] status={} direction={direction}",
                    s.get("status").and_then(Value::as_str).unwrap_or("")
                );
                println!(
                    "  Stores: {}",
                    if stores_str.is_empty() {
                        "none".to_string()
                    } else {
                        stores_str.join(", ")
                    }
                );
                let synced_arr = s
                    .get("synced")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let forked_arr = s
                    .get("forked")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                println!(
                    "  Synced: {} | Forked (kept both): {} | Migrated ID collisions: {} | \
                     Metadata normalized: {} | Up to date: {} | Skipped active: {} | Skipped empty: {}",
                    synced_arr.len(),
                    forked_arr.len(),
                    s.get("migrated_collisions")
                        .and_then(Value::as_u64)
                        .unwrap_or(0),
                    s.get("metadata_normalized")
                        .and_then(Value::as_u64)
                        .unwrap_or(0),
                    s.get("up_to_date").and_then(Value::as_u64).unwrap_or(0),
                    s.get("skipped_active").and_then(Value::as_u64).unwrap_or(0),
                    s.get("skipped_empty").and_then(Value::as_u64).unwrap_or(0),
                );
                for item in &synced_arr {
                    let tos: Vec<&str> = item
                        .get("to")
                        .and_then(Value::as_array)
                        .map(|a| a.iter().filter_map(Value::as_str).collect())
                        .unwrap_or_default();
                    println!(
                        "    - {} ({} steps): {} -> {} | {}",
                        item.get("conversation_id")
                            .and_then(Value::as_str)
                            .unwrap_or(""),
                        item.get("step_count").and_then(Value::as_u64).unwrap_or(0),
                        item.get("from").and_then(Value::as_str).unwrap_or(""),
                        tos.join(", "),
                        item.get("title").and_then(Value::as_str).unwrap_or(""),
                    );
                }
                for item in &forked_arr {
                    let tos: Vec<&str> = item
                        .get("to")
                        .and_then(Value::as_array)
                        .map(|a| a.iter().filter_map(Value::as_str).collect())
                        .unwrap_or_default();
                    println!(
                        "    + FORKED {} -> {} ({} steps, kept both): {} -> {} | {}",
                        item.get("original_conversation_id")
                            .and_then(Value::as_str)
                            .unwrap_or(""),
                        item.get("new_conversation_id")
                            .and_then(Value::as_str)
                            .unwrap_or(""),
                        item.get("step_count").and_then(Value::as_u64).unwrap_or(0),
                        item.get("from").and_then(Value::as_str).unwrap_or(""),
                        tos.join(", "),
                        item.get("title").and_then(Value::as_str).unwrap_or(""),
                    );
                }
                if let Some(arr) = s.get("warnings").and_then(Value::as_array) {
                    for w in arr.iter().filter_map(Value::as_str) {
                        println!("  Note: {w}");
                    }
                }
            }

            if let Some(s) = ag_t3 {
                print_acp_section("T3 sidebar import — Antigravity ACP", s);
            }

            println!("\n[Summary by direction]");
            if let Some(dirs) = summary.get("directions").and_then(Value::as_array) {
                let verb = if sync_args.dry_run { "ready" } else { "moved" };
                for d in dirs {
                    println!(
                        "  - {} (status={}, {verb}={})",
                        d.get("direction").and_then(Value::as_str).unwrap_or(""),
                        d.get("status").and_then(Value::as_str).unwrap_or(""),
                        d.get("moved_count").and_then(Value::as_u64).unwrap_or(0),
                    );
                    if let Some(titles) = d.get("titles").and_then(Value::as_array) {
                        for t in titles.iter().filter_map(Value::as_str) {
                            println!("      * {t}");
                        }
                    }
                    if let Some(notes) = d.get("notes").and_then(Value::as_array) {
                        for n in notes.iter().filter_map(Value::as_str) {
                            println!("      note: {n}");
                        }
                    }
                }
            }

            println!("\n[Reload & workspace/project scope]");
            if let Some(scopes) = summary.get("scopes") {
                if let Some(t3p) = scopes.get("t3_projects").and_then(Value::as_array)
                    && !t3p.is_empty()
                {
                    let list: Vec<&str> = t3p.iter().filter_map(Value::as_str).collect();
                    println!("  T3 Code projects: {}", list.join(", "));
                }
                if let Some(agp) = scopes.get("antigravity_projects").and_then(Value::as_array)
                    && !agp.is_empty()
                {
                    let desc: Vec<String> = agp
                        .iter()
                        .map(|p| {
                            let name = p.get("name").and_then(Value::as_str).unwrap_or("");
                            let folders: Vec<&str> = p
                                .get("folders")
                                .and_then(Value::as_array)
                                .map(|a| a.iter().filter_map(Value::as_str).collect())
                                .unwrap_or_default();
                            if folders.is_empty() {
                                format!("{name} (unmatched CLI chats)")
                            } else {
                                format!("{name} ({})", folders.join(", "))
                            }
                        })
                        .collect();
                    println!("  Antigravity IDE projects: {}", desc.join(", "));
                }
            }
            let ag_needs_reload = ag_sync.is_some_and(|s| {
                let wrote_ide = ["synced", "forked"].iter().any(|k| {
                    s.get(*k).and_then(Value::as_array).is_some_and(|arr| {
                        arr.iter().any(|item| {
                            item.get("to").and_then(Value::as_array).is_some_and(|tos| {
                                tos.iter().any(|d| {
                                    matches!(
                                        d.as_str(),
                                        Some("antigravity-ide" | "antigravity-ide-alt")
                                    )
                                })
                            })
                        })
                    })
                });
                wrote_ide
                    || s.get("migrated_collisions")
                        .and_then(Value::as_u64)
                        .unwrap_or(0)
                        > 0
                    || s.get("metadata_normalized")
                        .and_then(Value::as_u64)
                        .unwrap_or(0)
                        > 0
            });
            if ag_needs_reload {
                println!(
                    "  Reload needed: Antigravity IDE (run 'Developer: Reload Window' or reopen the window to refresh its sidebar)."
                );
            }
            let t3_needs_reload = [t3_imp, cur_t3, ag_t3].into_iter().flatten().any(|s| {
                s.get("imported").and_then(Value::as_u64).unwrap_or(0) > 0
                    || s.get("refreshed").and_then(Value::as_u64).unwrap_or(0) > 0
            });
            if t3_needs_reload {
                println!(
                    "  Reload hint: refresh the T3 Code web/desktop UI if newly imported or updated threads do not appear immediately."
                );
            }
            Ok(())
        }

        Command::List(list_args) => {
            let mut chats = collect_all_chats(
                StoreRoots {
                    base_dir: &args.base_dir,
                    claude_dir: &args.claude_dir,
                    codex_dir: &args.codex_dir,
                    cursor_dir: &args.cursor_dir,
                    cursor_desktop_dir: &args.cursor_desktop_dir,
                    grok_dir: &args.grok_dir,
                    gemini_dir: &args.gemini_dir,
                    ag_stores: &ag_stores,
                },
                &list_args.source,
                list_args.include_empty,
            );
            if list_args.limit > 0 && chats.len() > list_args.limit {
                chats.truncate(list_args.limit);
            }
            if list_args.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&chats).map_err(|e| e.to_string())?
                );
                return Ok(());
            }
            if chats.is_empty() {
                println!("No local chats found.");
                return Ok(());
            }
            println!(
                "{:<18} {:>5}  {:<20}  {:<46}  TITLE",
                "SOURCE", "COUNT", "UPDATED", "REF"
            );
            for c in &chats {
                let updated: String = c
                    .get("updated_at")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .chars()
                    .take(19)
                    .collect::<String>()
                    .replace('T', " ");
                let title =
                    truncate_chars(c.get("title").and_then(Value::as_str).unwrap_or(""), 60);
                println!(
                    "{:<18} {:>5}  {:<20}  {:<46}  {}",
                    c.get("source").and_then(Value::as_str).unwrap_or(""),
                    c.get("count").and_then(Value::as_u64).unwrap_or(0),
                    updated,
                    c.get("ref").and_then(Value::as_str).unwrap_or(""),
                    title,
                );
            }
            Ok(())
        }

        Command::Search(search_args) => {
            let matches = search_chats(
                &search_args.query,
                StoreRoots {
                    base_dir: &args.base_dir,
                    claude_dir: &args.claude_dir,
                    codex_dir: &args.codex_dir,
                    cursor_dir: &args.cursor_dir,
                    cursor_desktop_dir: &args.cursor_desktop_dir,
                    grok_dir: &args.grok_dir,
                    gemini_dir: &args.gemini_dir,
                    ag_stores: &ag_stores,
                },
                &search_args.source,
                search_args.limit,
            );
            if search_args.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&matches).map_err(|e| e.to_string())?
                );
                return Ok(());
            }
            if matches.is_empty() {
                println!("No chats matching {:?}.", search_args.query);
                return Ok(());
            }
            for m in &matches {
                println!(
                    "{}  [{}]  ({} msgs/steps)  {}",
                    m.get("ref").and_then(Value::as_str).unwrap_or(""),
                    m.get("matched_in").and_then(Value::as_str).unwrap_or(""),
                    m.get("count").and_then(Value::as_u64).unwrap_or(0),
                    m.get("title").and_then(Value::as_str).unwrap_or(""),
                );
            }
            Ok(())
        }

        Command::Show(show_args) => {
            let (meta, turns) = load_transcript_turns(
                &show_args.chat_ref,
                StoreRoots {
                    base_dir: &args.base_dir,
                    claude_dir: &args.claude_dir,
                    codex_dir: &args.codex_dir,
                    cursor_dir: &args.cursor_dir,
                    cursor_desktop_dir: &args.cursor_desktop_dir,
                    grok_dir: &args.grok_dir,
                    gemini_dir: &args.gemini_dir,
                    ag_stores: &ag_stores,
                },
            )?;
            if show_args.json {
                let turns_json: Vec<Value> = turns
                    .into_iter()
                    .map(|(r, t)| json!({"role": r, "text": t}))
                    .collect();
                println!(
                    "{}",
                    serde_json::to_string_pretty(&json!({"metadata": meta, "turns": turns_json}))
                        .map_err(|e| e.to_string())?
                );
                return Ok(());
            }
            print!(
                "{}",
                format_transcript_markdown(&meta, &turns, show_args.max_turns, show_args.max_chars)
            );
            Ok(())
        }

        Command::Handoff(h_args) => {
            let res = handoff_chat(
                StoreRoots {
                    base_dir: &args.base_dir,
                    claude_dir: &args.claude_dir,
                    codex_dir: &args.codex_dir,
                    cursor_dir: &args.cursor_dir,
                    cursor_desktop_dir: &args.cursor_desktop_dir,
                    grok_dir: &args.grok_dir,
                    gemini_dir: &args.gemini_dir,
                    ag_stores: &ag_stores,
                },
                &HandoffOptions {
                    from_ref: &h_args.from_ref,
                    to_target: &h_args.to_target,
                    project: &h_args.project,
                    provider: h_args.provider.as_deref(),
                    model: h_args.model.as_deref(),
                    title_override: h_args.title.as_deref(),
                    prompt_suffix: h_args.prompt.as_deref(),
                    max_turns: h_args.max_turns,
                    max_chars: h_args.max_chars,
                    dry_run: h_args.dry_run,
                },
            )?;
            if h_args.json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&res).map_err(|e| e.to_string())?
                );
            } else if res.get("status").and_then(Value::as_str) == Some("dry-run") {
                println!(
                    "[dry-run] Target: {} | Title: {}",
                    res.get("target").and_then(Value::as_str).unwrap_or(""),
                    res.get("title").and_then(Value::as_str).unwrap_or(""),
                );
                if let Some(cmd) = res.get("command").and_then(Value::as_array) {
                    let parts: Vec<&str> = cmd.iter().filter_map(Value::as_str).collect();
                    println!("Command: {}", parts.join(" "));
                }
                if let Some(ep) = res.get("endpoint").and_then(Value::as_str) {
                    println!("Endpoint: {ep}");
                }
                println!(
                    "\n{}",
                    res.get("message").and_then(Value::as_str).unwrap_or("")
                );
            } else {
                println!(
                    "Created {} handoff thread: {}",
                    res.get("target").and_then(Value::as_str).unwrap_or(""),
                    res.get("title").and_then(Value::as_str).unwrap_or(""),
                );
                println!(
                    "{}",
                    serde_json::to_string_pretty(res.get("result").unwrap_or(&Value::Null))
                        .map_err(|e| e.to_string())?
                );
            }
            Ok(())
        }
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("agent-chat-sync error: {msg}");
            ExitCode::FAILURE
        }
    }
}
