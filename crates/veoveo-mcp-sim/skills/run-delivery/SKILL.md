---
name: run-delivery
description: Inspect a caller-readable Rhai scenario, start a Bevy and Nexus delivery Task, and follow or replay its measured run.
---

## Inspect the scenario and packages

Start with the caller-readable HTTP(S) URL of the scenario's Rhai source.
A native Hub file URL can select a pinned Lore revision and follow its package
links. The caller also needs access to each linked vehicle publisher.

- Read `sim://rhai/scenario` with `resources/read` for the setup bindings and
  optional callbacks. Define either `on_tick(tick, rovers)` for every measured
  step or `on_delivery(tick, rovers)` for a step with newly committed deliveries.
  In either callback, `delivered_this_tick` identifies the rovers whose exchanges
  just committed. An optional reroute takes effect on the next step if admitted.
  `sim__validate_scenario_script` accepts `{"script":"…"}` and checks compilation
  and entry points without reading package URLs or starting a world.
- Call `sim__list_scenario_vehicles` with `{"scenarioUrl":"…"}` for the selected
  models and effective properties. Call `sim__inspect_vehicle` with
  `{"modelUrl":"…"}` for a particular module's digest, descriptor, and declared
  tunable bounds, controls, observations and optional assembly.
- Use `skills/list` for discoverable package guidance. When a model descriptor
  returns a `skillUris` entry, use `skills/get` with that URI and `resources/read`
  for the manifest files. Each read uses the package's current grants.

## Start and follow a Task

Call `sim__run` with native MCP Task support and the scenario URL. In the Sim
App, enter a **Scenario URL** or open a pinned scenario in **Projects** and
choose **Use this pinned scenario with Nexus**. Check the URL before selecting
**Run Nexus scenario**. Preflight inspection uses the caller's existing read
grants.

```json
{"scenarioUrl":"https://example.com/scenarios/delivery.rhai"}
```

Choose **In this browser** or **On the server in background** when starting,
rerunning or forking in the signed Sim App. Keep the executor tab open while
it runs physics. Background runs keep going if you close the page. Tools that omit
`execution` use the background server. A fork after the initial point must
use a compatible execution location and GPU profile. Use **Run again** to
start from tick zero on another device.

For either execution location, use **Watch live in 3D** in the Task panel to
open the read-only Bevy WebGPU viewer in the browser. You can hold an observed
tick or follow the latest one while physics advances. Closing the observer
does not stop the executor. **Follow in Earth** is available on a paired
Earth deployment when `_meta["ai.veoveo/sim-live"].geographic` from
`tasks/get`, or `geographic` from `sim://runs/{run}` when reopened, is `true`.
Use **Watch live in 3D** for local and initializing runs.

Use the returned Hub Task handle as `taskId` for `tasks/get` and `tasks/cancel`.
Keep it separate from the native run UUID in the observation URI and its
`run` field. Sim domain tools and Earth live viewing use the native UUID.
When the caller has `sim.runs.read`, `tasks/get` supplies the exact observation
URI in `_meta["ai.veoveo/sim-live"].uri`. A standalone client can open
`subscriptions/listen` through Hub. Insert that URI in the notification filter
and include the normal MCP request metadata.

```json
{"notifications":{"resourceSubscriptions":["<observation-uri>"]}}
```

After the acknowledgment accepts the URI, call `resources/read` and read again
after each `notifications/resources/updated` for that URI. Observations identify
the run, local metre frame, routes and a bounded window by `firstTick` and
`lastTick`. Compare the tick ranges to account for samples lost between reads.
An MCP App observes resources through its own server's bridge. To offer Sim
data in a different App, that App's server calls through Hub for the person
with its declared Sim permissions.

With `sim.runs.control`, call `sim__reroute_vehicle` while the caller's run is
active. Use the `run` UUID and vehicle `entity` from the observation, a new
UUID as `commandId`, and `destinationXzM` as `[x, z]` in local metres. For a
retry of the same command, keep its ID and arguments. Record the reply's
`effectiveTick` as the physics tick that applied the reroute.

## Open the retained result

In a completed `tasks/get` payload, use
`result.structuredContent.metadata.report` for the report Artifact ID. A
physical miss can still retain a report. Follow the authorized report resource
in the Task error if supplied. Call `sim__inspect_run` with `{"report":"<report-id>"}`
and use its currently authorized `poseRecording` when present. The completed
Task can also include `result.structuredContent.metadata.poseRecording`.

In the Sim App, open the report from **Recent runs**. Pick a point in the native
TimelineTree or select **Inspect [vehicle] delivery · tick [tick]**. Read its
native exchange, receipt and account changes. Choose **Replay in 3D** to open
the browser Bevy viewer at the verified point's measured tick. Use the
playback controls to hold, seek or play the recorded motion. In Hub, browser
Back returns to the same report and verified native point. **Open this run ↗**
opens a link to the selected point in the Runs workspace.

Through MCP, call
`sim__inspect_timeline` with `{"report":"<report-id>"}` and pass a returned
native `point` to inspect that exact selection. Use the returned `timelineUri`
to open the selected receipt in Sim Runs. `nexusDeliveries` maps delivery
points to measured ticks and `nexusMoves` maps points for recorded actions.
The initial point maps to tick zero, including on a run with no delivery
receipt. Some native points have no matching physical tick. Use the
`reviewUri` from the authorized `sim__inspect_run` result to open web replay
as the caller. Add `?tick=<verified-tick>` only for a point with a measured
tick. Omit it to open at the start.

To answer a delivery count question with a pinned knowledge definition, check
`server/discover` for `ai.veoveo/ontology` revision 1 and the `metric` role.
In `tools/list`, find the metric computation with runtime
`veoveo-sim-delivery-v1`. Follow its `definitionTool` and `evidenceTool`
names exactly as advertised, including the caller's runner namespace.
For the base Sim provider these are `sim__resolve_metric` and
`sim__inspect_timeline`, linked from `sim__compute_metric`.

Pass `{"definition":{"repository":"…","revision":"…","path":"…"}}`
to the resolver. Select the bundle's `metrics/new-deliveries.md` or
`metrics/total-deliveries.md` at its exact native Lore revision. Then call the
computation with the same definition, the authorized report and optional
native point. The structured receipt contains the exact definition and
source identities, selected point, native event origins, operation, unit and
value. Do not substitute a query, infer a count from delivery cues or treat
missing evidence as zero.

A trusted consumer verifies the receipt using the reviewed delivery attester
from its own package. It reopens the definition through `definitionTool`
and the selected report through `evidenceTool`, setting
`includeEventOrigins` to true. Use the same authorized provider for each
call. Display a checked value only after successful verification. An
unavailable dependency, incomplete history, incompatible profile or stale
definition prevents a checked result.

Use **View ontology** in Runs to open the selected native run in Hub's
catalog, and **Report ontology** or **Recording ontology** to open each
readable retained Artifact separately. The catalog rechecks the selected
record's description as the current caller.

Use **Focus** in a vehicle row to follow that vehicle with the 3D camera.
You can orbit and zoom around it. **Reset view** returns to the full course.

Use **Replay in Earth** on a paired Earth deployment when the current
`sim__inspect_run` result has `recordingGeographic: true`. With a readable
local recording, **Replay in 3D** and **Open pose recording** remain available.
Through MCP, call `earth__open_simulation` with `{"run":"…"}`
for live viewing or `{"recording":"…","tick":0}` for a retained recording held
at a verified tick. Open the returned Earth App link as the caller.

For optional desktop replay, download the authorized recording and open it
with `nexus-replay` from the Sim checkout.

```sh
cargo run --locked --no-default-features --features replay-viewer --bin nexus-replay -- /path/to/recording.json
```

For live desktop viewing, use `--task <hub-task-handle> --hub <hub-url>` in place
of the filename. Use the opaque Hub handle returned at launch for `--task` and
the same stored Hub SDK CLI sign-in. Pass `--profile` if that sign-in uses a
profile other than `local`. Pausing the displayed tick leaves physics running.

## Rerun, fork and act

- **Run again**, or `sim__run` with `{"parentReport":"<report-id>"}`, starts an
  independent Task at tick zero. Sim can recover the URL from the same owner's
  retained Task. Supply a fresh `scenarioUrl` when that source cannot be recovered
  or read. Sim checks the original scenario, model and setup bytes again.
- **Fork at this point** adds `forkPoint` with the exact selected native point
  to the `parentReport` request. A physical fork requires your own retained Task
  and a verified physics boundary. The parent is unchanged. In **Choose a move**
  you can assess an authored choice before starting the child. Through MCP,
  `sim__inspect_fork_moves` takes `report` and `point`. To fork and apply, add
  `forkMove` with the returned `set`, the applicable offer's `candidate.program`
  and a new UUID `commandId` to the fork request. Starting and control are
  separately authorized. Retry that exact request with the same `commandId`.
- On an authorized running child, **Live moves** shows the current native
  candidate sets. Call `sim__inspect_moves` with `run` and optional `set`, then
  `sim__apply_move` with `run`, the returned `point` and `set`, the selected
  `candidate.program` as `program` and a new UUID `commandId`. Inspect the
  reply's `point`, `receipt`, `effectiveTick` and optional `reroute`. Refresh
  the offers after a refusal or stale point. A move can be purely economic.
  Delivery receipts require measured arrival.
- From the parent, use **Active runs** or **Derived runs** to reopen an eligible
  child. Agents can page `sim__list_active_children` and `sim__list_runs` with
  `parentReport`. Active rows' `task` is the native UUID for reading
  `sim://runs/{run}` and using live controls. Reopen a retained child by its
  `report`. Verified retained rows use `nexusRelation.kind` to label reruns
  and forks, with `parentPoint` and `parentTick` on a fork. The child report's
  `document.forkOrigin` has `parentTask`, `point` and `tick`. Use **Compare with
  parent** or `sim__compare_nexus_fork` with `childReport` and optional `tick`
  for measured differences at a shared tick.

Parents, children, native snapshots, recordings and source packages are checked
independently. A readable report alone grants no live control, source, snapshot,
recording or child access. Share only links appropriate for the current audience.
