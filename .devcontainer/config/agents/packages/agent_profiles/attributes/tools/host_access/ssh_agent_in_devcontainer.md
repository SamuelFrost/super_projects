# Domain context — SSH agent in the devcontainer

Private keys stay on the host. Before the container starts, `initializeCommand` runs `.devcontainer/scripts/shell/initializeCommand.sh` (VS Code, Cursor, and `devcontainer up`):

1. **`write-compose-ssh-agent-socket`** reads the Compose `name:` from `.devcontainer/config/naming/compose.naming.override.yaml` (or `compose.naming.yaml`), selects or starts a host agent, and writes `config/automated_configuration_processes/ssh_agent_socket/compose.ssh-agent-socket.yaml` with `HOST_SSH_AUTH_SOCK` and the `/ssh-agent.sock` bind. Inside a nested devcontainer, it reuses the outer container's `HOST_SSH_AUTH_SOCK`. On Docker Desktop for WSL2, it also pre-mounts the socket once so a fresh relay exists.

Compose forwards the host agent at `/ssh-agent.sock` and mounts `known_hosts` read-only. `ensure-auth` (inside the container) reports whether identities are loaded; it does not unlock keys.

If the agent is empty after start, reopen in the container (re-runs `initializeCommand`) or use `gh auth login` (HTTPS). To run Compose directly on the host, use `./not_devcontainer <command>`, which runs `initializeCommand.sh` and supplies all Compose files in `devcontainer.json` order.

On WSLg, the managed socket path uses `$HOME/.cache/<project_name>-ssh-agent.sock` — see [WSLg ssh-agent socket path](wslg_ssh_agent_socket_path.md). After a host or WSL reboot, `write-compose-ssh-agent-socket` unlinks any stale socket file at that path before running `ssh-agent -a` so initialization does not fail with `Address already in use`.

### Docker Desktop on WSL2 — stale bind-mount relays

After WSL or Docker Desktop restarts, starting an **existing** devcontainer can fail mounting `/ssh-agent.sock` (`docker-desktop-bind-mounts/.../no such file or directory`). `write-compose-ssh-agent-socket` runs a throwaway `docker run` bind-mounting the same host socket path so Docker Desktop recreates the relay. Native Docker Engine inside WSL skips this step.
