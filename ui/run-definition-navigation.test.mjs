import { test } from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import vm from 'node:vm';
const html=fs.readFileSync(new URL('../crates/veoveo-mcp-sim/assets/runs.html',import.meta.url),'utf8');
const context=vm.createContext({});
vm.runInContext(html.split('/* app-entry:start */')[1].split('/* app-entry:end */')[0],context);
const repository='ab'.repeat(16),revision='cd'.repeat(32),scenario='scenarios/locomotion.rhai';
function fixture(){
 const replay={repository,revision:'@'+revision,scenario};
 return {replayArguments:{...replay},document:{inputs:{project:{repository,revision,path:'/'}},replay:{tool:'sim__run',arguments:{...replay}}}};
}
test('saved definition identity must agree across admitted project and both immutable replay projections',()=>{
 const source=context.runDefinitionSource(fixture());
 assert.deepEqual(JSON.parse(JSON.stringify(source)),{repository,revision,scenario});
 const target=new URL(context.definitionUrl(source),'https://hub.example');
 assert.equal(target.pathname,'/apps/sim/runs');assert.equal(target.searchParams.get('view'),'projects');
 assert.equal(target.searchParams.get('revision'),revision);assert.equal(target.searchParams.has('branch'),false);
});
test('a moved branch, mismatched source, malformed path or absent identity never yields a definition link',()=>{
 for(const change of [
  value=>{value.replayArguments.revision='main';},
  value=>{value.document.inputs.project.repository='ef'.repeat(16);},
  value=>{value.document.inputs.project.revision='ef'.repeat(32);},
  value=>{value.document.inputs.project.path='another-root';},
  value=>{value.document.replay.arguments.repository='ef'.repeat(16);},
  value=>{value.document.replay.arguments.revision='@'+'ef'.repeat(32);},
  value=>{value.document.replay.arguments.scenario='scenarios/other.rhai';},
  value=>{value.replayArguments.scenario='../other.json';},
  value=>{delete value.document.inputs.project;},
  value=>{delete value.document.replay.arguments;},
  value=>{delete value.replayArguments.repository;},
 ]){const value=fixture();change(value);assert.equal(context.runDefinitionSource(value),null);}
});
test('omitted historical source is resolved only from its own verified input identity',()=>{
 const value=fixture();delete value.replayArguments.scenario;delete value.document.replay.arguments.scenario;
 assert.equal(context.runDefinitionSource(value),null);
 const path='scenarios/go2-inspection.json';
 value.document.inputs.files=[{logicalPath:path,sourcePath:path,source:{repository,revision}}];
 const source=context.runDefinitionSource(value);
 assert.equal(source.scenario,path);assert.equal(context.definitionUrl(source),null);
 value.document.inputs.files[0].source.revision='ef'.repeat(32);
 assert.equal(context.runDefinitionSource(value),null);
});
test('new omitted Rhai default uses retained selection and exact input rather than current defaults',()=>{
 const value=fixture();delete value.replayArguments.scenario;delete value.document.replay.arguments.scenario;
 const path='scenarios/go2-inspection.rhai';value.document.selection={scenario:{logicalPath:path}};
 value.document.inputs.files=[{logicalPath:path,sourcePath:path,source:{repository,revision}}];
 assert.equal(context.runDefinitionSource(value).scenario,path);
 value.document.inputs.files=[];assert.equal(context.runDefinitionSource(value),null);
});
if(process.env.SIM_REPORT_JSON)test('the real retained legacy report opens its own exact source without shipping private fixture identities',()=>{
 const document=JSON.parse(fs.readFileSync(process.env.SIM_REPORT_JSON,'utf8'));
 const source=context.runDefinitionSource({document,replayArguments:document.replay.arguments});
 assert.ok(source);assert.equal(source.repository,document.inputs.project.repository);
 assert.equal(source.revision,document.inputs.project.revision);
 assert.equal(source.scenario,document.replay.arguments.scenario??'scenarios/go2-inspection.json');
});

test('empty-branch native Files link uses the selected immutable revision and refuses malformed pins',()=>{
 const url=new URL(context.projectFilesUrl({repository,revision}),'https://hub.example');
 assert.equal(url.pathname,'/apps/repo/activity');
 assert.deepEqual(Object.fromEntries(url.searchParams),{view:'files',repository,branch:'@'+revision,revision});
 for(const pin of [null,{}, {repository,revision:'main'}, {repository:'../other',revision}, {repository,revision:'https://elsewhere.invalid/'}])assert.equal(context.projectFilesUrl(pin),null);
});
