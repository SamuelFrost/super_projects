use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;

use crate::formats::{
    McpServerSpec, RuleSpec, SubagentSpec, read_provider_mcps, upsert_provider_mcp,
};
use crate::providers::{AssetKind, Provider, RuntimeContext, Scope};
use crate::util::{
    atomic_write_text, copy_directory_replacing, ensure_safe_dir, hash_directory, is_symlink,
    upsert_managed_markdown_section,
};

#[derive(Debug, Clone)]
pub struct SyncRequest {
    pub from: Provider,
    pub to: Vec<Provider>,
    pub kinds: Vec<AssetKind>,
    pub only_names: BTreeSet<String>,
    pub scope: Scope,
    pub overwrite: bool,
    pub dry_run: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct SyncActionRecord {
    pub kind: String,
    pub name: String,
    pub from: String,
    pub to: String,
    pub outcome: String,
    pub target_path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SyncReport {
    pub scope: String,
    pub dry_run: bool,
    pub synced: usize,
    pub unchanged: usize,
    pub conflicts: usize,
    pub skipped: usize,
    pub actions: Vec<SyncActionRecord>,
}

pub fn run_sync(ctx: &RuntimeContext, req: &SyncRequest) -> Result<SyncReport, String> {
    let mut actions = Vec::new();
    for &kind in &req.kinds {
        match kind {
            AssetKind::Instruction => sync_instructions(ctx, req, &mut actions)?,
            AssetKind::Rule => sync_rules(ctx, req, &mut actions)?,
            AssetKind::Skill => sync_skills(ctx, req, &mut actions)?,
            AssetKind::Agent => sync_agents(ctx, req, &mut actions)?,
            AssetKind::Mcp => sync_mcps(ctx, req, &mut actions)?,
        }
    }

    let synced = actions
        .iter()
        .filter(|a| a.outcome == "synced" || a.outcome == "would-sync")
        .count();
    let unchanged = actions.iter().filter(|a| a.outcome == "unchanged").count();
    let conflicts = actions.iter().filter(|a| a.outcome == "conflict").count();
    let skipped = actions.iter().filter(|a| a.outcome == "skipped").count();

    Ok(SyncReport {
        scope: match req.scope {
            Scope::Workspace => "workspace".to_string(),
            Scope::User => "user".to_string(),
        },
        dry_run: req.dry_run,
        synced,
        unchanged,
        conflicts,
        skipped,
        actions,
    })
}

fn name_selected(name: &str, only: &BTreeSet<String>) -> bool {
    only.is_empty() || only.contains(name)
}

fn sync_instructions(
    ctx: &RuntimeContext,
    req: &SyncRequest,
    actions: &mut Vec<SyncActionRecord>,
) -> Result<(), String> {
    if !name_selected("root", &req.only_names) && !name_selected("AGENTS.md", &req.only_names) {
        return Ok(());
    }
    let src_path = match req.scope {
        Scope::Workspace => {
            let p = ctx.workspace_instruction_file(req.from);
            match p {
                Some(path) if path.is_file() => path,
                _ => {
                    let shared = ctx.workspace_shared_agents_md();
                    if shared.is_file() {
                        shared
                    } else {
                        return Ok(());
                    }
                }
            }
        }
        Scope::User => match ctx.user_instruction_file(req.from) {
            Some(path) if path.is_file() => path,
            _ => return Ok(()),
        },
    };
    let src_content = fs::read_to_string(&src_path)
        .map_err(|e| format!("Failed to read {}: {e}", src_path.display()))?;

    for &dest_provider in &req.to {
        if dest_provider == req.from || dest_provider == Provider::T3 {
            continue;
        }
        let Some(dest_path) = (match req.scope {
            Scope::Workspace => ctx.workspace_instruction_file(dest_provider),
            Scope::User => ctx.user_instruction_file(dest_provider),
        }) else {
            continue;
        };
        if dest_path == src_path {
            continue;
        }
        if dest_path.is_file() {
            let existing = fs::read_to_string(&dest_path)
                .map_err(|e| format!("Failed to read {}: {e}", dest_path.display()))?;
            if existing == src_content {
                actions.push(SyncActionRecord {
                    kind: "instruction".to_string(),
                    name: "root".to_string(),
                    from: req.from.as_str().to_string(),
                    to: dest_provider.as_str().to_string(),
                    outcome: "unchanged".to_string(),
                    target_path: dest_path.display().to_string(),
                    detail: None,
                });
                continue;
            }
            if !req.overwrite {
                actions.push(SyncActionRecord {
                    kind: "instruction".to_string(),
                    name: "root".to_string(),
                    from: req.from.as_str().to_string(),
                    to: dest_provider.as_str().to_string(),
                    outcome: "conflict".to_string(),
                    target_path: dest_path.display().to_string(),
                    detail: Some(
                        "Destination differs; re-run with --overwrite to replace".to_string(),
                    ),
                });
                continue;
            }
        }
        if !req.dry_run {
            atomic_write_text(&dest_path, &src_content, 0o644)?;
        }
        actions.push(SyncActionRecord {
            kind: "instruction".to_string(),
            name: "root".to_string(),
            from: req.from.as_str().to_string(),
            to: dest_provider.as_str().to_string(),
            outcome: if req.dry_run { "would-sync" } else { "synced" }.to_string(),
            target_path: dest_path.display().to_string(),
            detail: None,
        });
    }
    Ok(())
}

fn sync_rules(
    ctx: &RuntimeContext,
    req: &SyncRequest,
    actions: &mut Vec<SyncActionRecord>,
) -> Result<(), String> {
    let src_dir = match req.scope {
        Scope::Workspace => ctx.workspace_rules_dir(req.from),
        Scope::User => ctx.user_rules_dir(req.from),
    };
    let Some(src_dir) = src_dir else {
        return Ok(());
    };
    if !src_dir.is_dir() || is_symlink(&src_dir) {
        return Ok(());
    }

    let mut rules: BTreeMap<String, RuleSpec> = BTreeMap::new();
    let mut files: Vec<_> = fs::read_dir(&src_dir)
        .map_err(|e| format!("Failed to read {}: {e}", src_dir.display()))?
        .filter_map(|e| e.ok().map(|d| d.path()))
        .collect();
    files.sort();
    for file in files {
        if !file.is_file() || is_symlink(&file) {
            continue;
        }
        let Some(fname) = file.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        let logical = if req.from == Provider::Vscode {
            match fname.strip_suffix(".instructions.md") {
                Some(s) => s.to_string(),
                None => continue,
            }
        } else if let Some(s) = fname.strip_suffix(".mdc") {
            s.to_string()
        } else if let Some(s) = fname.strip_suffix(".md") {
            s.to_string()
        } else {
            continue;
        };
        if !name_selected(&logical, &req.only_names) {
            continue;
        }
        let raw = fs::read_to_string(&file)
            .map_err(|e| format!("Failed to read {}: {e}", file.display()))?;
        rules.insert(logical.clone(), RuleSpec::from_markdown(&logical, &raw));
    }

    for (name, spec) in &rules {
        for &dest_provider in &req.to {
            if dest_provider == req.from || dest_provider == Provider::T3 {
                continue;
            }
            let dest_dir = match req.scope {
                Scope::Workspace => ctx.workspace_rules_dir(dest_provider),
                Scope::User => ctx.user_rules_dir(dest_provider),
            };
            let Some(dest_dir) = dest_dir else {
                if req.scope == Scope::User
                    && matches!(dest_provider, Provider::Codex | Provider::Gemini)
                    && let Some(instr_file) = ctx.user_instruction_file(dest_provider)
                {
                    let rendered = spec.render_for_provider(dest_provider);
                    if !req.dry_run {
                        upsert_managed_markdown_section(
                            &instr_file,
                            &format!("rule-{name}"),
                            &rendered,
                        )?;
                    }
                    actions.push(SyncActionRecord {
                        kind: "rule".to_string(),
                        name: name.clone(),
                        from: req.from.as_str().to_string(),
                        to: dest_provider.as_str().to_string(),
                        outcome: if req.dry_run { "would-sync" } else { "synced" }.to_string(),
                        target_path: instr_file.display().to_string(),
                        detail: Some(
                            "Appended as managed section in user instruction file".to_string(),
                        ),
                    });
                } else {
                    actions.push(SyncActionRecord {
                        kind: "rule".to_string(),
                        name: name.clone(),
                        from: req.from.as_str().to_string(),
                        to: dest_provider.as_str().to_string(),
                        outcome: "skipped".to_string(),
                        target_path: String::new(),
                        detail: Some(format!(
                            "{dest_provider} has no scoped rules directory at workspace scope"
                        )),
                    });
                }
                continue;
            };

            let dest_file =
                dest_dir.join(RuntimeContext::provider_rule_filename(dest_provider, name));
            let rendered = spec.render_for_provider(dest_provider);
            if dest_file.is_file() {
                let existing = fs::read_to_string(&dest_file)
                    .map_err(|e| format!("Failed to read {}: {e}", dest_file.display()))?;
                if existing == rendered {
                    actions.push(SyncActionRecord {
                        kind: "rule".to_string(),
                        name: name.clone(),
                        from: req.from.as_str().to_string(),
                        to: dest_provider.as_str().to_string(),
                        outcome: "unchanged".to_string(),
                        target_path: dest_file.display().to_string(),
                        detail: None,
                    });
                    continue;
                }
                if !req.overwrite {
                    actions.push(SyncActionRecord {
                        kind: "rule".to_string(),
                        name: name.clone(),
                        from: req.from.as_str().to_string(),
                        to: dest_provider.as_str().to_string(),
                        outcome: "conflict".to_string(),
                        target_path: dest_file.display().to_string(),
                        detail: Some(
                            "Destination differs; re-run with --overwrite to replace".to_string(),
                        ),
                    });
                    continue;
                }
            }
            if !req.dry_run {
                ensure_safe_dir(&dest_dir)?;
                atomic_write_text(&dest_file, &rendered, 0o644)?;
            }
            actions.push(SyncActionRecord {
                kind: "rule".to_string(),
                name: name.clone(),
                from: req.from.as_str().to_string(),
                to: dest_provider.as_str().to_string(),
                outcome: if req.dry_run { "would-sync" } else { "synced" }.to_string(),
                target_path: dest_file.display().to_string(),
                detail: None,
            });
        }
    }
    Ok(())
}

fn resolve_source_skills(
    ctx: &RuntimeContext,
    provider: Provider,
    scope: Scope,
    only: &BTreeSet<String>,
) -> Result<BTreeMap<String, PathBuf>, String> {
    let mut dirs = Vec::new();
    match scope {
        Scope::Workspace => {
            if let Some(d) = ctx.workspace_skills_dir(provider)
                && d.is_dir()
                && !is_symlink(&d)
            {
                dirs.push(d);
            }
            let shared = ctx.workspace_shared_skills_dir();
            if provider != Provider::Claude
                && shared.is_dir()
                && !is_symlink(&shared)
                && !dirs.contains(&shared)
            {
                dirs.push(shared);
            }
        }
        Scope::User => {
            if let Some(d) = ctx.user_skills_dir(provider)
                && d.is_dir()
                && !is_symlink(&d)
            {
                dirs.push(d);
            }
        }
    }

    let mut found = BTreeMap::new();
    for dir in dirs {
        let mut entries: Vec<_> = fs::read_dir(&dir)
            .map_err(|e| format!("Failed to read {}: {e}", dir.display()))?
            .filter_map(|e| e.ok().map(|d| d.path()))
            .collect();
        entries.sort();
        for child in entries {
            if !child.is_dir() || is_symlink(&child) || !child.join("SKILL.md").is_file() {
                continue;
            }
            let Some(name) = child.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            if !name_selected(name, only) {
                continue;
            }
            found.entry(name.to_string()).or_insert(child);
        }
    }
    Ok(found)
}

fn sync_skills(
    ctx: &RuntimeContext,
    req: &SyncRequest,
    actions: &mut Vec<SyncActionRecord>,
) -> Result<(), String> {
    let sources = resolve_source_skills(ctx, req.from, req.scope, &req.only_names)?;
    for (name, src_dir) in &sources {
        let src_hash = hash_directory(src_dir)?;
        for &dest_provider in &req.to {
            if dest_provider == req.from || dest_provider == Provider::T3 {
                continue;
            }
            let Some(dest_parent) = (match req.scope {
                Scope::Workspace => ctx.workspace_skills_dir(dest_provider),
                Scope::User => ctx.user_skills_dir(dest_provider),
            }) else {
                continue;
            };
            let dest_dir = dest_parent.join(name);
            if dest_dir == *src_dir {
                actions.push(SyncActionRecord {
                    kind: "skill".to_string(),
                    name: name.clone(),
                    from: req.from.as_str().to_string(),
                    to: dest_provider.as_str().to_string(),
                    outcome: "unchanged".to_string(),
                    target_path: dest_dir.display().to_string(),
                    detail: Some("Shared directory already visible to target".to_string()),
                });
                continue;
            }
            if dest_dir.is_dir() {
                let dst_hash = hash_directory(&dest_dir)?;
                if dst_hash == src_hash {
                    actions.push(SyncActionRecord {
                        kind: "skill".to_string(),
                        name: name.clone(),
                        from: req.from.as_str().to_string(),
                        to: dest_provider.as_str().to_string(),
                        outcome: "unchanged".to_string(),
                        target_path: dest_dir.display().to_string(),
                        detail: None,
                    });
                    continue;
                }
                if !req.overwrite {
                    actions.push(SyncActionRecord {
                        kind: "skill".to_string(),
                        name: name.clone(),
                        from: req.from.as_str().to_string(),
                        to: dest_provider.as_str().to_string(),
                        outcome: "conflict".to_string(),
                        target_path: dest_dir.display().to_string(),
                        detail: Some(
                            "Destination differs; re-run with --overwrite to replace".to_string(),
                        ),
                    });
                    continue;
                }
            }
            if !req.dry_run {
                copy_directory_replacing(src_dir, &dest_dir, &BTreeSet::new())?;
            }
            actions.push(SyncActionRecord {
                kind: "skill".to_string(),
                name: name.clone(),
                from: req.from.as_str().to_string(),
                to: dest_provider.as_str().to_string(),
                outcome: if req.dry_run { "would-sync" } else { "synced" }.to_string(),
                target_path: dest_dir.display().to_string(),
                detail: None,
            });
        }
    }
    Ok(())
}

fn sync_agents(
    ctx: &RuntimeContext,
    req: &SyncRequest,
    actions: &mut Vec<SyncActionRecord>,
) -> Result<(), String> {
    let src_dir = match req.scope {
        Scope::Workspace => ctx.workspace_agents_dir(req.from),
        Scope::User => ctx.user_agents_dir(req.from),
    };
    let Some(src_dir) = src_dir else {
        return Ok(());
    };
    if !src_dir.is_dir() || is_symlink(&src_dir) {
        return Ok(());
    }

    let mut agents: BTreeMap<String, SubagentSpec> = BTreeMap::new();
    let mut files: Vec<_> = fs::read_dir(&src_dir)
        .map_err(|e| format!("Failed to read {}: {e}", src_dir.display()))?
        .filter_map(|e| e.ok().map(|d| d.path()))
        .collect();
    files.sort();
    for file in files {
        if !file.is_file() || is_symlink(&file) {
            continue;
        }
        let Some(fname) = file.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        let logical = match req.from {
            Provider::Codex => match fname.strip_suffix(".toml") {
                Some(s) => s.to_string(),
                None => continue,
            },
            Provider::Vscode => match fname.strip_suffix(".agent.md") {
                Some(s) => s.to_string(),
                None => continue,
            },
            _ => match fname.strip_suffix(".md") {
                Some(s) => s.to_string(),
                None => continue,
            },
        };
        if !name_selected(&logical, &req.only_names) {
            continue;
        }
        let raw = fs::read_to_string(&file)
            .map_err(|e| format!("Failed to read {}: {e}", file.display()))?;
        let spec = if req.from == Provider::Codex {
            SubagentSpec::from_codex_toml(&logical, &raw)?
        } else {
            SubagentSpec::from_markdown(&logical, &raw)
        };
        agents.insert(logical, spec);
    }

    for (name, spec) in &agents {
        for &dest_provider in &req.to {
            if dest_provider == req.from || dest_provider == Provider::T3 {
                continue;
            }
            let Some(dest_dir) = (match req.scope {
                Scope::Workspace => ctx.workspace_agents_dir(dest_provider),
                Scope::User => ctx.user_agents_dir(dest_provider),
            }) else {
                continue;
            };
            let dest_file =
                dest_dir.join(RuntimeContext::provider_agent_filename(dest_provider, name));
            let rendered = spec.render_for_provider(dest_provider);
            if dest_file.is_file() {
                let existing = fs::read_to_string(&dest_file)
                    .map_err(|e| format!("Failed to read {}: {e}", dest_file.display()))?;
                if existing == rendered {
                    actions.push(SyncActionRecord {
                        kind: "agent".to_string(),
                        name: name.clone(),
                        from: req.from.as_str().to_string(),
                        to: dest_provider.as_str().to_string(),
                        outcome: "unchanged".to_string(),
                        target_path: dest_file.display().to_string(),
                        detail: None,
                    });
                    continue;
                }
                if !req.overwrite {
                    actions.push(SyncActionRecord {
                        kind: "agent".to_string(),
                        name: name.clone(),
                        from: req.from.as_str().to_string(),
                        to: dest_provider.as_str().to_string(),
                        outcome: "conflict".to_string(),
                        target_path: dest_file.display().to_string(),
                        detail: Some(
                            "Destination differs; re-run with --overwrite to replace".to_string(),
                        ),
                    });
                    continue;
                }
            }
            if !req.dry_run {
                ensure_safe_dir(&dest_dir)?;
                atomic_write_text(&dest_file, &rendered, 0o644)?;
            }
            actions.push(SyncActionRecord {
                kind: "agent".to_string(),
                name: name.clone(),
                from: req.from.as_str().to_string(),
                to: dest_provider.as_str().to_string(),
                outcome: if req.dry_run { "would-sync" } else { "synced" }.to_string(),
                target_path: dest_file.display().to_string(),
                detail: None,
            });
        }
    }
    Ok(())
}

fn sync_mcps(
    ctx: &RuntimeContext,
    req: &SyncRequest,
    actions: &mut Vec<SyncActionRecord>,
) -> Result<(), String> {
    let src_scope = if req.from == Provider::T3 {
        Scope::User
    } else {
        req.scope
    };
    let sources: BTreeMap<String, McpServerSpec> = read_provider_mcps(ctx, req.from, src_scope)?;
    for (name, spec) in &sources {
        if !name_selected(name, &req.only_names) {
            continue;
        }
        let src_fp = spec.canonical_fingerprint_json(&ctx.workspace_root);
        for &dest_provider in &req.to {
            if dest_provider == req.from {
                continue;
            }
            let dest_scope = if dest_provider == Provider::T3 {
                Scope::User
            } else {
                req.scope
            };
            let existing = read_provider_mcps(ctx, dest_provider, dest_scope)?;
            let target_path = match dest_scope {
                Scope::Workspace => ctx.workspace_mcp_path(dest_provider),
                Scope::User => ctx.user_mcp_path(dest_provider),
            }
            .map(|p| p.display().to_string())
            .unwrap_or_default();

            if let Some(dest_spec) = existing.get(name) {
                let dst_fp = dest_spec.canonical_fingerprint_json(&ctx.workspace_root);
                if dst_fp == src_fp {
                    actions.push(SyncActionRecord {
                        kind: "mcp".to_string(),
                        name: name.clone(),
                        from: req.from.as_str().to_string(),
                        to: dest_provider.as_str().to_string(),
                        outcome: "unchanged".to_string(),
                        target_path,
                        detail: None,
                    });
                    continue;
                }
                if !req.overwrite {
                    actions.push(SyncActionRecord {
                        kind: "mcp".to_string(),
                        name: name.clone(),
                        from: req.from.as_str().to_string(),
                        to: dest_provider.as_str().to_string(),
                        outcome: "conflict".to_string(),
                        target_path,
                        detail: Some(
                            "Destination MCP differs; re-run with --overwrite to replace"
                                .to_string(),
                        ),
                    });
                    continue;
                }
            }
            if !req.dry_run {
                upsert_provider_mcp(ctx, dest_provider, dest_scope, spec)?;
            }
            actions.push(SyncActionRecord {
                kind: "mcp".to_string(),
                name: name.clone(),
                from: req.from.as_str().to_string(),
                to: dest_provider.as_str().to_string(),
                outcome: if req.dry_run { "would-sync" } else { "synced" }.to_string(),
                target_path,
                detail: None,
            });
        }
    }
    Ok(())
}

pub fn format_sync_human(report: &SyncReport) -> String {
    let mut lines = Vec::new();
    lines.push(format!(
        "Sync ({}, dry_run={}): {} synced, {} unchanged, {} conflicts, {} skipped",
        report.scope,
        report.dry_run,
        report.synced,
        report.unchanged,
        report.conflicts,
        report.skipped
    ));
    for act in &report.actions {
        let extra = act
            .detail
            .as_deref()
            .map(|d| format!(" — {d}"))
            .unwrap_or_default();
        lines.push(format!(
            "  [{}] {} {} ({} -> {}) => {}{}",
            act.outcome, act.kind, act.name, act.from, act.to, act.target_path, extra
        ));
    }
    lines.join("\n")
}
