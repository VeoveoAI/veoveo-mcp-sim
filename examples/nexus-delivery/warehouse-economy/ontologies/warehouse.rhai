let warehouse = ontology();
for name in ["rover/rover-east", "rover/rover-west", "rover/husky", "rover/warehouse-cart"] {
    warehouse.declare(account(name));
}
for name in ["cargo", "delivered", "route-permit", "scan", "credit"] {
    warehouse.declare(asset(name));
}
warehouse.declare(role("rover"));
for name in ["deliver", "detour", "scan-label", "book-storage"] {
    warehouse.rate_pattern(name);
}
warehouse
