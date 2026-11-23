# Simulation mission component

The first library implements the native Axionomy/Rhai request and observation seam
for one Go2 A → B → dock mission. It compiles the actual mission source, uses a
private native store and live-ref CAS, validates bounded physical reports and
retains terminal failures. It does not emulate physics. The server source wires
Hub SDK hosting, Tasks, private process execution and Artifact publishing. Hosted
qualification evidence is recorded in the
[Go2 inspection release](https://github.com/VeoveoAI/veoveo-docs/blob/main/records/2026-11-22-go2-inspection-release.md). See
[the owning design](crates/veoveo-mcp-sim/DESIGN.md).

All Axionomy crates resolve from one immutable Git revision. Tests require the
separate content project, supplied explicitly rather than a workstation path:

```sh
cargo test --workspace --all-targets
VEOVEO_SIM_MISSION_SOURCE=../bioma-sim-inspection/missions/visit-stations cargo test --features mission-fixtures --test mission
cargo fmt --all -- --check
cargo check --all-features --all-targets
cargo clippy --all-features --all-targets -- -D warnings
```

Observation fixtures are synthetic: passing them proves native package compilation,
economic transitions, validation and fencing, not locomotion, USD contact behavior,
process confinement, caller authorization or a deployed Veoveo mission. The `server`
feature exposes the native hosted `sim__run` Task. The `contract` feature exposes
typed calls without the server or engine; the default `engine` feature holds local
native semantics. The private
worker protocol is the typed contract in
[`contract.rs`](crates/veoveo-mcp-sim/src/contract.rs). Captured steps are exact counts;
the acceptance gates and timing belong to the bound physical task/controller.

The factory builds the locked Rust server from its exact Lore checkout using
executable [`openshell/run`](openshell/run). Its
[`environment image`](openshell/image/Dockerfile) derives from one immutable
simulation runtime image; the worker is a private child in that sandbox. Deployment
and registration settings come from the factory's normal SDK contract. Keys and
run scratch use separate directories under `/sandbox/state`; no project source
supplies executable Python. Publishing source does not by itself establish that
the controller, GPU confinement or physical mission has been qualified.

The native Simulation App is `ui://sim/runs` (Hub `/apps/sim/runs`). It discovers
caller-readable retained reports through Artifact, inspects accepted observations
and exact input pins, and offers the existing Task-based `run` for explicit pinned
replay. `list_runs` and `inspect_run` are also available to agents. Referenced
outputs and replay inputs keep their own current access checks.
