fn scenario() {
    let model_url = "ground_rover.wasm";
    let rover = describe_vehicle(model_url);
    let tunables = rover.properties;
    #{
        vehicles: [
            #{
                vehicleUrl: model_url,
                entity: "rover-east",
                properties: [#{key: "traction_gain", value: tunables[0].default_value}],
                startXzM: [0.0, -1.5],
                destinationXzM: [8.0, -1.5],
                cruiseMps: 2.0,
                arrivalRadiusM: 0.7,
                settleTicks: 12
            },
            #{
                vehicleUrl: model_url,
                entity: "rover-west",
                properties: [#{key: "traction_gain", value: 48.0}],
                startXzM: [0.0, 1.5],
                destinationXzM: [8.0, 1.5],
                cruiseMps: 2.0,
                arrivalRadiusM: 0.7,
                settleTicks: 12
            }
        ],
        maxTicks: 900,
        nativeEconomy: #{
            url: "warehouse.zip",
            initialRef: "warehouse/start",
            candidateSets: ["warehouse/dispatch", "warehouse/storage"],
            effects: [#{
                exchange: #{rate: "detour", units: "1", bindings: #{rover: "rover/rover-east"}},
                reroute: #{entity: "rover-east", destinationXzM: [10.25, -1.5]}
            }]
        },
        geographicAnchor: #{latitude: 59.327985, longitude: 18.054060, ellipsoidHeightM: 29.4}
    }
}

fn delivered(distance_m, speed_mps, settled_ticks) {
    distance_m <= 0.7 && speed_mps <= 0.18 && settled_ticks >= 12
}
