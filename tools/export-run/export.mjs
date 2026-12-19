// Independent local consumer of an admitted native execution. This module
// never opens a simulation, interprets a guest, or loads an input program.
import {mkdir, open, readFile} from "node:fs/promises";
import {extname, join} from "node:path";
import {attestDelivery} from "../../examples/nexus-delivery/knowledge/references/attesters/delivery.mjs";
import {
    requireThat, sha256, sha384, uuid, hex, hash384, size, object,
    identity, receipt, point, nativePoint, equal, parseJson, checkArtifact,
} from "./native.mjs";

const MAX_FILES = 512;
const MAX_BYTES = 512 * 1024 * 1024;
const MAX_CHAIN = 17;
const KNOWN_LIMITS = new Set(["missingServerSourceRevision", "missingContinuationFingerprint", "missingPackageVersion", "missingNativeSource"]);
const CONTEXT = "https://w3id.org/ro/crate/1.3/context";
const CRATE = "https://w3id.org/ro/crate/1.3";
const PROFILE = "https://w3id.org/ro/wfrun/process/0.6";
const PROV = "http://www.w3.org/ns/prov#";
const VOCAB = "https://veoveo.ai/vocab/";
const RECORDING_FORMAT = "https://veoveo.ai/formats/simulation-recording";
const FRAME = "local-x-east-y-up-z-south";
const entityName = value => typeof value === "string" && /^[a-z0-9-]{1,64}$/.exec(value)?.[0]===value;
const linkName = value => typeof value === "string" && /^[A-Za-z0-9_.-]{1,64}$/.exec(value)?.[0]===value;
const ref = id => ({"@id": id});
const jsonBytes = value => Buffer.from(JSON.stringify(value, null, 2) + "\n");
const exact = (value, keys) => object(value) && Object.keys(value).length === keys.length
    && keys.every(key => Object.hasOwn(value, key));
const tick = value => Number.isInteger(value) && value >= 0 && value <= 3600;
const eventKey = event => JSON.stringify([event.originTask, event.eventRef, event.point]);
const member = value => exact(value, ["artifact", "sha256", "bytes"])
    && uuid(value.artifact) && hex(value.sha256, 64) && size(value.bytes);
const historyMember = value => exact(value, ["task", "report", "snapshot"])
    && uuid(value.task) && member(value.report) && member(value.snapshot);
const boundedText = (value, max) => typeof value === "string" && value.length > 0 && value.length <= max
    && !/[\x00-\x1f\x7f]/.test(value);
function vocabulary(value) {
    if (!boundedText(value, 2048) || /\s/.test(value)) return false;
    try {
        const uri = new URL(value);
        return ["https:", "http:"].includes(uri.protocol) && !uri.username && !uri.password && !uri.search;
    } catch { return false; }
}
function meaning(value) {
    return exact(value, ["eventType", "label", "definition", "interpretation"])
        && vocabulary(value.eventType) && boundedText(value.label, 96)
        && hash384(value.definition) && hash384(value.interpretation);
}
function origin(value) {
    return exact(value, ["originTask", "eventRef", "point"]) && uuid(value.originTask)
        && point(value.point) && typeof value.eventRef === "string"
        && value.eventRef.startsWith("runs/" + value.originTask + "/observation/")
        && entityName(value.eventRef.split("/").at(-1));
}
function sourceBinding(slot) {
    return exact(slot, ["sha256", "source"]) && hex(slot.sha256, 64) && receipt(slot.source);
}
function validateInputs(value) {
    requireThat(exact(value, ["scenario", "scriptDigest", "script", "modules", "setup", "models",
        "visuals", "groundSha256", "world", "economy"]), "input-binding");
    requireThat(hash384(value.scriptDigest)
        && exact(value.script, ["engineRevision", "profile", "interfaceDigest", "sourceDigest"])
        && boundedText(value.script.engineRevision, 128) && object(value.script.profile)
        && hash384(value.script.interfaceDigest) && hash384(value.script.sourceDigest)
        && object(value.modules) && Object.keys(value.modules).length <= 32
        && Object.values(value.modules).every(receipt)
        && object(value.world) && Object.keys(value.world).length > 0 && Object.keys(value.world).length <= 32
        && Object.keys(value.world).every(vocabulary) && Object.values(value.world).every(receipt)
        && Array.isArray(value.setup) && value.setup.length <= 32
        && Array.isArray(value.models) && value.models.length >= 1 && value.models.length <= 4
        && Array.isArray(value.visuals) && value.visuals.length <= 48
        && (value.groundSha256 === null || hex(value.groundSha256, 64)), "input-binding");
    requireThat([value.scenario, value.economy, ...value.setup].every(sourceBinding)
        && value.models.every(slot => exact(slot, ["entity", "input"]) && entityName(slot.entity) && sourceBinding(slot.input))
        && value.visuals.every(slot => exact(slot, ["entity", "link", "input"])
            && entityName(slot.entity) && linkName(slot.link) && sourceBinding(slot.input)), "missing-native-source");
    requireThat(value.scenario.source.digest === value.script.sourceDigest
        && new Set(value.models.map(slot => slot.entity)).size === value.models.length
        && new Set(value.visuals.map(slot => JSON.stringify([slot.entity, slot.link]))).size === value.visuals.length,
        "input-binding");
}
function validateEvidence(evidence, run, report) {
    requireThat(exact(evidence, ["run", "report", "recording", "snapshot", "historyMembers",
        "history", "point", "lastTick", "fork", "rerunPredecessor", "execution", "simPackageVersion",
        "serverSourceRevision", "axionomyRevision", "continuationId", "inputs", "limits"])
        && evidence.run === run && member(evidence.report) && evidence.report.artifact === report
        && member(evidence.recording) && member(evidence.snapshot)
        && new Set([report, evidence.recording.artifact, evidence.snapshot.artifact]).size === 3
        && point(evidence.point) && tick(evidence.lastTick)
        && ["background", "browser"].includes(evidence.execution)
        && (evidence.simPackageVersion === null || boundedText(evidence.simPackageVersion, 128))
        && (evidence.serverSourceRevision === null || hex(evidence.serverSourceRevision, 64)
            && evidence.serverSourceRevision !== "0".repeat(64))
        && hex(evidence.axionomyRevision, 40)
        && (evidence.continuationId === null || hex(evidence.continuationId, 64))
        && Array.isArray(evidence.limits) && evidence.limits.every(limit => KNOWN_LIMITS.has(limit))
        && new Set(evidence.limits).size === evidence.limits.length, "evidence-binding");
    requireThat(!evidence.limits.includes("missingNativeSource"), "missing-native-source");
    requireThat(evidence.limits.includes("missingServerSourceRevision")===(evidence.serverSourceRevision===null)
        && evidence.limits.includes("missingPackageVersion")===(evidence.simPackageVersion===null)
        && evidence.limits.includes("missingContinuationFingerprint")===(evidence.continuationId===null),
        "evidence-binding");
    validateInputs(evidence.inputs);
    requireThat(Array.isArray(evidence.historyMembers) && evidence.historyMembers.length >= 1
        && evidence.historyMembers.length <= MAX_CHAIN && evidence.historyMembers.every(historyMember)
        && new Set(evidence.historyMembers.map(row => row.task)).size === evidence.historyMembers.length
        && new Set(evidence.historyMembers.flatMap(row=>[row.report.artifact,row.snapshot.artifact])).size===2*evidence.historyMembers.length
        && equal(evidence.historyMembers[0], {task: run, report: evidence.report, snapshot: evidence.snapshot}),
        "ancestry-binding");
    const history = evidence.history;
    requireThat(exact(history, ["meaning", "definitionSource", "historyTask", "sources", "events"])
        && history.historyTask === run && meaning(history.meaning) && receipt(history.definitionSource)
        && history.definitionSource.digest === history.meaning.definition
        && Object.values(evidence.inputs.world).some(source => equal(source, history.definitionSource))
        && Array.isArray(history.sources) && Array.isArray(history.events) && history.events.length <= 4,
        "history-binding");
    const boundSources = [...evidence.historyMembers].reverse().map(row => ({
        task: row.task, report: row.report.artifact, reportSha256: row.report.sha256,
        snapshot: row.snapshot.artifact, snapshotSha256: row.snapshot.sha256,
    }));
    requireThat(equal(history.sources, boundSources)
        && history.events.every(origin)
        && new Set(history.events.map(event => event.point)).size === history.events.length
        && history.events.every(event => evidence.historyMembers.some(row => row.task === event.originTask)),
        "history-binding");
    if (evidence.fork === null) requireThat(evidence.historyMembers.length === 1, "ancestry-binding");
    else requireThat(exact(evidence.fork, ["parentTask", "point", "tick"])
        && point(evidence.fork.point) && tick(evidence.fork.tick)
        && evidence.historyMembers[1]?.task === evidence.fork.parentTask && evidence.rerunPredecessor === null,
        "ancestry-binding");
    requireThat(evidence.rerunPredecessor === null || exact(evidence.rerunPredecessor, ["task", "report"])
        && uuid(evidence.rerunPredecessor.task) && member(evidence.rerunPredecessor.report)
        && evidence.rerunPredecessor.task !== run, "predecessor-binding");
}

function inputToken(evidence) {
    const input = evidence.inputs;
    return {
        scenario: input.scenario.sha256,
        script: input.scriptDigest,
        world: evidence.history.meaning,
        vehicles: input.models.map(slot => slot.input.sha256),
        setupData: [...input.setup.map(slot => slot.sha256), input.economy.sha256],
        ...(input.visuals.length ? {visuals: input.visuals.map(slot => slot.input.sha256)} : {}),
        ...(input.groundSha256 !== null ? {ground: input.groundSha256} : {}),
    };
}
function bindStatus(status, evidence) {
    requireThat(status.run === evidence.run && status.report === evidence.report.artifact
        && ["completed", "failed", "cancelled"].includes(status.state)
        && status.execution === evidence.execution, "task-binding");
}
function bindTimeline(timeline, evidence) {
    requireThat(timeline.report === evidence.report.artifact
        && timeline.snapshot === evidence.snapshot.artifact
        && timeline.snapshotSha256 === evidence.snapshot.sha256
        && timeline.snapshotBytes === evidence.snapshot.bytes
        && timeline.producerEngineRevision === evidence.axionomyRevision && hex(timeline.engineRevision, 40)
        && timeline.point === evidence.point && timeline.recordedPoint === evidence.point
        && equal(timeline.eventOrigins, evidence.history)
        && equal(timeline.nexusMeaning, evidence.history.meaning)
        && Array.isArray(timeline.ancestors) && timeline.ancestors.length > 0 && timeline.ancestors.length <= 129
        && timeline.ancestors.every(point) && new Set(timeline.ancestors).size === timeline.ancestors.length
        && timeline.ancestors.at(-1) === timeline.point
        && Array.isArray(timeline.nexusObservations) && timeline.nexusObservations.length === evidence.history.events.length
        && Array.isArray(timeline.nexusMoves), "timeline-binding");
    const cues = new Map();
    for (const cue of timeline.nexusObservations) {
        requireThat(exact(cue, ["entity", "tick", "point"]) && entityName(cue.entity) && tick(cue.tick)
            && cue.tick <= evidence.lastTick && timeline.ancestors.includes(cue.point) && !cues.has(cue.point),
            "event-binding");
        cues.set(cue.point, cue);
    }
    const movePoints = new Set();
    for (const move of timeline.nexusMoves) {
        requireThat(exact(move, ["tick","point"]) && tick(move.tick) && move.tick <= evidence.lastTick
            && timeline.ancestors.includes(move.point) && !movePoints.has(move.point) && !cues.has(move.point), "event-binding");
        movePoints.add(move.point);
    }
    for (const event of evidence.history.events) {
        requireThat(cues.get(event.point)?.entity === event.eventRef.split("/").at(-1), "event-binding");
    }
    return {
        report: timeline.report, snapshot: timeline.snapshot, snapshotSha256: timeline.snapshotSha256,
        snapshotBytes: timeline.snapshotBytes, engineRevision: timeline.engineRevision,
        producerEngineRevision: timeline.producerEngineRevision, point: timeline.point,
        recordedPoint: timeline.recordedPoint, ancestors: timeline.ancestors, nexusMeaning: timeline.nexusMeaning,
        nexusObservations: timeline.nexusObservations, nexusMoves: timeline.nexusMoves, eventOrigins: timeline.eventOrigins,
    };
}
function rawMember(bytes, expected) {
    requireThat(Buffer.isBuffer(bytes) && bytes.length === expected.bytes && sha256(bytes) === expected.sha256, "artifact-digest");
}
function groundDigest(bytes, recording) {
    // The native compact JSON writer hashes the same serialized GroundGrid
    // it embeds in the recording. Extract that member's original JSON bytes
    // so JavaScript decimal formatting cannot change Rust's f32 spelling.
    const text=new TextDecoder("utf-8",{fatal:true}).decode(bytes);
    const space=i=>{while(i<text.length && /\s/.test(text[i]))i++;return i;};
    const stringEnd=i=>{
        i++;
        while(i<text.length){
            if(text[i]==="\\"){i+=2;continue;}
            if(text[i++]==='"')return i;
        }
        return i;
    };
    const seen=new Set();
    let i=space(0)+1, ground=null;
    while(i<text.length && text[space(i)]!=="}"){
        i=space(i);
        requireThat(text[i]==='"',"recording-binding");
        const end=stringEnd(i), key=JSON.parse(text.slice(i,end));
        requireThat(!seen.has(key),"recording-binding");
        seen.add(key);i=space(end);
        requireThat(text[i]===":","recording-binding");
        const start=space(i+1);i=start;
        let depth=0;
        while(i<text.length){
            const char=text[i];
            if(char==='"'){i=stringEnd(i);continue;}
            if(depth===0 && (char===","||char==="}"))break;
            if(char==="{"||char==="[")depth++;
            if(char==="}"||char==="]")depth--;
            i++;
        }
        if(key==="ground" && recording.ground!==null)ground=sha256(Buffer.from(text.slice(start,i).trim()));
        if(text[i]==="}")break;
        requireThat(text[i]===",","recording-binding");i++;
    }
    return ground;
}
function physicalFacts(observations, timeline) {
    requireThat(Array.isArray(observations) && observations.length === timeline.nexusObservations.length, "event-binding");
    const facts = new Map();
    for (const fact of observations) {
        const selectedPoint = nativePoint(fact.point);
        const cue = timeline.nexusObservations.find(item => item.point === selectedPoint);
        requireThat(object(fact.receipt) && cue && cue.entity === fact.entity && cue.tick === fact.tick
            && fact.event === "observation/" + cue.entity && !facts.has(selectedPoint), "event-binding");
        facts.set(selectedPoint, fact);
    }
    return facts;
}
function bindProducts(rawReport, recording, current, timeline, evidence) {
    const report = rawReport;
    const expected = inputToken(evidence);
    requireThat(current.report === evidence.report.artifact && current.sha256 === evidence.report.sha256
        && current.poseRecording === evidence.recording.artifact
        && report.format === "https://veoveo.ai/formats/simulation-run"
        && report.backend === "nexus" && report.taskId === evidence.run && report.invocationId === evidence.run
        && report.nexusStopped === true && report.executionGateClosed === false
        && report.execution === evidence.execution && equal(report.inputDigests, expected)
        && (current.document?.taskId === report.taskId) && equal(current.document?.inputDigests, expected)
        && report.executables?.axionomyRevision === evidence.axionomyRevision
        && (report.executables?.simPackageVersion ?? null) === evidence.simPackageVersion
        && (report.executables?.serverSourceRevision ?? null) === evidence.serverSourceRevision
        && (report.executables?.nexusContinuation ?? null) === evidence.continuationId
        && report.physical?.semanticSnapshotSha256 === evidence.snapshot.sha256
        && report.physical?.mission?.lastTick === evidence.lastTick
        && nativePoint(report.physical?.mission?.point) === evidence.point
        && equal(report.forkOrigin ?? null, evidence.fork)
        && report.outputs?.semanticSnapshot?.artifact === evidence.snapshot.artifact
        && report.outputs?.semanticSnapshot?.sha256 === evidence.snapshot.sha256
        && (report.outputs?.semanticSnapshot?.size === undefined || report.outputs.semanticSnapshot.size === evidence.snapshot.bytes)
        && equal(report.outputs?.recording, {artifact: evidence.recording.artifact,
            sha256: evidence.recording.sha256, size: evidence.recording.bytes}), "report-binding");
    requireThat(recording.format === RECORDING_FORMAT && recording.frame === FRAME
        && recording.invocation === evidence.run && recording.execution === evidence.execution
        && recording.ticksPerSecond === 60 && equal(recording.inputDigests, expected)
        && (recording.continuationId ?? null) === evidence.continuationId
        && (recording.missionOutcome === report.physical.mission.status
            || recording.missionOutcome === "cancelled" && report.physical.mission.status === "interrupted")
        && Array.isArray(recording.frames) && recording.frames.length === evidence.lastTick + 1
        && recording.frames.every((frame, index) => frame.tick === index)
        && Array.isArray(recording.vehicles) && recording.vehicles.length === evidence.inputs.models.length,
        "recording-binding");
    const sites = new Map(), visuals = [];
    for (const [index, vehicle] of recording.vehicles.entries()) {
        requireThat(vehicle.entity === evidence.inputs.models[index].entity, "model-binding");
        const parts = vehicle.parts ?? [];
        requireThat(Array.isArray(parts) && parts.length <= 12
            && parts.every(part => linkName(part.link))
            && parts.every((part, i) => i === 0 || parts[i - 1].link < part.link), "model-binding");
        const link = vehicle.observationLink ?? null;
        requireThat(parts.length ? parts.some(part => part.link === link) : link === null, "measurement-site");
        sites.set(vehicle.entity, {entity: vehicle.entity, link, frame: FRAME});
        for (const part of parts) {
            if (part.visual) visuals.push([vehicle.entity, part.link, part.visual.sha256]);
        }
    }
    requireThat(equal(visuals, evidence.inputs.visuals.map(slot => [slot.entity, slot.link, slot.input.sha256])), "visual-binding");
    const routeAncestors=recording.routeAncestors??[];
    const allowedTasks=new Set(evidence.historyMembers.map(member=>member.task));
    requireThat(Array.isArray(routeAncestors)&&routeAncestors.length<=16
        && routeAncestors.every(row=>exact(row,["run","throughTick"])&&allowedTasks.has(row.run)
            && row.run!==evidence.run&&tick(row.throughTick)&&row.throughTick<=evidence.lastTick)
        && new Set(routeAncestors.map(row=>row.run)).size===routeAncestors.length,"recording-binding");
    for(const [field, owner] of [["reroutes",entry=>entry.run],["authoredReroutes",entry=>entry.run],
        ["refusedReroutes",entry=>entry.request?.run],["nativeMoves",entry=>entry.request?.run]]){
        const entries=recording[field]??[];
        requireThat(Array.isArray(entries)&&entries.every(entry=>allowedTasks.has(owner(entry))),"recording-binding");
    }
    const nativeMoves=recording.nativeMoves??[];
    requireThat(equal(nativeMoves,report.physical.mission.nativeMoves??[])
        && nativeMoves.length===timeline.nexusMoves.length
        && new Set(nativeMoves.map(move=>move.point)).size===nativeMoves.length
        && nativeMoves.every(move=>timeline.nexusMoves.some(cue=>cue.point===move.point&&cue.tick===move.effectiveTick)),
        "receipt-binding");
    const reportFacts = physicalFacts(report.physical.mission.observations, timeline);
    const recordingFacts = physicalFacts(recording.observations, timeline);
    for (const [selectedPoint, fact] of reportFacts) {
        requireThat(equal(fact, recordingFacts.get(selectedPoint)), "receipt-binding");
    }
    return {facts: reportFacts, sites, routeAncestors};
}
function boundaryTick(timeline, selectedPoint) {
    const index = timeline.ancestors.indexOf(selectedPoint);
    if (index < 0) return null;
    if (index === 0) return 0;
    const cues = [...timeline.nexusObservations, ...timeline.nexusMoves];
    const selected = cues.find(cue => cue.point === selectedPoint);
    if (!selected || cues.some(cue => cue.tick === selected.tick && timeline.ancestors.indexOf(cue.point) > index)) return null;
    return selected.tick;
}
function expectedRouteAncestors(parent,tick) {
    const ancestors=[];
    for(const ancestor of parent.routeAncestors){
        ancestors.push({run:ancestor.run,throughTick:Math.min(tick,ancestor.throughTick)});
        if(ancestor.throughTick>=tick)return ancestors;
    }
    ancestors.push({run:parent.evidence.run,throughTick:tick});
    return ancestors;
}
function checkAncestry(runs) {
    for (const [index, child] of runs.entries()) {
        const parent = runs[index + 1];
        const fork = child.evidence.fork;
        if (fork === null) {
            requireThat(!parent && child.routeAncestors.length===0 && equal(child.rawReport.parentReport ?? null,
                child.evidence.rerunPredecessor === null ? null : {
                    artifact: child.evidence.rerunPredecessor.report.artifact,
                    sha256: child.evidence.rerunPredecessor.report.sha256,
                }), "predecessor-binding");
            continue;
        }
        requireThat(parent && parent.evidence.run === fork.parentTask
            && equal(child.rawReport.parentReport, {artifact: parent.evidence.report.artifact, sha256: parent.evidence.report.sha256})
            && equal(inputToken(child.evidence), inputToken(parent.evidence))
            && equal(child.evidence.inputs, parent.evidence.inputs)
            && fork.tick < parent.evidence.lastTick && fork.tick <= child.evidence.lastTick
            && equal(child.routeAncestors,expectedRouteAncestors(parent,fork.tick)), "ancestry-binding");
        const boundary = parent.timeline.ancestors.indexOf(fork.point);
        requireThat(boundary >= 0 && boundaryTick(parent.timeline, fork.point) === fork.tick
            && boundaryTick(child.timeline, fork.point) === fork.tick, "ancestry-binding");
        const prefix = parent.timeline.ancestors.slice(0, boundary + 1);
        requireThat(equal(prefix, child.timeline.ancestors.slice(0, boundary + 1))
            && child.timeline.ancestors.slice(boundary + 1).every(selectedPoint => !parent.timeline.ancestors.slice(boundary + 1).includes(selectedPoint)),
            "ancestry-binding");
        // The native origin reader is authoritative for exact receipt boundaries.
        // Independently compare every inherited observation and its native facts.
        const parentEvents = parent.evidence.history.events.filter(event => prefix.includes(event.point));
        const childEvents = child.evidence.history.events.filter(event => prefix.includes(event.point));
        requireThat(equal(parentEvents, childEvents), "ancestry-binding");
        for (const event of parentEvents) requireThat(equal(parent.facts.get(event.point), child.facts.get(event.point)), "receipt-binding");
        requireThat(child.timeline.nexusObservations.filter(cue => prefix.includes(cue.point)).every(cue => cue.tick <= fork.tick)
            && child.timeline.nexusObservations.filter(cue => !prefix.includes(cue.point)).every(cue => cue.tick > fork.tick),
            "ancestry-binding");
    }
}

// The owner gives checked, scoped files. Reject recognizable transfer
// credentials and this installation's private origin in any retained bytes.
// This is not an arbitrary-content secret classifier.
function restricted(bytes, origin) {
    const text = bytes.toString("latin1");
    return text.includes(origin) || /(?:X-Amz-(?:Signature|Credential|Security-Token)=|Authorization:\s*(?:Bearer|Basic)\s|Proxy-Authorization:\s|(?:^|\n)\s*(?:LORE_ACCESS_TOKEN|VEOVEO_.*TOKEN|AWS_SECRET_ACCESS_KEY)\s*=)/i.test(text);
}
function mediaFor(path) {
    const extension = extname(path).toLowerCase();
    const known = {
        ".rhai": "text/plain", ".md": "text/markdown", ".json": "application/json",
        ".jsonld": "application/ld+json", ".yaml": "application/yaml", ".yml": "application/yaml",
        ".mjs": "text/javascript", ".js": "text/javascript", ".wasm": "application/wasm",
        ".glb": "model/gltf-binary", ".zip": "application/zip", ".redb": "application/octet-stream",
        ".urdf": "application/xml", ".txt": "text/plain",
    };
    return {extension: Object.hasOwn(known, extension) ? extension : ".bin", mime: known[extension] ?? "application/octet-stream"};
}

class CrateFiles {
    constructor(root, scope, origin) {
        this.root = root; this.scope = scope; this.origin = origin;
        this.files = new Map(); this.bytes = 0; this.identities = new Map();
    }
    async initialize() { await mkdir(join(this.root, "data"), {mode: 0o700}); }
    async add(key, bytes, mime, extension, identifier, name) {
        requireThat(Buffer.isBuffer(bytes) && size(bytes.length) && !restricted(bytes, this.origin)
            && /^\.[a-z0-9]{1,8}$/.test(extension), "restricted-or-invalid-file");
        const digest = sha256(bytes);
        const existing = this.identities.get(key);
        if (existing) {
            const row = this.files.get(existing);
            requireThat(row.sha256 === digest && row.contentSize === String(bytes.length) && row.encodingFormat === mime,
                "file-identity-collision");
            return existing;
        }
        requireThat(this.files.size < MAX_FILES && this.bytes + bytes.length <= MAX_BYTES, "export-size-limit");
        const id = "data/" + String(this.files.size + 1).padStart(4, "0") + extension;
        requireThat(!this.files.has(id), "file-identity-collision");
        const fd = await open(join(this.root, id), "wx", 0o600);
        try { await fd.writeFile(bytes); } finally { await fd.close(); }
        this.files.set(id, {"@id": id, "@type": "File", name, identifier,
            encodingFormat: mime, contentSize: String(bytes.length), sha256: digest});
        this.identities.set(key, id); this.bytes += bytes.length;
        return id;
    }
    async json(key, value, name) {
        const bytes = jsonBytes(value);
        return this.add(key, bytes, "application/json", ".json", this.scope + "#" + key, name);
    }
    async source(reader, logical, contributor, length, expected) {
        const sourceKey = JSON.stringify([logical.repository, logical.revision, logical.path,
            contributor.repository, contributor.revision, contributor.path]);
        const key = "source:" + sourceKey;
        const existing = this.identities.get(key);
        if (existing) {
            const row = this.files.get(existing);
            requireThat(row.contentSize === String(length)
                && (expected.sha256 === undefined || row.sha256 === expected.sha256)
                && (expected.sha384 === undefined || row["https://veoveo.ai/vocab/sha384"] === expected.sha384),
                "source-digest");
            return existing;
        }
        const data = await reader.source(logical, contributor, length, expected);
        requireThat(Buffer.isBuffer(data) && data.length === length
            && (expected.sha256 === undefined || sha256(data) === expected.sha256)
            && (expected.sha384 === undefined || sha384(data) === expected.sha384), "source-digest");
        const {extension, mime} = mediaFor(logical.path);
        const id = await this.add(key, data, mime, extension, this.scope + "#source-" + sha384(Buffer.from(sourceKey)), "Pinned source");
        const row = this.files.get(id);
        row[VOCAB + "sha384"] = sha384(data);
        // A literal (not a live URL) for each of the two checked native pins.
        row[VOCAB + "logicalSource"] = JSON.stringify(logical);
        row[VOCAB + "contributingSource"] = JSON.stringify(contributor);
        return id;
    }
}
async function sources(reader, files, inputs) {
    const add = (source, digest) => files.source(reader, source.logical, source.contributor, source.bytes,
        {sha384: source.digest, sha256: digest});
    const selection = {
        scenario: await add(inputs.scenario.source, inputs.scenario.sha256),
        modules: [], setup: [], models: [], visuals: [], world: [],
        economy: await add(inputs.economy.source, inputs.economy.sha256),
    };
    for (const [path, source] of Object.entries(inputs.modules)) selection.modules.push({path, file: await add(source)});
    for (const slot of inputs.setup) selection.setup.push(await add(slot.source,slot.sha256));
    for (const slot of inputs.models) selection.models.push({entity: slot.entity, file: await add(slot.input.source,slot.input.sha256)});
    for (const slot of inputs.visuals) selection.visuals.push({entity: slot.entity, link: slot.link, file: await add(slot.input.source,slot.input.sha256)});
    for (const [scope, source] of Object.entries(inputs.world)) selection.world.push({scope, file: await add(source)});
    return selection;
}
function sourceFiles(selection) {
    return [...new Set([selection.scenario, selection.economy, ...selection.setup,
        ...[selection.modules, selection.models, selection.visuals, selection.world].flatMap(items => items.map(item => item.file))])];
}

async function admitOptionalReference(reader, id, run, product, mime, length) {
    const record = await reader.metadata(id);
    checkArtifact(record, id, run, product, mime, length);
    return {artifact: id, task: run, product, mediaType: mime, bytes: record.size};
}
async function optionalReferences(reader, evidence, rawReport) {
    const optional = [];
    // The exact report bytes may contain the worker-log identity. Require
    // current access to this reference, but do not copy diagnostic log bytes.
    for (const [field, output] of Object.entries(rawReport.outputs)) {
        if (["semanticSnapshot", "recording"].includes(field)) continue;
        requireThat(field === "workerLog" && object(output) && uuid(output.artifact), "unverified-report-reference");
        optional.push(await admitOptionalReference(reader, output.artifact, evidence.run, "worker-log", "text/plain"));
    }
    if (evidence.rerunPredecessor) {
        const parent = evidence.rerunPredecessor;
        optional.push(await admitOptionalReference(reader, parent.report.artifact, parent.task, "report", "application/json", parent.report.bytes));
    }
    return optional;
}

async function currentRun(reader, row) {
    const status = await reader.status(row.task);
    const evidence = await reader.evidence(row.task);
    validateEvidence(evidence, row.task, row.report.artifact);
    bindStatus(status, evidence);
    requireThat(equal(evidence.report, row.report) && equal(evidence.snapshot, row.snapshot), "ancestry-binding");
    const inspection = await reader.inspect(row.report.artifact);
    requireThat((inspection.document?.executables?.serverSourceRevision ?? null) === evidence.serverSourceRevision,
        "report-binding");
    const timeline = bindTimeline(await reader.timeline(row.report.artifact), evidence);
    return {status, evidence, inspection, timeline};
}
async function bindEvent(reader, event, runs) {
    const run = runs.find(row => row.evidence.run === event.originTask);
    requireThat(run && run.evidence.history.events.some(item => equal(item,event)), "origin-binding");
    const native = await reader.observation(event.originTask, event.point);
    const fact = run.facts.get(event.point);
    requireThat(exact(native, ["origin", "meaning", "definitionSource", "entity", "tick", "receipt", "member"])
        && equal(native.origin, event) && equal(native.meaning, run.evidence.history.meaning)
        && equal(native.definitionSource, run.evidence.history.definitionSource)
        && equal(native.member, run.evidence.historyMembers[0])
        && fact && native.entity === fact.entity && native.tick === fact.tick && equal(native.receipt, fact.receipt)
        && run.sites.has(fact.entity), "origin-binding");
    for (const history of runs.filter(item => item.evidence.history.events.some(origin => equal(origin,event)))) {
        requireThat(equal(history.facts.get(event.point), fact), "receipt-binding");
    }
    return {native, measurementSite: run.sites.get(native.entity)};
}

async function checkedMetric(reader, request, implementationSha256, receiptValue) {
    const checked = await attestDelivery({
        request, receipt: receiptValue, implementationSha256,
        readDefinition: ({definition}) => reader.definition(definition),
        readTimeline: ({report,point: selectedPoint}) => reader.timeline(report, selectedPoint),
    });
    requireThat(checked.ok === true && checked.value === receiptValue.value
        && checked.unit === receiptValue.resolved.unit, "metric-verification");
    return checked;
}

export async function buildRunCrate({reader, output, run, report, metrics = [], metricPoint, date = new Date().toISOString()}) {
    requireThat(uuid(run) && uuid(report) && Array.isArray(metrics) && metrics.length <= 8
        && metrics.every(identity) && (metricPoint === undefined || point(metricPoint))
        && boundedText(reader.scope, 256) && typeof reader.providerLabel==="string" && /^sim(?:\/[a-z0-9-]{1,63})?$/.test(reader.providerLabel)
        && typeof date === "string" && date.length===24
        && /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d{3}Z$/.test(date)
        && Number.isFinite(Date.parse(date)), "invalid-selection");
    const files = new CrateFiles(output, reader.scope, reader.origin);
    await files.initialize();
    const selected = await reader.evidence(run);
    validateEvidence(selected, run, report);
    const runs = [];
    for (const [index, row] of selected.historyMembers.entries()) {
        const current = await currentRun(reader, row);
        requireThat(equal(current.evidence.historyMembers, selected.historyMembers.slice(index))
            && (index !== 0 || equal(current.evidence, selected)), "ancestry-binding");
        const evidence = current.evidence;
        const products = [
            ["report", "report", "application/json", ".json"],
            ["recording", "recording", "application/json", ".json"],
            ["snapshot", "semantic", "application/octet-stream", ".redb"],
        ];
        const outputFiles = {};
        let rawReport, recording;
        for (const [field, product, mime, extension] of products) {
            const expected = evidence[field];
            const bytes = await reader.artifact(expected, row.task, product, mime);
            rawMember(bytes, expected);
            if (field === "report") rawReport = parseJson(bytes);
            if (field === "recording") {
                recording = parseJson(bytes);
                requireThat(groundDigest(bytes,recording) === evidence.inputs.groundSha256, "ground-binding");
            }
            outputFiles[field] = await files.add("artifact:" + expected.artifact, bytes, mime, extension,
                reader.scope + "#artifact-" + expected.artifact, "Native " + product);
        }
        const bound = bindProducts(rawReport, recording, current.inspection, current.timeline, evidence);
        const optional = await optionalReferences(reader, evidence, rawReport);
        const sourceSelection = await sources(reader, files, evidence.inputs);
        const evidenceFile = await files.json("evidence-" + row.task, {evidence, sourceSelection, optionalReferences: optional},
            "Authorized native evidence and source bindings");
        const timelineFile = await files.json("timeline-" + row.task, current.timeline, "Verified native timeline selection");
        runs.push({...current, ...bound, rawReport, optional, outputFiles, sourceSelection, evidenceFile, timelineFile});
    }
    checkAncestry(runs);
    const observations = new Map();
    for (const history of runs) for (const event of history.evidence.history.events) {
        const key = eventKey(event);
        if (observations.has(key)) continue;
        const proof = await bindEvent(reader, event, runs);
        const id = "#event-" + event.originTask + "-" + sha384(Buffer.from(event.point)).slice(7);
        const file = await files.json("observation-" + id.slice(1), proof, "Native measured observation and receipt");
        observations.set(key, {id, event, proof, file});
    }

    const metricFiles = [], pendingMetrics = [];
    const implementationSha256 = sha256(await readFile(new URL("../../examples/nexus-delivery/knowledge/references/attesters/delivery.mjs", import.meta.url)));
    for (const definition of metrics) {
        const request = {definition, report, ...(metricPoint === undefined ? {} : {point: metricPoint})};
        if (metricPoint !== undefined) requireThat(runs[0].timeline.ancestors.includes(metricPoint), "metric-selection");
        const receiptValue = await reader.compute(request);
        const checked = await checkedMetric(reader, request, implementationSha256, receiptValue);
        const sourceSelection = {};
        for (const [role, source] of Object.entries(receiptValue.resolved.sources)) {
            const logical = {repository: definition.repository, revision: definition.revision, path: source.logicalPath};
            sourceSelection[role] = await files.source(reader, logical, source.contributor, source.size, {sha256: source.sha256});
        }
        const id = await files.json("metric-" + sha384(jsonBytes(request)), {
            request, receipt: receiptValue, checked, sourceSelection,
        }, "Independently checked delivery metric");
        metricFiles.push(id);
        pendingMetrics.push({request, receipt: receiptValue});
    }

    // No published directory until every required native access and selected
    // grant has been re-established. The owner checks exact source receipts
    // again here; the client also compares its previously admitted state.
    for (const history of runs) {
        const row = history.evidence.historyMembers[0];
        const current = await currentRun(reader, row);
        requireThat(equal(current.evidence, history.evidence)
            && equal(current.timeline, history.timeline)
            && current.inspection.sha256 === history.inspection.sha256
            && current.inspection.poseRecording === history.inspection.poseRecording
            && current.status.state === history.status.state, "evidence-changed");
        requireThat(equal(await optionalReferences(reader, history.evidence, history.rawReport), history.optional), "evidence-changed");
    }
    for (const observed of observations.values()) {
        requireThat(equal(await bindEvent(reader, observed.event, runs), observed.proof), "evidence-changed");
    }
    for (const metric of pendingMetrics) {
        await checkedMetric(reader, metric.request, implementationSha256, metric.receipt);
    }

    const graph = makeGraph({files, reader, runs, observations, metricFiles, date, run});
    const metadata = jsonBytes({"@context": CONTEXT, "@graph": graph});
    requireThat(metadata.length <= 4 * 1024 * 1024 && files.bytes + metadata.length <= MAX_BYTES
        && !restricted(metadata, reader.origin), "export-size-limit");
    const fd = await open(join(output, "ro-crate-metadata.json"), "wx", 0o600);
    try { await fd.writeFile(metadata); } finally { await fd.close(); }
    return {
        executions: runs.length, observations: observations.size, checkedMetrics: metricFiles.length,
        files: files.files.size + 1, bytes: files.bytes + metadata.length, metadataSha256: sha256(metadata),
        ownerAttestations: ["nativeSnapshot", "scriptAdmissionFingerprint", "sourceContributorMapping"],
        limits: [...new Set(runs.flatMap(row => row.evidence.limits))],
    };
}

function makeGraph({files, reader, runs, observations, metricFiles, date, run}) {
    const graph = [
        {"@id": "ro-crate-metadata.json", "@type": "CreativeWork", about: ref("./"), conformsTo: ref(CRATE)},
        {"@id": "./", "@type": "Dataset", name: "Retained Nexus execution evidence",
            description: "Private caller-authorized run evidence including the selected physical fork ancestry.",
            datePublished: date, license: "Private local copy. This export grants no additional rights to reuse or distribute the contents.",
            conformsTo: ref(PROFILE), identifier: reader.scope + "#export-" + run,
            hasPart: [...files.files.keys()].map(ref), mentions: [ref("#scope"), ...runs.map(row => ref("#run-" + row.evidence.run)), ...metricFiles.map(ref)]},
        {"@id": CRATE, "@type": "CreativeWork", name: "RO-Crate 1.3"},
        {"@id": PROFILE, "@type": "CreativeWork", name: "Process Run Crate 0.6"},
        {"@id": "#scope", "@type": "CreativeWork", identifier: reader.scope,
            name: "Selected installation and Sim provider", [VOCAB + "provider"]:reader.providerLabel, description: "Opaque fingerprint of the selected HTTPS origin and native provider scope."},
        ...files.files.values(),
    ];
    const optionalNodes = new Map();
    for (const row of runs) {
        const evidence = row.evidence;
        const task = evidence.run, action = "#run-" + task, instrument = "#instrument-" + task;
        graph.push({"@id": instrument, "@type": "SoftwareApplication", name: "Veoveo Sim / Axionomy",
            ...(evidence.simPackageVersion === null ? {} : {softwareVersion: evidence.simPackageVersion}),
            ...(evidence.serverSourceRevision === null ? {} : {[VOCAB + "serverSourceRevision"]: evidence.serverSourceRevision}),
            [VOCAB + "axionomyRevision"]: evidence.axionomyRevision,
            [VOCAB + "rhaiEngineRevision"]: evidence.inputs.script.engineRevision,
            ...(evidence.continuationId === null ? {} : {[VOCAB + "continuationId"]: evidence.continuationId}),
            subjectOf: ref(row.evidenceFile)});
        const parent = evidence.fork === null ? null : runs.find(candidate => candidate.evidence.run === evidence.fork.parentTask);
        const objects = sourceFiles(row.sourceSelection);
        if (parent) objects.push(...Object.values(parent.outputFiles));
        const results = Object.values(row.outputFiles);
        for (const observed of observations.values()) {
            if (observed.event.originTask === task) results.push(observed.id);
        }
        for (const optional of row.optional) {
            const id = "#readable-reference-" + optional.artifact;
            optionalNodes.set(id, {"@id": id, "@type": "MediaObject", identifier: reader.scope + "#artifact-" + optional.artifact,
                encodingFormat: optional.mediaType, contentSize: String(optional.bytes),
                description: "Authorized native reference. Optional content is omitted."});
        }
        graph.push({"@id": action, "@type": "CreateAction", name: "Retained Nexus execution",
            identifier: reader.scope + "#task-" + task, instrument: ref(instrument),
            object: [...new Set(objects)].map(ref), result: results.map(ref),
            ...(row.status.state === "completed" ? {actionStatus: ref("https://schema.org/CompletedActionStatus")}
                : row.status.state === "failed" ? {actionStatus: ref("https://schema.org/FailedActionStatus")} : {}),
            [VOCAB + "nativeTaskState"]: row.status.state,
            [VOCAB + "missionOutcome"]: row.rawReport.physical.mission.status,
            [VOCAB + "executionLocation"]: evidence.execution, [VOCAB + "nativePoint"]: evidence.point,
            ...(parent ? {[PROV + "wasInformedBy"]: ref("#run-" + parent.evidence.run), [VOCAB + "forkPoint"]: evidence.fork.point} : {}),
            ...(evidence.rerunPredecessor ? {[VOCAB + "rerunPredecessor"]: ref("#readable-reference-" + evidence.rerunPredecessor.report.artifact)} : {}),
            subjectOf: [row.evidenceFile, row.timelineFile, ...(task === run ? metricFiles : [])].map(ref),
            ...(row.optional.length ? {mentions: row.optional.map(optional => ref("#readable-reference-" + optional.artifact))} : {})});
    }
    graph.push(...optionalNodes.values());
    for (const observed of observations.values()) {
        const {native, measurementSite} = observed.proof;
        graph.push({"@id": observed.id, "@type": [PROV + "Entity", native.meaning.eventType],
            name: native.meaning.label, identifier: reader.scope + "#" + native.origin.eventRef + ":" + native.origin.point,
            [VOCAB + "originatedIn"]: ref("#run-" + native.origin.originTask),
            [VOCAB + "appearsIn"]: runs.filter(row => row.evidence.history.events.some(origin => equal(origin, native.origin)))
                .map(row => ref("#run-" + row.evidence.run)),
            [VOCAB + "nativePoint"]: native.origin.point, [VOCAB + "tick"]: native.tick,
            [VOCAB + "entity"]: native.entity,
            [VOCAB + "measurementSite"]: measurementSite.link ?? "vehicle root",
            subjectOf: ref(observed.file)});
    }
    const ids = graph.map(node => node["@id"]);
    requireThat(new Set(ids).size === ids.length, "graph-identity-collision");
    return graph;
}
