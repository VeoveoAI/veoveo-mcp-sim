# syntax=docker/dockerfile:1.27@sha256:4edf897a3ffa55b89f906fc8cc78afdb3f1834cc9c7083565e611a8a7d5fe99e
# Stages: check is the single gate before a push. The factory builds and serves the server from
# openshell/, never from this file.

FROM rust:1.100.0-trixie@sha256:223cc32ddca8f3ee90c436dbc94b6b5f052ea7f9653c5201e9612f08ad7d21b8 AS dev
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates clang cmake git pkg-config \
    && rm -rf /var/lib/apt/lists/* /var/log/apt /var/log/dpkg.log \
    && useradd --create-home --uid 1000 --shell /bin/bash sandbox \
    && mkdir -p /var/cache/veoveo \
    && chown -R sandbox:sandbox /var/cache/veoveo /usr/local/rustup /usr/local/cargo
ENV XDG_CACHE_HOME=/var/cache/veoveo
USER sandbox
COPY --chown=sandbox:sandbox openshell/image/install-nexus-toolchain.sh /tmp/install-nexus-toolchain.sh
RUN rustup component add clippy rustfmt \
    && rustup target add wasm32-unknown-unknown \
    && cargo install --locked --jobs 4 wasm-bindgen-cli@0.2.130 \
    && sh /tmp/install-nexus-toolchain.sh \
    && rm /tmp/install-nexus-toolchain.sh

FROM dev AS source
WORKDIR /home/sandbox/src
COPY --chown=sandbox:sandbox . .

FROM source AS check
# GPU tests and mission fixtures require their own platform or content and run separately.
RUN --mount=type=cache,id=veoveo-mcp-sim-cargo-registry,target=/usr/local/cargo/registry,uid=1000,sharing=locked \
    --mount=type=cache,id=veoveo-mcp-sim-cargo-git,target=/usr/local/cargo/git,uid=1000,sharing=locked \
    --mount=type=cache,id=veoveo-mcp-sim-target,target=/home/sandbox/src/target,uid=1000,sharing=locked \
    cargo fmt --all -- --check \
    && cargo clippy --locked --all-targets --all-features -- -D warnings \
    && cargo check --locked --no-default-features --features link-visuals --lib \
    && cargo test --locked --workspace --all-targets \
    && cargo test --locked --features server --all-targets \
    && cargo test --locked --no-default-features --features replay-viewer --lib --bin nexus-replay \
    && sh openshell/build-replay.sh
