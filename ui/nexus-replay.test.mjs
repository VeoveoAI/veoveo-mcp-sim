import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';

const script = await readFile(new URL('../crates/veoveo-mcp-sim/assets/nexus-replay.js', import.meta.url));
const { composeCollider, sceneAt, selectedTick } = await import(`data:text/javascript;base64,${script.toString('base64')}`);
const pose = (entity, translationM, rotationXyzw = [0, 0, 0, 1]) => ({ entity, translationM, rotationXyzw });
const quarterTurn = [0, Math.SQRT1_2, 0, Math.SQRT1_2];
const frame = (tick, x) => ({ tick, poses: [pose('rover', [x, .3, 0], quarterTurn), pose('cart', [x, .6, 1])],
  partPoses: [pose('wheel', [x, .3, 1], quarterTurn)] });
const data = {
  vehicles: [
    { entity: 'rover', startXzM: [0, 0], destinationXzM: [2, 0], halfExtentsM: [.4, .3, .2] },
    { entity: 'cart', startXzM: [0, 1], destinationXzM: [2, 1], parts: [
      { geometry: { cylinder: { radiusM: .25, halfLengthM: .08 } }, colliderPose: pose('', [0, 0, .2]) },
    ] },
  ],
  frames: [frame(0, 0), frame(1, 1), frame(2, 2)],
  deliveries: [{ entity: 'rover', tick: 2 }],
  reroutes: [{ entity: 'cart', destinationXzM: [3, 1], effectiveTick: 1 }],
};

test('exact unsigned starting tick refuses missing, repeated and rounded samples', () => {
  assert.equal(selectedTick(new URLSearchParams(), 2), 0);
  assert.equal(selectedTick(new URLSearchParams('tick=0'), 2), 0);
  assert.equal(selectedTick(new URLSearchParams('tick=2'), 2), 2);
  for (const query of ['tick=', 'tick=3', 'tick=1.2', 'tick=1&tick=0', 'tick=-0', 'tick=0001']) {
    assert.throws(() => selectedTick(new URLSearchParams(query), 2));
  }
});

test('visible geometry, orientation, route and delivery come from the selected recorded frame', () => {
  const [rover, cart] = sceneAt(data, 1);
  assert.deepEqual(rover.parts[0].position, [1, .3, 0]);
  assert.ok(rover.parts[0].rotation.every((value, index) => Math.abs(value - quarterTurn[index]) < 1e-6));
  assert.equal(rover.deliveredAt, null);
  assert.equal(sceneAt(data, 2)[0].deliveredAt, 2);
  assert.deepEqual(cart.destination, [3, 1]);
  assert.deepEqual(sceneAt(data, 0)[1].destination, [2, 1]);
  assert.equal(cart.parts[0].shape, 'cylinder');
  assert.deepEqual(cart.parts[0].dimensions, [.25, .08, .25]);
  assert.ok(Math.abs(cart.parts[0].position[0] - 1.2) < 1e-6);
  assert.ok(Math.abs(cart.parts[0].position[2] - 1) < 1e-6);
  assert.throws(() => sceneAt(data, 3));
});

test('link and collider quaternions compose in that order', () => {
  const result = composeCollider(pose('', [2, 0, 0], quarterTurn), pose('', [1, 0, 0], quarterTurn));
  assert.ok(Math.abs(result.position[2] + 1) < 1e-6);
  assert.ok(Math.abs(result.rotation[1] - 1) < 1e-6);
  assert.ok(Math.abs(result.rotation[3]) < 1e-6);
});
