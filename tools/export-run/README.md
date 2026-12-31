# Export retained Nexus evidence

Run this reviewed local Node program on the authorized Linux Computer, outside
the selected input checkouts. It uses the installed Veoveo CLI's current
non-interactive managed identity. It opens a retained run and its physical
fork ancestors and produces an attached RO-Crate 1.3 with Process Run Crate
0.6 metadata. No Hub or native application write is made.

Provide the selected installation, the exact Task ID and its current retained
report Artifact ID. Create a private parent directory and choose a fresh child
destination. The directory is made visible only when the checks succeed.

```sh
mkdir -p -m 700 ~/scratch/experiment-exports
node tools/export-run/cli.mjs \
  --hub https://veoveo.example.org \
  --run TASK_UUID \
  --report REPORT_ARTIFACT_UUID \
  --output ~/scratch/experiment-exports/selected-run
```

Use the real HTTPS installation origin and native IDs from the selected
run. Use `--link LINK` only when the selected Sim provider is a linked
runner. Its native tool namespace and resource URI use that same link. The
program refuses a different installation from the Computer's configured
Hub when the latter is available.

To include an independently checked delivery measure, also pass one
`--metric REPOSITORY_ID REVISION_SIGNATURE FILE_PATH` for each exact
authored OKF Metric. An optional `--metric-point POINT` selects the same
exact native point for all requested metrics. Without that argument the
metrics use the retained tip. The crate always contains the full retained
physical execution and its ancestor chain. The trusted consumer is part
of this reviewed source checkout. The selected repository never supplies
executable consumer code.

The root dataset links to each included file and a separate CreateAction
for each actual execution. The instrument includes that execution's native
server source revision when recorded by its reporting executable. Older or
standalone reports without it retain a missing-source-revision limit. Each
action cites its recorded instrument,
ordered source roles, member receipts, selected native history and
observations. A repeated observation has one originating Task and point,
and may appear in several histories. A rerun predecessor is a separate
authorized reference. The program checks exact report, recording, snapshot,
source bytes and fork boundaries. It also checks authored metric sources
and fresh native values using the bundled attester. A completed Task can
record an unsuccessful physical outcome.

The exporter uses a fresh native Lore clone at each exact full revision
signature, with the repository and revision checked in the native status
event. It opens only the required files from the logical and contributing
trees and verifies both byte identities. A checkout can materialize more
than those files. The private working directory and every checkout are removed
before publishing. Native source-contributor mapping and the private
script admission fingerprint are owner attestations rechecked at export
time. File hashes, sizes, embedded ground digest and recorded event
bindings can be checked independently against the included bytes. The
native Axionomy store is retained as an opaque checked artifact; the
exporter does not run the solver or replay the native store. Missing native
source slots prevent a reproducible export. Other missing execution
proofs appear in the evidence limits.

Authorized embedded optional references such as a worker-log identity or
a rerun predecessor are kept as references with no copied diagnostic
content. Denial of a required reference embedded in an unchanged native
report prevents publication. Program and model bytes are copied as inert
data. The transfer config and native credentials never accompany the
crate. Recognizable signed URLs, the selected private origin and obvious
credential fields in retained bytes prevent publication. The exporter
does not interpret arbitrary binary or archive contents as a secret
classifier.

The final output contains a single `ro-crate-metadata.json` and generated
files under `data/`. Every data File has an actual byte count, media type,
source identity and SHA-256 of the bytes written. The installation and
provider are represented by an opaque scope fingerprint. The export
confers no rights to distribute the contents.

The command returns a JSON summary with aggregate counts, total bytes,
metadata SHA-256, elapsed time and any recorded evidence limits. Refusals
contain a bounded reason without hidden record identities or a raw
transport error. There is no directory replacement or partial publication.
Allow up to 15 minutes, at most 64 immutable checkouts, 512 data files and
512 MiB of attached output. Each transfer and file read has a separate
size and time bound. The caller's native access is checked again before
publication.

## Deterministic fixture checks

```sh
node --test tools/export-run/export.test.mjs
```

These synthetic native-response fixtures verify the actual exporter, its
bundled attester, file bindings, graph, current-access failure and local
publication. They do not establish actual GPU execution, native read
permissions or a successful installed export. The atomic directory
publication test runs on Linux with GNU mv, the managed Computer's
publication path.
