use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};

use crate::util::is_symlink;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    Antigravity,
    Claude,
    Codex,
    Cursor,
    Grok,
    Gemini,
    Vscode,
    T3,
}

impl Provider {
    pub const ALL: [Provider; 8] = [
        Provider::Antigravity,
        Provider::Claude,
        Provider::Codex,
        Provider::Cursor,
        Provider::Grok,
        Provider::Gemini,
        Provider::Vscode,
        Provider::T3,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Provider::Antigravity => "antigravity",
            Provider::Claude => "claude",
            Provider::Codex => "codex",
            Provider::Cursor => "cursor",
            Provider::Grok => "grok",
            Provider::Gemini => "gemini",
            Provider::Vscode => "vscode",
            Provider::T3 => "t3",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "antigravity" | "agy" => Ok(Provider::Antigravity),
            "claude" | "claude-code" | "claude_code" => Ok(Provider::Claude),
            "codex" => Ok(Provider::Codex),
            "cursor" => Ok(Provider::Cursor),
            "grok" | "grok-build" | "grok_build" => Ok(Provider::Grok),
            "gemini" | "gemini-cli" | "gemini_cli" => Ok(Provider::Gemini),
            "vscode" | "copilot" | "github-copilot" => Ok(Provider::Vscode),
            "t3" | "t3-code" | "t3_code" => Ok(Provider::T3),
            other => Err(format!(
                "Unknown provider {other:?} (expected one of: antigravity, claude, codex, cursor, grok, gemini, vscode, t3)"
            )),
        }
    }

    pub fn supports_kind(self, kind: AssetKind) -> bool {
        match self {
            Provider::T3 => kind == AssetKind::Mcp,
            _ => true,
        }
    }
}

impl std::fmt::Display for Provider {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AssetKind {
    Instruction,
    Rule,
    Skill,
    Agent,
    Mcp,
}

impl AssetKind {
    pub const ALL: [AssetKind; 5] = [
        AssetKind::Instruction,
        AssetKind::Rule,
        AssetKind::Skill,
        AssetKind::Agent,
        AssetKind::Mcp,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            AssetKind::Instruction => "instruction",
            AssetKind::Rule => "rule",
            AssetKind::Skill => "skill",
            AssetKind::Agent => "agent",
            AssetKind::Mcp => "mcp",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "instruction" | "instructions" | "profile" => Ok(AssetKind::Instruction),
            "rule" | "rules" => Ok(AssetKind::Rule),
            "skill" | "skills" => Ok(AssetKind::Skill),
            "agent" | "agents" | "subagent" | "subagents" => Ok(AssetKind::Agent),
            "mcp" | "mcps" | "mcp-server" | "mcp-servers" => Ok(AssetKind::Mcp),
            other => Err(format!(
                "Unknown asset kind {other:?} (expected one of: instruction, rule, skill, agent, mcp)"
            )),
        }
    }
}

impl std::fmt::Display for AssetKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Scope {
    Workspace,
    User,
}

impl Scope {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "workspace" | "project" | "repo" => Ok(Scope::Workspace),
            "user" | "global" | "home" => Ok(Scope::User),
            other => Err(format!(
                "Unknown scope {other:?} (expected workspace or user)"
            )),
        }
    }
}

#[derive(Debug, Clone)]
pub struct RuntimeContext {
    pub workspace_root: PathBuf,
    pub home_dir: PathBuf,
    pub claude_config_dir: PathBuf,
    pub codex_home: PathBuf,
    pub grok_home: PathBuf,
    pub t3_home: PathBuf,
    pub baked_packages_dir: PathBuf,
    pub state_dir: PathBuf,
    pub features: BTreeMap<String, String>,
    pub enabled_providers: BTreeSet<Provider>,
}

impl RuntimeContext {
    pub fn from_env(workspace_override: Option<PathBuf>) -> Result<Self, String> {
        let workspace_root = workspace_override
            .or_else(|| env::var_os("SUPER_PROJECTS_WORKSPACE").map(PathBuf::from))
            .unwrap_or_else(|| PathBuf::from("/workspaces"));
        let home_dir = env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/home/developer"));
        let claude_config_dir = env::var_os("CLAUDE_CONFIG_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home_dir.join(".claude"));
        let codex_home = env::var_os("CODEX_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home_dir.join(".codex"));
        let grok_home = env::var_os("GROK_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home_dir.join(".grok"));
        let t3_home = env::var_os("T3CODE_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home_dir.join(".t3"));
        let baked_packages_dir = env::var_os("SUPER_PROJECTS_BAKED_PACKAGES_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/opt/super-projects/agent-packages"));
        let state_dir = env::var_os("AGENT_CONFIG_SYNC_STATE_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home_dir.join(".local/share/agent-config-sync"));

        let features_path = workspace_root.join(
            ".devcontainer/config/feature_config/automated_configuration_processes/resolved-features.env",
        );
        let features = if features_path.is_file() {
            parse_resolved_features(&features_path)?
        } else {
            BTreeMap::new()
        };

        let enabled_providers = resolve_enabled_providers(
            &features,
            &home_dir,
            &claude_config_dir,
            &codex_home,
            &grok_home,
            &t3_home,
        )?;

        Ok(Self {
            workspace_root,
            home_dir,
            claude_config_dir,
            codex_home,
            grok_home,
            t3_home,
            baked_packages_dir,
            state_dir,
            features,
            enabled_providers,
        })
    }

    pub fn agents_config_root(&self) -> PathBuf {
        self.workspace_root.join(".devcontainer/config/agents")
    }

    pub fn packages_source_root(&self) -> PathBuf {
        self.agents_config_root().join("packages")
    }

    pub fn target_package_config_path(&self) -> PathBuf {
        self.agents_config_root().join("target_package.config.yaml")
    }

    pub fn target_package_override_path(&self) -> PathBuf {
        self.agents_config_root()
            .join("target_package.config.override.yaml")
    }

    pub fn managed_state_path(&self) -> PathBuf {
        self.state_dir.join("managed-user-packages.json")
    }

    pub fn feature_enabled(&self, key: &str) -> bool {
        self.features.get(key).map(|v| v == "true").unwrap_or(false)
    }

    // ---- User-global paths (Tier 1) ----

    pub fn user_root_for_provider(&self, provider: Provider) -> PathBuf {
        match provider {
            Provider::Antigravity => self.home_dir.join(".gemini/config"),
            Provider::Claude => self.claude_config_dir.clone(),
            Provider::Codex => self.codex_home.clone(),
            Provider::Cursor => self.home_dir.join(".cursor"),
            Provider::Grok => self.grok_home.clone(),
            Provider::Gemini => self.home_dir.join(".gemini"),
            Provider::Vscode => self.home_dir.join(".copilot"),
            Provider::T3 => self.t3_home.join("userdata"),
        }
    }

    pub fn user_skills_dir(&self, provider: Provider) -> Option<PathBuf> {
        match provider {
            Provider::T3 => None,
            other => Some(self.user_root_for_provider(other).join("skills")),
        }
    }

    pub fn user_packages_assets_dir(&self, provider: Provider) -> Option<PathBuf> {
        match provider {
            Provider::T3 => None,
            other => Some(self.user_root_for_provider(other).join("packages")),
        }
    }

    pub fn user_agents_dir(&self, provider: Provider) -> Option<PathBuf> {
        match provider {
            Provider::Antigravity => Some(self.home_dir.join(".gemini/config/agents")),
            Provider::Claude => Some(self.claude_config_dir.join("agents")),
            Provider::Codex => Some(self.codex_home.join("agents")),
            Provider::Cursor => Some(self.home_dir.join(".cursor/agents")),
            Provider::Grok => Some(self.grok_home.join("agents")),
            Provider::Gemini => Some(self.home_dir.join(".gemini/agents")),
            Provider::Vscode => self.user_vscode_prompt_dirs().into_iter().next(),
            Provider::T3 => None,
        }
    }

    pub fn user_rules_dir(&self, provider: Provider) -> Option<PathBuf> {
        match provider {
            Provider::Antigravity => Some(self.home_dir.join(".gemini/config/rules")),
            Provider::Claude => Some(self.claude_config_dir.join("rules")),
            Provider::Cursor => Some(self.home_dir.join(".cursor/rules")),
            Provider::Grok => Some(self.grok_home.join("rules")),
            Provider::Vscode => self.user_vscode_prompt_dirs().into_iter().next(),
            Provider::Codex | Provider::Gemini | Provider::T3 => None,
        }
    }

    pub fn user_instruction_file(&self, provider: Provider) -> Option<PathBuf> {
        match provider {
            Provider::Antigravity => Some(self.home_dir.join(".gemini/config/GEMINI.md")),
            Provider::Claude => Some(self.claude_config_dir.join("CLAUDE.md")),
            Provider::Codex => Some(self.codex_home.join("AGENTS.md")),
            Provider::Cursor => Some(
                self.home_dir
                    .join(".cursor/rules/super-projects-profile.mdc"),
            ),
            Provider::Grok => Some(self.grok_home.join("rules/super-projects-profile.md")),
            Provider::Gemini => Some(self.home_dir.join(".gemini/GEMINI.md")),
            Provider::Vscode => self
                .user_vscode_prompt_dirs()
                .into_iter()
                .next()
                .map(|dir| dir.join("super-projects-profile.instructions.md")),
            Provider::T3 => None,
        }
    }

    pub fn user_vscode_user_dirs(&self) -> Vec<PathBuf> {
        let mut dirs = Vec::new();
        let desktop_dir = self.home_dir.join(".config/Code/User");
        let server_dir = self.home_dir.join(".vscode-server/data/User");
        let want_desktop = self.feature_enabled("FEATURE_VSCODE")
            || desktop_dir.parent().is_some_and(|p| p.exists());
        let want_server = self.feature_enabled("FEATURE_VSCODE_REMOTE")
            || server_dir
                .parent()
                .and_then(|p| p.parent())
                .is_some_and(|p| p.exists());
        if want_server {
            dirs.push(server_dir);
        }
        if want_desktop {
            dirs.push(desktop_dir);
        }
        if dirs.is_empty() && self.enabled_providers.contains(&Provider::Vscode) {
            dirs.push(self.home_dir.join(".vscode-server/data/User"));
        }
        dirs
    }

    pub fn user_vscode_prompt_dirs(&self) -> Vec<PathBuf> {
        self.user_vscode_user_dirs()
            .into_iter()
            .map(|d| d.join("prompts"))
            .collect()
    }

    pub fn user_vscode_mcp_paths(&self) -> Vec<PathBuf> {
        self.user_vscode_user_dirs()
            .into_iter()
            .map(|d| d.join("mcp.json"))
            .collect()
    }

    pub fn user_mcp_path(&self, provider: Provider) -> Option<PathBuf> {
        match provider {
            Provider::Antigravity => Some(self.home_dir.join(".gemini/config/mcp_config.json")),
            Provider::Claude => Some(self.claude_config_dir.join(".claude.json")),
            Provider::Codex => Some(self.codex_home.join("config.toml")),
            Provider::Cursor => Some(self.home_dir.join(".cursor/mcp.json")),
            Provider::Grok => Some(self.grok_home.join("config.toml")),
            Provider::Gemini => Some(self.home_dir.join(".gemini/settings.json")),
            Provider::Vscode => self.user_vscode_mcp_paths().into_iter().next(),
            Provider::T3 => Some(self.t3_home.join("userdata/settings.json")),
        }
    }

    pub fn user_antigravity_plugins_dir(&self) -> PathBuf {
        self.home_dir.join(".gemini/config/plugins")
    }

    // ---- Workspace paths (Tier 2 — Git-tracked, never touched by install-packages) ----

    pub fn workspace_instruction_file(&self, provider: Provider) -> Option<PathBuf> {
        match provider {
            Provider::Antigravity => Some(self.workspace_root.join("GEMINI.md")),
            Provider::Claude => Some(self.workspace_root.join("CLAUDE.md")),
            Provider::Codex | Provider::Cursor | Provider::Grok => {
                Some(self.workspace_root.join("AGENTS.md"))
            }
            Provider::Gemini => Some(self.workspace_root.join("GEMINI.md")),
            Provider::Vscode => Some(self.workspace_root.join(".github/copilot-instructions.md")),
            Provider::T3 => None,
        }
    }

    pub fn workspace_shared_agents_md(&self) -> PathBuf {
        self.workspace_root.join("AGENTS.md")
    }

    pub fn workspace_rules_dir(&self, provider: Provider) -> Option<PathBuf> {
        match provider {
            Provider::Antigravity => Some(self.workspace_root.join(".agents/rules")),
            Provider::Claude => Some(self.workspace_root.join(".claude/rules")),
            Provider::Cursor => Some(self.workspace_root.join(".cursor/rules")),
            Provider::Grok => Some(self.workspace_root.join(".grok/rules")),
            Provider::Vscode => Some(self.workspace_root.join(".github/instructions")),
            Provider::Codex | Provider::Gemini | Provider::T3 => None,
        }
    }

    pub fn workspace_skills_dir(&self, provider: Provider) -> Option<PathBuf> {
        match provider {
            Provider::Antigravity | Provider::Codex => {
                Some(self.workspace_root.join(".agents/skills"))
            }
            Provider::Claude => Some(self.workspace_root.join(".claude/skills")),
            Provider::Cursor => Some(self.workspace_root.join(".cursor/skills")),
            Provider::Grok => Some(self.workspace_root.join(".grok/skills")),
            Provider::Gemini => Some(self.workspace_root.join(".gemini/skills")),
            Provider::Vscode => Some(self.workspace_root.join(".github/skills")),
            Provider::T3 => None,
        }
    }

    pub fn workspace_shared_skills_dir(&self) -> PathBuf {
        self.workspace_root.join(".agents/skills")
    }

    pub fn workspace_agents_dir(&self, provider: Provider) -> Option<PathBuf> {
        match provider {
            Provider::Antigravity => Some(self.workspace_root.join(".agents/agents")),
            Provider::Claude => Some(self.workspace_root.join(".claude/agents")),
            Provider::Codex => Some(self.workspace_root.join(".codex/agents")),
            Provider::Cursor => Some(self.workspace_root.join(".cursor/agents")),
            Provider::Grok => Some(self.workspace_root.join(".grok/agents")),
            Provider::Gemini => Some(self.workspace_root.join(".gemini/agents")),
            Provider::Vscode => Some(self.workspace_root.join(".github/agents")),
            Provider::T3 => None,
        }
    }

    pub fn workspace_mcp_path(&self, provider: Provider) -> Option<PathBuf> {
        match provider {
            Provider::Antigravity => Some(self.workspace_root.join(".agents/plugins")),
            Provider::Claude => Some(self.workspace_root.join(".mcp.json")),
            Provider::Codex => Some(self.workspace_root.join(".codex/config.toml")),
            Provider::Cursor => Some(self.workspace_root.join(".cursor/mcp.json")),
            Provider::Grok => Some(self.workspace_root.join(".grok/config.toml")),
            Provider::Gemini => Some(self.workspace_root.join(".gemini/settings.json")),
            Provider::Vscode => Some(self.workspace_root.join(".vscode/mcp.json")),
            Provider::T3 => Some(self.t3_home.join("userdata/settings.json")),
        }
    }

    pub fn workspace_claude_local_settings(&self) -> PathBuf {
        self.workspace_root.join(".claude/settings.local.json")
    }

    pub fn provider_rule_filename(provider: Provider, name: &str) -> String {
        match provider {
            Provider::Cursor => format!("{name}.mdc"),
            Provider::Vscode => format!("{name}.instructions.md"),
            _ => format!("{name}.md"),
        }
    }

    pub fn provider_agent_filename(provider: Provider, name: &str) -> String {
        match provider {
            Provider::Codex => format!("{name}.toml"),
            Provider::Vscode => format!("{name}.agent.md"),
            _ => format!("{name}.md"),
        }
    }
}

pub fn parse_resolved_features(path: &Path) -> Result<BTreeMap<String, String>, String> {
    if is_symlink(path) {
        return Err(format!(
            "Refusing to read symlinked feature file: {}",
            path.display()
        ));
    }
    let content = fs::read_to_string(path)
        .map_err(|err| format!("Failed to read {}: {err}", path.display()))?;
    let mut map = BTreeMap::new();
    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if key.is_empty()
            || !key
                .chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
        {
            continue;
        }
        map.insert(key.to_string(), value.trim().to_string());
    }
    Ok(map)
}

fn resolve_enabled_providers(
    features: &BTreeMap<String, String>,
    home_dir: &Path,
    claude_config_dir: &Path,
    codex_home: &Path,
    grok_home: &Path,
    t3_home: &Path,
) -> Result<BTreeSet<Provider>, String> {
    if let Ok(raw) = env::var("AGENT_CONFIG_SYNC_ENABLED_PROVIDERS") {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            let mut set = BTreeSet::new();
            for tok in trimmed.split([',', ' ']).filter(|s| !s.is_empty()) {
                if tok.eq_ignore_ascii_case("none") {
                    continue;
                }
                if tok.eq_ignore_ascii_case("all") {
                    set.extend(Provider::ALL);
                    continue;
                }
                set.insert(Provider::parse(tok)?);
            }
            return Ok(set);
        }
    }

    if !features.is_empty() {
        let is_on = |k: &str| features.get(k).map(|v| v == "true").unwrap_or(false);
        let mut set = BTreeSet::new();
        if is_on("FEATURE_ANTIGRAVITY")
            || is_on("FEATURE_ANTIGRAVITY_REMOTE")
            || is_on("FEATURE_ANTIGRAVITY_CLI")
        {
            set.insert(Provider::Antigravity);
        }
        if is_on("FEATURE_CLAUDE_CLI") || is_on("FEATURE_CLAUDE_DESKTOP") {
            set.insert(Provider::Claude);
        }
        if is_on("FEATURE_CODEX_CLI")
            || is_on("FEATURE_CHATGPT_DESKTOP")
            || is_on("FEATURE_VSCODE")
            || is_on("FEATURE_VSCODE_REMOTE")
            || is_on("FEATURE_CURSOR")
            || is_on("FEATURE_CURSOR_REMOTE")
            || is_on("FEATURE_ANTIGRAVITY")
            || is_on("FEATURE_ANTIGRAVITY_REMOTE")
        {
            set.insert(Provider::Codex);
        }
        if is_on("FEATURE_CURSOR")
            || is_on("FEATURE_CURSOR_REMOTE")
            || is_on("FEATURE_GROK_BUILD_CLI")
        {
            set.insert(Provider::Cursor);
        }
        if is_on("FEATURE_GROK_BUILD_CLI") {
            set.insert(Provider::Grok);
        }
        if is_on("FEATURE_GEMINI_CLI") {
            set.insert(Provider::Gemini);
        }
        if is_on("FEATURE_VSCODE") || is_on("FEATURE_VSCODE_REMOTE") {
            set.insert(Provider::Vscode);
        }
        if is_on("FEATURE_T3_CODE") || is_on("FEATURE_T3_CODE_DESKTOP") {
            set.insert(Provider::T3);
        }
        return Ok(set);
    }

    // Fallback when running standalone outside a resolved-features environment:
    // detect whichever provider home directories exist.
    let mut detected = BTreeSet::new();
    if home_dir.join(".gemini").is_dir() {
        detected.insert(Provider::Antigravity);
        detected.insert(Provider::Gemini);
    }
    if claude_config_dir.is_dir() {
        detected.insert(Provider::Claude);
    }
    if codex_home.is_dir() {
        detected.insert(Provider::Codex);
    }
    if home_dir.join(".cursor").is_dir() {
        detected.insert(Provider::Cursor);
    }
    if grok_home.is_dir() {
        detected.insert(Provider::Grok);
    }
    if home_dir.join(".vscode-server").is_dir()
        || home_dir.join(".config/Code").is_dir()
        || home_dir.join(".copilot").is_dir()
    {
        detected.insert(Provider::Vscode);
    }
    if t3_home.is_dir() {
        detected.insert(Provider::T3);
    }
    Ok(detected)
}
