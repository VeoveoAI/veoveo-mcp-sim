# Ground delivery example

Build the independently authored vehicle with a Rust toolchain that has the
`wasm32-unknown-unknown` target.

```sh
rustc --edition 2024 --crate-type cdylib --target wasm32-unknown-unknown \
  -C opt-level=2 -C panic=abort -C strip=debuginfo ground_rover.rs -o ground_rover.wasm
```

Serve `delivery.rhai` and `ground_rover.wasm` at URLs readable by the caller.
`sim__inspect_vehicle` takes the module's `modelUrl`.
`sim__list_scenario_vehicles` takes the script's `scenarioUrl` and shows each
rover's selected properties before launch. `sim__run` takes the same
`scenarioUrl` as a native Task.

Both rovers have the same commanded cruise speed and route length. Each rover
gets a private model instance with a different traction gain. The run report
links the pose recording and its Axionomy database. It identifies each
delivery by rover, event and exact physics tick.
