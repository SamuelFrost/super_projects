---
name: sync-agent-chats
description: Synchronize local agent chat history across Claude Code, Codex, Grok Build CLI, Cursor (IDE transcripts, Desktop, SDK, CLI, ACP), Antigravity IDE/CLI, Gemini CLI, and T3 Code, or search and hand off conversation context between tools. Trigger when the user asks to sync chats, convert or sync conversations across different AI agent tools, import Cursor or Gemini or agent chat history into T3 Code, bring chats back into Antigravity IDE/CLI, Cursor, Gemini CLI, or Grok Build CLI, search conversations across tools, or continue a conversation from another agent tool.
---

# Sync Agent Chats (`agent-chat-sync`)

Use `/usr/local/bin/agent-chat-sync` to synchronize chat histories across all installed local agent tools — both same-family lossless sync and deterministic cross-product conversion (zero LLM calls) — governed by `.devcontainer/config/agent-chat-sync/` (`agent-chat-sync.config.yaml` and `sync-targets.yaml`, with gitignored overrides) and backed by a neutral SQLite hub at `~/.local/share/agent-chat-sync/sync.sqlite`. It runs standalone even when T3 Code is not installed or not running, never edits T3 Code's SQLite event tables, and never touches credentials.

## Communication style

Keep messages to the user **concise and scannable**. Do not dump every provider limit or list unchanged directions one by one. Briefly state how sync handles the relevant cases and give only the recommendations that apply to the user's situation.

## Interactive workflow

### 1. Ask scope and direction concisely (only if not already specified)

If the user has not already named the scope/direction, present the choices briefly with a clear recommendation:

1. **Configured default sync across all installed tools (recommended):** Sync all installed local agents (Claude Code, Codex, Grok Build CLI, Cursor IDE/Desktop/SDK/CLI/ACP, Antigravity IDE/CLI, Gemini CLI) with each other and with T3 Code according to `.devcontainer/config/agent-chat-sync/sync-targets.yaml` (`agent-chat-sync sync --create-projects`).
2. **Same-family lossless sync only:** Sync only native binary/format pairs without cross-product conversion (`agent-chat-sync sync --same-family-only --create-projects`).
3. **Targeted pair or subset (`--from` / `--to` / `--mode` / `--workspace`):**
   - Cross-product example: `agent-chat-sync sync --from cursor --to t3,gemini` or `agent-chat-sync sync --from claude --to grok,codex` or `agent-chat-sync sync --from grok --to antigravity-ide --workspace /workspaces`.
4. **Read-only inspect or prompt-seeded handoff:** `list`, `search`, `show`, or `handoff`.

Include a **one-sentence note on how defaults behave** (instead of reciting every provider limit upfront):

- Safe defaults skip currently running and empty chats, keep same-family copies lossless while converting cross-product transcripts deterministically with zero duplicates, keep at most one T3 thread per logical conversation, never delete existing T3 threads, and fork diverged or continued converted copies instead of overwriting originals.

### 2. How sync handles edge cases (inform the user concisely when relevant)

- **Active chats skipped:** Running conversations (including the current thread if `/sync-agent-chats` was triggered inside it, active Grok Build CLI PIDs, and databases modified within the last few seconds) are skipped (`skipped_active`) to prevent corruption. Recommend running `agent-chat-sync sync` from a terminal or another idle chat if the user wants the currently active chat synced.
- **Cross-product conversion & continuation forking (no duplicate chains, no clobbered originals):**
  - Every logical conversation gets one canonical lineage record in `~/.local/share/agent-chat-sync/sync.sqlite`. Converted copies carry embedded provenance metadata so even wiping the SQLite hub cannot create duplicates-of-duplicates or ping-pong loops.
  - When an original chat gains new turns, untouched converted copies update in place. If you continue chatting inside a converted copy in another product, `agent-chat-sync` forks that continuation as a new child logical conversation (leaving the original lossless native file intact and preventing overwrite loops).
- **Single T3 Code thread per logical conversation (including `cursor`/`grok`/`gemini -> t3` bridge):** Even after cross-product sync writes converted copies across stores, `agent-chat-sync` ensures T3 Code imports at most one thread per logical conversation (preferring the native copy). For sources without a direct T3 importer (such as Cursor IDE/Desktop/SDK when no Cursor ACP provider is configured, Grok Build CLI, or Gemini CLI), it automatically bridges through one enabled T3-importable store (preferring Antigravity ACP with full history, then Claude Code, then Codex) when `<source> -> t3` is enabled in `sync-targets.yaml`, and cleans up any freshly created 0-run duplicate import shell.
- **Same-family diverged chats & live T3 threads forked, never overwritten:**
  - If two same-family stores diverged, or if an IDE/CLI copy progressed ahead of a live (or superseded) T3 thread with existing runs, `agent-chat-sync` keeps T3's thread intact, forks the diverged branch under a distinct UUID and label (e.g., `<title> (antigravity-ide)` / `(antigravity-cli)` / `(cursor-cli)`), and imports the fork as a separate T3 thread.
  - If an older sync had already merged IDE turns into a T3-backed Antigravity CLI database, `agent-chat-sync` detects and extracts that IDE branch into a deterministic forked chat in both T3 Code and Antigravity IDE without duplicating future syncs.
  - Generic Antigravity auto-titles (`Configure T3 Code interaction mode`) on T3-backed chats are normalized to T3 Code's thread title in Antigravity IDE.
- **Out-of-date ACP threads kept by default:** T3 Code `0.1.17` cannot update imported ACP threads in place without deleting and re-importing (which resets T3-only metadata like pins or custom titles). By default these are left untouched and reported under `out_of_date_threads`; only recommend `--refresh-acp-threads` when `out_of_date > 0`.
- **Sandbox check (Antigravity IDE):** If running inside Antigravity IDE's sandboxed terminal causes `127.0.0.1:3773` or `~/.gemini/antigravity-cli` to be skipped, recommend re-running outside the sandbox with local access.
- **Handoff confirmation:** Confirm before running `agent-chat-sync handoff` (without `--dry-run`) because it submits an initial prompt to a model. Never copy or expose credentials, pairing tokens, or `secrets/`.

### 3. Concise post-sync report

After a live sync, report briefly using `agent-chat-sync sync`'s output (avoid walls of text):

1. **What changed (and how special cases were handled):**
   - List moved, converted, imported, or forked chat titles grouped by active direction; summarize unchanged directions in one compact line (e.g., `Already up to date: Claude Code, Codex, Grok Build, Cursor, Antigravity IDE -> CLI`).
   - Mention any `forked`, `skipped_active`, `out_of_date`, `t3_deduped`, or `metadata_normalized` counts/titles briefly so the user knows why anything was forked, skipped, deduped, or renamed.
2. **Actionable recommendations (include only those that apply):**
   - **Reload Antigravity IDE (`Developer: Reload Window`):** Recommend whenever chats synced, converted, forked, or normalized into `antigravity-ide` so `agy --hub` refreshes its sidebar. (Note: attached Remote-Containers windows share the container's `~/.gemini/antigravity`; unattached local host windows read the host's own directory.)
   - **Refresh T3 Code UI:** Recommend only if threads were imported or refreshed and don't appear immediately.
   - **Skipped active chats:** If `skipped_active > 0`, note which chat(s) were skipped because they were running and suggest running `agent-chat-sync sync` from a terminal once idle.
   - **Out-of-date ACP threads:** If `out_of_date > 0`, offer `--refresh-acp-threads` with a short caveat that replacing resets T3-only pins/titles.
   - **Where to find the synced chats (compact scope line):** Name the relevant registered T3 project path(s) (mentioning **Settled** only if Claude/Codex threads were imported) and Antigravity project/folder(s) (mentioning `CLI Project` only if chats fell outside a workspace folder). CLIs (`agy`, `gemini --resume`, `grok --resume`, `agent --resume`, `claude --resume`, `codex resume`) need no reload—just run from the chat's working directory.

## Reference: limits & expansion flags (mention only when asked or triggered)

- **Claude Code / Codex → T3 Code (`agentSessions.import`):** T3 Code `0.1.17` imports up to **200 messages/thread** (first user message + latest 199; native `~/.claude`/`~/.codex` stay untruncated — inspect full history with `show --max-turns 0 --max-chars 100000`), modified within **30 days**, up to **100 sessions/call** (scans up to 5,000 metadata transcripts / 20,000 files). Threads without T3 runs update in place; threads with T3 runs are protected (`out_of_date_threads`). Pass `--allow-mixed-t3-import` when importing a provider subset in a mixed project.
- **Cursor (IDE `agent-transcripts`, Desktop `state.vscdb`, SDK, CLI, ACP):** Reads all five Cursor stores, enriches IDE transcripts with Cursor Desktop composer titles, deduplicates identical checkpoint transcripts, skips subagents and ephemeral stubs, and syncs CLI ↔ ACP via full SQLite online backups (0-step/0-turn untitled stubs skipped unless `--include-empty`).
- **Gemini CLI (`~/.gemini/tmp/*/chats/`):** Reads and writes native `session-*.jsonl` (and reads legacy `.json`), maintains `~/.gemini/projects.json` and `.project_root`, respects `$rewindTo` / `$patch` / `$set`, skips subagents, and embeds `agentChatSync` provenance.
- **Grok Build CLI (`~/.grok/sessions/`):** Reads `summary.json` + `updates.jsonl` with `/rewind` filtering, skips subagents/hidden sessions and active PIDs (`active_sessions.json`), and writes native `summary.json` + `updates.jsonl` + `chat_history.jsonl` (readable by `grok --resume` and `grok export`).
- **Antigravity / Cursor ACP → T3 Code sidebar:** Full native history, unlimited by default (`--acp-import-limit 0`, up to 20 pages × 256 = 5,120 sessions/project). Generated Antigravity SQLite DBs initialize `PRAGMA user_version = 1` (`conversation_summaries.db` `user_version = 3`) so `agy acp` imports them cleanly. Built-in Grok Build (`driver: "cursor"`, `@cursor/sdk`) is native in T3 Code and readable via `list --source cursor-sdk` / `show` / `handoff`.
- **Inspect / handoff defaults:** `list` 25 (`--limit 0` for all), `search` 20 (`--limit 0`), `show`/`handoff` 12 turns & 12,000 chars (`--max-turns 0 --max-chars <N>`).

## What syncs automatically

- **Same-family lossless sync (Phase 1):**
  - **Antigravity (`~/.gemini/antigravity`, `antigravity-ide`, `antigravity-cli`, and T3 ACP dirs):** SQLite online backup of `conversations/<id>.db`, `brain/`, `annotations/`, `conversation_summaries.db`, and `agyhub_summaries_proto.pb` with distinct paired IDE/CLI UUIDs (`antigravity_links`), workspace project resolution, and conflict/fused-divergence forking.
  - **Cursor Agent CLI (`~/.cursor/chats`) ↔ Cursor ACP (`~/.cursor/acp-sessions`):** SQLite online backup of `store.db` + `meta.json` with conflict forking.
- **Cross-product hub conversion (Phase 2, default unless `--same-family-only`):**
  - Deterministic canonical turn conversion across all installed products allowed by `.devcontainer/config/agent-chat-sync/sync-targets.yaml`: **Claude Code (`~/.claude`)**, **Codex (`~/.codex`)**, **Grok Build CLI (`~/.grok/sessions`)**, **Cursor (IDE transcripts, Desktop `state.vscdb`, SDK, CLI, ACP)**, **Antigravity IDE/CLI**, **Gemini CLI (`~/.gemini/tmp/*/chats/`)**, and **T3 Code** (read-only source when running). Zero LLM calls; lineage and deduplication tracked in `~/.local/share/agent-chat-sync/sync.sqlite`.
- **Optional T3 Code spoke import (Phase 3, skipped cleanly when T3 Code is absent/stopped):**
  - **Claude Code / Codex → T3:** short-lived `t3 auth session issue` (revoked immediately) + `agentSessions.scan`/`import` with single-thread-per-logical-conversation dedupe.
  - **Antigravity / Cursor ACP → T3 sidebar:** `server.listAcpRegistrySessions` + `server.importAcpRegistrySession`, importing native ACP sessions and single-slot bridged conversations (`cursor`/`grok`/`gemini -> t3`) while skipping deduped converted copies.

## Command reference

### 1. Synchronize chats

```sh
# Preview configured sync across all installed products (writes nothing, creates no DB)
agent-chat-sync sync --dry-run

# Run configured sync using .devcontainer/config/agent-chat-sync/ (auto-discovered)
agent-chat-sync sync --create-projects

# Ignore config directory and sync all installed products directly
agent-chat-sync sync --no-config --create-projects

# Same-family lossless sync only (no cross-product conversion)
agent-chat-sync sync --same-family-only --create-projects

# Targeted cross-product sync between specific stores (overrides sync-targets.yaml)
agent-chat-sync sync --from cursor --to t3,gemini --create-projects
agent-chat-sync sync --from claude --to grok,codex
agent-chat-sync sync --from grok --to antigravity-ide --workspace /workspaces
agent-chat-sync sync --mode cross-product --from claude,codex --to grok

# One-way import into T3 Code or from T3 Code back to local agents
agent-chat-sync sync --from all --to t3 --mode one-way --create-projects
agent-chat-sync sync --from t3 --to all --mode one-way

# Filter by specific stores and/or workspace
agent-chat-sync sync --from antigravity --to t3 --mode two-way --workspace /workspaces
agent-chat-sync sync --from grok,gemini,claude,codex --to t3 --workspace /workspaces --create-projects
agent-chat-sync sync --from claude --to t3 --allow-mixed-t3-import --create-projects

# Expand or cap optional flags, set a soft time budget, or opt in to replacing idle out-of-date ACP sidebar threads
agent-chat-sync sync --include-empty --acp-import-limit 0 --create-projects
agent-chat-sync sync --time-budget 45 --create-projects
agent-chat-sync sync --refresh-acp-threads --create-projects
agent-chat-sync sync --json --create-projects
```

### 2. List, search, and inspect chats across all local tools (cross-provider, read-only)

```sh
# List chats across T3 Code, Antigravity, Grok Build CLI, Cursor, Gemini CLI, Claude Code, and Codex (--limit 0 for all)
agent-chat-sync list --limit 25
agent-chat-sync list --source cursor --limit 25
agent-chat-sync list --source gemini --limit 25
agent-chat-sync list --source grok --limit 25

# Search titles, workspaces, and transcripts across all providers (--limit 0 for all)
agent-chat-sync search "caddy"

# Read a formatted Markdown transcript from any provider (--max-turns 0 for all turns)
agent-chat-sync show cursor-transcripts:<session-id> --max-turns 12 --max-chars 12000
agent-chat-sync show gemini:<session-id> --max-turns 12 --max-chars 12000
agent-chat-sync show grok:<session-id> --max-turns 12 --max-chars 12000
agent-chat-sync show antigravity-ide:<conversation-id> --max-turns 12 --max-chars 12000
agent-chat-sync show t3:<thread-id> --max-turns 0 --max-chars 100000
```

### 3. Hand off a chat across different providers (prompt-seeded)

```sh
# Preview the handoff first (does not call any model or create a thread)
agent-chat-sync handoff --from antigravity-ide:<id> --to t3 --project /workspaces --dry-run

# Create a new T3 Code thread seeded with the transcript (uses official `t3 thread start`)
agent-chat-sync handoff --from grok:<session-id> --to t3 --project /workspaces \
  --max-turns 0 --max-chars 50000 \
  --prompt "Continue implementing the remaining tasks from this conversation."

# Seed a new Antigravity IDE conversation from a T3/Claude/Codex/Grok/Cursor/Gemini chat (uses ConversationService when inside Antigravity)
agent-chat-sync handoff --from t3:<thread-id> --to antigravity
```

## Automatic setup-time sync configuration (`.devcontainer/config/agent-chat-sync/`)

Automatic sync is enabled by default (`auto_sync: true` in `.devcontainer/config/agent-chat-sync/agent-chat-sync.config.yaml`) whenever the single `agent_chat_sync: true` flag is enabled in `feature_config.yaml`. It runs **only once on container startup** inside `devcontainer` via `super-projects-startup` (using whichever coding tools are installed in `devcontainer`), and never runs on IDE attach or `./ide`.

- **Disable or tune auto-sync locally** in gitignored `.devcontainer/config/agent-chat-sync/agent-chat-sync.config.override.yaml`:
  ```yaml
  auto_sync: false
  ```
- **Customize exact agent-to-agent pairs** in `.devcontainer/config/agent-chat-sync/sync-targets.yaml` (or gitignored `sync-targets.override.yaml`):
  ```yaml
  cursor:
    default: false
    t3: true
    gemini: true
  ```
