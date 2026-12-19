let warehouse = model();
warehouse.open(account("rover/rover-east"), basket([
    amount(asset("cargo"), 1), amount(asset("route-permit"), 1)
]));
warehouse.open(account("rover/rover-west"), basket([amount(asset("cargo"), 1)]));
warehouse.open(account("rover/husky"), basket([amount(asset("cargo"), 1)]));
warehouse.open(account("rover/warehouse-cart"), basket([amount(asset("cargo"), 1)]));
warehouse.instance("warehouse", ["delivery"])
