import "warehouse-world.rhai" as world;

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
        world: world::configure(["rover-east", "rover-west"], false),
        geographicAnchor: #{latitude: 59.327985, longitude: 18.054060, ellipsoidHeightM: 29.4}
    }
}

fn qualifies(distance_m, speed_mps, settled_ticks) {
    distance_m <= 0.7 && speed_mps <= 0.18 && settled_ticks >= 12
}
