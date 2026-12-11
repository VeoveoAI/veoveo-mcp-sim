#!/bin/sh
# Build the shared Bevy browser viewer from the locked checkout.
set -eu
target_dir=${CARGO_TARGET_DIR:-target}
cargo build --locked --no-default-features --features browser-physics --profile wasm-release \
    --target wasm32-unknown-unknown --bin nexus-replay-web
mkdir -p "$target_dir/replay"
wasm-bindgen --target web --no-typescript --remove-name-section --remove-producers-section \
    --out-dir "$target_dir/replay" --out-name nexus_replay \
    "$target_dir/wasm32-unknown-unknown/wasm-release/nexus-replay-web.wasm"
gzip --best --keep --force "$target_dir/replay/nexus_replay.js" "$target_dir/replay/nexus_replay_bg.wasm"
