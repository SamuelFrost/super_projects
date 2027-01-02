# syntax=docker/dockerfile:1
# Standalone multi-stage Dockerfile that builds only the `agent-config-sync` executable.
# Build context is `.devcontainer/tools/agent-config-sync` so this directory can be split
# out or built independently with zero coding tools or Python runtimes installed.
#
# Export the standalone binary locally with:
#   docker build --output type=local,dest=./out .devcontainer/tools/agent-config-sync
ARG RUST_VERSION=1.100.1

FROM rust:${RUST_VERSION}-slim-bookworm AS build
ARG TARGETARCH
WORKDIR /build/agent-config-sync
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN --mount=type=cache,id=super-projects-cargo-registry,target=/usr/local/cargo/registry,sharing=locked \
    --mount=type=cache,id=super-projects-cargo-git,target=/usr/local/cargo/git,sharing=locked \
    --mount=type=cache,id=super-projects-agent-config-sync-target-${TARGETARCH},target=/build/agent-config-sync/target,sharing=locked \
    cargo build --release --locked \
  && install -d -m 0755 /stage/usr/local/bin \
  && install -m 0755 /build/agent-config-sync/target/release/agent-config-sync /stage/usr/local/bin/agent-config-sync \
  && /stage/usr/local/bin/agent-config-sync --help >/dev/null

FROM scratch AS export
COPY --from=build /stage/usr/local/bin/agent-config-sync /agent-config-sync
