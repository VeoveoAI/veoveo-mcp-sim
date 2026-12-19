# Station inspection

The same physical rover and Sim executable used by the warehouse example can qualify a station inspection. The scoped definition imports the shared vehicle class and declares a distinct event class. The native package consumes a pending inspection and produces an inspected token. The world narrows the settled-arrival measurement predicate and permits direct route changes.

Build the shared `ground_rover.wasm` using the [warehouse instructions](../nexus-delivery/README.md). Stage it and [`physical-world.jsonld`](../nexus-delivery/physical-world.jsonld) beside `inspection.rhai` and `station-world.jsonld`. Build the native package with the pinned Axionomy CLI.

```sh
axionomy package build station-economy station.zip
```

Publish these exact inputs together in an immutable Lore revision. Use its exact scenario URL to admit a run. Verify the class `https://veoveo.ai/vocab/StationInspection` and the `inspect` receipt through native timeline inspection. At the opening and the measured end the delivery metric must refuse this world.
