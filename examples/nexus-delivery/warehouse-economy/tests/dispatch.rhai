#{
    start: "warehouse/start",
    steps: [
        #{
            exchange: #{rate: "book-storage", units: "1", bindings: #{rover: "rover/rover-east"}},
            status: "Infeasible",
            shortfalls: #{"rover/rover-east": [["credit", "1"]]},
            balances: [["rover/rover-east", "cargo", "1"]]
        },
        #{
            exchange: #{rate: "scan-label", units: "1", bindings: #{rover: "rover/rover-east"}},
            status: "Applicable",
            balances: [["rover/rover-east", "scan", "1"], ["rover/rover-east", "cargo", "1"]]
        },
        #{
            exchange: #{rate: "detour", units: "1", bindings: #{rover: "rover/rover-east"}},
            status: "Applicable",
            balances: [["rover/rover-east", "route-permit", "0"], ["rover/rover-east", "cargo", "1"]]
        },
        #{
            exchange: #{rate: "detour", units: "1", bindings: #{rover: "rover/rover-east"}},
            status: "Infeasible",
            shortfalls: #{"rover/rover-east": [["route-permit", "1"]]},
            balances: [["rover/rover-east", "route-permit", "0"], ["rover/rover-east", "scan", "1"], ["rover/rover-east", "cargo", "1"]]
        }
    ]
}
