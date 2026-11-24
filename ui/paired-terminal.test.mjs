import {test} from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';
const html=fs.readFileSync(new URL('../crates/veoveo-mcp-sim/assets/runs.html',import.meta.url),'utf8');
const comparison=fs.readFileSync(new URL('../crates/veoveo-mcp-sim/assets/comparison.js',import.meta.url),'utf8');
const context=vm.createContext({});
vm.runInContext(html.split('/* run-narrative:start */')[1].split('/* run-narrative:end */')[0],context);
vm.runInContext(comparison.split('/* comparison-model:start */')[1].split('/* comparison-model:end */')[0],context);
const selected={participants:{red:{name:'Selected legged robot'},blue:{name:'Selected wheeled robot'}}};
function trial(){return {status:'interrupted',physicsDtNs:5000000,completedPhysicsSteps:'4137',redScore:'0',blueScore:'0',playedRounds:'10',terminal:{firstAdversePhysicsStep:4137,red:null,blue:'fall'},observations:[{physical:{endPhysicsStep:4137,red:{fell:false,outOfBounds:false},blue:{fell:true,outOfBounds:false}}}]};}
// Synthetic DTOs test interpretation. They establish no physical execution.
test('the selected court names the affected frozen robot and exact recorded adverse tick',()=>{
 const text=context.describeRun(trial(),selected);
 assert.match(text,/Blue \(Selected wheeled robot\) fell at 20\.685 simulated seconds\./);
 assert.doesNotMatch(text,/Red(?: \([^)]*\))? fell|left the court|last retained/);
 assert.match(text,/The trial was interrupted\./);
});
test('both measured causes remain visible and older observations do not invent terminal onset',()=>{
 const m=trial();m.observations[0].physical.blue.outOfBounds=true;m.terminal.blue='fall_and_out_of_bounds';
 assert.match(context.describeRun(m,selected),/fell and left the court at 20\.685/);
 delete m.terminal;assert.match(context.describeRun(m,selected),/in the last retained physical observation/);
 m.terminal={firstAdversePhysicsStep:10,red:'fall',blue:null};
 assert.match(context.describeRun(m,selected),/20\.685.*last retained/);assert.doesNotMatch(context.describeRun(m,selected),/0\.050|Red(?: \([^)]*\))? fell/);
 delete m.observations[0].physical.endPhysicsStep;
 assert.doesNotMatch(context.describeRun(m,selected),/at \d/);
 const healthy=trial();healthy.status='completed';healthy.terminal=null;healthy.observations[0].physical.blue.fell=false;
 assert.doesNotMatch(context.describeRun(healthy,selected),/fell|left the court/);
});
test('actual owner-retained mixed batch keeps each cause, simulation tick and final media time distinct',{skip:!process.env.SIM_SIDELINE_REPORT_DIR},()=>{
 const root=process.env.SIM_SIDELINE_REPORT_DIR,report=JSON.parse(fs.readFileSync(path.join(root,'report.json'),'utf8')),trials=report.physical.mission.trials;
 assert.equal(trials.length,4);assert.equal(trials.filter(t=>t.terminal).length,3);assert.equal(trials.filter(t=>t.status==='completed').length,1);
 const projections=trials.map(m=>{const frames=fs.readFileSync(path.join(root,m.trialId+'.ndjson'),'utf8').trim().split('\n').map(JSON.parse);
  assert.ok(frames.every(f=>f.trialId===m.trialId));
  return {report:{document:report},trial:m.trialId,media:{video:'fixture-authorized-member',frames:frames.map(f=>[f.physicsStep,f.videoTimeSeconds])}};});
 const maximum=context.recordedGridMaximum(projections);assert.equal(maximum,4800);
 for(const [index,m]of trials.entries()){
  const text=context.describeRun(m,report.selection),position=context.recordedGridPosition(projections[index],maximum);
  if(m.terminal){
   assert.equal(m.terminal.blue,'fall');assert.equal(m.terminal.red,null);
   assert.equal(m.terminal.firstAdversePhysicsStep,m.observations.at(-1).physical.endPhysicsStep);
   assert.ok(text.includes(`Blue (${report.selection.participants.blue.name}) fell at ${(m.terminal.firstAdversePhysicsStep*m.physicsDtNs/1e9).toFixed(3)} simulated seconds.`));
   assert.equal(position.held,true);assert.equal(position.physicalTerminal,true);
   assert.equal(position.cue.capturedPhysicsStep,m.terminal.firstAdversePhysicsStep);
   assert.match(context.recordedGridEndLabel(position),/Holding its final verified frame/);
  }else{assert.equal(position.held,false);assert.doesNotMatch(text,/fell|left the court/);}
 }
 assert.notEqual(projections[0].media.frames.at(-1)[0]*.005,projections[0].media.frames.at(-1)[1]);
 assert.equal(context.recordedGridPosition(projections[0],0).held,false);
 projections[0].media=null;assert.equal(context.recordedGridPosition(projections[0],maximum),null);
 assert.equal(context.recordedGridMaximum(projections),maximum);
});
