let station = model();
station.open(account("station/inspector"), basket([amount(asset("pending-inspection"), 1)]));
station.instance("station", ["inspection"])
