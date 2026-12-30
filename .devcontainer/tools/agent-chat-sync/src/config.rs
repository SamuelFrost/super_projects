use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::cross_product::store_family;

pub const CANONICAL_SOURCE_FAMILIES: &[&str] = &[
    "claude",
    "codex",
    "grok",
    "cursor",
    "antigravity",
    "gemini",
    "t3",
];

pub const CANONICAL_TARGET_STORES: &[&str] = &[
    "claude",
    "codex",
    "grok",
    "cursor-cli",
    "cursor-acp",
    "antigravity-ide",
    "antigravity-cli",
    "gemini",
    "t3",
];

#[derive(Debug, Clone, Serialize)]
pub struct AgentChatSyncConfig {
    pub auto_sync: bool,
    pub create_projects: bool,
    pub time_budget: f64,
    pub wait_for_t3_seconds: f64,
    pub include_empty: bool,
    pub refresh_acp_threads: bool,
    pub allow_mixed_t3_import: bool,
    pub workspace: Option<String>,
}

impl Default for AgentChatSyncConfig {
    fn default() -> Self {
        Self {
            auto_sync: true,
            create_projects: true,
            time_budget: 90.0,
            wait_for_t3_seconds: 30.0,
            include_empty: false,
            refresh_acp_threads: false,
            allow_mixed_t3_import: false,
            workspace: None,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct SyncTargetMatrix {
    /// Directed rules keyed by normalized source key (family name like `cursor` or exact store
    /// like `cursor-ide`) -> concrete destination store (`claude`, `codex`, `grok`, `cursor-cli`,
    /// `cursor-acp`, `antigravity-ide`, `antigravity-cli`, `gemini`, `t3`) -> enabled.
    routes: BTreeMap<String, BTreeMap<String, bool>>,
    /// Source files loaded (for diagnostics / JSON reporting).
    pub loaded_files: Vec<String>,
}

impl SyncTargetMatrix {
    /// Build a matrix from explicit CLI `from_stores` and `to_stores` sets.
    pub fn from_store_sets(from_stores: &BTreeSet<String>, to_stores: &BTreeSet<String>) -> Self {
        let mut matrix = Self::default();
        for src in from_stores {
            let entry = matrix.routes.entry(src.clone()).or_default();
            for dst in to_stores {
                if dst != src {
                    entry.insert(dst.clone(), true);
                }
            }
        }
        matrix
    }

    /// Default permissive matrix enabling every installed agent to sync to every other installed agent.
    pub fn allow_all() -> Self {
        let mut matrix = Self::default();
        for &src_fam in CANONICAL_SOURCE_FAMILIES {
            let entry = matrix.routes.entry(src_fam.to_string()).or_default();
            for &dst in CANONICAL_TARGET_STORES {
                if src_fam == "t3" && dst == "t3" {
                    continue;
                }
                entry.insert(dst.to_string(), true);
            }
        }
        matrix
    }

    /// Load directed sync rules from combined `sync-targets.yaml` and optional
    /// `sync-targets.override.yaml` inside `config_dir`. Falls back to `allow_all()`
    /// when neither file exists.
    pub fn load_from_config_dir(config_dir: &Path) -> Result<Self, String> {
        let base_path = [
            config_dir.join("sync-targets.yaml"),
            config_dir.join("sync-targets.yml"),
        ]
        .into_iter()
        .find(|p| p.is_file());
        let override_path = [
            config_dir.join("sync-targets.override.yaml"),
            config_dir.join("sync-targets.override.yml"),
        ]
        .into_iter()
        .find(|p| p.is_file());

        if base_path.is_none() && override_path.is_none() {
            return Ok(Self::allow_all());
        }

        Self::load_from_files(base_path.as_deref(), override_path.as_deref())
    }

    /// Load directed sync rules from a combined `sync-targets.yaml` file plus an optional
    /// `sync-targets.override.yaml` file layered on top per source.
    pub fn load_from_files(
        base_file: Option<&Path>,
        override_file: Option<&Path>,
    ) -> Result<Self, String> {
        let mut matrix = Self::default();
        if let Some(base_path) = base_file {
            apply_sync_targets_yaml(base_path, &mut matrix.routes)?;
            matrix
                .loaded_files
                .push(base_path.to_string_lossy().into_owned());
        }
        if let Some(override_path) = override_file {
            apply_sync_targets_yaml(override_path, &mut matrix.routes)?;
            matrix
                .loaded_files
                .push(override_path.to_string_lossy().into_owned());
        }
        Ok(matrix)
    }

    /// Check whether conversations from `src_store` are allowed to sync into `dst_store`.
    pub fn allows(&self, src_store: &str, dst_store: &str) -> bool {
        let src_norm = normalize_store_runtime_id(src_store);
        let src_fam = store_family(&src_norm);
        let dst_norm = normalize_store_runtime_id(dst_store);
        let dst_fam = store_family(&dst_norm);

        // Exact source store entry (e.g. `cursor-ide:`) takes precedence over family (`cursor:`).
        if let Some(dst_map) = self.routes.get(src_norm.as_str()) {
            if let Some(&v) = dst_map.get(dst_norm.as_str()) {
                return v;
            }
            if let Some(&v) = dst_map.get(dst_fam) {
                return v;
            }
            if dst_fam == "antigravity"
                && dst_norm != "antigravity-ide"
                && let Some(&v) = dst_map.get("antigravity-cli")
            {
                return v;
            }
        }

        if src_fam != src_norm
            && let Some(dst_map) = self.routes.get(src_fam)
        {
            if let Some(&v) = dst_map.get(dst_norm.as_str()) {
                return v;
            }
            if let Some(&v) = dst_map.get(dst_fam) {
                return v;
            }
            if dst_fam == "antigravity"
                && dst_norm != "antigravity-ide"
                && let Some(&v) = dst_map.get("antigravity-cli")
            {
                return v;
            }
        }

        false
    }

    pub fn allows_any_to_t3(&self) -> bool {
        self.routes
            .values()
            .any(|dsts| dsts.get("t3").copied().unwrap_or(false))
    }

    pub fn has_any_enabled_route(&self) -> bool {
        self.routes
            .values()
            .any(|dsts| dsts.values().any(|&enabled| enabled))
    }

    /// Return the effective Cursor same-family sync direction (`cursor-cli` <-> `cursor-acp`).
    pub fn cursor_same_family_direction(&self) -> Option<&'static str> {
        let cli_to_acp = self.allows("cursor-cli", "cursor-acp");
        let acp_to_cli = self.allows("cursor-acp", "cursor-cli");
        match (cli_to_acp, acp_to_cli) {
            (true, true) => Some("two-way"),
            (true, false) => Some("to-t3"),
            (false, true) => Some("from-t3"),
            (false, false) => None,
        }
    }

    /// Return the effective Antigravity same-family sync direction (`antigravity-ide` <-> `antigravity-cli`).
    pub fn antigravity_same_family_direction(&self) -> Option<&'static str> {
        let ide_to_cli = self.allows("antigravity-ide", "antigravity-cli");
        let cli_to_ide = self.allows("antigravity-cli", "antigravity-ide");
        match (ide_to_cli, cli_to_ide) {
            (true, true) => Some("two-way"),
            (true, false) => Some("to-t3"),
            (false, true) => Some("from-t3"),
            (false, false) => None,
        }
    }

    /// All source stores among `installed` that have at least one enabled outgoing target.
    pub fn active_sources(&self, installed: &BTreeSet<String>) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        for src in installed {
            if CANONICAL_TARGET_STORES
                .iter()
                .any(|dst| *dst != src.as_str() && self.allows(src, dst))
                || installed
                    .iter()
                    .any(|dst| dst != src && self.allows(src, dst))
            {
                out.insert(src.clone());
            }
        }
        out
    }

    /// All destination stores among `installed` that are targeted by at least one enabled source.
    pub fn active_targets(&self, installed: &BTreeSet<String>) -> BTreeSet<String> {
        let mut out = BTreeSet::new();
        for dst in installed {
            if installed
                .iter()
                .any(|src| src != dst && self.allows(src, dst))
            {
                out.insert(dst.clone());
            }
        }
        out
    }

    /// Return a clean JSON summary of enabled directed pairs for reporting.
    pub fn enabled_pairs_summary(&self) -> BTreeMap<String, Vec<String>> {
        let mut out = BTreeMap::new();
        for (src, dsts) in &self.routes {
            let enabled: Vec<String> = dsts
                .iter()
                .filter_map(|(k, &v)| if v { Some(k.clone()) } else { None })
                .collect();
            if !enabled.is_empty() {
                out.insert(src.clone(), enabled);
            }
        }
        out
    }
}

pub struct LoadedConfigBundle {
    pub config_dir: PathBuf,
    pub config: AgentChatSyncConfig,
    pub matrix: SyncTargetMatrix,
}

/// Auto-discover `.devcontainer/config/agent-chat-sync` when no explicit `--config-dir` was given:
/// checks `AGENT_CHAT_SYNC_CONFIG_DIR`, then `<cwd>/.devcontainer/config/agent-chat-sync`.
pub fn auto_discover_config_dir() -> Option<PathBuf> {
    if let Some(env_dir) = std::env::var_os("AGENT_CHAT_SYNC_CONFIG_DIR").filter(|v| !v.is_empty())
    {
        let p = PathBuf::from(env_dir);
        if p.is_dir() {
            return Some(p);
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        let candidate = cwd
            .join(".devcontainer")
            .join("config")
            .join("agent-chat-sync");
        if candidate.join("sync-targets.yaml").is_file()
            || candidate.join("sync-targets.yml").is_file()
            || candidate.join("sync-targets.override.yaml").is_file()
            || candidate.join("sync-targets.override.yml").is_file()
            || candidate.join("agent-chat-sync.config.yaml").is_file()
        {
            return Some(candidate);
        }
    }
    None
}

pub fn load_config_bundle(config_dir: &Path) -> Result<LoadedConfigBundle, String> {
    let mut cfg = AgentChatSyncConfig::default();
    let base_cfg = config_dir.join("agent-chat-sync.config.yaml");
    if base_cfg.is_file() {
        apply_main_config_file(&base_cfg, &mut cfg)?;
    }
    let override_cfg = config_dir.join("agent-chat-sync.config.override.yaml");
    if override_cfg.is_file() {
        apply_main_config_file(&override_cfg, &mut cfg)?;
    }

    let matrix = SyncTargetMatrix::load_from_config_dir(config_dir)?;

    Ok(LoadedConfigBundle {
        config_dir: config_dir.to_path_buf(),
        config: cfg,
        matrix,
    })
}

fn normalize_store_runtime_id(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "claude-code" | "claude_code" | "claudeagent" => "claude".to_string(),
        "grok-build" | "grok_build" | "grok-cli" | "grok_build_cli" | "grokbot" => {
            "grok".to_string()
        }
        "cursor-transcripts" | "cursor_transcripts" | "cursor_ide" => "cursor-ide".to_string(),
        "cursor_cli" => "cursor-cli".to_string(),
        "cursor_acp" => "cursor-acp".to_string(),
        "cursor_sdk" => "cursor-sdk".to_string(),
        "cursor_desktop" => "cursor-desktop".to_string(),
        "antigravity_ide" => "antigravity-ide".to_string(),
        "antigravity_cli" => "antigravity-cli".to_string(),
        "gemini-cli" | "gemini_cli" => "gemini".to_string(),
        "t3-code" | "t3_code" => "t3".to_string(),
        other => other.to_string(),
    }
}

fn normalize_source_key(raw: &str) -> Result<String, String> {
    let norm = normalize_store_runtime_id(raw);
    match norm.as_str() {
        "claude" | "codex" | "grok" | "cursor" | "cursor-cli" | "cursor-acp" | "cursor-ide"
        | "cursor-sdk" | "cursor-desktop" | "antigravity" | "antigravity-ide"
        | "antigravity-cli" | "gemini" | "t3" => Ok(norm),
        other => Err(format!(
            "Unknown sync-targets source {other:?} (expected one of claude, codex, grok, cursor, cursor-cli, cursor-acp, cursor-ide, cursor-sdk, cursor-desktop, antigravity, antigravity-ide, antigravity-cli, gemini, t3)"
        )),
    }
}

fn expand_target_key(raw: &str) -> Result<Vec<&'static str>, String> {
    let norm = normalize_store_runtime_id(raw);
    match norm.as_str() {
        "claude" => Ok(vec!["claude"]),
        "codex" => Ok(vec!["codex"]),
        "grok" => Ok(vec!["grok"]),
        "cursor" | "cursor-agent" => Ok(vec!["cursor-cli", "cursor-acp"]),
        "cursor-cli" => Ok(vec!["cursor-cli"]),
        "cursor-acp" => Ok(vec!["cursor-acp"]),
        "antigravity" => Ok(vec!["antigravity-ide", "antigravity-cli"]),
        "antigravity-ide" => Ok(vec!["antigravity-ide"]),
        "antigravity-cli" => Ok(vec!["antigravity-cli"]),
        "gemini" => Ok(vec!["gemini"]),
        "t3" => Ok(vec!["t3"]),
        other => Err(format!(
            "Unknown sync target {other:?} (expected claude, codex, grok, cursor, cursor-cli, cursor-acp, antigravity, antigravity-ide, antigravity-cli, gemini, t3)"
        )),
    }
}

fn parse_yaml_scalar(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix('"') {
        let mut out = String::new();
        let mut chars = rest.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                if let Some(nxt) = chars.next() {
                    out.push(nxt);
                }
            } else if c == '"' {
                return out;
            } else {
                out.push(c);
            }
        }
        return out;
    }
    if let Some(rest) = trimmed.strip_prefix('\'') {
        let mut out = String::new();
        let mut chars = rest.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '\'' {
                if chars.peek() == Some(&'\'') {
                    chars.next();
                    out.push('\'');
                } else {
                    return out;
                }
            } else {
                out.push(c);
            }
        }
        return out;
    }
    if trimmed.starts_with('#') {
        return String::new();
    }
    // Strip unquoted trailing `# comment`.
    let no_comment = match trimmed.find(" #").or_else(|| trimmed.find("\t#")) {
        Some(idx) => &trimmed[..idx],
        None => trimmed,
    };
    no_comment.trim().to_string()
}

fn parse_yaml_bool(path: &Path, lineno: usize, key: &str, val: &str) -> Result<bool, String> {
    match val {
        "true" => Ok(true),
        "false" => Ok(false),
        other => Err(format!(
            "{}:{lineno}: invalid boolean {other:?} for {key} (expected true or false)",
            path.display()
        )),
    }
}

fn apply_main_config_file(path: &Path, cfg: &mut AgentChatSyncConfig) -> Result<(), String> {
    let text =
        fs::read_to_string(path).map_err(|e| format!("read config {}: {e}", path.display()))?;
    for (idx, raw_line) in text.lines().enumerate() {
        let lineno = idx + 1;
        let line = raw_line.trim_end_matches('\r');
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((raw_key, raw_val)) = trimmed.split_once(':') else {
            return Err(format!(
                "{}:{lineno}: expected `key: value`",
                path.display()
            ));
        };
        let key = raw_key.trim();
        let val = parse_yaml_scalar(raw_val);
        match key {
            "auto_sync" => cfg.auto_sync = parse_yaml_bool(path, lineno, key, &val)?,
            "create_projects" => cfg.create_projects = parse_yaml_bool(path, lineno, key, &val)?,
            "include_empty" => cfg.include_empty = parse_yaml_bool(path, lineno, key, &val)?,
            "refresh_acp_threads" => {
                cfg.refresh_acp_threads = parse_yaml_bool(path, lineno, key, &val)?
            }
            "allow_mixed_t3_import" => {
                cfg.allow_mixed_t3_import = parse_yaml_bool(path, lineno, key, &val)?
            }
            "time_budget" => {
                let v: f64 = val.parse().map_err(|_| {
                    format!(
                        "{}:{lineno}: invalid number {val:?} for time_budget",
                        path.display()
                    )
                })?;
                if !v.is_finite() || v < 0.0 {
                    return Err(format!(
                        "{}:{lineno}: time_budget must be >= 0",
                        path.display()
                    ));
                }
                cfg.time_budget = v;
            }
            "wait_for_t3_seconds" => {
                let v: f64 = val.parse().map_err(|_| {
                    format!(
                        "{}:{lineno}: invalid number {val:?} for wait_for_t3_seconds",
                        path.display()
                    )
                })?;
                if !v.is_finite() || v < 0.0 {
                    return Err(format!(
                        "{}:{lineno}: wait_for_t3_seconds must be >= 0",
                        path.display()
                    ));
                }
                cfg.wait_for_t3_seconds = v;
            }
            "workspace" => {
                cfg.workspace = if val.is_empty() { None } else { Some(val) };
            }
            other => {
                return Err(format!(
                    "{}:{lineno}: unknown config key {other:?}",
                    path.display()
                ));
            }
        }
    }
    Ok(())
}

fn apply_sync_targets_yaml(
    path: &Path,
    routes: &mut BTreeMap<String, BTreeMap<String, bool>>,
) -> Result<(), String> {
    let text = fs::read_to_string(path)
        .map_err(|e| format!("read sync-targets file {}: {e}", path.display()))?;
    let mut current_source: Option<String> = None;
    let mut expected_child_indent: Option<usize> = None;

    for (idx, raw_line) in text.lines().enumerate() {
        let lineno = idx + 1;
        let line = raw_line.trim_end_matches('\r');
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }

        let leading = line.len() - line.trim_start_matches([' ', '\t']).len();
        if line[..leading].contains('\t') {
            return Err(format!(
                "{}:{lineno}: tab indentation is not supported; use spaces",
                path.display()
            ));
        }

        if leading == 0 {
            let Some((raw_key, raw_rest)) = line.split_once(':') else {
                return Err(format!(
                    "{}:{lineno}: expected `<source>:` mapping header",
                    path.display()
                ));
            };
            let source_key = normalize_source_key(raw_key.trim())
                .map_err(|e| format!("{}:{lineno}: {e}", path.display()))?;
            let rest = parse_yaml_scalar(raw_rest);
            if rest.is_empty() {
                routes.entry(source_key.clone()).or_default();
                current_source = Some(source_key);
                expected_child_indent = None;
            } else if rest == "{}" {
                routes.entry(source_key).or_default();
                current_source = None;
                expected_child_indent = None;
            } else {
                return Err(format!(
                    "{}:{lineno}: expected nested `<target>: true|false` entries under `{source_key}:` (got {rest:?})",
                    path.display()
                ));
            }
            continue;
        }

        let Some(source_key) = current_source.as_deref() else {
            return Err(format!(
                "{}:{lineno}: unexpected indented entry before any top-level `<source>:` key",
                path.display()
            ));
        };

        if let Some(expected) = expected_child_indent {
            if leading != expected {
                return Err(format!(
                    "{}:{lineno}: inconsistent indentation under `{source_key}:` (expected {expected} spaces, got {leading})",
                    path.display()
                ));
            }
        } else {
            expected_child_indent = Some(leading);
        }

        let Some((raw_key, raw_val)) = trimmed.split_once(':') else {
            return Err(format!(
                "{}:{lineno}: expected `<target>: true|false`",
                path.display()
            ));
        };
        let key = raw_key.trim();
        let val = parse_yaml_scalar(raw_val);
        let enabled = parse_yaml_bool(path, lineno, key, &val)?;
        let targets = routes.entry(source_key.to_string()).or_default();
        match key {
            "enabled" => {
                if !enabled {
                    for &t in CANONICAL_TARGET_STORES {
                        targets.insert(t.to_string(), false);
                    }
                }
            }
            "default" => {
                for &t in CANONICAL_TARGET_STORES {
                    targets.insert(t.to_string(), enabled);
                }
            }
            other => {
                let expanded = expand_target_key(other)
                    .map_err(|e| format!("{}:{lineno}: {e}", path.display()))?;
                for target in expanded {
                    targets.insert(target.to_string(), enabled);
                }
            }
        }
    }
    Ok(())
}
