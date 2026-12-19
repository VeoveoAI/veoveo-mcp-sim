# Simulation server

Sim runs finite Bevy and Nexus simulations as caller-authorized `sim__run`
Tasks. A Rhai scenario names independently built Rust vehicle modules by URL.
Bevy owns the fixed simulation schedule, Nexus solves vehicle motion and Axionomy
records the world's authorized exchanges at measured observations. Artifact retains
poses, observation ticks and the native semantic store. See the [delivery example](examples/nexus-delivery/README.md)
and [station inspection example](examples/nexus-station-inspection/README.md)
and [the owning design](crates/veoveo-mcp-sim/DESIGN.md).

All Axionomy crates resolve from one immutable Git revision. The check runs formatting,
Clippy with every feature and the library and hosted server tests:

```sh
docker build --target check .
```

Synthetic observation fixtures exercise native package compilation, economic
transitions, validation and fencing. The `server` feature hosts the Bevy and
Nexus `sim__run` Task and caller-scoped package guides. The `contract` feature
exposes the same typed calls without the server or engine. The default `engine`
feature holds local native semantics.

The factory builds the locked Rust checkout with [`openshell/run`](openshell/run).
Its [environment image](openshell/image/Dockerfile) supplies the pinned Rust and
Rust-GPU toolchain and uses NVIDIA Vulkan. On a workstation with Rust 1.100.0,
`cargo-gpu` 0.10.0 and the Nexus shader toolchain installed, the same entry point
is `cargo run --locked --features server`. Supply the usual
Hub registration and deployment settings. Keys and scratch use separate
directories under `/sandbox/state` in the factory.

The native Simulation App is `ui://sim/runs` (Hub `/apps/sim/runs`). It discovers
caller-readable retained reports through Artifact, inspects accepted observations
and exact input pins, and opens recorded ticks in Bevy or Earth. **Run again**
starts a fresh Task from the pinned inputs. `list_runs` and `inspect_run` are
also available to agents. Source, report, snapshot and recording access are
checked separately.

For a retained Nexus run, **Evidence graph** opens the caller-authorized
evidence and native observation links in the Hub Catalog. Agents can read
`sim://runs/{run}/evidence`, follow its paired ontology description and
page `sim__run_relationships`. `sim__run_actions` describes eligible native
operations for the exact run URI, retained report and selected point.
Opening these records or choices does not start a simulation.
