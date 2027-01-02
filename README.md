# super_projects

A shared, containerized parent directory for software teams that codifies development tools, desktop GUI (Graphical User Interface), and AI agent configuration in Git.

Clone your project repositories inside this directory as untracked subdirectories so every repository shares the same devcontainer environment.

## Getting started

### Prerequisites

- Linux, macOS, or Windows with [WSL2](https://learn.microsoft.com/en-us/windows/wsl/install) (Windows IDE users must enable `"dev.containers.executeInWSL": true` in user settings; see [host initialization](.devcontainer/config/automated_configuration_processes/.directory_information.md)).
- [Docker](https://www.docker.com/products/docker-desktop/) installed and running (with Buildx 0.37.2+, use Docker Compose 5.7.0+ for [build-input permission support](https://github.com/docker/compose/pull/14325)).
- Any [Dev Containers–compatible IDE](https://containers.dev/supporting) (VS Code, Cursor, Antigravity IDE, Zed, JetBrains) or the `devcontainer` / Docker Compose CLI (Command-Line Interface).

### Initial setup

Clone this repository directly for individual use, or fork and rename it once for your team (see [naming configuration](.devcontainer/config/naming/.directory_information.md) for custom project names and side-by-side clones):

```sh
git clone git@github.com:SamuelFrost/super_projects.git
cd super_projects
```

<details>
<summary>Fork once for an organization (keep an upstream remote)</summary>

1. Create an empty repository on your Git host, then clone and repoint remotes:
   ```sh
   git clone https://github.com/SamuelFrost/super_projects.git
   cd super_projects
   git remote rename origin upstream
   git remote add origin git@github.com:<your-org>/super_projects.git
   git push -u origin --all && git push --tags
   ```
2. Optionally rename the Compose project in [`.devcontainer/config/naming/compose.naming.yaml`](.devcontainer/config/naming/compose.naming.yaml) (pull future updates with `git fetch upstream && git merge upstream/main`).

</details>

### Starting and stopping

- **IDE:** Open this directory and run **Reopen in Container** (or **Rebuild Container** after config changes).
- **Dev Containers CLI:**
  ```sh
  devcontainer up --remove-existing-container
  devcontainer exec bash
  ```
- **Docker Compose CLI:**
  ```sh
  ./not_devcontainer up -d
  ./not_devcontainer exec devcontainer bash
  ```
- **Stop:** Run `./not_devcontainer down` (add `-v` to also remove persisted volumes; see [reset and cleanup](.devcontainer/persist/README.md#reset-a-store)).

### Accessing the container

- **Terminal:** Run `devcontainer exec bash` or `./not_devcontainer exec devcontainer bash`.
- **Direct IDE attach:** Run `./ide cursor`, `./ide code`, or `./ide antigravity-ide` from the host after `devcontainer up` (run `./ide --help` for workspace and editor flags).
- **Desktop GUI (noVNC):** Open `http://localhost:6080/vnc.html` in your browser and select **Connect**.
- **T3 Code:** Open `http://localhost:3773` on the host and run `t3 pair` inside the container (see [T3 Code configuration](.devcontainer/config/t3-code/.directory_information.md)).

## What's included

The devcontainer is a modular **Ubuntu 24.04** image controlled by flat boolean flags in [`.devcontainer/config/feature_config/feature_config.yaml`](.devcontainer/config/feature_config/feature_config.yaml) (see [`feature_information.md`](.devcontainer/config/feature_config/feature_information.md) for sizes and details).

- **Core tools (on by default):** `git`, `gh`, OpenSSH client, Docker CLI/Compose/Buildx, Dev Containers CLI, Node.js 24, Python 3, build toolchain, `vim`, `ripgrep`, `ffmpeg`, `poppler-utils`, and lazy [`mise`](https://mise.jdx.dev) runtimes ([`.mise.toml`](.mise.toml)).
- **Desktop & browser (on by default):** XFCE + noVNC (`http://localhost:6080/vnc.html`) and Google Chrome with remote debugging (`CHROME_REMOTE_DEBUGGING_PORT`, default `9223`).
- **T3 Code & agent tooling (on by default):** Auto-started T3 Code (`http://localhost:3773`), standalone [`agent-chat-sync`](.devcontainer/config/agent-chat-sync/.directory_information.md), and modular agent packages under [`.devcontainer/config/agents/`](.devcontainer/config/agents/.directory_information.md) projected to all supported AI tools.
- **Minimal mode (all flags `false`):** Builds a zero-`apt-get` Ubuntu 24.04 container (~78 MB unpacked rootfs) with no named volumes or sidecars.
- **Opt-in features (`false` by default):** Desktop IDEs (`vscode`, `cursor`, `antigravity`), AI CLIs and desktop apps (`claude_cli`, `codex_cli`, `grok_build_cli`, `gemini_cli`, `antigravity_cli`, `t3_code_desktop`, `chatgpt_desktop`, `claude_desktop`), cloud CLIs (`azure_cli`, `google_cloud_cli`), `harness2`, [Caddy HTTPS proxy](.devcontainer/config/caddy/.directory_information.md), [Localhost Forward Proxy](.devcontainer/tools/localhost_forward_proxy/.directory_information.md), and [local LLM (`lllm` + Ollama)](.devcontainer/config/lllm/.directory_information.md).

## Guides and configuration

| Topic | Where to configure / read more |
|---|---|
| Feature toggles, defaults, & sizes | [`.devcontainer/config/feature_config/`](.devcontainer/config/feature_config/.directory_information.md) and [`feature_information.md`](.devcontainer/config/feature_config/feature_information.md) |
| Agent profiles, skills, subagents, & MCP servers | [`.devcontainer/config/agents/`](.devcontainer/config/agents/.directory_information.md) and [`packages/`](.devcontainer/config/agents/packages/.directory_information.md) |
| T3 Code, T3 Connect, & multi-container HTTPS linking | [`.devcontainer/config/t3-code/`](.devcontainer/config/t3-code/.directory_information.md) and [`.devcontainer/config/caddy/`](.devcontainer/config/caddy/.directory_information.md) |
| Cross-tool agent chat sync (`agent-chat-sync`) | [`.devcontainer/config/agent-chat-sync/`](.devcontainer/config/agent-chat-sync/.directory_information.md) and [`.devcontainer/tools/agent-chat-sync/`](.devcontainer/tools/agent-chat-sync/.directory_information.md) |
| Local LLM (`lllm` + Ollama / Gemma 4) | [`.devcontainer/config/lllm/`](.devcontainer/config/lllm/.directory_information.md), [hardware guide](.devcontainer/config/lllm/local_llm_spec_guideline.md), and [`tools/lllm/`](.devcontainer/tools/lllm/.directory_information.md) |
| Host init (SSH agent, `known_hosts`, `HOST_WORKSPACE_DIR`, UIDs, architecture) | [`.devcontainer/config/automated_configuration_processes/`](.devcontainer/config/automated_configuration_processes/.directory_information.md) |
| Persisted volumes, host browser logins, IDE settings, & cleanup | [`.devcontainer/persist/README.md`](.devcontainer/persist/README.md) |
| AI privacy defaults & provider training opt-outs | [`.devcontainer/privacy/README.md`](.devcontainer/privacy/README.md) |
| Project naming & side-by-side clones | [`.devcontainer/config/naming/`](.devcontainer/config/naming/.directory_information.md) |
| Raw Docker Compose overrides | [`.devcontainer/config/miscellaneous_overrides/`](.devcontainer/config/miscellaneous_overrides/.directory_information.md) |
| Build cache, desktop launchers, & seccomp profile | [`.devcontainer/`](.devcontainer/.directory_information.md), [`desktop/`](.devcontainer/desktop/.directory_information.md), and [`seccomp/README.md`](.devcontainer/seccomp/README.md) |
| Shared runtimes, system packages, & IDE extensions | [`.mise.toml`](.mise.toml), [`.devcontainer/Dockerfile`](.devcontainer/Dockerfile), and [`.devcontainer/devcontainer.json`](.devcontainer/devcontainer.json) |
| Sample Rails Compose project | [`.samples/rails_sample_app/rails_sample_app_initialization.md`](.samples/rails_sample_app/rails_sample_app_initialization.md) |

## Upgrading

Check [`VERSION`](VERSION) and [`CHANGELOG.md`](CHANGELOG.md) before rebuilding after pulling updates, because `0.x` minor releases may require config migration.

## What's tracked in git

| Path | Purpose |
|---|---|
| `.devcontainer/` | Dockerfile, Compose layers, feature flags, user-global agent packages, and helper tools (`agent-chat-sync`, `agent-config-sync`) |
| `AGENTS.md` | Tracked root agent instructions (never overwritten by container startup) |
| `.agents/`, `.claude/`, `.codex/`, `.cursor/`, `.gemini/`, `.grok/`, `.mcp.json`, `.vscode/`, `.github/`, `CLAUDE.md`, `GEMINI.md` | Standard workspace agent and IDE config paths (tracked when present so provider self-updates like `/learn` show normal Git diffs; plans, `.claude/settings.local.json`, `CLAUDE.local.md`, and `AGENTS.override.md` stay ignored) |
| `.mise.toml` | Workspace fallback lazy tool versions |
| `not_devcontainer` | Runs Docker Compose with the exact `devcontainer.json` file chain and host init |
| `ide` | Opens the running devcontainer directly in a host VS Code–compatible IDE |
| `README.md`, `CHANGELOG.md`, `VERSION`, `LICENSE` | Overview, release notes, semantic version, and license |

Cloned project subdirectories and personal/localized packages under `.devcontainer/config/agents/packages/<category>/` stay untracked by default.

## License

Licensed under the [Super Projects License](LICENSE), which covers only the tracked `super_projects` scaffold and never applies to your proprietary projects, code, or data.

- Keep a copy of the [Super Projects License](LICENSE) in any repository or distribution that incorporates scaffold files.
- Credit **Samuel Anthony Frost** with a link to a contact page he manages (such as [GitHub](https://github.com/SamuelFrost), [LinkedIn](https://www.linkedin.com/in/samuel-frost-0a8711a3), or [X](https://x.com/Samuelfrost7)), which including `LICENSE` satisfies.
- Section 5 permits upstreaming sanitized, generic tooling improvements without affecting proprietary business logic or private infrastructure.

## Consulting

I freelance in Japan and am available for team environment setup, customization, or general software development via [GitHub](https://github.com/SamuelFrost), [LinkedIn](https://www.linkedin.com/in/samuel-frost-0a8711a3), or [X](https://x.com/Samuelfrost7).
