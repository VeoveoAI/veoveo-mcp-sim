import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';

const script = await readFile(new URL('../crates/veoveo-mcp-sim/assets/nexus-replay.js', import.meta.url));
const { liveAdmissionRefused, liveRequest, prepareReplay, recordingRequest, selectedTick, waitForReplayFrame } = await import(`data:text/javascript;base64,${script.toString('base64')}`);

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
