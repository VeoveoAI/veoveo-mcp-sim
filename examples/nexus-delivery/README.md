# Ground delivery example

This directory ships the compiled rover and native package used by both
scripts. When the vehicle source or model changes, rebuild the guest here
with the repository's Rust toolchain and the `wasm32-unknown-unknown` target.

```sh
rustc --edition 2024 --crate-type cdylib --target wasm32-unknown-unknown \
  -C opt-level=2 -C panic=abort -C strip=debuginfo ground_rover.rs -o ground_rover.wasm
```

When the economy changes, rebuild the native opening with the Axionomy CLI
at the revision in the workspace Cargo manifest.

```sh
axionomy package build warehouse-economy warehouse.zip
```

Update the guest and shared physical definitions in the [station example](../nexus-station-inspection/README.md)
in the same change. Publish `delivery.rhai`, `delivery-with-moves.rhai`, `warehouse-world.rhai`, `warehouse-world.jsonld`,
`physical-world.jsonld`, `warehouse.zip` and `ground_rover.wasm` together in
an immutable caller-readable Lore revision. Use its exact scenario URL.
`sim__inspect_vehicle` takes the module's `modelUrl`.
`sim__list_scenario_vehicles` takes the script's `scenarioUrl` and shows each
rover's selected properties before launch. `sim__run` takes the same
`scenarioUrl` as a native Task.

The model cites the selected Sim MCP's [field navigation guide](../../crates/veoveo-mcp-sim/skills/field-navigation/SKILL.md).
Use `skills/list` to discover available guides, `skills/get` for a manifest
and `resources/read` for its declared files. A model reference cannot publish a skill.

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

## Compare two authored worlds

A rover comes to rest near its destination. Whether that observation counts as a delivery
or an inspection depends on the admitted world. Compare the two authored examples.

| Question | [Warehouse](delivery-with-moves.rhai) | [Station](../nexus-station-inspection/inspection.rhai) |
|---|---|---|
| What does the authored predicate require? | At most 0.7 m from the destination, speed at most 0.18 m/s and at least 12 settled ticks. | At most 0.5 m away, speed at most 0.15 m/s and at least 12 settled ticks. |
| Which event can the measurement support? | [Delivery](warehouse-world.jsonld) | [Station inspection](../nexus-station-inspection/station-world.jsonld) |
| Which exchange must Axionomy accept? | The [delivery law](warehouse-economy/laws/delivery.rhai) consumes one unit of cargo and produces one delivered unit in the rover’s account. | The [inspection law](../nexus-station-inspection/station-economy/laws/inspection.rhai) consumes one pending inspection and records one completed inspection for the inspector. |
| What happens when a vehicle changes course? | The [dispatch policy](warehouse-world.rhai) binds the detour to a permit and an approved destination. | The world allows direct reroutes by the caller and script. |

## Review a fork

**How many deliveries did the fork complete?** Suppose a rover delivered before the fork. The child
inherits that receipt and a second rover delivers after the fork. The child's history contains two
deliveries. The child completed one new delivery. A rerun from tick zero has its own history, even
when it reproduces both deliveries at exactly the same ticks.

An agent should be able to explain both answers, name the definition it used and show the receipts.
It should then be able to ask whether a different route would improve the second delivery, try it
from the same physical boundary and leave a finding another agent can check.

Open the [delivery bundle](knowledge/index.md)
to follow a definition from its sources to the model. The
[worked example](knowledge/README.md#conceptual-example)
shows why a grandchild fork can contain three deliveries while contributing just one. Its rows
are illustrative. To compute those counts for a real run, follow the [native field mapping](knowledge/README.md#reading-a-history)
and require complete evidence for the selected point.

Read the [new](knowledge/metrics/new-deliveries.md) and
[total](knowledge/metrics/total-deliveries.md) counts alongside the
[formal model](knowledge/ontology.yaml). The first two rows below describe
the counts in this example. The other rows are proposed questions, with no
assumption of runtime support.

| Proposed measure | Definition to bind to a domain computation |
|---|---|
| `totalDeliveries` | Count distinct verified delivery events in the selected history up to the chosen point, including inherited events. |
| `newDeliveries` | Restrict that set to events originating in this run. Keep native identities across inherited prefixes. |
| `deliverySuccessRate` | Divide distinct required deliveries completed under the mission's deadline rule by required deliveries. An empty requirement set leaves the rate undefined. |
| `deliveryLatency` | Measure simulated time between a recorded dispatch and qualifying arrival for the same delivery. Require the time basis and both endpoints. |
| `economicCost` | Sum the selected expenditure effects from verified receipts for a specified account, unit and history interval. Declare how inherited effects and reversals are treated. |
