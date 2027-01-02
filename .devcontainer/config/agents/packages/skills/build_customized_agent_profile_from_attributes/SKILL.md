---
name: build-customized-agent-profile-from-attributes
description: Interactively build or update /workspaces/AGENTS.md from super_projects attribute guidelines, predetermined profiles, and the user's preferred tools, MCP servers, and skills.
---

# Build Customized Agent Profile From Attributes

Help the user create or refine `/workspaces/AGENTS.md` so it reflects their actual workflow and the tools enabled in this devcontainer.

## Inputs to inspect

1. Read `.devcontainer/config/agents/packages/agent_profiles/attributes/index.md` for all available atomic attribute guidelines (behavior, code style, communication, documentation, git, testing, pull requests, and tools).
2. Read the current `/workspaces/AGENTS.md` if it exists (and compare with `.devcontainer/config/agents/packages/agent_profiles/default_super_projects_agent/agents.md` and `meta_development_super_projects_agent/agents.md`).
3. Check `.devcontainer/config/feature_config/feature_config.yaml` and `feature_config.override.yaml` (plus `.devcontainer/config/agents/target_package.config.yaml` / `target_package.config.override.yaml`) to see which container features, MCP (Model Context Protocol) servers, and skills are enabled.

## Workflow

1. **Back up an existing custom profile** (ask first if `/workspaces/AGENTS.md` has uncommitted edits): copy it to `.devcontainer/config/agents/packages/agent_profiles/.local_only/<descriptive_name>.md` (gitignored).
2. **Interview the user briefly** on:
   - Behavior and safety rules they want enforced (destructive actions, credentials, external services, hooks).
   - Code style, testing, git branching, and pull request preferences.
   - Communication preferences (language, tone, abbreviations, citation format, concise/direct style).
   - Favorite enabled tools, MCP servers, and skills they want agents to reach for automatically (for example, `chrome-devtools-web`, `pstack`, `modern-web-guidance`, `t3`, or `lllm`).
   - Any project- or team-specific domain context (such as a meta-development wrapper layout).
3. **Draft `/workspaces/AGENTS.md` cleanly:**
   - Inline the exact text of the chosen attributes from `.devcontainer/config/agents/packages/agent_profiles/attributes/` (inlining gives stronger adherence than links).
   - Include only tools that are actually enabled in this environment, plus the user's notes on how/when to use their favorite MCP servers and skills.
   - Keep it concise and under Antigravity's 24,000-byte per-file rule cap — omit long static package inventories that go stale.
4. **Verify:** Confirm `/workspaces/AGENTS.md` is tracked directly in Git and note that provider-specific overrides (`CLAUDE.md`, `GEMINI.md`, `.github/copilot-instructions.md`) can be created separately or synced via `agent-config-sync`.
