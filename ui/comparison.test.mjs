import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import vm from 'node:vm';
const source=fs.readFileSync(new URL('../crates/veoveo-mcp-sim/assets/comparison.js',import.meta.url),'utf8');
const context=vm.createContext({});vm.runInContext(source.split('/* comparison-model:start */')[1].split('/* comparison-model:end */')[0],context);
function projection({namespace='inspection',boundary=1296,captured=1300,time=6.5,media=true,history=true,rates=['request/a','observe/a/arrived'],observations}={}){
 const native={document:{source:{key:namespace},frames:rates.map(rate=>({exchange:{rate:{key:namespace+'/rate/'+rate}}}))},package:{name:namespace}};
 return {report:{document:{physical:{mission:{status:'completed',observations:observations||[{sequence:1,waypoint:'a',outcome:'arrived',semanticRate:'observe/a/arrived'}]}}}},
  history:history?native:null,media:media?{initialFrame:{observedPhysicsStep:0,observedTimeSeconds:0,capturedPhysicsStep:0,capturedTimeSeconds:0,videoTimeSeconds:0},cues:[{sequence:1,observedPhysicsStep:boundary,observedTimeSeconds:boundary*.005,capturedPhysicsStep:captured,capturedTimeSeconds:captured*.005,videoTimeSeconds:time}]}:null};
}
// DTO fixtures verify presentation and clocks, not physical execution or media encoding.
test('each side uses its actual retained frame cue even with different capture periods',()=>{
 const left=projection(),right=projection({boundary:800,captured:810,time:4.05});
 const event=context.commonComparisonEvents(left,right).find(event=>event.rate==='observe/a/arrived');
 assert.equal(event.left.cue.observedPhysicsStep,1296);assert.equal(event.left.cue.capturedPhysicsStep,1300);
 assert.equal(event.right.cue.observedPhysicsStep,800);assert.equal(event.right.cue.capturedPhysicsStep,810);
 assert.equal(event.left.cue.videoTimeSeconds,6.5);assert.equal(event.right.cue.videoTimeSeconds,4.05);
 const range=context.pairedMediaRange(event,10,7);assert.ok(Math.abs(range.maximum-2.95)<1e-9);assert.equal(range.minimum,-4.05);
 const aligned=context.comparisonClockDrift(event,8.5,6.05,.05,.1);assert.ok(aligned.difference<1e-9);
 const drift=context.comparisonClockDrift(event,8.5,6.25,.05,.1);assert.ok(drift.difference>drift.tolerance);
});
test('missing video or history preserves semantic-only or independent clocks without inventing a frame',()=>{
 const left=projection();
 const absent=context.commonComparisonEvents(left,projection({media:false}));assert.equal(absent.length,2);assert.ok(absent.every(event=>!event.seekable));
 assert.equal(context.commonComparisonEvents(left,projection({history:false})).length,0);
 assert.equal(context.pairedMediaRange(absent[0],10,5),null);
 const partial=projection({time:null,captured:null});assert.ok(context.commonComparisonEvents(left,partial).some(event=>!event.seekable));
 const old=projection({media:false});delete old.report.document.physical.recording;
 assert.ok(context.comparisonEvents(old).every(event=>!event.seekable));
});
test('native project vocabulary and repeated event occurrences remain visible with package names',()=>{
 const rates=['choose/red/advance','end-round','choose/red/advance','end-round','finish'];
 const observed=[{sequence:1,action:'round',outcome:'completed',semanticRate:'end-round'}];
 const left=projection({namespace:'game-one',rates,observations:observed});
 const right=projection({namespace:'game-two',rates,observations:observed});
 const events=context.commonComparisonEvents(left,right);
 assert.equal(events.length,5);assert.equal(events[0].rate,'choose/red/advance');assert.equal(events[0].seekable,false);
 assert.equal(events[0].left.namespace,'game-one');assert.equal(events[0].right.namespace,'game-two');
 assert.equal(events[1].rate,'end-round');assert.equal(events[1].seekable,true);
 assert.equal(events[2].occurrence,2);assert.equal(events[3].occurrence,2);assert.equal(events[3].seekable,false);assert.equal(events[4].rate,'finish');
});
test('a refused report cannot supply names, events, source facts or a recording marker',()=>{
 const refused={unavailable:true};assert.equal(context.comparisonEvents(refused).length,0);
 assert.equal(context.commonComparisonEvents(projection(),refused).length,0);
 assert.equal(context.comparisonProvenance(projection(),refused).length,0);
});
test('provenance labels require established nonempty identities rather than equality of missing fields',()=>{
 assert.equal(context.comparisonProvenance(projection(),projection()).length,0);
 const left=projection(),right=projection();
 for(const value of [left,right])value.report.document.inputs={project:{repository:'same-repo',revision:'same-pin'},files:[{logicalPath:'missions/game/package.rhai',sha256:'same-source'}]};
 const facts=context.comparisonProvenance(left,right);assert.ok(facts.includes('Same pinned project revision'));assert.ok(!facts.some(value=>/Rhai|mission source/.test(value)));
 assert.ok(!facts.some(value=>/ancestor|branch|genealogy/.test(value)));
});

test('identically named deep-linked reports retain distinct native publication times',()=>{
 const first={report:{name:'Visit Stations',createdAt:'2026-11-23T22:04:05Z'}};
 const second={report:{name:'Visit Stations',createdAt:'2026-11-23T22:08:21Z'}};
 assert.notEqual(context.comparisonCreatedAt(first),context.comparisonCreatedAt(second));
 assert.match(context.comparisonCreatedAt(first),/2026/);
 assert.equal(context.comparisonCreatedAt({report:{report:'01a2099c-id-is-not-a-date'}}),'Publication time unavailable');
 assert.equal(context.comparisonCreatedAt({report:{createdAt:'invalid'}}),'Publication time unavailable');
});

test('only the verified governing package compares, excluding unrelated mounted Rhai',()=>{
 const left=projection(),right=projection();
 const files=[{path:'missions/locomotion/package.rhai',sha256:'manifest',viewUri:'/package'},
              {path:'missions/locomotion/scripts/locomotion.rhai',sha256:'strategy',viewUri:'/strategy'}];
 for(const value of [left,right])value.assets={selection:{governingMission:{manifest:files[0],files:structuredClone(files)}}};
 left.report.document.inputs={files:[{logicalPath:'missions/unused/scripts/choice.rhai',sha256:'one'}]};
 right.report.document.inputs={files:[{logicalPath:'missions/unused/scripts/choice.rhai',sha256:'different'}]};
 assert.ok(context.comparisonProvenance(left,right).includes('Same governing mission source'));
 right.assets.selection.governingMission.files[1].sha256='actually-changed';
 assert.ok(context.comparisonProvenance(left,right).includes('Governing mission source differs'));
 delete right.assets.selection.governingMission;
 assert.ok(!context.comparisonProvenance(left,right).some(value=>/mission source/.test(value)));
});


function pairedProjection({trial='trial-0002',firstMissing=false,period=.05}={}){
 const rows=[17,27183,31415,16180].map((seed,index)=>({trialId:`trial-000${index}`,seed,status:index===1?'interrupted':'completed',redScore:String(index+1),blueScore:'0',physicsDtNs:5000000,observations:[0,1].map(round=>({physical:{sequence:round+1,round,startPhysicsStep:round*20,endPhysicsStep:(round+1)*20},redSemanticRate:'observe/red/advance/tagged',blueSemanticRate:'observe/blue/guard/missed'}))}));
 const cue=round=>({sequence:round+1,round,observedPhysicsStep:(round+1)*20,capturedPhysicsStep:(round+1)*20,videoTimeSeconds:(round+1)*.1,observedTimeSeconds:(round+1)*.1,capturedTimeSeconds:(round+1)*.1,startFrame:{observedPhysicsStep:round*20,capturedPhysicsStep:round*20,observedTimeSeconds:round*.1,capturedTimeSeconds:round*.1,videoTimeSeconds:round*.1}});
 const cues=[cue(0),cue(1)];if(firstMissing)cues[0].startFrame=null;
 const rates=[0,1].flatMap(()=>['begin-round','choose/red/advance','choose/blue/guard','observe/red/advance/tagged','observe/blue/guard/missed','end-round']);
 const ancestors=Array.from({length:rates.length+1},(_,step)=>'run-'+'a'.repeat(32)+':'+step);
 for(const row of rows)for(const observation of row.observations){const offset=observation.physical.round*6;observation.requestPoints=[ancestors[offset+2],ancestors[offset+3]];}
 return {trial,report:{report:'same-batch',document:{physical:{mission:{trials:rows}},outputs:{trials:rows.map(row=>({trialId:row.trialId,video:{artifact:row.trialId+'-movie'}}))}}},history:{ancestors,package:{name:'tag'},document:{source:{key:'tag'},frames:rates.map(rate=>({exchange:{rate:{key:'tag/rate/'+rate}}}))}},media:{cues,framePeriodSeconds:period}};
}
test('paired comparison uses selected trial observations and both team exchanges with actual interval start and end frames',()=>{
 const value=pairedProjection();assert.equal(context.comparisonMission(value).trialId,'trial-0002');assert.equal(context.comparisonMission(value).seed,31415);
 const events=context.comparisonEvents(value);
 const first=rate=>events.find(event=>event.rate===rate);
 assert.equal(first('choose/red/advance').cue.observedPhysicsStep,0);
 assert.equal(first('choose/blue/guard').cue.videoTimeSeconds,0);
 assert.equal(first('observe/red/advance/tagged').cue.observedPhysicsStep,20);
 assert.equal(first('observe/blue/guard/missed').cue.videoTimeSeconds,.1);
 assert.equal(events.find(event=>event.rate==='choose/red/advance'&&event.occurrence===2).cue.observedPhysicsStep,20);
 assert.equal(events.find(event=>event.rate==='observe/blue/guard/missed'&&event.occurrence===2).cue.observedPhysicsStep,40);
 assert.ok(events.filter(event=>['begin-round','end-round'].includes(event.rate)).every(event=>!event.seekable));
 assert.equal(context.comparisonTrialDocument(value).outputs.video.artifact,'trial-0002-movie');
});
test('a missing early paired frame keeps occurrence positions instead of borrowing the next round or sibling',()=>{
 const value=pairedProjection({firstMissing:true});const events=context.comparisonEvents(value);
 const choices=events.filter(event=>event.rate==='choose/red/advance');
 assert.equal(choices[0].seekable,false);assert.equal(choices[0].cue,null);
 assert.equal(choices[1].cue.observedPhysicsStep,20);
 value.trial='trial-0004';assert.equal(context.comparisonMission(value),null);assert.equal(context.comparisonEvents(value).length,12);
 assert.ok(context.comparisonEvents(value).every(event=>!event.seekable));
});
test('same-batch trial comparison shows true seeds and independent interrupted outcomes without asserting equivalence',()=>{
 const first=pairedProjection({trial:'trial-0000',period:.05}),second=pairedProjection({trial:'trial-0001',period:.1});
 assert.equal(context.comparisonMission(second).status,'interrupted');
 const facts=context.comparisonProvenance(first,second);assert.ok(facts.includes('Different recorded trial seeds'));assert.ok(!facts.some(fact=>/matched|equivalen|genealogy/.test(fact)));
 const common=context.commonComparisonEvents(first,second);assert.ok(common.some(event=>event.rate==='observe/blue/guard/missed'&&event.seekable));
 second.media=null;assert.ok(context.commonComparisonEvents(first,second).every(event=>!event.seekable));
 second.history=null;assert.equal(context.commonComparisonEvents(first,second).length,0);
});


test('four-trial alignment uses each retained frame clock and can leave a refused member independent',()=>{
 const values=[0,1,2,3].map(index=>pairedProjection({trial:`trial-000${index}`}));
 for(const [index,value]of values.entries()){
  value.media.video='private-trial-'+index;value.media.frames=[[0,0],[10,.05],[20,.1],[40,.2]];
 }
 const events=context.sharedComparisonEvents(values);const observed=events.find(event=>event.rate==='observe/red/advance/tagged');
 assert.equal(observed.sides.length,4);assert.ok(observed.sides.every(side=>side.cue.observedPhysicsStep===20));
 assert.deepEqual(JSON.parse(JSON.stringify(context.sharedMediaRange(observed,[.2,.2,.2,.2]))),{minimum:-.1,maximum:.1});
 const actual=context.recordedGridFrame(values[2],7);assert.equal(actual.capturedPhysicsStep,10);assert.equal(actual.videoTimeSeconds,.05);assert.equal(context.recordedGridFrame(values[2],41),null);
 values[3].media=null;const partial=context.sharedComparisonEvents(values).find(event=>event.rate==='observe/red/advance/tagged');
 assert.equal(partial.sides[3],null);assert.equal(partial.seekable,true);assert.ok(context.sharedMediaRange(partial,[.2,.2,.2,undefined]));
 values[2].history=null;assert.equal(context.sharedComparisonEvents(values)[0].sides[2],null);
});


test('unequal grid spans the last readable frame and holds each verified terminal independently',()=>{
 const values=[0,1,2,3].map(index=>pairedProjection({trial:`trial-000${index}`}));
 for(const [index,value]of values.entries()){
  const end=index===0?1:4800;
  const mission=value.report.document.physical.mission.trials.find(row=>row.trialId===value.trial);
  mission.status='completed';mission.observations.at(-1).physical.endPhysicsStep=end;
  value.media.video='caller-readable-'+index;
  value.media.frames=[[0,0],[end,index===0?.05:24]];
 }
 assert.equal(context.recordedGridMaximum(values),4800);
 const ended=context.recordedGridPosition(values[0],4400);
 assert.equal(ended.held,true);assert.equal(ended.physicalTerminal,true);
 assert.equal(ended.cue.capturedPhysicsStep,1);assert.equal(ended.cue.capturedTimeSeconds,.005);
 assert.equal(ended.cue.videoTimeSeconds,.05);
 assert.match(context.recordedGridEndLabel(ended),/Trial ended at 0.005 simulated s · 0.050 media s/);
 const earlier=context.recordedGridPosition(values[0],0);
 assert.equal(earlier.held,false);assert.equal(earlier.cue.videoTimeSeconds,0);
 values[1].media=null;values[2].media={frames:[[0,0],[9600,48]]};
 assert.equal(context.recordedGridMaximum(values),4800);
 assert.equal(context.recordedGridPosition(values[1],1),null);
 assert.equal(context.recordedGridPosition(values[2],1),null);
 values[3].media.frames=[[0,0],[100,.5]];
 const partial=context.recordedGridPosition(values[3],4000);
 assert.equal(partial.physicalTerminal,false);assert.equal(partial.terminalStep,4800);
 assert.match(context.recordedGridEndLabel(partial),/Recording ends at 0.500 simulated s/);
 assert.doesNotMatch(context.recordedGridEndLabel(partial),/Trial ended/);
 values[0].media=null;values[3].media=null;
 assert.equal(context.recordedGridMaximum(values),null);
});

test('real complete/cancel map bytes retain unequal clocks in a labeled synthetic composite', {skip:!process.env.SIM_UNEQUAL_GRID_MAPS_JSON},()=>{
 const samples=JSON.parse(fs.readFileSync(process.env.SIM_UNEQUAL_GRID_MAPS_JSON,'utf8'));
 assert.equal(samples.length,4);
 const values=samples.map((sample,index)=>{
  const value=pairedProjection({trial:`trial-000${index}`}),end=sample.frames.at(-1)[0];
  const mission=value.report.document.physical.mission.trials.find(row=>row.trialId===value.trial);
  mission.status='completed';mission.observations.at(-1).physical.endPhysicsStep=end;
  value.media.video='fixture-only-'+index;value.media.frames=sample.frames;
  return value;
 });
 assert.deepEqual(values.map(value=>value.media.frames.at(-1)[0]),[1,4800,4800,4800]);
 assert.equal(context.recordedGridMaximum(values),4800);
 const end=context.recordedGridPosition(values[0],4800);
 assert.equal(end.cue.capturedTimeSeconds,.005);assert.equal(end.cue.videoTimeSeconds,.05);
 assert.equal(context.recordedGridPosition(values[1],4800).cue.videoTimeSeconds,24);
});

test('unavailable media or measured-event mapping differs from positively semantic-only exchanges',()=>{
 const absent=pairedProjection();absent.media=null;
 const missing=context.comparisonEvents(absent).find(event=>event.rate==='observe/blue/guard/missed');assert.equal(missing.mapping,'unavailable');assert.match(context.comparisonEventClock(missing),/no verified frame mapping/);assert.doesNotMatch(context.comparisonEventClock(missing),/semantic-only/);
 const common=context.commonComparisonEvents(pairedProjection(),absent).find(event=>event.rate==='observe/blue/guard/missed');assert.equal(context.comparisonEventSuffix(common),' · frame mapping unavailable');
 absent.semanticOnly=true;assert.equal(context.comparisonEvents(absent).find(event=>event.rate==='observe/blue/guard/missed').mapping,'semantic-only');
 const present=pairedProjection(),semantic=context.comparisonEvents(present).find(event=>event.rate==='end-round');assert.equal(semantic.mapping,'semantic-only');
 present.media.cues=[];assert.equal(context.comparisonEvents(present).find(event=>event.rate==='observe/blue/guard/missed').mapping,'unavailable');
});
