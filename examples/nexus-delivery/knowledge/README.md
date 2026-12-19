# Nexus delivery knowledge source

This draft bundle describes accepted delivery history for the warehouse
example. Start at [index.md](index.md). The OKF concepts explain the definitions
with citations to the existing Sim design and ledger. [ontology.yaml](ontology.yaml)
defines the types and relationships. [semantic-model.yaml](semantic-model.yaml)
defines the logical row grain and measures. [mapping.yaml](mapping.yaml)
maps them. Use Sim's [native history](../../../crates/veoveo-mcp-sim/DESIGN.md#native-history-and-outputs)
to supply the authorized events for the two measures.

The reviewed format sources are [Open Knowledge Format 0.3](https://github.com/open-knowledge-format/open-knowledge-format/blob/dfef2d1572aba0f9a1b7d305f6cf02836b62cce1/SPEC.md) and
[Apache Ossie 0.3.0.dev0](https://github.com/apache/ossie/tree/3b324c072294e011abe5c6550325c5036ccb19d6). Use the ontology,
semantic model and standalone mapping schemas from that Ossie revision together.

## Native identity and scope

The selected report, original Task and verified native point establish which
history is being interpreted. Sim's ledger binds an event named
`observation/{entity}` under `runs/{task}/` to its observation and receipt point.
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
designates the authorized projection. This bundle creates no table,
view, index or service, and defines no storage format for the native receipts.

Each root object in the mapping identifies a delivery by `eventId`.
Both `originatedIn` and `appearsIn` are binary links from that root to
a run identified by `runId`. The origin is unique for an accepted event.
Its history membership can have many values. The two links have separate
child object mappings at depth two. An authorized native projection must
establish that each origin exists and that each history contains the event.
Source and mapping validation alone cannot establish those facts.

## Computing a measure

The two [Attested Computations](computations/index.md) select the native
delivery runtime and exact model expressions. Follow the [execution and
verification instructions](references/execute-delivery.md) using the exact
Lore revision containing this bundle. Resolve the definition first, then
compute on an authorized report and optional selected point. The returned
receipt binds the definition closure to the verified event identities. A
consumer can reopen those inputs and independently check the value using the
reviewed local attester. Keep fresh reproducibility distinct from historical
invocation evidence.

## Reading a history

1. Call `sim__inspect_timeline` with the retained report, the optional native
   point and `includeEventOrigins` set to `true`. Require the checked `eventOrigins.meaning.eventType` to be the Delivery class, even for an empty selected history. Check `definitionSource` and its exact logical and contributing revision, positive length and SHA-384 against the declared meaning. Read the returned
   `eventOrigins` together with the selected Timeline point. Keep the report
   and snapshot identities and digests with the result.
2. Bind the following values within one installation and provider. Each
   item in `eventOrigins.events` supplies one row. The source list in
   `eventOrigins.sources` supplies evidence, so joining it to every event
   would multiply the rows.

   | Logical field | Native value |
   |---|---|
   | `history_run_id` | Run URI for `eventOrigins.historyTask` |
   | `origin_run_id` | Run URI for the item's `originTask` |
   | `event_id` | Ordered tuple of that origin URI, the item's `eventRef` and its receipt `point`, encoded as a compact JSON array of strings for the model's String field |

   Use the ordinary `sim://runs/{run}` addresses in this installation.
   Qualify the installation when combining results across installations.
   Do not key an inherited event by the child Task or the tick.
3. Apply the expressions in [the model](semantic-model.yaml) to the rows for
   this one selection. When comparing multiple points of the same run,
   evaluate each selection separately. Combining them under the same
   `history_run_id` would count later events in the earlier selection.

The ordinary Timeline can show delivery cues outside the selected prefix.
Those cues alone establish neither the origin nor membership in the selected
history. If the projection fails, keep the measures unavailable. Only a
successful selection with no events establishes zero.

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
than a complete count. The modeled SQL expressions describe the intended measures and the native
executor admits only their supported delivery-profile semantics.
