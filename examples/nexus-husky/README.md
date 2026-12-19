# Clearpath Husky delivery rovers

`delivery-with-moves.rhai` runs two four-wheel-drive Huskies in separate
lanes at a WGS84 street anchor. The same native warehouse economy as the
[delivery example](../nexus-delivery/README.md) records each rover's
delivery and offers an east-rover detour. `delivery.rhai` runs one Husky
locally without a geographic anchor, using the same authored warehouse opening and direct route policy. The model declares `base_link` as its observation link.

`delivery-on-elevation.rhai` uses the same two lanes and warehouse on an
independently authored elevation grid. Both lanes cross a 60 mm rise sampled
every 0.5 m. The grid tapers to the level apron and has no geographic anchor.

`delivery-on-grade.rhai` keeps the street route and anchor with an authored
approach cut into the level apron. Two 1 m lane-centre profiles at local
Z = −1.5 m and +1.5 m use terrain © Lantmäteriet · Markhöjdmodell via
[Kart-API](https://kart-api.se/en/guides/elevation-sweden/), under
[CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). Both profiles
subtract the same highest sample of 3.84 m. The scenario interpolates between
lanes, extends the tracks across the tire footprints and beyond launch and
detour, and tapers the edges to the authored Y = 0 apron. This is a local
relative grade model. The existing WGS84 anchor places the scene without
establishing surveyed ellipsoid heights or road alignment with Earth tiles.

From this directory, build the controller and the existing warehouse package.

```sh
rustc --edition 2024 --crate-type cdylib --target wasm32-unknown-unknown \
  -C opt-level=2 -C panic=abort -C strip=debuginfo husky_drive.rs -o husky_drive.wasm
axionomy package build ../nexus-delivery/warehouse-economy warehouse.zip
cp ../nexus-delivery/{warehouse-world.rhai,warehouse-world.jsonld,physical-world.jsonld} .
```

Publish the scenarios, shared world module and definitions, controller, warehouse package and `visual/` directory together in an immutable caller-readable Lore revision. Enter the exact URL of one scenario in Sim. The chassis and all four continuous wheels have measured poses. The
local and geographic viewers may use their separate chassis and wheel
visuals when the caller can read the package.

## Vehicle and visual sources

The chassis, wheel geometry, wheel offsets and rigid-body inertias derive
from Clearpath Robotics' [Husky description at
`41e15d2`](https://github.com/husky/husky/tree/41e15d283a8d955938204e79554a875264417bb9/husky_description)
under [its BSD license](LICENSE-Clearpath). The example uses primitive
chassis and wheel colliders and sets its own bounded motor speed and effort.
The chassis visual combines the manufacturer's chassis, deck, bumpers,
side rail, sensor arch and Hokuyo meshes. The separate wheel mesh retains
the manufacturer's tread and hub geometry. The conversion assigns material
regions and preserves the meshes' metre-scale link-local positions. It
uses the measured axle planes and actual face normals to shade each rubber
sidewall continuously, with a distinct tread and metal hub. Both flank
planes share a local XZ projection and an embedded matte rubber texture
with subtle concentric rings. The texture is an authored example finish
and does not represent the manufacturer's markings or change the wheel shape. The
optional 300 mm arch and front Hokuyo use separate mounts on the standard
top plate. Conversion checks that the Hokuyo bracket meets the plate at
its actual footprint.

The example deck finish adds a removable-looking equipment cover, traction
ribs, recessed mounting holes, fasteners and two small amber edge inserts.
These are authored details of this simulation example. The existing curved
Hokuyo wall gets a satin optical finish while its housing and cap keep their
separate appearance. The details preserve the vendor mesh geometry, link
axes and metre-scale body envelope and have no simulated sensor or control
function.

The four wheel cylinders use a 0.1778 m radius to approximate the rigid
tire’s outer tread envelope. Measuring a pneumatic tire’s effective
rolling radius or verifying terrain contact requires separate evidence.
When editing the cylinders, keep the controller’s `WHEEL_RADIUS_M` in
sync and rebuild the Wasm so its embedded URDF and reported wheel
geometry follow the change.

The GLBs are committed so the simulation package can be built without a
graphics conversion toolchain. Regenerate them with Assimp 5.4 and Blender
5.3 using a clean checkout of the pinned source. Set `ASSIMP_BIN` and
`BLENDER_BIN` to your installed tools when necessary.

```sh
./convert-visuals.sh /path/to/husky /path/to/new-output
```
