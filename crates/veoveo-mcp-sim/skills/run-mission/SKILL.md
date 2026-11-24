---
name: run-mission
description: Run and inspect a finite project-defined simulation and its retained evidence.
---

Call `sim__run` with native MCP Task support. Name the caller-readable Bioma source
repository and branch or exact revision, and the exact controller Artifact ID and
SHA-256 digest. The server freezes the project and its native `library` link,
reauthorizes each source and loads only the trusted runtime's native controller.

Follow the returned Task using its native Task methods. Cancellation stops and
reaps the child. Read the final report Artifact. A failed Task's error can link its
report; a cancelled Task's authorized `tasks/get` response supplies a conditional
report collection URI in `statusMessage`. Read that URI with native `resources/read`
or the SDK CLI `read`; it selects Artifact's name prefix for the exact report name.
Match the exact name and inspect the report and native Artifact producer evidence.
An active cancellation publishes its stopped evidence with the authenticated cancel
call's current Artifact authority. If that call disconnects or says retention is
pending/unavailable, inspect Task status and repeat `tasks/cancel` for the same Task
with current authority. Retention retries never start physics. A queued cancellation
may have no stopped report; an empty collection alone does not prove no execution.
The Hub's
opaque Task ID differs from the server's local UUID; do not use it as Artifact
`taskId` metadata. Report
mission outcome separately from worker/publication failures. Review exact source
pins, controller identity, native semantic snapshot, physical observations and
worker diagnostics. Source availability or passing synthetic fixtures does not
prove controller qualification. Replaying requires current grants on every input.


For a project-owned `train_velocity` scenario, omit both controller fields. Its
source sets a finite seed, environment count and optimizer-iteration budget. This
runs the pinned native learner with the selected admitted robot and native Flat
terrain, not the project's USD scene. Inspect its measured iteration count,
native semantic history and `outputs.checkpoint` Artifact. A finished learner is
a candidate checkpoint, not a passed locomotion test. Evaluate that controller
in a separate ordinary `body_velocity` simulation. Cancellation and retention
retry use the same native Task methods as other runs.

For a `virtual_tag` scenario, omit the single-controller fields and supply
`participants.red` and `participants.blue`. Each contains `controller`,
`controllerSha256` and `evidenceReport`: a caller-readable ordinary completed
motion run of that exact selected model/checkpoint on the installed runtime
manifest. The project evaluates its `eligible` predicate on the retained measured
body state. The evidence retains its own actual world, which need not be the
match court when the project accepts it. An old report without precise selected
geometry or with another worker image remains reviewable but cannot satisfy this
first exact-image proof. The paired runtime currently supports its trusted Go2
binding only.

The finite proximity-tag integration advances four source-seeded native worlds,
two participants per world. Each trial has its own native ref, observed rounds
and project scores. The initial physical adverse policy stops the shared batch;
healthy siblings are interrupted, not declared fallen. Trial-specific continued
play after a neighbor ends is a separate qualification gate. Inspect the actual
per-body observations and the report's policy before interpreting the result.

`sim__inspect_history` accepts `trial: "trial-0000"` through `"trial-0003"` to
select the corresponding recorded native head. Use its actual ancestor point
identities for earlier events. The semantic snapshot contains all four refs and
is shared as a whole. Each trial's video and frame map in `outputs.trials` is a
separate Artifact requiring its own current read grant. Missing recordings never
become inferred movies or successful capture claims.


Browse **Projects** in the Simulation App to inspect a simulation before it has a
run. `sim__list_projects {}` uses the current caller's Repo catalog. Select a
repository to list its branches, then a branch to freeze its exact revision and
list definitions. `sim__inspect_scenario` takes that exact `repository`,
`revision` and `scenario` path. It reads the selected model, environment and
native governing Rhai package under current grants without starting physics.
Source-owned images, model previews and linked ancestry each require their own
access. A source link is not controller fitness evidence. Related runs match the
exact project revision and scenario on the report pages already loaded. Load
earlier pages to continue discovery. Normal run report and trial links retain
their recorded input pins when a source branch advances.
