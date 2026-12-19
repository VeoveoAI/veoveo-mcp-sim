import "warehouse-world.rhai" as world;

fn scenario() {
    let model_url = "husky_drive.wasm";
    let vehicle = describe_vehicle(model_url);
    if vehicle.abi_version != 2 || vehicle.assembly["rootLink"] != "base_link" {
        throw "expected the four-wheel Husky assembly";
    }
    #{
        vehicles: [
            #{
                vehicleUrl: model_url,
                entity: "husky",
                startXzM: [0.0, 0.0],
                destinationXzM: [10.0, -1.0],
                cruiseMps: 1.15,
                arrivalRadiusM: 0.55,
                settleTicks: 12
            }
        ],
        maxTicks: 1200,
        world: world::configure(["husky"], false)
    }
}

fn qualifies(distance_m, speed_mps, settled_ticks) {
    distance_m <= 0.55 && speed_mps <= 0.18 && settled_ticks >= 12
}
