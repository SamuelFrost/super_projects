---
name: sync-agent-chats
description: Synchronize local agent chat history across T3 Code, Antigravity IDE/CLI, Cursor / Grok Build / Cursor Agent CLI, Claude Code, and Codex, or search and hand off conversation context between tools. Trigger when the user asks to sync chats, import chat history into T3 Code, bring T3 Code chats back into Antigravity IDE/CLI or Cursor Agent CLI, search conversations across tools, or continue a conversation from another agent tool.
---

# Sync Agent Chats (`t3-chat-sync`)

Use `/usr/local/bin/t3-chat-sync` to synchronize chat histories between T3 Code and local agent providers without editing T3 Code's SQLite event tables or touching credentials.

## Communication style

Keep messages to the user **concise and scannable**. Do not dump every provider limit or list unchanged directions one by one. Briefly state how sync handles the relevant cases and give only the recommendations that apply to the user's situation.

## Interactive workflow

### 1. Ask scope and direction concisely (only if not already specified)

If the user has not already named the scope/direction, present the choices briefly with a clear recommendation:

1. **Full two-way sync (recommended):** Sync all local agents (Claude Code, Codex, Cursor Agent CLI, Antigravity IDE/CLI) with T3 Code and auto-register missing T3 projects (`t3-chat-sync sync --direction two-way --create-projects`).
2. **Specific provider(s) or workspace:** Two-way sync for selected provider(s) (`--providers antigravity|cursor|claude,codex`, optional `--workspace <path>`).
3. **One-way sync:**
   - **Agents → T3 Code (`--direction to-t3`):** Import into T3 without writing back to IDE/CLI stores.
   - **T3 Code → local agents (`--direction from-t3`):** Copy T3/ACP chats back to Antigravity IDE and Cursor Agent CLI (Claude Code and Codex are already shared natively).
4. **Read-only inspect or cross-provider handoff:** `list`, `search`, `show`, or `handoff`.

Include a **one-sentence note on how defaults behave** (instead of reciting every provider limit upfront):

- Safe defaults skip currently running and empty chats, never delete existing T3 threads, and fork diverged chats instead of overwriting. (Mention specific provider limits only if the user asks or if a run actually hits one.)

### 2. How sync handles edge cases (inform the user concisely when relevant)

- **Active chats skipped:** Running conversations (including the current thread if `/sync-agent-chats` was triggered inside it) and databases modified within the last few seconds are skipped (`skipped_active`) to prevent corruption. Recommend running `t3-chat-sync sync` from a terminal or another idle chat if the user wants the currently active chat synced.
- **Diverged chats & live T3 threads forked, never overwritten:**
  - If two stores diverged, or if an IDE/CLI copy progressed ahead of a live (or superseded) T3 thread with existing runs, `t3-chat-sync` keeps T3's thread intact, forks the diverged branch under a distinct UUID and label (e.g., `<title> (antigravity-ide)` / `(antigravity-cli)` / `(cursor-cli)`), and imports the fork as a separate T3 thread.
  - If an older sync had already merged IDE turns into a T3-backed Antigravity CLI database, `t3-chat-sync` detects and extracts that IDE branch into a deterministic forked chat in both T3 Code and Antigravity IDE without duplicating future syncs.
  - Generic Antigravity auto-titles (`Configure T3 Code interaction mode`) on T3-backed chats are normalized to T3 Code's thread title in Antigravity IDE.
- **Out-of-date ACP threads kept by default:** T3 Code `0.1.17` cannot update imported ACP threads in place without deleting and re-importing (which resets T3-only metadata like pins or custom titles). By default these are left untouched and reported under `out_of_date_threads`; only recommend `--refresh-acp-threads` when `out_of_date > 0`.
- **Sandbox check (Antigravity IDE):** If running inside Antigravity IDE's sandboxed terminal causes `127.0.0.1:3773` or `~/.gemini/antigravity-cli` to be skipped, recommend re-running outside the sandbox with local access.
- **Handoff confirmation:** Confirm before running `t3-chat-sync handoff` (without `--dry-run`) because it submits an initial prompt to a model. Never copy or expose credentials, pairing tokens, or `secrets/`.

### 3. Concise post-sync report

After a live sync, report briefly using `t3-chat-sync sync`'s output (avoid walls of text):

1. **What changed (and how special cases were handled):**
   - List moved, imported, or forked chat titles grouped by active direction; summarize all unchanged directions in one compact line (e.g., `Already up to date: Claude Code, Codex, Cursor, Antigravity IDE -> CLI`).
   - Mention any `forked`, `skipped_active`, `out_of_date`, or `metadata_normalized` counts/titles briefly so the user knows why anything was forked, skipped, or renamed.
2. **Actionable recommendations (include only those that apply):**
   - **Reload Antigravity IDE (`Developer: Reload Window`):** Recommend whenever chats synced, forked, or normalized into `antigravity-ide` so `agy --hub` refreshes its sidebar. (Note: attached Remote-Containers windows share the container's `~/.gemini/antigravity`; unattached local host windows read the host's own directory.)
   - **Refresh T3 Code UI:** Recommend only if threads were imported or refreshed and don't appear immediately.
   - **Skipped active chats:** If `skipped_active > 0`, note which chat(s) were skipped because they were running and suggest running `t3-chat-sync sync` from a terminal once idle.
   - **Out-of-date ACP threads:** If `out_of_date > 0`, offer `--refresh-acp-threads` with a short caveat that replacing resets T3-only pins/titles.
   - **Where to find the synced chats (compact scope line):** Name the relevant registered T3 project path(s) (mentioning **Settled** only if Claude/Codex threads were imported) and Antigravity project/folder(s) (mentioning `CLI Project` only if chats fell outside a workspace folder). CLIs (`agy`, `agent --resume`, `claude --resume`, `codex resume`) need no reload—just run from the chat's working directory.

## Reference: limits & expansion flags (mention only when asked or triggered)

- **Claude Code / Codex → T3 Code (`agentSessions.import`):** T3 Code `0.1.17` imports up to **200 messages/thread** (first user message + latest 199; native `~/.claude`/`~/.codex` stay untruncated — inspect full history with `show --max-turns 0 --max-chars 100000`), modified within **30 days**, up to **100 sessions/call** (scans up to 5,000 metadata transcripts / 20,000 files). Threads without T3 runs update in place; threads with T3 runs are protected (`out_of_date_threads`). Pass `--allow-mixed-t3-import` when importing a provider subset in a mixed project.
- **Cursor CLI ↔ Cursor ACP & Antigravity IDE ↔ CLI:** No length or count limit (full SQLite online backups). 0-step/0-turn untitled stubs are skipped unless `--include-empty` is passed.
- **Antigravity / Cursor ACP → T3 Code sidebar:** Full native history, unlimited by default (`--acp-import-limit 0`, up to 20 pages × 256 = 5,120 sessions/project). Built-in Grok Build (`driver: "cursor"`, `@cursor/sdk`) is native in T3 Code and readable via `list --source cursor-sdk` / `show` / `handoff`.
- **Inspect / handoff defaults:** `list` 25 (`--limit 0` for all), `search` 20 (`--limit 0`), `show`/`handoff` 12 turns & 12,000 chars (`--max-turns 0 --max-chars <N>`).

## What syncs automatically (same-provider)

- **Claude Code (`~/.claude`) and Codex (`~/.codex`) ↔ T3 Code:** T3 → Claude/Codex is native; Claude/Codex → T3 uses short-lived `t3 auth session issue` (revoked immediately) + `agentSessions.scan`/`import`.
- **Cursor Agent CLI (`~/.cursor/chats`) ↔ Cursor ACP (`~/.cursor/acp-sessions`) ↔ T3 Code:** SQLite online backup of `store.db` + `meta.json` with conflict forking; legacy Cursor ACP imports via `server.importAcpRegistrySession` when enabled.
- **Antigravity (`~/.gemini/antigravity`, `antigravity-ide`, `antigravity-cli`, and T3 ACP dirs) ↔ T3 Code:** SQLite online backup of `conversations/<id>.db`, `brain/`, `annotations/`, `conversation_summaries.db`, and `agyhub_summaries_proto.pb` with distinct paired IDE/CLI UUIDs (`antigravity_links`), workspace project resolution, conflict/fused-divergence forking, and T3 sidebar import via `server.importAcpRegistrySession`. Standalone Gemini CLI (`~/.gemini/tmp/...`) is separate.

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

# Expand or cap optional flags, set a soft time budget, or opt in to replacing idle out-of-date ACP sidebar threads
t3-chat-sync sync --include-empty --acp-import-limit 0 --create-projects
t3-chat-sync sync --time-budget 45 --create-projects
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
