// Shared authored warehouse bindings. The host resolves every term and validates the native exchanges.
fn configure(entities, permit_required) {
    let bindings = [];
    for entity in entities {
        bindings.push(#{
            entity: entity,
            participant: "https://veoveo.ai/vocab/WarehouseWorld/" + entity,
            exchange: #{rate: "deliver", units: "1", bindings: #{rover: "rover/" + entity}}
        });
    }
    let effects = [];
    let mode = "direct";
    let candidate_sets = [];
    if permit_required {
        mode = "permitRequired";
        candidate_sets = ["warehouse/dispatch", "warehouse/storage"];
        effects.push(#{
            set: "warehouse/dispatch",
            exchange: #{rate: "detour", units: "1", bindings: #{rover: "rover/rover-east"}},
            reroute: #{entity: "rover-east", destinationXzM: [10.25, -1.5]}
        });
    }
    #{
        rootScope: "https://veoveo.ai/vocab/WarehouseWorld",
        sources: [
            #{scope: "https://veoveo.ai/vocab/PhysicalWorld", path: "physical-world.jsonld"},
            #{scope: "https://veoveo.ai/vocab/WarehouseWorld", path: "warehouse-world.jsonld"}
        ],
        vehicleType: "https://veoveo.ai/vocab/Vehicle",
        eventType: "https://veoveo.ai/vocab/Delivery",
        eventLabel: "Delivery",
        measurement: #{kind: "settledArrival", distanceUnit: "m", speedUnit: "m/s", settledUnit: "tick", frame: "local-x-east-y-up-z-south"},
        bindings: bindings,
        routePolicy: #{mode: mode, caller: true, script: true, native: permit_required},
        economy: #{url: "warehouse.zip", initialRef: "warehouse/start", candidateSets: candidate_sets, effects: effects}
    }
}
