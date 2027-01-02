use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use crate::formats::strip_quotes;
use crate::providers::Provider;
use crate::util::{
    atomic_write_text, is_symlink, is_valid_namespace, is_valid_package_name, is_within_root,
    normalize_posix_path, posix_relpath, sha256_hex, validate_safe_relative_name,
};

pub const VALID_CATEGORIES: &[&str] = &[
    "agent_profiles",
    "mcps",
    "skills",
    "agents",
    "rules",
    "custom_packages",
];

pub const MAX_AGENT_ITEM_NAME_LEN: usize = 64;

pub const EXCLUDED_ASSET_TOP_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    ".cursor-plugin",
    ".claude-plugin",
    ".codex-plugin",
    ".grok-plugin",
    ".github",
];

pub const EXCLUDED_ASSET_FILES: &[&str] = &["package.yaml"];

pub const ROOT_SKILL_EXCLUDED_TOP_ENTRIES: &[&str] = &[
    "package.yaml",
    "mcp.json",
    "agents.md",
    "agent.md",
    "rule.md",
    "skills",
    "agents",
    "rules",
    "plugins",
];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EntryOptions {
    pub autoload: Option<bool>,
    pub namespace: Option<String>,
    pub include: Option<Vec<String>>,
    pub disable_model_invocation: Option<bool>,
    pub providers: Option<BTreeSet<Provider>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageRef {
    pub category: String,
    pub name: String,
    pub options: EntryOptions,
}

impl PackageRef {
    pub fn id(&self) -> String {
        format!("{}/{}", self.category, self.name)
    }
}

#[derive(Debug, Clone)]
pub struct PackageManifest {
    pub id: String,
    pub name: String,
    pub category: String,
    pub dir: PathBuf,
    pub description: String,
    pub requires: Vec<String>,
    pub inherits: Vec<PackageRef>,
    pub source: String,
    pub revision: String,
    pub path: String,
    pub npm_package: String,
    pub skills: Vec<String>,
    pub has_skills_key: bool,
    pub agents: Vec<String>,
    pub has_agents_key: bool,
    pub rules: Vec<String>,
    pub has_rules_key: bool,
    pub plugins: Vec<String>,
    pub has_plugins_key: bool,
    pub mcp_disabled: bool,
    pub namespace: String,
    pub has_namespace_key: bool,
    pub autoload: bool,
    pub disable_model_invocation: Option<bool>,
    pub providers: Option<BTreeSet<Provider>>,
}

impl PackageManifest {
    pub fn allowed_projected_kinds(&self) -> &'static [&'static str] {
        match self.category.as_str() {
            "agent_profiles" => &["profile"],
            "mcps" => &["mcp"],
            "skills" => &["skills"],
            "agents" => &["agents"],
            "rules" => &["rules"],
            "custom_packages" => &["profile", "skills", "agents", "rules", "mcp", "plugins"],
            _ => &[],
        }
    }

    pub fn projects_kind(&self, kind: &str) -> bool {
        self.allowed_projected_kinds().contains(&kind)
    }

    pub fn resolve_content_root(&self, baked_root: &Path) -> Result<PathBuf, String> {
        if self.source.is_empty() {
            return Ok(self.dir.clone());
        }
        let key = format!("{}@{}#{}", self.source, self.revision, self.path);
        let hash = sha256_hex(key.as_bytes());
        let root = baked_root.join(&hash);
        if !root.is_dir() {
            return Err(format!(
                "External package '{}' is enabled but not baked at {}. Rebuild the container (devcontainer up --remove-existing-container).",
                self.id,
                root.display()
            ));
        }
        Ok(root)
    }
}

#[derive(Debug, Clone, Default)]
pub struct TargetConfig {
    pub target_package: Option<Vec<PackageRef>>,
}

pub fn category_allowed_options(category: &str) -> &'static [&'static str] {
    match category {
        "mcps" => &["autoload", "providers"],
        "skills" => &[
            "namespace",
            "include",
            "disable_model_invocation",
            "providers",
        ],
        "agents" => &["namespace", "include", "providers"],
        "rules" => &["namespace", "include", "providers"],
        "agent_profiles" => &["providers"],
        "custom_packages" => &["providers"],
        _ => &[],
    }
}

fn strip_inline_comment(line: &str) -> String {
    let mut in_single = false;
    let mut in_double = false;
    let mut escaped = false;
    let chars: Vec<char> = line.chars().collect();
    for (idx, &ch) in chars.iter().enumerate() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' && in_double {
            escaped = true;
            continue;
        }
        if ch == '\'' && !in_double {
            in_single = !in_single;
        } else if ch == '"' && !in_single {
            in_double = !in_double;
        } else if ch == '#'
            && !in_single
            && !in_double
            && (idx == 0 || matches!(chars[idx - 1], ' ' | '\t'))
        {
            return chars[..idx].iter().collect();
        }
    }
    line.to_string()
}

fn prepare_yaml_lines(path: &Path) -> Result<Vec<(usize, String, String)>, String> {
    if is_symlink(path) {
        return Err(format!(
            "Refusing to read symlinked YAML file: {}",
            path.display()
        ));
    }
    let content = fs::read_to_string(path)
        .map_err(|err| format!("Failed to read {}: {err}", path.display()))?;
    let mut out = Vec::new();
    for (idx, raw) in content.lines().enumerate() {
        let cleaned = strip_inline_comment(raw.trim_end_matches('\r'));
        let stripped = cleaned.trim().to_string();
        if !stripped.is_empty() {
            out.push((idx + 1, cleaned, stripped));
        }
    }
    Ok(out)
}

fn leading_space_count(line: &str, path: &Path, line_no: usize) -> Result<usize, String> {
    let mut count = 0;
    for ch in line.chars() {
        match ch {
            ' ' => count += 1,
            '\t' => {
                return Err(format!(
                    "Tab indentation is not supported at {}:{line_no}; use spaces",
                    path.display()
                ));
            }
            _ => break,
        }
    }
    Ok(count)
}

fn parse_bool(raw: &str, path: &Path, line_no: usize) -> Result<bool, String> {
    match strip_quotes(raw).to_ascii_lowercase().as_str() {
        "true" => Ok(true),
        "false" => Ok(false),
        other => Err(format!(
            "Invalid boolean {other:?} at {}:{line_no} (expected true or false)",
            path.display()
        )),
    }
}

fn parse_provider_list(
    items: &[String],
    path: &Path,
    line_no: usize,
) -> Result<BTreeSet<Provider>, String> {
    if items.is_empty() {
        return Err(format!(
            "Option 'providers' must list at least one provider at {}:{line_no}",
            path.display()
        ));
    }
    let mut out = BTreeSet::new();
    for raw in items {
        if raw.eq_ignore_ascii_case("all") {
            out.extend(Provider::ALL);
        } else {
            out.insert(
                Provider::parse(raw)
                    .map_err(|err| format!("{err} at {}:{line_no}", path.display()))?,
            );
        }
    }
    Ok(out)
}

fn parse_category_refs(
    entries: &[(usize, String, String)],
    start_idx: usize,
    base_indent: usize,
    path: &Path,
    key_name: &str,
) -> Result<(Vec<PackageRef>, usize), String> {
    let mut refs = Vec::new();
    let mut idx = start_idx;
    let mut cat_indent: Option<usize> = None;
    let mut seen_cats: BTreeSet<String> = BTreeSet::new();

    while idx < entries.len() {
        let (line_no, ref cleaned, ref stripped) = entries[idx];
        let indent = leading_space_count(cleaned, path, line_no)?;
        if indent <= base_indent {
            break;
        }
        match cat_indent {
            None => cat_indent = Some(indent),
            Some(expected) if indent != expected => {
                return Err(format!(
                    "Expected category heading indentation ({expected} spaces) at {}:{line_no}: {stripped}",
                    path.display()
                ));
            }
            _ => {}
        }
        if stripped.starts_with("- ") || !stripped.contains(':') {
            return Err(format!(
                "Entries under '{key_name}:' must be grouped by category at {}:{line_no}: {stripped}",
                path.display()
            ));
        }
        let (cat_raw, rest) = stripped.split_once(':').unwrap();
        let cat_name = cat_raw.trim().to_string();
        if !VALID_CATEGORIES.contains(&cat_name.as_str()) {
            return Err(format!(
                "Unknown category '{cat_name}' under '{key_name}:' at {}:{line_no} (expected one of: {})",
                path.display(),
                VALID_CATEGORIES.join(", ")
            ));
        }
        if !rest.trim().is_empty() {
            return Err(format!(
                "Category '{cat_name}:' under '{key_name}:' must have indented '- <package>' lines at {}:{line_no}",
                path.display()
            ));
        }
        if !seen_cats.insert(cat_name.clone()) {
            return Err(format!(
                "Duplicate category '{cat_name}' under '{key_name}:' at {}:{line_no}",
                path.display()
            ));
        }
        idx += 1;

        let cur_cat_indent = cat_indent.unwrap();
        let mut item_indent: Option<usize> = None;
        let items_start = refs.len();

        while idx < entries.len() {
            let (i_line, ref i_cleaned, ref i_stripped) = entries[idx];
            let i_indent = leading_space_count(i_cleaned, path, i_line)?;
            if i_indent <= cur_cat_indent {
                break;
            }
            match item_indent {
                None => item_indent = Some(i_indent),
                Some(expected) if i_indent != expected => {
                    return Err(format!(
                        "Expected package item indentation ({expected} spaces) at {}:{i_line}: {i_stripped}",
                        path.display()
                    ));
                }
                _ => {}
            }
            let Some(item_body_raw) = i_stripped.strip_prefix("- ") else {
                return Err(format!(
                    "Expected '- <package_name>' under '{cat_name}:' at {}:{i_line}: {i_stripped}",
                    path.display()
                ));
            };
            let item_body = item_body_raw.trim();
            let (pkg_name_raw, has_options) = if let Some(stem) = item_body.strip_suffix(':') {
                (stem.trim(), true)
            } else if item_body.contains(':') {
                return Err(format!(
                    "Put options on indented lines below '- <package>:' at {}:{i_line}: {i_stripped}",
                    path.display()
                ));
            } else {
                (item_body, false)
            };
            let pkg_name = strip_quotes(pkg_name_raw);
            if !is_valid_package_name(&pkg_name) {
                return Err(format!(
                    "Invalid package name '{pkg_name}' under '{cat_name}:' at {}:{i_line}",
                    path.display()
                ));
            }
            idx += 1;

            let mut options = EntryOptions::default();
            if has_options {
                let allowed = category_allowed_options(&cat_name);
                let cur_item_indent = item_indent.unwrap();
                let mut opt_indent: Option<usize> = None;
                let mut seen_opts: BTreeSet<String> = BTreeSet::new();
                while idx < entries.len() {
                    let (o_line, ref o_cleaned, ref o_stripped) = entries[idx];
                    let o_indent = leading_space_count(o_cleaned, path, o_line)?;
                    if o_indent <= cur_item_indent {
                        break;
                    }
                    match opt_indent {
                        None => opt_indent = Some(o_indent),
                        Some(expected) if o_indent != expected => {
                            return Err(format!(
                                "Expected option indentation ({expected} spaces) at {}:{o_line}: {o_stripped}",
                                path.display()
                            ));
                        }
                        _ => {}
                    }
                    let Some((ok, ov)) = o_stripped.split_once(':') else {
                        return Err(format!(
                            "Expected option 'key: value' at {}:{o_line}: {o_stripped}",
                            path.display()
                        ));
                    };
                    let opt_key = ok.trim().to_string();
                    let opt_val = ov.trim().to_string();
                    if !allowed.contains(&opt_key.as_str()) {
                        return Err(format!(
                            "Option '{opt_key}' is not allowed for '{cat_name}/{pkg_name}' at {}:{o_line} (allowed: {})",
                            path.display(),
                            allowed.join(", ")
                        ));
                    }
                    if !seen_opts.insert(opt_key.clone()) {
                        return Err(format!(
                            "Duplicate option '{opt_key}' for '{cat_name}/{pkg_name}' at {}:{o_line}",
                            path.display()
                        ));
                    }
                    idx += 1;

                    let cur_opt_indent = opt_indent.unwrap();
                    match opt_key.as_str() {
                        "autoload" => {
                            options.autoload = Some(parse_bool(&opt_val, path, o_line)?);
                        }
                        "disable_model_invocation" => {
                            options.disable_model_invocation =
                                Some(parse_bool(&opt_val, path, o_line)?);
                        }
                        "namespace" => {
                            let ns = strip_quotes(&opt_val);
                            if ns.is_empty() {
                                return Err(format!(
                                    "Option 'namespace' requires a kebab-case value or 'none' at {}:{o_line}",
                                    path.display()
                                ));
                            }
                            if ns.eq_ignore_ascii_case("none") {
                                options.namespace = Some(String::new());
                            } else if !is_valid_namespace(&ns) {
                                return Err(format!(
                                    "Invalid namespace {ns:?} at {}:{o_line} (expected lowercase kebab-case or 'none')",
                                    path.display()
                                ));
                            } else {
                                options.namespace = Some(ns);
                            }
                        }
                        "include" | "providers" => {
                            let items = parse_inline_or_block_list(
                                entries,
                                &mut idx,
                                &opt_val,
                                cur_opt_indent,
                                path,
                                &opt_key,
                            )?;
                            if opt_key == "include" {
                                if items.is_empty() {
                                    return Err(format!(
                                        "Option 'include' must list at least one item at {}:{o_line}",
                                        path.display()
                                    ));
                                }
                                for item in &items {
                                    validate_safe_relative_name(item, "include item")?;
                                }
                                options.include = Some(items);
                            } else {
                                options.providers =
                                    Some(parse_provider_list(&items, path, o_line)?);
                            }
                        }
                        _ => {}
                    }
                }
            }

            refs.push(PackageRef {
                category: cat_name.clone(),
                name: pkg_name,
                options,
            });
        }

        if refs.len() == items_start {
            return Err(format!(
                "Category '{cat_name}:' under '{key_name}:' has no packages at {}:{line_no}",
                path.display()
            ));
        }
    }

    Ok((refs, idx))
}

fn parse_inline_or_block_list(
    entries: &[(usize, String, String)],
    idx: &mut usize,
    inline_val: &str,
    parent_indent: usize,
    path: &Path,
    key_name: &str,
) -> Result<Vec<String>, String> {
    if !inline_val.is_empty() {
        let stripped = inline_val.trim();
        let inner = if stripped.starts_with('[') && stripped.ends_with(']') {
            &stripped[1..stripped.len() - 1]
        } else {
            stripped
        };
        let sep_items: Vec<String> = if inner.contains(',') {
            inner
                .split(',')
                .map(strip_quotes)
                .filter(|s| !s.is_empty())
                .collect()
        } else {
            inner
                .split_whitespace()
                .map(strip_quotes)
                .filter(|s| !s.is_empty())
                .collect()
        };
        return Ok(sep_items);
    }

    let mut items = Vec::new();
    let mut list_indent: Option<usize> = None;
    while *idx < entries.len() {
        let (l_line, ref l_cleaned, ref l_stripped) = entries[*idx];
        let l_indent = leading_space_count(l_cleaned, path, l_line)?;
        if l_indent <= parent_indent {
            break;
        }
        match list_indent {
            None => list_indent = Some(l_indent),
            Some(expected) if l_indent != expected => {
                return Err(format!(
                    "Expected list indentation ({expected} spaces) at {}:{l_line}: {l_stripped}",
                    path.display()
                ));
            }
            _ => {}
        }
        let Some(rest) = l_stripped.strip_prefix("- ") else {
            return Err(format!(
                "Expected '- <item>' under '{key_name}:' at {}:{l_line}: {l_stripped}",
                path.display()
            ));
        };
        let val = strip_quotes(rest);
        if !val.is_empty() {
            items.push(val);
        }
        *idx += 1;
    }
    Ok(items)
}

pub fn parse_package_manifest(
    path: &Path,
    category: &str,
    pkg_dir: &Path,
) -> Result<PackageManifest, String> {
    let entries = prepare_yaml_lines(path)?;
    let name = pkg_dir
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| format!("Invalid package folder: {}", pkg_dir.display()))?
        .to_string();
    if !is_valid_package_name(&name) {
        return Err(format!(
            "Invalid package folder name: {}",
            pkg_dir.display()
        ));
    }
    let id = format!("{category}/{name}");

    let mut description = String::new();
    let mut requires = Vec::new();
    let mut inherits = Vec::new();
    let mut source = String::new();
    let mut revision = String::new();
    let mut subpath = String::new();
    let mut npm_package = String::new();
    let mut skills = Vec::new();
    let mut has_skills_key = false;
    let mut agents = Vec::new();
    let mut has_agents_key = false;
    let mut rules = Vec::new();
    let mut has_rules_key = false;
    let mut plugins = Vec::new();
    let mut has_plugins_key = false;
    let mut mcp_disabled = false;
    let mut namespace = String::new();
    let mut has_namespace_key = false;
    let mut autoload = false;
    let mut has_autoload_key = false;
    let mut disable_model_invocation = None;
    let mut providers: Option<BTreeSet<Provider>> = None;

    let mut idx = 0;
    while idx < entries.len() {
        let (line_no, ref cleaned, ref stripped) = entries[idx];
        let indent = leading_space_count(cleaned, path, line_no)?;
        if indent != 0 {
            return Err(format!(
                "Unexpected indentation at {}:{line_no}: {stripped}",
                path.display()
            ));
        }
        let Some((raw_key, raw_val)) = stripped.split_once(':') else {
            return Err(format!(
                "Expected key: value at {}:{line_no}: {stripped}",
                path.display()
            ));
        };
        let key = raw_key.trim().to_string();
        let val = raw_val.trim().to_string();
        idx += 1;

        match key.as_str() {
            "inherits" => {
                if !val.is_empty() {
                    if strip_quotes(&val).eq_ignore_ascii_case("none") {
                        inherits = Vec::new();
                    } else {
                        return Err(format!(
                            "'inherits:' in {}:{line_no} must be grouped by category or set to 'none'",
                            path.display()
                        ));
                    }
                } else {
                    let (refs, next_idx) = parse_category_refs(&entries, idx, 0, path, "inherits")?;
                    inherits = refs;
                    idx = next_idx;
                }
            }
            "description" => description = strip_quotes(&val),
            "source" => source = strip_quotes(&val),
            "revision" => revision = strip_quotes(&val),
            "path" => subpath = strip_quotes(&val),
            "npm_package" => npm_package = strip_quotes(&val),
            "namespace" => {
                has_namespace_key = true;
                namespace = strip_quotes(&val);
            }
            "autoload" => {
                has_autoload_key = true;
                autoload = parse_bool(&val, path, line_no)?;
            }
            "disable_model_invocation" => {
                disable_model_invocation = Some(parse_bool(&val, path, line_no)?);
            }
            "mcp" => {
                let v = strip_quotes(&val);
                if v.eq_ignore_ascii_case("none") {
                    mcp_disabled = true;
                } else if !v.is_empty() {
                    return Err(format!(
                        "Invalid value {v:?} for 'mcp:' in {}:{line_no} (expected 'none')",
                        path.display()
                    ));
                }
            }
            "requires" => {
                requires =
                    parse_inline_or_block_list(&entries, &mut idx, &val, 0, path, "requires")?;
            }
            "skills" => {
                has_skills_key = true;
                let items =
                    parse_inline_or_block_list(&entries, &mut idx, &val, 0, path, "skills")?;
                skills = normalize_none_list(items);
            }
            "agents" => {
                has_agents_key = true;
                let items =
                    parse_inline_or_block_list(&entries, &mut idx, &val, 0, path, "agents")?;
                agents = normalize_none_list(items);
            }
            "rules" => {
                has_rules_key = true;
                let items = parse_inline_or_block_list(&entries, &mut idx, &val, 0, path, "rules")?;
                rules = normalize_none_list(items);
            }
            "plugins" => {
                has_plugins_key = true;
                let items =
                    parse_inline_or_block_list(&entries, &mut idx, &val, 0, path, "plugins")?;
                plugins = normalize_none_list(items);
            }
            "providers" => {
                let items =
                    parse_inline_or_block_list(&entries, &mut idx, &val, 0, path, "providers")?;
                providers = Some(parse_provider_list(&items, path, line_no)?);
            }
            _ => {
                // Consume any indented list lines under unknown/metadata keys without failing.
                if val.is_empty() {
                    while idx < entries.len() {
                        let (l_line, ref l_cleaned, _) = entries[idx];
                        if leading_space_count(l_cleaned, path, l_line)? == 0 {
                            break;
                        }
                        idx += 1;
                    }
                }
            }
        }
    }

    let manifest = PackageManifest {
        id: id.clone(),
        name,
        category: category.to_string(),
        dir: pkg_dir.to_path_buf(),
        description,
        requires,
        inherits,
        source,
        revision,
        path: subpath,
        npm_package,
        skills,
        has_skills_key,
        agents,
        has_agents_key,
        rules,
        has_rules_key,
        plugins,
        has_plugins_key,
        mcp_disabled,
        namespace,
        has_namespace_key,
        autoload,
        disable_model_invocation,
        providers,
    };

    if !manifest.skills.is_empty() && !manifest.projects_kind("skills") {
        return Err(format!(
            "'skills:' is not allowed in '{category}/' package '{id}'"
        ));
    }
    if !manifest.agents.is_empty() && !manifest.projects_kind("agents") {
        return Err(format!(
            "'agents:' is not allowed in '{category}/' package '{id}'"
        ));
    }
    if !manifest.rules.is_empty() && !manifest.projects_kind("rules") {
        return Err(format!(
            "'rules:' is not allowed in '{category}/' package '{id}'"
        ));
    }
    if !manifest.plugins.is_empty() && !manifest.projects_kind("plugins") {
        return Err(format!(
            "'plugins:' is not allowed in '{category}/' package '{id}'"
        ));
    }
    if has_autoload_key && !manifest.projects_kind("mcp") {
        return Err(format!(
            "'autoload:' is not allowed in '{category}/' package '{id}'"
        ));
    }
    if manifest.disable_model_invocation.is_some() && !manifest.projects_kind("skills") {
        return Err(format!(
            "'disable_model_invocation:' is not allowed in '{category}/' package '{id}'"
        ));
    }

    Ok(manifest)
}

fn normalize_none_list(items: Vec<String>) -> Vec<String> {
    if items.len() == 1 && items[0].eq_ignore_ascii_case("none") {
        Vec::new()
    } else {
        items
    }
}

pub type DiscoveredPackages = (BTreeMap<String, PackageManifest>, BTreeMap<String, String>);

pub fn discover_packages(packages_root: &Path) -> Result<DiscoveredPackages, String> {
    let mut packages = BTreeMap::new();
    let mut errors = BTreeMap::new();
    if !packages_root.is_dir() {
        return Ok((packages, errors));
    }
    if is_symlink(packages_root) {
        return Err(format!(
            "Refusing to scan symlinked packages directory: {}",
            packages_root.display()
        ));
    }

    for &category in VALID_CATEGORIES {
        let cat_dir = packages_root.join(category);
        if !cat_dir.is_dir() {
            continue;
        }
        if is_symlink(&cat_dir) {
            return Err(format!(
                "Refusing to scan symlinked category directory: {}",
                cat_dir.display()
            ));
        }
        let mut entries: Vec<PathBuf> = fs::read_dir(&cat_dir)
            .map_err(|err| format!("Failed to read {}: {err}", cat_dir.display()))?
            .filter_map(|e| e.ok().map(|d| d.path()))
            .collect();
        entries.sort();
        for pkg_dir in entries {
            if !pkg_dir.is_dir() {
                continue;
            }
            let manifest_path = pkg_dir.join("package.yaml");
            if !manifest_path.is_file() && !is_symlink(&manifest_path) {
                continue;
            }
            let pkg_name = pkg_dir
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_string();
            let pkg_id = format!("{category}/{pkg_name}");
            if is_symlink(&pkg_dir) {
                errors.insert(
                    pkg_id,
                    format!(
                        "Refusing to scan symlinked package directory: {}",
                        pkg_dir.display()
                    ),
                );
                continue;
            }
            match parse_package_manifest(&manifest_path, category, &pkg_dir) {
                Ok(manifest) => {
                    packages.insert(manifest.id.clone(), manifest);
                }
                Err(err) => {
                    errors.insert(pkg_id, err);
                }
            }
        }
    }
    Ok((packages, errors))
}

pub fn parse_target_config_file(path: &Path) -> Result<TargetConfig, String> {
    if is_symlink(path) {
        return Err(format!(
            "Refusing to read symlinked config file: {}",
            path.display()
        ));
    }
    if !path.is_file() {
        return Ok(TargetConfig::default());
    }
    let entries = prepare_yaml_lines(path)?;
    let mut result = TargetConfig::default();
    let mut idx = 0;
    while idx < entries.len() {
        let (line_no, ref cleaned, ref stripped) = entries[idx];
        let indent = leading_space_count(cleaned, path, line_no)?;
        if indent != 0 {
            return Err(format!(
                "Unexpected indentation at {}:{line_no}: {stripped}",
                path.display()
            ));
        }
        let Some((k, v)) = stripped.split_once(':') else {
            return Err(format!(
                "Expected key: value at {}:{line_no}: {stripped}",
                path.display()
            ));
        };
        let key = k.trim();
        let val = strip_quotes(v.trim());
        idx += 1;
        match key {
            "target_package" => {
                if !val.is_empty() {
                    if val.eq_ignore_ascii_case("none") {
                        result.target_package = Some(Vec::new());
                    } else {
                        return Err(format!(
                            "'target_package:' in {}:{line_no} must be grouped by category or set to 'none'",
                            path.display()
                        ));
                    }
                } else {
                    let (refs, next_idx) =
                        parse_category_refs(&entries, idx, 0, path, "target_package")?;
                    result.target_package = Some(refs);
                    idx = next_idx;
                }
            }
            other => {
                return Err(format!(
                    "Unexpected key '{other}' at {}:{line_no} (expected 'target_package')",
                    path.display()
                ));
            }
        }
    }
    Ok(result)
}

pub fn write_target_config_override(
    path: &Path,
    refs: &[PackageRef],
    header_comment: Option<&str>,
) -> Result<(), String> {
    let mut lines = Vec::new();
    if let Some(comment) = header_comment {
        for l in comment.lines() {
            lines.push(l.to_string());
        }
    } else {
        lines.push("# Machine-local agent package overrides (gitignored).".to_string());
        lines
            .push("# Managed manually or by `agent-config-sync localize` / `promote`.".to_string());
    }

    if refs.is_empty() {
        lines.push("target_package: none".to_string());
    } else {
        lines.push("target_package:".to_string());
        // Preserve category order in VALID_CATEGORIES while keeping declared item order within each category.
        let mut by_cat: BTreeMap<usize, Vec<&PackageRef>> = BTreeMap::new();
        for r in refs {
            let pos = VALID_CATEGORIES
                .iter()
                .position(|c| *c == r.category)
                .unwrap_or(VALID_CATEGORIES.len());
            by_cat.entry(pos).or_default().push(r);
        }
        for (_, items) in by_cat {
            let cat = &items[0].category;
            lines.push(format!("  {cat}:"));
            for item in items {
                let has_opts = item.options.autoload.is_some()
                    || item.options.namespace.is_some()
                    || item.options.include.is_some()
                    || item.options.disable_model_invocation.is_some()
                    || item.options.providers.is_some();
                if !has_opts {
                    lines.push(format!("    - {}", item.name));
                } else {
                    lines.push(format!("    - {}:", item.name));
                    if let Some(a) = item.options.autoload {
                        lines.push(format!(
                            "        autoload: {}",
                            if a { "true" } else { "false" }
                        ));
                    }
                    if let Some(ref ns) = item.options.namespace {
                        let ns_str = if ns.is_empty() { "none" } else { ns.as_str() };
                        lines.push(format!("        namespace: {ns_str}"));
                    }
                    if let Some(dmi) = item.options.disable_model_invocation {
                        lines.push(format!(
                            "        disable_model_invocation: {}",
                            if dmi { "true" } else { "false" }
                        ));
                    }
                    if let Some(ref inc) = item.options.include {
                        lines.push("        include:".to_string());
                        for name in inc {
                            lines.push(format!("          - {name}"));
                        }
                    }
                    if let Some(ref provs) = item.options.providers {
                        lines.push("        providers:".to_string());
                        for p in provs {
                            lines.push(format!("          - {}", p.as_str()));
                        }
                    }
                }
            }
        }
    }

    atomic_write_text(path, &(lines.join("\n") + "\n"), 0o644)
}

pub fn parse_env_target_packages(env_value: &str) -> Result<Vec<PackageRef>, String> {
    let mut refs = Vec::new();
    for tok in env_value.split_whitespace() {
        if tok.eq_ignore_ascii_case("none") {
            continue;
        }
        let Some((cat, name)) = tok.split_once('/') else {
            return Err(format!(
                "SUPER_PROJECTS_TARGET_PACKAGE entry '{tok}' must be '<category>/<name>'"
            ));
        };
        if !VALID_CATEGORIES.contains(&cat) || !is_valid_package_name(name) {
            return Err(format!(
                "Invalid SUPER_PROJECTS_TARGET_PACKAGE entry '{tok}'"
            ));
        }
        refs.push(PackageRef {
            category: cat.to_string(),
            name: name.to_string(),
            options: EntryOptions::default(),
        });
    }
    Ok(refs)
}

#[derive(Debug, Clone)]
pub struct ResolvedStep {
    pub pkg_id: String,
    pub options: EntryOptions,
    pub effective_providers: BTreeSet<Provider>,
}

pub fn resolve_package_steps(
    packages: &BTreeMap<String, PackageManifest>,
    target_refs: &[PackageRef],
    enabled_providers: &BTreeSet<Provider>,
) -> Result<Vec<ResolvedStep>, String> {
    let mut steps = Vec::new();
    let mut visiting: BTreeSet<String> = BTreeSet::new();
    let mut stack: Vec<String> = Vec::new();

    #[allow(clippy::too_many_arguments)]
    fn visit(
        pkg_id: &str,
        entry_options: EntryOptions,
        inherited_providers: Option<&BTreeSet<Provider>>,
        packages: &BTreeMap<String, PackageManifest>,
        enabled_providers: &BTreeSet<Provider>,
        visiting: &mut BTreeSet<String>,
        stack: &mut Vec<String>,
        steps: &mut Vec<ResolvedStep>,
    ) -> Result<(), String> {
        if visiting.contains(pkg_id) {
            let start = stack.iter().position(|s| s == pkg_id).unwrap_or(0);
            let mut cycle: Vec<&str> = stack[start..].iter().map(String::as_str).collect();
            cycle.push(pkg_id);
            return Err(format!(
                "Package inheritance cycle detected: {}",
                cycle.join(" -> ")
            ));
        }
        let pkg = packages
            .get(pkg_id)
            .ok_or_else(|| format!("Package '{pkg_id}' not found under packages/"))?;

        // Intersect provider filters: enabled_providers ∩ inherited_providers ∩ entry_options.providers ∩ pkg.providers.
        let mut effective = enabled_providers.clone();
        if let Some(inh) = inherited_providers {
            effective = effective.intersection(inh).copied().collect();
        }
        if let Some(ref opt_p) = entry_options.providers {
            effective = effective.intersection(opt_p).copied().collect();
        }
        if let Some(ref pkg_p) = pkg.providers {
            effective = effective.intersection(pkg_p).copied().collect();
        }

        visiting.insert(pkg_id.to_string());
        stack.push(pkg_id.to_string());

        let propagate_autoload = pkg.category == "mcps" && entry_options.autoload.is_some();
        for parent_ref in &pkg.inherits {
            let parent_id = parent_ref.id();
            if !packages.contains_key(&parent_id) {
                return Err(format!(
                    "Package '{pkg_id}' inherits unknown package '{parent_id}'"
                ));
            }
            let mut child_opts = parent_ref.options.clone();
            if propagate_autoload && parent_ref.category == "mcps" {
                child_opts.autoload = entry_options.autoload;
            }
            visit(
                &parent_id,
                child_opts,
                Some(&effective),
                packages,
                enabled_providers,
                visiting,
                stack,
                steps,
            )?;
        }

        stack.pop();
        visiting.remove(pkg_id);

        steps.push(ResolvedStep {
            pkg_id: pkg_id.to_string(),
            options: entry_options,
            effective_providers: effective,
        });
        Ok(())
    }

    for r in target_refs {
        visit(
            &r.id(),
            r.options.clone(),
            None,
            packages,
            enabled_providers,
            &mut visiting,
            &mut stack,
            &mut steps,
        )?;
    }
    Ok(steps)
}

pub fn resolve_package_namespace(
    pkg: &PackageManifest,
    entry_options: &EntryOptions,
) -> Result<String, String> {
    if let Some(ref ns) = entry_options.namespace {
        return Ok(ns.clone());
    }
    if !pkg.has_namespace_key {
        return Ok(pkg.name.replace('_', "-"));
    }
    if pkg.namespace.is_empty() || pkg.namespace.eq_ignore_ascii_case("none") {
        return Ok(String::new());
    }
    if !is_valid_namespace(&pkg.namespace) {
        return Err(format!(
            "Invalid namespace {:?} in package '{}' (expected lowercase kebab-case or 'none')",
            pkg.namespace, pkg.id
        ));
    }
    Ok(pkg.namespace.clone())
}

pub fn apply_namespace(raw_name: &str, namespace: &str) -> String {
    let candidate = if namespace.is_empty()
        || raw_name == namespace
        || raw_name.starts_with(&format!("{namespace}-"))
    {
        raw_name.to_string()
    } else {
        format!("{namespace}-{raw_name}")
    };
    if candidate.len() > MAX_AGENT_ITEM_NAME_LEN {
        let digest = &sha256_hex(candidate.as_bytes())[..8];
        let prefix = candidate[..MAX_AGENT_ITEM_NAME_LEN - 9].trim_end_matches('-');
        format!("{prefix}-{digest}")
    } else {
        candidate
    }
}

// ---- Relative Markdown link rewriting for projected skills & subagents ----

#[derive(Debug, Clone)]
pub struct AssetGroupInfo {
    pub content_root: PathBuf,
    pub content_root_real: PathBuf,
    pub namespace: String,
    pub asset_dir_name: String,
    pub skill_map: BTreeMap<String, String>,
    pub agent_map: BTreeMap<String, String>,
    pub root_skill_projected: Option<String>,
}

pub fn is_excluded_asset_rel(rel_path: &str) -> bool {
    let mut parts = rel_path.split('/');
    let Some(first) = parts.next() else {
        return true;
    };
    if EXCLUDED_ASSET_TOP_DIRS.contains(&first) {
        return true;
    }
    if parts.next().is_none() && EXCLUDED_ASSET_FILES.contains(&first) {
        return true;
    }
    false
}

fn split_url_parts(raw_url: &str) -> (&str, bool, &str) {
    let cut = raw_url.find('#').into_iter().chain(raw_url.find('?')).min();
    let (path_part, suffix) = match cut {
        Some(idx) => (&raw_url[..idx], &raw_url[idx..]),
        None => (raw_url, ""),
    };
    let had_trailing = path_part.ends_with('/') && path_part != "/";
    (path_part, had_trailing, suffix)
}

fn has_url_scheme(url: &str) -> bool {
    let Some((scheme, _)) = url.split_once(':') else {
        return false;
    };
    let mut chars = scheme.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_alphabetic()
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
}

/// Resolve a relative markdown URL from `src_rel` inside a package into a relative URL
/// from `dest_rel` under a root directory (e.g. `skills/<skill>/SKILL.md` -> `../../packages/<pkg>/...`).
pub fn resolve_relative_url(
    raw_url: &str,
    src_rel: &str,
    dest_rel: &str,
    group_info: &AssetGroupInfo,
    discovered_assets: &mut BTreeSet<String>,
    require_change: bool,
) -> String {
    if raw_url.is_empty()
        || has_url_scheme(raw_url)
        || raw_url.starts_with('/')
        || raw_url.starts_with('#')
        || raw_url.starts_with('?')
        || raw_url.contains('<')
        || raw_url.contains('>')
    {
        return raw_url.to_string();
    }

    let (path_part, had_trailing_slash, suffix) = split_url_parts(raw_url);
    if path_part.is_empty() {
        return raw_url.to_string();
    }

    let src_dir = match src_rel.rsplit_once('/') {
        Some((dir, _)) => dir,
        None => "",
    };
    let joined = if src_dir.is_empty() {
        path_part.to_string()
    } else {
        format!("{src_dir}/{path_part}")
    };
    let resolved_src = normalize_posix_path(&joined);
    if resolved_src == "."
        || resolved_src == ".."
        || resolved_src.starts_with("../")
        || resolved_src.starts_with('/')
    {
        return raw_url.to_string();
    }

    if !is_within_root(
        &group_info.content_root.join(&resolved_src),
        &group_info.content_root_real,
    ) {
        return raw_url.to_string();
    }

    let parts: Vec<&str> = resolved_src.split('/').collect();
    let top = parts[0];
    let dest_target_rel = if top == "skills" {
        if parts.len() < 2 {
            return raw_url.to_string();
        }
        let Some(projected_skill) = group_info.skill_map.get(parts[1]) else {
            return raw_url.to_string();
        };
        if parts.len() > 2 {
            format!("skills/{}/{}", projected_skill, parts[2..].join("/"))
        } else {
            format!("skills/{projected_skill}")
        }
    } else if top == "agents" {
        if parts.len() == 2 && parts[1].ends_with(".md") {
            let raw_agent = &parts[1][..parts[1].len() - 3];
            if !group_info.agent_map.contains_key(raw_agent) {
                return raw_url.to_string();
            }
            discovered_assets.insert(resolved_src.clone());
            format!("packages/{}/{}", group_info.asset_dir_name, resolved_src)
        } else {
            return raw_url.to_string();
        }
    } else if top == "plugins" {
        return raw_url.to_string();
    } else if let Some(ref root_skill) = group_info.root_skill_projected
        && !ROOT_SKILL_EXCLUDED_TOP_ENTRIES.contains(&top)
        && !is_excluded_asset_rel(&resolved_src)
    {
        format!("skills/{root_skill}/{resolved_src}")
    } else {
        if is_excluded_asset_rel(&resolved_src) {
            return raw_url.to_string();
        }
        discovered_assets.insert(resolved_src.clone());
        format!("packages/{}/{}", group_info.asset_dir_name, resolved_src)
    };

    let dest_dir = match dest_rel.rsplit_once('/') {
        Some((dir, _)) => dir,
        None => ".",
    };
    let mut new_rel = posix_relpath(&dest_target_rel, dest_dir);
    if had_trailing_slash && !new_rel.ends_with('/') {
        new_rel.push('/');
    }
    let new_url = format!("{new_rel}{suffix}");
    if require_change && new_url == raw_url {
        raw_url.to_string()
    } else {
        new_url
    }
}

pub fn rewrite_markdown_links(
    text: &str,
    src_rel: &str,
    dest_rel: &str,
    group_info: &AssetGroupInfo,
    discovered_assets: &mut BTreeSet<String>,
) -> String {
    let mut in_fence = false;
    let mut fence_char = '\0';
    let mut fence_len = 0usize;
    let mut out = String::with_capacity(text.len());

    for line in text.split_inclusive('\n') {
        let trimmed_start = line.trim_start_matches([' ', '\t']);
        if trimmed_start.starts_with("```") || trimmed_start.starts_with("~~~") {
            let fc = trimmed_start.chars().next().unwrap();
            let flen = trimmed_start.chars().take_while(|c| *c == fc).count();
            if !in_fence {
                in_fence = true;
                fence_char = fc;
                fence_len = flen;
            } else if fc == fence_char && flen >= fence_len {
                in_fence = false;
            }
            out.push_str(line);
            continue;
        }
        if in_fence {
            out.push_str(line);
            continue;
        }

        let mut updated =
            rewrite_inline_md_links(line, src_rel, dest_rel, group_info, discovered_assets);
        updated =
            rewrite_backtick_rel_paths(&updated, src_rel, dest_rel, group_info, discovered_assets);
        updated = rewrite_subagent_type_refs(&updated, &group_info.agent_map);
        out.push_str(&updated);
    }

    out
}

fn rewrite_inline_md_links(
    line: &str,
    src_rel: &str,
    dest_rel: &str,
    group_info: &AssetGroupInfo,
    discovered_assets: &mut BTreeSet<String>,
) -> String {
    let bytes = line.as_bytes();
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b']' && i + 1 < bytes.len() && bytes[i + 1] == b'(' {
            out.push_str("](");
            i += 2;
            let url_start = i;
            let has_angle = i < bytes.len() && bytes[i] == b'<';
            if has_angle {
                out.push('<');
                i += 1;
            }
            let inner_start = i;
            while i < bytes.len()
                && bytes[i] != b')'
                && !bytes[i].is_ascii_whitespace()
                && (!has_angle || bytes[i] != b'>')
            {
                i += 1;
            }
            let raw_url = &line[inner_start..i];
            if i > url_start && !raw_url.is_empty() {
                let rewritten = resolve_relative_url(
                    raw_url,
                    src_rel,
                    dest_rel,
                    group_info,
                    discovered_assets,
                    false,
                );
                out.push_str(&rewritten);
            }
        } else {
            let ch = line[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

fn rewrite_backtick_rel_paths(
    line: &str,
    src_rel: &str,
    dest_rel: &str,
    group_info: &AssetGroupInfo,
    discovered_assets: &mut BTreeSet<String>,
) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(open) = rest.find('`') {
        out.push_str(&rest[..=open]);
        rest = &rest[open + 1..];
        let Some(close) = rest.find('`') else {
            out.push_str(rest);
            return out;
        };
        let token = &rest[..close];
        if (token.starts_with("./") || token.starts_with("../"))
            && !token.contains(char::is_whitespace)
        {
            if !group_info.namespace.is_empty()
                && let Some(inner) = token
                    .strip_prefix("../")
                    .and_then(|s| s.strip_suffix("/SKILL.md"))
                && matches!(inner, "<name>" | "<skill>" | "<skill-name>")
            {
                out.push_str(&format!("../{}-{inner}/SKILL.md", group_info.namespace));
            } else {
                let rewritten = resolve_relative_url(
                    token,
                    src_rel,
                    dest_rel,
                    group_info,
                    discovered_assets,
                    true,
                );
                out.push_str(&rewritten);
            }
        } else {
            out.push_str(token);
        }
        out.push('`');
        rest = &rest[close + 1..];
    }
    out.push_str(rest);
    out
}

fn rewrite_subagent_type_refs(line: &str, agent_map: &BTreeMap<String, String>) -> String {
    let mut out = line.to_string();
    for (raw_agent, projected) in agent_map {
        if raw_agent == projected {
            continue;
        }
        for prefix in [
            format!("subagent_type: {raw_agent}"),
            format!("subagent_type: \"{raw_agent}\""),
            format!("subagent_type: '{raw_agent}'"),
            format!("subagent_type={raw_agent}"),
            format!("subagent_type=\"{raw_agent}\""),
            format!("subagent_type='{raw_agent}'"),
        ] {
            if out.contains(&prefix) {
                let repl = prefix.replacen(raw_agent, projected, 1);
                out = out.replace(&prefix, &repl);
            }
        }
    }
    out
}
