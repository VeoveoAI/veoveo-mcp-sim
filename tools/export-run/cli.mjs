#!/usr/bin/env node
import {lstat, mkdtemp, realpath, rm} from "node:fs/promises";
import {basename, dirname, join, resolve} from "node:path";
import {pathToFileURL} from "node:url";
import {NativeReader, Refusal, normalizeOrigin, provider, identity, point, uuid, requireThat, publishDirectory} from "./native.mjs";
import {buildRunCrate} from "./export.mjs";

const HELP = "Usage: node tools/export-run/cli.mjs --hub HTTPS_ORIGIN --run TASK_UUID --report ARTIFACT_UUID --output NEW_DIRECTORY [--link LINK] [--metric REPOSITORY REVISION PATH ...] [--metric-point NATIVE_POINT]";
export function argumentsFor(args) {
    const value = {metrics: [], link: null};
    const seen = new Set();
    const names = new Map([["--hub","hub"],["--run","run"],["--report","report"],
        ["--output","output"],["--link","link"],["--metric-point","metricPoint"]]);
    for (let i = 0; i < args.length; i++) {
        const flag = args[i];
        if (flag === "--metric") {
            requireThat(i + 3 < args.length && value.metrics.length < 8, "invalid-arguments");
            value.metrics.push({repository: args[++i], revision: args[++i], path: args[++i]});
        } else {
            requireThat(names.has(flag) && !seen.has(flag) && i + 1 < args.length
                && !args[i+1].startsWith("--"), "invalid-arguments");
            seen.add(flag);
            value[names.get(flag)] = args[++i];
        }
    }
    requireThat(value.hub && uuid(value.run) && uuid(value.report) && typeof value.output === "string"
        && value.output.length <= 4096 && !/[\x00-\x1f\x7f]/.test(value.output)
        && value.metrics.every(identity) && new Set(value.metrics.map(metric => JSON.stringify(metric))).size === value.metrics.length
        && (value.metricPoint === undefined || value.metrics.length > 0 && point(value.metricPoint)), "invalid-arguments");
    value.hub = normalizeOrigin(value.hub);
    provider(value.link);
    return value;
}
async function absent(path) {
    try { await lstat(path); return false; }
    catch (error) { if (error.code === "ENOENT") return true; throw error; }
}
export async function privateExport(options, readerFactory, build = buildRunCrate) {
    const destination = resolve(options.output);
    const parent = dirname(destination);
    const stat = await lstat(parent);
    requireThat(parent !== destination && stat.isDirectory() && !stat.isSymbolicLink()
        && await realpath(parent) === parent
        && typeof process.getuid === "function" && stat.uid === process.getuid() && (stat.mode & 0o077) === 0
        && basename(destination).length <= 128, "private-destination-required");
    requireThat(await absent(destination), "destination-exists");
    let work, staging;
    const deadline = Date.now() + 15 * 60 * 1000;
    try {
        work = await mkdtemp(join(parent, ".veoveo-export-read-"));
        staging = await mkdtemp(join(parent, ".veoveo-export-stage-"));
        const reader = readerFactory(work, deadline);
        const result = await build({...options, reader, output: staging});
        // Exclude all native worktrees and transfer files before making the
        // completed crate visible. Only the explicitly named staged files move.
        await rm(work, {recursive: true, force: true});
        work = undefined;
        requireThat(!options.signal?.aborted,"operation-cancelled");
        await publishDirectory(staging, destination, deadline, options.signal);
        staging = undefined;
        return result;
    } finally {
        if (work !== undefined) await rm(work, {recursive: true, force: true});
        if (staging !== undefined) await rm(staging, {recursive: true, force: true});
    }
}
async function main(args) {
    if (args.length === 1 && args[0] === "--help") { console.log(HELP); return; }
    const start = Date.now();
    process.umask(0o077);
    const controller=new AbortController();
    const cancel=()=>controller.abort();
    process.on("SIGINT",cancel);
    process.on("SIGTERM",cancel);
    try {
        const options = {...argumentsFor(args),signal:controller.signal};
        const result = await privateExport(options, (workspace, deadline) =>
            new NativeReader({hub: options.hub, link: options.link, cli: "/usr/local/bin/veoveo", workspace, deadline,signal:controller.signal}));
        console.log(JSON.stringify({ok: true, ...result, elapsedMs: Date.now() - start}));
    } catch (error) {
        console.log(JSON.stringify({ok: false, reason: error instanceof Refusal ? error.message : "local-export-unavailable",
            elapsedMs: Date.now() - start}));
        process.exitCode = 1;
    } finally {
        process.off("SIGINT",cancel);
        process.off("SIGTERM",cancel);
    }
}
if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
    await main(process.argv.slice(2));
}
