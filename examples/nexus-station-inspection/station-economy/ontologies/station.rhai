let station = ontology();
station.declare(account("station/inspector"));
station.declare(asset("pending-inspection"));
station.declare(asset("inspected"));
station.declare(role("inspector"));
station.rate_pattern("inspect");
station
