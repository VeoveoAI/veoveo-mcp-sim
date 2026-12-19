import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';

const script = await readFile(new URL('../crates/veoveo-mcp-sim/assets/nexus-replay.js', import.meta.url));
const page = await readFile(new URL('../crates/veoveo-mcp-sim/assets/nexus-replay.html', import.meta.url), 'utf8');
const { browserFailureText, liveAdmissionRefused, liveRequest, openExecution, openObserver, prepareReplay, recordingRequest, replayPanel, selectedTick, vehicleInspection, waitForReplayFrame } = await import(`data:text/javascript;base64,${script.toString('base64')}`);

test('preserves the exact selected tick including zero for the shared Bevy viewer', () => {
  assert.equal(selectedTick(new URLSearchParams()), 0);
  assert.equal(selectedTick(new URLSearchParams('tick=0')), 0);
  assert.equal(selectedTick(new URLSearchParams('tick=309')), 309);
  for (const query of ['tick=', 'tick=4294967296', 'tick=1.2', 'tick=1&tick=0', 'tick=-0', 'tick=0001']) {
    assert.throws(() => selectedTick(new URLSearchParams(query)));
  }
});

test('the live viewer reads its same-origin bounded observation route and cannot attach to an executor', () => {
  const origin = 'https://sim.apps.example';
  const run = '00000000-0000-0000-0000-000000000001';
  const path = `/live/${run}/3d`;
  assert.deepEqual(liveRequest(origin + path), {
    run, observations: new URL(origin + path + '/observations'),
  });
  for (const bad of [`/execute/${run}/socket`, `/live/foreign/3d`, `${path}?tick=0`, `${path}#other`]) {
    assert.throws(() => liveRequest(origin + bad));
  }
});

test('a sign-in redirect or explicit refusal ends the observer instead of reconnecting with stale data', () => {
  assert.equal(liveAdmissionRefused({ type: 'opaqueredirect', status: 0 }), true);
  for (const status of [302, 401, 403, 404]) assert.equal(liveAdmissionRefused({ status }), true);
  for (const status of [200, 429, 503]) assert.equal(liveAdmissionRefused({ status }), false);
});

function observerPage(t, responses) {
  const run = '00000000-0000-0000-0000-000000000001';
  const href = `https://sim.example/live/${run}/3d`;
  const nodes = new Map();
  const frame = [];
  const created = [];
  const newNode = () => {
    const events = new Map();
    const attributes = new Map();
    const node = {
      hidden: false, textContent: '', dataset: {}, children: [], value: '',
      addEventListener(name, fn) { events.set(name, fn); },
      click() { events.get('click')?.(); },
      setAttribute(name, value) { attributes.set(name, value); },
      getAttribute(name) { return attributes.get(name); },
      removeAttribute(name) {
        if (name === 'href') delete this.href;
        attributes.delete(name);
      },
      append(...children) { this.children.push(...children); },
      replaceChildren() { this.children = []; },
    };
    created.push(node);
    return node;
  };
  const element = id => {
    if (!nodes.has(id)) nodes.set(id, newNode());
    return nodes.get(id);
  };
  element('observer-task').href = 'https://hub.example/apps/sim/runs?view=runs&task=' + run;
  element('observer-replay-3d').hidden = true;
  element('observer-report').hidden = true;
  const calls = [];
  const cameraCommands = [];
  const playbackCommands = [];
  const visits = [];
  let refused = false;
  let status;
  const environment = {
    location: {href, origin: new URL(href).origin, assign: url => visits.push(url)},
    navigator: {gpu: {}},
    document: {getElementById: element, createElement: newNode, addEventListener() {}},
    window: {
      addEventListener() {},
      requestAnimationFrame(callback) { frame.push(callback); },
      setTimeout(callback) { queueMicrotask(callback); },
    },
    fetch: async (url, options) => {
      if (calls.length > 0) frame.shift()?.();
      const response = responses[calls.length];
      calls.push([url.href, options.redirect]);
      if (!response || response === 403) return {status: 403};
      return {
        ok: true,
        headers: {get: name => name === 'link' ? response.link ?? null : null},
        text: async () => typeof response === 'string' ? response : response.state,
      };
    },
  };
  for (const [key, value] of Object.entries(environment)) {
    const previous = Object.getOwnPropertyDescriptor(globalThis, key);
    Object.defineProperty(globalThis, key, {configurable: true, value});
    t.after(() => previous ? Object.defineProperty(globalThis, key, previous) : delete globalThis[key]);
  }
  const wasm = {
    start_observer(id) { assert.equal(id, run); },
    observer_update(mode) {
      if (mode === 'invalid') throw Error('does not match the validated window');
      if (mode === 'advancing' || mode === 'retained') {
        const lastTick = mode === 'retained' ? 417 : 416;
        status = {tick: lastTick, firstTick: 400, lastTick, playing: mode === 'advancing',
          stopped: mode === 'retained', vehicles: [
            {entity: 'rover', observedTick: lastTick === 417 ? 417 : null},
            {entity: 'early', observedTick: 399},
          ]};
      }
      return mode;
    },
    observer_refuse() { refused = true; },
    replay_status: () => JSON.stringify(status),
    replay_inspection_parts: () => '[]',
    replay_focus_vehicle: entity => cameraCommands.push(['focus', entity]),
    replay_reset_camera: () => cameraCommands.push(['reset']),
    replay_control: (action, value) => playbackCommands.push([action, value]),
  };
  return {element, open: () => openObserver(async () => wasm),
    panel: (live, observer) => replayPanel(wasm, live, observer),
    render: next => { status = next; frame.shift()?.(); },
    cameraCommands, playbackCommands, visits, focusButtons: () => created.filter(node => node.className === 'vehicle-focus'),
    draw: () => frame.shift()?.(), calls: () => {
      assert.ok(calls.every(([url, redirect]) => url === href + '/observations' && redirect === 'manual'));
      return calls.length;
    }, refused: () => refused};
}

test('a retained terminal first read waits for Bevy and shows its final delivery without polling again', async t => {
  const app = observerPage(t, ['retained']);
  await app.open();
  assert.equal(app.calls(), 1);
  assert.match(app.element('observer-status').textContent, /Showing recorded observations/);
  assert.match(app.element('load-state').textContent, /Starting the Bevy WebGPU viewer/);
  app.draw();
  assert.equal(app.element('tick').value, 'Tick 417 / 417');
  assert.equal(app.element('observations').children[0].textContent, 'rover · tick 417');
  assert.equal(app.element('load-state').hidden, true);
});

test('an empty terminal read stops polling without claiming recorded observations', async t => {
  const app = observerPage(t, ['stopped']);
  await app.open();
  assert.equal(app.calls(), 1);
  assert.doesNotMatch(app.element('observer-status').textContent, /Showing recorded/);
  assert.match(app.element('load-state').textContent, /No final observation window/);
  assert.equal(app.element('observations').children.length, 0);
});

const observerReport = '00000000-0000-0000-0000-000000000002';
const observerLink = '</review/' + observerReport + '/3d>; rel=related; type="text/html"';

test('an admitted stopped observer opens the full recording and the exact expired delivery', async t => {
  const app = observerPage(t, ['waiting', 'advancing', {state: 'retained', link: observerLink}]);
  await app.open();
  app.draw();
  assert.equal(app.calls(), 3);
  assert.equal(app.element('observer-task').textContent, 'Open Task');
  assert.equal(app.element('observer-replay-3d').hidden, false);
  assert.equal(app.element('observer-replay-3d').href, 'https://sim.example/review/' + observerReport + '/3d?tick=0');
  assert.equal(app.element('observer-report').hidden, false);
  assert.equal(app.element('observer-report').href, 'https://hub.example/apps/sim/runs?view=runs&report=' + observerReport);
  assert.equal(app.element('play').hidden, true);
  assert.match(app.element('playback-help').textContent, /Final observation window/);
  assert.equal(app.element('observation-window-note').hidden, true);
  const [early, recent] = app.element('observations').children;
  assert.equal(early.textContent, 'Replay early · tick 399');
  assert.equal(early.disabled, false);
  assert.equal(recent.textContent, 'rover · tick 417');
  recent.click();
  early.click();
  assert.deepEqual(app.playbackCommands, [['seek-exact', 417]]);
  assert.deepEqual(app.visits, ['https://sim.example/review/' + observerReport + '/3d?tick=399']);
});

for (const [label, state, link] of [
  ['an absent Link', 'retained', undefined],
  ['an absolute target', 'retained', observerLink.replace('</review', '<https://foreign.example/review')],
  ['a tick in the target', 'retained', observerLink.replace('/3d>', '/3d?tick=1>')],
  ['a malformed report ID', 'retained', observerLink.replace(observerReport, '0'.repeat(36))],
  ['the wrong relation', 'retained', observerLink.replace('related', 'alternate')],
  ['the wrong media type', 'retained', observerLink.replace('text/html', 'text/plain')],
  ['multiple Link values', 'retained', observerLink + ', ' + observerLink],
  ['a Link without observations', 'stopped', observerLink],
  ['a mismatched window', 'invalid', observerLink],
]) {
  test('the observer rejects replay metadata with ' + label, async t => {
    const app = observerPage(t, [{state:'waiting', link:observerLink},
      {state:'advancing', link:observerLink}, {state, link}]);
    await app.open();
    app.draw();
    assert.equal(app.calls(), 3);
    for (const id of ['observer-replay-3d','observer-report']) {
      assert.equal(app.element(id).hidden, true);
      assert.equal(app.element(id).href, undefined);
    }
    const early = app.element('observations').children.find(button => button.textContent === 'early · tick 399');
    if (state === 'invalid') {
      assert.equal(app.refused(), true);
      assert.equal(early, undefined);
    } else {
      assert.equal(early.disabled, true);
      assert.equal(app.element('observation-window-note').hidden, false);
      early.click();
    }
    assert.deepEqual(app.visits, []);
    assert.deepEqual(app.playbackCommands, []);
  });
}

for (const refused of [403, 'invalid']) {
  test(`an unusable live read clears the previously rendered window (${refused})`, async t => {
    const app = observerPage(t, [{state:'advancing', link:observerLink}, refused]);
    await app.open();
    assert.equal(app.calls(), 2);
    assert.equal(app.refused(), true);
    assert.equal(app.element('tick').value, '');
    assert.equal(app.element('vehicles').children.length, 0);
    assert.equal(app.element('view').hidden, true);
    assert.match(app.element('load-state').textContent, /unavailable to the current caller/);
    const [oldFocus] = app.focusButtons();
    assert.equal(oldFocus.disabled, true);
    assert.equal(oldFocus.getAttribute('aria-pressed'), 'false');
    oldFocus.click();
    assert.deepEqual(app.cameraCommands, []);
    assert.equal(app.element('observer-replay-3d').hidden, true);
    assert.equal(app.element('observer-report').hidden, true);
    assert.deepEqual(app.visits, []);
  });
}

for (const [mode, live, observer] of [
  ['recording', false, false],
  ['independent observer', true, true],
  ['browser executor', true, false],
]) {
  test(`vehicle focus in the ${mode} reflects Bevy selection and resets to the course`, t => {
    const page = observerPage(t, []);
    const panel = page.panel(live, observer);
    const status = {
      tick: 20, firstTick: 0, lastTick: 20, playing: live, stopped: false,
      vehicles: [{entity:'rover-east'}, {entity:'rover-west'}],
      focusedVehicle: null,
    };
    page.render(status);
    const [east, west] = page.focusButtons();
    assert.equal(east.getAttribute('aria-label'), 'Focus rover-east');
    assert.equal(west.getAttribute('aria-label'), 'Focus rover-west');
    assert.equal(west.getAttribute('aria-pressed'), 'false');

    west.click();
    assert.deepEqual(page.cameraCommands, [['focus', 'rover-west']]);
    assert.equal(west.getAttribute('aria-pressed'), 'false');
    page.render({...status, focusedVehicle:'rover-west'});
    assert.equal(west.getAttribute('aria-pressed'), 'true');
    assert.equal(east.getAttribute('aria-pressed'), 'false');

    page.render({...status, tick:19, focusedVehicle:'rover-west'});
    assert.equal(west.getAttribute('aria-pressed'), 'true');
    page.element('reset').click();
    assert.deepEqual(page.cameraCommands.at(-1), ['reset']);
    page.render(status);
    assert.equal(west.getAttribute('aria-pressed'), 'false');

    east.click();
    page.render({...status, focusedVehicle:'rover-east'});
    east.click();
    assert.deepEqual(page.cameraCommands.slice(-2), [['focus', 'rover-east'], ['focus', 'rover-east']]);
    panel.stop();
    assert.equal(east.getAttribute('aria-pressed'), 'false');
    assert.equal(east.disabled, true);
  });
}

test('an executor delivery either seeks the exact recent sample or opens its retained tick', t => {
  const page = observerPage(t, []);
  const report = '00000000-0000-0000-0000-000000000002';
  const panel = page.panel(true, false);
  const status = {
    tick: 480, firstTick: 300, lastTick: 480, playing: true, stopped: false,
    vehicles: [{entity:'rover-east',observedTick:351}, {entity:'rover-west',observedTick:420}],
  };
  page.render(status);
  const [east,west] = page.element('observations').children;
  east.click();
  assert.deepEqual(page.playbackCommands, [['seek-exact',351]]);
  assert.match(page.element('playback-help').textContent, /holds or follows live/);
  page.render({...status, firstTick:361});
  assert.equal(east.disabled, true);
  assert.equal(page.element('observation-window-note').hidden, false);
  east.click();
  assert.deepEqual(page.playbackCommands, [['seek-exact',351]]);
  assert.deepEqual(page.visits, []);

  panel.finishLive();
  assert.equal(page.element('play').hidden, true);
  assert.match(page.element('playback-help').textContent, /Final observation window/);
  assert.equal(east.disabled, true);
  page.element('play').click();
  assert.deepEqual(page.playbackCommands, [['seek-exact',351]]);
  panel.finishLive(report);
  assert.equal(page.element('observation-window-note').hidden, true);
  assert.equal(east.textContent, 'Replay rover-east · tick 351');
  assert.equal(east.disabled, false);
  east.click();
  west.click();
  assert.deepEqual(page.visits, [`https://sim.example/review/${report}/3d?tick=351`]);
  assert.deepEqual(page.playbackCommands, [['seek-exact',351],['seek-exact',420]]);
  panel.stop();
  panel.finishLive(report);
  assert.equal(east.disabled, true);
  assert.equal(west.disabled, true);
  east.click();
  west.click();
  assert.equal(page.visits.length, 1);
  assert.equal(page.playbackCommands.length, 2);
});

test('recording and Wasm load together and the remaining stage stays actionable after a long wait', async () => {
  for (const first of ['recording', 'bundle']) {
    const calls = [], messages = [], ready = {};
    const load = name => () => new Promise(resolve => { calls.push(name); ready[name] = () => resolve(name); });
    const pending = prepareReplay(load('recording'), load('bundle'), text => messages.push(text));
    assert.deepEqual(calls, ['recording', 'bundle']);
    assert.match(messages[0], /authorized recording and loading the Bevy viewer/);
    ready[first]();
    await Promise.resolve();
    assert.match(messages.at(-1), first === 'recording' ? /Loading the Bevy WebAssembly/ : /Reading the authorized recording/);
    await new Promise(resolve => setImmediate(resolve));
    ready[first === 'recording' ? 'bundle' : 'recording']();
    assert.deepEqual(await pending, ['recording', 'bundle']);
  }
});

test('a failed input reports its stage and the slower input cannot overwrite the error', async () => {
  for (const failed of [0, 1]) {
    let finish;
    const messages = [];
    const loaders = Array.from({length: 2}, (_, index) => index === failed
      ? async () => { throw Error('private response or compiler details'); }
      : () => new Promise(resolve => { finish = resolve; }));
    const pending = prepareReplay(...loaders, text => messages.push(text));
    await assert.rejects(pending, { stage: failed === 0 ? 'recording' : 'bundle', message: 'Replay startup failed' });
    finish('late');
    await Promise.resolve();
    assert.equal(messages.length, 1);
  }
});

test('resuming an animation frame after backgrounding opens only after a submitted Bevy frame', () => {
  const waiting = [], states = [];
  let submitted = false;
  waitForReplayFrame(() => submitted, () => states.push('ready'), () => states.push('failed'), callback => waiting.push(callback));
  waiting.shift()();
  assert.deepEqual(states, []);
  // A hidden document can leave this callback queued while Bevy pauses or finishes later.
  assert.equal(waiting.length, 1);
  submitted = true;
  assert.deepEqual(states, []);
  waiting.shift()();
  assert.deepEqual(states, ['ready']);
  assert.equal(waiting.length, 0);
});

test('a Bevy drawing pipeline failure surfaces without scheduling another frame', () => {
  const waiting = [], states = [];
  waitForReplayFrame(() => { throw Error('pipeline'); }, () => states.push('ready'), () => states.push('failed'), callback => waiting.push(callback));
  waiting.shift()();
  assert.deepEqual(states, ['failed']);
  assert.equal(waiting.length, 0);
});

test('only requests the recording of the selected report on its own authenticated origin', () => {
  const origin = 'https://sim.apps.example';
  const review = '/review/00000000-0000-0000-0000-000000000001/3d';
  assert.deepEqual(recordingRequest(origin + review), {
    recording: new URL(origin + review + '/recording?tick=0'), tick: 0,
  });
  assert.deepEqual(recordingRequest(origin + review + '?tick=309'), {
    recording: new URL(origin + review + '/recording?tick=309'), tick: 309,
  });
  assert.throws(() => recordingRequest(origin + review + '?recording=https://example.com/recording'));
  assert.throws(() => recordingRequest(origin + review + '/recording?tick=309'));
});

test('held inspection compares every collider on the selected vehicle and clears stale readings', () => {
  const nodes = new Map();
  const newNode = () => ({
    hidden: true, open: false, disabled: false, textContent: '', children: [], events: {}, attributes: {},
    append(...children) { this.children.push(...children); },
    replaceChildren(...children) { this.children = children; },
    setAttribute(name, value) { this.attributes[name] = value; },
    addEventListener(name, action) { this.events[name] = action; },
  });
  const element = id => {
    if (!nodes.has(id)) nodes.set(id, newNode());
    return nodes.get(id);
  };
  const requests = [];
  const eastLinks = ['base_link', 'front_left_wheel', 'front_right_wheel', 'rear_left_wheel', 'rear_right_wheel'];
  const partList = [...eastLinks.map(link => ['rover-east', link]), ['rover-west', 'front_wheel']];
  const west = eastLinks.length;
  let reply;
  const wasm = {
    replay_inspection_parts: () => JSON.stringify(partList),
    replay_inspect: (index, tick) => requests.push([index, tick]),
    replay_inspection: () => { const result = reply; reply = undefined; return JSON.stringify(result); },
  };
  const inspection = vehicleInspection(wasm, {getElementById: element, createElement: newNode});
  const panel = element('vehicle-inspection');
  const select = element('inspection-link');
  const values = element('inspection-values');
  const clearance = element('inspection-clearance');
  const rows = element('inspection-clearance-rows');
  const renderedRows = () => rows.children.map(row => row.children.map(cell => cell.textContent));
  const sample = {
    translationM: [1, 2, 3], rotationXyzw: [0, 0, 0, 1], geometry: 'glb',
    colliderLowestM: [1, 0.01, 3], visualLowestM: [1, -0.005, 3],
  };
  assert.equal(panel.hidden, false);
  assert.deepEqual(select.children.map(child => child.textContent), partList.map(part => part.join(' · ')));
  inspection.update({ tick: 0, playing: false });
  assert.deepEqual(requests, []);
  panel.open = true;
  panel.events.toggle();
  assert.deepEqual(requests, [[0, 0]]);
  const eastReply = { index: 0, tick: 0, sample, visualGapM: -0.105, colliderGapM: -0.09,
    colliderClearancesM: [0.087, 0.00214, -0.00026, -0.00022, 0.00019] };
  reply = eastReply;
  inspection.update();
  assert.equal(values.hidden, false);
  assert.equal(element('inspection-position').textContent, '1.0000, 2.0000, 3.0000 m');
  assert.equal(element('inspection-visual').textContent, '-0.1050 m');
  assert.equal(element('inspection-collider').textContent, '-0.0900 m');
  assert.equal(element('inspection-geometry').textContent, 'Loaded GLB');
  assert.equal(clearance.hidden, false);
  assert.equal(element('inspection-clearance-title').textContent, 'Collider clearance · rover-east');
  assert.deepEqual(renderedRows(), eastLinks.map((link, index) =>
    [link, ['+87.0 mm · gap', '+2.1 mm · gap', '−0.3 mm · overlap', '−0.2 mm · near zero', '+0.2 mm · near zero'][index]]));
  assert.ok(rows.children.every(row => row.children[0].scope === 'row'));
  assert.deepEqual(rows.children.map(row => row.attributes['aria-current']), ['true', undefined, undefined, undefined, undefined]);
  assert.deepEqual(requests, [[0, 0]]);

  select.value = String(west);
  select.events.change();
  assert.equal(values.hidden, true);
  assert.equal(clearance.hidden, true);
  assert.deepEqual(renderedRows(), []);
  assert.equal(element('inspection-visual').textContent, '');
  reply = eastReply;
  inspection.update();
  assert.equal(values.hidden, true);
  assert.equal(clearance.hidden, true);
  inspection.update({ tick: 414, playing: false });
  assert.deepEqual(requests.at(-1), [west, 414]);
  const westReply = { index: west, tick: 414, sample: {...sample, geometry: 'collider', visualLowestM: null},
    colliderGapM: 0.01, colliderClearancesM: [-0.003] };
  reply = westReply;
  inspection.update();
  assert.equal(element('inspection-visual').textContent, 'Unavailable');
  assert.equal(element('inspection-geometry').textContent, 'Collision primitive');
  assert.equal(element('inspection-collider').textContent, '0.0100 m');
  assert.deepEqual(renderedRows(), [['front_wheel', '−3.0 mm · overlap']]);
  panel.open = false;
  panel.events.toggle();
  assert.equal(clearance.hidden, true);
  assert.deepEqual(renderedRows(), []);
  panel.open = true;
  panel.events.toggle();
  assert.deepEqual(requests.at(-1), [west, 414]);
  reply = westReply;
  inspection.update();
  assert.equal(clearance.hidden, false);
  reply = {...westReply, colliderClearancesM: [null]};
  inspection.update();
  assert.deepEqual(renderedRows(), [['front_wheel', 'Unresolved']]);
  reply = {...westReply, colliderClearancesM: [0, 0]};
  inspection.update();
  assert.equal(clearance.hidden, true);
  assert.deepEqual(renderedRows(), []);
  reply = westReply;
  inspection.update();
  inspection.update({ tick: 415, playing: true });
  assert.deepEqual(requests.at(-1), [undefined, 0]);
  assert.equal(values.hidden, true);
  assert.equal(clearance.hidden, true);
  assert.match(element('inspection-status').textContent, /Pause playback/);
  assert.equal(select.disabled, true);
  inspection.update({ tick: 415, playing: false });
  reply = { index: west, tick: 415, sample: null, colliderClearancesM: [0.001] };
  inspection.update();
  assert.equal(values.hidden, true);
  assert.equal(clearance.hidden, true);
  assert.match(element('inspection-status').textContent, /unavailable at tick 415/);
  inspection.stop();
  assert.equal(panel.hidden, true);
  assert.equal(element('inspection-position').textContent, '');
});

test('root-only recordings leave the link inspector unopened', () => {
  const wasm = { replay_inspection_parts: () => '[]' };
  assert.equal(vehicleInspection(wasm, {getElementById() { assert.fail('no articulated links'); }}), null);
});

test('browser execution diagnostics accept only closed codes and include the expected tick zero', () => {
  assert.equal(browserFailureText({ phase: 'initialMeasurement', code: 'rejectedMeasurement', expectedTick: 0 }),
    'Initial physics measurement at tick 0 rejected the measured poses.');
  assert.equal(browserFailureText({ phase: 'attach', code: 'timeout' }), 'Browser attachment timed out.');
  assert.equal(browserFailureText({ phase: 'device', code: 'timeout' }),
    'Browser startup timed out while preparing WebAssembly or WebGPU.');
  assert.equal(browserFailureText({ phase: 'device', code: 'private backend error' }), null);
  assert.equal(browserFailureText({ phase: 'toString', code: 'timeout' }), null);
});

function executorPage(t) {
  const run = '00000000-0000-0000-0000-000000000001';
  const report = '00000000-0000-0000-0000-000000000002';
  const elements = new Map();
  const nodes = id => {
    if (!elements.has(id)) elements.set(id, {
      hidden: true, textContent: '', dataset: {app: 'https://hub.example/apps/sim/runs'},
      addEventListener() {},
    });
    return elements.get(id);
  };
  const methods = [];
  const wire = [];
  const frames = [];
  const timers = [];
  const windowEvents = new Map();
  const statusSignals = [];
  let socket, renderFailure, startups = 0, startupCancellations = 0;
  let taskStatus = {};
  let now = 0, statusReads = 0, refuseAfter = Infinity;
  const delayedStatus = new Map();
  class Connection {
    static OPEN = 1;
    readyState = 1;
    constructor(url) {
      assert.equal(url.href, `wss://sim.example/execute/${run}/socket`);
      socket = this;
    }
    send(text) {
      wire.push(text);
      methods.push(Object.keys(JSON.parse(text))[0]);
    }
    close() { this.readyState = 3; this.onclose(); }
  }
  const environment = {
    location: { origin: 'https://sim.example' },
    navigator: {gpu: {}},
    document: {getElementById: nodes, querySelector: selector => nodes(selector), addEventListener() {}},
    window: {
      addEventListener: (name, callback) => windowEvents.set(name, callback),
      requestAnimationFrame: task => frames.push(task),
      setTimeout(callback, ms) {
        const timer = {callback, due: now + ms};
        timers.push(timer);
        return timer;
      },
      clearTimeout(timer) {
        const index = timers.indexOf(timer);
        if (index !== -1) timers.splice(index, 1);
      },
    },
    performance: {now: () => now},
    WebSocket: Connection,
    fetch: async (url, options) => {
      assert.equal(url, `/execute/${run}/status`);
      statusSignals.push(options.signal);
      if (++statusReads > refuseAfter) return {ok: false, status: 403};
      const value = {
        run, execution: 'browser', terminal: false,
        attachment: taskStatus.terminal ? null : 'waiting', ...taskStatus,
      };
      await delayedStatus.get(statusReads);
      return {ok: true, json: async () => value};
    },
  };
  for (const [key, value] of Object.entries(environment)) {
    const previous = Object.getOwnPropertyDescriptor(globalThis, key);
    Object.defineProperty(globalThis, key, {configurable: true, value});
    t.after(() => previous ? Object.defineProperty(globalThis, key, previous) : delete globalThis[key]);
  }
  let finishWorld, finishStep;
  const worldInputs = [];
  const steps = [];
  const finishes = [];
  const device = {
    start_executor() { startups++; },
    executor_cancel_startup() { startupCancellations++; },
    executor_device: () => 'fixture device',
    replay_status: () => null,
    replay_render_failure: () => renderFailure,
    executor_open: (run, input) => {
      worldInputs.push([run, JSON.parse(input)]);
      return new Promise(resolve => { finishWorld = resolve; });
    },
    executor_step: (tick, input) => {
      steps.push([tick, JSON.parse(input)]);
      return new Promise(resolve => { finishStep = resolve; });
    },
    executor_finish: input => finishes.push(JSON.parse(input)),
  };
  return {
    run, report, device, methods, wire, nodes, frames, worldInputs, steps, finishes, socket: () => socket,
    event: data => socket.onmessage({data: JSON.stringify(data)}),
    finishWorld: value => finishWorld(value),
    finishStep: value => finishStep(value),
    setTaskStatus: value => { taskStatus = value; },
    delayStatusRead: count => {
      let release;
      delayedStatus.set(count,new Promise(resolve => { release = resolve; }));
      return release;
    },
    setNoWebGpu: () => { delete environment.navigator.gpu; },
    refuseStatusAfter: count => { refuseAfter = count; },
    statusReads: () => statusReads, statusSignals,
    startupCount: () => startups, startupCancellations: () => startupCancellations,
    pagehide: () => windowEvents.get('pagehide')(),
    pendingTimers: () => timers.length,
    advanceTimer: elapsed => {
      timers.sort((a, b) => a.due - b.due);
      const timer = timers.shift();
      assert.ok(timer);
      now = elapsed === undefined ? Math.max(now, timer.due) : now + elapsed;
      timer.callback();
    },
    setRenderFailure: code => { renderFailure = code; },
    status: () => nodes('execution-status').textContent,
    keepOpen: () => !nodes('execution-keep-open').hidden,
  };
}

function measurement(tick) {
  const pose = {translationM: [0.0, 0.15727997, -1.5], rotationXyzw: [0.70710677, 0.0, 0.0, -0.70710677]};
  return JSON.stringify({measure: {tick, roots: [{entity: 'rover-east', pose}], links: [pose]}}, null, 2);
}

test('an already failed Task keeps its report link without asking the user to keep the tab open', async t => {
  assert.match(page, /<p id="execution-keep-open" hidden>Keep this tab open until physics finishes\.<\/p>/);
  const app = executorPage(t);
  app.setTaskStatus({terminal: true, state: 'failed', retainedReport: app.report});
  let loaded = false;
  await openExecution(app.run, async () => { loaded = true; return app.device; });
  assert.equal(loaded, false);
  assert.equal(app.keepOpen(), false);
  assert.equal(app.socket(), undefined);
  assert.equal(app.nodes('.scene').hidden, true);
  assert.equal(app.statusReads(), 1);
  assert.equal(app.pendingTimers(), 0);
  assert.equal(app.status(), 'Simulation failed. Report retained.');
  assert.match(app.nodes('execution-report').href, new RegExp(app.report + '$'));
  assert.equal(app.nodes('execution-task').textContent, 'Open Task');
  assert.equal(app.nodes('execution-replay-3d').hidden, true);
  assert.equal(app.nodes('execution-replay-earth').hidden, true);
});

test('absent WebGPU skips Wasm and reports a device failure to exactly one waiting Task', async t => {
  const app = executorPage(t);
  app.setNoWebGpu();
  await openExecution(app.run, async () => assert.fail('missing WebGPU must not load Wasm'));
  assert.equal(app.keepOpen(), false);
  assert.match(app.status(), /requires WebGPU/);
  assert.deepEqual(app.wire, []);

  app.socket().onopen();
  app.socket().onopen();
  await app.event({type: 'open', run: app.run, vehicles: []});
  assert.deepEqual(app.wire, ['{"deviceUnavailable":{}}']);
  assert.equal(app.nodes('execution-report').hidden, true);
  await new Promise(resolve => setImmediate(resolve));
  app.setTaskStatus({terminal: true, state: 'failed', retainedReport: app.report,
    browserFailure: {phase: 'device', code: 'deviceUnavailable'}});
  app.advanceTimer();
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(app.status(), 'This browser can’t run the simulation with WebGPU. Choose “On the server in background” when starting a new run.');
  assert.match(app.nodes('execution-report').href, new RegExp(app.report + '$'));
  assert.equal(app.keepOpen(), false);
});

test('an incompatible Bevy device uses the typed failure without exposing its error', async t => {
  const app = executorPage(t);
  await openExecution(app.run, async () => ({...app.device,
    executor_device: () => { throw Error('private adapter detail'); },
  }));
  assert.equal(app.keepOpen(), false);
  assert.match(app.status(), /could not start a compatible WebGPU device/);
  assert.doesNotMatch(app.status(), /private/);
  app.setTaskStatus({terminal: true, state: 'failed',
    browserFailure: {phase: 'device', code: 'deviceUnavailable'}});
  app.socket().onopen();
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(app.wire, ['{"deviceUnavailable":{}}']);
  assert.equal(app.nodes('execution-report').hidden, true);
  assert.equal(app.status(), 'This browser can’t run the simulation with WebGPU. Choose “On the server in background” when starting a new run.');
});

test('the Wasm load shares the device deadline and a late module cannot initialize', async t => {
  const app = executorPage(t);
  let finishLoad, signal;
  const opening = openExecution(app.run, input => {
    signal = input;
    return new Promise(resolve => { finishLoad = resolve; });
  });
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(signal.aborted, false);
  app.advanceTimer();
  await opening;
  assert.equal(signal.aborted, true);
  assert.match(app.status(), /Loading the simulation WebAssembly timed out/);
  assert.equal(app.keepOpen(), false);
  assert.equal(app.statusReads(), 2);
  app.setTaskStatus({terminal: true, state: 'failed',
    browserFailure: {phase: 'device', code: 'timeout'}, retainedReport: app.report});
  app.socket().onopen();
  app.socket().onopen();
  finishLoad(app.device);
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(app.startupCount(), 0);
  assert.deepEqual(app.wire, ['{"deviceTimeout":{}}']);
  assert.match(app.nodes('execution-report').href, new RegExp(app.report + '$'));
  assert.equal(app.status(), 'Browser startup timed out while preparing WebAssembly or WebGPU.');
});

test('device polling stops at its deadline and drops the pending App', async t => {
  const app = executorPage(t);
  let polls = 0;
  const opening = openExecution(app.run, async () => ({...app.device,
    executor_device: () => ++polls === 1 ? null : 'ready too late',
  }));
  await new Promise(resolve => setImmediate(resolve));
  app.advanceTimer(55_000);
  await opening;
  assert.equal(polls, 1);
  assert.equal(app.startupCount(), 1);
  assert.equal(app.startupCancellations(), 1);
  assert.match(app.status(), /Starting the Bevy WebGPU device timed out/);
  assert.equal(app.keepOpen(), false);
  app.setTaskStatus({terminal: true, state: 'failed', browserFailure: {phase: 'device', code: 'timeout'}});
  app.socket().onopen();
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(app.wire, ['{"deviceTimeout":{}}']);
});

test('a slow compatible device can attach before any presentation callback', async t => {
  const app = executorPage(t);
  let polls = 0;
  const opening = openExecution(app.run, async () => ({...app.device,
    executor_device: () => ++polls === 1 ? null : 'fixture device',
  }));
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(app.socket(), undefined);
  app.advanceTimer(54_999);
  await opening;
  app.socket().onopen();
  assert.equal(app.startupCount(), 1);
  assert.equal(app.frames.length, 1);
  assert.deepEqual(app.wire, ['{"device":{"profile":"fixture device"}}']);
});

test('a startup timeout rechecks attachment before opening any socket', async t => {
  const app = executorPage(t);
  const opening = openExecution(app.run, async () => ({...app.device, executor_device: () => null}));
  await new Promise(resolve => setImmediate(resolve));
  app.setTaskStatus({attachment: 'claimed', state: 'running'});
  app.advanceTimer(55_000);
  await opening;
  assert.equal(app.statusReads(), 2);
  assert.equal(app.status(), 'Another tab has already started this run.');
  assert.equal(app.socket(), undefined);
  assert.deepEqual(app.wire, []);
});

test('pagehide aborts authorization before the executor can start', async t => {
  const app = executorPage(t);
  const finish = app.delayStatusRead(1);
  const opening = openExecution(app.run, async () => assert.fail('a departed page must not load Wasm'));
  await new Promise(resolve => setImmediate(resolve));
  app.pagehide();
  assert.equal(app.statusSignals[0].aborted, true);
  finish();
  await opening;
  assert.equal(app.statusReads(), 1);
  assert.equal(app.socket(), undefined);
  assert.equal(app.keepOpen(), false);
});

test('pagehide aborts a pending Wasm load and ignores its late completion', async t => {
  const app = executorPage(t);
  let finishLoad, signal;
  const opening = openExecution(app.run, input => {
    signal = input;
    return new Promise(resolve => { finishLoad = resolve; });
  });
  await new Promise(resolve => setImmediate(resolve));
  app.pagehide();
  await opening;
  finishLoad(app.device);
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(signal.aborted, true);
  assert.equal(app.pendingTimers(), 0);
  assert.equal(app.statusReads(), 1);
  assert.equal(app.startupCount(), 0);
  assert.equal(app.socket(), undefined);
  assert.equal(app.keepOpen(), false);
});

test('pagehide drops the pending Bevy App during device polling', async t => {
  const app = executorPage(t);
  const opening = openExecution(app.run, async () => ({...app.device, executor_device: () => null}));
  await new Promise(resolve => setImmediate(resolve));
  app.pagehide();
  await opening;
  assert.equal(app.startupCount(), 1);
  assert.equal(app.startupCancellations(), 1);
  assert.equal(app.statusReads(), 1);
  assert.equal(app.socket(), undefined);
  assert.equal(app.keepOpen(), false);
});

test('a trapped startup cancellation cannot interrupt timeout reporting or socket close', async t => {
  const app = executorPage(t);
  const opening = openExecution(app.run, async () => ({...app.device,
    executor_device: () => null,
    executor_cancel_startup() { throw Error('private Wasm trap'); },
  }));
  await new Promise(resolve => setImmediate(resolve));
  app.advanceTimer(55_000);
  await opening;
  assert.equal(app.keepOpen(), false);
  assert.equal(app.nodes('.scene').hidden, true);
  assert.doesNotMatch(app.status(), /private Wasm trap/);
  app.setTaskStatus({terminal: true, state: 'failed', browserFailure: {phase: 'device', code: 'timeout'}});
  app.socket().onopen();
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(app.wire, ['{"deviceTimeout":{}}']);
  assert.equal(app.socket().readyState, 3);
});

test('a device lost before the handshake cannot start a world', async t => {
  const app = executorPage(t);
  await openExecution(app.run, async () => app.device);
  app.setRenderFailure('device-lost');
  app.frames.shift()();
  assert.equal(app.keepOpen(), false);
  assert.match(app.status(), /lost its WebGPU device before it could start/);
  app.setTaskStatus({terminal: true, state: 'failed',
    browserFailure: {phase: 'device', code: 'deviceUnavailable'}});
  app.socket().onopen();
  await app.event({type: 'open', run: app.run, vehicles: []});
  assert.deepEqual(app.wire, ['{"deviceUnavailable":{}}']);
});

test('an unrelated renderer failure is not sent as a device handshake', async t => {
  const app = executorPage(t);
  const start = openExecution(app.run, async () => ({...app.device, executor_device: () => null}));
  await new Promise(resolve => setImmediate(resolve));
  app.setRenderFailure('validation');
  app.frames.shift()();
  app.advanceTimer();
  await start;
  assert.match(app.status(), /could not continue rendering/);
  assert.equal(app.keepOpen(), false);
  assert.equal(app.socket(), undefined);
  assert.deepEqual(app.wire, []);
});

test('a preparing Task stays idle and starts Bevy only after a waiting slot appears', async t => {
  const app = executorPage(t);
  app.setTaskStatus({attachment: null});
  let loaded = false;
  const start = openExecution(app.run, async () => { loaded = true; return app.device; });
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(loaded, false);
  assert.match(app.status(), /Waiting for Sim to prepare/);
  assert.equal(app.keepOpen(), false);
  assert.equal(app.nodes('.scene').hidden, true);
  assert.equal(app.socket(), undefined);
  app.setTaskStatus({attachment: 'waiting'});
  app.advanceTimer();
  await start;
  assert.equal(loaded, true);
  assert.equal(app.statusReads(), 3);
  assert.equal(app.nodes('.scene').hidden, false);
  assert.ok(app.socket());
});

test('a Task becomes terminal while a page with no WebGPU waits for preparation', async t => {
  const app = executorPage(t);
  app.setNoWebGpu();
  app.setTaskStatus({attachment: null});
  const start = openExecution(app.run, async () => assert.fail('missing WebGPU must not load Wasm'));
  await new Promise(resolve => setImmediate(resolve));
  app.setTaskStatus({terminal: true, state: 'failed', retainedReport: app.report});
  app.advanceTimer();
  await start;
  assert.equal(app.socket(), undefined);
  assert.deepEqual(app.wire, []);
  assert.equal(app.keepOpen(), false);
  assert.match(app.nodes('execution-report').href, new RegExp(app.report + '$'));
});

test('a claimed Task exits after its first status without loading Wasm or scheduling a poll', async t => {
  assert.match(page, /<a href="__TASK_URL__" id="execution-task"[^>]*>Open Task and live controls<\/a>/);
  const app = executorPage(t);
  app.setTaskStatus({attachment: 'claimed', state: 'running'});
  await openExecution(app.run, async () => assert.fail('claimed Task must not load Wasm'));
  assert.equal(app.status(), 'Another tab has already started this run.');
  assert.equal(app.statusReads(), 1);
  assert.equal(app.pendingTimers(), 0);
  assert.equal(app.keepOpen(), false);
  assert.equal(app.nodes('.scene').hidden, true);
  assert.equal(app.nodes('execution').hidden, false);
  assert.equal(app.socket(), undefined);
  assert.deepEqual(app.wire, []);
});

test('a Task that stays unregistered ends preparation without claiming or loading Wasm', async t => {
  const app = executorPage(t);
  app.setTaskStatus({attachment: null});
  const start = openExecution(app.run, async () => assert.fail('no slot must not load Wasm'));
  await new Promise(resolve => setImmediate(resolve));
  app.advanceTimer(30_000);
  await start;
  assert.match(app.status(), /could not attach/);
  assert.equal(app.statusReads(), 1);
  assert.equal(app.pendingTimers(), 0);
  assert.equal(app.keepOpen(), false);
  assert.equal(app.nodes('.scene').hidden, true);
  assert.equal(app.socket(), undefined);
});

test('missing WebGPU cannot report device failure after authorization is refused', async t => {
  const app = executorPage(t);
  app.setNoWebGpu();
  app.refuseStatusAfter(1);
  await openExecution(app.run, async () => assert.fail('missing WebGPU must not load Wasm'));
  assert.match(app.status(), /could not be checked/);
  assert.equal(app.socket(), undefined);
  assert.equal(app.keepOpen(), false);
  assert.deepEqual(app.wire, []);
});

test('a claim made during device startup hides and stops the losing panel before any upgrade', async t => {
  const app = executorPage(t);
  await openExecution(app.run, async () => ({...app.device, executor_device() {
    app.setTaskStatus({attachment: 'claimed', state: 'running'});
    return 'fixture device';
  }}));
  assert.equal(app.status(), 'Another tab has already started this run.');
  assert.equal(app.statusReads(), 2);
  assert.equal(app.pendingTimers(), 0);
  assert.equal(app.keepOpen(), false);
  assert.equal(app.nodes('.scene').hidden, true);
  assert.equal(app.socket(), undefined);
  assert.deepEqual(app.wire, []);
  assert.equal(app.frames.length, 1);
  app.frames.shift()();
  assert.equal(app.frames.length, 0);
});

test('a socket closed before open checks a competing claim once and sends no messages', async t => {
  const app = executorPage(t);
  await openExecution(app.run, async () => app.device);
  app.setTaskStatus({attachment: 'claimed', state: 'running'});
  app.socket().close();
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(app.status(), 'Another tab has already started this run.');
  assert.equal(app.statusReads(), 3);
  assert.equal(app.pendingTimers(), 0);
  assert.equal(app.keepOpen(), false);
  assert.equal(app.nodes('.scene').hidden, true);
  assert.deepEqual(app.wire, []);
});

test('executor stages keep the tab open only until physics hands off to retention', async t => {
  const app = executorPage(t);
  let load;
  const preparing = openExecution(app.run, () => new Promise(resolve => { load = resolve; }));
  await new Promise(resolve => setImmediate(resolve));
  assert.match(app.status(), /Loading the simulation WebAssembly/);
  assert.equal(app.keepOpen(), true);
  assert.equal(app.socket(), undefined);
  load(app.device);
  await preparing;
  assert.match(app.status(), /Connecting to the browser Task/);
  app.socket().onopen();
  assert.deepEqual(app.methods, ['device']);
  const ground = {originXzM: [0, 0], spacingM: 1, columns: 2, rows: 2, heightsM: [0, 0, 0, 0]};
  const world = app.event({type: 'open', run: app.run, vehicles: [], ground});
  assert.match(app.status(), /Constructing the admitted vehicle world/);
  assert.deepEqual(app.worldInputs, [[app.run, {vehicles: [], ground}]]);
  app.finishWorld(measurement(0));
  await world;
  assert.match(app.status(), /accept the first physics measurement/);
  const step = app.event({type: 'step', tick: 1, controls: []});
  assert.match(app.status(), /accept the first physics measurement/);
  app.finishStep(measurement(1));
  await step;
  assert.match(app.status(), /Advancing on this browser/);
  assert.equal(app.keepOpen(), true);
  assert.deepEqual(app.methods, ['device', 'measure', 'measure']);
  assert.deepEqual(app.wire, ['{"device":{"profile":"fixture device"}}', measurement(0), measurement(1)]);
  app.setTaskStatus({terminal: true, state: 'succeeded', retainedReport: app.report});
  const retention = app.event({type: 'retaining', controls: []});
  assert.match(app.status(), /Physics finished\. Retaining the report/);
  assert.equal(app.keepOpen(), false);
  await retention;
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(app.status(), 'Simulation complete. Report retained.');
  assert.match(app.nodes('execution-report').href, new RegExp(app.report + '$'));
});

test('pagehide leaves a retained stopped panel and its links available on return', async t => {
  const app = await advancingExecutor(t);
  const recording = '00000000-0000-0000-0000-000000000003';
  app.setTaskStatus({terminal: true, state: 'succeeded', retainedReport: app.report, poseRecording: recording});
  await app.event({type: 'retaining', controls: []});
  await new Promise(resolve => setImmediate(resolve));
  const reads = app.statusReads();
  const replay = app.nodes('execution-replay-3d');
  assert.equal(replay.hidden, false);
  assert.equal(app.nodes('.scene').hidden, false);
  app.pagehide();
  assert.equal(app.socket().readyState, 3);
  assert.equal(app.startupCancellations(), 0);
  assert.equal(app.nodes('.scene').hidden, false);
  assert.equal(replay.hidden, false);
  assert.match(replay.href, /[?]tick=0$/);
  assert.equal(app.statusReads(), reads);
  app.frames.shift()();
  assert.equal(app.frames.length, 1);
});

test('a failed bundle load clears the keep-open instruction and reports the loading phase', async t => {
  const app = executorPage(t);
  let shownDuringLoad;
  await openExecution(app.run, async () => {
    shownDuringLoad = app.keepOpen();
    throw Error('private loader detail');
  });
  assert.equal(shownDuringLoad, true);
  assert.equal(app.keepOpen(), false);
  assert.equal(app.socket(), undefined);
  assert.match(app.status(), /The simulation WebAssembly could not load/);
  assert.doesNotMatch(app.status(), /private/);
});

test('a lost device closes once and reopens the authorized failure report link', async t => {
  const app = executorPage(t);
  await openExecution(app.run, async () => app.device);
  app.socket().onopen();
  const world = app.event({type: 'open', run: app.run, vehicles: []});
  assert.deepEqual(app.worldInputs, [[app.run, {vehicles: []}]]);
  app.setRenderFailure('device-lost');
  app.setTaskStatus({terminal: true, state: 'failed', retainedReport: app.report,
    browserFailure: {phase: 'initialMeasurement', code: 'deviceLost', expectedTick: 0}});
  app.frames.shift()();
  assert.equal(app.keepOpen(), false);
  assert.equal(app.nodes('.scene').hidden, true);
  app.finishWorld(measurement(0));
  await world;
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(app.methods, ['device', 'deviceLost']);
  assert.equal(app.wire[1], '{"deviceLost":{}}');
  assert.match(app.status(), /Initial physics measurement at tick 0 lost the WebGPU device/);
  assert.match(app.nodes('execution-report').href, new RegExp(app.report + '$'));
});

test('an incompatible stepped fork reports its retained refusal without opening a world', async t => {
  const app = executorPage(t);
  await openExecution(app.run, async () => app.device);
  assert.equal(app.nodes('.scene').hidden, false);
  app.socket().onopen();
  app.setTaskStatus({terminal: true, state: 'failed', retainedReport: app.report,
    forkFailure: 'incompatibleContinuation'});
  app.socket().close();
  assert.equal(app.nodes('.scene').hidden, true);
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(app.methods, ['device']);
  assert.equal(app.keepOpen(), false);
  assert.equal(app.nodes('.scene').hidden, true);
  assert.equal(app.nodes('execution-task').textContent, 'Open Task');
  assert.equal(app.nodes('execution-report').hidden, false);
  assert.equal(app.nodes('execution-replay-3d').hidden, true);
  assert.equal(app.nodes('execution-replay-earth').hidden, true);
  assert.match(app.status(), /parent run’s simulator build and GPU profile/);
  assert.match(app.status(), /Open the retained report for details/);
  assert.match(app.nodes('execution-report').href, new RegExp(app.report + '$'));
  assert.equal(app.nodes('tick').textContent, '');
});

test('a closed connection clears the instruction before reading the retained step failure', async t => {
  const app = executorPage(t);
  await openExecution(app.run, async () => app.device);
  app.socket().onopen();
  const world = app.event({type: 'open', run: app.run, vehicles: []});
  app.finishWorld(measurement(0));
  await world;
  await new Promise(resolve => setImmediate(resolve));

  app.setTaskStatus({terminal: true, state: 'failed', retainedReport: app.report,
    browserFailure: {phase: 'stepMeasurement', code: 'disconnected', expectedTick: 172}});
  app.socket().close();
  assert.equal(app.keepOpen(), false);
  assert.match(app.status(), /connection closed/);
  await new Promise(resolve => setImmediate(resolve));
  assert.equal(app.status(), 'Physics step at tick 172 lost its connection.');
  assert.equal(app.nodes('.scene').hidden, false);
  assert.match(app.nodes('execution-report').href, new RegExp(app.report + '$'));
});

async function advancingExecutor(t) {
  const app = executorPage(t);
  await openExecution(app.run, async () => app.device);
  app.socket().onopen();
  const open = app.event({type: 'open', run: app.run, vehicles: []});
  app.finishWorld(measurement(0));
  await open;
  return app;
}

const stepMessage = tick => ({type: 'step', tick, controls: [
  {entity: 'rover-east', destinationXzM: [8.25, -1.5], observedTick: null},
]});

test('the browser drains twelve outstanding WebSocket steps through one Wasm call at a time', async t => {
  const app = await advancingExecutor(t);
  const draining = app.event(stepMessage(1));
  for (let tick = 2; tick <= 12; tick++) app.event(stepMessage(tick));
  assert.deepEqual(app.steps, [[1, stepMessage(1).controls]]);
  for (let tick = 1; tick <= 12; tick++) {
    assert.equal(app.steps.length, tick);
    assert.deepEqual(app.steps.at(-1), [tick, stepMessage(tick).controls]);
    assert.equal(app.wire.length, tick + 1);
    app.finishStep(measurement(tick));
    await new Promise(resolve => setImmediate(resolve));
  }
  await draining;
  assert.deepEqual(app.wire.slice(1), Array.from({length: 13}, (_, tick) => measurement(tick)));
});

for (const [label, reject] of [
  ['overflow', app => { for (let tick = 2; tick <= 13; tick++) app.event(stepMessage(tick)); }],
  ['stale tick', app => app.event(stepMessage(1))],
  ['skipped tick', app => app.event(stepMessage(3))],
  ['malformed controls', app => app.event({type: 'step', tick: 2, controls: null})],
  ['invalid JSON', app => app.socket().onmessage({data: '{'})],
]) {
  test('the browser discards queued physics on ' + label, async t => {
    const app = await advancingExecutor(t);
    const draining = app.event(stepMessage(1));
    reject(app);
    assert.equal(app.keepOpen(), false);
    assert.equal(app.socket().readyState, 3);
    app.finishStep(measurement(1));
    await draining;
    assert.deepEqual(app.methods, ['device', 'measure', 'executionFailed']);
    assert.deepEqual(app.steps.map(([tick]) => tick), [1]);
  });
}

for (const ending of ['close', 'device loss', 'retention']) {
  test('the browser does not run buffered steps after ' + ending, async t => {
    const app = await advancingExecutor(t);
    const draining = app.event(stepMessage(1));
    app.event(stepMessage(2));
    app.event(stepMessage(3));
    if (ending === 'close') app.socket().close();
    if (ending === 'device loss') {
      app.setRenderFailure('device-lost');
      app.frames.shift()();
    }
    if (ending === 'retention') {
      app.event({type: 'retaining', controls: stepMessage(1).controls});
      assert.deepEqual(app.finishes, []);
      assert.match(app.status(), /Retaining the report/);
      app.socket().close();
    }
    assert.equal(app.keepOpen(), false);
    app.finishStep(measurement(1));
    await draining;
    assert.deepEqual(app.methods, ['device', 'measure', ...(ending === 'device loss' ? ['deviceLost'] : [])]);
    assert.deepEqual(app.steps.map(([tick]) => tick), [1]);
    assert.deepEqual(app.finishes, ending === 'retention' ? [stepMessage(1).controls] : []);
  });
}

test('a failure while closing the Wasm world uses the existing execution failure signal', async t => {
  const app = await advancingExecutor(t);
  app.device.executor_finish = () => { throw Error('private Wasm detail'); };
  await app.event({type: 'retaining', controls: []});
  assert.deepEqual(app.methods, ['device', 'measure', 'executionFailed']);
  assert.equal(app.keepOpen(), false);
  assert.match(app.status(), /could not complete this physics step/);
});

for (const [label, recording, geographic, expected] of [
  ['geographic recording', '00000000-0000-0000-0000-000000000003', true, [true,true]],
  ['local recording', '00000000-0000-0000-0000-000000000003', false, [true,false]],
  ['refused recording', null, true, [false,false]],
  ['invalid recording value', ['00000000-0000-0000-0000-000000000003'], true, [false,false]],
]) {
  test('reopening a stopped executor offers only its authorized replay actions: '+label, async t => {
    const app = executorPage(t);
    app.setTaskStatus({terminal:true,state:'succeeded',retainedReport:app.report,
      poseRecording:recording,recordingGeographic:geographic});
    await openExecution(app.run, async () => assert.fail('a terminal Task cannot load another world'));
    assert.equal(app.socket(), undefined);
    assert.equal(app.statusReads(), 1);
    assert.equal(app.nodes('execution-task').textContent, 'Open Task');
    assert.equal(app.nodes('execution-report').hidden, false);
    const local=app.nodes('execution-replay-3d'),earth=app.nodes('execution-replay-earth');
    assert.deepEqual([!local.hidden,!earth.hidden],expected);
    if(expected[0])assert.equal(local.href,`https://sim.example/review/${app.report}/3d?tick=0`);
    if(expected[1])assert.equal(earth.href,`https://hub.example/apps/earth/globe?recording=${recording}&tick=0`);
  });
}

test('the executor withholds replay when no current retained report is readable', async t => {
  const app = executorPage(t);
  app.setTaskStatus({terminal:true,state:'failed',poseRecording:'00000000-0000-0000-0000-000000000003',
    recordingGeographic:true});
  await openExecution(app.run, async () => assert.fail('a terminal Task cannot load another world'));
  assert.equal(app.nodes('execution-report').hidden, true);
  assert.equal(app.nodes('execution-replay-3d').hidden, true);
  assert.equal(app.nodes('execution-replay-earth').hidden, true);
  assert.match(app.status(), /No readable retained report is available/);
});

test('a late executor status read cannot replace the newer retained admission result', async t => {
  const app = executorPage(t);
  await openExecution(app.run, async () => app.device);
  app.socket().onopen();
  app.setTaskStatus({terminal:true,state:'succeeded',retainedReport:app.report,
    poseRecording:'00000000-0000-0000-0000-000000000003',recordingGeographic:true});
  const release=app.delayStatusRead(3);
  const world=app.event({type:'open',run:app.run,vehicles:[]});
  app.finishWorld(measurement(0));
  await world;
  assert.equal(app.statusReads(), 3);
  assert.equal(app.nodes('execution-replay-3d').hidden,true);
  app.setTaskStatus({terminal:true,state:'succeeded',retainedReport:app.report,poseRecording:null});
  await app.event({type:'retaining',controls:[]});
  await new Promise(resolve=>setImmediate(resolve));
  assert.equal(app.statusReads(), 4);
  assert.equal(app.nodes('execution-task').textContent,'Open Task');
  assert.equal(app.nodes('execution-report').hidden,false);
  release();
  await new Promise(resolve=>setImmediate(resolve));
  assert.equal(app.nodes('execution-replay-3d').hidden,true);
  assert.equal(app.nodes('execution-replay-earth').hidden,true);
});
