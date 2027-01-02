use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use crate::formats::{
    McpServerSpec, RuleSpec, SubagentSpec, build_mcp_json_entry, is_valid_t3_server_name,
    remove_provider_mcp, rewrite_skill_frontmatter, upsert_provider_mcp,
};
use crate::packages::{
    AssetGroupInfo, EntryOptions, PackageManifest, PackageRef, ROOT_SKILL_EXCLUDED_TOP_ENTRIES,
    apply_namespace, discover_packages, is_excluded_asset_rel, parse_env_target_packages,
    parse_target_config_file, resolve_package_namespace, resolve_package_steps,
    rewrite_markdown_links,
};
use crate::providers::{Provider, RuntimeContext, Scope};
use crate::util::{
    atomic_write_json, atomic_write_text, copy_directory_replacing, ensure_safe_dir, is_symlink,
    is_within_root, load_json_object_if_present, remove_managed_markdown_section,
    remove_path_if_exists, upsert_managed_markdown_section, validate_safe_relative_name,
};

const ANTIGRAVITY_ACP_AGENT_ID: &str = "antigravity-acp";
const ANTIGRAVITY_ACP_ICON_URL: &str =
    "https://cdn.agentclientprotocol.com/registry/v1/latest/antigravity-acp.svg";

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ProviderManagedState {
    #[serde(default)]
    pub skills: BTreeSet<String>,
    #[serde(default)]
    pub agents: BTreeSet<String>,
    #[serde(default)]
    pub rules: BTreeSet<String>,
    #[serde(default)]
    pub plugins: BTreeSet<String>,
    #[serde(default)]
    pub asset_packages: BTreeSet<String>,
    #[serde(default)]
    pub mcp_servers: BTreeSet<String>,
    #[serde(default)]
    pub mcp_autoload: BTreeMap<String, bool>,
    #[serde(default)]
    pub profile_installed: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ManagedUserPackagesState {
    #[serde(default)]
    pub packages: Vec<String>,
    #[serde(default)]
    pub providers: BTreeMap<String, ProviderManagedState>,
    #[serde(default)]
    pub t3_seeded_providers: BTreeSet<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct InstallSummary {
    pub action: String,
    pub resolved_packages: Vec<String>,
    pub enabled_providers: Vec<String>,
    pub installed_skills: usize,
    pub installed_agents: usize,
    pub installed_rules: usize,
    pub installed_mcps: usize,
    pub installed_plugins: usize,
    pub installed_profiles: usize,
}

struct SkillInstallSource {
    raw_skill: String,
    src_dir: PathBuf,
    is_root_skill: bool,
    group_key: String,
    disable_model_invocation: Option<bool>,
    providers: BTreeSet<Provider>,
}

struct AgentInstallSource {
    raw_agent: String,
    src_file: PathBuf,
    is_root_agent: bool,
    group_key: String,
    providers: BTreeSet<Provider>,
}

struct RuleInstallSource {
    spec: RuleSpec,
    providers: BTreeSet<Provider>,
}

struct PluginInstallSource {
    src_dir: PathBuf,
    providers: BTreeSet<Provider>,
}

struct McpInstallSource {
    spec: McpServerSpec,
    providers: BTreeSet<Provider>,
}

struct ProfileInstallSource {
    content: String,
    providers: BTreeSet<Provider>,
}

pub fn load_managed_state(ctx: &RuntimeContext) -> Result<ManagedUserPackagesState, String> {
    let path = ctx.managed_state_path();
    if !path.is_file() {
        return Ok(ManagedUserPackagesState::default());
    }
    if is_symlink(&path) {
        return Err(format!(
            "Refusing to read symlinked state file: {}",
            path.display()
        ));
    }
    let raw = fs::read_to_string(&path)
        .map_err(|err| format!("Failed to read {}: {err}", path.display()))?;
    serde_json::from_str(&raw).map_err(|err| format!("Failed to parse {}: {err}", path.display()))
}

pub fn save_managed_state(
    ctx: &RuntimeContext,
    state: &ManagedUserPackagesState,
) -> Result<(), String> {
    atomic_write_json(&ctx.managed_state_path(), state, 0o600)
}

pub fn run_install_packages(ctx: &RuntimeContext, dry_run: bool) -> Result<InstallSummary, String> {
    let use_packages = if ctx.features.contains_key("FEATURE_USE_AGENTS_PACKAGE") {
        ctx.feature_enabled("FEATURE_USE_AGENTS_PACKAGE")
    } else {
        true
    };

    let prev_state = load_managed_state(ctx)?;

    if !use_packages {
        if !dry_run && ctx.managed_state_path().is_file() {
            prune_all_managed_user_packages(ctx, &prev_state)?;
            remove_path_if_exists(&ctx.managed_state_path())?;
        }
        return Ok(InstallSummary {
            action: "pruned".to_string(),
            resolved_packages: Vec::new(),
            enabled_providers: ctx
                .enabled_providers
                .iter()
                .map(|p| p.as_str().to_string())
                .collect(),
            installed_skills: 0,
            installed_agents: 0,
            installed_rules: 0,
            installed_mcps: 0,
            installed_plugins: 0,
            installed_profiles: 0,
        });
    }

    let (packages, pkg_errors) = discover_packages(&ctx.packages_source_root())?;
    let base_cfg = parse_target_config_file(&ctx.target_package_config_path())?;
    let override_cfg = parse_target_config_file(&ctx.target_package_override_path())?;

    let target_refs: Vec<PackageRef> = if let Ok(env_val) =
        std::env::var("SUPER_PROJECTS_TARGET_PACKAGE")
        && !env_val.trim().is_empty()
    {
        parse_env_target_packages(env_val.trim())?
    } else if let Some(ov) = override_cfg.target_package {
        ov
    } else {
        base_cfg.target_package.unwrap_or_default()
    };

    for r in &target_refs {
        if let Some(err) = pkg_errors.get(&r.id()) {
            return Err(err.clone());
        }
    }
    for (bad_id, err_msg) in &pkg_errors {
        eprintln!(
            "agent-config-sync: WARNING: ignoring unselected invalid package '{bad_id}': {err_msg}"
        );
    }

    let resolved_steps = resolve_package_steps(&packages, &target_refs, &ctx.enabled_providers)?;
    let mut resolved_names = Vec::new();
    let mut seen_ids = BTreeSet::new();
    for step in &resolved_steps {
        if seen_ids.insert(step.pkg_id.clone()) {
            resolved_names.push(step.pkg_id.clone());
        }
    }

    let mut group_infos: BTreeMap<String, AssetGroupInfo> = BTreeMap::new();
    let mut group_assets: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut used_asset_dirs: BTreeMap<String, String> = BTreeMap::new();

    let mut skills: BTreeMap<String, SkillInstallSource> = BTreeMap::new();
    let mut agents: BTreeMap<String, AgentInstallSource> = BTreeMap::new();
    let mut rules: BTreeMap<String, RuleInstallSource> = BTreeMap::new();
    let mut native_plugins: BTreeMap<String, PluginInstallSource> = BTreeMap::new();
    let mut mcps: BTreeMap<String, McpInstallSource> = BTreeMap::new();
    let mut profiles: Vec<ProfileInstallSource> = Vec::new();

    for step in &resolved_steps {
        let pkg = &packages[&step.pkg_id];
        if step.effective_providers.is_empty() {
            continue;
        }
        let content_root = pkg.resolve_content_root(&ctx.baked_packages_dir)?;
        let content_root_real =
            fs::canonicalize(&content_root).unwrap_or_else(|_| content_root.clone());
        let namespace = resolve_package_namespace(pkg, &step.options)?;

        let group_key = if namespace.is_empty() {
            format!("pkg::{}", pkg.id)
        } else {
            format!("ns::{}::{namespace}", content_root_real.display())
        };

        if !group_infos.contains_key(&group_key) {
            let preferred = if namespace.is_empty() {
                format!("{}__{}", pkg.category, pkg.name)
            } else {
                namespace.replace('-', "_")
            };
            let mut asset_dir_name = preferred;
            if let Some(existing_key) = used_asset_dirs.get(&asset_dir_name)
                && existing_key != &group_key
            {
                asset_dir_name = format!("{}__{}", pkg.category, pkg.name);
                let mut suffix = 2usize;
                while let Some(other) = used_asset_dirs.get(&asset_dir_name)
                    && other != &group_key
                {
                    asset_dir_name = format!("{}__{}_{suffix}", pkg.category, pkg.name);
                    suffix += 1;
                }
            }
            used_asset_dirs.insert(asset_dir_name.clone(), group_key.clone());
            group_infos.insert(
                group_key.clone(),
                AssetGroupInfo {
                    content_root: content_root.clone(),
                    content_root_real: content_root_real.clone(),
                    namespace: namespace.clone(),
                    asset_dir_name: asset_dir_name.clone(),
                    skill_map: BTreeMap::new(),
                    agent_map: BTreeMap::new(),
                    root_skill_projected: None,
                },
            );
            group_assets.entry(group_key.clone()).or_default();
        }

        // 1. User-global agent profiles (only when explicitly targeted in target_package).
        if pkg.projects_kind("profile") {
            let mut profile_file = None;
            let local_md = pkg.dir.join("agents.md");
            let content_md = content_root.join("agents.md");
            if local_md.is_file() && !is_symlink(&local_md) {
                profile_file = Some(local_md);
            } else if content_md.is_file() && !is_symlink(&content_md) {
                profile_file = Some(content_md);
            }
            if let Some(pf) = profile_file {
                let text = fs::read_to_string(&pf)
                    .map_err(|err| format!("Failed to read {}: {err}", pf.display()))?;
                profiles.push(ProfileInstallSource {
                    content: text,
                    providers: step.effective_providers.clone(),
                });
            }
        }

        // 2. Skills.
        if pkg.projects_kind("skills") {
            collect_package_skills(
                pkg,
                &content_root,
                &step.options,
                &namespace,
                &group_key,
                &step.effective_providers,
                group_infos.get_mut(&group_key).unwrap(),
                &mut skills,
            )?;
        }

        if (pkg.projects_kind("skills") || pkg.projects_kind("agents"))
            && group_infos[&group_key].root_skill_projected.is_none()
        {
            if content_root.join("docs").is_dir() && !is_symlink(&content_root.join("docs")) {
                group_assets
                    .get_mut(&group_key)
                    .unwrap()
                    .insert("docs".to_string());
            }
            if content_root.join("README.md").is_file()
                && !is_symlink(&content_root.join("README.md"))
            {
                group_assets
                    .get_mut(&group_key)
                    .unwrap()
                    .insert("README.md".to_string());
            }
        }

        // 3. Subagents.
        if pkg.projects_kind("agents") {
            collect_package_agents(
                pkg,
                &content_root,
                &step.options,
                &namespace,
                &group_key,
                &step.effective_providers,
                group_infos.get_mut(&group_key).unwrap(),
                &mut agents,
            )?;
        }

        // 4. Scoped rules.
        if pkg.projects_kind("rules") {
            collect_package_rules(
                pkg,
                &content_root,
                &step.options,
                &namespace,
                &step.effective_providers,
                &mut rules,
            )?;
        }

        // 5. MCP servers.
        if pkg.projects_kind("mcp") && !pkg.mcp_disabled {
            let content_mcp = content_root.join("mcp.json");
            if content_mcp.is_file() || is_symlink(&content_mcp) {
                collect_package_mcps(
                    &content_mcp,
                    pkg,
                    &step.options,
                    &step.effective_providers,
                    &mut mcps,
                )?;
            }
            if !pkg.source.is_empty() {
                let local_mcp = pkg.dir.join("mcp.json");
                if local_mcp.is_file() || is_symlink(&local_mcp) {
                    collect_package_mcps(
                        &local_mcp,
                        pkg,
                        &step.options,
                        &step.effective_providers,
                        &mut mcps,
                    )?;
                }
            }
        }

        // 6. Native Antigravity plugins.
        if pkg.projects_kind("plugins") {
            collect_package_plugins(
                pkg,
                &content_root,
                &step.effective_providers,
                &mut native_plugins,
            )?;
        }
    }

    if dry_run {
        return Ok(InstallSummary {
            action: "dry-run".to_string(),
            resolved_packages: resolved_names,
            enabled_providers: ctx
                .enabled_providers
                .iter()
                .map(|p| p.as_str().to_string())
                .collect(),
            installed_skills: skills.len(),
            installed_agents: agents.len(),
            installed_rules: rules.len(),
            installed_mcps: mcps.len(),
            installed_plugins: native_plugins.len(),
            installed_profiles: profiles.len(),
        });
    }

    let mut next_state = ManagedUserPackagesState {
        packages: resolved_names.clone(),
        providers: BTreeMap::new(),
        t3_seeded_providers: prev_state.t3_seeded_providers.clone(),
    };

    // Track which asset groups each provider needs so we only copy docs/READMEs when referenced.
    let mut provider_group_assets: BTreeMap<Provider, BTreeMap<String, BTreeSet<String>>> =
        BTreeMap::new();

    for &provider in Provider::ALL.iter() {
        let prev_prov = prev_state
            .providers
            .get(provider.as_str())
            .cloned()
            .unwrap_or_default();

        if !ctx.enabled_providers.contains(&provider) {
            // Provider disabled: prune any previously managed user-global entries cleanly.
            prune_provider_managed_entries(ctx, provider, &prev_prov)?;
            continue;
        }

        let mut next_prov = ProviderManagedState::default();

        // Install skills into provider's user-global skills dir.
        if let Some(skills_dir) = ctx.user_skills_dir(provider) {
            let mut active_skills: BTreeSet<String> = BTreeSet::new();
            for (projected_skill, src) in &skills {
                if !src.providers.contains(&provider) {
                    continue;
                }
                ensure_safe_dir(&skills_dir)?;
                let dest_dir = skills_dir.join(projected_skill);
                let exclude: BTreeSet<&str> = if src.is_root_skill {
                    ROOT_SKILL_EXCLUDED_TOP_ENTRIES.iter().copied().collect()
                } else {
                    BTreeSet::new()
                };
                copy_directory_replacing(&src.src_dir, &dest_dir, &exclude)?;
                let ginfo = &group_infos[&src.group_key];
                let assets_entry = provider_group_assets
                    .entry(provider)
                    .or_default()
                    .entry(src.group_key.clone())
                    .or_insert_with(|| {
                        group_assets
                            .get(&src.group_key)
                            .cloned()
                            .unwrap_or_default()
                    });
                rewrite_projected_skill_markdown(
                    &dest_dir,
                    projected_skill,
                    src,
                    ginfo,
                    assets_entry,
                )?;
                active_skills.insert(projected_skill.clone());
            }
            for stale in prev_prov.skills.difference(&active_skills) {
                remove_path_if_exists(&skills_dir.join(stale))?;
            }
            next_prov.skills = active_skills;
        }

        // Install subagents into provider's user-global agents dir.
        if let Some(agents_dir) = ctx.user_agents_dir(provider) {
            let mut active_agents: BTreeSet<String> = BTreeSet::new();
            let agent_dirs: Vec<PathBuf> = if provider == Provider::Vscode {
                ctx.user_vscode_prompt_dirs()
            } else {
                vec![agents_dir]
            };
            for (projected_agent, src) in &agents {
                if !src.providers.contains(&provider) {
                    continue;
                }
                let raw_md = fs::read_to_string(&src.src_file)
                    .map_err(|err| format!("Failed to read {}: {err}", src.src_file.display()))?;
                let named_md = rewrite_skill_frontmatter(&raw_md, projected_agent, None);
                let ginfo = &group_infos[&src.group_key];
                let assets_entry = provider_group_assets
                    .entry(provider)
                    .or_default()
                    .entry(src.group_key.clone())
                    .or_insert_with(|| {
                        group_assets
                            .get(&src.group_key)
                            .cloned()
                            .unwrap_or_default()
                    });
                let src_rel = if src.is_root_agent {
                    "agent.md".to_string()
                } else {
                    format!("agents/{}.md", src.raw_agent)
                };
                let rewritten_md = rewrite_markdown_links(
                    &named_md,
                    &src_rel,
                    &format!("agents/{projected_agent}.md"),
                    ginfo,
                    assets_entry,
                );
                let spec = SubagentSpec::from_markdown(projected_agent, &rewritten_md);
                let rendered = spec.render_for_provider(provider);
                let filename = RuntimeContext::provider_agent_filename(provider, projected_agent);
                for dir in &agent_dirs {
                    ensure_safe_dir(dir)?;
                    atomic_write_text(&dir.join(&filename), &rendered, 0o644)?;
                }
                active_agents.insert(projected_agent.clone());
            }
            for stale in prev_prov.agents.difference(&active_agents) {
                let filename = RuntimeContext::provider_agent_filename(provider, stale);
                for dir in &agent_dirs {
                    remove_path_if_exists(&dir.join(&filename))?;
                }
            }
            next_prov.agents = active_agents;
        }

        // Install referenced package assets (docs/READMEs) into provider's user-global packages/ dir.
        if let Some(assets_root) = ctx.user_packages_assets_dir(provider) {
            let mut active_asset_dirs: BTreeSet<String> = BTreeSet::new();
            if let Some(by_group) = provider_group_assets.get(&provider) {
                for (gkey, initial_assets) in by_group {
                    let ginfo = &group_infos[gkey];
                    if !initial_assets.is_empty()
                        && sync_user_package_assets(&assets_root, ginfo, initial_assets)?
                    {
                        active_asset_dirs.insert(ginfo.asset_dir_name.clone());
                    }
                }
            }
            for stale in prev_prov.asset_packages.difference(&active_asset_dirs) {
                remove_path_if_exists(&assets_root.join(stale))?;
            }
            next_prov.asset_packages = active_asset_dirs;
        }

        // Install scoped rules into provider's user-global rules dir (or managed section for Codex/Gemini).
        let mut active_rules: BTreeSet<String> = BTreeSet::new();
        if let Some(rules_dir) = ctx.user_rules_dir(provider) {
            let rule_dirs: Vec<PathBuf> = if provider == Provider::Vscode {
                ctx.user_vscode_prompt_dirs()
            } else {
                vec![rules_dir]
            };
            for (projected_rule, src) in &rules {
                if !src.providers.contains(&provider) {
                    continue;
                }
                let rendered = src.spec.render_for_provider(provider);
                let filename = RuntimeContext::provider_rule_filename(provider, projected_rule);
                for dir in &rule_dirs {
                    ensure_safe_dir(dir)?;
                    atomic_write_text(&dir.join(&filename), &rendered, 0o644)?;
                }
                active_rules.insert(projected_rule.clone());
            }
            for stale in prev_prov.rules.difference(&active_rules) {
                let filename = RuntimeContext::provider_rule_filename(provider, stale);
                for dir in &rule_dirs {
                    remove_path_if_exists(&dir.join(&filename))?;
                }
            }
        } else if matches!(provider, Provider::Codex | Provider::Gemini)
            && let Some(instr_file) = ctx.user_instruction_file(provider)
        {
            let mut combined = Vec::new();
            for (projected_rule, src) in &rules {
                if !src.providers.contains(&provider) {
                    continue;
                }
                combined.push(src.spec.render_for_provider(provider));
                active_rules.insert(projected_rule.clone());
            }
            if !combined.is_empty() {
                upsert_managed_markdown_section(&instr_file, "user-rules", &combined.join("\n"))?;
            } else if !prev_prov.rules.is_empty() {
                remove_managed_markdown_section(&instr_file, "user-rules")?;
            }
        }
        next_prov.rules = active_rules;

        // Install optional user-global instruction profile (only when explicitly targeted).
        if let Some(instr_file) = ctx.user_instruction_file(provider) {
            let matching_profile = profiles
                .iter()
                .rev()
                .find(|p| p.providers.contains(&provider));
            if let Some(prof) = matching_profile {
                upsert_managed_markdown_section(&instr_file, "user-profile", &prof.content)?;
                next_prov.profile_installed = true;
            } else if prev_prov.profile_installed {
                remove_managed_markdown_section(&instr_file, "user-profile")?;
                next_prov.profile_installed = false;
            }
        }

        // Install MCP servers & native plugins into provider's user-global config.
        let mut active_mcps: BTreeSet<String> = BTreeSet::new();
        let mut active_mcp_autoload: BTreeMap<String, bool> = BTreeMap::new();
        let mut active_plugins: BTreeSet<String> = BTreeSet::new();

        if provider == Provider::Antigravity {
            let plugins_dir = ctx.user_antigravity_plugins_dir();
            for (plugin_name, psrc) in &native_plugins {
                if !psrc.providers.contains(&Provider::Antigravity) {
                    continue;
                }
                ensure_safe_dir(&plugins_dir)?;
                copy_directory_replacing(
                    &psrc.src_dir,
                    &plugins_dir.join(plugin_name),
                    &BTreeSet::new(),
                )?;
                active_plugins.insert(plugin_name.clone());
            }
        }

        if provider == Provider::T3 {
            install_t3_user_mcps_and_seed_providers(
                ctx,
                &mcps,
                &prev_prov,
                &mut next_state.t3_seeded_providers,
                &mut active_mcps,
                &mut active_mcp_autoload,
            )?;
        } else {
            // Prune stale managed MCPs first.
            for stale in &prev_prov.mcp_servers {
                let keep = mcps
                    .get(stale)
                    .is_some_and(|m| m.providers.contains(&provider));
                if !keep {
                    remove_provider_mcp(ctx, provider, Scope::User, stale)?;
                }
            }
            for (name, msrc) in &mcps {
                if !msrc.providers.contains(&provider) {
                    continue;
                }
                if provider == Provider::Antigravity {
                    active_plugins.insert(name.clone());
                }
                upsert_provider_mcp(ctx, provider, Scope::User, &msrc.spec)?;
                active_mcps.insert(name.clone());
                active_mcp_autoload.insert(name.clone(), msrc.spec.autoload);
            }
            if provider == Provider::Antigravity {
                let plugins_dir = ctx.user_antigravity_plugins_dir();
                for stale_plugin in prev_prov.plugins.difference(&active_plugins) {
                    remove_path_if_exists(&plugins_dir.join(stale_plugin))?;
                }
            }
        }

        // For Gemini CLI user settings, ensure context.fileName includes AGENTS.md + GEMINI.md if unset.
        if provider == Provider::Gemini {
            ensure_gemini_user_context_filenames(ctx)?;
        }

        next_prov.mcp_servers = active_mcps;
        next_prov.mcp_autoload = active_mcp_autoload;
        next_prov.plugins = active_plugins;

        next_state
            .providers
            .insert(provider.as_str().to_string(), next_prov);
    }

    save_managed_state(ctx, &next_state)?;

    Ok(InstallSummary {
        action: "installed".to_string(),
        resolved_packages: resolved_names,
        enabled_providers: ctx
            .enabled_providers
            .iter()
            .map(|p| p.as_str().to_string())
            .collect(),
        installed_skills: skills.len(),
        installed_agents: agents.len(),
        installed_rules: rules.len(),
        installed_mcps: mcps.len(),
        installed_plugins: native_plugins.len(),
        installed_profiles: profiles.len(),
    })
}

fn ensure_gemini_user_context_filenames(ctx: &RuntimeContext) -> Result<(), String> {
    let settings_path = ctx.home_dir.join(".gemini/settings.json");
    if !ctx.home_dir.join(".gemini").is_dir() {
        return Ok(());
    }
    let mut root = load_json_object_if_present(&settings_path)?.unwrap_or_default();
    if !root.contains_key("context") && !root.contains_key("contextFileName") {
        root.insert(
            "context".to_string(),
            json!({
                "fileName": ["AGENTS.md", "GEMINI.md"]
            }),
        );
        atomic_write_json(&settings_path, &Value::Object(root), 0o644)?;
    }
    Ok(())
}

fn install_t3_user_mcps_and_seed_providers(
    ctx: &RuntimeContext,
    mcps: &BTreeMap<String, McpInstallSource>,
    prev_prov: &ProviderManagedState,
    seeded_providers: &mut BTreeSet<String>,
    active_mcps: &mut BTreeSet<String>,
    active_mcp_autoload: &mut BTreeMap<String, bool>,
) -> Result<(), String> {
    if !ctx.t3_home.exists() {
        return Ok(());
    }
    let userdata_dir = ctx.t3_home.join("userdata");
    ensure_safe_dir(&userdata_dir)?;
    let settings_path = userdata_dir.join("settings.json");
    let mut existing = load_json_object_if_present(&settings_path)?.unwrap_or_default();
    let mut existing_servers = existing
        .get("mcpServers")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();

    for (name, msrc) in mcps {
        if !msrc.providers.contains(&Provider::T3) {
            continue;
        }
        if !is_valid_t3_server_name(name) {
            eprintln!(
                "agent-config-sync: skipping MCP server '{name}' for T3 Code (invalid T3 server name)"
            );
            continue;
        }
        let t3_name = name.to_ascii_lowercase();
        let want_autoload = msrc.spec.autoload;
        active_mcps.insert(t3_name.clone());
        active_mcp_autoload.insert(t3_name.clone(), want_autoload);

        let mut entry =
            build_mcp_json_entry(&msrc.spec, Provider::T3, Scope::User, &ctx.workspace_root);
        entry.insert("enabled".to_string(), json!(want_autoload));

        if let Some(prev_entry) = existing_servers.get(&t3_name).and_then(Value::as_object) {
            for keep_key in ["oauth", "valueRedacted"] {
                if let Some(v) = prev_entry.get(keep_key)
                    && !entry.contains_key(keep_key)
                {
                    entry.insert(keep_key.to_string(), v.clone());
                }
            }
            if prev_prov.mcp_servers.contains(&t3_name)
                && let Some(prev_enabled) = prev_entry.get("enabled").and_then(Value::as_bool)
                && prev_prov.mcp_autoload.get(&t3_name).copied() == Some(want_autoload)
            {
                entry.insert("enabled".to_string(), json!(prev_enabled));
            }
        }
        existing_servers.insert(t3_name, Value::Object(entry));
    }

    for stale in prev_prov.mcp_servers.difference(active_mcps) {
        existing_servers.remove(stale);
    }

    existing.insert("mcpServers".to_string(), Value::Object(existing_servers));
    seed_t3_provider_instances(&mut existing, seeded_providers, ctx);
    atomic_write_json(&settings_path, &Value::Object(existing), 0o600)
}

fn seed_t3_provider_instances(
    existing: &mut Map<String, Value>,
    seeded: &mut BTreeSet<String>,
    ctx: &RuntimeContext,
) {
    let mut provider_instances = existing
        .get("providerInstances")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();

    let has_acp_for = |instances: &Map<String, Value>, commands: &[&str], agent_ids: &[&str]| {
        instances.values().any(|val| {
            let Some(obj) = val.as_object() else {
                return false;
            };
            if obj.get("driver").and_then(Value::as_str) != Some("acpRegistry") {
                return false;
            }
            let inner = obj.get("config").and_then(Value::as_object);
            let cmd_base = inner
                .and_then(|c| c.get("commandPath"))
                .and_then(Value::as_str)
                .and_then(|p| Path::new(p).file_name())
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            let agent_id = inner
                .and_then(|c| c.get("agentId"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_ascii_lowercase();
            commands.contains(&cmd_base.as_str()) || agent_ids.contains(&agent_id.as_str())
        })
    };

    let cursor_enabled = ctx.feature_enabled("FEATURE_GROK_BUILD_CLI")
        || ctx.feature_enabled("FEATURE_CURSOR")
        || ctx.feature_enabled("FEATURE_CURSOR_REMOTE");
    if cursor_enabled && !seeded.contains("cursor") {
        let has_builtin = provider_instances.contains_key("cursor")
            || provider_instances.values().any(|v| {
                v.as_object()
                    .and_then(|o| o.get("driver"))
                    .and_then(Value::as_str)
                    == Some("cursor")
            });
        if !has_builtin {
            provider_instances.insert(
                "cursor".to_string(),
                json!({
                    "driver": "cursor",
                    "displayName": "Grok Build",
                    "enabled": true,
                    "config": {}
                }),
            );
        }
        seeded.insert("cursor".to_string());
    }

    if ctx.feature_enabled("FEATURE_ANTIGRAVITY_CLI")
        && !seeded.contains("acpRegistry_antigravity_cli_acp")
    {
        if !has_acp_for(
            &provider_instances,
            &["agy", "antigravity"],
            &["antigravity", "antigravity-acp"],
        ) {
            provider_instances.insert(
                "acpRegistry_antigravity_cli_acp".to_string(),
                json!({
                    "driver": "acpRegistry",
                    "displayName": "Antigravity CLI (ACP)",
                    "enabled": true,
                    "config": {
                        "source": "registry",
                        "agentId": ANTIGRAVITY_ACP_AGENT_ID,
                        "commandPath": "agy",
                        "registryIconUrl": ANTIGRAVITY_ACP_ICON_URL
                    }
                }),
            );
        }
        seeded.insert("acpRegistry_antigravity_cli_acp".to_string());
    }

    if !provider_instances.is_empty() || existing.contains_key("providerInstances") {
        existing.insert(
            "providerInstances".to_string(),
            Value::Object(provider_instances),
        );
    }
}

fn prune_all_managed_user_packages(
    ctx: &RuntimeContext,
    prev_state: &ManagedUserPackagesState,
) -> Result<(), String> {
    for &provider in Provider::ALL.iter() {
        if let Some(prev_prov) = prev_state.providers.get(provider.as_str()) {
            prune_provider_managed_entries(ctx, provider, prev_prov)?;
        }
    }
    Ok(())
}

fn prune_provider_managed_entries(
    ctx: &RuntimeContext,
    provider: Provider,
    prev_prov: &ProviderManagedState,
) -> Result<(), String> {
    if let Some(skills_dir) = ctx.user_skills_dir(provider) {
        for stale in &prev_prov.skills {
            remove_path_if_exists(&skills_dir.join(stale))?;
        }
    }
    if let Some(agents_dir) = ctx.user_agents_dir(provider) {
        let dirs = if provider == Provider::Vscode {
            ctx.user_vscode_prompt_dirs()
        } else {
            vec![agents_dir]
        };
        for stale in &prev_prov.agents {
            let filename = RuntimeContext::provider_agent_filename(provider, stale);
            for dir in &dirs {
                remove_path_if_exists(&dir.join(&filename))?;
            }
        }
    }
    if let Some(assets_root) = ctx.user_packages_assets_dir(provider) {
        for stale in &prev_prov.asset_packages {
            remove_path_if_exists(&assets_root.join(stale))?;
        }
    }
    if let Some(rules_dir) = ctx.user_rules_dir(provider) {
        let dirs = if provider == Provider::Vscode {
            ctx.user_vscode_prompt_dirs()
        } else {
            vec![rules_dir]
        };
        for stale in &prev_prov.rules {
            let filename = RuntimeContext::provider_rule_filename(provider, stale);
            for dir in &dirs {
                remove_path_if_exists(&dir.join(&filename))?;
            }
        }
    } else if matches!(provider, Provider::Codex | Provider::Gemini)
        && !prev_prov.rules.is_empty()
        && let Some(instr_file) = ctx.user_instruction_file(provider)
    {
        remove_managed_markdown_section(&instr_file, "user-rules")?;
    }
    if prev_prov.profile_installed
        && let Some(instr_file) = ctx.user_instruction_file(provider)
    {
        remove_managed_markdown_section(&instr_file, "user-profile")?;
    }
    for stale_mcp in &prev_prov.mcp_servers {
        let _ = remove_provider_mcp(ctx, provider, Scope::User, stale_mcp);
    }
    if provider == Provider::Antigravity {
        let plugins_dir = ctx.user_antigravity_plugins_dir();
        for stale_plugin in &prev_prov.plugins {
            remove_path_if_exists(&plugins_dir.join(stale_plugin))?;
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn collect_package_skills(
    pkg: &PackageManifest,
    content_root: &Path,
    entry_options: &EntryOptions,
    namespace: &str,
    group_key: &str,
    effective_providers: &BTreeSet<Provider>,
    group_info: &mut AssetGroupInfo,
    out: &mut BTreeMap<String, SkillInstallSource>,
) -> Result<(), String> {
    let mut raw_entries: Vec<(String, PathBuf, bool)> = Vec::new();
    let root_skill_md = content_root.join("SKILL.md");
    let has_root_skill = root_skill_md.is_file() && !is_symlink(&root_skill_md);

    if pkg.has_skills_key {
        for skill in &pkg.skills {
            validate_safe_relative_name(skill, "skill")?;
            let skill_dir = content_root.join("skills").join(skill);
            if skill_dir.join("SKILL.md").is_file() {
                raw_entries.push((skill.clone(), skill_dir, false));
            } else if pkg.skills.len() == 1 && has_root_skill {
                raw_entries.push((skill.clone(), content_root.to_path_buf(), true));
            } else {
                return Err(format!(
                    "Skill '{skill}' declared by package '{}' is missing {}",
                    pkg.id,
                    skill_dir.join("SKILL.md").display()
                ));
            }
        }
    } else {
        let skills_root = content_root.join("skills");
        if skills_root.is_dir() && !is_symlink(&skills_root) {
            let mut dirs: Vec<PathBuf> = fs::read_dir(&skills_root)
                .map_err(|err| format!("Failed to read {}: {err}", skills_root.display()))?
                .filter_map(|e| e.ok().map(|d| d.path()))
                .collect();
            dirs.sort();
            for child in dirs {
                if child.is_dir() && !is_symlink(&child) && child.join("SKILL.md").is_file() {
                    let name = child
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("")
                        .to_string();
                    validate_safe_relative_name(&name, "skill")?;
                    raw_entries.push((name, child, false));
                }
            }
        }
        if has_root_skill {
            raw_entries.push((pkg.name.replace('_', "-"), content_root.to_path_buf(), true));
        }
    }

    if pkg.category == "skills"
        && let Some(ref inc) = entry_options.include
    {
        let by_name: BTreeMap<String, (String, PathBuf, bool)> =
            raw_entries.into_iter().map(|e| (e.0.clone(), e)).collect();
        let mut filtered = Vec::new();
        for req in inc {
            let found = by_name.get(req).ok_or_else(|| {
                format!("Included skill '{req}' not found in package '{}'", pkg.id)
            })?;
            filtered.push(found.clone());
        }
        raw_entries = filtered;
    }

    let eff_dmi = entry_options
        .disable_model_invocation
        .or(pkg.disable_model_invocation);

    let mut seen_projected: BTreeMap<String, String> = BTreeMap::new();
    for (raw_skill, skill_dir, is_root_skill) in raw_entries {
        let projected = apply_namespace(&raw_skill, namespace);
        if let Some(prev_raw) = seen_projected.insert(projected.clone(), raw_skill.clone()) {
            return Err(format!(
                "Package '{}' has colliding projected skill name '{projected}' from '{prev_raw}' and '{raw_skill}'",
                pkg.id
            ));
        }
        group_info
            .skill_map
            .insert(raw_skill.clone(), projected.clone());
        if is_root_skill {
            group_info.root_skill_projected = Some(projected.clone());
        }
        out.insert(
            projected,
            SkillInstallSource {
                raw_skill,
                src_dir: skill_dir,
                is_root_skill,
                group_key: group_key.to_string(),
                disable_model_invocation: eff_dmi,
                providers: effective_providers.clone(),
            },
        );
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn collect_package_agents(
    pkg: &PackageManifest,
    content_root: &Path,
    entry_options: &EntryOptions,
    namespace: &str,
    group_key: &str,
    effective_providers: &BTreeSet<Provider>,
    group_info: &mut AssetGroupInfo,
    out: &mut BTreeMap<String, AgentInstallSource>,
) -> Result<(), String> {
    let mut raw_entries: Vec<(String, PathBuf, bool)> = Vec::new();
    let root_agent_md = content_root.join("agent.md");
    let has_root_agent = root_agent_md.is_file() && !is_symlink(&root_agent_md);

    if pkg.has_agents_key {
        for agent in &pkg.agents {
            validate_safe_relative_name(agent, "subagent")?;
            let agent_file = content_root.join("agents").join(format!("{agent}.md"));
            if agent_file.is_file() && !is_symlink(&agent_file) {
                raw_entries.push((agent.clone(), agent_file, false));
            } else if pkg.agents.len() == 1 && has_root_agent {
                raw_entries.push((agent.clone(), root_agent_md.clone(), true));
            } else {
                return Err(format!(
                    "Subagent '{agent}' declared by package '{}' is missing {}",
                    pkg.id,
                    agent_file.display()
                ));
            }
        }
    } else {
        let agents_root = content_root.join("agents");
        if agents_root.is_dir() && !is_symlink(&agents_root) {
            let mut files: Vec<PathBuf> = fs::read_dir(&agents_root)
                .map_err(|err| format!("Failed to read {}: {err}", agents_root.display()))?
                .filter_map(|e| e.ok().map(|d| d.path()))
                .collect();
            files.sort();
            for md_file in files {
                if md_file.is_file()
                    && !is_symlink(&md_file)
                    && md_file.extension().and_then(|e| e.to_str()) == Some("md")
                {
                    let stem = md_file
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("")
                        .to_string();
                    validate_safe_relative_name(&stem, "subagent")?;
                    raw_entries.push((stem, md_file, false));
                }
            }
        }
        if has_root_agent {
            raw_entries.push((pkg.name.replace('_', "-"), root_agent_md, true));
        }
    }

    if pkg.category == "agents"
        && let Some(ref inc) = entry_options.include
    {
        let by_name: BTreeMap<String, (String, PathBuf, bool)> =
            raw_entries.into_iter().map(|e| (e.0.clone(), e)).collect();
        let mut filtered = Vec::new();
        for req in inc {
            let found = by_name.get(req).ok_or_else(|| {
                format!(
                    "Included subagent '{req}' not found in package '{}'",
                    pkg.id
                )
            })?;
            filtered.push(found.clone());
        }
        raw_entries = filtered;
    }

    let mut seen_projected: BTreeMap<String, String> = BTreeMap::new();
    for (raw_agent, agent_file, is_root_agent) in raw_entries {
        let projected = apply_namespace(&raw_agent, namespace);
        if let Some(prev_raw) = seen_projected.insert(projected.clone(), raw_agent.clone()) {
            return Err(format!(
                "Package '{}' has colliding projected subagent name '{projected}' from '{prev_raw}' and '{raw_agent}'",
                pkg.id
            ));
        }
        group_info
            .agent_map
            .insert(raw_agent.clone(), projected.clone());
        out.insert(
            projected,
            AgentInstallSource {
                raw_agent,
                src_file: agent_file,
                is_root_agent,
                group_key: group_key.to_string(),
                providers: effective_providers.clone(),
            },
        );
    }
    Ok(())
}

fn collect_package_rules(
    pkg: &PackageManifest,
    content_root: &Path,
    entry_options: &EntryOptions,
    namespace: &str,
    effective_providers: &BTreeSet<Provider>,
    out: &mut BTreeMap<String, RuleInstallSource>,
) -> Result<(), String> {
    let mut raw_entries: Vec<(String, PathBuf)> = Vec::new();
    let root_rule_md = content_root.join("rule.md");
    let has_root_rule = root_rule_md.is_file() && !is_symlink(&root_rule_md);

    if pkg.has_rules_key {
        for rule in &pkg.rules {
            validate_safe_relative_name(rule, "rule")?;
            let md_file = content_root.join("rules").join(format!("{rule}.md"));
            let mdc_file = content_root.join("rules").join(format!("{rule}.mdc"));
            if md_file.is_file() && !is_symlink(&md_file) {
                raw_entries.push((rule.clone(), md_file));
            } else if mdc_file.is_file() && !is_symlink(&mdc_file) {
                raw_entries.push((rule.clone(), mdc_file));
            } else if pkg.rules.len() == 1 && has_root_rule {
                raw_entries.push((rule.clone(), root_rule_md.clone()));
            } else {
                return Err(format!(
                    "Rule '{rule}' declared by package '{}' is missing under {}",
                    pkg.id,
                    content_root.join("rules").display()
                ));
            }
        }
    } else {
        let rules_root = content_root.join("rules");
        if rules_root.is_dir() && !is_symlink(&rules_root) {
            let mut files: Vec<PathBuf> = fs::read_dir(&rules_root)
                .map_err(|err| format!("Failed to read {}: {err}", rules_root.display()))?
                .filter_map(|e| e.ok().map(|d| d.path()))
                .collect();
            files.sort();
            for file in files {
                if !file.is_file() || is_symlink(&file) {
                    continue;
                }
                let ext = file.extension().and_then(|e| e.to_str()).unwrap_or("");
                if matches!(ext, "md" | "mdc") {
                    let stem = file
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .unwrap_or("")
                        .trim_end_matches(".instructions")
                        .to_string();
                    validate_safe_relative_name(&stem, "rule")?;
                    raw_entries.push((stem, file));
                }
            }
        }
        if has_root_rule {
            raw_entries.push((pkg.name.replace('_', "-"), root_rule_md));
        }
    }

    if pkg.category == "rules"
        && let Some(ref inc) = entry_options.include
    {
        let by_name: BTreeMap<String, (String, PathBuf)> =
            raw_entries.into_iter().map(|e| (e.0.clone(), e)).collect();
        let mut filtered = Vec::new();
        for req in inc {
            let found = by_name.get(req).ok_or_else(|| {
                format!("Included rule '{req}' not found in package '{}'", pkg.id)
            })?;
            filtered.push(found.clone());
        }
        raw_entries = filtered;
    }

    for (raw_rule, rule_file) in raw_entries {
        let projected = apply_namespace(&raw_rule, namespace);
        let content = fs::read_to_string(&rule_file)
            .map_err(|err| format!("Failed to read {}: {err}", rule_file.display()))?;
        let spec = RuleSpec::from_markdown(&projected, &content);
        out.insert(
            projected,
            RuleInstallSource {
                spec,
                providers: effective_providers.clone(),
            },
        );
    }
    Ok(())
}

fn collect_package_mcps(
    mcp_path: &Path,
    pkg: &PackageManifest,
    entry_options: &EntryOptions,
    effective_providers: &BTreeSet<Provider>,
    out: &mut BTreeMap<String, McpInstallSource>,
) -> Result<(), String> {
    let Some(root) = load_json_object_if_present(mcp_path)? else {
        return Ok(());
    };
    let Some(servers) = root.get("mcpServers").and_then(Value::as_object) else {
        return Err(format!(
            "Expected 'mcpServers' object in {}",
            mcp_path.display()
        ));
    };
    for (server_name, raw_val) in servers {
        let entry_map = raw_val.as_object().ok_or_else(|| {
            format!(
                "Expected object for MCP server '{server_name}' in {}",
                mcp_path.display()
            )
        })?;
        let mut spec = McpServerSpec::from_json_entry(server_name, entry_map, pkg.autoload)?;
        if let Some(ov_auto) = entry_options.autoload {
            spec.autoload = ov_auto;
        }
        out.insert(
            server_name.clone(),
            McpInstallSource {
                spec,
                providers: effective_providers.clone(),
            },
        );
    }
    Ok(())
}

fn collect_package_plugins(
    pkg: &PackageManifest,
    content_root: &Path,
    effective_providers: &BTreeSet<Provider>,
    out: &mut BTreeMap<String, PluginInstallSource>,
) -> Result<(), String> {
    if pkg.has_plugins_key {
        for plugin_name in &pkg.plugins {
            validate_safe_relative_name(plugin_name, "plugin")?;
            let dir = content_root.join("plugins").join(plugin_name);
            if !dir.is_dir() || is_symlink(&dir) {
                return Err(format!(
                    "Plugin '{plugin_name}' declared by package '{}' is missing {}",
                    pkg.id,
                    dir.display()
                ));
            }
            out.insert(
                plugin_name.clone(),
                PluginInstallSource {
                    src_dir: dir,
                    providers: effective_providers.clone(),
                },
            );
        }
    } else {
        let plugins_root = content_root.join("plugins");
        if plugins_root.is_dir() && !is_symlink(&plugins_root) {
            let mut dirs: Vec<PathBuf> = fs::read_dir(&plugins_root)
                .map_err(|err| format!("Failed to read {}: {err}", plugins_root.display()))?
                .filter_map(|e| e.ok().map(|d| d.path()))
                .collect();
            dirs.sort();
            for child in dirs {
                if child.is_dir() && !is_symlink(&child) {
                    let name = child
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("")
                        .to_string();
                    validate_safe_relative_name(&name, "plugin")?;
                    out.insert(
                        name,
                        PluginInstallSource {
                            src_dir: child,
                            providers: effective_providers.clone(),
                        },
                    );
                }
            }
        }
    }
    Ok(())
}

fn rewrite_projected_skill_markdown(
    dest_dir: &Path,
    projected_skill: &str,
    src: &SkillInstallSource,
    group_info: &AssetGroupInfo,
    discovered_assets: &mut BTreeSet<String>,
) -> Result<(), String> {
    let mut md_files = Vec::new();
    collect_md_files(dest_dir, &mut md_files)?;
    md_files.sort();
    for md_file in md_files {
        let inner_rel = md_file
            .strip_prefix(dest_dir)
            .map_err(|e| format!("Failed to compute relative path: {e}"))?
            .to_string_lossy()
            .replace('\\', "/");
        let original = fs::read_to_string(&md_file)
            .map_err(|err| format!("Failed to read {}: {err}", md_file.display()))?;
        let mut updated = original.clone();
        if inner_rel == "SKILL.md" {
            updated =
                rewrite_skill_frontmatter(&updated, projected_skill, src.disable_model_invocation);
        }
        let src_rel = if src.is_root_skill {
            inner_rel.clone()
        } else {
            format!("skills/{}/{}", src.raw_skill, inner_rel)
        };
        let dest_rel = format!("skills/{projected_skill}/{inner_rel}");
        updated =
            rewrite_markdown_links(&updated, &src_rel, &dest_rel, group_info, discovered_assets);
        if updated != original {
            atomic_write_text(&md_file, &updated, 0o644)?;
        }
    }
    Ok(())
}

fn collect_md_files(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .map_err(|err| format!("Failed to read {}: {err}", dir.display()))?
        .filter_map(|e| e.ok().map(|d| d.path()))
        .collect();
    entries.sort();
    for p in entries {
        if is_symlink(&p) {
            continue;
        }
        if p.is_dir() {
            collect_md_files(&p, out)?;
        } else if p.is_file() && p.extension().and_then(|e| e.to_str()) == Some("md") {
            out.push(p);
        }
    }
    Ok(())
}

fn sync_user_package_assets(
    assets_root: &Path,
    group_info: &AssetGroupInfo,
    initial_assets: &BTreeSet<String>,
) -> Result<bool, String> {
    let mut pending: BTreeSet<String> = initial_assets
        .iter()
        .filter(|rel| {
            !is_excluded_asset_rel(rel)
                && is_within_root(
                    &group_info.content_root.join(rel),
                    &group_info.content_root_real,
                )
        })
        .cloned()
        .collect();
    if pending.is_empty() {
        return Ok(false);
    }

    ensure_safe_dir(assets_root)?;
    let dest_pkg_root = assets_root.join(&group_info.asset_dir_name);
    let tmp_pkg_root = assets_root.join(format!(
        ".{}.tmp.{}",
        group_info.asset_dir_name,
        crate::util::next_temp_suffix()
    ));
    ensure_safe_dir(&tmp_pkg_root)?;

    let mut copied_dirs: BTreeSet<String> = BTreeSet::new();
    let mut copied_files: BTreeSet<String> = BTreeSet::new();
    let mut rewritten_md: BTreeSet<String> = BTreeSet::new();

    let work_res = (|| -> Result<(), String> {
        for _pass in 0..5 {
            for rel in std::mem::take(&mut pending) {
                if is_excluded_asset_rel(&rel)
                    || copied_dirs
                        .iter()
                        .any(|d| rel == *d || rel.starts_with(&format!("{d}/")))
                    || copied_files.contains(&rel)
                {
                    continue;
                }
                let src = group_info.content_root.join(&rel);
                let dest = tmp_pkg_root.join(&rel);
                if !copy_asset_entry_safe(&src, &dest, &group_info.content_root_real)? {
                    continue;
                }
                if src.is_dir() {
                    copied_dirs.insert(rel);
                } else {
                    copied_files.insert(rel);
                }
            }

            let mut md_files = Vec::new();
            collect_md_files(&tmp_pkg_root, &mut md_files)?;
            md_files.sort();
            let mut discovered = BTreeSet::new();

            for md_file in md_files {
                let md_rel = md_file
                    .strip_prefix(&tmp_pkg_root)
                    .map_err(|e| format!("Failed to compute relative path: {e}"))?
                    .to_string_lossy()
                    .replace('\\', "/");
                if rewritten_md.contains(&md_rel) {
                    continue;
                }
                let src_md = group_info.content_root.join(&md_rel);
                if !src_md.is_file()
                    || is_symlink(&src_md)
                    || !is_within_root(&src_md, &group_info.content_root_real)
                {
                    rewritten_md.insert(md_rel);
                    continue;
                }
                let orig = fs::read_to_string(&src_md)
                    .map_err(|err| format!("Failed to read {}: {err}", src_md.display()))?;
                let updated = rewrite_markdown_links(
                    &orig,
                    &md_rel,
                    &format!("packages/{}/{}", group_info.asset_dir_name, md_rel),
                    group_info,
                    &mut discovered,
                );
                if updated != orig {
                    atomic_write_text(&md_file, &updated, 0o644)?;
                }
                rewritten_md.insert(md_rel);
            }

            let next_pending: BTreeSet<String> = discovered
                .into_iter()
                .filter(|rel| {
                    !is_excluded_asset_rel(rel)
                        && !copied_dirs
                            .iter()
                            .any(|d| rel == d || rel.starts_with(&format!("{d}/")))
                        && !copied_files.contains(rel)
                        && is_within_root(
                            &group_info.content_root.join(rel),
                            &group_info.content_root_real,
                        )
                })
                .collect();
            if next_pending.is_empty() {
                break;
            }
            pending = next_pending;
        }
        Ok(())
    })();

    if let Err(err) = work_res {
        let _ = fs::remove_dir_all(&tmp_pkg_root);
        return Err(err);
    }

    if is_symlink(&dest_pkg_root) {
        let _ = fs::remove_dir_all(&tmp_pkg_root);
        return Err(format!(
            "Refusing to overwrite symlinked directory: {}",
            dest_pkg_root.display()
        ));
    }
    let backup = if dest_pkg_root.exists() {
        let b = assets_root.join(format!(
            ".{}.old.{}",
            group_info.asset_dir_name,
            crate::util::next_temp_suffix()
        ));
        fs::rename(&dest_pkg_root, &b)
            .map_err(|err| format!("Failed to backup {}: {err}", dest_pkg_root.display()))?;
        Some(b)
    } else {
        None
    };
    if let Err(err) = fs::rename(&tmp_pkg_root, &dest_pkg_root) {
        if let Some(ref b) = backup {
            let _ = fs::rename(b, &dest_pkg_root);
        }
        let _ = fs::remove_dir_all(&tmp_pkg_root);
        return Err(format!(
            "Failed to swap {} into place: {err}",
            dest_pkg_root.display()
        ));
    }
    if let Some(b) = backup {
        let _ = fs::remove_dir_all(&b);
    }
    Ok(true)
}

fn copy_asset_entry_safe(src: &Path, dest: &Path, root_real: &Path) -> Result<bool, String> {
    if is_symlink(src) || !is_within_root(src, root_real) {
        return Ok(false);
    }
    if src.is_dir() {
        ensure_safe_dir(dest)?;
        let mut entries: Vec<PathBuf> = fs::read_dir(src)
            .map_err(|err| format!("Failed to read {}: {err}", src.display()))?
            .filter_map(|e| e.ok().map(|d| d.path()))
            .collect();
        entries.sort();
        for child in entries {
            let name = child
                .file_name()
                .ok_or_else(|| format!("Invalid child name: {}", child.display()))?;
            copy_asset_entry_safe(&child, &dest.join(name), root_real)?;
        }
        Ok(true)
    } else if src.is_file() {
        if let Some(parent) = dest.parent() {
            ensure_safe_dir(parent)?;
        }
        fs::copy(src, dest).map_err(|err| {
            format!(
                "Failed to copy {} to {}: {err}",
                src.display(),
                dest.display()
            )
        })?;
        Ok(true)
    } else {
        Ok(false)
    }
}
