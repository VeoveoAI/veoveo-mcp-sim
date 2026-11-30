import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import vm from 'node:vm';
const html = fs.readFileSync(new URL('../crates/veoveo-mcp-sim/assets/runs.html', import.meta.url), 'utf8');
const block = name => html.split(`/* ${name}:start */`)[1].split(`/* ${name}:end */`)[0];
const context = vm.createContext({ URL, selectedTrial: 'trial-0002', requestedPoint: null });
vm.runInContext(block('result-context') + block('review-navigation'), context);
const point = 'run-' + 'a'.repeat(32) + ':67';
function report() {
  return { report: 'synthetic-report', reviewUri: 'https://review.example/review/synthetic-report',
    document: { physical: { mission: { trials: [0, 1, 2, 3].map(index => ({ trialId: `trial-000${index}` })) } } } };
}
test('explicit native review keeps exact point/trial/layout and compare selection without model reads', () => {
  const input = { trial: 'trial-0002', point, view: 'trials' };
  const target = new URL(context.canonicalReviewLocation(report(), { reviewIntent: true, input, point }));
  assert.equal(target.origin, 'https://review.example');
  assert.equal(target.pathname, '/review/synthetic-report');
  assert.deepEqual(Object.fromEntries(target.searchParams), input);
  const compare = new URL(context.canonicalReviewLocation(report(), { reviewIntent: true,
    input: { compare: 'other-report', compareTrial: 'trial-0001', comparePoint: point } }));
  assert.deepEqual(Object.fromEntries(compare.searchParams), { compare: 'other-report', compareTrial: 'trial-0001', comparePoint: point });
  assert.equal(new URL(context.canonicalReviewLocation(report(), { reviewIntent: true })).search, '', 'omitted trial stays omitted for native current-caller selection');
});
test('workspace selection, wrong/missing destination or invalid native point cannot hand off', () => {
  assert.equal(context.canonicalReviewLocation(report(), { reviewIntent: false }), null);
  for (const uri of [undefined, 'http://review.example/review/synthetic-report', 'https://user@review.example/review/synthetic-report',
    'https://review.example/review/another-report', 'https://review.example/review/synthetic-report#fragment',
    'https://review.example/review/synthetic-report?unexpected=value']) {
    assert.equal(context.canonicalReviewLocation({ ...report(), reviewUri: uri }, { reviewIntent: true }), null);
  }
  assert.equal(context.canonicalReviewLocation(report(), { reviewIntent: true, point: 'guessed:67' }), null);
  assert.equal(context.canonicalReviewLocation(report(), { reviewIntent: true, input: { trial: 'trial-0009' } }), null);
});
test('native header escape is reportless and rerun return explicitly stays in workspace', () => {
  assert.equal(context.runsWorkspaceUrl(), '/apps/sim/runs?view=runs');
  assert.equal(context.runsWorkspaceUrl('synthetic-report'), '/apps/sim/runs?view=runs&report=synthetic-report&trial=trial-0002');
  assert.match(html, /back=node\('button','Back to runs'\)/);
  assert.match(html, /Continue browsing runs/);
  assert.match(html, /await request\('ui\/open-link',\{url:uri\}\);return/);
});
