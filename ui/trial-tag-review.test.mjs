import {test} from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import vm from 'node:vm';

const html = fs.readFileSync(new URL('../crates/veoveo-mcp-sim/assets/runs.html', import.meta.url), 'utf8');
const js = fs.readFileSync(new URL('../crates/veoveo-mcp-sim/assets/comparison.js', import.meta.url), 'utf8');
const context = vm.createContext({});
const pointValidator = html.slice(html.indexOf('function nativePointId('), html.indexOf('function runResultSelection('));
vm.runInContext(pointValidator, context);
vm.runInContext(js.split('/* comparison-model:start */')[1].split('/* comparison-model:end */')[0], context);

// Synthetic native DTOs test exact event selection, not physical scoring or encoding.
function fixture() {
 const mission = {
  trialId: 'trial-0002', redScore: '1', blueScore: '0',
  observations: [
   {physical: {round: 0}, redSemanticRate: 'observe/red/advance/moved', blueSemanticRate: 'observe/blue/tag/missed'},
   {physical: {round: 1}, redSemanticRate: 'observe/red/tag/tagged', blueSemanticRate: 'observe/blue/tag/missed'}
  ]
 };
 const rates = [
  'choose/red/advance', 'choose/blue/tag', 'observe/red/advance/moved', 'observe/blue/tag/missed', 'finish-round',
  'choose/red/tag', 'choose/blue/tag', 'observe/red/tag/tagged', 'observe/blue/tag/missed'
 ];
 const history = {
  document: {source: {key: 'tag'}, frames: rates.map(rate => ({exchange: {rate: {key: 'tag/rate/' + rate}}}))},
  ancestors: Array.from({length: rates.length + 1}, (_, step) => 'run-' + (step + 1).toString(16).padStart(32, '0') + ':' + step)
 };
 return {mission, history};
}

test('first retained score uses its exact native ancestor instead of the earlier missed tag', () => {
 const {mission, history} = fixture();
 const target = context.firstTrialTag(mission, history);
 assert.equal(target.label, 'Review first score');
 assert.equal(target.step, 8);
 assert.equal(target.team, 'red');
 assert.equal(target.point, history.ancestors[8]);
});

test('two teams scoring at one boundary retain Red then Blue native exchange order', () => {
 const {mission, history} = fixture();
 mission.blueScore = '1';
 mission.observations[1].blueSemanticRate = 'observe/blue/tag/tagged';
 history.document.frames[8].exchange.rate.key = 'tag/rate/observe/blue/tag/tagged';
 assert.equal(context.pairedObservationStep(mission, history, 1, 'red'), 8);
 assert.equal(context.pairedObservationStep(mission, history, 1, 'blue'), 9);
 assert.equal(context.firstTrialTag(mission, history).point, history.ancestors[8]);
});

test('only an explicitly scoreless trial uses its first recorded miss', () => {
 const {mission, history} = fixture();
 mission.redScore = '0';
 mission.observations.pop();
 history.document.frames = history.document.frames.slice(0, 5);
 history.ancestors = history.ancestors.slice(0, 6);
 const target = context.firstTrialTag(mission, history);
 assert.equal(target.label, 'Review first missed tag');
 assert.equal(target.step, 4);
 assert.equal(target.team, 'blue');
 for (const unknown of [null, undefined, '']) {
  mission.redScore = unknown;
  assert.equal(context.firstTrialTag(mission, history), null);
 }
});

test('missing/partial/older native data never invents a point or skips to a later score', () => {
 const {mission, history} = fixture();
 assert.equal(context.firstTrialTag(mission, null), null);
 assert.equal(context.firstTrialTag({...mission, observations: []}, history), null);
 assert.equal(context.firstTrialTag({...mission, trialId: undefined}, history), null);
 const partial = structuredClone(history);
 partial.document.frames = partial.document.frames.slice(0, 5);
 partial.ancestors = partial.ancestors.slice(0, 6);
 assert.equal(context.firstTrialTag(mission, partial), null);
 history.ancestors[8] = history.ancestors[7];
 assert.equal(context.firstTrialTag(mission, history), null);
 const foreign = fixture();
 foreign.history.document.source.key = 'different-package';
 assert.equal(context.firstTrialTag(foreign.mission, foreign.history), null);
});

test('terminal trials retain their recorded score or miss without implying later work', () => {
 const {mission, history} = fixture();
 for (const status of ['cancelled', 'interrupted', 'completed']) {
  mission.status = status;
  assert.equal(context.firstTrialTag(mission, history).point, history.ancestors[8]);
 }
 mission.redScore = 0;
 mission.blueScore = 0;
 mission.observations.pop();
 assert.equal(context.firstTrialTag(mission, history).step, 4);
});

const reportPath = process.env.SIM_BATCH_REPORT_JSON;
const evidencePath = process.env.SIM_BATCH_HISTORY_MAP_JSON;
test('actual retained paired score selects the same 22-second frame as manual native inspection', {skip: !reportPath || !evidencePath}, () => {
 const doc = JSON.parse(fs.readFileSync(reportPath, 'utf8'));
 const evidence = JSON.parse(fs.readFileSync(evidencePath, 'utf8'));
 const mission = doc.physical.mission.trials.find(trial => trial.trialId === evidence.trial);
 const target = context.firstTrialTag(mission, evidence.history);
 assert.equal(target.step, 64);
 assert.equal(target.point, evidence.history.ancestors[64]);
 assert.equal(target.round, 10);
 assert.equal(target.team, 'red');
 const observed = mission.observations.find(observation => observation.physical.round === target.round);
 const frame = evidence.frameMap.find(frame => frame.physicsStep >= observed.physical.endPhysicsStep);
 assert.equal(frame.physicsStep, 4400);
 assert.equal(frame.videoTimeSeconds, 22);
});
