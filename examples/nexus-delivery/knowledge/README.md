# Nexus delivery knowledge source

This draft bundle describes accepted delivery history for the warehouse
example. Start at [index.md](index.md). The OKF concepts explain the definitions
with citations to the existing Sim design and ledger. [ontology.yaml](ontology.yaml)
defines the types and relationships. [semantic-model.yaml](semantic-model.yaml)
defines the logical row grain and measures. [mapping.yaml](mapping.yaml)
maps them. The two metrics need an authorized projection from native evidence
before they can be evaluated for a real run.

The reviewed format sources are [Open Knowledge Format 0.3](https://github.com/open-knowledge-format/open-knowledge-format/blob/dfef2d1572aba0f9a1b7d305f6cf02836b62cce1/SPEC.md) and
[Apache Ossie 0.3.0.dev0](https://github.com/apache/ossie/tree/3b324c072294e011abe5c6550325c5036ccb19d6). Use the ontology,
semantic model and standalone mapping schemas from that Ossie revision together.

## Native identity and scope

The selected report, original Task and verified native point establish which
history is being interpreted. Sim's ledger binds an event named
`delivery/{entity}` under `runs/{task}/` to its observation and receipt point.
A fork establishes the inherited references under the child's Task but
preserves the verified native point and observation. See the
[native history contract](https://github.com/VeoveoAI/veoveo-mcp-sim/blob/3e8b21be77889db92618907eed19679effd23aef/crates/veoveo-mcp-sim/DESIGN.md#native-history-and-outputs)
and [ledger](https://github.com/VeoveoAI/veoveo-mcp-sim/blob/3e8b21be77889db92618907eed19679effd23aef/crates/veoveo-mcp-sim/src/nexus/ledger.rs).

`history_run_id` and `origin_run_id` denote native simulation Task identities
qualified within their installation and owning provider. These are distinct
from the Axionomy run segment identifiers inside its native points. `event_id`
denotes the identity established by the original Task, delivery event reference
and verified receipt point. Resolve the origin through verified ancestry.
Preserve it when mapping inherited events. Equal labels, physical ticks or
local event reference names alone cannot establish equality across runs.
The owner supplies the scoped identities and proves their relationship to the
native evidence. The logical model specifies their meanings.

The `DELIVERY_HISTORY` relation has one row per history and event at the
selected native point. Its composite key is required because a delivery can
appear in several histories. The source name `logical.delivery_history`
designates the proposed authorized projection. This bundle creates no table,
view, index or service, and defines no storage format for the native receipts.

Each root object in the mapping identifies a delivery by `eventId`.
Both `originatedIn` and `appearsIn` are binary links from that root to
a run identified by `runId`. The origin is unique for an accepted event.
Its history membership can have many values. The two links have separate
child object mappings at depth two. An authorized native projection must
establish that each origin exists and that each history contains the event.
Source and mapping validation alone cannot establish those facts.

## Conceptual example

The labels in this table are illustrative, with no association to real Tasks,
receipts or stored records. A parent records a first delivery, a child fork
adds a second, and a grandchild fork adds a third. A fresh rerun of the scenario
produces three corresponding deliveries with independent event identities.

| Selected history (label) | Event labels in that history | New deliveries | Total deliveries |
|---|---|---:|---:|
| Parent P | P1 | 1 | 1 |
| Child C | P1, C2 | 1 | 2 |
| Grandchild G | P1, C2, G3 | 1 | 3 |
| Rerun R | R1, R2, R3 | 3 | 3 |

P1 has one origin, P, and appears in P, C and G. C2 originates in C and
appears in C and G. R1 originates in R and is distinct from P1 even if both
have equal measurement ticks. The logical projection has nine rows across
the four histories. The counts are evaluated separately for each selected
history. Swapping the origin and history fields would change the inherited
memberships and the counts. Flattening a binary link into its object's root
would lose the relationship.

A complete verified history with zero deliveries gives zero for both metrics.
If an event's origin or the history's completeness cannot be established under
the caller's current source permissions, report the missing evidence rather
than a complete count. The modeled SQL expressions describe the intended
measures. An attested computation still needs the native authorized executor
and independent checker specified by the platform proposal.
