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

function nativeInput(asked) {
  const host = fs.readFileSync(hostPath, 'utf8');
  const notification = host.match(/if \(window\.location\.search\) \{\s*notify\("ui\/notifications\/tool-input", \{\s*arguments: Object\.fromEntries\(new URLSearchParams\(window\.location\.search\)\),\s*\}\);\s*\}/)?.[0];
  assert.ok(notification, 'native Hub propagates App query arguments');
  let message;
  const search = '?' + new URLSearchParams(asked);
  vm.runInNewContext(notification, { window: { location: { search } }, URLSearchParams,
    notify: (method, params) => { message = { method, params }; } });
  return message;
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
    const ui = { tool: app.tool };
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
  const fixture = repoFixture();
  fixture.input(files());
  assert.equal(fixture.calls.length, 0);
  await fixture.connect();
  await fixture.bootstrapList(); // Native gallery's automatic initial load.
  assert.ok(fixture.calls.length > 0);
  assert.ok(fixture.calls.every(call => call.name === 'browse' && call.args.repository === repository && call.args.branch === '@' + revision));
  assert.ok(fixture.calls.every(call => call.args.path === undefined));
  const link = fixture.adapter().open({ repository: { id: repository }, path: 'robots/go2.urdf' });
  assert.equal(decodeURIComponent(link), `/view/lore/${repository}/@${revision}/robots/go2.urdf`);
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
