import "warehouse-world.rhai" as world;

fn scenario() {
    let url = "warehouse_cart.wasm";
    let vehicle = describe_vehicle(url);
    if vehicle.abi_version != 2 || vehicle.assembly["rootLink"] != "cart"
        || vehicle.assembly_controls["observationLink"] != "cargo" {
        throw "unexpected warehouse assembly";
    }
    #{
        vehicles: [
            #{
                vehicleUrl: url,
                entity: "warehouse-cart",
                startXzM: [0.0, 0.0],
                destinationXzM: [5.0, 0.0],
                cruiseMps: 1.1,
                arrivalRadiusM: 0.55,
                settleTicks: 12
            }
        ],
        maxTicks: 1400,
        world: world::configure(["warehouse-cart"], false),
        geographicAnchor: #{latitude: 59.3275, longitude: 18.0543, ellipsoidHeightM: 40.0}
    }
}

fn qualifies(distance_m, speed_mps, settled_ticks) {
    distance_m <= 0.55 && speed_mps <= 0.18 && settled_ticks >= 12
}
