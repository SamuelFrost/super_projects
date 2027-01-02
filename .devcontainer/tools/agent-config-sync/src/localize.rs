use serde::Serialize;
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

use crate::formats::{
    McpServerSpec, RuleSpec, SubagentSpec, read_provider_mcps, remove_provider_mcp,
    upsert_provider_mcp,
};
use crate::packages::{
    EntryOptions, PackageRef, discover_packages, parse_target_config_file,
    write_target_config_override,
};
use crate::providers::{AssetKind, Provider, RuntimeContext, Scope};
use crate::user_install::run_install_packages;
use crate::util::{
    atomic_write_json, atomic_write_text, copy_directory_replacing, ensure_safe_dir,
    is_valid_package_name, remove_path_if_exists, sanitize_package_name,
    validate_safe_relative_name,
};

#[derive(Debug, Clone)]
pub struct LocalizeRequest {
    pub kind: AssetKind,
    pub name: String,
    pub from: Option<Provider>,
    pub providers: Option<BTreeSet<Provider>>,
    pub package_name: Option<String>,
    pub keep_workspace: bool,
    pub dry_run: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct LocalizeReport {
    pub action: String,
    pub kind: String,
    pub name: String,
    pub source_provider: String,
    pub source_path: String,
    pub package_id: String,
    pub package_dir: String,
    pub override_file: String,
    pub target_providers: Vec<String>,
    pub removed_workspace_paths: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct PromoteRequest {
    pub package_id: Option<String>,
    pub kind: Option<AssetKind>,
    pub name: Option<String>,
    pub to: Vec<Provider>,
    pub keep_local: bool,
    pub dry_run: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct PromoteReport {
    pub action: String,
    pub package_id: String,
    pub kind: String,
    pub name: String,
    pub written_workspace_paths: Vec<String>,
    pub removed_local_package: bool,
}

fn kind_to_category(kind: AssetKind) -> &'static str {
    match kind {
        AssetKind::Instruction => "agent_profiles",
        AssetKind::Rule => "rules",
        AssetKind::Skill => "skills",
        AssetKind::Agent => "agents",
        AssetKind::Mcp => "mcps",
    }
}

pub fn run_localize(ctx: &RuntimeContext, req: &LocalizeRequest) -> Result<LocalizeReport, String> {
    if req.kind != AssetKind::Instruction {
        validate_safe_relative_name(&req.name, req.kind.as_str())?;
    }

    let category = kind_to_category(req.kind);
    let pkg_name = match &req.package_name {
        Some(explicit) => {
            if !is_valid_package_name(explicit) {
                return Err(format!(
                    "Invalid package name {explicit:?} (must be lowercase snake_case starting with a letter)"
                ));
            }
            explicit.clone()
        }
        None => format!("local_{}", sanitize_package_name(&req.name)),
    };
    let pkg_id = format!("{category}/{pkg_name}");
    let pkg_dir = ctx.packages_source_root().join(category).join(&pkg_name);

    let (source_provider, source_path, workspace_paths_to_remove, autoload_opt) =
        localize_stage_asset(ctx, req, &pkg_dir)?;

    let effective_target_providers: Vec<String> = match &req.providers {
        Some(set) => set.iter().map(|p| p.as_str().to_string()).collect(),
        None => ctx
            .enabled_providers
            .iter()
            .filter(|p| p.supports_kind(req.kind))
            .map(|p| p.as_str().to_string())
            .collect(),
    };

    if req.dry_run {
        return Ok(LocalizeReport {
            action: "dry-run".to_string(),
            kind: req.kind.as_str().to_string(),
            name: req.name.clone(),
            source_provider: source_provider.as_str().to_string(),
            source_path: source_path.display().to_string(),
            package_id: pkg_id,
            package_dir: pkg_dir.display().to_string(),
            override_file: ctx.target_package_override_path().display().to_string(),
            target_providers: effective_target_providers,
            removed_workspace_paths: if req.keep_workspace {
                Vec::new()
            } else {
                workspace_paths_to_remove
                    .iter()
                    .map(|p| p.display().to_string())
                    .collect()
            },
        });
    }

    // Update target_package.config.override.yaml, seeding from base target_package.config.yaml
    // when override has no `target_package:` block yet so defaults stay active.
    let override_path = ctx.target_package_override_path();
    let mut override_refs = parse_target_config_file(&override_path)?
        .target_package
        .unwrap_or_else(|| {
            parse_target_config_file(&ctx.target_package_config_path())
                .ok()
                .and_then(|c| c.target_package)
                .unwrap_or_default()
        });

    let new_ref = PackageRef {
        category: category.to_string(),
        name: pkg_name.clone(),
        options: EntryOptions {
            autoload: autoload_opt,
            namespace: None,
            include: None,
            disable_model_invocation: None,
            providers: req.providers.clone(),
        },
    };
    if let Some(existing) = override_refs.iter_mut().find(|r| r.id() == pkg_id) {
        *existing = new_ref;
    } else {
        override_refs.push(new_ref);
    }
    write_target_config_override(&override_path, &override_refs, None)?;

    // Install into user-global provider directories immediately so the localized item stays active.
    run_install_packages(ctx, false)?;

    // Remove the workspace copy/entry so `git status` / `git diff` clears.
    let mut removed_paths = Vec::new();
    if !req.keep_workspace {
        if req.kind == AssetKind::Mcp {
            let targets: Vec<Provider> = match req.from {
                Some(p) => vec![p],
                None => vec![source_provider],
            };
            for prov in targets {
                if remove_provider_mcp(ctx, prov, Scope::Workspace, &req.name)?
                    && let Some(p) = ctx.workspace_mcp_path(prov)
                {
                    removed_paths.push(p.display().to_string());
                }
            }
        } else {
            for p in &workspace_paths_to_remove {
                remove_path_if_exists(p)?;
                removed_paths.push(p.display().to_string());
            }
        }
    }

    Ok(LocalizeReport {
        action: "localized".to_string(),
        kind: req.kind.as_str().to_string(),
        name: req.name.clone(),
        source_provider: source_provider.as_str().to_string(),
        source_path: source_path.display().to_string(),
        package_id: pkg_id,
        package_dir: pkg_dir.display().to_string(),
        override_file: override_path.display().to_string(),
        target_providers: effective_target_providers,
        removed_workspace_paths: removed_paths,
    })
}

fn localize_stage_asset(
    ctx: &RuntimeContext,
    req: &LocalizeRequest,
    pkg_dir: &std::path::Path,
) -> Result<(Provider, PathBuf, Vec<PathBuf>, Option<bool>), String> {
    match req.kind {
        AssetKind::Skill => {
            let (prov, src_dir) = find_workspace_skill(ctx, &req.name, req.from)?;
            if !req.dry_run {
                ensure_safe_dir(pkg_dir)?;
                let dest_skill_dir = pkg_dir.join("skills").join(&req.name);
                copy_directory_replacing(&src_dir, &dest_skill_dir, &BTreeSet::new())?;
                let manifest = format!(
                    "description: Localized skill '{}'\nnamespace: none\nskills:\n  - {}\n",
                    req.name, req.name
                );
                atomic_write_text(&pkg_dir.join("package.yaml"), &manifest, 0o644)?;
            }
            Ok((prov, src_dir.clone(), vec![src_dir], None))
        }
        AssetKind::Rule => {
            let (prov, src_file) = find_workspace_rule(ctx, &req.name, req.from)?;
            let raw = fs::read_to_string(&src_file)
                .map_err(|e| format!("Failed to read {}: {e}", src_file.display()))?;
            let spec = RuleSpec::from_markdown(&req.name, &raw);
            if !req.dry_run {
                ensure_safe_dir(pkg_dir)?;
                let canonical_md = spec.render_for_provider(Provider::Antigravity);
                atomic_write_text(
                    &pkg_dir.join("rules").join(format!("{}.md", req.name)),
                    &canonical_md,
                    0o644,
                )?;
                let manifest = format!(
                    "description: Localized rule '{}'\nnamespace: none\nrules:\n  - {}\n",
                    req.name, req.name
                );
                atomic_write_text(&pkg_dir.join("package.yaml"), &manifest, 0o644)?;
            }
            Ok((prov, src_file.clone(), vec![src_file], None))
        }
        AssetKind::Agent => {
            let (prov, src_file) = find_workspace_agent(ctx, &req.name, req.from)?;
            let raw = fs::read_to_string(&src_file)
                .map_err(|e| format!("Failed to read {}: {e}", src_file.display()))?;
            let spec = if prov == Provider::Codex {
                SubagentSpec::from_codex_toml(&req.name, &raw)?
            } else {
                SubagentSpec::from_markdown(&req.name, &raw)
            };
            if !req.dry_run {
                ensure_safe_dir(pkg_dir)?;
                atomic_write_text(
                    &pkg_dir.join("agents").join(format!("{}.md", req.name)),
                    &spec.raw_markdown,
                    0o644,
                )?;
                let manifest = format!(
                    "description: Localized subagent '{}'\nnamespace: none\nagents:\n  - {}\n",
                    req.name, req.name
                );
                atomic_write_text(&pkg_dir.join("package.yaml"), &manifest, 0o644)?;
            }
            Ok((prov, src_file.clone(), vec![src_file], None))
        }
        AssetKind::Mcp => {
            let (prov, spec, src_path) = find_workspace_mcp(ctx, &req.name, req.from)?;
            if !req.dry_run {
                ensure_safe_dir(pkg_dir)?;
                let mut servers = Map::new();
                servers.insert(spec.name.clone(), spec.to_package_json());
                let payload = json!({ "mcpServers": Value::Object(servers) });
                atomic_write_json(&pkg_dir.join("mcp.json"), &payload, 0o644)?;
                let manifest = format!(
                    "description: Localized MCP server '{}'\nautoload: {}\n",
                    spec.name,
                    if spec.autoload { "true" } else { "false" }
                );
                atomic_write_text(&pkg_dir.join("package.yaml"), &manifest, 0o644)?;
            }
            Ok((prov, src_path.clone(), vec![src_path], Some(spec.autoload)))
        }
        AssetKind::Instruction => {
            let (prov, src_file) = find_workspace_instruction(ctx, &req.name, req.from)?;
            let raw = fs::read_to_string(&src_file)
                .map_err(|e| format!("Failed to read {}: {e}", src_file.display()))?;
            if !req.dry_run {
                ensure_safe_dir(pkg_dir)?;
                atomic_write_text(&pkg_dir.join("agents.md"), &raw, 0o644)?;
                let manifest = format!(
                    "description: Localized user-global instruction profile from '{}'\n",
                    src_file
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or(&req.name)
                );
                atomic_write_text(&pkg_dir.join("package.yaml"), &manifest, 0o644)?;
            }
            Ok((prov, src_file.clone(), vec![src_file], None))
        }
    }
}

fn find_workspace_skill(
    ctx: &RuntimeContext,
    name: &str,
    from: Option<Provider>,
) -> Result<(Provider, PathBuf), String> {
    let candidates: Vec<Provider> = match from {
        Some(p) => vec![p],
        None => vec![
            Provider::Antigravity,
            Provider::Claude,
            Provider::Cursor,
            Provider::Grok,
            Provider::Gemini,
            Provider::Vscode,
            Provider::Codex,
        ],
    };
    for prov in candidates {
        if let Some(dir) = ctx.workspace_skills_dir(prov) {
            let skill_dir = dir.join(name);
            if skill_dir.join("SKILL.md").is_file() {
                return Ok((prov, skill_dir));
            }
        }
    }
    Err(format!(
        "Workspace skill '{name}' not found{}",
        from.map(|p| format!(" under provider '{p}'"))
            .unwrap_or_default()
    ))
}

fn find_workspace_rule(
    ctx: &RuntimeContext,
    name: &str,
    from: Option<Provider>,
) -> Result<(Provider, PathBuf), String> {
    let candidates: Vec<Provider> = match from {
        Some(p) => vec![p],
        None => vec![
            Provider::Antigravity,
            Provider::Claude,
            Provider::Cursor,
            Provider::Grok,
            Provider::Vscode,
        ],
    };
    for prov in candidates {
        if let Some(dir) = ctx.workspace_rules_dir(prov) {
            let file = dir.join(RuntimeContext::provider_rule_filename(prov, name));
            if file.is_file() {
                return Ok((prov, file));
            }
        }
    }
    Err(format!(
        "Workspace rule '{name}' not found{}",
        from.map(|p| format!(" under provider '{p}'"))
            .unwrap_or_default()
    ))
}

fn find_workspace_agent(
    ctx: &RuntimeContext,
    name: &str,
    from: Option<Provider>,
) -> Result<(Provider, PathBuf), String> {
    let candidates: Vec<Provider> = match from {
        Some(p) => vec![p],
        None => vec![
            Provider::Antigravity,
            Provider::Claude,
            Provider::Cursor,
            Provider::Grok,
            Provider::Codex,
            Provider::Gemini,
            Provider::Vscode,
        ],
    };
    for prov in candidates {
        if let Some(dir) = ctx.workspace_agents_dir(prov) {
            let file = dir.join(RuntimeContext::provider_agent_filename(prov, name));
            if file.is_file() {
                return Ok((prov, file));
            }
        }
    }
    Err(format!(
        "Workspace subagent '{name}' not found{}",
        from.map(|p| format!(" under provider '{p}'"))
            .unwrap_or_default()
    ))
}

fn find_workspace_mcp(
    ctx: &RuntimeContext,
    name: &str,
    from: Option<Provider>,
) -> Result<(Provider, McpServerSpec, PathBuf), String> {
    let candidates: Vec<Provider> = match from {
        Some(p) => vec![p],
        None => vec![
            Provider::Claude,
            Provider::Cursor,
            Provider::Codex,
            Provider::Gemini,
            Provider::Vscode,
            Provider::Antigravity,
            Provider::Grok,
        ],
    };
    for prov in candidates {
        let mcps = read_provider_mcps(ctx, prov, Scope::Workspace)?;
        if let Some(spec) = mcps.get(name) {
            let path = ctx
                .workspace_mcp_path(prov)
                .unwrap_or_else(|| ctx.workspace_root.clone());
            return Ok((prov, spec.clone(), path));
        }
    }
    Err(format!(
        "Workspace MCP server '{name}' not found{}",
        from.map(|p| format!(" under provider '{p}'"))
            .unwrap_or_default()
    ))
}

fn find_workspace_instruction(
    ctx: &RuntimeContext,
    name: &str,
    from: Option<Provider>,
) -> Result<(Provider, PathBuf), String> {
    if let Some(prov) = from
        && let Some(path) = ctx.workspace_instruction_file(prov)
        && path.is_file()
    {
        return Ok((prov, path));
    }
    let direct = ctx.workspace_root.join(name);
    if direct.is_file() {
        let prov = match name {
            "CLAUDE.md" => Provider::Claude,
            "GEMINI.md" => Provider::Antigravity,
            ".github/copilot-instructions.md" => Provider::Vscode,
            _ => Provider::Antigravity,
        };
        return Ok((prov, direct));
    }
    Err(format!(
        "Workspace instruction file '{name}' not found (pass a filename like CLAUDE.md, GEMINI.md, or --from <provider>)"
    ))
}

pub fn run_promote(ctx: &RuntimeContext, req: &PromoteRequest) -> Result<PromoteReport, String> {
    let pkg_id = if let Some(ref explicit) = req.package_id {
        explicit.clone()
    } else if let (Some(kind), Some(name)) = (req.kind, req.name.as_deref()) {
        format!(
            "{}/local_{}",
            kind_to_category(kind),
            sanitize_package_name(name)
        )
    } else {
        return Err(
            "promote requires --package <category>/<name> or both --kind and --name".to_string(),
        );
    };

    let (packages, _) = discover_packages(&ctx.packages_source_root())?;
    let pkg = packages
        .get(&pkg_id)
        .ok_or_else(|| format!("Package '{pkg_id}' not found under packages/"))?
        .clone();

    let target_providers: Vec<Provider> = if req.to.is_empty() {
        ctx.enabled_providers
            .iter()
            .copied()
            .filter(|p| *p != Provider::T3)
            .collect()
    } else {
        req.to.clone()
    };

    let mut written_paths = Vec::new();
    let (promoted_kind, promoted_name) = match pkg.category.as_str() {
        "skills" => {
            let skills_dir = pkg.dir.join("skills");
            let skill_name = pkg
                .skills
                .first()
                .cloned()
                .or_else(|| {
                    fs::read_dir(&skills_dir)
                        .ok()?
                        .filter_map(|e| e.ok().map(|d| d.path()))
                        .find(|p| p.join("SKILL.md").is_file())
                        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
                })
                .ok_or_else(|| format!("No skill found in package '{pkg_id}'"))?;
            let src_dir = if skills_dir.join(&skill_name).join("SKILL.md").is_file() {
                skills_dir.join(&skill_name)
            } else {
                pkg.dir.clone()
            };
            let mut seen_dest = BTreeSet::new();
            for prov in &target_providers {
                if let Some(dest_parent) = ctx.workspace_skills_dir(*prov) {
                    let dest_dir = dest_parent.join(&skill_name);
                    if seen_dest.insert(dest_dir.clone()) {
                        if !req.dry_run {
                            copy_directory_replacing(&src_dir, &dest_dir, &BTreeSet::new())?;
                        }
                        written_paths.push(dest_dir.display().to_string());
                    }
                }
            }
            ("skill".to_string(), skill_name)
        }
        "rules" => {
            let rules_dir = pkg.dir.join("rules");
            let rule_name = pkg
                .rules
                .first()
                .cloned()
                .or_else(|| {
                    fs::read_dir(&rules_dir)
                        .ok()?
                        .filter_map(|e| e.ok().map(|d| d.path()))
                        .find(|p| p.is_file())
                        .and_then(|p| p.file_stem().map(|n| n.to_string_lossy().into_owned()))
                })
                .ok_or_else(|| format!("No rule found in package '{pkg_id}'"))?;
            let src_file = rules_dir.join(format!("{rule_name}.md"));
            let raw = fs::read_to_string(&src_file)
                .map_err(|e| format!("Failed to read {}: {e}", src_file.display()))?;
            let spec = RuleSpec::from_markdown(&rule_name, &raw);
            for prov in &target_providers {
                if let Some(dest_dir) = ctx.workspace_rules_dir(*prov) {
                    let dest_file =
                        dest_dir.join(RuntimeContext::provider_rule_filename(*prov, &rule_name));
                    if !req.dry_run {
                        ensure_safe_dir(&dest_dir)?;
                        atomic_write_text(&dest_file, &spec.render_for_provider(*prov), 0o644)?;
                    }
                    written_paths.push(dest_file.display().to_string());
                }
            }
            ("rule".to_string(), rule_name)
        }
        "agents" => {
            let agents_dir = pkg.dir.join("agents");
            let agent_name = pkg
                .agents
                .first()
                .cloned()
                .or_else(|| {
                    fs::read_dir(&agents_dir)
                        .ok()?
                        .filter_map(|e| e.ok().map(|d| d.path()))
                        .find(|p| p.is_file())
                        .and_then(|p| p.file_stem().map(|n| n.to_string_lossy().into_owned()))
                })
                .ok_or_else(|| format!("No subagent found in package '{pkg_id}'"))?;
            let src_file = agents_dir.join(format!("{agent_name}.md"));
            let raw = fs::read_to_string(&src_file)
                .map_err(|e| format!("Failed to read {}: {e}", src_file.display()))?;
            let spec = SubagentSpec::from_markdown(&agent_name, &raw);
            for prov in &target_providers {
                if let Some(dest_dir) = ctx.workspace_agents_dir(*prov) {
                    let dest_file =
                        dest_dir.join(RuntimeContext::provider_agent_filename(*prov, &agent_name));
                    if !req.dry_run {
                        ensure_safe_dir(&dest_dir)?;
                        atomic_write_text(&dest_file, &spec.render_for_provider(*prov), 0o644)?;
                    }
                    written_paths.push(dest_file.display().to_string());
                }
            }
            ("agent".to_string(), agent_name)
        }
        "mcps" => {
            let mcp_file = pkg.dir.join("mcp.json");
            let root = crate::util::load_json_object_if_present(&mcp_file)?
                .ok_or_else(|| format!("Missing {}", mcp_file.display()))?;
            let servers = root
                .get("mcpServers")
                .and_then(Value::as_object)
                .ok_or_else(|| format!("Missing mcpServers in {}", mcp_file.display()))?;
            let (srv_name, srv_val) = servers
                .iter()
                .next()
                .ok_or_else(|| format!("No MCP servers defined in {}", mcp_file.display()))?;
            let spec = McpServerSpec::from_json_entry(
                srv_name,
                srv_val.as_object().ok_or("Invalid MCP entry")?,
                pkg.autoload,
            )?;
            for prov in &target_providers {
                let scope = if *prov == Provider::T3 {
                    Scope::User
                } else {
                    Scope::Workspace
                };
                if !req.dry_run {
                    let paths = upsert_provider_mcp(ctx, *prov, scope, &spec)?;
                    written_paths.extend(paths);
                } else if let Some(p) = ctx.workspace_mcp_path(*prov) {
                    written_paths.push(p.display().to_string());
                }
            }
            ("mcp".to_string(), srv_name.clone())
        }
        "agent_profiles" => {
            let src_file = pkg.dir.join("agents.md");
            let raw = fs::read_to_string(&src_file)
                .map_err(|e| format!("Failed to read {}: {e}", src_file.display()))?;
            let mut seen = BTreeSet::new();
            for prov in &target_providers {
                if let Some(dest) = ctx.workspace_instruction_file(*prov)
                    && seen.insert(dest.clone())
                {
                    if !req.dry_run {
                        atomic_write_text(&dest, &raw, 0o644)?;
                    }
                    written_paths.push(dest.display().to_string());
                }
            }
            ("instruction".to_string(), pkg.name.clone())
        }
        other => {
            return Err(format!(
                "Cannot promote composite category '{other}'; promote individual skills, rules, agents, mcps, or agent_profiles packages"
            ));
        }
    };

    let mut removed_local = false;
    if !req.dry_run && !req.keep_local {
        let override_path = ctx.target_package_override_path();
        if let Some(mut refs) = parse_target_config_file(&override_path)?.target_package {
            let before = refs.len();
            refs.retain(|r| r.id() != pkg_id);
            if refs.len() != before {
                write_target_config_override(&override_path, &refs, None)?;
            }
        }
        run_install_packages(ctx, false)?;
        remove_path_if_exists(&pkg.dir)?;
        removed_local = true;
    }

    Ok(PromoteReport {
        action: if req.dry_run { "dry-run" } else { "promoted" }.to_string(),
        package_id: pkg_id,
        kind: promoted_kind,
        name: promoted_name,
        written_workspace_paths: written_paths,
        removed_local_package: removed_local,
    })
}
