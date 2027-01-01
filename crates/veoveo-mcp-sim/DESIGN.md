# Simulation server design

Sim runs finite, caller-authorized Bevy and Nexus simulations. It admits
an authored world, scenario and vehicle packages, owns the Task, coordinates each step, checks
physical measurements and applies the authored decisions. Bevy provides the fixed
60 Hz simulation clock and Nexus computes the motion. Axionomy owns the economic
history. A qualifying observation commits its bound exchange and produces
a receipt. A viewer can open the same vehicle at that tick without running
physics. The same host can run worlds with different event definitions and laws.

This file owns the Sim component design. The
[platform architecture](https://github.com/VeoveoAI/veoveo-docs/blob/main/ARCHITECTURE.md)
maps the components and trust boundaries.
[Plan §29](https://github.com/VeoveoAI/veoveo-docs/blob/main/PLAN.md#29-simulation-with-bevy-and-nexus)
and [checklist N.1](https://github.com/VeoveoAI/veoveo-docs/blob/main/QUALIFICATION_CHECKLIST.md#n1-bevy-and-nexus-simulation)
track qualification.

- [Architecture and a worked delivery](#bevy-and-nexus-delivery-runs)
- [Hosted tools, resources and Tasks](#hosted-tools-resources-and-tasks)
- [Admission, sources and execution](#admission-and-execution-wiring)
- [Rhai, physics and vehicle packages](#scenario-input-and-rhai)
- [World definitions, native bindings and command policy](#world-admission)
- [Observations, native history and outputs](#native-history-and-outputs)
- [Resolving and checking delivery measures](#delivery-metrics)
- [Live control and replay](#live-observations-and-control)
- [Runs App and exact source discovery](#simulation-runs-app)
- [Timeline, reruns, forks and comparison](#native-timeline-review)
- [Factory source build](#factory-source-build)

## Bevy and Nexus delivery runs

```mermaid
flowchart LR
    Caller["Signed person or agent"] --> Hub["Hub<br/>session, grants, Task routing"]
    Hub --> Sim["Sim<br/>admission, step coordination and rules"]
    Sim -->|"resolve authorized inputs"| Inputs["Hub/Lore or public HTTP(S)<br/>Rhai, Wasm, data and meshes"]
    Sim -->|"coordinate steps and controls"| Device["Bevy fixed 60 Hz clock<br/>Nexus physics on Background GPU or Browser WebGPU"]
    Device -->|"tick, vehicle and link samples"| Sim
    Sim -->|"accepted observation or move"| Economy["Axionomy<br/>native refs and receipts"]
    Economy -->|"verified point and effects"| Sim
    Sim -->|"publish as caller"| Artifact["Artifact<br/>report, snapshot and recording"]
    Sim -->|"authorized live window"| Views["Sim Bevy and Earth<br/>watch or replay"]
    Artifact -->|"independently authorized reads"| Views
```

| Owner | Responsibility |
| --- | --- |
| [Hub](https://github.com/VeoveoAI/veoveo-hub/blob/main/crates/veoveo-hub/DESIGN.md) and its SDK | Authenticate the caller, authorize the selected deployment and route, mediate source reads and expose native Tasks. Hub hosts the Runs App and authenticates App-origin navigation. |
| [Sim](src/server/mod.rs) | Bind exact caller-authorized inputs and a device to a finite run. Schedule fixed steps, validate evidence, evaluate the admitted event and route rules, and publish verified outputs. |
| [Bevy and Nexus](src/physics_kernel.rs) | Bevy supplies the fixed schedule and viewer runtime. Nexus solves the shared physical world. The same kernel drives the native and browser solvers. Package controllers command one vehicle through a bounded Wasm ABI. |
| [Axionomy](src/nexus/ledger.rs) | Apply exchanges, produce receipts and advance the native live ref. Sim uses native source, candidate assessment, compare-and-set (CAS), export and Studio projections. The pose recording links to this history. |
| [Artifact](https://github.com/VeoveoAI/veoveo-mcp-artifact/blob/main/crates/veoveo-mcp-artifact/DESIGN.md) | Store the caller's report and its separately authorized members, including the native snapshot and the pose recording. |
| Viewers | Sim's Bevy viewer draws the measured course in local metres. [Earth](https://github.com/VeoveoAI/veoveo-mcp-earth/blob/main/crates/veoveo-mcp-earth/DESIGN.md) places the same pose and tick under the geographic anchor and supplies its own map and view permissions. |

### Walk through a real scenario

1. Start with [the Husky example](../../examples/nexus-husky/README.md). The
   [graded scenario](../../examples/nexus-husky/delivery-on-grade.rhai) names
   two rovers, a gridded ground and an Earth anchor. Its relative Wasm is built
   from [husky_drive.rs](../../examples/nexus-husky/husky_drive.rs), which embeds
   [model.json](../../examples/nexus-husky/model.json) and
   [husky.urdf](../../examples/nexus-husky/husky.urdf). The Husky example's
   commands also build the native economy package, which the graded
   scenario uses for its authored offers. The
   [assembly example](../../examples/nexus-assembly/README.md) shows a passive hitch.
2. Use the example's build commands for the Wasm and package. Publish the
   scenario and its referenced files at ordinary caller-readable URLs, keeping
   the example's relative paths. Read `sim://rhai/scenario` for script
   bindings. Send the script to `sim__validate_scenario_script`, then give its
   URL to `sim__list_scenario_vehicles` to inspect the actual models and
   properties. Syntax validation alone does not admit runtime inputs.
3. In the signed Simulation App, fill **Scenario URL**. An active scenario provider
   also offers **Use this pinned scenario with Nexus**. Select **In this
   browser** or **On the server in background** and use **Run Nexus scenario**.
   An MCP client with native Tasks can call `sim__run` with `scenarioUrl`
   and optional `execution` (`browser` or `background`). Keep a Browser
   executor open. An independent **Watch live in 3D** follows either location.

   ```json
   {"scenarioUrl":"https://example.org/delivery-on-grade.rhai","execution":"browser"}
   ```

   Use the returned Hub Task handle in `tasks/get`. A nonterminal Browser Task
   can expose `_meta["ai.veoveo/sim-live"].executorUri` to its authorized owner.
   The completed product puts its report Artifact ID in
   `result.structuredContent.metadata.report`.

4. Follow the Task to its Artifact report. Open **Inspect [vehicle] delivery**
   in Runs and read the recorded native exchange, receipt and changed accounts.
   With MCP, read `sim__inspect_timeline` with `report`, then read again with
   a returned `point`. Open the returned `timelineUri` to select that point
   in Runs. **Replay in 3D** opens the retained Bevy scene at its measured tick.
   Where the authorized recording has a geographic anchor, **Replay in Earth**
   opens the same recording and tick on the map. Browser Back restores the
   selected Runs entry.
5. Use **Run again** for a fresh run at tick zero. On a verified physical
   boundary of your own retained Task, use **Fork at this point** to rebuild the
   prefix. In the graded scenario select **Choose a move** with control
   permission and inspect the child's native receipt and eventual physical
   delivery separately. [Compare with parent](#comparing-two-retained-runs)
   opens the actual retained samples at one shared tick.

The grade in the example is the simulation's authored collider. Earth tiles
are map geometry. Alignment, tire load and geographic calibration require
separate measurements.

## Hosted tools, resources and Tasks

Hub exposes the following 19 names for server `sim`. Input fields below are
the JSON spellings, with optional fields marked by `?`. The route and
authorization declarations are in [mcp.rs](src/mcp.rs). Read means
`sim.runs.read`, run means `sim.runs.run`, and control means
`sim.runs.control`. These grants admit the route. Each row also needs its own
resource, caller or Task checks.

| Tool | Input | Result and authority |
| --- | --- | --- |
| `sim__run` | `scenarioUrl?`, `parentReport?`, `forkPoint?`, `forkMove?`, `execution?` | Run. Returns an owner-scoped Task. Browser also requires read and an available signed executor. A fork needs the caller's retained Task, and `forkMove` also needs control. Completion returns a typed Artifact product with `report`, `reportUri`, `members`, `missionOutcome` and optional `poseRecording`. |
| `sim__validate_scenario_script` | `script` | Read. Bounded compile and entry-point diagnostics without evaluation, source access or physics. |
| `sim__inspect_vehicle` | `modelUrl` | Read and current package access. Returns the descriptor, declared MCP skill URIs and optional assembly. |
| `sim__list_scenario_vehicles` | `scenarioUrl` | Read and current scenario and model access. Returns vehicle entries with source pins, descriptors and effective properties. It evaluates bounded setup without starting physics. |
| `sim__list_projects` | `repository?, deployment?, revision?, cursor?, limit?` | Read. Pages through selected scenario providers or definitions at one serving revision. |
| `sim__inspect_scenario` | `repository`, `revision`, `scenario` | Read and exact pinned source access. Projects a stored definition with its verified selected models and stage and any authorized previews. Use `sim__list_scenario_vehicles` to inspect inputs for a Nexus launch. |
| `sim__list_runs` | `cursor?`, `parentReport?`, `model?` | Read. Returns one Artifact-backed page of readable retained reports and `nextCursor`. The optional URDF model selector contains `repository`, `revision`, `path` and `sha256`. Each page reauthorizes the selected parent or model. An empty page with a cursor can continue. |
| `sim__inspect_run` | `report` | Read and current report access. Returns the verified document, digest, output availability and optional review URI. `poseRecording` and the geographic flag also need recording access. `taskInputReuse` is present only when the caller can run and owns the matching terminal Task at this deployment. |
| `sim__inspect_assets` | `report`, `trial?` | Read. Reopens the report and verifies the exact selected model and scene sources when present. Returns source links and independently readable previews where available. |
| `sim__inspect_timeline` | `report`, `trial?`, `point?` | Read and separate report and snapshot access. Returns native package, tree, document and ancestors with recorded and selected points, source proofs and applicable native observations and moves. Optional `timelineUri` links to the inspected point in Hub. |
| `sim__run_actions` | Exact SDK action selection | Current eligible replay, comparison and continuation choices. |
| `sim__run_relationships` | SDK relationship selection and page | Current verified evidence relationships. |
| `sim://runs/{run}/evidence` and paired description | Native Task | Authorized retained run evidence and checked products. |
| `sim://runs/{run}/events/{+point}` and paired description | Originating native Task and point | The verified native observation receipt. |
| `sim__list_active_children` | `parentReport`, `cursor?` | Read and readable Nexus parent. Returns a caller-scoped page of their active rerun and fork Tasks with a continuation cursor. The Task requests and other callers' children stay private. |
| `sim__retry_run_retention` | `run` | Run and read. Only the owner of an eligible stopped Task can retry publication of its already sealed evidence. Returns the authorized report Artifact product and mission outcome. |
| `sim__reroute_vehicle` | `run`, `commandId`, `entity`, `destinationXzM` | Control and current ownership of an active run. Returns the accepted command and measured `effectiveTick`. |
| `sim__inspect_moves` | `run`, `set?` | Read and current ownership of the active run. Returns available native sets, selected set, point and assessed candidate offers with optional reroutes. |
| `sim__inspect_fork_moves` | `report`, `point`, `set?` | Read. Uses the caller's retained Task and independently authorized fork evidence to assess candidates at the exact physical boundary. Returns the same offer shape without creating a Task. |
| `sim__resolve_metric` | `definition` | Read. Resolve one pinned delivery Metric, its OKF computation and its Apache Ossie model, ontology and mapping. Return the authorized definition and source identities without reading a run. |
| `sim__compute_metric` | `definition`, `report`, `point?` | Read. Resolve the definition again, inspect the selected native history as the caller and return a receipt for that measure. No caller-supplied expression or executable is accepted. |
| `sim__apply_move` | `run`, `point`, `set`, `program`, `commandId` | Control and a matching active owned run and native point. Returns the bound request, new native point, receipt, `effectiveTick` and optional reroute. |
| `sim__compare_nexus_fork` | `childReport`, `tick?` | Read. Reopens the bound child and parent and both recordings. Returns actual parent and child tracks, route decisions and delivery ticks at a shared tick. Native point links use separately authorized snapshots. Omission selects the last shared tick. |

The [typed public API](src/api.rs) exports `RunCall` with `contract`.
`forkMove` takes the offered `set`, exact `candidate.program` as `program`,
and a UUID `commandId`. It goes with an explicit `forkPoint`. A rerun with a
supplied URL still requires access to the parent report and exact matching inputs.
See [the delivery skill](skills/run-delivery/SKILL.md) for the complete client
sequence.
The embedded guide retains all three fields of an explicit project selection
and tells readers to continue the same page request. Check the published
skill bytes after a serving change with unchanged skill and tool names.
A failed selection requires fresh discovery, never a repository-only retry.

| Read surface | Contract |
| --- | --- |
| `ui://sim/runs` | Hub's hosted App at `/apps/sim/runs`. Read permission and the caller's selected Sim deployment apply. The embedded bridge uses the App's declared tool subset. |
| `sim://rhai/scenario` | Private script context describing signatures, entry points, setup and callback effects, import policy and source size limit. See [Rhai context discovery](#rhai-context-discovery). |
| `sim://runs/{run}` | No-store status of the caller's native Task. May expose the live observation URI, point, eligible moves, geographic flag, device or fork diagnostics and readable report. |
| `sim://runs/{run}/description` | No-store JSON-LD description of the caller's Task and any verified, currently readable pose recording. |
| `sim://runs/{run}/observations` | No-store bounded current or terminal observation window. Run ownership, labels, profile and deployment are checked for reads and subscriptions. |
| `sim://runs/{run}/visuals/{sha256}` | No-store typed GLB response. The Task and digest must be admitted and the source must remain readable. The app-origin viewer has the same guarded binary lookup. |
| Embedded delivery and navigation guides | SDK skill discovery and ordinary resource reads follow the selected deployment. |
| Task methods and Artifact product resources | Native `tasks/get`, `tasks/update` and `tasks/cancel` use the Hub Task handle. An Artifact URI is a locator. Report and member reads still need current grants. |

The [Task adapter](src/mcp/tasks.rs) validates grants and inputs before allocating
a Task. It uses core's owner identity and Task store with
`InterruptedIndeterminate` recovery. The Hub handle is distinct from the native
run UUID used in Sim resources and tools. The run tool advertises native Task
support. On authorized read, `tasks/get` exposes the observation URI under
`_meta["ai.veoveo/sim-live"]`. A failed or cancelled Task may supply a readable
report locator. Reopening a run from Recent runs uses ordinary inspection and
owner-scoped status. The original page's Hub Task handle stays with that page.

## Admission and execution wiring

### Source and authority

A new run supplies an HTTP(S) scenario URL. Sim binds the exact Rhai, modules,
setup reads, native economy package, visual digests and normalized ground. The
[fetcher](src/nexus/fetch.rs) sends the current caller's Hub credential only to the
configured Hub origin, with redirects disabled. Non-Hub reads use no Hub
credential. Eligible public reads may follow a bounded chain of checked HTTP(S)
redirects. Relative scenario references use the response's final URL. For
package files a validated immutable native Lore `Content-Location` identifies the
actual publisher and revision when present. This preserves the source of a file
reached through a repository link and binds its relative visual or guide paths
to that target.

Hub and native Lore authorize the actual repository, revision, linked file and
target as the caller. OpenShell owns network reachability and confinement. A
successful lookup is bound to that caller and request. It supplies no access to
a later caller or to a sibling input. Rules do not require one repository per
scenario or per vehicle. Each uniquely named entity can run a separately
published vehicle.

Admission enforces the input shapes and bounds before Task creation. The Task
re-reads and checks the admitted inputs with its renewable caller authority
before allocating a world. This includes parent evidence for a fork, so a
grant withdrawn while the Task waits can prevent execution. Sim retains private
source locators in Task admission data. Reports and browser payloads expose
only permitted evidence and pins. A portal, model descriptor, data label or
Artifact relationship does not confer another permission.

Keep the full typed interpretation and script receipts in the existing
private Task admission. Include their digests in the common `InputDigests`
checked across the Task, report, recording and continuation. Use ordered,
deterministic serialization of the typed values and bind each actual
contributor and content digest. Recompute and compare these fingerprints
at admission and reopening. This keeps the geography reader's 16 KiB
recording header bounded. A separate recording grant cannot disclose
private source locations or the list of contributors. Reopen sources
under current authority before exposing their identities in a history,
comparison, action or portable export.

### Execution location

| Placement | Lifecycle | Refusal and recovery |
| --- | --- | --- |
| Background | Default. The Task joins the bounded per-process hosted GPU queue once. It keeps its place through ownership checkpoints, reauthorizes sources after obtaining a slot, then obtains a native WebGPU device and starts its world. The default allows two independent Background worlds. | `serverGpu: "busy"` means waiting for a slot. A request failure or wgpu CPU software device gives `backgroundFailure: "deviceUnavailable"` before a world or ledger. A readable failed report can offer **Run again in browser** when permitted. That action starts another Task at tick zero. |
| Browser | The signed executor on the Sim App origin obtains the Bevy WebGPU device and claims the waiting Task with one authorized WebSocket upgrade. Its Wasm uses Bevy's device and queue for Nexus. Only the executor needs to stay open while stepping. | Attachment, device, world and measurement deadlines and connection loss produce bounded diagnostics. A missing or incompatible WebGPU device sends `deviceUnavailable`. A startup deadline sends `deviceTimeout`. The Task does not change placement or fall back to Background. |

The [Task execution](src/nexus/task.rs) and
[device setup](src/nexus/physics.rs) are server-owned. Background uses Bevy
FixedUpdate and waits for Nexus readbacks. Browser serializes Wasm kernel calls
and bounded Step messages. It requires at least 19,904 bytes of compute
workgroup storage. The 60 Hz clock measures simulated time. Actual wall-clock
throughput depends on the device, controls, validation and I/O. GPU readback
and fixed steps advance independently of canvas paint. Viewers do not consume
a solver slot.

The [Browser protocol](src/nexus/browser.rs) admits only the matching waiting
Task owner, deployment, task type and mode. Status distinguishes waiting,
claimed and absent attachments from the terminal Task state. Device startup
and socket open recheck claim eligibility. Another tab's claim prevents a
second world or a replacement claim. A late startup after dismissal or timeout
cannot claim. The authenticated page gets the exact verified world and module
bytes without source credentials.

The executor reports Wasm loading, Bevy device initialization, Task attachment,
world creation and the first accepted measurement as separate stages. Device
admission can finish before the canvas first presents. A failure before any
sample hides the empty scene and keeps the diagnostic, Task and readable
report actions. After a sample the measured scene can remain visible. The
keep-open guidance ends at failure, termination or retention handoff.

Sim issues effective controls for each step. The browser returns typed JSON
measurements serialized by the Wasm. Sim checks ordered tick and expected
vehicle and link identities, finite values, normalized rotations, root-link
consistency, admitted joint anchors, launch pose at tick zero, displacement
(up to 2 m in one tick) and sampled ground penetration (up to 0.25 m). It
computes speeds and qualifying arrival from the accepted measurements.
The browser supplies evidence and cannot send a receipt, point, observation
status or new source identity. An unexpected field, old tick, invalid link
table, malformed or overflowing message closes the run. Sim stops accepting
late measurements on termination. `browserFailure` records a closed code and
phase with the expected tick where available, without peer error or device
details.

The Browser command window can hold up to 12 already determined steps. It
stops at the earliest tick that could complete any rover's settling or at the
scenario limit. The first possible observation step uses the old controls.
`on_tick`, a pending callback or live move, and reconstruction with retained
caller changes use one outstanding step. `on_observation` can use the unchanged
window until a qualifying measurement. The inbox drains issued ticks before
issuing new controls. A fork's window also stops at its exact reconstruction
boundary. These rules preserve command and transaction order across different
browser and network speeds.

Execution mode and a compatibility ID are part of status and retained
evidence. The Browser ID binds the actual Wasm and device profile. A stepped
fork checks the parent's compatibility before world setup or measurements.
A refused fork retains a typed diagnostic with no child physical evidence.
The failed report can open its readable parent and offer a fresh rerun. Device
unavailability is distinct from `forkFailure: "incompatibleContinuation"`.

### Bounded cold-work cancellation and retained evidence

Cancellation uses the native Task route and stops future solver dispatch.
Background waiting and source preparation can stop without allocating a
world, releasing their run and GPU leases. Browser close, a lost device or a
malformed measurement terminates the executor, which lets a separate observer
reopen whatever the Task actually retained. Sim separates mission failure,
cancellation and infrastructure or publication failure in the report or
bounded Task diagnostic. It does not make a resumed or replacement world
look like the original.

At a stopped world, Sim stages the exact measured material for publication
and checks the caller's renewable authority again. A missed or cancelled
run can retain valid measurements, accepted deliveries and native history
already committed. A run stopped before a physical result cannot acquire
a recording or new delivery receipt through the publication path. A lost
nonresumable live world remains indeterminate after interruption. Retry of
an existing sealed report is a [separate user action](#retention-and-retry).

## World admission

A world gives an authored meaning to a measured event and binds it to a
native effect. The physical host supplies capabilities such as position,
speed, settling and rerouting a vehicle. Its measurements use the units,
axes, frames and ordering below. A name in a vocabulary cannot add a sensor,
make a model move or post an economic event.

The scenario supplies a `world` and its bindings as part of bounded setup.
It selects the source of the world definitions, identifies the entities
controlled by the scenario, and supplies the event term, measurement
criterion, native opening, exchange bindings, route policy and display
labels. Resolve source paths relative to the admitted scenario with the
same reader and authority as other setup inputs. A relative reference
inside one immutable Lore tree inherits that tree's revision. Record the
actual immutable contributor when a path traverses a link. An import of
an independent revision must specify the immutable source and digest.
Never ask the author to predict a revision identifier of a tree that
contains the reference itself.

The world names a `rootScope` and a bounded `sources` array. Each
entry binds its qualified scope to a relative path in the scenario's
immutable Lore tree or to an exact Lore source and expected digest.
For relative paths, pin the logical root revision on the first read.
Keep that root distinct from the contributing file's immutable
`Content-Location`. A standalone HTTP(S) scenario can use the second
form. Its own content digest cannot stand in for a Lore revision.
Use the same source rules for imported Rhai modules. Ordinary models,
visual assets and other setup reads retain their own fetch policy.

Use Core's [definition graph reader](https://github.com/VeoveoAI/veoveo-core/blob/main/platform/ontology/DESIGN.md#reading-a-definition-graph)
for the expanded JSON-LD scopes named by the scenario. Bind its selected
root and each imported scope to exactly one authorized source. The
scenario supplies locations for these sources. Core owns the meaning of
class, relationship, entity, instance and import declarations. The
scenario supplies only the bindings to physical capabilities, script
phases, native exchanges and display. The OKF bundle and Apache Ossie
model describe concepts and measures of the resulting histories.
Check the pins against the actual bytes before decoding. Resolve roles,
subtypes and cardinalities in the declaring scope and its explicit imports.
Distinguish the type, specific entity, instance in the run and version of
its model. An experiment may narrow a type and use that subtype for several
local entities. A matching local label in another experiment confers no
identity. Bindings use resolved identifiers. Keep a vocabulary term's
absolute IRI distinct from the native path of an account, rate or event.

Select `vehicleType` and `eventType` as visible classes. An
`eventLabel` is for display. The `measurement` binding selects
`settledArrival` in the solver's declared frame, with distance in
metres, speed in metres per second and settling in physics ticks.
Each entry in `bindings` connects exactly one physical `entity` to a
distinct qualified `participant` and typed native `exchange`. Resolve
that participant as an entity or instance of the vehicle class or a
permitted subtype. Do not infer a relationship from similar names.
Require coverage of all vehicles and no additional bindings.

The authoring package defines the native opening economy, its accounts,
assets, roles, laws and initial quantities. Check each required event
exchange against that opening using Axionomy's typed application rules.
Check the exchanges together on a private copy of the opening, so two
individually affordable observations cannot spend the same last unit.
Check that the mapped entity is a vehicle of the required class, that its
account exists, and that the requested measurements, units, phase, effect
and cardinality agree with the native capabilities. Reserve an observation's
law and protected balances for measured events so a free command cannot
manufacture a result. Reject a missing or conflicting binding before
starting physics. Keep the selected package and exact compiled inputs
with their digests. A native law is authored and checked at its owner.

An admitted run retains the ordered source closure, exact contributing
revisions, resolved meanings, model and package digests, execution profile,
compiled bindings, entry points and parameters. Recheck the entire input
closure when admitting a rerun or fork. Apply the parent's interpretation
to an inherited event. A change to that interpretation requires a new
admission. Reopening the retained interpretation uses exact authorized
inputs. Independent exact-source reads in that same authorization pass
may overlap, with up to four reads and a combined declared byte limit
of one maximum native package. Identical complete receipts require one
read per pass. Every bound input digest must still agree. A failure
ends the pass without revealing partial evidence. Cancellation drops
the outstanding reads. No source bytes or authorization results are
cached between requests.

A temporary type goes out of scope with its world. No admission
publishes a definition to other worlds.

### Native economic experiments

Compare strategies against the same native opening, objectives and trial
seeds. Include a strategy that exhausts a limited resource. Record its
refusal and remaining balances alongside successful endpoints. The authored
package defines the exchanges and objectives.

Use the ordinary Axionomy experiment and package interfaces. Match the
materialized package, its opening and its source to the selected world.
Keep the exact points, seeds and outcomes in the native experiment
results. A physical comparison separately needs two Sim histories from
the same admitted world and an exact fork point. Never apply an economic
trial directly to a running vehicle or count a trial result as a measured
event.

### Command policy

The world's `routePolicy` names each permitted origin with `caller`,
`script` and `native`. Its mode is `direct` or `permitRequired`.
Every route change, including a direct request, a script result and a
native move, passes the same typed capability. The world's policy states
which origins may propose a route and whether an exact native exchange is
required. Apply limits, access, identity, arena and vehicle-state checks
before preparing any exchange. Resolve conflicts for the effective tick
before committing. A permitted caller request takes precedence over a
conflicting script request. A finished run has no next tick.

This stepper can prepare one exchange-backed route for a measured step.
Its candidate refers to the exact native point before the step. Consider
the admitted caller or native choice first. An ineligible request reserves
nothing. When one choice is prepared, a script on the same vehicle is
superseded. A second exchange-backed request for a different vehicle is
refused, with no movement, debit or implied retry for that request.
Reassess a new request at the next point. Independent direct routes can
still share a step. The limit applies to route commands. Each qualifying
measurement on the step retains its own observation exchange.

An exchange-backed reroute binds one approved native candidate, account,
destination and point. A direct or scripted request under that policy must
satisfy the same binding. A mismatch, stale point or exhausted permit
refuses the request. An independent economic move cannot be used to inject
a physical command. Replaying an acknowledged command requires the same
run, origin, command ID and inputs. Return its recorded disposition.
A caller, script or native operation cannot claim another origin's
acknowledgement even if it asks for the same route. Conflicting inputs
fail. A rejected or
superseded request cannot spend a permit. Record the origin, command ID,
source point, requested and effective tick, admitted route, disposition,
native receipt and resulting measurement when present. A failure after
native commit remains visible and cannot be retried as a new exchange.

### Event projections

A qualifying observation commits a native exchange only after physics
accepts the measurement and the authored predicate accepts the event.
Run identity, event identity, entity, measurement, effective tick,
native law, point and receipt bind one event. Keep a single native
history. World-specific questions select the qualified event type.
Two event types can use the same measurements and have distinct predicates,
native effects, vocabulary and evidence. A measure must refuse a history
with an incompatible binding. The viewer renders the applicable event terms
and receipts. A display label cannot change an event's type.

Keep one observation contract from the solver to the retained recording
and Earth. Use an observation link and observed tick in vehicle and pose
data. A name such as `cargo` in a vehicle package identifies a physical
part. The host cannot infer a delivery from that name. The solver reports
ground contact, distance, velocity and consecutive settled ticks for the
selected part. It has no knowledge of a delivery, inspection, account or
law. Keep the physical admission gate for every world. The authored
predicate can narrow that gate. The event's qualified type, entity and
label come from the admitted binding. Capture them once for live and
retained views. An ordinary tick with no new event remains observable.

Give a viewer the measured tick and event label for navigation. Use
generic navigation when labels are mixed or absent. A playback cue can
point to an event. Only a fresh authorized native history read establishes
its receipt, origin, account effect or eligibility as a fork boundary.

## Scenario input and Rhai

The [scenario contract](src/nexus/mod.rs) admits one to four distinct vehicles,
1–3,600 physics ticks, a required `world`, and optional `geographicAnchor` and
`ground`. Each vehicle supplies `entity`, `vehicleUrl`, `startXzM`,
`destinationXzM`, `cruiseMps`, `arrivalRadiusM`, `settleTicks` and optional
`properties`. Distances are local metres, Y is up and north is −Z. WGS84
anchor coordinates place that local frame. The anchor does not change the
solver ground.

| Entry point | When and what it does |
| --- | --- |
| `scenario()` | Returns the bounded setup map. Only setup may use caller-authorized `fetch(url)` and `describe_vehicle(url)`. |
| `qualifies(distance_m, speed_mps, settled_ticks)` | Returns a boolean for the world's arrival criterion. Only an eligible physical measurement can qualify. |
| `on_tick(tick, vehicles)` | Optional. Runs after each completed step from tick one. |
| `on_observation(tick, vehicles)` | Optional alternative to `on_tick`. Runs once after all newly qualifying entities on a step have committed their exchanges, including simultaneous observations and a terminal step. |

Only one hook name is allowed, with a callable two-argument entry. A tick
callback sees ordered vehicle records with `entity`, `distance_m`,
`speed_mps` and `observed_this_tick`. It returns `()` or one reroute map
with `entity` and `destination_xz_m`. This return field uses snake case.
The setup map instead uses `destinationXzM`. Callbacks have no setup effects
or I/O. They cannot mutate solver or Axionomy state directly.

The stepper considers an admitted caller action first. It may apply independent
direct routes at the next step in caller then script order. A permitted caller action
on the same vehicle supersedes the scripted action. Caller and script each have a
128-action budget. The recording retains applied changes and separately
records script decisions at their source tick with their stable command ID
and `applied`, `superseded`, `refused`, `runFinished` or `limitReached` disposition.
A terminal callback request cannot produce another physics step.

### Rhai context discovery

The run Task, its fixed context and the synchronous validator register together
through the [SDK Rhai contract](https://github.com/VeoveoAI/veoveo-hub-sdk/blob/main/crates/veoveo-hub-sdk/DESIGN.md#rhai).
The run descriptor carries the context URI and validator tool name in
`_meta["ai.veoveo/rhai"]` when all three routes are visible to the caller.
Clients follow the names as listed. Setup and the observation predicate are required entry
points. The two optional callback entry points are mutually exclusive. The
validator reports compilation and entry-point diagnostics through the SDK.

The [Rhai context endpoint](src/nexus/script.rs) describes signatures, phase
effects, setup functions and validation. The compiler checks a bounded 128 KiB
UTF-8 script and its entry points without running it. Admission evaluates
setup under explicit operation, depth and size bounds. Only admitted static
modules can supply imports. Free filesystem or network resolution is disabled.
`fetch` reads up to four 64 KiB UTF-8 setup bodies. Model discovery may read
descriptors as the caller and does not instantiate a guest or GPU world.
Every admitted setup read contributes to the input digest binding. Tick and
observation hooks use restricted engines with their own quotas.

Use the [embedded Rhai runtime](https://github.com/VeoveoAI/veoveo-core/blob/main/platform/rhai/DESIGN.md)
for the same limits, binding inspection, diagnostics and compilation
policy across setup and callbacks. Supply setup reads only to setup.
Check local helpers transitively, validate the entry arities and reject
incompatible alternatives without evaluating the program. During admission,
resolve approved module sources to pinned bytes under the caller. Initialize
modules without host effects. Physics and after-step callbacks receive
their own limited engines, without access to a clock, setup bindings or
any external module source. The runtime supplies the execution evidence.
The native host verifies the type and range of each returned result before
applying it to an admitted capability. Setup has 300,000 operations.
The predicate and each after-step invocation have 10,000. Static entry
analysis checks local helpers and imports. A scenario file's top level may
contain only literal imports and function declarations. Resolve module
paths in the scenario's own logical pinned folder, or at an explicit
immutable Lore file path. Disallow impure module initialization and
implicit resolution. Bound the closure to eight modules, eight levels
and 512 KiB. The import resolver receives only the checked source bytes.
Native setup is the only engine with the setup functions.

Give setup 300,000 operations. The observation predicate and after-step
phases each have 10,000 operations per invocation. Bound the imported
closure to eight modules, eight levels and 512 KiB in total. Retain
the common script receipt with the native module source receipts and
input digests. Reuse only the pinned, admitted module set for the tick.

### Scenario ground

The optional [ground grid](src/api/ground.rs) supplies `originXzM`,
`spacingM`, `columns`, `rows` and `heightsM`. Columns advance along +X and
rows along +Z. It covers two to 32 samples per axis at 0.5–10 m spacing.
Heights are finite within ±2 m, with grade at most 1:4.
The exterior ring is level at Y = 0 inside the ±105 m arena. Sim triangulates
each cell along a shared diagonal and joins the perimeter to the level arena
edge. Both Nexus placements and the local viewer use that definition. An
omitted grid means flat ground.

Launch placement uses the first vertical contact of the actual admitted
convex colliders, with 25 mm clearance for an assembly or 140 mm for a simple
chassis on the grid. The shared query caps the candidate terrain faces at
8,192 and refuses missing or unresolved coverage. Support and excessive
penetration checks apply to both placements. The sampled collider can
establish geometric clearance and placement. Earth renders its own surface
and places the same recorded poses under the anchor.
In the held local viewer the per-link inspector shows whole-collider vertical
clearance as well as the lowest point's distance to the triangle below that
point. Gap, overlap and unresolved results are geometric measurements. Tire
loads, persistent contact and Earth's tile alignment are separate questions.

### Model discovery and tuning

The [vehicle descriptor](src/api/vehicle.rs) lives in one `ai.veoveo.vehicle`
Wasm custom section. It identifies an ABI version, display name, version,
properties, controls, observations and optional docs, assembly and skill
links. The complete module's SHA-256 identifies its bytes. Display names and
versions can recur across publishers. Caller-authorized MCP discovery and
Rhai `describe_vehicle` expose the same descriptor and types, validating
metadata and export signatures without invoking guest code.

Properties have finite numeric defaults and bounds, stable author-chosen keys
and unique ABI slots. Overrides are per entity. Admission checks them against
the descriptor. The executor uses `vehicle_set_property(slot, value)` and
checks `vehicle_property(slot)` before solving. Read-only values must match
their declared defaults. A module without properties can omit both functions.
The [Wasmi host](src/physics_kernel/vehicle.rs) bounds memory, tables, stack and
instruction fuel, and admits no host imports or solver handles. ABI 1 and 2
can coexist in one shared world.

### Package-defined ground assemblies

| ABI | Shape and controller contract |
| --- | --- |
| 1 | A bounded chassis with a fixed cargo link. Required exports are `vehicle_abi_version()`, `vehicle_half_extent_m(axis)`, `vehicle_mass_kg()`, `vehicle_traction_n(tick, dt_s, distance_m, forward_mps, cruise_mps)` and `vehicle_yaw_torque_nm(tick, dt_s, heading_error_rad, yaw_rad_s)`. Tick and axis are i32. Physical scalars are f32. The host bounds the force and torque before applying them through Nexus. |
| 2 | A rooted URDF assembly with named links and motors. The host feeds typed route and named-joint measurements through `vehicle_set_observation(slot, value)` and calls `vehicle_step(tick, dt_s)`. Both return i32 1 on success. `vehicle_motor_target_rad_s(slot)` returns an f32 target that must be finite and within the authored motor and host limits. |

The [assembly importer](src/physics_kernel/assembly.rs) accepts an in-memory
URDF of up to 16 KiB, a unique rooted tree of up to 12 links and one box or
cylinder collider per link. It validates frames, positive mass and inertia,
joint names, axes and limits, fixed, continuous and bounded revolute
connections, and up to four distinct motor bindings. The model embeds its
URDF in `ai.veoveo.vehicle.urdf` alongside the controller, so one module
digest pins both. Mesh visuals
are stripped before primitive conversion and have no influence on collision.
The import preserves link origins and rotates the inertia into the link frame.
URDF forward +X, left +Y and up +Z map to Sim local −Z, −X and +Y.
Same-assembly primitive contact is suppressed. Ground and inter-assembly
contacts remain enabled.

ABI 2 route distance and speed use its declared `observationLink`.
Steering uses the driven chassis heading and measured motion. Named
joint angles and velocities come from the previous completed step. Live and
retained observations preserve a shared layout and a complete measured
link transform table per tick in addition to chassis poses. The host reserves
solver and recording capacity against the world and its maximum tick count.
An overflow invalidates the affected run instead of retaining a partial
position table as if complete.

#### Package-owned link visuals

An ABI 2 link can declare one optional rigid GLB visual with an authored local
origin. Sim resolves the relative path inside the exact package and checks
current source access, SHA-256, file and decode budgets. The
[visual validator](src/nexus/visuals.rs) admits self-contained static geometry,
materials and images, up to 4 MiB each and 12 MiB per package, without external
buffers, scene code, animation, cameras or lights. The recorded layout binds
the visual digest and local transform separately from the collider and pose.

Every visual read reauthorizes the native Task and package and recomputes the
digest. It supplies only the named member to the viewer, without module
bytes, source paths or signed storage URLs. The [shared link renderer](src/link_visuals.rs)
composes the origin once with the actual measured link pose and uses the
collider's render layers. The collider remains visible while a visual loads
or after an unavailable or withdrawn visual. Sim and Earth can still replay
an independently readable recording in that case.

### Vehicle guidance

A descriptor can cite a native MCP skill URI. Only the selected provider serves
that skill and admits its files. Sim returns the authored reference. It does not
scan repositories, synthesize skill addresses or activate content from a model.
The delivery example refers to an embedded guide served with this MCP.

## Run descriptions

The [SDK ontology extension](https://github.com/VeoveoAI/veoveo-hub-sdk/blob/main/crates/veoveo-hub-sdk/DESIGN.md#ontology)
pairs the status template with a description using the same run ID. Every read
requires the run read permission and native Task ownership at this deployment.
The subject is the status URI, typed as a PROV Activity and
`https://veoveo.ai/vocab/SimulationRun`. The description is generated on demand.

For a stopped run, use the same retained report selection as status, including a
completed publication retry. Reopen the report and the separately authorized
recording as the caller. Verify the report's run binding, the member's producer,
length and digest, and the replay's invocation, final tick and ground. Only then
describe the recording as a PROV Entity, Schema.org Dataset and
`https://veoveo.ai/vocab/PoseRecording`. Use [JSON-LD reverse properties](https://www.w3.org/TR/json-ld11/#reverse-properties)
to say that the recording [was generated by](https://www.w3.org/TR/prov-o/#wasGeneratedBy)
this run. The recording's `dcterms:isReferencedBy` points to the report that
identifies it. Both use the ordinary Artifact resource URI.

Register the SDK SHACL shape with target class `SimulationRun` and an
optional inverse `prov:wasGeneratedBy` path to `PoseRecording`. Use
the expanded terms from the same projection. A class diagram can show
this relationship before the person chooses a run. Only the record
read can establish which recording belongs to a particular execution.

The run status pair advertises this vocabulary-only shape on its ordinary
resource template. Its paired description retains the same no-store read
contract. Observation classes belong to the admitted world and can vary by
execution. Retained evidence also relates different classes of native
records, reports, recordings and source revisions. The observation and wider
evidence pairs use the ordinary, unshaped description contract. Their
actual types and relationships are established by authorized instance reads.
The shared ontology discovery roles and native resource registry retain
these pairs and their existing identities.

No visible recording, an unavailable report or an inconsistent binding leaves
only the independently authorized run node. Omission makes no statement about
existence or a count. Denied runs yield no node. A person with only a recording
grant can still read that artifact and its own description without any Sim call.

### Eligible operations

Use `sim__run_actions` through the [action reader](https://github.com/VeoveoAI/veoveo-hub-sdk/blob/main/crates/veoveo-hub-sdk/DESIGN.md#native-actions)
to describe what the caller may do with the selected run. Check the current
Task owner, report and candidate point before preparing any arguments.
Each action identifies an existing, currently discoverable native operation.
Keep a choice only when the reader can establish its eligibility. The
reader uses separate bounded checks for optional comparison and native
continuation. The default Background continuation must pass actual
native admission. A stepped Browser parent cannot be continued with that
default, while its initial point can qualify. An absent review destination,
failed optional check or missing target permission withholds that choice.
The reader never opens a solver or creates a Task.

The subject is the admitted run status URI. Its retained revision is
the report Artifact ID from that status. Require the exact revision for
these choices, and the exact native point for a fork. Reopen the report
and verify the Task binding before offering a choice. Map the revision
directly to `report`, `childReport` or `parentReport` as appropriate.
For a continuation also map the point to `forkPoint`. Use the registered
SDK argument bindings. A caller can inspect or edit any additional native
arguments before sending the operation.

| Purpose | Existing operation | Evidence required now |
|---|---|---|
| Review a replay | `inspect_run` at the report and the Runs review link it supplies | A bound, readable recording with the correct producer, digest and replay input. |
| Compare a child with its parent | `compare_nexus_fork` at the child report | A verified fork and current access to both reports and recordings. |
| Continue at a boundary | `run` with the parent report and the chosen fork point | Permission to run, the native point, verified prefix, compatible inputs and current rights to use them. |

Reading choices creates no Task. A client may inspect the target's schema
and explicitly request one operation. The owner repeats admission from the
actual arguments and the current grants. A stale or guessed point cannot
be substituted for a verified boundary. A reader of the recording alone
has no access to the run or its operations.

### Evidence relationships

Use the selected, authorized history to project typed links to input
revisions, prior activities, measured events and their native receipts.
Page larger sets using the SDK's relationship contract. A fork is informed
by the parent execution at a particular point. A rerun may use the same
inputs while producing entirely new events. A parent report alone proves
neither physical continuation nor equivalence of event identities.
The same event can occur in several selected histories. The original run,
event reference and native receipt point determine its single origin.
Recheck each source of the edge before revealing its endpoints, counts or
citation. Keep the simpler run description available independently.

#### Inspecting the evidence

Keep inspection of a run's evidence separate from provider discovery and
the lightweight run status. Use one caller-bound native projection for
the history reader, its relationships and the portable export. Derive
it on demand from the admitted Task, the selected terminal report, its
recording, the history store and the actual source receipts. Do not
maintain an additional graph, registry of experiments or export store.

The resource `sim://runs/{run}/evidence` is the verified evidence for
a retained Nexus execution. Obtain its Task with the same admission as
status. Follow normal retry selection for the terminal report. Reopen
the actual report and members and verify the producing Task, IDs, byte
lengths, content digests and physical interpretation. Reuse the
current Timeline's checked ancestry and native origins, including the
point and measured tick of the fork. Keep an immediate rerun predecessor
separate from a physical fork. A link to a report does not give a
caller the right to read the producing Task. Check each required
ancestor as that caller and decline a partial proof.

Distinguish a definitive refusal from an interrupted or indeterminate
inspection at the native evidence boundary. Missing or denied Tasks,
source reads and members, an inconsistent immutable binding and an
invalid event origin give the same sanitized unavailable resource
refusal. A successful dependency response which cannot be decoded,
a provider or storage failure, credential or transport interruption,
inspection contention, an interrupted blocking projection or exhausted
deadline gives a generic internal error. Keep the typed distinction
through the report, history and source reads. Do not use upstream
error text to decide the class or return private failure details.
The two inspection slots and all current deadlines remain bounded.
There is no automatic retry or partial evidence result. An optional
recording check for display or for an independently verified observation
can still omit that member. A required recording in run evidence must
preserve the actual result of its access check. An unavailable optional
rerun predecessor does not prevent an independently verified execution.

Include the admitted logical and immutable contributing source receipts,
their roles, the bound model for each participant, observation meaning,
actual execution and instrument identities, exact member references and
the verified native event origins. Use the inputs for this execution.
Record the Sim package version and native Axionomy revision in the
report. For a Factory build, capture the immutable Lore revision at which
Factory synchronized the Sim source before building it. The build receives
that identity as `VEOVEO_REVISION`. Bind the checked nonzero revision to
the reporting executable, and write it as `executables.serverSourceRevision`
when the Task produces its report. The caller supplies no part of this
identity. A missing or malformed Factory revision prevents that build from
being served. A standalone build without a source revision states that
limit explicitly.

Project `serverSourceRevision` from the selected report into its evidence
and the corresponding software instrument in a portable export. Every
ancestor keeps the revision of its own producer. Never fill a gap from a
current deployment or a different member of the lineage. Carry only the
source revision here. Reading its repository still requires its own grant.
Keep the actual continuation fingerprint where the executor supplies it.
The package version, producer revision, physical executor and binary
fingerprint each answer a different question.
Check the selected recording here. An export reopens each ancestor's
own evidence, including its required recording.

Qualify the two authored worlds in one executable. Record the adapter
selected by the actual physical host, the immutable rover module and each
native opening. When saving local fixture products for another reader,
use the same exact bytes for each receipt and file. Serialize a report
once. A different indentation or field order changes its digest. Keep
test identities and outputs separate from installed Task results.

For a Nexus run family, page `list_runs` with `parentReport`. Verify the
parent and each candidate separately through the advertised run evidence
template. Use the report's native Task ID with the same MCP connection.
Match the participant and its `inputs.models` entry, including the exact
source and digest. A readable child report with unavailable evidence
leaves the model association unverified. The URDF selector rejects a Wasm
path before any source read.

Capture a model source slot for each physical participant in admission
order, including an explicit missing slot for inputs without a native
source. Preserve separate visual slots in participant and link order.
Repeated links may reuse the same checked bytes. Keep the source of each
use, including missing native inputs and distinct contributors of identical
content. Bind each slot to the matching
vehicle, model content digest and recorded layout. Check the same order
and cardinality against the admitted scenario and recording. Two identical
models can have different sources or grants. Neither digest equality nor
a later path lookup can recreate this association. Reopen the exact source
for each occupied slot and recheck the digest of its bytes under each
applicable scheme. Include these ordered bindings in the private admission
fingerprint. A digest without a checked source is insufficient for a reproducible
export. Do not supply a private fetch URL, command environment, signed
locator or unfiltered Task request. Preserve a missing source as a
limit on the evidence. Never invent a missing revision. The basic run,
report and recording retain their own access rules.

Each accepted event has a single native address
`sim://runs/{run}/events/{+point}`. The run here is the originating Task.
Pair it with `sim://descriptions/runs/{run}/events/{+point}`.
The point is the canonical Axionomy point of the actual observation.
Its colon is part of the native identifier. Both templates use terminal
[RFC 6570 reserved expansion](https://datatracker.ietf.org/doc/html/rfc6570#section-3.2.3)
so the typed address and the advertised pair preserve that colon.
Require exactly one path segment and the canonical native point grammar
in both directions. Reject alternate encodings, extra segments and
noncanonical steps. Clients discover the description through the
advertised pair. Its subject is the original event URI.
Check that the origin, native reference, measured entity, tick and
point agree with that Task's own retained event. A child cannot
relabel an inherited observation. Reopen the native receipt and its
support in the origin's history when the event is selected. An event
read can establish an authorized receipt independently of access to the
pose recording. Do not infer an event from a pose, label, action request or account balance.

Pair the evidence and event resources with read-only JSON-LD
descriptions through the SDK. Describe the evidence as a PROV Entity
with `dcterms:subject` pointing to the run and
`dcterms:references` to its checked products and events. Describe
the event as an observation of the actual qualified class. Use the
same `https://veoveo.ai/vocab/originatedIn` and
`https://veoveo.ai/vocab/appearsIn` terms as the delivery mapping.
An event in its own run's graph has both links to that run. Do not
scan every descendant to answer an event read. The selected child's
history establishes its own membership. Keep the native evidence
and receipt citations available independently of the picture.

For a run subject, the [relationship reader](https://github.com/VeoveoAI/veoveo-hub-sdk/blob/main/crates/veoveo-hub-sdk/DESIGN.md#concept-resolution-and-relationship-traversal)
can show incoming `appearsIn` for every event in that history and
`originatedIn` for those that originated there. Preserve the direction
on incoming reads. A verified physical child is `prov:wasInformedBy`
its actual parent. Its source revisions are `prov:used` only when
admitted and confirmed at the corresponding owner. An accessible
repository alone cannot identify a model. Check the actual revision
under Repo's contract before linking to an ordinary revision URI.
A missing optional peer or unrelated grant may omit that edge. Bound
optional owner calls across the request, deduplicate identical
revisions and keep independent local evidence usable. Report,
recording and snapshot are distinct products. Use `prov:generated`
from the activity to each checked product. Keep the lightweight run
pair's existing recording projection separate. Bind paging to the
selected subject and current authorized evidence. Reopen before
paging and reject a cursor after any change.

## Native history and outputs

The [Nexus stepper](src/nexus/physics.rs) issues one fixed-step command set
and consumes the actual measurement. After applying authorized moves and
updating measured positions, it checks upright support, route distance,
speed and settling, then the authored observation predicate. The first
qualifying arrival for an entity commits its bound native exchange. In
the delivery example this consumes one cargo asset and credits one
delivered asset. The station example has its own law and balances.
An entity that reaches the tick budget without a qualifying observation
receives no event receipt. The callback runs after the observations for
that tick have committed. Publish only the accepted effects.

The [ledger](src/nexus/ledger.rs) uses the native Axionomy ref
`runs/{task}/head`, event refs and observation facts. An observation transaction
binds the event's run, entity and exact measured tick to the observation,
exchange, point and receipt. Native CAS advances only the expected live ref.
An identical retry of a committed observation recovers the same point and
receipt. Reusing its identity with changed facts fails. Sim does not advance
a second semantic counter as another source of truth.

A settled arrival records the tick, the measured arrival and the bound
exchange together. Check the pose against the observation link at that
tick, the distance and settling interval against the admitted vehicle
settings, and the exchange against the replayed native receipt. The
measurement includes speed and ground support at the decision boundary.

Use the same native transaction for an observation or an accepted
economic move. For a selected move, let Studio resolve the candidate and
assess its exact exchange at the chosen point. Carry that typed exchange
to the ledger once. Apply it with Axionomy, then publish its step, live
head, event reference and facts together. A stale head invalidates the
assessment. Never evaluate the program a second time to reconstruct what
was admitted. An identical command retry can recover the original receipt
from the committed reference and facts even if an acknowledgement was lost.

An economic commit and a measured physical outcome are distinct facts.
A route acknowledgement requires the solver's measurement on the recorded
effective tick. A failure in between leaves the commit identifiable with
no asserted physical completion. A retry cannot spend the same permit
again. No external service participates in this step.

The [delivery knowledge example](../../examples/nexus-delivery/knowledge/index.md)
uses OKF for definitions and Apache Ossie for relationships, measures and their
mapping. It distinguishes the Task where an event originated from each history
that includes it. The model owns the two counting expressions. Sim supplies the
verified events that those expressions count.

For a Nexus report, `inspect_assets` uses the same caller-authorized
execution evidence as the run evidence resource. The report stores input
digests. The evidence supplies the original scenario's native contributor.
Match the Task, terminal report ID and digest, recording and scenario
digest before returning the exact source link as the definition. A missing
receipt, changed retry selection or refused read leaves the link unavailable.
Use the recording's canonical Nexus review when readable. A Nexus run has
no single selected robot and scene pair. Its individual model and world
inputs stay in the evidence resource.

Check a retained execution whose source is mounted at a different path,
a different terminal report for the same Task, changed digests and denied
evidence. Keep the report readable when optional source verification fails.
Reject a paired trial on a Nexus report. Neither the branch tip nor a
current project declaration can supply a missing execution receipt.

For a Nexus report, `inspect_timeline` accepts `includeEventOrigins` to resolve
the accepted observation events through the selected point, including their
qualified event types and the source of the event binding. This is an explicit
request because it reads the evidence of earlier runs. Ordinary inspection
needs only its own sources. The optional `eventOrigins` projection identifies
the selected Task, the admitted report and snapshot digests for each run in
the chain, and each selected event's original Task, native event reference
and receipt point. Within the installation and Sim provider, that triple
identifies the event across forks. The selected Task identifies its history.
An empty verified selection has an empty event list.

Start with the selected run's verified native history. Follow only an explicit
fork boundary, never a rerun's parent reference alone. For each run, recheck
Task ownership and its retained report, the caller's report and snapshot
access and the native point and receipt bindings. Verify the parent's digest,
Task, compatible inputs and shared boundary. The observations through that
boundary must agree on both sides. Resolve inherited events back to their
original Task. Filter membership by the selected point's native ancestors,
including itself. Equal ticks, entity names and segment numbers cannot prove
inheritance. Bound the walk by the native continuation limit and reject cycles.
Missing, denied or inconsistent evidence fails the requested projection without
returning a partial count or disclosing a denied source. The ordinary Timeline
remains independently readable under its existing permissions.

The required `world.economy` names a bounded native redb export or
standard single-file Studio ZIP, `initialRef`, `candidateSets` and optional
`effects`. The [package adapter](src/nexus/economy.rs) opens the verified
bytes in memory and installs the native opening point, declared candidates
and dependencies. It does not install unrelated history. The opening point
must be a step-zero economy with the rates and accounts the bindings need.
An omitted opening fails admission. An authored effect binds one exact
native exchange to one typed vehicle reroute. Native moves can also be
purely economic. Move assessment and apply cannot call a rate reserved
for an observation or change its protected balances.

### Delivery metrics

The SDK's [metric role](https://github.com/VeoveoAI/veoveo-hub-sdk/blob/main/crates/veoveo-hub-sdk/DESIGN.md#metric-role)
links `compute_metric` to `resolve_metric` and `inspect_timeline` under runtime
`veoveo-sim-delivery-v2`. Follow the tool names in the caller's listing. The
link appears only for a caller admitted to all three read tools. Each file
and report still needs its owner's current permission.

A definition names the caller's Lore `repository`, exact `revision` and the
repository-relative `path` of a Metric in the delivery bundle's `metrics/`
directory. A branch, latest selector, arbitrary URL or partial revision cannot
select a definition. Use the [delivery bundle](../../examples/nexus-delivery/knowledge/index.md)
as a worked example. Its OKF 0.3 Metric links to one Attested Computation.
The computation declares the supported runtime, typed report and optional
point parameters, unit, executor and consumer check. It selects a measure in
the Ossie semantic model. That model owns the counting expression.

Honor OKF `stale_after` on the index, Metric and computation. An empty or
null value sets no deadline. Accept an RFC 3339 date-time or a full date at
the start of its UTC day. A malformed value blocks resolution. The earliest
deadline applies to the whole definition. Return it with the resolution
when present and suppress a value at or past it, including when a deadline
passes between resolution and the consumer's final check.

Resolve each required file through the configured Hub's native Lore file
route as the current caller. Resolve bundle paths within the same pinned
logical root even when a file comes through a link. Check the root revision
and immutable contributing file location on every read. Record the logical
path, contributing repository, revision and path, size and SHA-256 of each
file. Use bounded reads with no redirects or external includes. A missing
or denied dependency makes the definition unavailable without revealing
which private input failed. A receipt conveys no access to a later call.

Sim admits the delivery history profile only. It checks the logical dataset,
key, fields and types, the mapping's two distinct binary relationships and
their ontology, and the selected computation and units. Its two allowed
expressions compile to distinct event counting over the whole selection or
only those events originating in the selected Task. An unsupported expression
or inconsistent mapping fails before execution. Sim never runs SQL, scripts
or code supplied by a bundle. It uses the same verified event origins as
`inspect_timeline`, including the selected native point, fork and rerun rules
and caller checks on every ancestor. Only a complete empty selection yields
an empty event set. A zero for new events can also mean every event was inherited.

The delivery profile is the only consumer here that requires the
`https://veoveo.ai/vocab/Delivery` event class in the Ossie definition.
The solver, command path, ledger and Timeline take their class from the
world. Carry the selected qualified event class and the immutable source
of its binding in the history projection, including at step zero. A
delivery measure cannot return zero for an empty inspection history.
After checking the retained Task and reading the defining source under
current access, bind `eventOrigins.definitionSource` to its logical pin,
actual immutable contributor, byte length and digest. The digest must
equal the selected event definition fingerprint. A new reader reopens
the same evidence and compares this complete binding, even for a
selection with no observations. Keep the source addresses out of the
shared recording and ordinary report.
Check the history's admitted class, binding and each selected origin
before counting. Recheck them in the independent consumer using the
freshly opened definition and history. The new evidence shape has its
own runtime identifier. Use a single runtime, source bundle and consumer
contract for this release.

The receipt binds the resolved definition and sources to the actual operation,
report, requested and resolved point, history Task, native sources and event
identities, unit and value. A trusted consumer reopens the definition with
`resolve_metric` and the history with `inspect_timeline` under current authority.
It independently binds the expression, compares all inputs and recomputes
the set of event identities before displaying the result as checked. A
client uses its own reviewed implementation of the referenced attester.
It never loads code from the selected repository at runtime. Failed or
unavailable verification suppresses the checked value. A fresh check proves
reproducibility. It does not establish that a particular past invocation ran.
Use fixed diagnostics for a stale definition, an incompatible profile,
unreadable definition sources and incomplete native evidence. Diagnostics
omit the location and identity of a refused input.

### Portable evidence

An export is a local, private copy made by the reader. Assemble an attached
[RO-Crate 1.3](https://www.researchobject.org/ro-crate/specification/1.3/root-data-entity.html)
under a new directory. Keep ordinary files beside `ro-crate-metadata.json`.
The metadata descriptor names the root dataset `./`. Supply the dataset's
name, description, export date, applicable terms of use and a
`conformsTo` reference to the
[Process Run Crate 0.6 profile](https://w3id.org/ro/wfrun/process/0.6).
Give that profile its own `CreativeWork` entry. Identify the selected
installation and provider so that local resource addresses have a scope.
Export confers no permission to distribute the contents.

Use the `https://w3id.org/ro/crate/1.3/context` context and an `@graph`.
The metadata document describes itself as a `CreativeWork` with
`about` pointing to the root and `conformsTo` pointing to
`https://w3id.org/ro/crate/1.3`. Put the process profile on the root
`Dataset`. Use a single ISO 8601 export date for `datePublished`.
If the owners supply no reusable license, state in `license` that the
export grants no additional rights. Do not invent a license or copy
the license of the simulation software onto data supplied by a user.
Link the root to the files with `hasPart` and to each execution with
`mentions`. Each execution has its own `CreateAction`, an `instrument`
identifying the actual software and its version, `object` references
to its inputs and `result` references to its products. Include an
agent or a time only when the native evidence and access allow it.
The action describes execution. Use the native Task state to identify
completion or failure. Keep a cancellation explicit without inferring
failure. Report the physical mission outcome separately. A successful
simulation can demonstrate that the vehicle missed its objective.

Use the reader's ordinary profile to open the selected run and its exact
ancestor chain. Require the permitted report, matching Task and native
snapshot for each retained execution. Reopen the referenced definitions,
programs, modules and observations as that reader. Fetch only the allowed
products and pinned inputs from their owners. Verify each content digest,
source pin, Task binding and fork boundary before committing the output.
Recheck source grants before making the final directory visible. A moving
head, unreadable required input, contradictory digest or incomplete chain
prevents a complete export. Return a bounded explanation without naming
a withheld participant. Omit inaccessible optional material and avoid
leaking a reference to it in copied metadata or native files. If a required
file embeds such a reference, withhold the export.

Use one `CreateAction` per execution, including the parent and its fork.
Each action identifies its instrument and version, permitted input
objects, results and recorded completion status. Use measured start and
end times only where the owner supplies them. Keep the native fork point,
branch ownership, accepted observations, inherited origins and computation
receipts with their actual inputs. Represent each included file once with
its crate-relative path, media type, byte length, original identity and
[SHA-256](https://schema.org/sha256) of the bytes written. Use a fixed
collection of generated safe names, trusted typed identifiers and bounded
lengths. Reject duplicate or escaping paths. Exclude credentials, access
headers, transient URLs and private session data from the crate and logs.

The local exporter is part of the reviewed Sim source. Run it on a
Computer with the ordinary installed CLI and a private output directory.
Select the installation, Task and matching report explicitly. Derive
the ancestry and inputs through the evidence resources. Verify any
requested measures with the local, reviewed consumer and current
definition and Timeline reads. Never load that consumer, a script or an
executable from a selected input. If the export contains program bytes,
copy them as inert data.

Use the native CLI for the caller's resource reads, tool calls and
immutable Lore sources. Confirm the expected repository and revision
on each fresh checkout. Select only the admitted files. Check logical
and contributing source identities and bytes even when the checkout
already contains the same content. Use Artifact's current download
contract and the Computer's standard transfer policy. Keep temporary
credentials in private transfer configuration only for that individual
operation. Do not follow a redirect or put a transfer address on the
command line. Delete temporary material on failure and success. Bound
the total number and length of files, working time and output bytes.
Reopen the evidence for each execution before publishing the local
directory. An exact identifier never means that the caller still has
access. Build in a new private workspace and publish to a fresh
destination without replacing unrelated files.

For each imported module identify the checked logical and contributing
files by native receipt. The private interpreter checks the original
locator against the selected contributor. Keep that locator out of the
crate. The digest of the full private script admission is an attestation
by the owner. A reader can check it against a fresh authorized admission.
An offline reader can independently recompute the included file digests
and compare the public module pins, but lacks the private locator needed
to reconstruct that internal digest.

An independent reader can open the crate without Veoveo, follow the root
to the executions, match inputs and products, and recompute the file
digests. A replay recording by itself cannot prove a measured exchange or
reconstruct the inputs necessary for a new execution.

### Retention and retry

Sim exports a closed native snapshot with its actual head, producer revision
and reachable event refs. It retains a separate pose recording containing
tick zero and the valid measured frames, immutable layout and ground, routes
and controls at effective ticks, delivery ticks and native point bindings.
The report binds the exact input and output digests, Task and placement,
outcome, lineage, native and physics facts, and any typed failure. It keeps
economic quantities as exact decimal strings. The recording format is
`https://veoveo.ai/formats/simulation-recording` and is bounded to 16 MiB.
The portable [recording contract](src/api/replay.rs) validates it without a
solver.

[Publication](src/retention.rs) keeps the staged evidence and upload identity
bound to the Task and caller labels. It publishes the report after its
members are verified and records the publication receipt. If this cannot
finish in the bounded window, `simulation_retention_pending` identifies a
stopped Task eligible for an explicit retry when its exact evidence remains.
`sim__retry_run_retention` uses the same frozen files and upload identities,
rechecks read and run rights, owner, stopped state and current publication
authority, and returns an already readable result if the receipt exists.
It leaves the original Task outcome intact. Reads and polling cannot publish.

Report, snapshot, recording, diagnostic attachments and source are separately
authorized objects. A readable report can show an unavailable Timeline
or viewer. A missing snapshot cannot use pose or report data as a substitute
native history. Some runs have only a diagnostic report. Distinguish that
from a valid measured run that stopped without any deliveries.

## Live observations and control

The Task publishes a bounded window of up to 120 consecutive frames at the
60 Hz physics clock with recent poses, exact first and last measured ticks,
geometry and ordered routes. The route window begins with the destinations
at tick zero and adds accepted effective changes. Waiting has an empty
window. A stopped read reauthorizes the Task's report and corresponding
recording, checks their digest and run binding, and returns at most the final
120 recorded frames. Without readable matching evidence, the stopped
window is empty.

Use the exact URI in Task metadata as the filter for `subscriptions/listen`.
After the acknowledgement accepts the URI, call `resources/read` for the
initial window. Read again on `notifications/resources/updated` for that URI.
Notifications signal a new read without promising every intermediate frame.
Clients use each inclusive tick range to detect gaps. The [live service](src/nexus/live.rs)
checks Task owner, labels, profile, deployment and run type. Viewers use
this contract by MCP resources or authenticated App-origin requests. Earth
calls Sim as the caller with its declared Sim permissions. Being allowed to
view Earth or read an Artifact does not by itself grant a live Sim
subscription or control.

A reroute needs a bounded destination, an active owned Task and a fresh UUID
command ID. It enters a run-owned bounded inbox. The stepper resets the
affected vehicle's settling counter and replies after the measured step uses
the new route. A completed observation remains committed. An identical command ID and
arguments can recover its applied result while active. Changing a request
under an existing ID, an invalid route or a stopped run is refused. Ending the
run resolves pending commands. The recording preserves the acknowledged
route and actual `effectiveTick`.

### Pose recording and replay

The read-only Bevy observer follows either executor through the same
authorized window. It never claims the Browser socket or starts a solver.
Holding and seeking move only the display playhead. Following returns to the
newest sample. If a held sample expires, the viewer identifies the unavailable
tick and can show the earliest remaining frame. A denied read clears poses,
routes and controls. When a valid final window is accepted, its bound report
offers a replay even for an older delivery outside the live range. The observer
learns the authorized replay address from the ordinary observation response's
same-origin `Link` with relation `related`. It keeps the MCP and HTTP JSON
window contract unchanged.

- **Sim in 3D** opens the authenticated
  [Sim app-origin viewer](src/playback/nexus_web.rs).
  It uses the [shared Bevy scene](src/replay_viewer.rs) with the recorded
  layouts, ground, poses and routes. Held replay can inspect and focus a
  vehicle, seek its measured ticks and play back without the solver. The
  camera frames the course inside the viewport above its HUD and fits the
  selected vehicle's actual bounds on focus. Hold, focus, resize and reset
  are view operations. The selected link's measurements clear on seek,
  playback, close or when the selection becomes stale.
- **Earth** opens a geographic run or recording using the existing
  [Earth simulation contract](https://github.com/VeoveoAI/veoveo-mcp-earth/blob/main/crates/veoveo-mcp-earth/DESIGN.md).
  Earth separately checks viewing and operation permissions. A geographic
  recording needs its verified header and the caller's Artifact grant.
  A live view needs the caller's live Sim admission. Following or replaying
  does not grant Earth scene editing or a reroute. Earth can show collision
  geometry with usable playback when it cannot read an optional private mesh.
- **Desktop Bevy** can open an authorized downloaded recording or follow
  the Task with the SDK CLI's stored local sign-in. Build
  [nexus-replay](src/bin/nexus-replay.rs) with `replay-viewer`. A local file
  opens without a Hub connection. The live mode takes the Hub Task handle
  and uses the same authorization as the browser observer.

The Browser executor exposes replay actions only when its terminal status
resolves a currently readable report and verified recording. It can offer
Earth when the geographic anchor is admitted. Opening a terminal executor
does not attach or initialize a world. The two view links reauthorize on
navigation. Optional visuals never alter the recorded pose or simulated
collider.

## Simulation Runs App

Hub hosts the [Runs controller](assets/runs.html) in its authenticated App
shell. **Recent runs** and **Projects** are the default browsing views. An
explicit **Simulation controls** view contains native launch, placement,
rerun, fork and move controls, plus cancellation and retry for the current
admitted Task. Opening that view or selecting its report, point, script or
Task context performs no mutation. Browsing the same report, inspecting
candidate offers, comparing or replaying its history remains read-only.
Agents and the controls view use the same ordinary native MCP operations.
A control operation must still pass current caller and native admission.
Only the Task handle of the page-created invocation authorizes its native
Task cancellation; reopening a run uses its current authorized status.
Browser execution uses the independent executor URI returned to the
original authorized caller. Report, Task, scenario and selected-point
changes, departure from controls and access loss fence stale actions and
offers. Keep the selected context and the live run's status when switching
between browsing and controls.
A return after a hidden page or a sustained window departure rechecks
current access. A trusted in-frame pointer gesture can transiently shift
window focus. Preserve its target through activation and avoid another
read for the same-frame focus bounce. If a genuine departure precedes
the gesture, recheck after activation and retain its current selection.
For Projects, clear old details and re-read the serving choices through
`list_projects`. Resume a definition only if its provider, deployment,
repository, branch, revision, declared roots and path still match. If the
choice changed or is outside the returned page, leave selection to the
reader. A pinned source opened separately keeps its exact coordinates.
Recheck an inspected source through `inspect_scenario` without turning
that bookmark into project discovery. Discard old inspection results,
including delayed replies and host notifications. On refusal keep a
retry and remove the previous details. Returning must never repeat
vehicle setup, change execution controls or launch work.

Use a host Timeline result to identify the report, snapshot digest,
recorded head and selected point. Check the identity against the report
and trial. On each embedded opening, read `inspect_timeline` with the
current caller before rendering frames. Matching a receipt does not
confirm current access to the snapshot. Within that open Timeline,
a verified enclosing history can focus another point in its ancestry.
A refused read clears the Timeline and leaves the independent report
available. Retry the same report, trial and point. Check a refused
snapshot and recovery after an earlier successful host result.

A host result for `inspect_assets` can select a retained report and trial.
The embedded App first reopens the report and reads `inspect_assets`
under the current caller before displaying any source presentation.
Its model links, thumbnail bytes and names may have lost their grants or
their serving publisher since the host obtained the result. An explicit
retry also makes a fresh read. A refusal leaves the report usable and
clears the previous presentation. Only the current report and trial can
supply assets when moving between Timeline points. Verify a held read,
a refused read and a successful retry after an earlier result supplied a
preview. None of these reads change the report or start execution.

While a separately opened pinned inspection stays visible, repeat its
exact `inspect_scenario` read one minute after the previous answer. Only
Sim can confirm that a replacement preview is still published and readable.
Leave unchanged details in place. Replace a withdrawn preview with the
newly authorized source details, including an unchanged execution pin.
On refusal, malformed evidence or a different source, remove the old
details and offer a retry. Use one read at a time for this check. Stop
when the reader leaves the inspection. Ignore delayed replies after
navigation, including a reply from the original host invocation. Do not
start a check in a hidden tab or from Simulation controls.

Exercise a nonfirst choice across return, a changed root, a refused
bookmark and a delayed reply overtaken by another selection. Verify that
an ordinary in-frame click causes no extra discovery. Check a visible
inspection through an unchanged reply, withdrawal, refusal and recovery.

Keep the raw scenario URL form secondary to a selected run's native
controls. Bring it forward for an explicit pinned-source or URL operation.

For a selected native run the **View ontology** action opens the
[Hub catalog](https://github.com/VeoveoAI/veoveo-hub/blob/main/crates/veoveo-hub/DESIGN.md#live-catalog)
at the current run's status resource URI. For a retained Nexus report,
**Evidence graph** opens that run's evidence resource so a person can
follow the measured events to their originating runs. The same report
can open its report and recording as separate Artifact records. Each link
names only its own record. A report is not authority to read a Task or a
recording. The catalog resolves each description again as the current
reader. The action uses top-level navigation through the existing App
host and preserves the selected report or Task when returning.

### Exploring a run

A person should be able to start with a run, see when its observations
occurred, and follow a point to its location in the family, its effects
and its evidence. Start with the caller’s recent runs. A selection in an
authorized link or an explicit project choice takes precedence. Use the
retained title, observation types, timing and parent point to distinguish
runs. Expose filtering and the run's family without requiring a launch URL.
Group or link runs only by verified parent and point identities. A shared
scenario, title, tick or receipt alone cannot establish ancestry. Identify
when more children may be available. Respect the caller's current access
when traversing or revisiting a branch.

Give the timeline the full width of the selected history. Represent elapsed
ticks on a labeled axis whenever their native mapping is available. Draw
separate tracks for simultaneous observations and for branching segments,
with a visible selection marker, meaningful labels and a keyboard equivalent
for pointer actions. Preserve an explicit native step view for histories
without a complete measured time axis. Distinguish an event inherited from
a parent, an accepted event in this run and a point that serves only for
navigation. Do not infer a tick or an origin from the order of events.

Selecting a point updates the inspection panel in place. Show the
participant, measured time, observation or command and the actual changes
to accounts or assets. Keep precision and units from the native projection.
Use labels and signs as well as color. Offer the available recording and
graph at this point. Keep source receipts, identifiers and raw details behind
explicit disclosure. Preserve the selection during resizing and late
independent reads. Report and access changes clear dependent data promptly.
Every path through history, comparison, evidence and playback is for
inspection and leaves the run unchanged. The explicit controls view may
use the admitted report and selected point as its native operation context.

### Native project discovery and immutable review

[Project discovery](src/projects.rs) uses selected MCP resources advertising
scenario entries or entry directories through the [Sim contract](src/api/publication.rs).
The program advertises its authored scenario sources and an OKF source
through the contract-only Ontology dependency. A project selection carries
the exact deployment and revision when several runners share the repository.
Reject ambiguous requests without an explicit choice. A root ending in `.rhai` names a single script. Other roots publish
direct script children. Use individual entries beside supporting modules. Nested libraries stay private
to discovery unless their own directory is published. A declaration
of files conveys no script host capability. Combine roots only for the same
serving project. Preserve the provider, deployment, branch and revision.
An ambiguous source cannot decide the availability of other projects.

Check the setup of a publisher with both a directory and a single scenario
entry. Both resources must be listed without advertising Rhai. Compare that
setup with the Sim server, whose registered script, context and validator
link establishes the host capability.

The OKF publication contributes the definitions role to server discovery.
Check the role independently from the reader's ability to list run templates.
Verify the published skill tells clients to keep the selection and limit
when following a cursor, regardless of inline Markdown formatting.

Exercise two runners serving different branches of one repository at the
same revision. A repository or revision alone cannot select a runner. Each
explicit selection must return its own entries and reject the other's cursor.

Project lists use [SDK domain collection paging](https://github.com/VeoveoAI/veoveo-hub-sdk/blob/main/crates/veoveo-hub-sdk/DESIGN.md#domain-collection-paging).
Sim pages the admitted directory by deployment and each selected project's
definitions by exact path. The default limit is 30, clamped to 1 through 100.
The SDK refuses responses that exceed its 8 MiB bound. Each opaque
`nextCursor` (at most 4096 bytes) goes back unchanged as `cursor`. Core
binds positions to the caller, effective limit and ordered result. Directory
tokens cover partial status and all admitted bindings. Definition tokens
cover the requested selection and the resolved binding including its roots.
Repeat authorization and selection on each request. A changed or missing
binding, mixed selection, malformed cursor or changed list requires a fresh
listing. Directory coverage can be partial while an explicitly selected
serving deployment remains readable.

The App offers additional pages on demand. A reader can open a definition
before reading later pages. Ignore responses after leaving a selection and
clear stale rows when a continuation fails. Check the exact last page,
reader and limit changes, withdrawal, repeated tokens and late replies.
Recheck the binding after native reads. For a missing historical preview,
require complete discovery and a unique serving project whose declared
directory covers both the model and its package manifest. A declaration
limited to a model's URDF subdirectory cannot authorize the parent package.
Never combine different roots to manufacture that scope. Use the retained
model's native file path for this check. Its contributor root can be `/`,
and a logical mount may place the same file at another path.
Keep the candidate name, revision and links private until Artifact and
thumbnail reads finish. Then recheck the same provider, deployment,
repository, branch, revision and roots. A changed or withdrawn publication
discards the whole candidate. Preserve a usable pinned presentation.
Explicit inspection and execution pin authorized sources independently.

Check a published package under a repository-root contributor, a model
outside that package with the same contributor, and a withdrawn or changed
binding while its preview is loading. Only the unchanged binding may supply
the newer display result. The input paths, digests and execution pins stay
unchanged.
Lore tags and branch tips have no activation effect.

The model card distinguishes the static thumbnail from an authorized 3D
link. A missing thumbnail never suppresses or contradicts a readable model.
For a pinned manifest and for a serving replacement, check each preview
against its currently readable Artifact ID, name, state, size, media type
and any declared source binding. An optional digest in a manifest binds
the actual bytes. Verify the bounded download before exposing that link
or requesting a thumbnail. Artifact upload metadata alone cannot attest
to those bytes. Keep the ordinary ID-only model read metadata-only.
The same checks apply when an extra gallery image accompanies a historical
model. Its separate source proof still covers the pinned geometry.

Check a readable model with an absent, matching and incorrect digest,
including incorrect bytes that agree in length with the claimed object.
Refuse conflicting source metadata, the wrong media type, truncation and
excess bytes. Suppress an unverified preview independently of its sibling.
Keep the authorized source, selection, recorded inputs and timeline intact.
Show the presentation revision beside the preview when Sim reports a
different revision from the pinned robot. Check both with the same native
model and no thumbnail, then remove the link and verify that the source
stays readable without a preview attribution.

The bundled example scripts use relative references. Commit their guest
modules, native packages and imported definitions alongside the scripts in
the same published revision. The publisher rebuilds them from the example
sources with the pinned tools before publication. A build in the serving
sandbox cannot add files to a caller's immutable Lore revision. Check the
shipped bytes using the vehicle and package readers and inspect each pinned
scenario through MCP. Never search another repository for a missing input.

### Browse a simulation before it runs

Selecting a published script or a direct child of a declared directory
displays the revision and source. Build the pinned URL from the exact
repository, revision and safe relative Rhai path returned by Sim. Encode
each path segment independently. The App imposes no directory convention.
A retained run can supply a missing replay path only through its recorded
selection and a unique matching input at that revision. Never infer it
from a familiar filename. **Inspect vehicles** explicitly asks
`sim__list_scenario_vehicles` for the pinned URL. The selected definition remains a pinned source. The explicit Simulation
controls action carries that exact URL into the controls view. A separate
start action or native agent call submits `sim__run`. A new selection clears obsolete inspection results.

**Runs with this script** matches a successful current inspection's scenario
digest against already readable Recent runs pages. This does not establish
identical model bytes, setup data, ownership or parentage. Related projects and
models use recorded native source identities. An exact definition bookmark can
specify `view=projects`,
`repository`, exact `revision` and `scenario`. The revision selector
identifies the pin without implying that a bookmark is currently serving.
On an exact bookmark, **Inspect pinned sources** asks
`sim__inspect_scenario` for the pinned model, scene and mission independently
of Nexus vehicle inspection. It does not search for another source, publish
a project or start a run. Repo Files and optional thumbnails authorize again
at their own destinations.

Check that a readable pin opens after a vehicle inspection refusal, that a
refused source remains unavailable and that a change of selection discards
late results from either inspector. Ordinary serving project discovery
continues to use only the selected provider's declarations.

### Reviewing a recording with native events

Open a retained report in Runs, then select a delivery or other native point
with a verified measurement tick. **Replay in 3D** opens the
[authenticated Bevy viewer](src/playback/nexus_web.rs) at `/review/{report}/3d`
on the Sim App origin and selects that tick. **Replay in Earth** opens the same
pose recording at that tick when the recording has a verified geographic anchor.
Playback or seeking changes the displayed sample. Browser Back restores the
selected report and native point.

Each viewer independently checks the bound recording and the caller's current
access. An unavailable recording leaves any independently readable report and
Timeline available. A missing mesh leaves the measured poses and collision
geometry available. If a native point has no measured tick, Runs can open the
ordinary pose recording from tick zero.

## Native Timeline review

The [history reader](src/history.rs) independently validates report and
snapshot authority, byte digest and producer. It opens the original native
store with `Store::from_bytes` and projects Axionomy Studio's package,
timelines, points and document. It recognizes the current producer and the
explicit previous producer allowed in the code. A read-only allowance does
not extend execution compatibility. Snapshot inspection is bounded to 32 MiB,
128 steps and a 2 MiB projection, with two concurrent native inspections.
Pure native Rhai view evaluation remains bounded by the engine. No decision
strategy or physics executes during inspection.

### Nexus delivery Timeline

A retained Nexus report's producer and recorded head must agree with the
exported Task ref where present. Each observation or move link checks the actual
event ref, native ancestry and observed tick. An observation also checks the
replayed native receipt. A run with no qualifying arrival has its valid
native initial state and any other accepted economic history. Tick zero is
the only initial physical sample. A native point without a proved measured
tick remains inspectable as history.

A successful `sim__inspect_timeline` can return a bounded `timelineUri`. The
link uses the configured public Hub origin and encodes the report and selected
point, with a resolved `trial` when applicable. Opening it reauthorizes the
report and snapshot. `inspect_run.reviewUri` is the authenticated full-page
replay link for the Nexus recording. The Runs App joins report, native event
and measured tick for **Replay in 3D** and **Replay in Earth**.

### Selected Timeline points and compact inspection

The [UI adapter](../../ui/README.md) uses the upstream Axionomy Studio
TimelineTree, exchange, receipt and ledger views.
The branch overview can visually condense tip-to-only-child segments while
keeping every true fork, label and exact native step. **All native segments**
shows the uncondensed tree. The exact-point tool returns history through the
requested point. The App may add the known recorded head for navigation only
after it verifies that the selected point really lies on that head's ancestry.
A point on an unrelated or speculative branch cannot acquire a recorded pose,
native ancestor or media cue simply because the branch is in the snapshot.
The exchange view displays the actual native effects and changed accounts and
keeps exact IDs and raw state inspectable. A failed native read leaves a bounded
retry action for that same selection.

### Rerun, fork and act

| Action | New state | Admission |
| --- | --- | --- |
| Replay | None. Reads a measured tick from an existing recording. | Current access to the selected report, recording and any requested view or mesh. A native selection needs its readable verified Timeline. |
| Run again | New Task, world and native root at tick zero. Records its verified parent report lineage. | Readable Nexus parent and original input digests. The owner can reuse the private scenario URL from an exact terminal Task on this deployment. A caller with a report grant and run rights can supply their own matching authorized URL. |
| Fork at this point | New child reconstructs the measured prefix, starts from the exact physical boundary, and retains inherited native history. | Original owned Task, readable report, snapshot and recording, current source access, exact pins and valid continuation point. A supplied URL does not replace Task ownership. |
| Fork and apply | Same reconstruction, then one chosen native action applied on the first real child tick. | Same fork checks, plus run and control, exact offered candidate and command ID. Reassessment at the boundary can refuse. |

`inspect_run.taskInputReuse.canApplyMove` describes the additional control
grant for an eligible owner's matching Task. The object indicates that Sim can
attempt to reuse its saved inputs. It does not expose a URL or guarantee that
sources still resolve. When reuse is unavailable, the App can offer
**Run again with URL** to a caller with run rights. Fresh authorization and
input checks remain authoritative on every submission.

Show **Choose a move** only at an eligible fork point with the control
grant and a nonempty list of native candidate sets in the retained
mission's `nativeEconomy.candidateSets`. The station inspection mission
has no such sets. It still permits an unchanged fork at its opening.
Use the declaration to decide whether to invite inspection. Read the
actual offers from the native owner for the selected point before a
choice. Changing reports, points or leaving controls clears any earlier offer. Browsing may inspect the same offered set without an Apply action. Do not
infer available moves from the mission name, observation type or a
permission alone.

A fork uses [reconstruction](src/nexus/fork.rs), not a physical checkpoint.
Fresh Wasm guests and Nexus state execute the normal fixed steps with retained
caller changes at their observed effective ticks and the original Rhai
callbacks. Sim verifies all reconstructed prefix measurements, native events
and routes before allowing new steps. A point inside multiple deliveries or
moves at one tick is eligible only when the complete physical boundary is
proved. A stepped prefix needs the original location and matching executable
and device profile. The native initial point can use either location if the
verified input and initial measured frame agree.

Consumed prefix commands and inherited receipts keep their ancestor
identities. An authored reroute pending on the boundary belongs to the child
once its solver applies it. The child has its own accepted moves, observation
events, snapshots and recording. It cannot rewrite the parent's report, native
refs or evidence.

Studio **Moves** reads an offered set and exact native point. **Apply** sends
the same program and a command UUID through `sim__apply_move`. The runtime
assesses the offered single exchange through Studio, checks the current
point and commits it through Axionomy. A physical effect must receive solver
acknowledgement and the native receipt binds the effective tick. A purely
economic move has no route effect. Identical retries return the original
result. A stale point or mismatched command ID is refused and the UI requires a
new deliberate choice. The fork form uses the same offer contract before any
world starts and rechecks it in the child. Offer discovery and command
admission share the remaining vehicle selection. Reopen the verified native
fork evidence and use the admitted scenario's vehicle order. Remove a vehicle
only when its verified observation names the exact native ancestor of the
selected point. An observation later in the parent's history leaves that
vehicle pending. A point within an incomplete same-tick receipt boundary
already refuses a physical fork. Check conservation of the remaining
observation exchanges against the selected native state, as in the advancing
worker. A candidate with a physical route must name a remaining vehicle.
The shared offer and command assessment excludes routes to an already
observed vehicle, while independent economic offers retain their native
assessment. The worker rechecks the physical route before applying it.
This command cannot manufacture a measured event.

### Browsing explicit derived simulation runs

Retained children come from caller-readable Artifact reports. A verified edge
requires the retained parent Artifact and SHA-256 and agreement with native
Artifact derivation. Active children come from the owner's ordinary Task
pages with that exact admitted parent. Both paths preserve cursors and
independent child permissions. The UI labels reruns and forks from their
explicit relation, shows a fork's actual parent point/tick and reauthorizes
it on navigation. A readable parent gives no access to another caller's
child. An open child appears as soon as the Task and observations can be
read. Completed rows continue to be discoverable as reports without reviving
old Task capabilities.

### Comparing two retained runs

The [fork comparison](src/nexus/compare.rs) uses both independently readable
reports and recordings and the verified bound fork origin. It compares the
same measured tick from the shared interval ending at the earlier last tick.
Each side keeps its execution mode, final tick, route decisions and
deliveries. The result includes measured tracks and per-entity differences.
A changed or missing recording clears the comparison. Both sides expose
native decision and delivery links only after their separate snapshot read.
Browser samples remain identified as caller-supplied.

The Runs App carries the selected comparison tick in the ordinary Runs link.
Back, reload and a copied link reopen the exact selection. Comparison can
open either recording in Bevy or Earth at the shared tick, with the normal
current read checks. A positive separation below 1 mm is shown distinctly
from zero. A shared sample does not certify equal surfaces, device histories
or a reproducible future trajectory.

## Factory source build

[openshell/run](../../openshell/run) builds this source checkout with its
committed Cargo lock and the `server` feature. The
[environment Dockerfile](../../openshell/image/Dockerfile) supplies the pinned
Rust and Rust-GPU toolchains, shader compiler, WebAssembly target and
matching wasm-bindgen CLI. Linux Background uses NVIDIA Vulkan in an admitted
Factory sandbox. The trusted executable can register before any physics
device is acquired.

The [crate features](Cargo.toml) keep `contract` available to typed clients,
`engine` for native semantics and retained point handling, `server` for
the SDK service and native solver, and `replay-viewer` and `replay-web` for
the optional desktop and browser renderers. Browser execution additionally
builds the WebGPU kernel. The source launcher builds the browser viewer into
the revision's writable build directory. The browser replay-only path can
run without linking the solver. Hosting installs the
[SDK TLS profile](https://github.com/VeoveoAI/veoveo-hub-sdk/blob/main/crates/veoveo-hub-sdk/DESIGN.md#tls-profile)
before initialization and keeps deployment keys apart from run scratch.

Use [the repository check](../../README.md) for the locked toolchain and
ordinary source tests. Synthetic observations test contracts, fencing and
economics. Hardware, confinement, current-caller access and deployed viewer
behavior require separate qualification in the plan and checklist.
