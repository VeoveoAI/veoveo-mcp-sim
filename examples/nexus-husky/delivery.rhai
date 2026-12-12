fn scenario() {
    let module = "husky_drive.wasm";
    let vehicle = describe_vehicle(module);
    if vehicle.abi_version != 2 || vehicle.assembly["rootLink"] != "base_link" {
        throw "expected the four-wheel Husky assembly";
    }
    #{
        vehicles: [
            #{
                vehicleUrl: module,
                entity: "husky",
                startXzM: [0.0, 0.0],
                destinationXzM: [10.0, -1.0],
                cruiseMps: 1.15,
                arrivalRadiusM: 0.55,
                settleTicks: 12
            }
        ],
        maxTicks: 1200
    }
}

fn delivered(distance_m, speed_mps, settled_ticks) {
    distance_m <= 0.55 && speed_mps <= 0.18 && settled_ticks >= 12
}
