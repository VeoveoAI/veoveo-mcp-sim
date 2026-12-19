# Execute and verify a delivery measure

Use the Sim provider and the same authorized client for every call. Take the
exact Lore repository ID, 64-character native revision and Metric path from
the authorized source. For example, the bundle's new-deliveries Metric ends
in `metrics/new-deliveries.md`.

1. Call `sim__resolve_metric` with `{"definition":{"repository":"…","revision":"…","path":"…"}}`.
   It returns the checked runtime, measure, expression, unit and the exact
   logical and contributing identities of all required files.
2. Call `sim__compute_metric` with the same definition, the authorized report
   Artifact ID and optional native point. Omit point to use the report tip.
   Keep the structured receipt, including the report and native sources,
   unchanged for the consumer.
3. The consumer calls the reviewed local implementation of
   [delivery.mjs](attesters/delivery.mjs) with its expected request and the
   structured receipt. Its callbacks reopen the exact definition and native
   history through the same selected provider and authenticated client.
   Supply the SHA-256 of the reviewed implementation from the trusted
   consumer package. Never download and execute the referenced file from
   a caller's bundle. Both the server's trusted implementation and the
   consumer's trusted digest must match the pinned attester reference.
4. Display a checked value only if the attester returns `ok: true`. An
   unavailable read, altered receipt, mismatched source, unknown computation
   or incomplete history produces no checked value.

The runtime binds the parameters as report Artifact ID and native point,
not as SQL text. This consumer check establishes fresh reproducibility
from current authorized reads, while historical invocation evidence is a
separate concern.
