import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import vm from 'node:vm';

const viewerPath=process.env.SIM_REPO_VIEWER_JS;
const hostPath=process.env.SIM_HUB_APP_HOST_JS;
// Explicit cross-component source fixture. Normal UI checks need no external repositories.
test('native Hub query notification and native Repo Files retain the exact historical library pin',
 {skip:!viewerPath||!hostPath},async()=>{
 const repository='ab'.repeat(16),revision='cd'.repeat(32);
 const url=new URL(`/apps/repo/activity?repository=${repository}&branch=%40${revision}&revision=${revision}`,'https://hub.example');
 const host=fs.readFileSync(hostPath,'utf8');
 const notification=host.match(/if \(window\.location\.search\) \{\s*notify\("ui\/notifications\/tool-input", \{\s*arguments: Object\.fromEntries\(new URLSearchParams\(window\.location\.search\)\),\s*\}\);\s*\}/)?.[0];
 assert.ok(notification,'native Hub must propagate App query arguments');
 let message;vm.runInNewContext(notification,{window:{location:{search:url.search}},URLSearchParams,notify:(method,params)=>{message={method,params}}});
 assert.equal(message.params.arguments.branch,'@'+revision);assert.equal(message.params.arguments.revision,revision);
 const viewer=fs.readFileSync(viewerPath,'utf8');
 const start=viewer.indexOf('window.addEventListener("message", async (event) => {',viewer.indexOf('An address the page was opened at'));
 assert.ok(start>=0);const end=viewer.indexOf('\n  });',start)+6;
 let listener;const parent={},state={pushes:[]},context=vm.createContext({state,window:{parent,addEventListener:(_name,callback)=>{listener=callback}},load:async()=>{},render(){}});
 vm.runInContext(viewer.slice(start,end),context);await listener({source:parent,data:message});
 assert.equal(state.repository.id,repository);assert.equal(state.branch,'@'+revision);assert.equal(state.selected,repository+'\0'+revision);
 const branch=viewer.match(/filesBranch:\s*(\(\) => state\.branch \|\| "main")/)?.[1];assert.ok(branch);
 const filesBranch=vm.runInContext('('+branch+')',context);
 let adapter;const calls=[];
 vm.runInNewContext(fs.readFileSync(path.join(path.dirname(viewerPath),'repositories.js'),'utf8'),{
  veoveoViewer:{filesBranch,moves(){},inRepository(){}},
  veoveoGallery:factory=>{adapter=factory({go(){},tool:async(name,args)=>{calls.push({name,args});return {items:[],pictures:[]}}})},
  clearTimeout,setTimeout,encodeURIComponent,
 });
 await adapter.list({at:{repository:{id:repository},folders:[]}});
 // Entering another folder after source head advances still consumes the pinned selector.
 await adapter.list({at:{repository:{id:repository},folders:['robots','unitree']}});
 assert.equal(calls.length,2);assert.ok(calls.every(call=>call.name==='browse'&&call.args.branch==='@'+revision));
 assert.equal(calls[1].args.path,'robots/unitree');
});
