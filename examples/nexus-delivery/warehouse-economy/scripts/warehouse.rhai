fn storage(state) {
    [exchange("book-storage", #{rover: "rover/rover-east"}, 1)]
}

fn scans(state) {
    state.balance("rover/rover-east", "scan")
}

fn remaining_permits(state) {
    state.balance("rover/rover-east", "route-permit")
}

fn scan_now(state, random) {
    exchange("scan-label", #{rover: "rover/rover-east"}, 1)
}

fn detour_then_scan(state, random) {
    if remaining_permits(state) > 0 {
        exchange("detour", #{rover: "rover/rover-east"}, 1)
    } else {
        scan_now(state, random)
    }
}

fn exhausted_detour(state, random) {
    exchange("detour", #{rover: "rover/rover-east"}, 1)
}
