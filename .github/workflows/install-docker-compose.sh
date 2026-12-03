#!/bin/sh
# Install a Compose release that grants BuildKit access to a Dockerfile path
# outside the build context. The Dev Containers CLI writes that file under /tmp.
set -eu

compose_version=v5.8.1
case "$(uname -s)-$(uname -m)" in
linux-x86_64) asset=docker-compose-linux-x86_64 ;;
linux-aarch64 | linux-arm64) asset=docker-compose-linux-aarch64 ;;
Darwin-x86_64) asset=docker-compose-darwin-x86_64 ;;
Darwin-arm64) asset=docker-compose-darwin-aarch64 ;;
*)
  echo "unsupported runner: $(uname -s) $(uname -m)" >&2
  exit 1
  ;;
esac

plugin_dir=${DOCKER_CONFIG:-$HOME/.docker}/cli-plugins
mkdir -p "$plugin_dir"
curl -fsSL -o "$plugin_dir/docker-compose" \
  "https://github.com/docker/compose/releases/download/${compose_version}/${asset}"
chmod +x "$plugin_dir/docker-compose"
docker compose version
