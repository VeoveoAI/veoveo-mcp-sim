let definitions = #{
    candidates: #{
        "warehouse/dispatch": #{Listed: [
            #{rate: "detour", units: "1", bindings: #{rover: "rover/rover-east"}},
            #{rate: "scan-label", units: "1", bindings: #{rover: "rover/rover-east"}}
        ]},
        "warehouse/storage": #{Script: #{script: "warehouse", function: "storage"}}
    },
    strategies: #{
        "warehouse/scan-now": #{Policy: #{policy: #{script: "warehouse", function: "scan_now"}}},
        "warehouse/detour-then-scan": #{Policy: #{policy: #{script: "warehouse", function: "detour_then_scan"}}},
        "warehouse/exhausted-detour": #{Policy: #{policy: #{script: "warehouse", function: "exhausted_detour"}}}
    },
    objectives: #{
        "warehouse/scans": #{direction: "maximize", measure: #{State: #{script: "warehouse", function: "scans"}}},
        "warehouse/remaining-permits": #{direction: "maximize", measure: #{State: #{script: "warehouse", function: "remaining_permits"}}}
    },
    experiments: #{
        "warehouse/label-scan": #{
            start: "warehouse/start",
            goal: "warehouse/label-scanned",
            arms: [
                #{strategy: "warehouse/scan-now", start: ()},
                #{strategy: "warehouse/detour-then-scan", start: ()},
                #{strategy: "warehouse/exhausted-detour", start: ()}
            ],
            objectives: ["warehouse/scans", "warehouse/remaining-permits"],
            effort: #{seed: 17, budget: 32, turns: 3},
            trials: 3
        }
    }
};
let target = goal();
target = target.require(account("rover/rover-east"), basket([amount(asset("scan"), 1)]));
definitions.goals = #{"warehouse/label-scanned": #{ontology: "warehouse", goal: target}};
definitions
