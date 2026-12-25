---
name: sync-agent-chats
description: Synchronize local agent chat history across T3 Code, Antigravity IDE/CLI, Cursor / Grok Build / Cursor Agent CLI, Claude Code, and Codex, or search and hand off conversation context between tools. Trigger when the user asks to sync chats, import chat history into T3 Code, bring T3 Code chats back into Antigravity IDE/CLI or Cursor Agent CLI, search conversations across tools, or continue a conversation from another agent tool.
---

# Sync Agent Chats (`t3-chat-sync`)

Use `/usr/local/bin/t3-chat-sync` to synchronize chat histories between T3 Code and local agent providers without hacking T3 Code's internal SQLite event tables or touching auth credentials.

## Required interactive workflow

### 1. Ask sync scope and direction before running a live sync

Unless the user already specified the exact scope and direction in their request, ask them which mode they want before modifying any stores:

1. **All-direction full sync (recommended):** Sync all local coding agents (Claude Code, Codex, Cursor Agent CLI, Antigravity IDE/CLI) into T3 Code, and sync T3 Code / ACP stores back to all local coding agents so every tool is up to date (`t3-chat-sync sync --direction two-way --create-projects`).
2. **Specific two-way sync(s):** Choose specific provider(s) for two-way sync (for example `--providers antigravity`, `--providers cursor`, or `--providers claude,codex`, optionally scoped with `--workspace /workspaces`).
3. **One-way import:**
   - **Coding agents → T3 Code (`--direction to-t3`):** Imports Claude Code, Codex, Cursor Agent CLI, and Antigravity IDE/CLI chats into T3 Code without modifying Antigravity IDE or `~/.cursor/chats` stores.
   - **T3 Code → local coding agents (`--direction from-t3`):** Copies Antigravity CLI / T3 ACP chats back into Antigravity IDE and Cursor ACP chats back into Cursor Agent CLI (`~/.cursor/chats`) without importing into T3 Code (T3 Code → Claude Code / Codex is already native because T3 Code writes directly to `~/.claude` and `~/.codex`).
4. **Read-only inspect or cross-provider handoff:** Search/read chats (`list`, `search`, `show`) or seed a new thread in a different provider (`handoff`).

### 2. Explain limits and how to expand them upfront

Whenever asking for sync scope (or when the user asks about limits), briefly tell them what limits apply and how to expand them:

- **Claude Code / Codex → T3 Code (`agentSessions.import`):**
  - **Chat length:** T3 Code imports up to **200 messages per thread** (the first user message plus the latest 199 messages; T3 inserts a `system_notice` if earlier messages were omitted). Native `~/.claude` and `~/.codex` transcripts stay completely untruncated; read or hand off full history with `t3-chat-sync show <ref> --max-turns 0 --max-chars 100000`.
  - **Time window and chat count:** T3 Code `0.1.17` scans up to **5,000** metadata transcripts (up to 20,000 files), and `agentSessions.import` only imports sessions modified within the **last 30 days** and at most **100 sessions per call**.
  - **In-place updates without deletion:** `t3-chat-sync` never deletes Claude Code or Codex threads in T3 Code. T3 Code's `agentSessions.import` already updates imported threads in place when they have no T3 runs (preserving custom titles, pins, and permission modes), and protects threads that already have T3 runs. Any threads with newer local messages that T3 could not refresh in place are reported under `out_of_date_threads`.
  - **Mixed projects:** T3 Code `0.1.17`'s `agentSessions.import` imports all providers in a project together; when syncing a subset of providers on a mixed project, pass `--allow-mixed-t3-import` if you want all providers in that project imported.
- **Cursor Agent CLI ↔ Cursor ACP (`~/.cursor/chats` ↔ `~/.cursor/acp-sessions`) & T3 Code sidebar:**
  - **Chat length and count:** **No length or chat-count limit** between `cursor-cli` and `cursor-acp` (full SQLite `store.db` blob stores are backed up intact); T3 sidebar import is **unlimited by default** (`--acp-import-limit 0`, up to 20 pages per project).
  - **Authentication requirement:** T3 sidebar import for `Cursor Agent CLI (ACP)` requires signing in once via `agent login` inside the container (or T3 Code Settings → Providers). Built-in **Grok Build** (`driver: "cursor"`, `@cursor/sdk`) threads live natively in T3 Code and can also be inspected via `list --source cursor-sdk` / `show` / `handoff`.
  - **Empty stubs:** 0-turn untitled sessions are skipped by default; include them with `--include-empty`.
- **Antigravity store sync (`antigravity-ide` ↔ `antigravity-cli` ↔ T3 ACP):**
  - **Chat length and count:** **No length or chat-count limit** (full native SQLite conversation databases are backed up intact).
  - **Empty stubs:** 0-step untitled conversations are skipped by default; include them with `--include-empty`.
- **Antigravity / Cursor ACP → T3 Code sidebar (`server.importAcpRegistrySession`):**
  - **Chat length and count:** Full native history, **unlimited by default** (`--acp-import-limit 0`, up to 20 pages × 256 sessions = 5,120 sessions per project). Pass `--acp-import-limit <N>` to cap how many sessions import per run.
  - **Out-of-date ACP threads (safe by default):** T3 Code `0.1.17` does not update already-imported ACP threads in place; refreshing one requires deleting and re-importing the T3 thread (which resets T3-only metadata such as custom titles or pins). By default, `t3-chat-sync` **never deletes** existing ACP threads — it reports progressed threads under `out_of_date_threads`. Only pass `--refresh-acp-threads` when the user explicitly opts in to replacing idle out-of-date ACP sidebar threads (currently running threads are never deleted).
- **Cross-provider inspection and handoff (`list`, `search`, `show`, `handoff`):**
  - `list` defaults to 25 chats (`--limit 0` for all).
  - `search` defaults to 20 matches (`--limit 0` for all).
  - `show` and `handoff` default to 12 recent turns and 12,000 characters (`--max-turns 0` for all turns, plus a higher `--max-chars <N>`).

### 3. Preview, active-chat protection, and diverged chats

- **Sandbox check (Antigravity IDE):** Inside Antigravity IDE's sandboxed terminal, `t3-chat-sync` may be blocked from reaching `127.0.0.1:3773` (T3 Code) or reading `~/.gemini/antigravity-cli`, causing `status=skipped` or missing stores. If you see skipped stores or connection errors inside a sandboxed shell, re-run `t3-chat-sync` outside the sandbox with local access so it can reach both `~/.gemini/*` stores and `t3 serve`.
- **Active chats skipped automatically:** Any Antigravity, Cursor, or T3 Code conversation that is currently running (or whose database was modified within the last few seconds) is left untouched and reported under `skipped_active`.
- **Diverged chats kept as separate copies:** If the same Antigravity or Cursor conversation diverged on two stores (neither copy is a prefix of the other and both changed), `t3-chat-sync` does not overwrite either copy — it keeps both branches by giving the forked branch a distinct conversation UUID (reported under `forked`).
- Before calling `t3-chat-sync handoff` (without `--dry-run`), confirm with the user because seeding a thread via `t3 thread start` or `ConversationService/CreateConversation` submits an initial prompt to a model.
- Never copy or expose credentials, pairing tokens, or `secrets/` files when troubleshooting sync.

### 4. Required post-sync report

After running a live sync, **always** report all three sections clearly (using `t3-chat-sync sync`'s `[Summary by direction]` / `--json` `directions` and `scopes` output):

1. **Every synchronized direction and its moved chat titles:**
   - List each direction that ran (for example `Claude Code -> T3 Code`, `Codex -> T3 Code`, `T3 Code -> Claude Code / Codex`, `cursor-cli -> cursor-acp`, `cursor-acp -> cursor-cli`, `Cursor ACP -> T3 Code sidebar`, `antigravity-ide -> antigravity-cli`, `antigravity-cli -> antigravity-ide`, `Antigravity -> T3 Code sidebar`).
   - Under each direction, list the **titles of all moved or imported chats** (or explicitly state `0 moved (already up to date)` or `native — already shared`).
2. **Whether to reload or reopen the IDE / interface:**
   - **Antigravity IDE (host Remote-Containers or container desktop):** Whenever chats synced into `antigravity-ide` or had project metadata normalized, tell the user to run **`Developer: Reload Window`** (or close and reopen the IDE window) so `agy --hub` reloads its sidebar cache. (Note: host Antigravity IDE shares the container's `~/.gemini/antigravity` when attached to the devcontainer via Remote-Containers; an unattached local host window reads the host machine's own `~/.gemini/antigravity`.)
   - **T3 Code (Web UI or Desktop App):** If threads were imported into T3 Code, tell the user to refresh/reload the UI if newly imported threads do not appear immediately.
   - **CLIs (`agy`, `agent`, `claude`, `codex`):** No window reload needed — start a new session or resume (`agy`, `agent ls` / `agent --resume`, `claude --resume`, `codex resume`) to see synced chats.
3. **Which workspace or project to open to see scoped chat histories:**
   - **T3 Code (**Projects**):** List the exact registered project paths (for example `/workspaces`). Note that imported Claude Code and Codex threads appear under that project's **Settled** section if collapsed, while imported Antigravity ACP, Cursor Agent CLI (ACP), and built-in Grok Build threads appear in that project's sidebar.
   - **Antigravity IDE (**Projects / Workspaces**):** List the exact projects from `~/.gemini/config/projects/*.json` (for example opening folder `/workspaces` shows chats belonging to the `workspaces` project; CLI/T3 chats whose workspace path does not match a registered IDE folder appear under **`CLI Project`**).
   - **Cursor Agent CLI, Claude Code, & Codex (**Working Directory**):** Chats are scoped to the working directory where they were created (for example run `agent ls`, `agent --resume`, `claude --resume`, or `codex resume` from `/workspaces`).

## What syncs automatically (same-provider)

- **Claude Code (`~/.claude`) and Codex (`~/.codex`) ↔ T3 Code:**
  - **T3 → Claude / Codex** is already native because T3 Code runs against `CLAUDE_CONFIG_DIR` (`~/.claude`) and `CODEX_HOME` (`~/.codex`).
  - **Claude / Codex → T3** uses T3 Code's official `t3 auth session issue` (revoked immediately after) and WebSocket RPC (`agentSessions.scan` + `agentSessions.import`) against the live local `t3 serve` instance.
- **Cursor Agent CLI (`~/.cursor/chats`) ↔ Cursor Agent ACP (`~/.cursor/acp-sessions`) ↔ T3 Code sidebar:**
  - Copies binary-compatible SQLite `store.db` blob stores via SQLite's online backup API (`sqlite3.Connection.backup()`) and keeps ACP `meta.json` (`cwd`, `title`) in sync with per-store watermark conflict detection.
  - Imports Cursor ACP sessions natively into T3 Code's sidebar via T3 Code's official ACP registry RPCs (`server.listAcpRegistrySessions` + `server.importAcpRegistrySession`) for enabled Cursor ACP instances (auto-seeded as `acpRegistry_cursor_agent_acp` running `agent acp` when `cursor_cli: true`), reporting already-imported threads with newer local turns as `out_of_date` unless `--refresh-acp-threads` is passed.
  - T3 Code's built-in **Grok Build** (`driver: "cursor"`, backed by bundled `@cursor/sdk`, auto-seeded when Cursor features are enabled) stores threads natively in T3 Code and persists auth/state in `~/.cursor` (`cursor-data` volume); its local SDK stores and Cursor IDE `agent-transcripts` are also readable via `list`, `search`, `show`, and `handoff`.
- **Antigravity (all local variants combined: `~/.gemini/antigravity`, `~/.gemini/antigravity-ide`, `~/.gemini/antigravity-cli`, and `~/.t3/userdata/providers/antigravity/*/antigravity-acp`) ↔ T3 Code sidebar:**
  - Copies native `conversations/<id>.db` via SQLite's online backup API (`sqlite3.Connection.backup()`), copies `brain/<id>/` and `annotations/<id>.pbtxt`, upserts `conversation_summaries.db`, pairs IDE and CLI/T3 copies under distinct deterministic UUIDs (tracked in `antigravity_links` in `~/.t3/userdata/super-projects-chat-sync-state.json`) so `agy --hub`'s cross-store summary reconciler never overwrites IDE chats with `source=CORTEX_TRAJECTORY_SOURCE_CLI` (which Antigravity IDE's sidebar filters out as external), resolves `"default-cli-project"` to the workspace's Antigravity IDE project UUID from `~/.gemini/config/projects/*.json` (updating `project_id`, `trajectory_meta`, `trajectory_metadata_blob`, and `agyhub_summaries_proto.pb`), and tracks per-store watermarks using the actual `steps`-table row count and SHA-256 hash.
  - Imports synced Antigravity CLI and Antigravity IDE conversations directly into T3 Code's sidebar via T3 Code's official ACP registry RPCs (`server.listAcpRegistrySessions` + `server.importAcpRegistrySession`) for every enabled Antigravity ACP provider (such as `acpRegistry_antigravity_cli_acp` running `agy acp`), producing native resumable T3 threads.
  - Standalone Gemini CLI (`~/.gemini/tmp/...`) is separate from Antigravity CLI (`~/.gemini/antigravity-cli`).

## Command reference

### 1. Synchronize chats

```sh
# Preview full all-direction sync
t3-chat-sync sync --dry-run

# All-direction full two-way sync (auto-registers missing T3 projects)
t3-chat-sync sync --direction two-way --create-projects

# One-way import into T3 Code only (does not write into Antigravity IDE)
t3-chat-sync sync --direction to-t3 --create-projects

# One-way sync from T3 Code / Antigravity CLI back to Antigravity IDE only
t3-chat-sync sync --direction from-t3

# Specific provider(s) and/or workspace
t3-chat-sync sync --providers antigravity --workspace /workspaces
t3-chat-sync sync --providers cursor --workspace /workspaces --create-projects
t3-chat-sync sync --providers claude,codex --create-projects
t3-chat-sync sync --providers claude --allow-mixed-t3-import --create-projects

# Expand or cap optional flags, or opt in to replacing idle out-of-date ACP sidebar threads
t3-chat-sync sync --include-empty --acp-import-limit 0 --create-projects
t3-chat-sync sync --refresh-acp-threads --create-projects
t3-chat-sync sync --json --create-projects
```

### 2. List, search, and inspect chats across all local tools (cross-provider, read-only)

```sh
# List chats across T3 Code, Antigravity, Cursor, Claude Code, and Codex (--limit 0 for all)
t3-chat-sync list --limit 25
t3-chat-sync list --source cursor --limit 25

# Search titles, workspaces, and transcripts across all providers (--limit 0 for all)
t3-chat-sync search "caddy"

# Read a formatted Markdown transcript from any provider (--max-turns 0 for all turns)
t3-chat-sync show antigravity-ide:<conversation-id> --max-turns 12 --max-chars 12000
t3-chat-sync show t3:<thread-id> --max-turns 0 --max-chars 100000
```

### 3. Hand off a chat across different providers

```sh
# Preview the handoff first (does not call any model or create a thread)
t3-chat-sync handoff --from antigravity-ide:<id> --to t3 --project /workspaces --dry-run

# Create a new T3 Code thread seeded with the transcript (uses official `t3 thread start`)
t3-chat-sync handoff --from antigravity-ide:<id> --to t3 --project /workspaces \
  --max-turns 0 --max-chars 50000 \
  --prompt "Continue implementing the remaining tasks from this conversation."

# Seed a new Antigravity IDE conversation from a T3/Claude/Codex chat (uses ConversationService when inside Antigravity)
t3-chat-sync handoff --from t3:<thread-id> --to antigravity
```

## Optional automatic sync on startup and IDE attach

To synchronize agent chat histories automatically both when the devcontainer starts (`super-projects-startup` → `start-t3-code`) and when an IDE (such as host Antigravity IDE) attaches/reopens the devcontainer (`devcontainer.json` `postAttachCommand` → `start-t3-code --sync-chats`), enable the master flag in `.devcontainer/config/t3-code/t3-code.config.override.yaml` and optionally limit which providers sync:

```yaml
t3_auto_sync_agent_chat_histories_on_startup: true
t3_auto_sync_claude_code_chat_history_on_startup: true
t3_auto_sync_codex_chat_history_on_startup: true
t3_auto_sync_cursor_chat_history_on_startup: true
t3_auto_sync_antigravity_chat_histories_on_startup: true
```
