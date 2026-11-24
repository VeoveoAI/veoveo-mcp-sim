import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import vm from 'node:vm';
const html=fs.readFileSync(new URL('../crates/veoveo-mcp-sim/assets/runs.html',import.meta.url),'utf8');
const context=vm.createContext({});
vm.runInContext(html.match(/^function human\(.*$/m)[0] + html.split('/* run-launch:start */')[1].split('/* run-launch:end */')[0],context);
// Discovery DTO fixtures test selection and disclosure, not media grants or physics.
test('default selection chooses the newest already-readable recording regardless of outcome',()=>{
 const train={report:'newest',outcome:'completed',recordingAvailable:false};
 for(const outcome of ['failed','cancelled','interrupted','completed']){
  const recorded={report:'latest-recorded',outcome,recordingAvailable:true};
  assert.equal(context.preferredReport([train,recorded,{report:'older-recorded',recordingAvailable:true}]),recorded);
 }
 assert.equal(context.preferredReport([train,{report:'unreadable-video',recordingAvailable:false}]),train);
 assert.equal(context.preferredReport([]),null);
});
test('unselected rows use only available metadata while selected names come from loaded verified assets',()=>{
 const item={scenario:'scenarios/locomotion.json'};
 assert.equal(context.rowTitle(item,null),'Locomotion');
 assert.equal(context.rowTitle({...item,participant:'Unitree A1'},null),'Unitree A1 · Locomotion');
 assert.equal(context.rowTitle(item,{robot:{name:'Unitree A1'},scene:{name:'Open Court'},projectName:'Bioma team'}),
  'Unitree A1 · Open Court · Locomotion · Bioma team');
});

test('implicit list actions carry only a currently admitted canonical recording trial',()=>{
 const calls=[];context.selectReport=(...args)=>calls.push(args);
 for(const item of [
  {report:'only-two',recordingAvailable:true,recordingTrial:'trial-0002'},
  {report:'all-four',recordingAvailable:true,recordingTrial:'trial-0000'},
  {report:'none',recordingAvailable:false,recordingTrial:'trial-0002'},
  {report:'ordinary',recordingAvailable:true},
  {report:'invalid',recordingAvailable:true,recordingTrial:'trial-0004'},
 ])context.selectListedReport(item);
 assert.deepEqual(calls,[['only-two','trial-0002'],['all-four','trial-0000'],['none',undefined],['ordinary',undefined],['invalid',undefined]]);
});
