fn scenario() {
    let model_url = "husky_drive.wasm";
    let rover = describe_vehicle(model_url);
    if rover.abi_version != 2 || rover.assembly["rootLink"] != "base_link" {
        throw "expected the four-wheel Husky assembly";
    }
    // Terrain © Lantmäteriet · Markhöjdmodell, via Kart-API
    // https://kart-api.se/en/guides/elevation-sweden/
    // https://creativecommons.org/licenses/by/4.0/
    // The lane-centre RH2000 samples (X 0 through 11 m) are made relative
    // to the highest sample, 3.84 m. The surrounding grid is authored.
    let north = [3.56, 3.58, 3.58, 3.62, 3.65, 3.67, 3.68, 3.68, 3.68, 3.70, 3.70, 3.72];
    let south = [3.65, 3.63, 3.69, 3.71, 3.73, 3.71, 3.75, 3.74, 3.78, 3.77, 3.80, 3.84];
    let across = [0.0, 0.0, 0.0, 0.0, 1.0 / 3.0, 2.0 / 3.0, 1.0, 1.0, 1.0, 1.0];
    let side_taper = [0.0, 0.5, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 0.5, 0.0];
    let heights = [];
    for row in 0..10 {
        for x in -3..15 {
            let sample = if x < 0 { 0 } else if x > 11 { 11 } else { x };
            let end_taper = if x == -3 || x == 14 { 0.0 }
                else if x == -2 || x == 13 { 0.5 } else { 1.0 };
            let north_y = north[sample] - 3.84;
            let south_y = south[sample] - 3.84;
            let height = north_y + (south_y - north_y) * across[row];
            heights.push(end_taper * side_taper[row] * height);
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
            originXzM: [-3.0, -4.5],
            spacingM: 1.0,
            columns: 18,
            rows: 10,
            heightsM: heights
        },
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
