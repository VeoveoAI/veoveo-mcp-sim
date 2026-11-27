import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import vm from 'node:vm';
const html = fs.readFileSync(new URL('../crates/veoveo-mcp-sim/assets/runs.html', import.meta.url), 'utf8');
const source = html.split('/* recording-evidence:start */')[1].split('/* recording-evidence:end */')[0];
const context = vm.createContext({});
vm.runInContext(source, context);
const evidence = context.recordingEvidence;
const route = { status: 'completed', observations: [
  { waypoint: 'a', outcome: 'arrived' }, { waypoint: 'b', outcome: 'arrived' }, { waypoint: 'dock', outcome: 'arrived' },
] };
test('completed route and unavailable recording remain distinct first-screen outcomes', () => {
  const report = { physical: { mission: route, recording: { status: 'unavailable', reason: 'missing_or_inconsistent_native_capture' } },
    outputs: {}, incompleteOutputs: ['same-invocation recording unavailable'] };
  assert.equal(evidence(report, {}).text, 'The robot completed the route. The recording could not be saved.');
  assert.equal(evidence(report, {}).warning, true);
  assert.equal(report.physical.mission.status, 'completed');
});
test('publication failure after finalized capture is not labeled a readable recording', () => {
  assert.match(evidence({ physical: { mission: route, recording: { status: 'finalized' } },
    outputs: { video: { sha256: 'retained digest but no published Artifact' } },
    incompleteOutputs: ['recording member publication failed'] }, {}).text, /could not be saved/);
});
test('historical absent capture differs from explicit not requested and current grant failure', () => {
  assert.equal(evidence({ physical: { mission: route }, outputs: {} }, {}).text, 'No recording was retained for this historical run.');
  assert.equal(evidence({ physical: { recording: { status: 'not_requested' } } }, {}).text, 'This run did not request a recording.');
  const retained = { outputs: { video: { artifact: 'current-member-reference' } } };
  assert.match(evidence(retained, null).text, /Checking recording access/);
  assert.match(evidence(retained, { video: null }).text, /not currently readable/);
  assert.equal(evidence(retained, { video: {} }).text, 'The recording is available.');
  assert.equal(evidence({ ...retained, physical: { recording: { status: 'partial' } } }, { video: {} }).text, 'A partial recording is available.');
});
test('failed and cancelled physical work never acquires a completed-route sentence', () => {
  for (const status of ['failed', 'cancelled', 'interrupted']) {
    assert.equal(evidence({ physical: { mission: { ...route, status }, recording: { status: 'unavailable' } } }, {}).text,
      'The recording could not be saved.');
  }
});
if (process.env.SIM_RECORDING_REPORT_JSON) test('actual retained readback is interpreted without changing its outcome', () => {
  const report = JSON.parse(fs.readFileSync(process.env.SIM_RECORDING_REPORT_JSON, 'utf8'));
  assert.equal(report.physical.mission.status, 'completed');
  assert.equal(evidence(report, {}).text, 'The robot completed the route. The recording could not be saved.');
});

test('native learning shows checkpoint retention separately from completed learning', () => {
  const report={physical:{mission:{status:'completed',completedIterations:'25'},recording:{status:'not_requested'}},outputs:{},incompleteOutputs:['checkpoint publication failed']};
  assert.equal(evidence(report,{}).text,'The learner completed, but its checkpoint could not be retained.');
  report.outputs.checkpoint={artifact:'retained-checkpoint'};
  assert.match(evidence(report,{checkpoint:null}).text,/not currently readable/);
  assert.equal(evidence(report,{checkpoint:{}}).text,'The learned checkpoint is available. No camera recording was requested.');
});

test('execution failure with no physical result distinguishes absent media from inaccessible retained media',()=>{
 const report={physical:null,infrastructureError:'caller-bound Lore file read failed',outputs:{}};
 assert.equal(evidence(report,{}).text,'No recording or frame map was retained with this failed execution.');
 assert.match(evidence({...report,outputs:{video:{artifact:'retained-video'}}},{}).text,/retained recording is not currently readable/);
 assert.equal(evidence({...report,infrastructureError:null},{}).text,'No recording was retained for this historical run.');
});

test('standalone projection is authoritative over independently readable asset metadata',()=>{
 const report={outputs:{video:{artifact:'published-selected-member'}}};
 assert.equal(evidence(report,{video:{}},{media:{video:'/caller-checked-selected-route'}}).text,'The recording is available.');
 assert.match(evidence(report,{video:{}},{media:null}).text,/recording or frame map is not currently readable/);
 assert.match(evidence(report,{video:{}},{media:null,semanticOnly:true}).text,/native branch has no matching retained recording/);
 assert.match(evidence(report,{video:{}},{media:null,pointUnavailable:true}).text,/requested native point could not be opened/);
 assert.equal(evidence(report,{video:{}}).text,'The recording is available.');
});

test('cancelled source verification is not an infrastructure failure or historical missing movie',()=>{
 const report={physical:null,sourcePlan:{project:'synthetic'},workerDispatchAttempted:false,prePhysicsOutcome:'cancelled',outputs:{}};
 assert.equal(evidence(report,{}).text,'Cancelled before physics. No recording was produced.');
 assert.notEqual(evidence({...report,workerDispatchAttempted:true},{}).text,'Cancelled before physics. No recording was produced.');
});
