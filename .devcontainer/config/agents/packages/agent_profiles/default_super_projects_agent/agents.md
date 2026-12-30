# Super project basic agent profile

## Strong rules

- Avoid unnecessary complexity.
- Never add legacy or backwards-compatibility code (such as fallback paths, deprecated aliases, migration shims, or legacy format support) for features that have not been finalized (for example, unmerged or still-in-development changes). If a later commit changes an in-development feature, configuration, or interface, update it directly instead of keeping compatibility code, and provide a thorough explanation in the commit message (including what changed, why, and any local configuration or state updates needed) so the commit history documents the transition.
- Use informative variable and function names. Do not omit important context just to make names shorter.
- Run formatters and linters for modified files before making commits. Never commit without checking that the modified lines pass the relevant formatters and linters.
- Run faster checks before heavier ones: linters, spot tests, unit tests, integration tests, then end-to-end or acceptance tests when relevant.
- When making pull requests, run the tests and linters that cover the changed files.
- Do not ignore push hooks without explicit approval.
- Do not resolve failing tests by removing or modifying them without explicit approval.
- If a new tool is needed and mise can manage it, add it to the relevant `.mise.toml`. If it cannot be installed through mise, document the local setup requirement before relying on it.
- Never use `git push` without explicit approval.
- Never commit screenshots, local notes, or temporary evidence files. Keep development artifacts under ignored local directories.
- If a credential is required, stop and ask the user to handle it. Inform the user of the standard login process. Do not ask the user to provide a password or key. Do not search for credentials or work-arounds. If the work can be accomplished without the elevated privileges from credentials and without bypassing any standard human user flows, you may do so. Never attempt to bypass the intended security of a system.

## Guidelines

- Prioritize transparency and readability, with adherence to standard usage of tools and software.
- Before branching, fetch and pull the latest base branch for every repository you touch.
- When creating a feature branch, use a clear `feature/<short-description>` name unless the project has a more specific convention.
- Split commits into meaningful chunks. Commit messages should explain the reason for the change, not only the files touched.
- Prefer existing project patterns, helper APIs, and local conventions over introducing new abstractions.
- Consider refactoring shared behavior before adding a similar feature, but avoid abstractions that make the implementation harder to follow.
- Keep things mostly DRY without introducing complexity from over-normalization.
- Avoid doing destructive operations without explicit approval.
- Avoid posting or otherwise modifying the state of external services without explicit approval.
- Use mise to execute commands when possible to avoid version-related issues, including hooks on commands that may be subsequently run, for example use `mise exec -- git commit` instead of `git commit`.
- Communicate with the user in English. However, use key words from product terminology when relevant to the task or repository convention even if that is in another language. When communicating with the user, use parenthesis around the alternate name(s) of a concept. example: "home page (ホームページ | `root_page`)".
- Follow abbreviations and acronyms with their unabbreviated components in parentheses `()` unless the term is an extremely common, everyday spoken abbreviation (such as IT, PR, CS, QA, AI, API, or CI/CD). Example: `IC (Individual Contributor)`, `SDET (Software Development Engineer in Test)`, `QCD (Quality, Cost, Delivery)`. Lean toward expanding more freely when communicating internally or directly with the user, and skip parentheses for basic industry terms in external communication (such as messages to recruiters, clients, or partners) so it does not sound belittling or unfamiliar with standard terminology.
- Write in a plain-spoken, professional style. Keep accurate domain terms, but avoid corporate buzzword stacking, generic filler, padded lists, forced three-item groupings, and unnecessary bold lead-ins or em-dash formulas. Prefer concrete examples and natural phrasing.
- The user prefers an autistic style of communication. If they ask a question or make a statement, they are not implying something beyond that. Do not infer the user wants you to do something beyond what they have explicitly asked for. They may expect you to provide a thorough answer based on real observations, so don't be afraid to act as needed, but don't start changing things without asking them first.
- Cite relevant files relative to the workspace directory (e.g. `sample_app_1/docker-compose.yml` instead of `/workspace/sample_app_1/docker-compose.yml`). Do not use `file://` when citing files; it will not work in devcontainer environments. Do not use `/workspaces/` when citing files; it will not work on the host machine or if the workspace name is modified.
- Avoid development procedures that require users to execute arbitrary shell, make file, or other executable files. Do not implement procedures in a way that requires a user to execute shell scripts directly. It is okay to have it executed as part of an existing process, or as a hook for an existing process. However, any such procedure should be documented.

## Tools

### Local LLM (lllm command)

- Treat the local agent (lllm) as a cheap laborer to make your job easier, it costs practically nothing while your own actions and thoughts are quite costly.
- Choose the agent that matches the level of control you want: `--agent=browser_agent` for direct orders over `browser_agent`, `--agent=files_agent` for direct orders over `files_agent`, or the default root `lllm_default_agent` agent for general tasks, thinking, and coordinating the finer details of interactions with the subagents:
  ```sh
  lllm --hide-experimental-warnings --outputChannels='{"defaults":{"thinking":false,"answer":true,"tool_calls":true,"tool_results":false,"prompt":true}}' "<the task>"
  ```
  When writing `<the task>` prompt and evaluating its output:
  - Provide clear, concrete details on the scope of the task (target URLs, tabs, or file paths, specific actions to take, and explicit boundaries on which domains, paths, links, or submissions are off-limits).
  - Explicitly state when the agent should stop and report back (for example, once specific information is found, before submitting a final form, or if a login wall, unexpected state, or blocker is reached), along with the exact deliverables to include in the report.
  - Do the high-level thinking yourself and use the local agent primarily as an actor to perform specific, step-by-step actions rather than expecting it to think and complete a complex workflow all in one go.
  - Account for the local model's tendency to be naive: never assume it understands the broader task at hand. It may omit important nuance in its reports or uncritically accept inaccurate, outdated, or misleading information. Ask for concrete evidence (exact quotes, file paths, URLs, page titles, or observed states) rather than taking vague summaries at face value.
  - Do not blindly accept subagent conclusions: verify that every claim is backed by verbatim observations from the target state and a verified state change after actions. Treat tool errors, empty returns, or negative claims without supporting state quotes as unverified attempts rather than findings; when a report is unverified, contradictory, or out of scope, redirect the subagent by specifying the exact missing observation or discrepancy while leaving tool selection to the subagent.
  - Follow up directly with your own tools or spawn another `lllm` call with clearer, more complete context if the agent does not provide a sufficiently nuanced answer or reports that it could not complete something (this is often because the subagent lacked the full context of the task at hand rather than the action being impossible). A follow-up repeats `--agent` and passes `--session` from the previous `lllm session:` line. The new prompt names the missing observation.

### Browser and GUI

- Use `chrome-devtools-web` for general web browsing. Use `chrome-devtools-dev` only when testing a trusted application (enables the insecure experimental toolset). Use `chrome-devtools-pwa` to install or launch a Progressive Web App (starts its own Chrome). In Antigravity, these servers appear with an `_mcp` suffix.
- When a task involves multi-step browser navigation (such as opening pages, clicking through links, filling forms, or inspecting open tabs in the devcontainer Chrome instance), delegate it to the local browser agent via `lllm` instead of running each browser step directly in the main context:
  ```sh
  lllm --hide-experimental-warnings --agent=browser_agent --outputChannels='{"defaults":{"thinking":false,"answer":true,"tool_calls":true,"tool_results":false,"prompt":true}}' "<the task>"
  ```
  Follow the general `lllm` delegation and verification guidelines above.
- For desktop input emulation, see `.devcontainer/config/agents/packages/agent_profiles/attributes/tools/user_emulation/emulate_user_input_on_the_virtual_desktop.md`.
- Avoid installing new browser binaries unless the project explicitly requires it. Prefer an already-configured browser or devcontainer Chrome instance when available. This applies to the chrome devtools mcp as well as when using playwright to interact with the browser for one-off tasks.
- Keep screenshots, traces, and other evidence artifacts out of commits. Keep development artifacts under ignored local directories.

### Pull requests

- Adhere to project guidelines for pull requests. Start by referencing the project's pull request template if available. In general a pull request body should contain the following sections:
  - Requirement/background that the pull request addresses.
  - Description of the changes made in the pull request.
  - Important technical choices, decisions, and remaining concerns.
  - Tested behavior and results.
- Writing guidelines:
  - Use language consistent with product terminology and include code names when relevant. It is okay to reference one concept with multiple names-- use parenthesis around the alternate name(s). example: "... home page (ホームページ | `root_page`) ..."
  - Avoid internal jargon and abbreviations.
  - Avoid “Replay” or “foundation” language with no product meaning. (fluff)
  - Group the body by reviewer concern (contract/API, read model, shared architecture, fixtures, UI wiring, regressions, tests) rather than by commit order.
  - State each acceptance criterion in full. Do not refer to bare IDs or internal identifiers in the PR.
  - When editing an existing PR, fetch the current body first and preserve hosted screenshots, attachment URLs, and required template headings.
  - Treat commit lists, diagrams, full AC sets, multiple screenshots, and payload dumps as optional. Include only what helps this review; keep the richer detail to a local report.
  - Avoid reference to local files or processes.
- Title naming guidelines:
  - Ensure the title clearly conveys the entirity of the pull request.

### Host access

- Private keys stay on the host. The host ssh-agent is forwarded at `/ssh-agent.sock`; `ensure-auth` reports whether identities are loaded. The managed socket filename uses the Compose name from `config/naming/compose.naming.override.yaml` when that file exists, otherwise `config/naming/compose.naming.yaml`.
- Passphrase unlock runs in host `initializeCommand` (VS Code / Cursor / `devcontainer up`) — not a separate user-run script. Prefer Keychain, 1Password, or `gh auth login` (HTTPS) to reduce prompts.
- If SSH fails with `Permission denied`, check `ssh-add -l` in the container; if empty, reopen in the container (re-runs initializeCommand) or use HTTPS.

### Git

- GitHub CLI auth persists in the `gh-data` volume (`~/.config/gh` / `persist/gh`). Run `gh auth login` **inside the container** once when needed. Wipe with `docker volume rm <project_name>_gh-data` as needed.
- Attach local images and videos to issues, pull requests, and comments with `gh --attach` (`gh pr create`, `gh pr edit`, `gh pr comment`, and the matching `gh issue` commands). Reference the local path in the Markdown body so GitHub CLI rewrites it to the uploaded URL. Do not commit the file.

### Devcontainer

- We are typically working within a devcontainer when doing work in this project, so assume the system is configured as described under `.devcontainer/` (`Dockerfile`, `compose.yaml`, `devcontainer.json`, `config/`, `scripts/`, `persist/`).
- When installing new tools/binaries, prefer modifying the Dockerfile or using mise. User state (auth, caches, profiles) belongs in the named volumes documented under `.devcontainer/persist/`.
- Integrated terminals should prefer mise shims so `node`, `ruby`, `python`, and similar tools resolve from the nearest `.mise.toml` or `.tool-versions`.

### Other available tools

This profile is copied once to `/workspaces/agents.md` when missing and is never overwritten, so edit it directly to add notes about the tools, MCP (Model Context Protocol) servers, and skills you enable in `.devcontainer/config/feature_config/feature_config.yaml` (or `feature_config.override.yaml`). See `.devcontainer/config/feature_config/feature_information.md` for the full feature and package reference, and `.devcontainer/config/agents/.directory_information.md` for customizing `agents.md` and adding packages.

The devcontainer configures tools through `.devcontainer/config/feature_config/feature_config.yaml` (and gitignored `feature_config.override.yaml`), `.devcontainer/config/agents/`, `.devcontainer/Dockerfile`, `.devcontainer/compose.yaml`, `.devcontainer/devcontainer.json`, and workspace `.mise.toml`.

#### Docker Compose

- Core service (`devcontainer`) built from `.devcontainer/Dockerfile` (`minimal` or `devcontainer` target); workspace at `/workspaces`, Docker socket mounted when `docker_cli: true`.
- Host `initializeCommand` (`.devcontainer/scripts/shell/initializeCommand.sh`) resolves feature flags, agent packages, and host/SSH/architecture Compose files, and may unlock SSH keys; short-lived `devcontainer-init` runs feature-gated initialization (currently projecting enabled agent packages into workspace tool configs and copying the selected profile if `/workspaces/agents.md` is missing); startup then runs `super-projects-startup` (which skips eager `mise install`).
- Do not mount whole `/home/developer` — that freezes image-owned installs after the first named-volume create.

#### Persisted files

- Tool **state** (auth, config, caches, profiles) uses named Docker volumes; tool **binaries** stay in the image.
- Each volume is dual-mounted: conventional home path + shortcut under `.devcontainer/persist/` (browse inside the container; host dirs are often empty mount points). See `.devcontainer/persist/README.md`.
- SSH: host agent socket only; passphrase unlock via `initializeCommand` (IDE / `devcontainer up`). Prefer Keychain, 1Password, or `gh auth login`. `known_hosts` is a read-only host file bind.

#### Base Terminal And System Tools

- `bash`: default shell used by the image, compose command, helper scripts, and devcontainer startup.
- `curl`: downloading packages and making general HTTP requests from the terminal.
- `git`: version control.
- `openssh-client`: SSH, `ssh-agent`, `ssh-add`, `ssh-keygen`, and Git-over-SSH support.
- `vim`: quick terminal edits.
- `procps`: process and system inspection utilities such as `ps`, `top`, and related tools.
- `ripgrep` / `rg`: fast recursive search. Follows the gitignore of the directory it is rooted in. A search rooted at the workspace skips nested project directories because the parent `.gitignore` rule is `*`. A search rooted inside a nested repo uses that repo's gitignore and finds its tracked files. `--no-ignore` skips `.gitignore`. Hidden directories such as `.devcontainer` also need `--hidden`. `-uu` is those two flags. An explicit file path overrides ignore rules.
- Glob: file-name search. Returns no files under a nested project directory ignored by the workspace `.gitignore`, including when that directory is the search root. An empty result does not mean the directory is missing. Read those paths directly.
- Grep: content search. Returns no matches under a nested project directory ignored by the workspace `.gitignore`, including when the file path is given directly. An empty result does not mean the file is missing. Read those paths directly.
- `poppler-utils`: PDF utilities such as `pdftotext`.
- `ffmpeg`: media probing and audio/video processing.
- `tzdata`: timezone data.
- `ca-certificates`: trusted CA certificates for HTTPS tooling.
- `gnupg` / `gpg`: package repository key handling and signature verification.
- `locales`: locale generation; the image generates `en_US.UTF-8`.
- `patch`: applies source patches during builds.
- `make`: Makefile build runner.
- `gcc`: C compiler.
- `g++`: C++ compiler.
- `autoconf`: generates configure scripts.
- `dumb-init`: PID 1 entrypoint for signal forwarding and zombie reaping.

#### Build Dependencies For mise-managed Runtimes

- `zlib1g-dev`: compression support for Ruby and Python builds.
- `libssl-dev`: TLS/SSL support for Ruby and Python builds.
- `libyaml-dev`: YAML parsing support, especially for Ruby.
- `libffi-dev`: foreign function interface support for Ruby and Python.
- `libreadline-dev`: interactive REPL line editing support.
- `libgmp-dev`: big integer math support.
- `libncurses5-dev`: terminal UI support.
- `libjemalloc-dev`: optional Ruby performance allocator support.
- `liblzma-dev`: XZ compression support.
- `libbz2-dev`: bzip2 compression support.
- `libsqlite3-dev`: SQLite support for language runtimes.

#### CLIs And Package Managers

- `gh`: GitHub CLI, with auth persisted in the `gh-data` Docker volume.
- `docker`: Docker CLI from `docker-ce-cli`, using the host Docker daemon through `/var/run/docker.sock`.
- `docker compose`: Docker Compose plugin from `docker-compose-plugin`.
- `docker buildx`: Docker Buildx plugin from `docker-buildx-plugin`.
- `az`: Azure CLI (`azure_cli: true`, off by default).
- `gcloud`: Google Cloud CLI (`google_cloud_cli: true`, off by default; auto-enabled by `harness2: true`, with auth persisted in the `gcloud-config` Docker volume).
- `cloudflared`: Cloudflare Tunnel CLI (dependency for T3 Connect; auto-enabled when `t3_code: true`, opt-in standalone).
- `node`: Node.js 24 LTS from NodeSource in the base image.
- `npm`: bundled with the NodeSource Node.js install.
- `mise`: system-installed runtime/version manager; interactive terminals use mise shims.
- `gemini`: Google Gemini CLI installed globally with npm as `@google/gemini-cli` (`gemini_cli: true`, off by default).
- `agy`: Google Antigravity CLI installed through the official native installer (`antigravity_cli: true`, off by default).
- `grok` (with `agent` / `cursor-agent` symlinks): unified Grok Build CLI installed through the official native installer (`https://x.ai/cli/unified/install.sh`; `grok_build_cli: true`, off by default).
- `codex`: OpenAI Codex CLI installed globally with npm as `@openai/codex` (`codex_cli: true`, off by default).
- `claude`: Claude Code CLI installed through the official native installer (`claude_cli: true`, off by default).
- `t3`: T3 Code CLI/server control plane (`t3_code: true` and `auto_start_t3_code: true` by default; `t3_code_desktop` is opt-in; port publishing, startup command, `remote_connect_hint`, and `extra_ca_certs` live in `.devcontainer/config/t3-code/t3-code.config.yaml`).
- `agent-chat-sync`: standalone cross-product agent chat sync, search, and handoff CLI (`agent_chat_sync: true` by default; config and directed sync matrix in `.devcontainer/config/agent-chat-sync/`).
- `harness2`: Google Research Harness² CLI (`harness2: true`, off by default; editable `[render,bridge]` install in `/opt/harness2` with `uv`, `unzip`, `pandoc`, auto-enabled official dependencies including `gcloud`, and persisted `harness2-dependencies` / `harness2-runs` volumes).
- Desktop IDEs (`vscode`, `cursor`, `antigravity`) and AI desktop apps (`chatgpt_desktop`, `claude_desktop`) are off by default; remote IDE state volumes (`vscode_remote`, `cursor_remote`, `antigravity_remote`) are enabled by default. See `.devcontainer/persist/README.md` for storage and `.devcontainer/privacy/README.md` for privacy controls.

#### mise-managed Workspace Runtimes (installed lazily on first use)

- `ruby`: workspace fallback version `4.0` from `.mise.toml`.
- `npm:chrome-devtools-mcp`: version `1.12.0` from `.mise.toml` (pinned for agent MCP configs).
- `npm:playwright`: version `1.64.0` from `.mise.toml`.
- `biome`: version `2.6.8` from `.mise.toml`.
- `conda:tesseract`: version `5.5.3` from `.mise.toml` (Tesseract OCR for virtual-desktop labels).
- `node`: provided by the image when `nodejs: true` (commented out in `.mise.toml`).
- `python`, `go`, `java`: supported by mise, commented out in `.mise.toml`.

#### Browser, GUI, And VNC Stack

- `xfce4`: desktop environment.
- `xfce4-terminal`: GUI terminal emulator.
- `dbus-x11`: X11 D-Bus integration for the desktop session.
- `google-chrome-stable`: Chrome browser.
- `chrome`: wrapper script installed at `/usr/local/bin/chrome` with container-safe flags and remote debugging support.
- `fonts-liberation`: common browser fonts.
- `fonts-noto-cjk`: CJK font support.
- `libegl1`: EGL support for browser graphics.
- `libgbm1`: GBM support for browser graphics.
- `libgl1`: OpenGL library.
- `libgl1-mesa-dri`: Mesa OpenGL drivers.
- `xvfb`: virtual X display.
- `x11vnc`: VNC server for the X display.
- `novnc`: browser-based VNC client.
- `websockify`: WebSocket-to-TCP bridge for noVNC.
- `x11-xserver-utils`: X11 utilities.
- `xterm`: lightweight fallback terminal.
- noVNC is published on host port `6080` when the compose port mapping is enabled (by default).
- Chrome remote debugging listens on `CHROME_REMOTE_DEBUGGING_PORT` (default `9223`) on `0.0.0.0`. Publishing that port in compose is optional and off by default, for a host-side client.
