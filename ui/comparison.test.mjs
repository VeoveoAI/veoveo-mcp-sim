import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import vm from 'node:vm';
const source=fs.readFileSync(new URL('../crates/veoveo-mcp-sim/assets/comparison.js',import.meta.url),'utf8');
const context=vm.createContext({});vm.runInContext(source.split('/* comparison-model:start */')[1].split('/* comparison-model:end */')[0],context);
function projection({namespace='inspection',boundary=1296,captured=1300,time=6.5,media=true,history=true,rates=['request/a','observe/a/arrived'],observations}={}){
 const native={document:{source:{key:namespace},frames:rates.map(rate=>({exchange:{rate:{key:namespace+'/rate/'+rate}}}))},package:{name:namespace}};
 return {report:{document:{physical:{mission:{status:'completed',observations:observations||[{sequence:1,waypoint:'a',outcome:'arrived'}]}}}},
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
