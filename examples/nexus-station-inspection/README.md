# Station inspection

The same physical rover and Sim executable used by the warehouse example can qualify a station inspection. The scoped definition imports the shared vehicle class and declares a distinct event class. The native package consumes a pending inspection and produces an inspected token. The world narrows the settled-arrival measurement predicate and permits direct route changes.

The script reads its inputs from this directory at its own immutable revision.
After updating the [shared rover or physical definitions](../nexus-delivery/README.md),
refresh the local copies. Rebuild the native package with the pinned Axionomy CLI
when the station economy changes.

```sh
cp ../nexus-delivery/ground_rover.wasm ../nexus-delivery/physical-world.jsonld .
axionomy package build station-economy station.zip
```

Publish these exact inputs together in an immutable Lore revision. Use its exact scenario URL to admit a run. Verify the class `https://veoveo.ai/vocab/StationInspection` and the `inspect` receipt through native timeline inspection. At the opening and the measured end the delivery metric must refuse this world.
