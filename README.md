# super_projects

A containerized parent-directory environment for software development teams.

`super_projects` is a template for a containerized development environment designed to be your projects' parent directory. Rather than the traditional approach of configuring each machine individually or per project, the environment (Docker, tools, desktop GUI, AI tooling, internal company tools, common tooling, etc.) is codified here and shared via git.

It is intended to be used as a template for your company's work environment with convenient tools for development and enhancing AI agent capabilities for every day tasks available by default.

Projects are meant to live as separate, repositories inside this folder untracked by this repository.

## Getting started

Clone this repository and open it with an IDE that supports Dev Containers, or use the Dev Containers CLI, to get a fully configured development container your whole team/organization can share.

### Prerequisites

- Linux or macOS. On Windows, use [WSL2](https://learn.microsoft.com/en-us/windows/wsl/install)
- Docker installed and running. [Docker Desktop](https://www.docker.com/products/docker-desktop/)
- With Buildx 0.37.2 or later, use Docker Compose 5.7.0 or later on the host for [build-input permission support](https://github.com/docker/compose/pull/14325).
- An IDE with Dev Container support is highly recommended

<details>
<summary>IDEs with Dev Container support</summary>

- **[Visual Studio Code](https://code.visualstudio.com/docs/devcontainers/containers)** — [Dev Containers extension](https://marketplace.visualstudio.com/items?itemName=ms-vscode-remote.remote-containers).
- **Cursor** — Dev Containers extension included in Cursor.
- **[Zed](https://zed.dev/docs/dev-containers)** — native support when `.devcontainer/devcontainer.json` is present (Docker or Podman).
- **[IntelliJ IDEA](https://www.jetbrains.com/help/idea/connect-to-devcontainer.html)** — local Docker or remote SSH. PyCharm, GoLand, WebStorm, CLion, PhpStorm, Rider, and RubyMine can use the same flow by selecting that IDE backend, or connect through [JetBrains Gateway](https://www.jetbrains.com/remote-development/).
- **Visual Studio 2022** (17.4+) — C++ projects that use CMake Presets, with the Linux and embedded development with C++ workload. The container is treated as a remote Linux target.
- **Emacs** — community package [`devcontainer.el`](https://github.com/johannes-mueller/devcontainer.el) (MELPA). It needs the Dev Containers CLI.
- **[GitHub Codespaces](https://docs.github.com/en/codespaces/setting-up-your-project-for-codespaces/adding-a-dev-container-configuration/introduction-to-dev-containers)**, **CodeSandbox**, and **Ona** (formerly Gitpod) — hosted environments that read `devcontainer.json`.

[DevPod](https://github.com/loft-sh/devpod) can build the container and open it in VS Code, the JetBrains suite, Zed, or any editor that connects over SSH.

The setup steps below use VS Code, Cursor, or the Dev Containers CLI. The [spec’s supporting-tools list](https://containers.dev/supporting) is the current source for which tools implement `devcontainer.json`.

</details>

If you're happy to not use an IDE, or otherwise prefer a terminal based approach, you can use the Dev Containers CLI (`devcontainer`) or the plain Docker Compose option via running [`./not_devcontainer`](./not_devcontainer). You may use the CLI to run `vim` (included by default) or your preferred CLI editor. It's not recommended, but you can also interact with the desktop GUI via the VNC server at `http://localhost:6080/vnc.html`.

### Initial setup

<details>
<summary>Fork and rename (optional, recommended one time setup per organization)</summary>

#### 1. Fork the repository

This creates a copy of the repository under your account/organization using standard Git commands, while keeping a link to `upstream` for future updates:

1. Create a new, empty repository on your Git hosting server (e.g. GitHub or GitLab) for your company/account (e.g. `git@github.com:<your-company>/super_projects.git`).

2. Clone this repository and enter it:
   ```sh
   git clone https://github.com/SamuelFrost/super_projects.git
   cd super_projects
   ```

3. Rename `origin` to `upstream` so you can pull future updates:
   ```sh
   git remote rename origin upstream
   ```

4. Set your new repository as `origin`:
   ```sh
   git remote add origin git@github.com:<your-company>/super_projects.git
   ```

5. Push all branches and tags to your new repository:
   ```sh
   git push -u origin --all
   git push --tags
   ```

*(To pull upstream updates later: `git fetch upstream && git merge upstream/main`)*

*(Alternatively, you can fork via the GitHub UI and clone your fork).*

#### 2. (Recommended, not required) Customize name

By default, the project runs under the name `super_projects`. Change the `.devcontainer/config/naming/compose.naming.yaml` file to set a custom name for your project. 

- If you have a special use-case and have multiple checkouts or otherwise need a different namespace on one machine, set a custom name in `.devcontainer/config/naming/compose.naming.override.yaml` so they do not share Docker containers, volumes or networks.

</details>

<details>
<summary>Clone the repository</summary>

```sh
git clone git@github.com:SamuelFrost/super_projects.git
cd super_projects
```

</details>

### Starting and stopping services

- For IDEs that support Dev Containers: Open the directory and execute the command to Reopen it in the container. For vsCode and Cursor, use ctrl + shift + p to open the command palette and type something along the lines of `Reopen in Container` or `Rebuild Container` and select the option.
- **CLI (`devcontainer`):**
  ```sh
  devcontainer up --remove-existing-container
  devcontainer exec bash
  ```
- **CLI (Docker Compose):**
  ```sh
  ./not_devcontainer up -d
  ./not_devcontainer exec devcontainer bash
  ```

To stop: `./not_devcontainer down` or otherwise perform a docker compose down equivalent such as docker desktop's stop button.

### Accessing the container's GUI and CLI

- **GUI:** Open `http://localhost:6080/vnc.html` in your browser and press **Connect**.
- **T3 Code (auto-started by default):** Open `http://localhost:3773` on the host (bound to `127.0.0.1` only; run `t3 pair` inside the container to connect). Set both `t3_code: false` and `auto_start_t3_code: false` in `.devcontainer/config/feature_config/feature_config.override.yaml` to turn it off completely, or `auto_start_t3_code: false` alone to keep the `t3` CLI without auto-starting the server.
- **Terminal:** Run `devcontainer exec bash` or `./not_devcontainer exec devcontainer bash` to open a shell in the container.
- **IDE remote connection:** Open the project folder and choosing **Reopen in Container**. Alternatively run `./ide code`, `./ide cursor`, or `./ide antigravity-ide` on the host to open the container's workspace directly.

<details>
<summary>Shortcut to open the remote workspace directly from the CLI</summary>

Run these commands from within the `super_projects` directory (use WSL on Windows):

```sh
./ide cursor          # Cursor, inside the Dev Container
./ide code            # VS Code, inside the Dev Container
./ide antigravity-ide # Antigravity IDE, inside the Dev Container
```

Start the container with `devcontainer up` first. `./ide` attaches to the
running container without re-running `initializeCommand`, opening the
`.code-workspace` file in this directory (or `/workspaces/` if there isn't
one). If there are multiple workspace files, specify one:
`./ide code team.code-workspace`.

Pass editor options after `--`, for example `./ide cursor -- --reuse-window`.
See `./ide --help` for more options.

For editors without remote support, such as Vim or Neovim, run them inside a
running container using `devcontainer exec vim` or
`./not_devcontainer exec devcontainer vim`.

</details>

## Features & details

The devcontainer is a modular **Ubuntu 24.04** image configured in one place under [`.devcontainer/config/feature_config/`](.devcontainer/config/feature_config/.directory_information.md): [`feature_config.yaml`](.devcontainer/config/feature_config/feature_config.yaml) (shared team settings), [`feature_information.md`](.devcontainer/config/feature_config/feature_information.md) (human reference with charts, descriptions, environment effects, and referencing files), and gitignored `feature_config.override.yaml` (machine-local overrides — copy from [`feature_config.override.example.yaml`](.devcontainer/config/feature_config/feature_config.override.example.yaml)). Internal scripts, the authoritative programmatic catalog, and auto-generated files live under [`automated_configuration_processes/`](.devcontainer/config/feature_config/automated_configuration_processes/.directory_information.md).

Every Dockerfile installation, sidecar service, and named volume is controlled by that flat single-level `feature: true|false` YAML file. Any key omitted from both files is `false`.

- **Tracked [`feature_config.yaml`](.devcontainer/config/feature_config/feature_config.yaml)** — keeps core non-AI tools (`git`, `gh`, `openssh-client`, Docker CLI + Compose + Buildx, Node.js 24, Python 3, `mise` lazy mode, XFCE + VNC + noVNC, Google Chrome), 0 B remote IDE state volumes (`vscode_remote`, `cursor_remote`, `antigravity_remote`), T3 Code (`t3_code`, `auto_start_t3_code`, auto-enabling `cloudflared` for T3 Connect), and the two agent workspace flags (`copy_agent_profile_to_workspace`, `use_agents_package`, configured via `target_package.config.yaml`). Desktop IDEs, AI CLIs/apps, `azure_cli`, `google_cloud_cli`, standalone `cloudflared`, `harness2`, `localhost_forward_proxy`, and `local-llm` stay `false` until enabled.
- **Minimal (all features `false`)** — targets an Ubuntu 24.04 minimal stage with zero `apt-get` runs, zero named volumes, and zero sidecars (~78 MB unpacked image on Linux `overlay2`; ~118 MB reported on Docker Desktop's containerd image store, which retains both the unpacked snapshot and compressed `ubuntu:24.04` OCI blob).

With the tracked [`feature_config.yaml`](.devcontainer/config/feature_config/feature_config.yaml), the container includes:

- `git`, `gh` (GitHub CLI), `openssh-client`
- Docker CLI + Compose + Buildx (Docker outside of Docker via socket mount) + Devcontainer CLI
- Node.js 24, npm, Python 3, build toolchain, `ffmpeg`, `poppler-utils`, `vim`, `ripgrep`
- [mise](https://mise.jdx.dev) — universal version manager for Ruby, Node, Python, Go, and more (**lazy**: runtimes and tools install only on first invocation, not on container startup)
- Desktop GUI (XFCE + VNC + noVNC) available in your browser at `http://localhost:6080/vnc.html`
- Google Chrome with remote debugging on `CHROME_REMOTE_DEBUGGING_PORT` (default 9223), started on container boot by tracked `auto_start_chrome: true` (set `auto_start_chrome: false` in `feature_config.override.yaml` to launch Chrome lazily on first desktop or [`chrome-devtools-mcp`](https://github.com/ChromeDevTools/chrome-devtools-mcp) use)
- Optional [Localhost Forward Proxy](.devcontainer/tools/localhost_forward_proxy/.directory_information.md) sidecar (`localhost_forward_proxy: true`) to mirror published workspace stack ports onto container `localhost`
- Optional [Caddy](.devcontainer/config/caddy/.directory_information.md) HTTPS reverse-proxy sidecar (`caddy: true`) sharing the devcontainer's network namespace (defaults to HTTPS port `3774` → T3 Code `127.0.0.1:3773`, exports public root CA to `.devcontainer/persist/caddy/root.crt`)
- T3 Code web/CLI control plane (started automatically on container boot at `http://localhost:3773`, published on `127.0.0.1` only; set both `t3_code: false` and `auto_start_t3_code: false` in `feature_config.override.yaml` to disable it, or `auto_start_t3_code: false` to skip auto-start; port publishing, startup command, `remote_connect_hint`, and `extra_ca_certs` live in [`.devcontainer/config/t3-code/`](.devcontainer/config/t3-code/.directory_information.md); `t3_code_desktop` is opt-in; T3 Connect depends on `cloudflared`, which `t3_code: true` automatically enables)
- Categorized agent packages under [`.devcontainer/config/agents/packages/`](.devcontainer/config/agents/packages/.directory_information.md) (`agent_profiles/`, `mcps/`, `skills/`, `agents/`, `custom_packages/`; `super_projects_default` and `default_super_projects_agent` enabled by default)
- Opt-in IDEs, AI CLIs, Harness² (`harness2: true`), and local LLM (Ollama + Gemma 4)

### Initialize command

[`initializeCommand.sh`](.devcontainer/scripts/shell/initializeCommand.sh) runs on the host before the container starts. It currently is responsible for setting up the docker compose configurations for the devcontainer based on the host machine.

<details>
<summary>Docker compose configurations generated by initializeCommand</summary>

#### SSH agent forwarding

For developer convenience, the devcontainer automatically forwards your host's SSH agent into the container at `/ssh-agent.sock`. This lets tools like Git in the container use your existing SSH keys without copying private keys into Docker.

<details>
<summary>How to set up your Host Machine's SSH keys so they can be used in the container</summary>

On macOS with Docker Desktop, the devcontainer uses [Docker Desktop’s SSH agent bridge](https://docs.docker.com/desktop/features/networking/networking-how-tos/#ssh-agent-forwarding). Keys are loaded into the macOS session agent. Set `AddKeysToAgent yes` and `UseKeychain yes` in `~/.ssh/config` to use Keychain. Initialization gives the container's user access to the bridge socket. To use 1Password, configure Docker Desktop to inherit its agent socket when it starts.

On Linux and WSL, the devcontainer looks for keys on your host in this order:

- **Existing agent:** If `SSH_AUTH_SOCK` is already set in your host environment and has unlocked keys, it is used directly.
- **1Password:** Turn on the 1Password SSH agent. If unlocked, the devcontainer detects and uses it automatically.
- **Default SSH keys (`~/.ssh/id_*`):** If no agent has keys loaded, the startup script starts a dedicated agent and tries to load standard keys (`id_ed25519`, `id_rsa`, etc.). It will prompt for your passphrase in a terminal or through a GUI askpass dialog if available.
- **Windows / WSL2:** The devcontainer must run inside WSL because container mounts require a Linux Unix socket (Windows OpenSSH uses named pipes, which cannot be forwarded here). If you run VS Code or Cursor from Windows, ensure your user `settings.json` has:
  ```json
  "dev.containers.executeInWSL": true
  ```
  *(Note: Must be in user settings, as workspace settings are ignored for this setting.)*

</details>

<details>
<summary>Technical details (how socket forwarding works)</summary>

Before starting the container, `initializeCommand` runs [`write-compose-ssh-agent-socket`](.devcontainer/config/automated_configuration_processes/ssh_agent_socket/write-compose-ssh-agent-socket) (also executed by `./not_devcontainer`):

1. **Socket discovery:** With Docker Desktop on macOS, the script uses the session agent and mounts Docker Desktop’s bridge. On Linux and WSL, it checks for active keys (`ssh-add -l`) across:
   1. `$SSH_AUTH_SOCK`
   2. 1Password agent sockets (`~/Library/Group Containers/...` or `~/.1password/agent.sock`)
   3. A project-managed socket in `$XDG_RUNTIME_DIR/` or `~/.cache/` (named after the Compose project)
2. **Fallback loading:** On Linux and WSL, it launches or reuses the project-managed socket when all agents are empty. It attempts to add standard keys from `~/.ssh/` to the selected host agent.
3. **Mount generation:** It writes `compose.ssh-agent-socket.yaml`, bind-mounting the selected socket to `/ssh-agent.sock` inside the container.
4. **Nested containers:** When running inside another devcontainer, it automatically resolves `HOST_SSH_AUTH_SOCK` from the outer environment so the bind mount refers to the actual Docker host path.

</details>

#### SSH known hosts

Your host's `~/.ssh/known_hosts` is mounted into the container as read-only at `/home/developer/.ssh/known_hosts`. Any host you have already trusted on your host machine will work immediately inside the container.

<details>
<summary>Adding or trusting new hosts</summary>

Because the container mount is read-only, new hosts must be added from your host machine:

- **Scan and add automatically (host terminal):**
  ```sh
  ssh-keyscan github.com >> ~/.ssh/known_hosts
  ```
- **Or connect once from the host:** SSH to the remote server from your host terminal and accept the fingerprint prompt.

The container reflects updates to `~/.ssh/known_hosts` immediately without needing a rebuild or restart.

</details>

<details>
<summary>Technical details (how known_hosts mounting works)</summary>

During startup, `initializeCommand` (or `./not_devcontainer`) runs [`write-compose-ssh-known-hosts`](.devcontainer/config/automated_configuration_processes/ssh_known_hosts/write-compose-ssh-known-hosts):

1. **Host path resolution:** Locates `$HOME/.ssh/known_hosts` on your host machine (ensuring the file exists so Docker doesn't mistakenly create a directory).
2. **Mount generation:** Generates `compose.ssh-known-hosts.yaml`, mounting that file to `/home/developer/.ssh/known_hosts:ro`.
3. **Nested containers:** When running inside another devcontainer, it reads `HOST_HOME_DIR` from the parent container's config so the volume mount resolves to the true host filesystem path.

</details>

#### Docker socket access and workspace directory mounting

The Docker daemon's `/var/run/docker.sock` is mounted into the container at the same path. On macOS, the active Docker context connects to Docker Desktop and initialization reads the socket group inside its Linux VM. The optional macOS `/var/run/docker.sock` symlink is unnecessary.

The repository root is bind-mounted to `/workspaces` inside the container using an explicit host path rather than a simple relative mount (like `../:/workspaces`). That path is also recorded as `HOST_WORKSPACE_DIR`. Docker commands run inside the container use the host daemon, which cannot mount `/workspaces`, so they pass `HOST_WORKSPACE_DIR` instead.

When creating docker compose configurations to run inside the container, you will need to host volumes as the `${HOST_WORKSPACE_DIR:-..}/<directory-name>:<path-inside-the-service-container>`. This uses the project directory with the `..` fallback so you can still run it directly on the host machine if desired.

*note: I'm considering removing this feature/approach in the future in favor of a docker-inside-of-docker approach*

#### User permissions

Inside the devcontainer you are the `developer` user. That user is created with your host user id, so files it creates in the mounted workspace are owned by you on the host. The id is set when the image is built.

The `developer` user belongs to the group that owns that socket, which is what allows it to use the socket. The group id is set when the image is built, so a different socket group needs a rebuild. Docker Desktop on macOS presents the socket with the root group, so there the user joins that group.

<details>
<summary>Image architecture</summary>

Host initialization selects the Docker daemon's architecture for building and running the services. Supported platforms are `linux/amd64` and `linux/arm64`. BuildKit's `TARGETARCH` selects architecture-specific package downloads.

The selection is written to the ignored `config/automated_configuration_processes/architecture/compose.architecture.yaml` layer. To override it, set `platform` in the final miscellaneous Compose override. Running a different architecture requires Docker emulation support.

</details>

</details>

### AI tools and IDEs (opt-in)

Desktop IDEs, AI command-line tools, AI desktop applications, and the local LLM service are **off by default** so fresh builds stay small and fast; remote IDE state volumes (`vscode_remote`, `cursor_remote`, `antigravity_remote`) stay **on by default** (0 B image overhead). Enable what you use in `.devcontainer/config/feature_config/feature_config.override.yaml` (or set team settings in [`feature_config.yaml`](.devcontainer/config/feature_config/feature_config.yaml)).

<details>
<summary>AI applications, IDEs, and desktop shortcuts</summary>

Enable desktop IDEs (`vscode`, `cursor`, `antigravity`), AI CLIs (`gemini_cli`, `antigravity_cli`, `codex_cli`, `grok_build_cli`, `claude_cli`), or AI desktop apps (`chatgpt_desktop`, `claude_desktop`) in `feature_config/feature_config.override.yaml`. Remote IDE volumes (`vscode_remote`, `cursor_remote`, `antigravity_remote`) are enabled by default and can be set to `false` if unused. See [`feature_information.md`](.devcontainer/config/feature_config/feature_information.md) for sizes, references, and effects.

Cached rebuilds reuse installed tool versions; they do not automatically fetch updates. See [build cache and tool updates](.devcontainer/.directory_information.md#build-cache-and-tool-updates) for version selection and reuse across project names.

VS Code, Cursor, and Antigravity IDE on the browser desktop each share an extension store with their host remote connection, so extensions installed from either side appear in both. Dev Containers clients install the configured extensions from `.devcontainer/devcontainer.json` during setup. The desktop's `workspaces` shortcut opens `/workspaces`. See [editor extension persistence](.devcontainer/persist/README.md#editor-extensions).

</details>

<details>
<summary>AI privacy defaults</summary>

For CLI sign-in using your host browser, see [login instructions and credential protection boundaries](.devcontainer/persist/README.md#login-from-the-host-browser).

AI tools default to reduced optional reporting. See [AI privacy defaults](.devcontainer/privacy/README.md) for local controls and provider account training opt-outs.

</details>

<details>
<summary>Local LLM (Ollama and lllm — opt-in)</summary>

The local LLM stack is **disabled by default** so fresh setups do not pull the ~5 GB Ollama image or download multi-gigabyte model weights. To enable it, set `local_llm: true` in `.devcontainer/config/feature_config/feature_config.override.yaml` and run `devcontainer up --remove-existing-container` (or **Rebuild Container** in your IDE).

When enabled, Gemma 4 runs in the `local-llm` Ollama service (default `gemma4:e2b`, `12g` RAM cap) and weights download lazily the first time you run `lllm` (set `OLLAMA_PULL_ON_START: "true"` in `compose.lllm.override.yaml` to pre-pull at container startup). See `local_llm_spec_guideline.md` for configuration and setup guidelines — it is recommended to adjust settings for your machine.

The first reply can take a while while the model loads. After that, characters stream as they are generated.

```sh
lllm
> hi
```

<details>
<summary>lllm desktop launchers and history</summary>

The desktop includes **lllm CLI**, **lllm Browser Agent** (`lllm --agent=browser_agent`), **lllm Web Server**, and **lllm web GUI**. The server shortcut runs `lllm web` in a terminal; closing that terminal stops the server. The GUI shortcut opens Chrome at `http://127.0.0.1:8000` using the persisted browser profile. Start the server before opening the GUI.

CLI and web conversations share `.devcontainer/tools/lllm/.adk/session.db`; transcripts are stored under `.devcontainer/tools/lllm/.local_only/local_llm_journal/`. Both are on the workspace bind mount and survive rebuilds.

</details>

By default every author shows thinking, its reply, and tool names such as `[new_page]`. A sub-agent also shows the request it was given, labeled `[files_agent]`, and its reply, labeled `[files_agent response]`. Tool results stay off. `--outputChannels` takes one JSON object. `defaults` applies to every author, `sub_agent_defaults` then applies to agents under the root, and each `agent_overrides` entry wins for the agents in `target_agents`. Omitted keys keep the layer below. Values are booleans: `thinking`, `answer`, `tool_calls`, `tool_results`, and `prompt`.

You can set each of the keys per agent with defaults and sub_agent_defaults, and then override each key per agent with agent_overrides.

```sh
lllm --outputChannels='{"defaults":{"thinking":false},"sub_agent_defaults":{"tool_calls":false},"agent_overrides":[{"target_agents":["files_agent"],"tool_results":true}]}' "Read the first line of /workspaces/README.md."
```

| Option | Effect |
|---|---|
| `--outputChannels` | JSON object selecting what gets printed to the console. |
| `--stderr` | Thinking, tool lines, and sub-agent lines go to stderr |
| `--no-stream` | Print the turn when it finishes |
| `--json` | One JSON object on stdout |
| `--timeout SECONDS` | Stop the turn after this many seconds |

`lllm --help` prints the above options.

By default, `lllm` downloads `GEMMA_MODEL` lazily on first use (set `OLLAMA_PULL_ON_START: "true"` in `compose.lllm.override.yaml` to download on container start instead). Models stay in the `local-llm` volume. If you'd like to save disk space, remove a tag after it is no longer the configured model (or leave it around for future use if you expect to use it again).

```sh
./not_devcontainer exec local-llm ollama list
./not_devcontainer exec local-llm ollama rm gemma4:e2b
```

</details>

### Persistent storage and cleanup

<details>
<summary>Persisted volumes and host IDE preferences</summary>

Named Docker volumes preserve AI tool logins, settings, local histories, IDE extensions,
remote server state, desktop credentials, browser profiles, and downloaded tools
across rebuilds. Ollama models persist in a separate volume mounted in the
`local-llm` service. See the [persistence guide](.devcontainer/persist/README.md)
for the complete volume inventory and paths.

Host initialization also shares existing VS Code and Cursor user settings and key mappings read-only from standard macOS, Linux, and Windows/WSL profile locations. Missing profiles, remote Docker, and nested initialization keep independent persisted preferences. This shares preferences, not chat databases; see [host user settings](.devcontainer/persist/README.md#host-user-settings) for behavior and overrides.

The devcontainer’s tool-state volumes are also dual-mounted under `.devcontainer/persist/` for inspection. Ollama’s volume is mounted only in the `local-llm` service; downloaded models survive service recreation and image rebuilds. To wipe state, delete the corresponding Docker volume (e.g., `docker volume rm <name>_gh-data`).

</details>

<details>
<summary>To fully remove the containers and all associated data:</summary>

Note, if you have set up projects with multiple names, you will need to run this command for each namespace.

#### To fully remove the containers and volumes:

This stops the project’s services, removes the project network, and deletes the named volumes described in the persistence guide (AI tool logins and history, GitHub CLI auth, git config, mise installs, Chrome profile, and Ollama models). The built images stay, so the next start can reuse them.

```sh
./not_devcontainer down -v
```

#### To also remove this project's images:

Same cleanup as above, and deletes the images Compose built for this project, plus containers left behind by services that are no longer in the Compose file.

```sh
./not_devcontainer down -v --rmi all --remove-orphans
```

</details>

## Customization

### Feature configuration (`feature_config/`)

All optional feature flags live under [`.devcontainer/config/feature_config/`](.devcontainer/config/feature_config/.directory_information.md):

- [`feature_config.yaml`](.devcontainer/config/feature_config/feature_config.yaml) — flat single-level `feature: true|false` YAML for shared team configuration.
- `feature_config.override.yaml` — gitignored machine-local overrides (copy from [`feature_config.override.example.yaml`](.devcontainer/config/feature_config/feature_config.override.example.yaml)). Any feature omitted from both files is `false`.
- [`feature_information.md`](.devcontainer/config/feature_config/feature_information.md) — human reference with basic info charts, brief descriptions, and collapsible `<details>` sections for environment effects and referencing files.
- [`automated_configuration_processes/`](.devcontainer/config/feature_config/automated_configuration_processes/.directory_information.md) — internal authoritative catalog ([`supported_features.tsv`](.devcontainer/config/feature_config/automated_configuration_processes/supported_features.tsv)), host hooks ([`write-compose-features`](.devcontainer/config/feature_config/automated_configuration_processes/write-compose-features), [`create_override_file_if_missing`](.devcontainer/config/feature_config/automated_configuration_processes/create_override_file_if_missing)), and auto-generated files (`compose.features.yaml`, `resolved-features.env`).

During `initializeCommand`, [`write-compose-features`](.devcontainer/config/feature_config/automated_configuration_processes/write-compose-features) compiles those flags into `feature_config/automated_configuration_processes/compose.features.yaml` (setting the Dockerfile target, build arguments, conditional named volumes, and sidecar profiles).

### Docker compose customizations

Docker compose has a chain of override files to modularize common customizations.

<details>
<summary>Namespace customization</summary>

Copy the [example file](.devcontainer/config/naming/compose.naming.override.example.yaml) to `.devcontainer/config/naming/compose.naming.override.yaml` and update `name`, `hostname`, and `networks.super_projects_default.name`. Keep the `super_projects_default` key so `local-llm` shares it, or use `networks: !override` to replace networks instead of merging (mirror on `local-llm` in `compose.lllm.override.yaml` if enabled).

```sh
cp .devcontainer/config/naming/compose.naming.override.example.yaml .devcontainer/config/naming/compose.naming.override.yaml
```

This is useful if you want to set up multiple codebases that can act mostly independently of each other by setting the docker compose override file to use a different namespace.

*If you want to make these changes the new default for your whole team/organization*, you can write this customization to the `.devcontainer/config/naming/compose.naming.yaml` file instead.

</details>

<details>
<summary>Miscellaneous overrides</summary>

You may have special uses that require further customization of the devcontainer. This is done by writing your configuration to the `.devcontainer/config/miscellaneous_overrides/compose.miscellaneous.override.yaml` file.

*If you want to make these changes the new default for your whole team/organization*, you can write this customization to the `.devcontainer/config/miscellaneous_overrides/compose.miscellaneous.yaml` file instead. Directly modifying the `.devcontainer/compose.yaml` file will achieve the same result, but may be more difficult to maintain if you want to pull upstream changes from the super_projects repository in the future.

</details>

Other compose files are intended to be programmatically generated by the [startup script](.devcontainer/scripts/shell/initializeCommand.sh).

### Shared tools and runtimes

You are encouraged to modify everything to your own company's needs. Some likely changes you will want to make are:
- **Tools & runtimes:** Edit `.mise.toml` or add project-level `.mise.toml` files.
- **System packages:** Add or remove installations in `.devcontainer/Dockerfile`.
- **Extensions:** Add extension IDs to `customizations.vscode.extensions` in `.devcontainer/devcontainer.json`.
- **AI agents, skills, plugins, & MCP:** Toggle `copy_agent_profile_to_workspace` and `use_agents_package` in `feature_config/feature_config.yaml` (or `feature_config.override.yaml`). Select the target profile (`agent_profile:`) and package(s) (`target_package:`) in [`.devcontainer/config/agents/target_package.config.yaml`](.devcontainer/config/agents/target_package.config.yaml) (or gitignored `target_package.config.override.yaml`). Packages live by category under [`.devcontainer/config/agents/packages/`](.devcontainer/config/agents/packages/.directory_information.md) (`agent_profiles/`, `mcps/`, `skills/`, `agents/`, `custom_packages/`) and new packages are gitignored by default unless added as `.gitignore` exceptions. The short-lived `devcontainer-init` service copies the winning `agents.md` if missing and projects enabled packages into `.agents/`, `.claude/`, `.codex/`, `.cursor/`, `.gemini/`, `.mcp.json`, `.vscode/mcp.json`, and `~/.t3/userdata/settings.json`.
- **Sandboxing:** Remove host machine access methods for more tightly controlled environments. (recommended steps coming soonish / when I get around to it)

## Upgrading

Check [`VERSION`](VERSION) and [`CHANGELOG.md`](CHANGELOG.md) before rebuilding after pulling updates—`0.x` minor bumps may require manual config migration before `devcontainer up`.

## What's tracked in git

| Path | Purpose |
|------|---------|
| `.devcontainer/` | Dockerfile, compose, devcontainer, feature, and agent configuration |
| `.vscode/settings.json`, `.vscode/extensions.json` | Tracked VS Code workspace defaults (`.vscode/mcp.json` is generated and ignored) |
| `.mise.toml` | Default lazy tool versions |
| `AGENTS.md` | Tracked symlink to untracked root `agents.md` (`CLAUDE.md` and `GEMINI.md` symlinks are created on startup only when absent) |
| `not_devcontainer` | Helper script to run Docker Compose matching devcontainer configuration |
| `ide` | Open the devcontainer workspace directly in a host VS Code-compatible IDE |
| `README.md` | This file |
| `CHANGELOG.md` | Release notes, breaking changes, and upgrade guides |
| `VERSION` | Current `super_projects` semantic version |
| `LICENSE` | Super Projects License |

The root `agents.md`, generated tool configs (`.agents/`, `.claude/`, `.codex/`, `.cursor/`, `.gemini/`, `.mcp.json`, `.vscode/mcp.json`), and cloned project subdirectories are untracked.

## License

This project is licensed under the [Super Projects License](LICENSE). The license applies only to the **super_projects scaffold** tracked in this repository (devcontainer, IDE config, `README.md`, `LICENSE`, and related files listed in [What's tracked in git](#whats-tracked-in-git)). It does **not** apply to files you or your company add — application code, databases, assets, and other project directories remain yours under whatever terms you choose.

All proprietary business logic, product code, secrets, and private infrastructure remain exclusively yours. The license includes a mutual permission clause (Section 5) that allows authors and maintainers to upstream generalized, sanitized developer tooling improvements (like generic devcontainer configurations, helper scripts, or workflow templates) without compromising any company's proprietary IP or confidential data.

When reusing or redistributing super_projects scaffold files, you must:

- Include a copy of the [Super Projects License](LICENSE) in any repository or distribution that incorporates that scaffold
- Give credit to **Samuel Anthony Frost** with a web URL to a page he manages that includes a way to contact him (for example [GitHub](https://github.com/SamuelFrost), [LinkedIn](https://www.linkedin.com/in/samuel-frost-0a8711a3), or [X](https://x.com/Samuelfrost7)). (Including the SUPER PROJECTS LICENSE satisfies this requirement; the readme and such may be modified as needed)

## Consulting

I can help configure and customize this environment for a team or company. I freelance in Japan, and I can take on consulting and setup work alongside my current contract. I am also open to other development work. Reach me through [GitHub](https://github.com/SamuelFrost), [LinkedIn](https://www.linkedin.com/in/samuel-frost-0a8711a3), or [X](https://x.com/Samuelfrost7).
