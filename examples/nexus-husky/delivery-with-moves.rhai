fn scenario() {
    let model_url = "husky_drive.wasm";
    let rover = describe_vehicle(model_url);
    if rover.abi_version != 2 || rover.assembly["rootLink"] != "base_link" {
        throw "expected the four-wheel Husky assembly";
    }
    #{
        vehicles: [
            #{
                vehicleUrl: model_url,
                entity: "rover-east",
                properties: [#{key: "steering_gain", value: 2.7}],
                startXzM: [0.0, -1.5],
                destinationXzM: [8.0, -1.5],
                cruiseMps: 1.65,
                arrivalRadiusM: 0.7,
                settleTicks: 12
            },
            #{
                vehicleUrl: model_url,
                entity: "rover-west",
                properties: [#{key: "steering_gain", value: 2.4}],
                startXzM: [0.0, 1.5],
                destinationXzM: [8.0, 1.5],
                cruiseMps: 1.36,
                arrivalRadiusM: 0.7,
                settleTicks: 12
            }
        ],
        maxTicks: 1200,
        geographicAnchor: #{latitude: 59.327985, longitude: 18.054060, ellipsoidHeightM: 29.4},
        nativeEconomy: #{
            url: "warehouse.zip",
            initialRef: "warehouse/start",
            candidateSets: ["warehouse/dispatch", "warehouse/storage"],
            effects: [#{
                exchange: #{rate: "detour", units: "1", bindings: #{rover: "rover/rover-east"}},
                reroute: #{entity: "rover-east", destinationXzM: [10.25, -1.5]}
            }]
        }
    }
}

fn delivered(distance_m, speed_mps, settled_ticks) {
    distance_m <= 0.7 && speed_mps <= 0.18 && settled_ticks >= 12
}
