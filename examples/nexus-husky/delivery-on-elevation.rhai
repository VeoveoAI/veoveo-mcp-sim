fn scenario() {
    let model_url = "husky_drive.wasm";
    let rover = describe_vehicle(model_url);
    if rover.abi_version != 2 || rover.assembly["rootLink"] != "base_link" {
        throw "expected the four-wheel Husky assembly";
    }
    // Independently authored test course in local metres.
    let crown = [
        0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.007, 0.024, 0.043,
        0.055, 0.060, 0.060, 0.060, 0.055, 0.043, 0.024, 0.007, 0.0, 0.0,
        0.0, 0.0, 0.0, 0.0, 0.0
    ];
    let taper = [0.0, 0.4, 0.8, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 0.8, 0.4, 0.0];
    let heights = [];
    for weight in taper {
        for height in crown {
            heights.push(weight * height);
        }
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
        ground: #{
            originXzM: [-2.0, -3.5], spacingM: 0.5,
            columns: 25, rows: 15, heightsM: heights
        },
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
