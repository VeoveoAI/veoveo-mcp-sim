# Warehouse cart and cargo trailer

The independent Rust controller embeds the authored URDF and model descriptor.
The fixture has two driven wheels, a passive swivel caster and a two-wheel trailer.
The trailer articulates about a passive hitch. The model descriptor declares its fixed `cargo` link as the observation link, which supplies the measured delivery position.

```sh
rustc --edition 2024 --crate-type cdylib --target wasm32-unknown-unknown \
  -C opt-level=2 -C panic=abort -C strip=debuginfo warehouse_cart.rs -o warehouse_cart.wasm
```

Build and stage the same authored warehouse opening and shared definitions.

```sh
axionomy package build ../nexus-delivery/warehouse-economy warehouse.zip
cp ../nexus-delivery/{warehouse-world.rhai,warehouse-world.jsonld,physical-world.jsonld} .
```

Publish the scenario, Wasm, native package and shared sources together in an immutable caller-readable Lore revision.
`sim__inspect_vehicle` reports the admitted URDF parts and motor bindings
without invoking the guest. Give `sim__list_scenario_vehicles` or `sim__run`
the script URL to inspect or run that scenario.

For a local GPU regression, set `VEOVEO_ASSEMBLY_TEST_MODULE` to the built
guest and run this from the Sim repository. Optionally set
`VEOVEO_ASSEMBLY_TEST_RECORDING` to save real retained poses for a viewer probe.
Set `VEOVEO_ASSEMBLY_TURN_RECORDING` to retain the off-axis run as well. The
regression compares the same cart powered and idle, applies a fixed-tick
reroute and checks the passive hitch and independent cargo delivery pose.

```sh
cargo test --locked -p veoveo-mcp-sim --features server --lib \
  independently_published_cart_tows_and_delivers_the_measured_cargo_link \
  -- --ignored --nocapture
```
