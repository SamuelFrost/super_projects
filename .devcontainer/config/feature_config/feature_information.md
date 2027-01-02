# Supported Features Reference

Human-readable reference for every optional `super_projects` feature.

- **Authoritative programmatic list:** [`automated_configuration_processes/supported_features.tsv`](automated_configuration_processes/supported_features.tsv) (plain tab-separated `feature` and `argument_name` values read by [`automated_configuration_processes/write-compose-features`](automated_configuration_processes/write-compose-features)).
- **Shared team configuration:** [`feature_config.yaml`](feature_config.yaml) (flat single-level `feature: true|false` YAML).
- **Machine-local overrides:** copy [`feature_config.override.example.yaml`](feature_config.override.example.yaml) to gitignored `feature_config.override.yaml`. Any feature omitted from both files stays `false`.

Setting all 37 build-time features to `false` selects the `minimal` Ubuntu 24.04 Dockerfile target (zero `apt-get` runs; ~78 MB unpacked image size). When all 44 features (including runtime-only `*_remote` flags) are `false`, zero named volumes and zero sidecars are created; enabling any runtime-only remote IDE flag still keeps the `minimal` target while mounting that IDE's server volume. Enabling any build-time feature switches the target to `devcontainer`.

*Note: Each "Files referencing" dropdown lists every tracked repository file outside `feature_information.md` that references that feature.*

## Categories

- [Core command-line utilities](#core-command-line-utilities)
- [Git repository providers](#git-repository-providers)
- [Cloud service provider tools](#cloud-service-provider-tools)
- [Language runtimes](#language-runtimes)
- [Runtime managers and build toolchains](#runtime-managers-and-build-toolchains)
- [Virtual desktop and browser](#virtual-desktop-and-browser)
- [Optional sidecar services](#optional-sidecar-services)
- [IDEs](#ides)
- [AI CLIs and desktop apps](#ai-clis-and-desktop-apps)
- [Agent workspace initialization, T3 Code, and Harness² (0.3.0)](#agent-workspace-initialization-t3-code-and-harness²-030)

---

## Core command-line utilities

### `curl`

Installs `ca-certificates`, `curl`, and `gnupg` for HTTPS downloads and package repositories.

| Feature key | Build argument | Approx. size | Purpose | Auto-enables |
|---|---|---|---|---|
| `curl` | `INSTALL_CURL` | ~15 MB | Core CLI | — |

<details>
<summary>Environment effects</summary>

- Installs `ca-certificates`, `curl`, and `gnupg` via `apt-get` in the `runtime` image stage.
- Switches the Dockerfile build target from `minimal` to `devcontainer` when `true`.
- Automatically enabled when `chrome`, `antigravity_cli`, `t3_code`, `cloudflared`, `google_cloud_cli`, or `harness2` is `true` (used by `/usr/local/bin/chrome` to poll the DevTools endpoint and provides `ca-certificates` for HTTPS requests in `agy`, `t3`, `cloudflared`, `gcloud`, and Harness²).
- Adds no named volumes or sidecar services.

</details>

<details>
<summary>Files referencing <code>curl</code> (5)</summary>

- [`.devcontainer/config/feature_config/automated_configuration_processes/supported_features.tsv`](automated_configuration_processes/supported_features.tsv)
- [`.devcontainer/config/feature_config/feature_config.yaml`](feature_config.yaml)
- [`.devcontainer/config/feature_config/feature_config.override.example.yaml`](feature_config.override.example.yaml)
- [`.devcontainer/config/feature_config/automated_configuration_processes/write-compose-features`](automated_configuration_processes/write-compose-features)
- [`.devcontainer/Dockerfile`](../../Dockerfile)

</details>

### `openssh_client`

Installs the OpenSSH client for host-forwarded `ssh-agent` access and Git over SSH.

| Feature key | Build argument | Approx. size | Purpose | Auto-enables |
|---|---|---|---|---|
| `openssh_client` | `INSTALL_OPENSSH_CLIENT` | ~7 MB | Core CLI | — |

<details>
<summary>Environment effects</summary>

- Installs `openssh-client` in the `runtime` image stage.
- Writes `/etc/ssh/ssh_config.d/99-shared-agent.conf` (`IdentityAgent /ssh-agent.sock`) so SSH automatically uses the host-forwarded agent socket.
- Enables `ssh-add -l` status checks in `ensure-auth` and CI `startup-checks.sh`.
- Switches the Dockerfile build target from `minimal` to `devcontainer`.
- Adds no named volumes or sidecar services.

</details>

<details>
<summary>Files referencing <code>openssh_client</code> (8)</summary>

- [`.devcontainer/config/feature_config/automated_configuration_processes/supported_features.tsv`](automated_configuration_processes/supported_features.tsv)
- [`.devcontainer/config/feature_config/feature_config.yaml`](feature_config.yaml)
- [`.devcontainer/config/feature_config/feature_config.override.example.yaml`](feature_config.override.example.yaml)
- [`.devcontainer/config/feature_config/automated_configuration_processes/write-compose-features`](automated_configuration_processes/write-compose-features)
- [`.devcontainer/Dockerfile`](../../Dockerfile)
- [`.devcontainer/scripts/dockerfile/ensure-auth`](../../scripts/dockerfile/ensure-auth)
- [`.github/devcontainer-ci/startup-checks.sh`](../../../.github/devcontainer-ci/startup-checks.sh)
- [`.devcontainer/scripts/dockerfile/.directory_information.md`](../../scripts/dockerfile/.directory_information.md)

</details>

### `git`

Installs Git version control with a persisted XDG Git configuration volume.

| Feature key | Build argument | Approx. size | Purpose | Auto-enables |
|---|---|---|---|---|
| `git` | `INSTALL_GIT` | ~81 MB | Core CLI | — |

<details>
<summary>Environment effects</summary>

- Installs `git` in the `runtime` image stage.
- Declares and dual-mounts the `git-config` named volume at `/home/developer/.config/git` and `.devcontainer/persist/git`.
- Host `initializeCommand.sh` creates the `.devcontainer/persist/git` mount-point directory.
- `ensure-auth` pre-creates `~/.config/git/config` so `git config --global` persists across rebuilds and warns if `user.name` or `user.email` is unset.
- Switches the Dockerfile build target from `minimal` to `devcontainer`.

</details>

<details>
<summary>Files referencing <code>git</code> (7)</summary>

- [`.devcontainer/config/feature_config/automated_configuration_processes/supported_features.tsv`](automated_configuration_processes/supported_features.tsv)
- [`.devcontainer/config/feature_config/feature_config.yaml`](feature_config.yaml)
- [`.devcontainer/config/feature_config/feature_config.override.example.yaml`](feature_config.override.example.yaml)
- [`.devcontainer/config/feature_config/automated_configuration_processes/write-compose-features`](automated_configuration_processes/write-compose-features)
- [`.devcontainer/Dockerfile`](../../Dockerfile)
- [`.devcontainer/scripts/shell/initializeCommand.sh`](../../scripts/shell/initializeCommand.sh)
- [`.devcontainer/scripts/dockerfile/ensure-auth`](../../scripts/dockerfile/ensure-auth)

</details>

### `core_cli_tools`

Installs lightweight terminal utilities: `procps`, `ripgrep`, `socat`, `tzdata`, and `locales`.

| Feature key | Build argument | Approx. size | Purpose | Auto-enables |
|---|---|---|---|---|
| `core_cli_tools` | `INSTALL_CORE_CLI_TOOLS` | ~29 MB | Core CLI | — |

<details>
<summary>Environment effects</summary>

- Installs `procps`, `ripgrep`, `socat`, `tzdata`, and `locales` in the `runtime` image stage.
- Runs `locale-gen en_US.UTF-8` during the image build and sets `LANG`/`LC_ALL` to `en_US.UTF-8` in `compose.features.yaml` (otherwise the image uses Ubuntu's built-in `C.UTF-8` locale).
- Switches the Dockerfile build target from `minimal` to `devcontainer`.
- Adds no named volumes or sidecar services.

</details>

<details>
<summary>Files referencing <code>core_cli_tools</code> (5)</summary>

- [`.devcontainer/config/feature_config/automated_configuration_processes/supported_features.tsv`](automated_configuration_processes/supported_features.tsv)
- [`.devcontainer/config/feature_config/feature_config.yaml`](feature_config.yaml)
- [`.devcontainer/config/feature_config/feature_config.override.example.yaml`](feature_config.override.example.yaml)
- [`.devcontainer/config/feature_config/automated_configuration_processes/write-compose-features`](automated_configuration_processes/write-compose-features)
- [`.devcontainer/Dockerfile`](../../Dockerfile)

</details>

### `poppler_utils`

Installs PDF text extraction utilities such as `pdftotext`.

| Feature key | Build argument | Approx. size | Purpose | Auto-enables |
|---|---|---|---|---|
| `poppler_utils` | `INSTALL_POPPLER_UTILS` | ~38 MB | Documents | — |

<details>
<summary>Environment effects</summary>

- Installs `poppler-utils` in the `runtime` image stage.
- Switches the Dockerfile build target from `minimal` to `devcontainer`.
- Adds no named volumes or sidecar services.

</details>

<details>
<summary>Files referencing <code>poppler_utils</code> (5)</summary>

- [`.devcontainer/config/feature_config/automated_configuration_processes/supported_features.tsv`](automated_configuration_processes/supported_features.tsv)
- [`.devcontainer/config/feature_config/feature_config.yaml`](feature_config.yaml)
- [`.devcontainer/config/feature_config/feature_config.override.example.yaml`](feature_config.override.example.yaml)
- [`.devcontainer/config/feature_config/automated_configuration_processes/write-compose-features`](automated_configuration_processes/write-compose-features)
- [`.devcontainer/Dockerfile`](../../Dockerfile)

</details>

### `ffmpeg`

Installs `ffmpeg` for audio/video processing and virtual-desktop frame capture (`x11grab`).

| Feature key | Build argument | Approx. size | Purpose | Auto-enables |
|---|---|---|---|---|
| `ffmpeg` | `INSTALL_FFMPEG` | ~445 MB | Media | — |

<details>
<summary>Environment effects</summary>

- Installs `ffmpeg` in its own conditional layer in the `runtime` image stage for cache reuse.
- Supports media probing/transcoding and `:99` virtual-desktop `x11grab` capture.
- Switches the Dockerfile build target from `minimal` to `devcontainer`.
- Adds no named volumes or sidecar services.

</details>

<details>
<summary>Files referencing <code>ffmpeg</code> (5)</summary>

- [`.devcontainer/config/feature_config/automated_configuration_processes/supported_features.tsv`](automated_configuration_processes/supported_features.tsv)
- [`.devcontainer/config/feature_config/feature_config.yaml`](feature_config.yaml)
- [`.devcontainer/config/feature_config/feature_config.override.example.yaml`](feature_config.override.example.yaml)
- [`.devcontainer/config/feature_config/automated_configuration_processes/write-compose-features`](automated_configuration_processes/write-compose-features)
- [`.devcontainer/Dockerfile`](../../Dockerfile)

</details>

### `docker_cli`

Installs the Docker CLI and Compose plugin for Docker-outside-of-Docker via the host socket.

| Feature key | Build argument | Approx. size | Purpose | Auto-enables |
|---|---|---|---|---|
| `docker_cli` | `INSTALL_DOCKER_CLI` | ~71 MB | Containers | — |

<details>
<summary>Environment effects</summary>

- Runs the `docker-package` BuildKit stage to download and install `docker-ce-cli` and `docker-compose-plugin` plus Docker's APT repo and keyring.
- Bind-mounts `/var/run/docker.sock:/var/run/docker.sock` into the `devcontainer` service.
- Instructs `write-compose-user-ids` to detect the host Docker socket GID (when `false`, leaves `DOCKER_GID` empty so `developer` joins no extra system group and skips pulling `alpine` on macOS).
- Automatically enabled when `docker_buildx` is `true`.
- Verified by CI `startup-checks.sh` (`docker info` and socket group membership).
- Switches the Dockerfile build target from `minimal` to `devcontainer`.

</details>

<details>
<summary>Files referencing <code>docker_cli</code> (7)</summary>

- [`.devcontainer/config/feature_config/automated_configuration_processes/supported_features.tsv`](automated_configuration_processes/supported_features.tsv)
- [`.devcontainer/config/feature_config/feature_config.yaml`](feature_config.yaml)
- [`.devcontainer/config/feature_config/feature_config.override.example.yaml`](feature_config.override.example.yaml)
- [`.devcontainer/config/feature_config/automated_configuration_processes/write-compose-features`](automated_configuration_processes/write-compose-features)
- [`.devcontainer/Dockerfile`](../../Dockerfile)
- [`.devcontainer/config/automated_configuration_processes/host_filesystem_compatibility/write-compose-user-ids`](../automated_configuration_processes/host_filesystem_compatibility/write-compose-user-ids)
- [`.github/devcontainer-ci/startup-checks.sh`](../../../.github/devcontainer-ci/startup-checks.sh)

</details>

### `docker_buildx`

Installs the Docker Buildx plugin for BuildKit-backed multi-stage image builds.

| Feature key | Build argument | Approx. size | Purpose | Auto-enables |
|---|---|---|---|---|
| `docker_buildx` | `INSTALL_DOCKER_BUILDX` | ~74 MB | Containers | `docker_cli` |

<details>
<summary>Environment effects</summary>

- Adds `docker-buildx-plugin` to the `docker-package` download stage and installs it alongside the Docker CLI layer.
- Automatically enables `docker_cli` in `write-compose-features`.
- Switches the Dockerfile build target from `minimal` to `devcontainer`.

</details>

<details>
<summary>Files referencing <code>docker_buildx</code> (5)</summary>

- [`.devcontainer/config/feature_config/automated_configuration_processes/supported_features.tsv`](automated_configuration_processes/supported_features.tsv)
- [`.devcontainer/config/feature_config/feature_config.yaml`](feature_config.yaml)
- [`.devcontainer/config/feature_config/feature_config.override.example.yaml`](feature_config.override.example.yaml)
- [`.devcontainer/config/feature_config/automated_configuration_processes/write-compose-features`](automated_configuration_processes/write-compose-features)
- [`.devcontainer/Dockerfile`](../../Dockerfile)

</details>

### `devcontainers_cli`

Installs the Dev Containers CLI (`@devcontainers/cli`) inside the container for nested devcontainer workflows.

| Feature key | Build argument | Approx. size | Purpose | Auto-enables |
|---|---|---|---|---|
| `devcontainers_cli` | `INSTALL_DEVCONTAINERS_CLI` | ~2 MB | Containers | `nodejs` |

<details>
<summary>Environment effects</summary>

- Installs `@devcontainers/cli` globally under `/usr` directly on the runtime Node.js layer and cleans the npm cache.
- Automatically enables `nodejs` in `write-compose-features`.
- Switches the Dockerfile build target from `minimal` to `devcontainer`.
- Adds no named volumes or sidecar services.

</details>

<details>
<summary>Files referencing <code>devcontainers_cli</code> (5)</summary>

- [`.devcontainer/config/feature_config/automated_configuration_processes/supported_features.tsv`](automated_configuration_processes/supported_features.tsv)
- [`.devcontainer/config/feature_config/feature_config.yaml`](feature_config.yaml)
- [`.devcontainer/config/feature_config/feature_config.override.example.yaml`](feature_config.override.example.yaml)
- [`.devcontainer/config/feature_config/automated_configuration_processes/write-compose-features`](automated_configuration_processes/write-compose-features)
- [`.devcontainer/Dockerfile`](../../Dockerfile)

</details>

---

## Git repository providers

### `github_cli`

Installs the GitHub CLI (`gh`) with a persisted authentication volume.

| Feature key | Build argument | Approx. size | Purpose | Auto-enables |
|---|---|---|---|---|
| `github_cli` | `INSTALL_GITHUB_CLI` | ~44 MB | Git repository provider | — |

<details>
<summary>Environment effects</summary>

- Runs the `gh-package` BuildKit stage to download and install `gh` along with GitHub CLI's APT keyring and source list.
- Declares and dual-mounts the `gh-data` named volume at `/home/developer/.config/gh` and `.devcontainer/persist/gh`, and creates `.devcontainer/persist/gh` during host init.
- Also accepts the `INSTALL_GH` environment variable override alias.
- `ensure-auth` prints the `gh auth status` reminder on startup when `gh` is present.
- Switches the Dockerfile build target from `minimal` to `devcontainer`.

</details>

<details>
<summary>Files referencing <code>github_cli</code> (7)</summary>

- [`.devcontainer/config/feature_config/automated_configuration_processes/supported_features.tsv`](automated_configuration_processes/supported_features.tsv)
- [`.devcontainer/config/feature_config/feature_config.yaml`](feature_config.yaml)
- [`.devcontainer/config/feature_config/feature_config.override.example.yaml`](feature_config.override.example.yaml)
- [`.devcontainer/config/feature_config/automated_configuration_processes/write-compose-features`](automated_configuration_processes/write-compose-features)
- [`.devcontainer/Dockerfile`](../../Dockerfile)
- [`.devcontainer/scripts/shell/initializeCommand.sh`](../../scripts/shell/initializeCommand.sh)
- [`.devcontainer/scripts/dockerfile/ensure-auth`](../../scripts/dockerfile/ensure-auth)

</details>

---

## Cloud service provider tools

### `azure_cli`

Installs the Microsoft Azure CLI (`az`).

| Feature key | Build argument | Approx. size | Purpose | Auto-enables |
|---|---|---|---|---|
| `azure_cli` | `INSTALL_AZURE_CLI` | ~634 MB | Cloud service provider tool | — |

<details>
<summary>Environment effects</summary>

- Runs the `azure-package` BuildKit stage to download and install `azure-cli` plus Microsoft's APT repo and keyring in its own conditional layer.
- Switches the Dockerfile build target from `minimal` to `devcontainer`.
- Adds no named volumes or sidecar services.

</details>

<details>
<summary>Files referencing <code>azure_cli</code> (5)</summary>

- [`.devcontainer/config/feature_config/automated_configuration_processes/supported_features.tsv`](automated_configuration_processes/supported_features.tsv)
- [`.devcontainer/config/feature_config/feature_config.yaml`](feature_config.yaml)
- [`.devcontainer/config/feature_config/feature_config.override.example.yaml`](feature_config.override.example.yaml)
- [`.devcontainer/config/feature_config/automated_configuration_processes/write-compose-features`](automated_configuration_processes/write-compose-features)
- [`.devcontainer/Dockerfile`](../../Dockerfile)

</details>

### `google_cloud_cli`

Installs the Google Cloud CLI (`gcloud`) from Google's official APT repository (`packages.cloud.google.com`) with persisted credentials in `~/.config/gcloud`. Dependency for Harness² Vertex AI authentication; also usable standalone.

| Feature key | Build argument | Approx. size | Purpose | Auto-enables |
|---|---|---|---|---|
| `google_cloud_cli` | `INSTALL_GOOGLE_CLOUD_CLI` | ~433 MB | Cloud service provider tool / Harness² dependency | `curl` |

<details>
<summary>Environment effects</summary>

- Runs the `gcloud-package` BuildKit stage to download and install `google-cloud-cli` plus Google's APT repo and keyring in a late conditional layer (so toggling it keeps desktop and Node layers cached).
- Sets `CLOUDSDK_CORE_DISABLE_USAGE_REPORTING=true` in the image environment.
- Declares and dual-mounts the `gcloud-config` named volume at `/home/developer/.config/gcloud` and `.devcontainer/persist/gcloud` (created by `initializeCommand.sh`).
- Automatically enabled when `harness2` is `true`.
- Automatically enables `curl` (for `ca-certificates` and HTTPS requests).
- Verified by CI `startup-checks.sh` (`gcloud --version` when `true`; absent when `false`).
- Switches the Dockerfile build target from `minimal` to `devcontainer`.

</details>

<details>
<summary>Files referencing <code>google_cloud_cli</code> (14)</summary>

- [`.devcontainer/config/feature_config/automated_configuration_processes/supported_features.tsv`](automated_configuration_processes/supported_features.tsv)
- [`.devcontainer/config/feature_config/feature_config.yaml`](feature_config.yaml)
- [`.devcontainer/config/feature_config/feature_config.override.example.yaml`](feature_config.override.example.yaml)
- [`.devcontainer/config/feature_config/automated_configuration_processes/write-compose-features`](automated_configuration_processes/write-compose-features)
- [`.devcontainer/Dockerfile`](../../Dockerfile)
- [`.devcontainer/scripts/shell/initializeCommand.sh`](../../scripts/shell/initializeCommand.sh)
- [`.github/devcontainer-ci/startup-checks.sh`](../../../.github/devcontainer-ci/startup-checks.sh)
- [`.devcontainer/persist/README.md`](../../persist/README.md)
- [`.devcontainer/privacy/README.md`](../../privacy/README.md)
- [`README.md`](../../../README.md)
- [`CHANGELOG.md`](../../../CHANGELOG.md)
- [`.devcontainer/config/agents/packages/agent_profiles/attributes/tools/available_tools/devcontainer_available_tools.md`](../agents/packages/agent_profiles/attributes/tools/available_tools/devcontainer_available_tools.md)
- [`.devcontainer/config/agents/packages/agent_profiles/default_super_projects_agent/agents.md`](../agents/packages/agent_profiles/default_super_projects_agent/agents.md)
- [`.devcontainer/config/agents/packages/agent_profiles/meta_development_super_projects_agent/agents.md`](../agents/packages/agent_profiles/meta_development_super_projects_agent/agents.md)

</details>

### `cloudflared`

Installs the Cloudflare Tunnel CLI (`cloudflared`, pinned `2026.10.4`, SHA-256 verified) to `/usr/local/bin/cloudflared`. Dependency for T3 Connect; also usable standalone.

| Feature key | Build argument | Approx. size | Purpose | Auto-enables |
|---|---|---|---|---|
| `cloudflared` | `INSTALL_CLOUDFLARED` | ~40 MB | Tunnel / T3 Connect dependency | `curl` |

<details>
<summary>Environment effects</summary>

- Downloads and SHA-256-verifies `cloudflared-linux-{amd64,arm64}` (`2026.10.4`) in the `cloudflared-download` BuildKit stage and copies it to `/usr/local/bin/cloudflared`.
- Satisfies T3 Connect's relay client dependency on `PATH` so `t3 connect link --headless` (or `t3 connect`) runs without prompting to download a binary into `~/.t3/tools/cloudflared/`.
- Automatically enabled when `t3_code` is `true` (and transitively by `auto_start_t3_code` and `t3_code_desktop`).
- Automatically enables `curl` (for `ca-certificates` TLS root certificates).
- Verified by CI `startup-checks.sh` (`cloudflared --version` when `true`; absent when `false`).
- Switches the Dockerfile build target from `minimal` to `devcontainer`.
- Adds no named volumes or sidecar services.

</details>

<details>
<summary>Files referencing <code>cloudflared</code> (16)</summary>

- [`.devcontainer/config/feature_config/automated_configuration_processes/supported_features.tsv`](automated_configuration_processes/supported_features.tsv)
- [`.devcontainer/config/feature_config/feature_config.yaml`](feature_config.yaml)
- [`.devcontainer/config/feature_config/feature_config.override.example.yaml`](feature_config.override.example.yaml)
- [`.devcontainer/config/feature_config/automated_configuration_processes/write-compose-features`](automated_configuration_processes/write-compose-features)
- [`.devcontainer/Dockerfile`](../../Dockerfile)
- [`.devcontainer/scripts/dockerfile/start-t3-code`](../../scripts/dockerfile/start-t3-code)
- [`.github/devcontainer-ci/startup-checks.sh`](../../../.github/devcontainer-ci/startup-checks.sh)
- [`.devcontainer/config/t3-code/t3-code.config.yaml`](../t3-code/t3-code.config.yaml)
- [`.devcontainer/config/t3-code/t3-code.config.override.example.yaml`](../t3-code/t3-code.config.override.example.yaml)
- [`.devcontainer/config/t3-code/.directory_information.md`](../t3-code/.directory_information.md)
- [`.devcontainer/persist/README.md`](../../persist/README.md)
- [`README.md`](../../../README.md)
- [`CHANGELOG.md`](../../../CHANGELOG.md)
- [`.devcontainer/config/agents/packages/agent_profiles/attributes/tools/available_tools/devcontainer_available_tools.md`](../agents/packages/agent_profiles/attributes/tools/available_tools/devcontainer_available_tools.md)
- [`.devcontainer/config/agents/packages/agent_profiles/default_super_projects_agent/agents.md`](../agents/packages/agent_profiles/default_super_projects_agent/agents.md)
- [`.devcontainer/config/agents/packages/agent_profiles/meta_development_super_projects_agent/agents.md`](../agents/packages/agent_profiles/meta_development_super_projects_agent/agents.md)

</details>

---

## Language runtimes

### `nodejs`

Installs Node.js 24 LTS (`node` and `npm`) via NodeSource, used by MCP servers and npm-based CLIs.

| Feature key | Build argument | Approx. size | Purpose | Auto-enables |
|---|---|---|---|---|
| `nodejs` | `INSTALL_NODEJS` | ~203 MB | Language runtime | — |

<details>
<summary>Environment effects</summary>

- Runs the `node-package` BuildKit stage to download and install Node.js 24 LTS plus NodeSource's APT repo and keyring.
- Writes `prefix=/home/developer/.npm-global` to `/home/developer/.npmrc`.
- Automatically enabled by `devcontainers_cli`, `gemini_cli`, and `codex_cli`.
- Provides the runtime Node.js used by `mise exec npm:chrome-devtools-mcp` without downloading a duplicate Node tarball into `mise-data`.
- Switches the Dockerfile build target from `minimal` to `devcontainer`.

</details>

<details>
<summary>Files referencing <code>nodejs</code> (6)</summary>

- [`.devcontainer/config/feature_config/automated_configuration_processes/supported_features.tsv`](automated_configuration_processes/supported_features.tsv)
- [`.devcontainer/config/feature_config/feature_config.yaml`](feature_config.yaml)
- [`.devcontainer/config/feature_config/feature_config.override.example.yaml`](feature_config.override.example.yaml)
- [`.devcontainer/config/feature_config/automated_configuration_processes/write-compose-features`](automated_configuration_processes/write-compose-features)
- [`.devcontainer/Dockerfile`](../../Dockerfile)
- [`.devcontainer/config/agents/packages/agent_profiles/attributes/tools/available_tools/devcontainer_available_tools.md`](../agents/packages/agent_profiles/attributes/tools/available_tools/devcontainer_available_tools.md)

</details>

### `python`

Installs Python 3 and the `venv` module.

| Feature key | Build argument | Approx. size | Purpose | Auto-enables |
|---|---|---|---|---|
| `python` | `INSTALL_PYTHON` | ~41 MB | Language runtime | — |

<details>
<summary>Environment effects</summary>

- Installs `python3` and `python3-venv` in the `runtime` image stage.
- Automatically enabled by `local_llm` (required to run `/opt/google-adk` for `lllm`) and `harness2` (required by `/opt/harness2/venv`).
- Switches the Dockerfile build target from `minimal` to `devcontainer`.
- Adds no named volumes or sidecar services.

</details>

<details>
<summary>Files referencing <code>python</code> (5)</summary>

- [`.devcontainer/config/feature_config/automated_configuration_processes/supported_features.tsv`](automated_configuration_processes/supported_features.tsv)
- [`.devcontainer/config/feature_config/feature_config.yaml`](feature_config.yaml)
- [`.devcontainer/config/feature_config/feature_config.override.example.yaml`](feature_config.override.example.yaml)
- [`.devcontainer/config/feature_config/automated_configuration_processes/write-compose-features`](automated_configuration_processes/write-compose-features)
- [`.devcontainer/Dockerfile`](../../Dockerfile)

</details>

---

## Runtime managers and build toolchains

### `mise`

Installs the `mise` universal version manager configured for lazy on-demand tool installs (0 B installed on boot).

| Feature key | Build argument | Approx. size | Purpose | Auto-enables |
|---|---|---|---|---|
| `mise` | `INSTALL_MISE` | ~184 MB | Runtime manager | — |

<details>
<summary>Environment effects</summary>

- Runs the `mise-package` BuildKit stage to install `mise` plus its APT repo and keyring.
- Appends `mise-shell-init.sh` activation to `/home/developer/.bashrc` so interactive bash shells prefer mise shims.
- Declares and dual-mounts the `mise-data` named volume at `/home/developer/.local/share/mise` and `.devcontainer/persist/mise`, and creates `.devcontainer/persist/mise` during host init.
- Does not run `mise install` on container boot (verified by CI `startup-checks.sh`); tools install lazily on first invocation (for example, `chrome-devtools-mcp` runs `mise exec -C <root> npm:chrome-devtools-mcp -- ...`).
- Switches the Dockerfile build target from `minimal` to `devcontainer`.

</details>

<details>
<summary>Files referencing <code>mise</code> (10)</summary>

- [`.devcontainer/config/feature_config/automated_configuration_processes/supported_features.tsv`](automated_configuration_processes/supported_features.tsv)
- [`.devcontainer/config/feature_config/feature_config.yaml`](feature_config.yaml)
- [`.devcontainer/config/feature_config/feature_config.override.example.yaml`](feature_config.override.example.yaml)
- [`.devcontainer/config/feature_config/automated_configuration_processes/write-compose-features`](automated_configuration_processes/write-compose-features)
- [`.devcontainer/Dockerfile`](../../Dockerfile)
- [`.devcontainer/scripts/shell/initializeCommand.sh`](../../scripts/shell/initializeCommand.sh)
- [`.devcontainer/scripts/shell/mise-shell-init.sh`](../../scripts/shell/mise-shell-init.sh)
- [`.devcontainer/scripts/shell/chrome-devtools-mcp`](../../scripts/shell/chrome-devtools-mcp)
- [`.github/devcontainer-ci/startup-checks.sh`](../../../.github/devcontainer-ci/startup-checks.sh)
- [`.devcontainer/config/agents/packages/agent_profiles/attributes/tools/available_tools/devcontainer_available_tools.md`](../agents/packages/agent_profiles/attributes/tools/available_tools/devcontainer_available_tools.md)

</details>

### `build_toolchain`

Installs C/C++ compilers and source-build libraries (`gcc`, `g++`, `make`, `patch`, `autoconf`, and `*-dev` packages).

| Feature key | Build argument | Approx. size | Purpose | Auto-enables |
|---|---|---|---|---|
| `build_toolchain` | `INSTALL_BUILD_TOOLCHAIN` | ~350 MB | Build tools | — |

<details>
<summary>Environment effects</summary>

- Installs `make`, `gcc`, `g++`, `patch`, `autoconf`, `zlib1g-dev`, `libssl-dev`, `libyaml-dev`, `libffi-dev`, `libreadline-dev`, `libgmp-dev`, `libncurses5-dev`, `libjemalloc-dev`, `liblzma-dev`, `libbz2-dev`, and `libsqlite3-dev` in their own conditional `runtime` layer.
- Supports compiling mise-managed runtimes (such as Ruby and Python) and native extensions from source.
- Switches the Dockerfile build target from `minimal` to `devcontainer`.
- Adds no named volumes or sidecar services.

</details>

<details>
<summary>Files referencing <code>build_toolchain</code> (5)</summary>

- [`.devcontainer/config/feature_config/automated_configuration_processes/supported_features.tsv`](automated_configuration_processes/supported_features.tsv)
- [`.devcontainer/config/feature_config/feature_config.yaml`](feature_config.yaml)
- [`.devcontainer/config/feature_config/feature_config.override.example.yaml`](feature_config.override.example.yaml)
- [`.devcontainer/config/feature_config/automated_configuration_processes/write-compose-features`](automated_configuration_processes/write-compose-features)
- [`.devcontainer/Dockerfile`](../../Dockerfile)

</details>

---

## Virtual desktop and browser

### `desktop_gui`

Installs the XFCE4 virtual desktop, Xvfb, x11vnc, and noVNC web client on port 6080.

| Feature key | Build argument | Approx. size | Purpose | Auto-enables |
|---|---|---|---|---|
| `desktop_gui` | `INSTALL_DESKTOP_GUI` | ~258 MB | Virtual desktop | — |

<details>
<summary>Environment effects</summary>

- Installs `xfce4`, `xfce4-terminal`, `dbus-x11`, software GL (`libegl1`, `libgl1`, `libgl1-mesa-dri`), `librsvg2-common` (SVG icon rendering), `xvfb`, `x11vnc`, `novnc`, `websockify`, `x11-xserver-utils`, and `xterm`.
- Keeps desktop `.desktop` launchers, icons, `/usr/local/bin/start-vnc`, and `/usr/local/bin/report-desktop-launcher-errors` (prunes them from the image when `false`).
- Emits `SUPER_PROJECTS_START_VNC: "true"` in `compose.features.yaml`.
- `super-projects-startup` launches VNC/noVNC and checks desktop launchers on boot (verified by CI `startup-checks.sh` at `http://127.0.0.1:6080/vnc.html`).
- Automatically enabled by `chrome`, `vscode`, `cursor`, `antigravity`, `chatgpt_desktop`, `claude_desktop`, and `auto_start_chrome`.
- Switches the Dockerfile build target from `minimal` to `devcontainer`.

</details>

<details>
<summary>Files referencing <code>desktop_gui</code> (10)</summary>

- [`.devcontainer/config/feature_config/automated_configuration_processes/supported_features.tsv`](automated_configuration_processes/supported_features.tsv)
- [`.devcontainer/config/feature_config/feature_config.yaml`](feature_config.yaml)
- [`.devcontainer/config/feature_config/feature_config.override.example.yaml`](feature_config.override.example.yaml)
- [`.devcontainer/config/feature_config/automated_configuration_processes/write-compose-features`](automated_configuration_processes/write-compose-features)
- [`.devcontainer/Dockerfile`](../../Dockerfile)
- [`.devcontainer/scripts/dockerfile/super-projects-startup`](../../scripts/dockerfile/super-projects-startup)
- [`.devcontainer/scripts/dockerfile/report-desktop-launcher-errors`](../../scripts/dockerfile/report-desktop-launcher-errors)
- [`.github/devcontainer-ci/startup-checks.sh`](../../../.github/devcontainer-ci/startup-checks.sh)
- [`.devcontainer/.directory_information.md`](../../.directory_information.md)
- [`.devcontainer/scripts/dockerfile/.directory_information.md`](../../scripts/dockerfile/.directory_information.md)

</details>

### `chrome`

Installs Google Chrome and `fonts-liberation` for Chrome DevTools MCP, Playwright, and browser tasks.

| Feature key | Build argument | Approx. size | Purpose | Auto-enables |
|---|---|---|---|---|
| `chrome` | `INSTALL_CHROME` | ~475 MB | Browser / MCP | `curl`, `desktop_gui` |

<details>
<summary>Environment effects</summary>

- Runs the `chrome-package` BuildKit stage to install `google-chrome-stable`, `fonts-liberation`, and Chrome's APT repo/keyring, and generates `/etc/machine-id`.
- Installs `/usr/local/bin/chrome` and `/usr/local/bin/start-desktop-browser`, rewires `google-chrome.desktop` to the wrapper, and keeps `super-projects-gemini-app.desktop` when `desktop_gui` is `true`.
- Declares and dual-mounts the `chrome-devtools-mcp-profile` named volume at `/home/developer/chrome-profile` and `.devcontainer/persist/chrome`, and creates `.devcontainer/persist/chrome` during host init.
- Chrome starts lazily on first `chrome` or `chrome-devtools-mcp` invocation unless `auto_start_chrome` is `true` (verified by CI `startup-checks.sh`).
- Automatically enables `curl` and `desktop_gui` (since `/usr/local/bin/chrome` launches on display `:99`); auto-enabled by `auto_start_chrome`; switches the Dockerfile build target from `minimal` to `devcontainer`.

</details>

<details>
<summary>Files referencing <code>chrome</code> (10)</summary>

- [`.devcontainer/config/feature_config/automated_configuration_processes/supported_features.tsv`](automated_configuration_processes/supported_features.tsv)
- [`.devcontainer/config/feature_config/feature_config.yaml`](feature_config.yaml)
- [`.devcontainer/config/feature_config/feature_config.override.example.yaml`](feature_config.override.example.yaml)
- [`.devcontainer/config/feature_config/automated_configuration_processes/write-compose-features`](automated_configuration_processes/write-compose-features)
- [`.devcontainer/Dockerfile`](../../Dockerfile)
- [`.devcontainer/scripts/shell/initializeCommand.sh`](../../scripts/shell/initializeCommand.sh)
- [`.devcontainer/scripts/dockerfile/super-projects-startup`](../../scripts/dockerfile/super-projects-startup)
- [`.devcontainer/scripts/shell/chrome-devtools-mcp`](../../scripts/shell/chrome-devtools-mcp)
- [`.github/devcontainer-ci/startup-checks.sh`](../../../.github/devcontainer-ci/startup-checks.sh)
- [`.devcontainer/scripts/dockerfile/.directory_information.md`](../../scripts/dockerfile/.directory_information.md)

</details>

### `fonts_noto_cjk`

Installs the Noto CJK font pack for Chinese, Japanese, and Korean text rendering in Chrome and XFCE.

| Feature key | Build argument | Approx. size | Purpose | Auto-enables |
|---|---|---|---|---|
| `fonts_noto_cjk` | `INSTALL_FONTS_NOTO_CJK` | ~91 MB | Fonts | — |

<details>
<summary>Environment effects</summary>

- Installs `fonts-noto-cjk` in the `runtime` image stage (bundled with the `chrome` install step when `chrome` is `true`, or in a standalone `apt-get install` otherwise).
- Switches the Dockerfile build target from `minimal` to `devcontainer`.
- Adds no named volumes or sidecar services.

</details>

<details>
<summary>Files referencing <code>fonts_noto_cjk</code> (5)</summary>

- [`.devcontainer/config/feature_config/automated_configuration_processes/supported_features.tsv`](automated_configuration_processes/supported_features.tsv)
- [`.devcontainer/config/feature_config/feature_config.yaml`](feature_config.yaml)
- [`.devcontainer/config/feature_config/feature_config.override.example.yaml`](feature_config.override.example.yaml)
- [`.devcontainer/config/feature_config/automated_configuration_processes/write-compose-features`](automated_configuration_processes/write-compose-features)
- [`.devcontainer/Dockerfile`](../../Dockerfile)

</details>

### `auto_start_chrome`

Starts Chrome automatically on container boot instead of lazily on first MCP or desktop launch.

| Feature key | Build argument | Approx. size | Purpose | Auto-enables |
|---|---|---|---|---|
| `auto_start_chrome` | None (runtime-only) | ~288 MB runtime | Browser / MCP | `chrome`, `desktop_gui` |

<details>
<summary>Environment effects</summary>

- Runtime-only flag (no Dockerfile build argument).
- Sets `SUPER_PROJECTS_AUTO_START_CHROME: "true"` in `compose.features.yaml` so `super-projects-startup` runs `start-desktop-browser` on container boot, eagerly initializing the `chrome-devtools-mcp-profile` volume (~288 MB).
- When `false`, `chrome-devtools-mcp` starts Chrome lazily on first MCP tool call and CI `startup-checks.sh` verifies Chrome is not running at boot.
- Automatically enables `chrome` and `desktop_gui` in `write-compose-features` (which also transitively enables `curl`).

</details>

<details>
<summary>Files referencing <code>auto_start_chrome</code> (9)</summary>

- [`.devcontainer/config/feature_config/automated_configuration_processes/supported_features.tsv`](automated_configuration_processes/supported_features.tsv)
- [`.devcontainer/config/feature_config/feature_config.yaml`](feature_config.yaml)
- [`.devcontainer/config/feature_config/feature_config.override.example.yaml`](feature_config.override.example.yaml)
- [`.devcontainer/config/feature_config/automated_configuration_processes/write-compose-features`](automated_configuration_processes/write-compose-features)
- [`.devcontainer/scripts/dockerfile/super-projects-startup`](../../scripts/dockerfile/super-projects-startup)
- [`.devcontainer/scripts/shell/chrome-devtools-mcp`](../../scripts/shell/chrome-devtools-mcp)
- [`.github/devcontainer-ci/startup-checks.sh`](../../../.github/devcontainer-ci/startup-checks.sh)
- [`.devcontainer/scripts/dockerfile/.directory_information.md`](../../scripts/dockerfile/.directory_information.md)
- [`.devcontainer/config/agents/packages/agent_profiles/attributes/tools/available_tools/devcontainer_available_tools.md`](../agents/packages/agent_profiles/attributes/tools/available_tools/devcontainer_available_tools.md)

</details>

---

## Optional sidecar services

### `localhost_forward_proxy`

Enables the Ruby sidecar that mirrors published ports of workspace Docker Compose stacks onto container `localhost`.

| Feature key | Build argument | Approx. size | Purpose | Auto-enables |
|---|---|---|---|---|
| `localhost_forward_proxy` | None (runtime-only) | ~123 MB sidecar | Sidecar | — |

<details>
<summary>Environment effects</summary>

- Runtime-only flag (no devcontainer Dockerfile build argument; does not force the `devcontainer` build target on its own).
- Emits `localhost_forward_proxy: { profiles: !reset [] }` in `compose.features.yaml` to activate the profiled sidecar defined in `.devcontainer/compose.yaml`.
- Builds and runs `.devcontainer/tools/localhost_forward_proxy/Dockerfile` sharing `network_mode: service:devcontainer` with `/var/run/docker.sock` mounted so Chrome and CLI tools inside `devcontainer` can reach nested stack ports on `127.0.0.1` / `::1`.
- When `false`, the sidecar image is neither built nor started (can still be enabled ad-hoc with `COMPOSE_PROFILES=localhost-forward-proxy`).

</details>

<details>
<summary>Files referencing <code>localhost_forward_proxy</code> (14)</summary>

- [`.devcontainer/config/feature_config/automated_configuration_processes/supported_features.tsv`](automated_configuration_processes/supported_features.tsv)
- [`.devcontainer/config/feature_config/feature_config.yaml`](feature_config.yaml)
- [`.devcontainer/config/feature_config/feature_config.override.example.yaml`](feature_config.override.example.yaml)
- [`.devcontainer/config/feature_config/automated_configuration_processes/write-compose-features`](automated_configuration_processes/write-compose-features)
- [`.devcontainer/compose.yaml`](../../compose.yaml)
- [`.devcontainer/config/automated_configuration_processes/architecture/write-compose-architecture`](../automated_configuration_processes/architecture/write-compose-architecture)
- [`.devcontainer/config/miscellaneous_overrides/compose.miscellaneous.override.example.yaml`](../miscellaneous_overrides/compose.miscellaneous.override.example.yaml)
- [`README.md`](../../../README.md)
- [`.devcontainer/.directory_information.md`](../../.directory_information.md)
- [`.devcontainer/tools/.directory_information.md`](../../tools/.directory_information.md)
- [`.devcontainer/config/feature_config/automated_configuration_processes/.directory_information.md`](automated_configuration_processes/.directory_information.md)
- [`.devcontainer/scripts/.directory_information.md`](../../scripts/.directory_information.md)
- [`.devcontainer/scripts/dockerfile/.directory_information.md`](../../scripts/dockerfile/.directory_information.md)
- [`.devcontainer/config/agents/packages/agent_profiles/attributes/tools/available_tools/devcontainer_available_tools.md`](../agents/packages/agent_profiles/attributes/tools/available_tools/devcontainer_available_tools.md)

</details>

### `local_llm`

Enables the opt-in Ollama sidecar, `ollama` CLI, and Google ADK runtime for `lllm` (model weights download lazily on first use).

| Feature key | Build argument | Approx. size | Purpose | Auto-enables |
|---|---|---|---|---|
| `local_llm` | `INSTALL_LOCAL_LLM` | ~5.02 GB image + ~4.6 GB weights + ~441 MB ADK | Local LLM | `python` |

<details>
<summary>Environment effects</summary>

- Enables conditional BuildKit stages in `Dockerfile` that pull `ollama/ollama:0.40.8` to copy `/usr/local/bin/ollama` and build `/opt/google-adk` (`litellm>=1.84` + `google-adk[mcp]`). When `false`, BuildKit skips both stages and never pulls `ollama/ollama`.
- Installs `/usr/local/bin/lllm` and keeps `super-projects-lllm*.desktop` launchers when `desktop_gui` is also `true`.
- Sets `OLLAMA_HOST=http://local-llm:11434`, `GEMMA_MODEL=gemma4:e2b`, and `OLLAMA_CONTEXT_LENGTH=8192` on `devcontainer`.
- Emits `local-llm: { profiles: !reset [] }` in `compose.features.yaml` to start the profiled Ollama sidecar in `compose.lllm.yaml` with the `local-llm` named volume (`OLLAMA_PULL_ON_START=false` by default, so weights pull lazily on the first `lllm` run).
- Automatically enables `python`; switches the Dockerfile build target to `devcontainer`.
- CI `startup-checks.sh` verifies `ollama` and `lllm` are absent when `false`.

</details>

<details>
<summary>Files referencing <code>local_llm</code> (17)</summary>

- [`.devcontainer/config/feature_config/automated_configuration_processes/supported_features.tsv`](automated_configuration_processes/supported_features.tsv)
- [`.devcontainer/config/feature_config/feature_config.yaml`](feature_config.yaml)
- [`.devcontainer/config/feature_config/feature_config.override.example.yaml`](feature_config.override.example.yaml)
- [`.devcontainer/config/feature_config/automated_configuration_processes/write-compose-features`](automated_configuration_processes/write-compose-features)
- [`.devcontainer/Dockerfile`](../../Dockerfile)
- [`.devcontainer/config/lllm/compose.lllm.yaml`](../lllm/compose.lllm.yaml)
- [`.devcontainer/config/lllm/compose.lllm.override.example.yaml`](../lllm/compose.lllm.override.example.yaml)
- [`.devcontainer/config/automated_configuration_processes/architecture/write-compose-architecture`](../automated_configuration_processes/architecture/write-compose-architecture)
- [`.devcontainer/scripts/dockerfile/lllm`](../../scripts/dockerfile/lllm)
- [`.github/devcontainer-ci/startup-checks.sh`](../../../.github/devcontainer-ci/startup-checks.sh)
- [`README.md`](../../../README.md)
- [`.devcontainer/.directory_information.md`](../../.directory_information.md)
- [`.devcontainer/tools/.directory_information.md`](../../tools/.directory_information.md)
- [`.devcontainer/config/.directory_information.md`](../.directory_information.md)
- [`.devcontainer/config/feature_config/automated_configuration_processes/.directory_information.md`](automated_configuration_processes/.directory_information.md)
- [`.devcontainer/scripts/dockerfile/.directory_information.md`](../../scripts/dockerfile/.directory_information.md)
- [`.devcontainer/config/agents/packages/agent_profiles/attributes/tools/available_tools/devcontainer_available_tools.md`](../agents/packages/agent_profiles/attributes/tools/available_tools/devcontainer_available_tools.md)

</details>

---

## IDEs

### `vim`

Installs the Vim terminal editor and sets `EDITOR=vim` unless `vscode` is also enabled.

| Feature key | Build argument | Approx. size | Purpose | Auto-enables |
|---|---|---|---|---|
| `vim` | `INSTALL_VIM` | ~78 MB | Terminal editor / IDE | — |

<details>
<summary>Environment effects</summary>

- Installs `vim` in the `runtime` image stage.
- Sets `EDITOR: "vim"` in generated `compose.features.yaml` (overridden to `EDITOR: "code"` when `vscode` is also `true`).
- Switches the Dockerfile build target from `minimal` to `devcontainer`.
- Adds no named volumes or sidecar services.

</details>

<details>
<summary>Files referencing <code>vim</code> (5)</summary>

- [`.devcontainer/config/feature_config/automated_configuration_processes/supported_features.tsv`](automated_configuration_processes/supported_features.tsv)
- [`.devcontainer/config/feature_config/feature_config.yaml`](feature_config.yaml)
- [`.devcontainer/config/feature_config/feature_config.override.example.yaml`](feature_config.override.example.yaml)
- [`.devcontainer/config/feature_config/automated_configuration_processes/write-compose-features`](automated_configuration_processes/write-compose-features)
- [`.devcontainer/Dockerfile`](../../Dockerfile)

</details>

### `vscode`

Installs the VS Code Linux desktop app inside VNC with persisted profile/extension volumes and read-only host settings sharing.

| Feature key | Build argument | Approx. size | Purpose | Auto-enables |
|---|---|---|---|---|
| `vscode` | `INSTALL_VSCODE` | ~1.11 GB | Desktop IDE | `desktop_gui`, `vscode_remote` |

<details>
<summary>Environment effects</summary>

- Runs the `vscode-package` stage to install `code` (optionally pinned via `VSCODE_VERSION`) plus Microsoft's APT repo/keyring, and rewrites desktop launchers for X11, `--disable-gpu`, no telemetry, and shared `~/.vscode-server/extensions`.
- Sets `EDITOR: "code"` in `compose.features.yaml`.
- Declares and dual-mounts `vscode-profile-state` (`~/.config/Code`) and `vscode-extensions-state` (`~/.vscode`), and creates matching `.devcontainer/persist/` directories.
- Activates the profiled `editor-profile-init` (`alpine`) init service (`depends_on` + profile mount) to normalize profile ownership for `DEVELOPER_UID`.
- Allows `write-compose-host-ide-settings` to bind-mount host VS Code `settings.json` and `keybindings.json` read-only.
- Automatically enables `desktop_gui` and `vscode_remote`; switches the Dockerfile build target to `devcontainer`.

</details>

<details>
<summary>Files referencing <code>vscode</code> (16)</summary>

- [`.devcontainer/config/feature_config/automated_configuration_processes/supported_features.tsv`](automated_configuration_processes/supported_features.tsv)
- [`.devcontainer/config/feature_config/feature_config.yaml`](feature_config.yaml)
- [`.devcontainer/config/feature_config/feature_config.override.example.yaml`](feature_config.override.example.yaml)
- [`.devcontainer/config/feature_config/automated_configuration_processes/write-compose-features`](automated_configuration_processes/write-compose-features)
- [`.devcontainer/Dockerfile`](../../Dockerfile)
- [`.devcontainer/compose.yaml`](../../compose.yaml)
- [`.devcontainer/scripts/shell/initializeCommand.sh`](../../scripts/shell/initializeCommand.sh)
- [`.devcontainer/config/automated_configuration_processes/host_filesystem_compatibility/write-compose-user-ids`](../automated_configuration_processes/host_filesystem_compatibility/write-compose-user-ids)
- [`.devcontainer/config/automated_configuration_processes/host_ide_settings/write-compose-host-ide-settings`](../automated_configuration_processes/host_ide_settings/write-compose-host-ide-settings)
- [`.devcontainer/scripts/dockerfile/report-desktop-launcher-errors`](../../scripts/dockerfile/report-desktop-launcher-errors)
- [`README.md`](../../../README.md)
- [`.devcontainer/.directory_information.md`](../../.directory_information.md)
- [`.devcontainer/config/feature_config/automated_configuration_processes/.directory_information.md`](automated_configuration_processes/.directory_information.md)
- [`.devcontainer/config/agents/packages/agent_profiles/attributes/tools/available_tools/devcontainer_available_tools.md`](../agents/packages/agent_profiles/attributes/tools/available_tools/devcontainer_available_tools.md)
- [`.devcontainer/config/agents/packages/agent_profiles/default_super_projects_agent/agents.md`](../agents/packages/agent_profiles/default_super_projects_agent/agents.md)
- [`.devcontainer/config/agents/packages/agent_profiles/meta_development_super_projects_agent/agents.md`](../agents/packages/agent_profiles/meta_development_super_projects_agent/agents.md)

</details>

### `cursor`

Installs the Cursor Linux desktop app inside VNC with persisted volumes and read-only host settings sharing.

| Feature key | Build argument | Approx. size | Purpose | Auto-enables |
|---|---|---|---|---|
| `cursor` | `INSTALL_CURSOR` | ~1.05 GB | Desktop IDE | `desktop_gui`, `cursor_remote` |

<details>
<summary>Environment effects</summary>

- Runs the `cursor-desktop-download` stage to install Cursor (pinned by `CURSOR_DESKTOP_VERSION`) and rewrites desktop launchers for X11, `--disable-gpu`, no telemetry, and shared `~/.cursor-server/extensions`.
- Declares and dual-mounts `cursor-data` (`~/.cursor`), `cursor-config-state` (`~/.config/cursor`), and `cursor-desktop-state` (`~/.config/Cursor`), and creates matching `.devcontainer/persist/` directories.
- Activates the profiled `editor-profile-init` (`alpine`) init service (`depends_on` + profile mount) to normalize profile ownership for `DEVELOPER_UID`.
- Allows `write-compose-host-ide-settings` to bind-mount host Cursor `settings.json` and `keybindings.json` read-only.
- Automatically enables `desktop_gui` and `cursor_remote`; switches the Dockerfile build target to `devcontainer`.

</details>

<details>
<summary>Files referencing <code>cursor</code> (16)</summary>

- [`.devcontainer/config/feature_config/automated_configuration_processes/supported_features.tsv`](automated_configuration_processes/supported_features.tsv)
- [`.devcontainer/config/feature_config/feature_config.yaml`](feature_config.yaml)
- [`.devcontainer/config/feature_config/feature_config.override.example.yaml`](feature_config.override.example.yaml)
- [`.devcontainer/config/feature_config/automated_configuration_processes/write-compose-features`](automated_configuration_processes/write-compose-features)
- [`.devcontainer/Dockerfile`](../../Dockerfile)
- [`.devcontainer/compose.yaml`](../../compose.yaml)
- [`.devcontainer/scripts/shell/initializeCommand.sh`](../../scripts/shell/initializeCommand.sh)
- [`.devcontainer/config/automated_configuration_processes/host_filesystem_compatibility/write-compose-user-ids`](../automated_configuration_processes/host_filesystem_compatibility/write-compose-user-ids)
- [`.devcontainer/config/automated_configuration_processes/host_ide_settings/write-compose-host-ide-settings`](../automated_configuration_processes/host_ide_settings/write-compose-host-ide-settings)
- [`.devcontainer/scripts/dockerfile/report-desktop-launcher-errors`](../../scripts/dockerfile/report-desktop-launcher-errors)
- [`README.md`](../../../README.md)
- [`.devcontainer/.directory_information.md`](../../.directory_information.md)
- [`.devcontainer/config/feature_config/automated_configuration_processes/.directory_information.md`](automated_configuration_processes/.directory_information.md)
- [`.devcontainer/config/agents/packages/agent_profiles/attributes/tools/available_tools/devcontainer_available_tools.md`](../agents/packages/agent_profiles/attributes/tools/available_tools/devcontainer_available_tools.md)
- [`.devcontainer/config/agents/packages/agent_profiles/default_super_projects_agent/agents.md`](../agents/packages/agent_profiles/default_super_projects_agent/agents.md)
- [`.devcontainer/config/agents/packages/agent_profiles/meta_development_super_projects_agent/agents.md`](../agents/packages/agent_profiles/meta_development_super_projects_agent/agents.md)

</details>

### `antigravity`

Installs Google Antigravity IDE inside VNC with persisted volumes and read-only host settings sharing.

| Feature key | Build argument | Approx. size | Purpose | Auto-enables |
|---|---|---|---|---|
| `antigravity` | `INSTALL_ANTIGRAVITY` | ~597 MB | Desktop IDE | `desktop_gui`, `antigravity_remote` |

<details>
<summary>Environment effects</summary>

- Runs the `antigravity-ide-download` stage to extract Antigravity IDE (`ANTIGRAVITY_IDE_VERSION`) into `/opt/antigravity-ide`, installs runtime shared-library dependencies (`libnss3`, `libasound2t64`), installs `/usr/local/bin/antigravity-ide`, and creates desktop and URL-handler launchers sharing `~/.antigravity-ide-server/extensions`.
- Declares and dual-mounts `antigravity-ide-state` (`~/.antigravity-ide`), `antigravity-ide-profile-state` (`~/.config/Antigravity IDE`), and shared `antigravity-config-state` (`~/.config/antigravity`), and creates matching `.devcontainer/persist/` directories.
- Activates the profiled `editor-profile-init` (`alpine`) init service (`depends_on` + profile mount) to normalize profile ownership for `DEVELOPER_UID`.
- Allows `write-compose-host-ide-settings` to bind-mount host Antigravity IDE `settings.json` and `keybindings.json` read-only.
- Automatically enables `desktop_gui` and `antigravity_remote`; switches the Dockerfile build target to `devcontainer`.

</details>

<details>
<summary>Files referencing <code>antigravity</code> (16)</summary>

- [`.devcontainer/config/feature_config/automated_configuration_processes/supported_features.tsv`](automated_configuration_processes/supported_features.tsv)
- [`.devcontainer/config/feature_config/feature_config.yaml`](feature_config.yaml)
- [`.devcontainer/config/feature_config/feature_config.override.example.yaml`](feature_config.override.example.yaml)
- [`.devcontainer/config/feature_config/automated_configuration_processes/write-compose-features`](automated_configuration_processes/write-compose-features)
- [`.devcontainer/Dockerfile`](../../Dockerfile)
- [`.devcontainer/compose.yaml`](../../compose.yaml)
- [`.devcontainer/scripts/shell/initializeCommand.sh`](../../scripts/shell/initializeCommand.sh)
- [`.devcontainer/config/automated_configuration_processes/host_filesystem_compatibility/write-compose-user-ids`](../automated_configuration_processes/host_filesystem_compatibility/write-compose-user-ids)
- [`.devcontainer/config/automated_configuration_processes/host_ide_settings/write-compose-host-ide-settings`](../automated_configuration_processes/host_ide_settings/write-compose-host-ide-settings)
- [`.devcontainer/scripts/dockerfile/report-desktop-launcher-errors`](../../scripts/dockerfile/report-desktop-launcher-errors)
- [`README.md`](../../../README.md)
- [`.devcontainer/.directory_information.md`](../../.directory_information.md)
- [`.devcontainer/config/feature_config/automated_configuration_processes/.directory_information.md`](automated_configuration_processes/.directory_information.md)
- [`.devcontainer/config/agents/packages/agent_profiles/attributes/tools/available_tools/devcontainer_available_tools.md`](../agents/packages/agent_profiles/attributes/tools/available_tools/devcontainer_available_tools.md)
- [`.devcontainer/config/agents/packages/agent_profiles/default_super_projects_agent/agents.md`](../agents/packages/agent_profiles/default_super_projects_agent/agents.md)
- [`.devcontainer/config/agents/packages/agent_profiles/meta_development_super_projects_agent/agents.md`](../agents/packages/agent_profiles/meta_development_super_projects_agent/agents.md)

</details>

### `vscode_remote`

Persists the VS Code remote server volume across rebuilds without installing the Linux desktop binary.

| Feature key | Build argument | Approx. size | Purpose | Auto-enables |
|---|---|---|---|---|
| `vscode_remote` | None (runtime-only) | 0 B image | Remote IDE | — |

<details>
<summary>Environment effects</summary>

- Runtime-only flag (keeps the `minimal` build target when no build-time features are enabled).
- Declares and dual-mounts `vscode-server-state` (`~/.vscode-server`) and shared `codex-state` (`~/.codex`, used by the `openai.chatgpt` extension), and creates matching `.devcontainer/persist/` directories during host init.
- Preserves host VS Code remote server binaries, extensions, and workspace state across rebuilds; automatically enabled by `vscode`.

</details>

<details>
<summary>Files referencing <code>vscode_remote</code> (7)</summary>

- [`.devcontainer/config/feature_config/automated_configuration_processes/supported_features.tsv`](automated_configuration_processes/supported_features.tsv)
- [`.devcontainer/config/feature_config/feature_config.yaml`](feature_config.yaml)
- [`.devcontainer/config/feature_config/feature_config.override.example.yaml`](feature_config.override.example.yaml)
- [`.devcontainer/config/feature_config/automated_configuration_processes/write-compose-features`](automated_configuration_processes/write-compose-features)
- [`.devcontainer/scripts/shell/initializeCommand.sh`](../../scripts/shell/initializeCommand.sh)
- [`README.md`](../../../README.md)
- [`.devcontainer/config/agents/packages/agent_profiles/attributes/tools/available_tools/devcontainer_available_tools.md`](../agents/packages/agent_profiles/attributes/tools/available_tools/devcontainer_available_tools.md)

</details>

### `cursor_remote`

Persists the Cursor remote server volume across rebuilds without installing the Linux desktop binary.

| Feature key | Build argument | Approx. size | Purpose | Auto-enables |
|---|---|---|---|---|
| `cursor_remote` | None (runtime-only) | 0 B image | Remote IDE | — |

<details>
<summary>Environment effects</summary>

- Runtime-only flag (keeps the `minimal` build target when no build-time features are enabled).
- Declares and dual-mounts `cursor-server-state` (`~/.cursor-server`), shared `cursor-data` (`~/.cursor`), `cursor-config-state` (`~/.config/cursor`), and `codex-state` (`~/.codex`, used by the `openai.chatgpt` extension), and creates matching `.devcontainer/persist/` directories during host init.
- Preserves host Cursor remote server binaries, extensions, and workspace state across rebuilds; automatically enabled by `cursor`.

</details>

<details>
<summary>Files referencing <code>cursor_remote</code> (7)</summary>

- [`.devcontainer/config/feature_config/automated_configuration_processes/supported_features.tsv`](automated_configuration_processes/supported_features.tsv)
- [`.devcontainer/config/feature_config/feature_config.yaml`](feature_config.yaml)
- [`.devcontainer/config/feature_config/feature_config.override.example.yaml`](feature_config.override.example.yaml)
- [`.devcontainer/config/feature_config/automated_configuration_processes/write-compose-features`](automated_configuration_processes/write-compose-features)
- [`.devcontainer/scripts/shell/initializeCommand.sh`](../../scripts/shell/initializeCommand.sh)
- [`README.md`](../../../README.md)
- [`.devcontainer/config/agents/packages/agent_profiles/attributes/tools/available_tools/devcontainer_available_tools.md`](../agents/packages/agent_profiles/attributes/tools/available_tools/devcontainer_available_tools.md)

</details>

### `antigravity_remote`

Persists the Antigravity IDE remote server volume across rebuilds without installing the Linux desktop binary.

| Feature key | Build argument | Approx. size | Purpose | Auto-enables |
|---|---|---|---|---|
| `antigravity_remote` | None (runtime-only) | 0 B image | Remote IDE | — |

<details>
<summary>Environment effects</summary>

- Runtime-only flag (keeps the `minimal` build target when no build-time features are enabled).
- Declares and dual-mounts `antigravity-ide-server-state` (`~/.antigravity-ide-server`), shared `gemini-data` (`~/.gemini`, where Antigravity stores conversations and agent state), `antigravity-config-state` (`~/.config/antigravity`), and `codex-state` (`~/.codex`), and creates matching `.devcontainer/persist/` directories during host init.
- Preserves host Antigravity IDE remote server binaries, extensions, and workspace state across rebuilds; automatically enabled by `antigravity`.

</details>

<details>
<summary>Files referencing <code>antigravity_remote</code> (7)</summary>

- [`.devcontainer/config/feature_config/automated_configuration_processes/supported_features.tsv`](automated_configuration_processes/supported_features.tsv)
- [`.devcontainer/config/feature_config/feature_config.yaml`](feature_config.yaml)
- [`.devcontainer/config/feature_config/feature_config.override.example.yaml`](feature_config.override.example.yaml)
- [`.devcontainer/config/feature_config/automated_configuration_processes/write-compose-features`](automated_configuration_processes/write-compose-features)
- [`.devcontainer/scripts/shell/initializeCommand.sh`](../../scripts/shell/initializeCommand.sh)
- [`README.md`](../../../README.md)
- [`.devcontainer/config/agents/packages/agent_profiles/attributes/tools/available_tools/devcontainer_available_tools.md`](../agents/packages/agent_profiles/attributes/tools/available_tools/devcontainer_available_tools.md)

</details>

---

## AI CLIs and desktop apps

### `gemini_cli`

Installs the Google Gemini CLI (`@google/gemini-cli`) with a persisted state volume.

| Feature key | Build argument | Approx. size | Purpose | Auto-enables |
|---|---|---|---|---|
| `gemini_cli` | `INSTALL_GEMINI_CLI` | ~126 MB | AI CLI | `nodejs` |

<details>
<summary>Environment effects</summary>

- Runs the `gemini-cli` builder stage to install `@google/gemini-cli` into `/home/developer/.npm-global/`.
- Keeps `super-projects-gemini.desktop` when `desktop_gui` is `true`.
- Declares and dual-mounts `gemini-data` (`~/.gemini`, shared with `antigravity_cli`, `antigravity`, and `antigravity_remote`) and `.devcontainer/persist/gemini`, and creates `.devcontainer/persist/gemini` during host init.
- Automatically enables `nodejs`; switches the Dockerfile build target to `devcontainer`.

</details>

<details>
<summary>Files referencing <code>gemini_cli</code> (11)</summary>

- [`.devcontainer/config/feature_config/automated_configuration_processes/supported_features.tsv`](automated_configuration_processes/supported_features.tsv)
- [`.devcontainer/config/feature_config/feature_config.yaml`](feature_config.yaml)
- [`.devcontainer/config/feature_config/feature_config.override.example.yaml`](feature_config.override.example.yaml)
- [`.devcontainer/config/feature_config/automated_configuration_processes/write-compose-features`](automated_configuration_processes/write-compose-features)
- [`.devcontainer/Dockerfile`](../../Dockerfile)
- [`.devcontainer/scripts/shell/initializeCommand.sh`](../../scripts/shell/initializeCommand.sh)
- [`README.md`](../../../README.md)
- [`.devcontainer/.directory_information.md`](../../.directory_information.md)
- [`.devcontainer/config/agents/packages/agent_profiles/attributes/tools/available_tools/devcontainer_available_tools.md`](../agents/packages/agent_profiles/attributes/tools/available_tools/devcontainer_available_tools.md)
- [`.devcontainer/config/agents/packages/agent_profiles/default_super_projects_agent/agents.md`](../agents/packages/agent_profiles/default_super_projects_agent/agents.md)
- [`.devcontainer/config/agents/packages/agent_profiles/meta_development_super_projects_agent/agents.md`](../agents/packages/agent_profiles/meta_development_super_projects_agent/agents.md)

</details>

### `antigravity_cli`

Installs the Google Antigravity CLI (`agy`) via the official native installer with a persisted state volume.

| Feature key | Build argument | Approx. size | Purpose | Auto-enables |
|---|---|---|---|---|
| `antigravity_cli` | `INSTALL_ANTIGRAVITY_CLI` | ~370 MB | AI CLI | `curl` |

<details>
<summary>Environment effects</summary>

- Runs the `antigravity-cli` native installer stage (`https://antigravity.google/cli/install.sh`) into `/home/developer/.local/` (`/home/developer/.local/bin/agy`).
- Keeps `super-projects-antigravity-cli.desktop` when `desktop_gui` is `true`.
- Declares and dual-mounts `gemini-data` (`~/.gemini`, shared with `gemini_cli`, `antigravity`, and `antigravity_remote`) and `antigravity-config-state` (`~/.config/antigravity`, shared with `antigravity` and `antigravity_remote`), along with `.devcontainer/persist/gemini` and `.devcontainer/persist/antigravity-config`, and creates both `.devcontainer/persist/` directories during host init.
- Automatically enables `curl` (for `ca-certificates` TLS root certificates); switches the Dockerfile build target from `minimal` to `devcontainer`.

</details>

<details>
<summary>Files referencing <code>antigravity_cli</code> (11)</summary>

- [`.devcontainer/config/feature_config/automated_configuration_processes/supported_features.tsv`](automated_configuration_processes/supported_features.tsv)
- [`.devcontainer/config/feature_config/feature_config.yaml`](feature_config.yaml)
- [`.devcontainer/config/feature_config/feature_config.override.example.yaml`](feature_config.override.example.yaml)
- [`.devcontainer/config/feature_config/automated_configuration_processes/write-compose-features`](automated_configuration_processes/write-compose-features)
- [`.devcontainer/Dockerfile`](../../Dockerfile)
- [`.devcontainer/scripts/shell/initializeCommand.sh`](../../scripts/shell/initializeCommand.sh)
- [`README.md`](../../../README.md)
- [`.devcontainer/.directory_information.md`](../../.directory_information.md)
- [`.devcontainer/config/agents/packages/agent_profiles/attributes/tools/available_tools/devcontainer_available_tools.md`](../agents/packages/agent_profiles/attributes/tools/available_tools/devcontainer_available_tools.md)
- [`.devcontainer/config/agents/packages/agent_profiles/default_super_projects_agent/agents.md`](../agents/packages/agent_profiles/default_super_projects_agent/agents.md)
- [`.devcontainer/config/agents/packages/agent_profiles/meta_development_super_projects_agent/agents.md`](../agents/packages/agent_profiles/meta_development_super_projects_agent/agents.md)

</details>

### `codex_cli`

Installs the OpenAI Codex CLI (`@openai/codex`) with a persisted state volume.

| Feature key | Build argument | Approx. size | Purpose | Auto-enables |
|---|---|---|---|---|
| `codex_cli` | `INSTALL_CODEX_CLI` | ~410 MB | AI CLI | `nodejs` |

<details>
<summary>Environment effects</summary>

- Runs the `codex-cli` builder stage to install `@openai/codex` into `/home/developer/.npm-global/`.
- Keeps `super-projects-codex.desktop` when `desktop_gui` is `true`.
- Declares and dual-mounts `codex-state` (`~/.codex`, shared with `chatgpt_desktop` and enabled IDEs) and `.devcontainer/persist/codex`, and creates `.devcontainer/persist/codex` during host init.
- Automatically enables `nodejs`; switches the Dockerfile build target to `devcontainer`.

</details>

<details>
<summary>Files referencing <code>codex_cli</code> (11)</summary>

- [`.devcontainer/config/feature_config/automated_configuration_processes/supported_features.tsv`](automated_configuration_processes/supported_features.tsv)
- [`.devcontainer/config/feature_config/feature_config.yaml`](feature_config.yaml)
- [`.devcontainer/config/feature_config/feature_config.override.example.yaml`](feature_config.override.example.yaml)
- [`.devcontainer/config/feature_config/automated_configuration_processes/write-compose-features`](automated_configuration_processes/write-compose-features)
- [`.devcontainer/Dockerfile`](../../Dockerfile)
- [`.devcontainer/scripts/shell/initializeCommand.sh`](../../scripts/shell/initializeCommand.sh)
- [`README.md`](../../../README.md)
- [`.devcontainer/.directory_information.md`](../../.directory_information.md)
- [`.devcontainer/config/agents/packages/agent_profiles/attributes/tools/available_tools/devcontainer_available_tools.md`](../agents/packages/agent_profiles/attributes/tools/available_tools/devcontainer_available_tools.md)
- [`.devcontainer/config/agents/packages/agent_profiles/default_super_projects_agent/agents.md`](../agents/packages/agent_profiles/default_super_projects_agent/agents.md)
- [`.devcontainer/config/agents/packages/agent_profiles/meta_development_super_projects_agent/agents.md`](../agents/packages/agent_profiles/meta_development_super_projects_agent/agents.md)

</details>

### `grok_build_cli`

Installs the unified Grok Build CLI (`grok`, with `agent` and `cursor-agent` compatibility symlinks) from the official unified installer (`https://x.ai/cli/unified/install.sh`) with persisted login and session volumes.

| Feature key | Build argument | Approx. size | Purpose | Auto-enables |
|---|---|---|---|---|
| `grok_build_cli` | `INSTALL_GROK_BUILD_CLI` | ~330 MB | AI CLI | — |

<details>
<summary>Environment effects</summary>

- Runs the `grok-build-cli` native installer stage (`https://x.ai/cli/unified/install.sh`) into `/home/developer/.local/share/grok-build-cli/` and links `grok`, `agent`, `cursor-agent`, `agent-host`, and `gork` in `/home/developer/.local/bin/`.
- Installs `/usr/local/bin/print-grok-build-worker-hint` (invoked by `super-projects-startup` and `devcontainer.json` `postStartCommand`).
- Keeps `super-projects-grok-build.desktop` (with `grok-build.svg`) when `desktop_gui` is `true`.
- Declares and dual-mounts `grok-data` (`~/.grok`, `.devcontainer/persist/grok`), plus `cursor-data` (`~/.cursor`) and `cursor-config-state` (`~/.config/cursor`, shared with `cursor` and `cursor_remote`), and creates the matching `.devcontainer/persist/` directories during host init. On startup, `super-projects-startup` seeds `~/.grok/config.toml` from `/home/developer/.local/share/grok-build-cli/config.toml` if missing so `grok update` stays on the official `unified` channel.
- Switches the Dockerfile build target from `minimal` to `devcontainer`.

</details>

<details>
<summary>Files referencing <code>grok_build_cli</code> (15)</summary>

- [`.devcontainer/config/feature_config/automated_configuration_processes/supported_features.tsv`](automated_configuration_processes/supported_features.tsv)
- [`.devcontainer/config/feature_config/feature_config.yaml`](feature_config.yaml)
- [`.devcontainer/config/feature_config/feature_config.override.example.yaml`](feature_config.override.example.yaml)
- [`.devcontainer/config/feature_config/automated_configuration_processes/write-compose-features`](automated_configuration_processes/write-compose-features)
- [`.devcontainer/Dockerfile`](../../Dockerfile)
- [`.devcontainer/devcontainer.json`](../../devcontainer.json)
- [`.devcontainer/scripts/shell/initializeCommand.sh`](../../scripts/shell/initializeCommand.sh)
- [`.devcontainer/scripts/dockerfile/super-projects-startup`](../../scripts/dockerfile/super-projects-startup)
- [`.devcontainer/tools/agent-config-sync/src/user_install.rs`](../../tools/agent-config-sync/src/user_install.rs)
- [`README.md`](../../../README.md)
- [`.devcontainer/.directory_information.md`](../../.directory_information.md)
- [`.devcontainer/scripts/dockerfile/.directory_information.md`](../../scripts/dockerfile/.directory_information.md)
- [`.devcontainer/config/agents/packages/agent_profiles/attributes/tools/available_tools/devcontainer_available_tools.md`](../agents/packages/agent_profiles/attributes/tools/available_tools/devcontainer_available_tools.md)
- [`.devcontainer/config/agents/packages/agent_profiles/default_super_projects_agent/agents.md`](../agents/packages/agent_profiles/default_super_projects_agent/agents.md)
- [`.devcontainer/config/agents/packages/agent_profiles/meta_development_super_projects_agent/agents.md`](../agents/packages/agent_profiles/meta_development_super_projects_agent/agents.md)

</details>

### `claude_cli`

Installs the Claude Code CLI (`claude`, stable channel) with a persisted config volume.

| Feature key | Build argument | Approx. size | Purpose | Auto-enables |
|---|---|---|---|---|
| `claude_cli` | `INSTALL_CLAUDE_CLI` | ~402 MB | AI CLI | — |

<details>
<summary>Environment effects</summary>

- Runs the `claude-cli` native installer stage (stable channel) into `/home/developer/.local/`.
- Keeps `super-projects-claude.desktop` when `desktop_gui` is `true`.
- Declares and dual-mounts `claude-code-state` (`~/.claude`, `CLAUDE_CONFIG_DIR`, shared with `claude_desktop`) and `.devcontainer/persist/claude-code`, and creates `.devcontainer/persist/claude-code` during host init.
- Switches the Dockerfile build target from `minimal` to `devcontainer`.

</details>

<details>
<summary>Files referencing <code>claude_cli</code> (11)</summary>

- [`.devcontainer/config/feature_config/automated_configuration_processes/supported_features.tsv`](automated_configuration_processes/supported_features.tsv)
- [`.devcontainer/config/feature_config/feature_config.yaml`](feature_config.yaml)
- [`.devcontainer/config/feature_config/feature_config.override.example.yaml`](feature_config.override.example.yaml)
- [`.devcontainer/config/feature_config/automated_configuration_processes/write-compose-features`](automated_configuration_processes/write-compose-features)
- [`.devcontainer/Dockerfile`](../../Dockerfile)
- [`.devcontainer/scripts/shell/initializeCommand.sh`](../../scripts/shell/initializeCommand.sh)
- [`README.md`](../../../README.md)
- [`.devcontainer/.directory_information.md`](../../.directory_information.md)
- [`.devcontainer/config/agents/packages/agent_profiles/attributes/tools/available_tools/devcontainer_available_tools.md`](../agents/packages/agent_profiles/attributes/tools/available_tools/devcontainer_available_tools.md)
- [`.devcontainer/config/agents/packages/agent_profiles/default_super_projects_agent/agents.md`](../agents/packages/agent_profiles/default_super_projects_agent/agents.md)
- [`.devcontainer/config/agents/packages/agent_profiles/meta_development_super_projects_agent/agents.md`](../agents/packages/agent_profiles/meta_development_super_projects_agent/agents.md)

</details>

### `chatgpt_desktop`

Installs the ChatGPT Linux desktop app inside VNC with a persisted profile volume.

| Feature key | Build argument | Approx. size | Purpose | Auto-enables |
|---|---|---|---|---|
| `chatgpt_desktop` | `INSTALL_CHATGPT` | ~400 MB | AI Desktop App | `desktop_gui` |

<details>
<summary>Environment effects</summary>

- Runs the `chatgpt-desktop-download` stage to install `chatgpt_<arch>.deb` and rewrites `chatgpt.desktop` with `--disable-gpu` onto `~/Desktop`.
- Declares and dual-mounts `chatgpt-state` (`~/.config/Codex`) and shared `codex-state` (`~/.codex`), and creates matching `.devcontainer/persist/` directories during host init.
- Also accepts the `INSTALL_CHATGPT_DESKTOP` environment variable override alias.
- Automatically enables `desktop_gui`; switches the Dockerfile build target to `devcontainer`.

</details>

<details>
<summary>Files referencing <code>chatgpt_desktop</code> (12)</summary>

- [`.devcontainer/config/feature_config/automated_configuration_processes/supported_features.tsv`](automated_configuration_processes/supported_features.tsv)
- [`.devcontainer/config/feature_config/feature_config.yaml`](feature_config.yaml)
- [`.devcontainer/config/feature_config/feature_config.override.example.yaml`](feature_config.override.example.yaml)
- [`.devcontainer/config/feature_config/automated_configuration_processes/write-compose-features`](automated_configuration_processes/write-compose-features)
- [`.devcontainer/Dockerfile`](../../Dockerfile)
- [`.devcontainer/scripts/shell/initializeCommand.sh`](../../scripts/shell/initializeCommand.sh)
- [`.devcontainer/scripts/dockerfile/report-desktop-launcher-errors`](../../scripts/dockerfile/report-desktop-launcher-errors)
- [`README.md`](../../../README.md)
- [`.devcontainer/.directory_information.md`](../../.directory_information.md)
- [`.devcontainer/config/agents/packages/agent_profiles/attributes/tools/available_tools/devcontainer_available_tools.md`](../agents/packages/agent_profiles/attributes/tools/available_tools/devcontainer_available_tools.md)
- [`.devcontainer/config/agents/packages/agent_profiles/default_super_projects_agent/agents.md`](../agents/packages/agent_profiles/default_super_projects_agent/agents.md)
- [`.devcontainer/config/agents/packages/agent_profiles/meta_development_super_projects_agent/agents.md`](../agents/packages/agent_profiles/meta_development_super_projects_agent/agents.md)

</details>

### `claude_desktop`

Installs the Claude Desktop Linux app inside VNC with a persisted profile volume.

| Feature key | Build argument | Approx. size | Purpose | Auto-enables |
|---|---|---|---|---|
| `claude_desktop` | `INSTALL_CLAUDE_DESKTOP` | ~300 MB | AI Desktop App | `desktop_gui` |

<details>
<summary>Environment effects</summary>

- Runs the `claude-desktop-package` stage to install `claude-desktop` plus its APT repo/keyring, and rewrites `com.anthropic.Claude.desktop` with `--disable-gpu` onto `~/Desktop`.
- Declares and dual-mounts `claude-desktop-state` (`~/.config/Claude`) and shared `claude-code-state` (`~/.claude`), and creates matching `.devcontainer/persist/` directories during host init.
- Automatically enables `desktop_gui`; switches the Dockerfile build target to `devcontainer`.

</details>

<details>
<summary>Files referencing <code>claude_desktop</code> (12)</summary>

- [`.devcontainer/config/feature_config/automated_configuration_processes/supported_features.tsv`](automated_configuration_processes/supported_features.tsv)
- [`.devcontainer/config/feature_config/feature_config.yaml`](feature_config.yaml)
- [`.devcontainer/config/feature_config/feature_config.override.example.yaml`](feature_config.override.example.yaml)
- [`.devcontainer/config/feature_config/automated_configuration_processes/write-compose-features`](automated_configuration_processes/write-compose-features)
- [`.devcontainer/Dockerfile`](../../Dockerfile)
- [`.devcontainer/scripts/shell/initializeCommand.sh`](../../scripts/shell/initializeCommand.sh)
- [`.devcontainer/scripts/dockerfile/report-desktop-launcher-errors`](../../scripts/dockerfile/report-desktop-launcher-errors)
- [`README.md`](../../../README.md)
- [`.devcontainer/.directory_information.md`](../../.directory_information.md)
- [`.devcontainer/config/agents/packages/agent_profiles/attributes/tools/available_tools/devcontainer_available_tools.md`](../agents/packages/agent_profiles/attributes/tools/available_tools/devcontainer_available_tools.md)
- [`.devcontainer/config/agents/packages/agent_profiles/default_super_projects_agent/agents.md`](../agents/packages/agent_profiles/default_super_projects_agent/agents.md)
- [`.devcontainer/config/agents/packages/agent_profiles/meta_development_super_projects_agent/agents.md`](../agents/packages/agent_profiles/meta_development_super_projects_agent/agents.md)

</details>

---

## Agent workspace initialization, T3 Code, and Harness² (`0.3.0`)

`feature_config.yaml` exposes a single `use_agents_package` flag for user-global agent package installation and the `agent-config-sync` CLI. Target selection lives in [`.devcontainer/config/agents/target_package.config.yaml`](../agents/target_package.config.yaml) (with gitignored `target_package.config.override.yaml`), while root `AGENTS.md` and standard workspace provider paths stay tracked directly in Git.

| Feature key | Build arg / Source | Default | Auto-enables | Notes |
|---|---|---|---|---|
| `agent_chat_sync` | `INSTALL_AGENT_CHAT_SYNC` (compiled from `.devcontainer/tools/agent-chat-sync/`) | `true` | — | Compiled Rust `/usr/local/bin/agent-chat-sync` installed into `devcontainer` (bundled SQLite, zero Python or coding-tool dependencies; hub DB in `agent-chat-sync-data` at `~/.local/share/agent-chat-sync/sync.sqlite`). Synchronizes installed local agents (Claude Code, Codex, Grok Build CLI, Cursor, Antigravity, Gemini CLI, optional T3 Code) once on container startup when `auto_sync: true` (never on IDE attach). Config and sync matrix live in [`../agent-chat-sync/`](../agent-chat-sync/.directory_information.md); tool details in [`../../tools/agent-chat-sync/`](../../tools/agent-chat-sync/.directory_information.md). |
| `t3_code` | `INSTALL_T3_CODE` (`0.1.17`, pinned SHA-256 verified) | `true` | `curl`, `cloudflared`, `agent_chat_sync` | T3 Code CLI/server control plane (`~/.t3` persisted in `t3-data`). T3 Connect depends on `cloudflared` (automatically enabled), and `t3_code` also auto-enables `agent_chat_sync`. Runtime settings, host port (`127.0.0.1:3773:3773` default), startup command, T3 Connect hint/auto-enrollment, and `NODE_EXTRA_CA_CERTS` live in [`../t3-code/t3-code.config.yaml`](../t3-code/t3-code.config.yaml). |
| `auto_start_t3_code` | — | `true` | `t3_code` | Runs `T3CODE_START_COMMAND` from `../t3-code/t3-code.config.yaml` (default `t3 serve --host 0.0.0.0 --port 3773`) in the background on container boot. Because `false` flags are non-opt-in rather than explicit opt-outs, turning off T3 Code requires setting both `auto_start_t3_code: false` and `t3_code: false`. |
| `t3_code_desktop` | `INSTALL_T3_CODE_DESKTOP` (`0.1.17`, SHA-512 verified) | `false` | `desktop_gui`, `t3_code` | Installs T3 Code Linux desktop `.deb` app (`t3code.desktop`, `~/.config/t3code-v2` persisted in `t3-desktop-state`; launches with `env -u T3CODE_PORT -u T3CODE_HOST T3CODE_HOME=/home/developer/.config/t3code-v2/t3-home` so it persists inside the same volume without colliding with `auto_start_t3_code`). |
| `caddy` | None (runtime-only, `caddy:2.10.2-alpine`) | `false` | — | Opt-in Caddy HTTPS reverse-proxy sidecar (`network_mode: service:devcontainer`) configured in [`../caddy/`](../caddy/.directory_information.md). Defaults to proxying T3 Code on HTTPS port `3774` → `127.0.0.1:3773` and exports only the public root CA to `.devcontainer/persist/caddy/root.crt`. |
| `harness2` | `INSTALL_HARNESS2` (pinned commit SHA) | `false` | `python`, `git`, `curl`, `nodejs`, `poppler_utils`, `docker_cli`, `google_cloud_cli` | Editable install (`-e "/opt/harness2/src[render,bridge]"`) of Google Research Harness² CLI (`harness2`, `harness2-demo`, `harness2-setup`, `harness2-check`, `harness2-judge`, `harness2-report`, `harness2-bridge`) + pinned `uv`, `unzip`, and `pandoc`. Owned by `developer` with persisted `harness2-dependencies` (`/opt/harness2/src/dependencies`) and `harness2-runs` (`/opt/harness2/src/runs`) named volumes. |
| `use_agents_package` | `INSTALL_USE_AGENTS_PACKAGE` (compiled from `.devcontainer/tools/agent-config-sync/`) | `true` | package `requires:` | Builds `/usr/local/bin/agent-config-sync` (zero Python dependency), mounts enabled provider user-global volumes + `agent-config-sync-data` (`~/.local/share/agent-config-sync`) into `devcontainer-init`, and installs active packages strictly into user-global provider directories without touching Git-tracked workspace files (`AGENTS.md`, `.agents/`, `.claude/`, `.codex/`, `.cursor/`, `.gemini/`, `.grok/`, `.mcp.json`, `.vscode/mcp.json`). Supports `inspect`, `diff`, `sync`, `localize`, and `promote` mid-session. |

### Built-in packages (selected via `target_package.config.yaml`, not `feature_config.yaml`)

| Category | Package | Default | Auto-enables | Notes |
|---|---|---|---|---|
| `agent_profiles/` | `default_super_projects_agent` | Reference (matches tracked `AGENTS.md`) | — | Reference default profile template. |
| `agent_profiles/` | `meta_development_super_projects_agent` | Opt-in | — | Meta-development user-global profile template. |
| `custom_packages/` | `super_projects_default` | Active (`target_package:`) | 7 packages below | Composite default package inheriting `pstack`, `build_customized_agent_profile_from_attributes`, `manage_agent_configs`, `sync_agent_chats`, `modern_web_guidance`, `chrome_extensions_guidance`, and `chrome_devtools_web_mcp`. |
| `custom_packages/` | `super_projects_meta_development` | Opt-in | `super_projects_default`, `meta_development_super_projects_agent` | Inherits `super_projects_default` and `meta_development_super_projects_agent`. |
| `custom_packages/` | `pstack` | Via default | `skills/pstack`, `agents/pstack` | Bundle inheriting both split `pstack` packages (shares one cached/staged archive). |
| `skills/` | `build_customized_agent_profile_from_attributes` | Via default | — | On-demand skill (root `SKILL.md`) for interactively crafting `/workspaces/AGENTS.md` from `packages/agent_profiles/attributes/`. |
| `skills/` | `manage_agent_configs` | Via default | — | On-demand skill (root `SKILL.md`) driving `agent-config-sync` for `inspect`, `diff`, selective cross-provider `sync`, `localize` (make `/learn` edits local-only), and `promote`. |
| `skills/` | `sync_agent_chats` | Via default | `agent_chat_sync` | On-demand skill (root `SKILL.md`) driving `agent-chat-sync` for standalone same-family and cross-product chat sync (Claude Code, Codex, Grok Build CLI, Cursor IDE/Desktop/SDK/CLI/ACP, Antigravity IDE/CLI, Gemini CLI, and optional T3 Code) using `.devcontainer/config/agent-chat-sync/sync-targets.yaml`, plus cross-provider transcript lookup/handoff. |
| `skills/` | `pstack` | Via `pstack` | — | Pinned `cursor/plugins` SHA: 60 on-demand engineering skills (`pstack-*`). |
| `skills/` | `modern_web_guidance` | Via default | `nodejs` | Pinned SHA + npm `1.0.5`: on-demand `modern-web-guidance` skill + pinned global CLI. |
| `skills/` | `chrome_extensions_guidance` | Via default | — | Pinned SHA: on-demand Manifest V3 `chrome-extensions-guidance-chrome-extensions` skill. |
| `agents/` | `pstack` | Via `pstack` | — | Pinned `cursor/plugins` SHA: 2 subagents (`pstack-poteto-agent`, `pstack-comment-sicko`). |
| `mcps/` | `chrome_devtools_web_mcp` | Via default | `chrome`, `mise` | Safe browsing Chrome DevTools MCP server (`autoload: true`). |
| `mcps/` | `chrome_devtools_dev_mcp` | Opt-in | `chrome`, `mise` | Experimental insecure dev Chrome DevTools MCP server (`autoload: false`). |
| `mcps/` | `chrome_devtools_pwa_mcp` | Opt-in | `chrome`, `mise` | Separate pipe-launched Chrome DevTools MCP server for PWAs (`autoload: false`). |
| `mcps/` | `chrome_devtools_mcp` | Opt-in | all 3 above | Bundle inheriting web, dev, and pwa Chrome DevTools MCP servers. |
| `mcps/` | `figma_mcp` | Opt-in | — | Remote Streamable HTTP Figma MCP server (`autoload: true` when enabled). |
