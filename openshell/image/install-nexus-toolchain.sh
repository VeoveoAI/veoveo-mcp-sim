#!/bin/sh
set -eu

cargo install --locked --jobs 4 cargo-gpu@0.10.0
rustup toolchain install nightly-2026-07-03 --profile minimal \
    --component clippy,rust-src,rustc-dev,llvm-tools

checkout=$(mktemp -d)
trap 'rm -rf "$checkout"' EXIT
git init -q "$checkout"
git -C "$checkout" fetch --depth 1 https://github.com/VeoveoAI/nexus \
    050715e927a9eda0dcde57d5f85582d05bf38a37
git -C "$checkout" checkout -q --detach FETCH_HEAD
CARGO_BUILD_JOBS=4 cargo gpu install \
    --auto-install-rust-toolchain \
    --shader-crate "$checkout/crates/nexus_rbd_shaders3d" \
    --spirv-builder-version 0.10.0
