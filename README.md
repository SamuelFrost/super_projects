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

By default, the project runs under the name `super_projects`. Change the `.devcontainer/docker_compose_configuration_customizations/naming/compose.naming.yaml` file to set a custom name for your project. 

- If you have a special use-case and have multiple checkouts or otherwise need a different namespace on one machine, set a custom name in `.devcontainer/docker_compose_configuration_customizations/naming/compose.naming.override.yaml` so they do not share Docker containers, volumes or networks.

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
- **Terminal:** Run `devcontainer exec bash` or `./not_devcontainer exec devcontainer bash` to open a shell in the container.
- **SSH:** Run `ssh -p 2222 developer@127.0.0.1` from the host (or point an SSH-based remote IDE at `127.0.0.1:2222`). Login is SSH key only (no password, no `sudo`): your host's SSH keys (`~/.ssh/*.pub`, Windows `%USERPROFILE%\.ssh\*.pub` on WSL, and `ssh-agent`) are authorized automatically; to connect from another machine, add its public key to `.devcontainer/persist/ssh-server/authorized_keys` inside the container. The published port is `127.0.0.1:2222:2222` (this machine only). Use `0.0.0.0:2222:2222` to publish SSH on the LAN. Copy `.devcontainer/docker_compose_configuration_customizations/ssh_server/compose.ssh-server.override.example.yaml` to `compose.ssh-server.override.yaml` to change startup mode or that port.
- **IDE remote connection:** Open the project folder and choosing **Reopen in Container**. Alternatively run `./ide code` or `./ide cursor` on the host to open the container's workspace directly.

<details>
<summary>Shotrcut to open the remote workspace directly from the CLI </summary>

Run these commands from within the `super_projects` directory (use WSL on Windows):

```sh
./ide cursor  # Cursor
./ide code    # VS Code
```

`./ide` opens your workspace directly inside the container. It opens the
`.code-workspace` file in this directory, or the `/workspaces/` folder if there
isn't one. If there are several workspace files, choose one with
`./ide code team.code-workspace`.

Pass editor options after `--`, for example `./ide cursor -- --reuse-window`.
See `./ide --help` for more options.

For editors without remote support, such as Vim or Neovim, run them inside a
running container using `devcontainer exec vim` or
`./not_devcontainer exec devcontainer vim`.

</details>

## Features & details

The devcontainer is an **Ubuntu 24.04** image with:

- `git`, `gh` (GitHub CLI), `openssh-client`, `openssh-server` (unprivileged SSH server for `developer` on `127.0.0.1:2222`)
- Docker CLI + Compose (Docker outside of Docker via socket mount) + Devcontainer CLI
- Node.js, npm, Python 3
- [mise](https://mise.jdx.dev) — universal version manager for Ruby, Node, Python, Go, and more
- Desktop GUI (XFCE + VNC + noVNC) available in your browser at `http://localhost:6080/vnc.html`
- Google Chrome with remote debugging on `CHROME_REMOTE_DEBUGGING_PORT` (default 9223), used by MCP tools like [`chrome-devtools-mcp`](https://github.com/ChromeDevTools/chrome-devtools-mcp) and playwright.
- [Localhost Forward Proxy](https://github.com/docker/localhost-forward-proxy) for port forwarding to your projects so they can be accessed from the container's browser at `http://localhost:<port>` in addition to the standard docker network routes.
- AI tooling configurations for Gemini, Cursor, VS Code, Claude, and Codex.
- Unobtrusive collection of useful attributes to guide agent behavior.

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

Before starting the container, `initializeCommand` runs [`write-compose-ssh-agent-socket`](.devcontainer/docker_compose_configuration_customizations/ssh_agent_socket/write-compose-ssh-agent-socket) (also executed by `./not_devcontainer`):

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

During startup, `initializeCommand` (or `./not_devcontainer`) runs [`write-compose-ssh-known-hosts`](.devcontainer/docker_compose_configuration_customizations/ssh_known_hosts/write-compose-ssh-known-hosts):

1. **Host path resolution:** Locates `$HOME/.ssh/known_hosts` on your host machine (ensuring the file exists so Docker doesn't mistakenly create a directory).
2. **Mount generation:** Generates `compose.ssh-known-hosts.yaml`, mounting that file to `/home/developer/.ssh/known_hosts:ro`.
3. **Nested containers:** When running inside another devcontainer, it reads `HOST_HOME_DIR` from the parent container's config so the volume mount resolves to the true host filesystem path.

</details>

#### SSH server configuration and authorized keys

The SSH server is configured in [`compose.ssh-server.yaml`](.devcontainer/docker_compose_configuration_customizations/ssh_server/compose.ssh-server.yaml) (override locally by copying [`compose.ssh-server.override.example.yaml`](.devcontainer/docker_compose_configuration_customizations/ssh_server/compose.ssh-server.override.example.yaml) to `compose.ssh-server.override.yaml`):

- `SSH_SERVER_STARTUP`: `start-on-startup` (default) or `manual-startup` (leave `sshd` stopped on boot; run `start-ssh` / `stop-ssh` inside the container on demand).
- Published port: `127.0.0.1:2222:2222` (this machine only). `0.0.0.0:2222:2222` also publishes SSH on the LAN. That is not an internet tunnel. A `ports: !override` later in the Compose chain replaces the whole port list, so include the SSH mapping there.

**What a client needs to connect (SSH keys only — no passwords):**

- **Same host machine:** Have an SSH keypair in `~/.ssh/` (Windows `C:\Users\<user>\.ssh\` on WSL) or loaded in `ssh-agent` (or pass `-i /path/to/key`). Its public key is authorized automatically on container start via [`write-host-ssh-authorized-keys`](.devcontainer/docker_compose_configuration_customizations/ssh_server/write-host-ssh-authorized-keys) and `start-ssh` (set `SUPER_PROJECTS_SSH_HOST_KEYS=disabled` to opt out).
- **Another machine on the LAN:** Other machines are not authorized automatically. Paste the client's public key (`*.pub`) into `.devcontainer/persist/ssh-server/authorized_keys` inside the container (`~/.ssh-server/authorized_keys`, mode `600`).

Server host keys persist across rebuilds in the `ssh-server-state` volume so host clients do not get changed-fingerprint warnings.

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

The selection is written to the ignored `architecture/compose.architecture.yaml` layer. To override it, set `platform` in the final miscellaneous Compose override. Running a different architecture requires Docker emulation support.

</details>

</details>

### AI tools

The environment includes AI command-line tools, desktop applications, and a local model service.

<details>
<summary>AI applications and desktop shortcuts</summary>

Gemini CLI, Codex CLI, Cursor CLI, and Claude Code have terminal launchers and are installed by default. VS Code and Cursor are installed from official Linux packages. ChatGPT and Claude Desktop stay out of the image until `INSTALL_CHATGPT` or `INSTALL_CLAUDE_DESKTOP` is `true`. Set `INSTALL_GEMINI_CLI`, `INSTALL_CODEX_CLI`, `INSTALL_CURSOR_CLI`, or `INSTALL_CLAUDE_CLI` to `false` to skip that CLI. Gemini opens its web app in Chrome. Native GUI profiles persist across rebuilds.

Cached rebuilds reuse installed tool versions; they do not automatically fetch updates. See [build cache and tool updates](.devcontainer/.directory_information.md#build-cache-and-tool-updates) for version selection and reuse across project names.

VS Code opens `/workspaces` with Copilot Chat available. Dev Containers clients install the configured extensions during editor setup. VS Code and Cursor on the browser desktop share one extension store each with their respective host editor connections, so an extension installed from either side is available in both. The desktop's `workspaces` folder shortcut also opens `/workspaces`. See [editor extension persistence](.devcontainer/persist/README.md#editor-extensions).

</details>

<details>
<summary>AI privacy defaults</summary>

For CLI sign-in using your host browser, see [login instructions and credential protection boundaries](.devcontainer/persist/README.md#login-from-the-host-browser).

AI tools default to reduced optional reporting. See [AI privacy defaults](.devcontainer/privacy/README.md) for local controls and provider account training opt-outs.

</details>

<details>
<summary>Local LLM (Ollama and lllm)</summary>

By default, Gemma 4 is used with the Ollama docker service started by devcontainer. The default is `gemma4:e2b` with a `12g` RAM cap. See `local_llm_spec_guideline.md` for configuration and setup guidelines-- it's highly recommended to adjust settings for your machine to get the most out of the LLM.

From the repository root, `devcontainer up` starts Gemma with the devcontainer. Inside the container, `lllm` starts the Agent Development Kit session for that model. It can inspect the browser and list, search, read, or edit workspace files. It does not run shell commands. With no arguments the session stays open until you type `exit` or press ctrl + c.

The first reply can take a while while the model loads. After that, characters stream as they are generated.

```sh
lllm
> hi
```

<details>
<summary>lllm desktop launchers and history</summary>

The desktop includes **lllm CLI**, **lllm Browser Agent** (`lllm --agent=browser_agent`), **lllm Web Server**, and **lllm web GUI**. The server shortcut runs `lllm web` in a terminal; closing that terminal stops the server. The GUI shortcut opens Chrome at `http://127.0.0.1:8000` using the persisted browser profile. Start the server before opening the GUI.

CLI and web conversations share `.devcontainer/lllm/.adk/session.db`; transcripts are stored under `.devcontainer/lllm/.local_only/local_llm_journal/`. Both are on the workspace bind mount and survive rebuilds.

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

The service downloads `GEMMA_MODEL` each time it starts. Models stay in the `local-llm` volume. If you'd like to save disk space, remove a tag after it is no longer the configured model (or leave it around for future use if you expect to use it again).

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

### Docker compose customizations

Docker compose has a chain of override files to modularize common customizations.

<details>
<summary>Namespace customization</summary>

The override file is `.devcontainer/docker_compose_configuration_customizations/naming/compose.naming.override.yaml`, it is recommended to copy the [example file](.devcontainer/docker_compose_configuration_customizations/naming/compose.naming.override.example.yaml) and modify the name and network name fields to your needs.

```sh
cp .devcontainer/docker_compose_configuration_customizations/naming/compose.naming.override.example.yaml .devcontainer/docker_compose_configuration_customizations/naming/compose.naming.override.yaml
```

This is useful if you want to set up multiple codebases that can act mostly independently of each other by setting the docker compose override file to use a different namespace.

*If you want to make these changes the new default for your whole team/organization*, you can write this customization to the `.devcontainer/docker_compose_configuration_customizations/naming/compose.naming.yaml` file instead.

</details>

<details>
<summary>Miscellaneous overrides</summary>

You may have special uses that require further customization of the devcontainer. This is done by writing your configuration to the `.devcontainer/docker_compose_configuration_customizations/miscellaneous_overrides/compose.miscellaneous.override.yaml` file.

*If you want to make these changes the new default for your whole team/organization*, you can write this customization to the `.devcontainer/docker_compose_configuration_customizations/miscellaneous_overrides/compose.miscellaneous.yaml` file instead. Directly modifying the `.devcontainer/compose.yaml` file will achieve the same result, but may be more difficult to maintain if you want to pull upstream changes from the super_projects repository in the future.

</details>

Other compose files are intended to be programmatically generated by the [startup script](.devcontainer/scripts/shell/initializeCommand.sh).

### Shared tools and runtimes

You are encouraged to modify everything to your own company's needs. Some likely changes you will want to make are:
- **Tools & runtimes:** Edit `.mise.toml` or add project-level `.mise.toml` files.
- **System packages:** Add or remove installations in `.devcontainer/Dockerfile`.
- **Extensions:** Add extension IDs to `customizations.vscode.extensions` in `.devcontainer/devcontainer.json`.
- **AI agents & MCP:** Configure templates and attributes for agents `.agents/` and your preferred AI providers in `.cursor/`, `.vscode/`, `.gemini/`, `.codex/` etc.
- **Sandboxing:** Remove host machine access methods for more tightly controlled environments. (recommended steps coming soonish / when I get around to it)

## What's tracked in git

| Path | Purpose |
|------|---------|
| `.devcontainer/` | Dockerfile, compose, and devcontainer configuration |
| `.agents/` | Shared AI agent templates |
| `.cursor/`, `.vscode/`, `.gemini/`, `.codex/` | IDE & AI tool configs |
| `.mise.toml` | Default tool versions |
| `not_devcontainer` | Helper script to run Docker Compose matching devcontainer configuration |
| `ide` | Open the devcontainer workspace directly in a host VS Code-compatible IDE |
| `README.md` | This file |
| `LICENSE` | Super Projects License |

The root `agents.md` and cloned project subdirectories are untracked.

## License

This project is licensed under the [Super Projects License](LICENSE). The license applies only to the **super_projects scaffold** tracked in this repository (devcontainer, IDE config, `README.md`, `LICENSE`, and related files listed in [What's tracked in git](#whats-tracked-in-git)). It does **not** apply to files you or your company add — application code, databases, assets, and other project directories remain yours under whatever terms you choose.

All proprietary business logic, product code, secrets, and private infrastructure remain exclusively yours. The license includes a mutual permission clause (Section 5) that allows authors and maintainers to upstream generalized, sanitized developer tooling improvements (like generic devcontainer configurations, helper scripts, or workflow templates) without compromising any company's proprietary IP or confidential data.

When reusing or redistributing super_projects scaffold files, you must:

- Include a copy of the [Super Projects License](LICENSE) in any repository or distribution that incorporates that scaffold
- Give credit to **Samuel Anthony Frost** with a web URL to a page he manages that includes a way to contact him (for example [GitHub](https://github.com/SamuelFrost), [LinkedIn](https://www.linkedin.com/in/samuel-frost-0a8711a3), or [X](https://x.com/Samuelfrost7)). (Including the SUPER PROJECTS LICENSE satisfies this requirement; the readme and such may be modified as needed)

## Consulting

I can help configure and customize this environment for a team or company. I freelance in Japan, and I can take on consulting and setup work alongside my current contract. I am also open to other development work. Reach me through [GitHub](https://github.com/SamuelFrost), [LinkedIn](https://www.linkedin.com/in/samuel-frost-0a8711a3), or [X](https://x.com/Samuelfrost7).
