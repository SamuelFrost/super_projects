# syntax=docker/dockerfile:1
# Standalone multi-stage Dockerfile that builds only the `agent-chat-sync` executable.
# Build context is `.devcontainer/tools/agent-chat-sync` so this directory can be split
# out or built independently with zero coding tools installed.
#
# Export the standalone binary locally with:
#   docker build --output type=local,dest=./out .devcontainer/tools/agent-chat-sync
#
# At runtime, `agent-chat-sync` runs inside the host or devcontainer environment and
# uses whichever coding tools are installed there; it never bundles any of them.
ARG RUST_VERSION=1.100.1

FROM rust:${RUST_VERSION}-slim-bookworm AS build
ARG TARGETARCH
WORKDIR /build/agent-chat-sync
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN --mount=type=cache,id=super-projects-cargo-registry,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,id=super-projects-cargo-git,target=/usr/local/cargo/git,sharing=locked \
    --mount=type=cache,id=super-projects-agent-chat-sync-target-${TARGETARCH},target=/build/agent-chat-sync/target,sharing=locked \
    cargo build --release --locked \
  && install -d -m 0755 /stage/usr/local/bin \
  && install -m 0755 /build/agent-chat-sync/target/release/agent-chat-sync /stage/usr/local/bin/agent-chat-sync \
  && /stage/usr/local/bin/agent-chat-sync --help >/dev/null

FROM scratch AS export
COPY --from=build /stage/usr/local/bin/agent-chat-sync /agent-chat-sync
