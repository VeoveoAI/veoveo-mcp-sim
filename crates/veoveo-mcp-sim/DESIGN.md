# Simulation server

The `veoveo-mcp-sim` component runs finite, caller-admitted Bevy and Nexus
simulations. Native Axionomy source compilation, Rhai proposals, economic
application and live-ref CAS own mission state. Sim keeps no second
authoritative mission state machine. The historical Isaac inspection mission,
worker protocol and retained report formats described below remain available for
historical evidence and semantic fixtures.

The `server` feature hosts the `sim` MCP service through the Hub SDK. Its sole
`run` contract admits a scenario URL or an authorized retained parent and
optional native fork point and move. The lightweight `contract` feature
describes the same request fields. Admission rejects worker and controller
inputs before allocating a Task and validates the authored candidate-set path
with Axionomy. The tool creates an owner-scoped finite Task with
`InterruptedIndeterminate` recovery. It uses core's Task store directly and owns
no PostgreSQL domain tables. The server installs the SDK's
[TLS profile](https://github.com/VeoveoAI/veoveo-hub-sdk/blob/main/crates/veoveo-hub-sdk/DESIGN.md#tls-profile)
first at startup. The semantic library remains usable
without server hosting. The `engine` feature owns the native Studio API point codec
used to put an accepted semantic point on the worker presentation boundary;
`server` inherits it through `engine`. This is the same native point spelling used
by retained snapshots and review, without requiring browser or server hosting.
External Bioma package fixtures use an explicit test feature.

## Bevy and Nexus delivery runs

Bevy and Nexus implement delivery runs in the `sim` service through the
`sim__run` Task entry point. Factory builds the checkout with
`--locked --features server` and runs that same executable. The `server` feature includes caller-scoped
package discovery.
The Linux Factory uses an NVIDIA Vulkan adapter through WebGPU. Its image installs
Rust 1.100.0, `cargo-gpu` 0.10.0 and the Rust-GPU compiler for its pinned Nexus
shader crate. The same Factory toolchain includes `wasm32-unknown-unknown` and
`wasm-bindgen-cli` at the version in the Cargo lock. Startup builds the hosted
server and browser viewer from the checkout. The compiled viewer belongs to that
revision's writable build directory. The server can register before acquiring a
physics adapter.
Only a background Task requests an adapter in the service's sandbox when it
starts a world. A delivery run names an ordinary HTTP(S)
`scenarioUrl`. Rust reads the bounded Rhai scenario and resolves its relative
vehicle URL against the scenario response's final URL. The run needs no
particular repository or package layout. A Hub URL can traverse Lore's
repository links as the caller. Sim sends the caller's Hub credential only
to the configured Hub origin and never follows redirects from that origin.
Other URLs are read without credentials. OpenShell owns network reachability.

### Execution location

The same `sim__run` Task admits a background or browser run. Background is the
default for unattended callers. Its worker enters the hosted GPU queue once
and keeps its position across Task cancellation and ownership checkpoints.
Only after acquiring a slot does it re-read the admitted sources and any
parent evidence as the Task's caller. The Task reports a busy GPU only while
its request for a slot is pending. A world accepts commands once its first
observation is available. Refused sources or cancellation during preparation
release the slot without starting a world. A browser Task attaches separately
and verifies its inputs without joining the hosted GPU queue.

An executing browser stays open for the run.
Its WebAssembly uses Bevy's WebGPU device and queue for the same Nexus world
initialization, Wasmi vehicle controllers, bounded URDF assemblies and fixed
physics step used by background execution. It negotiates at least 19,904 bytes
of compute workgroup storage before requesting that device. The shared kernel
submits one ordered step at a time and awaits the measured body and link poses
and joint state. The native FixedUpdate host waits for the same readbacks.
The browser's physics cadence is independent of canvas paint.

Sim remains the authority for caller and source admission, Rhai decisions,
route control, native Axionomy transactions and Artifact retention. The
executing page opens on the Sim App origin. Its one authenticated connection
attaches to the waiting Task after Sim verifies the run grant, Task owner,
deployment, task type and execution mode. Sim rechecks the admitted source
before sending the exact vehicle modules and physical configuration. The
browser receives no source credentials. Sim sends the next effective controls
and checks the returned measurement's tick, admitted vehicles and links, and
finite physical values. It computes speeds from consecutive positions and
derives physical arrival, settling and economic effects from the measurements
and its own rules. Tick zero matches the shared chassis and URDF placement.
The browser replies use an external JSON tag so the decoder reads decimal
pose components directly as typed numbers. The executing Wasm encodes the
complete measurement message and the page forwards it unchanged.
Sim may send up to twelve existing Step messages ahead on the same socket
when their effective controls are known and unchanged. After each accepted
measurement, the issue window ends no later than the final scenario tick or the
earliest possible delivery tick. Each undelivered rover needs at least one
more sample and at most one settling increment per sample. Sim uses the
smallest remaining settling count across those rovers as a conservative bound.
The delivery tick itself uses the old controls. The next tick uses the result
of the measured delivery. A scenario with `on_delivery` can use this window
through the first possible delivery, then Sim resolves any scheduled action
before issuing another step. A scenario with `on_tick` uses one outstanding
step even when the callback returns no action. Applying a pending callback
action, caller command or native move also uses one outstanding step. Fork
reconstruction without retained caller changes or native moves uses the same
window, capped at the selected boundary. Prefixes containing those effects
replay serially. Sim checks every reconstructed sample against the parent
before advancing its retained prefix.

When the live inbox has work waiting, Sim stops extending the window and
drains the issued ticks. A queued command can affect the first unissued tick.
Each measurement passes the existing validation and tick-ordered receipt,
publication and pacing path. Rejection or cancellation ends consumption of
queued samples. The browser serializes Wasm calls and bounds its Step queue
including any executing step. Malformed, out-of-order or overflowing messages
fail execution. Connection loss, device failure and termination discard
unstarted work and suppress late measurements.

Each articulated sample agrees with its root link and admitted joint anchors.
The server rejects a displacement above two metres per tick or penetration
more than a quarter metre into the admitted ground. These consistency checks leave
browser measurements as caller-supplied evidence. The browser has no authority
to post a native receipt.
Execution mode and the device compatibility ID appear in live status, the
recording and retained report, and in the viewer.
The Runs App's next-run location controls the next launch, including **Run
again** and either fork action. The inspected report and comparison show
the execution location of the retained evidence independently of that choice.

An executing tab that disconnects, loses its device or exceeds its deadline
ends the Task with the corresponding failure or cancellation. Observers use
the existing independent live observation channel. A missing or busy device
does not change the selected location. A run, rerun or fork selects its location
before it starts and keeps it through completion. At a nonzero fork point Sim
verifies the prior physical prefix with the original admitted modules and a
compatible executable and device at the parent's location. A fork of the
initial native point may use either location if the pinned inputs and exact
initial frame match, since the new world has taken no steps. Incompatibility
leaves a separate rerun available from tick zero. The Timeline marks a stepped
point's required location beside its fork actions before submission. Same-location
device compatibility requires the actual device at execution. Sim compares
a stepped fork's signed parent continuation ID as soon as it has the actual
build and device profile. The check precedes physical world initialization,
the browser world message and the first measurement. A mismatch retains a
closed `forkFailure: "incompatibleContinuation"` diagnostic in the failed
Task and its report. The Task summary and the retained report call this
**Fork refused**. Recent runs and completed children show the same label
when the current caller's authorized Nexus report has the typed refusal and
no physical result. Other outcomes retain their normal labels. The retained
refusal shows the selected parent tick when recorded and opens the readable
parent at its valid native point. Without a usable point it opens the parent
report directly. In Runs, a caller with run access can choose **Run again from
tick zero** on the refusal. The
new Task uses the parent's pinned inputs and the selected next-run location.
A refused fork produces no child recording, sample or device detail. Device
unavailability remains a separate failure.

The signed executor status describes its attachment as waiting, claimed or
absent, with terminal status reported separately. It derives attachment
from the live Task's existing one-shot claim slot. A Task without an eligible
slot can still be preparing. A consumed slot belongs to the first executor
until its live lease ends. The WebSocket upgrade makes the atomic claim.

The executing page checks that status before loading WebAssembly and again
before opening the socket after device startup. It waits for a preparing Task
within the attachment deadline. A claimed Task shows that another tab already
started it and offers the existing Task and live controls link. It does not
load Bevy, start a second world or poll for the claim to become available.
If another tab wins during startup, the losing page hides the viewer and
stops its panel. A socket that closes before opening gets one status read to
distinguish a competing claim or terminal outcome from an attachment failure.

The executing page names actual startup stages as it loads the WebAssembly,
initializes Bevy's device, attaches to the Task, constructs the admitted
world, and sends the first measured pose. It polls one Bevy App while the
automatic renderer initializes its WebGPU resources on the browser event
loop. Once plugins are ready, the executor finishes the App and checks
Nexus compatibility against the existing render device and queue. It then
starts the same App's window runner. Device admission can complete before
the first window update or presentation. The executor shows advancement once
it has measured a requested physics step. A failed executor keeps the measured
scene if it produced a physical sample. Before the first sample, failure hides
the empty scene and its layout area while keeping status, Task and retained
report actions available. Keep-open guidance applies while the page can still
execute physics. It disappears when execution fails, the Task is
terminal, or Sim takes over to retain the report. A failed attachment has a
closed diagnostic in the Task failure. An execution failure reaching retention
includes `browserFailure` in the report when the connection or physical
measurement classified it. This carries a phase, a closed code, and the
expected tick when known. Sim assigns the phase and tick. It distinguishes
initial evidence from later measurements and preserves the existing deadlines,
sample checks and caller authorization. Peer error text and device details are
absent from these diagnostics.

The stopped executor offers **Replay in 3D** from tick zero when its existing
authorized terminal status identifies a readable report and recording member.
The status uses the inspected report's admitted recording. It offers **Replay
in Earth** when the same bounded header check as `inspect_run` verifies a
geographic anchor. Sim replay opens on the same App origin. Earth opens through
the canonical App entry on the configured Hub. Both destinations independently
check current access and the recording. The retained report link still opens
the Timeline, and the Task link drops its live-controls label when execution
stops. Opening an already terminal executor shows these actions without
loading a world or attaching a socket.

The executor and independent live observer share their observation-window
controls. They describe hold and follow while the run is active and stepping
within the final window when it stops. A delivery cue outside that window is
disabled with an explanation until an admitted recording is available, then
opens Sim replay at the actual delivery tick. A cue inside the window uses an
exact seek so an expiry between clicking and rendering cannot select a
different sample.

The independent observer uses its existing Task and recording admission. When
the HTTP observation request validates the terminal recording and projects the
final window, its response identifies the admitted report replay with one
same-origin `Link` of relation `related` and type `text/html`. The JSON response
and the MCP observation keep the same fields. After the observer accepts that
window, it can offer **Replay in 3D** from tick zero and open an expired delivery
at its exact tick. The viewer rebuilds the replay address from the report ID
and each replay request checks current access. The existing Task link leads to
the report when it is readable. Refused observations clear the replay action
and retire the displayed controls.

The existing device startup deadline covers loading the WebAssembly and
acquiring the render device. On expiry or page exit the browser aborts
assembly and releases any pending App. A late module completion can't
start the App or claim the Task. At the current, authorized waiting
attachment, an expired startup sends the closed `deviceTimeout` handshake.
Sim records device-phase `timeout` in the Task diagnostic. Missing WebGPU
or an incompatible device still sends `deviceUnavailable`. These startup
handshakes occur before world admission, and the timeout handshake is
rejected as a measurement. The page shows the corresponding diagnostic and
any readable report once the Task ends.

For Background execution, `serverGpu: "busy"` appears in authorized Task
and run status only while the live run is waiting for its solver slot. Sim
requests the native WebGPU adapter and device after obtaining that slot and
reauthorizing the inputs. Before opening a world or ledger, Sim rejects a
device that wgpu classifies as CPU software rendering. Other adapter classes
retain the existing device-request policy. A failed request or a CPU device
refusal gives the Background Task and its report the closed
`backgroundFailure: "deviceUnavailable"` diagnostic.
The stopped Task has no measured frame or new native receipt. Report
publication and retry follow the ordinary stopped-Task path. Authorized
Task and report views show the device diagnostic without driver details,
retaining access to any readable parent or derived reports. From the readable
failed report, a caller with browser execution available can choose **Run
again in browser**. The normal rerun checks the pinned inputs again and starts
from tick zero without continuing a fork or reapplying its actions. No Task
changes its execution location in place.

### Scenario input and Rhai

Admission records the SHA-256 of each exact input. Task execution uses its own
renewable caller authority and verifies the same bytes before starting physics.
Reports carry source digests; they do not carry signed URLs or credentials.

Rhai describes one to four vehicles in a shared world, gives each vehicle its
route, and supplies the delivery condition and optional WGS84 frame.
Its bounded UTF-8 entry points are `scenario()` and
`delivered(distance_m, speed_mps, settled_ticks)`. A script's `fetch(url)`
reads bounded UTF-8 setup data as the caller. Each successful input is recorded
by digest. Module imports are disabled. Fetching ends before the first tick.

An optional `on_tick(tick, rovers)` runs once after each completed solver step,
starting at tick one. Alternatively, `on_delivery(tick, rovers)` runs once
after all new delivery exchanges are committed on a step with one or more
new deliveries, including simultaneous deliveries and the terminal step.
Validation and admission reject defining both hooks or omitting the
two-parameter entry for a hook name in use. In either callback, rovers are
ordered as in `scenario()` and provide `entity`, measured `distance_m`, `speed_mps`, and
`delivered_this_tick`. A delivery flag means its native exchange was already
committed at that tick. Both callbacks use the same bounded operation budget
and have no fetch or model discovery capability. A callback may return `()`
or one map with `entity` and
`destination_xz_m` to request a reroute at the next physics tick. This uses
the same route limits and validation as caller control. An invalid action
is a script error. One queued caller command is considered first at every
step. Independent destinations can take effect at the same step in caller
then script order. A caller reroute of the same rover supersedes the scripted
one. An action returned on a terminal tick is recorded as `runFinished`.
The recording's `authoredReroutes` names each action's source tick and stable
command ID, with `applied`, `superseded`, `runFinished` or `limitReached`
disposition. The caller and script each have a budget of 128 applied actions
per run. An applied action appears in the shared `reroutes` list with its
effective physics tick. A superseded action leaves the world advancing.

Each vehicle's separately
published core WebAssembly module has its own interpreter instance. Authors can
compile Rust for `wasm32-unknown-unknown` and serve the bytes wherever the
caller can read them. The ground-vehicle ABI uses scalar exports, no host
imports, and bounded memory, tables, stack and instruction fuel. Validation
happens during admission before the Task starts. The required exports are:

- `vehicle_abi_version()` returns 1 as an i32.
- `vehicle_half_extent_m(axis)` returns the distance in metres from the
  chassis centre to the face perpendicular to axis 0 (+X), 1 (+Y) or 2 (+Z).
- `vehicle_mass_kg()` returns chassis mass in kilograms.
- `vehicle_traction_n(tick, dt_s, distance_m, forward_mps, cruise_mps)`
  returns the forward force in newtons. The chassis's forward is local −Z.
- `vehicle_yaw_torque_nm(tick, dt_s, heading_error_rad, yaw_rad_s)`
  returns torque in newton-metres around world +Y.

Each tick is i32 and the remaining dynamic values are f32. The host rejects
model outputs outside the supported per-mass effort limits. It passes the
resulting wrench through Nexus's multibody force API. The free chassis has a
rigidly attached cargo link and makes contact with a fixed ground collider.
The model receives only the declared values. It owns no solver memory, file,
network or Hub capability.

Bevy's fixed schedule commands and steps Nexus, reads back poses and velocities,
and checks arrival against those measurements. Physics uses a local metre
frame, with east +X, up +Y and north −Z for a geographic scene. A viewer may
consume the same recorded entity, tick and pose independently of the solver's
schedule. A qualified delivery consumes an Axionomy cargo asset and produces a
delivered asset. The run records the stable rover identifier, event, exact
physics tick, native point and receipt. The native store atomically binds the event identity and
measurement to the exchange. Reopening this store can return the original
point and receipt. Reusing the identity with changed facts fails. Artifact retains the native history and
portable recording alongside the report. A route that exhausts its physics
budget without a valid arrival has no delivery receipt.

### Scenario ground

The Rhai `scenario()` map may include `ground` with `originXzM`, `spacingM`,
`columns`, `rows` and row-major `heightsM`, in the local metre frame. Columns
increase toward +X and rows toward +Z. The author can return this map from
the scenario itself or parse it from a text input read through the existing
caller-authorized `fetch`. Sim admits two to 32 samples per axis, cell
spacing from 0.5 to 10 m, finite heights from −2 to +2 m and an upward grade
up to 1:4. The outer sample ring is level at Y=0 and strictly inside the
arena. Sim adds one connected level ring from that perimeter to the
existing arena edge at ±105 m. It splits each cell along the same diagonal
with upward winding. This single static mesh supplies the collider and the
local Bevy ground. Without `ground`, the existing flat collider and replay
remain unchanged.

At launch, each vehicle keeps its authored yaw, upright frame and relative
link poses. Sim casts its actual convex colliders down against the bounded
ground triangles beneath their footprints. The first contact of any collider
sets the common vertical placement for that vehicle, with 25 mm clearance
for an assembly or 140 mm for a simple chassis. A shared level footprint
uses its exact height. Missing coverage or an indeterminate cast refuses the
placement. Nexus settles the vehicle on the authored ground after launch.
Admission uses the admitted URDF geometry. Simple chassis dimensions become
available when the existing controller instance initializes. Both Nexus
locations and the browser measurement verifier use the same launch
calculation. Sim bounds terrain work to 8,192 potential faces before
casting and requires capacity for the resulting contact rows on the actual
device. Sim derives geometric support and deep penetration from the same
primitive transforms and nearby triangles for background and browser
samples. The geometric support check retains the existing upright,
settled speed and delivery rules and requires a converged geometric query
to qualify support. The measurement describes geometric clearance. The
terrain surface covers
all legal reroute destinations and their existing margin. A sample outside
the covered arena is refused before it can establish a delivery.

The verified world message and the retained recording carry the bounded
ground definition once. The input digests bind its admitted values along
with the original scenario and any fetched bytes. A physical fork also
checks the retained definition against its freshly admitted source. Live
windows carry the same definition with their immutable layout and reject a
change across updates. Waiting or unavailable windows contain no geometry.
The local held inspector measures each geometric lowest point against the
triangle below its own horizontal footprint. The geographic viewer still
draws and measures its own map, using the recorded metre-axis poses without
adjustment.

### Live observations and control

For a Nexus Task, `tasks/get` supplies the live resource in
`_meta["ai.veoveo/sim-live"]`. `sim://runs/{task}/observations` carries the
run, metre frame, geographic anchor if present, current routes and up to 120
consecutive sampled ticks. A viewer can join at the newest sample. A recorder
can compare the inclusive first and last tick with prior reads to identify
missing samples. The bounded `routes` list contains the original destinations
at tick zero and accepted route changes through the newest sampled tick, in
application order. It lets a viewer seek to a pose and show that tick's route.
Artifact retains the full recording. The live resource is
private with no cache lifetime. A subscription signals when to read again.

Reads and subscriptions require `sim.runs.read`, and route control requires
`sim.runs.control`. Sim checks the native Task owner, data labels, profile and
deployment on every operation. A different selected deployment cannot read or
control the Task. Waiting Tasks have an empty window. After the Task stops,
the same read can return up to the last 120 consecutive frames from its
retained Nexus recording. Sim reads the Task's own report and recording with
current caller authority, verifies their byte and run binding, and projects
the recorded vehicle layout, geographic anchor, routes and delivery ticks.
Active observation reads use only the live window. A stopped Task with no
readable, matching recording returns an empty window.

`reroute_vehicle` puts a command in a bounded run-owned inbox. The solver
accepts a command before a fixed step and replies after observing that step
with the effective tick. The command is retained with the poses. A reroute
resets the rover's settled counter. A delivered rover stays settled. An
identical command ID can recover its receipt while the run is active.
Closing a run resolves pending calls. A live run advances at up to its
nominal tick rate independently of viewer playback and camera controls.

Two background Nexus worlds can advance independently under the default per-process limit.
Each has its own physics state, guests, observations, inbox, native Task
cancellation and Axionomy history.

### Pose recording and replay

The Nexus pose attachment uses format
`https://veoveo.ai/formats/simulation-recording` and names the run and its
fixed metre frame. It records the original routes, measured chassis poses,
applied reroutes and delivery receipts. Tick zero is the initial observation.
`api::replay` validates this format and exposes common posed entities, routes
at a selected tick and delivery events to consumers. It requires no solver.

A completed Nexus Task exposes its `poseRecording` Artifact ID in the
existing result and its members. `inspect_run` validates the containing
report as the caller and supplies the recording ID when its independent
Artifact read is admitted. A Nexus inspection describes the retained run
and exposes its authenticated browser review when the recording is readable.
The viewer replays poses in local metres without running physics or loading
terrain. It uses the recorded chassis or articulated collider geometry,
measured orientations, applied routes and delivery ticks.

The browser viewer and the optional `nexus-replay` desktop program share the
Bevy scene, pose clock, route geometry and camera in local metres. **Watch live
in 3D** opens the native Task's read-only viewer on the Sim App origin with
one action. The page and each bounded observation read require `sim.runs.read`
and the same Task owner, deployment and run type as
`sim://runs/{run}/observations`. It follows either execution location without
attaching to the executor, opening its socket or loading modules. A temporary
disconnect can rejoin the same run. A denied read clears the vehicle, route and
tick data. A stopped run points to the ordinary Task view for its retained report.
Live viewers accept measured terminal frames only when they match the run and
its observed layout and do not move the window backwards. Following shows the
latest measured tick and its deliveries. A hold or seek keeps its selected tick
while it remains in the window. An empty stopped response ends follow without
changing the last observed poses or confirming a final delivery.

The desktop opens the caller's downloaded recording or follows the active run using the person's
stored Hub SDK CLI sign-in. It looks in `VEOVEO_CLI_GRANT_DIRECTORY` when set
and otherwise uses the CLI's standard XDG or home-based grant directory.
For live follow it resolves the supplied canonical
Task handle through `tasks/get` and subscribes to that Task's authorized live
resource. The desktop retains the newest observed window. Playback and seek
control only the selected tick. During a live run a viewer can hold an
observed tick, seek inside the current window or resume the latest frame.
The subscription and physics continue during a hold. If the held tick drops
out of the window, the viewer shows the earliest available frame and names
the unavailable tick, until the user seeks or resumes. The renderer draws measured
chassis and link poses, routes and endpoints and reports the original delivery or
observed live tick. The desktop keeps its oblique perspective and fits the course
above the rendered status panel, with margin on each visible edge. It includes
chassis and link collider bounds, including collider offsets, and every recorded
sample and route endpoint. A seek or normal playback keeps that recorded course
framed at the same distance. During live follow the bounds expand when newly
observed poses or destinations need room. The camera uses the latest physical
target and status panel size after a resize. It uses Reinhard luminance tone
mapping, which works with the viewer's Bevy features without texture lookup tables.
Geographic consumers use Earth's geographic anchor and
floating-origin placement with the same observation and recording formats.

### Model discovery and tuning

A ground-vehicle module has exactly one `ai.veoveo.vehicle` WebAssembly custom
section. Its UTF-8 JSON descriptor has `abiVersion: 1`, the model's name,
version and description, the fixed ABI control and observation sets, and a
list of properties. Model identity is the SHA-256 of the complete module.
Names and versions are display data within the authorized package. The same
name may occur in multiple packages.

Properties have unique, author-chosen machine keys and integer ABI slots.
A descriptor names each property's type, unit, access, default and inclusive
bounds. ABI 1 supports finite f32 numeric properties. A scenario supplies
overrides as `properties: [{key, value}]` on an individual vehicle. The host
resolves keys through the descriptor and applies defaults and allowed
overrides through `vehicle_set_property(slot, value)` before solving. The module must accept each
setting and return the effective value through `vehicle_property(slot)`. For a
read-only property the host verifies its declared default through the same
getter and refuses a scenario override. A module with no properties needs
neither function. See the ABI table for the shapes and physical units.

Rhai setup can call `describe_vehicle(url)` to read the same descriptor
projection exposed by `inspect_vehicle` and `list_scenario_vehicles`.
It provides `abi_version`, `sha256`, `name`, `version`, `description`,
`controls`, `observations`, `documentation`, `properties` and `skills`.
Control and observation names use the MCP descriptor spellings. A documentation
entry exposes its `title` and `markdown`. A property's numeric default is
`default_value`, and its `tunable` flag describes whether it can be changed.
Each lookup reads the explicit model or scenario as the current caller.
Discovery validates the descriptor and required ABI export signatures without
instantiating a vehicle, invoking guest code or allocating a GPU world. Discovery
includes declared documentation. Optional `skill://` links point to existing
Veoveo skills whose own content readers apply their grants. A model cannot
create a global MCP tool, resource, skill, model listing or permission by
declaring it.

### Package-defined ground assemblies

ABI 2 is a selectable extension for mobile warehouse carts and cargo trailers.
ABI 1 keeps its current chassis, cargo joint, controller and wire output. The two
vehicle types can use the same scenario, URLs, fixed clock, Task, observation
resource and Artifact retention. The admission permissions and caller isolation
apply to every package, including one loaded through a private Lore mount.

The package embeds its authored URDF document in one
`ai.veoveo.vehicle.urdf` WebAssembly custom section. Its existing JSON
`ai.veoveo.vehicle` descriptor uses `abiVersion: 2` and names the model's
declared delivery link and typed controller bindings. The entire Wasm digest
therefore pins controller, topology, and descriptor together. The Rust author
may keep the URDF anywhere in their project and use `include_bytes!` when
building the module, as the ABI 1 example embeds its descriptor. A package
keeps its existing source URLs, properties, documentation and private skills.

URDF already describes named links, inertial tensors and their local frames,
collision primitive origins, joint parent and child links, zero-configuration
origins, local axes and joint limits. The ground adapter uses these constructs
directly. The existing Sim descriptor has no serializable rigid-body or joint
model. Nexus's Rust and Bevy descriptions express bodies and Rapier joints
using runtime handles and types, including Bevy entity references. They are
available for a host to build and observe the admitted assembly.

Sim admits a UTF-8 URDF document up to 16 KiB with a single rooted tree of up
to 12 moving links, one collision box or cylinder per link, positive mass and
a finite positive-definite inertia tensor. A cart authors its wheels as
cylinders and continuous joints. A trailer authors its drawbar as a bounded
passive revolute joint, and fixed joints can attach cargo. Parents, children,
delivery links and controller bindings resolve to unique declared names.
Link and joint names are case-sensitive ASCII with letters, digits, underscore,
hyphen or period and at most 64 bytes. Initial revolute limits must include
zero. The adapter validates the complete tree, positive primitive dimensions,
finite link origins and axis norms, and an envelope sized to the five-metre
margin between the legal route coordinates and the edge of the fixed floor.
That envelope includes each link offset along the path from the root and its
primitive radius, so the bound holds when the trailer articulates. Principal
inertial moments must satisfy the physical triangle inequality after the
solver's precision conversion. Normalize equivalent finite RPY rotations
before conversion. Passive joint speed and effort fields are nonnegative
model data; actuator effort and velocity bounds apply to explicitly declared
motor targets. Collision meshes, DTD and entity declarations, simulation
extensions, mimic joints and imported transmissions are outside this profile.
Bound XML nesting before the existing
URDF parser builds its tree. Pressure on a limit or an invalid configuration
produces an admission error before requesting a GPU or starting the Task.

Use `rapier3d_urdf::urdf_rs::read_from_string` to parse the bounded in-memory
document. After validating the parsed tree, pass it to
`UrdfRobot::from_robot`, the same Rapier converter used by Nexus's 3D
example. This preserves the validated document as the input to conversion.
The loader's direct string and file helpers combine parsing and conversion,
and mesh-enabled conversion can open paths relative to its supplied directory.
Compile without mesh features, remove visual declarations before conversion,
and give the primitive converter no resource directory. Preserve
link names and positions by disabling link squeezing. The host rotates each
authored inertia into its link frame with Rapier's mass-property transform
and applies it with zero-density colliders. The pinned URDF converter handles
the inertial translation alone. The host supplies the fixed ground, spawn and
contact settings. Use URDF's body-local joint axes and the loader's primitive
frames, including the cylinder's URDF Z axis. The Sim import profile uses
+X forward, +Y left and +Z up in the package's root frame. A proper rigid
rotation maps these to Sim's local −Z, −X and +Y before the scenario's start
translation and heading. The importer places the lowest collision extent
just above the ground. The host inserts the converted links and joints using
Nexus's existing pre-finalization APIs and keeps the named link-to-body mapping.
Same-assembly primitive contact is suppressed for this profile, while wheel
contact with the ground and contact between assemblies remain enabled.

#### Package-owned link visuals

An ABI 2 link may declare one URDF `visual` with a finite local `origin` and
a relative `.glb` `geometry/mesh`. Sim accepts static GLBs in the admitted
vehicle package only. Geometry, materials and images are self-contained in
the GLB, with bounded object counts, file sizes and decoded workloads. No
external buffers, images, scene code, lights, cameras, skinning or animations
are part of this profile. A visual is independent of the link's collision
primitive, inertia and measured pose.

Sim reads and verifies each declared visual as the caller at admission. The
admitted input digests pin the bytes for a run, retry and physical fork. A
native Lore file's validated immutable Content-Location is the base address
for its relative visual paths when available. Identical package reads within
admission share the verified digest while each vehicle consumes its own layout
and package budget. The
admitted Task keeps the exact package locator privately. View-facing part
layouts name the visual digest and the link-local origin. An admitted browser
world receives the same link digest table and derives the origins from the
same verified controller module. Measurements carry neither digests nor
origins. Missing visuals leave the existing primitive-only shape and recording
valid.

The typed `sim://runs/{run}/visuals/{sha256}` resource serves the same admitted
bytes during a live run and after it stops. A read checks `sim.runs.read`, the
current Task owner, deployment and run type, the requested digest's membership
in that Task, and current source access. It verifies the source and byte digest
again. A pose recording and a report confer no visual read on their own. No
source locator, guest module or transferable storage URL reaches the viewer.

The authenticated Sim app origin exposes the same run and digest lookup as a
no-store GLB response for Bevy's browser AssetServer. The desktop viewer
reads the typed resource with its existing Hub CLI grant when a Hub is
configured. Neither source asks for other package files. Bevy instantiates
the GLB's rigid mesh and material scene and tracks its recursive dependencies.
The shared link binding composes the authored visual origin once with the
measured pose at the selected tick. It mirrors the collider's render layers
onto all instanced meshes before visibility propagates, including after a
geographic depth setting changes. Its primitive remains visible while
the GLB is loading or after a refusal. The HUD identifies those states.
Historical recordings retain their original shape and meaning.
The `link-visuals` feature declares its Bevy ECS dependency directly so
Earth can compile the binding independently of the Sim server or replay viewer.

The descriptor binds up to four wheel motor names and integer slots to
declared continuous or revolute joints. Each publishes its target angular
velocity in radians per second and its maximum effort in newton-metres,
within the URDF velocity and effort limits and host bounds. A slot has one
joint and a joint has at most one motor. A trailer hitch can remain passive.
Before each physics step the host supplies typed route observations already
available to the rover controller, plus explicitly declared angle and angular
velocity readings from named joints. Position is in radians and angular rate
is in radians per second. Readings are measured at the previous completed
step, with the finalized initial pose and zero initial velocities for tick
one. The existing property setters apply once during admission.

The ABI 2 guest accepts each declared input through
`vehicle_set_observation(slot, value) -> i32`, runs
`vehicle_step(tick, dt_s) -> i32`, and returns each motor target through
`vehicle_motor_target_rad_s(slot) -> f32`. Success is integer 1. Values and
targets are finite f32, and the target must fit its declared and physical limits.
Discovery and run admission validate declared property values without executing
setters. The verified executable Task applies them once before allocating a
solver. The guest has a shared instruction budget for all observations, the step and
all outputs at each tick. It owns no host imports, solver handles or topology
mutations. After a valid guest step, Sim applies the bounded targets to the
finalized Nexus multibody motors before stepping; contact and motion are
measured from the GPU. A cart steers through its wheel motors. Route distance
in metres and destination direction both use the horizontal displacement from
the measured delivery link to the destination. Heading error in radians compares
that direction with the measured chassis heading. Forward speed in metres per
second and yaw rate in radians per second measure the driven chassis. Delivery
settled speed and the native Axionomy fact use the measured delivery link, with
the existing run, entity and event identities and the sampled tick. For settling,
the lowest measured collider bound must be between 0.04 m below and 0.08 m
above the floor and the chassis must be upright. This is a geometric placement
check. Powered and idle trials on the same ground and route qualify motor-driven
travel through the solver.

Sim adds the authorized assembly description to the existing MCP and Rhai
model projection. It exposes identities, parent/child joint relationships,
primitive dimensions, delivery link and typed control/observation bindings
with units and limits. Discovery parses the bounded URDF and validates
descriptor bindings and Wasm signatures before any guest or GPU work. Each
caller reads only their selected package or scenario.

Live observations and the retained recording share one typed parts layout,
containing link identities and each primitive's transform relative to its
measured link frame. Every sampled tick carries a complete table of GPU
body-origin transforms ordered by vehicle then named link. The common
contract projects those samples as `(run, entity, link, tick)` and keeps the
existing root poses, routes and delivery entries for route consumers. ABI 1
records continue to use the existing root-only shape. Sim admits an assembly
run only when its maximum root and part samples fit the recording byte limit,
and reserves bodies, collision pairs and multibody contacts before solving.
A capacity overflow invalidates the affected physical run. Viewers bind the
same static shapes to the selected real part transforms from live or retained
frames. The desktop uses metres directly. Earth places those transforms
under the existing geographic anchor with the same tick and clock, and draws
the same primitive layout in its private viewer. Hold, seek and dropped
samples use the existing live playhead rules. Viewers neither reload the
private vehicle package nor evaluate its dynamics code.

Qualification uses an independently published driven warehouse cart and a
cart with an authored passive cargo trailer. Check exact authorized inputs,
rotating wheels and steering on the ground, trailer articulation and joint
limits, delivery at the measured cargo link, and matched real part transforms
in both viewers on the same live and retained ticks. Reject malformed URDF,
unsupported shapes, invalid trees, excessive part count, external references
and illegal controller output through normal Task admission and execution.
Exercise changed wheel tuning with identical route and geometry, and confirm
independent modules in a shared world. Keep the ABI 1 fixture, recordings and
reference selection during this qualification.

### Rhai context discovery

The Nexus-enabled server's MCP initialization names `sim__run`, the scenario
context, the model inspection tool and `skills/list`. The same instructions
point to the embedded `run-delivery` skill for the scenario URL, Task,
TimelineTree, replay and acting workflow. The guide distinguishes Hub's Task
handle from the native run UUID used by Sim control and observation routes.
It shows how to inspect a selected native point and reopen or act on an
authorized child using the existing APIs. An authorized package is discovered in its own listing or explicit scenario,
since the initialization text is shared.

`sim://rhai/scenario` describes the actual registered Nexus setup engine.
It uses the `ai.veoveo/rhai` pilot context shape to present types and
functions from Rhai, entry points, phase-specific effects and the validation
tool. `validate_scenario_script` compiles bounded supplied text and checks
the `scenario` and `delivered` function arities without executing any script,
reading a URL or allocating a world. The delivery callback's result type is
checked by normal admission. Implicit module loading is unavailable.
The Nexus `run` descriptor links to the context in `tools/list` through
`_meta["ai.veoveo/rhai"].resourceUri`. Discovery includes the link when
the caller has both run and context-read permission. The same resource
through `resources/read` still requires simulation read permission.

### Published vehicle-package skills

A private vehicle package repository can opt into native Skills discovery by
publishing repository metadata `veoveo.sim.skills` with text `true`. Sim uses
the caller-readable Lore collection with that exact metadata value. It pins the
authorized default branch and finds authored `SKILL.md` files in the package
tree. The directory can be nested, within the scoped key's encoded size limit.
Sim omits a skill with an unrepresentable address or invalid manifest. Other
skills in the same source remain available. The authored directory, YAML name
and files retain the Agent Skills meaning. Discovery reads source data only.

The scoped package key names the publisher repository, exact revision and
parent directory of the authored skill directory. An exact skill or file
read decodes that key, rechecks admission of the publishing source as the
current caller, and reads the complete skill from the pinned native tree.
A scenario grant by itself supplies no permission to its linked publisher.
The namespace distinguishes unrelated publishers with the same authored
skill name. The key has no credentials or URL query. Arbitrary external
models remain inspectable by URL. A descriptor can refer to an existing
`skill://` address or declare `.../SKILL.md` relative to its own package.
For a relative published reference Sim uses only the trusted Hub's successful
`Content-Location` to identify the contributing publisher and revision.
The original scenario response URL remains the base for executable model
references. Third-party hosts can supply relative documentation.

## Authored simulation definitions

An ordinary simulation definition is a project-owned UTF-8 Rhai expression in
`scenarios/*.rhai`. The existing restricted native
`axionomy_authoring::program::Program` evaluates it in memory and decodes the
returned map into the same bounded simulation capability types used by admission.
There is no second definition DSL, JSON authoring path, project Python or alternate
execution host. Native authoring limits apply (five million operations, expression
depth 128, call depth 64, arrays 250000, maps 100000, strings 4 MiB), within a 128 KiB
source-file bound. The empty supplied module resolver admits no filesystem/network
imports; helpers must be defined in the selected expression. Native field and source
position diagnostics are retained internally. Existing typed path, asset, solver,
clock, finite-budget and caller-grant checks remain authority after evaluation.

Discovery, source inspection, launch and review use this shared evaluation path.
The raw pinned Rhai file is retained as its original InputFile address/digest; an
evaluated projection never replaces its provenance or follows a branch tip. The
selected native mission package keeps its existing package.rhai, definitions,
ontologies, laws, scripts, instances and tests conventions and semantic authority.
The default inspection source is `scenarios/go2-inspection.rhai`. A current Run
again preserves the exact source revision and authored path. Historical media,
reports and native histories remain independently readable. Old definitions retain
their original literal source links and stored selections; no legacy definition
parser, renamed path or substituted current settings are used. An omitted old
scenario is resolved only from its recorded input identity. Unsupported old replay
inputs fail the existing source/executable guard honestly. Source and saved-run Flat
panels display authored standing-command fraction and wheel-speed penalty weight
from the evaluated definition, including explicit zero; omitted values remain absent.

## Installed training capability and sealed inference

The Rhai-capable server may retain the existing sealed inference worker while a
separate development branch trains with a newer native implementation. Source
inspection still returns the authored settings. Execution of an explicit
`training.wheel_vel_penalty_weight`, including zero, requires the installed
WorkerIdentity to contain `veoveo_runtime_sim/wheel_penalty.py` in its verified
source digest map. RuntimeFacts verifies those actual immutable image files at
startup; neither a project field, a revision label nor an image-name allowlist
establishes this capability. The native ready receipt remains required to verify
the actual reward function, weight, clock and ordering after initialization.

Materialization rejects an unsupported authored setting immediately after reading
and evaluating the exact source, before staging its selected closure. This same
check runs during synchronous admission before a Task exists and during current
caller reauthorization before physics. An omitted setting keeps the existing native
baseline and omits the optional wire field. Read-only inspection does not apply an
execution capability gate. The source/runtime/controller/evidence guards and
ordinary physical criteria remain unchanged; a new Rust source revision alone does
not invalidate a walking report whose actual worker, engine and model still match.

## Run review presentation

Without an explicit report/point link, the initial review selects the newest
currently readable recording in the already-authorized discovery page, regardless
of completed, failed or cancelled mission outcome. If that page has no readable
recording, it selects its newest available report. Paging and explicit deep links
remain native and unchanged. No extra per-row source/metadata lookup is performed
to choose a preferred outcome or fill missing identities.

The selected row can use its already-loaded verified robot, environment and current
native project name. A paired selected row keeps both named roles from the
caller-readable retained selection, using independently verified participant
labels when available. Optional enrichment and list refresh must not replace the
pair with the primary robot alone. A partial projection keeps the other retained
role or the authorized listing label. Ordinary single-robot rows remain unchanged.
Other rows retain their available authorized listing metadata.
Opening a report does not automatically scroll past the picker/header. The native
Review recording action is a prominent, accessible primary control after independent
video authorization; actual playback remains the review's launch priority.

A failed selected-report read replaces the loading or previous-run content with a
neutral unavailable state and **Retry selected run**. Retrying is a user action on
the same report, trial, native point and pending derived/model lookup; it does not
choose another recent run, infer a denial cause or retry automatically. A newer
selection or navigation to Projects invalidates older success/failure callbacks.
The report read logs only a closed internal operation/failure class and a genuinely
typed upstream HTTP status or RPC code when supplied. Public refusal text and
current-caller authorization remain unchanged; logs contain no report IDs, URLs,
provider strings or credential material.

The selected run opens with a human-readable outcome sentence derived from its
accepted observations and recorded physics period. Its robot and scene selection
is a typed, read-only projection of the exact scenario bytes, independently read
as the current caller at the report's recorded native source address and checked
against its digest. The explicitly selected URDF and stage must also be read and
verified against their recorded digests. A mounted-library inventory or
caller-supplied Artifact labels alone cannot establish a selected chassis. A
report whose source is denied remains inspectable with generic robot/scene wording.
There is no latest-source substitution or source permission inherited from a report. A failed source projection names its sanitized component phase
(scenario, robot, scene or binding), and the view offers Retry assets under fresh
caller authority at the same recorded pins. A failed optional preview never
invalidates already verified source links. Optional work is bounded separately
and partial preview availability is explicit, rather than replacing the selection
with a generic missing-data result. Completed station missions
name A, B and dock and show elapsed simulation seconds. Failure and cancellation
name the actual last accepted outcome and partial progress. Missing accepted observations are described as unknown physical work, never as
proof that the world stayed unchanged.
Actual source-owned previews are independently authorized Artifact reads.
Pinned presentation metadata is used first when it has a verified display name
and at least one declared preview. A historical manifest that exists but omits
those fields does not suppress optional current presentation. The same source
repository's freshly authorized head may supply it only when the complete
recorded URDF/geometry/texture closure still matches. If current metadata is
absent, denied, malformed or changed, usable pinned presentation remains in use.
This never changes an execution pin, replay input or model identity.
Native
Thumb provides the small encoded image bytes after current Artifact admission;
the App never downloads a large source PNG as its inline thumbnail. Native USD
inspection identifies declared layers. Each contributing recorded layer is read
with current source authority before admitting a composed thumbnail, including a
thumbnail cache hit. Incomplete composition remains a measured map. Robot
thumbnail, orbitable model, selected URDF and scene links use native authenticated
view pages through the existing App bridge. A preview never grants source access,
and a missing preview is not replaced with a guessed drawing. Historical runs
without video show discrete measured stop/target geometry in metres, with any
connections explicitly schematic. Native Axionomy events stay in the primary
review flow. Task/invocation IDs, cleanup and raw provenance stay in collapsed
technical details.

Selected USD models use the existing native USD inspector and small thumbnail at
their exact authorized source repository, immutable revision and native path.
The inspection must agree with the verified root's address and source identity,
be complete, and name only contributing layers and non-layer dependencies
available in the recorded or selected source proof. Native layer-scope inspection
may list a texture as missing from its layer-only projection; such a named asset
is accepted only through the same exact pinned dependency proof used by admission.
Actually missing USD layers, unknown dependencies and truncation still refuse a
preview. Each additional dependency is independently reauthorized and
verified before displaying even a cached image. Missing or inaccessible inputs
leave the model's verified source link and recording usable without a replacement
picture. The same projection serves Projects, selected runs and historical cards;
it adds no per-model lookup or new render lifecycle.

Run-list rows, model cards and report headings contain long authored names within
their own grid/flex items. Names wrap, remain fully accessible and never expand
the navigation column across the selected report or hide its controls.
An unavailable portrait uses a compact message with its working source links;
only an image or the distinct in-progress read occupies an image pane.
The review's inner grid item may shrink to the viewport. A wide native history
SVG remains in its existing scroll container, with native keyboard step controls
unchanged. Decision-card tokens wrap within their cards rather than enlarging the
page. The App overrides these containment rules without changing native tree layout.
The App's scene containers use names distinct from native Studio CSS, keeping
the environment heading above a full-width map. Selecting a run brings its own
heading into view. A canonical Open this run action uses the existing native
`ui/open-link` App-page route with a report query, without modifying the parent
window directly. This presentation changes no run semantics, source pins or
retained evidence.

The shared review renderer supports navigation, body-motion and training reports
before optional asset reads complete. Its initial title uses the report's actual
selected scenario path, with generic family wording only when that identity is
absent. Motion draws discrete measured positions using the same map component;
training displays native updates/environments without fabricating a route.
Opening any supported family completes the normal render before starting
asset/history reads. Missing map identifiers must not stall media admission.

## Selected ordinary scenarios

### Browse a simulation before it runs

The review App offers **Projects** alongside **Recent runs**. A person can open
a readable project, choose a branch, and inspect a simulation before it has
produced its first report. The project chooser uses the caller's exact native
repository text metadata predicate through Hub. Repo activity supplies branch
names and tips; the initial branch is the native repository default.
Opening a branch resolves its revision once. The scenario listing, scenario
bytes, mission package, linked models and stage all use that exact revision
and the current caller's grants. Changing branches selects a new revision.
An existing report continues to open its recorded inputs.

For the selected project, the App lists the definitions in its `scenarios/`
directory. Choosing a definition shows the selected file and pinned revision. **Inspect vehicles** makes an
intentional `list_scenario_vehicles` call with its immutable Hub file URL
through the App bridge. The returned
entities, model descriptors and effective properties describe the authored
setup. Selection and URL prefill never evaluate the scenario or start a Task.
Inspection uses simulation read permission. Prefill and launch require the
separate run permission. Changing the selected source retires its pending
inspection and clears previously displayed details. Refused or malformed
results leave the exact pin and a fresh inspection action available. The
explicit **Use this pinned scenario with Nexus** action can fill the launch
field. A change or refresh of that project selection clears its unchanged
prefill. An edit transfers ownership of the value to the user. Direct URL
entries and retained run actions keep their own launch state.

After an explicit vehicle inspection of a Nexus definition or launch URL,
**Runs with this script** uses the inspected scenario digest and the loaded
Recent runs pages. A candidate carries its typed scenario digest only when
its retained Nexus report is readable to the caller. Matching bytes make no
claim about the project, parent, vehicles or other setup inputs. Refresh and
earlier-page actions use the existing caller-scoped list. An edit, selection
change or failed inspection clears this view. Leaving Projects discards its
pending vehicle inspection and leaves the selected definition ready for a
fresh request. Opening a match checks report access through the ordinary Runs
action.

Historical reports and exact historical tool results retain caller-authorized
source, model and package inspection. An empty selected branch states that no definitions supported
by this release were returned. It keeps the branch chooser and offers the native
Repo Files view at that exact caller-resolved repository/revision, without
scanning other branches or substituting a source pin. This lets a person read an
older branch's original files while choosing a current authored definition.

The ordinary App input `view=projects` without a source pin opens Projects before
or after initialization. It neither opens an unrelated recent run nor guesses a
project or branch from historical evidence. Existing repository/branch discovery
remains caller-authorized. Exact pinned definition inputs and native tool results
retain their existing behavior; subsequent explicit run navigation supersedes
this entry choice. An older in-flight Recent runs page also checks the current Projects
entry choice before automatically opening its first report; it can update the
caller-readable list without replacing the selected source view.

In motion review, the outcome sentence names the last committed check and the
measurement that a person can see in the recording. A failed forward check
shows measured travel along the starting heading and the duration of that
command. A comparison with a required distance needs a verified value from
the governing project. A rule implemented only in Rhai remains inspectable
through its pinned source. Selecting an observation uses its actual native
ancestor and the retained frame-time map.

Branch ancestry comes from Lore. A separately owned project's pinned link can
establish where its source came from. Sharing a model, a seed or the last push
author does not establish a fork or ownership. Related runs come from the
caller's paginated Artifact results. The App matches a project's own runs by
recorded repository, revision and scenario. Participant evidence and producing
training runs open through explicit retained references when present. Paging
does not turn a partial result into an assertion that no related runs exist.
Project discovery and inspection add no inventory database or authoring tools.

A pinned definition can also be opened through the existing App route with
`view=projects`, `repository`, exact `revision` and `scenario` query values. Hub's
ordinary Apps host forwards this explicit view input. The App makes one normal
caller-authorized inspection for that pin, using Nexus vehicle inspection on
a Nexus deployment and `inspect_scenario` otherwise, independently of the
sender's access. Ordinary run inputs without the explicit Projects marker do
not trigger this source read. Native inspection tool results reuse their typed
returned data instead. Duplicate view input for an in-flight link does not start
a second read, and a changed selection fences late results. The definition view
offers the same pinned URL through the existing open-link action.

Opening the App from a successful `inspect_scenario` result selects the exact
returned source definition in Projects. The view consumes the typed inspection,
including the SDK result-URI/metadata envelope when present, without repeating
that optional source/preview read. A result arriving before initialization is
held until the App is ready. A native source tool input selects its exact pin
while awaiting the result, without choosing an unrelated recent run or issuing
a second inspection. An explicit refresh remains a fresh caller-authorized read.
The pinned revision is shown as a revision, never a guessed branch name.

The same Projects renderer displays the returned robot, arena, governing source
and explicit source ancestry. Related runs use the already-authorized report
pages and retain pagination. Normal recent-run startup and native run-completion
results still select runs. A newer source input fences mismatched late source
results, and changing the selection invalidates pending project/read responses.
Refused or malformed results cannot populate a source definition. No new App
route, source inventory or editor is introduced.

`list_projects` uses Hub's caller-bound native repository metadata listing and
Repo's typed `activity` contract. It returns explicitly tagged readable
repositories, then branches, and freezes a chosen
branch through the existing Lore tree boundary before listing scenario paths.
`inspect_scenario` reads only that pinned scenario, its complete native Rhai
package and selected model packages. Native Flat training reads no USD. Other
definitions read the selected root and only the layers identified by the native
USD inspector, retaining the readable root if optional composition is unavailable. It does not admit a
Task, download controllers, initialize physics or manufacture a run report.
The same verified source projection used by run review supplies robot previews,
stage links and governing files. Each preview Artifact remains independently
readable. Optional preview or ancestry failures do not discard the verified
scenario. Identical pinned red/blue models share one verified projection while
retaining both team identities; distinct projections run concurrently. An `upstream-mission` link is shown only after the caller can read its
native pinned target, with its actual subtree; it is never execution input.
Related reports are matched from the existing authorized, paginated run listing
by exact project repository, revision and scenario. A partial page remains
explicitly partial. Opening a report preserves the normal report/trial deep link.

`run.scenario` selects a repository-relative authored Rhai source path. Omission selects
`scenarios/go2-inspection.rhai`. Selection is frozen into the Task admission,
retained report and replay arguments. The selected scenario names its scene,
robot asset and native mission source subtree. The report explicitly identifies
those selected bindings and the controller; a mounted library inventory is never
used to claim that a run used every robot it contains. Unrelated provenance links
are not executable project code and grant no implicit source read.

The `waypoint_navigation` capability preserves the original visit-stations
mission. `body_velocity` executes ordinary bounded native motion selected by the
project's Rhai. A shared native semantic bridge compiles the selected package,
opens its shipped `<package>/start` ref, creates one private live ref, and calls
its native `request`, `command`, `observe`, `halt` and `status` functions. The
project owns role/account names, order and pass criteria. Rust validates finite
bounded work and measured fields, fences invocation/sequence/native point, commits
the returned native exchange and performs CAS. It keeps no parallel score ledger.

A motion result includes actual elapsed ticks, start-relative displacement,
accumulated signed yaw, consecutive upright slow dwell, final pose/velocity and
adverse outcomes. Rust checks counts, poses, displacement consistency and finite
values before the project interprets them. A completed worker command does not
imply the project passed: Rhai can commit its ordinary failure exchange. Lost
unreported work remains unknown. Measured cancellation can retain partial work;
a lifecycle-only halt adds no invented observations.

Private protocol version 2 expands the existing worker, with the same confined
owned-child supervision. Same-invocation live camera products are retained only
after confirmed worker cleanup, using current Artifact authority and the existing
retryable publication mechanism. Video/capture/trace members remain independently
authorized, bounded artifacts. An absent or incomplete recording is explicit and
never replaced by illustrative footage.

## Source and authority

A mission is a native Axionomy source subtree. `source::build` compiles and runs its
economic fixtures in isolation, and native package export installs it into one
private store per invocation. The shipped initial ref remains immutable; the
adapter creates its own live ref. Rhai chooses the next request, without filesystem,
Python, network or physics callbacks. The engine applies each exchange before CAS
makes it authoritative. Only a successfully committed request is dispatched.

Caller-authorized, exact Lore revisions and their composed USD dependency closure
are admission inputs. The content project reserves `library/` for a native Lore
link. An absent link fails materialization; no Git symlink or vendored directory
stands in for an authorized native link. Filesystem composition preserves authored
relative paths. Scene prim names and coordinates are explicit admitted project
inputs. USD owns static scene composition; the private worker owns the live robot.

## Private worker protocol

The Rust contract defines JSON Lines over a private child's stdin/stdout. Protocol
version is an integer in the envelope. An invocation UUID identifies this
nonresumable world generation; monotonically increasing request sequence numbers
fence replies. The native Axionomy expected point stays in Rust, not in the worker.
Initialization binds an absolute materialized stage path, robot prim, waypoint
prim names, physics timing, controller input and acceptance gates. USD owns the
waypoint positions: the worker resolves their world-space translations from the
composed admitted stage and returns them in its fenced readiness event. Rust
requires this readiness before dispatch and retains the resolved positions with
their prim bindings in the report; it uses those same positions to check results.
A navigate
command names one bounded waypoint and physics-step budget. No policy-rate RPC
crosses this boundary. The worker's local follower and controller run the loop.

A result includes invocation, sequence, waypoint, outcome, completed physics steps,
accumulated dwell steps, position, orientation, velocity and arrival distance. Rust
rejects nonfinite or inconsistent values, excessive work, mismatched/stale replies
and duplicate consumption. Arrival is accepted only inside the declared radius,
below the stop-speed limit, upright and after the required dwell. Measurements
are validated reports, not proofs that physics was correct. Reported adverse
outcomes consume the pending request and remain terminal; an accident cannot be
rejected away by a success-only ontology. Malformed current reports require the
execution owner to interrupt the worker, not retry physical work blindly.

Elapsed semantic simulation time is exact completed-physics-step count, using the
bound physics period. It is separate from a wall-clock deadline. Cancellation and
interruption are operational facts; they do not fabricate unreported physical
steps. CAS commits and process messages are not one transaction and do not provide
exactly-once physics. An uncertain dispatch or worker crash is interrupted, with
no automatic replay or implicit recovery from latest source.

In an authenticated own-origin review, trial comparison and the four-trial grid
navigate through the existing local review route for the already validated report
and literal recorded trial IDs. They do not require the MCP-only review URI in
source-asset metadata. The destination reauthorizes the report, each selected
history and media independently. Embedded App actions still require their normal
caller-authorized asset result and its matching report/trial review URI. A stale
selection or an unknown trial cannot open a substitute recording.

Comparison distinguishes an unavailable recording/frame-map projection from an
exchange positively known to have no associated camera frame. A missing optional
media projection does not make an accepted physical observation semantic-only,
even if a separate current member-access check succeeded. The pane states that
playback or mapping is unavailable for this request and points to the existing
Reload comparison/Reload trials control. Positive semantic-only branches, refused
points and withheld members keep their existing meanings. Reload is explicit,
caller-authorized and does not seek or manufacture a frame. No underlying
transport or grant cause is inferred from an absent projection.

## Same-invocation native recording

The pinned worker records its actual live Newton model/state on CUDA and encodes
H.264 with NVENC. The ordinary navigation loop is unchanged. Private protocol 2
names its admitted navigation capability. The child closes and bounds its owned
compressed-only MP4 mux before normal exit. The server never manufactures a clip
from report poses and never transfers raw pixels for CPU video processing.

After confirmed owned-worker cleanup, before releasing scratch, Rust reads only
known recording files through directory-relative, no-symlink file descriptors.
Each file is regular, bounded, and copied atomically into the protected invocation
parent. Capture/frame-map clocks and counts are checked against the invocation's
physics period and accepted work. A recording can be finalized while the mission
failed or was cancelled. Unknown cleanup yields no claimed stopped recording.
Unavailable, partial or inconsistent capture remains explicit in the report.

The existing current-authority retention transaction publishes video and its
frame-time map before freezing and publishing the final report, under the same
original Task owner/labels and per-kind native Artifact idempotency keys. The
report references Artifact IDs and measured SHA-256 values. An ended delegated
Task grant is never reused: authenticated cancellation uses its current request
authority and can retry the same protected bytes. Sharing the report grants none
of the video, map or source members. The native App reauthorizes playback members.

## Native history and outputs

The private Axionomy store holds economic history, exact quantities, definitions
and live refs. A clean native export closes its destination before bytes are read;
an open database is never copied as a consistent snapshot. Semantic history alone
cannot resume physics. A resumable physical snapshot is outside this slice.

The report retains native points, mission outcome, exact recorded physics steps
and accepted physical observations. The execution owner must additionally bind
the admitted source closure, runtime image and source identities, controller
checkpoint/observation/action contract, seeds and output Artifact IDs. Source pins
establish traceability, not bitwise GPU replay. Synthetic unit observations prove
the adapter's semantic and fencing behavior only.

## Simulation Runs App

`ui://sim/runs` is this server's discoverable MCP App. Its self-contained
image-owned HTML uses the SDK bridge and talks only to Sim. Typed `list_runs`
and `inspect_run` query tools are App-visible and model-visible, following the
existing USD list/inspect pattern. Both require `sim.runs.read`. The existing
Task-based `run` is linked to the same App for an explicit Run again action.
Only Tasks started by that open App are polled or cancelled there. Historical
report Task IDs are provenance, not App-owned operational handles.

The selected Nexus-capable serving instance shows a scenario URL entry when
the App request is also granted `sim.runs.run`. That entry is available from
Projects and Recent runs, including for a caller without a marked project or
a retained report. The App validates the same
ordinary HTTP(S) URL shape as the scenario reader and passes only `scenarioUrl`
to the existing Task. The Hub App frame allows scripts and disables native
form submission. The Run button and Enter in the labeled URL input invoke the
same App action through the SDK bridge. The Task still rechecks the caller and
authorizes every source. Opening or filling the URL field does not read or
execute the script. A marked Lore project's selected pinned path offers an
explicit “Use with Nexus” action that fills the same field with the ordinary
immutable Hub file URL. The action does not infer backend from the file extension or require a
legacy inspection or controller. A valid, permitted host `scenarioUrl` opens an
independent launch in Runs using the same form. The main panel names the scenario
file and host as text and keeps the Recent list available without opening a
report automatically during load or refresh. The launch has no parent or fork,
and opening the link reads neither the scenario nor its vehicles. An explicit
**Inspect vehicles** request uses the same caller-authorized read and
presentation as Projects. A result stays bound to that URL and selection.
Editing the URL or navigating away clears the vehicle inspection. A pending or
active Task keeps its existing controls and placement. Project browsing and
historical inspection retain their caller-authorized read paths.

**Watch live in 3D** and **Follow in Earth** use the native run UUID from
the authorized live observation binding. Both actions recheck the active
Task and the same binding before opening a viewer. Task discovery and reopened
Run status advertise Earth eligibility while the current measured window has
a validated anchor. Local and initializing runs keep their independent Sim
viewer and live controls.

When the Hub App host advertises `ai.veoveo/app-location`, both live
actions replace the current Runs query with `view=task` and `task` set to
the verified native run UUID before opening the viewer. The host preserves
unrelated keys and creates no additional history entry for the replacement.
The explicit Task view ignores remaining report, point and model selectors.
Back uses the normal authorized Task reopen. When the Task has finished,
the same reopen leads to its currently readable report. The active list's
direct Task link still uses `view=runs&task`. The source query never contains a
page-owned Task handle or an executor address. Full reviews and older hosts
keep the normal link behavior. If the selection changes while reading the
binding or replacing the query, the pending action cannot open the viewer.

A retained Nexus report shows its actual mission outcome, final tick and
delivery entity/tick facts. **Replay in
3D** rechecks the selected report through `inspect_run` and opens its exact
server-issued `/review/{report}/3d` link on Sim's authenticated App origin.
The viewer opens held at the measured tick of the selected native point,
including tick zero. An unmapped point has no physical tick. If there is no
mapped selection, the viewer opens at the initial state. Pending or changed
selection cannot apply an older navigation response.
For either replay action, a Hub host advertising `ai.veoveo/app-location`
replaces `view` with `runs` and sets the authorized `report` and verified
`point` before opening the viewer. An empty point clears a previous selection
when there is no verified point. This report selection takes precedence over
any Task or model keys the host preserved. Back opens the report through its
normal authorized reads and focuses a saved point on the full retained
ancestry. Later deliveries remain selectable. Without the host capability,
the replay action uses the normal open-link behavior.
The recording actions sit directly under the selected tick and above the
expanded TimelineTree. Changing native points updates the tick and tree
without rebuilding or rebinding the recording actions.

When a successful Nexus Task supplies its retained report, Runs enters that
report’s loading state immediately and refreshes Recent runs independently.
The normal report selection guard preserves a newer user selection.

The browser page and its same-origin recording request require the current
caller's Sim App access and independent report and recording admissions.
The recording request checks its byte length, digest, original run, clock and
typed Replay format before returning the original bounded JSON bytes with
`private, no-store`. A selected tick is admitted only inside the measured
range. The viewer does not read the native snapshot, require a map provider or
receive a signed storage URL. The browser runs the shared Bevy renderer compiled
to WebAssembly with WebGPU. Its page owns the controls and same-origin transport,
and the Bevy app owns playback, perspective orbit, zoom, camera reset, exact
seek, and the metric scene. The page reports the tick and deliveries the Bevy
app is displaying. The server serves the generated glue and Wasm from the same
authenticated App origin, keyed by their build digest so a page uses a matched
pair. A client without WebGPU sees an explicit unavailable state. The same
native TimelineTree and its independently authorized snapshot remain available
if recording access is refused.

The browser replay, live observer and executor start with the full course in view.
Each vehicle row has a **Focus** toggle named for that vehicle. The camera
uses the selected vehicle's measured chassis or link poses and collider
offsets to frame only that vehicle from an oblique angle. It includes the
instantiated visual mesh bounds once the visual is ready, without scanning
its vertices. Cylindrical envelopes keep wheel bounds stable under spin.
Focus tracks the displayed sample when the clock advances or seeks and fits
the current viewport.
Orbit and zoom operate around the focused vehicle. Toggling focus off or
choosing **Reset view** restores the full course. The Bevy scene owns the
selection, and the browser reflects it on the selected button. Losing read
access clears the selection with the underlying scene.

When an admitted layout declares GLB visuals, the shared desktop and browser
Bevy scene lights them with one fixed front-quarter daylight source and a
weaker, cool sky fill. Geometry casts shadows onto the matte simulation floor.
The lighting is fixed in the run's local frame through playback and camera
movement. It applies while a declared visual loads or its primitive is shown.
It leaves the authored vehicle materials and recorded poses intact. Layouts
without GLB visuals keep the primitive scene's light and floor.

Replay loads the authorized recording and the matched Wasm bundle concurrently.
The page reports those loads and Bevy WebGPU startup separately. A delayed or
backgrounded page can still open when Bevy finishes. The loading notice yields
after Bevy prepares the scene's opaque draw pipelines and submits a window
frame with the ground and a recorded vehicle mesh. The ECS playhead status
alone does not dismiss the notice. A failed read, bundle or renderer has a
stage-specific message. During startup and playback, replay reports Bevy's
device and render failures without internal details and keeps Bevy's stop and
exit behavior. Reloading retries replay through the same authorized read and
never starts a Task.

In a held browser recording, **Inspect vehicle** shows whole-collider vertical
clearance to the authored ground for every link of the selected vehicle.
Boxes and cylinders use their propagated collision transforms. Over a level
footprint the primitive's exact lower extent determines clearance. Over a
graded footprint Bevy uses the same Parry downward cast as launch against the
bounded triangles of the recorded ground. The cast measures the whole shape,
including the uphill side. The table shows signed millimetres and marks a
gap, overlap, a displayed reading within 0.2 mm of zero, or an unresolved
query. These are geometric measurements. On wide screens the table and
selected-link details share a row. The replay-only browser build shares the
query without Nexus.

The selected link also reports its propagated pose in simulation metres and
XYZW order, and the ground height difference at its lowest collider and
visual points. These point measurements use the surface directly beneath
each point. The shared link binding samples the Bevy hierarchy after transform
and visibility propagation. It can express the same sample in a host-supplied
coordinate frame and keeps each lowest point's horizontal coordinates for
hosts that measure a surface there. A visual height comes from the loaded
mesh vertices in their propagated instances, including authored node
transforms. The details also identify the visible GLB, a visible collision
primitive or absent geometry. Whole-collider work is limited to changes of held
tick or inspected vehicle. Visual sampling follows the selected held link's
current appearance.
Closing inspection, resuming playback or losing the source clears both readouts.
The browser viewer uses its existing authorized recording and visual reads.

**Replay in Earth** is available when a selected report’s currently admitted
recording proves a geographic anchor. Selected `inspect_run` reads a bounded
header through Artifact after the independent member check and binds it to the
report and Sim-produced recording. It returns only geographic eligibility and
repeats the check on activation. An absent, invalid or unreadable header leaves
Sim replay, the Artifact action and the Timeline available under their own
grants. Lists, family lookups and internal replay reads do not probe headers.
The comparison uses the same eligibility from its fully verified recordings.
Earth reauthorizes and verifies the recording on entry. The pose recording
action opens the authenticated Hub Artifact item root, where Artifact resolves
its stored filename and checks the caller again. The separate full review keeps
its existing player and native Timeline actions.

Discovery reads Artifact's native caller-authorized JSON-media-type collection
(newest Artifact IDs first) with its own opaque continuation cursor, then selects
Sim-produced reports. It keeps no reversed or locally invented pagination order. This is a bounded page of
candidate retained reports, not a second registry or a claim that Tasks are an
archive. A page can contain no reports and still have a continuation.
Recent runs shows whether the loaded pages contain no reports, whether a read
needs to be retried, and whether the caller can load earlier pages. A refresh
supersedes outstanding list results. Newly retained report metadata names its readable scenario, participant and
outcome, derived from the actual report rather than the mounted library inventory.
Old reports are enriched through bounded, freshly authorized report reads (at
most four concurrently, a 20-second enrichment window per page). Unavailable old
details remain explicit; listing metadata is not an additional access grant. Each open independently reauthorizes the
report through the request-bound Artifact client, downloads at most 2 MiB, and
checks the native Artifact producer, report format, original local Task ID and
replay argument structure. Caller-supplied metadata alone does not prove Sim
production or qualification. Reports produced by another server are rejected.
Original cancellation reports may have no Task in their Artifact provenance
because the incoming owner's cancellation request retained them with its current
authority. Their original local Task ID remains in the report and metadata.

Native result entry preserves the result's selected report, trial and exact native
point. A preceding matching tool input can supply selection context; unrelated
or older results cannot reuse it. History-only entry resolves its recorded head
against the actual validated report heads rather than dropping the trial or
constructing ancestors. Explicit point selection is retained through initialization
and into the native review URL. A semantic sibling is resolved by the existing
native ancestry reader before its movie is selected, never by borrowing the
previous trial's recording.

`inspect_assets` includes the report Artifact ID already validated by that
projection. It is a current response identity, not a change to retained reports.
A result without that field can use a preceding matching input when known; the
App does not infer historical identities from URLs. Opening still performs normal
caller-bound report and member reads. A readable shared history does not imply
access to a selected trial's film, and partial media grants remain explicit.

A genuine host `ui/notifications/tool-result` for the app-linked `inspect_run` or
completed `run` result selects its report with a fresh authorized read. A pushed
Task ID alone never authorizes App polling of a Task started elsewhere.

The selected report exposes accepted observations, outcome and infrastructure
failures separately, exact input/runtime pins, retained member IDs and replay
arguments. Report visibility never grants its referenced snapshot, log, controller
or Lore inputs. Opening a member must authorize it again. No signed download URL
or bearer reaches the browser. JSON integers outside the browser's exact range
are refused rather than silently rounded. Exact native economic quantities remain
strings. Run again submits the report's typed pinned arguments to the existing
Task route, whose ordinary admission rechecks current source and controller access.
It starts a new finite mission, not physical resumption.

`inspect_timeline` independently authorizes the selected report and its referenced
native snapshot. It checks the snapshot's recorded SHA-256, bound and supported producer
Axionomy revision, opens its bytes with native `Store::from_bytes`, reaches
the report's recorded point, and projects native Studio package/history/document
responses. Snapshot inspection is read-only and bounded to 32 MiB, 128 exchanges
and a 2 MiB projected response. Native view projection may evaluate the stored pure Rhai view functions under
the engine's own operation/depth/allocation bounds. It invokes no decision strategy,
external code or physics.
After a successful inspection, `timelineUri` opens Sim Runs at that report and
verified native point. It uses the configured public Hub origin and includes the
resolved trial for a paired report, including the default trial. Following the
link rechecks access to the report and snapshot. `reviewUri` on the report still
opens app-origin replay. The optional Timeline link fits within the existing
response bound.
Blocking native store work runs off the async executor, with at most two native
inspections concurrently in this process. It has no cross-request authority cache.

The App uses unmodified native Studio TimelineTree, ExchangeView, ledger and
inspector components, copied from the pinned Axionomy source with hashes and its
license. The small Sim-owned React adapter connects those components to this
selected authorized snapshot's actual data. Selecting another genuine native
branch requests that exact native point from the same independently authorized
snapshot. The server checks that it belongs to the native package tree. The
selected semantic point stays distinct from the report's recorded physical
boundary; a speculative branch is not relabelled as live physical observation. A reproducible UI bundle is committed
as a server-owned static asset. The browser receives no redb authority and runs no
engine or background service. It never fabricates history from physical report
observations. A missing or independently denied snapshot leaves the physical
report inspectable with an explicit unavailable-history error.

A history projection that fails for a request uses a neutral did-not-load message
without inventing a permission, transport or storage cause. The opaque App can
retry just that native history query. The read-only app-origin page offers Reload
history through its existing page GET, preserving the selected run/point URL and
current independent authorization. It adds no fetch surface or new HTTP API.

## Admission and execution wiring

The run request names a project repository/branch or exact revision and a controller
Artifact ID plus expected digest. Admission freezes the project revision once and
resolves its required `library` mount through the Hub's generic authenticated exact-link
route. The target repository, revision and source subtree are independently
authorized as the current caller. A mount is not assumed to name the target root.
Additional declared project mounts are admitted only for actual selected USD
dependencies, as described below. Nested links remain unsupported and fail closed.
Tree and byte reads use exact revisions. The admitted file closure carries logical paths, native source addresses
and SHA-256 digests. Reauthorization during Task materialization prevents an old
admission or report from granting a later read. No latest-pusher materialization
or arbitrary Python from project content is executed.

A caller-bound Lore read answering HTTP 403 or 404 rejects initial admission as
invalid input with one non-disclosing message: an input is unavailable or not
readable. It does not identify the repository, path, missing item or denied grant.
Unexpected transport, upstream status and malformed-response failures remain
internal errors. HTTP read failures log only a fixed phase (`tree`, `links` or `file`)
and available HTTP status, without input identifiers, credentials or URLs.

The SDK `TaskWorker` launches one owned child through the existing versioned
Thumb `confine JOB --gpu` utility, which applies confinement and execs the trusted
Python worker in that same PID. The runtime image installs trusted Python and
its dependencies under `/usr/local`, a system read prefix admitted by that utility.
Only the child job directory is writable; server keys, the semantic store and other
jobs remain outside it. The environment is cleared and only explicit GPU/system
paths and job-local HOME, temporary and compilation caches are supplied. TCP is
denied by confinement. Input files use read-only modes and their digests are checked
before and after execution; modes alone do not establish a same-UID security boundary.
The runtime confinement and CUDA compilation combination requires qualification.

Task cancellation stops further dispatch. For an outstanding leg it first sends
the existing matching cancellation command and allows a short bounded grace for
one fenced measured result. A valid arrival racing cancellation can be retained,
but never starts another leg. Every terminal path attempts a bounded shutdown
write, closes stdin, and bounds the owned child's exit wait. If necessary it uses
Tokio's normal owned-child termination and a bounded reap. It never signals a
process group, scans processes or signals arbitrary descendants: OpenShell
intentionally withholds broad signalling authority. An expected caller cancellation
with confirmed leader cleanup is an execution outcome, not itself an infrastructure
error. Reports state whether the leader was reaped and its observed exit status;
descendants are not enumerated or claimed terminated. Unconfirmed leader cleanup
is an infrastructure fault: preserve scratch and evidence, close the process's
existing one-permit GPU semaphore, and reject further execution until native
restart resets the process. No general descendant manager or policy change is added.
Wall time is independent of the simulated-step budget. A process loss is not
resumed. This execution function belongs to the hosted Task. Separate direct
Python worker component probes do not prove caller admission, Task behavior or
deployed confinement through the production launcher.

Public tool schemas and retained Veoveo report fields use camelCase. Native
semantic data retains its native representation, and the separately versioned
private Rust/Python worker wire uses its explicit snake_case contract.

Artifact receives retained input identity, semantic snapshot, worker diagnostics
and final report. Their names retain native extensions: `-semantic.redb`,
`-worker-log.txt` and `-report.json` after the `simulation-{local Task UUID}`
prefix. The producer and cancelled locator share one naming function; metadata
`product` remains `semantic`, `worker-log` or `report`. These extensions let native
viewers select the JSON and plain-text previews without changing Artifact or Hub.
Members publish first, then the report links them. The report
includes the local Task UUID in metadata; the Hub's returned opaque Task ID is
different. For a cancelled Task, the server adds a retained-report collection URI
to `statusMessage` only after the native owner-authorized Task lookup succeeds.
It uses Artifact's canonical name-prefix collection for the exact existing name
`simulation-{local Task UUID}-report.json`, so Hub Task-ID projection does not lose the
locator. The text is conditional: queued cancellation may have published no report.
The caller reads that collection through Artifact under its current grants; no
report lookup or network publication is put in front of stopping work.
The original Task's delegated authority ends when cancellation is requested. It
is never reused to publish cancellation evidence. After stopping, execution
atomically saves actual report bytes and the native semantic export in the
existing protected invocation scratch. Authenticated `tasks/cancel` first calls
native owner-scoped cancellation, then may publish only that owner's stopped
invocation using the incoming call's current Artifact authority and the original
Task's labels. It performs no source read, control or further physics. Queued
Tasks and unrelated terminal Tasks return without waiting or publishing.

The stopped report can remain pending if the request disconnects, current grants
deny publication or the bounded wait expires. Repeating owner-authorized
`tasks/cancel` retries retention without redispatching work. Every wait and
publication phase rechecks native Task ownership; Artifact checks the incoming
caller's current grants. No credential is saved. A kernel file lock in the
protected invocation directory serializes publication and releases on process or
request loss. Final report bytes are atomically frozen before the idempotent
report upload, so a later cancellation cannot rewrite an already finalized
successful or failed report. A native Artifact-ID receipt makes completed retries
side-effect free. These are pending/output bytes of one invocation, not another
Task registry or persistence service. Factory scratch is disposable; only
published Artifacts survive its recreation.

A live noncancelled Task can retain a report that explicitly records unconfirmed
worker cleanup, then fails with `simulation_cleanup_unconfirmed` and its report
URI. It keeps scratch and the execution gate closed. Such a report is never
treated as stopped evidence by the authenticated cancellation finalizer.

Normal success and failure publish while the Task is live. Cancellation settles
after local stopped evidence is ready; its authenticated cancellation request
finishes retention. Publication failures keep retryable local bytes and any
already uploaded members. Local missing diagnostics remain explicit in a partial
report; services do not share an atomic publication transaction.
After the owned worker leader is reaped and the final report is durable, execution
releases local source, controller, cache, log and store scratch under the same
publication lock. Small ready/final report bytes, the native Artifact-ID receipt
and lock file remain for retries and as the non-redispatch fence. A disconnect
during blocking cleanup retains the lock until cleanup finishes. Failed publication retains local
diagnostics; a diagnostic log read failure is recorded without suppressing the
available semantic export and final report. This is finite-run cleanup, not a
new persistence service or sweeper.
Source grants, Artifact grants and Task ownership remain independent. Inventory UI,
persistent runners, general orchestration and physical resumption are outside this
mission.

## Factory source build

This is one ordinary factory server. The factory builds the branch's
`openshell/image/` context. It contains the pinned Rust and Rust-GPU toolchain
and the libraries required for NVIDIA Vulkan. The image installs the checkout's
stable Rust components, the Rust-GPU nightly and its components at image build
time. It prepares the shader compiler as the sandbox user in unattended mode.
The repository's root check image uses the same shader toolchain setup, then
checks the hosted and library features.

In the Factory sandbox, the installation admits `/usr` read-only. Rustup
selects the installed stable toolchain for the server and the installed nightly
for shader builds. The prebuilt cargo-gpu compiler and its resolved metadata
are readable under `/usr/local/share/veoveo`. Cargo writes its registry and
Git checkout cache under `/sandbox/.cargo`, and compiler and shader build
outputs are on the sandbox disk. Cargo-gpu takes its Rustup check lock in the
system temporary directory. Native Lore fetches the reviewed tree into
`/sandbox/src`, and `openshell/run` builds the checkout with its committed
Cargo.lock using one Cargo job in the Factory sandbox before serving Nexus
through the normal MCP entry point.

Deployment keys remain under `/sandbox/state/keys` and run scratch under
`/sandbox/state/sim/runs`. Deployment, registration, Hub and port settings use
the standard SDK contract. The image opts into the GPU through its NVIDIA
environment. The branch uses the installation's existing base policy and
reads native Lore and Artifact as the caller.


## Reviewing a recording with native events

The discoverable `ui://sim/runs` and `/apps/sim/runs` remain the review entry for
all retained runs. When the report's video is independently readable, Review
recording opens the same run's full review on Sim's SDK-declared authenticated app
origin. This uses the SDK's top-level full-web-application exception: an opaque
sandboxed App cannot hold that origin's session, and neither private attachment
URLs nor whole video bytes are sent through its MCP bridge.

The full review reuses the existing caller-authorized report, source-asset and
native Axionomy projections and the same review/Studio components. It adds only
read-only HTML and media GET/HEAD/range routes. There is no administrative API,
media store, public grant or durable signed URL. The Hub verifies the app-origin
session and forwards the current caller on each request. Each media range also
reads the report and independently admits its linked video and frame-map Artifact.
The native Artifact client obtains a fresh authorized download and streams only
compressed bytes. Revoked member access fails closed even when a page stays open.

A refused media request logs a closed operation stage and a typed failure class.
An HTTP status or JSON-RPC code is recorded only when the native error provides
that number. Error messages, URLs, grants and identities are never logged here.
The public refusal and every current-caller check remain unchanged. The retained
report reader already sanitizes its errors, so this boundary records only that
the report was unavailable rather than inventing an upstream reason or status.

The bounded retained frame map is hash-checked against the report. A selected
observation seeks to the first captured physics step at or after its exact
observed step, using that frame's recorded media time. The UI shows both times.
An observation beyond a partial capture is explicitly unrecorded. Native event,
exchange and account inspection stays alongside the player. Deep links identify
the original report and selected native point; Back to Simulation returns to that
same report in the discoverable App. Old and unsuccessful runs remain readable
through the original review when media is absent or not currently authorized.

The own-origin page returns the same MCP structured-result envelope to the shared
review controller as the opaque App bridge. A default recording review selects the
native initial state and begins at the first frame. An explicit native-point link
selects that point and its retained frame-map cue. Normal Task completion reads
`Product.metadata.report`, while report-inspection results retain their direct
`report` field. Neither shape requires a hardcoded run identity.

Mission outcome and retained recording are separate observations in the reviewer.
A completed semantic route can have a failed recording publication. The first
screen states that evidence failure plainly, while a historical report without
capture remains distinct from an existing recording the current caller cannot
read. No inaccessible Task state is inferred from the mission or report.

A retained infrastructure error with no physical result is shown as a failed
execution, not an interrupted physical mission. Missing output members are stated
as not retained, without claiming historical age, revoked access, or a measured
zero interval. Both retained participant identities remain visible without trial
telemetry. An absent semantic snapshot is not sent through the history loader;
referenced but unreadable evidence keeps its independent access state.

Run-list recording markers come only from a bounded authorized report read and
fresh native Artifact reads for both its video and frame map. Metadata is a
search hint, never a grant. A denied, revoked or unavailable member removes the
marker on refresh. Opening the recording continues to authorize the report and
both media members through the existing own-origin player and range routes.


## Comparing two retained runs

Each run's source context uses the selected scenario's verified seed and requested
spawn heading, with the labels Seed and Start heading. These are declared inputs,
not inferred physical outcomes. The native current-caller repository collection
can supply the project's current readable name; the recorded repository identity
and exact execution revision remain separate. No owner name is guessed from an
ID. Missing name metadata does not hide readable evidence.

The governing mission projection reads only the selected scenario's native
package subtree at its recorded source pins. It independently verifies each
source file against the report's admitted digest before exposing manifest,
ontology, laws, definitions or strategy-script links. A denied or incomplete
package leaves that context unavailable without hiding the run. Source equality
compares this exact package's relative paths and digests, not every Rhai file in
the mounted project/library. Equal source is not a claim of equal physical
behavior, scores, native history ancestry or seeds. Every source link remains a
normal authenticated native file view. A native disclosure lists every verified
source member and its count, including definitions, imports, instances and tests.
Common ontology/strategy links are shortcuts, not a truncated source inventory.

The paired review leads with its actual robot preview and retained video before
long source/evidence details. A verified robot/environment subtitle, current native source names, seed/heading
and governing rule links distinguish identically named simulations. Lists promote
only participant metadata already admitted by Artifact and never fan out to
source reads for naming. A completed stand/stop command with insufficient measured
upright-slow duration is described against the verified scenario's declared dwell
requirement, separately from an observed fall. Existing single-run links,
independent media clocks, semantic-event alignment and accessible run selection
remain in use; no additional relationship registry is created.

Recent runs lets a caller select two actual authorized reports. Compare opens the
existing authenticated app-origin review with the second report in its query.
This is a read-only projection, not a comparison record or a new API/service.
Each report, source selection, semantic store, video and frame map keeps its own
current-caller authorization. A refused second report reveals no cached title,
output identity or history. Media ranges retain the existing per-request checks.

The page reuses native Axionomy history/account inspection and the existing
report/source/media projections for both runs. Each player keeps its own measured
clock. Play/pause can act on available recordings; a missing, inaccessible,
historical or truncated recording does not hide the other run's retained evidence.

An operator may explicitly align an actual shared native event: a literal rate
and its occurrence in each authorized history. Request boundaries use the preceding
accepted observation's physics boundary (or the actual initial captured frame).
Observation boundaries use that observation's retained frame-map cue. Each side
seeks independently to its own recorded media timestamp and displays the exact
observed/requested boundary versus the actually captured frame. Missing history,
missing cues or a short partial capture cannot invent an alignment. Relative
playback controls use media seconds, not a fabricated common simulation clock.
Event matching does not establish shared Axionomy genealogy, equivalent mission
logic or comparable scores. Only established input/runtime identities are labeled
as equal; differing source definitions remain visible.

The ordinary single-run review, native discoverable App and Task controls remain
unchanged. Comparison uses no raw-video MCP transport, public grants, stored signed
URLs, additional media store, arbitrary identifiers typed by an operator or arena
CRUD. Narrow screens stack the same two readable run panels.

All native event vocabulary remains visible, including game decisions such as
`choose/red/advance`, `end-round` and `finish`. Events without explicit physical
observation/frame evidence are semantic-only. Matching displays each package and
ontology namespace and occurrence. Manual seek/rate changes clear paired
alignment. Sustained buffering pauses both players; measured relative media-clock
drift beyond 1.5 times the larger retained frame interval also pauses paired
playback. This tolerance comes from the actual retained frame maps, not a guessed
common frame rate. A partial clip ending leaves its remaining counterpart usable.



## Ordinary finite native training

A `train_velocity` scenario is an ordinary simulation definition. It names the
native training mission package, admitted robot, seed, environment count and
maximum learner iterations. `sim__run` omits controller inputs only for this
from-scratch capability. Other capabilities still require both the independently
readable controller Artifact and its byte digest. Training consumes the admitted
robot in the trusted native Flat task and its generated plane. It does not claim
to train in the project's composed USD scene.

The same Task, one GPU permit, confined private worker, native Axionomy ref and
retention path apply. Project Rhai admits `request/train` and interprets the
worker's measured `observe` result. The trusted runtime calls the pinned native
RSL learner without a replacement optimizer. Its readiness describes the actual
registered environment, configuration sources, timing and backend. Completed
optimizer updates are distinct from native zero-based checkpoint indices.
Cancellation is checked at native iteration boundaries. Forced termination keeps
an unknown unpublished tail and never infers completed iterations from a budget.

After confirmed worker cleanup, a bounded native checkpoint is rehashed and
frozen outside the child subtree before normal Artifact publication. Its exact
bytes, source/robot/task/configuration binding and measured update count belong
to this run. It is a candidate controller, not a passed locomotion claim. Native
semantic export, diagnostic, optional checkpoint and report use the existing
idempotent owner-authorized publication, including cancelled-report retry. No
recording is requested for training. A completed learner requires a validated
retained checkpoint. Publication failure remains distinct from learner outcome.


The shared reviewer presents bounded body-motion actions and native training
iterations from their typed observations. Training's generated native Flat terrain
is labeled as such, without a fabricated USD link or map. A checkpoint link is
shown only after independently authorizing that output. Original navigation
reports retain their measured stop map, clock, native history and recording flow.

The CLI/server wall-time default remains 600 seconds. The trusted factory startup
sets the existing `VEOVEO_SIM_WALL_TIMEOUT_SECS` default to 7200 seconds, with an
operator override still checked by its existing 10..7200-second bounds. Every
capability retains finite source and worker budgets. The longer deployment
ceiling permits a measured 5,000-iteration learner attempt without pretending an
iteration budget guarantees its wall duration. The 25-iteration pilot qualifies
only its actual finite execution, not convergence or the full learning budget.

Unused native project links, including `upstream-mission`, remain source ancestry
metadata. Admission neither traverses them nor requests their target credentials.
The required `library` mount and actual contributing selected-stage mounts are
independently authorized and materialized. Selected scenario, mission subtree,
robot and stage must be present in the actual admitted file set. A selected reference through any unadmitted mount is a normal
invalid-input rejection. Native scene/model dependency preflight also requires all
consumed dependencies to remain inside the frozen private closure. An unused link
never grants execution, source access or robot participation.


Authorized report inspection projects the native Artifact creation timestamp. Both
comparison panels show that actual publication date/time beside their title and
link to the corresponding single-run review. The same timestamp is available on
the single-run header. Identically named reports remain distinguishable after a
deep link, including on narrow screens. Missing dates are labeled unavailable;
no time or owner is inferred from UUIDs or caller-authored report text.

## Retained selected inputs

New reports retain a typed `selection` derived during caller-authorized admission,
before dispatch. It identifies the exact selected scenario, mission manifest,
robot URDF and package-local geometry members, plus the project stage for physical
missions. Each member reuses its admitted InputFile with repository, revision,
logical/native path and SHA-256. Mounted sibling robot packages are not selected
participants. Native Flat training has no project scene in this selection.

The optional pinned robot SOURCE manifest supplies a display name only when its
entry and complete model geometry hashes agree with the admitted package. Without
usable presentation metadata the label is the literal selected URDF filename,
not a guessed manufacturer or a model inferred from controller dimensions. Stage
identity likewise retains the selected file; richer authored scene presentation
remains the existing independently authorized source projection. No current-head
read or preview Artifact becomes an execution dependency. Existing historical
reports remain unchanged and keep their read-only projection behavior.

The final report includes this selection even when worker initialization fails.
Artifact's existing summary metadata uses the retained selected participant so
run discovery needs no extra source fanout. Worker/backend/controller identities
remain separate measured or pinned execution facts. Selection is input provenance,
not evidence that a controller passed a mission or that two worker images are
compatible. No robot catalog, qualification registry or new persistence is added.

Measured coordinate plots select their legend from actual observation metrics.
Body-velocity observations have no waypoint targets or arrival-radius legend.
These plots show discrete measurements, not a rendered preview of a USD stage.

## Bounded cold-work cancellation and retained evidence

Caller cancellation stops future dispatch immediately. An already-running native
operation may reach its next Python cancellation boundary only after cold work.
The owner allows at most forty seconds after caller cancellation for one matching
cooperative reply, independently of the original operational wall deadline. A
service interruption still aborts that wait. This is cleanup of existing bounded
work, never permission for another request or an extension of the Task's grant.

Normal shutdown closes stdin and allows a separate fifteen-second native
camera/encoder finalization grace, then retains the existing direct owned-child
kill and five-second reap bound. Service interruption keeps its former shorter
five-second exit grace. A missing reply, forced child kill, failed I/O and unknown
cleanup remain distinct facts. No observation, step or successful video is invented.
The measured first A leg's 28.984 seconds includes both cold work and all 1296
physics steps; it is not a measured compiler-only duration. Observed normal cleanup
was 3.749 seconds. Real cold cancellation and encoder flush require deployed proof.

Native tasks/cancel always requests cancellation first. Its current-owner evidence
publication remains bounded to thirty seconds per request. Only expiry while
waiting for stopped evidence returns a fixed `simulation_retention_pending` error
reason, with no Task identifiers or provider detail. Other denials/failures do not
acquire a retry marker. The App may make a bounded sequence of fresh native
cancel requests for that same captured Task after this marker. Each request
reauthorizes the current caller. Selection changes, a new Task, teardown or a
permanent refusal stop automatic continuation. No saved revoked Task token is used.

Zero accepted steps with unknown physical tail are shown as unmeasured elapsed
work. Accepted totals and an available native capture clock are separately named.
A proven recorded zero remains zero. Learning iterations stay distinct from both.

Selected package grouping follows the actual materialized logical path, not an
assumed repository directory layout. A package-root link may make the native URDF
address `urdf/model.urdf`; each geometry member still retains its own real native
source identity. Missing, malformed or nonmatching SOURCE presentation never
rejects an otherwise admitted ordinary simulation. The literal selected asset
remains available and `manifestMatchesPackage` records only precise pinned-manifest
geometry agreement, independently of a usable display name. This boolean is not
a robot qualification status. Unproved package identity cannot satisfy match
eligibility merely because the displayed model names agree.

## Finite paired proximity-tag mission

An ordinary `virtual_tag` scenario selects its exact stage, native Rhai package,
two named participants and four declared trial seeds. The existing `run` Task
owns admission, the single private worker, cancellation and evidence publication.
It creates no game service, participant registry or alternate execution store.
This first integration is a simulator-only proximity-tag check. Rhai selects
bounded advance/hold/virtual-tag choices and scores accepted observations. It does
not train targeting, expose physical hardware controls or tune impacts. Visible
tag cues, Pillars occlusion and game-only recovery feedback remain a separate
playable-game qualification, not a claim made by this proximity case.

Each selected controller references an independently caller-readable ordinary
locomotion report that completed the project gates. Admission requires exact
selected model-package geometry and checkpoint identities plus the current
runtime image manifest, not the historical Sim UI server revision. No mutable
robot-level pass flag or compatibility registry replaces that evidence. Existing
historical reports remain readable after releases. The evidence retains its own
actual admitted environment. That environment need not equal the match court when
the selected project eligibility rules accept it.

Four independent native Axionomy live refs commit project-owned choices and
ordered Red/Blue observations. One shared worker advances four isolated native
worlds, two actual articulations per world on the same physical interval. No
losing speculative semantic choice is sent to physics. Worker replies are fenced
by invocation, trial ID, request sequence and start/end step. Rust retains both
participants' outcomes and derived finite measurements. It applies both native
observation exchanges atomically per trial and never owns game score or strategy.
A cancelled or mixed-outcome batch retains each trial's own last measured boundary,
including participants that did not finish. The existing owned-child cleanup and
current-caller evidence retention rules apply unchanged.

A newly adverse trial pauses the shared transport at its actual onset. Its own
native observation/halt and accepted terminal camera frame are finalized before
healthy sibling commands resume. Each trial keeps its own cause, score, ref and
film endpoint. Already terminal slots echo their literal retained boundary and
receive no further semantic exchange or camera sample. A caller cancellation
halts only remaining active trials at the actual shared boundary. Older retained
reports that used a batch-stop policy remain described by their recorded policy.
Native physics and independent media qualification are required in addition to
synthetic protocol/semantic fixtures for this mixed-outcome behavior.

The private worker receives only frozen local assets, controller files and bounded
body-velocity intervals. It receives no semantic store, database, Hub credentials,
Rhai source evaluation or arbitrary executable. Every trial's camera uses the
actual shared world, native selected-world visibility and the GPU-only recording
pipeline. Exact per-frame trial/world/clock bindings and independent Artifact
members remain necessary before individually readable trial films are published.
The first transport qualification may explicitly report per-trial recording
retention as incomplete. That is a component/server-mechanics boundary, not a
complete match-media or viewer qualification.

The semantic snapshot is one caller-owned batch product containing all four native
live refs. Selecting a trial in the viewer does not hide the sibling refs in those
same .redb bytes. It is shared as a unit. Each trial's movie and frame map are
separate independently authorized Artifacts. The report names all native trial
IDs/points and this batch visibility boundary explicitly. Run again reauthorizes
the whole selected input closure and every referenced controller/evidence product.

`inspect_timeline` selects a recorded trial head through its optional `trial`
argument. Native `Engine::ancestor` supplies the actual per-step points, whose run
IDs may change across steps. The selected trial never acquires a manufactured
history by combining its final run ID with an earlier step. Inspection still
authorizes the containing report and shared snapshot, not an imagined private
slice of that database.

After confirmed worker cleanup, Rust opens only the four fixed recording paths
with bounded, non-following directory-relative reads. It checks each frame's
trial/world, seeded reset, both selected model/controller identities, exact
sampling clock and native singleton visibility evidence. Foreign or global
geometry prevents that trial's film publication. Final observed poses must agree
when they share the capture endpoint. Each validated movie/map is atomically
frozen outside the worker subtree and then uploaded under the current caller
with a distinct native idempotency key. Lost authority leaves the protected
bytes retryable. The report is published last and explicitly lists any missing
trial member. The ordinary report remains inspectable without a movie.

Measured durations below one tenth of a second retain their nonzero native clock
precision in the header, outcome sentence and observation cards. A confirmed
one-tick 5 ms result is 0.005 simulated seconds, never 0.0 seconds. Unknown
elapsed work remains unmeasured, and proven zero remains zero. Semantic
observation time and the selected sampled media time remain separately labeled.


Paired review uses the same report and optional canonical `trial` selector in
its App and own-origin review URL. Only the four trial IDs actually recorded in
that report are accepted. Its robot labels, arena, seed, project score, media
and native history all belong to the selected trial. The shared-batch adverse
limitation is visible. Movie/map read grants are checked independently and on
each media request. Cross-batch comparison and source-first navigation remain
separate acceptance checks.

## Selected native training input closure

For `train_velocity`, admission authorizes and freezes the project tree, its
native `library` mount and the target tree before reading bytes. It reads and
verifies the selected scenario first, then stages only that scenario, the full
selected native Rhai package and the complete selected robot ROS package. Package
membership uses the admitted logical `<package>/urdf/<file>` layout, not an
assumed native repository prefix. A repository-root package may therefore retain
native `urdf/...` identities while its logical materialization stays valid.
Directory boundaries are exact: similarly named sibling robots or missions are
not selected. Needed paths hidden behind an unadmitted link still fail closed.

All selected files keep the same revision/address/size/path/digest bounds and
post-worker verification. Source tests and optional presentation metadata inside
the selected packages stay included. The Task's second materialization performs
fresh caller authorization and verifies the complete selected bytes against its
admitted closure. It never reuses previous source authority. Non-training runs
keep their existing full input behavior; retained reports remain immutable.

Read diagnostics distinguish credential acquisition, HTTP transport, response
status and response/body validation, alongside the existing operation phase.
They log only closed phase labels and an optional numeric HTTP status, never
URLs, tokens, provider bodies or source identifiers. A transport failure does not
establish credential expiry. This removes measured unused catalog reads without
alias fallback or a second source registry. The bounded HTTP 503 retry policy
below applies to the same idempotent reads.

## Ordinary motion measurement boundary

An ordinary motion report marks its accepted physical tail known only after the
worker supplied readiness and a fenced terminal physical response was committed
through the native project mission, with no pending command and at least one
accepted observation. Completed and failed native terminal states can establish
that boundary. Ready, pending, cancelled and interrupted states remain
conservative. This flag describes measured work, not controller fitness or child
cleanup. Match evidence separately requires completed motion, a healthy clean
worker exit, the exact selected geometry/controller/runtime and the project
eligibility predicate. Historical reports are unchanged and need a fresh walk
when their retained boundary cannot satisfy admission.

## Materialized controller verification

Ordinary and paired workers receive the actual materialized controller paths
under the invocation input root. Both use one checkpoint verifier before launch
and after confirmed owned-child reap. It first strips that exact input-root
prefix, then calls the existing relative-path verifier with the originally
admitted size, SHA-256 and byte ceiling. Paths outside the root, redirected
parents/files, changed sizes and changed digests remain failures. Worker paths
remain absolute; the bounded verifier alone consumes root-relative paths.

Verification failures retain their actual phase, `pre-launch` or `post-reap`,
and the local bounded-verifier cause chain. Pre-launch refusal establishes no
worker dispatch or physical result. It is not described as a post-run failure.

## Comparing recorded paired trials

The same authenticated reviewer compares two distinct trials in one caller-owned
batch, or selected trials from independently readable batches. Each panel selects
an actual recorded trial ID and retains its own outcome, seed, participants,
score, native head and independently authorized movie/map. The native snapshot
still exposes all refs in that batch as a unit. Selecting a different trial
reloads that projection and clears its prior point and media alignment.

Comparison follows the selected trial's observations rather than a nonexistent
batch-level observation list. A Red/Blue observation maps its exact retained
semantic rate to the interval's recorded end frame. A preceding native choice
maps to the same interval's recorded start only when its team and literal choice
agree with that observation. The player uses the first captured frame at or
after each recorded boundary, or marks the event unrecorded. Other native events
remain inspectable without an invented media mapping. Native point identities
continue to come from Engine::ancestor. Two panes maintain independent media
clocks until a reader explicitly aligns a shared literal/occurrence. Existing
stall, drift, manual-seek and current-range authorization safeguards apply.

In independent playback, a rejected play or native media error pauses only that
player. Group Play starts the currently eligible recordings and leaves failed or
held terminal tiles alone. An error in a player required by an explicit shared
event pauses the coupled playback and clears that alignment. A failed player has
an explicit Retry recording control that reloads its unchanged caller-checked
media route, stays paused and becomes eligible after native metadata loads.
There are no automatic reloads or retries. A projection without readable media
gets neither a player nor a retry route. Retained histories and frame maps remain
inspectable independently of a transport failure.

Shared trial indices alone establish no experimental equivalence. The view shows
actual seeds and established source/controller/runtime facts separately. Early
batch interruption remains distinct from an individual participant's observed
fall. Missing or refused trial media/history never falls back to a sibling.

## Reviewing the four-trial batch together

The same authenticated top-level review accepts `view=trials` for a recorded
paired batch. It projects exactly its four validated trial IDs and presents their
actual films, source names, seeds, scores, outcomes and native histories in a
responsive grid. The batch report/source projection is shared inside that one
request. Each movie/map and semantic history still goes through current caller
reads. An unavailable member leaves its trial panel and other authorized panels
usable. No sibling movie or history is substituted.

Readers can align all available players by an explicit common native literal
and occurrence. The retained start/end frame cues provide each player's own
offset; relative seeks do not interpolate physics. Any sustained stall or drift
beyond the measured frame tolerance pauses the synchronized group. Manual
seek/rate changes restore independent clocks. Each tile opens the same recorded
trial in full review without losing its native point. Single-trial and two-run
comparison remain available, with their existing authorization boundaries.

The grid reads and validates one semantic snapshot, opens one read-only native
store/engine, then projects the four actual heads under one bounded inspection
permit. Each result is still bound to its own recorded point; one invalid head
leaves its panel unavailable without borrowing or discarding sibling histories.
Opening four tiles does not compete with itself for four permits. Each retained frame map is projected as its exact
step/media-time pairs, so the shared-clock slider seeks an actual next frame
without interpolating physical motion. Native event alignment can synchronize
only the readable recordings with history/frame proof; other tiles retain
independent clocks. Source previews are shared for the one admitted batch input
closure, while every trial movie/map keeps its independent read boundary.

History failures log only closed internal operation/cause classes and an optional
fixed batch head index. Native HTTP/RPC status numbers are logged only when the
typed failure actually supplies them. Snapshot read, bounds/digest, busy capacity,
native store/engine, per-head projection and blocking-task failures remain
distinguishable without URLs, artifact IDs, source hashes, grants or arbitrary
error strings. Public history failures stay generic, camera review stays
independent, and neither the two-slot limit nor read/projection bounds change.

Projects prefers the selected readable run's repository when it is currently
marked as a simulation project, then uses that repository's native default branch.
The run's exact source navigation remains independent of discovery and branch tips.
Native participant keys label Red and Blue. A null-physical report surfaces its
retained diagnostic and a link to the original report; an old unphased error is
not retroactively classified as a pre-launch failure.

## Explicit retained-run relationships

A participant links to the ordinary walking report actually named in its launch
binding. The read-only projection reopens that report under the current caller,
validates its Sim producer and recorded SHA against the retained participant
proof, and only then exposes its title, outcome and review link. An unavailable
reference reveals no provider error or inaccessible title. Review does not
requalify historical evidence against a newer worker.
The at most three distinct referenced reports are read concurrently under a
bounded request. Shared Red/Blue evidence is read once and checked against each
role's own recorded SHA. Retained human mission names take precedence over a
readable scenario filename in link labels.

`run.parentReport` is an optional, explicit Artifact ID selected by the caller.
Admission reads and validates the retained Sim report before creating the Task,
freezes its Artifact ID and SHA, and checks current access and that immutable
binding again before physics. The child records that parent binding and includes
its ID in existing Artifact `derived_from` provenance. A request without a parent
remains independent even when its inputs match another run. The current report's
Run again action supplies that report as the explicit parent while preserving all
existing exact runtime/source constraints. A deliberate variation can choose new
inputs under the existing contract, with an explicit parent identifying intent.

The relationship describes retained products, not a common native economic
ancestor. Every new invocation retains its own Axionomy history. Neither report
access nor Artifact derivation grants access to source, referenced reports,
controllers, media or snapshots. Existing cancellation, labels, bounded reads and
idempotent output publication apply without a new index or relationship store.

## Caller-authorized composed stage inputs

Before admitting a physical scene, Sim asks the existing native USD inspector for
the selected root's actual contributing layers at the frozen project revision.
The root identity, bounded complete layer list and content address must agree with
that pinned input. Missing required USD layers, truncated or unsupported
composition fail closed. Native inspection intentionally omits non-layer assets
such as textures. Its named non-layer dependencies are separately authorized and
read through the same pinned Lore file boundary, rather than treating them as
missing layers or silently omitting their bytes. Native Flat training does not ask for or stage USD. Sim does not parse USD source
or invent dependency paths.

For each required layer absent from the project/library closure, Sim identifies
the declared project mount containing that logical path. The existing exact-link
route supplies the native target repository, revision and subtree under the
current caller. Sim independently reads that exact target tree and stages only
the referenced ordinary file. Every file retains its logical composition path,
actual native source identity, native address, size and digest. One-hop project
mounts are supported. A dependency crossing another unresolved mount is refused.
The existing canonical path, file count, aggregate byte, size and digest bounds
apply to the combined input set.

Task materialization repeats native composition, target authorization and exact
byte reads, then compares the complete Inputs binding before any physics. An old
admission, report or retained thumbnail grants no later source access. Unused
links, including source ancestry and private overlays not selected by a scenario,
are neither traversed nor downloaded. A caller who can read the scenario shell
but not an actually contributing layer receives the normal non-disclosing input
refusal before Task creation. There is no copied overlay, alternate stage or new
source registry.

Read-only scenario browsing treats scene composition as an optional bounded
projection. A currently readable scenario, governing package and model remain
browsable if the selected scene or a contributing layer cannot be read. The
response carries a generic unavailable scene/preview notice and no unreadable
contributor details. This partial read result cannot admit a Task. Execution uses
the existing MAX_FILES input bound and the native truncation/completeness flags,
not the smaller optional gallery-discovery budget. Native service failures keep
a sanitized failure class in server diagnostics, distinct from a missing required
input's normal refusal.

## Navigating the pinned source library

Project definitions and retained reviews expose a link to the actual currently
readable native library pin. The definition uses the library identity already
authorized while reading its source catalog. Report review independently checks
the retained library identity with current caller authority. An inaccessible
library has no navigation link. This optional source link is not an execution,
controller or fitness claim and does not change historical input identities.

The link opens the existing native Repo App with repository, branch=`@revision`
and revision query values. Hub forwards them as MCP App tool input, and Repo's
Files view keeps the exact branch selector. The reader can browse models such as
humanoids that have authored source but no runnable scenario or trusted binding.
The link adds no model catalog, mutable status or inferred qualifying run. Existing
ordinary walking evidence and explicit parent-run links remain separate products.

## Request-scoped scene previews and native branch navigation

A saved run or authored scenario resolves each selected scene once per caller
request, shared across its participants only when the exact scene input and
complete recorded source closure agree. Robot identities stay independent. The
shared optional result includes both a verified source link and any native USD
thumbnail or neutral unavailable notice. It is discarded after the request and
never carries source or Artifact authority into another request.

The selected governing package is likewise verified once per exact closure in a
caller request, including every file's logical path, native source identity,
address, digest and size. Concurrent participant projections share one bounded
result, including a neutral failure notice. A distinct package closure performs
its own current-caller read. Each selected role retains its unavailable notice,
with identical shared failures shown once; a failed optional package never hides
the robot or physical evidence.
The request owns and discards these results, with no cross-request authority.

Read-only source review gives required scenario/model verification one absolute
request deadline. Once verified, the core role selection survives optional scene,
model preview, project-name and governing-source failures. Optional enrichments
run concurrently within their existing eight-second caps and that remaining
absolute deadline; the scene cap includes its root-file verification. Safe logs
name only the role, coded source stage and closed failure class/numeric upstream
code when available. Notices identify the affected authored role without provider
text or private source identifiers.

For a selected USD model, authored-definition browsing verifies the exact pinned
USD roots, scenario and governing mission source without expanding their composed
layers or downloading their textures. Native tree/link authorization still binds
each root, and source SHA256 values come from the actual verified bodies, never
from a presumed interpretation of a native content address. The separate optional
stage preview/inspection owns composition work within its existing deadline; a
missing preview does not remove a readable definition or model link. USD model
roots use the existing 64 MiB native source-file bound; URDF retains its 2 MiB
model-source bound and existing package review behavior. This read-only distinction
does not alter full execution or Task-bound source-closure verification.

Authored definition reads use the existing 35-second source budget from request
entry, including optional ancestry, inside the unchanged 40-second outer fuse.
A slow sibling cannot renew that budget or discard another completed role.
Ancestry cannot delay completed selections past the source cutoff. Readable core
roles are returned with bounded partial context; a required unreadable/unfinished
role exposes only its named seat and neutral notice. The UI keeps both authored
Red/Blue seats visible without guessing an unavailable robot. Execution admission,
media authority and pre-physics role projection are unchanged.


An idempotent caller-bound Lore GET may retry one HTTP 503 within its existing
read deadline. Each attempt acquires current caller credentials and reads the
same URL and immutable input binding. Denials, missing inputs, credential errors,
other statuses and transport failures are not retried. Diagnostics name only the
operation, closed failure class, numeric status and attempt, without provider
bodies or source identifiers. There is no substituted preview or wider timeout.

Selecting a native history point preserves the current trial when the point is
on its actual native ancestry. Otherwise the viewer checks the recorded sibling
heads with Engine::ancestor and selects the corresponding trial before admitting
that trial's own media. A native point in the package that belongs to no recorded
trial remains inspectable as semantic-only history, with no borrowed movie or
frame mapping. Shared ancestors prefer the current trial. Each navigation and
media range reauthorizes the containing report, shared snapshot and selected
movie/map independently. No trial is inferred from a step number or wall clock.

If an explicit native point cannot be opened, the already-authorized four-trial
grid remains usable. The affected panel names that point failure and performs no
seek or media substitution. Other independently readable trial recordings and
histories remain available. A missing point and a genuine semantic-only branch
are distinct from a media permission failure. Retrying uses the same normal
current-caller review path.

## Acknowledging accepted game events for camera presentation

After each accepted paired observation, including the final round or a measured
cancelled interval, Rust may send a private render-only `present_pairs` command.
It names each trial's exact accepted native ordered-commit point, both literal
exchange IDs, actual physical boundary, round and whether its real Red/Blue score
account increased in that commit. These values are observed from the native
project execution, never inferred by a second scoring implementation. The retained
observation records that point and those score events.

The worker uses the acknowledgement only to label its one pending real camera
boundary before physics advances or normal shutdown closes the recording. No
additional physical interval, motion command, force or target enters the interface.
The ordinary owned-child shutdown and cancellation authority are unchanged. If
acceptance or IPC fails, the actual pending frame may be retained without a cue;
no uncommitted score or media timestamp is invented. Existing current-caller
report, frame-map and video authorization apply to these presentation facts.

A correlated `pairs_presented` reply must echo the exact accepted transaction and
all four trial/frame identities before Rust dispatches another physical interval.
The render-only exchange is bounded to ten seconds and remains possible after
caller cancellation of an already accepted observation. Service interruption
still ends it. Existing fifteen-second owned-worker finalization/reap follows,
with explicit infrastructure/capture failure on a missing or inconsistent reply.
The already committed native points and observations are never rolled back or
replaced by that media failure. Identical acknowledgement retry cannot add a frame.

## Authored native standing-command sampling experiment

An ordinary `train_velocity` scenario may set the optional finite probability
`training.rel_standing_envs` in [0,1]. Omission preserves the selected native
registered task's default. This is the native command sampler's probability at
resampling, not a promise that exactly that fraction of the vectorized trials
stand, and not a new training service or a changed reward/learner.

The admitted scenario bytes retain the requested value. The private training
specification carries only that bounded optional native field. Runtime readiness
and the retained training inputs report the requested, native-default and actual
effective values, verifying the constructed native command term before learning.
The reference A1 experiment changes 0.02 to 0.20 while keeping the exact model,
native task/reward, seed 17, 4096 environments and 5000 iterations as authored.
Existing finite budgets, cancellation, checkpoints, source/runtime constraints and
current grants remain in force. Held-out JSON scenarios, native Axionomy/Rhai
criteria and interpretation remain unchanged. Learning completion is not evidence
that the experiment improved locomotion or passed held-out criteria.

## Pinned library Files navigation

A currently readable source library opens Repo's existing Files gallery with
`view=files`, its repository, exact immutable revision and the library's admitted
repository-relative folder when nonroot. The file branch remains `@revision`.
This navigates real source rather than a revision's empty push-history view.
Repo reauthorizes its own gallery, pictures and files. Source linkage implies no
robot binding, completed run or certification, and it does not replace execution
pins or add a catalog. Ordinary activity links retain their existing contract.

## Bounded reads for pinned definition review

Read-only scenario inspection reads the same selected native source closure in
groups of at most four concurrent caller-bound file requests. Exact repository,
revision, tree address, digest and existing per-file/aggregate byte bounds remain
in force. Each completed body is hashed and discarded before its future returns
metadata. At most four bounded bodies are live, not the whole selected package.
The final file inventory is sorted by logical path independent of completion order.

These are joined futures inside the original inspection operation, without spawned
background work. A denied or failed required read drops sibling reads in that
group, and the existing outer deadline cancels all of them. Each request acquires
current caller credentials through the same native reader and existing narrow
503 retry. There is no new cache, fallback, permission, timeout or executable
source dependency. Optional model/scene/governing projections retain their own
current-caller verification and existing budgets.

## Bounded exact reads during source materialization

Both initial run admission and the Task's independent current-caller
materialization read their unchanged exact file closure in joined groups of at
most four requests, using the same bounded-read primitive as definition review.
The selected scenario is fetched, verified and evaluated once in each phase. Its
cached bytes are counted and staged once before the remaining file reads; it is
never fetched again within that phase. All final input metadata is sorted by
logical path, so read completion order cannot change the admitted identity or the
Task's exact comparison with the original admission.

Only network reads are joined. Each read retains current caller authentication,
exact source revision and tree-address checks, SHA-256 computation and the 64 MiB
file limit. At most four completed/in-flight bounded bodies are held at once.
The entire returned group's actual byte counts are validated against the 512 MiB
aggregate limit, including all previously staged bytes and the cached scenario,
before any member of that group is written. Existing 4096-file checks remain in
force. Files are then staged sequentially using the existing awaited local I/O
and the caller-owned per-invocation temporary directory. No write task is spawned,
no body collection grows with the whole closure, and no rejected group's bytes
are allocated on disk. Already staged private inputs remain owned by the original
invocation's cleanup; no new staging directory or lifetime is introduced.

A failed/denied read drops its joined siblings and prevents later groups from
starting. Dropping the materialization future drops all live read futures. There
is no bearer reuse across phases, authorization lifetime extension, new retry,
background source work, protocol or closure-selection change. A source failure
still prevents initial Task creation, or prevents physics after the Task's fresh
reauthorization, at the same boundaries as before.

## Implicit review selects a currently readable recording

Run discovery retains the first validated paired trial whose video and frame-map
Artifacts both pass the listing's existing current-caller reads. Its optional
`recordingTrial` accompanies `recordingAvailable` in the listing response only.
It is a selection hint, never an access grant or a change to retained evidence.
Implicit run-row, filmed landing, related-row and two-row comparison actions carry
that trial into the existing review path. Single-world runs and batches without
a readable movie keep their normal history-first selection.

A bare own-origin review or asset projection without a named trial or native
point uses the same bounded member checks to choose a recorded trial. A named
trial is preserved even if its movie is refused. A native point follows existing
native ancestry resolution and never triggers a search for a neighboring film.
Explicit selections therefore do not perform another four-trial review. No frame
map is downloaded or history opened merely to choose a default. Current report,
video and map authorization still run at actual use and on media ranges.

The opaque App uses its authorized listing hint when available. For an unlisted
bare report it may accept the default returned by its normal asset projection,
validating that the returned trial belongs to that report. Selection generations
still discard stale results. Current explicit trial/point selections, semantic-
only branches and denied recordings never fall through to another trial.

## Saved run navigation to its pinned definition

A saved run's header offers Simulation definition only when its admitted project
identity and typed pinned replay repository/revision/scenario agree with the
retained replay fields. The existing inspection default supplies the legacy
omitted scenario path. Malformed, absent or conflicting identities supply no link.
The destination is the existing Hub Projects App with explicit `view=projects`
and those exact immutable source values. A moved branch is never consulted.
Both embedded and full-page review use the existing native open-link transport.
The destination independently authorizes its normal pinned source inspection.
Rendering the link performs no additional RPC or source read.

Suggestions below the run are limited to already-listed reports whose native
source tuple matches that same exact definition through the existing matcher.
They are other runs, not inferred ancestors. Unrelated suggestions are omitted.
Explicit caller-readable parent and participant walking-evidence links retain
their existing independent authorization and meaning.


## Reviewing unequal recorded trial lengths

The four-trial grid's shared simulation scrubber spans the last verified frame
among the caller's readable trial recordings. A shorter recording never hides
later healthy-trial footage. Beyond a tile's own last recorded frame, the tile
holds that exact frame and its last frame-mapped native history point. Seeking
backward reopens earlier verified frames and points. No inaccessible movie or
semantic-only point gains a frame from a sibling.

A tile labels a physical terminal only when its retained terminal observation and
status establish that boundary and the last verified frame reaches it. An earlier
recording end is identified as missing later footage, not as physical completion.
Simulation time at that frame and its recorded media timestamp remain distinct,
including an off-cadence 5 ms terminal stored at 50 ms media time. This changes
only the grid clock. Two-run event alignment and its common overlap retain their
existing independent-clock semantics.


## Independent paired-trial fragments

The paired capability distinguishes transport fragments from native round
commands. A worker returns at the first newly adverse cohort's actual tick,
with four stable slots identifying completed, terminal, progress and inactive
trials. Rust validates every slot and measured cause before committing anything.
Only a completed round or newly terminal trial consumes its own native pending
choice. Healthy partial rounds keep their original start point, command and
measurements until their declared round boundary, even across transport replies.

Newly terminal observations commit through the existing project-owned observation
and halt functions. Their exact first adverse tick and per-role measured cause
remain in each trial report, independently of its semantic status. Scores and
native refs never advance an ended trial. Aggregate status describes the actual
mixture without relabeling a healthy sibling as fallen. A cancellation halts only
remaining active trials and preserves already terminal causes, including a
same-tick or zero-step cancellation.

The server awaits the correlated accepted-camera acknowledgement at that live
boundary before resuming healthy work. Presentation slots distinguish a newly
accepted event from progress or a previously closed movie. No sibling movie or
frame is borrowed. Transport sequences have a separate finite bound derived from
twelve normal rounds, four possible terminal cohorts and one cancellation. Native
round indices, per-trial intervals and the overall physics budget retain their
own validation. The shared snapshot still exposes all four refs as one caller-
owned batch, and every film/map remains independently authorized.

A zero-work cancellation reuses the existing real boundary image without
rewriting its previously accepted cue, including when that boundary is later
than initial frame zero. The private acknowledgement carries the original round
start separately from its observed endpoint so this case cannot be confused with
missing positive work. Every positive-work accepted observation within retained
footage must have its own exact native point and rates on its endpoint frame.
An older otherwise valid cue does not satisfy that boundary. A disclosed partial
capture may end before later accepted work. An ended trial's capture clock may
not pass its retained terminal tick while healthy siblings continue.

Deterministic tests exercise one synthetic boundary exit, healthy continuation,
partial/zero cancellation, repeated acknowledgement and refusal of post-terminal
observations or samples. Actual native physics and camera qualification remain
separate, using source-owned benign locomotion choices rather than adapter-owned
strategy. All participant bindings and current-runtime held-out prerequisites
remain unchanged.

## Browsing explicit derived simulation runs

Reverse browsing uses the existing caller-authorized report collection, not a
relationship index. `list_runs.parentReport` is optional. When supplied, Sim first
reopens and validates that parent as the current caller and freezes its current
Artifact ID and SHA for this request. One normal native Artifact page is read.
Only readable Sim reports whose explicit retained `parentReport` matches both
values and whose Artifact derivation includes the same parent are returned.
Matching weights, controller use, seed, source or a walking-evidence pointer alone
does not establish this relationship. Ancestry resolution is required; optional
camera availability is a separate bounded phase and cannot discard a verified
child. If any candidate's ancestry remains unresolved at the page deadline, the
request fails with the generic retryable page error and no continuation is
returned. A camera timeout simply leaves that child's recording marker unset.
Ordinary unfiltered listing retains its existing partial-detail behavior. Ordinary listing gains no parent-reference
fields and does not perform a parent read.

The reviewer exposes a user-initiated Find derived runs action. Each click reads
one bounded native page, with independent pagination and a visible continuation
when that page has no matches. Exhaustion means no further caller-visible report
pages, not that no private or temporarily unreadable children exist. Each page
reauthorizes the parent and every returned child; denial reveals no titles or
counts. An unavailable parent or failed page keeps the action retryable without
silently advancing its cursor. At exhaustion, an explicit recheck starts one new
first page, allowing newly retained children to be found without polling.
Selecting another report invalidates pending
results. No global scan or reverse lookup runs on ordinary opening.

The authenticated full review uses the same action by opening the existing Hub
Simulation App at the selected report with explicit `derived=1` browsing intent.
That entry opens the parent normally and requests only the first derived page.
Embedded App actions stay in their current review. Both use the same named run
links and current-caller reads, including Run again's existing exact parent
binding. There is no extra own-origin API, store, route or authority, and each
invocation still has an independent native semantic history.

## Historical display with an expressly bound gallery cover

Physical admission and replay keep their complete recorded model/package proof.
Optional historical display first uses a valid pinned presentation without reading
a moving head. A head presentation with one additional standalone gallery image
may be used only through an expressly linked model preview bound to the original
immutable model, not as a substitute execution package.

The complete recorded inputs account for every executed URDF, mesh, material and
texture, independently of whether the old SOURCE manifest was retained or had
presentation fields. If that pinned manifest is available its geometry must also
agree. The head must preserve that same complete
geometry digest set. Its only extra geometry-like file may be one root-level
PNG/JPEG gallery cover with its SHA, Git blob and byte count declared in SOURCE.files.
The cover and displayed model portrait may be different authored representations.
The current caller must independently read the linked model Artifact: its name,
USDZ type, available state and metadata must bind the exact original native
repository, revision, URDF path and SHA. This establishes which immutable model
that authored preview represents; the extra gallery cover never supplies model
resources or changes the executed closure.

Only after those source/geometry/model checks pass are image bytes fetched. The
native cover at the authorized head must match its declared SHA and size. When
the thumbnail binding names those same bytes, its Artifact must match that proof.
A separately authored portrait is already named by immutable Artifact ID and
name in the authorized presentation whose complete physical geometry matches.
The exact model and portrait records must currently be available with matching
names, supported types and bounded sizes. Recorded libraryRevision must match
the original library pin; direct native source metadata, when supplied, must also
agree. A shared sourceReport must agree with both records' canonical derivedFrom
and their producer project revision, without reading or requiring access to that
unrelated historical report. Any declared image/model SHA or blob binding must
agree with its Artifact record, and image bytes are checked against every known
image SHA. No missing identity is guessed. Source-cover and portrait reads are
bounded to 2 MiB and remain inside the existing
optional preview time budget. Thumb still returns the small display image under
current access. A refusal, mismatch or timeout keeps the literal original source
and working video usable, with no unverified replacement. Unknown extra mesh or
texture, changed original resources or missing historical source proof cannot
use this exception. No model-format parser, source registry or execution change
is added.

## Explaining an independently ended court

The selected court and each four-camera tile name the affected Red/Blue role and
its frozen selected robot when retained physical flags establish a fall or court
exit. The exact adverse time comes from the recorded terminal tick and physics
period only when it agrees with the last retained physical observation and causes.
Older reports without that agreement describe the last retained observation,
without inventing an onset or blaming a healthy sibling. Fall and court exit may
both be reported. The native history remains the decision inspector.

When a grid recording naturally ends, its player holds the last verified mapped
frame and frame-mapped native history point, and says whether that frame reaches
the physical terminal or merely ends the available recording. Other independently
playing courts continue. Backward seeking clears only a label currently identifying
a held final frame. A programmatic native-event seek establishes its own camera
clock label before asynchronous seeking/seeked events, which must preserve it.
Aligned playback still pauses together when one recording ends; independent
playback continues on healthy courts. Partial-access checks, media timestamps and
the shared simulation scrubber keep their current semantics.

## Browsing runs using one selected model

A selected, independently readable frozen robot in Projects or saved review has a
user-initiated Runs using this model action. Its scope is the native model source
repository, immutable revision, repository-relative URDF path and SHA-256. The
listing reauthorizes and verifies that exact source before reading any Artifact
page, including every continuation. A refused, changed or unreadable source gives
a generic error, not membership information. The action establishes neither a
runnable binding nor controller fitness; the generic Repo gallery stays a source
viewer and gains no Simulation status.

Each click reads one normal caller-authorized Artifact page. Matches require that
exact source identity in retained selection.robot.asset or either selected paired
participant's asset, and agreement with the report's admitted inputs. A mounted
library inventory, display name, matching digest at another revision or use of the
same checkpoint alone does not match. Failed and cancelled runs retain their own
outcome, recording marker and review link. Optional parentReport remains an AND
filter. Required report resolution uses the existing bounded four-read phase and
optional camera checks cannot discard a verified match. An unresolved required
page fails without advancing its cursor. Empty pages with continuation explicitly
offer the next page; exhaustion states only that no readable matches were found
in the checked scope, never that no simulations exist globally.

No history lookup runs until the user asks. Changing source/run/selection discards
pending display results. Full-page review sends this intent through the existing
Hub Simulation App link, where current caller source/report permissions are
checked again. No new index, background traversal, source copy or qualification
status is stored.
## Ordinary Go2W native wheel penalty treatment

An optional authored `training.wheel_vel_penalty_weight` is a finite number in
[-0.1,0], forwarded only through the existing native training specification. The
trusted worker accepts it only for its Go2W wheel-action binding; zero preserves
the native baseline and absence leaves existing recipes unchanged. The controlled
source treatment selects -0.01 with the same 4096 environments, 5000 iterations,
seed 17 and standing probability 0.20. No ordinary motion, game rule, inference,
qualification threshold or other chassis configuration changes.

Readiness must match the requested/raw-native/effective weight and the actual
constructed native reward term, function/source identity, resolved wheel/contact
order, gating and step dt. The existing native term includes both standing-wheel
and airborne-wheel behavior; no new reward code or arbitrary parameter map is
admitted. The ordinary report retains those inputs and checkpoint through its
existing semantic/cancellation/publication path. Training on a development worker
does not force held-out inference onto that image: the existing caller-readable
explicit parent and checkpoint/model checks permit evaluation on the sealed main
worker. Match qualification compares its walking evidence with the actual match
worker; it does not equate the training-parent image with either execution.

## Opening a report at its authenticated review

An explicit saved `/apps/sim/runs?report=…` entry opens its authorized original
report through the normal App bridge, then uses Hub's current-tab `ui/open-link`
contract to reach the canonical native review URI supplied with that report read.
The URI is bound to the inspected report and trusted installed App origin. Explicit
trial, point and supported review-layout selections are retained; the native
review reauthorizes and resolves them. Missing media still opens the real report
summary and evidence, never another trial's film. A denied or stale report read
cannot navigate. The App shows a compact opening/error state during this handoff.

Reportless Projects and automatic Recent-runs selection/refresh do not navigate.
Explicit `view=runs` keeps the embedded browse/compare/rerun workspace, including a
selected report; derived/model browsing and direct source/Timeline inspection
results also stay there. Native review has a
same-tab Back to runs entry without a report and a separate selected-report return
for rerun, so neither loops back into automatic review. Existing saved links remain
valid. No movie bytes, data URLs, browser tokens or new media capabilities travel
through MCP, and the opaque App's CSP and bridge remain unchanged.

Browser Back across a recreated opaque host is a qualification boundary, not a
replacement-history guarantee; the explicit reportless browse controls remain
available during a delayed or failed handoff and on the native report.

The primary native report presents measured outcome and original recording first,
with the expanded native Timeline immediately below. Optional pinned model/source
previews do not delay that first response: single-report review loads them through
its authenticated same-origin assets endpoint after bootstrap. Hydration replaces only selected-source panels and disclosure
content, never detaching or moving the attached original player or Timeline. That
endpoint uses
the same current-caller report and exact selected-source readers as asset inspection.
Only the native page permits same-origin connections; the opaque App remains fully
self-contained. Loading or unavailable previews stay distinct and compact.

Selecting a native event seeks only its recorded request/observation frame; ordinary
video play or manual seeking selects the latest accepted event at or before that
actual mapped frame. Equal-time exchanges keep their native order, while an explicit
selection remains selected during its programmatic seek. Initial state, unmapped
exchanges, partial recordings and semantic-only branches remain truthful. These
presentation controls change no report, native ancestry, clock or simulation.

## Standalone recording projection state

Standalone review describes playback availability from its verified media projection
for the exact selected trial and native point. Independently readable asset
metadata alone does not establish a usable frame map or player. A recorded member
whose projection is unavailable keeps the report/history visible and offers an
explicit reload of the same selection. Known semantic-only branches and unresolved
native points keep their existing distinct explanations. Embedded asset review
retains its existing caller-checked member availability behavior.

Recording projection failures retain only the existing closed operation stage,
typed failure class and numeric upstream status/code when supplied. They never
log arbitrary errors, source/report identities, URLs or grant values. Media route
authorization and Range behavior are unchanged; reload performs ordinary current
caller checks and does not retry a Task or choose another trial.

## Opening an authored event from a retained run

The full-page reviewer and the embedded App use the selected run’s frozen
participant and scene references. A participant link identifies that participant’s
own source package. The scene link opens the selected composed stage at its
recorded revision. The current caller’s grants govern each link and original film.

A project’s Rhai package names the native exchanges for measured observations.
The adapter passes measured state and bounded, project-selected decision names
to the package. The project owns decision vocabulary, scoring and event names.
Navigation asks the project’s `command` callback to map its proposed exchange to
the existing bounded waypoint payload. Its `observe` callback returns the exact
measured exchange, and `halt` chooses its lifecycle exchange. Paired projects
expose one `participant_result(state, participant)` callback returning that
participant’s label, score and measured physics-step balance.
In paired execution each slot retains its own accepted exchange and native point
at the shared physical boundary. The physical adapter owns the time and motion
limits, ordered atomic commit and cancellation. A project that exposes a score
supplies its value for the requested participant through the same Rhai program.

The shared event control displays the retained project label or literal exchange
name. Selecting it opens that exact point in the loaded native ancestry and seeks
the trial’s original film to the first captured frame at or after the measured
boundary. The same join drives single, comparison and grid review. Repeated
literals retain their own occurrence and point. An exchange with no recorded
boundary remains inspectable in native history. For historical evidence the
reviewer uses available retained associations and presents missing media or
unresolved points explicitly.

New reports retain the actual accepted point for each measured observation and
the request points committed at its physical start boundary. Historical evidence
joins exact retained literal rates in order. Where a historical navigation report
has no literal rate, the native exchange’s `physics-steps` parameter and the
ordered measured intervals establish the available association. Unresolved
associations keep independent history and film navigation.

## Native controller contracts

An authored Rhai definition selects an installed Robot Lab Gym `native_task`.
Inference additionally references one `controller_contract` Rhai file beside its
pinned controller package. The server reads/evaluates those exact authorized bytes
with the existing restricted Program, binds the expected interface to the selected
checkpoint digest and passes data to the private worker. A paired participant has
its own reference. No model catalog or project Python resolves the task.

Training selects the native task without an incoming checkpoint and retains its
actual observation/action interface at export. Evaluation uses independently
recorded producer/publisher expectations tied to those weights. The worker checks
required admitted URDF joints before constructing an automatically resetting
environment, then checks the installed native managers and policy clock. Source
availability, capability and measured controller fitness remain separate facts.


## Native project discovery and immutable review

The ordinary Simulation entry opens Projects. Discovery lists only repositories
whose caller-authorized native Lore repository metadata contains the exact text
key `veoveo.sim.project` with value `true`. Names, scenario-shaped files, missing
metadata and non-text truthy values do not admit a repository to this list.
Sim requests the exact key and text value through Hub's repository-listing HTTP
contract. Hub returns matching caller-readable repositories and each repository's
actual default branch; Sim requires the explicit matching value in that response.
An unavailable discovery read remains an error or a marked incomplete response,
never proof that no projects exist. No registry or background source scan is
introduced.

Selecting a project initially uses its actual native repository default branch.
The UI never substitutes a matching historical run branch, the word `main` or the
first alphabetically listed branch. A person may explicitly choose another readable
branch; each definition inspection freezes its returned revision. A saved report's
exact definition and original files remain independently inspectable under current
caller grants, regardless of present discovery metadata or execution schema.

Saved-run asset inspection derives model, scene and governing-package references
from that report's validated retained selection and exact Inputs membership. It
still reads/verifies the original pinned source bytes, including Rhai definitions,
but does not parse them through the current launch contract. Missing historical
fields remain absent with literal pinned source links; they are not replaced with
current definitions or launch eligibility. Explicit report, point, trial, derived
and source entries supersede the bare Projects entry and stale asynchronous reads.

Read-only definition inspection projects the existing source-selection/display fields
from the one bounded native Rhai evaluation before native typed decoding. Nested
participant, training and acceptance projections use the same explicit read fields.
This is necessary because the native decoder rejects all ignored fields, including
otherwise valid launch-only fields. The original evaluated value independently enters
the historical strict parser. Its compatibility result describes that historical
format.
Malformed selected references or wrong types in displayed fields remain errors.

## Native Timeline review

The review consumes upstream Axionomy's `timelines` API, `TimelinesView` and
unmodified `TimelineTree`. A timeline contains the browsable steps and branches;
a point's history remains its immutable past. `inspect_timeline` keeps the existing
report/trial/point selection and caller-authorized snapshot boundary. Typed and
web clients omit `trial` and `point` when no explicit selection is supplied. Its native
DTOs are projected directly, without another event or branch schema. Recorded
exchange labels come from the native document, not inferred mission rate names.

The Timeline is always visible immediately after the original player, or after
the run/trial summary when recording is absent. It precedes participant/environment
cards, optional asset errors and raw physical observations. The outer review owns
one visible Timeline heading, including loading or unavailable states; the native
adapter supplies the graph and exchange inspector without another heading. It opens as a branch overview, with native refs available as
named navigation. The presentation joins a parent and its only child only when
the child starts at that parent's actual tip. True forks, interior branches,
roots and every native label remain intact. Every drawn step resolves through
its original segment to the canonical native point; a boundary stays on its
actual parent. No economic ancestry or retained state is rewritten. Opening a
late point visibly marks it in the condensed tree and preserves its exchange and
media cue without scrolling to a clipped storage-segment tail. A reader can open
all native segments, return to the overview or pick a native step/ref. Those actions reuse
the existing exact point route, including independent sibling-camera authorization.
Wide native content stays inside its own keyboard-accessible scrollport.
An inline named-ref tag before a line's tip can cover later step circles. The
review leaves that ref in the named navigation above the graph and keeps a hidden
layout anchor at its exact step instead of painting the duplicate inline tag.
Terminal tags remain inline. This applies to both overview and full-segment views;
native layout anchors, branch structure and canonical point selection are unchanged.
Four-trial review places the selected trial's shared batch Timeline above the
camera grid, with all native refs available together. Other per-trial inspectors
remain optional; a failure in that selected projection stays explicit.

Read-only inspection supports the installed Axionomy producer and the precisely
verified previous `fb91e1cc677582eaaf8203a90fdfb424e4ba1d54` producer. Upstream leaves
its store format unchanged; the current native store/engine validates the retained
bytes, digest, package and ancestors. The projection records producerEngineRevision
and the actual reader engineRevision separately. Unknown producers fail closed.
This read-only allowance changes neither execution/replay guards nor a retained
record; actual old snapshots must pass native inspection qualification before release.

### Nexus delivery Timeline

A Nexus worker records the canonical native head and its Axionomy producer in
the final physical report. The retained native store remains the authority for
the task's `runs/{task}/head`, delivery refs and observation definitions.
`inspect_timeline` re-admits the report and the snapshot using the current
caller, then opens the original bytes after checking their digest and size.
The report head, when recorded, must match the native ref. Each reported
delivery must match its native ref, exact recorded observation tick, native
ancestor and replayed receipt. Other native steps on the same ancestor chain
remain inspectable without a delivery tick. A run with no steps has its
actual step-zero state and no exchange. Historical Nexus reports that lack
the head and producer use the verified task ref and leave producer provenance
absent. A conflicting point, unknown explicit producer, incomplete evidence or
independent snapshot refusal leaves the report readable with Timeline unavailable.

Native `Engine::export` puts those exact refs and reachable native history into
an inspection-only in-memory package named for the task. Studio reads that
package's original points, segments, exchanges and account changes. The copy
does not add a run, exchange or ancestor, and never changes the retained
Artifact. Apart from its native package metadata the consumer adds only the
verified delivery tick for each point. Selecting a delivery in the App opens
that point in the existing TimelineTree, independently of pose recording and
Earth access. Inspecting history performs no physics or domain actions.

When the selected native point is the run's canonical root or a verified
delivery, the replay actions open the current authorized pose recording at
its exact physical tick. Earth requires verified geographic eligibility.
The root maps to tick zero. Other native steps
may have no captured physical tick. The App names that absence and offers
the ordinary recording link. A replay action first rechecks the report and
uses only its currently authorized pose recording.
The App's run link also carries the selected native point after a verified
history read. Opening that link in another App view re-reads the report and
projects the requested point as the current caller before showing it.

An authorized rerun starts an ordinary new Task using `sim__run` with
`parentReport`. For the inspected Nexus report, `inspect_run` advertises
Task input reuse only when the caller can run and owns the same deployment's
terminal Task with a saved scenario URL bound to the exact report input digests.
This local Task lookup shares the admission check and exposes no URL. The
additional `canApplyMove` field describes the caller's control grant at
inspection. Neither field authorizes source reads or the subsequent action.
The Timeline shows **Run again with URL** when reuse is unavailable and focuses
the existing form for that report. It shows fork and move actions only with
Task input reuse and the applicable recording, Timeline and control checks.
Full reviews and callers without run permission offer no launch actions.

The Timeline's **Run again** action asks Sim to recover the
original scenario URL from the same owner's retained Nexus Task on the
same deployment. Sim compares that Task's admitted input digests to the
selected report before using its URL. The URL stays in the existing Task
request and is never returned to the App. A caller who holds only the
report, whose Task has expired, or whose original source has moved or
become unreadable can enter a fresh `scenarioUrl` in the same field.
Sim independently re-reads the report as the caller, binds the exact
report Artifact and digest, and checks the original scenario digest before
executing setup. The admitted model and setup-data digests must all match
the report, in order. The worker reauthorizes the parent and rechecks these
inputs before physics. The new Task starts at tick zero, records its own
native history, and gives its retained report and products the existing
parent Artifact lineage. It neither advances the parent's native ref nor
claims a semantic fork. External URLs and private source locators are
omitted from retained reports; historical reports with the original input
digests use the same fresh URL path. An ordinary Nexus launch does not need
a parent report.

A selectable-point fork needs an independently authorized, exact
physical checkpoint or deterministic reconstruction at that point, including
solver state, guest memory and controls, scenario inputs and event ordering.
The initial continuation uses reconstruction. Nexus's scene upload
reinitializes solver state and is not a checkpoint. Sim re-admits the exact
scenario, model and setup inputs, creates fresh guest instances, and
executes the normal fixed steps. It supplies the retained caller commands
at their actual effective ticks, lets the original Rhai hooks produce
their own actions, and checks the prefix against the retained poses and
observed deliveries. A mismatched prefix refuses continuation. The first
qualification compares measured poses and solver readbacks at the fork and
over an unchanged control interval on the same solver build and backend.
Cross-adapter equivalence needs its own proof. A point inside several
receipts recorded at one tick is not a physics boundary until the runtime
can preserve and resume those ordered events.

An ordinary `sim__run` request adds `forkPoint` to `parentReport` to select
continuation. Fork admission checks the same owner's parent Task and the
separately readable report, native snapshot, pose recording and source bytes.
The worker repeats those checks before starting the child. A native point
without a verified physics boundary remains available for history inspection.
The child retains the prefix's actual run identities and assigns each
completed reroute to the ancestor or child that acknowledged it at its
effective tick. A pending Rhai reroute at the boundary is assigned to the
child only when its solver applies it. The same bounded lineage represents
subsequent forks without rewriting an earlier acknowledgement or route.
The parent report, snapshot and refs are immutable.

An optional Rhai scenario `nativeEconomy` declares an ordinary package URL,
one native `initialRef`, the native candidate sets to use, and optional
`effects` which map an exact native exchange to a typed vehicle reroute.
The package is a raw native redb export or the standard single-file Studio
ZIP. Both fetched and decoded bytes are bounded. Sim reads that ZIP in memory
without extracting paths. Digests identify the original published bytes.
Sim reads it through the scenario's caller-authorized source boundary and
adds its bytes to the ordered setup digests. It installs the native opening
point and the selected candidate definitions with their dependencies, without
copying unrelated refs or histories. The chosen point is a step-zero economy
and supplies the standard `deliver` rate and initial delivery accounts for
the scenario rovers. Scenarios without a native package retain their existing
delivery economy. Other rates and balances, including a dispatch allowance,
are entirely native authored package data.

An interactive action needs a typed, separately granted command on the live
child, solver acknowledgement at its effective tick and idempotent recording
on that child's native timeline. Studio's Moves and Apply use the currently
offered exchange and native assessment at the child's current point. A
purely economic move has no vehicle command. A vehicle effect is available
only for its exact authored exchange. A declined native assessment remains
visible on an offered move. Moves cannot apply `deliver` or change
the reserved delivery accounts' cargo/delivered balances. An exchange that
commands physics also records the actual applied command and tick; delivery
receipts still require measured arrival. Sim lists the candidate sets at the
live child's current native head. Apply requires the selected point and the
same offered program and uses the existing run-control grant. Studio
assessment evaluates the candidate's single exchange. Native Apply takes a
batch with that same exchange as its only member. A successful command
records the native exchange at the solver's acknowledged tick before
delivery observations at that tick. Sim returns the same receipt on an
identical command retry and refuses reuse for another move.
The Timeline also previews the native candidate set from a verified retained
point before any child starts. The ordinary run Task can carry one selected
`forkMove` with its `forkPoint`. Start and control must both be authorized.
The worker reconstructs and reassesses the selected move before applying it
at the first child step. Deliberation uses no live solver or GPU permit.
A repeated command ID returns the first Task only when its original bound
parent, native point, input digests and selected move still agree.

From a retained child, Compare with parent reads its bound parent report and
both pose recordings as the current caller. It verifies the recorded fork
position and matching physical prefix before comparing sampled trajectories.
The retained parent binding must agree with the platform's native Artifact
provenance edge on the child report.
The shared tick stops at the earlier recording's end. The Compare tick button
and Enter in the labeled tick input request the same comparison through the
App bridge, after validating a whole tick within the shared window. The parent
and child each show their execution location from the verified recording and
retained report. Each side separates its recording action from its native
timeline and events. The sides stack when space is limited.
Missing, invalid or conflicting placement refuses the comparison.
The App identifies browser measurements as caller-supplied and explains that
trajectory differences across execution locations can include device effects.
Each side also shows its own final and delivery ticks. The trajectory uses
the actual delivery link for articulated vehicles and the measured root pose
for other vehicles. The App shows a strictly positive separation below one
millimetre as `<1 mm`, for both the selected tick and the peak. An exact zero
still displays as `0.000 m`.

Each side shows a chronological window of route decisions from its authorized
recording. It includes up to four decisions before the selected tick and four
at or after it, with the number omitted in either direction. A Rhai request
shows its source tick and target, followed by its recorded disposition and
the effective tick when applied. Live caller reroutes and native move route
effects show their acknowledged effective tick. A native effect must match
the recorded acknowledgement and the report's native move. A move elsewhere
in the same tick does not establish that match. The comparison verifies the
inherited decisions and the rebinding of a pending Rhai request at the fork.
It can seek to the first different decision in the shared suffix. The
decision projection uses the recordings independently of native snapshot access.

The comparison can open either recording in Bevy 3D or, when geographic, in
Earth at the compared tick. Each action rechecks the selected recording
under current access and keeps the child's selected Timeline point in the
source history entry alongside the verified `compareTick`. The Hub host
replaces that entry in place. A successful explicit seek or reopening of the
visible comparison updates the same address with the selected child point
when its Timeline is ready.
Back, reload and a copied Runs link reopen the authorized child and request
its comparison once at the named whole tick, including zero. The inspected
child supplies the fork binding, and the comparison read checks the shared
tick limit. The selected Timeline point is read separately. The comparison
can be hidden to return to the Timeline and clear the address's compare tick.
Ordinary replay and live viewer links clear that field on their source entry.
A refused or changed recording clears both sides of the comparison and leaves
the child's Timeline available to retry. The ordinary authorized pose file
remains available.
Native point links use the normal Timeline inspector after separately checking
the corresponding native snapshot. The comparison authorizes and validates
both native snapshots independently and reads them concurrently, without
holding an inspection slot during either download. It projects the readable
snapshots in sequence in one blocking job with one slot from the existing
inspection pool. The parent is inspected at the fork point and the child at
its retained head. A readable child history must contain the fork point. An
unavailable snapshot leaves that side's native links unavailable while the
other side and the independent recording comparison remain readable. A
comparison and a separate selected-point inspection from the same App page
can use the two existing slots without competing for a third. If no slot is
free, the native links stay unavailable for that comparison read.

The parent Nexus report also opens its run family. Retained children use
the existing caller-filtered `list_runs {parentReport}` and its native
Artifact edge and report digest checks. A retained Nexus child can identify
itself as a rerun or a fork after checking that it ran with the parent's
original inputs. For a fork, the list also exposes the point and physics
tick recorded at admission, checked against the readable parent's Task and
clock. Family details are scoped to parent-filtered pages. For a step-zero
fork whose parent report has a later head, the row relies on the producer's
recorded root membership check. A fork row can select its parent point in the
existing Timeline, which reads the parent's current authorized snapshot and
verifies the point before showing it. Opening the child uses its ordinary
report action and authorization.

The active list reads the current
owner's ordinary Sim Task pages and compares every task's admitted parent
binding against that same currently readable report. It includes waiting
and cancelling state where observed, with an exact solver tick and native
point only once the matching world publishes them. A direct Task link reads `sim://runs/{run}` as its current owner on the
same Sim deployment. This read-only resource identifies the native Task
state, current observations and any presently readable retained report.
It uses the native Task snapshot and never returns the Task request.

If evidence publication reaches its deadline after the world has stopped,
the Task fails with `simulation_retention_pending` and the native run UUID.
The Task status stays failed. The owner can explicitly retry report publication
with `retry_run_retention` under the usual run and read grants. The retry uses the
same deployment, stopped invocation, admitted input digests, owner labels
and frozen members. It works for older failed Tasks with the same verified
stopped evidence. It performs the ordinary Artifact transaction with current
caller authority and the original upload identities. It never starts a
simulation or changes the Task outcome. The status resource reads an existing
receipt and reauthorizes the report before returning a link. An eligible
failed run without a receipt offers Retry report publication in the App.
Opening or polling that view does not publish any evidence.

Recent runs refreshes its sidebar while a launch is pending or a Task is
open. Automatic report selection, including a deferred initial report link,
requires an idle view and a current selection generation. An explicit
report, project or Task selection can still replace the current view.

Recent Nexus rows use the existing caller-authorized report reads to show
an optional `nexusSummary` with the recorded execution, fork tick, last
measured tick and delivery count where known. A recorded zero
remains visible, and a known execution or fork tick can accompany a failed
status. The summary contains only facts about that report. Native family
rows keep their labels based on the verified relationship. Recent row
labels include the available facts, outcome and time for screen readers.

The Hub App bridge still reserves `tasks/get`, `tasks/update` and
`tasks/cancel` for Tasks started by the current page. The page keeps that Task handle
separate from the native run UUID in authorized Sim observation metadata.
An absent or changed observation binding retires live controls while the
Task status remains available. Reopening a run
does not enable those operations. Opening or closing its view leaves
all other Tasks and their clocks running. Reopening observes the run or
reads its report without starting or attaching an executor. The Task panel can return
to its known parent and start another child in the same tab; returning retires
only that tab’s observer. Reruns have independent
native roots. A fork records its selected parent point without fabricating a
connection to another retained history.

The selected live child can open Studio Moves at the native point returned by
`inspect_moves`. The App requires current Task observation access to display
this view and uses the child's own control permission for Apply. Apply resends
the offered point and program, and acknowledges the solver's exact effective
tick. If the native point has advanced, the App refreshes the candidate
assessment and requires a new deliberate selection. It never retries an old
move at a new point. Stopping or losing access closes live controls. Merely
looking at Moves does not pause physics and creates no other Task.

Delivery poses and semantic points alone do
not restore those physical states. The read-only review exposes no action or
fork until those execution paths are qualified.


### Selected Timeline points and compact inspection

The host review uses a compact, square-edged layout with bounded navigation and
readable authored names. Desktop controls and spacing are denser; coarse-pointer
controls keep accessible touch targets and narrow screens wrap rather than clip.
Studio identifiers, quantities and inspector portals retain Studio's inline visual
treatment instead of inheriting host button padding or card styling.

The selected exchange follows Studio's step view: its actual step is an inspectable
IdLink, an available authored cue precedes the compact native ExchangeView, native
Effects show committed deltas, and the changed-first native StateList folds
unchanged accounts. There is no second always-open balance ledger. Literal keys,
raw frames and snapshot provenance remain in disclosures. A step inspector resolves
that requested frame in the loaded native document, including its full exchange,
receipt and state; it never substitutes the current cursor's frame or a placeholder.
These presentation changes preserve native points, media clocks, roles and the
existing caller-authorized report/trial/point routes.

The exact-point `inspect_timeline` tool retains its document and ancestors through
the requested point. Interactive review can project the recorded head only when
the native engine proves that the selected point is its ancestor. Its explicit
focusNativeStep preserves the selection within that complete document. The Hub
App can request that known head and must verify the exact selected ancestor before
using its complete extent. The UI shows the real recorded denominator and can
inspect Next/End within the loaded document.
A speculative or unrelated native branch retains its own actual endpoint; its
mere presence in the snapshot never attaches the recorded head or movie to it.

Timeline hover/focus inspection shows a short unambiguous native name, its step
and an available recorded event label. Native IDs stay in the existing point
provenance. The upstream tree remains unmodified. Its describe callback renders
a compact child in the native React body portal; scoped portal styles wrap long
authored labels and bound width/height, and the child clamps the native popup's
actual rendered rectangle to the viewport. This applies on keyboard focus and
pointer hover, including the native tree's own scrolling. Viewport resize updates
the open portal without requiring another hover; unmount removes its listener.

## Installed policy episode admission

`native_policy_episode` is an ordinary finite `sim__run` capability. Its restricted
Rhai definition selects an installed manager-based task, native presets, exact model
and consumed scene assets, an independent policy companion and bounded data bindings.
USD dependencies use the same caller-bound native source reads, verified file bytes
and local closure as other scenarios. Primary and declared dependent policies use
Artifact current-caller reads with exact digest/size checks; all bytes are prefetched
before the confined worker starts. Closed binding kinds identify native USD/ground
asset fields or dependent policy fields, never imports, method calls, arbitrary
Python or a source-defined class. The generic service/runtime contain no robot ID,
asset URL, policy digest, course or goal-specific switch.

The native package requests an action through the existing `request`, `command`,
`observe`, `status`, `steps` and `halt` interface. A command supplies a bounded
`max_physics_steps`. Its accepted observation records the original request/accepted
native points, actual interval steps, pre-reset pose/goal/termination sample and
horizontal goal distance. The actual installed command boolean drives the reported
arrival; authored Rhai still decides whether it satisfies the mission. A timeout,
physical terminal, cancellation or missing reliable measurement remains explicit.
No new Task store, semantic state, controller registry or execution service is added.
Normal permission rechecks, immutable executable guard, GPU permit, worker cleanup,
report/snapshot and original movie/frame-map Artifact publication remain authority.
Read-only discovery and pinned source inspection project this current definition
without implying runtime/controller availability or a completed physical run.

The episode mission commits one authored request and its measured observation through
that same Program and native store. The observation retains exact request/accepted
points, completed physics ticks, policy decisions, pre-reset pose, native goal flag,
XY distance and termination terms. The Rhai package decides whether that measurement
satisfies its objective. A timeout does not become an arrival. Camera maps use two
native decisions per frame (25 fps for 5 ms physics and decimation four), including
one real terminal endpoint when off cadence; other capabilities retain their existing
camera contract. The server independently checks decision/tick equality, XY distance
and accepted endpoint pose against the same-invocation camera map.

Dependent policy Artifact authority and declared digest bindings are checked alongside
the primary checkpoint during bounded admission. Their full bytes are downloaded and
hashed under renewable Task authority before execution and verified after worker
reaping, retained as
explicit `dependentPolicies` inputs and included in native Artifact derivation.
Worker readiness diagnostics retain logical source paths rather than job paths.
USD models and each bound USD source use the existing caller-bound native USD stage
inspection and dependency closure; inspection does not infer a URDF package directory
or promise a URDF-only portrait/glTF preview. Independently readable pinned roots
remain reviewable when an optional source composition preview cannot complete.

### Native episode admission and renewable Task authority

A native policy episode creates the ordinary durable Task after bounded caller-bound
source planning, before full asset/weight transfer. Admission freezes the immutable
project and library identities, complete native catalog paths/content addresses and
sizes, the verified scenario/companion bytes and their declared primary/dependent
Artifact identities. Small source and Artifact metadata authorization still uses the
current caller; planning never labels an unread model/texture/checkpoint SHA-verified.
Other capabilities retain their existing complete pre-Task admission behavior.

The Task's normal renewable caller client reauthorizes those same immutable inputs,
composes the native stages, downloads and hashes the complete existing closure and
policies, evaluates the native mission and validates the controller/worker interface
before launching a worker. Changed catalogs, source pins, declared policies or bytes
refuse. Existing byte/file/IPC/physics bounds and post-reap verification stay intact.
No request bearer is persisted or extended and no permission is widened.

A source/authorization failure or cancellation before physics is a real terminal
Task, with the frozen plan and only actually verified source evidence retained;
physical output is absent and no recording or measured steps are invented. A fully
verified run retains the same normal complete Inputs/selection/provenance and Run
again uses the original immutable source, with fresh authority. Cancellation remains
cooperative, the original Task handle is durable and execution recovery stays
InterruptedIndeterminate; source staging never silently redispatches physics.
