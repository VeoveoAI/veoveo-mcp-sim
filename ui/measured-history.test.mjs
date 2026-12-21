import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import vm from 'node:vm';
const html=fs.readFileSync(new URL('../crates/veoveo-mcp-sim/assets/runs.html',import.meta.url),'utf8');
const extract=(begin,end)=>{const a=html.indexOf(begin),b=html.indexOf(end,a+begin.length);assert.ok(a>=0&&b>a);return html.slice(a+begin.length,b);};
const fixture=vm.createContext({});
vm.runInContext(extract('/* nexus-navigation:start */','/* nexus-navigation:end */')+
 'function nativePointId(value)'+extract('function nativePointId(value)','\nfunction runResultSelection(')+
 extract('/* measured-timeline:start */','/* measured-timeline:end */'),fixture);
const opening=`run-${'a'.repeat(32)}:0`,west=`run-${'a'.repeat(32)}:1`,move=`run-${'b'.repeat(32)}:2`,east=`run-${'b'.repeat(32)}:3`;
const raw={point:east,recordedPoint:east,ancestors:[opening,west,move,east],
 document:{frames:[{},{exchange:{rate:{label:'Permit debit'}}},{}]},nexusObservations:[{point:west,tick:309,entity:'west'},{point:east,tick:449,entity:'east'}],nexusMoves:[{point:move,tick:310}]};
const clean=value=>JSON.parse(JSON.stringify(value));
test('elapsed ticks derive from actual ordered cues and exact segment identity; selected prefixes exclude later cues',()=>{
 const full=fixture.measuredTimeline(raw,550);
 assert.deepEqual(clean(full.points.map(point=>[point.kind,point.tick,point.step])),[['opening',0,0],['observation',309,1],['move',310,2],['observation',449,3]]);
 assert.equal(full.end,550);assert.equal(full.segments.length,2);assert.equal(full.segments[1].start.point,west);
 for(const [point,index,end] of [[opening,0,0],[west,1,309],[move,2,310]]){
  const prefix={...raw,point,ancestors:raw.ancestors.slice(0,index+1),document:{frames:raw.document.frames.slice(0,index)}};
  const result=fixture.measuredTimeline(prefix,550);assert.equal(result.end,end);assert.equal(result.points.length,index+1);
 }
});
test('unknown, missing, duplicate, or non-monotonic native cues never fabricate a complete measured timeline',()=>{
 for(const replacement of [
  {...raw,nexusMoves:[]},
  {...raw,nexusMoves:[{point:move,tick:309}]},
  {...raw,nexusMoves:[{point:`run-${'c'.repeat(32)}:2`,tick:310}]},
  {...raw,nexusObservations:[...raw.nexusObservations,{point:west,tick:312,entity:'other'}]},
  {...raw,nexusObservations:[{point:west,tick:501,entity:'west'},raw.nexusObservations[1]]},
  {...raw,ancestors:[opening,west,east,move]},
 ])assert.equal(fixture.measuredTimeline(replacement,550),null);
 assert.equal(fixture.measuredTimeline(raw,448),null);
 assert.equal(fixture.measuredTimeline(raw,undefined),null);
});
test('point origin proof independently binds caller-readable report and snapshot, all selected events and immutable meaning',()=>{
 const uid=n=>'019a5b30-0000-7000-8000-'+String(n).padStart(12,'0');
 const value={report:uid(1),sha256:'a'.repeat(64),document:{taskId:uid(2)}},snapshot=uid(3);
 const meaning={label:'Delivery',definition:'sha384:'+'b'.repeat(96),interpretation:'sha384:'+'c'.repeat(96)};
 const data={...raw,report:value.report,snapshot,snapshotSha256:'d'.repeat(64),nexusMeaning:meaning};
 const sources=[{task:uid(4),report:uid(5),reportSha256:'e'.repeat(64),snapshot:uid(6),snapshotSha256:'f'.repeat(64)},
 {task:uid(2),report:value.report,reportSha256:value.sha256,snapshot,snapshotSha256:data.snapshotSha256}];
 const events=[{originTask:uid(4),eventRef:`runs/${uid(4)}/observation/west`,point:west},{originTask:uid(2),eventRef:`runs/${uid(2)}/observation/east`,point:east}];
 const origins={meaning,definitionSource:{digest:meaning.definition},historyTask:uid(2),sources,events};
 const reply={...data,eventOrigins:origins},measured=fixture.measuredTimeline(data,550);
 const selected=fixture.checkedEventOrigins(value,data,reply,measured);
 assert.equal(selected.get(west).inherited,true);assert.equal(selected.get(east).inherited,false);assert.equal(selected.has(move),false);
 for(const invalid of [{...origins,sources:sources.slice(0,1)},{...origins,events:events.slice(1)},{...origins,events:[events[0],events[0]]},
  {...origins,events:[{...events[0],eventRef:'wrong'},events[1]]},{...origins,historyTask:uid(4)},{...origins,definitionSource:{digest:'wrong'}}])
  assert.equal(fixture.checkedEventOrigins(value,data,{...reply,eventOrigins:invalid},measured),null);
 assert.equal(fixture.checkedEventOrigins(value,data,{...reply,snapshot:uid(9)},measured),null);
});
