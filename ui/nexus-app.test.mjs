import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import vm from 'node:vm';

const html = fs.readFileSync(new URL('../crates/veoveo-mcp-sim/assets/runs.html', import.meta.url), 'utf8');
const logic = html.split('/* nexus-navigation:start */')[1].split('/* nexus-navigation:end */')[0];
const renderer = 'function renderNexus(value)' + html.split('function renderNexus(value)')[1].split('\nfunction render(){')[0];
const recording = '01234567-89ab-cdef-0123-456789abcdef';
const report = '01234567-89ab-cdef-0123-456789abcdee';
const dashboard = () => ({
  children: [], append(...children) { this.children.push(...children); },
  replaceChildren(...children) { this.children = children; },
});
const node = (tag, text) => ({ tag, text, setAttribute() {}, ...dashboard() });
const timeline = {
  activeHistory: null,
  nexusFamily: () => node('section'),
  historyFor: () => ({ status: node('p'), element: node('div') }),
  updateNexusTimeline() {},
};
const facts = { status: 'completed', lastTick: 551, deliveries: [
  { entity: 'rover', tick: 299 }, { entity: 'cart', tick: 551 },
] };
const run = { report, document: { backend: 'nexus', physical: { mission: facts } } };

test('project action uses the exact server pin and segment encoding, and manual URL uses the same admission shape', () => {
  const app = vm.createContext({ URL, URLSearchParams });
  vm.runInContext(logic, app);
  const pin = { repository: 'ab'.repeat(16), revision: 'cd'.repeat(32), scenario: 'scenarios/a b/é.rhai' };
  assert.equal(app.pinnedScenarioUrl('https://hub.example', pin),
    `https://hub.example/lore/repositories/${pin.repository}/files/@${pin.revision}/scenarios/a%20b/%C3%A9.rhai`);
  assert.equal(app.pinnedScenarioUrl('https://hub.example', { ...pin, revision: 'main' }), null);
  assert.equal(app.pinnedScenarioUrl('https://hub.example', { ...pin, scenario: 'scenarios/../secret.rhai' }), null);
  assert.equal(app.pinnedScenarioUrl('', pin), null);
  for (const rejected of ['https://a:b@host.test/source', 'https://host.test/source#bad', '//host.test/source', 'file:///script']) {
    assert.equal(app.scenarioUrl(rejected), null);
  }
  assert.equal(app.scenarioUrl('http://host.test/source.rhai?x=1'), 'http://host.test/source.rhai?x=1');
  assert.match(html, /button.onclick=\(\)=>prefillNexus\(url,true\)/);
  assert.match(html, /const input=\{scenarioUrl:url\}/);
  assert.match(html, /scenarioUrl==='string'.*prefillNexus\(args.scenarioUrl\);return/);
});

test('a live link comes only from a working Task’s authoritative observation URI', () => {
  const app = vm.createContext({ URL, URLSearchParams });
  vm.runInContext(logic, app);
  const meta = { 'ai.veoveo/sim-live': { uri: `sim://runs/${recording}/observations` } };
  assert.equal(app.nexusLiveLink({ status: 'working', _meta: meta }), `/apps/earth/globe?run=${recording}`);
  assert.equal(app.nexusLiveLink({ status: 'completed', _meta: meta }), null);
  assert.equal(app.nexusLiveLink({ status: 'working', taskId: recording }), null);
});

test('report without authorized pose recording still displays measured delivery ticks', () => {
  const root = dashboard();
  const app = vm.createContext({ URL, URLSearchParams, node, ...timeline, fullReview: false, $: () => root,
    human: text => text, link: node, runsWorkspaceUrl: id => `/report/${id}` });
  vm.runInContext(logic + renderer, app);
  const hidden = { ...run, document: { ...run.document, outputs: { recording: { artifact: recording } } } };
  app.renderNexus(hidden);
  assert.equal(app.nexusRecordingLink(hidden, 'artifact'), null);
  assert.equal(root.children.flatMap(item => item.children).some(item =>
    ['Replay in Earth', 'Open pose recording'].includes(item.text)), false);
  const deliveries = root.children.find(item => item.tag === 'ul');
  assert.deepEqual(deliveries.children.map(item => item.text), ['rover delivered at tick 299', 'cart delivered at tick 551']);
});

test('replay checks inspect_run again and only opens its same selected current poseRecording', async () => {
  const root = dashboard(), calls = [];
  const visible = { ...run, poseRecording: recording };
  let current = run;
  const app = vm.createContext({ URL, URLSearchParams, node, ...timeline, fullReview: false, $: () => root,
    human: text => text, link: node, runsWorkspaceUrl: id => `/report/${id}`, openGeneration: 1,
    selected: visible, render: () => app.renderNexus(app.selected),
    tool: async (...args) => { calls.push(args); return current; },
    request: async (...args) => calls.push(args),
  });
  vm.runInContext(logic + renderer, app);
  const action = label => root.children.find(item => item.tag === 'div' && item.children.some(child => child.text === label))
    ?.children.find(item => item.text === label);
  app.renderNexus(visible);
  await action('Replay in Earth').onclick();
  assert.deepEqual(JSON.parse(JSON.stringify(calls)), [['inspect_run', { report }]]);
  assert.equal(action('Replay in Earth'), undefined);
  assert.equal(action('Open pose recording'), undefined);
  current = visible;
  app.renderNexus(visible);
  await action('Replay in Earth').onclick();
  assert.deepEqual(JSON.parse(JSON.stringify(calls.at(-1))), ['ui/open-link', { url: `/apps/earth/globe?recording=${recording}` }]);
  await action('Open pose recording').onclick();
  assert.deepEqual(JSON.parse(JSON.stringify(calls.slice(-2))), [
    ['inspect_run', { report }], ['ui/open-link', { url: `/view/artifact/${recording}/` }],
  ]);
});
