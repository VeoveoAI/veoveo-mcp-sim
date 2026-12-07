# Simulation mission component

Simulation executes source-pinned Rhai missions as caller-authorized `sim__run`
Tasks, using the installed native physics worker and original policy inputs.
Supported projects include the original MicroDuck cone course, with its walking
and obstacle-avoidance policies and measured horizontal goal distance, and the
Warehouse Go2 A → B → dock mission. Authored mission rules accept the worker's real
observations; a timeout or physical failure is not reported as an arrival.

Each run records accepted requests and observations in the native Axionomy store.
Its original same-run camera recording and verified frame-time map are retained
through Artifact for review alongside the outcome and exact source inputs.
Terminal failures remain explicit. See [the owning design](crates/veoveo-mcp-sim/DESIGN.md).

All Axionomy crates resolve from one immutable Git revision. The check runs formatting,
Clippy with every feature, and the tests of the default features and of `server`, which
the factory builds and the default features do not compile:

```sh
docker build --target check .
```

The mission fixtures require the separate content project, supplied explicitly rather
than a workstation path:

```sh
VEOVEO_SIM_MISSION_SOURCE=../bioma-sim-inspection/missions/visit-stations cargo test --features mission-fixtures --test mission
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
