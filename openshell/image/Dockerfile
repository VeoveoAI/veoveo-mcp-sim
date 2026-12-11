# syntax=docker/dockerfile:1.27@sha256:4edf897a3ffa55b89f906fc8cc78afdb3f1834cc9c7083565e611a8a7d5fe99e
# This factory image supplies the toolchain. Startup builds the checked-out Sim branch.
FROM rust:1.100.0-trixie@sha256:223cc32ddca8f3ee90c436dbc94b6b5f052ea7f9653c5201e9612f08ad7d21b8
USER root
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates clang cmake git pkg-config tzdata \
        libvulkan1 libglvnd0 libgl1 libegl1 libglx0 libx11-6 libxext6 \
    && rm -rf /var/lib/apt/lists/* /var/log/apt /var/log/dpkg.log \
    && groupadd --gid 10001 sandbox \
    && useradd --create-home --uid 10001 --gid 10001 --shell /bin/bash sandbox \
    && mkdir -p /sandbox /usr/local/share/veoveo \
    && chown -R sandbox:sandbox /sandbox /usr/local/share/veoveo /usr/local/rustup /usr/local/cargo

# The factory's read-only /usr admits the compiler prepared in the image.
ENV XDG_CACHE_HOME=/usr/local/share/veoveo \
    NVIDIA_VISIBLE_DEVICES=all NVIDIA_DRIVER_CAPABILITIES=all
USER sandbox
COPY --chown=sandbox:sandbox install-nexus-toolchain.sh /tmp/install-nexus-toolchain.sh
RUN rustup component add --toolchain 1.100.0 clippy rustfmt \
    && rustup target add --toolchain 1.100.0 wasm32-unknown-unknown \
    && cargo install --locked --jobs 4 wasm-bindgen-cli@0.2.130 \
    && sh /tmp/install-nexus-toolchain.sh \
    && rm /tmp/install-nexus-toolchain.sh

ENV CARGO_HOME=/sandbox/.cargo CARGO_NET_GIT_FETCH_WITH_CLI=true
WORKDIR /sandbox
