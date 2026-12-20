import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';

const viewerPath = process.env.SIM_REPO_VIEWER_JS;
const hostPath = process.env.SIM_HUB_APP_HOST_JS;
const nativeSources = { skip: !viewerPath || !hostPath };
const repository = 'ab'.repeat(16), revision = 'cd'.repeat(32);
const tick = () => new Promise(resolve => setImmediate(resolve));

// Execute the pinned Hub App host in full. Its DOM, sandbox window and page
// address are controlled fixture objects; the notification comes from the
// actual native initialization and message-dispatch path.
function nativeInput(asked) {
  const sandbox = 'https://sandbox.example';
  const config = {
    title: 'Repo',
    uri: 'ui://repo/viewer',
    sandbox,
    proxy: sandbox + '/proxy',
    host: { name: 'Fixture Hub', version: '1' },
  };
  const location = new URL('/apps/repo?' + new URLSearchParams(asked), 'https://hub.example');
  const posted = [], listeners = new Map(), children = [];
  const frameWindow = {
    // A browser delivers a structured clone to the target window, so let
    // the test compare it and pass it to the independent viewer realm.
    postMessage(message, targetOrigin) {
      posted.push({ message: structuredClone(message), targetOrigin });
    },
  };
  const element = () => ({
    style: {}, attributes: new Map(),
    setAttribute(name, value) { this.attributes.set(name, value); },
  });
  const frame = { ...element(), contentWindow: frameWindow, clientWidth: 800, clientHeight: 600 };
  const notice = element(), home = element();
  const header = { ...element(), querySelector(selector) {
    assert.equal(selector, 'a');
    return home;
  } };
  const account = { ...element(), querySelectorAll() { return []; } };
  const app = { textContent: JSON.stringify(config) };
  const ids = new Map([['app', app], ['hub-app-header', header], ['hub-account', account]]);
  const document = {
    documentElement: element(),
    body: { ...element(), append(...nodes) { children.push(...nodes); } },
    getElementById(id) {
      assert.ok(ids.has(id), 'host reads a fixture DOM element');
      return ids.get(id);
    },
    createElement(tag) {
      assert.ok(tag === 'p' || tag === 'iframe', 'host creates a fixture notice or sandbox frame');
      return tag === 'p' ? notice : frame;
    },
  };
  const window = {
    location,
    matchMedia() { return { matches: false, addEventListener() {} }; },
    addEventListener(name, callback) {
      assert.ok(!listeners.has(name), 'host installs one handler per event');
      listeners.set(name, callback);
    },
  };
  let fetches = 0;
  class ResizeObserver {
    observe(target) { assert.equal(target, frame); }
  }
  vm.runInNewContext(fs.readFileSync(hostPath, 'utf8'), {
    document, window, URL, URLSearchParams, navigator: { language: 'en-US' },
    ResizeObserver,
    fetch() { fetches++; throw new Error('initialization must not read the network'); },
  }, { filename: hostPath });

  assert.deepEqual(children, [notice, frame]);
  assert.equal(frame.src, config.proxy);
  assert.equal(frame.attributes.get('sandbox'), 'allow-scripts allow-same-origin');
  assert.equal(frame.attributes.get('referrerpolicy'), 'no-referrer');
  const receive = listeners.get('message');
  assert.equal(typeof receive, 'function', 'native host registers a message handler');
  const initialize = {
    jsonrpc: '2.0', id: 1, method: 'ui/initialize',
    params: { protocolVersion: '2026-01-26', appInfo: { name: 'Fixture Repo', version: '1' }, appCapabilities: {} },
  };
  const initialized = { jsonrpc: '2.0', method: 'ui/notifications/initialized' };

  // A matching origin alone or frame alone must not be sufficient to
  // initialize the host or receive the selected App arguments.
  for (const [source, origin] of [[{}, sandbox], [frameWindow, 'https://other.example']]) {
    receive({ source, origin, data: initialize });
    receive({ source, origin, data: initialized });
    assert.deepEqual(posted, [], 'host ignores a different window or origin');
  }

  receive({ source: frameWindow, origin: sandbox, data: initialize });
  assert.equal(posted.length, 1, 'host answers the genuine initialize request');
  assert.equal(posted[0].targetOrigin, sandbox);
  const reply = posted[0].message;
  assert.equal(reply.jsonrpc, '2.0');
  assert.equal(reply.id, initialize.id);
  assert.equal(reply.result.protocolVersion, initialize.params.protocolVersion);
  assert.deepEqual(reply.result.hostInfo, config.host);
  assert.ok(!Object.hasOwn(reply, 'method'), 'query arguments wait for initialization');

  receive({ source: frameWindow, origin: sandbox, data: initialized });
  assert.equal(posted.length, 2, 'host sends the App query notification after initialization');
  const notification = posted[1];
  assert.equal(notification.targetOrigin, sandbox);
  assert.deepEqual(notification.message, {
    jsonrpc: '2.0', method: 'ui/notifications/tool-input',
    params: { arguments: Object.fromEntries(new URLSearchParams(location.search)) },
  });
  for (const [source, origin] of [[{}, sandbox], [frameWindow, 'https://other.example']]) {
    receive({ source, origin, data: initialized });
    assert.equal(posted.length, 2, 'an initialized host still ignores a different window or origin');
  }
  assert.equal(fetches, 0, 'App initialization and query delivery require no network');
  return notification.message;
}

// Execute the actual Repo viewer and adapter. The DOM and host are synthetic.
// ui.go is deliberately installed AFTER configure, matching the pinned native gallery.
function repoFixture(reply = async () => ({ items: [], pictures: [], pushes: [], branches: [] })) {
  const listeners = [], calls = [], locations = [], problems = [];
  const parent = {}, main = { hidden: false };
  const element = () => ({ append() {}, prepend() {}, setAttribute() {}, addEventListener() {} });
  let connected, at = null, adapter;
  const document = { createElement: element, head: element(), body: element(),
    getElementById: () => null, querySelector: selector => selector === 'main' ? main : null,
    addEventListener() {} };
  const app = { connect: () => new Promise(resolve => { connected = resolve; }),
    tool: async (name, args) => { calls.push({ name, args }); return reply(name, args); } };
  const context = vm.createContext({ document, window: { parent, addEventListener: (name, callback) => {
    if (name === 'message') listeners.push(callback);
  } }, veoveoApp: app, VIEWER_STYLE: '', setTimeout: () => 1, clearTimeout() {},
  encodeURIComponent, URLSearchParams, Blob, URL, console,
  veoveoGallery: configure => {
    const ui = { tool: app.tool, size: bytes => bytes + ' B', kindOf: () => 'file' };
    adapter = configure(ui);
    ui.go = async target => {
      at = target;
      locations.push(target);
      try { return await adapter.list({ at, search: '', cursor: null }); }
      catch (error) { problems.push(error.message); }
    };
  } });
  vm.runInContext(fs.readFileSync(viewerPath, 'utf8'), context);
  vm.runInContext(fs.readFileSync(path.join(path.dirname(viewerPath), 'repositories.js'), 'utf8'), context);
  return { calls, locations, problems, context,
    input: asked => listeners.forEach(callback => callback({ source: parent, data: nativeInput(asked) })),
    async connect() { const ready = app.connect('Repo'); connected(); await ready; await tick(); },
    bootstrapList: () => adapter.list({ at, search: '', cursor: null }),
    adapter: () => adapter,
  };
}
const files = path => ({ view: 'files', repository, revision, branch: '@' + revision, ...(path ? { path } : {}) });

test('pinned root Files entry before initialization avoids immutable activity and retains the pin', nativeSources, async () => {
  // A native root-folder Browse response contains the immutable revision
  // and an ordinary file. The gallery adapter must carry that revision into
  // the actual mapped item before open resolves the file's URL.
  const file = { name: 'go2.urdf', path: 'go2.urdf', type: 'file', size: 128 };
  const fixture = repoFixture(async () => ({ items: [file], pictures: [], revision, filling: false }));
  fixture.input(files());
  assert.equal(fixture.calls.length, 0);
  await fixture.connect();
  const page = await fixture.bootstrapList(); // Native gallery's automatic initial load.
  assert.ok(fixture.calls.length > 0);
  assert.ok(fixture.calls.every(call => call.name === 'browse' && call.args.repository === repository && call.args.branch === '@' + revision));
  assert.ok(fixture.calls.every(call => call.args.path === undefined));
  assert.equal(page.items.length, 1);
  const [item] = page.items;
  assert.equal(item.repository.id, repository);
  assert.equal(item.name, file.name);
  assert.equal(item.path, file.path);
  assert.equal(item.branch, '@' + revision);
  assert.equal(item.fields.branch, item.branch);
  assert.equal(item.key, `${repository}\0@${revision}\0${file.path}`);
  const link = fixture.adapter().open(item);
  assert.equal(decodeURIComponent(link), `/view/lore/${repository}/@${revision}/${file.path}`);
});

test('pinned subfolder survives initialization and each subsequent native folder read', nativeSources, async () => {
  const fixture = repoFixture();
  fixture.input(files('robots/unitree models'));
  await fixture.connect();
  await fixture.bootstrapList();
  assert.ok(fixture.calls.every(call => call.name === 'browse' && call.args.path === 'robots/unitree models' && call.args.branch === '@' + revision));
  await fixture.adapter().list({ at: { repository: { id: repository, name: 'Authorized library' }, folders: ['robots', 'unitree models', 'meshes'] } });
  assert.equal(fixture.calls.at(-1).args.path, 'robots/unitree models/meshes');
  assert.equal(fixture.calls.at(-1).args.branch, '@' + revision);
});

test('Files entry after initialization reaches the actual deferred gallery callback', nativeSources, async () => {
  const fixture = repoFixture();
  await fixture.connect();
  fixture.calls.length = 0;
  fixture.input(files('scenes'));
  await tick();
  assert.equal(fixture.locations.length, 1);
  assert.equal(fixture.calls.length, 1);
  assert.equal(fixture.calls[0].name, 'browse');
  assert.equal(fixture.calls[0].args.path, 'scenes');
  assert.equal(fixture.calls[0].args.branch, '@' + revision);
});

test('ordinary activity links keep their activity request and explicit branch', nativeSources, async () => {
  const fixture = repoFixture();
  fixture.input({ repository, branch: 'authored-branch', revision });
  await fixture.connect();
  assert.equal(fixture.calls[0].name, 'activity');
  assert.equal(fixture.calls[0].args.branch, 'authored-branch');
  assert.equal(fixture.locations.length, 0);
  await fixture.bootstrapList(); // The hidden gallery must not clear the activity selector.
  assert.equal(vm.runInContext('veoveoViewer.filesBranch()', fixture.context), 'authored-branch');
});

test('conflicting revision or non-native folder traversal cannot start a Files read', nativeSources, async () => {
  for (const asked of [ { ...files(), branch: 'main' }, files('../private'), files('/robots'), files('robots//mesh'), files('robots\\mesh') ]) {
    const fixture = repoFixture();
    fixture.input(asked);
    await fixture.connect();
    assert.equal(fixture.calls.length, 0);
    assert.equal(fixture.locations.length, 0);
  }
});

test('refused pinned folder stays refused without falling back to another branch', nativeSources, async () => {
  const fixture = repoFixture(async name => {
    if (name === 'browse') throw new Error('Folder currently unavailable');
    return { items: [], pictures: [], pushes: [], branches: [] };
  });
  fixture.input(files('robots'));
  await fixture.connect();
  assert.deepEqual(fixture.problems, ['Folder currently unavailable']);
  assert.equal(fixture.calls.length, 1);
  assert.equal(fixture.calls[0].args.branch, '@' + revision);
});
