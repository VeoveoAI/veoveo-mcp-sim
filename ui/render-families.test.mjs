import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import vm from 'node:vm';

const html = fs.readFileSync(new URL('../crates/veoveo-mcp-sim/assets/runs.html', import.meta.url), 'utf8');
const comparison = fs.readFileSync(new URL('../crates/veoveo-mcp-sim/assets/comparison.js', import.meta.url), 'utf8');
const script = html.match(/<script>([\s\S]*)<\/script>/)[1].replace('/* SIM_COMPARISON_CODE */', comparison);

// Small DOM/transport fixture executes the actual complete review controller.
// It proves rendering and scopes, not browser layout, native physics, or encoding.
class Element {
  constructor(tag) { this.tagName = tag; this.children = []; this.style = {}; this.dataset = {}; this.attributes = {}; this.ownText = ''; this.paused = true; this.readyState = 1; this.duration = 30; this.currentTime = 0; }
  set textContent(value) { this.ownText = String(value); this.children = []; }
  get textContent() { return this.ownText + this.children.map(child => child.textContent ?? String(child)).join(''); }
  get childNodes() { return this.children; }
  append(...children) { this.children.push(...children); }
  replaceChildren(...children) { this.children = []; this.ownText = ''; this.append(...children); }
  setAttribute(key, value) { this.attributes[key] = String(value); }
  addEventListener() {}
  scrollIntoView() {}
  play() { this.paused = false; return Promise.resolve(); }
  pause() { this.paused = true; }
  querySelectorAll(selector) {
    const matches = element => selector.startsWith('.') ? element.className?.split(' ').includes(selector.slice(1)) : element.tagName === selector;
    const all = [];
    for (const child of this.children) if (child instanceof Element) { if (matches(child)) all.push(child); all.push(...child.querySelectorAll(selector)); }
    return all;
  }
  querySelector(selector) { return this.querySelectorAll(selector)[0] ?? null; }
}
function fixture(family, { ownOrigin = true, paired = false, deniedAssets = false } = {}) {
  const mission = family === 'training'
    ? { status: 'interrupted', completedIterations: '0', observations: [], unreportedLearnerTailKnown: false }
    : { status: 'completed', physicsDtNs: 5000000, completedPhysicsSteps: '3000', observations: ['stand','forward','turn','stop'].map((action,index) => ({ sequence:index+1, action, outcome:'completed', completedPhysicsSteps:750, positionM:[index*.2,0,.32], semanticRate:`observe/${action}/pass`, displacementAlongStartM:index*.2 })) };
  const report = { report:'fixture-report', createdAt:'2026-11-24T06:00:00Z', replayArguments:{ scenario:`scenarios/${family === 'training' ? 'train-a1' : 'locomotion'}.json` }, document:{ physical:{ mission, recording:{status:family === 'training'?'not_requested':'complete'} }, outputs:family === 'training'?{}:{video:{artifact:'fixture-video'}}, replay:{arguments:{scenario:`scenarios/${family === 'training'?'train-a1':'locomotion'}.json`}} } };
  const assets = { selection: family === 'training' ? { missionName:'Native A1 learning',robot:{name:'Unitree A1',viewUri:'/model'},nativeEnvironment:{numEnvs:256,seed:17,maxIterations:25} } : { missionName:'Go2 locomotion gates',robot:{name:'Unitree Go2',viewUri:'/model'},scene:{name:'Open Court',viewUri:'/scene'} }, video:family === 'training'?null:{viewUri:'/private-video'},reviewUri:'https://sim.example/review/fixture-report' };
  const history = { point:'native:0',package:{name:family},document:{source:{key:family},frames:[]} };
  const bootstrap = { report,assets:deniedAssets?null:assets,history,hubOrigin:'https://hub.example',media:family === 'training'?null:{video:'/review/fixture-report/video',cues:[]} };
  if (paired) bootstrap.comparison = {...bootstrap,report:{...report,report:'second-fixture',createdAt:'2026-11-24T06:01:00Z'}};
  const body = new Element('body'), ids = new Map();
  for (const id of ['refresh','library','error','task','cancel','task-status','task-detail','reports','page-status','more','report-id','open','inspection']) { const n=new Element(id==='inspection'?'article':'div');n.id=id;ids.set(id,n); }
  const nav = new Element('header');nav.className='app-nav';const sidebar=new Element('aside');sidebar.className='sidebar';sidebar.append(ids.get('reports'));const layout=new Element('div');layout.className='layout';layout.append(sidebar,ids.get('inspection'));body.append(nav,layout,...[...ids.values()].filter(n=>!['reports','inspection'].includes(n.id)));
  if(ownOrigin){const data=new Element('script');data.textContent=JSON.stringify(bootstrap);ids.set('sim-review-data',data);}
  const document = { body,getElementById:id=>ids.get(id)??null,createElement:tag=>new Element(tag),createElementNS:(_,tag)=>new Element(tag),createTextNode:text=>({textContent:String(text)}),querySelector:s=>body.querySelector(s),querySelectorAll:s=>body.querySelectorAll(s) };
  const calls=[], initialTitles=[], selectedHistories=[];let messageHandler;
  const parent={postMessage(message){
    if(message.id===undefined)return;
    const respond=result=>queueMicrotask(()=>messageHandler({source:parent,data:{jsonrpc:'2.0',id:message.id,result}}));
    if(message.method==='ui/initialize'){respond({});return;}
    if(message.method!=='tools/call'){respond({});return;}
    const {name}=message.params;calls.push(name);let value;
    if(name==='list_runs')value={reports:[{report:report.report,scenario:report.replayArguments.scenario,outcome:mission.status,createdAt:report.createdAt}],nextCursor:null};
    else if(name==='inspect_run')value=report;
    else if(name==='inspect_assets'){initialTitles.push(ids.get('inspection').querySelector('h1')?.textContent);if(deniedAssets){respond({isError:true,content:[{text:'Current source unavailable'}]});return;}value=assets;}
    else if(name==='inspect_history')value=history;
    respond({structuredContent:value,content:[]});
  }};
  const context = vm.createContext({ document,parent,URL,Intl,console,queueMicrotask,setTimeout,clearTimeout,setInterval:()=>1,clearInterval(){},performance:{now:()=>0},requestAnimationFrame:callback=>callback(),ResizeObserver:class{observe(){}},addEventListener:(name,callback)=>{if(name==='message')messageHandler=callback;},location:{href:'https://sim.example/review/fixture-report',assign(){},reload(){}},window:{open(){},history:{replaceState(){}},SimNativeHistory:{close(){},show:(_element,data)=>selectedHistories.push(data),choose(){}}} });
  vm.runInContext(script,context);
  return {ids,body,calls,initialTitles,selectedHistories};
}
async function settle(){for(let i=0;i<6;i++)await new Promise(resolve=>setImmediate(resolve));}
for(const family of ['motion','training']) test(`actual opaque App renders ${family} before optional assets and finishes admission`,async()=>{
  const app=fixture(family,{ownOrigin:false});await settle();
  assert.equal(app.ids.get('error').textContent,'');
  assert.deepEqual(app.initialTitles,[family==='training'?'Train A1':'Locomotion']);
  assert.ok(app.calls.includes('inspect_assets'));assert.ok(app.calls.includes('inspect_history'));
  assert.equal(app.selectedHistories.length,1);
  assert.doesNotMatch(app.ids.get('inspection').textContent,/Checking (recording|checkpoint) access/);
  assert.match(app.ids.get('reports').textContent,family==='training'?/Train A1/:/Locomotion/);
  assert.match(app.ids.get('inspection').textContent,family==='training'?/0 confirmed learning iterations/:/15.0 simulated seconds/);
});
test('actual own-origin motion review reaches real player and measured map scope',async()=>{
  const app=fixture('motion');await settle();assert.equal(app.ids.get('error').textContent,'');
  assert.equal(app.ids.get('inspection').querySelectorAll('video').length,1);
  assert.equal(app.ids.get('inspection').querySelectorAll('svg').length,1);
  assert.equal(app.selectedHistories.length,1);
});
test('actual comparison renders motion and training safely without a waypoint-only dependency',async()=>{
  for(const family of ['motion','training']){const app=fixture(family,{paired:true});await settle();
   assert.equal(app.ids.get('error').textContent,'');assert.match(app.ids.get('inspection').textContent,/Compare simulation runs/);
   assert.equal(app.selectedHistories.length,2);
  }
});
test('asset denial leaves authorized ordinary measurements and native history usable',async()=>{
  const app=fixture('motion',{ownOrigin:false,deniedAssets:true});await settle();
  assert.equal(app.ids.get('error').textContent,'');assert.match(app.ids.get('inspection').textContent,/not currently accessible/);
  assert.match(app.ids.get('inspection').textContent,/15.0 simulated seconds/);assert.equal(app.selectedHistories.length,1);
});
