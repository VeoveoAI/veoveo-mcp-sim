// Reviewed independent consumer for the veoveo-sim-delivery-v1 runtime.
// Inputs and fresh read results are ordinary parsed MCP structured content.
// The caller binds both readers to its same authenticated provider. The
// implementation digest comes from the trusted package, never the receipt.

const hex = (s, length) => typeof s === "string" && s.length === length && /^[0-9a-f]+$/.test(s);
const text = s => typeof s === "string" && s.length > 0;
const uuid = s => typeof s === "string" && /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/.test(s);
const path = s => text(s) && !/[%?#:\\\x00-\x1f]/.test(s)
    && s.split("/").every(part => part && part !== "." && part !== "..");

function require(condition, reason) {
    if (!condition) throw new Error(reason);
}

function keys(value, expected) {
    return value !== null && typeof value === "object" && !Array.isArray(value)
        && Object.keys(value).length === expected.length
        && expected.every(key => Object.hasOwn(value, key));
}

function equal(a, b) {
    if (a === b) return true;
    if (a === null || b === null || typeof a !== "object" || typeof b !== "object") return false;
    if (Array.isArray(a) !== Array.isArray(b)) return false;
    const fields = Object.keys(a);
    return fields.length === Object.keys(b).length
        && fields.every(k => Object.hasOwn(b, k) && equal(a[k], b[k]));
}

function identity(source) {
    return keys(source, ["repository", "revision", "path"])
        && hex(source.repository, 32) && hex(source.revision, 64) && path(source.path);
}

// Bind the expression independently. This recognizes the limited grammar and
// does not take an operation from the receipt or execute SQL.
function bindMeasure(definition) {
    const expression = definition.expression;
    require(text(expression) && expression.length <= 256 && /^[\x00-\x7f]+$/.test(expression),
        "unsupported-expression");
    const tokens = expression.trim().replace(/[()=]/g, token => ` ${token} `).trim().split(/[ \t\r\n\f\v]+/);
    require(tokens[0].toLowerCase() === "count" && tokens[1] === "("
        && tokens[2]?.toLowerCase() === "distinct" && tokens.at(-1) === ")",
        "unsupported-expression");
    const body = tokens.slice(3, -1);
    const total = body.length === 1 && body[0] === "event_id";
    const own = body.length === 8
        && body[0].toLowerCase() === "case" && body[1].toLowerCase() === "when"
        && body[2] === "origin_run_id" && body[3] === "=" && body[4] === "history_run_id"
        && body[5].toLowerCase() === "then" && body[6] === "event_id"
        && body[7].toLowerCase() === "end";
    const file = definition.definition.path.split("/").at(-1);
    if (total && definition.measure === "total_deliveries" && file === "total-deliveries.md")
        return {operation: "allDistinctEvents", include: () => true};
    if (own && definition.measure === "new_deliveries" && file === "new-deliveries.md")
        return {operation: "distinctOriginEvents", include: (event, history) => event.originTask === history};
    throw new Error("inconsistent-measure");
}

function verifyDefinition(expected, definition, implementationSha256) {
    require(keys(definition, ["definition", "runtime", "dataset", "measure", "expression", "unit", "staleAfter", "sources"])
        && equal(expected, definition.definition)
        && identity(expected) && definition.runtime === "veoveo-sim-delivery-v1"
        && definition.dataset === "DELIVERY_HISTORY" && definition.unit === "deliveries",
        "definition-binding");
    require(hex(implementationSha256, 64)
        && keys(definition.sources, ["index", "metric", "computation", "model", "mapping", "ontology", "executor", "attester"]),
        "definition-sources");
    const parts = expected.path.split("/");
    require(parts.at(-2) === "metrics", "definition-path");
    const root = parts.slice(0, -2).join("/");
    const prefix = root ? root + "/" : "";
    const paths = new Set();
    for (const source of Object.values(definition.sources)) {
        require(keys(source, ["logicalPath", "contributor", "sha256", "size"])
            && path(source.logicalPath) && source.logicalPath.startsWith(prefix)
            && identity(source.contributor)
            && hex(source.sha256, 64) && Number.isSafeInteger(source.size)
            && source.size > 0 && source.size <= 128 * 1024
            && !paths.has(source.logicalPath), "definition-sources");
        paths.add(source.logicalPath);
    }
    require(definition.sources.index.logicalPath === prefix + "index.md"
        && definition.sources.metric.logicalPath === expected.path
        && definition.sources.attester.sha256 === implementationSha256, "attester-binding");
    return bindMeasure(definition);
}

function verifyHistory(receipt, history, binding) {
    require(history?.report === receipt.report && history.point === receipt.point
        && history.engineRevision === receipt.engineRevision && hex(history.engineRevision, 40)
        && Array.isArray(history.ancestors) && history.ancestors.at(-1) === history.point
        && equal(history.eventOrigins, receipt.eventOrigins), "history-binding");
    const origins = history.eventOrigins;
    require(keys(origins, ["historyTask", "sources", "events"])
        && uuid(origins.historyTask) && Array.isArray(origins.sources)
        && origins.sources.length > 0 && Array.isArray(origins.events), "history-sources");
    const tasks = new Set();
    for (const source of origins.sources) {
        require(keys(source, ["task", "report", "reportSha256", "snapshot", "snapshotSha256"])
            && uuid(source.task) && uuid(source.report) && uuid(source.snapshot)
            && hex(source.reportSha256, 64) && hex(source.snapshotSha256, 64)
            && !tasks.has(source.task), "history-sources");
        tasks.add(source.task);
    }
    const selected = origins.sources.at(-1);
    require(selected.task === origins.historyTask && selected.report === history.report
        && selected.snapshot === history.snapshot && selected.snapshotSha256 === history.snapshotSha256,
        "history-selection");
    const events = new Set();
    const all = new Set();
    for (const event of origins.events) {
        require(keys(event, ["originTask", "eventRef", "point"])
            && tasks.has(event.originTask) && text(event.eventRef)
            && event.eventRef.startsWith(`runs/${event.originTask}/delivery/`)
            && text(event.point) && history.ancestors.includes(event.point), "event-identity");
        const id = JSON.stringify([event.originTask, event.eventRef, event.point]);
        require(!all.has(id), "duplicate-event");
        all.add(id);
        if (binding.include(event, origins.historyTask)) events.add(id);
    }
    return events.size;
}

/**
 * Fresh reproducibility verdict. The expected request is the consumer's own
 * selected definition/report/point, not values copied from the receipt.
 * readDefinition({definition}) and readTimeline({report,point?,includeEventOrigins})
 * must make fresh ordinary MCP calls in the same authorized provider scope.
 * A failed verdict intentionally contains no value.
 */
export async function attestDelivery(input) {
    try {
        const {request, receipt, readDefinition, readTimeline, implementationSha256} = input ?? {};
        const point = request?.point ?? null;
        require(identity(request?.definition) && uuid(request.report)
            && (point === null || text(point))
            && keys(receipt, ["resolved", "operation", "report", "requestedPoint", "point", "engineRevision", "eventOrigins", "value"])
            && receipt.report === request.report && receipt.requestedPoint === point
            && text(receipt.point) && (point === null || receipt.point === point),
            "request-binding");
        let resolved;
        let history;
        try {
            resolved = await readDefinition({definition: request.definition});
            history = await readTimeline({
                report: request.report, ...(point === null ? {} : {point}), includeEventOrigins: true,
            });
        } catch {
            return {ok: false, reason: "evidence-unavailable"};
        }
        require(equal(resolved, receipt.resolved), "definition-changed");
        const binding = verifyDefinition(request.definition, resolved, implementationSha256);
        require(binding.operation === receipt.operation, "operation-binding");
        const value = verifyHistory(receipt, history, binding);
        require(Number.isSafeInteger(receipt.value) && receipt.value === value, "value-mismatch");
        if (resolved.staleAfter !== null) {
            require(typeof resolved.staleAfter === "string"
                && /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{9}Z$/.test(resolved.staleAfter)
                && Number.isFinite(Date.parse(resolved.staleAfter))
                && Date.now() < Date.parse(resolved.staleAfter), "stale-definition");
        }
        return {ok: true, value, unit: resolved.unit};
    } catch (error) {
        // Report only local fixed diagnostics. Do not surface caller data or
        // transport errors in a verdict.
        const reasons = ["request-binding", "definition-changed", "definition-binding",
            "definition-sources", "definition-path", "attester-binding", "unsupported-expression",
            "inconsistent-measure", "operation-binding", "history-binding", "history-sources",
            "history-selection", "event-identity", "duplicate-event", "value-mismatch", "stale-definition"];
        return {ok: false, reason: reasons.includes(error?.message) ? error.message : "invalid-evidence"};
    }
}
