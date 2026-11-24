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
  const history = await initial.context.tool('inspect_history', { report: 'authorized-report' });
  assert.equal(history.focusStep, 0);
  assert.equal(initial.fullReview.history.focusStep, undefined);
  const explicit = fixture({ focusNativeStep: 4 });
  assert.equal((await explicit.context.tool('inspect_history', { report: 'authorized-report' })).focusStep, 4);
  await assert.rejects(explicit.context.tool('inspect_history', { report: 'authorized-report', point: 'another:2' }), /Opening the selected native point/);
  assert.deepEqual(explicit.navigations, ['/review/authorized-report?point=another%3A2']);
});
test('absent grants, changed report and operational methods do not gain authority from bootstrap', async () => {
  const { context, navigations } = fixture({ assets: null, history: null });
  await assert.rejects(context.tool('inspect_assets', { report: 'authorized-report' }), /not currently accessible/);
  await assert.rejects(context.tool('inspect_history', { report: 'authorized-report' }), /did not load for this request/);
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
  vm.runInContext(html.match(/^function selectToolResult\(.*$/m)[0], context);
  context.selectToolResult({ result: { structuredContent: { metadata: { report: 'from-notification' } } } });
  context.selectToolResult({ structuredContent: { report: 'from-inspection' } });
  assert.deepEqual(selected, ['from-notification', 'from-inspection']);
  const opened = [];
  Object.assign(context, {
    currentTask: { id: 'opaque-native-task' }, closed: false,
    request: async (method, args) => {
      assert.equal(method, 'tasks/get');
      assert.equal(args.taskId, 'opaque-native-task');
      return { status: 'completed', result: { structuredContent: { metadata: { report: 'from-task-product' } } } };
    },
    taskView() {}, render() {}, listing: async () => {},
    $: () => ({}), open: async id => opened.push(id), error: e => { throw e; },
  });
  vm.runInContext(html.match(/^async function poll\(.*$/m)[0], context);
  await context.poll();
  assert.deepEqual(opened, ['from-task-product']);
});
