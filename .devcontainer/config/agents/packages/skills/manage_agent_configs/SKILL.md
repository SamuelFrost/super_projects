---
name: manage-agent-configs
description: >-
  Inspect, diff, selectively sync, localize (make local-only), or promote
  workspace and user-global AI provider configs (instructions, scoped rules,
  skills, subagents, and MCP servers) across Antigravity, Claude Code, Codex,
  Cursor, Grok Build CLI, Gemini CLI, VS Code/Copilot, and T3 Code using
  `agent-config-sync`. Use when the user wants to sync a `/learn` edit across
  tools, check provider drift, keep an item exclusive to one tool, make a
  workspace diff local-only without committing it, or promote a local item back
  into Git.
---

# Manage Agent Configs (`agent-config-sync`)

Use the container CLI `agent-config-sync` to inspect and manage cross-provider
AI configurations under the two-tier architecture:

- **Tier 1 (User-global packages):** Managed packages from
  `.devcontainer/config/agents/target_package.config.yaml` (and gitignored
  `target_package.config.override.yaml`) are installed into each enabled
  provider's user-global directories (`~/.gemini/config/`, `~/.claude/`,
  `~/.codex/`, `~/.cursor/`, `~/.grok/`, `~/.gemini/`, `~/.copilot/`,
  `~/.vscode-server/data/User/`, `~/.config/Code/User/`,
  `~/.t3/userdata/settings.json`). `install-packages` never edits workspace files.
- **Tier 2 (Git-tracked workspace configs):** Standard provider paths
  (`AGENTS.md`, `CLAUDE.md`, `GEMINI.md`, `.agents/`, `.claude/`, `.codex/`,
  `.cursor/`, `.gemini/`, `.grok/`, `.mcp.json`, `.vscode/mcp.json`, `.github/`)
  are owned by the repository and tracked directly in Git. Provider self-updates
  such as `/learn`, `/memory`, `claude mcp add --scope project`, `gemini mcp add`,
  or `grok generate-rule` show up in `git diff` by default.

## Communication style

Keep messages to the user **concise and scannable**. Do not dump every unchanged
user-global package or untouched provider one by one — summarize unchanged
items in one compact line, highlight only what is exclusive, diverged, or
changed, and give only the reload or follow-up hints that apply to the
providers touched.

## Workflow

### 1. Inspect current state first (read-only)

Always start with programmatic JSON output before proposing or running writes:

```sh
agent-config-sync diff --json
# or full workspace + user-global inventory:
agent-config-sync inspect --json
```

Summarize concisely what is shared, exclusive to one provider, or diverged
(including any Antigravity 24,000-byte cap warnings on root instructions).

### 2. Ask the user's intent if not already specified

Present concrete choices based on what `diff` / `inspect` found:

1. **Sync selected workspace item(s) across providers** (copies and translates
   format differences: rule frontmatter, Antigravity/Codex subagents, and MCP
   schemas across all providers).
2. **Keep an item exclusive to one provider** (do nothing — workspace files are
   never auto-synced across providers).
3. **Make a workspace edit local-only (`localize`)** — moves the skill, rule,
   subagent, MCP server, or provider instruction file into a gitignored local
   package under `.devcontainer/config/agents/packages/`, enables it in
   `target_package.config.override.yaml` (optionally restricted to specific
   `--providers`), installs it into user-global directories immediately
   (surviving `docker compose down -v`), and removes the workspace edit so
   `git diff` clears.
4. **Promote a localized package into Git (`promote`)** — writes it back into
   tracked workspace provider paths and cleans up the local override.
5. **Re-apply user-global packages (`install-packages`)** after editing
   `target_package.config.yaml` or `target_package.config.override.yaml`.

### 3. Run the chosen command (preview with `--dry-run` when destructive or broad)

```sh
# Sync a skill created by /learn (.agents/skills/<name>) into Claude Code:
agent-config-sync sync --from antigravity --to claude --kind skill --only <name> --json

# Sync a project MCP server added in Claude (.mcp.json) to all other providers:
agent-config-sync sync --from claude --to all --kind mcp --only <server> --json

# Sync a scoped rule across providers (translates frontmatter automatically):
agent-config-sync sync --from antigravity --to claude,cursor,vscode --kind rule --only <rule> --json

# Make a workspace /learn skill local-only (optionally only for specific providers):
agent-config-sync localize --kind skill --name <name> --providers antigravity,claude --json

# Make a workspace MCP server local-only (removes only that server key from workspace file):
agent-config-sync localize --kind mcp --name <server> --from claude --json

# Promote a localized package back into Git-tracked workspace paths:
agent-config-sync promote --package skills/local_<name> --to antigravity,claude --json

# Re-apply user-global packages after editing target_package.config(.override).yaml:
agent-config-sync install-packages --json
```

### 4. Handling conflicts and single-hunk edits in `AGENTS.md`

- `agent-config-sync sync` never overwrites a differing destination file unless
  `--overwrite` is explicitly passed. When a `conflict` is reported, inspect
  both copies and ask the user whether to merge or pass `--overwrite`.
- If `/learn` appended a few lines inside tracked `AGENTS.md` and the user wants
  only that addition to be local-only, create a scoped rule under
  `.agents/rules/<topic>.md` with the new lines, revert the hunk in `AGENTS.md`,
  and run `agent-config-sync localize --kind rule --name <topic>`.

### 5. Report results

State concisely what changed (paths written or removed, target providers, and
any conflicts skipped), summarize unchanged providers in one short line if
relevant, and include only the follow-up hints that apply:

- **Antigravity IDE / VS Code / Cursor:** Recommend `Developer: Reload Window`
  (or refreshing MCP servers in Settings) only if skills, rules, subagents, or
  MCP configs changed for that editor and do not appear immediately.
- **T3 Code:** Only if `~/.t3/userdata/settings.json` (`mcpServers`) changed,
  note that the user may need to refresh Settings -> Tools or restart T3 Code
  for updated MCP servers to load.
- **CLIs (`claude`, `codex`, `grok`, `gemini`, `agy`):** Need no window reload —
  start a new session to load updated instructions, skills, rules, subagents, or
  MCP configs.
- **Git status:** Note whether `git status` is now clean (e.g. after `localize`)
  or has tracked workspace changes ready to review and commit (e.g. after `sync`
  or `promote`).
