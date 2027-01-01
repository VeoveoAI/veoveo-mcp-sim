import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import vm from 'node:vm';
const html = fs.readFileSync(new URL('../crates/veoveo-mcp-sim/assets/runs.html', import.meta.url), 'utf8');
const block = name => html.split(`/* ${name}:start */`)[1].split(`/* ${name}:end */`)[0];
function fixture(overrides = {}) {
  const navigations = [], windows = [];
  const fullReview = {
    report: { report: 'authorized-report', document: { physical: { mission: { status: 'completed' } } } },
    assets: { selection: { robot: { name: 'Admitted robot' } } },
    history: { point: 'recorded-head:6', document: { frames: [1, 2, 3, 4, 5, 6] } },
    hubOrigin: 'https://hub.example', ...overrides,
  };
  const context = vm.createContext({ fullReview, URL,
    location: { assign: path => navigations.push(path) },
    window: { open: (...args) => windows.push(args) },
  });
  vm.runInContext(block('review-transport') + block('tool-envelope') +
    '\nfunction request(method,params){return fullRequest(method,params)}', context);
  return { context, fullReview, navigations, windows };
}
test('actual own-origin fullRequest to tool reads listing, report and independently admitted assets', async () => {
  const { context, fullReview } = fixture();
  assert.equal((await context.tool('list_runs', {})).reports.length, 0);
  assert.equal(await context.tool('inspect_run', { report: 'authorized-report' }), fullReview.report);
  assert.equal(await context.tool('inspect_assets', { report: 'authorized-report' }), fullReview.assets);
});
test('recording starts at initial native state unless an explicit point selected another step', async () => {
  const initial = fixture();
  const history = await initial.context.tool('inspect_timeline', { report: 'authorized-report' });
  assert.equal(history.focusStep, 0);
  assert.equal(initial.fullReview.history.focusStep, undefined);
  const explicit = fixture({ focusNativeStep: 4 });
  assert.equal((await explicit.context.tool('inspect_timeline', { report: 'authorized-report' })).focusStep, 4);
  await assert.rejects(explicit.context.tool('inspect_timeline', { report: 'authorized-report', point: 'another:2' }), /Opening the selected native point/);
  assert.deepEqual(explicit.navigations, ['/review/authorized-report?point=another%3A2']);
});
test('absent grants, changed report and operational methods do not gain authority from bootstrap', async () => {
  const { context, navigations } = fixture({ assets: null, history: null });
  await assert.rejects(context.tool('inspect_assets', { report: 'authorized-report' }), /not currently accessible/);
  await assert.rejects(context.tool('inspect_timeline', { report: 'authorized-report' }), /did not load for this request/);
  await assert.rejects(context.tool('inspect_run', { report: 'another-report' }), /Opening the selected report/);
  assert.deepEqual(navigations, ['/review/another-report']);
  await assert.rejects(context.fullRequest('tasks/cancel', { taskId: 'x' }), /Return to Simulation/);
  await assert.rejects(context.tool('run', { report: 'authorized-report' }), /read-only review/);
});
test('actual bridge tool envelope still rejects denied or unstructured MCP replies', async () => {
  const { context } = fixture();
  context.request = async () => ({ isError: true, content: [{ text: 'Current caller denied' }] });
  await assert.rejects(context.tool('inspect_run', {}), /Current caller denied/);
  context.request = async () => ({ content: [] });
  await assert.rejects(context.tool('inspect_run', {}), /no structured result/);
  context.request = async () => ({ structuredContent: { report: 'native-report' } });
  assert.equal((await context.tool('inspect_run', {})).report, 'native-report');
});
test('native Product metadata and direct inspection both select real reports, errors never do', () => {
  const { context } = fixture();
  assert.equal(context.resultReport({ structuredContent: { metadata: { report: 'completed-product' } } }), 'completed-product');
  assert.equal(context.resultReport({ structuredContent: { report: 'inspection' } }), 'inspection');
  assert.equal(context.resultReport({ isError: true, structuredContent: { metadata: { report: 'denied' } } }), null);
  assert.equal(context.resultReport({ structuredContent: { metadata: { report: 123 } } }), null);
  assert.equal(context.resultReport({}), null);
});
test('real notification selector and Task polling consume the native Product wrapper', async () => {
  const { context } = fixture();
  const selected = [];
  context.selectReport = id => selected.push(id);
  context.nativeInput=null;
  vm.runInContext(block('result-context')+html.match(/^function selectToolResult\(.*$/m)[0], context);
  context.selectToolResult({ result: { structuredContent: { metadata: { report: 'from-notification' } } } });
  context.selectToolResult({ structuredContent: { report: 'from-inspection' } });
  assert.deepEqual(selected, ['from-notification', 'from-inspection']);
  const opened = [];
  Object.assign(context, {
    currentTask: { id: 'opaque-native-task' }, closed: false, openGeneration: 0,
    request: async (method, args) => {
      assert.equal(method, 'tasks/get');
      assert.equal(args.taskId, 'opaque-native-task');
      return { status: 'completed', result: { structuredContent: { metadata: { report: 'from-task-product' } } } };
    },
    taskView() {}, updateNexusLaunch() {}, render() {}, listing: async () => {},
    $: () => ({}), open: async id => opened.push(id), error: e => { throw e; },
  });
  vm.runInContext(html.match(/^async function poll\(.*?^}/ms)[0], context);
  await context.poll();
  assert.deepEqual(opened, ['from-task-product']);
});

test('server-resolved sibling trials become canonical without guessing from native step IDs', async () => {
  const changes = [];
  const {context, navigations} = fixture({trial:'trial-0000',comparison:{trial:'trial-0003'},
    report:{report:'authorized-report',document:{physical:{mission:{trials:[0,1,2,3].map(index=>({trialId:'trial-000'+index}))}}}},
    history:{point:'native-sibling:8',ancestors:['actual-initial','native-sibling:8']},focusNativeStep:1});
  context.location.href='https://sim.example/review/authorized-report?trial=trial-0002&point=native-sibling%3A8&compare=other&compareTrial=trial-0001';
  context.window.history={replaceState:(_state,_title,url)=>changes.push(new URL(url))};
  context.canonicalReviewTrial();
  assert.equal(changes.length,1);
  assert.equal(changes[0].searchParams.get('trial'),'trial-0000');
  assert.equal(changes[0].searchParams.get('compareTrial'),'trial-0003');
  assert.equal(changes[0].searchParams.get('point'),'native-sibling:8');
  assert.equal((await context.tool('inspect_timeline',{report:'authorized-report',trial:'trial-0000'})).focusStep,1);
  await assert.rejects(context.tool('inspect_timeline',{report:'authorized-report',trial:'trial-0000',point:'other-native-ref:7'}),/Opening the selected native point/);
  // Trial remains a preference. The server resolves native ancestry and
  // independently authorizes the next movie, rather than JS inferring an ID.
  assert.equal(navigations[0],'/review/authorized-report?point=other-native-ref%3A7&trial=trial-0000');
});

test('semantic-only branches do not manufacture authorized media from a readable history', async () => {
  const {context,fullReview}=fixture({semanticOnly:true,media:null,history:{point:'unrecorded-native-ref:3',document:{frames:[1,2,3]}},focusNativeStep:3});
  assert.equal((await context.tool('inspect_timeline',{report:'authorized-report'})).focusStep,3);
  assert.equal(fullReview.media,null);
});

test('assets identity uses typed report or matching input and never parses a historical URL',()=>{
 const {context}=fixture();vm.runInContext(block('result-context'),context);
 const asset={selection:null,unavailable:null,video:null,trial:'trial-0002',reviewUri:'https://unrelated.invalid/review/another-report'};
 const old={structuredContent:asset};
 assert.equal(context.runResultSelection(old),null);
 const correlated=context.runResultSelection(old,{report:'authorized-report',trial:'trial-0002',point:null});
 assert.equal(correlated.report,'authorized-report');assert.equal(correlated.assetResult,false);
 const typed=context.runResultSelection({structuredContent:{...asset,report:'authorized-report'}});
 assert.equal(typed.report,'authorized-report');assert.equal(typed.trial,'trial-0002');
 assert.equal(typed.assetResult,true);assert.equal('assets' in typed,false);
 assert.equal(context.runResultSelection({structuredContent:{...asset,report:'foreign-report'}},{report:'authorized-report',trial:'trial-0002'}),null);
 assert.equal(context.runResultSelection({structuredContent:{...asset,report:'authorized-report'}},{report:'authorized-report',trial:'trial-0001'}),null);
});

test('malformed history and explicit input point mismatch cannot degrade into a report-only selection',()=>{
 const {context}=fixture();vm.runInContext(block('result-context'),context);
 const point='run-'+('a'.repeat(32))+':4';
 const data={report:'authorized-report',point,recordedPoint:point,ancestors:[point],document:{},timelines:{}};
 assert.equal(context.runResultSelection({structuredContent:{...data,point:'not-a-native-point'}}),null);
 assert.equal(context.runResultSelection({structuredContent:data},{report:'authorized-report',trial:'trial-0002',point:'run-'+('b'.repeat(32))+':4'}),null);
 assert.equal(context.runResultSelection({isError:true,structuredContent:data}),null);
 const selected=context.runResultSelection({structuredContent:data});
 assert.equal(selected.point,point);
 assert.equal(selected.history.recordedPoint,point);
 assert.equal('document' in selected.history,false);
 assert.equal('timelines' in selected.history,false);
});


function enclosingFixture({ unrelated = false, denied = false, wrongSnapshot = false } = {}) {
  const { context, navigations } = fixture();
  vm.runInContext(block('result-context') + block('interactive-timeline'), context);
  context.fullReview = null;
  const point = 'run-' + 'a'.repeat(32) + ':2', head = 'run-' + 'b'.repeat(32) + ':3';
  const value = { report: 'authorized-report', document: { outputs: { semanticSnapshot: { artifact: 'snapshot', sha256: 'digest' } }, physical: { mission: { point: { run: 'run-' + 'b'.repeat(32), step: 3 } } } } };
  const exact = { report: value.report, snapshot: 'snapshot', snapshotSha256: 'digest', point, recordedPoint: head, ancestors: ['root:0', 'root:1', point], document: { frames: [1, 2] } };
  const complete = { ...exact, point: head, snapshot: wrongSnapshot ? 'another-snapshot' : 'snapshot', ancestors: ['root:0', 'root:1', unrelated ? 'other:2' : point, head], document: { frames: [1, 2, 3] } };
  const reads = [];
  context.missionFor = () => value.document.physical.mission;
  context.tool = async (_name, args) => {
    reads.push(JSON.parse(JSON.stringify(args)));
    if (Object.hasOwn(args, 'point')) return exact;
    if (denied) throw Error('synthetic denied head');
    return complete;
  };
  return { context, value, point, head, exact, complete, reads, navigations };
}

test('App reads the known complete head and preserves the exact intermediate ancestor as focus', async () => {
  const app = enclosingFixture();
  const data = await app.context.interactiveTimeline(app.value, { trial: null }, app.point);
  assert.equal(data, app.complete); assert.deepEqual(app.reads, [{ report: app.value.report }]);
  assert.equal(data.ancestors.indexOf(app.point), 2); assert.equal(data.document.frames.length, 3);
  const reused = await app.context.interactiveTimeline(app.value, { trial: null, data }, app.point);
  assert.equal(reused, data); assert.deepEqual(app.reads, [{ report: app.value.report }]);
});

test('unrelated, denied or mismatched enclosing heads preserve exact-point inspection without false ancestry', async () => {
  for (const options of [{ unrelated: true }, { denied: true }, { wrongSnapshot: true }]) {
    const app = enclosingFixture(options);
    assert.equal(await app.context.interactiveTimeline(app.value, { trial: null }, app.point), app.exact);
    assert.deepEqual(app.reads, [{ report: app.value.report }, { report: app.value.report, point: app.point }]);
    assert.equal(app.exact.document.frames.length, 2);
  }
});

test('App preserves the explicit trial on both the enclosing and exact Timeline reads', async () => {
  const app = enclosingFixture({ denied: true });
  const trial = 'trial-0002';
  assert.equal(await app.context.interactiveTimeline(app.value, { trial }, app.point), app.exact);
  assert.deepEqual(app.reads, [{ report: app.value.report, trial }, { report: app.value.report, point: app.point, trial }]);
});

test('own-origin interactive head focuses an actual ancestor, while a semantic-only branch keeps native navigation', async () => {
  const point = 'run-' + 'a'.repeat(32) + ':2', head = 'run-' + 'b'.repeat(32) + ':3';
  const app = fixture({ focusNativeStep: 2, history: { point: head, recordedPoint: head, ancestors: ['root:0', 'root:1', point, head], document: { frames: [1, 2, 3] } } });
  assert.equal((await app.context.tool('inspect_timeline', { report: 'authorized-report', point })).focusStep, 2);
  assert.deepEqual(app.navigations, []);
  app.fullReview.semanticOnly = true;
  await assert.rejects(app.context.tool('inspect_timeline', { report: 'authorized-report', point }), /Opening the selected native point/);
  assert.equal(app.navigations.length, 1);
});
