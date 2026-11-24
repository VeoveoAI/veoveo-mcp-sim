import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import vm from 'node:vm';

// Optional actual caller-read projections stay outside the repository. This
// exercises the production controller with a small DOM media handle; it does
// not decode a film or replace the separate owner-browser qualification.
const reportPath = process.env.SIM_BATCH_REPORT_JSON;
const evidencePath = process.env.SIM_BATCH_HISTORY_MAP_JSON;
test('actual retained paired scoring point initially seeks its actual recorded frame', {skip:!reportPath||!evidencePath}, () => {
 const document=JSON.parse(fs.readFileSync(reportPath,'utf8'));
 const evidence=JSON.parse(fs.readFileSync(evidencePath,'utf8'));
 const html=fs.readFileSync(new URL('../crates/veoveo-mcp-sim/assets/runs.html',import.meta.url),'utf8');
 const comparisons=fs.readFileSync(new URL('../crates/veoveo-mcp-sim/assets/comparison.js',import.meta.url),'utf8');
 const frames=evidence.frameMap,trial=document.physical.mission.trials.find(trial=>trial.trialId===evidence.trial);
 assert.ok(trial);assert.equal(evidence.history.document.frames.length,73);
 const dt=trial.physicsDtNs;
 const boundary=step=>{
  const frame=frames.find(frame=>frame.physicsStep>=step);
  return {observedPhysicsStep:step,observedTimeSeconds:step*dt/1e9,capturedPhysicsStep:frame?.physicsStep??null,capturedTimeSeconds:frame?.simulationTimeSeconds??null,videoTimeSeconds:frame?.videoTimeSeconds??null};
 };
 const cues=trial.observations.map(observation=>({...boundary(observation.physical.endPhysicsStep),sequence:observation.physical.sequence,round:observation.physical.round,startFrame:boundary(observation.physical.startPhysicsStep)}));
 const selection={report:evidence.report,document};
 const projection={trial:evidence.trial,report:selection,history:evidence.history,media:{cues,frames:frames.map(frame=>[frame.physicsStep,frame.videoTimeSeconds]),video:'/authorized-native-recording'}};
 const context=vm.createContext({selected:selection,selectedTrial:evidence.trial,fullReview:{report:selection,media:{cues}},URL,location:{href:'https://app.example/review/current'},window:{history:{replaceState(){}}}});
 const functionSource=(start,end)=>html.slice(html.indexOf('function '+start),html.indexOf('function '+end));
 vm.runInContext(functionSource('missionFor(','trialDocument(')+functionSource('pairObservationStep(','observationStep(')+functionSource('nativeSelection(','taskView('),context);
 vm.runInContext(comparisons.split('/* comparison-model:start */')[1].split('/* comparison-model:end */')[0],context);
 const history={data:evidence.history};
 assert.equal(context.pairObservationStep(history,10,'red'),64);
 const event={step:64,point:evidence.history.ancestors[64]};
 for(const metadataReady of [true,false]){
  let metadataCallback=null;
  const player={video:{currentTime:0,readyState:metadataReady?1:0,addEventListener(name,callback){assert.equal(name,'loadedmetadata');metadataCallback=callback}},status:{textContent:''}};
  context.activePlayer=player;
  context.nativeSelection(history,event);
  if(!metadataReady){assert.equal(player.video.currentTime,0);assert.ok(metadataCallback);metadataCallback();}
  assert.equal(player.video.currentTime,22);
  assert.match(player.status.textContent,/step 4400/);assert.match(player.status.textContent,/video 22.000 s/);
 }
 const actual=context.comparisonEvents(projection).find(event=>event.step===64);
 assert.equal(actual.rate,'observe/red/tag/tagged');
 assert.equal(actual.cue.capturedPhysicsStep,4400);assert.equal(actual.cue.videoTimeSeconds,22);
 assert.equal(context.recordedGridFrame(projection,4400).videoTimeSeconds,22);
});
