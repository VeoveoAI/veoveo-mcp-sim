// Managed Computer transport. Only the native CLI and the approved curl
// transfer path operate on external resources. Remote data is never executed.
import {spawn} from "node:child_process";
import {constants as fsConstants} from "node:fs";
import {chmod, lstat, mkdtemp, open, realpath, rm} from "node:fs/promises";
import {homedir} from "node:os";
import {join, resolve, sep} from "node:path";
import {createHash} from "node:crypto";

export class Refusal extends Error {
    constructor(reason) { super(reason); this.name = "Refusal"; }
}
export function requireThat(condition, reason) {
    if (!condition) throw new Refusal(reason);
}
export const sha256 = bytes => createHash("sha256").update(bytes).digest("hex");
export const sha384 = bytes => "sha384:" + createHash("sha384").update(bytes).digest("hex");
export const uuid = value => typeof value === "string" && value.length === 36 && /^[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}$/.test(value);
export const hex = (value, n) => typeof value === "string" && value.length === n && !/[^0-9a-f]/.test(value);
export const hash384 = value => typeof value === "string" && value.startsWith("sha384:") && hex(value.slice(7),96);
export const size = (value, max = 32 * 1024 * 1024) => Number.isSafeInteger(value) && value > 0 && value <= max;
export const object = value => value !== null && typeof value === "object" && !Array.isArray(value);

export function identity(value) {
    return object(value) && Object.keys(value).length === 3
        && hex(value.repository, 32) && hex(value.revision, 64)
        && typeof value.path === "string" && value.path.length <= 2048
        && !/[%?#:\\\x00-\x1f\x7f]/.test(value.path)
        && value.path.split("/").every(part => part && ![".", "..", ".lore", ".git"].includes(part));
}
export function receipt(value) {
    return object(value) && Object.keys(value).length === 4 && identity(value.logical)
        && identity(value.contributor) && hash384(value.digest) && size(value.bytes, 16 * 1024 * 1024);
}
export function point(value) {
    if (typeof value !== "string") return false;
    const match = /^run-[0-9a-f]{32}:(0|[1-9][0-9]{0,19})$/.exec(value);
    return match !== null && match[0]===value && BigInt(match[1]) <= 18446744073709551615n;
}
export function nativePoint(value) {
    if (!object(value) || typeof value.run !== "string"
        || !Number.isSafeInteger(value.step) || value.step < 0) return null;
    const text = value.run + ":" + value.step;
    return point(text) ? text : null;
}
export function equal(a, b) {
    if (a === b) return true;
    if (a === null || b === null || typeof a !== "object" || typeof b !== "object"
        || Array.isArray(a) !== Array.isArray(b)) return false;
    return Object.keys(a).length === Object.keys(b).length
        && Object.keys(a).every(key => Object.hasOwn(b, key) && equal(a[key], b[key]));
}
export function normalizeOrigin(value) {
    try {
        const parsed = new URL(value);
        requireThat(parsed.protocol === "https:" && !parsed.username && !parsed.password
            && !parsed.search && !parsed.hash && parsed.pathname === "/", "invalid-installation");
        return parsed.origin;
    } catch { throw new Refusal("invalid-installation"); }
}
export function provider(link) {
    requireThat(link === null || typeof link === "string"
        && /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/.exec(link)?.[0]===link, "invalid-provider");
    const prefix = link === null ? "sim__" : "sim__" + link + "__";
    const scheme = link === null ? "sim://" : "sim://" + link + "/";
    return {prefix, scheme, label: link === null ? "sim" : "sim/" + link};
}
export function scopeIdentity(origin, selected) {
    return "urn:" + sha384(Buffer.from(JSON.stringify([origin, selected.label])));
}

export function parseJson(bytes) {
    try {
        const value = JSON.parse(typeof bytes === "string" ? bytes : new TextDecoder("utf-8", {fatal:true}).decode(bytes));
        requireThat(object(value), "invalid-native-response");
        return value;
    } catch { throw new Refusal("invalid-native-response"); }
}
export function resourceContent(result, uri, noStore = true) {
    requireThat(object(result) && Array.isArray(result.contents) && result.contents.length === 1
        && (!noStore || result.ttlMs === 0), "resource-contract");
    const entry = result.contents[0];
    requireThat(entry.uri === uri && entry.mimeType === "application/json"
        && typeof entry.text === "string" && !Object.hasOwn(entry, "blob"), "resource-contract");
    return parseJson(entry.text);
}
function event(result, kind) {
    requireThat(result.status === 0 && Array.isArray(result.events), "native-revision-unavailable");
    const matches = result.events.filter(item => item.kind === kind);
    requireThat(matches.length === 1 && object(matches[0].data), "native-revision-unavailable");
    return matches[0].data;
}

// Output from the CLI stays in private memory. Its errors and signed
// responses are never passed through to a console, stack trace or file.
async function command(executable, args, cwd, deadline, cap = 8 * 1024 * 1024, env = process.env, signal) {
    requireThat(!signal?.aborted,"operation-cancelled");
    const timeout = Math.min(105_000, deadline - Date.now());
    requireThat(timeout > 0, "work-limit");
    return new Promise((accept, reject) => {
        let child;
        try {
            child = spawn(executable, args, {cwd, env, stdio: ["ignore", "pipe", "ignore"], shell: false});
        } catch { reject(new Refusal("native-operation-unavailable")); return; }
        const chunks = [];
        let bytes = 0, failure = null;
        const fail = reason => {
            if (failure !== null) return;
            failure = reason;
            child.kill("SIGKILL");
        };
        const timer = setTimeout(() => fail("work-limit"), timeout);
        const cancel=()=>fail("operation-cancelled");
        signal?.addEventListener("abort",cancel,{once:true});
        if(signal?.aborted)cancel();
        child.stdout.on("data", data => {
            bytes += data.length;
            if (bytes > cap) fail("response-limit");
            else if (failure === null) chunks.push(data);
        });
        child.on("error", () => { clearTimeout(timer); fail("native-operation-unavailable"); });
        child.on("close", code => {
            clearTimeout(timer);
            signal?.removeEventListener("abort",cancel);
            if (failure !== null) reject(new Refusal(failure));
            else if (code !== 0) reject(new Refusal("native-operation-unavailable"));
            else accept(Buffer.concat(chunks));
        });
    });
}
export async function readBounded(root, relative, expected) {
    requireThat(typeof relative === "string" && relative.split("/").every(part => part && part !== "." && part !== ".." && !part.includes("\\"))
        && size(expected), "source-path");
    let current = root;
    for (const segment of relative.split("/")) {
        current = join(current, segment);
        const stat = await lstat(current);
        requireThat(!stat.isSymbolicLink() && (current === join(root, relative) ? stat.isFile() : stat.isDirectory()), "source-path");
    }
    requireThat((await realpath(current)).startsWith(root + sep), "source-path");
    const file = await open(current, fsConstants.O_RDONLY | fsConstants.O_NOFOLLOW);
    try {
        const stat = await file.stat();
        requireThat(stat.isFile() && stat.size === expected, "source-length");
        const data = Buffer.alloc(expected + 1);
        let offset = 0;
        while (offset < data.length) {
            const {bytesRead} = await file.read(data, offset, data.length - offset, offset);
            if (bytesRead === 0) break;
            offset += bytesRead;
        }
        requireThat(offset === expected && (await file.stat()).size === expected, "source-length");
        return data.subarray(0, expected);
    } finally { await file.close(); }
}
function quoted(value) {
    requireThat(typeof value === "string" && !/[\x00-\x1f\x7f]/.test(value), "transfer-contract");
    return '"' + value.replace(/\\/g, "\\\\").replace(/"/g, '\\"') + '"';
}

// A credential is accepted only for the explicitly selected public origin
// and the exact Artifact object's storage route. Use the string verbatim.
export function transferConfig(transfer, origin, artifact, length, output) {
    requireThat(object(transfer) && transfer.method === "GET"
        && typeof transfer.url === "string" && transfer.url.length <= 8192
        && typeof transfer.expiresAt === "string" && Date.parse(transfer.expiresAt) > Date.now()
        && size(length) && uuid(artifact), "transfer-contract");
    let url;
    try { url = new URL(transfer.url); } catch { throw new Refusal("transfer-contract"); }
    requireThat(url.origin === origin && url.protocol === "https:" && !url.username && !url.password && !url.hash
        && new RegExp("^/artifacts/tenants/[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}/artifacts/" + artifact + "$").test(url.pathname)
        && url.href === transfer.url && url.searchParams.getAll("X-Amz-Signature").length === 1
        && hex(url.searchParams.get("X-Amz-Signature")?.toLowerCase(),64), "transfer-contract");
    const headers = transfer.headers ?? {};
    requireThat(object(headers) && Object.keys(headers).length <= 32, "transfer-contract");
    const lines = ["url = " + quoted(transfer.url), 'request = "GET"', "output = " + quoted(output),
        "max-filesize = " + length, 'proto = "=https"', 'proto-redir = "=https"',
        "max-redirs = 0", "max-time = 60", "globoff", "path-as-is", "silent", "fail",
        'write-out = "%{http_code}"'];
    for (const [name, value] of Object.entries(headers)) {
        requireThat(/^[A-Za-z0-9!#$%&'*+.^_`|~-]+$/.test(name) && typeof value === "string"
            && value.length <= 4096 && !/[\x00-\x1f\x7f]/.test(value)
            && !["authorization", "cookie", "proxy-authorization"].includes(name.toLowerCase())
            && (name.toLowerCase() !== "host" || value === url.host), "transfer-contract");
        lines.push("header = " + quoted(name + ": " + value));
    }
    return lines.join("\n") + "\n";
}

export function managedCurlEnvironment(environment=process.env) {
    // OpenShell inspects the permitted signed-object endpoint. Retain its
    // injected trust roots. No Hub/Lore/model credentials or curlrc settings
    // pass into this child.
    const env={PATH:"/usr/bin:/bin",LANG:"C"};
    for(const name of ["CURL_CA_BUNDLE","SSL_CERT_FILE","SSL_CERT_DIR"]){
        if(typeof environment[name]==="string"&&environment[name].length)env[name]=environment[name];
    }
    return env;
}
export function checkArtifact(record, id, run, product, mime, length) {
    requireThat(object(record) && record.artifactId === id && record.state === "available"
        && record.mediaType === mime && size(record.size)
        && (length === undefined || record.size === length)
        && record.provenance?.actingServer === "sim"
        && (record.provenance.task === undefined || record.provenance.task === run)
        && record.metadata?.kind === "simulation" && record.metadata?.product === product
        && record.metadata?.taskId === run, "artifact-binding");
}

export class NativeReader {
    constructor({hub, link, cli, workspace, deadline, signal}) {
        this.origin = normalizeOrigin(hub);
        this.selected = provider(link);
        this.providerLabel=this.selected.label;
        this.scope = scopeIdentity(this.origin, this.selected);
        this.cli = cli;
        this.workspace = workspace;
        this.deadline = deadline;
        this.signal=signal;
        this.clones = new Map();
        this.calls = 0;
        requireThat(resolve(cli) === cli, "invalid-cli");
        if (process.env.COMPUTER_HUB_URL) {
            let configured;
            try { configured = new URL(process.env.COMPUTER_HUB_URL).origin; } catch {}
            requireThat(configured === this.origin, "invalid-installation");
        }
    }
    async invoke(...args) {
        requireThat(++this.calls <= 512, "work-limit");
        const bytes = await command(this.cli,
            ["--hub", this.origin, "--non-interactive", "--json", "--timeout", "90", ...args],
            this.workspace, this.deadline, 8 * 1024 * 1024, process.env, this.signal);
        return parseJson(bytes);
    }
    async read(uri, noStore = true) {
        return resourceContent(await this.invoke("read", uri), uri, noStore);
    }
    async tool(name, args) {
        requireThat(["inspect_run", "inspect_timeline", "resolve_metric", "compute_metric"].includes(name), "invalid-operation");
        const result = await this.invoke("call", this.selected.prefix + name, JSON.stringify(args), "--timeout-seconds", "90");
        requireThat(!result.isError && !result.error && object(result.structuredContent), "native-operation-unavailable");
        return result.structuredContent;
    }
    async status(run) { return this.read(this.selected.scheme + "runs/" + run); }
    async evidence(run) { return this.read(this.selected.scheme + "runs/" + run + "/evidence"); }
    async observation(run, selectedPoint) {
        requireThat(uuid(run) && point(selectedPoint), "event-binding");
        return this.read(this.selected.scheme + "runs/" + run + "/events/" + selectedPoint);
    }
    async inspect(report) { return this.tool("inspect_run", {report}); }
    async timeline(report, selectedPoint) {
        return this.tool("inspect_timeline", {report, ...(selectedPoint === undefined ? {} : {point: selectedPoint}), includeEventOrigins: true});
    }
    async definition(definition) { return this.tool("resolve_metric", {definition}); }
    async compute(request) { return this.tool("compute_metric", request); }
    async metadata(id) {
        const result = await this.read("artifact://artifacts/" + id, false);
        return result.artifact;
    }
    async clone(identityValue) {
        requireThat(identity(identityValue), "invalid-source");
        const key = identityValue.repository + "/" + identityValue.revision;
        if (!this.clones.has(key)) {
            requireThat(this.clones.size < 64, "work-limit");
            const path = join(this.workspace, "checkout-" + this.clones.size);
            const cloned = event(await this.invoke("lore", "clone", identityValue.repository, path,
                "--revision", identityValue.revision), "clone");
            requireThat(cloned.revision === identityValue.revision, "native-revision-unavailable");
            const head = event(await this.invoke("lore", "--repository-path", path, "status", "--offline", "--no-scan"), "head");
            requireThat(head.repository === identityValue.repository && head.revision === identityValue.revision, "native-revision-unavailable");
            requireThat((await lstat(path)).isDirectory() && await realpath(path) === path, "source-path");
            this.clones.set(key, path);
        }
        return this.clones.get(key);
    }
    async source(logical, contributor, length, expected) {
        requireThat(identity(logical) && identity(contributor) && size(length, 16 * 1024 * 1024), "invalid-source");
        const read = async location => {
            const root = await this.clone(location);
            const content = await readBounded(root, location.path, length);
            requireThat((expected.sha256 === undefined || sha256(content) === expected.sha256)
                && (expected.sha384 === undefined || sha384(content) === expected.sha384), "source-digest");
            return content;
        };
        const bytes = await read(logical);
        if (!equal(logical, contributor)) requireThat(bytes.equals(await read(contributor)), "source-contributor");
        return bytes;
    }
    async artifact(member, run, product, mime) {
        const result = await this.invoke("call", "artifact__create_download", JSON.stringify({artifactId: member.artifact}),
            "--timeout-seconds", "90");
        requireThat(!result.error && !result.isError && object(result.structuredContent), "artifact-unavailable");
        const signed = result.structuredContent;
        checkArtifact(signed.artifact, member.artifact, run, product, mime, member.bytes);
        // Credential file in the person's home, mode 0600. No request uses
        // an OAuth header or an ambient curlrc. Transfer errors are private.
        const configDir = await mkdtemp(join(homedir(), ".veoveo-export-transfer-"));
        await chmod(configDir, 0o700);
        const local = join(this.workspace, "artifact-transfer-" + this.calls);
        try {
            const config = join(configDir, "curl.conf");
            const fd = await open(config, "wx", 0o600);
            try { await fd.writeFile(transferConfig(signed.get, this.origin, member.artifact, member.bytes, local)); }
            finally { await fd.close(); }
            const status = await command("/usr/bin/curl", ["--disable", "--config", config], this.workspace, this.deadline, 16,
                managedCurlEnvironment(), this.signal);
            requireThat(status.toString() === "200", "transfer-contract");
            const bytes = await readBounded(this.workspace, "artifact-transfer-" + this.calls, member.bytes);
            requireThat(sha256(bytes) === member.sha256, "artifact-digest");
            return bytes;
        } finally {
            await rm(configDir, {recursive: true, force: true});
            await rm(local, {force: true});
        }
    }
}

export async function publishDirectory(staging, destination, deadline, signal) {
    // GNU mv's no-clobber/no-target-directory uses exclusive rename on the
    // managed Linux Computer. Both paths are in the same private parent.
    await command("/usr/bin/mv", ["--no-clobber", "--no-target-directory", "--", staging, destination],
        resolve(staging, ".."), deadline, 1024, process.env, signal);
    let remaining;
    try { remaining = await lstat(staging); } catch (error) {
        if (error.code !== "ENOENT") throw error;
    }
    requireThat(remaining === undefined, "destination-exists");
}
