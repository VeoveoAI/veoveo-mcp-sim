// Deterministic synthetic native-response fixtures. They exercise the real
// exporter and bundled attester without a network or simulation runtime.
import assert from "node:assert/strict";
import {test} from "node:test";
import {mkdtemp, mkdir, readFile, readdir, rm, writeFile, symlink} from "node:fs/promises";
import {join} from "node:path";
import {tmpdir} from "node:os";
import {buildRunCrate} from "./export.mjs";
import {privateExport, argumentsFor} from "./cli.mjs";
import {
    sha256, sha384, Refusal, provider, scopeIdentity, point, nativePoint,
    transferConfig, resourceContent, identity, readBounded,managedCurlEnvironment,
} from "./native.mjs";

const ID = n => "019a5b30-0000-7000-8000-" + String(n).padStart(12, "0");
const origin = "https://synthetic.example";
const revision = "ab".repeat(40 / 2);
const repo = "ab".repeat(16);
const sourceRevision = "cd".repeat(32);
const parentServerRevision = "12".repeat(32);
const childServerRevision = "34".repeat(32);
const parent = ID(1), child = ID(2), parentReport = ID(101), childReport = ID(102);
const p0 = "run-" + "01".repeat(16) + ":0";
const p1 = "run-" + "01".repeat(16) + ":1";
const p2 = "run-" + "01".repeat(16) + ":2";
const c1 = "run-" + "02".repeat(16) + ":1";
const c2 = "run-" + "02".repeat(16) + ":2";
const date = "2026-01-01T00:00:00.000Z";
const bytes = value => Buffer.from(JSON.stringify(value));
function pointObject(text) {
    const [run, step] = text.split(":");
    return {run, step: Number(step)};
}
function member(artifact, data) {
    return {artifact, sha256: sha256(data), bytes: data.length};
}
function event(originTask, entity, selectedPoint) {
    return {originTask, eventRef: "runs/" + originTask + "/observation/" + entity, point: selectedPoint};
}
function fact(entity, tick, selectedPoint) {
    return {entity, event: "observation/" + entity, tick, point: pointObject(selectedPoint),
        receipt: {exchange: {rate: "synthetic-observation", units: "1"}, deltas: [["fixture", "1"]]}};
}

async function fixture({wrongClass = false, wrongGround = false, workerLog = false, rerun = false, station = false, missed = false, standaloneChild = false} = {}) {
    const data = new Map();
    const sourceKey = identity => JSON.stringify(identity);
    const source = (path, content, contributor = path) => {
        const logical = {repository: repo, revision: sourceRevision, path};
        const actual = {repository: repo, revision: sourceRevision, path: contributor};
        data.set(sourceKey(logical), content);
        data.set(sourceKey(actual), content);
        return {logical, contributor: actual, digest: sha384(content), bytes: content.length};
    };
    const slot = (path, content, contributor) => ({sha256: sha256(content), source: source(path, content, contributor)});
    const modelBytes = Buffer.from("synthetic model bytes, not a guest");
    const visualBytes = Buffer.from("synthetic visual bytes, not a GLB");
    const scenario = slot("scenario.rhai", Buffer.from("synthetic scenario"));
    const module = source("module.rhai", Buffer.from("synthetic module"));
    const world = source("world.jsonld", Buffer.from('{"fixture":"synthetic world"}'));
    const meaning = {eventType: "https://veoveo.ai/vocab/" + (station ? "StationInspection" : "Delivery"),
        label: station ? "Station inspection" : "Delivery", definition: world.digest,
        interpretation: sha384(Buffer.from("synthetic interpretation"))};
    const ground = {fixture: 0.125, escaped: "a\"b", nested: [1,2,{"ground": "nested key"}]};
    const groundSha256 = sha256(bytes(ground));
    const inputs = {
        scenario, scriptDigest: sha384(Buffer.from("synthetic private receipt")),
        script: {engineRevision: "1.27.0", profile: {name: "fixture"}, interfaceDigest: sha384(Buffer.from("fixture interface")), sourceDigest: scenario.source.digest},
        modules: {"module.rhai": module},
        setup: [slot("setup.json", Buffer.from("{}"))],
        models: [{entity: "rover-east", input: slot("east.wasm", modelBytes, "source-east.wasm")},
            {entity: "rover-west", input: slot("west.wasm", modelBytes, "source-west.wasm")}],
        visuals: [{entity: "rover-east", link: "body", input: slot("east.glb", visualBytes)},
            {entity: "rover-west", link: "body", input: slot("west.glb", visualBytes)}],
        groundSha256, world: {"https://example.org/world": world},
        economy: slot("economy.zip", Buffer.from("synthetic economy bytes, not a package")),
    };
    const inputDigests = {scenario: scenario.sha256, script: inputs.scriptDigest, world: meaning,
        vehicles: inputs.models.map(slot => slot.input.sha256), setupData: [...inputs.setup.map(slot => slot.sha256),inputs.economy.sha256],
        visuals: inputs.visuals.map(slot => slot.input.sha256), ground: groundSha256};
    const records = new Map(), artifacts = new Map(), observationReads = new Map(), metadata = new Map();
    const makeRun = (task, n, ancestor, points, rawFacts, origins, lastTick) => {
        const nativeFork = ancestor && !rerun ? {parentTask: ancestor.evidence.run, point: p1, tick: 3} : null;
        const predecessor = ancestor && rerun ? {task: ancestor.evidence.run, report: ancestor.evidence.report} : null;
        const continuationId = sha256(Buffer.from("synthetic instrument"));
        const serverSourceRevision = n === 1 ? parentServerRevision : standaloneChild ? null : childServerRevision;
        const recording = {format: "https://veoveo.ai/formats/simulation-recording", frame: "local-x-east-y-up-z-south",
            invocation: task, execution: "background", ticksPerSecond: 60,
            inputDigests: wrongClass && n === 2 ? {...inputDigests, world: {...meaning,eventType: "https://veoveo.ai/vocab/WrongClass"}} : inputDigests,
            continuationId, ...(nativeFork?{routeAncestors:[{run:ancestor.evidence.run,throughTick:3}]}:{}),
            ground: wrongGround && n === 2 ? {...ground,fixture: 2} : ground,
            vehicles: inputs.models.map(model => ({entity: model.entity, observationLink: "body",
                parts: [{link: "body", visual: {sha256: inputs.visuals.find(visual => visual.entity === model.entity).input.sha256}}]})),
            observations: rawFacts, frames: Array.from({length:lastTick+1}, (_, tick) => ({tick})),
            missionOutcome: missed && n===2 ? "tick_budget_exhausted" : "completed"};
        const recordingBytes = bytes(recording), snapshotBytes = Buffer.from("synthetic snapshot " + n);
        const recordingMember = member(ID(200+n), recordingBytes), snapshot = member(ID(300+n), snapshotBytes);
        const report = {
            format: "https://veoveo.ai/formats/simulation-run", backend:"nexus", taskId:task, invocationId:task,
            nexusStopped:true,executionGateClosed:false,execution:"background",
            executables:{axionomyRevision:revision,simPackageVersion:"0.1.0",serverSourceRevision,nexusContinuation:continuationId},
            inputDigests, physical:{semanticSnapshotSha256:snapshot.sha256,mission:{
                status:recording.missionOutcome,lastTick,point:pointObject(points.at(-1)),observations:rawFacts}},
            outputs:{recording:{artifact: recordingMember.artifact,sha256:recordingMember.sha256,size:recordingMember.bytes},
                semanticSnapshot:{artifact:snapshot.artifact,sha256:snapshot.sha256}},
            ...(ancestor ? {parentReport:{artifact:ancestor.evidence.report.artifact,sha256:ancestor.evidence.report.sha256}} : {}),
            ...(nativeFork ? {forkOrigin:nativeFork}:{}),
        };
        if (workerLog && n===2) report.outputs.workerLog = {artifact:ID(500),truncated:false};
        const reportBytes=bytes(report), reportMember=member(ID(100+n),reportBytes);
        artifacts.set(reportMember.artifact,reportBytes);
        artifacts.set(recordingMember.artifact,recordingBytes);
        artifacts.set(snapshot.artifact,snapshotBytes);
        const own={task,report:reportMember,snapshot};
        const historyMembers = [own,...(nativeFork ? ancestor.evidence.historyMembers:[])];
        const history = {meaning,definitionSource:world,historyTask:task,
            sources:[...historyMembers].reverse().map(row=>({task:row.task,report:row.report.artifact,reportSha256:row.report.sha256,
                snapshot:row.snapshot.artifact,snapshotSha256:row.snapshot.sha256})),events:origins};
        const evidence={run:task,report:reportMember,recording:recordingMember,snapshot,historyMembers,history,
            point:points.at(-1),lastTick,fork:nativeFork,rerunPredecessor:predecessor,
            execution:"background",simPackageVersion:"0.1.0",serverSourceRevision,axionomyRevision:revision,continuationId,inputs,
            limits:serverSourceRevision===null?["missingServerSourceRevision"]:[]};
        const timeline={report:reportMember.artifact, snapshot:snapshot.artifact,snapshotSha256:snapshot.sha256,snapshotBytes:snapshot.bytes,
            engineRevision:revision,producerEngineRevision:revision,point:points.at(-1),recordedPoint:points.at(-1),
            ancestors:points,nexusMeaning:meaning,nexusObservations:rawFacts.map(fact=>({entity:fact.entity,tick:fact.tick,point:nativePoint(fact.point)})),
            nexusMoves:[],eventOrigins:history};
        const inspection = {report:reportMember.artifact,sha256:reportMember.sha256,document:report,poseRecording:recordingMember.artifact};
        const status={run:task,report:reportMember.artifact,execution:"background",state:"completed"};
        const current={evidence,timeline,status,inspection};
        records.set(task,current);
        for(const observed of origins.filter(event => event.originTask===task)){
            const native=rawFacts.find(fact=>nativePoint(fact.point)===observed.point);
            observationReads.set(JSON.stringify([task,observed.point]),{
                origin:observed,meaning,definitionSource:world,entity:native.entity,tick:native.tick,receipt:native.receipt,member:own});
        }
        metadata.set(reportMember.artifact,{artifactId:reportMember.artifact,mediaType:"application/json",size:reportMember.bytes,
            state:"available",provenance:{actingServer:"sim",task},metadata:{kind:"simulation",product:"report",taskId:task}});
        return current;
    };
    const pFacts=[fact("rover-east",3,p1),fact("rover-west",5,p2)];
    const pEvents=[event(parent,"rover-east",p1),event(parent,"rover-west",p2)];
    const P=makeRun(parent,1,null,[p0,p1,p2],pFacts,pEvents,5);
    const cFacts=rerun?[fact("rover-east",3,c1),fact("rover-west",7,c2)]:[pFacts[0],fact("rover-west",7,c2)];
    const cEvents=rerun?[event(child,"rover-east",c1),event(child,"rover-west",c2)]:[pEvents[0],event(child,"rover-west",c2)];
    const C=makeRun(child,2,P,rerun?["run-"+"02".repeat(16)+":0",c1,c2]:[p0,p1,c2],cFacts,cEvents,7);
    if (workerLog) metadata.set(ID(500),{artifactId:ID(500),mediaType:"text/plain",size:32,state:"available",
        provenance:{actingServer:"sim",task:child},metadata:{kind:"simulation",product:"worker-log",taskId:child}});
    const byReport = report => [...records.values()].find(record => record.evidence.report.artifact===report);
    const reader={
        origin,scope:scopeIdentity(origin,provider(null)),providerLabel:"sim",
        status:async run=>structuredClone(records.get(run).status),
        evidence:async run=>structuredClone(records.get(run).evidence),
        inspect:async report=>structuredClone(byReport(report).inspection),
        timeline:async(report, selectedPoint)=>{
            const timeline=structuredClone(byReport(report).timeline);
            if(selectedPoint!==undefined){
                const index=timeline.ancestors.indexOf(selectedPoint);
                assert.ok(index>=0);
                timeline.ancestors=timeline.ancestors.slice(0,index+1);
                timeline.point=selectedPoint;
                timeline.eventOrigins.events=timeline.eventOrigins.events.filter(event=>timeline.ancestors.includes(event.point));
            }
            return timeline;
        },
        observation:async(run, selectedPoint)=>structuredClone(observationReads.get(JSON.stringify([run,selectedPoint]))),
        artifact:async receipt=>artifacts.get(receipt.artifact),
        metadata:async id=>structuredClone(metadata.get(id)),
        source:async(logical,contributor,length,expected)=>{
            const logicalBytes=data.get(sourceKey(logical)), actual=data.get(sourceKey(contributor));
            assert.ok(logicalBytes.equals(actual));
            assert.equal(logicalBytes.length,length);
            if(expected.sha256!==undefined)assert.equal(sha256(logicalBytes),expected.sha256);
            if(expected.sha384!==undefined)assert.equal(sha384(logicalBytes),expected.sha384);
            return logicalBytes;
        },
    };
    // A genuine authored metric definition and its actual bundled consumer.
    const bundle=new URL("../../examples/nexus-delivery/knowledge/",import.meta.url);
    const model=await readFile(new URL("semantic-model.yaml",bundle),"utf8");
    const expressions=[...model.matchAll(/^\s+sql: (COUNT.*)$/gm)].map(match=>match[1]);
    const definition={repository: repo,revision:sourceRevision,path:"knowledge/metrics/new-deliveries.md"};
    const metricSources={};
    for(const [role,path] of Object.entries({index:"index.md",metric:"metrics/new-deliveries.md",
        computation:"computations/new-deliveries.md",model:"semantic-model.yaml",mapping:"mapping.yaml",
        ontology:"ontology.yaml",executor:"references/execute-delivery.md",attester:"references/attesters/delivery.mjs"})){
        const raw=await readFile(new URL(path,bundle));
        const pin=source("knowledge/"+path,raw,"published-knowledge/"+path);
        metricSources[role]={logicalPath:pin.logical.path,contributor:pin.contributor,sha256:sha256(raw),size:raw.length};
    }
    const resolved={definition,runtime:"veoveo-sim-delivery-v2",dataset:"DELIVERY_HISTORY",
        measure:"new_deliveries",expression:expressions[1],unit:"deliveries",staleAfter:null,sources:metricSources};
    reader.definition=async()=>structuredClone(resolved);
    reader.compute=async request=>{
        const timeline=await reader.timeline(request.report,request.point);
        return {resolved:structuredClone(resolved),operation:"distinctOriginEvents",report:request.report,
            requestedPoint:request.point??null,point:timeline.point,engineRevision:timeline.engineRevision,
            eventOrigins:timeline.eventOrigins,value:timeline.eventOrigins.events.filter(event=>event.originTask===child).length};
    };
    return {reader,records,artifacts,P,C,definition};
}
async function inTemp(fn) {
    const temp = await mkdtemp(join(tmpdir(),"veoveo-export-fixture-"));
    // macOS /var may be a symlink. Normalize the fixture root in the test.
    const {realpath}=await import("node:fs/promises");
    const actual=await realpath(temp);
    try { await fn(actual); } finally { await rm(actual,{recursive:true,force:true}); }
}
const options = (output, extra={}) => ({output,run:child,report:childReport,date,...extra});
async function verifyFiles(root) {
    const meta=JSON.parse(await readFile(join(root,"ro-crate-metadata.json"),"utf8"));
    assert.equal(meta["@context"],"https://w3id.org/ro/crate/1.3/context");
    const graph=meta["@graph"], ids=new Set(graph.map(node=>node["@id"]));
    assert.equal(ids.size,graph.length);
    const descriptor=graph.find(node=>node["@id"]==="ro-crate-metadata.json");
    assert.equal(descriptor.about["@id"],"./");
    const dataset=graph.find(node=>node["@id"]==="./");
    assert.equal(dataset["@type"],"Dataset");
    assert.equal(dataset.conformsTo["@id"],"https://w3id.org/ro/wfrun/process/0.6");
    const files=graph.filter(node=>node["@type"]==="File");
    assert.equal(dataset.hasPart.length,files.length);
    assert.deepEqual((await readdir(join(root,"data"))).sort(),files.map(node=>node["@id"].slice(5)).sort());
    for(const node of files){
        assert.match(node["@id"],/^data\/[0-9]{4}\.[a-z0-9]+$/);
        const value=await readFile(join(root,node["@id"]));
        assert.equal(String(value.length),node.contentSize);
        assert.equal(sha256(value),node.sha256);
    }
    const references=value=>{
        if(Array.isArray(value)){for(const child of value)references(child);}
        else if(value && typeof value==="object"){
            if(Object.keys(value).length===1 && "@id" in value)
                assert.ok(ids.has(value["@id"]) || ["https://schema.org/CompletedActionStatus","https://schema.org/FailedActionStatus"].includes(value["@id"]));
            else for(const child of Object.values(value))references(child);
        }
    };
    for(const node of graph)references(node);
    return {meta,graph,files};
}

test("attached crate binds both generations, actual file hashes and the trusted metric",async()=>inTemp(async root=>{
    const {reader,definition}=await fixture({workerLog:true});
    const output=join(root,"staging");await mkdir(output,{mode:0o700});
    const summary=await buildRunCrate({...options(output,{metrics:[definition],metricPoint:p1}),reader});
    assert.equal(summary.executions,2);assert.equal(summary.observations,3);assert.equal(summary.checkedMetrics,1);
    const {graph,files}=await verifyFiles(output);
    const actions=graph.filter(node=>node["@type"]==="CreateAction");
    assert.equal(actions.length,2);
    for(const [task,revision] of [[parent,parentServerRevision],[child,childServerRevision]]){
        const action=actions.find(node=>node["@id"]==="#run-"+task);
        const instrument=graph.find(node=>node["@id"]===action.instrument["@id"]);
        assert.equal(instrument["https://veoveo.ai/vocab/serverSourceRevision"],revision);
    }
    assert.ok(!summary.limits.includes("missingServerSourceRevision"));
    assert.equal(actions.find(node=>node["@id"]==="#run-"+child)["http://www.w3.org/ns/prov#wasInformedBy"]["@id"],"#run-"+parent);
    const events=graph.filter(node=>Array.isArray(node["@type"])&&node["@type"].includes("https://veoveo.ai/vocab/Delivery"));
    assert.equal(events.length,3);assert.equal(events.filter(event=>event["https://veoveo.ai/vocab/appearsIn"].length===2).length,1);
    assert.ok(events.every(event=>event["https://veoveo.ai/vocab/measurementSite"]==="body"));
    const models=files.filter(node=>node.encodingFormat==="application/wasm");
    assert.equal(models.length,2);assert.equal(models[0].sha256,models[1].sha256);
    assert.notEqual(models[0]["https://veoveo.ai/vocab/contributingSource"],models[1]["https://veoveo.ai/vocab/contributingSource"]);
    assert.equal(graph.filter(node=>node.name==="Independently checked delivery metric").length,1);
    assert.ok(graph.some(node=>node["@type"]==="MediaObject"&&node.identifier.endsWith(ID(500))));
    assert.ok(!JSON.stringify(graph).includes(origin));
    await writeFile(join(output,models[0]["@id"]),Buffer.from("changed bytes"));
    await assert.rejects(verifyFiles(output));
}));

test("an unavailable reporter revision is retained as a per-execution evidence limit",async()=>inTemp(async root=>{
    const {reader}=await fixture({standaloneChild:true});
    const output=join(root,"staging");await mkdir(output,{mode:0o700});
    const summary=await buildRunCrate({...options(output),reader});
    assert.deepEqual(summary.limits,["missingServerSourceRevision"]);
    const {graph}=await verifyFiles(output);
    const property="https://veoveo.ai/vocab/serverSourceRevision";
    assert.equal(graph.find(node=>node["@id"]==="#instrument-"+parent)[property],parentServerRevision);
    assert.equal(graph.find(node=>node["@id"]==="#instrument-"+child)[property],undefined);
}));

test("a station class and rerun stay independent of a physically inherited history",async()=>inTemp(async root=>{
    const {reader}=await fixture({rerun:true,station:true});
    const output=join(root,"staging");await mkdir(output,{mode:0o700});
    const summary=await buildRunCrate({...options(output),reader});
    assert.equal(summary.executions,1);assert.equal(summary.observations,2);
    const {graph}=await verifyFiles(output);
    const [action]=graph.filter(node=>node["@type"]==="CreateAction");
    assert.ok(action["https://veoveo.ai/vocab/rerunPredecessor"]);
    assert.equal(action["http://www.w3.org/ns/prov#wasInformedBy"],undefined);
    assert.equal(graph.filter(node=>Array.isArray(node["@type"])&&node["@type"].includes("https://veoveo.ai/vocab/StationInspection")).length,2);
}));

test("the native Task state and the physical outcome are separate",async()=>inTemp(async root=>{
    const {reader}=await fixture({rerun:true,missed:true});
    const output=join(root,"staging");await mkdir(output,{mode:0o700});
    await buildRunCrate({...options(output),reader});
    const {graph}=await verifyFiles(output);
    const [action]=graph.filter(node=>node["@type"]==="CreateAction");
    assert.equal(action.actionStatus["@id"],"https://schema.org/CompletedActionStatus");
    assert.equal(action["https://veoveo.ai/vocab/nativeTaskState"],"completed");
    assert.equal(action["https://veoveo.ai/vocab/missionOutcome"],"tick_budget_exhausted");
}));

test("unavailable, inconsistent and changed evidence never publishes a destination",async()=>inTemp(async root=>{
    const cases=[
        ["expired",{}, reader=>{reader.status=async()=>{throw new Refusal("fixture-expired");};}],
        ["source-revoked",{}, reader=>{reader.source=async()=>{throw new Refusal("fixture-source-revoked");};}],
        ["missing-snapshot",{},reader=>{const artifact=reader.artifact;reader.artifact=async(member,...args)=>{if(member.artifact===ID(302))throw new Refusal("fixture-snapshot");return artifact(member,...args);};}],
        ["wrong-digest",{},reader=>{const artifact=reader.artifact;reader.artifact=async(member,...args)=>member.artifact===ID(202)?Buffer.from("changed"):artifact(member,...args);}],
        ["wrong-class",{wrongClass:true},()=>{}],
        ["wrong-ground",{wrongGround:true},()=>{}],
        ["hidden-reference",{workerLog:true},reader=>{reader.metadata=async()=>{throw new Refusal("fixture-reference");};}],
        ["wrong-server-revision",{},reader=>{const evidence=reader.evidence;reader.evidence=async run=>{const value=await evidence(run);if(run===child)value.serverSourceRevision="56".repeat(32);return value;};}],
        ["transposed-server-revision",{},reader=>{const evidence=reader.evidence;reader.evidence=async run=>{const value=await evidence(run);value.serverSourceRevision=run===child?parentServerRevision:childServerRevision;return value;};}],
        ["zero-server-revision",{},reader=>{const evidence=reader.evidence;reader.evidence=async run=>({...await evidence(run),serverSourceRevision:"0".repeat(64)});}],
        ["missing-server-limit",{standaloneChild:true},reader=>{const evidence=reader.evidence;reader.evidence=async run=>({...await evidence(run),limits:[]});}],
        ["changed-inspection-server-revision",{},reader=>{const inspect=reader.inspect;reader.inspect=async report=>{const value=await inspect(report);value.document.executables.serverSourceRevision=parentServerRevision;return value;};}],
        ["changed-parent",{},reader=>{const evidence=reader.evidence;reader.evidence=async run=>{const value=await evidence(run);if(run===parent)value.report.sha256="aa".repeat(32);return value;};}],
        ["duplicate-member",{},reader=>{const evidence=reader.evidence;reader.evidence=async run=>{const value=await evidence(run);value.snapshot.artifact=value.report.artifact;return value;};}],
        ["escaping-source",{},reader=>{const evidence=reader.evidence;reader.evidence=async run=>{const value=await evidence(run);value.inputs.models[0].input.source.logical.path="../outside";return value;};}],
        ["missing-source",{},reader=>{const evidence=reader.evidence;reader.evidence=async run=>{const value=await evidence(run);value.inputs.models[0].input.source=null;return value;};}],
        ["final-revocation",{},reader=>{const evidence=reader.evidence;let calls=0;reader.evidence=async run=>{if(run===child&&++calls===3)throw new Refusal("fixture-final-revocation");return evidence(run);};}],
        ["final-event-change",{},reader=>{const observed=reader.observation;let calls=0;reader.observation=async(...args)=>{const value=await observed(...args);if(++calls>3)value.tick++;return value;};}],
        ["metric-revocation",{},reader=>{const definition=reader.definition;let calls=0;reader.definition=async(...args)=>{if(++calls>1)throw new Refusal("fixture-metric-withdrawn");return definition(...args);};}],
    ];
    for(const [name,settings,mutate] of cases){
        const {reader,definition}=await fixture(settings);mutate(reader);
        const output=join(root,name);
        await assert.rejects(privateExport(options(output,name==="metric-revocation"?{metrics:[definition]}:{}),()=>reader),name);
        assert.deepEqual(await readdir(root),[],name);
    }
}));

test("a selected destination never replaces unrelated entries", {skip:process.platform!=="linux"}, async()=>inTemp(async root=>{
    const output=join(root,"crate");
    await mkdir(output,{mode:0o700});
    await writeFile(join(output,"sentinel"),"unrelated");
    await assert.rejects(privateExport(options(output),()=>({}),async()=>({ok:true})));
    assert.equal(await readFile(join(output,"sentinel"),"utf8"),"unrelated");
    await rm(output,{recursive:true});
    await assert.rejects(privateExport(options(output),()=>({}),async({output:stage})=>{
        await writeFile(join(stage,"new-evidence"),"fixture");
        await mkdir(output,{mode:0o700});await writeFile(join(output,"sentinel"),"unrelated");
        return {ok:true};
    }));
    assert.deepEqual(await readdir(output),["sentinel"]);
    await rm(output,{recursive:true});
    const {reader}=await fixture();
    const result=await privateExport(options(output),()=>reader);
    assert.equal(result.executions,2);
    assert.deepEqual(await readdir(root),["crate"]);
    await verifyFiles(output);
}));

test("strict native URI, unsigned path and transfer framing",async()=>inTemp(async root=>{
    assert.ok(point("run-"+"ab".repeat(16)+":18446744073709551615"));
    assert.ok(!point("run-"+"ab".repeat(16)+":18446744073709551616"));
    assert.ok(!point("run-"+"ab".repeat(16)+":3\n"));
    assert.throws(()=>provider("branch-a\n"));
    assert.equal(nativePoint({run:"run-"+"ab".repeat(16),step:Number.MAX_SAFE_INTEGER+1}),null);
    assert.ok(!identity({repository:repo,revision:sourceRevision,path:"../outside"}));
    const uri="sim://runs/"+parent+"/evidence";
    assert.deepEqual(resourceContent({ttlMs:0,contents:[{uri,mimeType:"application/json",text:'{"ok":true}'}]},uri),{ok:true});
    assert.throws(()=>resourceContent({ttlMs:1,contents:[]},uri));
    const transfer={method:"GET",url:origin+"/artifacts/tenants/"+ID(999)+"/artifacts/"+ID(101)+"?X-Amz-Signature="+"a".repeat(64),
        expiresAt:"2099-01-01T00:00:00Z",headers:{Accept:"application/json"}};
    const config=transferConfig(transfer,origin,ID(101),16,join(root,"download"));
    assert.ok(config.includes("max-redirs = 0")&&config.includes('proto = "=https"'));
    assert.ok(config.includes("X-Amz-Signature="));
    assert.deepEqual(managedCurlEnvironment({CURL_CA_BUNDLE:"/fixture/ca.pem",SSL_CERT_DIR:"/fixture/certs",LORE_ACCESS_TOKEN:"synthetic"}),
        {PATH:"/usr/bin:/bin",LANG:"C",CURL_CA_BUNDLE:"/fixture/ca.pem",SSL_CERT_DIR:"/fixture/certs"});
    for(const bad of [
        {...transfer,url:transfer.url.replace(origin,"https://another.example")},
        {...transfer,url:transfer.url.replace("/artifacts/tenants/","/unapproved/tenants/")},
        {...transfer,method:"PUT"},
        {...transfer,headers:{Authorization:"Bearer synthetic"}},
        {...transfer,headers:{Accept:"x\ny"}},
        {...transfer,url:transfer.url+"#fragment"},
    ])assert.throws(()=>transferConfig(bad,origin,ID(101),16,join(root,"download")));
    const paths=argumentsFor(["--hub",origin,"--run",parent,"--report",parentReport,"--output","crate","--link","branch-a"]);
    assert.equal(provider(paths.link).prefix,"sim__branch-a__");
    assert.throws(()=>argumentsFor(["--hub",origin,"--run",parent,"--report",parentReport,"--output","crate","--link","bad__link"]));
    await writeFile(join(root,"regular"),"data");
    await symlink(join(root,"regular"),join(root,"alias"));
    assert.equal((await readBounded(root,"regular",4)).toString(),"data");
    await assert.rejects(readBounded(root,"alias",4));
    await assert.rejects(readBounded(root,"regular",3));
}));
