import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import { createRequire } from 'node:module';
import { fileURLToPath } from 'node:url';
import ts from 'typescript';
import React from 'react';
import { renderToStaticMarkup } from 'react-dom/server';

// Execute the actual adapter and unmodified native components, not a mocked tree.
const require = createRequire(import.meta.url);
const modules = new Map();
function load(file) {
  file = path.resolve(file);
  if (modules.has(file)) return modules.get(file).exports;
  const module = { exports: {} };
  modules.set(file, module);
  const source = ts.transpileModule(fs.readFileSync(file, 'utf8'), {
    compilerOptions: { jsx: ts.JsxEmit.ReactJSX, module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 },
  }).outputText;
  const local = name => {
    if (!name.startsWith('.')) return require(name);
    const base = path.resolve(path.dirname(file), name);
    const found = [base, base + '.ts', base + '.tsx'].find(candidate => fs.existsSync(candidate) && fs.statSync(candidate).isFile());
    assert.ok(found, 'native local import exists');
    return load(found);
  };
  new Function('require', 'module', 'exports', source)(local, module, module.exports);
  return module.exports;
}
const root = path.dirname(fileURLToPath(import.meta.url));
const { timelineOverview, timelinePointLabels, positionTimelineTooltip, observeTimelineTooltip } = load(path.join(root, 'timeline.ts'));
const { branchesOf, parsePoint } = load(path.join(root, 'native/packageTree.ts'));
const { layoutTree, pathOf } = load(path.join(root, 'native/TimelineTree.tsx'));
const { TimelineReview, TimelineTooltip, StepInspection } = load(path.join(root, 'history.tsx'));
const { InspectionProvider } = load(path.join(root, 'native/Inspectors.tsx'));
const branch = (id, first, last, parent) => ({ id, first, last, title: id, ...(parent ? { parent } : {}) });

test('only uninterrupted native continuations join, and every drawn boundary resolves canonically', () => {
  const native = [branch('a', 0, 2), branch('b', 2, 4, { id: 'a', step: 2 }), branch('c', 4, 6, { id: 'b', step: 4 })];
  native[0].labels = [{ step: 1, text: 'Authored point' }];
  const overview = timelineOverview(native);
  assert.equal(overview.branches.length, 1);
  assert.equal(overview.branches[0].id, 'c');
  assert.deepEqual(overview.branches[0].labels, native[0].labels);
  assert.deepEqual(Array.from({ length: 7 }, (_, step) => overview.pointAt('c', step)), ['a:0', 'a:1', 'a:2', 'b:3', 'b:4', 'c:5', 'c:6']);
  assert.equal(overview.pointAt('c', 7), undefined);
  assert.equal(overview.pointAt('unknown', 2), undefined);
  assert.equal(overview.pointAt('c', 1.5), undefined);
  assert.equal(native[0].id, 'a');
});

test('true and interior forks remain native branches, with shared boundary on their actual parent', () => {
  const native = [branch('root', 0, 4), branch('tip', 4, 6, { id: 'root', step: 4 }), branch('inside', 2, 5, { id: 'root', step: 2 }), branch('tip-next', 6, 7, { id: 'tip', step: 6 })];
  const overview = timelineOverview(native);
  assert.equal(overview.branches.length, 3);
  assert.deepEqual(overview.branches.find(row => row.id === 'inside').parent, { id: 'root', step: 2 });
  assert.equal(overview.pointAt('inside', 2), 'root:2');
  assert.equal(overview.pointAt('inside', 3), 'inside:3');
  assert.equal(overview.pointAt('tip-next', 4), 'root:4');
  assert.equal(overview.pointAt('tip-next', 6), 'tip:6');
  assert.deepEqual([...pathOf(overview.branches, { id: 'inside', end: 5, cursor: 2 }).keys()], ['inside', 'root']);
});

test('root plus two steps leaves every circle visible and targetable, with start in named navigation', () => {
  const data = evidence();
  data.point = data.recordedPoint = 'a:2';
  data.ancestors = ['a:0', 'a:1', 'a:2'];
  data.focusStep = 1;
  data.document.frames = data.document.frames.slice(0, 2);
  data.timelines.segments = [{ tip: 'a:2' }];
  data.package.refs = [{ name: 'sample/start', point: 'a:0' }, { name: 'sample/complete', point: 'a:2' }];
  const native = branchesOf(data.timelines.segments, data.package, [], new Map(), () => {}).branches;
  const shown = timelinePointLabels(native, data.package.refs.map(ref => ref.name));
  const start = shown[0].labels.find(label => label.name === 'sample/start');
  assert.equal(start.step, 0);
  assert.equal(start.text, '');
  assert.equal(start.onClick, undefined);
  assert.equal(native[0].labels.find(label => label.name === 'sample/start').text, 'start', 'native input is unchanged');
  assert.equal(shown[0].labels.find(label => label.name === 'sample/complete').text, 'complete');
  const selection = { id: 'a', end: 2, cursor: 1 };
  const before = layoutTree(native, selection);
  const after = layoutTree(shown, selection);
  assert.deepEqual([0, 1, 2].map(before.x), [0, 1, 2].map(after.x), 'real point coordinates are unchanged');
  assert.ok(after.width < 390, 'the short native path fits the narrow review');
  const html = renderToStaticMarkup(React.createElement(TimelineReview, { evidence: data, choosePoint() {}, register() {} }));
  for (const step of [0, 1, 2]) {
    assert.match(html, new RegExp(`<circle[^>]*class="tree-step[^>]*aria-label="Step ${step} of complete"`));
  }
  assert.match(html, /<button[^>]*title="sample\/start"[^>]*aria-label="sample\/start">start<\/button>/);
  assert.doesNotMatch(html, /aria-label="Open sample\/start"/, 'no inline ref hit target covers following circles');
  assert.match(html, /<text x="6" y="12\.5"><\/text>/, 'the ref remains a native compression anchor');
  const css = fs.readFileSync(path.join(root, 'history.css'), 'utf8');
  assert.match(css, /\.native-history \.tree-label:has\(> text:empty\)\s*\{\s*display:\s*none;/, 'empty anchors neither paint nor intercept circle hits');
});

test('inline ref handling preserves forks, authored labels and intermediate compression anchors', () => {
  const native = [branch('root', 0, 40), branch('fork', 20, 42, { id: 'root', step: 20 })];
  native[0].labels = [{ step: 17, text: 'Named checkpoint', name: 'sample/checkpoint', onClick() {} }, { step: 18, text: 'Authored cue' }];
  native[1].labels = [{ step: 42, text: 'Fork tip', name: 'sample/fork', onClick() {} }];
  const shown = timelinePointLabels(native, ['sample/checkpoint', 'sample/fork']);
  const before = layoutTree(native);
  const after = layoutTree(shown);
  assert.deepEqual(shown.map(({ id, parent, first, last }) => ({ id, parent, first, last })), native.map(({ id, parent, first, last }) => ({ id, parent, first, last })));
  assert.deepEqual(after.gaps, before.gaps);
  assert.equal(after.x(17), before.x(17));
  assert.equal(after.y('fork'), before.y('fork'));
  assert.equal(shown[0].labels[1], native[0].labels[1]);
  assert.equal(shown[1].labels[0], native[1].labels[0]);
});

function evidence() {
  const frames = Array.from({ length: 3 }, (_, index) => ({
    exchange: { rate: { key: `sample/rate/point-${index}`, label: `Authored event ${index}` }, units: '1', bindings: [], parameters: [] },
    receipt: { deltas: [] }, after: { accounts: [] },
  }));
  return {
    report: 'synthetic-report', snapshot: 'synthetic-snapshot', snapshotSha256: 'ab'.repeat(32), snapshotBytes: 123,
    engineRevision: 'reader', producerEngineRevision: 'producer', point: 'b:3', recordedPoint: 'b:3', ancestors: ['a:0', 'a:1', 'a:2', 'b:3'], focusStep: 3,
    package: { name: 'sample', refs: [{ name: 'sample/first', point: 'b:3' }, { name: 'sample/alternative', point: 'c:3' }] },
    timelines: { segments: [{ tip: 'a:2' }, { from: 'a:2', tip: 'b:3' }, { from: 'a:2', tip: 'c:3' }] },
    document: { source: { key: 'sample' }, initial: { accounts: [] }, frames },
  };
}

test('real React Timeline starts visible before exchange cards and preserves an explicit event and both refs', () => {
  const html = renderToStaticMarkup(React.createElement(TimelineReview, { evidence: evidence(), choosePoint() {}, register() {} }));
  assert.ok(html.indexOf('aria-label="Timeline"') < html.indexOf('class="recorded-exchanges"'));
  assert.ok(html.indexOf('aria-label="Timeline"') < html.indexOf('aria-label="Selected exchange"'));
  assert.match(html, /Selected step 3 of 3/);
  assert.match(html, /tree-cursor/);
  assert.match(html, /sample\/first/);
  assert.match(html, /sample\/alternative/);
  assert.match(html, /Authored event 2/);
  assert.doesNotMatch(html, /<details[^>]*><summary>Native history tree/);
  assert.doesNotMatch(html, /<h[1-6][^>]*>Timeline<\/h[1-6]>/, "outer review owns the sole visible Timeline heading");
  assert.match(html, /Producer engine revision/);
  assert.match(html, /Reader engine revision/);
});

test('selected exchange uses native compact effects and changed-first accounts with technical data folded', () => {
  const data = evidence();
  const token = { key: 'sample/token', label: 'Authored token' };
  const changed = { key: 'sample/changed', label: 'Changed account' };
  const unchanged = { key: 'sample/still', label: 'Unchanged account' };
  const accounts = amount => [
    { account: unchanged, balances: [{ asset: token, quantity: '7' }] },
    { account: changed, balances: [{ asset: token, quantity: amount }] },
  ];
  data.document.frames[1].after.accounts = accounts('1');
  const frame = data.document.frames[2];
  frame.after.accounts = accounts('2');
  frame.cues = [{ label: 'A cue from the authored mission' }];
  frame.exchange.bindings = [{ role: { key: 'sample/role', label: 'Participant' }, account: changed }];
  frame.receipt.deltas = [{ account: changed, consumed: [], preserved: [], produced: [{ asset: token, quantity: '1' }] }];
  const html = renderToStaticMarkup(React.createElement(TimelineReview, { evidence: data, choosePoint() {}, register() {} }));
  assert.match(html, /class="exchange exchange-compact"/);
  assert.doesNotMatch(html, /exchange-full|All balances|Applied exchange/);
  assert.match(html, /class="id-link id-step" data-path="3"[^>]*>3 \/ 3<\/button>/);
  assert.match(html, /class="step-cue">A cue from the authored mission/);
  assert.match(html, /class="effect-line effect-gets"/);
  assert.match(html, /Participant/);
  assert.match(html, /<details class="exchange-technical"><summary>Exchange details/);
  assert.match(html, /<details class="unchanged-accounts"><summary>1 unchanged/);
  const state = html.slice(html.indexOf('aria-label="Accounts at selected step"'));
  assert.ok(state.indexOf('Changed account') < state.indexOf('Unchanged account'));
  assert.match(state, /1 →/);
});

test('a step inspector opens its exact full native frame rather than the selected last exchange', () => {
  const data = evidence();
  data.document.frames[0].cues = [{ label: 'Original first-step cue' }];
  data.document.frames[0].assessment = { status: 'applicable', shortfalls: [], issues: [], accounts: [], projected_deltas: [] };
  const render = step => renderToStaticMarkup(React.createElement(InspectionProvider, {
    value: { inspect() {}, pin() {} },
  }, React.createElement(StepInspection, { document: data.document, step })));
  const html = render(1);
  assert.match(html, /exchange-full/);
  assert.match(html, /Authored event 0/);
  assert.match(html, /Original first-step cue/);
  assert.match(html, /assessment-applicable/);
  assert.match(html, /<details><summary>Native frame and state/);
  assert.doesNotMatch(html, /Authored event 2|sample\/rate\/point-2/);
  assert.match(render(0), /Initial semantic state/);
  for (const step of [-1, 1.5, 4]) {
    assert.match(render(step), /Not a step of this Timeline/);
  }
});

test('short native trees retain intrinsic SVG height with a scroll cap, not a branch-count guess', () => {
  const html = renderToStaticMarkup(React.createElement(TimelineReview, { evidence: evidence(), choosePoint() {}, register() {} }));
  assert.match(html, /class="timeline-tree"[^>]*><svg width="[\d.]+" height="[\d.]+"/);
  assert.doesNotMatch(html, /class="timeline-tree"[^>]*style=/);
  const css = fs.readFileSync(path.join(root, 'history.css'), 'utf8');
  assert.match(css, /\.native-history \.timeline-tree\s*\{[^}]*max-height:\s*280px/);
});

test('Studio inline identifiers and body portals escape host button padding while coarse controls retain touch targets', () => {
  const css = fs.readFileSync(path.join(root, 'history.css'), 'utf8');
  const nativeLinks = css.match(/:is\(\.native-history,\s*\.id-card\) button\.id-link\s*\{([^}]*)\}/)[1];
  assert.match(nativeLinks, /min-height:\s*0/);
  assert.match(nativeLinks, /padding:\s*0/);
  assert.match(nativeLinks, /border-radius:\s*0/);
  assert.match(css, /button\.id-link:hover:not\(:disabled\)\s*\{[^}]*background:\s*none/);
  assert.match(css, /\.comparison-pane \.native-history \.history-columns\s*\{[^}]*grid-template-columns:\s*1fr/);
  assert.match(css, /@media\s*\(pointer:coarse\)\s*\{[\s\S]*min-height:\s*44px/);
  assert.match(css, /:focus-visible\s*\{[^}]*outline:\s*2px solid/);
});

test('empty native Timeline is honest and keeps initial-state inspection available', () => {
  const data = evidence();
  data.point = data.recordedPoint = 'a:0'; data.ancestors = ['a:0']; data.focusStep = 0;
  data.document.frames = []; data.timelines.segments = [{ tip: 'a:0' }]; data.package.refs = [];
  const html = renderToStaticMarkup(React.createElement(TimelineReview, { evidence: data, choosePoint() {}, register() {} }));
  assert.match(html, /Selected step 0 of 0/);
  assert.match(html, /Initial semantic state/);
  assert.match(html, /Recorded exchanges · 0/);
});

test('actual retained four-trial native tree condenses without losing any ancestor or named point', { skip: !process.env.SIM_BATCH_HISTORY_MAP_JSON }, () => {
  // This private prior API fixture contains HistoriesView; its native segment shape
  // is the unchanged input to the current upstream TimelinesView. It is not committed.
  const fixture = JSON.parse(fs.readFileSync(process.env.SIM_BATCH_HISTORY_MAP_JSON, 'utf8')).history;
  const native = branchesOf(fixture.histories.segments, fixture.package, [], new Map(), () => {}).branches;
  const overview = timelineOverview(native);
  assert.ok(native.length > 100);
  assert.ok(overview.branches.length <= 6);
  assert.equal(overview.branches.flatMap(row => row.labels).length, native.flatMap(row => row.labels).length);
  for (const point of fixture.ancestors) {
    const at = parsePoint(point);
    assert.equal(overview.pointAt(overview.laneOf.get(at.run), at.step), point);
  }
  for (const ref of fixture.package.refs) {
    const at = parsePoint(ref.point);
    assert.equal(overview.pointAt(overview.laneOf.get(at.run), at.step), ref.point);
  }
  const head = parsePoint(fixture.point);
  const laid = layoutTree(overview.branches, { id: overview.laneOf.get(head.run), end: head.step, cursor: 67 });
  assert.ok(laid.height < 260, 'all named trials fit as readable full-size native lines');
});


test('compact native portal tooltip contains only readable selection and available authored event', () => {
  const html = renderToStaticMarkup(React.createElement(TimelineTooltip, { name: 'trial-0003', step: 67, event: 'Blue tag missed' }));
  assert.match(html, /trial-0003/); assert.match(html, /Step 67/); assert.match(html, /Blue tag missed/);
  assert.doesNotMatch(html, /<code|run-|live\/|Open this native point/);
  const long = renderToStaticMarkup(React.createElement(TimelineTooltip, { name: '<script>authored label</script>'.repeat(20), step: 0 }));
  assert.doesNotMatch(long, /<script>/); assert.match(long, /&lt;script&gt;/);
});

test('positioning the actual native body portal clamps all viewport edges without changing its source', () => {
  const popup = { style: {}, getBoundingClientRect: () => ({ left: -30, top: 740, width: 290, height: 80 }) };
  const child = { closest: selector => { assert.equal(selector, '.tree-hover'); return popup; } };
  positionTimelineTooltip(child, { innerWidth: 320, innerHeight: 768 });
  assert.deepEqual(popup.style, { maxWidth: '304px', maxHeight: '752px', left: '8px', top: '680px' });
  popup.getBoundingClientRect = () => ({ left: 1100, top: -40, width: 300, height: 80 });
  positionTimelineTooltip(child, { innerWidth: 1197, innerHeight: 800 });
  assert.deepEqual(popup.style, { maxWidth: '320px', maxHeight: '784px', left: '889px', top: '8px' });
  const css = fs.readFileSync(path.join(root, 'history.css'), 'utf8');
  assert.match(css, /\.tree-hover:has\(\.sim-timeline-tooltip\)/);
  assert.match(css, /overflow-wrap: anywhere/); assert.match(css, /calc\(100vw - 16px\)/);
});

test('actual full recorded head supports intermediate focus with Next and End still available', { skip: !process.env.SIM_BATCH_HISTORY_MAP_JSON }, () => {
  const data = JSON.parse(fs.readFileSync(process.env.SIM_BATCH_HISTORY_MAP_JSON, 'utf8')).history;
  const html = renderToStaticMarkup(React.createElement(TimelineReview, { evidence: { ...data, timelines: data.histories, producerEngineRevision: data.engineRevision, focusStep: 67 }, choosePoint() {}, register() {} }));
  assert.match(html, /Selected step 67 of 73/);
  assert.match(html, /<button>Next<\/button>/); assert.match(html, /<button>End<\/button>/);
});


test('an open native portal responds to resize without hover rerender and removes its listener', () => {
  const listeners = new Map();
  const viewport = { innerWidth: 1197, innerHeight: 800,
    addEventListener: (name, callback) => listeners.set(name, callback),
    removeEventListener: (name, callback) => { assert.equal(listeners.get(name), callback); listeners.delete(name); } };
  const popup = { style: {}, getBoundingClientRect: () => ({ left: 1000, top: 700, width: 200, height: 80 }) };
  const child = { ownerDocument: { documentElement: { clientWidth: 1000, clientHeight: 780 } }, closest: () => popup };
  const cleanup = observeTimelineTooltip(child, viewport);
  assert.equal(popup.style.left, '792px'); assert.equal(popup.style.top, '692px');
  viewport.innerWidth = 320; viewport.innerHeight = 500;
  listeners.get('resize')();
  assert.equal(popup.style.left, '112px'); assert.equal(popup.style.top, '412px');
  assert.equal(popup.style.maxWidth, '304px');
  cleanup(); assert.equal(listeners.size, 0);
});
