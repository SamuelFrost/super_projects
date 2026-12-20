# shellcheck shell=bash
# Prefer mise-managed runtimes over editor-injected binaries (Cursor ships node on PATH).
# Shims resolve the correct version from the nearest .tool-versions / .mise.toml on each cd.
if command -v mise >/dev/null 2>&1; then
  export PATH="${HOME}/.local/share/mise/shims:${PATH}"
  eval "$(mise activate bash)"
fi
