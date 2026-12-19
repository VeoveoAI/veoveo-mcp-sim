# Ground delivery example

Build the independently authored vehicle with a Rust toolchain that has the
`wasm32-unknown-unknown` target.

```sh
rustc --edition 2024 --crate-type cdylib --target wasm32-unknown-unknown \
  -C opt-level=2 -C panic=abort -C strip=debuginfo ground_rover.rs -o ground_rover.wasm
```

Build the required native opening with the pinned Axionomy CLI.

```sh
axionomy package build warehouse-economy warehouse.zip
```

Publish `delivery.rhai`, `warehouse-world.rhai`, `warehouse-world.jsonld`,
`physical-world.jsonld`, `warehouse.zip` and `ground_rover.wasm` together in
an immutable caller-readable Lore revision. Use its exact scenario URL.
`sim__inspect_vehicle` takes the module's `modelUrl`.
`sim__list_scenario_vehicles` takes the script's `scenarioUrl` and shows each
rover's selected properties before launch. `sim__run` takes the same
`scenarioUrl` as a native Task.

To publish the package's skill, keep `field-navigation/` beside the model and
mark the publishing Lore repository's `veoveo.sim.skills` metadata as `true`.
The caller needs access to that repository, including when a different
scenario repository links to it. Model inspection of a native Hub file returns the qualified skill URI. Use native
`skills/list` to discover the package, `skills/get` for its manifest and
`resources/read` for a manifest file. The publisher's grant is checked on
every request.

Both rovers have the same commanded cruise speed and route length. Each rover
gets a private model instance with a different traction gain. The run report
links the pose recording and its Axionomy database. It identifies each
delivery by rover, event and exact physics tick.

The [delivery knowledge bundle](knowledge/index.md) explains how a delivery's
native receipt establishes its origin and how forks inherit that event.
It includes OKF definitions, an Apache Ossie ontology and a logical mapping
for new and total delivery counts, with illustrative parent, child, grandchild
and rerun examples.

Download the pose recording from the run's Artifact outputs, then open it in
the local Bevy viewer from the workspace root.

```sh
cargo run --locked --no-default-features --features replay-viewer --bin nexus-replay -- /path/to/recording.json
```

Space starts or pauses playback. Arrow keys step one tick. Page Up and Page
Down seek one second. `D` jumps to the next observation, and Home and End
show the first or last sample.

To follow a live run, use the Hub Task handle returned by `sim__run` after
signing in with `veoveo-hub-sdk-cli login`. The viewer uses that stored sign-in.

```sh
cargo run --locked --no-default-features --features replay-viewer --bin nexus-replay -- \
  --task "$SIM_TASK" --hub "$VEOVEO_HUB" --profile local
```

During live follow, Space holds the displayed tick or returns to the latest
sample. The arrow and Page keys seek inside the current window. Home opens its
oldest sample and End resumes live follow. Sim keeps advancing during a hold.

## Fork and choose a native warehouse move

Publish `delivery-with-moves.rhai` in the same pinned bundle. Its route policy requires the exact authored permit for every physical route change. Start the scenario by its immutable Lore URL. At the first
retained delivery point, choose a move in the Timeline. The dispatch set offers
an east rover detour and an independent label scan. The storage set shows a
declined offer because the rover holds no credit. The detour's native exchange
uses the package's one authored route permit. Its solver effect sends the east
rover to the new destination. A label scan changes only the native economy.
The delivery exchange still occurs only when the rover reaches its target.

Choose **Fork and apply** when ready. No child steps run while you decide. Its
first new solver tick acknowledges the chosen action and records the native
receipt. Reopen the child report to inspect that point and its held recording
tick. The parent remains available with its original route and receipts.

### Compare three native economic strategies

Use the same authored warehouse package to run a label-scan experiment
in Axionomy, without physics or a sensor.

```sh
axionomy package run examples/nexus-delivery/warehouse-economy warehouse/label-scan
```

All three arms start at `warehouse/start`, with one route permit and no
scans. Three trials use the same configured seed sequence for each arm.
The expected native outcomes and objective values are:

| Strategy | Outcome | Scans | Remaining permits |
| --- | --- | ---: | ---: |
| Scan now | Reached | 1 | 1 |
| Detour then scan | Reached | 1 | 0 |
| Exhausted detour | Refused at second detour | 0 | 0 |

The package's own `scan-label` and `detour` exchanges and native experiment
receipts determine these outcomes. The trial does not move a vehicle or
establish a measured delivery. Keep actual trial endpoints, seeds and
outcomes when comparing plans.
