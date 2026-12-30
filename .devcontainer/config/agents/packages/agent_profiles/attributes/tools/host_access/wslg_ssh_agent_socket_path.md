# Domain context — WSLg ssh-agent socket path

When **WSLg** sets `XDG_RUNTIME_DIR` under `/mnt/wslg/` (often `/mnt/wslg/runtime-dir`), `write-compose-ssh-agent-socket` stores its managed agent socket at `$HOME/.cache/<project_name>-ssh-agent.sock` instead of `$XDG_RUNTIME_DIR/`, because the runtime-dir path can be occupied by a directory that prevents `ssh-agent` from binding a socket.

`<project_name>` comes from `.devcontainer/config/naming/compose.naming.override.yaml` when present, otherwise `.devcontainer/config/naming/compose.naming.yaml` (default `super_projects`).

If an already-unlocked agent is reused (desktop `SSH_AUTH_SOCK`, 1Password, or a prior session), `compose.ssh-agent-socket.yaml` records that agent's socket path directly instead of the managed path. To run Docker Compose from the host, always use `./not_devcontainer <command>` so `initializeCommand.sh` refreshes `compose.ssh-agent-socket.yaml` first.
