import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import vm from 'node:vm';

const html = fs.readFileSync(new URL('../crates/veoveo-mcp-sim/assets/runs.html', import.meta.url), 'utf8');
const block = name => html.split(`/* ${name}:start */`)[1].split(`/* ${name}:end */`)[0];
const run = '019a5b30-0000-7000-8000-000000000001';
const report = '019a5b30-0000-7000-8000-000000000002';
const recording = '019a5b30-0000-7000-8000-000000000003';
const retained = {report, poseRecording: recording, document: {backend:'nexus',taskId:run}};

function fixture() {
  const calls = [], errors = [];
  const history = {report, query:1, nexusSelectedPoint:'run-'+'a'.repeat(32)+':1'};
  const context = vm.createContext({
    URL, closed:false, openGeneration:3, selected:retained, activeHistory:history,
    currentTask:{run}, hostAppLocation:true, fullReview:null,
    tool:async (name,args)=>{calls.push([name,args]);return retained;},
    readReopenedTask:async id=>{calls.push(['read-status',id]);return {taskId:id,report};},
    saveNexusReplayLocation:async (...args)=>{calls.push(['save',...args]);},
    request:async (method,params)=>{calls.push([method,params]);},
    error: reason=>errors.push(String(reason)),
  });
  vm.runInContext(block('nexus-navigation')+block('ontology-navigation'),context);
  return {context,calls,errors,history};
}

test('catalog links contain exactly the selected canonical record URI', () => {
  const {context} = fixture();
  assert.equal(context.ontologyCatalogUrl('run',run),'/catalog#record='+encodeURIComponent('sim://runs/'+run));
  assert.equal(context.ontologyCatalogUrl('report',report),'/catalog#record='+encodeURIComponent('artifact://artifacts/'+report));
  assert.equal(context.ontologyCatalogUrl('recording',recording),'/catalog#record='+encodeURIComponent('artifact://artifacts/'+recording));
  for(const invalid of ['https://example.test/','../record','run-123',run+'?token=bad',run.toUpperCase()]){
    assert.equal(context.ontologyCatalogUrl('run',invalid),null);
  }
  assert.equal(context.ontologyCatalogUrl('unknown',run),null);
});

test('retained Run, report and recording reopen their own authority and preserve the selected point',async()=>{
  for(const [kind,id] of [['run',run],['report',report],['recording',recording]]){
    const {context,calls,errors,history}=fixture();
    const button={disabled:false};
    await context.openRetainedOntology(retained,kind,id,button,7);
    assert.equal(calls[0][0],'inspect_run');
    assert.equal(calls.some(call=>call[0]==='read-status'),kind==='run');
    const save=calls.find(call=>call[0]==='save');
    assert.equal(save[1],report);
    assert.equal(save[2],history);
    assert.equal(save[3],7);
    assert.equal(calls.at(-1)[0],'ui/open-link');
    assert.equal(calls.at(-1)[1].url,context.ontologyCatalogUrl(kind,id));
    assert.equal(button.disabled,false);
    assert.equal(errors.length,0);
  }
});

test('denied Task, removed recording and changed selection never navigate',async()=>{
  for(const kind of ['run','recording','report']){
    const {context,calls}=fixture();
    if(kind==='run')context.readReopenedTask=async()=>{throw Error('denied')};
    if(kind==='recording')context.tool=async()=>({...retained,poseRecording:null});
    if(kind==='report')context.tool=async()=>{context.openGeneration++;return retained};
    await context.openRetainedOntology(retained,kind,kind==='run'?run:kind==='report'?report:recording,{disabled:false});
    assert.equal(calls.some(call=>call[0]==='ui/open-link'),false);
  }
});

test('live Task ontology uses the verified status and preserves Task navigation',async()=>{
  const {context,calls}=fixture();
  await context.openLiveOntology(context.currentTask,{hidden:false,disabled:false});
  assert.equal(calls[0][0],'read-status');
  assert.equal(calls[1][0],'ai.veoveo/app-location');
  assert.equal(calls[1][1].arguments.view,'task');
  assert.equal(calls[1][1].arguments.task,run);
  assert.equal(calls[2][1].url,context.ontologyCatalogUrl('run',run));
  const stale=fixture();
  stale.context.readReopenedTask=async()=>{stale.context.openGeneration++;return {taskId:run}};
  await stale.context.openLiveOntology(stale.context.currentTask,{hidden:false,disabled:false});
  assert.equal(stale.calls.length,0);
});
