// Deterministic, independent consumer tests. No network, credentials or project
// code execution. The expressions and source hashes come from the authored files.
import {readFileSync} from "node:fs";
import {createHash} from "node:crypto";
import {test} from "node:test";
import assert from "node:assert/strict";
import {attestDelivery} from "../../../examples/nexus-delivery/knowledge/references/attesters/delivery.mjs";

const bundle = new URL("../../../examples/nexus-delivery/knowledge/", import.meta.url);
const read = path => readFileSync(new URL(path, bundle));
const digest = bytes => createHash("sha256").update(bytes).digest("hex");
const model = read("semantic-model.yaml").toString("utf8");
const expressions = [...model.matchAll(/^\s+sql: (COUNT.*)$/gm)].map(match => match[1]);
const implementationSha256 = digest(read("references/attesters/delivery.mjs"));
const uuid = n => `019a5b30-0000-7000-8000-${String(n).padStart(12, "0")}`;
const point = n => `run-00000000000000000000000000000001:${n}`;
const parent = uuid(1);
const child = uuid(2);
const grandchild = uuid(3);
const rerun = uuid(4);

function source(path) {
    const bytes = read(path);
    return {
        logicalPath: `linked/${path}`,
        contributor: {repository: "aa".repeat(16), revision: "bb".repeat(32), path},
        sha256: digest(bytes),
        size: bytes.length,
    };
}
function definition(newOnly) {
    const name = newOnly ? "new-deliveries" : "total-deliveries";
    const measure = newOnly ? "new_deliveries" : "total_deliveries";
    return {
        definition: {repository: "ab".repeat(16), revision: "cd".repeat(32), path: `linked/metrics/${name}.md`},
        runtime: "veoveo-sim-delivery-v2",
        dataset: "DELIVERY_HISTORY",
        measure,
        expression: expressions[newOnly ? 1 : 0],
        unit: "deliveries",
        staleAfter: null,
        sources: Object.fromEntries(Object.entries({
            index: "index.md",
            metric: `metrics/${name}.md`,
            computation: `computations/${name}.md`,
            model: "semantic-model.yaml",
            mapping: "mapping.yaml",
            ontology: "ontology.yaml",
            executor: "references/execute-delivery.md",
            attester: "references/attesters/delivery.mjs",
        }).map(([role, path]) => [role, source(path)])),
    };
}
const origin = (originTask, n) => ({originTask, eventRef: `runs/${originTask}/observation/rover-${n}`, point: point(n)});
const sourceIdentity = (task, n) => ({
    task, report: uuid(100 + n), reportSha256: "ab".repeat(32),
    snapshot: uuid(200 + n), snapshotSha256: "cd".repeat(32),
});
const p1 = origin(parent, 1);
const c2 = origin(child, 2);
const g3 = origin(grandchild, 3);
const histories = [
    {task: parent, tasks: [parent], events: [p1], step: 1, counts: [1, 1]},
    {task: child, tasks: [parent, child], events: [p1, c2], step: 2, counts: [1, 2]},
    {task: grandchild, tasks: [parent, child, grandchild], events: [p1, c2, g3], step: 3, counts: [1, 3]},
    {task: rerun, tasks: [rerun], events: [1,2,3].map(n => origin(rerun, n)), step: 3, counts: [3, 3]},
    {task: grandchild, tasks: [parent, child, grandchild], events: [p1], step: 1, counts: [0, 1], early: true},
    {task: grandchild, tasks: [parent, child, grandchild], events: [], step: 0, counts: [0, 0], early: true},
];
function fixture(selection, newOnly) {
    const resolved = definition(newOnly);
    const {task, tasks, events, step, counts, early} = selection;
    const sources = tasks.map((task, i) => sourceIdentity(task, i));
    const selected = sources.at(-1);
    const request = {definition: resolved.definition, report: selected.report, ...(early ? {point: point(step)} : {})};
    const meaning={eventType:"https://veoveo.ai/vocab/Delivery",label:"Delivery",definition:"sha384:"+"aa".repeat(48),interpretation:"sha384:"+"bb".repeat(48)};
    const definitionSource={logical:{repository:"a1".repeat(16),revision:"bb".repeat(32),path:"world.jsonld"},contributor:{repository:"c1".repeat(16),revision:"dd".repeat(32),path:"definitions/world.jsonld"},digest:meaning.definition,bytes:128};
    const history = {
        report: selected.report, point: point(step), snapshot: selected.snapshot,
        snapshotSha256: selected.snapshotSha256, engineRevision: "ef".repeat(20),
        ancestors: Array.from({length: step+1}, (_, i) => point(i)),
        nexusMeaning:meaning,nexusObservations:events.map(event=>({entity:event.eventRef.split("/").at(-1),point:event.point,tick:Number(event.point.split(":").at(-1))})),
        eventOrigins: {meaning,definitionSource,historyTask: task, sources, events},
    };
    const receipt = {
        resolved, operation: newOnly ? "distinctOriginEvents" : "allDistinctEvents",
        report: request.report, requestedPoint: request.point ?? null, point: history.point,
        engineRevision: history.engineRevision, eventOrigins: history.eventOrigins,
        value: counts[newOnly ? 0 : 1],
    };
    const args = {
        request, receipt: structuredClone(receipt), implementationSha256,
        readDefinition: async input => {
            assert.deepEqual(input, {definition: request.definition});
            return structuredClone(resolved);
        },
        readTimeline: async input => {
            assert.deepEqual(input, {report: request.report, ...(early ? {point: point(step)} : {}), includeEventOrigins: true});
            return structuredClone(history);
        },
    };
    return {args, resolved, history};
}

test("both measures independently bind parent, child, grandchild, rerun and early/empty selections", async () => {
    for (const selection of histories) {
        for (const newOnly of [true, false]) {
            const {args} = fixture(selection, newOnly);
            assert.deepEqual(await attestDelivery(args), {ok: true, value: selection.counts[newOnly ? 0 : 1], unit: "deliveries"});
        }
    }
});

test("altered, stale, denied, relabeled or incomplete evidence has no checked value", async () => {
    for (const mutate of [
        ({args}) => { args.receipt.value++; },
        ({args}) => { args.receipt.operation = "allDistinctEvents"; },
        ({args}) => { args.receipt.eventOrigins.events.pop(); },
        ({args}) => { args.receipt.eventOrigins.sources.pop(); },
        ({args}) => { args.receipt.resolved.sources.model.sha256 = "22".repeat(32); },
        ({args}) => { args.receipt.requestedPoint = point(0); },
        ({args}) => { args.implementationSha256 = "12".repeat(32); },
        ({args}) => { args.readDefinition = async () => { throw new Error("denied"); }; },
        ({args}) => { args.readTimeline = async () => { throw new Error("denied"); }; },
        ({args, resolved}) => { resolved.expression = expressions[0]; args.receipt.resolved.expression = expressions[0]; },
        ({args, resolved}) => {
            resolved.staleAfter = args.receipt.resolved.staleAfter = "2000-01-01T00:00:00.000000000Z";
        },
        ({args,history})=>{
            history.eventOrigins.definitionSource.digest="sha384:"+"ff".repeat(48);
            args.receipt.eventOrigins=structuredClone(history.eventOrigins);
        },
        ({args, history}) => {
            history.eventOrigins.events[0].originTask = uuid(99);
            args.receipt.eventOrigins = structuredClone(history.eventOrigins);
        },
        ({args, history}) => {
            history.eventOrigins.events.push(history.eventOrigins.events[0]);
            args.receipt.eventOrigins = structuredClone(history.eventOrigins);
        },
    ]) {
        const fixtureData = fixture(histories[2], true);
        mutate(fixtureData);
        const verdict = await attestDelivery(fixtureData.args);
        assert.equal(verdict.ok, false);
        assert.equal(Object.hasOwn(verdict, "value"), false);
    }
});

test("station histories are incompatible even before their first observation",async()=>{
    for(const selection of [histories[2],histories[5]]){
        const {args,history}=fixture(selection,true);
        history.nexusMeaning.eventType="https://veoveo.ai/vocab/StationInspection";
        args.receipt.eventOrigins=structuredClone(history.eventOrigins);
        assert.equal((await attestDelivery(args)).ok,false);
    }
});

test("two origin Tasks cannot claim one observed native point while omitting another",async()=>{
    const {args,history}=fixture(histories[2],false);
    history.eventOrigins.events[1]={...history.eventOrigins.events[0],originTask:child,eventRef:`runs/${child}/observation/rover-1`};
    args.receipt.eventOrigins=structuredClone(history.eventOrigins);
    assert.deepEqual(await attestDelivery(args),{ok:false,reason:"event-identity"});
});
