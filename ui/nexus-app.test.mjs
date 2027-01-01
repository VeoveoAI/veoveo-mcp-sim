import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import vm from 'node:vm';

const html = fs.readFileSync(new URL('../crates/veoveo-mcp-sim/assets/runs.html', import.meta.url), 'utf8');
const logic = html.split('/* nexus-navigation:start */')[1].split('/* nexus-navigation:end */')[0]
  + html.split('/* app-entry:start */')[1].split('function sameSource(')[0];
const rendererStart = html.indexOf('function renderNexus(');
const rendererEnd = html.indexOf('\nfunction render(){', rendererStart);
const closeMovesStart = html.indexOf('\nfunction closeForkMoves(history){', rendererEnd);
const closeMovesEnd = html.indexOf('\nasync function inspectForkMoves(', closeMovesStart);
assert.ok(rendererStart >= 0 && rendererEnd > rendererStart && closeMovesStart > rendererEnd && closeMovesEnd > closeMovesStart,
  'Runs renderer and move cleanup source boundaries must be present in order');
const measured = html.split('/* measured-timeline:start */')[1].split('/* measured-timeline:end */')[0];
const renderer = measured + html.slice(rendererStart, rendererEnd) + html.slice(closeMovesStart, closeMovesEnd);
const family = html.split('/* derived-runs:start */')[1].split('/* derived-runs:end */')[0];
const nativePoint = 'function nativePointId(value)' + html.split('function nativePointId(value)')[1].split('\nfunction runResultSelection(')[0];
const nativeRead = html.split('/* interactive-timeline:start */')[1].split('\nfunction updateNexusTick(')[0];
const recording = '01234567-89ab-cdef-0123-456789abcdef';
const report = '01234567-89ab-cdef-0123-456789abcdee';
const dashboard = () => ({
  children: [], append(...children) { this.children.push(...children); },
  replaceChildren(...children) { this.children = children; },
});
const node = (tag, text) => ({ tag, text, dataset: {}, attributes: {}, setAttribute(name, value) { this.attributes[name] = value; }, ...dashboard() });
const descendants = root => root.children.flatMap(child=>[child,...descendants(child)]);
const dashboardSelector = root => {const controls=new Map();return id=>{if(id==='inspection')return root;if(!controls.has(id))controls.set(id,node('section'));return controls.get(id);};};
const timeline = {
  activeHistory: null,
  controlsActive:false, nexusCanRunInBrowser:false, nexusCanRun:false,
  closed: false,
  hostAppLocation: false,
  requestedProjects: false,
  nexusFamily: () => node('section'),
  historyFor: () => ({ status: node('p'), element: node('div') }),
  updateNexusTimeline() {},
};
const facts = { status: 'completed', lastTick: 551, observations: [
  { entity: 'rover', tick: 299 }, { entity: 'cart', tick: 551 },
] };
const run = { report, document: { backend: 'nexus', physical: { mission: facts } } };

test('a typed incompatible fork shows the parent rerun path without a child Timeline', () => {
  const root = dashboard();
  const app = vm.createContext({
    URL, URLSearchParams, node, ...timeline, fullReview: false, nexusCanRun: false, $: dashboardSelector(root),
    human: value => value,
    link: (text, href) => ({ ...node('button', text), href }),
    runsWorkspaceUrl: (id, point) => `/report/${id}?point=${point ?? ''}`,
  });
  vm.runInContext(logic + renderer, app);
  const refusal = {
    report,
    document: {
      backend: 'nexus', execution: 'background', physical: null,
      forkFailure: 'incompatibleContinuation', parentReport: { artifact: recording },
    },
  };
  app.renderNexus(refusal);
  assert.ok(root.children.some(item => item.text === 'Fork refused'));
  assert.ok(root.children.some(item => item.text === 'This fork needs the parent run’s simulator build and GPU profile.'));
  assert.equal(descendants(root).find(item => item.text === 'Open parent run')?.href, `/report/${recording}?point=`);
  assert.ok(!root.children.some(item => ['Outcome unavailable', 'Timeline', 'Compare with parent'].includes(item.text)));
  assert.equal(app.nexusForkFailure({ message: 'peer-provided diagnostics' }), null);
});

test('project action uses the exact server pin and segment encoding, and manual URL uses the same admission shape', () => {
  const app = vm.createContext({ URL, URLSearchParams });
  vm.runInContext(logic, app);
  const pin = { repository: 'ab'.repeat(16), revision: 'cd'.repeat(32), scenario: 'scenarios/a b/é.rhai' };
  assert.equal(app.pinnedScenarioUrl('https://hub.example', pin),
    `https://hub.example/lore/repositories/${pin.repository}/files/@${pin.revision}/scenarios/a%20b/%C3%A9.rhai`);
  assert.equal(app.pinnedScenarioUrl('https://hub.example', { ...pin, revision: 'main' }), null);
  for (const scenario of ['flight.rhai', 'lab 1/α#3.rhai', 'demo/one/path?%.rhai']) {
    const actual = new URL(app.pinnedScenarioUrl('https://hub.example', { ...pin, scenario }));
    assert.equal(decodeURIComponent(actual.pathname), '/lore/repositories/'+pin.repository+'/files/@'+pin.revision+'/'+scenario);
    assert.equal(actual.search + actual.hash, '');
  }
  for (const scenario of ['a/../secret.rhai', 'a//x.rhai', 'a/./x.rhai', 'a\\x.rhai', '/bad.rhai', 'x\n.rhai', 'file.json', null]) {
    assert.equal(app.pinnedScenarioUrl('https://hub.example', { ...pin, scenario }), null);
  }
  assert.equal(app.pinnedScenarioUrl('', pin), null);
  for (const rejected of ['https://a:b@host.test/source', 'https://host.test/source#bad', '//host.test/source', 'file:///script']) {
    assert.equal(app.scenarioUrl(rejected), null);
  }
  assert.equal(app.scenarioUrl('http://host.test/source.rhai?x=1'), 'http://host.test/source.rhai?x=1');
  assert.match(html, /const input=\{scenarioUrl:url\}/);
});

test('a live Earth link requires geographic metadata and the same authoritative run URI', () => {
  const app = vm.createContext({ URL, URLSearchParams });
  vm.runInContext(logic, app);
  const meta = { run: recording, uri: `sim://runs/${recording}/observations`, geographic: true };
  assert.equal(app.nexusLiveLink(meta), `/apps/earth/globe?run=${recording}`);
  for (const changed of [
    { geographic: false }, { geographic: undefined }, { geographic: 'true' },
    { uri: undefined }, { uri: `sim://runs/${report}/observations` }, { run: report },
  ]) assert.equal(app.nexusLiveLink({ ...meta, ...changed }), null);
  assert.equal(app.nexusLiveLink(null), null);
});

test('browser execution opens only the admitted Task on this Sim App origin', () => {
  const origin = 'https://sim.apps.example';
  const app = vm.createContext({ URL, URLSearchParams, nexusAppOrigin: origin });
  vm.runInContext(logic, app);
  const meta = { run: recording, execution: 'browser', executorUri: origin + '/execute/' + recording };
  assert.equal(app.nexusExecutorLink(meta), meta.executorUri);
  for (const changed of [
    { execution: 'background' }, { run: report },
    { executorUri: meta.executorUri.replace(origin, 'https://other.apps.example') },
    { executorUri: meta.executorUri + '?run=' + report },
  ]) assert.equal(app.nexusExecutorLink({ ...meta, ...changed }), null);
});

test('a read-authorized observer stays separate from both execution locations and detects stepped-fork placement', () => {
  const origin = 'https://sim.apps.example';
  const app = vm.createContext({ URL, URLSearchParams, nexusAppOrigin: origin });
  vm.runInContext(logic, app);
  for (const execution of ['browser', 'background']) {
    const meta = { run: recording, uri: `sim://runs/${recording}/observations`, execution };
    assert.equal(app.nexusObserverLink(meta), `${origin}/live/${recording}/3d`);
    assert.equal(app.nexusObserverLink({ ...meta, run: report }), null);
    assert.equal(app.nexusObserverLink({ ...meta, uri: meta.uri + '#other' }), null);
  }
  assert.equal(app.nexusForkPlacement(0, 'browser', 'background'), '');
  assert.equal(app.nexusForkPlacement(309, 'browser', 'browser'), '');
  assert.match(app.nexusForkPlacement(309, 'background', 'browser'), /Choose In this browser.*Run again/);
  assert.match(app.nexusForkPlacement(309, 'browser', undefined), /Choose On the server in background/);
});

test('report without authorized pose recording still displays measured delivery ticks', () => {
  const root = dashboard();
  const app = vm.createContext({ URL, URLSearchParams, node, ...timeline, fullReview: false, $: dashboardSelector(root),
    human: text => text, link: node, runsWorkspaceUrl: id => `/report/${id}` });
  vm.runInContext(logic + renderer, app);
  const hidden = { ...run, document: { ...run.document, outputs: { recording: { artifact: recording } } } };
  app.renderNexus(hidden);
  assert.equal(app.nexusRecordingLink(hidden, 'artifact'), null);
  assert.equal(descendants(root).some(item =>
    ['Replay in 3D', 'Replay in Earth', 'Open pose recording'].includes(item.text)), false);
  assert.ok(descendants(root).some(value=>value.tag==='strong'&&value.text==='551'));
  assert.ok(descendants(root).some(value=>value.tag==='strong'&&value.text==='2'));
  assert.ok(descendants(root).some(item=>String(item.text).includes('measured history is unavailable')));
});

test('a local or unknown recording keeps Sim and Artifact actions, without an Earth destination', () => {
  const root = dashboard();
  const app = vm.createContext({ URL, URLSearchParams, node, ...timeline, fullReview: false, $: dashboardSelector(root),
    human: text => text, link: node, runsWorkspaceUrl: id => `/report/${id}` });
  vm.runInContext(logic + renderer, app);
  const read = { ...run, poseRecording: recording, reviewUri: `https://sim.apps.example/review/${report}/3d` };
  for (const geographic of [false, undefined, 'true']) {
    const local = { ...read, recordingGeographic: geographic };
    assert.equal(app.nexusRecordingLink(local), null, 'the default Earth target also requires explicit eligibility');
    app.renderNexus(local);
    const groups = descendants(root).filter(item => item.attributes?.['aria-label'] === 'Recording actions');
    assert.equal(groups.length, 1);
    assert.deepEqual(groups[0].children.filter(item => item.tag === 'button').map(item => item.text), ['Replay in 3D', 'Open pose recording']);
    assert.ok(descendants(root).some(item => item.text === 'Selected native point'));
  }
  app.fullReview = true;
  app.renderNexus(read);
  assert.ok(descendants(root).some(item => item.text === 'Selected native point'));
  assert.equal(descendants(root).some(item => item.text === 'Replay in Earth'), false);
});

test('replay checks inspect_run again and only opens its same selected current poseRecording', async () => {
  const root = dashboard(), calls = [];
  const visible = { ...run, poseRecording: recording, recordingGeographic: true,
    reviewUri: `https://sim.apps.example/review/${report}/3d` };
  let current = run;
  const app = vm.createContext({ URL, URLSearchParams, node, ...timeline, fullReview: false, $: dashboardSelector(root),
    human: text => text, link: node, runsWorkspaceUrl: id => `/report/${id}`, openGeneration: 1,
    selected: visible, render: () => app.renderNexus(app.selected),
    tool: async (...args) => { calls.push(args); return current; },
    request: async (...args) => calls.push(args),
  });
  vm.runInContext(logic + renderer, app);
  const action = label => descendants(root).find(item => item.tag==='button'&&item.text===label);
  app.renderNexus(visible);
  await action('Replay in Earth').onclick();
  assert.deepEqual(JSON.parse(JSON.stringify(calls)), [['inspect_run', { report }]]);
  assert.equal(action('Replay in Earth'), undefined);
  assert.equal(action('Open pose recording'), undefined);
  current = { ...visible, recordingGeographic: false };
  app.renderNexus(visible);
  const requests = calls.length;
  await action('Replay in Earth').onclick();
  assert.deepEqual(JSON.parse(JSON.stringify(calls.slice(requests))), [['inspect_run', { report }]]);
  assert.equal(action('Replay in Earth'), undefined);
  assert.ok(action('Open pose recording'));
  assert.ok(action('Replay in 3D'));
  current = visible;
  app.renderNexus(visible);
  await action('Replay in Earth').onclick();
  assert.deepEqual(JSON.parse(JSON.stringify(calls.at(-1))), ['ui/open-link', { url: `/apps/earth/globe?recording=${recording}` }]);
  await action('Open pose recording').onclick();
  assert.deepEqual(JSON.parse(JSON.stringify(calls.slice(-2))), [
    ['inspect_run', { report }], ['ui/open-link', { url: `/view/artifact/${recording}/` }],
  ]);
});

test('primary 3D replay uses the current bound App-origin link and actual native tick including zero', async () => {
  const root = dashboard(), opened = [], reads = [];
  const reviewUri = `https://sim.apps.example/review/${report}/3d`;
  const point = `run-${'ab'.repeat(16)}:1`, initial = `run-${'ab'.repeat(16)}:0`;
  const visible = { ...run, poseRecording: recording, reviewUri };
  const history = { report, query: 1, nexusSelectedPoint: initial,
    data: { ancestors: [initial, point], nexusObservations: [{ point, tick: 309 }] } };
  let finish, current = visible;
  const app = vm.createContext({ URL, URLSearchParams, ...timeline, activeHistory: history, fullReview: false,
    $: dashboardSelector(root), human: text => text, link: node, runsWorkspaceUrl: id => `/report/${id}`,
    node: (tag, text, style) => ({ ...node(tag, text), style }), selected: visible, openGeneration: 1,
    render: () => app.renderNexus(app.selected), request: async (method, args) => {
      assert.equal(method, 'ui/open-link', 'hosts without the location capability only get the original link');
      opened.push(args.url);
    },
    tool: (...args) => { reads.push(args); return new Promise(resolve => { finish = () => resolve(current); }); },
  });
  vm.runInContext(logic + renderer, app);
  const action = () => descendants(root).find(child => child.text === 'Replay in 3D');
  app.renderNexus(visible);
  assert.equal(action().style, 'primary');
  let click = action().onclick(); finish(); await click;
  assert.deepEqual(opened, [`${reviewUri}?tick=0`]);
  history.nexusSelectedPoint = point;
  click = action().onclick(); finish(); await click;
  assert.equal(opened.at(-1), `${reviewUri}?tick=309`);
  click = action().onclick(); history.nexusSelectedPoint = initial; finish(); await click;
  assert.equal(opened.length, 2);
  history.nexusPending = true;
  await action().onclick();
  assert.equal(reads.length, 3);
  history.nexusPending = false; current = { ...visible, reviewUri: `${reviewUri}?alternate=1` };
  click = action().onclick(); finish(); await click;
  assert.equal(opened.length, 2);
  assert.equal(app.nexusRecordingLink({ ...visible, reviewUri: reviewUri.replace(report, recording) }, '3d', 309), null);
  assert.equal(app.nexusRecordingLink({ ...visible, reviewUri: reviewUri.replace('https://', 'http://') }, '3d', 309), null);
});

test('replay does not open after its selected point changes while the host is replacing the address', async () => {
  const root = dashboard(), requests = [], errors = [];
  const point = `run-${'ab'.repeat(16)}:1`, initial = `run-${'ab'.repeat(16)}:0`;
  const visible = { ...run, poseRecording: recording, recordingGeographic: true, reviewUri: `https://sim.apps.example/review/${report}/3d` };
  const history = { report, query: 1, nexusSelectedPoint: point,
    data: { ancestors: [initial, point], nexusObservations: [{ point, tick: 309 }] } };
  let finishReplace;
  const app = vm.createContext({ URL, URLSearchParams, node, ...timeline, activeHistory: history,
    hostAppLocation: true, fullReview: false, $: dashboardSelector(root), human: text => text, link: node,
    error: failure => errors.push(failure.message), selected: visible, openGeneration: 1,
    tool: async () => visible, request: async (method, args) => {
      requests.push([method, JSON.parse(JSON.stringify(args))]);
      if (method === 'ai.veoveo/app-location') return new Promise((resolve, reject) => { finishReplace = { resolve, reject }; });
    },
  });
  vm.runInContext(logic + nativePoint + renderer, app);
  app.renderNexus(visible);
  const action = descendants(root).find(child => child.text === 'Replay in Earth');
  let click = action.onclick();
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(requests, [['ai.veoveo/app-location', { action: 'replace', arguments: {view: 'runs', report, point, compareTick: ''} }]]);
  history.nexusSelectedPoint = initial;
  finishReplace.resolve({});
  await click;
  assert.equal(requests.length, 1);
  assert.deepEqual(errors, []);

  click = action.onclick();
  await new Promise(resolve => setImmediate(resolve));
  finishReplace.reject(Error('The App address could not be changed.'));
  await click;
  assert.equal(requests.length, 2);
  assert.deepEqual(errors, ['The App address could not be changed.']);
});

test('same-title retained reruns and forks have distinct actions, and only a current fork can select its parent point', async () => {
  const panel = node('section'), focused = [], opened = [];
  const point = 'run-' + '12'.repeat(16) + ':1';
  const rerun = { report: 'rerun', scenario: 'Nexus delivery', outcome: 'completed', nexusRelation: { kind: 'rerun' } };
  const fork = { ...rerun, report: 'fork', nexusRelation: { kind: 'fork', parentPoint: point, parentTick: 309 } };
  const unknown = { ...fork, report: 'unknown', nexusRelation: { ...fork.nexusRelation, parentPoint: 'invalid' } };
  const state = { report, nexus: true, element: panel, items: new Map([[rerun.report, rerun], [fork.report, fork], [unknown.report, unknown]]) };
  const history = { report, element: node('div') };
  const app = vm.createContext({ node, derivedState: state, activeHistory: history, selected: run,
    rowTitle: item => item.scenario, when: () => 'same date', selectListedReport: item => opened.push(item.report),
    loadHistory: async (value, element, wanted) => focused.push([value.report, element.report, wanted]) });
  vm.runInContext(logic + nativePoint + family, app);
  app.drawDerivedRuns(state);
  const buttons = panel.children.filter(item => item.tag === 'button');
  assert.match(buttons[0].text, /^Rerun · Nexus delivery/);
  assert.match(buttons[1].text, /^Fork · parent tick 309 · Nexus delivery/);
  assert.equal(buttons[2].text, 'Select parent point');
  assert.match(buttons[3].text, /^Relation unavailable · Nexus delivery/);
  await buttons[2].onclick();
  assert.deepEqual(focused, [[report, report, point]]);
  buttons[0].onclick(); buttons[1].onclick();
  assert.deepEqual(opened, ['rerun', 'fork']);
  state.items.delete(fork.report);
  await buttons[2].onclick();
  assert.equal(focused.length, 1);
  state.nexus = false;
  app.drawDerivedRuns(state);
  assert.equal(panel.children.filter(item => item.tag === 'button')[0].text, 'Nexus delivery · completed · same date');
  assert.equal(panel.children.some(item => item.text === 'Select parent point'), false);
});

test('refusal of a selected retained fork parent point clears the previously shown native data', async () => {
  const panel = node('section'), historyCalls = [], calls = [];
  const point = 'run-' + '12'.repeat(16) + ':1';
  const item = { report: 'fork', scenario: 'Nexus delivery', nexusRelation: { kind: 'fork', parentPoint: point, parentTick: 309 } };
  const state = { report, nexus: true, element: panel, items: new Map([[item.report, item]]) };
  const history = { report, data: { point }, nexusSelectedPoint: point, query: 0,
    retry: node('button'), message: node('p'), status: node('p'), element: node('div') };
  const app = vm.createContext({ node, derivedState: state, activeHistory: history, selected: run,
    fullReview: false, rowTitle: value => value.scenario, when: () => 'same date', updateNexusTick() {}, updateNexusTimeline() {},
    window: { SimNativeHistory: { close: element => historyCalls.push(element) } },
    tool: async (...args) => { calls.push(args); throw Error('not readable'); } });
  vm.runInContext(logic + nativePoint + family + measured + nativeRead, app);
  app.drawDerivedRuns(state);
  await panel.children.find(item => item.text === 'Select parent point').onclick();
  assert.deepEqual(JSON.parse(JSON.stringify(calls)), [['inspect_timeline', { report }]]);
  assert.deepEqual(historyCalls, [history.element,history.element]);
  assert.equal(history.data, null);
  assert.equal(history.nexusSelectedPoint, null);
  assert.equal(history.retry.hidden, false);
  app.fullReview = true;
  await app.loadHistory(run, history, point);
  assert.deepEqual(JSON.parse(JSON.stringify(calls.at(-1))), ['inspect_timeline', { report, point }]);
});
