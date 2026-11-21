# Simulation server

Start with [the owning design](crates/veoveo-mcp-sim/DESIGN.md) and the crate's
[instructions](crates/veoveo-mcp-sim/AGENTS.md). Use the standard Hub SDK, native
Tasks, Artifact client and native Lore read boundary. Do not introduce another
launcher, semantic store, source registry or project-Python execution path.

The factory environment has one exact runtime-image referent. Build this server
from its checked-out source with the committed Cargo lock in `openshell/run`;
trusted worker code and native simulation dependencies belong to the pinned
runtime image. Keep keys and semantic stores outside the worker job subtree.

Run ordinary Rust tests without external content. Native Bioma mission fixtures
require the explicit `mission-fixtures` feature and source directory. GPU,
confinement, caller authorization and deployed Task qualification are distinct
from synthetic observations and source tests. Serialize edits and builder checks.
