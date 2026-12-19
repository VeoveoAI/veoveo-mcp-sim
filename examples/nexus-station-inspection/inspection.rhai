fn scenario() {
    #{
        vehicles: [#{vehicleUrl: "ground_rover.wasm", entity: "inspection-rover",
            startXzM: [0.0, 0.0], destinationXzM: [8.0, 0.0],
            cruiseMps: 2.0, arrivalRadiusM: 0.5, settleTicks: 12}],
        maxTicks: 900,
        world: #{
            rootScope: "https://veoveo.ai/vocab/StationWorld",
            sources: [
                #{scope: "https://veoveo.ai/vocab/PhysicalWorld", path: "physical-world.jsonld"},
                #{scope: "https://veoveo.ai/vocab/StationWorld", path: "station-world.jsonld"}
            ],
            vehicleType: "https://veoveo.ai/vocab/Vehicle",
            eventType: "https://veoveo.ai/vocab/StationInspection",
            eventLabel: "Station inspection",
            measurement: #{kind: "settledArrival", distanceUnit: "m", speedUnit: "m/s", settledUnit: "tick", frame: "local-x-east-y-up-z-south"},
            bindings: [#{entity: "inspection-rover", participant: "https://veoveo.ai/vocab/StationWorld/inspection-rover",
                exchange: #{rate: "inspect", units: "1", bindings: #{inspector: "station/inspector"}}}],
            routePolicy: #{mode: "direct", caller: true, script: true, native: false},
            economy: #{url: "station.zip", initialRef: "station/start", candidateSets: [], effects: []}
        },
        geographicAnchor: #{latitude: 59.327985, longitude: 18.054060, ellipsoidHeightM: 29.4}
    }
}

fn qualifies(distance_m, speed_mps, settled_ticks) {
    distance_m <= 0.5 && speed_mps <= 0.15 && settled_ticks >= 12
}
