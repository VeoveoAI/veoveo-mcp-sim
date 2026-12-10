#{
    candidates: #{
        "warehouse/dispatch": #{Listed: [
            #{rate: "detour", units: "1", bindings: #{rover: "rover/rover-east"}},
            #{rate: "scan-label", units: "1", bindings: #{rover: "rover/rover-east"}}
        ]},
        "warehouse/storage": #{Script: #{script: "warehouse", function: "storage"}}
    }
}
