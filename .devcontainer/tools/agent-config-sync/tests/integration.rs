use agent_config_sync::formats::read_provider_mcps;
use agent_config_sync::inspect::run_inspect;
use agent_config_sync::localize::{LocalizeRequest, PromoteRequest, run_localize, run_promote};
use agent_config_sync::providers::{AssetKind, Provider, RuntimeContext, Scope};
use agent_config_sync::sync::{SyncRequest, run_sync};
use agent_config_sync::user_install::run_install_packages;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TEST_DIR_SEQ: AtomicU64 = AtomicU64::new(0);

struct TestEnv {
    root: PathBuf,
    workspace: PathBuf,
    home: PathBuf,
    ctx: RuntimeContext,
}

impl TestEnv {
    fn new(name: &str, enabled_providers: &[Provider]) -> Self {
        let id = TEST_DIR_SEQ.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "agent-config-sync-test-{name}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&root);
        let workspace = root.join("workspaces");
        let home = root.join("home");
        fs::create_dir_all(workspace.join(".devcontainer/config/agents/packages")).unwrap();
        fs::create_dir_all(home.join(".gemini/config")).unwrap();
        fs::create_dir_all(home.join(".claude")).unwrap();
        fs::create_dir_all(home.join(".codex")).unwrap();
        fs::create_dir_all(home.join(".cursor")).unwrap();
        fs::create_dir_all(home.join(".grok")).unwrap();
        fs::create_dir_all(home.join(".copilot")).unwrap();
        fs::create_dir_all(home.join(".vscode-server/data/User")).unwrap();
        fs::create_dir_all(home.join(".t3/userdata")).unwrap();

        let mut features = BTreeMap::new();
        features.insert("FEATURE_USE_AGENTS_PACKAGE".to_string(), "true".to_string());
        features.insert("FEATURE_T3_CODE".to_string(), "true".to_string());
        features.insert("FEATURE_ANTIGRAVITY_CLI".to_string(), "true".to_string());
        features.insert("FEATURE_GROK_BUILD_CLI".to_string(), "true".to_string());
        features.insert("FEATURE_VSCODE_REMOTE".to_string(), "true".to_string());

        let ctx = RuntimeContext {
            workspace_root: workspace.clone(),
            home_dir: home.clone(),
            claude_config_dir: home.join(".claude"),
            codex_home: home.join(".codex"),
            grok_home: home.join(".grok"),
            t3_home: home.join(".t3"),
            baked_packages_dir: root.join("baked"),
            state_dir: home.join(".local/share/agent-config-sync"),
            features,
            enabled_providers: enabled_providers.iter().copied().collect(),
        };

        Self {
            root,
            workspace,
            home,
            ctx,
        }
    }

    fn write(&self, rel: &str, content: &str) {
        let p = self.workspace.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(p, content).unwrap();
    }

    fn write_home(&self, rel: &str, content: &str) {
        let p = self.home.join(rel);
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(p, content).unwrap();
    }
}

impl Drop for TestEnv {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn read_str(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_else(|e| panic!("failed reading {}: {e}", path.display()))
}

#[test]
fn test_user_global_package_install_never_touches_workspace_and_respects_provider_filters() {
    let env = TestEnv::new("install", &Provider::ALL);

    // Pre-existing workspace files (tracked repo AGENTS.md + /learn skill) must NEVER be touched.
    env.write(
        "AGENTS.md",
        "# Tracked Workspace AGENTS.md\nDo not modify.\n",
    );
    env.write(
        ".agents/skills/my-learn-skill/SKILL.md",
        "---\nname: my-learn-skill\ndescription: User learned skill\n---\nKeep me untouched.\n",
    );

    // Pre-existing user-global settings/comments/OAuth state must be preserved.
    env.write_home(
        ".codex/config.toml",
        "# My custom Codex comment\nmodel = \"gpt-5\"\n\n[mcp_servers.user-custom]\nurl = \"https://custom.example/mcp\"\n",
    );
    env.write_home(
        ".t3/userdata/settings.json",
        r#"{
  "mcpServers": {
    "personal-mcp": { "url": "https://personal.example/mcp", "enabled": true },
    "demo-mcp": { "url": "https://old.example/mcp", "enabled": true, "oauth": { "token": "keep" } }
  }
}
"#,
    );

    // Author sample packages across skills, agents, rules, and mcps.
    env.write(
        ".devcontainer/config/agents/packages/skills/demo_skills/package.yaml",
        "description: Demo skills\n",
    );
    env.write(
        ".devcontainer/config/agents/packages/skills/demo_skills/docs/guide.md",
        "# Guide\nReference guide.\n",
    );
    env.write(
        ".devcontainer/config/agents/packages/skills/demo_skills/skills/helper/SKILL.md",
        "---\nname: helper\ndescription: Helper skill\n---\nSee [guide](../../docs/guide.md).\n",
    );

    env.write(
        ".devcontainer/config/agents/packages/agents/demo_agents/package.yaml",
        "description: Demo subagent\n",
    );
    env.write(
        ".devcontainer/config/agents/packages/agents/demo_agents/agents/reviewer.md",
        "---\nname: reviewer\ndescription: Strict read-only reviewer\nmodel: sonnet\nreadonly: true\ntools: Read, Grep, Bash\n---\nReview carefully.\n",
    );

    env.write(
        ".devcontainer/config/agents/packages/rules/demo_rules/package.yaml",
        "description: Demo scoped rule\nnamespace: none\n",
    );
    env.write(
        ".devcontainer/config/agents/packages/rules/demo_rules/rules/rust-style.md",
        "---\ntrigger: glob\ndescription: Rust style rule\nglobs: \"**/*.rs\"\n---\nRun cargo fmt.\n",
    );

    env.write(
        ".devcontainer/config/agents/packages/mcps/demo_mcp/package.yaml",
        "description: Demo MCP\nautoload: true\n",
    );
    env.write(
        ".devcontainer/config/agents/packages/mcps/demo_mcp/mcp.json",
        r#"{
  "mcpServers": {
    "demo-mcp": {
      "displayName": "Demo MCP",
      "description": "Demo server",
      "antigravityServerKey": "mcp",
      "type": "stdio",
      "command": ".devcontainer/scripts/shell/chrome-devtools-mcp",
      "args": ["browsing"],
      "toolTimeoutSec": 120
    }
  }
}
"#,
    );

    // Target config: demo_skills & demo_agents & demo_rules for all providers,
    // but demo_mcp restricted strictly to claude, antigravity, and t3!
    env.write(
        ".devcontainer/config/agents/target_package.config.yaml",
        r#"target_package:
  skills:
    - demo_skills
  agents:
    - demo_agents
  rules:
    - demo_rules
  mcps:
    - demo_mcp:
        autoload: true
        providers:
          - claude
          - antigravity
          - t3
"#,
    );

    let summary = run_install_packages(&env.ctx, false).unwrap();
    assert_eq!(summary.action, "installed");
    assert_eq!(summary.installed_skills, 1);
    assert_eq!(summary.installed_agents, 1);
    assert_eq!(summary.installed_rules, 1);
    assert_eq!(summary.installed_mcps, 1);

    // 1. Workspace files were NEVER touched or generated.
    assert_eq!(
        read_str(&env.workspace.join("AGENTS.md")),
        "# Tracked Workspace AGENTS.md\nDo not modify.\n"
    );
    assert!(
        env.workspace
            .join(".agents/skills/my-learn-skill/SKILL.md")
            .is_file()
    );
    assert!(
        !env.workspace
            .join(".agents/skills/demo-skills-helper")
            .exists()
    );
    assert!(!env.workspace.join(".mcp.json").exists());
    assert!(!env.workspace.join(".codex/config.toml").exists());

    // 2. Skills & rewritten relative doc links landed in user-global provider dirs.
    for rel_skill in [
        ".gemini/config/skills/demo-skills-helper/SKILL.md",
        ".claude/skills/demo-skills-helper/SKILL.md",
        ".codex/skills/demo-skills-helper/SKILL.md",
        ".cursor/skills/demo-skills-helper/SKILL.md",
        ".grok/skills/demo-skills-helper/SKILL.md",
        ".gemini/skills/demo-skills-helper/SKILL.md",
        ".copilot/skills/demo-skills-helper/SKILL.md",
    ] {
        let content = read_str(&env.home.join(rel_skill));
        assert!(
            content.contains("name: demo-skills-helper"),
            "{rel_skill}: {content}"
        );
        assert!(
            content.contains("../../packages/demo_skills/docs/guide.md"),
            "{rel_skill}: {content}"
        );
    }
    assert!(
        env.home
            .join(".claude/packages/demo_skills/docs/guide.md")
            .is_file()
    );
    assert!(
        env.home
            .join(".gemini/config/packages/demo_skills/docs/guide.md")
            .is_file()
    );

    // 3. Subagent normalized for Antigravity (read-only preserved, sonnet stripped) and TOML for Codex.
    let ag_agent = read_str(
        &env.home
            .join(".gemini/config/agents/demo-agents-reviewer.md"),
    );
    assert!(!ag_agent.contains("model: sonnet"), "{ag_agent}");
    assert!(ag_agent.contains("tools: [read_file]"), "{ag_agent}");
    assert!(ag_agent.contains("subagent: true"), "{ag_agent}");

    let codex_agent = read_str(&env.home.join(".codex/agents/demo-agents-reviewer.toml"));
    assert!(
        codex_agent.contains("name = \"demo-agents-reviewer\""),
        "{codex_agent}"
    );
    assert!(
        codex_agent.contains("sandbox_mode = \"read-only\""),
        "{codex_agent}"
    );
    assert!(
        codex_agent.contains("developer_instructions = \"Review carefully.\""),
        "{codex_agent}"
    );

    // 4. Scoped rule translated across provider formats.
    assert!(read_str(&env.home.join(".claude/rules/rust-style.md")).contains("paths:"));
    assert!(
        read_str(&env.home.join(".cursor/rules/rust-style.mdc")).contains("alwaysApply: false")
    );
    assert!(
        read_str(
            &env.home
                .join(".vscode-server/data/User/prompts/rust-style.instructions.md")
        )
        .contains("applyTo:")
    );
    assert!(
        read_str(&env.home.join(".codex/AGENTS.md"))
            .contains("super_projects:managed:user-rules:start")
    );

    // 5. Per-provider MCP filter respected: ONLY claude, antigravity, t3 got demo-mcp.
    let claude_mcps = read_provider_mcps(&env.ctx, Provider::Claude, Scope::User).unwrap();
    assert!(claude_mcps.contains_key("demo-mcp"));
    let ag_mcps = read_provider_mcps(&env.ctx, Provider::Antigravity, Scope::User).unwrap();
    assert!(ag_mcps.contains_key("demo-mcp"));
    let t3_raw = read_str(&env.home.join(".t3/userdata/settings.json"));
    assert!(t3_raw.contains("\"demo-mcp\""), "{t3_raw}");
    assert!(t3_raw.contains("\"personal-mcp\""), "{t3_raw}");
    assert!(
        t3_raw.contains("\"oauth\""),
        "OAuth state should be preserved: {t3_raw}"
    );
    assert!(
        t3_raw.contains("\"acpRegistry_antigravity_cli_acp\""),
        "T3 ACP provider seeded: {t3_raw}"
    );

    let codex_mcps = read_provider_mcps(&env.ctx, Provider::Codex, Scope::User).unwrap();
    assert!(!codex_mcps.contains_key("demo-mcp"));
    assert!(codex_mcps.contains_key("user-custom"));
    assert!(read_str(&env.home.join(".codex/config.toml")).contains("# My custom Codex comment"));

    let cursor_mcps = read_provider_mcps(&env.ctx, Provider::Cursor, Scope::User).unwrap();
    assert!(!cursor_mcps.contains_key("demo-mcp"));

    // 6. Disabling packages via override prunes ONLY managed items, preserving user items.
    env.write(
        ".devcontainer/config/agents/target_package.config.override.yaml",
        "target_package: none\n",
    );
    run_install_packages(&env.ctx, false).unwrap();
    assert!(!env.home.join(".claude/skills/demo-skills-helper").exists());
    assert!(
        !env.home
            .join(".codex/agents/demo-agents-reviewer.toml")
            .exists()
    );
    assert!(!env.home.join(".gemini/config/plugins/demo-mcp").exists());
    assert!(
        read_provider_mcps(&env.ctx, Provider::Codex, Scope::User)
            .unwrap()
            .contains_key("user-custom")
    );
    assert!(
        read_provider_mcps(&env.ctx, Provider::T3, Scope::User)
            .unwrap()
            .contains_key("personal-mcp")
    );
    assert!(
        !read_provider_mcps(&env.ctx, Provider::T3, Scope::User)
            .unwrap()
            .contains_key("demo-mcp")
    );
}

#[test]
fn test_inspect_diff_and_manual_sync_with_conflict_safety() {
    let env = TestEnv::new(
        "sync",
        &[
            Provider::Antigravity,
            Provider::Claude,
            Provider::Codex,
            Provider::Cursor,
            Provider::Grok,
            Provider::Gemini,
            Provider::Vscode,
            Provider::T3,
        ],
    );

    // Oversized AGENTS.md triggers Antigravity 24,000-byte warning in inspect.
    let big_agents = format!("# Root\n{}\n", "a".repeat(24_500));
    env.write("AGENTS.md", &big_agents);

    // /learn wrote a skill in .agents/skills/ (visible to 6 tools, missing from Claude)
    // and a rule in .agents/rules/ (Antigravity-only so far).
    env.write(
        ".agents/skills/learn-tip/SKILL.md",
        "---\nname: learn-tip\ndescription: Learned procedure\n---\nStep 1: verify.\n",
    );
    env.write(
        ".agents/rules/no-sleep.md",
        "---\ntrigger: glob\ndescription: Avoid sleep in tests\nglobs: \"tests/**\"\n---\nNever call sleep().\n",
    );
    // Claude-only subagent and project MCP server.
    env.write(
        ".claude/agents/sec-audit.md",
        "---\nname: sec-audit\ndescription: Security auditor\nreadonly: true\ntools: Read, Grep\n---\nAudit security.\n",
    );
    env.write(
        ".mcp.json",
        r#"{
  "mcpServers": {
    "sentry": {
      "type": "http",
      "url": "https://mcp.sentry.dev/mcp"
    }
  }
}
"#,
    );
    // Pre-existing Codex config with comments to verify toml_edit preserves them.
    env.write(
        ".codex/config.toml",
        "# Keep this header\nmodel = \"gpt-5\"\n",
    );

    let diff = run_inspect(&env.ctx, Some(Scope::Workspace), None, None, true).unwrap();
    let learn_item = diff
        .items
        .iter()
        .find(|i| i.kind == "skill" && i.name == "learn-tip")
        .expect("learn-tip missing from diff");
    assert_eq!(learn_item.providers_missing_enabled, vec!["claude"]);

    let inspect_all = run_inspect(
        &env.ctx,
        Some(Scope::Workspace),
        Some(AssetKind::Instruction),
        None,
        false,
    )
    .unwrap();
    assert!(
        inspect_all.items[0].entries[0]
            .warning
            .as_deref()
            .unwrap()
            .contains("24000-byte")
    );

    // Sync skill from Antigravity -> Claude.
    let skill_sync = run_sync(
        &env.ctx,
        &SyncRequest {
            from: Provider::Antigravity,
            to: vec![Provider::Claude],
            kinds: vec![AssetKind::Skill],
            only_names: BTreeSet::from(["learn-tip".to_string()]),
            scope: Scope::Workspace,
            overwrite: false,
            dry_run: false,
        },
    )
    .unwrap();
    assert_eq!(skill_sync.synced, 1);
    assert!(
        env.workspace
            .join(".claude/skills/learn-tip/SKILL.md")
            .is_file()
    );

    // Sync rule from Antigravity -> Claude, Cursor, VS Code.
    let rule_sync = run_sync(
        &env.ctx,
        &SyncRequest {
            from: Provider::Antigravity,
            to: vec![Provider::Claude, Provider::Cursor, Provider::Vscode],
            kinds: vec![AssetKind::Rule],
            only_names: BTreeSet::new(),
            scope: Scope::Workspace,
            overwrite: false,
            dry_run: false,
        },
    )
    .unwrap();
    assert_eq!(rule_sync.synced, 3);
    assert!(read_str(&env.workspace.join(".claude/rules/no-sleep.md")).contains("paths:"));
    assert!(read_str(&env.workspace.join(".cursor/rules/no-sleep.mdc")).contains("globs:"));
    assert!(
        read_str(
            &env.workspace
                .join(".github/instructions/no-sleep.instructions.md")
        )
        .contains("applyTo:")
    );

    // Sync subagent from Claude -> Antigravity and Codex.
    let agent_sync = run_sync(
        &env.ctx,
        &SyncRequest {
            from: Provider::Claude,
            to: vec![Provider::Antigravity, Provider::Codex],
            kinds: vec![AssetKind::Agent],
            only_names: BTreeSet::new(),
            scope: Scope::Workspace,
            overwrite: false,
            dry_run: false,
        },
    )
    .unwrap();
    assert_eq!(agent_sync.synced, 2);
    assert!(
        read_str(&env.workspace.join(".agents/agents/sec-audit.md")).contains("tools: [read_file]")
    );
    assert!(
        read_str(&env.workspace.join(".codex/agents/sec-audit.toml"))
            .contains("sandbox_mode = \"read-only\"")
    );

    // Sync MCP server from Claude -> Codex, Gemini, Cursor, VS Code, Antigravity, Grok, T3.
    let mcp_sync = run_sync(
        &env.ctx,
        &SyncRequest {
            from: Provider::Claude,
            to: vec![
                Provider::Codex,
                Provider::Gemini,
                Provider::Cursor,
                Provider::Vscode,
                Provider::Antigravity,
                Provider::Grok,
                Provider::T3,
            ],
            kinds: vec![AssetKind::Mcp],
            only_names: BTreeSet::new(),
            scope: Scope::Workspace,
            overwrite: false,
            dry_run: false,
        },
    )
    .unwrap();
    assert_eq!(mcp_sync.synced, 7);
    let codex_toml = read_str(&env.workspace.join(".codex/config.toml"));
    assert!(codex_toml.contains("# Keep this header"));
    assert!(codex_toml.contains("[mcp_servers.sentry]"));
    assert!(read_str(&env.workspace.join(".gemini/settings.json")).contains("\"httpUrl\""));
    assert!(read_str(&env.workspace.join(".vscode/mcp.json")).contains("\"servers\""));
    assert!(
        env.workspace
            .join(".agents/plugins/sentry/mcp_config.json")
            .is_file()
    );
    assert!(read_str(&env.home.join(".t3/userdata/settings.json")).contains("\"sentry\""));

    // Modify Claude's copy of learn-tip and verify sync detects conflict without --overwrite.
    env.write(
        ".claude/skills/learn-tip/SKILL.md",
        "---\nname: learn-tip\ndescription: Custom Claude version\n---\nDifferent body.\n",
    );
    let conflict_run = run_sync(
        &env.ctx,
        &SyncRequest {
            from: Provider::Antigravity,
            to: vec![Provider::Claude],
            kinds: vec![AssetKind::Skill],
            only_names: BTreeSet::from(["learn-tip".to_string()]),
            scope: Scope::Workspace,
            overwrite: false,
            dry_run: false,
        },
    )
    .unwrap();
    assert_eq!(conflict_run.conflicts, 1);
    assert!(
        read_str(&env.workspace.join(".claude/skills/learn-tip/SKILL.md"))
            .contains("Different body.")
    );

    // With --overwrite it replaces cleanly.
    let overwrite_run = run_sync(
        &env.ctx,
        &SyncRequest {
            from: Provider::Antigravity,
            to: vec![Provider::Claude],
            kinds: vec![AssetKind::Skill],
            only_names: BTreeSet::from(["learn-tip".to_string()]),
            scope: Scope::Workspace,
            overwrite: true,
            dry_run: false,
        },
    )
    .unwrap();
    assert_eq!(overwrite_run.synced, 1);
    assert!(
        read_str(&env.workspace.join(".claude/skills/learn-tip/SKILL.md"))
            .contains("Step 1: verify.")
    );
}

#[test]
fn test_localize_survives_down_v_volume_wipe_and_promote_roundtrip() {
    let env = TestEnv::new(
        "localize",
        &[Provider::Antigravity, Provider::Claude, Provider::Codex],
    );

    // Base tracked package config with a tracked package so we verify override preserves it.
    env.write(
        ".devcontainer/config/agents/packages/skills/base_skill/package.yaml",
        "description: Base tracked skill\n",
    );
    env.write(
        ".devcontainer/config/agents/packages/skills/base_skill/SKILL.md",
        "---\nname: base-skill\ndescription: Base\n---\nBase skill.\n",
    );
    env.write(
        ".devcontainer/config/agents/target_package.config.yaml",
        "target_package:\n  skills:\n    - base_skill\n",
    );

    // Simulate /learn creating a workspace skill, rule, and Claude adding an MCP next to a tracked MCP.
    env.write(
        ".agents/skills/my-fix/SKILL.md",
        "---\nname: my-fix\ndescription: Personal workflow\n---\nDo local thing.\n",
    );
    env.write(
        ".agents/rules/local-tone.md",
        "---\ntrigger: always_on\ndescription: Tone\n---\nBe concise.\n",
    );
    env.write(
        ".mcp.json",
        r#"{
  "mcpServers": {
    "team-mcp": { "type": "http", "url": "https://team.example/mcp" },
    "my-local-mcp": { "type": "http", "url": "https://local.example/mcp" }
  }
}
"#,
    );

    // 1. Localize skill restricted to antigravity + claude only.
    let loc_skill = run_localize(
        &env.ctx,
        &LocalizeRequest {
            kind: AssetKind::Skill,
            name: "my-fix".to_string(),
            from: None,
            providers: Some(BTreeSet::from([Provider::Antigravity, Provider::Claude])),
            package_name: None,
            keep_workspace: false,
            dry_run: false,
        },
    )
    .unwrap();
    assert_eq!(loc_skill.package_id, "skills/local_my_fix");
    assert!(!env.workspace.join(".agents/skills/my-fix").exists());
    // Exact original name preserved (namespace: none) in user-global dirs for antigravity + claude only.
    assert!(
        env.home
            .join(".gemini/config/skills/my-fix/SKILL.md")
            .is_file()
    );
    assert!(env.home.join(".claude/skills/my-fix/SKILL.md").is_file());
    assert!(!env.home.join(".codex/skills/my-fix").exists());
    // Base skill from target_package.config.yaml stayed enabled!
    assert!(
        env.home
            .join(".claude/skills/base-skill/SKILL.md")
            .is_file()
    );

    // 2. Localize rule and MCP server.
    let loc_rule = run_localize(
        &env.ctx,
        &LocalizeRequest {
            kind: AssetKind::Rule,
            name: "local-tone".to_string(),
            from: None,
            providers: None,
            package_name: None,
            keep_workspace: false,
            dry_run: false,
        },
    )
    .unwrap();
    assert_eq!(loc_rule.package_id, "rules/local_local_tone");
    assert!(!env.workspace.join(".agents/rules/local-tone.md").exists());
    assert!(env.home.join(".claude/rules/local-tone.md").is_file());

    let loc_mcp = run_localize(
        &env.ctx,
        &LocalizeRequest {
            kind: AssetKind::Mcp,
            name: "my-local-mcp".to_string(),
            from: Some(Provider::Claude),
            providers: None,
            package_name: None,
            keep_workspace: false,
            dry_run: false,
        },
    )
    .unwrap();
    assert_eq!(loc_mcp.package_id, "mcps/local_my_local_mcp");
    // Only my-local-mcp removed from workspace .mcp.json; team-mcp stays intact!
    let ws_mcps = read_provider_mcps(&env.ctx, Provider::Claude, Scope::Workspace).unwrap();
    assert!(ws_mcps.contains_key("team-mcp"));
    assert!(!ws_mcps.contains_key("my-local-mcp"));
    // User-global MCPs now have my-local-mcp across all enabled providers.
    assert!(
        read_provider_mcps(&env.ctx, Provider::Claude, Scope::User)
            .unwrap()
            .contains_key("my-local-mcp")
    );
    assert!(
        read_provider_mcps(&env.ctx, Provider::Codex, Scope::User)
            .unwrap()
            .contains_key("my-local-mcp")
    );

    // 3. Simulate `docker compose down -v` by wiping the entire HOME directory, then re-running install-packages!
    fs::remove_dir_all(&env.home).unwrap();
    fs::create_dir_all(env.home.join(".gemini/config")).unwrap();
    fs::create_dir_all(env.home.join(".claude")).unwrap();
    fs::create_dir_all(env.home.join(".codex")).unwrap();

    run_install_packages(&env.ctx, false).unwrap();
    // Every localized item is automatically restored from the host-side gitignored packages + override.yaml!
    assert!(
        env.home
            .join(".gemini/config/skills/my-fix/SKILL.md")
            .is_file()
    );
    assert!(env.home.join(".claude/skills/my-fix/SKILL.md").is_file());
    assert!(!env.home.join(".codex/skills/my-fix").exists());
    assert!(env.home.join(".claude/rules/local-tone.md").is_file());
    assert!(
        read_provider_mcps(&env.ctx, Provider::Codex, Scope::User)
            .unwrap()
            .contains_key("my-local-mcp")
    );

    // 4. Promote the localized skill back into tracked workspace paths.
    let prom = run_promote(
        &env.ctx,
        &PromoteRequest {
            package_id: Some("skills/local_my_fix".to_string()),
            kind: None,
            name: None,
            to: vec![Provider::Antigravity, Provider::Claude],
            keep_local: false,
            dry_run: false,
        },
    )
    .unwrap();
    assert_eq!(prom.action, "promoted");
    assert!(prom.removed_local_package);
    assert!(
        env.workspace
            .join(".agents/skills/my-fix/SKILL.md")
            .is_file()
    );
    assert!(
        env.workspace
            .join(".claude/skills/my-fix/SKILL.md")
            .is_file()
    );
    assert!(!env.home.join(".claude/skills/my-fix").exists());
    assert!(
        !env.workspace
            .join(".devcontainer/config/agents/packages/skills/local_my_fix")
            .exists()
    );
}

#[test]
fn test_package_inheritance_cycle_detection_and_provider_intersection() {
    let env = TestEnv::new(
        "cycle",
        &[Provider::Antigravity, Provider::Claude, Provider::Codex],
    );
    env.write(
        ".devcontainer/config/agents/packages/custom_packages/a/package.yaml",
        "description: A\ninherits:\n  custom_packages:\n    - b\n",
    );
    env.write(
        ".devcontainer/config/agents/packages/custom_packages/b/package.yaml",
        "description: B\ninherits:\n  custom_packages:\n    - a\n",
    );
    env.write(
        ".devcontainer/config/agents/target_package.config.yaml",
        "target_package:\n  custom_packages:\n    - a\n",
    );
    let err = run_install_packages(&env.ctx, false).unwrap_err();
    assert!(err.contains("cycle"), "expected cycle error, got: {err}");

    // Test provider intersection across custom_package -> inherited skill.
    env.write(
        ".devcontainer/config/agents/packages/skills/s_one/package.yaml",
        "description: Skill One\nproviders:\n  - claude\n  - codex\n",
    );
    env.write(
        ".devcontainer/config/agents/packages/skills/s_one/SKILL.md",
        "---\nname: s-one\ndescription: One\n---\nBody.\n",
    );
    env.write(
        ".devcontainer/config/agents/packages/custom_packages/bundle/package.yaml",
        "description: Bundle\ninherits:\n  skills:\n    - s_one\n",
    );
    env.write(
        ".devcontainer/config/agents/target_package.config.yaml",
        "target_package:\n  custom_packages:\n    - bundle:\n        providers:\n          - antigravity\n          - claude\n",
    );
    run_install_packages(&env.ctx, false).unwrap();
    // Intersection of {antigravity, claude} and {claude, codex} is {claude} only.
    assert!(env.home.join(".claude/skills/s-one/SKILL.md").is_file());
    assert!(!env.home.join(".gemini/config/skills/s-one").exists());
    assert!(!env.home.join(".codex/skills/s-one").exists());
}

#[test]
fn test_cli_binary_subcommands_json_output() {
    let env = TestEnv::new("cli", &[Provider::Antigravity, Provider::Claude]);
    env.write("AGENTS.md", "# Demo\n");
    env.write(
        ".agents/skills/sample-skill/SKILL.md",
        "---\nname: sample-skill\ndescription: Sample\n---\nHello.\n",
    );
    env.write(
        ".devcontainer/config/agents/target_package.config.yaml",
        "target_package: none\n",
    );

    let bin = env!("CARGO_BIN_EXE_agent-config-sync");
    let run_cli = |args: &[&str]| {
        std::process::Command::new(bin)
            .args(args)
            .env("SUPER_PROJECTS_WORKSPACE", &env.workspace)
            .env("HOME", &env.home)
            .env("CLAUDE_CONFIG_DIR", env.home.join(".claude"))
            .env("CODEX_HOME", env.home.join(".codex"))
            .env("GROK_HOME", env.home.join(".grok"))
            .env("T3CODE_HOME", env.home.join(".t3"))
            .env("AGENT_CONFIG_SYNC_ENABLED_PROVIDERS", "antigravity,claude")
            .output()
            .expect("failed to execute agent-config-sync binary")
    };

    let help = run_cli(&["--help"]);
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("install-packages"));

    let diff_out = run_cli(&["diff", "--json"]);
    assert!(
        diff_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&diff_out.stderr)
    );
    let parsed: serde_json::Value = serde_json::from_slice(&diff_out.stdout).unwrap();
    let items = parsed["items"].as_array().unwrap();
    assert!(
        items
            .iter()
            .any(|it| it["kind"] == "skill" && it["name"] == "sample-skill"),
        "expected sample-skill in diff JSON: {parsed}"
    );

    let dry_loc = run_cli(&[
        "localize",
        "--kind",
        "skill",
        "--name",
        "sample-skill",
        "--dry-run",
        "--json",
    ]);
    assert!(dry_loc.status.success());
    let loc_val: serde_json::Value = serde_json::from_slice(&dry_loc.stdout).unwrap();
    assert_eq!(loc_val["action"], "dry-run");
    assert_eq!(loc_val["package_id"], "skills/local_sample_skill");
}
