# Persisted tool state (named volumes)

Docker-managed named volumes preserve tool state across container recreation on macOS Docker Desktop, WSL2, and Linux. Only volumes for features enabled in `.devcontainer/config/feature_config/feature_config.yaml` / `feature_config.override.yaml` are declared and mounted (setting all features to `false` creates zero named volumes). Devcontainer tool-state volumes have shortcuts under `.devcontainer/persist/` for browsing **inside the container**. These shortcuts are not host bind mounts and can look empty on the host.

Volume names are prefixed by the Compose project name. Set a distinct name in `config/naming/compose.naming.override.yaml` for each clone so separate environments do not share credentials and histories. Changing the project name does not move existing data.

| Shortcut | Docker volume | Container mount | Contents |
|----------|---------------|-----------------|----------|
| `codex/` | `<name>_codex-state` | `~/.codex` | Codex CLI, ChatGPT desktop, and IDE `openai.chatgpt` extension state and sessions |
| `chatgpt/` | `<name>_chatgpt-state` | `~/.config/Codex` | ChatGPT desktop profile |
| `claude-code/` | `<name>_claude-code-state` | `~/.claude` | Claude Code CLI and Claude Desktop shared config and sessions |
| `claude-desktop/` | `<name>_claude-desktop-state` | `~/.config/Claude` | Claude Desktop profile |
| `grok/` | `<name>_grok-data` | `~/.grok` | Unified Grok Build CLI (`grok` / `agent`) login, config, unpacked runtime, logs, and sessions (`grok_build_cli: true`) |
| `cursor/` | `<name>_cursor-data` | `~/.cursor` | Grok Build SDK (`@cursor/sdk`), Cursor desktop, and remote IDE state, plans, and sessions |
| `cursor-config/` | `<name>_cursor-config-state` | `~/.config/cursor` | Cursor Agent, desktop, and remote IDE Linux login and configuration |
| `cursor-desktop/` | `<name>_cursor-desktop-state` | `~/.config/Cursor` | Cursor IDE profile |
| `cursor-server/` | `<name>_cursor-server-state` | `~/.cursor-server` | Cursor remote server, extensions, settings, and remote workspace state |
| `vscode-profile/` | `<name>_vscode-profile-state` | `~/.config/Code` | VS Code settings, workspace state, chat history, and account profile |
| `vscode-extensions/` | `<name>_vscode-extensions-state` | `~/.vscode` | VS Code desktop CLI state and previously installed local extensions |
| `vscode-server/` | `<name>_vscode-server-state` | `~/.vscode-server` | VS Code remote server, extensions, settings, user MCP config, and remote workspace state |
| `copilot/` | `<name>_copilot-data` | `~/.copilot` | GitHub Copilot user-global skills installed when `vscode` or `vscode_remote` is enabled |
| `antigravity-ide-profile/` | `<name>_antigravity-ide-profile-state` | `~/.config/Antigravity IDE` | Antigravity IDE settings, workspace state, chat history, and account profile |
| `antigravity-ide/` | `<name>_antigravity-ide-state` | `~/.antigravity-ide` | Antigravity IDE local extensions and CLI state |
| `antigravity-ide-server/` | `<name>_antigravity-ide-server-state` | `~/.antigravity-ide-server` | Antigravity IDE remote server, extensions, settings, and remote workspace state |
| `antigravity-config/` | `<name>_antigravity-config-state` | `~/.config/antigravity` | Antigravity CLI, desktop, and remote IDE file-based plugin secrets and credential scope state |
| `gemini/` | `<name>_gemini-data` | `~/.gemini` | Gemini CLI, Antigravity CLI (`agy`), and Antigravity IDE conversations, sessions, settings, and caches |
| `agent-chat-sync/` | `<name>_agent-chat-sync-data` | `~/.local/share/agent-chat-sync` | Neutral `agent-chat-sync` SQLite hub (`sync.sqlite`) storing conversation lineage, canonical turns, FTS5 search index, and sync state (`agent_chat_sync: true`) |
| `agent-config-sync/` | `<name>_agent-config-sync-data` | `~/.local/share/agent-config-sync` | Managed user-global package state (`managed-user-packages.json`) written by `agent-config-sync install-packages` (`use_agents_package: true`) |
| `t3/` | `<name>_t3-data` | `~/.t3` | T3 Code server runtime, SQLite database, pairing sessions, T3 Connect login, and `userdata/settings.json` |
| `t3-desktop/` | `<name>_t3-desktop-state` | `~/.config/t3code-v2` | T3 Code Linux desktop app profile and separate `t3-home/` runtime (when `t3_code_desktop: true`) |
| `chrome/` | `<name>_chrome-devtools-mcp-profile` | `~/chrome-profile` | Browser logins, profiles, extensions; Gemini web app; separate `pwa/` profile |
| `gh/` | `<name>_gh-data` | `~/.config/gh` | GitHub CLI authentication |
| `gcloud/` | `<name>_gcloud-config` | `~/.config/gcloud` | Google Cloud CLI (`gcloud`) config and Application Default Credentials (`google_cloud_cli: true`) |
| `harness2-dependencies/` | `<name>_harness2-dependencies` | `/opt/harness2/src/dependencies` | Harness² benchmark checkouts, Bun/Python venvs, datasets, and Codex bridge state (`harness2: true`) |
| `harness2-runs/` | `<name>_harness2-runs` | `/opt/harness2/src/runs` | Harness² default benchmark runs and evaluation results (`harness2: true`) |
| `git/` | `<name>_git-config` | `~/.config/git` | Git configuration |
| `mise/` | `<name>_mise-data` | `~/.local/share/mise` | Runtime/tool installations and caches |
| `caddy/` | `<name>_caddy-data` | `.devcontainer/persist/caddy` (`:ro` in `devcontainer`, `/data` in `caddy`) | Caddy sidecar state (`caddy: true`); public root CA is exported to `caddy/root.crt` (private keys stay root-only) |
| No devcontainer shortcut | `<name>_local-llm` | `/root/.ollama` in `local-llm` | Ollama downloaded models and model metadata |

## Application storage

Each application uses its normal directory, mounted directly from a named Docker
volume. Image-installed application binaries remain outside these volumes.
Downloaded remote IDE servers, extensions, and mise-managed tools persist in
their respective volumes. CLI and desktop applications retain separate profiles
and may require separate logins.

`CLAUDE_CONFIG_DIR=/home/developer/.claude` keeps global `.claude.json` inside the persisted `~/.claude` directory as well.

Opening a terminal and container startup diagnostics do not access GitHub credentials; use `gh auth status` explicitly to check them.

`~/.config/git/config` is pre-created inside the `git-config` volume so `git config --global` writes there instead of an ephemeral `~/.gitconfig`. This keeps your Git `user.name` and `user.email` across container rebuilds even for editors like Antigravity IDE that do not copy host `~/.gitconfig` on attach.

Gemini's GUI uses the shared Chrome profile rather than a separate native desktop store. Host IDE installations have their own profiles. The local `lllm` database and transcripts remain on the workspace bind mount under `.devcontainer/tools/lllm/.adk/` and `.devcontainer/tools/lllm/.local_only/`; Ollama models and metadata persist in the separate `local-llm` service’s volume across service recreation and image rebuilds. Changing `GEMMA_MODEL` retains previously downloaded models; use `ollama rm` in that service to remove models no longer needed.

Changing `CODEX_HOME`, `CLAUDE_CONFIG_DIR`, `CURSOR_CONFIG_DIR`, `GEMINI_CLI_HOME`, or XDG paths requires corresponding storage changes. Environment-provided API keys must still be supplied after rebuilding. Apps can expire logins or prune old sessions according to their retention settings. Volumes persist on the selected Docker daemon; they do not automatically synchronize between machines.

## Login from the host browser

Run these commands in an interactive terminal **inside the container**, then open
the supplied authorization URL in your host browser. Complete sign-in there using
your existing browser session or password manager. The provider issues credentials
to the container application; your account password need not enter the container.

| Tool | Container login command | Host browser action |
| --- | --- | --- |
| Codex | `codex login --device-auth` | Open the URL and enter the one-time code. Device login must be enabled in your account or workspace settings. |
| Claude Code | `claude auth login` (or `/login` inside Claude) | Open the supplied URL and approve access. If shown an authorization code, paste it into Claude's terminal prompt. |
| Grok Build CLI | `grok login --device-auth` | Open the printed URL and enter the one-time code (or run `grok` in a container browser session). |
| Gemini CLI | `NO_BROWSER=true gemini` | Select Google login and follow the manual URL/code prompts. |
| Antigravity CLI | `agy login --no-browser` | Open the printed URL, sign in, and paste the authorization code (or full callback URL) into the prompt. |
| T3 Connect | `t3 connect link --headless` (or `t3 connect`) | Open the printed sign-in link on any device to link this environment (depends on `cloudflared`, auto-enabled by `t3_code: true` so `/usr/local/bin/cloudflared` is installed in the image; set `remote_connect_hint: true` in `.devcontainer/config/t3-code/t3-code.config.override.yaml` for a startup hint). |
| Google Cloud (`gcloud`) | `gcloud auth application-default login --no-browser` (or `gcloud auth login --no-browser`) | Run the printed auth command on a machine with a browser (or open the sign-in flow) and paste the response into the container; credentials persist in `gcloud-config` (`~/.config/gcloud`). |

The resulting login state uses the volumes listed above and survives rebuilds.
Applications refresh credentials according to provider behavior; expired or revoked
access can require another login. CLI login does not automatically sign in separate
desktop apps or websites. Their own login flows can require application-specific
callback handling.

Sources: [Codex authentication](https://learn.chatgpt.com/docs/auth),
[Claude Code authentication](https://code.claude.com/docs/en/authentication),
[Grok Build CLI documentation](https://docs.grok.com/build/overview),
[Gemini's manual authorization implementation](https://github.com/google-gemini/gemini-cli/blob/main/packages/core/src/code_assist/oauth2.ts),
and [Antigravity authentication](https://antigravity.google/docs/install).

### Credential protection boundary

Host-browser authorization separates your account password from the container,
but access and refresh tokens are still reusable credentials stored inside it.
API-key authentication likewise supplies a reusable secret to the container.
Agents running as the same user can access application state, and access to the
host Docker socket can bypass container file permissions. Passwords entered into
the container's agent-controlled browser may also be observed during login.

Credential encryption and stronger isolation from agents are deferred work; this
setup does not provide a shared encrypted credential store. Keep original passwords
and SSH private keys on the host, using host SSH-agent forwarding for SSH. Host
disk encryption (FileVault, BitLocker, or Linux LUKS) can protect Docker storage
while offline when the volume containing that storage is encrypted; it does not
protect credentials from processes in a running, unlocked environment.

## Host and desktop IDE boundaries

Cursor, VS Code, and Antigravity IDE desktop launchers open `/workspaces`. Project `.vscode/`,
`.cursor/`, and `.code-workspace` files are shared through the workspace bind mount.
Open the same folder or saved workspace consistently: each has its own IDE
workspace settings and history.

Host-connected IDEs and desktop IDEs keep separate profiles and chat histories.
The remote server volumes preserve container-side servers, remote extensions,
and workspace state; they do not synchronize host profiles with desktop profiles.
Only the preference files described below are shared from the host.

## Host user settings

The host `initializeCommand` automatically detects existing stable VS Code,
Cursor, and Antigravity IDE user settings and key mappings and adds a read-only bind for each existing
`settings.json` and `keybindings.json` file at
its corresponding desktop profile path. The host is authoritative for user
preferences; project and `.code-workspace` settings remain editable and shared
through the workspace bind mount.

| Initialization environment | Settings discovery |
| --- | --- |
| macOS | `~/Library/Application Support/{Code,Cursor,Antigravity IDE}/User/settings.json` |
| Linux | `${XDG_CONFIG_HOME:-~/.config}/{Code,Cursor,Antigravity IDE}/User/settings.json` |
| Windows through WSL | Ask PowerShell for the current Windows user's AppData, convert it with `wslpath`, and use existing Windows profiles; otherwise fall back to native Linux profiles. |
| Windows POSIX shell (MSYS/Git Bash/Cygwin) | Use `APPDATA`, converting with `cygpath` when available. The existing devcontainer host hooks still require a POSIX shell. |
| Nested container or remote Docker endpoint | Keep the container's persisted preferences; do not guess the original host's paths. |

The generated `automated_configuration_processes/host_ide_settings/compose.host-ide-settings.yaml` is ignored by Git.
Missing preference files leave the container’s persisted preferences in use.

For custom or portable profiles, the optional host environment variables
`SUPER_PROJECTS_VSCODE_USER_SETTINGS`, `SUPER_PROJECTS_CURSOR_USER_SETTINGS`,
and `SUPER_PROJECTS_ANTIGRAVITY_USER_SETTINGS`
select explicit absolute settings-file paths. Key mappings are discovered beside
that file; `SUPER_PROJECTS_VSCODE_USER_KEYBINDINGS`,
`SUPER_PROJECTS_CURSOR_USER_KEYBINDINGS`, and
`SUPER_PROJECTS_ANTIGRAVITY_USER_KEYBINDINGS` can select separate absolute keybindings
files. If only a keybindings override is supplied, settings are discovered beside
it. Set `SUPER_PROJECTS_HOST_IDE_SETTINGS=disabled`
to keep independent container user preferences. These variables take effect
during host initialization.

Edit user preferences through the host IDE; container user settings are read-only
while shared. A host editor that replaces the file atomically can leave an
existing file mount on the old inode; recreate the container to refresh it.
Machine-specific absolute paths are not rewritten. Shared `settings.json` and
`keybindings.json` files are mounted in full, so anything inside them (including
inline credentials) is readable in the container; separate credential stores,
profiles, extensions, and chat databases are not mounted. Key mappings are shared
as written: macOS modifier keys and OS-specific `when` conditions are not translated. Use project
or workspace settings for container-specific overrides. Existing privacy policies
and desktop telemetry flags still apply.

## Editor extensions

Dev Containers clients install the extensions listed in
[`devcontainer.json`](../devcontainer.json) during editor setup. The browser
desktop launchers for VS Code, Cursor, and Antigravity IDE use the `extensions`
directory of the corresponding remote server (`~/.vscode-server/extensions`,
`~/.cursor-server/extensions`, and `~/.antigravity-ide-server/extensions`), so an
extension installed or updated from the host editor or from the desktop editor is
available in both. Restart the other editor to pick up changes if it's already
open. Extensions that run only in the host editor stay on the host. The `code`,
`cursor`, and `antigravity-ide` terminal commands do not use these stores unless
given the same `--extensions-dir`.

Before the desktop starts, Compose runs `editor-profile-init` (only when one or
more desktop IDEs are enabled) to prepare the persisted desktop profiles for the
configured developer UID. Host settings and keybindings are mounted read-only
only for enabled desktop IDEs.

Editor profiles and remote extension stores persist across rebuilds. The
browser desktop launchers use the server stores in place of any extensions
previously installed into the standalone desktop directories.

See [privacy controls](../privacy/README.md) for telemetry policies and provider
account training settings.

## Reset a store

Ordinary `./not_devcontainer down` preserves all named volumes. Stop the containers before removing one store:

```sh
docker volume rm <name>_codex-state
```

### Full container, volume, and image cleanup

Run per Compose project name if you use multiple clones:

```sh
# Stop services and delete this project's network and all named volumes (keeps built images):
./not_devcontainer down -v

# Also delete built images and orphaned containers for this project:
./not_devcontainer down -v --rmi all --remove-orphans
```

Sources: [Docker volumes](https://docs.docker.com/engine/storage/volumes/), [Gemini sessions](https://github.com/google-gemini/gemini-cli/blob/main/docs/cli/session-management.md), [Codex authentication](https://learn.chatgpt.com/docs/auth), [Claude configuration](https://code.claude.com/docs/en/settings), [Cursor installation](https://cursor.com/docs/get-started/quickstart), [ChatGPT Linux installation](https://learn.chatgpt.com/docs/linux/linux-app), [Claude Desktop installation](https://support.claude.com/en/articles/10065433-install-claude-desktop).

## SSH (host agent — keys not in the container)

Private keys are never mounted into the container; host initialization forwards the host `ssh-agent` socket to `/ssh-agent.sock` and bind-mounts `~/.ssh/known_hosts` read-only. See [`../config/automated_configuration_processes/.directory_information.md`](../config/automated_configuration_processes/.directory_information.md) for macOS, Linux, and WSL2 SSH setup details.
