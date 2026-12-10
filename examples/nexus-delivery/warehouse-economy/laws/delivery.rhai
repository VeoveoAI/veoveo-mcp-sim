[
    ["deliver", #{
        consume: [["rover", [["cargo", "1"]]]],
        produce: [["rover", [["delivered", "1"]]]],
        preserve: [], distinct: [], accounts: []
    }],
    ["detour", #{
        consume: [["rover", [["route-permit", "1"]]]],
        produce: [], preserve: [], distinct: [], accounts: []
    }],
    ["scan-label", #{
        consume: [], produce: [["rover", [["scan", "1"]]]],
        preserve: [], distinct: [], accounts: []
    }],
    ["book-storage", #{
        consume: [["rover", [["credit", "1"]]]], produce: [],
        preserve: [], distinct: [], accounts: []
    }]
]
