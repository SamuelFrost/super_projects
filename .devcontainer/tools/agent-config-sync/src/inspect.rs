use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use crate::formats::{RuleSpec, SubagentSpec, read_provider_mcps};
use crate::providers::{AssetKind, Provider, RuntimeContext, Scope};
use crate::user_install::{ManagedUserPackagesState, load_managed_state};
use crate::util::{hash_directory, is_symlink, sha256_hex};

pub const ANTIGRAVITY_RULE_BYTE_CAP: usize = 24_000;

#[derive(Debug, Clone, Serialize)]
pub struct ProviderPresence {
    pub provider: String,
    pub scope: String,
    pub path: String,
    pub fingerprint: String,
    pub bytes: Option<usize>,
    pub managed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct InspectedItem {
    pub kind: String,
    pub name: String,
    pub scope: String,
    pub status: String,
    pub providers_present: Vec<String>,
    pub providers_missing_enabled: Vec<String>,
    pub entries: Vec<ProviderPresence>,
}

#[derive(Debug, Clone, Serialize)]
pub struct InspectReport {
    pub workspace_root: String,
    pub enabled_providers: Vec<String>,
    pub items: Vec<InspectedItem>,
}

pub fn run_inspect(
    ctx: &RuntimeContext,
    scope_filter: Option<Scope>,
    kind_filter: Option<AssetKind>,
    provider_filter: Option<&BTreeSet<Provider>>,
    diff_only: bool,
) -> Result<InspectReport, String> {
    let managed = load_managed_state(ctx).unwrap_or_default();
    let scopes: Vec<Scope> = match scope_filter {
        Some(s) => vec![s],
        None => vec![Scope::Workspace, Scope::User],
    };
    let kinds: Vec<AssetKind> = match kind_filter {
        Some(k) => vec![k],
        None => AssetKind::ALL.to_vec(),
    };

    let mut items = Vec::new();
    for scope in scopes {
        for &kind in &kinds {
            let mut batch = match kind {
                AssetKind::Instruction => {
                    inspect_instructions(ctx, scope, &managed, provider_filter)?
                }
                AssetKind::Rule => inspect_rules(ctx, scope, &managed, provider_filter)?,
                AssetKind::Skill => inspect_skills(ctx, scope, &managed, provider_filter)?,
                AssetKind::Agent => inspect_agents(ctx, scope, &managed, provider_filter)?,
                AssetKind::Mcp => inspect_mcps(ctx, scope, &managed, provider_filter)?,
            };
            if diff_only {
                batch
                    .retain(|it| it.status != "synced" || !it.providers_missing_enabled.is_empty());
            }
            items.extend(batch);
        }
    }

    Ok(InspectReport {
        workspace_root: ctx.workspace_root.display().to_string(),
        enabled_providers: ctx
            .enabled_providers
            .iter()
            .map(|p| p.as_str().to_string())
            .collect(),
        items,
    })
}

fn provider_allowed(provider: Provider, filter: Option<&BTreeSet<Provider>>) -> bool {
    filter.is_none_or(|f| f.contains(&provider))
}

fn summarize_item(
    kind: AssetKind,
    name: String,
    scope: Scope,
    entries: Vec<ProviderPresence>,
    expected_providers: &BTreeSet<Provider>,
) -> InspectedItem {
    let present_set: BTreeSet<String> = entries.iter().map(|e| e.provider.clone()).collect();
    let fingerprints: BTreeSet<&str> = entries.iter().map(|e| e.fingerprint.as_str()).collect();
    let missing: Vec<String> = expected_providers
        .iter()
        .filter(|p| p.supports_kind(kind))
        .filter(|p| !present_set.contains(p.as_str()))
        .map(|p| p.as_str().to_string())
        .collect();

    let status = if entries.is_empty() {
        "absent"
    } else if fingerprints.len() > 1 {
        "diverged"
    } else if !missing.is_empty() {
        if present_set.len() == 1 {
            "exclusive"
        } else {
            "partial"
        }
    } else {
        "synced"
    };

    InspectedItem {
        kind: kind.as_str().to_string(),
        name,
        scope: match scope {
            Scope::Workspace => "workspace".to_string(),
            Scope::User => "user".to_string(),
        },
        status: status.to_string(),
        providers_present: present_set.into_iter().collect(),
        providers_missing_enabled: missing,
        entries,
    }
}

fn inspect_instructions(
    ctx: &RuntimeContext,
    scope: Scope,
    managed: &ManagedUserPackagesState,
    provider_filter: Option<&BTreeSet<Provider>>,
) -> Result<Vec<InspectedItem>, String> {
    let mut items = Vec::new();
    match scope {
        Scope::Workspace => {
            let mut entries = Vec::new();
            let shared_agents = ctx.workspace_shared_agents_md();
            if shared_agents.is_file() {
                let raw = fs::read_to_string(&shared_agents)
                    .map_err(|e| format!("Failed to read {}: {e}", shared_agents.display()))?;
                let bytes = raw.len();
                let warning = if bytes > ANTIGRAVITY_RULE_BYTE_CAP {
                    Some(format!(
                        "Exceeds Antigravity {ANTIGRAVITY_RULE_BYTE_CAP}-byte per-file cap ({bytes} bytes)"
                    ))
                } else {
                    None
                };
                entries.push(ProviderPresence {
                    provider: "shared".to_string(),
                    scope: "workspace".to_string(),
                    path: shared_agents.display().to_string(),
                    fingerprint: sha256_hex(raw.as_bytes()),
                    bytes: Some(bytes),
                    managed: false,
                    warning,
                });
            }
            for (provider, rel) in [
                (Provider::Claude, "CLAUDE.md"),
                (Provider::Antigravity, "GEMINI.md"),
                (Provider::Vscode, ".github/copilot-instructions.md"),
            ] {
                if !provider_allowed(provider, provider_filter) {
                    continue;
                }
                let path = ctx.workspace_root.join(rel);
                if path.is_file() {
                    let raw = fs::read_to_string(&path)
                        .map_err(|e| format!("Failed to read {}: {e}", path.display()))?;
                    let bytes = raw.len();
                    let warning = if provider == Provider::Antigravity
                        && bytes > ANTIGRAVITY_RULE_BYTE_CAP
                    {
                        Some(format!(
                            "Exceeds Antigravity {ANTIGRAVITY_RULE_BYTE_CAP}-byte per-file cap ({bytes} bytes)"
                        ))
                    } else {
                        None
                    };
                    entries.push(ProviderPresence {
                        provider: provider.as_str().to_string(),
                        scope: "workspace".to_string(),
                        path: path.display().to_string(),
                        fingerprint: sha256_hex(raw.as_bytes()),
                        bytes: Some(bytes),
                        managed: false,
                        warning,
                    });
                }
            }
            if !entries.is_empty() {
                let mut expected = BTreeSet::new();
                expected.insert(Provider::Antigravity);
                let fps: BTreeSet<&str> = entries.iter().map(|e| e.fingerprint.as_str()).collect();
                let status = if fps.len() > 1 { "diverged" } else { "synced" };
                let providers_present: Vec<String> =
                    entries.iter().map(|e| e.provider.clone()).collect();
                items.push(InspectedItem {
                    kind: AssetKind::Instruction.as_str().to_string(),
                    name: "root".to_string(),
                    scope: "workspace".to_string(),
                    status: status.to_string(),
                    providers_present,
                    providers_missing_enabled: Vec::new(),
                    entries,
                });
                let _ = expected;
            }
        }
        Scope::User => {
            let mut entries = Vec::new();
            for &provider in Provider::ALL.iter() {
                if !provider_allowed(provider, provider_filter) {
                    continue;
                }
                let Some(path) = ctx.user_instruction_file(provider) else {
                    continue;
                };
                if !path.is_file() {
                    continue;
                }
                let raw = fs::read_to_string(&path)
                    .map_err(|e| format!("Failed to read {}: {e}", path.display()))?;
                let is_managed = managed
                    .providers
                    .get(provider.as_str())
                    .is_some_and(|m| m.profile_installed);
                entries.push(ProviderPresence {
                    provider: provider.as_str().to_string(),
                    scope: "user".to_string(),
                    path: path.display().to_string(),
                    fingerprint: sha256_hex(raw.as_bytes()),
                    bytes: Some(raw.len()),
                    managed: is_managed,
                    warning: None,
                });
            }
            if !entries.is_empty() {
                items.push(summarize_item(
                    AssetKind::Instruction,
                    "user-profile".to_string(),
                    Scope::User,
                    entries,
                    &BTreeSet::new(),
                ));
            }
        }
    }
    Ok(items)
}

fn inspect_rules(
    ctx: &RuntimeContext,
    scope: Scope,
    managed: &ManagedUserPackagesState,
    provider_filter: Option<&BTreeSet<Provider>>,
) -> Result<Vec<InspectedItem>, String> {
    let mut by_name: BTreeMap<String, Vec<ProviderPresence>> = BTreeMap::new();
    let rule_providers = [
        Provider::Antigravity,
        Provider::Claude,
        Provider::Cursor,
        Provider::Grok,
        Provider::Vscode,
    ];
    for provider in rule_providers {
        if !provider_allowed(provider, provider_filter) {
            continue;
        }
        let dir = match scope {
            Scope::Workspace => ctx.workspace_rules_dir(provider),
            Scope::User => ctx.user_rules_dir(provider),
        };
        let Some(dir) = dir else {
            continue;
        };
        if !dir.is_dir() || is_symlink(&dir) {
            continue;
        }
        let mut files: Vec<_> = fs::read_dir(&dir)
            .map_err(|e| format!("Failed to read {}: {e}", dir.display()))?
            .filter_map(|e| e.ok().map(|d| d.path()))
            .collect();
        files.sort();
        for file in files {
            if !file.is_file() || is_symlink(&file) {
                continue;
            }
            let Some(fname) = file.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let logical = if provider == Provider::Vscode {
                match fname.strip_suffix(".instructions.md") {
                    Some(stem) => stem.to_string(),
                    None => continue,
                }
            } else if let Some(stem) = fname.strip_suffix(".mdc") {
                stem.to_string()
            } else if let Some(stem) = fname.strip_suffix(".md") {
                stem.to_string()
            } else {
                continue;
            };
            let raw = fs::read_to_string(&file)
                .map_err(|e| format!("Failed to read {}: {e}", file.display()))?;
            let spec = RuleSpec::from_markdown(&logical, &raw);
            let fp_payload = serde_json::to_vec(&spec).unwrap_or_default();
            let is_managed = scope == Scope::User
                && managed
                    .providers
                    .get(provider.as_str())
                    .is_some_and(|m| m.rules.contains(&logical));
            by_name.entry(logical).or_default().push(ProviderPresence {
                provider: provider.as_str().to_string(),
                scope: match scope {
                    Scope::Workspace => "workspace".to_string(),
                    Scope::User => "user".to_string(),
                },
                path: file.display().to_string(),
                fingerprint: sha256_hex(&fp_payload),
                bytes: Some(raw.len()),
                managed: is_managed,
                warning: None,
            });
        }
    }

    let expected: BTreeSet<Provider> = ctx
        .enabled_providers
        .iter()
        .copied()
        .filter(|p| rule_providers.contains(p))
        .collect();
    Ok(by_name
        .into_iter()
        .map(|(name, entries)| summarize_item(AssetKind::Rule, name, scope, entries, &expected))
        .collect())
}

fn inspect_skills(
    ctx: &RuntimeContext,
    scope: Scope,
    managed: &ManagedUserPackagesState,
    provider_filter: Option<&BTreeSet<Provider>>,
) -> Result<Vec<InspectedItem>, String> {
    let mut by_name: BTreeMap<String, Vec<ProviderPresence>> = BTreeMap::new();
    match scope {
        Scope::Workspace => {
            // Shared `.agents/skills/` is read natively by Antigravity, Codex, Cursor, Grok, Gemini, and VS Code (not Claude Code).
            let shared_dir = ctx.workspace_shared_skills_dir();
            if shared_dir.is_dir() && !is_symlink(&shared_dir) {
                for (name, path, fp) in scan_skills_dir(&shared_dir)? {
                    for shared_reader in [
                        Provider::Antigravity,
                        Provider::Codex,
                        Provider::Cursor,
                        Provider::Grok,
                        Provider::Gemini,
                        Provider::Vscode,
                    ] {
                        if !provider_allowed(shared_reader, provider_filter) {
                            continue;
                        }
                        if !ctx.enabled_providers.is_empty()
                            && !ctx.enabled_providers.contains(&shared_reader)
                        {
                            continue;
                        }
                        by_name
                            .entry(name.clone())
                            .or_default()
                            .push(ProviderPresence {
                                provider: shared_reader.as_str().to_string(),
                                scope: "workspace".to_string(),
                                path: path.display().to_string(),
                                fingerprint: fp.clone(),
                                bytes: None,
                                managed: false,
                                warning: None,
                            });
                    }
                }
            }
            // Provider-specific workspace skill directories.
            for provider in [
                Provider::Claude,
                Provider::Cursor,
                Provider::Grok,
                Provider::Gemini,
                Provider::Vscode,
            ] {
                if !provider_allowed(provider, provider_filter) {
                    continue;
                }
                let Some(dir) = ctx.workspace_skills_dir(provider) else {
                    continue;
                };
                if !dir.is_dir() || is_symlink(&dir) {
                    continue;
                }
                for (name, path, fp) in scan_skills_dir(&dir)? {
                    let list = by_name.entry(name).or_default();
                    // Provider-specific directory overrides shared `.agents/skills/` for that provider.
                    list.retain(|e| e.provider != provider.as_str());
                    list.push(ProviderPresence {
                        provider: provider.as_str().to_string(),
                        scope: "workspace".to_string(),
                        path: path.display().to_string(),
                        fingerprint: fp,
                        bytes: None,
                        managed: false,
                        warning: None,
                    });
                }
            }
        }
        Scope::User => {
            for &provider in Provider::ALL.iter() {
                if !provider_allowed(provider, provider_filter) {
                    continue;
                }
                let Some(dir) = ctx.user_skills_dir(provider) else {
                    continue;
                };
                if !dir.is_dir() || is_symlink(&dir) {
                    continue;
                }
                for (name, path, fp) in scan_skills_dir(&dir)? {
                    let is_managed = managed
                        .providers
                        .get(provider.as_str())
                        .is_some_and(|m| m.skills.contains(&name));
                    by_name.entry(name).or_default().push(ProviderPresence {
                        provider: provider.as_str().to_string(),
                        scope: "user".to_string(),
                        path: path.display().to_string(),
                        fingerprint: fp,
                        bytes: None,
                        managed: is_managed,
                        warning: None,
                    });
                }
            }
        }
    }

    let expected: BTreeSet<Provider> = ctx
        .enabled_providers
        .iter()
        .copied()
        .filter(|p| p.supports_kind(AssetKind::Skill))
        .collect();
    Ok(by_name
        .into_iter()
        .map(|(name, entries)| summarize_item(AssetKind::Skill, name, scope, entries, &expected))
        .collect())
}

fn scan_skills_dir(dir: &Path) -> Result<Vec<(String, std::path::PathBuf, String)>, String> {
    let mut out = Vec::new();
    let mut entries: Vec<_> = fs::read_dir(dir)
        .map_err(|e| format!("Failed to read {}: {e}", dir.display()))?
        .filter_map(|e| e.ok().map(|d| d.path()))
        .collect();
    entries.sort();
    for child in entries {
        if !child.is_dir() || is_symlink(&child) {
            continue;
        }
        if !child.join("SKILL.md").is_file() {
            continue;
        }
        let Some(name) = child.file_name().and_then(|s| s.to_str()) else {
            continue;
        };
        let fp = hash_directory(&child)?;
        out.push((name.to_string(), child, fp));
    }
    Ok(out)
}

fn inspect_agents(
    ctx: &RuntimeContext,
    scope: Scope,
    managed: &ManagedUserPackagesState,
    provider_filter: Option<&BTreeSet<Provider>>,
) -> Result<Vec<InspectedItem>, String> {
    let mut by_name: BTreeMap<String, Vec<ProviderPresence>> = BTreeMap::new();
    for &provider in Provider::ALL.iter() {
        if !provider.supports_kind(AssetKind::Agent) || !provider_allowed(provider, provider_filter)
        {
            continue;
        }
        let dir = match scope {
            Scope::Workspace => ctx.workspace_agents_dir(provider),
            Scope::User => ctx.user_agents_dir(provider),
        };
        let Some(dir) = dir else {
            continue;
        };
        if !dir.is_dir() || is_symlink(&dir) {
            continue;
        }
        let mut files: Vec<_> = fs::read_dir(&dir)
            .map_err(|e| format!("Failed to read {}: {e}", dir.display()))?
            .filter_map(|e| e.ok().map(|d| d.path()))
            .collect();
        files.sort();
        for file in files {
            if !file.is_file() || is_symlink(&file) {
                continue;
            }
            let Some(fname) = file.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            let logical = match provider {
                Provider::Codex => match fname.strip_suffix(".toml") {
                    Some(stem) => stem.to_string(),
                    None => continue,
                },
                Provider::Vscode => match fname.strip_suffix(".agent.md") {
                    Some(stem) => stem.to_string(),
                    None => continue,
                },
                _ => match fname.strip_suffix(".md") {
                    Some(stem) => stem.to_string(),
                    None => continue,
                },
            };
            let raw = fs::read_to_string(&file)
                .map_err(|e| format!("Failed to read {}: {e}", file.display()))?;
            let spec = if provider == Provider::Codex {
                SubagentSpec::from_codex_toml(&logical, &raw)?
            } else {
                SubagentSpec::from_markdown(&logical, &raw)
            };
            // Fingerprint by normalized body + description + readonly so format-only differences
            // (Antigravity tool names vs Codex TOML vs Claude Markdown) compare cleanly.
            let fp_input = format!(
                "{}\0{}\0{}",
                spec.description.as_deref().unwrap_or(""),
                spec.readonly,
                spec.body.trim()
            );
            let is_managed = scope == Scope::User
                && managed
                    .providers
                    .get(provider.as_str())
                    .is_some_and(|m| m.agents.contains(&logical));
            by_name.entry(logical).or_default().push(ProviderPresence {
                provider: provider.as_str().to_string(),
                scope: match scope {
                    Scope::Workspace => "workspace".to_string(),
                    Scope::User => "user".to_string(),
                },
                path: file.display().to_string(),
                fingerprint: sha256_hex(fp_input.as_bytes()),
                bytes: Some(raw.len()),
                managed: is_managed,
                warning: None,
            });
        }
    }

    let expected: BTreeSet<Provider> = ctx
        .enabled_providers
        .iter()
        .copied()
        .filter(|p| p.supports_kind(AssetKind::Agent))
        .collect();
    Ok(by_name
        .into_iter()
        .map(|(name, entries)| summarize_item(AssetKind::Agent, name, scope, entries, &expected))
        .collect())
}

fn inspect_mcps(
    ctx: &RuntimeContext,
    scope: Scope,
    managed: &ManagedUserPackagesState,
    provider_filter: Option<&BTreeSet<Provider>>,
) -> Result<Vec<InspectedItem>, String> {
    let mut by_name: BTreeMap<String, Vec<ProviderPresence>> = BTreeMap::new();
    for &provider in Provider::ALL.iter() {
        if !provider_allowed(provider, provider_filter) {
            continue;
        }
        if scope == Scope::Workspace && provider == Provider::T3 {
            continue;
        }
        let specs = read_provider_mcps(ctx, provider, scope)?;
        let path_str = match scope {
            Scope::Workspace => ctx.workspace_mcp_path(provider),
            Scope::User => ctx.user_mcp_path(provider),
        }
        .map(|p| p.display().to_string())
        .unwrap_or_default();

        for (name, spec) in specs {
            let fp_val = spec.canonical_fingerprint_json(&ctx.workspace_root);
            let fp_bytes = serde_json::to_vec(&fp_val).unwrap_or_default();
            let is_managed = scope == Scope::User
                && managed
                    .providers
                    .get(provider.as_str())
                    .is_some_and(|m| m.mcp_servers.contains(&name));
            by_name.entry(name).or_default().push(ProviderPresence {
                provider: provider.as_str().to_string(),
                scope: match scope {
                    Scope::Workspace => "workspace".to_string(),
                    Scope::User => "user".to_string(),
                },
                path: path_str.clone(),
                fingerprint: sha256_hex(&fp_bytes),
                bytes: None,
                managed: is_managed,
                warning: None,
            });
        }
    }

    let expected: BTreeSet<Provider> = ctx
        .enabled_providers
        .iter()
        .copied()
        .filter(|p| scope == Scope::User || *p != Provider::T3)
        .collect();
    Ok(by_name
        .into_iter()
        .map(|(name, entries)| summarize_item(AssetKind::Mcp, name, scope, entries, &expected))
        .collect())
}

pub fn format_inspect_human(report: &InspectReport) -> String {
    let mut lines = Vec::new();
    lines.push(format!("Workspace: {}", report.workspace_root));
    lines.push(format!(
        "Enabled providers: {}",
        if report.enabled_providers.is_empty() {
            "(none)".to_string()
        } else {
            report.enabled_providers.join(", ")
        }
    ));
    if report.items.is_empty() {
        lines.push("No matching configuration items found.".to_string());
        return lines.join("\n");
    }
    lines.push(String::new());
    for item in &report.items {
        let missing = if item.providers_missing_enabled.is_empty() {
            String::new()
        } else {
            format!(" | missing: {}", item.providers_missing_enabled.join(", "))
        };
        lines.push(format!(
            "[{}] {} {} ({}) — present: {}{}",
            item.scope,
            item.kind,
            item.name,
            item.status,
            item.providers_present.join(", "),
            missing
        ));
        for entry in &item.entries {
            if let Some(ref warn) = entry.warning {
                lines.push(format!("    WARNING ({}): {warn}", entry.provider));
            }
        }
    }
    lines.join("\n")
}
