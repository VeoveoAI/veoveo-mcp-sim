import {test} from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import vm from 'node:vm';
const html=fs.readFileSync(new URL('../crates/veoveo-mcp-sim/assets/runs.html',import.meta.url),'utf8');
const source=html.split('/* cancelled-retention:start */')[1].split('/* cancelled-retention:end */')[0];
function fixture({pending=0,permanent=false,changeSelection=false,close=false}={}){
 const task={id:'current-owner-opaque-task'},calls=[],opened=[],messages=[],failures=[],buttons={cancel:{}};
 const context=vm.createContext({closed:false,controlsActive:true,cancelBusy:false,currentTask:task,openGeneration:7,retentionEpoch:0,retentionTimer:null,
  performance:{now:()=>0},$:id=>buttons[id]??null,rows:new Map(),
  request:async(method,args)=>{
   calls.push({method,args});
   if(method==='tasks/cancel'){
    if(permanent)throw Object.assign(Error('Current owner refused'),{data:{reason:'refused'}});
    if(pending-->0)throw Object.assign(Error('retention pending'),{data:{reason:'simulation_retention_pending'}});
   }
   return {status:'cancelled',statusMessage:'If published, read collection (exact Artifact name: simulation-019a5b30-0000-7000-8000-000000000001-report.json)'};
  },taskView(){},schedule(){},resultReport:()=>null,
  listing:async()=>context.rows.set('retained-cancel-report',{report:'retained-cancel-report',name:'simulation-019a5b30-0000-7000-8000-000000000001-report.json'}),
  open:async id=>opened.push(id),error:failure=>failures.push(failure.message),
  setTimeout(callback){if(changeSelection)context.openGeneration++;if(close)context.closed=true;queueMicrotask(callback);return 1;}});
 vm.runInContext(source,context);
 context.retentionStatus=text=>messages.push(text);
 return {context,task,calls,opened,messages,failures};
}
test('recognized pending retention automatically renews current native owner requests for the same Task',async()=>{
 const app=fixture({pending:2});await app.context.cancelAndRetain(app.task);
 assert.equal(app.calls.filter(call=>call.method==='tasks/cancel').length,3);
 assert.ok(app.calls.every(call=>call.args.taskId===app.task.id));
 assert.deepEqual(app.opened,['retained-cancel-report']);
 assert.match(app.messages.at(-1),/evidence is retained/);
 assert.deepEqual(app.failures,[]);
});
test('permanent denial, selection change or teardown never retries or opens foreign evidence',async()=>{
 for(const options of [{permanent:true},{pending:1,changeSelection:true},{pending:1,close:true}]){
  const app=fixture(options);await app.context.cancelAndRetain(app.task);
  assert.equal(app.calls.filter(call=>call.method==='tasks/cancel').length,1);
  assert.deepEqual(app.opened,[]);
 }
});
test('retention continuation is bounded and never retries another or uncaptured Task',async()=>{
 const app=fixture({pending:100});await app.context.cancelAndRetain(app.task);
 assert.equal(app.calls.filter(call=>call.method==='tasks/cancel').length,5);
 assert.deepEqual(app.opened,[]);
 assert.match(app.messages.at(-1),/has not finished loading/);
 const unrelated=fixture();await unrelated.context.cancelAndRetain({id:'not-the-owned-task'});
 assert.deepEqual(unrelated.calls,[]);
});

test('browsing, a reopened Task and a second simultaneous cancellation cannot issue another mutation',async()=>{
 const browse=fixture();browse.context.controlsActive=false;await browse.context.cancelAndRetain(browse.task);assert.deepEqual(browse.calls,[]);
 const reopened=fixture();reopened.task.reopened=true;await reopened.context.cancelAndRetain(reopened.task);assert.deepEqual(reopened.calls,[]);
 const app=fixture({pending:1});const one=app.context.cancelAndRetain(app.task),two=app.context.cancelAndRetain(app.task);await Promise.all([one,two]);
 assert.equal(app.calls.filter(call=>call.method==='tasks/cancel').length,2);
});
