import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import vm from 'node:vm';
const html=fs.readFileSync(new URL('../crates/veoveo-mcp-sim/assets/runs.html',import.meta.url),'utf8');
const source=html.split('/* run-narrative:start */')[1].split('/* run-narrative:end */')[0];
const context=vm.createContext({});
vm.runInContext(source,context);
const describe=context.describeRun;
// Readout fixtures check report interpretation. They do not exercise physics.
const completed={status:'completed',physicsDtNs:5000000,completedPhysicsSteps:'4780',observations:[{waypoint:'a',outcome:'arrived'},{waypoint:'b',outcome:'arrived'},{waypoint:'dock',outcome:'arrived'}]};
test('completed narrative derives the recorded 5ms clock and actual ordered arrivals',()=>{
 assert.equal(describe(completed,{robot:{name:'Go2'}}),'Go2 visited A, visited B, and returned to dock in 23.9 simulated seconds.');
});
test('cancelled and timed-out partial runs are described as those outcomes',()=>{
 assert.equal(describe({...completed,status:'cancelled',completedPhysicsSteps:'2545',observations:[{waypoint:'a',outcome:'arrived'},{waypoint:'b',outcome:'cancelled'}]},{robot:{name:'Go2'}}),'The run was cancelled during the B leg after 12.7 simulated seconds.');
 assert.equal(describe({...completed,status:'failed',completedPhysicsSteps:'200',observations:[{waypoint:'a',outcome:'timeout'}]},{robot:{name:'Go2'}}),'Go2 exhausted the physics-step budget for A after 1.0 simulated seconds.');
});
test('missing observations do not imply the physical world stayed unchanged',()=>{
 assert.equal(describe({...completed,status:'cancelled',observations:[]}), 'The run was cancelled with no accepted physical observation retained.');
 assert.equal(describe(null),'The run ended without a retained physical result.');
});
if(process.env.SIM_REPORT_JSON)test('retained real report uses its actual quantities',()=>{
 const report=JSON.parse(fs.readFileSync(process.env.SIM_REPORT_JSON,'utf8'));
 assert.equal(describe(report.physical.mission,{robot:{name:'Go2'}}),'Go2 visited A, visited B, and returned to dock in 23.9 simulated seconds.');
});

test('the same route names another verified model and never assumes an unknown model is Go2',()=>{
 assert.equal(describe(completed,{robot:{name:'A1'}}),'A1 visited A, visited B, and returned to dock in 23.9 simulated seconds.');
 assert.equal(describe(completed,null),'The robot visited A, visited B, and returned to dock in 23.9 simulated seconds.');
});
