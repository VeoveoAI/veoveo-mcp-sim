import {test} from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import vm from 'node:vm';

const source = fs.readFileSync(new URL('../crates/veoveo-mcp-sim/assets/comparison.js', import.meta.url), 'utf8');
const context = vm.createContext({});
vm.runInContext(source.split('/* comparison-model:start */')[1].split('/* comparison-model:end */')[0], context);

// Synthetic native DTOs exercise retained joins and media selection without physics.
function fixture() {
 const rates = ['request/forward', 'survey/passage-recorded', 'request/forward', 'survey/passage-recorded'];
 const history = {
  document: {source: {key: 'survey'}, frames: rates.map(rate => ({exchange: {rate: {key: 'survey/rate/' + rate}}}))},
  ancestors: Array.from({length: 5}, (_, step) => 'run-' + 'a'.repeat(32) + ':' + step)
 };
 const mission = {physicsDtNs: 5000000, observations: [1, 2].map((sequence, index) => ({
  sequence, action: 'forward', semanticRate: 'survey/passage-recorded', completedPhysicsSteps: 600,
  acceptedPoint: history.ancestors[(index + 1) * 2], requestPoint: history.ancestors[index * 2 + 1]
 }))};
 const cues = mission.observations.map((row, index) => ({sequence: row.sequence,
  observedPhysicsStep: (index + 1) * 600, capturedPhysicsStep: (index + 1) * 600,
  videoTimeSeconds: (index + 1) * 3,
  startFrame: {observedPhysicsStep: index * 600, capturedPhysicsStep: index * 600, videoTimeSeconds: index * 3}}));
 return {history, mission, projection: {history, report: {document: {physical: {mission}}}, media: {cues}}};
}

test('project literals outside observe select their actual committed points and distinct occurrences', () => {
 const {mission, history, projection} = fixture();
 const joined = context.observationEvents(mission, history);
 assert.deepEqual(Array.from(joined, event => event.step), [2, 4]);
 assert.deepEqual(Array.from(joined, event => event.point), [history.ancestors[2], history.ancestors[4]]);
 const events = context.comparisonEvents(projection).filter(event => event.rate === 'survey/passage-recorded');
 assert.deepEqual(Array.from(events, event => [event.occurrence, event.step, event.cue.videoTimeSeconds]), [[1, 2, 3], [2, 4, 6]]);
});

test('explicit committed points cannot be reassigned to a same-shaped repeated rate', () => {
 const {mission, history} = fixture();
 mission.observations[0].acceptedPoint = 'run-' + 'b'.repeat(32) + ':2';
 assert.equal(context.observationEvents(mission, history)[0].step, null);
 assert.equal(context.observationEvents(mission, history)[1].step, 4);
 history.document.frames[3].exchange.rate.key = 'survey/rate/other/observation';
 assert.equal(context.observationEvents(mission, history)[1].step, null);
});

test('an old retained literal uses loaded native ancestry in observation order', () => {
 const {mission, history} = fixture();
 for (const row of mission.observations) delete row.acceptedPoint;
 assert.deepEqual(Array.from(context.observationEvents(mission, history), event => event.point),
  [history.ancestors[2], history.ancestors[4]]);
 history.document.frames = history.document.frames.slice(0, 3);
 history.ancestors = history.ancestors.slice(0, 4);
 const events = context.observationEvents(mission, history);
 assert.equal(events[0].step, 2);
 assert.equal(events[1].step, null);
});

test('actual request points align arbitrary authored request rates to the interval start', () => {
 const {projection, history} = fixture();
 history.document.frames[0].exchange.rate.key = 'survey/rate/departure/chosen';
 const event = context.comparisonEvents(projection)[0];
 assert.equal(event.rate, 'departure/chosen');
 assert.equal(event.cue.videoTimeSeconds, 0);
 assert.equal(event.point, history.ancestors[1]);
});

test('partial original footage retains the native event while exposing unavailable media time', () => {
 const {projection} = fixture();
 projection.media.cues[1].videoTimeSeconds = null;
 projection.media.cues[1].capturedPhysicsStep = null;
 const event = context.comparisonEvents(projection).find(event => event.step === 4);
 assert.equal(event.mapping, 'outside-recording');
 assert.equal(event.seekable, false);
 assert.equal(event.point, projection.history.ancestors[4]);
});

test('paired custom observations retain each slot point at one physical boundary', () => {
 const {history} = fixture();
 history.document.frames[0].exchange.rate.key = 'survey/rate/survey/east-recorded';
 history.document.frames[1].exchange.rate.key = 'survey/rate/survey/west-recorded';
 const mission = {trialId: 'trial-0000', observations: [{physical: {round: 0, sequence: 1},
  redSemanticRate: 'survey/east-recorded', blueSemanticRate: 'survey/west-recorded',
  redPoint: history.ancestors[1], bluePoint: history.ancestors[2]}]};
 assert.equal(context.pairedObservationStep(mission, history, 0, 'red'), 1);
 assert.equal(context.pairedObservationStep(mission, history, 0, 'blue'), 2);
 history.document.source.key = 'foreign';
 assert.equal(context.pairedObservationStep(mission, history, 0, 'red'), null);
});
