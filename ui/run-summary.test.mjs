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


test('ordinary motion names its actual commands without inventing waypoints',()=>{
 const motion={status:'completed',physicsDtNs:5000000,completedPhysicsSteps:'3000',observations:['stand','forward','turn','stop'].map(action=>({action,outcome:'completed'}))};
 assert.equal(describe(motion,{robot:{name:'Go2'}}),'Go2 completed stand, forward, turn, and stop in 15.0 simulated seconds.');
 const failed={...motion,status:'failed',completedPhysicsSteps:'1600',observations:[{action:'stand',outcome:'completed',semanticRate:'observe/stand/pass'},{action:'forward',outcome:'completed',semanticRate:'observe/forward/fail'}]};
 assert.equal(describe(failed,{robot:{name:'Go2'}}),'Go2 did not meet the forward criterion after 8.0 simulated seconds.');
});

test('native training counts completed iterations and never calls a checkpoint a passed controller',()=>{
 const trained={status:'completed',completedIterations:'25',trainingInputs:{numEnvs:256},observations:[{action:'train',outcome:'completed',iterations:25,lastNativeIteration:24}]};
 assert.equal(describe(trained,{robot:{name:'A1'}}),'The native learner completed 25 learning iterations. Its checkpoint is a candidate controller for a separate locomotion run.');
 assert.equal(describe({...trained,status:'cancelled',completedIterations:'7'}),'The learning run was cancelled after 7 confirmed learning iterations.');
 assert.equal(describe({...trained,status:'interrupted',completedIterations:'0',observations:[],unreportedLearnerTailKnown:false}), 'The learning run was interrupted with 0 confirmed learning iterations. Unreported learner work remains unknown.');
});

test('insufficient declared slow-upright dwell is distinct from a physical fall',()=>{
 const failed={status:'failed',physicsDtNs:5000000,completedPhysicsSteps:'1000',observations:[{action:'stand',outcome:'completed',semanticRate:'observe/stand/fail',uprightSlowDwellSteps:28,fell:false}]};
 const selection={robot:{name:'Unitree A1'},uprightSlowDwellPhysicsSteps:200};
 assert.equal(describe(failed,selection),'Unitree A1 failed the standing check at 5.0 simulated seconds. It had been upright and slow for 0.14 s of the required 1.00 s.');
 const fallen={...failed,observations:[{...failed.observations[0],outcome:'fall',fell:true}]};
 assert.equal(describe(fallen,selection),'Unitree A1 fell during the stand command after 5.0 simulated seconds.');
 assert.match(describe(failed,null),/did not meet the stand criterion/);
});


test('unknown cancelled work is not presented as zero simulated time',()=>{
 const unknown={status:'cancelled',physicsDtNs:5000000,completedPhysicsSteps:'0',observations:[],unreportedPhysicalTailKnown:false};
 assert.equal(context.simulationSeconds(unknown),null);
 assert.equal(context.clockMetrics(unknown,{status:'unavailable'})[0][0],'Unmeasured');
 assert.equal(context.clockMetrics(unknown,{status:'unavailable'})[1][0],'0');
 assert.equal(context.clockMetrics(unknown,{status:'unavailable'})[1][1],'accepted physics steps');
 const capture={capture:{actualPhysicsSteps:73,physicsDtNs:5000000}};
 assert.equal(context.clockMetrics(unknown,capture)[0][1],'native capture clock seconds');
 assert.equal(context.clockMetrics(unknown,capture)[0][0],'0.4');
 capture.capture.actualPhysicsSteps=0;
 assert.equal(context.clockMetrics(unknown,capture)[0][0],'0.0');
 const provedZero={...unknown,unreportedPhysicalTailKnown:true};
 assert.equal(context.simulationSeconds(provedZero),0);
 assert.equal(context.clockMetrics(provedZero,{})[0][0],'0.0');
 assert.equal(context.clockMetrics(completed,{})[0][0],'23.9');
 const partial={...completed,status:'cancelled'};
 assert.equal(context.clockMetrics(partial,{capture:{actualPhysicsSteps:4800,physicsDtNs:5000000}})[3][0],'24.00');
 assert.equal(context.clockMetrics(partial,{})[0][1],'accepted simulated seconds');
});


test('one measured physics tick stays nonzero while unknown elapsed work remains unmeasured',()=>{
 const measured={status:'cancelled',physicsDtNs:5000000,completedPhysicsSteps:'1',unreportedPhysicalTailKnown:true,
  observations:[{sequence:1,waypoint:'a',outcome:'cancelled',completedPhysicsSteps:1}]};
 assert.equal(context.clockMetrics(measured,{capture:{actualPhysicsSteps:1,physicsDtNs:5000000}})[0][0],'0.005');
 assert.equal(describe(measured),'The run was cancelled during the A leg after 0.005 simulated seconds.');
 const unknown={...measured,completedPhysicsSteps:'0',observations:[],unreportedPhysicalTailKnown:false};
 assert.equal(context.clockMetrics(unknown,{})[0][0],'Unmeasured');
 assert.equal(context.durationNumber(0.05),'0.05');
 assert.equal(context.durationNumber(0),'0.0');
 assert.equal(context.durationNumber(0.000000001),'0.000000001');
 assert.equal(context.durationNumber(23.9),'23.9');
 // Media samples are separate retained timestamps, not a rewritten semantic clock.
 const cue={observedTimeSeconds:0.005,videoTimeSeconds:0.05};
 assert.notEqual(context.durationNumber(cue.observedTimeSeconds),context.durationNumber(cue.videoTimeSeconds));
});


test('a failed forward check reports measured command travel without inventing the source criterion',()=>{
 const measured={status:'failed',physicsDtNs:5000000,completedPhysicsSteps:'1600',observations:[
  {action:'stand',outcome:'completed',semanticRate:'observe/stand/pass',completedPhysicsSteps:1000},
  {action:'forward',outcome:'completed',semanticRate:'observe/forward/fail',completedPhysicsSteps:600,displacementAlongStartM:0.047441}]};
 const text=describe(measured,{robot:{name:'Unitree Lite3'}});
 assert.equal(text,'Unitree Lite3 did not meet the forward criterion after 8.0 simulated seconds. It moved 0.047 m along its starting heading during 3.0 simulated seconds of that command.');
 assert.doesNotMatch(text,/0\.60|fell/);
});

// Synthetic retained episode readout, not a navigation-policy qualification.
test('native episode arrival names measured goal clock and distance without inventing waypoints',()=>{
 const episode={status:'completed',physicsDtNs:5000000,completedPhysicsSteps:'2884',observations:[{sequence:1,action:'navigate',outcome:'arrived',goalReached:true,goalDistanceM:.195,policyDecisions:721}]};
 assert.equal(describe(episode,{robot:{name:'Fixture biped'}}),'Fixture biped reached the goal in 14.42 simulated seconds. Distance from the goal center: 0.195 m.');
 assert.equal(describe({...episode,status:'failed',observations:[{...episode.observations[0],outcome:'timeout',goalReached:false}]},{robot:{name:'Fixture biped'}}),'Fixture biped exhausted the physics-step budget for navigate after 14.4 simulated seconds.');
 assert.doesNotMatch(describe({...episode,status:'failed'}),/reached the goal/);
});
