---
name: run-mission
description: Run and inspect a project-defined mission on a Sim deployment with an installed Isaac worker.
---

This guide applies to a deployment with an installed Isaac worker. For a Nexus
delivery simulation, follow `skill://sim/run-delivery/SKILL.md`.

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


Project-authored simulation definitions are native `.rhai` source files under
`scenarios/`. Discovery, inspection and launch evaluate the same pinned Rhai bytes
through the bounded native authoring host. Source helpers have no filesystem or
network imports. Old report media and literal source links remain readable; this
release does not execute an old JSON definition or substitute a current branch.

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
exact-image proof. Paired simulation has trusted native locomotion bindings for
Go2, A1, Lite3 and Go2W, preserving each participant's model, observation and
action contract. A binding or source preview does not establish a passing
controller: each selected role still needs its own qualifying ordinary run with
the exact model, controller and worker image. G1 remains a browsable source model
without a runnable locomotion binding or an implied qualifying controller.

The finite proximity-tag integration advances four source-seeded native worlds,
two participants per world. Each trial has its own native ref, observed rounds
and project scores. Under the independent-trial policy, an adverse participant
ends only its own trial at the measured first adverse tick: that trial's semantic
state, score and film stop while healthy siblings continue on the shared clock.
Invocation cancellation stops the still-active trials and preserves already
terminal outcomes. Inspect the recorded policy, per-body causes and retained
endpoints; older stop-all reports may instead record healthy siblings as
interrupted and never establish that every participant fell. Missing or partial
evidence does not establish an unobserved outcome or a complete recording.

`sim__inspect_timeline` accepts `trial: "trial-0000"` through `"trial-0003"` to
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
