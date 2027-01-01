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
  constructor(tag) { this.tagName = tag; this.children = []; this.style = {}; this.dataset = {}; this.attributes = {}; this.ownText = ''; this.hidden=false; this.paused = true; this.readyState = 1; this.duration = 30; this.currentTime = 0; this.scrollCalls = 0; }
  set textContent(value) { this.ownText = String(value); this.children = []; }
  get textContent() { return this.ownText + this.children.map(child => child.textContent ?? String(child)).join(''); }
  get childNodes() { return this.children; }
  append(...children) { for(const child of children)if(child instanceof Element)child.parentElement=this;this.children.push(...children); }
  prepend(...children) { for(const child of children)if(child instanceof Element)child.parentElement=this;this.children.unshift(...children); }
  remove(){if(this.parentElement)this.parentElement.children=this.parentElement.children.filter(child=>child!==this);this.parentElement=null;}
  replaceChildren(...children) { this.removedVideoCount=(this.removedVideoCount||0)+this.querySelectorAll('video').length;this.children = []; this.ownText = ''; this.append(...children); }
  setAttribute(key, value) { this.attributes[key] = String(value); }
  getAttribute(key) { return this.attributes[key]??null; }
  addEventListener(name,listener) { this.listeners??=new Map();const listeners=this.listeners.get(name)||[];listeners.push(listener);this.listeners.set(name,listeners); }
  emit(name) { for(const listener of this.listeners?.get(name)||[])listener({target:this}); }
  scrollIntoView() { this.scrollCalls++; }
  focus() { this.focused = true; }
  play() { this.paused = false; return Promise.resolve(); }
  pause() { this.paused = true; }
  load() { this.loadCalls=(this.loadCalls||0)+1;this.paused=true;this.error=null;this.readyState=0;this.currentTime=0;this.ended=false; }
  querySelectorAll(selector) {
    const matches = element => selector.startsWith('.') ? element.className?.split(' ').includes(selector.slice(1)) : element.tagName === selector;
    const all = [];
    for (const child of this.children) if (child instanceof Element) { if (matches(child)) all.push(child); all.push(...child.querySelectorAll(selector)); }
    return all;
  }
  querySelector(selector) { return this.querySelectorAll(selector)[0] ?? null; }
}
function fixture(family, { ownOrigin = true, appLocation = false, holdLocationReplace = false, paired = false, deniedAssets = false, historyFailures = 0, missingHistory = false, extraSources = 0, listing = null, explicitReport = false, recordedSelection = null, cancelPending = 0, cancelPermanent = false, taskTiming = false, unknownClock = false, trial = "trial-0002", gameAdverse = false, projectsFixture = false, projectPage = null, projectScenarios = null, noProjects = false, emptyProject = false, deniedDefinition = false, deniedProject = false, definitionFailure = null, sameBatch = false, grid = false, projectContext = false, projectPairs = false, failedProjection = null, relatedRuns = {}, library = null, beforeInitialize = [], holdRunRead = false, reportFailures = 0, reportFailureIds = [], reportPages = null, pointUnavailable = false, scenarioData = null, holdScenarioRead = false, nativeHeads = false, partialTrialMedia = false, noTrialMedia = false, defaultRecordingTrial = 'trial-0000', holdAssetsRead = false, definitionSource = null, unequalGrid = false, derivedPages = null, deniedDerived = false, holdDerivedRead = false, deniedDerivedCursor = null, mappedChoices = false, modelIdentity = null, modelPages = null, deniedModel = false, holdModelRead = false, withoutTrialHistory = null, ownAssetsWithoutReviewUri = false, locationPoint = null, missingComparisonMedia = null, semanticOnlySide = null, unavailablePointSide = null, missingStandaloneMedia = false, semanticOnlyStandalone = false, holdListing = false, scorelessTag = false, authoredMotion = false, bareEntry = false, activeBranch = "review", switchProviderOnOpen = false, oldDefinition = false, deniedDiscovery = false, holdProjectList = false, holdNextProjectPage = false, holdTimelineRead = false, modelThumbnail = null, canonicalReview = false, deferredAssets = false, holdNativeAssets = false, deniedNativeAssets = false, nexusOrigin = '', nexusAppOrigin = '', nexusCanRun = Boolean(nexusOrigin), nexusBrowserRun = nexusCanRun && Boolean(nexusAppOrigin), scenarioVehicles = null, nexusTimeline = null, nexusEconomy = undefined, nexusReportId = null, nexusRecording = null, nexusGeographic = undefined, nexusTaskInputReuse = {canApplyMove:true}, refuseFirstRerun = false, holdLaunch = false, liveFamily = null, deferWorkspaceFrames = false } = {}) {
  if(!ownOrigin&&!explicitReport&&!beforeInitialize.length&&(projectsFixture||holdProjectList))beforeInitialize=[{method:'ui/notifications/tool-input',params:{arguments:{view:'projects'}}}];
  const heldTimelineReads = [], heldOriginReads = [], heldNativeAssetReads = [], assetFetches = [];
  const nativeSelections = new Map();
  const mission = family === 'training'
    ? { status: 'interrupted', completedIterations: '0', observations: [], unreportedLearnerTailKnown: false }
    : { status: 'completed', physicsDtNs: 5000000, completedPhysicsSteps: '3000', observations: ['stand','forward','turn','stop'].map((action,index) => ({ sequence:index+1, action, outcome:'completed', completedPhysicsSteps:750, positionM:[index*.2,0,.32], semanticRate:`observe/${action}/pass`, displacementAlongStartM:index*.2 })) };
  if(unknownClock){mission.status='cancelled';mission.completedPhysicsSteps='0';mission.observations=[];mission.unreportedPhysicalTailKnown=false;}
  if(family==='navigation'){mission.resolvedWaypointsM={a:[2,0,0],b:[2,2,0],dock:[0,0,0]};mission.observations=['a','b','dock'].map((waypoint,index)=>({sequence:index+1,waypoint,outcome:'arrived',completedPhysicsSteps:1000,positionM:mission.resolvedWaypointsM[waypoint]}));}
  const report = { report:'fixture-report', createdAt:'2026-11-24T06:00:00Z', replayArguments:{ scenario:`scenarios/${family === 'training' ? 'train-a1' : 'locomotion'}.rhai` }, document:{ physical:{ mission, recording:{status:family === 'training'?'not_requested':'complete'} }, outputs:family === 'training'?{}:{video:{artifact:'fixture-video'}}, replay:{arguments:{scenario:`scenarios/${family === 'training'?'train-a1':'locomotion'}.rhai`}} } };
  if(nexusReportId)report.report=nexusReportId;
  if(nexusRecording)report.poseRecording=nexusRecording;
  if(nexusGeographic!==undefined)report.recordingGeographic=nexusGeographic;
  report.reviewUri='https://sim.example/review/'+report.report;
  if(recordedSelection)report.document.selection=recordedSelection;
  if(projectContext)report.document.inputs={project:{repository:'ab'.repeat(16),revision:'cd'.repeat(32)}};
  if(failedProjection)report.document=failedProjection;
  const assets = { selection: family === 'training' ? { missionName:'Native A1 learning',robot:{name:'Unitree A1',viewUri:'/model'},nativeEnvironment:{numEnvs:256,seed:17,maxIterations:25} } : { missionName:'Go2 locomotion gates',robot:{name:'Unitree Go2',viewUri:'/model'},scene:{name:'Open Court',viewUri:'/scene'} }, video:family === 'training'?null:{viewUri:'/private-video'},reviewUri:'https://sim.example/review/fixture-report' };
  const history = { point:'native:0',package:{name:family},document:{source:{key:family},frames:[]} };
  if(nexusTimeline){
   if(nexusTaskInputReuse!==null)report.taskInputReuse=nexusTaskInputReuse;
   const {nexusObservations,recordedPoint}=nexusTimeline;
   report.document={backend:'nexus',inputDigests:{world:{label:'Delivery'}},physical:{mission:{status:nexusObservations.length?'completed':'failed',
    lastTick:nexusTimeline.lastTick??551,observations:nexusObservations,point:recordedPoint}},outputs:{semanticSnapshot:{artifact:'fixture-snapshot'}}};
   if(nexusTimeline.taskId)report.document.taskId=nexusTimeline.taskId;
   if(nexusTimeline.reportSha256)report.sha256=nexusTimeline.reportSha256;
   if(nexusTimeline.nexusMeaning?.label)report.document.inputDigests.world.label=nexusTimeline.nexusMeaning.label;
   if(nexusTimeline.execution)report.document.execution=nexusTimeline.execution;
   if(nexusTimeline.continuationId)report.document.executables={nexusContinuation:nexusTimeline.continuationId};
   if(nexusEconomy!==undefined)report.document.physical.mission.nativeEconomy=nexusEconomy;
   else if(nexusTimeline.moveOffers)report.document.physical.mission.nativeEconomy={name:'warehouse',candidateSets:nexusTimeline.moveOffers.sets};
   if(nexusTimeline.forkOrigin)Object.assign(report.document,{forkOrigin:nexusTimeline.forkOrigin,parentReport:{artifact:nexusTimeline.parentReport}});
   Object.assign(history,{nexusMeaning:{label:"Delivery"}},nexusTimeline,{report:report.report});delete history.originReply;delete history.deferOrigin;delete history.denyOrigin;
  }
  assets.report=report.report;assets.unavailable=null;assets.trial=null;
  assets.relatedRuns=relatedRuns;
  assets.library=library;
  assets.selection.projectName = family==='training'?'Bioma native learner':'Alex authored source';
  assets.selection.seed = 27183;
  assets.selection.startHeadingDegrees = family==='training'?null:90;
  assets.selection.scenario={viewUri:'/exact/scenario'};
  const base='missions/'+(family==='training'?'training':'locomotion')+'/';
  const sourceFile=path=>({path:base+path,name:path.split('/').at(-1),sha256:'fixture-digest',viewUri:'/exact/'+path});
  const governing=[sourceFile('package.rhai'),sourceFile('ontologies/rules.rhai'),sourceFile('laws/rules.rhai'),sourceFile('scripts/strategy.rhai')];
  for(let index=0;index<extraSources;index++)governing.push(sourceFile(`scripts/additional-${index}.rhai`));
  governing.push(sourceFile('definitions.rhai'));
  assets.selection.governingMission={manifest:governing[0],files:governing};
  const bootstrap = { report,assets:deniedAssets?null:assets,history:missingHistory?null:history,hubOrigin:'https://hub.example',media:family === 'training'?null:{video:'/review/fixture-report/video',cues:[]} };
  if(failedProjection&&!report.document.physical){
    if(!report.document.outputs?.semanticSnapshot?.artifact)bootstrap.history=null;
    if(!report.document.outputs?.video?.artifact){bootstrap.media=null;assets.video=null;}
  }
  if(family==='game'){
    // Synthetic UI/report transport only. Native store, GPU media and browser
    // qualification are separate from this complete-controller DOM fixture.
    mission.completedPhysicsSteps='400';mission.unreportedPhysicalTailKnown=true;
    mission.sharedAdversePolicy='stop_all_trials_on_any_physical_adverse_outcome';
    const member=name=>({positionM:[name==='red'?-.2:.2,0,.32],fell:false,outOfBounds:false});
    mission.trials=[17,27183,31415,16180].map((seed,index)=>({trialId:`trial-000${index}`,seed,status:gameAdverse?'interrupted':'completed',physicsDtNs:5000000,completedPhysicsSteps:'400',playedRounds:'1',redScore:String(index+1),blueScore:String(4-index),point:{run:`recorded-trial-${index}`,step:4},observations:[{physical:{sequence:1,round:0,startPhysicsStep:0,endPhysicsStep:400,outcome:gameAdverse?'interrupted':'completed',red:{...member('red'),fell:gameAdverse&&index===1},blue:member('blue')},redSemanticRate:'observe/red/tag/tagged',blueSemanticRate:'observe/blue/tag/missed',separationM:.4}]}));
    delete mission.observations;
    report.document.selection={participants:{red:{name:'Source red model'},blue:{name:'Source blue model'}},scene:{logicalPath:'Pillars.usda'}};
    report.replayArguments.scenario='scenarios/tag-pillars.rhai';
    report.document.outputs={trials:mission.trials.map(row=>({trialId:row.trialId,video:{artifact:`movie-${row.trialId}`},frameTimeMap:{artifact:`map-${row.trialId}`}}))};
    report.document.physical.recording={trials:mission.trials.map(row=>({trialId:row.trialId,status:'finalized',capture:{actualPhysicsSteps:400,physicsDtNs:5000000}}))};
    assets.selection={...assets.selection,missionName:'Project proximity case',robot:{name:'Source red model',viewUri:'/source/red'},scene:{name:'Pillars',viewUri:'/source/arena'}};
    assets.participants={red:assets.selection,blue:{...assets.selection,robot:{name:'Source blue model',viewUri:'/source/blue'}}};assets.trial=trial;assets.reviewUri=`https://sim.example/review/fixture-report?trial=${trial}`;
    history.point=`native-${trial}:4`;history.recordedPoint=history.point;history.document={source:{key:'tag'},frames:[{exchange:{rate:{key:'tag/rate/observe/red/tag/tagged'}}},{exchange:{rate:{key:'tag/rate/observe/blue/tag/missed'}}}]};
    bootstrap.trial=trial;bootstrap.media={video:`/review/fixture-report/video?trial=${trial}`,cues:[{sequence:1,round:0,observedPhysicsStep:400,observedTimeSeconds:2,capturedPhysicsStep:400,capturedTimeSeconds:2,videoTimeSeconds:2}]};
  }
  if(deferredAssets){bootstrap.assets=null;bootstrap.assetsDeferred=true;}
  if(nativeHeads&&family==='game'){
   for(let index=0;index<4;index++)mission.trials[index].point={run:'run-'+String(index+1).padStart(32,'0'),step:4};
   mission.point=mission.trials[0].point;
   const head=mission.trials.find(row=>row.trialId===trial).point;
   history.report=report.report;history.point=head.run+':'+head.step;history.recordedPoint=history.point;
   history.ancestors=['run-'+('a'.repeat(32))+':0','run-'+('b'.repeat(32))+':1','run-'+('c'.repeat(32))+':2','run-'+('d'.repeat(32))+':3',history.point];
   history.timelines={segments:[]};history.package={name:'tag'};history.snapshot='fixture-snapshot';history.snapshotSha256='ab'.repeat(32);
   report.document.outputs.semanticSnapshot={artifact:history.snapshot,sha256:history.snapshotSha256};
   history.document.frames=[{exchange:{rate:{key:'tag/rate/choose/red/'+(mappedChoices?'tag':'advance')}}},{exchange:{rate:{key:'tag/rate/choose/blue/'+(mappedChoices?'tag':'hold')}}},...history.document.frames];
   for(const row of mission.trials)row.observations[0].requestPoints=history.ancestors.slice(1,3);
  }
  if (scorelessTag && family === 'game') {
   for (const row of mission.trials) {
    row.redScore = '0';
    row.blueScore = '0';
    row.observations[0].redSemanticRate = 'observe/red/tag/missed';
   }
   history.document.frames = history.document.frames.map(frame => ({
    exchange: {rate: {key: frame.exchange.rate.key.replace('/tag/tagged', '/tag/missed')}}
   }));
  }
  if(definitionSource){
   report.document.inputs={...report.document.inputs,project:{repository:definitionSource.repository,revision:definitionSource.revision,path:'/'}};
   report.replayArguments={...report.replayArguments,repository:definitionSource.repository,revision:'@'+definitionSource.revision};
   if(definitionSource.scenario==null)delete report.replayArguments.scenario;else report.replayArguments.scenario=definitionSource.scenario;
   report.document.replay={tool:'sim__run',arguments:{...report.replayArguments}};
  }
  if (paired) bootstrap.comparison = {...bootstrap,assets:{...assets,selection:{...assets.selection,projectName:'Bioma team source',seed:17,startHeadingDegrees:0}},report:{...report,report:'second-fixture',createdAt:'2026-11-24T06:01:00Z'}};
  if(paired&&family==='game'){
   const other=bootstrap.comparison;other.trial='trial-0001';
   if(sameBatch)other.report={...other.report,report:report.report};
   other.media={...other.media,video:'/review/'+other.report.report+'/video?trial=trial-0001'};
   other.history={...other.history,point:'native-trial-0001:4',recordedPoint:'native-trial-0001:4'};
  }
  if(authoredMotion&&family==='motion'){
   history.document.source.key='survey';
   history.ancestors=Array.from({length:9},(_,step)=>'run-'+'e'.repeat(32)+':'+step);
   history.point=history.ancestors[8];history.recordedPoint=history.point;
   history.document.frames=[];
   for(const [index,row] of mission.observations.entries()){
    row.semanticRate=row.action==='forward'?'survey/passage-recorded':'mission/'+row.action+'-recorded';
    row.acceptedPoint=history.ancestors[index*2+2];row.requestPoint=history.ancestors[index*2+1];
    history.document.frames.push({exchange:{rate:{key:'survey/rate/mission/'+row.action+'-chosen'}}},{exchange:{rate:{key:'survey/rate/'+row.semanticRate}}});
   }
   bootstrap.media.frames=[[0,0],[750,3.75],[1500,7.5],[2250,11.25],[3000,15]];
   bootstrap.media.framePeriodSeconds=.05;
   bootstrap.media.initialFrame={observedPhysicsStep:0,observedTimeSeconds:0,capturedPhysicsStep:0,capturedTimeSeconds:0,videoTimeSeconds:0};
   bootstrap.media.cues=mission.observations.map((row,index)=>({sequence:row.sequence,
    observedPhysicsStep:(index+1)*750,observedTimeSeconds:(index+1)*3.75,
    capturedPhysicsStep:(index+1)*750,capturedTimeSeconds:(index+1)*3.75,videoTimeSeconds:(index+1)*3.75,
    startFrame:{observedPhysicsStep:index*750,capturedPhysicsStep:index*750,videoTimeSeconds:index*3.75}}));
  }
  if(grid&&family==='game'){
   const movie=index=>`/review/fixture-report/video?trial=trial-000${index}`;
   bootstrap.trialsGrid=mission.trials.map((trial,index)=>({...bootstrap,comparison:undefined,trialsGrid:undefined,trial:trial.trialId,
    assets:{...assets,trial:trial.trialId},history:{...history,point:`native-${trial.trialId}:2`,recordedPoint:`native-${trial.trialId}:2`,ancestors:nativeHeads?[...history.ancestors.slice(0,4),trial.point.run+':'+trial.point.step]:[`native-${trial.trialId}:0`,`native-${trial.trialId}:1`,`native-${trial.trialId}:2`]},
    media:{...bootstrap.media,video:movie(index),frames:[[0,0],[400,2]],cues:[{sequence:1,round:0,observedPhysicsStep:400,observedTimeSeconds:2,capturedPhysicsStep:400,capturedTimeSeconds:2,videoTimeSeconds:2,startFrame:{observedPhysicsStep:0,observedTimeSeconds:0,capturedPhysicsStep:0,capturedTimeSeconds:0,videoTimeSeconds:0}}]},focusNativeStep:index===2?1:0}));
  }
  if(withoutTrialHistory!==null&&bootstrap.trialsGrid)bootstrap.trialsGrid[withoutTrialHistory].history=null;
  if(unequalGrid&&bootstrap.trialsGrid){
   const first=bootstrap.trialsGrid[0];
   mission.trials[0].observations[0].physical.endPhysicsStep=1;
   mission.trials[0].completedPhysicsSteps='1';
   first.media.frames=[[0,0],[1,.05]];
   first.media.cues=[{...first.media.cues[0],observedPhysicsStep:1,observedTimeSeconds:.005,capturedPhysicsStep:1,capturedTimeSeconds:.005,videoTimeSeconds:.05}];
   bootstrap.trialsGrid[2].media.frames=[[0,0],[100,.5]];
   bootstrap.trialsGrid[2].media.cues=[];
   bootstrap.trialsGrid[3].media=null;
  }
  if(pointUnavailable&&bootstrap.trialsGrid){
   bootstrap.trialsGrid[2]={...bootstrap.trialsGrid[2],media:null,history:null,focusNativeStep:null,pointUnavailable:true};
  }
  if(ownOrigin&&ownAssetsWithoutReviewUri)delete assets.reviewUri;
  if(paired&&family==='game'&&(missingComparisonMedia!==null||semanticOnlySide!==null||unavailablePointSide!==null)){const sides=[bootstrap,bootstrap.comparison];for(const side of sides)if(side.media)side.media.cues=side.media.cues.map(cue=>({...cue,round:0}));if(missingComparisonMedia!==null)sides[missingComparisonMedia].media=null;if(semanticOnlySide!==null){sides[semanticOnlySide].media=null;sides[semanticOnlySide].semanticOnly=true;}if(unavailablePointSide!==null){sides[unavailablePointSide].media=null;sides[unavailablePointSide].history=null;sides[unavailablePointSide].pointUnavailable=true;}}
  if(ownOrigin&&!paired&&!grid){if(missingStandaloneMedia)bootstrap.media=null;if(semanticOnlyStandalone){bootstrap.media=null;bootstrap.semanticOnly=true;}if(pointUnavailable){bootstrap.media=null;bootstrap.history=null;bootstrap.pointUnavailable=true;}}
  if(modelThumbnail)assets.selection.thumbnailDataUri=modelThumbnail;
  if(modelIdentity){assets.selection.robot={...assets.selection.robot,...modelIdentity};if(assets.participants)for(const role of ['red','blue'])assets.participants[role].robot={...assets.participants[role].robot,...modelIdentity};}
  const body = new Element('body'), ids = new Map();
  for (const id of ['sim-app','browse-toggle','run-filter','view-controls','control-view','control-context','control-back','scenario-entry-controls','retained-controls','control-warning','control-moves','nexus-placement','nexus-execution','nexus-execution-guidance','nexus-launch','nexus-url','nexus-start','nexus-rerun-context','nexus-new-run','nexus-live','earth-live','task-ontology','refresh','library','error','task','cancel','task-status','task-parent','task-native','live-moves','live-moves-panel','retention-status','task-report','task-detail','reports','page-status','more','report-id','open','inspection','view-projects','view-runs','project-repository','project-branch','project-scenarios','more-projects','more-definitions','project-inspection','project-view','run-view']) { const n=new Element(id==='inspection'?'article':'div');n.id=id;ids.set(id,n); }
  ids.get('project-view').hidden=/<section id="project-view"[^>]*\shidden(?:\s|>)/.test(html);
  Object.assign(ids.get('sim-app').dataset,{nexusOrigin,nexusAppOrigin,nexusRun:String(nexusCanRun),
    nexusBrowserRun:String(nexusBrowserRun)});
  const nav = new Element('header');nav.className='app-nav';const sidebar=new Element('aside');sidebar.className='sidebar';sidebar.append(ids.get('browse-toggle'),ids.get('run-filter'),ids.get('reports'));const layout=new Element('div');layout.className='layout';layout.append(sidebar,ids.get('inspection'));body.append(nav,layout,...[...ids.values()].filter(n=>!['reports','inspection','browse-toggle','run-filter'].includes(n.id)));
  if(ownOrigin){const data=new Element('script');data.textContent=JSON.stringify(bootstrap);ids.set('sim-review-data',data);}
  let workspaceFocus=false;const documentEvents=new Map(),workspaceFrames=[];
  const document = { body,hidden:false,hasFocus:()=>workspaceFocus,addEventListener:(name,listener)=>documentEvents.set(name,listener),documentElement:new Element('html'),getElementById:id=>ids.get(id)??null,createElement:tag=>new Element(tag),createElementNS:(_,tag)=>new Element(tag),createTextNode:text=>({textContent:String(text)}),querySelector:s=>body.querySelector(s),querySelectorAll:s=>body.querySelectorAll(s) };
  const projectCalls=[],heldTaskReads=[],heldLocationReplaces=[],pageTasks=new Set(),scheduledTaskPolls=[];
  const heldProjectLists=[];
  const heldModelReads=[];
  const heldListingReads=[],heldLaunches=[];
  const moveOffers=[];
  const workspaceEvents=new Map(),nativeChoices=[], nativeCalls=[], calls=[], initialTitles=[], selectedHistories=[], historySelectionCallbacks=[], reloads=[], openedReports=[],openedWindows=[],navigations=[], heldRunReads=[], heldScenarioReads=[],heldAssetReads=[],heldDerivedReads=[],readRequests=[];let messageHandler;
  const parent={postMessage(message){
    if(message.id===undefined)return;
    const respond=result=>queueMicrotask(()=>messageHandler({source:parent,data:{jsonrpc:'2.0',id:message.id,result}}));
    if(message.method==='ui/initialize'){for(const notification of beforeInitialize)messageHandler({source:parent,data:{jsonrpc:'2.0',...notification}});respond(appLocation?{hostCapabilities:{experimental:{'ai.veoveo/app-location':{}}}}:{});return;}
    if(message.method==='tasks/cancel'){
     nativeCalls.push(message);if(cancelPermanent||cancelPending-->0){queueMicrotask(()=>messageHandler({source:parent,data:{jsonrpc:'2.0',id:message.id,error:{code:-32603,message:cancelPermanent?'Current owner refused':'retention pending',data:cancelPermanent?{}:{reason:'simulation_retention_pending'}}}}));return;}respond({});return;
    }
    if(message.method==='resources/read'&&liveFamily){
     nativeCalls.push(message);
     const run=message.params.uri.split('/').at(-1);
     const status=liveFamily.statuses?.[run];
     if(status){respond({contents:[{uri:message.params.uri,text:JSON.stringify(status)}]});return;}
     const chosen=liveFamily.tasks?.[run]??(liveFamily.task?.taskId===run?liveFamily.task:null);
     if(chosen){
      const info=chosen._meta['ai.veoveo/sim-live'];
      const projected={run,state:'running',observations:info.uri,lastTick:info.lastTick,point:info.point,moves:info.moves,canApply:info.canApply,pollIntervalMs:chosen.pollIntervalMs};
      respond({contents:[{uri:message.params.uri,text:JSON.stringify(projected)}]});return;
     }
     queueMicrotask(()=>messageHandler({source:parent,data:{jsonrpc:'2.0',id:message.id,error:{code:-32002,message:'private Task'}}}));return;
    }
    if(message.method==='tasks/get'){nativeCalls.push(message);
     if(liveFamily){
      const chosen=liveFamily.tasks?.[message.params.taskId]??(liveFamily.task?.taskId===message.params.taskId?liveFamily.task:null);
      if(chosen&&pageTasks.has(message.params.taskId)&&liveFamily.holdTaskReads)heldTaskReads.push(()=>respond(chosen));
      else if(chosen&&pageTasks.has(message.params.taskId))respond(chosen);
      else queueMicrotask(()=>messageHandler({source:parent,data:{jsonrpc:'2.0',id:message.id,error:{code:-32602,message:'private Task'}}}));
      return;
     }
     respond({taskId:message.params.taskId,status:'cancelled',statusMessage:'exact Artifact name: simulation-019a5b30-0000-7000-8000-000000000001-report.json'});return;}
    if(message.method!=='tools/call'){
     if(['ui/open-link','ai.veoveo/app-location'].includes(message.method))nativeCalls.push(message);
     if(message.method==='ai.veoveo/app-location'&&holdLocationReplace){heldLocationReplaces.push(()=>respond({}));return;}
     respond({});return;
    }
    const {name}=message.params;calls.push(name);readRequests.push({name,args:message.params.arguments});let value;
    if(name==='list_projects'){
      const args=message.params.arguments;projectCalls.push({name,args});
      if(deniedDiscovery&&!args.repository){respond({isError:true,content:[{text:'Simulation project discovery is unavailable for this request.'}]});return;}
      if(deniedProject&&args.repository){respond({isError:true,content:[{text:'The selected project is unavailable or not readable for this request.'}]});return;}
      const repository='ab'.repeat(16), revision=(activeBranch==='variation'?(projectContext?'cd':'ef'):(projectContext?'ef':'cd')).repeat(32);
      assert.ok(!Object.hasOwn(args,'branch'));
      const project={repository,name:'Team source project',activeBranch,revision,provider:'workshop',deployment:'019a5b30-0000-7000-8000-000000000001'};
      if(!args.repository)value={repositories:noProjects?[]:projectContext?[{...project,repository:'ef'.repeat(16),deployment:'019a5b30-0000-7000-8000-000000000002',name:'Unrelated source'},project]:[project],scenarios:[]};
      else value={repositories:[],selected:switchProviderOnOpen?{...project,provider:"replacement"}:project,scenarios:emptyProject?[]:projectScenarios??['scenarios/locomotion.rhai']};
      if(projectPage)value=projectPage(args,value,project);
      if((holdProjectList&&!args.repository)||(holdNextProjectPage&&args.cursor!=null)){const held=value;heldProjectLists.push(()=>respond({structuredContent:held,content:[]}));return;}
      respond({structuredContent:value,content:[]});return;
    }
    if(name==='inspect_scenario'){
      const args=message.params.arguments;projectCalls.push({name,args});
      if(deniedDefinition||definitionFailure){respond({isError:true,content:[{text:definitionFailure||'The selected project or simulation source is unavailable or not readable for this request.'}]});return;}
      value=scenarioData??{source:args,launchContractCompatible:!oldDefinition,control:projectPairs?'virtual_tag':family==='training'?'train_velocity':'body_velocity',selections:projectPairs?{red:assets.selection,blue:{...assets.selection,robot:{...assets.selection.robot,name:'Source Blue robot'}}}:{robot:assets.selection},notices:[],library,ancestry:{mount:'upstream-mission',name:'Original source project',path:'missions/locomotion',viewUri:'/pinned/source/mission'}};
      if(holdScenarioRead){const captured=value;heldScenarioReads.push(()=>respond({structuredContent:captured,content:[]}));return;}
      respond({structuredContent:value,content:[]});return;
    }
    if(name==='list_scenario_vehicles'){
      const args=message.params.arguments;projectCalls.push({name,args});
      const data=typeof scenarioVehicles==='function'?scenarioVehicles(args.scenarioUrl):scenarioVehicles;
      const reply=data?{structuredContent:data,content:[]}:{isError:true,content:[{text:'private provider refusal'}]};
      if(holdScenarioRead){heldScenarioReads.push(()=>respond(reply));return;}
      respond(reply);return;
    }
    if(name==='compare_nexus_fork'){
     const tick=message.params.arguments.tick;
     const answer=tick!==undefined&&tick!==nexusTimeline.comparison.tick
      ?{isError:true,content:[{text:'the retained comparison is unavailable or not readable'}]}
      :{structuredContent:nexusTimeline.comparison,content:[]};
     if(nexusTimeline.deferComparison)void nexusTimeline.deferComparison.then(()=>respond(answer));
     else respond(answer);
     return;
    }
    if(name==='list_active_children'){respond({structuredContent:liveFamily.active,content:[]});return;}
    if(name==='retry_run_retention'){respond(liveFamily.retry(message.params.arguments));return;}
    if(name==='inspect_moves'){respond({structuredContent:liveFamily.offers,content:[]});return;}
    if(name==='apply_move'){
     if(message.params.arguments.point!==liveFamily.offers.point){respond({isError:true,content:[{text:'native head advanced'}]});return;}
     respond({structuredContent:{request:message.params.arguments,point:liveFamily.appliedPoint,effectiveTick:52},content:[]});return;
    }
    if(name==='inspect_fork_moves'){
     const result={structuredContent:nexusTimeline.moveOffers,content:[]};
     if(nexusTimeline.deferMoveOffers)nexusTimeline.deferMoveOffers.then(()=>respond(result));
     else respond(result);
     return;
    }
    if(name==='run'){nativeCalls.push(message);if(refuseFirstRerun){
     refuseFirstRerun=false;respond({isError:true,content:[{text:'The original Task source is unavailable; supply a fresh scenario URL'}]});return;
    }
     const id=liveFamily?.launchIds?.shift()??'current-owner-opaque-task';pageTasks.add(id);
     const reply=()=>respond({resultType:'task',taskId:id,pollIntervalMs:liveFamily?.launchDelay??500});
     if(holdLaunch)heldLaunches.push(reply);else reply();
     return;
    }
    if(name==='list_runs'&&message.params.arguments.model){
     if(deniedModel){respond({isError:true,content:[{text:'private source/provider details'}]});return;}
     const page=modelPages?.[message.params.arguments.cursor||'initial']??{reports:[],nextCursor:null};
     if(holdModelRead){heldModelReads.push(()=>respond({structuredContent:page,content:[]}));return;}
     respond({structuredContent:page,content:[]});return;
    }
    if(name==='list_runs'&&message.params.arguments.parentReport){
     if(deniedDerived||deniedDerivedCursor!==null&&message.params.arguments.cursor===deniedDerivedCursor){respond({isError:true,content:[{text:'private provider details must not be shown'}]});return;}
     const page=derivedPages?.[message.params.arguments.cursor||'initial']??{reports:[],nextCursor:null};
     if(holdDerivedRead){heldDerivedReads.push(()=>respond({structuredContent:page,content:[]}));return;}
     respond({structuredContent:page,content:[]});return;
    }
    if(name==='list_runs'){
     const page=reportPages?.[message.params.arguments.cursor?'next':'initial'];
     value={reports:page??(listing||(projectsFixture?[]:[{report:report.report,name:'simulation-019a5b30-0000-7000-8000-000000000001-report.json',scenario:report.replayArguments.scenario,outcome:mission.status,createdAt:report.createdAt}])),nextCursor:reportPages&&!message.params.arguments.cursor?'next-page':null};
     const respondPage=()=>respond(page===null?{isError:true,content:[{text:'private report list refusal'}]}
      :{structuredContent:value,content:[]});
     if(holdListing)heldListingReads.push(respondPage);else respondPage();
     return;
    }
    else if(name==='inspect_run'){
     const id=message.params.arguments.report, overrides=nexusTimeline?.comparisonReports;
     openedReports.push(id);
     value={...report,report:id,reviewUri:'https://sim.example/review/'+encodeURIComponent(id)+(nexusTimeline&&nexusRecording?'/3d':''),
      ...overrides?.[id]};
     const held=value,failed=reportFailures-->0||reportFailureIds.includes(id)||overrides?.[id]===null;
     const reply=()=>respond(failed?{isError:true,content:[{text:'report is unavailable or not readable by the caller; private provider diagnostic'}]}
      :{structuredContent:held,content:[]});
     if(holdRunRead){heldRunReads.push(reply);return;}
     reply();return;
    }
    else if(name==='inspect_assets'){initialTitles.push(ids.get('inspection').querySelector('h1')?.textContent);if(deniedAssets){respond({isError:true,content:[{text:'Current source unavailable'}]});return;}const requested=message.params.arguments.trial??(family==='game'?defaultRecordingTrial:null),askedReport=message.params.arguments.report;value=family==='game'?{...assets,report:askedReport,trial:requested,video:noTrialMedia||partialTrialMedia&&requested!=='trial-0002'?null:assets.video,reviewUri:'https://sim.example/review/'+askedReport+'?trial='+requested}:{...assets,report:askedReport};if(holdAssetsRead){const held=value;heldAssetReads.push(()=>respond({structuredContent:held,content:[]}));return;}}
    else if(name==='inspect_timeline'){if(message.params.arguments.includeEventOrigins&&nexusTimeline){
     const response=nexusTimeline.denyOrigin?{isError:true,content:[{text:'private evidence refusal'}]}:{structuredContent:{...history,eventOrigins:nexusTimeline.originReply},content:[]};
     if(nexusTimeline.deferOrigin)heldOriginReads.push(()=>respond(response));else respond(response);return;
    }if(holdTimelineRead){heldTimelineReads.push(()=>respond({structuredContent:history,content:[]}));return;}if(historyFailures-->0){respond({isError:true,content:[{text:'temporary provider-specific failure'}]});return;}value=history;if(nexusTimeline&&message.params.arguments.point){
     const point=message.params.arguments.point,index=history.ancestors.indexOf(point);
     value={...history,point,ancestors:history.ancestors.slice(0,index+1),
      document:{...history.document,frames:history.document.frames.slice(0,index)}};
    }if(nativeHeads&&family==='game'){const id=message.params.arguments.trial??'trial-0000',row=mission.trials.find(row=>row.trialId===id),point=row.point.run+':'+row.point.step;value={...history,point:message.params.arguments.point??point,recordedPoint:point,ancestors:[...history.ancestors.slice(0,4),point]};}}
    respond({structuredContent:value,content:[]});
  }};
  const context = vm.createContext({ document,parent,URL,URLSearchParams,Intl,console,AbortSignal,crypto:{randomUUID:()=>'4fde0aa1-a93c-4e30-8143-73da433ba923'},
    fetch:async(path,options)=>{
      assert.equal(ownOrigin,true,'opaque App must never fetch source/media directly');
      assetFetches.push({path,options});
      const response={ok:!deniedNativeAssets,json:async()=>({...assets,report:report.report,trial:family==='game'?trial:null})};
      if(holdNativeAssets)return new Promise(resolve=>heldNativeAssetReads.push(()=>resolve(response)));
      return response;
    },queueMicrotask,setTimeout:liveFamily?.manualPoll?((callback,ms)=>{if(ms>=500&&ms<=10000)scheduledTaskPolls.push(callback);return 1;}):taskTiming?((callback,ms)=>{if(ms>=1000&&ms<=10000)queueMicrotask(callback);return 1;}):setTimeout,clearTimeout,setInterval:()=>1,clearInterval(){},performance:{now:()=>0},requestAnimationFrame:callback=>{if(deferWorkspaceFrames)workspaceFrames.push(callback);else callback();},ResizeObserver:class{observe(){}},addEventListener:(name,callback)=>{if(name==='message')messageHandler=callback;else workspaceEvents.set(name,callback);},location:{href:paired&&family==='game'?`https://sim.example/review/fixture-report?trial=${trial}&compare=${sameBatch?'fixture-report':'second-fixture'}&compareTrial=trial-0001&comparePoint=old-point`:'https://sim.example/review/fixture-report'+(locationPoint?'?point='+encodeURIComponent(locationPoint):''),assign(url){navigations.push(url)},reload(){reloads.push(true)}},window:{open(...args){openedWindows.push(args)},history:{replaceState(){}},SimNativeHistory:{showMoves(_element,offers,apply,options){moveOffers.push({offers,apply,options})},close(element){nativeSelections.delete(element)},show:(element,data,_next,onSelect)=>{selectedHistories.push(data);nativeSelections.set(element,{step:data.focusStep??0,data,onSelect});historySelectionCallbacks.push(onSelect)},choose(element,step){nativeChoices.push({element,step});const selection=nativeSelections.get(element);if(selection){selection.step=step;if(selection.data.measuredTimeline)selection.onSelect?.({step,point:selection.data.ancestors[step]});}}}} });
  const inspectionTimers=new Set(),schedule=context.setTimeout;
  context.setTimeout=(callback,ms)=> {
    if(ms!==60000)return schedule(callback,ms);
    inspectionTimers.add(callback);
    return callback;
  };
  context.clearTimeout=timer=>{if(!inspectionTimers.delete(timer))clearTimeout(timer)};
  function minute(){
    const callbacks=[...inspectionTimers];inspectionTimers.clear();
    for(const callback of callbacks)callback();
    return callbacks.length;
  }
  vm.runInContext(script,context);
  // Most rendering cases request Recent runs explicitly; bare-entry cases
  // exercise the production Recent runs default without that host input.
  if(!ownOrigin&&!bareEntry&&!projectsFixture&&!beforeInitialize.length&&!explicitReport){
   messageHandler({source:parent,data:{jsonrpc:'2.0',method:'ui/notifications/tool-input',params:{arguments:{view:'runs'}}}});
  }
  if(explicitReport)messageHandler({source:parent,data:{jsonrpc:'2.0',method:'ui/notifications/tool-input',params:{arguments:{report:report.report,...(canonicalReview?{}:{view:'runs'})}}}});
  return {ids,body,calls,moveOffers,minute,selectDeployment:branch=>{activeBranch=branch;ids.get('refresh').onclick();},emitWindow:(name,event={})=>{if(name==='focus')workspaceFocus=true;if(name==='blur')workspaceFocus=false;return workspaceEvents.get(name)?.(event);},flushWorkspaceFrames:()=>workspaceFrames.splice(0).forEach(callback=>callback()),setHidden:hidden=>{document.hidden=hidden;documentEvents.get('visibilitychange')?.({});},releaseLocationReplace:()=>heldLocationReplaces.shift()?.(),pollTask:()=>scheduledTaskPolls.shift()?.(),releaseLaunch:()=>heldLaunches.shift()?.(),releaseTaskReads:()=>heldTaskReads.splice(0).forEach(reply=>reply()),nativeChoices,assetFetches,releaseNativeAssets:()=>heldNativeAssetReads.splice(0).forEach(reply=>reply()),currentNativeStep:element=>nativeSelections.get(element)?.step,currentNativeSteps:()=>[...nativeSelections.values()].map(selection=>selection.step),releaseTimelineReads:()=>heldTimelineReads.splice(0).forEach(reply=>reply()),releaseOriginReads:()=>heldOriginReads.splice(0).forEach(reply=>reply()),denyProjectDiscovery:()=>{deniedDiscovery=true;},releaseProjectLists:()=>heldProjectLists.splice(0).forEach(reply=>reply()),releaseListingReads:()=>heldListingReads.splice(0).forEach(reply=>reply()),releaseListingRead:index=>heldListingReads.splice(index,1).forEach(reply=>reply()),chooseNative:(index,event)=>historySelectionCallbacks[index]?.(event),readRequests,releaseModelReads:()=>heldModelReads.splice(0).forEach(reply=>reply()),projectCalls,initialTitles,selectedHistories,reloads,openedReports,nativeCalls,navigations,openedWindows,report,assetData:assets,historyData:history,sendNotification:(method,params)=>messageHandler({source:parent,data:{jsonrpc:'2.0',method,params}}),releaseRunReads:()=>heldRunReads.splice(0).forEach(reply=>reply()),releaseRunRead:(index=0)=>heldRunReads.splice(index,1).forEach(reply=>reply()),releaseScenarioReads:()=>heldScenarioReads.splice(0).forEach(reply=>reply()),releaseScenarioRead:()=>heldScenarioReads.shift()?.(),releaseAssetRead:(index=0)=>heldAssetReads.splice(index,1).forEach(reply=>reply()),releaseDerivedReads:()=>heldDerivedReads.splice(0).forEach(reply=>reply())};
}
async function settle(){for(let i=0;i<6;i++)await new Promise(resolve=>setImmediate(resolve));}
for(const family of ['motion','training']) test(`actual opaque App renders ${family} before optional assets and finishes admission`,async()=>{
  const app=fixture(family,{ownOrigin:false});await settle();
  assert.equal(app.ids.get('error').textContent,'');
  assert.deepEqual(app.initialTitles,[family==='training'?'Train A1':'Locomotion']);
  assert.ok(app.calls.includes('inspect_assets'));assert.ok(app.calls.includes('inspect_timeline'));
  assert.equal(app.selectedHistories.length,1);
  assert.doesNotMatch(app.ids.get('inspection').textContent,/Checking (recording|checkpoint) access/);
  assert.match(app.ids.get('reports').textContent,family==='training'?/Train A1/:/Locomotion/);
  assert.match(app.ids.get('inspection').textContent,family==='training'?/0 confirmed learning iterations/:/15.0 simulated seconds/);
});
test('actual own-origin motion review reaches real player and measured position scope',async()=>{
  const app=fixture('motion');await settle();assert.equal(app.ids.get('error').textContent,'');
  assert.equal(app.ids.get('inspection').querySelectorAll('video').length,1);
  assert.equal(app.ids.get('inspection').querySelectorAll('.motion-measurements').length,1);
  assert.equal(app.selectedHistories.length,1);
});
test('selected long model names retain their exact real preview and source links on both review origins',async()=>{
 for(const ownOrigin of [true,false]){
  const name='Authored_walkermodel_with_a_very_long_unbroken_name_'.repeat(4);
  const app=fixture('motion',{ownOrigin,modelIdentity:{name,path:'models/walker.usdc',viewUri:'/view/lore/exact/@pin/models/walker.usdc'},modelThumbnail:'data:image/png;base64,aW5lcnQtc3ludGhldGljLWZpeHR1cmU='});
  await settle();
  const card=app.ids.get('inspection').querySelector('.robot-context');
  assert.equal(card.querySelector('h2').textContent,name);
  if(!ownOrigin){
   const selectedRow=app.ids.get('reports').querySelectorAll('button').find(button=>button.attributes['aria-pressed']==='true');
   assert.equal(selectedRow.attributes['aria-label'],selectedRow.querySelector('strong').textContent);
   assert.equal(selectedRow.attributes.title,selectedRow.attributes['aria-label']);
  }
  assert.equal(card.querySelector('img').src,app.assetData.selection.thumbnailDataUri);
  assert.equal(card.querySelector('img').alt,name+' static source-model preview');
  assert.ok(card.querySelectorAll('button').some(button=>button.textContent==='Pinned USD model ↗'));
  assert.doesNotMatch(card.textContent,/Source-model preview unavailable|Pinned URDF/);
 }
 // Geometry is qualified in the real browser separately. These assertions keep
 // the explicit containment contract present in the actual shipped stylesheet.
 assert.match(html,/\.layout>\.sidebar[^}]*min-width:\s*0;\s*max-width:\s*100%/);
 assert.match(html,/\.run-item strong[^}]*overflow-wrap:\s*anywhere/);
 assert.match(html,/\.hero \.title\s*\{\s*flex:\s*1 1 0;/);
 assert.match(html,/\.run-list \.run-item strong\s*\{[^}]*-webkit-line-clamp:\s*2;/);
});
test('a 3D link without a thumbnail distinguishes presentation provenance from the pinned model',async()=>{
 const data=inspectedDefinition(),robot=data.selections.robot;
 robot.model={name:'unit.glb',viewUri:'/preview/unit.glb'};
 robot.presentationRevision='ef'.repeat(32);
 const app=fixture('motion',{ownOrigin:false,beforeInitialize:[{method:'ui/notifications/tool-result',params:{result:scenarioResult(data)}}]});
 await settle();
 const card=()=>app.ids.get('project-inspection').querySelector('.robot-context').textContent;
 assert.match(card(),/Orbit 3D model/);
 assert.match(card(),/Preview revision efefefefefef/);
 assert.doesNotMatch(card(),/Model preview unavailable/);
 assert.equal(app.ids.get('project-branch').value,'@'+data.source.revision);
 robot.model=null;
 app.sendNotification('ui/notifications/tool-result',{result:scenarioResult(data)});await settle();
 assert.match(card(),/Pinned URDF/);
 assert.match(card(),/Model preview unavailable/);
 assert.doesNotMatch(card(),/Preview revision|Orbit 3D model/);
});
test('unavailable portraits stay compact beside verified links and remain distinct from loading',async()=>{
 const app=fixture('motion',{ownOrigin:false,holdAssetsRead:true});
 await settle();
 let card=app.ids.get('inspection').querySelector('.robot-context');
 assert.match(card.querySelector('.robot-empty').textContent,/Reading the selected robot/);
 assert.doesNotMatch(card.textContent,/Model preview unavailable/);
 app.releaseAssetRead();await settle();
 card=app.ids.get('inspection').querySelector('.robot-context');
 assert.equal(card.querySelector('.robot-empty'),null);
 assert.match(card.className,/without-preview/);
 assert.match(card.textContent,/Model preview unavailable/);
 assert.ok(card.querySelectorAll('button').some(button=>button.textContent==='Pinned URDF ↗'));
 assert.match(html,/\.robot-context\.without-preview\s*\{\s*display:\s*block;?\s*\}/);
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

test('selected source names, declared seed/heading and actual governing links remain readable in the review',async()=>{
 const app=fixture('motion');await settle();const text=app.ids.get('inspection').textContent;
 assert.match(text,/Alex authored source/);assert.match(text,/Seed 27183/);assert.match(text,/Start heading 90°/);
 for(const label of ['Mission package','Ontology','Laws','Strategy'])assert.match(text,new RegExp(label));
 const source=app.ids.get('inspection').querySelector('.selected-source');
 assert.ok(source.querySelectorAll('button').some(button=>button.textContent==='Strategy'));
});
test('a temporary native history failure has a neutral local retry without remounting the report',async()=>{
 const app=fixture('motion',{ownOrigin:false,historyFailures:1});await settle();
 assert.match(app.ids.get('inspection').textContent,/Timeline did not load for this request/);
 assert.doesNotMatch(app.ids.get('inspection').textContent,/provider-specific|permission/);
 const retry=app.ids.get('inspection').querySelectorAll('button').find(button=>button.textContent==='Retry Timeline');
 assert.ok(retry);retry.onclick();await settle();assert.equal(app.selectedHistories.length,1);
 assert.equal(app.calls.filter(name=>name==='inspect_run').length,1);
 const reads=app.readRequests.filter(request=>request.name==='inspect_timeline').map(request=>request.args);
 assert.deepEqual(JSON.parse(JSON.stringify(reads)),[{report:app.report.report},{report:app.report.report}]);
});
test('own-origin missing history preserves video and offers an existing-page reload',async()=>{
 const app=fixture('motion',{missingHistory:true});await settle();
 assert.equal(app.ids.get('inspection').querySelectorAll('video').length,1);
 const retry=app.ids.get('inspection').querySelectorAll('button').find(button=>button.textContent==='Reload Timeline');
 assert.ok(retry);retry.onclick();assert.equal(app.reloads.length,1);
});

test('every verified package member remains navigable beyond the common shortcuts',async()=>{
 const app=fixture('motion',{extraSources:8});await settle();
 const source=app.ids.get('inspection').querySelector('.selected-source');
 assert.match(source.textContent,/All verified source \(13\)/);
 const links=source.querySelectorAll('button').map(button=>button.textContent);
 assert.ok(links.includes('scripts/additional-7.rhai'));assert.ok(links.includes('definitions.rhai'));
});
test('comparison distinguishes actual declared source inputs and leads with each real player',async()=>{
 const app=fixture('motion',{paired:true});await settle();const root=app.ids.get('inspection');
 for(const text of ['Alex authored source','Bioma team source','Seed 27183','Seed 17','Start heading 90°','Start heading 0°'])assert.ok(root.textContent.includes(text));
 for(const pane of root.querySelectorAll('.comparison-pane')){
  assert.ok(pane.children.indexOf(pane.querySelector('video'))<pane.children.indexOf(pane.querySelector('.comparison-narrative')));
 }
});

test('bare launch prefers a current recorded failure over a newer completed learner without scrolling',async()=>{
 const app=fixture('motion',{ownOrigin:false,listing:[
  {report:'newer-learning',scenario:'scenarios/train-a1.rhai',outcome:'completed',createdAt:'2026-11-24T06:02:00Z',recordingAvailable:false},
  {report:'fixture-report',scenario:'scenarios/locomotion.rhai',outcome:'failed',createdAt:'2026-11-24T06:01:00Z',recordingAvailable:true}]});
 await settle();assert.deepEqual(app.openedReports,['fixture-report']);
 assert.equal(app.ids.get('inspection').querySelector('h1').scrollCalls,0);
 assert.match(app.ids.get('reports').textContent,/Unitree Go2 · Open Court · Locomotion · Alex authored source/);
 assert.match(app.ids.get('reports').textContent,/Train A1/);
 assert.equal(app.calls.filter(name=>name==='inspect_assets').length,1);
 const play=app.ids.get('inspection').querySelectorAll('button').find(button=>button.textContent==='Review recording');
 assert.ok(play);assert.equal(play.className,'primary');
});
test('explicit pushed report remains selected despite another recorded candidate',async()=>{
 const app=fixture('motion',{ownOrigin:false,explicitReport:true,listing:[
  {report:'another-recording',scenario:'scenarios/another.rhai',outcome:'completed',createdAt:'2026-11-24T06:02:00Z',recordingAvailable:true},
  {report:'fixture-report',scenario:'scenarios/locomotion.rhai',outcome:'failed',createdAt:'2026-11-24T06:01:00Z',recordingAvailable:false}]});
 await settle();assert.deepEqual(app.openedReports,['fixture-report']);
});


test('body-velocity review shows compact measured positions without waypoint targets or arrival legends',async()=>{
 const app=fixture('motion');await settle();
 const view=app.ids.get('inspection');
 assert.match(view.querySelector('.motion-measurements').textContent,/Measured action-end positions/);
 assert.match(view.querySelector('.motion-measurements').textContent,/X 0.600 m · Y 0.000 m · Z 0.320 m/);
 assert.doesNotMatch(view.textContent,/arrival radius|Authored target|Numbered final observations/);
 assert.ok(view.querySelectorAll('button').find(button=>button.textContent==='Open composed USD ↗'));
});


test('retained selected input identity remains readable without granting its source or previews',async()=>{
 const app=fixture('motion',{deniedAssets:true,recordedSelection:{robot:{name:'Authored A1 label'}}});await settle();
 const view=app.ids.get('inspection');
 assert.match(view.querySelector('.run-identity').textContent,/Authored A1 label/);
 assert.doesNotMatch(view.textContent,/Unitree Go2/);
 assert.equal(view.querySelectorAll('button').filter(button=>button.textContent==='Pinned URDF ↗').length,0);
 assert.equal(app.selectedHistories.length,1);
});


test('navigation retains authored target markers and arrival-radius legend',async()=>{
 const app=fixture('navigation');await settle();
 const view=app.ids.get('inspection');
 assert.equal(view.querySelectorAll('svg').length,1);
 assert.match(view.textContent,/Authored target/);
 assert.match(view.textContent,/Numbered final observations/);
 assert.equal(view.querySelectorAll('.motion-measurements').length,0);
});





test('actual cancelled review does not invent zero elapsed physics from zero accepted observations',async()=>{
 const app=fixture('motion',{unknownClock:true});await settle();
 const metrics=app.ids.get('inspection').querySelector('.run-meta').textContent;
 assert.match(metrics,/Unmeasured elapsed physics time/);
 assert.match(metrics,/0 accepted physics steps/);
 assert.doesNotMatch(metrics,/0.0 simulated seconds/);
});


test('actual own-origin paired review binds the selected trial score seed movie and native head',async()=>{
 const app=fixture('game',{trial:'trial-0003'});await settle();
 assert.equal(app.ids.get('error').textContent,'');
 const text=app.ids.get('inspection').textContent;
 assert.match(text,/Red: Source red model/);assert.match(text,/Blue: Source blue model/);assert.match(text,/Pillars/);
 assert.match(text,/Seed 16180/);assert.match(text,/Red score 4 · Blue score 1/);
 assert.equal(app.ids.get('inspection').querySelector('video').src,'/review/fixture-report/video?trial=trial-0003');
 assert.equal(app.selectedHistories[0].recordedPoint,'native-trial-0003:4');
 const picker=app.ids.get('inspection').querySelector('select');assert.equal(picker.value,'trial-0003');picker.value='trial-0001';picker.onchange();
 assert.deepEqual(app.navigations,['/review/fixture-report?trial=trial-0001']);
});
test('a healthy sibling is interrupted without being relabeled as fallen and missing assets keep its score usable',async()=>{
 const healthy=fixture('game',{trial:'trial-0002',gameAdverse:true,deniedAssets:true});await settle();
 assert.equal(healthy.ids.get('error').textContent,'');
 const narrative=healthy.ids.get('inspection').querySelector('.narrative').textContent;
 assert.match(narrative,/trial was interrupted/);assert.doesNotMatch(narrative,/Red(?: \([^)]*\))? fell|Blue(?: \([^)]*\))? fell/);
 assert.match(healthy.ids.get('inspection').textContent,/Red score 3 · Blue score 2/);
 const adverse=fixture('game',{trial:'trial-0001',gameAdverse:true});await settle();
 assert.match(adverse.ids.get('inspection').querySelector('.narrative').textContent,/Red \(Source red model\) fell/);
 assert.doesNotMatch(adverse.ids.get('inspection').querySelector('.narrative').textContent,/Blue(?: \([^)]*\))? fell/);
});


test('Projects discards a late page after switching serving revisions',async()=>{
 const app=fixture('motion',{ownOrigin:false,projectsFixture:true,holdNextProjectPage:true,
  projectPage:(args,value)=>args.cursor!=null?{...value,scenarios:['late.rhai']}:args.repository?{...value,nextCursor:'one'}:value});
 app.ids.get('view-projects').onclick();await settle();
 const pending=app.ids.get('more-definitions').onclick();await settle();
 app.selectDeployment('variation');await settle();
 app.releaseProjectLists();await pending;await settle();
 const rows=app.ids.get('project-scenarios').children;
 assert.deepEqual(rows.map(row=>row.dataset.scenario),['scenarios/locomotion.rhai']);
 assert.equal(app.projectCalls.filter(c=>c.name==='inspect_scenario').at(-1).args.revision,'ef'.repeat(32));
});

test('Projects pages exact selections on demand and drops a cyclic result',async()=>{
 const token='opaque +/%=';
 const app=fixture('motion',{ownOrigin:false,projectsFixture:true,projectPage:(args,value,project)=>{
  if(args.cursor==null)return {...value,nextCursor:token};
  assert.ok(args.cursor===token||args.cursor==='next');
  if(!args.repository)return {repositories:[{...project,deployment:'second'}]};
  assert.equal(args.revision,project.revision);assert.equal(args.deployment,project.deployment);
  return {...value,scenarios:['other.rhai'],nextCursor:'next'};
 }});
 app.ids.get('view-projects').onclick();await settle();
 const projects=app.ids.get('more-projects'),definitions=app.ids.get('more-definitions');
 assert.equal(app.ids.get('project-scenarios').children.length,1);
 assert.equal(app.projectCalls.filter(c=>c.args.cursor!=null).length,0);
 await projects.onclick();await settle();
 assert.equal(app.ids.get('project-repository').children.length,2);
 assert.equal(projects.hidden,true);
 await definitions.onclick();await settle();
 assert.equal(app.ids.get('project-scenarios').children.length,2);
 await definitions.onclick();await settle();
 assert.equal(app.ids.get('project-scenarios').children.length,0);
 assert.match(app.ids.get('project-inspection').textContent,/Refresh projects/);
});

test('Projects opens a real source definition without any prior report and keeps its frozen branch revision',async()=>{
 const app=fixture('motion',{ownOrigin:false,projectsFixture:true});await settle();
 app.ids.get('view-projects').onclick();await settle();
 assert.equal(app.ids.get('project-view').hidden,false);
 assert.equal(app.ids.get('run-view').hidden,true);
 const text=app.ids.get('project-inspection').textContent;
 for(const label of ['Team source project','Unitree Go2','Open Court','Ontology','Strategy','Linked source ancestry','Original source project'])assert.ok(text.includes(label),label);
 assert.equal(app.openedReports.length,0);
 const requests=app.projectCalls.filter(call=>call.name==='inspect_scenario');
 assert.equal(requests.length,1);assert.equal(requests[0].args.revision,'cd'.repeat(32));assert.equal(requests[0].args.scenario,'scenarios/locomotion.rhai');
 app.selectDeployment('variation');await settle();
 assert.equal(app.projectCalls.filter(call=>call.name==='inspect_scenario').at(-1).args.revision,'ef'.repeat(32));
 assert.equal(app.ids.get('error').textContent,'');
 app.ids.get('view-runs').onclick();assert.equal(app.ids.get('run-view').hidden,false);
});
test('empty or refused project definitions keep normal navigation and never start physics',async()=>{
 for(const options of [{emptyProject:true},{deniedDefinition:true}]){
  const app=fixture('motion',{ownOrigin:false,projectsFixture:true,...options});await settle();
  app.ids.get('view-projects').onclick();await settle();
  assert.match(app.ids.get('project-inspection').textContent,options.emptyProject?/no current simulation entry points/:/unavailable or not readable/);
  assert.ok(!app.calls.includes('run'));assert.ok(!app.calls.includes('inspect_run'));
  if(options.emptyProject)assert.ok(!app.calls.includes('inspect_scenario'));
 }
});


test('same-batch comparison renders distinct trial scores movies native heads and direct links',async()=>{
 const app=fixture('game',{paired:true,sameBatch:true,trial:'trial-0003'});await settle();
 assert.equal(app.ids.get('error').textContent,'');
 const panes=app.ids.get('inspection').querySelectorAll('.comparison-pane');assert.equal(panes.length,2);
 assert.match(panes[0].textContent,/trial-0003 · seed 16180 · Red score 4/);
 assert.match(panes[1].textContent,/trial-0001 · seed 27183 · Red score 2/);
 assert.equal(panes[0].querySelector('video').src,'/review/fixture-report/video?trial=trial-0003');
 assert.equal(panes[1].querySelector('video').src,'/review/fixture-report/video?trial=trial-0001');
 assert.deepEqual(app.selectedHistories.map(history=>history.recordedPoint),['native-trial-0003:4','native-trial-0001:4']);
 const picker=panes[1].querySelector('select');picker.value='trial-0003';picker.onchange();assert.equal(app.navigations.length,0);
 picker.value='trial-0002';picker.onchange();const target=new URL(app.navigations[0]);
 assert.equal(target.searchParams.get('trial'),'trial-0003');assert.equal(target.searchParams.get('compareTrial'),'trial-0002');assert.equal(target.searchParams.get('compare'),'fixture-report');assert.equal(target.searchParams.has('comparePoint'),false);
 assert.ok(panes[0].querySelectorAll('button').some(button=>button.textContent==='Open this run ↗'));
});


test('four-trial grid keeps four real projection slots, applies explicit initial frame focus, and opens each native history',async()=>{
 const app=fixture('game',{grid:true,trial:'trial-0002'});await settle();
 assert.equal(app.ids.get('error').textContent,'');
 assert.match(app.ids.get('inspection').textContent,/Four recorded trials/);
 const panes=app.ids.get('inspection').querySelectorAll('.comparison-pane');assert.equal(panes.length,4);
 assert.equal(panes[2].querySelector('video').currentTime,2);
 for(const [index,pane]of panes.entries()){
  assert.match(pane.textContent,new RegExp(`trial-000${index}`));
  assert.equal(pane.querySelector('video').src,`/review/fixture-report/video?trial=trial-000${index}`);
  const disclosure=pane.querySelectorAll('details').find(element=>element.querySelector('summary')?.textContent==='Trial Timeline');
  if(index===2){assert.equal(disclosure,undefined);continue;}
  assert.ok(disclosure);disclosure.open=true;disclosure.ontoggle();
 }
 assert.deepEqual(app.selectedHistories.map(history=>history.recordedPoint).sort(),[0,1,2,3].map(index=>`native-trial-000${index}:2`));
 assert.equal(app.selectedHistories.find(history=>history.recordedPoint==='native-trial-0002:2').focusStep,1);
 const batch=app.ids.get('inspection').querySelector('.batch-timeline');assert.ok(batch);
 assert.ok(app.ids.get('inspection').children.indexOf(batch)<app.ids.get('inspection').children.findIndex(element=>element.className==='comparison-grid trial-grid'));
});


test('Projects opens the active provider for the recorded project with native participant labels',async()=>{
 const app=fixture('motion',{ownOrigin:false,projectContext:true,projectPairs:true});await settle();
 app.ids.get('view-projects').onclick();await settle();
 const deployment='019a5b30-0000-7000-8000-000000000001';
 assert.equal(app.ids.get('project-repository').value,deployment);
 const selected=app.projectCalls.find(call=>call.name==='list_projects'&&call.args.repository);
 assert.deepEqual(JSON.parse(JSON.stringify(selected.args)),{repository:'ab'.repeat(16),deployment,revision:'ef'.repeat(32)});
 assert.equal(app.ids.get('project-branch').value,'review');
 const text=app.ids.get('project-inspection').textContent;assert.match(text,/Red participant/);assert.match(text,/Blue participant/);
});
test('a retained null-physical failure surfaces its literal diagnostic without inventing a launch phase',async()=>{
 const actual=process.env.SIM_FAILED_REPORT_JSON?JSON.parse(fs.readFileSync(process.env.SIM_FAILED_REPORT_JSON,'utf8')):null;
 const document=actual?.document||actual||{physical:null,infrastructureError:'post-run path escaped its input root',outputs:{}};
 const app=fixture('motion',{failedProjection:document});await settle();
 const text=app.ids.get('inspection').textContent;
 assert.match(text,/Retained diagnostic: post-run path escaped its input root/);
 assert.match(text,/Read the retained report/);assert.doesNotMatch(text,/pre-launch|before the worker started/);
 assert.doesNotMatch(text,/0.0 simulated seconds/);
});

// Authorized DTO fixtures exercise the actual complete controller. Relation
// authorization and digest matching are covered in Rust, not by these labels.
test('paired review links only the independently projected walking reports beside each participant',async()=>{
 const app=fixture('game',{relatedRuns:{red:{title:'Red actual walk',outcome:'completed',createdAt:'2026-11-24T04:00:00Z',reviewUri:'/apps/sim/runs?report=red-walk'}}});await settle();
 const text=app.ids.get('inspection').textContent;
 assert.match(text,/Walking evidence: Red actual walk/);
 assert.doesNotMatch(text,/Blue actual walk|private provider/);
 const relation=app.ids.get('inspection').querySelector('.related-run');
 assert.ok(relation);assert.match(relation.textContent,/completed/);
});
test('historical reports still expose the original pinned inputs without a hosted rerun',async()=>{
 const app=fixture('motion',{ownOrigin:false,nexusOrigin:'https://hub.example'});await settle();
 assert.equal(app.report.replayArguments.scenario,'scenarios/locomotion.rhai');
 assert.equal(app.ids.get('inspection').querySelectorAll('button')
  .find(button=>button.textContent==='Run the pinned simulation again'),undefined);
 assert.equal(app.calls.includes('run'),false);
});
test('independent historical review has no inferred parent and explicit parent uses its authorized title',async()=>{
 const independent=fixture('motion');await settle();assert.equal(independent.ids.get('inspection').querySelector('.related-run'),null);
 const derived=fixture('motion',{relatedRuns:{parent:{title:'Actual selected parent',createdAt:'2026-11-24T04:00:00Z',reviewUri:'/apps/sim/runs?report=parent'}}});await settle();
 assert.match(derived.ids.get('inspection').textContent,/Parent run: Actual selected parent/);
});

test('readable pinned library is native navigation, while an unavailable library has no source link',async()=>{
 const library={repository:'ab'.repeat(16),revision:'cd'.repeat(32),path:'/',viewUri:'/apps/repo/activity?repository='+('ab'.repeat(16))+'&branch=%40'+('cd'.repeat(32))+'&revision='+('cd'.repeat(32))};
 const app=fixture('motion',{ownOrigin:false,library});await settle();
 const link=app.ids.get('inspection').querySelectorAll('button').find(button=>button.textContent==='Browse pinned robot and scene library ↗');
 assert.ok(link);await link.onclick();await settle();
 assert.equal(app.nativeCalls.find(call=>call.method==='ui/open-link').params.url,library.viewUri);
 const denied=fixture('motion');await settle();assert.equal(denied.ids.get('inspection').querySelector('.source-library'),null);
 const project=fixture('motion',{ownOrigin:false,projectsFixture:true,library});await settle();await project.ids.get('view-projects').onclick();await settle();
 await project.ids.get('project-scenarios').querySelector('button').onclick();await settle();
 assert.match(project.ids.get('project-inspection').textContent,/Browse pinned robot and scene library/);
 assert.doesNotMatch(project.ids.get('project-inspection').textContent,/certified|qualified humanoid/i);
});

test('combined historical review preserves walking links, native library pin and playback',async()=>{
 const library={viewUri:'/apps/repo/activity?repository=source&branch=%40recorded&revision=recorded'};
 const app=fixture('game',{ownOrigin:false,library,relatedRuns:{red:{title:'Recorded Red walk',reviewUri:'/apps/sim/runs?report=red-walk'},parent:{title:'Intentional parent',reviewUri:'/apps/sim/runs?report=parent'}}});await settle();
 assert.match(app.ids.get('inspection').textContent,/Walking evidence: Recorded Red walk/);
 assert.match(app.ids.get('inspection').textContent,/Parent run: Intentional parent/);
 assert.ok(app.ids.get('inspection').querySelector('.source-library'));
 assert.ok(app.ids.get('inspection').querySelectorAll('button').some(button=>button.textContent==='Review recording'));
 assert.equal(app.ids.get('inspection').querySelectorAll('button')
  .find(button=>button.textContent==='Run the pinned simulation again'),undefined);
 assert.equal(app.calls.includes('run'),false);
});

// Direct ScenarioInspection matches the actual two-Computer response envelope.
// Values below are synthetic typed DTOs, not evidence of grants or rendered media.
function inspectedDefinition({revision='cd'.repeat(32),scenario='scenarios/train-candidate.rhai',name='Selected candidate learning'}={}){
 const source={repository:'ab'.repeat(16),revision,scenario};
 const asset={repository:source.repository,revision,path:scenario,name:'Selected scenario',sha256:'ef'.repeat(32),viewUri:'/pinned/scenario'};
 return {source,control:'train_velocity',selections:{robot:{scenario:asset,missionName:name,robot:{...asset,path:'robots/candidate.urdf',name:'Verified selected robot'},projectName:'Authorized source project',nativeEnvironment:{initialized:false,numEnvs:4096,maxIterations:5000,seed:17},governingMission:{manifest:{...asset,path:'missions/training/package.rhai'},files:[{...asset,path:'missions/training/ontologies/training.rhai'},{...asset,path:'missions/training/scripts/training.rhai'}]}}},ancestry:null,notices:[],library:null};
}
function scenarioResult(data,wrapped=false){return {isError:false,content:[],structuredContent:wrapped?{resultUri:'sim://inspection/result',metadata:data}:data}}

test('source inspection result before initialization opens cached Projects definition at exact revision',async()=>{
 const data=inspectedDefinition();
 const related={report:'related-walk',scenario:data.source.scenario,outcome:'failed',createdAt:'2026-11-24T06:00:00Z',source:data.source};
 const app=fixture('training',{ownOrigin:false,listing:[related],beforeInitialize:[{method:'ui/notifications/tool-result',params:{result:scenarioResult(data)}}]});
 await settle();
 assert.equal(app.ids.get('project-view').hidden,false);assert.equal(app.ids.get('run-view').hidden,true);
 assert.match(app.ids.get('project-inspection').textContent,/Selected candidate learning/);
 assert.match(app.ids.get('project-inspection').textContent,/Verified selected robot/);
 assert.match(app.ids.get('project-inspection').textContent,/Native Flat training environment/);
 assert.match(app.ids.get('project-inspection').textContent,/4096 environments/);
 assert.match(app.ids.get('project-inspection').textContent,/Ontology|Strategy/);
 assert.match(app.ids.get('project-inspection').textContent,/revision cdcdcdcdcdcd/);
 assert.doesNotMatch(app.ids.get('project-inspection').textContent,/definition · null|definition · main/);
 assert.equal(app.ids.get('project-branch').value,'@'+data.source.revision);
 assert.equal(app.ids.get('project-branch').disabled,true);
 assert.equal(app.projectCalls.length,0);assert.equal(app.openedReports.length,0);
 const match=app.ids.get('project-inspection').querySelector('.project-related').querySelector('button');
 assert.ok(match);await match.onclick();await settle();
 assert.deepEqual(app.openedReports,['related-walk']);assert.equal(app.ids.get('run-view').hidden,false);
});

test('wrapped source inspection after initialization adopts existing renderer without repeated source reads',async()=>{
 const app=fixture('motion',{ownOrigin:false,bareEntry:true});await settle();
 const priorInspections=app.projectCalls.filter(call=>call.name==='inspect_scenario').length;
 const data=inspectedDefinition({name:'New pinned definition'});
 app.sendNotification('ui/notifications/tool-result',scenarioResult(data,true));await settle();
 assert.equal(app.ids.get('project-view').hidden,false);
 assert.match(app.ids.get('project-inspection').textContent,/New pinned definition/);
 assert.equal(app.projectCalls.filter(call=>call.name==='inspect_scenario').length,priorInspections);
 assert.deepEqual(app.openedReports,['fixture-report']);
 // Genuine normal run-completion envelopes retain their existing Recent runs path.
 app.sendNotification('ui/notifications/tool-result',{result:{structuredContent:{metadata:{report:'completed-native-run'}}}});await settle();
 assert.equal(app.ids.get('run-view').hidden,false);assert.equal(app.openedReports.at(-1),'completed-native-run');
});

test('source tool input waits without fanout and fences an older mismatched inspection result',async()=>{
 const old=inspectedDefinition({name:'Stale source'}),current=inspectedDefinition({revision:'ef'.repeat(32),name:'Current exact source'});
 const app=fixture('motion',{ownOrigin:false,beforeInitialize:[{method:'ui/notifications/tool-input',params:{arguments:current.source}}]});await settle();
 assert.equal(app.ids.get('project-view').hidden,false);
 assert.match(app.ids.get('project-inspection').textContent,/Waiting for the selected pinned definition/);
 assert.equal(app.projectCalls.length,0);assert.equal(app.openedReports.length,0);
 app.sendNotification('ui/notifications/tool-result',{result:scenarioResult(old)});await settle();
 assert.doesNotMatch(app.ids.get('project-inspection').textContent,/Stale source/);
 app.sendNotification('ui/notifications/tool-result',{result:scenarioResult(current)});await settle();
 assert.match(app.ids.get('project-inspection').textContent,/Current exact source/);
 // A late same-pin input preserves the completed inspection rather than blanking it.
 app.sendNotification('ui/notifications/tool-input',{arguments:current.source});await settle();
 assert.match(app.ids.get('project-inspection').textContent,/Current exact source/);
 assert.equal(app.projectCalls.length,0);
});

test('refused or malformed source results never populate a definition or display provider details',async()=>{
 const data=inspectedDefinition();
 const app=fixture('motion',{ownOrigin:false,beforeInitialize:[{method:'ui/notifications/tool-input',params:{arguments:data.source}}]});await settle();
 app.sendNotification('ui/notifications/tool-result',{result:{...scenarioResult(data),isError:true,content:[{text:'private provider information'}]}});await settle();
 assert.match(app.ids.get('project-inspection').textContent,/could not be opened/);
 assert.doesNotMatch(app.ids.get('project-inspection').textContent,/Selected candidate learning|private provider/);
 const malformed={...data,selections:{}};
 app.sendNotification('ui/notifications/tool-result',{result:scenarioResult(malformed)});await settle();
 assert.doesNotMatch(app.ids.get('project-inspection').textContent,/Selected candidate learning/);
 assert.equal(app.projectCalls.length,0);
});

test('late unrelated initial run read cannot overwrite a newer source inspection selection',async()=>{
 const app=fixture('motion',{ownOrigin:false,holdRunRead:true});await settle();assert.deepEqual(app.openedReports,['fixture-report']);
 const data=inspectedDefinition();
 app.sendNotification('ui/notifications/tool-input',{arguments:data.source});
 app.sendNotification('ui/notifications/tool-result',{result:scenarioResult(data)});await settle();
 app.releaseRunReads();await settle();
 assert.equal(app.ids.get('project-view').hidden,false);
 assert.match(app.ids.get('project-inspection').textContent,/Selected candidate learning/);
 assert.equal(app.calls.filter(call=>call==='inspect_assets').length,0);
 assert.equal(app.ids.get('error').textContent,'');
});

test('explicit user navigation does not allow a late source notification to replace the chosen run',async()=>{
 const data=inspectedDefinition();
 const app=fixture('motion',{ownOrigin:false,beforeInitialize:[{method:'ui/notifications/tool-result',params:{result:scenarioResult(data)}}]});await settle();
 await app.ids.get('reports').querySelector('.run-item').onclick();await settle();
 assert.equal(app.ids.get('run-view').hidden,false);
 app.sendNotification('ui/notifications/tool-result',{result:scenarioResult(data)});await settle();
 assert.equal(app.ids.get('run-view').hidden,false);assert.equal(app.ids.get('project-view').hidden,true);
 // A fresh exact source input is a new native selection and allows its result.
 app.sendNotification('ui/notifications/tool-input',{arguments:data.source});
 app.sendNotification('ui/notifications/tool-result',{result:scenarioResult(data)});await settle();
 assert.equal(app.ids.get('project-view').hidden,false);
});

test('paired source notification keeps both selected robots, composed arena and governing links in Projects',async()=>{
 const data=inspectedDefinition({scenario:'scenarios/tag-selected-court.rhai',name:'Selected paired definition'});
 const original=data.selections.robot;
 const scene={...original.scenario,path:'selected-court.usda',name:'Authored court',viewUri:'/view/lore/authorized-project/@exact/selected-court.usda'};
 data.control='virtual_tag';
 data.selections={red:{...original,nativeEnvironment:null,robot:{...original.robot,name:'Red actual model'},scene},blue:{...original,nativeEnvironment:null,robot:{...original.robot,name:'Blue other model'},scene}};
 const app=fixture('motion',{ownOrigin:false,beforeInitialize:[{method:'ui/notifications/tool-result',params:{result:scenarioResult(data,true)}}]});await settle();
 const root=app.ids.get('project-inspection');
 assert.match(root.textContent,/Red: Red actual model/);assert.match(root.textContent,/Blue: Blue other model/);
 assert.match(root.textContent,/Red participant/);assert.match(root.textContent,/Blue participant/);
 assert.match(root.textContent,/Authored court/);assert.match(root.textContent,/Ontology/);assert.match(root.textContent,/Strategy/);
 const open=root.querySelectorAll('button').find(button=>button.textContent==='Open composed USD ↗');
 assert.ok(open);await open.onclick();await settle();
 assert.equal(app.nativeCalls.find(call=>call.method==='ui/open-link').params.url,scene.viewUri);
 assert.equal(app.projectCalls.length,0);
});

test('pinned-source related-run pagination refreshes one current section without repeating inspection',async()=>{
 const data=inspectedDefinition();
 const related={report:'older-related-run',scenario:data.source.scenario,outcome:'failed',createdAt:'2026-11-23T06:00:00Z',source:data.source};
 const app=fixture('motion',{ownOrigin:false,reportPages:{initial:[],next:[related]},beforeInitialize:[{method:'ui/notifications/tool-result',params:{result:scenarioResult(data)}}]});await settle();
 const root=app.ids.get('project-inspection');
 assert.equal(root.querySelectorAll('.project-related').length,1);
 const more=root.querySelector('.project-related').querySelector('button');assert.equal(more.textContent,'Load earlier runs');
 await more.onclick();await settle();
 assert.equal(root.querySelectorAll('.project-related').length,1);
 assert.equal(root.querySelector('.project-related').querySelectorAll('.run-item').length,1);
 assert.equal(app.projectCalls.length,0);assert.match(root.textContent,/Selected candidate learning/);
});

test('an unopened requested point preserves the authorized grid and never invents its frame',async()=>{
 const app=fixture('game',{grid:true,pointUnavailable:true});await settle();
 const root=app.ids.get('inspection');
 assert.equal(app.ids.get('error').textContent,'');
 assert.equal(root.querySelectorAll('.comparison-pane').length,4);
 assert.equal(root.querySelectorAll('video').length,3);
 assert.match(root.textContent,/The requested native point could not be opened/);
 assert.match(root.textContent,/No recording frame was selected/);
 const unavailable=root.querySelectorAll('.comparison-pane')[2];
 assert.equal(unavailable.querySelector('video'),null);
 assert.equal(root.querySelectorAll('video').filter(video=>video.currentTime===0).length,3);
 const timeline=root.querySelector('.batch-timeline');
 assert.ok(timeline.querySelectorAll('button').some(button=>button.textContent==='Reload Timeline'));
});

test('explicit native Projects URL input performs one pinned inspection before initialization',async()=>{
 const data=inspectedDefinition({scenario:'scenarios/selected definition.rhai'});
 const app=fixture('training',{ownOrigin:false,scenarioData:data,beforeInitialize:[{method:'ui/notifications/tool-input',params:{arguments:{view:'projects',...data.source}}}]});await settle();
 assert.equal(app.ids.get('project-view').hidden,false);assert.match(app.ids.get('project-inspection').textContent,/Selected candidate learning/);
 assert.equal(app.projectCalls.length,1);assert.equal(app.projectCalls[0].name,'inspect_scenario');
 assert.deepEqual(JSON.parse(JSON.stringify(app.projectCalls[0].args)),data.source);assert.equal(app.openedReports.length,0);
 const share=app.ids.get('project-inspection').querySelectorAll('button').find(button=>button.textContent==='Link to this pinned selection ↗');assert.ok(share);
 await share.onclick();await settle();
 const uri=app.nativeCalls.find(call=>call.method==='ui/open-link').params.url;
 const url=new URL(uri,'https://hub.example');assert.equal(url.pathname,'/apps/sim/runs');
 assert.deepEqual(Object.fromEntries(url.searchParams),{view:'projects',...data.source});
 assert.equal(app.ids.get('project-branch').value,'@'+data.source.revision);
});

test('duplicate explicit Projects URL input does not repeat an in-flight read',async()=>{
 const data=inspectedDefinition();const input={view:'projects',...data.source};
 const app=fixture('motion',{ownOrigin:false,scenarioData:scenarioResult(data,true).structuredContent,holdScenarioRead:true});await settle();
 app.sendNotification('ui/notifications/tool-input',{arguments:input});await settle();
 app.sendNotification('ui/notifications/tool-input',{arguments:input});await settle();
 assert.equal(app.projectCalls.filter(call=>call.name==='inspect_scenario').length,1);
 app.releaseScenarioReads();await settle();assert.match(app.ids.get('project-inspection').textContent,/Selected candidate learning/);
 app.sendNotification('ui/notifications/tool-input',{arguments:input});await settle();
 assert.equal(app.projectCalls.filter(call=>call.name==='inspect_scenario').length,1);
});

test('native tool-result data needs no URL read and normal run inputs never trigger source inspection',async()=>{
 const data=inspectedDefinition();
 const cached=fixture('training',{ownOrigin:false,beforeInitialize:[{method:'ui/notifications/tool-result',params:{result:scenarioResult(data)}},{method:'ui/notifications/tool-input',params:{arguments:{view:'projects',...data.source}}}]});await settle();
 assert.equal(cached.projectCalls.length,0);assert.match(cached.ids.get('project-inspection').textContent,/Selected candidate learning/);
 const normal=fixture('motion',{ownOrigin:false,beforeInitialize:[
  {method:'ui/notifications/tool-input',params:{arguments:{view:'runs'}}},
  {method:'ui/notifications/tool-input',params:{arguments:{...data.source,controller:'caller-controller',controllerSha256:'ab'.repeat(32)}}}
 ]});await settle();
 assert.notEqual(normal.ids.get('run-view').hidden,true);assert.equal(normal.projectCalls.length,0);assert.deepEqual(normal.openedReports,['fixture-report']);
});

test('URL inspection denial remains visible and a late source reply cannot replace a newer selection',async()=>{
 const old=inspectedDefinition({name:'Old URL source'}),next=inspectedDefinition({revision:'ef'.repeat(32),name:'New native source'});
 const denied=fixture('training',{ownOrigin:false,deniedDefinition:true,beforeInitialize:[{method:'ui/notifications/tool-input',params:{arguments:{view:'projects',...old.source}}}]});await settle();
 assert.match(denied.ids.get('project-inspection').textContent,/unavailable or not readable/);
 assert.equal(denied.openedReports.length,0);assert.equal(denied.projectCalls.length,1);
 const app=fixture('motion',{ownOrigin:false,scenarioData:old,holdScenarioRead:true,beforeInitialize:[{method:'ui/notifications/tool-input',params:{arguments:{view:'projects',...old.source}}}]});await settle();
 app.sendNotification('ui/notifications/tool-input',{arguments:next.source});app.sendNotification('ui/notifications/tool-result',{result:scenarioResult(next)});await settle();
 app.releaseScenarioReads();await settle();
 assert.match(app.ids.get('project-inspection').textContent,/New native source/);assert.doesNotMatch(app.ids.get('project-inspection').textContent,/Old URL source/);
 assert.equal(app.ids.get('project-branch').value,'@'+next.source.revision);
});

function nativeHistoryFor(index=2,point=null){
 const head='run-'+String(index+1).padStart(32,'0')+':4';
 const ancestors=['run-'+('a'.repeat(32))+':0','run-'+('b'.repeat(32))+':1','run-'+('c'.repeat(32))+':2','run-'+('d'.repeat(32))+':3',head];
 return {report:'fixture-report',snapshot:'fixture-snapshot',snapshotSha256:'ab'.repeat(32),recordedPoint:head,point:point??head,ancestors:point?ancestors.slice(0,ancestors.indexOf(point)+1):ancestors,
  package:{name:'tag'},timelines:{segments:[]},document:{source:{key:'tag'},frames:[{exchange:{rate:{key:'tag/rate/choose/red/advance'}}},{exchange:{rate:{key:'tag/rate/choose/blue/hold'}}},{exchange:{rate:{key:'tag/rate/observe/red/tag/tagged'}}},{exchange:{rate:{key:'tag/rate/observe/blue/hold/held'}}}]}};
}

test('an earlier Timeline result selects its point but cannot supply a refused snapshot',async()=>{
 const data=nativeHistoryFor(2);
 const app=fixture('game',{ownOrigin:false,nativeHeads:true,historyFailures:1,
  beforeInitialize:[{method:'ui/notifications/tool-result',params:{result:{structuredContent:data}}}]});
 await settle();
 const panel=app.ids.get('inspection');
 assert.equal(panel.querySelector('.trial-picker').querySelector('select').value,'trial-0002');
 assert.equal(app.selectedHistories.length,0);
 assert.match(panel.textContent,/Timeline did not load/);
 assert.doesNotMatch(panel.textContent,/temporary provider-specific failure/);
 const reads=()=>app.readRequests.filter(r=>r.name==='inspect_timeline').map(r=>[r.args.report,r.args.trial,r.args.point]);
 const expected=[data.report,'trial-0002',data.point];
 assert.deepEqual(reads(),[expected]);
 panel.querySelectorAll('button').find(b=>b.textContent==='Retry Timeline').onclick();
 await settle();
 assert.deepEqual(reads(),[expected,expected]);
 assert.equal(app.selectedHistories.at(-1).focusStep,4);
 assert.equal(app.calls.filter(name=>name==='inspect_run').length,1);
 assert.equal(app.calls.includes('run'),false);
});

test('result-only history before init resolves its literal recorded trial head and exact returned point',async()=>{
 const data=nativeHistoryFor(2);
 const app=fixture('game',{ownOrigin:false,nativeHeads:true,beforeInitialize:[{method:'ui/notifications/tool-result',params:{result:{structuredContent:data}}}]});await settle();
 assert.equal(app.ids.get('error').textContent,'');assert.equal(app.ids.get('inspection').querySelector('.trial-picker').querySelector('select').value,'trial-0002');
 assert.equal(app.selectedHistories.at(-1).point,data.point);assert.equal(app.selectedHistories.at(-1).focusStep,4);
 assert.deepEqual(app.readRequests.filter(r=>r.name==='inspect_timeline').map(r=>[r.args.report,r.args.trial,r.args.point]),
  [[data.report,'trial-0002',data.point]]);
 assert.equal(app.readRequests.find(call=>call.name==='inspect_assets').args.trial,'trial-0002');
 const play=app.ids.get('inspection').querySelectorAll('button').find(button=>button.textContent==='Review recording');assert.ok(play);await play.onclick();await settle();
 const uri=new URL(app.nativeCalls.find(call=>call.method==='ui/open-link').params.url);assert.equal(uri.searchParams.get('trial'),'trial-0002');assert.equal(uri.searchParams.get('point'),data.point);
});

test('preceding matching history input preserves trial and point through a later tool-result',async()=>{
 const data=nativeHistoryFor(2);
 const input={view:'runs',report:data.report,trial:'trial-0002',point:data.point};
 const app=fixture('game',{ownOrigin:false,nativeHeads:true,beforeInitialize:[{method:'ui/notifications/tool-input',params:{arguments:input}}]});await settle();
 app.sendNotification('ui/notifications/tool-result',{result:{structuredContent:{resultUri:'sim://native-history',metadata:data}}});await settle();
 assert.equal(app.ids.get('error').textContent,'');assert.equal(app.selectedHistories.at(-1).focusStep,4);
 assert.equal(app.ids.get('inspection').querySelector('.trial-picker').querySelector('select').value,'trial-0002');
 app.sendNotification('ui/notifications/tool-input',{arguments:input});
 app.sendNotification('ui/notifications/tool-result',{result:{structuredContent:{...data,report:'unrelated-report'}}});await settle();
 assert.ok(!app.openedReports.includes('unrelated-report'));
});

test('typed assets-only result opens its trial but cannot restore withdrawn media',async()=>{
 const app=fixture('game',{ownOrigin:false,nativeHeads:true,noTrialMedia:true});await settle();
 const prior={...app.assetData,report:'fixture-report',trial:'trial-0002',video:{viewUri:'/prior-recording'}};
 app.sendNotification('ui/notifications/tool-result',{result:{structuredContent:prior}});await settle();
 assert.equal(app.ids.get('error').textContent,'');assert.equal(app.ids.get('inspection').querySelector('.trial-picker').querySelector('select').value,'trial-0002');
 assert.match(app.ids.get('inspection').textContent,/not currently readable/);
 assert.ok(!app.ids.get('inspection').querySelectorAll('button').some(button=>button.textContent==='Review recording'));
 assert.ok(app.selectedHistories.length>0);
});

test('readable sibling history never borrows another trial movie under partial grants',async()=>{
 const data=nativeHistoryFor(0);
 const app=fixture('game',{ownOrigin:false,nativeHeads:true,partialTrialMedia:true,beforeInitialize:[{method:'ui/notifications/tool-result',params:{result:{structuredContent:data}}}]});await settle();
 assert.equal(app.ids.get('error').textContent,'');assert.equal(app.ids.get('inspection').querySelector('.trial-picker').querySelector('select').value,'trial-0000');
 assert.equal(app.selectedHistories.at(-1).point,data.point);
 assert.ok(!app.ids.get('inspection').querySelectorAll('button').some(button=>button.textContent==='Review recording'));
 assert.equal(app.readRequests.find(call=>call.name==='inspect_assets').args.trial,'trial-0000');
});

test('non-head native point routes through existing native review rather than attaching its hinted trial movie',async()=>{
 const point='run-'+('c'.repeat(32))+':2',data=nativeHistoryFor(2,point);
 const app=fixture('game',{ownOrigin:false,nativeHeads:true,beforeInitialize:[{method:'ui/notifications/tool-result',params:{result:{structuredContent:data}}}]});await settle();
 assert.equal(app.ids.get('error').textContent,'');assert.equal(app.selectedHistories.at(-1).focusStep,2);
 const root=app.ids.get('inspection'),buttons=root.querySelectorAll('button');
 assert.ok(!buttons.some(button=>button.textContent==='Review recording'));
 const review=buttons.find(button=>button.textContent==='Review selected native point');assert.ok(review);await review.onclick();await settle();
 const uri=new URL(app.nativeCalls.find(call=>call.method==='ui/open-link').params.url);assert.equal(uri.searchParams.get('point'),point);assert.equal(uri.searchParams.get('trial'),'trial-0002');
});


function filmedBatchRow(report='fixture-report',recordingTrial='trial-0002'){
 return {report,scenario:'scenarios/tag-pillars.rhai',outcome:'completed',createdAt:'2026-11-24T06:01:00Z',
  recordingAvailable:recordingTrial!==null,recordingTrial};
}
function trialPickerValue(app){return app.ids.get('inspection').querySelector('.trial-picker').querySelector('select').value;}
function recordingAction(app){return app.ids.get('inspection').querySelectorAll('button').find(button=>button.textContent==='Review recording');}

test('implicit filmed landing and normal row click carry Rozgo-like only-trial-two access',async()=>{
 const app=fixture('game',{ownOrigin:false,nativeHeads:true,partialTrialMedia:true,listing:[filmedBatchRow()]});await settle();
 assert.equal(app.ids.get('error').textContent,'');assert.equal(trialPickerValue(app),'trial-0002');
 assert.ok(recordingAction(app));
 assert.deepEqual(app.readRequests.filter(call=>call.name==='inspect_assets').map(call=>call.args.trial),['trial-0002']);
 assert.deepEqual(app.readRequests.filter(call=>call.name==='inspect_timeline').map(call=>call.args.trial),['trial-0002']);
 app.ids.get('reports').querySelectorAll('button').find(button=>button.dataset.report==='fixture-report').onclick();await settle();
 assert.equal(trialPickerValue(app),'trial-0002');assert.equal(app.readRequests.filter(call=>call.name==='inspect_assets').at(-1).args.trial,'trial-0002');
 await recordingAction(app).onclick();await settle();
 assert.equal(new URL(app.nativeCalls.filter(call=>call.method==='ui/open-link').at(-1).params.url).searchParams.get('trial'),'trial-0002');
});

test('all-readable caller keeps trial zero and no-films caller keeps its readable history',async()=>{
 const all=fixture('game',{ownOrigin:false,listing:[filmedBatchRow('fixture-report','trial-0000')]});await settle();
 assert.equal(trialPickerValue(all),'trial-0000');assert.ok(recordingAction(all));
 const none=fixture('game',{ownOrigin:false,noTrialMedia:true,listing:[filmedBatchRow('fixture-report',null)]});await settle();
 assert.equal(trialPickerValue(none),'trial-0000');assert.equal(recordingAction(none),undefined);
 assert.equal(none.selectedHistories.length,1);assert.match(none.ids.get('inspection').textContent,/not currently readable/);
});

test('named unreadable sibling and native point are never replaced by a filmed listing hint',async()=>{
 for(const arguments_ of [{view:'runs',report:'fixture-report',trial:'trial-0000'},
  {view:'runs',report:'fixture-report',point:'run-'+String(1).padStart(32,'0')+':4'}]){
  const app=fixture('game',{ownOrigin:false,nativeHeads:true,partialTrialMedia:true,listing:[filmedBatchRow()],
   beforeInitialize:[{method:'ui/notifications/tool-input',params:{arguments:arguments_}}]});await settle();
  assert.equal(trialPickerValue(app),'trial-0000');assert.equal(recordingAction(app),undefined);
  assert.ok(app.readRequests.filter(call=>call.name==='inspect_assets').every(call=>call.args.trial==='trial-0000'));
  if(arguments_.point)assert.equal(app.selectedHistories.at(-1).point,arguments_.point);
 }
});

test('related run rows carry their own currently admitted trial rather than the selected report trial',async()=>{
 const source={repository:'ab'.repeat(16),revision:'cd'.repeat(32),scenario:'scenarios/tag-pillars.rhai'};
 const app=fixture('game',{ownOrigin:false,definitionSource:source,listing:[{...filmedBatchRow(),source},{...filmedBatchRow('second-fixture','trial-0003'),source}]});await settle();
 const related=app.ids.get('inspection').querySelector('.related-list');await related.querySelector('button').onclick();await settle();
 assert.equal(app.openedReports.at(-1),'second-fixture');assert.equal(trialPickerValue(app),'trial-0003');
 const request=app.readRequests.filter(call=>call.name==='inspect_assets').at(-1);
 assert.equal(request.args.report,'second-fixture');assert.equal(request.args.trial,'trial-0003');
});

test('two-row comparison independently carries each admitted trial and drops unrelated point selections',async()=>{
 const app=fixture('game',{ownOrigin:false,listing:[filmedBatchRow(),filmedBatchRow('second-fixture','trial-0003')]});await settle();
 for(const choice of app.ids.get('reports').querySelectorAll('input')){choice.checked=true;choice.onchange();}
 const compare=app.body.querySelector('.comparison-start');assert.equal(compare.disabled,false);await compare.onclick();await settle();
 const target=new URL(app.nativeCalls.filter(call=>call.method==='ui/open-link').at(-1).params.url);
 assert.equal(target.searchParams.get('trial'),'trial-0002');assert.equal(target.searchParams.get('compare'),'second-fixture');
 assert.equal(target.searchParams.get('compareTrial'),'trial-0003');assert.equal(target.searchParams.has('point'),false);
 assert.equal(target.searchParams.has('comparePoint'),false);
});

test('an unlisted bare report may adopt the current native asset default while an explicit newer choice wins a race',async()=>{
 const input={method:'ui/notifications/tool-input',params:{arguments:{view:'runs',report:'fixture-report'}}};
 const app=fixture('game',{ownOrigin:false,listing:[],partialTrialMedia:true,defaultRecordingTrial:'trial-0002',beforeInitialize:[input]});await settle();
 assert.equal(trialPickerValue(app),'trial-0002');assert.ok(recordingAction(app));
 assert.equal(app.readRequests.find(call=>call.name==='inspect_assets').args.trial,null);
 const raced=fixture('game',{ownOrigin:false,listing:[],partialTrialMedia:true,defaultRecordingTrial:'trial-0002',holdAssetsRead:true,beforeInitialize:[input]});await settle();
 raced.sendNotification('ui/notifications/tool-input',{arguments:{view:'runs',report:'fixture-report',trial:'trial-0000'}});await settle();
 raced.releaseAssetRead(1);await settle();raced.releaseAssetRead(0);await settle();
 assert.equal(trialPickerValue(raced),'trial-0000');assert.equal(recordingAction(raced),undefined);
});


function definitionAction(app){return app.ids.get('inspection').querySelector('.hero').querySelectorAll('button').find(button=>button.textContent==='Simulation definition');}
const pinnedRunDefinition={repository:'ab'.repeat(16),revision:'cd'.repeat(32),scenario:'scenarios/locomotion.rhai'};

test('native full-page and embedded run headers open the exact historical definition without a source RPC',async()=>{
 for(const ownOrigin of [true,false]){
  const app=fixture('motion',{ownOrigin,definitionSource:pinnedRunDefinition,deniedAssets:true});await settle();
  const action=definitionAction(app);assert.ok(action);assert.equal(app.projectCalls.length,0);
  await action.onclick();await settle();
  const target=new URL(ownOrigin?app.openedWindows[0][0]:app.nativeCalls.filter(call=>call.method==='ui/open-link').at(-1).params.url,'https://hub.example');
  assert.equal(target.origin,'https://hub.example');assert.equal(target.pathname,'/apps/sim/runs');
  assert.equal(target.searchParams.get('view'),'projects');assert.equal(target.searchParams.get('repository'),pinnedRunDefinition.repository);
  assert.equal(target.searchParams.get('revision'),pinnedRunDefinition.revision);assert.equal(target.searchParams.get('scenario'),pinnedRunDefinition.scenario);
  assert.equal(target.searchParams.has('branch'),false);assert.equal(app.projectCalls.length,0);
  if(ownOrigin)assert.deepEqual(app.openedWindows[0].slice(1),['_blank','noopener']);
 }
});

test('the header destination performs one current-authorized pinned inspection and keeps a denial at that pin',async()=>{
 const original=fixture('motion',{ownOrigin:false,definitionSource:pinnedRunDefinition});await settle();await definitionAction(original).onclick();await settle();
 const target=new URL(original.nativeCalls.filter(call=>call.method==='ui/open-link').at(-1).params.url,'https://hub.example');
 const arguments_=Object.fromEntries(target.searchParams);
 for(const deniedDefinition of [false,true]){
  const data=inspectedDefinition({revision:pinnedRunDefinition.revision,scenario:pinnedRunDefinition.scenario,name:'Pinned source at run time'});
  const destination=fixture('motion',{ownOrigin:false,projectsFixture:true,deniedDefinition,scenarioData:data,
   beforeInitialize:[{method:'ui/notifications/tool-input',params:{arguments:arguments_}}]});await settle();
  const reads=destination.projectCalls.filter(call=>call.name==='inspect_scenario');assert.equal(reads.length,1);
  assert.equal(reads[0].args.revision,pinnedRunDefinition.revision);assert.equal(reads[0].args.repository,pinnedRunDefinition.repository);
  assert.equal(destination.ids.get('project-branch').value,'@'+pinnedRunDefinition.revision);
  assert.equal(destination.projectCalls.filter(call=>call.name==='list_projects').length,0);
  assert.match(destination.ids.get('project-inspection').textContent,deniedDefinition?/unavailable/:/Pinned source at run time/);
 }
});

test('malformed or conflicting retained source pins remove the header link rather than following a branch',async()=>{
 const absent=fixture('motion');await settle();assert.equal(definitionAction(absent),undefined);
 const app=fixture('motion',{ownOrigin:false,definitionSource:pinnedRunDefinition});await settle();assert.ok(definitionAction(app));
 app.report.document.inputs.project.revision='ef'.repeat(32);
 app.sendNotification('ui/notifications/tool-input',{arguments:{view:'runs',report:'fixture-report'}});await settle();
 assert.equal(definitionAction(app),undefined);assert.equal(app.projectCalls.length,0);
});

test('run suggestions use only listed matches for the exact pinned definition and preserve explicit relations',async()=>{
 const match={report:'same-definition',scenario:'scenarios/locomotion.rhai',outcome:'failed',createdAt:'2026-11-24T05:00:00Z',source:pinnedRunDefinition};
 const unrelated={...match,report:'different-pin',source:{...pinnedRunDefinition,revision:'ef'.repeat(32)}};
 const unknown={...match,report:'unknown-source',source:undefined};
 const app=fixture('motion',{ownOrigin:false,definitionSource:pinnedRunDefinition,explicitReport:true,listing:[match,unrelated,unknown],
  relatedRuns:{parent:{title:'Explicit independent parent',reviewUri:'/apps/sim/runs?report=parent'}}});await settle();
 const section=app.ids.get('inspection').querySelector('.related');assert.ok(section);
 assert.match(section.textContent,/Other runs of this definition/);assert.equal(section.querySelectorAll('button').length,1);
 assert.match(app.ids.get('inspection').textContent,/Explicit independent parent/);assert.doesNotMatch(section.textContent,/Other accessible/);
 const none=fixture('motion',{ownOrigin:false,explicitReport:true,definitionSource:pinnedRunDefinition,listing:[unrelated,unknown]});await settle();
 assert.equal(none.ids.get('inspection').querySelector('.related'),null);
});


test('unequal trial grid keeps later healthy footage, holds ended or partial movies and seeks backward',async()=>{
 const app=fixture('game',{grid:true,unequalGrid:true});await settle();
 const root=app.ids.get('inspection'),panes=root.querySelectorAll('.comparison-pane');
 const visibleHistory=root.querySelector('.batch-timeline').children.at(-1);
 assert.equal(app.currentNativeStep(visibleHistory),1);
 assert.equal(app.selectedHistories.length,1);
 assert.equal(app.selectedHistories[0].focusStep,1,'initial explicit focus is retained as mount evidence');
 const clock=root.querySelectorAll('input').find(element=>element.attributes['aria-label']==='Recorded batch physics step');
 assert.equal(clock.max,'400');assert.equal(clock.disabled,false);
 clock.value='400';clock.oninput();
 assert.equal(panes[0].querySelector('video').currentTime,.05);
 assert.equal(panes[1].querySelector('video').currentTime,2);
 assert.equal(panes[2].querySelector('video').currentTime,.5);
 assert.equal(panes[3].querySelector('video'),null);
 assert.match(panes[0].textContent,/Trial ended at 0.005 simulated s · 0.050 media s/);
 assert.match(panes[2].textContent,/Recording ends at 0.500 simulated s/);
 assert.doesNotMatch(panes[2].textContent,/Trial ended at/);
 clock.value='0';clock.oninput();
 assert.equal(app.currentNativeStep(visibleHistory),0,'backward seek updates the already mounted Timeline to native step zero');
 assert.ok(app.nativeChoices.some(choice=>choice.element===visibleHistory&&choice.step===0));
 const mountedBefore=app.selectedHistories.length;
 assert.equal(panes[0].querySelector('video').currentTime,0);
 assert.equal(panes[1].querySelector('video').currentTime,0);
 assert.equal(panes[2].querySelector('video').currentTime,0);
 assert.doesNotMatch(panes[0].textContent,/Holding its final verified frame/);
 for(const pane of panes){
  const disclosure=pane.querySelectorAll('details').find(element=>element.querySelector('summary')?.textContent==='Trial Timeline');
  if(disclosure){disclosure.open=true;disclosure.ontoggle();}
 }
 assert.equal(app.selectedHistories[0].focusStep,1,'mount data is not rewritten by live selection');
 const laterMounted=app.selectedHistories.slice(mountedBefore);
 assert.equal(laterMounted.length,3);
 assert.ok(laterMounted.every(history=>history.focusStep===0),'lazy trial Timelines mount at their pending backward selection');
 assert.deepEqual(app.currentNativeSteps(),[0,0,0,0]);
});


const derivedRequests=app=>app.readRequests.filter(call=>call.name==='list_runs'&&call.args.parentReport);
const derivedAction=app=>app.ids.get('inspection').querySelector('.derived-runs').querySelectorAll('button').find(button=>!button.hidden&&/Find derived|Check earlier|Check derived|Retry derived/.test(button.textContent));
test('derived browsing is explicit, page-bounded and continues through empty pages to named readable children',async()=>{
 const child={report:'evaluation-report',scenario:'Locomotion',participant:'Unitree A1',outcome:'completed',createdAt:'2026-11-24T12:00:00Z',recordingAvailable:true};
 const app=fixture('training',{ownOrigin:false,derivedPages:{initial:{reports:[],nextCursor:'earlier'},earlier:{reports:[child],nextCursor:'last'},last:{reports:[],nextCursor:null}}});await settle();
 assert.equal(derivedRequests(app).length,0);
 await derivedAction(app).onclick();await settle();
 assert.deepEqual(derivedRequests(app).map(call=>({...call.args})),[{parentReport:'fixture-report',cursor:null}]);
 assert.match(app.ids.get('inspection').textContent,/No matching readable derived runs on this page. Earlier report pages remain/);
 await derivedAction(app).onclick();await settle();
 assert.equal(derivedRequests(app)[1].args.cursor,'earlier');
 assert.match(app.ids.get('inspection').textContent,/Unitree A1 · Locomotion/);
 await derivedAction(app).onclick();await settle();
 assert.equal(derivedRequests(app)[2].args.cursor,'last');
 assert.match(app.ids.get('inspection').textContent,/No further accessible report pages/);
 assert.equal(derivedAction(app).textContent,'Check derived runs again');
 const result=app.ids.get('inspection').querySelector('.derived-runs').querySelectorAll('button').find(button=>button.textContent.startsWith('Unitree A1'));
 result.onclick();await settle();assert.equal(app.openedReports.at(-1),'evaluation-report');
});
test('full review reaches the same derived browser via existing Hub entry without its own scan',async()=>{
 const app=fixture('training');await settle();assert.equal(derivedRequests(app).length,0);
 const button=app.ids.get('inspection').querySelector('.derived-runs').querySelector('button');
 button.onclick();await settle();
 assert.equal(app.openedWindows.at(-1)[0],'https://hub.example/apps/sim/runs?report=fixture-report&derived=1');
 assert.equal(derivedRequests(app).length,0);
});
test('explicit derived-link intent survives initialization and checks only one page',async()=>{
 for(const before of [false,true]){
  const entry={method:'ui/notifications/tool-input',params:{arguments:{view:'runs',report:'fixture-report',derived:'1'}}};
  const app=fixture('training',{ownOrigin:false,beforeInitialize:before?[entry]:[]});
  if(!before){await settle();app.sendNotification(entry.method,entry.params)}
  await settle();assert.equal(derivedRequests(app).length,1);
  assert.match(app.ids.get('inspection').textContent,/No readable derived runs were found on the checked report pages/);
  assert.equal(derivedAction(app).textContent,'Check derived runs again');
 }
});
test('denied derived-parent paging remains retryable without provider text, titles or cursor advance',async()=>{
 const app=fixture('training',{ownOrigin:false,deniedDerived:true});await settle();
 await derivedAction(app).onclick();await settle();
 assert.match(app.ids.get('inspection').textContent,/Derived runs could not be checked/);
 assert.doesNotMatch(app.ids.get('inspection').textContent,/private provider/);
 assert.equal(derivedAction(app).textContent,'Retry derived runs');
 await derivedAction(app).onclick();await settle();
 assert.deepEqual(derivedRequests(app).map(call=>call.args.cursor),[null,null]);
});
test('changing the selected parent discards an older derived-page response',async()=>{
 const app=fixture('training',{ownOrigin:false,holdDerivedRead:true,derivedPages:{initial:{reports:[{report:'old-child',scenario:'Private old child',createdAt:'2026-11-24T12:00:00Z'}],nextCursor:null}}});await settle();
 derivedAction(app).onclick();await settle();
 app.sendNotification('ui/notifications/tool-input',{arguments:{view:'runs',report:'another-parent'}});await settle();
 app.releaseDerivedReads();await settle();
 assert.doesNotMatch(app.ids.get('inspection').textContent,/Private old child/);
 assert.equal(derivedRequests(app).length,1);
 assert.equal(derivedAction(app).textContent,'Find derived runs');
});

test('exhausted or empty derived browsing can explicitly recheck from the first native page',async()=>{
 const app=fixture('training',{ownOrigin:false});await settle();
 await derivedAction(app).onclick();await settle();
 assert.equal(derivedAction(app).textContent,'Check derived runs again');
 await derivedAction(app).onclick();await settle();
 assert.deepEqual(derivedRequests(app).map(call=>call.args.cursor),[null,null]);
});

test('a failed later derived page preserves its cursor and already verified children for retry',async()=>{
 const child={report:'readable-child',scenario:'Locomotion',participant:'Selected robot',createdAt:'2026-11-24T12:00:00Z'};
 const app=fixture('training',{ownOrigin:false,deniedDerivedCursor:'earlier',derivedPages:{initial:{reports:[child],nextCursor:'earlier'}}});await settle();
 await derivedAction(app).onclick();await settle();
 await derivedAction(app).onclick();await settle();
 assert.equal(derivedAction(app).textContent,'Retry derived runs');
 assert.match(app.ids.get('inspection').textContent,/Selected robot · Locomotion/);
 assert.doesNotMatch(app.ids.get('inspection').textContent,/No further accessible report pages/);
 await derivedAction(app).onclick();await settle();
 assert.deepEqual(derivedRequests(app).map(call=>call.args.cursor),[null,'earlier','earlier']);
});


test('a naturally ended grid movie holds its mapped endpoint without pausing healthy independent players',async()=>{
 const app=fixture('game',{grid:true,unequalGrid:true});await settle();
 const root=app.ids.get('inspection'),panes=root.querySelectorAll('.comparison-pane'),first=panes[0].querySelector('video'),healthy=panes[1].querySelector('video');
 await healthy.play();first.currentTime=.10;first.emit('ended');
 assert.equal(first.currentTime,.05);
 assert.match(panes[0].querySelector('.comparison-clock').textContent,/Trial ended at 0.005 simulated s · 0.050 media s.*Holding its final verified frame/);
 assert.equal(healthy.paused,false);
 first.currentTime=0;first.emit('seeking');
 assert.equal(panes[0].querySelector('.comparison-clock').textContent,'Independent media clock.');
 const partial=panes[2].querySelector('video');partial.emit('ended');
 assert.match(panes[2].querySelector('.comparison-clock').textContent,/Recording ends at 0.500 simulated s/);
 assert.doesNotMatch(panes[2].querySelector('.comparison-clock').textContent,/Trial ended/);
 assert.equal(healthy.paused,false);
 assert.equal(panes[3].querySelector('video'),null);
});

test('asynchronous grid seeking preserves aligned native-event clock labels after a held endpoint',async()=>{
 const app=fixture('game',{grid:true,nativeHeads:true,mappedChoices:true});await settle();
 const root=app.ids.get('inspection'),panes=root.querySelectorAll('.comparison-pane'),first=panes[0].querySelector('video'),second=panes[1].querySelector('video');
 const clock=panes[0].querySelector('.comparison-clock'),events=root.querySelectorAll('select').find(element=>element.attributes['aria-label']==='Shared native semantic event');
 const native=events.children.find(option=>option.textContent.includes('choose/red/tag')&&!option.textContent.includes('semantic only'));
 assert.ok(native,'the native choice maps to the actual start frame before the last movie frame');
 first.currentTime=2;first.emit('ended');assert.match(clock.textContent,/Holding its final verified frame/);
 events.value=native.value;events.onchange();const alignedLabel=clock.textContent;
 assert.equal(first.currentTime,0);assert.doesNotMatch(alignedLabel,/Independent media clock|Holding/);
 assert.match(root.querySelector('.comparison-status').textContent,/Aligned to choose\/red\/tag/);
 queueMicrotask(()=>first.emit('seeking'));await settle();
 assert.equal(clock.textContent,alignedLabel);assert.match(root.querySelector('.comparison-status').textContent,/Aligned to/);
 queueMicrotask(()=>first.emit('seeked'));await settle();assert.equal(clock.textContent,alignedLabel);
 await first.play();await second.play();first.currentTime=2;first.emit('ended');
 const heldLabel=clock.textContent;assert.match(heldLabel,/Holding its final verified frame/);assert.equal(second.paused,true);
 queueMicrotask(()=>first.emit('seeking'));await settle();queueMicrotask(()=>first.emit('seeked'));await settle();
 assert.equal(clock.textContent,heldLabel,'late endpoint seek events preserve the held-frame label');
 const relative=root.querySelectorAll('input').find(element=>element.attributes['aria-label']==='Seek both recordings relative to selected event');
 relative.value='.5';relative.oninput();assert.equal(clock.textContent,alignedLabel);
 queueMicrotask(()=>first.emit('seeking'));await settle();queueMicrotask(()=>first.emit('seeked'));await settle();
 assert.equal(clock.textContent,alignedLabel,'a relative aligned seek restores the event clock rather than independent copy');
 first.currentTime=2;first.emit('ended');assert.match(clock.textContent,/Holding its final verified frame/);
 first.currentTime=0;queueMicrotask(()=>first.emit('seeking'));await settle();queueMicrotask(()=>first.emit('seeked'));await settle();
 assert.equal(clock.textContent,'Independent media clock.');
 assert.match(root.textContent,/Other independent recordings continue, while aligned players pause together/);
});


const fixtureModel={repository:'56'.repeat(16),revision:'78'.repeat(32),path:'robots/native/urdf/selected.urdf',sha256:'ab'.repeat(32)};
const modelRequests=app=>app.readRequests.filter(call=>call.name==='list_runs'&&call.args.model);
const modelAction=(root)=>root.querySelectorAll('button').find(button=>button.textContent==='Runs using this model');
const modelPageAction=root=>root.querySelector('.model-runs').querySelectorAll('button').find(button=>/^(Find model|Check earlier model|Check model|Retry model)/.test(button.textContent));
test('selected frozen model discovery is user initiated and pages past an empty page to failed and cancelled films',async()=>{
 const failed={report:'failed-model-run',scenario:'Locomotion',participant:'Selected robot',outcome:'failed',createdAt:'2026-11-24T12:00:00Z',recordingAvailable:true,recordingTrial:null};
 const cancelled={...failed,report:'cancelled-model-run',outcome:'cancelled',recordingAvailable:false};
 const app=fixture('motion',{ownOrigin:false,modelIdentity:fixtureModel,modelPages:{initial:{reports:[],nextCursor:'earlier'},earlier:{reports:[failed,cancelled],nextCursor:null}}});await settle();
 const root=app.ids.get('inspection');assert.equal(modelRequests(app).length,0);await modelAction(root).onclick();await settle();
 assert.equal(modelRequests(app).length,1);assert.deepEqual(JSON.parse(JSON.stringify(modelRequests(app)[0].args.model)),fixtureModel);
 assert.match(root.textContent,/No matching readable runs on this page. Earlier report pages remain/);
 await modelPageAction(root).onclick();await settle();assert.deepEqual(modelRequests(app).map(row=>row.args.cursor),[null,'earlier']);
 assert.match(root.textContent,/Locomotion · failed.*Recording available/);assert.match(root.textContent,/Locomotion · cancelled/);
 const selected=root.querySelector('.model-runs').querySelectorAll('button').find(button=>button.textContent.includes(' · failed · '));selected.onclick();await settle();
 assert.equal(app.openedReports.at(-1),'failed-model-run');assert.equal(app.readRequests.filter(call=>call.name==='inspect_run').at(-1).args.report,'failed-model-run');
});
test('model source denial is generic, an unreadable model has no action, and changed selection discards pending membership',async()=>{
 const denied=fixture('motion',{ownOrigin:false,modelIdentity:fixtureModel,deniedModel:true});await settle();await modelAction(denied.ids.get('inspection')).onclick();await settle();
 assert.match(denied.ids.get('inspection').textContent,/This model source or report page could not be checked/);
 assert.doesNotMatch(denied.ids.get('inspection').textContent,/private source\/provider|No readable matching runs/);
 const unreadable=fixture('motion',{ownOrigin:false,modelIdentity:fixtureModel,deniedAssets:true});await settle();assert.equal(modelAction(unreadable.ids.get('inspection')),undefined);
 const stale=fixture('motion',{ownOrigin:false,modelIdentity:fixtureModel,holdModelRead:true,modelPages:{initial:{reports:[{report:'stale-private-row',scenario:'Stale row must not appear'}],nextCursor:null}}});await settle();
 await modelAction(stale.ids.get('inspection')).onclick();stale.sendNotification('ui/notifications/tool-input',{arguments:{view:'runs',report:'new-selected-run'}});await settle();stale.releaseModelReads();await settle();
 assert.doesNotMatch(stale.ids.get('inspection').textContent,/Stale row must not appear/);
});
test('Projects and full-page review use the same exact model scope without eager report scans',async()=>{
 const projects=fixture('motion',{ownOrigin:false,projectsFixture:true,modelIdentity:fixtureModel});await settle();projects.ids.get('view-projects').onclick();await settle();
 assert.equal(modelRequests(projects).length,0);await modelAction(projects.ids.get('project-inspection')).onclick();await settle();assert.deepEqual(JSON.parse(JSON.stringify(modelRequests(projects)[0].args.model)),fixtureModel);
 const full=fixture('motion',{modelIdentity:fixtureModel});await settle();await modelAction(full.ids.get('inspection')).onclick();await settle();
 const url=new URL(full.openedWindows.at(-1)[0]);assert.equal(url.pathname,'/apps/sim/runs');assert.equal(url.searchParams.get('report'),'fixture-report');assert.deepEqual(JSON.parse(url.searchParams.get('model')),fixtureModel);
 const linked=fixture('motion',{ownOrigin:false,modelIdentity:fixtureModel,beforeInitialize:[{method:'ui/notifications/tool-input',params:{arguments:{view:'runs',report:'fixture-report',model:JSON.stringify(fixtureModel)}}}]});await settle();assert.equal(modelRequests(linked).length,1);
 const wrong=fixture('motion',{ownOrigin:false,modelIdentity:fixtureModel,beforeInitialize:[{method:'ui/notifications/tool-input',params:{arguments:{view:'runs',report:'fixture-report',model:JSON.stringify({...fixtureModel,revision:'cd'.repeat(32)})}}}]});await settle();assert.equal(modelRequests(wrong).length,0);
});


test('a paired model result opens its independently readable filmed trial using the normal row navigation',async()=>{
 const row={report:'paired-model-row',scenario:'Paired case',participant:'Red: selected · Blue: other',outcome:'interrupted',createdAt:'2026-11-24T12:00:00Z',recordingAvailable:true,recordingTrial:'trial-0002'};
 const app=fixture('game',{ownOrigin:false,modelIdentity:fixtureModel,modelPages:{initial:{reports:[row],nextCursor:null}}});await settle();
 await modelAction(app.ids.get('inspection')).onclick();await settle();const result=app.ids.get('inspection').querySelector('.model-runs').querySelectorAll('button').find(button=>button.textContent.includes('Paired Case'));
 assert.ok(result);result.onclick();await settle();assert.equal(app.readRequests.filter(call=>call.name==='inspect_assets').at(-1).args.trial,'trial-0002');
});

test('actual paired workspace row keeps both roles after asset enrichment and a Recent runs refresh',async()=>{
 const item={report:'fixture-report',scenario:'scenarios/tag-lite3-go2.rhai',participant:'Red: Deep Robotics Lite3 · Blue: Unitree Go2',outcome:'completed',createdAt:'2026-11-24T06:00:00Z'};
 const other={report:'other-pair',scenario:'scenarios/tag-a1-go2.rhai',participant:'Red: Unitree A1 · Blue: Unitree Go2',outcome:'completed'};
 const app=fixture('game',{ownOrigin:false,trial:'trial-0000',holdAssetsRead:true,listing:[item,other],beforeInitialize:[{method:'ui/notifications/tool-input',params:{arguments:{view:'runs',report:item.report,view:'runs',trial:'trial-0000'}}}]});
 app.report.document.selection.participants={red:{name:'Deep Robotics Lite3'},blue:{name:'Unitree Go2'}};
 Object.assign(app.assetData.selection,{missionName:'Lite3 and Go2 in Open Court',robot:{name:'Deep Robotics Lite3'},scene:{name:'OpenCourt'},projectName:'Team source'});
 app.assetData.participants={red:app.assetData.selection,blue:{...app.assetData.selection,robot:{name:'Unitree Go2'}}};
 const heading=()=>app.ids.get('reports').querySelector('strong').textContent;
 await settle();assert.match(heading(),/Red: Deep Robotics Lite3 · Blue: Unitree Go2/);
 const calls=app.calls.filter(name=>name==='inspect_assets').length;
 app.releaseAssetRead();await settle();
 const expected='Red: Deep Robotics Lite3 · Blue: Unitree Go2 · OpenCourt · Tag Lite3 Go2 · Team source';
 assert.equal(heading(),expected);assert.equal(app.ids.get('reports').querySelector('button').attributes.title,expected);
 assert.match(app.ids.get('inspection').textContent,/Red: Deep Robotics Lite3 · Blue: Unitree Go2/);
 await app.ids.get('refresh').onclick();await settle();
 assert.match(heading(),/Red: Deep Robotics Lite3 · Blue: Unitree Go2/);app.releaseAssetRead();await settle();assert.equal(heading(),expected);
 assert.equal(app.ids.get('reports').querySelectorAll('strong')[1].textContent,'Red: Unitree A1 · Blue: Unitree Go2 · Tag A1 Go2');
 assert.equal(app.calls.filter(name=>name==='inspect_assets').length,calls+1,'explicit refresh reauthorizes selected assets');
 assert.equal(app.ids.get('error').textContent,'');
});

test('denied paired enrichment preserves only readable retained role labels while ordinary rows remain single-robot',async()=>{
 const item={report:'fixture-report',scenario:'scenarios/tag-pillars.rhai',participant:'Red: Source red model · Blue: Source blue model',outcome:'completed'};
 const denied=fixture('game',{ownOrigin:false,deniedAssets:true,listing:[item]});await settle();
 const title=denied.ids.get('reports').querySelector('strong').textContent;
 assert.equal(title,'Red: Source red model · Blue: Source blue model · Tag Pillars');
 assert.doesNotMatch(title,/Current source unavailable|private/);
 const ordinary=fixture('motion',{ownOrigin:false,listing:[{report:'fixture-report',scenario:'scenarios/locomotion.rhai',participant:'Unitree Go2',outcome:'completed'}]});await settle();
 const single=ordinary.ids.get('reports').querySelector('strong').textContent;
 assert.match(single,/Unitree Go2 · Open Court · Locomotion/);assert.doesNotMatch(single,/Red:|Blue:/);
});

const groupPlay=app=>app.ids.get('inspection').querySelectorAll('button').find(button=>button.textContent==='Play available recordings');
const comparisonPanes=app=>app.ids.get('inspection').querySelectorAll('.comparison-pane');
const retryRecording=pane=>pane.querySelectorAll('button').find(button=>button.textContent==='Retry recording');
function alignRecordedChoice(app){
 const events=app.ids.get('inspection').querySelectorAll('select').find(element=>element.attributes['aria-label']==='Shared native semantic event');
 const choice=events.children.find(option=>option.textContent.includes('choose/red/tag')&&!option.textContent.includes('semantic only'));
 assert(choice);events.value=choice.value;events.onchange();return events;
}
test('one rejected independent play leaves healthy grid recordings playing and group Play skips the failed tile',async()=>{
 const app=fixture('game',{grid:true});await settle();
 const panes=comparisonPanes(app),videos=panes.map(pane=>pane.querySelector('video'));let attempts=0;
 videos[1].play=()=>{attempts++;return Promise.reject(new Error('synthetic play rejection, not a native transport diagnosis'))};
 await groupPlay(app).onclick();await settle();
 assert.equal(attempts,1);assert.equal(videos[1].paused,true);
 for(const index of [0,2,3])assert.equal(videos[index].paused,false);
 assert.equal(retryRecording(panes[1]).hidden,false);
 assert.match(panes[1].querySelector('.comparison-clock').textContent,/Recording unavailable/);
 assert.match(app.ids.get('inspection').querySelector('.comparison-status').textContent,/Other independent recordings can continue/);
 await groupPlay(app).onclick();assert.equal(attempts,1,'a group Play is not an implicit retry');
 for(const index of [0,2,3])assert.equal(videos[index].paused,false);
});
test('native media error stops only its independent tile; explicit retry reloads the same route and stays paused',async()=>{
 const app=fixture('game',{grid:true});await settle();
 const panes=comparisonPanes(app),videos=panes.map(pane=>pane.querySelector('video')),failed=videos[2],route=failed.src;
 await groupPlay(app).onclick();
 failed.error={code:2};failed.emit('error');
 assert.equal(failed.paused,true);for(const index of [0,1,3])assert.equal(videos[index].paused,false);
 const retry=retryRecording(panes[2]);assert.equal(retry.hidden,false);retry.onclick();
 assert.equal(failed.loadCalls,1);assert.equal(failed.src,route);assert.equal(retry.disabled,true);assert.equal(failed.paused,true);
 failed.readyState=1;failed.emit('loadedmetadata');
 assert.equal(retry.hidden,true);assert.equal(failed.paused,true,'metadata success never starts playback');
 assert.match(panes[2].querySelector('.comparison-clock').textContent,/Recording reloaded/);
 await groupPlay(app).onclick();assert(videos.every(video=>video.paused===false));
});
test('a denied retry stays explicit and never creates a player or retry route for withheld media',async()=>{
 const app=fixture('game',{grid:true,unequalGrid:true});await settle();
 const panes=comparisonPanes(app),failed=panes[1].querySelector('video'),healthy=panes[0].querySelector('video');
 await groupPlay(app).onclick();failed.error={code:4};failed.emit('error');
 const retry=retryRecording(panes[1]);retry.onclick();failed.error={code:4};failed.emit('error');await settle();
 assert.equal(failed.loadCalls,1,'no automatic retry on persistent media refusal');
 assert.equal(retry.hidden,false);assert.equal(retry.disabled,false);assert.equal(healthy.paused,false);
 assert.equal(panes[3].querySelector('video'),null);assert.equal(retryRecording(panes[3]),undefined);
 assert.match(panes[1].querySelector('.comparison-clock').textContent,/Current report and member access/);
});
test('a rejected play in an explicit native-event alignment pauses the coupled group without marking healthy siblings failed',async()=>{
 const app=fixture('game',{grid:true,nativeHeads:true,mappedChoices:true});await settle();
 const panes=comparisonPanes(app),videos=panes.map(pane=>pane.querySelector('video')),events=alignRecordedChoice(app);
 videos[1].play=()=>Promise.reject(new Error('synthetic aligned play rejection'));
 await groupPlay(app).onclick();await settle();
 assert(videos.every(video=>video.paused));assert.equal(events.value,'');
 assert.match(app.ids.get('inspection').querySelector('.comparison-status').textContent,/Aligned playback was paused/);
 assert.equal(retryRecording(panes[1]).hidden,false);
 for(const index of [0,2,3])assert.equal(retryRecording(panes[index]).hidden,true);
 await groupPlay(app).onclick();for(const index of [0,2,3])assert.equal(videos[index].paused,false);
});
test('native media failure during aligned playback pauses peers and failed required media cannot be silently skipped',async()=>{
 const app=fixture('game',{grid:true,nativeHeads:true,mappedChoices:true});await settle();
 const panes=comparisonPanes(app),videos=panes.map(pane=>pane.querySelector('video'));alignRecordedChoice(app);
 await groupPlay(app).onclick();videos[0].error={code:2};videos[0].emit('error');
 assert(videos.every(video=>video.paused));
 alignRecordedChoice(app);assert.equal(groupPlay(app).disabled,true);
 const relative=app.ids.get('inspection').querySelectorAll('input').find(element=>element.attributes['aria-label']==='Seek both recordings relative to selected event');
 assert.equal(relative.disabled,true);await groupPlay(app).onclick();assert(videos.every(video=>video.paused));
 const route=videos[0].src;retryRecording(panes[0]).onclick();assert.equal(videos[0].src,route);assert.equal(videos[0].loadCalls,1);
 videos[0].readyState=1;videos[0].emit('loadedmetadata');assert.equal(groupPlay(app).disabled,false);
 assert(videos.every(video=>video.paused));
});
test('independent group Play preserves mapped held endpoints until the user seeks back',async()=>{
 const app=fixture('game',{grid:true,unequalGrid:true});await settle();
 const panes=comparisonPanes(app),ended=panes[0].querySelector('video'),healthy=panes[1].querySelector('video');
 ended.currentTime=.1;ended.ended=true;ended.emit('ended');await groupPlay(app).onclick();
 assert.equal(ended.currentTime,.05);assert.equal(ended.paused,true);assert.equal(healthy.paused,false);
 ended.currentTime=0;ended.ended=false;ended.emit('seeking');await groupPlay(app).onclick();
 assert.equal(ended.paused,false);assert.equal(ended.currentTime,0);
});

test('an independently playing tile outside a valid alignment cannot pause the aligned recordings when it fails',async()=>{
 const app=fixture('game',{grid:true,nativeHeads:true,mappedChoices:true,withoutTrialHistory:2});await settle();
 const panes=comparisonPanes(app),videos=panes.map(pane=>pane.querySelector('video')),events=alignRecordedChoice(app),id=events.value;
 await groupPlay(app).onclick();assert.equal(videos[2].paused,true);
 await videos[2].play();videos[2].error={code:2};videos[2].emit('error');
 queueMicrotask(()=>videos[2].emit('pause'));await settle();
 retryRecording(panes[2]).onclick();videos[2].emit('ratechange');videos[2].emit('seeking');
 assert.equal(videos[2].paused,true);for(const index of [0,1,3])assert.equal(videos[index].paused,false);
 assert.equal(events.value,id);assert.match(app.ids.get('inspection').querySelector('.comparison-status').textContent,/Aligned recordings can continue/);
});


const selectedReportRetry=app=>app.ids.get('inspection').querySelectorAll('button').find(button=>button.textContent==='Retry selected run');
test('failed selected report replaces initial loading and manually retries exact native entry with derived/model requests intact',async()=>{
 const point='run-'+String(3).padStart(32,'0')+':4';
 const app=fixture('game',{ownOrigin:false,nativeHeads:true,modelIdentity:fixtureModel,reportFailures:1,beforeInitialize:[{method:'ui/notifications/tool-input',params:{arguments:{view:'runs',report:'fixture-report',trial:'trial-0002',point,derived:'1',model:JSON.stringify(fixtureModel)}}}]});await settle();
 assert.equal(app.openedReports.length,1);assert.match(app.ids.get('inspection').textContent,/The selected run could not be opened/);
 assert.doesNotMatch(app.ids.get('inspection').textContent,/Reading your recent runs|private provider/);assert.equal(app.ids.get('error').textContent,'');
 assert.equal(derivedRequests(app).length,0);assert.equal(modelRequests(app).length,0);assert.equal(app.calls.includes('inspect_assets'),false);
 const retry=selectedReportRetry(app);assert.ok(retry);retry.onclick();retry.onclick();await settle();
 assert.deepEqual(app.openedReports,['fixture-report','fixture-report']);assert.equal(selectedReportRetry(app),undefined);
 assert.match(app.ids.get('inspection').textContent,/Source red model/);assert.equal(derivedRequests(app).length,1);assert.equal(modelRequests(app).length,1);
 const assets=app.readRequests.filter(call=>call.name==='inspect_assets').at(-1),history=app.readRequests.filter(call=>call.name==='inspect_timeline').at(-1);
 assert.equal(assets.args.trial,'trial-0002');assert.equal(history.args.trial,'trial-0002');assert.equal(history.args.point,point);
 assert.deepEqual(JSON.parse(JSON.stringify(modelRequests(app)[0].args.model)),fixtureModel);
});
test('ordinary failed report has an actionable neutral state without retaining an older outcome or retrying automatically',async()=>{
 const app=fixture('motion',{ownOrigin:false,reportFailureIds:['next-unavailable']});await settle();assert.match(app.ids.get('inspection').textContent,/15.0 simulated seconds/);
 app.sendNotification('ui/notifications/tool-input',{arguments:{view:'runs',report:'next-unavailable'}});await settle();
 assert.match(app.ids.get('inspection').textContent,/Retry this selection or choose another run/);assert.doesNotMatch(app.ids.get('inspection').textContent,/15.0 simulated seconds|private provider|Reading your recent runs/);
 assert.deepEqual(app.openedReports,['fixture-report','next-unavailable']);assert.ok(selectedReportRetry(app));
});
test('a late failed selection and its detached retry cannot clobber a newer readable report',async()=>{
 const app=fixture('motion',{ownOrigin:false,reportFailures:1,holdRunRead:true});await settle();
 app.sendNotification('ui/notifications/tool-input',{arguments:{view:'runs',report:'new-readable-report'}});await settle();app.releaseRunRead(1);await settle();
 assert.equal(app.ids.get('report-id').value,'new-readable-report');assert.match(app.ids.get('inspection').textContent,/15.0 simulated seconds/);
 app.releaseRunRead(0);await settle();assert.equal(app.ids.get('report-id').value,'new-readable-report');assert.equal(selectedReportRetry(app),undefined);assert.equal(app.ids.get('error').textContent,'');assert.match(app.ids.get('inspection').textContent,/15.0 simulated seconds/);assert.deepEqual(app.openedReports,['fixture-report','new-readable-report']);
 const failed=fixture('motion',{ownOrigin:false,reportFailures:1});await settle();const detached=selectedReportRetry(failed);assert.ok(detached);
 failed.sendNotification('ui/notifications/tool-input',{arguments:{view:'runs',report:'replacement'}});await settle();const count=failed.openedReports.length;detached.onclick();await settle();assert.equal(failed.openedReports.length,count);assert.equal(failed.ids.get('report-id').value,'replacement');
});
test('a pending report refusal cannot replace newly selected project content',async()=>{
 const app=fixture('motion',{ownOrigin:false,reportFailures:1,holdRunRead:true});await settle();app.ids.get('view-projects').onclick();await settle();
 assert.match(app.ids.get('project-inspection').textContent,/Go2 locomotion gates/);app.releaseRunRead();await settle();
 assert.equal(app.ids.get('run-view').hidden,true);assert.doesNotMatch(app.ids.get('project-inspection').textContent,/could not be opened/);assert.equal(selectedReportRetry(app),undefined);assert.equal(app.ids.get('error').textContent,'');
});

// Faithful retained-report shape: input-read infrastructure failure, null physical,
// no output members, but both frozen participants. No Task status is synthesized.
test('a failed execution without physical outputs keeps both identities and no phantom media or history error',async()=>{
 const actual=process.env.SIM_INFRASTRUCTURE_FAILED_REPORT_JSON?JSON.parse(fs.readFileSync(process.env.SIM_INFRASTRUCTURE_FAILED_REPORT_JSON,'utf8')):null;
 const document=actual?.document||actual||{physical:null,infrastructureError:'caller-bound Lore file read failed',executionGateClosed:false,outputs:{},incompleteOutputs:[],selection:{missionName:'Selected pair exercise',participants:{red:{name:'Deep Robotics Lite3'},blue:{name:'Unitree Go2'}}}};
 for(const ownOrigin of [true,false]){
  const app=fixture('motion',{ownOrigin,failedProjection:document});await settle();
  const root=app.ids.get('inspection'),text=root.textContent;
  assert.equal(root.querySelector('.outcome').textContent,'failed');
  assert.match(text,/The simulation failed. No physical result was retained/);
  assert.match(text,/Red: Deep Robotics Lite3/);assert.match(text,/Blue: Unitree Go2/);
  assert.match(text,/No recording or frame map was retained with this failed execution/);
  assert.match(text,/No native semantic snapshot was retained/);
  assert.match(text,/Retained diagnostic: caller-bound Lore file read failed/);
  assert.doesNotMatch(text,/historical run|not currently readable|Timeline did not load|Reading the retained semantic snapshot|0\.0 simulated seconds/);
  assert.equal(root.querySelectorAll('video').length,0);
  assert.equal(app.calls.filter(name=>name==='inspect_timeline').length,0);
 }
});
test('a retained optional snapshot and recording remain independently readable without physical telemetry',async()=>{
 const app=fixture('motion',{failedProjection:{physical:null,infrastructureError:'native execution failed',outputs:{video:{artifact:'retained-video'},frameTimeMap:{artifact:'retained-map'},semanticSnapshot:{artifact:'retained-snapshot'}}}});await settle();
 const root=app.ids.get('inspection');
 assert.equal(root.querySelector('.outcome').textContent,'failed');
 assert.equal(root.querySelectorAll('video').length,1);
 assert.equal(app.selectedHistories.length,1);
 assert.match(root.textContent,/The recording is available/);
 assert.doesNotMatch(root.textContent,/No native semantic snapshot was retained|historical run/);
});
test('ambiguous missing physical telemetry never invents an interrupted mission',async()=>{
 const app=fixture('motion',{failedProjection:{physical:null,outputs:{}}});await settle();
 assert.equal(app.ids.get('inspection').querySelector('.outcome').textContent,'Outcome unavailable');
 assert.doesNotMatch(app.ids.get('inspection').textContent,/The simulation failed/);
});

test('retained cancelled and interrupted physical outcomes take precedence over infrastructure diagnostics',async()=>{
 for(const status of ['cancelled','interrupted','failed']){
  const mission={status,physicsDtNs:5000000,completedPhysicsSteps:'1',observations:[],unreportedPhysicalTailKnown:true};
  const app=fixture('motion',{failedProjection:{physical:{mission,recording:{status:'partial'}},infrastructureError:'native finalization failed',outputs:{video:{artifact:'retained-video'},frameTimeMap:{artifact:'retained-map'},semanticSnapshot:{artifact:'retained-snapshot'}}}});await settle();
  assert.equal(app.ids.get('inspection').querySelector('.outcome').textContent,status);
  assert.match(app.ids.get('inspection').textContent,/A partial recording is available/);
  assert.doesNotMatch(app.ids.get('inspection').textContent,/The simulation failed. No physical result was retained/);
 }
});

test('Projects keeps verified mixed-role cores visible with shared optional context unavailable',async()=>{
 const data=inspectedDefinition({scenario:'scenarios/pair.rhai',name:'Verified pair'}),core=data.selections.robot;
 data.control='virtual_tag';data.selections={red:{...core,robot:{...core.robot,name:'Verified Red model'},governingMission:null,scene:null},blue:{...core,robot:{...core.robot,name:'Verified Blue model'},governingMission:null,scene:null}};
 data.notices=['Red and Blue’s governing mission source did not finish for this request.','Red’s native stage preview is unavailable for this request.'];
 const app=fixture('motion',{ownOrigin:false,beforeInitialize:[{method:'ui/notifications/tool-result',params:{result:scenarioResult(data)}}]});await settle();
 const text=app.ids.get('project-inspection').textContent;
 assert.match(text,/Red: Verified Red model/);assert.match(text,/Blue: Verified Blue model/);
 assert.match(text,/Red participant/);assert.match(text,/Blue participant/);assert.match(text,/Red and Blue’s governing mission/);
 assert.equal(app.projectCalls.length,0);assert.equal(app.calls.filter(name=>name==='inspect_scenario').length,0);
});
test('Projects retains an unavailable authored seat without guessing its robot or hiding the readable sibling',async()=>{
 const data=inspectedDefinition({scenario:'scenarios/pair.rhai'}),core=data.selections.robot;
 data.control='virtual_tag';data.selections={blue:{...core,robot:{...core.robot,name:'Readable Blue model'}}};data.notices=['Red’s robot source could not be read and verified for this request.'];
 const app=fixture('motion',{ownOrigin:false,beforeInitialize:[{method:'ui/notifications/tool-result',params:{result:scenarioResult(data)}}]});await settle();
 const text=app.ids.get('project-inspection').textContent;
 assert.match(text,/Red: source details unavailable/);assert.match(text,/Blue: Readable Blue model/);
 assert.match(text,/Red participant/);assert.match(text,/Robot source details are unavailable/);
 assert.doesNotMatch(text,/Red: Readable Blue model/);
 assert.equal(app.projectCalls.length,0);
});

test('own-origin recorded trial buttons use native local review routes when bootstrap assets omit MCP reviewUri',async()=>{
 const point='run-fixture-native:65';
 const app=fixture('game',{ownAssetsWithoutReviewUri:true,trial:'trial-0002',locationPoint:point});await settle();
 assert.equal(app.assetData.reviewUri,undefined);
 const root=app.ids.get('inspection'),other=root.querySelectorAll('select').find(select=>select.attributes['aria-label']==='Another recorded trial');
 other.value='trial-0001';await root.querySelectorAll('button').find(button=>button.textContent==='Compare trials').onclick();await settle();
 const comparison=new URL(app.openedWindows.at(-1)[0]);
 assert.equal(comparison.origin,'https://sim.example');assert.equal(comparison.pathname,'/review/fixture-report');assert.equal(comparison.searchParams.get('trial'),'trial-0002');assert.equal(comparison.searchParams.get('compareTrial'),'trial-0001');assert.equal(comparison.searchParams.get('compare'),'fixture-report');assert.equal(comparison.searchParams.has('point'),false);
 await root.querySelectorAll('button').find(button=>button.textContent==='Review all four trials').onclick();await settle();
 const grid=new URL(app.openedWindows.at(-1)[0]);assert.equal(grid.origin,'https://sim.example');assert.equal(grid.searchParams.get('view'),'trials');assert.equal(grid.searchParams.get('trial'),'trial-0002');assert.equal(grid.searchParams.get('point'),point);assert.equal(grid.searchParams.has('compare'),false);assert.equal(grid.searchParams.has('compareTrial'),false);
 assert.equal(app.ids.get('error').textContent,'');assert.equal(app.calls.filter(name=>name==='inspect_assets').length,0);
});
test('embedded recorded trial buttons retain caller-authorized matching URI and denied assets do not get an own-origin fallback',async()=>{
 const app=fixture('game',{ownOrigin:false,explicitReport:true});await settle();
 const root=app.ids.get('inspection'),current=root.querySelectorAll('select').find(select=>select.attributes['aria-label']==='Recorded paired trial').value,other=root.querySelectorAll('select').find(select=>select.attributes['aria-label']==='Another recorded trial');
 other.value=current==='trial-0001'?'trial-0002':'trial-0001';await root.querySelectorAll('button').find(button=>button.textContent==='Compare trials').onclick();await settle();
 const open=app.nativeCalls.filter(call=>call.method==='ui/open-link').at(-1),url=new URL(open.params.url);assert.equal(url.searchParams.get('trial'),current);assert.equal(url.searchParams.get('compareTrial'),other.value);
 const denied=fixture('game',{ownOrigin:false,deniedAssets:true});await settle();
 await denied.ids.get('inspection').querySelectorAll('button').find(button=>button.textContent==='Review all four trials').onclick();await settle();
 assert.equal(denied.nativeCalls.filter(call=>call.method==='ui/open-link').length,0);assert.match(denied.ids.get('error').textContent,/Current source unavailable/);
});

test('a stale embedded trial button reply cannot open the previous run after navigation',async()=>{
 const app=fixture('game',{ownOrigin:false,holdAssetsRead:true});await settle();
 const root=app.ids.get('inspection'),button=root.querySelectorAll('button').find(button=>button.textContent==='Compare trials');
 const pending=button.onclick();await settle();
 app.sendNotification('ui/notifications/tool-input',{arguments:{view:'runs',report:'another-readable-report'}});await settle();
 app.releaseAssetRead(1);await pending;await settle();
 assert.equal(app.nativeCalls.filter(call=>call.method==='ui/open-link').length,0);assert.equal(app.ids.get('error').textContent,'');
 app.releaseAssetRead(0);app.releaseAssetRead(0);await settle();
});
test('own-origin trial navigation remains available from its authorized report when optional source assets are absent',async()=>{
 const app=fixture('game',{deniedAssets:true,trial:'trial-0002'});await settle();
 const root=app.ids.get('inspection'),other=root.querySelectorAll('select').find(select=>select.attributes['aria-label']==='Another recorded trial');other.value='trial-0001';
 await root.querySelectorAll('button').find(button=>button.textContent==='Compare trials').onclick();await settle();
 assert.equal(new URL(app.openedWindows.at(-1)[0]).searchParams.get('compareTrial'),'trial-0001');
 other.value='trial-0009';const count=app.openedWindows.length;await root.querySelectorAll('button').find(button=>button.textContent==='Compare trials').onclick();await settle();assert.equal(app.openedWindows.length,count);
});

test('a missing same-batch media projection stays retryable and never relabels a measured point semantic-only',async()=>{
 for(const missingComparisonMedia of [0,1]){
  const app=fixture('game',{paired:true,sameBatch:true,nativeHeads:true,missingComparisonMedia});await settle();
  const panes=app.ids.get('inspection').querySelectorAll('.comparison-pane'),missing=panes[missingComparisonMedia];
  assert.equal(missing.querySelectorAll('video').length,0);assert.equal(panes[1-missingComparisonMedia].querySelectorAll('video').length,1);
  assert.match(missing.querySelector('.recording-status').textContent,/recording was retained, but playback or frame mapping is unavailable/);
  assert.doesNotMatch(missing.querySelector('.recording-status').textContent,/The recording is available/);
  app.chooseNative(missingComparisonMedia,{step:4,point:'native-selected-point:65'});
  assert.match(missing.querySelector('.comparison-clock').textContent,/no verified frame mapping for this request/);
  assert.match(missing.querySelector('.comparison-clock').textContent,/Reload comparison/);
  assert.doesNotMatch(missing.querySelector('.comparison-clock').textContent,/semantic-only/);
  const eventList=app.ids.get('inspection').querySelectorAll('select').find(select=>select.attributes['aria-label']==='Shared native semantic event');assert.ok(eventList.children.some(option=>option.textContent.includes('frame mapping unavailable')));
  assert.equal(app.ids.get('refresh').textContent,'Reload comparison');app.ids.get('refresh').onclick();assert.equal(app.reloads.length,1);
 }
});
test('positively semantic-only branches and refused points keep their existing explanations',async()=>{
 const semantic=fixture('game',{paired:true,sameBatch:true,nativeHeads:true,semanticOnlySide:1});await settle();semantic.chooseNative(1,{step:4,point:'native-branch-point'});
 const pane=semantic.ids.get('inspection').querySelectorAll('.comparison-pane')[1];assert.match(pane.textContent,/This native branch has no matching retained recording/);assert.match(pane.querySelector('.comparison-clock').textContent,/semantic-only/);assert.doesNotMatch(pane.textContent,/playback or frame mapping is unavailable/);
 const refused=fixture('game',{paired:true,sameBatch:true,nativeHeads:true,unavailablePointSide:1});await settle();const unavailable=refused.ids.get('inspection').querySelectorAll('.comparison-pane')[1];assert.match(unavailable.textContent,/requested native point could not be opened/);assert.doesNotMatch(unavailable.textContent,/semantic-only|The recording was retained, but playback/);
});

test('withheld comparison media keeps its access warning and exposes no substitute player',async()=>{
 const app=fixture('game',{paired:true,sameBatch:true,nativeHeads:true,missingComparisonMedia:0,deniedAssets:true});await settle();
 const pane=app.ids.get('inspection').querySelectorAll('.comparison-pane')[0];assert.equal(pane.querySelectorAll('video').length,0);assert.equal(pane.querySelectorAll('button').filter(button=>button.textContent==='Retry recording').length,0);
 assert.match(pane.querySelector('.recording-status').textContent,/retained recording is not currently readable/);assert.doesNotMatch(pane.textContent,/The recording is available/);
 app.chooseNative(0,{step:4,point:'native-selected-point'});assert.match(pane.querySelector('.comparison-clock').textContent,/no verified frame mapping/);assert.doesNotMatch(pane.querySelector('.comparison-clock').textContent,/semantic-only/);
});


test('authored Flat source shows standing and wheel treatment only when present, including explicit zero',async()=>{
 for(const settings of [{},{relStandingEnvs:0.20,wheelVelPenaltyWeight:-0.01},{relStandingEnvs:0,wheelVelPenaltyWeight:0}]){
  const data=inspectedDefinition();Object.assign(data.selections.robot.nativeEnvironment,settings);
  const app=fixture('training',{ownOrigin:false,beforeInitialize:[{method:'ui/notifications/tool-result',params:{result:scenarioResult(data)}}]});await settle();
  const text=app.ids.get('project-inspection').textContent;
  if(Object.keys(settings).length){assert.match(text,new RegExp((settings.relStandingEnvs*100)+'% standing commands'));assert.match(text,new RegExp((settings.wheelVelPenaltyWeight<0?'−0\\.01':'0')+' wheel-speed penalty weight'));}
  else assert.doesNotMatch(text,/standing commands|wheel-speed penalty weight/);
  const run=fixture('training',{ownOrigin:false});await settle();Object.assign(run.assetData.selection.nativeEnvironment,settings);
  run.sendNotification('ui/notifications/tool-input',{arguments:{view:'runs',report:'fixture-report'}});await settle();
  const retained=run.ids.get('inspection').textContent;
  if(Object.keys(settings).length){assert.match(retained,new RegExp((settings.relStandingEnvs*100)+'% standing commands'));assert.match(retained,/wheel-speed penalty weight/);}
  else assert.doesNotMatch(retained,/standing commands|wheel-speed penalty weight/);
 }
});

test('historical JSON source stays a raw pinned link while media and inspection remain usable',async()=>{
 const source={...pinnedRunDefinition,scenario:'scenarios/locomotion.json'};
 const app=fixture('motion',{ownOrigin:false,definitionSource:source});await settle();
 app.assetData.definition={viewUri:'/exact/original-source'};
 app.sendNotification('ui/notifications/tool-input',{arguments:{view:'runs',report:'fixture-report'}});await settle();
 assert.equal(definitionAction(app),undefined);
 const original=app.ids.get('inspection').querySelectorAll('button').find(button=>button.textContent==='Original pinned source');assert.ok(original);
 await original.onclick();assert.equal(app.nativeCalls.at(-1).params.url,'/exact/original-source');
 const replay=app.ids.get('inspection').querySelectorAll('button').find(button=>button.textContent==='Run the pinned simulation again');assert.equal(replay,undefined);
 assert.equal(app.nativeCalls.filter(call=>call.method==='tools/call'&&call.params.name==='run').length,0);
 assert.ok(recordingAction(app));
});


test('literal Projects view input opens discovery before or after initialization without selecting a run',async()=>{
 for(const before of [true,false]){
  const entry={method:'ui/notifications/tool-input',params:{arguments:{view:'projects'}}};
  const app=fixture('motion',{ownOrigin:false,beforeInitialize:before?[entry]:[]});
  if(!before){await settle();app.sendNotification(entry.method,entry.params)}
  await settle();
  assert.equal(app.ids.get('project-view').hidden,false);assert.equal(app.ids.get('run-view').hidden,true);
  assert.equal(app.openedReports.length,before?0:1);assert.equal(app.projectCalls.filter(c=>c.name==='inspect_scenario').length,1);
  app.sendNotification('ui/notifications/tool-input',{arguments:{view:'runs',report:'explicit-next-report'}});await settle();
  assert.equal(app.ids.get('project-view').hidden,true);assert.equal(app.openedReports.at(-1),'explicit-next-report');
 }
});

test('empty Rhai branch retains exact native Files navigation without another source read or branch scan',async()=>{
 const app=fixture('motion',{ownOrigin:false,projectsFixture:true,emptyProject:true,beforeInitialize:[{method:'ui/notifications/tool-input',params:{arguments:{view:'projects'}}}]});await settle();
 const view=app.ids.get('project-inspection');assert.match(view.textContent,/This revision has no current simulation entry points in the declared scenario directories/);assert.match(view.textContent,/Choose another project or browse its files/);
 const files=view.querySelectorAll('button').find(b=>b.textContent==='Browse pinned project files ↗');assert.ok(files);await files.onclick();await settle();
 const links=app.nativeCalls.filter(c=>c.method==='ui/open-link');assert.equal(links.length,1);
 const url=new URL(links[0].params.url,'https://hub.example');assert.equal(url.pathname,'/apps/repo/activity');
 assert.deepEqual(Object.fromEntries(url.searchParams),{view:'files',repository:'ab'.repeat(16),branch:'@'+'cd'.repeat(32),revision:'cd'.repeat(32)});
 assert.equal(app.openedWindows.length,0);assert.ok(!app.calls.includes('inspect_scenario'));assert.ok(!app.calls.includes('run'));
 assert.equal(app.projectCalls.filter(c=>c.name==='list_projects').length,2);
});

test('an explicit run input supersedes a bare Projects entry during initialization',async()=>{
 const app=fixture('motion',{ownOrigin:false,beforeInitialize:[
  {method:'ui/notifications/tool-input',params:{arguments:{view:'projects'}}},
  {method:'ui/notifications/tool-input',params:{arguments:{view:'runs',report:'explicit-selected-report'}}}
 ]});await settle();
 assert.deepEqual(app.openedReports,['explicit-selected-report']);assert.equal(app.projectCalls.length,0);
});

test('unreadable branch and refused or malformed definition remain errors rather than empty Rhai states',async()=>{
 for(const options of [{deniedProject:true},{deniedDefinition:true},{definitionFailure:'The authored definition must return a Rhai map.'}]){
  const app=fixture('motion',{ownOrigin:false,projectsFixture:true,...options});await settle();app.ids.get('view-projects').onclick();await settle();
  const review=app.ids.get('project-inspection');assert.match(review.textContent,options.definitionFailure?/must return a Rhai map/:/unavailable or not readable/);
  assert.doesNotMatch(review.textContent,/no Rhai simulations/);assert.ok(!review.querySelectorAll('button').some(b=>b.textContent==='Browse pinned project files ↗'));
  assert.ok(!app.calls.includes('run'));
  if(options.deniedProject){
   assert.equal(app.projectCalls.filter(call=>call.name==='inspect_scenario').length,0);
   assert.ok(app.projectCalls.some(call=>call.name==='list_projects'&&call.args.repository&&!call.args.branch));
  }
 }
});


test('standalone recording status requires the exact selected playable media even when video asset metadata is readable',async()=>{
 const app=fixture('game',{trial:'trial-0003',missingStandaloneMedia:true});await settle();
 const root=app.ids.get('inspection'),status=root.querySelector('.recording-status');
 assert.match(status.textContent,/recording or frame map is not currently readable/);assert.doesNotMatch(status.textContent,/recording is available/);
 assert.equal(root.querySelectorAll('video').length,0);assert.match(root.textContent,/Other retained evidence remains/);
 const retry=root.querySelector('.recording-retry');assert.equal(retry.textContent,'Retry recording');retry.onclick();assert.deepEqual(app.reloads,[true]);assert.equal(app.navigations.length,0);
 const ready=fixture('game',{trial:'trial-0003'});await settle();
 assert.equal(ready.ids.get('inspection').querySelector('.recording-status').textContent,'The recording is available.');
 assert.equal(ready.ids.get('inspection').querySelector('video').src,'/review/fixture-report/video?trial=trial-0003');
 assert.equal(ready.ids.get('inspection').querySelector('.recording-retry'),null);
});

test('standalone semantic-only and unknown-point states never advertise a neighboring recording',async()=>{
 const semantic=fixture('game',{semanticOnlyStandalone:true});await settle();
 const semanticRoot=semantic.ids.get('inspection');assert.match(semanticRoot.querySelector('.recording-status').textContent,/native branch has no matching retained recording/);
 assert.equal(semanticRoot.querySelectorAll('video').length,0);assert.equal(semanticRoot.querySelector('.recording-retry'),null);
 const unknown=fixture('game',{pointUnavailable:true});await settle();
 const unknownRoot=unknown.ids.get('inspection');assert.match(unknownRoot.querySelector('.recording-status').textContent,/requested native point could not be opened/);
 assert.equal(unknownRoot.querySelectorAll('video').length,0);assert.equal(unknownRoot.querySelector('.recording-retry'),null);
});

test('standalone native media error offers explicit reload and embedded member availability is unchanged',async()=>{
 const app=fixture('game');await settle();const root=app.ids.get('inspection'),video=root.querySelector('video');video.onerror();
 assert.match(root.querySelector('.recording-status').textContent,/Playback is currently unavailable/);
 video.onerror();assert.equal(root.querySelectorAll('.recording-retry').length,1);root.querySelector('.recording-retry').onclick();assert.equal(app.reloads.length,1);
 const embedded=fixture('game',{ownOrigin:false,missingStandaloneMedia:true});await settle();
 assert.equal(embedded.ids.get('inspection').querySelector('.recording-status').textContent,'The recording is available.');
});

test('an older startup run page cannot override a newer literal Projects entry',async()=>{
 const app=fixture('motion',{ownOrigin:false,holdListing:true});await settle();
 assert.ok(app.calls.includes('list_runs'));assert.equal(app.openedReports.length,0);
 app.sendNotification('ui/notifications/tool-input',{arguments:{view:'projects'}});await settle();
 assert.equal(app.ids.get('project-view').hidden,false);assert.equal(app.projectCalls.filter(c=>c.name==='inspect_scenario').length,1);
 app.releaseListingReads();await settle();
 assert.equal(app.openedReports.length,0);assert.equal(app.ids.get('project-view').hidden,false);assert.equal(app.ids.get('run-view').hidden,true);
 app.ids.get('view-runs').onclick();await settle();app.releaseListingReads();await settle();
 assert.equal(app.openedReports.at(-1),'fixture-report');assert.equal(app.ids.get('project-view').hidden,true);
});


test('selected paired outcome opens its authored observation only after explicit choice', async () => {
 const app = fixture('game', {nativeHeads: true, mappedChoices: true, locationPoint: 'run-' + ('b'.repeat(32)) + ':1'});
 await settle();
 const root = app.ids.get('inspection');
 const picker = root.querySelector('.authored-event-review').querySelector('select');
 assert.ok(picker);
 assert.equal(app.nativeChoices.length, 0);
 const before = app.readRequests.length;
 picker.value = '0'; picker.onchange();
 assert.equal(app.nativeChoices.at(-1).step, 3);
 assert.equal(app.readRequests.length, before);
 app.chooseNative(0, {step: 3, point: app.historyData.ancestors[3]});
 assert.equal(root.querySelector('video').currentTime, 2);
 assert.match(root.textContent, /Observed at 2\.000 simulated seconds \(step 400\)/);
});

test('history-only trial exposes authored observations with the same native selector', async () => {
 const app = fixture('game', {ownOrigin: false, nativeHeads: true, scorelessTag: true, deniedAssets: true});
 await settle();
 const root = app.ids.get('inspection');
 const picker = root.querySelector('.authored-event-review').querySelector('select');
 assert.ok(picker);
 assert.ok(!root.querySelector('video'));
 const before = app.readRequests.length;
 picker.value = '0'; picker.onchange();
 assert.equal(app.nativeChoices.at(-1).step, 3);
 assert.equal(app.readRequests.length, before);
});

test('missing native history or a positively semantic-only branch offers no recorded event picker', async () => {
 for (const options of [{missingHistory: true}, {semanticOnlyStandalone: true}]) {
  const app = fixture('game', {nativeHeads: true, ...options});
  await settle();
  assert.equal(app.ids.get('inspection').querySelector('.authored-event-review')?.querySelector('select') ?? null, null);
 }
});


test('a single authored survey event opens its exact committed point and original media time',async()=>{
 const app=fixture('motion',{authoredMotion:true});await settle();
 const root=app.ids.get('inspection'),picker=root.querySelector('.authored-event-review').querySelector('select');
 assert.ok(picker.children.some(option=>option.textContent==='survey/passage-recorded'));
 assert.equal(app.nativeChoices.length,0);
 picker.value='1';picker.onchange();
 assert.equal(app.nativeChoices.at(-1).step,4);
 app.chooseNative(0,{step:4,point:app.historyData.ancestors[4]});
 assert.equal(root.querySelector('video').currentTime,7.5);
 assert.match(root.textContent,/step 1500/);
});

test('bare Simulation opens the recent run, Projects stays an explicit choice',async()=>{
 const app=fixture('motion',{ownOrigin:false,bareEntry:true});await settle();
 assert.equal(app.ids.get('project-view').hidden,true);assert.equal(app.ids.get('run-view').hidden,false);
 assert.deepEqual(app.openedReports,['fixture-report']);assert.equal(app.projectCalls.length,0);
 app.ids.get('view-projects').onclick();await settle();
 assert.equal(app.ids.get('project-view').hidden,false);
 assert.equal(app.projectCalls.filter(call=>call.name==='inspect_scenario').length,1);
 app.sendNotification('ui/resource-teardown',{});
});



test('empty Artifact candidate pages lead to the first retained run through the original cursor', async () => {
 const reports={initial:[],next:[{report:'first-retained-run',scenario:'first.rhai',outcome:'completed'}]};
 const app=fixture('motion',{ownOrigin:false,reportPages:reports,holdListing:true,
  beforeInitialize:[{method:'ui/notifications/tool-input',params:{arguments:{view:'runs'}}}]});
 await settle();
 app.ids.get('refresh').onclick();
 await settle();
 app.releaseListingRead(1);
 await settle();
 assert.match(app.ids.get('inspection').textContent,/No runs on the loaded pages.*Load earlier runs/);
 assert.equal(app.ids.get('more').hidden,false);
 app.ids.get('more').onclick();
 await settle();
 app.releaseListingRead(1);
 await settle();
 app.releaseListingRead(0);
 await settle();
 assert.equal(app.readRequests.filter(call=>call.name==='list_runs').at(-1).args.cursor,'next-page');
 assert.deepEqual(app.openedReports,['first-retained-run']);
 assert.equal(app.ids.get('reports').querySelector('.run-item').dataset.report,'first-retained-run');
 assert.equal(app.ids.get('more').hidden,true);
});

test('Projects return rechecks a nonfirst choice and never substitutes another root or path',async()=>{
 let root='original',paths=['first.rhai','second.rhai'];
 const app=fixture('motion',{ownOrigin:false,projectsFixture:true,projectPage:(args,page,project)=>{
  const selected={...project,roots:[root]};
  return args.repository?{...page,selected,scenarios:paths}:{...page,repositories:[selected]};
 }});
 const panel=app.ids.get('project-inspection'),choices=app.ids.get('project-scenarios');
 const back=async()=>{app.setHidden(true);app.setHidden(false);await settle()};
 await settle();app.ids.get('view-projects').onclick();await settle();
 choices.children[1].onclick();await settle();
 const last=app.projectCalls.length;
 await back();
 assert.deepEqual(app.projectCalls.slice(last).map(c=>c.name),['list_projects','list_projects','inspect_scenario']);
 assert.equal(app.projectCalls.at(-1).args.scenario,'second.rhai');
 assert.equal(choices.children[1].attributes['aria-pressed'],'true');
 paths=['first.rhai'];await back();
 assert.equal(app.projectCalls.at(-1).name,'list_projects');
 assert.equal(choices.children[0].attributes['aria-pressed'],'false');
 assert.match(panel.textContent,/Choose a definition/);
 choices.children[0].onclick();await settle();
 root='replacement';await back();
 assert.equal(app.ids.get('project-repository').value,'');
 assert.equal(choices.children.length,0);
 assert.match(panel.textContent,/Choose a serving project/);
 assert.equal(app.projectCalls.filter(c=>c.name==='inspect_scenario').length,4);
 await back();assert.equal(app.ids.get('project-repository').value,'');
 app.denyProjectDiscovery();await back();
 assert.match(panel.textContent,/discovery is unavailable/);
 assert.doesNotMatch(app.ids.get('project-repository').textContent,/Team source/);
});

test('visible pinned inspection keeps unchanged content and drops a withdrawn preview without another discovery',async()=>{
 const old=inspectedDefinition(),robot=old.selections.robot;
 robot.model={name:'unit.glb',viewUri:'/preview/unit.glb'};
 robot.presentationRevision='ef'.repeat(32);
 const current=structuredClone(old);
 const app=fixture('motion',{ownOrigin:false,nexusOrigin:'https://hub.example',scenarioData:current,
  beforeInitialize:[{method:'ui/notifications/tool-result',params:{result:scenarioResult(old)}}]});
 const panel=app.ids.get('project-inspection');
 await settle();
 const original=panel.querySelector('.robot-context');
 assert.match(original.textContent,/Orbit 3D model/);
 assert.equal(app.minute(),1);await settle();
 assert.equal(panel.querySelector('.robot-context'),original);
 current.selections.robot.model=null;
 current.selections.robot.presentationRevision=null;
 assert.equal(app.minute(),1);await settle();
 app.sendNotification('ui/notifications/tool-result',{result:scenarioResult(old)});await settle();
 assert.match(panel.textContent,/Pinned URDF/);
 assert.doesNotMatch(panel.textContent,/Orbit 3D model|Preview revision/);
 assert.equal(app.ids.get('project-branch').value,'@'+old.source.revision);
 assert.deepEqual(JSON.parse(JSON.stringify(app.projectCalls)),Array(2).fill({name:'inspect_scenario',args:old.source}));
 app.sendNotification('ui/resource-teardown',{});
 app.minute();await settle();assert.equal(app.projectCalls.length,2);
});

test('visible pinned inspection clears refused and mismatched details and retries the same source',async()=>{
 for(const deniedDefinition of [true,false]){
  const old=inspectedDefinition(),scenarioData=inspectedDefinition({revision:'ab'.repeat(32),name:'Unrelated definition'});
  const app=fixture('training',{ownOrigin:false,deniedDefinition,scenarioData,
   beforeInitialize:[{method:'ui/notifications/tool-result',params:{result:scenarioResult(old)}}]});
  const panel=app.ids.get('project-inspection');
  await settle();app.minute();await settle();
  assert.doesNotMatch(panel.textContent,/Selected candidate|Unrelated definition|Pinned URDF/);
  assert.doesNotMatch(app.ids.get('project-repository').textContent,/Authorized source/);
  Object.assign(scenarioData,old);
  await actionNamed(panel,'Retry pinned definition').onclick();await settle();
  assert.equal(app.projectCalls.length,2);
  assert.equal(app.projectCalls[1].args.revision,old.source.revision);
  if(!deniedDefinition)assert.match(panel.textContent,/Selected candidate/);
 }
});

test('visible pinned inspection never overlaps, follows a later selection or starts from hidden views',async()=>{
 const old=inspectedDefinition(),next=inspectedDefinition({revision:'ab'.repeat(32),name:'New selection'});
 const start=()=>fixture('motion',{ownOrigin:false,nexusOrigin:'https://hub.example',scenarioData:old,holdScenarioRead:true,
  beforeInitialize:[{method:'ui/notifications/tool-result',params:{result:scenarioResult(old)}}]});
 const app=start();await settle();
 app.minute();app.minute();await settle();
 assert.equal(app.projectCalls.length,1);
 app.sendNotification('ui/notifications/tool-input',{arguments:next.source});
 app.sendNotification('ui/notifications/tool-result',{result:scenarioResult(next)});
 app.releaseScenarioReads();await settle();
 const panel=app.ids.get('project-inspection');
 assert.match(panel.textContent,/New selection/);
 assert.doesNotMatch(panel.textContent,/Selected candidate/);
 for(const leave of [a=>a.setHidden(true),a=>a.ids.get('view-runs').onclick(),a=>a.ids.get('view-controls').onclick()]){
  const other=start();await settle();leave(other);other.minute();await settle();
  assert.equal(other.projectCalls.length,0);
 }
});

test('Projects return rechecks only the pinned inspection and rejects an earlier host result',async()=>{
 const old=inspectedDefinition({name:'Before departure'}),current=inspectedDefinition({name:'After return'});
 for(const deniedDefinition of [false,true]){
  const app=fixture('training',{ownOrigin:false,nexusOrigin:'https://hub.example',deniedDefinition,scenarioData:current,
   beforeInitialize:[{method:'ui/notifications/tool-result',params:{result:scenarioResult(old)}}]});
  const panel=app.ids.get('project-inspection');
  await settle();assert.match(panel.textContent,/Before departure/);
  app.setHidden(true);app.setHidden(false);
  assert.doesNotMatch(panel.textContent,/Before departure/);
  await settle();
  app.sendNotification('ui/notifications/tool-result',{result:scenarioResult(old)});await settle();
  assert.deepEqual(JSON.parse(JSON.stringify(app.projectCalls)),[{name:'inspect_scenario',args:old.source}]);
  assert.match(panel.textContent,deniedDefinition?/Retry pinned definition/:/After return/);
  assert.doesNotMatch(panel.textContent,/Before departure/);
  if(deniedDefinition)assert.doesNotMatch(app.ids.get('project-repository').textContent,/Authorized source/);
  assert.equal(app.openedReports.length,0);
 }
});

test('Projects return fences a pending inspection before a new selection',async()=>{
 const old=inspectedDefinition({name:'Held result'}),next=inspectedDefinition({revision:'ab'.repeat(32),name:'Later selection'});
 const app=fixture('motion',{ownOrigin:false,scenarioData:old,holdScenarioRead:true,
  beforeInitialize:[{method:'ui/notifications/tool-input',params:{arguments:{view:'projects',...old.source}}}]});
 await settle();app.setHidden(true);app.setHidden(false);await settle();
 assert.equal(app.projectCalls.length,2);
 app.sendNotification('ui/notifications/tool-result',{result:{isError:true,content:[]}});await settle();
 assert.doesNotMatch(app.ids.get('project-inspection').textContent,/Retry pinned definition/);
 app.releaseScenarioRead();await settle();
 assert.doesNotMatch(app.ids.get('project-inspection').textContent,/Held result/);
 app.sendNotification('ui/notifications/tool-input',{arguments:next.source});
 app.sendNotification('ui/notifications/tool-result',{result:scenarioResult(next)});
 app.releaseScenarioReads();await settle();
 assert.match(app.ids.get('project-inspection').textContent,/Later selection/);
});

test('Projects return skips an in-frame bounce and leaves vehicle setup and controls to the reader',async()=>{
 const app=fixture('motion',{ownOrigin:false,projectsFixture:true,nexusOrigin:'https://hub.example',deferWorkspaceFrames:true,
  scenarioVehicles:checkedProjectVehicles});
 await settle();app.ids.get('view-projects').onclick();await settle();app.emitWindow('focus');
 const panel=app.ids.get('project-inspection'),pointer={isTrusted:true,isPrimary:true,pointerId:4};
 app.emitWindow('blur');app.flushWorkspaceFrames();app.emitWindow('pointerdown',pointer);app.emitWindow('focus');
 app.emitWindow('pointerup',pointer);await actionNamed(panel,'Inspect vehicles').onclick();app.flushWorkspaceFrames();await settle();
 assert.match(panel.textContent,/Pinned ground rover/);
 assert.equal(app.projectCalls.length,3);
 app.emitWindow('blur');app.flushWorkspaceFrames();app.flushWorkspaceFrames();app.emitWindow('focus');await settle();
 assert.doesNotMatch(panel.textContent,/Pinned ground rover/);
 assert.deepEqual(app.projectCalls.slice(3).map(c=>c.name),['list_projects','list_projects']);
 actionNamed(panel,'Use this pinned scenario with Nexus').onclick();
 const url=app.ids.get('nexus-url').value;
 app.setHidden(true);app.setHidden(false);await settle();
 assert.equal(app.ids.get('control-view').hidden,false);
 assert.equal(app.ids.get('nexus-url').value,url);
 assert.equal(app.projectCalls.length,5);
 assert.equal(app.calls.includes('run'),false);
 app.denyProjectDiscovery();app.ids.get('view-projects').onclick();await settle();
 assert.match(panel.textContent,/discovery is unavailable/);
 assert.equal(app.projectCalls.length,6);
});

test('Projects refuses a changed provider even at the same repository revision',async()=>{
 const app=fixture('motion',{ownOrigin:false,projectsFixture:true,switchProviderOnOpen:true});
 await settle();app.ids.get('view-projects').onclick();await settle();
 assert.match(app.ids.get('project-inspection').textContent,/selected MCP changed/);
 assert.equal(app.ids.get('project-branch').value,'');
 assert.ok(!app.calls.includes('inspect_scenario'));
});

test('Projects follows the serving MCP through a Hub selection change', async () => {
 const app=fixture('motion',{ownOrigin:false,projectsFixture:true,activeBranch:'workspace'});
 await settle();app.ids.get('view-projects').onclick();
 await settle();
 assert.equal(app.ids.get('project-branch').value,'workspace');
 assert.match(app.ids.get('project-branch').textContent,/workshop · workspace/);
 assert.equal(app.ids.get('project-branch').disabled,true);
 assert.equal(app.projectCalls.filter(call=>call.name==='inspect_scenario').length,1);
 assert.equal(app.projectCalls.filter(call=>call.name==='list_projects').length,2);
 app.selectDeployment('variation');
 await settle();
 assert.equal(app.ids.get('project-branch').value,'variation');
 assert.equal(app.projectCalls.filter(call=>call.name==='inspect_scenario').at(-1).args.revision,'ef'.repeat(32));
});

test('historical definitions retain source and related evidence without hosted training launch', async () => {
 const source={repository:'ab'.repeat(16),revision:'cd'.repeat(32),scenario:'scenarios/locomotion.rhai'};
 const app=fixture('training',{ownOrigin:false,bareEntry:true,projectsFixture:true,oldDefinition:true,
  listing:[{report:'failed-walking-report',createdAt:'2026-11-24T06:00:00Z',outcome:'failed',source}]});
 await settle();
 const panel=app.ids.get('project-inspection');
 assert.match(panel.textContent,/pinned definition is readable/);
 assert.match(panel.textContent,/original source and recorded evidence/);
 assert.match(panel.textContent,/Ontology/);
 assert.match(panel.textContent,/failed/);
 const start=panel.querySelectorAll('button').find(button=>button.textContent==='Start native training');
 assert.equal(start,undefined);
 assert.ok(!app.calls.includes('run'));
 assert.equal(app.ids.get('project-view').hidden,false);
});

test('failed project discovery clears stale selectors without making a no-project claim', async () => {
 const app=fixture('motion',{ownOrigin:false,bareEntry:true,projectsFixture:true});
 await settle();
 assert.ok(app.ids.get('project-repository').children.length);
 app.denyProjectDiscovery();
 app.ids.get('refresh').onclick();
 await settle();
 for(const id of ['project-repository','project-branch']){
  assert.equal(app.ids.get(id).children.length,0);
  assert.equal(app.ids.get(id).disabled,true);
 }
 const text=app.ids.get('project-inspection').textContent;
 assert.match(text,/discovery is unavailable/);
 assert.doesNotMatch(text,/No readable repositories/);
});

test('late project discovery cannot replace an explicitly selected recording', async () => {
 const app=fixture('motion',{ownOrigin:false,bareEntry:true,holdProjectList:true});
 await settle();
 app.sendNotification('ui/notifications/tool-input',{arguments:{view:'runs',report:'explicit-recording'}});
 await settle();
 app.releaseProjectLists();
 await settle();
 assert.equal(app.ids.get('project-view').hidden,true);
 assert.equal(app.ids.get('run-view').hidden,false);
 assert.equal(app.openedReports.at(-1),'explicit-recording');
 assert.equal(app.projectCalls.filter(call=>call.name==='inspect_scenario').length,0);
});


test('an explicitly selected empty revision retains native files and readable recorded runs without branch substitution', async () => {
 const repository='ab'.repeat(16),revision='ef'.repeat(32);
 const app=fixture('motion',{ownOrigin:false,bareEntry:true,projectsFixture:true,emptyProject:true,
  listing:[{report:'old-json-run',outcome:'failed',createdAt:'2026-11-24T06:00:00Z',
   source:{repository,revision,scenario:'scenarios/retained.json'}}]});
 await settle();
 app.selectDeployment('variation');
 await settle();
 const panel=app.ids.get('project-inspection');
 assert.equal(app.ids.get('project-branch').value,'variation');
 assert.match(panel.textContent,/no current simulation entry points/);
 assert.match(panel.textContent,/Recorded runs at this revision/);
 assert.match(panel.textContent,/failed/);
 const files=panel.querySelectorAll('button').find(button=>button.textContent==='Browse pinned project files ↗');
 assert.ok(files);
 await files.onclick();
 await settle();
 const url=new URL(app.nativeCalls.find(call=>call.method==='ui/open-link').params.url,'https://hub.example');
 assert.equal(url.searchParams.get('revision'),revision);
 assert.equal(app.projectCalls.filter(call=>call.name==='inspect_scenario').length,0);
});


test('an authorized source result after the bare Projects initialization still opens its exact pinned definition', async () => {
 const app=fixture('motion',{ownOrigin:false,bareEntry:true,projectsFixture:true});
 await settle();
 const data=inspectedDefinition();
 app.sendNotification('ui/notifications/tool-result',{result:scenarioResult(data)});
 await settle();
 const panel=app.ids.get('project-inspection');
 assert.equal(app.ids.get('project-view').hidden,false);
 assert.match(panel.textContent,new RegExp(data.source.revision.slice(0,12)));
 assert.equal(app.openedReports.length,0);
});


test('a native source result fences a delayed automatic default definition', async () => {
 const app=fixture('motion',{ownOrigin:false,bareEntry:true,projectsFixture:true,holdScenarioRead:true});
 await settle();
 assert.equal(app.projectCalls.filter(call=>call.name==='inspect_scenario').length,1);
 const data=inspectedDefinition({revision:'ef'.repeat(32),name:'Exact native result'});
 app.sendNotification('ui/notifications/tool-input',{arguments:data.source});
 app.sendNotification('ui/notifications/tool-result',{result:scenarioResult(data)});
 await settle();
 app.releaseScenarioReads();
 await settle();
 assert.match(app.ids.get('project-inspection').textContent,/Exact native result/);
 assert.doesNotMatch(app.ids.get('project-inspection').textContent,/Go2 locomotion gates/);
 assert.equal(app.ids.get('project-branch').value,'@'+data.source.revision);
 assert.equal(app.projectCalls.filter(call=>call.name==='inspect_scenario').length,1);
 assert.equal(app.openedReports.length,0);
});

test('a refused exact source input cannot be replaced by an earlier readable default reply', async () => {
 const app=fixture('motion',{ownOrigin:false,bareEntry:true,projectsFixture:true,holdScenarioRead:true});
 await settle();
 const data=inspectedDefinition({revision:'ef'.repeat(32)});
 app.sendNotification('ui/notifications/tool-input',{arguments:data.source});
 app.sendNotification('ui/notifications/tool-result',{result:{isError:true,content:[{text:'private refusal detail'}]}});
 await settle();
 app.releaseScenarioReads();
 await settle();
 const panel=app.ids.get('project-inspection');
 assert.match(panel.textContent,/could not be opened for this request/);
 assert.doesNotMatch(panel.textContent,/Go2 locomotion gates|private refusal detail/);
 assert.equal(app.ids.get('project-branch').value,'@'+data.source.revision);
 assert.equal(app.openedReports.length,0);
});

function timelineHeading(root) {
  return root.children.find(element => element.className === 'section-heading'
    && element.querySelector('h2')?.textContent === 'Timeline');
}
function assertPrimaryTimeline(app) {
  const root = app.ids.get('inspection'), heading = timelineHeading(root);
  assert.ok(heading, 'one labeled Timeline is present');
  assert.equal(root.querySelectorAll('h2').filter(element => element.textContent === 'Timeline').length, 1);
  const index = root.children.indexOf(heading);
  const player = root.children.find(element => element.querySelector?.('video'));
  if (player) assert.equal(index, root.children.indexOf(player) + 1);
  for (const later of root.children.filter(element => ['visuals', 'paired-visuals', 'observations', 'selected-source'].includes(element.className))) {
    assert.ok(index < root.children.indexOf(later), 'Timeline precedes assets and raw observations');
  }
  return heading;
}

test('single review puts Timeline after its original player and before optional assets on both origins', async () => {
  for (const ownOrigin of [true, false]) {
    const app = fixture('motion', { ownOrigin });
    await settle();
    assert.equal(app.ids.get('error').textContent, '');
    assertPrimaryTimeline(app);
    assert.equal(app.selectedHistories.length, 1);
  }
});

test('Timeline keeps its primary labeled position without a recording and during source/history failure', async () => {
  for (const [family, options] of [
    ['training', {}],
    ['motion', { ownOrigin: false, deniedAssets: true }],
    ['motion', { missingHistory: true }],
  ]) {
    const app = fixture(family, options);
    await settle();
    assertPrimaryTimeline(app);
    if (options.missingHistory) {
      assert.match(app.ids.get('inspection').textContent, /The native Timeline did not load/);
      assert.ok(app.ids.get('inspection').querySelectorAll('button').some(button => button.textContent === 'Reload Timeline'));
    }
  }
});

test('a pending Timeline read has one early heading and preserves that position when it resolves', async () => {
  const app = fixture('motion', { ownOrigin: false, holdTimelineRead: true });
  await settle();
  assertPrimaryTimeline(app);
  assert.match(app.ids.get('inspection').textContent, /Reading the retained semantic snapshot/);
  assert.equal(app.selectedHistories.length, 0);
  app.releaseTimelineReads();
  await settle();
  assertPrimaryTimeline(app);
  assert.equal(app.selectedHistories.length, 1);
});

test('a cancelled source-preparation Task has no invented physical mission or recording',async()=>{
 const document={physical:null,sourcePlan:{project:'synthetic'},workerDispatchAttempted:false,prePhysicsOutcome:'cancelled',infrastructureError:null,executionGateClosed:false,outputs:{},incompleteOutputs:[]};
 const app=fixture('motion',{failedProjection:document});await settle();const root=app.ids.get('inspection');
 assert.equal(root.querySelector('.outcome').textContent,'cancelled');assert.match(root.textContent,/cancelled before physics started/);
 assert.match(root.textContent,/No recording was produced/);assert.equal(root.querySelectorAll('video').length,0);
 assert.doesNotMatch(root.textContent,/simulation failed|0\.0 simulated seconds|historical run/);
});

// Primary report navigation uses the normal opaque bridge; movie transport stays
// on the authenticated native review origin. These remain synthetic DOM fixtures.
test('explicit report handoff opens native review before optional source previews',async()=>{
 const app=fixture('motion',{ownOrigin:false,explicitReport:true,canonicalReview:true,holdAssetsRead:true});
 await settle();
 assert.equal(app.calls.filter(name=>name==='inspect_run').length,1);
 assert.equal(app.calls.includes('inspect_assets'),false);
 assert.equal(app.calls.includes('inspect_timeline'),false);
 assert.deepEqual(app.nativeCalls.filter(call=>call.method==='ui/open-link').map(call=>call.params.url),['https://sim.example/review/fixture-report']);
 assert.match(app.ids.get('inspection').textContent,/Opening recorded review/);
 assert.doesNotMatch(app.ids.get('inspection').textContent,/Measured action-end positions|Robot model/);
});
test('failed handoff and reportless browse escape never repeatedly navigate',async()=>{
 const app=fixture('motion',{ownOrigin:false,explicitReport:true,canonicalReview:true,reportFailures:1});
 await settle();
 assert.equal(app.nativeCalls.filter(call=>call.method==='ui/open-link').length,0);
 assert.match(app.ids.get('inspection').textContent,/selected run could not be opened/);
 const browse=app.ids.get('inspection').querySelectorAll('button').find(button=>button.textContent==='Continue browsing runs');
 assert.ok(browse);browse.onclick();await settle();
 assert.equal(app.nativeCalls.filter(call=>call.method==='ui/open-link').length,0);
 assert.equal(app.ids.get('inspection').querySelectorAll('.motion-measurements').length,1);
});
test('stale explicit report read cannot navigate over a later selected report',async()=>{
 const app=fixture('motion',{ownOrigin:false,explicitReport:true,canonicalReview:true,holdRunRead:true});
 await settle();
 app.sendNotification('ui/notifications/tool-input',{arguments:{report:'later-report'}});await settle();
 app.releaseRunRead(0);await settle();
 assert.equal(app.nativeCalls.filter(call=>call.method==='ui/open-link').length,0);
 app.releaseRunRead(0);await settle();
 assert.deepEqual(app.nativeCalls.filter(call=>call.method==='ui/open-link').map(call=>call.params.url),['https://sim.example/review/later-report']);
});
test('Recent runs keeps comparison controls and exposes a deliberate watch action',async()=>{
 const app=fixture('motion',{ownOrigin:false});await settle();
 assert.equal(app.nativeCalls.filter(call=>call.method==='ui/open-link').length,0,'automatic selection stays in workspace');
 assert.ok(app.ids.get('reports').querySelectorAll('input').some(input=>input.type==='checkbox'));
 const watch=app.ids.get('reports').querySelector('.run-watch');assert.ok(watch);
 watch.onclick();await settle();
 assert.equal(app.nativeCalls.filter(call=>call.method==='ui/open-link').length,1);
});
const observationMeaning = (kind,label)=>({eventType:`https://veoveo.ai/vocab/${kind}`,label,definition:'sha384:'+'a'.repeat(96),interpretation:'sha384:'+'b'.repeat(96)});
const observationWorlds=[null,observationMeaning('Delivery','Delivery'),observationMeaning('StationInspection','Station inspection')];
test('Recent Nexus runs distinguish recorded forks, execution, outcomes and known zero values',async()=>{
 const first={report:'fixture-report',scenario:'Nexus delivery',outcome:'completed',
  createdAt:'2026-11-24T06:02:00Z',recordingAvailable:true,
  nexusSummary:{execution:'browser',forkTick:253,lastTick:570,observationCount:2,eventLabel:'Delivery'}};
 const app=fixture('motion',{ownOrigin:false,listing:[first,
  {...first,report:'background',recordingAvailable:false,outcome:'failed',
   nexusSummary:{execution:'background',forkTick:0,lastTick:0,observationCount:0,eventLabel:'Station inspection'}},
  {...first,report:'failed-before-measuring',recordingAvailable:false,outcome:'infrastructure_failed',
   nexusSummary:{execution:'browser'}},
  {...first,report:'one-delivery',recordingAvailable:false,
   nexusSummary:{execution:'background',lastTick:351,observationCount:1}},
  {...first,report:'station',recordingAvailable:false,nexusSummary:{execution:'background',lastTick:310,observationCount:1,eventLabel:'Station inspection'}},
  {...first,report:'unknown',recordingAvailable:false,nexusSummary:{execution:'other'}},
  {...first,report:'denied',recordingAvailable:false,detailsUnavailable:true}
 ]});
 await settle();
 const rows=app.ids.get('reports').querySelectorAll('.run-item');
 assert.deepEqual(rows.map(row=>row.querySelector('strong').textContent),[
  'Nexus Delivery · fork','Nexus Delivery · fork','Nexus Delivery','Nexus Delivery','Nexus Delivery','Nexus Delivery','Nexus Delivery'
 ]);
 assert.equal(rows[0].querySelector('small').textContent,'Fork at tick 253 · 2 observations · Delivery · Ended at tick 570 · Browser');
 assert.equal(rows[1].querySelector('small').textContent,'Fork at tick 0 · 0 observations · Station inspection · Ended at tick 0 · Background');
 assert.match(rows[0].attributes['aria-label'],/^Nexus Delivery · fork · Fork at tick 253 · 2 observations · Delivery · Ended at tick 570 · Browser · Completed · .+$/);
 assert.match(rows[1].attributes['aria-label'],/Ended at tick 0 · Background · Failed · .+$/);
 assert.match(rows[2].attributes['aria-label'],/^Nexus Delivery · Browser · Infrastructure Failed · .+$/);
 assert.match(rows[3].attributes['aria-label'],/^Nexus Delivery · 1 observation · Ended at tick 351 · Background/);
 assert.doesNotMatch(rows[2].textContent,/0 observations|Ended at tick/);
 assert.doesNotMatch(rows[3].textContent,/Original|Rerun/);
 assert.match(rows[4].attributes['aria-label'],/^Nexus Delivery · 1 observation · Station inspection · Ended at tick 310 · Background/);
 assert.doesNotMatch(rows[6].textContent,/Browser|Fork at|observations|Ended at/);
 assert.equal(rows[0].attributes['aria-pressed'],'true');
 assert.equal(rows[0].parentElement.querySelector('input').attributes['aria-label'],`Select ${rows[0].attributes['aria-label']} for comparison`);
 const watch=rows[0].parentElement.querySelector('.run-watch');
 assert.equal(watch.attributes['aria-label'],`Watch recording of ${rows[0].attributes['aria-label']}`);
 assert.deepEqual(app.openedReports,['fixture-report']);
 rows[1].onclick();await settle();
 assert.equal(rows[1].attributes['aria-pressed'],'true');
 assert.deepEqual(app.openedReports,['fixture-report','background']);
});
test('a typed Nexus refusal labels Recent runs and derived children without changing their selection',async()=>{
 const parent='019a5b30-0000-7000-8000-000000000007',child='019a5b30-0000-7000-8000-000000000008';
 const point='run-'+'a'.repeat(32)+':1';
 const item={report:child,scenario:'Nexus delivery',outcome:'infrastructure_failed',
  createdAt:'2026-11-24T06:02:00Z',nexusSummary:{execution:'browser',forkTick:351,forkFailure:'incompatibleContinuation'},
  nexusRelation:{kind:'fork',parentPoint:point,parentTick:351}};
 const rows=[item,
  {...item,report:'relation-alone',nexusSummary:{execution:'browser',forkTick:351}},
  {...item,report:'unknown',nexusSummary:{execution:'browser',forkTick:351,forkFailure:'unexpected'}},
  {...item,report:'denied',detailsUnavailable:true},
 ];
 const report={report:parent,scenario:'Nexus delivery',outcome:'completed',createdAt:item.createdAt};
 const app=fixture('motion',{ownOrigin:false,explicitReport:true,nexusReportId:parent,
  nexusTimeline:{point,recordedPoint:point,ancestors:[point],nexusObservations:[],document:{frames:[]}},
  listing:[report,...rows],derivedPages:{initial:{reports:rows,nextCursor:null}}});
 await settle();
 const recent=app.ids.get('reports').querySelectorAll('.run-item');
 assert.equal(recent[0].attributes['aria-pressed'],'true');
 assert.match(recent[1].textContent,/Fork at tick 351 · BrowserFork refused · /);
 assert.match(recent[1].attributes['aria-label'],/^Nexus Delivery · fork · Fork at tick 351 · Browser · Fork refused · /);
 assert.equal(recent[1].parentElement.querySelector('input').attributes['aria-label'],
  `Select ${recent[1].attributes['aria-label']} for comparison`);
 for(const row of recent.slice(2))assert.doesNotMatch(row.textContent,/Fork refused/);
 assert.match(recent[2].textContent,/Infrastructure Failed/);
 assert.deepEqual(app.openedReports,[parent]);
 await derivedAction(app).onclick();await settle();
 const derived=app.ids.get('inspection').querySelector('.derived-runs');
 const buttons=derived.querySelectorAll('.run-item');
 assert.match(buttons[0].textContent,/^Fork · parent tick 351 · Nexus Delivery · Fork refused · /);
 for(const button of buttons.slice(1))assert.doesNotMatch(button.textContent,/Fork refused/);
 assert.equal(app.readRequests.filter(call=>call.name==='list_runs'&&call.args.parentReport===parent).length,1);
 assert.deepEqual(app.openedReports,[parent]);
 await buttons[0].onclick();await settle();
 assert.equal(app.openedReports.at(-1),child);
 assert.equal(recent[1].attributes['aria-pressed'],'true');
 app.sendNotification('ui/resource-teardown',{});
});
test('native first screen shows original player and expanded Timeline while optional previews wait',async()=>{
 const app=fixture('motion',{deferredAssets:true,holdNativeAssets:true});await settle();
 const root=app.ids.get('inspection'),player=root.querySelector('video');
 assert.ok(player);assert.equal(app.selectedHistories.length,1);
 const panel=root.querySelector('.recording-panel'),heading=root.querySelector('.section-heading'),visuals=root.querySelector('.selected-asset-panels');
 assert.ok(root.children.indexOf(panel)<root.children.indexOf(heading));
 assert.ok(root.children.indexOf(heading)<root.children.indexOf(visuals));
 assert.match(root.textContent,/completed|simulated seconds/);
 assert.equal(app.assetFetches.length,1);
 assert.equal(app.assetFetches[0].path,'/review/fixture-report/assets');
 assert.deepEqual(JSON.parse(JSON.stringify(app.assetFetches[0].options)),{credentials:'same-origin',cache:'no-store',redirect:'error',signal:{}});
 player.currentTime=7.9;await player.play();const removed=root.removedVideoCount||0;
 app.releaseNativeAssets();await settle();
 assert.equal(root.querySelector('video'),player,'late source preview retains the same native media element');
 assert.equal(root.removedVideoCount||0,removed,'hydration must never detach the attached original player');
 assert.equal(player.currentTime,7.9);assert.equal(player.paused,false);
});
test('optional source denial leaves native recording and Timeline independently readable',async()=>{
 const app=fixture('motion',{deferredAssets:true,deniedNativeAssets:true});await settle();
 assert.equal(app.ids.get('inspection').querySelectorAll('video').length,1);
 assert.equal(app.selectedHistories.length,1);
 assert.match(app.ids.get('inspection').textContent,/Selected source assets are not currently accessible/);
 assert.doesNotMatch(app.ids.get('inspection').textContent,/recording or frame map is not currently readable/);
});
test('single recording exact event seek and manual playback use the same recorded frame map',async()=>{
 const app=fixture('motion',{authoredMotion:true});await settle();
 const video=app.ids.get('inspection').querySelector('video'),ancestors=app.historyData.ancestors;
 app.chooseNative(0,{step:2,point:ancestors[2]});
 assert.equal(video.currentTime,3.75);
 video.emit('timeupdate');
 assert.equal(app.nativeChoices.length,0,'programmatic event seek must preserve its exact selected point');
 video.currentTime=7.9;video.emit('timeupdate');
 assert.equal(app.nativeChoices.at(-1).step,5,'the next accepted request shares that frame and is later in native order');
 app.chooseNative(0,{step:5,point:ancestors[5]});
 assert.equal(video.currentTime,7.9,'manual video seek does not snap backwards to its preceding event');
 app.chooseNative(0,{step:0,point:ancestors[0]});
 assert.equal(video.currentTime,0);
});

test('a restored acknowledged handoff can continue in a reportless runs workspace',async()=>{
 const app=fixture('motion',{ownOrigin:false,explicitReport:true,canonicalReview:true});await settle();
 assert.equal(app.nativeCalls.filter(call=>call.method==='ui/open-link').length,1);
 const browse=app.ids.get('inspection').querySelectorAll('button').find(button=>button.textContent==='Continue browsing runs');
 assert.ok(browse);browse.onclick();await settle();
 assert.equal(app.nativeCalls.filter(call=>call.method==='ui/open-link').length,1,'browse never repeats the handoff');
 assert.equal(app.ids.get('inspection').querySelectorAll('.motion-measurements').length,1);
});
test('explicit paired saved link preserves requested native point trial and grid view in its handoff',async()=>{
 const point='run-'+'d'.repeat(32)+':3';
 const app=fixture('game',{ownOrigin:false,nativeHeads:true,beforeInitialize:[{method:'ui/notifications/tool-input',params:{arguments:{report:'fixture-report',trial:'trial-0002',point,view:'trials'}}}]});
 await settle();
 const calls=app.nativeCalls.filter(call=>call.method==='ui/open-link');assert.equal(calls.length,1);
 const uri=new URL(calls[0].params.url);
 assert.deepEqual(Object.fromEntries(uri.searchParams),{trial:'trial-0002',point,view:'trials'});
 assert.equal(app.calls.includes('inspect_assets'),false);
});
function priorAssetNotification(trial=null){
 const selection={robot:{name:'Withdrawn model',viewUri:'/prior-source'},model:{viewUri:'/prior-preview'},
  presentationRevision:'e1'.repeat(32),thumbnailDataUri:'data:image/jpeg;base64,AQID'};
 const structuredContent={report:'fixture-report',selection,trial,video:null,unavailable:null,
  participants:trial?{red:selection,blue:selection}:{}};
 return {method:'ui/notifications/tool-result',params:{result:{structuredContent}}};
}
test('host asset results select the original trial while only a new read can supply previews',async()=>{
 const trial='trial-0002';
 const app=fixture('game',{ownOrigin:false,nativeHeads:true,holdAssetsRead:true,beforeInitialize:[priorAssetNotification(trial)]});
 await settle();
 const panel=app.ids.get('inspection');
 assert.doesNotMatch(panel.textContent,/Withdrawn model|Orbit 3D|Preview revision/);
 assert.equal(panel.querySelector('.robot-image'),null);
 assert.deepEqual(app.readRequests.filter(r=>r.name==='inspect_assets').map(r=>[r.args.report,r.args.trial]),[['fixture-report',trial]]);
 app.releaseAssetRead();await settle();
 assert.match(panel.textContent,/Source red model/);
 assert.doesNotMatch(panel.textContent,/Withdrawn model|Orbit 3D/);
 assert.equal(app.calls.includes('run'),false);
});
test('host asset results cannot supply a preview on refusal or retry',async()=>{
 const app=fixture('motion',{ownOrigin:false,deniedAssets:true,beforeInitialize:[priorAssetNotification()]});
 await settle();
 const panel=app.ids.get('inspection');
 assert.doesNotMatch(panel.textContent,/Withdrawn model|Orbit 3D/);
 assert.match(panel.textContent,/Selected source assets are not currently accessible/);
 panel.querySelectorAll('button').find(b=>b.textContent==='Retry assets').onclick();await settle();
 assert.equal(app.calls.filter(name=>name==='inspect_assets').length,2);
 assert.deepEqual(app.openedReports,['fixture-report']);
 assert.doesNotMatch(panel.textContent,/Withdrawn model|Orbit 3D/);
});
test('retrying a partial asset result reads the same report and can recover its model',async()=>{
 const app=fixture('motion',{ownOrigin:false,holdAssetsRead:true,beforeInitialize:[priorAssetNotification()]});
 await settle();
 const panel=app.ids.get('inspection');
 app.releaseAssetRead();await settle();
 assert.match(panel.textContent,/Pinned URDF/);
 const selection=app.assetData.selection;
 app.assetData.selection=null;
 app.assetData.unavailable='Model temporarily unavailable';
 app.sendNotification('ui/notifications/tool-result',priorAssetNotification().params);await settle();
 app.releaseAssetRead();await settle();
 assert.match(panel.textContent,/Model temporarily unavailable/);
 assert.doesNotMatch(panel.textContent,/Pinned URDF|Withdrawn model/);
 app.assetData.selection=selection;app.assetData.unavailable=null;
 panel.querySelectorAll('button').find(b=>b.textContent==='Retry assets').onclick();await settle();
 app.releaseAssetRead();await settle();
 assert.match(panel.textContent,/Pinned URDF/);
 assert.doesNotMatch(panel.textContent,/Model temporarily unavailable|Withdrawn model/);
 assert.deepEqual(app.readRequests.filter(r=>r.name==='inspect_assets').map(r=>r.args.report),Array(3).fill('fixture-report'));
});
test('a direct report or native Product result uses a fresh authorized report URI',async()=>{
 for(const data of [{report:'fixture-report'},{resultUri:'artifact://synthetic-result',metadata:{report:'fixture-report'}}]){
  const app=fixture('motion',{ownOrigin:false,beforeInitialize:[{method:'ui/notifications/tool-result',params:{result:{structuredContent:data}}}]});await settle();
  assert.equal(app.calls.filter(name=>name==='inspect_run').length,1);
  assert.deepEqual(app.nativeCalls.filter(call=>call.method==='ui/open-link').map(call=>call.params.url),['https://sim.example/review/fixture-report']);
  assert.equal(app.calls.includes('inspect_assets'),false);
 }
});

const checkedProjectVehicles={scenarioSha256:'cd'.repeat(32),vehicles:[{
 entity:'warehouse-rover',model:{descriptor:{name:'Pinned ground rover',properties:[
  {key:'traction',name:'Traction',unit:'N'},{key:'drive_scale',name:'Drive scale',unit:'1'},
  {key:'steering_gain',name:'Steering gain',unit:'1/s'},
 ]}},
 effectiveProperties:[{key:'traction',value:48},{key:'drive_scale',value:1},{key:'steering_gain',value:2.7}]
}]};

test('the marked project inspects only the exact pinned URL on demand', async () => {
 assert.match(html,/<section id="control-view"[^>]*hidden>/);
 const app=fixture('motion',{ownOrigin:false,nexusOrigin:'https://hub.example',projectsFixture:true,
   scenarioVehicles:checkedProjectVehicles,deniedDefinition:true,
   beforeInitialize:[{method:'ui/notifications/tool-input',params:{arguments:{view:'projects'}}}]});
 await settle();
 const panel=app.ids.get('project-inspection');
 const button=label=>panel.querySelectorAll('button').find(item=>item.textContent===label);
 const url='https://hub.example/lore/repositories/'+'ab'.repeat(16)+'/files/@'+'cd'.repeat(32)+'/scenarios/locomotion.rhai';
 assert.equal(app.calls.includes('list_scenario_vehicles'),false);
 assert.equal(app.calls.includes('inspect_scenario'),false);
 assert.equal(button('Inspect Isaac definition'),undefined);
 await button('Inspect vehicles').onclick();await settle();
 assert.deepEqual(JSON.parse(JSON.stringify(app.projectCalls.at(-1))),{name:'list_scenario_vehicles',args:{scenarioUrl:url}});
 assert.match(panel.textContent,/warehouse-rover · Pinned ground rover/);
 assert.deepEqual(panel.querySelector('dl').children.map(element=>element.textContent),
  ['Traction','48 N','Drive scale','1','Steering gain','2.7 1/s']);
 const controls=button('Use this pinned scenario with Nexus');assert.ok(controls);controls.onclick();
 assert.equal(app.ids.get('control-view').hidden,false);assert.equal(app.ids.get('nexus-url').value,url);
 assert.equal(app.calls.includes('run'),false);
 assert.equal(app.calls.filter(name=>name==='list_scenario_vehicles').length,1);
});





test('read-only pinned Projects entry inspects once and cannot prefill or start a run', async () => {
 const source={repository:'ab'.repeat(16),revision:'ef'.repeat(32),scenario:'scenarios/warehouse.rhai'};
 const input={view:'projects',...source};
 const notice={method:'ui/notifications/tool-input',params:{arguments:input}};
 const app=fixture('motion',{ownOrigin:false,nexusOrigin:'https://hub.example',nexusCanRun:false,
   scenarioVehicles:checkedProjectVehicles,beforeInitialize:[notice]});
 await settle();
 app.sendNotification(notice.method,notice.params);await settle();
 const vehicleReads=app.projectCalls.filter(call=>call.name==='list_scenario_vehicles');
 assert.equal(vehicleReads.length,1);
 assert.equal(vehicleReads[0].args.scenarioUrl,`https://hub.example/lore/repositories/${source.repository}/files/@${source.revision}/${source.scenario}`);
 assert.equal(app.calls.includes('inspect_scenario'),false);
 const panel=app.ids.get('project-inspection');
 assert.match(panel.textContent,/warehouse-rover/);
 assert.doesNotMatch(panel.textContent,/Use this pinned scenario with Nexus/);
 app.sendNotification('ui/notifications/tool-input',{arguments:{scenarioUrl:'https://team.example/delivery.rhai'}});
 assert.ok(vehicleButton(app));
 assert.equal(app.calls.includes('run'),false);
});

test('read-only Nexus review still opens the native Timeline without rerun or fork actions', async () => {
 const report='019a5b30-0000-7000-8000-000000000001',recording='019a5b30-0000-7000-8000-000000000002';
 const root='run-'+'a'.repeat(32)+':0',point='run-'+'a'.repeat(32)+':1';
 const nexusTimeline={point,recordedPoint:point,ancestors:[root,point],continuationId:'ab'.repeat(32),
  nexusObservations:[{entity:'first',tick:20,point}],document:{frames:[{}]}};
 const app=fixture('motion',{ownOrigin:false,explicitReport:true,nexusTimeline,nexusReportId:report,nexusRecording:recording,
   nexusOrigin:'https://hub.example',nexusCanRun:false});
 await settle();
 const panel=app.ids.get('inspection');
 assert.match(panel.textContent,/Measured history/);
 assert.equal(app.selectedHistories.at(-1).point,point);
 for(const label of ['Run again','Fork at this point','Choose a move']){
  assert.equal(panel.querySelectorAll('button').some(button=>button.textContent===label),false,label);
 }
 assert.equal(app.calls.includes('run'),false);
});

test('a retained browser failure shows its closed reason and expected tick in the report', async () => {
 const report='019a5b30-0000-7000-8000-000000000001';
 const app=fixture('motion',{ownOrigin:false,explicitReport:true,nexusReportId:report,
  failedProjection:{backend:'nexus',execution:'browser',outputs:{},
   browserFailure:{phase:'initialMeasurement',code:'rejectedMeasurement',expectedTick:0}}});
 await settle();
 assert.match(app.ids.get('inspection').textContent,/Initial Measurement · Rejected Measurement · Tick 0/);
 assert.equal(app.calls.includes('run'),false);
});

test('a selected Nexus project clears a late vehicle result and shows a fresh refusal without provider details', async () => {
 const app=fixture('motion',{ownOrigin:false,nexusOrigin:'https://hub.example',projectsFixture:true,
   holdScenarioRead:true,scenarioVehicles:url=>url.includes('/@'+'cd'.repeat(32))?checkedProjectVehicles:null});
 await settle();
 const panel=app.ids.get('project-inspection');
 const inspect=()=>panel.querySelectorAll('button').find(button=>button.textContent==='Inspect vehicles').onclick();
 const old=inspect();await settle();
 app.selectDeployment('variation');await settle();
 const fresh=inspect();await settle();
 app.releaseScenarioReads();await Promise.all([old,fresh]);await settle();
 assert.match(panel.textContent,/could not be inspected/);
 assert.doesNotMatch(panel.textContent,/warehouse-rover|private provider refusal/);
 assert.equal(app.projectCalls.filter(call=>call.name==='list_scenario_vehicles').length,2);
 assert.equal(app.calls.includes('inspect_scenario'),false);
 assert.equal(app.calls.includes('run'),false);
});

test('current Projects omits the retired backend and still consumes typed historical results', async () => {
 const app=fixture('training',{ownOrigin:false,nexusOrigin:'https://hub.example',projectsFixture:true});
 await settle();
 const panel=app.ids.get('project-inspection');
 assert.equal(app.calls.includes('inspect_scenario'),false);
 const legacy=panel.querySelectorAll('button').find(button=>button.textContent==='Inspect Isaac definition');
 assert.equal(legacy,undefined);
 assert.equal(app.calls.includes('inspect_scenario'),false);
 assert.match(panel.textContent,/Pinned revision/);

 const data=inspectedDefinition({name:'Native inspection result retained'});
 const initiated=fixture('motion',{ownOrigin:false,nexusOrigin:'https://hub.example',
   beforeInitialize:[{method:'ui/notifications/tool-result',params:{result:scenarioResult(data)}}]});
 await settle();
 assert.match(initiated.ids.get('project-inspection').textContent,/Native inspection result retained/);
 assert.equal(initiated.calls.includes('inspect_scenario'),false);
 assert.equal(initiated.calls.includes('list_scenario_vehicles'),false);
});

const bookmarkUrl='https://team.example/pinned/Street%20delivery.rhai?draft=private-query';
const bookmarkInput=scenarioUrl=>({method:'ui/notifications/tool-input',params:{arguments:{scenarioUrl}}});
const bookmarkRun=app=>app.nativeCalls.filter(call=>call.method==='tools/call'&&call.params.name==='run');
const vehicleButton=app=>app.ids.get('inspection').querySelectorAll('button').find(b=>b.textContent==='Inspect vehicles');

const scriptReport=(id,execution,lastTick,scenarioSha256=checkedProjectVehicles.scenarioSha256)=>({
 report:'019a5b30-0000-7000-8000-0000000000'+id,detailsUnavailable:false,scenario:'Nexus delivery',
 outcome:'completed',createdAt:'2026-11-24T06:02:00Z',nexusSummary:{scenarioSha256,execution,lastTick,observationCount:2},
});
const scriptSection=app=>app.ids.get('project-inspection').querySelector('.script-runs')||
 app.ids.get('inspection').querySelector('.script-runs');
const actionNamed=(panel,label)=>panel.querySelectorAll('button').find(b=>b.textContent===label);

test('exact bookmarks let the reader inspect source after a Nexus refusal without discovering or launching anything',async()=>{
 const data=inspectedDefinition(),entry={method:'ui/notifications/tool-input',params:{arguments:{view:'projects',...data.source}}};
 for(const deniedDefinition of [false,true]){
  const app=fixture('motion',{ownOrigin:false,nexusOrigin:'https://hub.example',scenarioData:data,
   deniedDefinition,beforeInitialize:[entry]});
  await settle();
  const panel=app.ids.get('project-inspection');
  assert.match(panel.textContent,/could not be inspected/);
  assert.equal(app.calls.includes('inspect_scenario'),false);
  await actionNamed(panel,'Inspect pinned sources').onclick();await settle();
  assert.deepEqual(JSON.parse(JSON.stringify(app.projectCalls.filter(c=>c.name==='inspect_scenario').map(c=>c.args))),[data.source]);
  if(deniedDefinition){
   assert.match(panel.textContent,/unavailable or not readable/);
   assert.doesNotMatch(panel.textContent,/Verified selected robot/);
  }else assert.match(panel.textContent,/Verified selected robot/);
  assert.equal(app.calls.includes('list_projects'),false);
  assert.equal(app.calls.includes('run'),false);
 }
});

test('exact bookmark source inspection drops replies and buttons from a previous pin',async()=>{
 const old=inspectedDefinition({name:'Replaced model'}),next=inspectedDefinition({name:'New model',revision:'ef'.repeat(32)});
 const app=fixture('motion',{ownOrigin:false,nexusOrigin:'https://hub.example',scenarioData:old,holdScenarioRead:true,
  beforeInitialize:[{method:'ui/notifications/tool-input',params:{arguments:{view:'projects',...old.source}}}]});
 await settle();
 const panel=app.ids.get('project-inspection'),inspect=actionNamed(panel,'Inspect pinned sources');
 const pending=inspect.onclick();await settle();
 app.sendNotification('ui/notifications/tool-input',{arguments:next.source});
 app.sendNotification('ui/notifications/tool-result',{result:scenarioResult(next)});await settle();
 app.releaseScenarioReads();await pending;await settle();
 await inspect.onclick();
 assert.match(panel.textContent,/New model/);
 assert.doesNotMatch(panel.textContent,/Replaced model/);
 assert.equal(app.calls.filter(name=>name==='inspect_scenario').length,1);
 assert.equal(app.ids.get('project-branch').value,'@'+next.source.revision);
 assert.equal(app.calls.includes('run'),false);
});
const projectsEntry={method:'ui/notifications/tool-input',params:{arguments:{view:'projects'}}};

test('explicit read-only Projects inspection matches authorized script bytes and opens the exact report',async()=>{
 const browser=scriptReport('10','browser',421),background=scriptReport('11','background',420);
 const unrelated=scriptReport('12','browser',888,'ab'.repeat(32));
 const unverified={...scriptReport('13','background',999),detailsUnavailable:true};
 const app=fixture('motion',{ownOrigin:false,nexusOrigin:'https://hub.example',nexusCanRun:false,
  projectsFixture:true,scenarioVehicles:checkedProjectVehicles,beforeInitialize:[projectsEntry],
  listing:[browser,background,unrelated,unverified,{...browser,report:'not-a-report'}]});
 await settle();
 const panel=app.ids.get('project-inspection');
 assert.equal(scriptSection(app),null);
 assert.equal(app.calls.includes('list_scenario_vehicles'),false);
 await actionNamed(panel,'Inspect vehicles').onclick();await settle();
 const script=scriptSection(app);
 assert.match(script.textContent,/Runs with this script/);
 assert.match(script.textContent,/Vehicles and other setup inputs can differ/);
 assert.doesNotMatch(panel.textContent,/Runs of this definition|No matching run is on the currently loaded report pages/);
 assert.equal(actionNamed(panel,'Use this pinned scenario with Nexus'),undefined);
 const links=script.querySelectorAll('.run-item');
 assert.equal(links.length,2);
 assert.match(links[0].textContent,/2 observations · Ended at tick 421 · Browser · Completed · .+/);
 assert.match(links[1].textContent,/2 observations · Ended at tick 420 · Background · Completed · .+/);
 assert.equal(app.calls.filter(name=>name==='list_runs').length,1);
 await links[0].onclick();await settle();
 assert.deepEqual(app.openedReports,[browser.report]);
 app.ids.get('view-projects').onclick();await settle();
 assert.equal(scriptSection(app),null);
 assert.equal(app.calls.filter(name=>name==='list_scenario_vehicles').length,1);
 assert.equal(app.calls.includes('run'),false);
 app.sendNotification('ui/resource-teardown',{});
});

test('script history keeps pagination honest and a refresh excludes stale and refused pages',async()=>{
 const older=scriptReport('14','browser',421),fresh=scriptReport('15','background',420);
 const page={initial:[],next:[older]};
 const app=fixture('motion',{ownOrigin:false,nexusOrigin:'https://hub.example',
  beforeInitialize:[bookmarkInput(bookmarkUrl)],scenarioVehicles:checkedProjectVehicles,reportPages:page,holdListing:true});
 await settle();
 app.releaseListingRead();await settle();
 await vehicleButton(app).onclick();await settle();
 const section=scriptSection(app);
 assert.match(section.textContent,/No matching runs on the loaded pages/);
 assert.ok(actionNamed(section,'Load earlier runs'));
 const first=actionNamed(section,'Load earlier runs').onclick();
 await settle();assert.match(section.textContent,/Reading runs/);
 page.initial=[fresh];
 const refresh=actionNamed(section,'Refresh runs').onclick();
 await settle();
 app.releaseListingRead(1);await refresh;
 app.releaseListingRead();await first;
 assert.match(section.textContent,/Ended at tick 420/);
 assert.doesNotMatch(section.textContent,/Ended at tick 421/);
 page.next=[older];
 const append=actionNamed(section,'Load earlier runs').onclick();
 await settle();app.releaseListingRead();await append;
 assert.match(section.textContent,/Ended at tick 421/);
 assert.equal(actionNamed(section,'Load earlier runs'),undefined);
 page.initial=null;
 const denied=actionNamed(section,'Refresh runs').onclick();
 await settle();app.releaseListingRead();await denied;
 assert.match(section.textContent,/Runs could not be checked/);
 assert.doesNotMatch(section.textContent,/Ended at tick|private report list refusal/);
 assert.doesNotMatch(app.ids.get('error').textContent,/private report list refusal/);
 assert.equal(app.calls.filter(name=>name==='list_scenario_vehicles').length,1);
 assert.equal(bookmarkRun(app).length,0);
 app.sendNotification('ui/resource-teardown',{});
});

test('script history clears on a new bookmark, stale inspection and malformed authorized result',async()=>{
 const changed='https://team.example/changed.rhai',valid=checkedProjectVehicles;
 const app=fixture('motion',{ownOrigin:false,nexusOrigin:'https://hub.example',beforeInitialize:[bookmarkInput(bookmarkUrl)],
  listing:[scriptReport('16','browser',421)],holdScenarioRead:true,
  scenarioVehicles:url=>url===bookmarkUrl?valid:{...valid,scenarioSha256:[valid.scenarioSha256]}});
 await settle();
 const inspect=async()=>vehicleButton(app).onclick();
 const first=inspect();await settle();app.releaseScenarioReads();await first;
 const history=scriptSection(app);assert.ok(history);
 const stale=history.querySelector('.run-item').onclick;
 const pending=inspect();await settle();
 assert.equal(scriptSection(app),null);
 app.sendNotification('ui/notifications/tool-input',{arguments:{scenarioUrl:changed}});
 await stale();assert.deepEqual(app.openedReports,[]);
 const bad=inspect();await settle();
 app.releaseScenarioReads();await Promise.all([pending,bad]);
 assert.equal(scriptSection(app),null);
 assert.match(app.ids.get('inspection').textContent,/could not be inspected/);
 assert.equal(bookmarkRun(app).length,0);
 app.sendNotification('ui/resource-teardown',{});
});

test('returning to Projects can replace a pending inspection without letting the old result change the new request',async()=>{
 let reads=0;
 const app=fixture('motion',{ownOrigin:false,nexusOrigin:'https://hub.example',projectsFixture:true,
  holdScenarioRead:true,beforeInitialize:[projectsEntry],scenarioVehicles:()=>{
   if(++reads===1)return checkedProjectVehicles;
   const [vehicle]=checkedProjectVehicles.vehicles;
   return {...checkedProjectVehicles,vehicles:[{...vehicle,entity:'current-rover'}]};
  }});
 await settle();
 const panel=app.ids.get('project-inspection'),inspect=()=>actionNamed(panel,'Inspect vehicles');
 const original=inspect(),first=original.onclick();
 await settle();
 assert.equal(original.disabled,true);
 assert.match(panel.textContent,/Reading the pinned scenario/);

 app.ids.get('view-runs').onclick();await settle();
 app.ids.get('view-projects').onclick();await settle();
 assert.equal(inspect(),original);
 assert.equal(original.disabled,false);
 assert.doesNotMatch(panel.textContent,/Reading the pinned scenario|warehouse-rover/);
 const second=original.onclick();await settle();
 assert.equal(original.disabled,true);
 app.releaseScenarioRead();await first;
 assert.match(panel.textContent,/Reading the pinned scenario/);
 assert.doesNotMatch(panel.textContent,/warehouse-rover/);
 assert.equal(original.disabled,true);
 assert.equal(scriptSection(app),null);

 app.releaseScenarioRead();await second;
 assert.match(panel.textContent,/current-rover/);
 assert.doesNotMatch(panel.textContent,/warehouse-rover|Reading the pinned scenario/);
 assert.equal(original.disabled,false);
 assert.ok(scriptSection(app));
 assert.equal(reads,2);
 assert.equal(bookmarkRun(app).length,0);
 app.sendNotification('ui/resource-teardown',{});
});



test('a permitted scenario bookmark keeps Recent usable without launching a run',async()=>{
 for(const [listing,placement] of [[null,'browser'],[[],'background']]){
  const older={method:'ui/notifications/tool-input',params:{arguments:{view:'runs',report:'old-report'}}};
  const app=fixture('motion',{ownOrigin:false,nexusOrigin:'https://hub.example',
   nexusAppOrigin:placement==='browser'?'https://sim.apps.example':'',
   listing,beforeInitialize:[older,bookmarkInput(bookmarkUrl)],liveFamily:{manualPoll:true}});
  await settle();
  const panel=app.ids.get('inspection');
  assert.equal(app.ids.get('run-view').hidden,false);
  assert.equal(app.ids.get('project-view').hidden,true);
  assert.equal(panel.querySelector('h1').textContent,'Street delivery.rhai');
  assert.doesNotMatch(panel.textContent,/private-query|draft=|pinned\//);
  assert.ok(vehicleButton(app));assert.deepEqual(app.openedReports,[]);
  assert.equal(app.calls.includes('list_scenario_vehicles'),false);
  assert.equal(app.calls.includes('inspect_scenario'),false);
  assert.equal(app.ids.get('reports').querySelectorAll('.run-item').length,listing?0:1);
  await app.ids.get('refresh').onclick();await settle();
  assert.equal(app.calls.filter(name=>name==='list_runs').length,2);
  assert.deepEqual(app.openedReports,[]);assert.equal(bookmarkRun(app).length,0);
 }
});

test('scenario bookmarks use the same read-only inspection on either profile and reject malformed URLs',async()=>{
 for(const origin of ['', 'https://hub.example']){
  const valid=fixture('motion',{ownOrigin:false,nexusOrigin:origin,listing:[],beforeInitialize:[bookmarkInput(bookmarkUrl)]});await settle();
  assert.ok(vehicleButton(valid));assert.equal(bookmarkRun(valid).length,0);
 }
 for(const url of ['https://secret:password@team.example/demo.rhai','file:///private/demo.rhai']){
  const app=fixture('motion',{ownOrigin:false,nexusOrigin:'https://hub.example',listing:[],beforeInitialize:[bookmarkInput(url)]});await settle();
  assert.equal(vehicleButton(app),undefined);assert.doesNotMatch(app.ids.get('inspection').textContent,/secret|password/);
  assert.equal(app.calls.includes('list_scenario_vehicles'),false);assert.equal(bookmarkRun(app).length,0);
 }
});

test('a late bookmark wins over earlier startup listing and report reads',async()=>{
 for(const pending of ['listing','report','default Projects']){
  const app=fixture('motion',{ownOrigin:false,nexusOrigin:'https://hub.example',
   holdListing:pending==='listing',holdRunRead:pending==='report',
   bareEntry:pending==='default Projects',holdProjectList:pending==='default Projects'});
  await settle();
  assert.equal(app.ids.get('project-view').hidden,pending!=='default Projects');
  const reads=app.openedReports.length;
  assert.equal(reads,pending==='report'?1:0);
  const entry=bookmarkInput(bookmarkUrl);
  app.sendNotification(entry.method,entry.params);
  await settle();
  app.releaseListingReads();app.releaseRunReads();app.releaseProjectLists();await settle();
  assert.equal(app.ids.get('project-view').hidden,true);
  assert.equal(app.ids.get('run-view').hidden,false);
  const old=inspectedDefinition({name:'Prior Projects result'});
  app.sendNotification('ui/notifications/tool-result',{result:scenarioResult(old)});
  app.sendNotification('ui/notifications/tool-result',{result:{structuredContent:{report:app.report.report}}});
  await settle();
  assert.equal(app.openedReports.length,reads);
  assert.equal(app.ids.get('open').disabled,false);
  assert.match(app.ids.get('inspection').textContent,/Simulation definition/);
  assert.doesNotMatch(app.ids.get('inspection').textContent,/Prior Projects result|Go2 locomotion/);
  assert.equal(app.ids.get('reports').querySelectorAll('.run-item').length,1);
  assert.equal(bookmarkRun(app).length,0);
 }
});

test('bookmark inspection reads just the current URL and clears earlier results on navigation',async()=>{
 const next='https://team.example/new-course.rhai';
 const app=fixture('motion',{ownOrigin:false,nexusOrigin:'https://hub.example',holdScenarioRead:true,
  beforeInitialize:[bookmarkInput(bookmarkUrl)],scenarioVehicles:url=>url===bookmarkUrl?checkedProjectVehicles:null});
 await settle();
 const panel=app.ids.get('inspection');
 const first=vehicleButton(app).onclick();await settle();
 assert.match(panel.textContent,/Reading scenario vehicles/);
 assert.deepEqual(JSON.parse(JSON.stringify(app.projectCalls.at(-1))),
  {name:'list_scenario_vehicles',args:{scenarioUrl:bookmarkUrl}});
 app.releaseScenarioReads();await first;
 assert.match(panel.textContent,/warehouse-rover · Pinned ground rover/);
 assert.deepEqual(panel.querySelector('dl').children.map(element=>element.textContent),
  ['Traction','48 N','Drive scale','1','Steering gain','2.7 1/s']);
 const late=vehicleButton(app).onclick();await settle();
 app.sendNotification('ui/notifications/tool-input',{arguments:{scenarioUrl:next}});
 assert.match(panel.textContent,/new-course\.rhai/);
 assert.doesNotMatch(panel.textContent,/warehouse-rover|Reading scenario vehicles/);
 const denied=vehicleButton(app).onclick();await settle();app.releaseScenarioReads();await Promise.all([late,denied]);
 assert.match(panel.textContent,/could not be inspected/);
 assert.doesNotMatch(panel.textContent,/warehouse-rover|private provider refusal/);
 assert.equal(vehicleButton(app).disabled,false);
 assert.deepEqual(JSON.parse(JSON.stringify(app.projectCalls.filter(call=>call.name==='list_scenario_vehicles').at(-1))),
  {name:'list_scenario_vehicles',args:{scenarioUrl:next}});
 app.sendNotification('ui/notifications/tool-input',{arguments:{scenarioUrl:'https://user:secret@team.example/demo.rhai'}});
 assert.ok(vehicleButton(app));
 assert.doesNotMatch(panel.textContent,/user|secret|warehouse-rover/);
 assert.equal(bookmarkRun(app).length,0);
});

test('a bookmark vehicle read cannot overwrite Projects, a report, or a live Task',async()=>{
 const run='019a5b30-0000-7000-8000-000000000007';
 for(const view of ['projects','report','task']){
  const app=fixture('motion',{ownOrigin:false,nexusOrigin:'https://hub.example',holdScenarioRead:true,
   beforeInitialize:[bookmarkInput(bookmarkUrl)],scenarioVehicles:checkedProjectVehicles,
   liveFamily:{manualPoll:true,statuses:{[run]:{run,state:'running',execution:'browser',
    observations:'sim://runs/'+run+'/observations',lastTick:5}}}});
  await settle();
  const inspect=vehicleButton(app).onclick();await settle();
  if(view==='projects')app.ids.get('view-projects').onclick();
  if(view==='report')app.ids.get('reports').querySelector('.run-item').onclick();
  if(view==='task')app.sendNotification('ui/notifications/tool-input',{arguments:{view:'task',task:run}});
  await settle();
  const panel=app.ids.get('inspection');
  if(view==='projects')assert.equal(app.ids.get('project-view').hidden,false);
  if(view==='report')assert.deepEqual(app.openedReports,[app.report.report]);
  if(view==='task')assert.equal(app.ids.get('task').hidden,false);
  assert.equal(vehicleButton(app),undefined);
  const visible=panel.textContent;
  app.releaseScenarioReads();await inspect;await settle();
  assert.equal(panel.textContent,visible);
  assert.doesNotMatch(panel.textContent,/warehouse-rover/);
  assert.equal(bookmarkRun(app).length,0);
 }
});



for(const meaning of observationWorlds) test(`the Nexus App selects a verified ${meaning?.label??'generic observation'} point without pose access`,async()=>{
 const ancestors=['run-'+'a'.repeat(32)+':0','run-'+'b'.repeat(32)+':1','run-'+'c'.repeat(32)+':2'];
 const delivery={entity:'rover-east',tick:299,point:ancestors[1]};
 const history={nexusMeaning:meaning,nexusObservations:[delivery,{entity:'warehouse-cart',tick:551,point:ancestors[2]}],
  point:ancestors[2],recordedPoint:ancestors[2],ancestors,document:{frames:[{exchange:{}},{exchange:{}}]}};
 const app=fixture('motion',{ownOrigin:false,explicitReport:true,nexusTimeline:history});
 await settle();
 const panel=app.ids.get('inspection');
 assert.match(panel.textContent,/Timeline/);
 assert.match(panel.textContent,/A pose recording is not available/);
 assert.equal(app.selectedHistories[0].recordedPoint,ancestors[2]);
 const button=panel.querySelectorAll('.tick-marker').find(item=>item.dataset.point===ancestors[1]);
 assert.ok(button);const before=app.readRequests.filter(request=>request.name==='inspect_timeline').length;
 await button.onclick();await settle();assert.equal(app.nativeChoices.at(-1).step,1);assert.equal(app.readRequests.filter(request=>request.name==='inspect_timeline').length,before);
 const read=app.readRequests.filter(request=>request.name==='inspect_timeline').at(-1);
 assert.deepEqual(JSON.parse(JSON.stringify(read.args)),{report:app.report.report});
 assert.equal(app.selectedHistories.at(-1).point,ancestors[2]);
 assert.equal(app.currentNativeSteps().at(-1),1);
 assert.match(panel.querySelectorAll('p').find(item=>item.attributes['aria-live']==='polite').textContent,new RegExp(`${meaning?.label??'Observation'} · rover-east · tick 299`));
 assert.equal(app.calls.includes('run'),false);
 assert.equal(app.calls.includes('inspect_assets'),false);
});

test('the Nexus App shows a genuine step-zero miss and preserves the physical report when history is denied',async()=>{
 const point='run-'+'a'.repeat(32)+':0';
 const nexusTimeline={nexusObservations:[],point,recordedPoint:point,ancestors:[point],document:{frames:[]}};
 for(const denied of [false,true]){
  const app=fixture('motion',{ownOrigin:false,explicitReport:true,nexusTimeline,historyFailures:Number(denied)});
  await settle();
  const panel=app.ids.get('inspection');
  assert.match(panel.textContent,/Observations 0/);
  assert.equal(app.selectedHistories.length,denied?0:1);
  assert.match(panel.textContent,denied?/Timeline did not load/:/Initial semantic state/);
  assert.doesNotMatch(panel.textContent,/temporary provider-specific failure/);
  if(denied){
   const retry=panel.querySelectorAll('button').find(button=>button.textContent==='Retry Timeline');
   assert.ok(retry);
   await retry.onclick();await settle();
   assert.equal(app.selectedHistories.length,1);
   const reads=app.readRequests.filter(request=>request.name==='inspect_timeline').map(request=>request.args);
   assert.deepEqual(JSON.parse(JSON.stringify(reads)),[{report:app.report.report},{report:app.report.report}]);
  }
 }
});

test('retained ontology controls independently read the selected run, report and recording',async()=>{
 const run='019a5b30-0000-7000-8000-000000000007',report='019a5b30-0000-7000-8000-000000000001',recording='019a5b30-0000-7000-8000-000000000002';
 const point='run-'+'a'.repeat(32)+':0';
 const liveFamily={manualPoll:true,statuses:{[run]:{run,state:'completed',report,observations:null,execution:'background'}}};
 const app=fixture('motion',{ownOrigin:false,explicitReport:true,appLocation:true,nexusReportId:report,nexusRecording:recording,liveFamily,
  nexusTimeline:{taskId:run,point,recordedPoint:point,ancestors:[point],nexusObservations:[],document:{frames:[]}}});
 await settle();
 const actions=app.ids.get('inspection').querySelectorAll('div').find(item=>item.attributes['aria-label']==='Ontology records');
 assert.ok(actions);
 for(const [label,uri] of [['View ontology','sim://runs/'+run],['Evidence graph','sim://runs/'+run+'/evidence'],['Report ontology','artifact://artifacts/'+report],['Recording ontology','artifact://artifacts/'+recording]]){
  const button=actions.querySelectorAll('button').find(item=>item.textContent===label);
  assert.ok(button);
  const native=app.nativeCalls.length,reads=app.readRequests.filter(call=>call.name==='inspect_run').length;
  await button.onclick();
  assert.equal(app.readRequests.filter(call=>call.name==='inspect_run').length,reads+1);
  const navigation=app.nativeCalls.slice(native);
  if(label==='View ontology'||label==='Evidence graph')assert.equal(navigation[0].params.uri,'sim://runs/'+run);
  else assert.equal(navigation.some(call=>call.method==='resources/read'),false);
  assert.equal(navigation.at(-2).method,'ai.veoveo/app-location');
  assert.equal(navigation.at(-2).params.arguments.report,report);
  assert.equal(navigation.at(-1).params.url,'/catalog#record='+encodeURIComponent(uri));
 }
 const runButton=actions.querySelectorAll('button').find(item=>item.textContent==='View ontology');
 const previous=app.nativeCalls.filter(call=>call.method==='ui/open-link').length;
 delete liveFamily.statuses[run];
 await runButton.onclick();
 assert.equal(app.nativeCalls.filter(call=>call.method==='ui/open-link').length,previous);
 assert.match(app.ids.get('error').textContent,/ontology record is unavailable/);
 app.sendNotification('ui/resource-teardown',{});
});

test('recording actions stay directly below the selected tick across a native Timeline rerender',async()=>{
 const report='019a5b30-0000-7000-8000-000000000001',recording='019a5b30-0000-7000-8000-000000000002';
 const ancestors=['run-'+'a'.repeat(32)+':0','run-'+'b'.repeat(32)+':1','run-'+'c'.repeat(32)+':2'];
 const nexusTimeline={point:ancestors[2],recordedPoint:ancestors[2],ancestors,document:{frames:[{},{}]},
  nexusObservations:[{entity:'rover-east',tick:299,point:ancestors[1]},{entity:'warehouse-cart',tick:551,point:ancestors[2]}]};
 const app=fixture('motion',{ownOrigin:false,explicitReport:true,nexusTimeline,nexusReportId:report,nexusRecording:recording});
 await settle();
 const panel=app.ids.get('inspection');
 const inspector=panel.querySelector('.nexus-point-inspector'),actions=inspector.children.find(child=>child.attributes['aria-label']==='Recording actions');
 assert.deepEqual(actions.querySelectorAll('button').map(item=>item.textContent),['Replay in 3D','Open pose recording']);
 const button=actions.querySelectorAll('button').find(control=>control.textContent==='Replay in 3D');
 const tick=inspector.children.find(child=>child.tagName==='p'&&child.attributes['aria-live']==='polite');
 const tree=panel.children.find(child=>child.id==='native-history');
 const verifyOrder=()=>{
  assert.deepEqual(inspector.children.filter(child=>child.attributes['aria-label']==='Recording actions'),[actions]);
  assert.ok(inspector.children.indexOf(tick)<inspector.children.indexOf(actions));
  assert.ok(panel.children.indexOf(inspector)<panel.children.indexOf(tree));
  assert.equal(actions.querySelectorAll('button')[0],button);
 };
 verifyOrder();
 assert.match(tick.textContent,/Delivery · warehouse-cart · tick 551/);
 const marker=panel.querySelectorAll('.tick-marker').find(control=>control.dataset.point===ancestors[1]);
 marker.onclick();
 assert.equal(app.selectedHistories.length,1);assert.equal(app.nativeChoices.at(-1).step,1);
 assert.match(tick.textContent,/Delivery · rover-east · tick 299/);
 verifyOrder();
 await button.onclick();
 assert.equal(app.nativeCalls.filter(call=>call.method==='ui/open-link').at(-1).params.url,
  `https://sim.example/review/${report}/3d?tick=299`);
});

test('a native selection reopens in Sim and seeks Earth only at its matching recorded tick',async()=>{
 const report='019a5b30-0000-7000-8000-000000000001',recording='019a5b30-0000-7000-8000-000000000002';
 const root='run-'+'a'.repeat(32)+':0',delivery='run-'+'a'.repeat(32)+':1',other='run-'+'a'.repeat(32)+':2';
 const nexusTimeline={point:other,recordedPoint:other,ancestors:[root,delivery,other],
  nexusObservations:[{entity:'rover-east',tick:299,point:delivery}],document:{frames:[{},{}]}};
 const options={ownOrigin:false,nexusTimeline,nexusReportId:report,nexusRecording:recording,nexusGeographic:true};
 const app=fixture('motion',{...options,explicitReport:true});
 await settle();
 const action=(app,text)=>app.ids.get('inspection').querySelectorAll('button').find(button=>button.textContent===text);
 const opened=(app)=>new URL(app.nativeCalls.filter(call=>call.method==='ui/open-link').at(-1).params.url,'https://hub.example');
 for(const [point,step,tick] of [[root,0,'0'],[delivery,1,'299'],[other,2,null]]){
  app.chooseNative(0,{point,step});
  await action(app,'Replay in Earth').onclick();
  assert.equal(opened(app).pathname,'/apps/earth/globe');
  assert.equal(opened(app).searchParams.get('recording'),recording);
  assert.equal(opened(app).searchParams.get('tick'),tick);
 }
 assert.equal(app.nativeCalls.some(call=>call.method==='ai.veoveo/app-location'),false);
 assert.match(app.ids.get('inspection').textContent,/no matching recorded physics tick/);
 app.chooseNative(0,{point:delivery,step:1});
 action(app,'Open this run ↗').onclick();
 const target=opened(app);
 assert.equal(target.pathname,'/apps/sim/runs');
 const args=Object.fromEntries(target.searchParams);
 assert.deepEqual(args,{view:'runs',report,point:delivery});
 const beforeInitialize=[{method:'ui/notifications/tool-input',params:{arguments:args}}];
 const reopened=fixture('motion',{...options,beforeInitialize});
 await settle();
 const timelineRequest=reopened.readRequests.find(request=>request.name==='inspect_timeline');
 assert.deepEqual(JSON.parse(JSON.stringify(timelineRequest.args)),{report});
 assert.equal(reopened.selectedHistories[0].point,other);
 assert.equal(reopened.selectedHistories[0].focusStep,1);
 await action(reopened,'Replay in Earth').onclick();
 assert.equal(opened(reopened).searchParams.get('tick'),'299');
 const refused=fixture('motion',{...options,beforeInitialize,historyFailures:1});
 await settle();
 action(refused,'Open this run ↗').onclick();
 assert.equal(opened(refused).searchParams.has('point'),false);
});

test('Hub replay replaces the current Runs entry and Back restores its cursor in the full Timeline',async()=>{
 const report='019a5b30-0000-7000-8000-000000000001',recording='019a5b30-0000-7000-8000-000000000002';
 const root='run-'+'a'.repeat(32)+':0',first='run-'+'b'.repeat(32)+':1',last='run-'+'b'.repeat(32)+':2';
 const nexusTimeline={point:last,recordedPoint:last,ancestors:[root,first,last],document:{frames:[{},{}]},
  nexusObservations:[{entity:'rover-west',tick:414,point:first},{entity:'rover-east',tick:471,point:last}]};
 const options={ownOrigin:false,nexusTimeline,nexusReportId:report,nexusRecording:recording,nexusGeographic:true,appLocation:true};
 const app=fixture('motion',{...options,explicitReport:true});
 await settle();
 const action=(app,text)=>app.ids.get('inspection').querySelectorAll('button').find(button=>button.textContent===text);
 const address=new URL('https://hub.example/apps/sim/runs?model=unrelated&derived=1&other=keep&compareTick=310');
 for(const [label,point,step,tick] of [['Replay in 3D',root,0,'0'],['Replay in Earth',first,1,'414']]){
  app.chooseNative(0,{point,step});
  const previous=app.nativeCalls.length;
  await action(app,label).onclick();
  const [replace,open]=app.nativeCalls.slice(previous);
  assert.equal(app.nativeCalls.length,previous+2);
  assert.equal(replace.method,'ai.veoveo/app-location');
  const params=JSON.parse(JSON.stringify(replace.params));
  assert.deepEqual(params,{action:'replace',arguments:{view:'runs',report,point,compareTick:''}});
  for(const [key,value] of Object.entries(params.arguments))address.searchParams.set(key,value);
  assert.equal(open.method,'ui/open-link');
  const destination=new URL(open.params.url,address.origin);
  assert.equal(destination.pathname,label==='Replay in 3D'?`/review/${report}/3d`:'/apps/earth/globe');
  assert.equal(destination.searchParams.get('tick'),tick);
 }
 assert.equal(address.searchParams.get('other'),'keep');
 assert.equal(address.searchParams.get('model'),'unrelated');
 const notification={method:'ui/notifications/tool-input',params:{arguments:Object.fromEntries(address.searchParams)}};
 const reopened=fixture('motion',{...options,beforeInitialize:[notification]});
 await settle();
 assert.equal(reopened.openedReports[0],report);
 assert.equal(reopened.selectedHistories[0].focusStep,1);
 assert.equal(reopened.selectedHistories[0].point,last);
 assert.equal(reopened.selectedHistories[0].document.frames.length,2);
 assert.match(reopened.ids.get('inspection').textContent,/Delivery · rover-west · tick 414/);
 assert.equal(reopened.readRequests.some(call=>call.name==='list_runs'&&call.args.parentReport),false);
 assert.deepEqual(reopened.nativeCalls,[]);

 const marker=reopened.ids.get('inspection').querySelectorAll('.tick-marker').find(button=>button.dataset.point===last);
 marker.onclick();
 assert.equal(reopened.nativeChoices.at(-1).step,2);
 assert.match(reopened.ids.get('inspection').textContent,/Delivery · rover-east · tick 471/);
});



test('Timeline actions follow the inspected Task reuse and control grant',async()=>{
 const report='019a5b30-0000-7000-8000-000000000001',recording='019a5b30-0000-7000-8000-000000000002';
 const root='run-'+'a'.repeat(32)+':0',head='run-'+'b'.repeat(32)+':1';
 const nexusTimeline={point:head,recordedPoint:head,ancestors:[root,head],
  continuationId:'ab'.repeat(32),nexusObservations:[{entity:'cart',tick:551,point:head}],
  document:{frames:[{}]},moveOffers:{sets:['warehouse/choices']}};
 for(const [hint,canRun,expected] of [
  [null,true,['Run again with URL']],
  [{canApplyMove:'true'},true,['Run again with URL']],
  [{canApplyMove:false},true,['Run again','Fork at this point']],
  [{canApplyMove:true},true,['Run again','Fork at this point','Choose a move']],
  [{canApplyMove:true},false,[]],
 ]){
  const app=fixture('motion',{ownOrigin:false,explicitReport:true,nexusTimeline,nexusReportId:report,
   nexusRecording:recording,nexusOrigin:'https://hub.example',nexusCanRun:canRun,nexusTaskInputReuse:hint});
  await settle();
  app.chooseNative(0,{point:root,step:0});
  const panel=app.ids.get('inspection');
  const visible=panel.querySelectorAll('button').filter(button=>!button.hidden)
   .map(button=>button.textContent).filter(label=>/^(Inspect candidate moves)/.test(label));
  assert.deepEqual(visible,expected.includes('Choose a move')?['Inspect candidate moves']:[]);
  assert.equal(app.calls.includes('run'),false);
  assert.equal(app.calls.includes('inspect_fork_moves'),false);
  assert.ok(panel.querySelectorAll('button').some(button=>button.textContent==='Open pose recording'));
  app.sendNotification('ui/resource-teardown',{});
 }
});

test('retained candidate-set declarations gate move invitation independently of forking',async()=>{
 const report='019a5b30-0000-7000-8000-000000000001',recording='019a5b30-0000-7000-8000-000000000002';
 const root='run-'+'a'.repeat(32)+':0',head='run-'+'b'.repeat(32)+':1';
 const valid={name:'warehouse',candidateSets:['warehouse/dispatch','warehouse/storage']};
 const declarations=[
  [undefined,false], [null,false], [{name:'warehouse'},false],
  [{name:'station',candidateSets:[]},false],
  [{name:'warehouse',candidateSets:'warehouse/dispatch'},false],
  [{name:'warehouse',candidateSets:['']},false],
  [{name:'warehouse',candidateSets:['warehouse/dispatch',' ']},false],
  [{name:'warehouse',candidateSets:['warehouse/dispatch',42]},false],
  [{name:'warehouse',candidateSets:[' warehouse/dispatch']},false],
  [valid,true],
 ];
 for(const [economy,available] of declarations){
  const nexusTimeline={point:head,recordedPoint:head,ancestors:[root,head],
   continuationId:'ab'.repeat(32),nexusObservations:[{entity:'cart',tick:551,point:head}],
   document:{frames:[{}]}};
  const app=fixture('motion',{ownOrigin:false,explicitReport:true,nexusTimeline,nexusReportId:report,
   nexusRecording:recording,nexusOrigin:'https://hub.example',nexusEconomy:economy});
  await settle();
  app.chooseNative(0,{point:root,step:0});
  const panel=app.ids.get('inspection');
  const visible=label=>panel.querySelectorAll('button').some(button=>button.textContent===label&&!button.hidden&&!button.disabled);
  assert.equal(visible('Fork at this point'),false);
  assert.ok(app.ids.get('retained-controls').querySelectorAll('button').some(button=>button.textContent==='Fork at this point'&&!button.hidden));
  assert.equal(visible('Inspect candidate moves'),available,JSON.stringify(economy));
  assert.equal(app.calls.includes('inspect_fork_moves'),false);
  assert.equal(app.calls.includes('run'),false);
  app.sendNotification('ui/resource-teardown',{});
 }
});

test('changing retained selection clears visible and pending native move offers',async()=>{
 const report='019a5b30-0000-7000-8000-000000000001',recording='019a5b30-0000-7000-8000-000000000002';
 const root='run-'+'a'.repeat(32)+':0',head='run-'+'b'.repeat(32)+':1';
 const set='warehouse/choices',program='exchange("scan", #{rover: "rover/cart"}, 1)';
 const nexusTimeline={point:head,recordedPoint:head,ancestors:[root,head],
  continuationId:'ab'.repeat(32),nexusObservations:[{entity:'cart',tick:551,point:head}],
  document:{frames:[{}]},moveOffers:{point:root,set,sets:[set],
   moves:[{candidate:{program,proposal:{assessment:{status:'applicable'}}}}]}};
 const app=fixture('motion',{ownOrigin:false,explicitReport:true,nexusTimeline,nexusReportId:report,
  nexusRecording:recording,nexusOrigin:'https://hub.example'});
 await settle();
 app.chooseNative(0,{point:root,step:0});
 const panel=app.ids.get('inspection');
 const chooser=panel.querySelectorAll('button').find(button=>button.textContent==='Inspect candidate moves');
 await chooser.onclick();
 const old=app.moveOffers.at(-1);
 assert.ok(old);
 const oldPanel=panel.querySelectorAll('section').find(section=>section.querySelector('h3')?.textContent==='Moves');
 assert.ok(oldPanel&&!oldPanel.hidden);
 // A second native read is in flight when a new inspection of the same
 // retained report supplies an empty candidate set declaration.
 let release;
 nexusTimeline.deferMoveOffers=new Promise(resolve=>{release=resolve});
 const pending=chooser.onclick();
 await settle();
 app.report.document={...app.report.document,physical:{...app.report.document.physical,
  mission:{...app.report.document.physical.mission,nativeEconomy:{name:'station',candidateSets:[]}}}};
 app.sendNotification('ui/notifications/tool-input',{arguments:{view:'runs',report,point:root}});
 await settle();
 release();
 await pending;
 await settle();
 assert.equal(oldPanel.hidden,true);
 assert.equal(oldPanel.textContent,'');
 assert.equal(app.moveOffers.length,1,'late offers never reopen an obsolete panel');
 assert.equal(panel.querySelectorAll('button').some(button=>button.textContent==='Inspect candidate moves'),false);
 assert.ok(app.ids.get('retained-controls').querySelectorAll('button').some(button=>button.textContent==='Fork at this point'&&!button.hidden));
 assert.equal(old.apply,undefined);
 await chooser.onclick();
 assert.equal(app.calls.filter(name=>name==='inspect_fork_moves').length,2);
 assert.equal(app.calls.includes('run'),false);
 app.sendNotification('ui/resource-teardown',{});
});







for(const meaning of observationWorlds) test(`Nexus comparison ${meaning?.label??'generic observation'} opens each admitted recording and clears a revoked pair`,async()=>{
 const eventLabel=`${meaning?.label??'Observation'} · cart · tick 24`;
 const report='019a5b30-0000-7000-8000-000000000001',parent='019a5b30-0000-7000-8000-000000000002';
 const childRecording='019a5b30-0000-7000-8000-000000000003',parentRecording='019a5b30-0000-7000-8000-000000000004';
 const root='run-'+'a'.repeat(32)+':0',childPoint='run-'+'b'.repeat(32)+':1';
 const nexusTimeline={point:childPoint,recordedPoint:childPoint,ancestors:[root,childPoint],
  forkOrigin:{point:root,tick:0},parentReport:parent,nexusObservations:[],document:{frames:[{}]},
  comparisonReports:{[parent]:{poseRecording:parentRecording,recordingGeographic:true}},
  comparison:{firstRouteDifferenceTick:2,forkTick:0,tick:18,commonLastTick:18,tracks:[{entity:'cart',observationLink:'cargo',
   initialDestinationXzM:[8,-1.5],parentXzM:[1,0],childXzM:[2,0],separationM:1,peakSeparationM:1,firstDivergingTick:18},
   {entity:'small',parentXzM:[0,0],childXzM:[.00025,0],separationM:.00025,peakSeparationM:.0008,firstDivergingTick:17},
   {entity:'edge',parentXzM:[0,0],childXzM:[.001,0],separationM:.001,peakSeparationM:.001,firstDivergingTick:18},
   {entity:'same',parentXzM:[0,0],childXzM:[0,0],separationM:0,peakSeparationM:0,firstDivergingTick:null}],
   parent:{report:parent,recording:parentRecording,execution:'background',lastTick:18,geographic:true,meaning,observations:[],routeDecisions:{omittedBefore:1,omittedAfter:0,decisions:[
    {tick:2,entity:'cart',source:'rhai',sourceTick:1,effectiveTick:2,destinationXzM:[8,-1.5],outcome:'applied'}]}},
   child:{report,recording:childRecording,execution:'browser',lastTick:24,geographic:true,meaning,observations:[{entity:'cart',tick:24}],
    routeDecisions:{omittedBefore:0,omittedAfter:2,decisions:[
     {tick:2,entity:'cart',source:'rhai',sourceTick:1,destinationXzM:[8,-1.5],outcome:'superseded'},
     {tick:2,entity:'cart',source:'nativeMove',effectiveTick:2,destinationXzM:[10.25,-1.5],outcome:'applied'}]},
    native:{point:childPoint,observations:[{entity:'cart',tick:24,point:childPoint}],moves:[{point:childPoint,tick:2}]}}}};
 const app=fixture('motion',{ownOrigin:false,explicitReport:true,nexusTimeline,nexusReportId:report,
  nexusRecording:childRecording,nexusGeographic:true,nexusOrigin:'https://hub.example',appLocation:true});
 await settle();
 const panel=app.ids.get('inspection');
 const find=text=>panel.querySelectorAll('button').find(button=>button.textContent===text);
 await find('Compare with parent').onclick();
 assert.match(panel.textContent,/Shared tick 18 of 18/);
 assert.match(panel.textContent,/cart · cargo.*1.000 m apart/);
 const trajectory = name=>panel.querySelectorAll('li').find(row=>row.textContent.startsWith(name+':')).textContent;
 assert.match(trajectory('small'),/<1 mm apart\. First separation at tick 17; peak <1 mm\./);
 assert.match(trajectory('edge'),/0\.001 m apart\. First separation at tick 18; peak 0\.001 m\./);
 assert.match(trajectory('same'),/0\.000 m apart\. No measured separation in the shared suffix\./);
 const comparisonPanel=panel.querySelector('.nexus-comparison');
 const controls=comparisonPanel.querySelector('.comparison-toolbar');
 assert.equal(controls.querySelector('label').textContent,'Shared tick');
 assert.equal(controls.querySelector('input').value,'18');
 assert.equal(controls.querySelector('button').textContent,'Compare tick');
 const [parentCard,childCard]=comparisonPanel.querySelectorAll('.nexus-comparison-side');
 assert.deepEqual([parentCard,childCard].map(card=>card.querySelector('h3').textContent),['Parent','Child']);
 assert.deepEqual(childCard.querySelector('.asset-links').querySelectorAll('button').map(button=>button.textContent),
  ['Replay child in 3D','Replay child in Earth']);
 const childTimeline=childCard.querySelector('.nexus-comparison-timeline');
 assert.deepEqual(childTimeline.querySelectorAll('button').map(button=>button.textContent),
  ['Open native Timeline ↗',eventLabel,'Native move at tick 2']);
 assert.deepEqual(childTimeline.querySelectorAll('li').map(event=>event.textContent),
  [eventLabel,'Native move at tick 2']);
 assert.match(parentCard.querySelector('.nexus-comparison-timeline').textContent,/Native Timeline unavailable/);
 assert.match(parentCard.textContent,/Rhai requested at tick 1 · X 8, Z -1.5 m · Applied at tick 2/);
 assert.match(childCard.textContent,/Native move · X 10.25, Z -1.5 m · Applied at tick 2/);
 assert.match(parentCard.textContent,/1 earlier decision omitted/);
 assert.match(childCard.textContent,/2 later decisions omitted/);
 assert.match(comparisonPanel.textContent,/Authored target \[8.000, -1.500\] m/);
 const selectChildPoint=()=>app.chooseNative(0,{point:childPoint,step:1});
 selectChildPoint();
 const calls=method=>app.nativeCalls.filter(call=>call.method===method);
 for(const [role,identity,id] of [['parent',parent,parentRecording],['child',report,childRecording]]){
  for(const viewer of ['3D','Earth']){
   await find(`Replay ${role} in ${viewer}`).onclick();
   const target=new URL(calls('ui/open-link').at(-1).params.url,'https://hub.example');
   assert.equal(target.pathname,viewer==='Earth'?'/apps/earth/globe':'/review/'+identity+'/3d');
   assert.deepEqual(Object.fromEntries(target.searchParams),viewer==='Earth'?{recording:id,tick:'18'}:{tick:'18'});
   assert.deepEqual(JSON.parse(JSON.stringify(calls('ai.veoveo/app-location').at(-1).params)),
    {action:'replace',arguments:{view:'runs',report,point:childPoint,compareTick:'18'}});
   assert.equal(app.readRequests.filter(call=>call.name==='inspect_run').at(-1).args.report,identity);
  }
 }
 nexusTimeline.comparisonReports[parent].poseRecording=childRecording;
 const opens=calls('ui/open-link').length;
 await find('Replay parent in 3D').onclick();
 assert.equal(calls('ui/open-link').length,opens);
 assert.match(comparisonPanel.textContent,/retained comparison is unavailable.*Compare with parent/);
 assert.doesNotMatch(comparisonPanel.textContent,/X 10.25/);
 assert.match(panel.textContent,/Timeline/);
 nexusTimeline.comparisonReports[parent].poseRecording=parentRecording;
 await find('Compare with parent').onclick();
 for(const label of ['Open native Timeline ↗',eventLabel,'Native move at tick 2']){
  find(label).onclick();
  const clicked=app.nativeCalls.filter(call=>call.method==='ui/open-link').at(-1).params.url;
  const target=new URL(clicked,'https://hub.example');
  assert.equal(target.pathname,'/apps/sim/runs');
  assert.deepEqual(Object.fromEntries(target.searchParams),{view:'runs',report,point:childPoint});
 }
 assert.equal(panel.querySelector('form'),null);
 const button=find('Compare tick');
 assert.equal(button.type,'button');
 const compareRequests=()=>app.readRequests.filter(call=>call.name==='compare_nexus_fork');
 const seek=()=>find('Compare tick').parentElement.querySelector('input');
 for(const invalid of ['', '19', '-1', '1.5']){
  seek().value=invalid;await button.onclick();
  assert.match(panel.textContent,/Enter a whole tick from 0 to 18/);
 }
 assert.equal(compareRequests().length,2);
 nexusTimeline.comparison.tick=2;
 await find('First differing route decision · tick 2').onclick();
 assert.equal(compareRequests().at(-1).args.tick,2);
 assert.match(panel.textContent,/Shared tick 2 of 18/);
 assert.deepEqual(JSON.parse(JSON.stringify(calls('ai.veoveo/app-location').at(-1).params)),
  {action:'replace',arguments:{view:'runs',report,point:childPoint,compareTick:'2'}});
 await find('Replay parent in 3D').onclick();
 assert.match(calls('ui/open-link').at(-1).params.url,/\?tick=2$/);
 seek().value='0';
 await seek().onkeydown({key:'Enter',preventDefault(){}});
 assert.equal(compareRequests().at(-1).args.tick,0);
 assert.equal(find('Replay parent in 3D'),undefined);
 assert.match(panel.textContent,/the retained comparison is unavailable or not readable/);
 assert.match(panel.textContent,/Timeline/);
});

test('Nexus comparison labels each verified executor after seeking and refuses unknown placement',async()=>{
 const report='019a5b30-0000-7000-8000-000000000001',parent='019a5b30-0000-7000-8000-000000000002';
 const childRecording='019a5b30-0000-7000-8000-000000000003',parentRecording='019a5b30-0000-7000-8000-000000000004';
 const root='run-'+'a'.repeat(32)+':0',childPoint='run-'+'b'.repeat(32)+':1';
 const empty={omittedBefore:0,omittedAfter:0,decisions:[]};
 const labels={background:'Background execution',browser:'Browser execution · caller-supplied physics measurements'};
 for(const [parentExecution,childExecution] of [['background','browser'],['browser','background'],
  ['background','background'],['browser','browser']]){
  const comparison={forkTick:0,tick:18,commonLastTick:18,tracks:[],
   parent:{report:parent,recording:parentRecording,execution:parentExecution,lastTick:18,geographic:true,observations:[],routeDecisions:empty},
   child:{report,recording:childRecording,execution:childExecution,lastTick:24,geographic:true,observations:[],routeDecisions:empty}};
  const nexusTimeline={point:childPoint,recordedPoint:childPoint,ancestors:[root,childPoint],
   forkOrigin:{point:root,tick:0},parentReport:parent,nexusObservations:[],document:{frames:[{}]},comparison};
  const app=fixture('motion',{ownOrigin:false,explicitReport:true,nexusTimeline,nexusReportId:report,
   nexusRecording:childRecording});
  await settle();
  const panel=app.ids.get('inspection');
  await panel.querySelectorAll('button').find(button=>button.textContent==='Compare with parent').onclick();
  const details=panel.querySelector('.comparison-pane');
  const assertPlacement=()=>{
   const sections=details.querySelector('.comparison-grid').children;
   assert.deepEqual(sections.map(section=>section.querySelector('p').textContent),
    [labels[parentExecution],labels[childExecution]]);
   assert.equal(details.textContent.includes('Trajectory differences can include effects from different devices.'),
    parentExecution!==childExecution);
  };
  const seek=tick=>{
   const button=details.querySelectorAll('button').find(button=>button.textContent==='Compare tick');
   button.parentElement.querySelector('input').value=String(tick);
   return button.onclick();
  };
  assertPlacement();
  comparison.tick=7;
  await seek(7);
  assert.match(details.textContent,/Shared tick 7 of 18/);
  assertPlacement();
  comparison.tick=6;
  comparison.child.execution='unknown';
  await seek(6);
  assert.equal(details.querySelector('.comparison-grid'),null);
  assert.match(details.textContent,/The comparison does not match these retained runs/);
 }
});

test('a saved Nexus comparison restores its shared tick and independent child point',async()=>{
 const report='019a5b30-0000-7000-8000-000000000001',parent='019a5b30-0000-7000-8000-000000000002';
 const childRecording='019a5b30-0000-7000-8000-000000000003',parentRecording='019a5b30-0000-7000-8000-000000000004';
 const root='run-'+'a'.repeat(32)+':0',west='run-'+'a'.repeat(32)+':1',east='run-'+'b'.repeat(32)+':2';
 const empty={omittedBefore:0,omittedAfter:0,decisions:[]};
 const input=args=>({method:'ui/notifications/tool-input',params:{arguments:args}});
 const options=tick=>({ownOrigin:false,appLocation:true,nexusReportId:report,nexusRecording:childRecording,
  nexusGeographic:true,nexusTimeline:{point:east,recordedPoint:east,ancestors:[root,west,east],
   document:{frames:[{},{}]},nexusObservations:[{entity:'west',tick:5,point:west},{entity:'east',tick:18,point:east}],
   forkOrigin:{point:west,tick:5},parentReport:parent,
   comparison:{forkTick:5,tick,commonLastTick:18,tracks:[],parent:{report:parent,recording:parentRecording,
    execution:'browser',lastTick:18,geographic:true,observations:[],routeDecisions:empty},
   child:{report,recording:childRecording,execution:'browser',lastTick:18,geographic:true,observations:[],routeDecisions:empty}}}});
 const reads=app=>app.readRequests.filter(call=>call.name==='compare_nexus_fork');
 const find=(app,label)=>app.ids.get('inspection').querySelectorAll('button').find(button=>button.textContent===label);
 const buttonArgs=entry=>JSON.parse(JSON.stringify(entry.params.arguments));
 for(const [tick,point] of [[8,west],[0,undefined]]){
  const location={view:'runs',report,compareTick:String(tick),model:'stale',derived:'1',parentReport:childRecording};
  if(point)location.point=point;
  const app=fixture('motion',{...options(tick),beforeInitialize:[input(location)]});
  await settle();
  assert.deepEqual(JSON.parse(JSON.stringify(reads(app).map(call=>call.args))),[{childReport:report,tick}]);
  assert.equal(app.selectedHistories[0].focusStep,point?1:2);
  assert.match(app.ids.get('inspection').textContent,new RegExp('Shared tick '+tick+' of 18'));
  assert.deepEqual(app.nativeCalls,[]);
  if(point){
   app.historyData.comparison.tick=18;
   await find(app,'Compare with parent').onclick();
   assert.deepEqual(JSON.parse(JSON.stringify(reads(app).at(-1).args)),{childReport:report});
   assert.match(app.ids.get('inspection').textContent,/Shared tick 18 of 18/);
   assert.deepEqual(buttonArgs(app.nativeCalls.at(-1)),{view:'runs',report,point,compareTick:'18'});
  }
  const comparisonReads=reads(app).length;
  await find(app,'Hide comparison').onclick();
  assert.equal(app.ids.get('inspection').querySelector('.nexus-comparison').hidden,true);
  assert.deepEqual(buttonArgs(app.nativeCalls.at(-1)),{compareTick:''});
  assert.ok(app.ids.get('inspection').querySelectorAll('.tick-marker').some(button=>button.dataset.point===east));
  app.sendNotification('ui/notifications/tool-input',{arguments:{view:'runs',report,point:west,compareTick:''}});
  await settle();
  assert.equal(reads(app).length,comparisonReads);
  assert.equal(app.selectedHistories.at(-1).focusStep,1);
 }
 for(const compareTick of ['','-1','1.5','03','4294967296',0,['0']]){
  const app=fixture('motion',{...options(0),beforeInitialize:[input({view:'runs',report,point:west,compareTick})]});
  await settle();
  assert.deepEqual(reads(app),[]);
  assert.equal(app.selectedHistories[0].focusStep,1);
  assert.equal(app.ids.get('inspection').querySelector('.nexus-comparison').hidden,true);
 }
 const denied=fixture('motion',{...options(8),beforeInitialize:[input({view:'runs',report,point:west,compareTick:'19'})]});
 await settle();
 assert.equal(reads(denied).length,1);
 assert.equal(reads(denied)[0].args.tick,19);
 assert.match(denied.ids.get('inspection').textContent,/comparison is unavailable or not readable/);
 assert.equal(denied.selectedHistories[0].focusStep,1);
 assert.ok(find(denied,'Compare with parent'));
 assert.ok(denied.ids.get('inspection').querySelectorAll('.tick-marker').some(button=>button.dataset.point===east));
 assert.deepEqual(denied.nativeCalls,[]);

 let releaseComparison;
 const deferred=options(8);
 deferred.nexusTimeline.deferComparison=new Promise(resolve=>{releaseComparison=resolve;});
 const changing=fixture('motion',{...deferred,beforeInitialize:[input({view:'runs',report,point:west,compareTick:'8'})]});
 await settle();
 assert.equal(reads(changing).length,1);
 changing.sendNotification('ui/notifications/tool-input',{arguments:{view:'runs',report,point:east}});
 await settle();
 releaseComparison();
 await settle();
 assert.equal(reads(changing).length,1);
 assert.equal(changing.selectedHistories.at(-1).focusStep,2);
 assert.equal(changing.ids.get('inspection').querySelector('.nexus-comparison').hidden,true);
 assert.deepEqual(changing.nativeCalls,[]);
});

test('Nexus comparison retires a pending replay after a seek or child point change',async()=>{
 const report='019a5b30-0000-7000-8000-000000000001',parent='019a5b30-0000-7000-8000-000000000002';
 const childRecording='019a5b30-0000-7000-8000-000000000003',parentRecording='019a5b30-0000-7000-8000-000000000004';
 const root='run-'+'a'.repeat(32)+':0',childPoint='run-'+'b'.repeat(32)+':1';
 const empty={omittedBefore:0,omittedAfter:0,decisions:[]};
 for(const holdLocationReplace of [false,true]){
  const comparison={forkTick:0,tick:18,commonLastTick:18,tracks:[],
   parent:{report:parent,recording:parentRecording,execution:'browser',lastTick:18,geographic:false,observations:[],routeDecisions:empty},
   child:{report,recording:childRecording,execution:'browser',lastTick:24,geographic:true,observations:[],routeDecisions:empty}};
  const nexusTimeline={point:childPoint,recordedPoint:childPoint,ancestors:[root,childPoint],
   forkOrigin:{point:root,tick:0},parentReport:parent,nexusObservations:[],document:{frames:[{}]},comparison,
   comparisonReports:{[parent]:{poseRecording:parentRecording,recordingGeographic:false}}};
  const app=fixture('motion',{ownOrigin:false,explicitReport:true,nexusTimeline,nexusReportId:report,
   nexusRecording:childRecording,nexusGeographic:true,appLocation:true,holdLocationReplace,holdRunRead:!holdLocationReplace});
  await settle();
  if(!holdLocationReplace){app.releaseRunReads();await settle();}
  const panel=app.ids.get('inspection');
  const find=text=>panel.querySelectorAll('button').find(button=>button.textContent===text);
  await find('Compare with parent').onclick();
  assert.equal(find('Replay parent in Earth'),undefined);
  assert.ok(find('Open pose file ↗'));
  const parentReplay=find('Replay parent in 3D').onclick();
  await find('Replay child in 3D').onclick();
  await settle();
  assert.equal(app.readRequests.filter(call=>call.name==='inspect_run'&&call.args.report===parent).length,1);
  assert.equal(app.readRequests.filter(call=>call.name==='inspect_run'&&call.args.report===report).length,1);
  if(holdLocationReplace){
   assert.ok(app.nativeCalls.some(call=>call.method==='ai.veoveo/app-location'));
   app.chooseNative(0,{point:root,step:0});
   app.releaseLocationReplace();
  }else{
   comparison.tick=0;
   const seek=find('Compare tick');
   seek.parentElement.querySelector('input').value='0';
   await seek.onclick();
   app.releaseRunReads();
  }
  await parentReplay;
  assert.ok(!app.nativeCalls.some(call=>call.method==='ui/open-link'));
  if(!holdLocationReplace)assert.match(panel.textContent,/Shared tick 0 of 18/);

  nexusTimeline.comparisonReports[parent]=null;
  const denied=find('Replay parent in 3D').onclick();
  if(!holdLocationReplace)app.releaseRunReads();
  await denied;
  assert.match(panel.textContent,/Choose Compare with parent to retry/);
  assert.equal(panel.querySelector('.comparison-grid'),null);
  assert.ok(find('Compare with parent'));
  assert.ok(!app.nativeCalls.some(call=>call.method==='ui/open-link'));
 }
});

test('the parent reopens an owned live child and inspects its offered native moves',async()=>{
 const report='019a5b30-0000-7000-8000-000000000001',taskId='019a5b30-0000-7000-8000-000000000003';
 const rerun='019a5b30-0000-7000-8000-000000000004';
 const root='run-'+'a'.repeat(32)+':0',head='run-'+'a'.repeat(32)+':1',later='run-'+'b'.repeat(32)+':2';
 const nexusTimeline={point:head,recordedPoint:head,ancestors:[root,head],nexusObservations:[{entity:'first',tick:20,point:head}],document:{frames:[{}]}};
 const liveFamily={active:{children:[{task:taskId,status:'running',tick:48,nativePoint:head,forkPoint:root,forkTick:0},{task:rerun,status:'queued'}]},
  task:{taskId,status:'working',pollIntervalMs:100000,_meta:{'ai.veoveo/sim-live':{uri:'sim://runs/'+taskId+'/observations',lastTick:48,point:head,moves:true,canApply:true}}},
  offers:{point:head,set:'choices',sets:['choices'],moves:[{candidate:{program:'exchange',proposal:{assessment:{status:'applicable'}}}}]},appliedPoint:later};
 const app=fixture('motion',{ownOrigin:false,explicitReport:true,nexusTimeline,nexusReportId:report,nexusOrigin:'https://hub.example',liveFamily});
 await settle();
 const find=text=>app.ids.get('inspection').querySelectorAll('button').find(button=>button.textContent===text);
 await find('Check active runs').onclick();
 assert.match(app.ids.get('inspection').textContent,/Fork · parent tick 0 · Running · tick 48/);
 assert.match(app.ids.get('inspection').textContent,/Active child · Queued/);
 await find('Open live run ↗').onclick();
 assert.equal(app.nativeCalls.at(-1).params.url,'/apps/sim/runs?view=runs&task='+taskId);
 const open=id=>app.sendNotification('ui/notifications/tool-input',{arguments:{view:'runs',task:id}});
 // A new page has no page-scoped Tasks, even for the owner.
 open(taskId);await settle();
 assert.equal(app.nativeCalls.filter(call=>call.method==='tasks/get').length,0);
 assert.equal(app.nativeCalls.filter(call=>call.method==='resources/read').at(-1).params.uri,'sim://runs/'+taskId);
 assert.match(app.ids.get('task-native').textContent,/Observed tick 48/);
 assert.equal(app.ids.get('live-moves').hidden,false);
 await app.ids.get('live-moves').onclick();
 const panel=app.ids.get('live-moves-panel');
 assert.equal(app.moveOffers.at(-1).apply,undefined);
 assert.equal(app.readRequests.filter(call=>call.name==='inspect_moves').length,1);
 assert.equal(app.readRequests.filter(call=>call.name==='apply_move').length,0);
 openControls(app);await app.ids.get('live-moves').onclick();const stale=app.moveOffers.at(-1).apply;assert.equal(typeof stale,'function');
 liveFamily.offers={...liveFamily.offers,point:later};await stale('exchange');
 assert.match(panel.textContent,/Move was refused/);
 const fresh=app.moveOffers.at(-1).apply;await fresh('exchange');assert.match(panel.textContent,/Applied at tick 52/);
 assert.deepEqual(app.readRequests.filter(call=>call.name==='apply_move').map(call=>call.args.point),[head,later]);
 app.ids.get('control-back').onclick();await fresh('exchange');assert.equal(app.readRequests.filter(call=>call.name==='apply_move').length,2);
 assert.ok(!app.calls.includes('run'));
 open(rerun);await settle();
 assert.equal(app.ids.get('task').hidden,true);
 assert.equal(panel.hidden,true);
 assert.equal(app.ids.get('task-detail').textContent,'');
 assert.equal(app.ids.get('error').textContent,'The selected simulation Task is unavailable.');
 app.sendNotification('ui/resource-teardown',{});
});

test('live candidates stay readable without control and the App never sends Apply',async()=>{
 const taskId='019a5b30-0000-7000-8000-000000000003',point='run-'+'a'.repeat(32)+':1';
 const liveFamily={task:{taskId,status:'working',_meta:{'ai.veoveo/sim-live':{uri:'sim://runs/'+taskId+'/observations',lastTick:48,point,moves:true,canApply:false}}},
  offers:{point,set:'choices',sets:['choices'],moves:[{candidate:{program:'exchange',proposal:{assessment:{status:'applicable'}}}}]}};
 const app=fixture('motion',{ownOrigin:false,liveFamily,beforeInitialize:[{method:'ui/notifications/tool-input',params:{arguments:{view:'runs',task:taskId}}}]});
 await settle();
 await app.ids.get('live-moves').onclick();
 assert.equal(app.moveOffers.at(-1).apply,undefined);
 assert.equal(app.moveOffers.at(-1).offers[0].candidate.program,'exchange');
 assert.ok(!app.calls.includes('apply_move'));
 app.sendNotification('ui/resource-teardown',{});
});

test('reopened Tasks save the authorized native run before opening either live viewer',async()=>{
 const run='019a5b30-0000-7000-8000-000000000007',handle='gtr_'+'X'.repeat(43),point='run-'+'a'.repeat(32)+':0';
 const observations='sim://runs/'+run+'/observations';
 const common={ownOrigin:false,appLocation:true,nexusOrigin:'https://hub.example',nexusAppOrigin:'https://sim.apps.example'};
 for(const reopened of [true]){
  const liveFamily={launchIds:[handle],manualPoll:true,statuses:{},tasks:{}};
  const set=(geographic,waiting=false)=>{
   const live={uri:observations,execution:'background',...(waiting?{}:{geographic,moves:true,canApply:true,lastTick:8,point})};
   liveFamily.tasks[handle]={taskId:handle,status:'working',_meta:{'ai.veoveo/sim-live':live}};
   liveFamily.statuses[run]={...live,run,state:waiting?'waiting':'running',observations,
    execution:'browser',executorUri:'https://sim.apps.example/execute/'+run};
  };
  set(undefined,true);
  const withTask={view:'task',task:run,report:'019a5b30-0000-7000-8000-000000000001',point,model:'stale',compareTick:'42'};
  const opts=reopened?{beforeInitialize:[{method:'ui/notifications/tool-input',params:{arguments:withTask}}]}:{};
  const app=fixture('motion',{...common,...opts,liveFamily});
  await settle();
  if(reopened){
   assert.deepEqual(app.openedReports,[]);
   assert.deepEqual(app.nativeCalls.map(call=>call.method),['resources/read']);
  }
  const earth=app.ids.get('earth-live'),bevy=app.ids.get('nexus-live'),moves=app.ids.get('live-moves');
  assert.equal(earth.hidden,true);
  assert.equal(bevy.hidden,false);
  set(false);await app.pollTask();
  assert.equal(earth.hidden,true);
  assert.equal(bevy.hidden,false);
  assert.equal(moves.hidden,false);
  set(true);await app.pollTask();
  assert.equal(earth.hidden,false);
  const method=reopened?'resources/read':'tasks/get';
  const links=()=>app.nativeCalls.filter(call=>call.method==='ui/open-link');
  for(const [control,url] of [[earth,'/apps/earth/globe?run='+run],[bevy,'https://sim.apps.example/live/'+run+'/3d']]){
   const start=app.nativeCalls.length;
   await control.onclick();
   assert.deepEqual(JSON.parse(JSON.stringify(app.nativeCalls.slice(start).map(({method,params})=>[method,params]))),[
    [method,reopened?{uri:'sim://runs/'+run}:{taskId:handle}],
    ['ai.veoveo/app-location',{action:'replace',arguments:{view:'task',task:run,compareTick:''}}],
    ['ui/open-link',{url}],
   ]);
  }
  const action=earth.onclick;
  set(false);
  await action();
  assert.equal(links().length,2);
  assert.equal(earth.hidden,true);
  assert.equal(earth.onclick,null);
  assert.equal(bevy.hidden,false);
  assert.equal(moves.hidden,false);
  assert.ok(!app.calls.includes('apply_move')&&!app.nativeCalls.some(call=>call.method==='tasks/cancel'));
  const ontology=app.ids.get('task-ontology'),ontologyStart=app.nativeCalls.length;
  assert.equal(ontology.hidden,false);
  await ontology.onclick();
  assert.deepEqual(JSON.parse(JSON.stringify(app.nativeCalls.slice(ontologyStart).map(({method,params})=>[method,params]))),[
   ['resources/read',{uri:'sim://runs/'+run}],
   ['ai.veoveo/app-location',{action:'replace',arguments:{view:'task',task:run,compareTick:''}}],
   ['ui/open-link',{url:'/catalog#record='+encodeURIComponent('sim://runs/'+run)}],
  ]);
  app.sendNotification('ui/resource-teardown',{});
 }
});

test('live viewer opening is stopped by an unavailable binding or selection change during replace',async()=>{
 const run='019a5b30-0000-7000-8000-000000000007',report='019a5b30-0000-7000-8000-000000000001';
 const observations='sim://runs/'+run+'/observations',query={view:'task',task:run};
 const status={run,state:'running',observations,geographic:true};
 for(const target of ['earth-live','nexus-live']){
  for(const refusal of [undefined,{...status,observations:observations+'?changed=1'},status]){
   const liveFamily={manualPoll:true,statuses:{[run]:status}};
   const app=fixture('motion',{ownOrigin:false,appLocation:true,holdLocationReplace:true,
    nexusOrigin:'https://hub.example',nexusAppOrigin:'https://sim.apps.example',liveFamily,
    beforeInitialize:[{method:'ui/notifications/tool-input',params:{arguments:query}}]});
   await settle();
   const button=app.ids.get(target);
   assert.equal(button.hidden,false);
   liveFamily.statuses[run]=refusal;
   const opening=button.onclick();
   await settle();
   const replacements=app.nativeCalls.filter(call=>call.method==='ai.veoveo/app-location');
   if(refusal===status){
    assert.equal(replacements.length,1);
    app.sendNotification('ui/notifications/tool-input',{arguments:{view:'runs',report}});
    await settle();
    app.releaseLocationReplace();
    assert.equal(app.ids.get('report-id').value,report);
   }else{
    assert.equal(replacements.length,0);
    assert.equal(button.hidden,true);
    assert.equal(button.onclick,null);
   }
   await opening;
   assert.equal(app.nativeCalls.some(call=>call.method==='ui/open-link'),false);
   assert.ok(!app.calls.includes('run')&&!app.calls.includes('apply_move'));
   app.sendNotification('ui/resource-teardown',{});
  }
 }
});

test('returning to a finished Task reads its report and a later unpointed replay supersedes the Task URL',async()=>{
 const run='019a5b30-0000-7000-8000-000000000007',report='019a5b30-0000-7000-8000-000000000001';
 const recording='019a5b30-0000-7000-8000-000000000009',point='run-'+'a'.repeat(32)+':0';
 const address=new URLSearchParams({view:'task',task:run,report:recording,point,model:'stale'});
 const input=()=>({method:'ui/notifications/tool-input',params:{arguments:Object.fromEntries(address)}});
 const liveFamily={manualPoll:true,statuses:{[run]:{run,state:'completed',report}}};
 const options={ownOrigin:false,appLocation:true,liveFamily,nexusReportId:report,nexusRecording:recording,
  nexusGeographic:true,nexusTimeline:{point,recordedPoint:point,ancestors:[point],nexusObservations:[],document:{frames:[]}}};
 const app=fixture('motion',{...options,beforeInitialize:[input()],historyFailures:1});
 await settle();
 assert.deepEqual(app.openedReports,[report]);
 assert.equal(app.ids.get('task-status').textContent,'Completed');
 assert.equal(app.ids.get('nexus-live').hidden,true);
 assert.equal(app.ids.get('earth-live').hidden,true);
 assert.deepEqual(app.nativeCalls.map(call=>call.method),['resources/read']);
 const inspection=app.ids.get('inspection');
 await inspection.querySelectorAll('button').find(button=>button.textContent==='Replay in Earth').onclick();
 const [read,replace,open]=app.nativeCalls;
 assert.equal(read.params.uri,'sim://runs/'+run);
 assert.equal(replace.method,'ai.veoveo/app-location');
 assert.deepEqual(JSON.parse(JSON.stringify(replace.params)),{action:'replace',arguments:{view:'runs',report,point:'',compareTick:''}});
 assert.equal(open.method,'ui/open-link');
 assert.equal(open.params.url,'/apps/earth/globe?recording='+recording);
 for(const [key,value] of Object.entries(replace.params.arguments))address.set(key,value);
 const reopened=fixture('motion',{...options,beforeInitialize:[input()]});
 await settle();
 assert.deepEqual(reopened.openedReports,[report]);
 assert.equal(reopened.selectedHistories[0].focusStep,0);
 assert.deepEqual(reopened.nativeCalls,[]);
 assert.ok(!app.calls.includes('run')&&!app.calls.includes('apply_move'));
 const malformed=input();
 malformed.params.arguments={...malformed.params.arguments,view:'task',task:[run]};
 reopened.sendNotification(malformed.method,malformed.params);
 await settle();
 assert.deepEqual(reopened.openedReports,[report]);
 assert.deepEqual(reopened.nativeCalls,[]);
});










test('reopening a failed run without current recovery or report access offers no action',async()=>{
 const run='019a5b30-0000-7000-8000-000000000007';
 for(const status of [{run,state:'failed'},undefined]){
  const app=fixture('motion',{ownOrigin:false,liveFamily:{statuses:{[run]:status}},beforeInitialize:[
   {method:'ui/notifications/tool-input',params:{arguments:{view:'runs',task:run}}}
  ]});
  await settle();
  assert.equal(app.ids.get('task-report').hidden,true);
  assert.equal(app.calls.includes('retry_run_retention'),false);
  assert.equal(app.calls.includes('inspect_run'),false);
  app.sendNotification('ui/resource-teardown',{});
 }
});





test('the recovered report action stays usable after a fresh read-only Task reopen',async()=>{
 const run='019a5b30-0000-7000-8000-000000000007',other='019a5b30-0000-7000-8000-000000000008';
 const report='019a5b30-0000-7000-8000-000000000001',point='run-'+'a'.repeat(32)+':0';
 const app=fixture('motion',{ownOrigin:false,nexusReportId:report,nexusOrigin:'https://hub.example',
  nexusTimeline:{point,recordedPoint:point,ancestors:[point],nexusObservations:[],document:{frames:[]}},
  liveFamily:{statuses:{[run]:{run,state:'failed',report}}},beforeInitialize:[
   {method:'ui/notifications/tool-input',params:{arguments:{view:'runs',task:run}}}
  ]});
 await settle();
 const action=app.ids.get('task-report');
 const reportReads=()=>app.readRequests.filter(call=>call.name==='inspect_run'&&call.args.report===report).length;
 assert.equal(action.textContent,'Open retained report');
 assert.equal(action.hidden,false);
 assert.equal(reportReads(),1);
 await action.onclick();
 assert.equal(reportReads(),2);
 assert.equal(app.ids.get('task-status').textContent,'Failed');
 const stale=action.onclick;
 app.sendNotification('ui/notifications/tool-input',{arguments:{view:'runs',task:other}});
 await settle();
 await stale();
 assert.equal(action.hidden,true);
 assert.equal(reportReads(),2);
 assert.equal(app.calls.includes('retry_run_retention'),false);
 app.sendNotification('ui/resource-teardown',{});
});

test('a retained unavailable background run keeps the original parent and closed device reason',async()=>{
 const report='019a5b30-0000-7000-8000-000000000001',parent='019a5b30-0000-7000-8000-000000000002';
 const failedProjection={backend:'nexus',execution:'background',backgroundFailure:'deviceUnavailable',physical:null,outputs:{},parentReport:{artifact:parent}};
 for(const nexusCanRun of [true,false]){
  const app=fixture('motion',{ownOrigin:false,explicitReport:true,nexusReportId:report,failedProjection,nexusCanRun});await settle();
  const panel=app.ids.get('inspection');assert.match(panel.textContent,/no compatible WebGPU device/);
  assert.ok(panel.querySelectorAll('button').some(button=>button.textContent==='Open parent run'));
  assert.equal(panel.querySelectorAll('button').some(button=>button.textContent.startsWith('Run again')),false);
  assert.equal(app.calls.includes('run'),false);app.sendNotification('ui/resource-teardown',{});
 }
});

test('a retained incompatible fork navigates only to the original parent point',async()=>{
 const report='019a5b30-0000-7000-8000-000000000001',parent='019a5b30-0000-7000-8000-000000000002';
 const point='run-'+'a'.repeat(32)+':1';
 const document={backend:'nexus',execution:'browser',forkFailure:'incompatibleContinuation',
  physical:null,outputs:{},parentReport:{artifact:parent},forkOrigin:{point,tick:351}};
 const label='Run again from tick zero';
 const launchArgs=app=>app.readRequests.filter(call=>call.name==='run').map(call=>JSON.parse(JSON.stringify(call.args)));
 for(const placement of ['browser','background']){
  const app=fixture('motion',{ownOrigin:false,explicitReport:true,nexusReportId:report,failedProjection:document,
   nexusOrigin:'https://hub.example',nexusAppOrigin:'https://sim.apps.example',holdLaunch:true,
   liveFamily:{manualPoll:true,launchIds:['gtr_'+'A'.repeat(43)]}});
  await settle();
  const panel=app.ids.get('inspection');
  const button=text=>panel.querySelectorAll('button').find(item=>item.textContent===text);
  assert.match(panel.textContent,/Fork refused/);
  assert.match(panel.textContent,/This fork needs the parent run’s simulator build and GPU profile/);
  assert.match(panel.textContent,/Selected parent boundary · tick 351/);
  const actions=panel.querySelector('.row');
  assert.deepEqual(actions.querySelectorAll('button').map(action=>action.textContent),['Open parent run']);
  assert.equal(app.calls.includes('inspect_timeline'),false);
  assert.deepEqual(launchArgs(app),[]);
  await button('Open parent run').onclick();
  const link=new URL(app.nativeCalls.filter(call=>call.method==='ui/open-link').at(-1).params.url,'https://hub.example');
  assert.equal(link.pathname,'/apps/sim/runs');
  assert.deepEqual(Object.fromEntries(link.searchParams),{view:'runs',report:parent,point});
  assert.equal(button(label),undefined);assert.deepEqual(launchArgs(app),[]);
  app.sendNotification('ui/resource-teardown',{});
 }
});

test('failed fork actions respect run permission and ignore stale or malformed selections',async()=>{
 const report='019a5b30-0000-7000-8000-000000000001',parent='019a5b30-0000-7000-8000-000000000002';
 const other='019a5b30-0000-7000-8000-000000000003',point='run-'+'a'.repeat(32)+':1';
 const document={backend:'nexus',execution:'browser',forkFailure:'incompatibleContinuation',
  physical:null,outputs:{},parentReport:{artifact:parent},forkOrigin:{point,tick:351}};
 const opts={ownOrigin:false,explicitReport:true,nexusReportId:report,failedProjection:document,
  nexusOrigin:'https://hub.example',nexusAppOrigin:'https://sim.apps.example'};
 const button=(app,text)=>app.ids.get('inspection').querySelectorAll('button').find(item=>item.textContent===text);
 const label='Run again from tick zero';
 const valid=fixture('motion',opts);await settle();openControls(valid);
 const stale=controlAction(valid,label).onclick;
 valid.sendNotification('ui/notifications/tool-input',{arguments:{view:'runs',report:other}});await settle();
 assert.equal(valid.openedReports.at(-1),other);
 await stale();
 assert.equal(valid.calls.includes('run'),false);
 valid.sendNotification('ui/resource-teardown',{});

 for(const restrictions of [{nexusCanRun:false},{ownOrigin:true}]){
  const app=fixture('motion',{...opts,...restrictions});await settle();
  assert.ok(button(app,'Open parent run'));
  assert.equal(button(app,label),undefined);
  assert.equal(app.calls.includes('run'),false);
  app.sendNotification('ui/resource-teardown',{});
 }
 for(const artifact of [undefined,report,'invalid',[parent]]){
  const app=fixture('motion',{...opts,failedProjection:{...document,parentReport:{artifact}}});await settle();
  assert.equal(button(app,'Open parent run'),undefined);
  assert.equal(button(app,label),undefined);
  assert.equal(app.calls.includes('run'),false);
  app.sendNotification('ui/resource-teardown',{});
 }
 const fallback=fixture('motion',{...opts,failedProjection:{...document,forkOrigin:{point:'invalid',tick:-1}}});await settle();
 await button(fallback,'Open parent run').onclick();
 const link=new URL(fallback.nativeCalls.filter(call=>call.method==='ui/open-link').at(-1).params.url,'https://hub.example');
 assert.deepEqual(Object.fromEntries(link.searchParams),{view:'runs',report:parent});
 assert.doesNotMatch(fallback.ids.get('inspection').textContent,/Selected parent boundary/);
 assert.equal(button(fallback,label),undefined);
 fallback.sendNotification('ui/resource-teardown',{});
});

test('retained execution remains descriptive and replay available without launch placement',async()=>{
 const report='019a5b30-0000-7000-8000-000000000001',recording='019a5b30-0000-7000-8000-000000000002',point='run-'+'a'.repeat(32)+':0';
 for(const execution of ['background','browser']){
  const app=fixture('motion',{ownOrigin:false,explicitReport:true,nexusReportId:report,nexusRecording:recording,nexusOrigin:'https://hub.example',nexusTimeline:{point,recordedPoint:point,ancestors:[point],nexusObservations:[],document:{frames:[]},execution}});await settle();
  const panel=app.ids.get('inspection'),label=execution==='browser'?'Browser execution · caller-supplied physics measurements':'Background execution';
  assert.ok(panel.querySelectorAll('p').some(line=>line.textContent===label));
  assert.ok(panel.querySelectorAll('button').some(button=>button.textContent==='Replay in 3D'));
  assert.equal(app.calls.includes('run'),false);app.sendNotification('ui/resource-teardown',{});
 }
});

test('Task summaries distinguish a typed Nexus refusal from generic failures',async()=>{
 const run='019a5b30-0000-7000-8000-000000000007',report='019a5b30-0000-7000-8000-000000000008';
 const title='Fork refused',forkFailure='incompatibleContinuation';
 const options={ownOrigin:false,nexusOrigin:'https://hub.example',nexusAppOrigin:'https://sim.apps.example'};
 const beforeInitialize=[{method:'ui/notifications/tool-input',params:{arguments:{view:'runs',task:run}}}];
 for(const [diagnostic,label] of [[forkFailure,title],['unknown','Failed'],[undefined,'Failed']]){
  const status={run,report,state:'failed',execution:'browser',forkFailure:diagnostic};
  const app=fixture('motion',{...options,beforeInitialize,liveFamily:{statuses:{[run]:status}}});
  await settle();
  assert.equal(app.ids.get('task-status').textContent,label);
  assert.equal(app.ids.get('task-report').textContent,'Open retained report');
  assert.equal(app.ids.get('task-report').hidden,false);
  assert.equal(app.calls.includes('run'),false);
  app.sendNotification('ui/resource-teardown',{});
 }
});
test('a current background Task shows slot wait and closed device reason without publication or cancel actions',async()=>{
 const run='019a5b30-0000-7000-8000-000000000007',observations='sim://runs/'+run+'/observations';
 const navigate=[{method:'ui/notifications/tool-input',params:{arguments:{view:'runs',task:run}}}];
 for(const [status,expected] of [
  [{run,state:'running',execution:'background',observations,serverGpu:'busy'},'Waiting for a server GPU slot'],
  [{run,state:'failed',execution:'background',canRetryRetention:true,backgroundFailure:'deviceUnavailable'},'no compatible WebGPU device'],
  [{run,state:'failed',execution:'background',backgroundFailure:'unexpected raw message'},''],
 ]){
  const app=fixture('motion',{ownOrigin:false,nexusOrigin:'https://hub.example',liveFamily:{statuses:{[run]:status}},beforeInitialize:navigate});await settle();
  if(expected)assert.ok(app.ids.get('task-native').textContent.includes(expected));else assert.equal(app.ids.get('task-native').hidden,true);
  assert.equal(app.ids.get('task-report').hidden,true);assert.equal(app.calls.includes('retry_run_retention'),false);
  if(status.canRetryRetention)assert.match(app.ids.get('retention-status').textContent,/Simulation controls/);
  app.sendNotification('ui/resource-teardown',{});
 }
});

test('measured child history opens the exact recorded points while independent origins are pending',async()=>{
 const report='019a5b30-0000-7000-8000-000000000001',parent='019a5b30-0000-7000-8000-000000000002';
 const task='019a5b30-0000-7000-8000-000000000003',parentTask='019a5b30-0000-7000-8000-000000000004';
 const snapshot='019a5b30-0000-7000-8000-000000000005',parentSnapshot='019a5b30-0000-7000-8000-000000000006';
 const root='run-'+'a'.repeat(32)+':0',west='run-'+'a'.repeat(32)+':1',move='run-'+'b'.repeat(32)+':2',east='run-'+'b'.repeat(32)+':3';
 const meaning={label:'Delivery',eventType:'https://veoveo.ai/vocab/Delivery',definition:'sha384:'+'1'.repeat(96),interpretation:'sha384:'+'2'.repeat(96)};
 const source=(task,report,snapshot,letter)=>({task,report,snapshot,reportSha256:letter.repeat(64),snapshotSha256:letter.repeat(64)});
 const event=(originTask,entity,point)=>({originTask,point,eventRef:`runs/${originTask}/observation/${entity}`});
 const sourceChild=source(task,report,snapshot,'1'),sourceParent=source(parentTask,parent,parentSnapshot,'2');
 const nexusTimeline={point:east,recordedPoint:east,ancestors:[root,west,move,east],taskId:task,reportSha256:sourceChild.reportSha256,snapshot,snapshotSha256:sourceChild.snapshotSha256,
  lastTick:550,nexusMeaning:meaning,nexusObservations:[{point:west,tick:309,entity:'rover-west'},{point:east,tick:449,entity:'rover-east'}],nexusMoves:[{point:move,tick:310}],
  document:{frames:[{exchange:{rate:{label:'West delivery'}}},{exchange:{rate:{label:'Spend route permit'}}},{exchange:{rate:{label:'East delivery'}}}]},
  forkOrigin:{point:west,tick:309},parentReport:parent,deferOrigin:true,
  originReply:{meaning,definitionSource:{digest:meaning.definition},historyTask:task,sources:[sourceParent,sourceChild],events:[event(parentTask,'rover-west',west),event(task,'rover-east',east)]}};
 const app=fixture('motion',{ownOrigin:false,explicitReport:true,nexusReportId:report,nexusTimeline});await settle();
 const panel=app.ids.get('inspection'),findPoint=point=>panel.querySelectorAll('.tick-marker').find(button=>button.dataset.point===point);
 assert.equal(app.selectedHistories[0].measuredTimeline,true);
 assert.equal(panel.querySelectorAll('.tick-segment').length,2);assert.equal(panel.querySelectorAll('.tick-marker').length,4);
 assert.match(findPoint(move).attributes['aria-label'],/Spend route permit · tick 310 · native step 2/);
 assert.equal(findPoint(west).attributes.style,`--tick-x:${309/550*100}%`);
 assert.equal(findPoint(east).attributes['aria-pressed'],'true');
 assert.match(panel.textContent,/Checking observation origins/);
 findPoint(west).onclick();assert.equal(app.nativeChoices.at(-1).step,1);assert.equal(findPoint(west).attributes['aria-pressed'],'true');
 assert.match(panel.textContent,/Tick 309 · native step 1/);
 app.releaseOriginReads();await settle();
 assert.equal(findPoint(west).attributes['aria-pressed'],'true');assert.match(findPoint(west).attributes['aria-label'],/inherited/);
 assert.match(panel.textContent,/Inherited observation · exact parent event verified/);
 const graph=panel.querySelectorAll('button').find(button=>button.textContent==='Open observation graph ↗');await graph.onclick();
 assert.equal(app.nativeCalls.at(-1).params.url,'/catalog#record='+encodeURIComponent(`sim://runs/${parentTask}/events/${west}`));
 findPoint(move).onclick();assert.equal(graph.hidden,true);assert.match(panel.textContent,/Native move applied at tick 310/);
 const readArgs=app.readRequests.filter(call=>call.name==='inspect_timeline').map(call=>call.args);
 assert.deepEqual(JSON.parse(JSON.stringify(readArgs)),[{report},{report,point:east,includeEventOrigins:true}]);
 assert.equal(app.calls.includes('run'),false);assert.equal(app.calls.includes('apply_move'),false);
 // A new selection is never painted with late origin evidence from the prior one.
 app.sendNotification('ui/notifications/tool-input',{arguments:{view:'runs',report,point:west}});await settle();
 app.sendNotification('ui/notifications/tool-input',{arguments:{view:'runs',report:parent}});await settle();
 app.releaseOriginReads();await settle();
 assert.doesNotMatch(panel.textContent,/Inherited observation|Spend route permit/);assert.match(panel.textContent,/Timeline did not load/);
 app.sendNotification('ui/resource-teardown',{});
});

test('station observation uses its own tick, has no candidate invitation and no fabricated move',async()=>{
 const report='019a5b30-0000-7000-8000-000000000001',recording='019a5b30-0000-7000-8000-000000000002';
 const root='run-'+'a'.repeat(32)+':0',point='run-'+'a'.repeat(32)+':1';
 const nexusTimeline={point,recordedPoint:point,ancestors:[root,point],lastTick:311,nexusMeaning:{label:'Station inspection'},
  nexusObservations:[{point,tick:310,entity:'inspection-rover'}],nexusMoves:[],document:{frames:[{}]},continuationId:'a'.repeat(64)};
 const app=fixture('motion',{ownOrigin:false,explicitReport:true,nexusReportId:report,nexusRecording:recording,nexusTimeline,nexusOrigin:'https://hub.example',nexusEconomy:{name:'station',candidateSets:[]}});await settle();
 const panel=app.ids.get('inspection');assert.match(panel.querySelector('h1').textContent,/Station inspection/);
 const marker=panel.querySelectorAll('.tick-marker').find(control=>control.dataset.point===point);
 assert.match(marker.attributes['aria-label'],/Station inspection · inspection-rover · tick 310/);
 assert.equal(panel.querySelectorAll('.tick-marker').length,2);
 panel.querySelectorAll('.tick-marker').find(control=>control.dataset.point===root).onclick();
 assert.match(panel.textContent,/Initial semantic state · tick 0/);
 assert.equal(panel.querySelectorAll('button').some(control=>control.textContent==='Inspect candidate moves'),false);
 assert.equal(app.calls.includes('inspect_fork_moves'),false);app.sendNotification('ui/resource-teardown',{});
});

// Native mutations use exactly this explicit entry point. The view switch has no
// effect on the current run, branch or Task.
function openControls(app){
 const mutations=app.readRequests.filter(call=>['run','apply_move','retry_run_retention'].includes(call.name)).length,cancels=app.nativeCalls.filter(call=>call.method==='tasks/cancel').length;
 app.ids.get('view-controls').onclick();
 assert.equal(app.ids.get('control-view').hidden,false);assert.equal(app.ids.get('run-view').hidden,true);assert.equal(app.ids.get('project-view').hidden,true);
 assert.equal(app.readRequests.filter(call=>['run','apply_move','retry_run_retention'].includes(call.name)).length,mutations);assert.equal(app.nativeCalls.filter(call=>call.method==='tasks/cancel').length,cancels);
}
const controlButtons=app=>app.ids.get('retained-controls').querySelectorAll('button');
const controlAction=(app,label)=>controlButtons(app).find(button=>button.textContent===label);

test('actual opaque App retains native RPC pending reason and continues owner cancellation automatically',async()=>{
 const app=fixture('motion',{ownOrigin:false,nexusOrigin:'https://hub.example',cancelPending:1,taskTiming:true});await settle();openControls(app);
 app.ids.get('nexus-url').value='https://team.example/delivery.rhai';
 await app.ids.get('nexus-start').onclick();
 await app.ids.get('cancel').onclick();await settle();
 const cancellations=app.nativeCalls.filter(call=>call.method==='tasks/cancel');
 assert.equal(cancellations.length,2);
 assert.ok(cancellations.every(call=>call.params.taskId==='current-owner-opaque-task'));
 assert.match(app.ids.get('retention-status').textContent,/evidence is retained/);
 assert.equal(app.ids.get('error').textContent,'');
});

test('the hosted URL entry accepts Enter only for an ordinary validated scenario', async () => {
 const app=fixture('motion',{ownOrigin:false,nexusOrigin:'https://hub.example',nexusAppOrigin:'https://sim.apps.example'});
 await settle();openControls(app);
 const field=app.ids.get('nexus-url'),button=app.ids.get('nexus-start');
 app.ids.get('nexus-execution').value='browser';
 let prevented=0;
 const enter=(overrides={})=>field.onkeydown({key:'Enter',preventDefault(){prevented++;},...overrides});
 for(const value of ['', 'file:///tmp/scenario.rhai', 'https://user:example@host.test/demo.rhai',
  'https://host.test/demo.rhai#fragment', 'https://']){
  field.value=value;
  await button.onclick();
  assert.match(app.ids.get('error').textContent,/Enter an HTTP\(S\) scenario URL/);
 }
 field.value='https://host.test/pinned.rhai';
 await enter({key:'Tab'});await enter({repeat:true});await enter({isComposing:true});
 assert.equal(prevented,0);
 assert.equal(app.calls.includes('run'),false);
 await enter();
 assert.equal(prevented,1);
 const launch=app.nativeCalls.find(call=>call.method==='tools/call'&&call.params.name==='run');
 assert.deepEqual(JSON.parse(JSON.stringify(launch.params.arguments)),{scenarioUrl:field.value,execution:'browser'});
});

test('another scenario bookmark leaves a pending launch and its acknowledged Task intact',async()=>{
 const handle='current-owner-opaque-task';
 const app=fixture('motion',{ownOrigin:false,nexusOrigin:'https://hub.example',beforeInitialize:[bookmarkInput(bookmarkUrl)],
  holdLaunch:true,liveFamily:{manualPoll:true,launchIds:[handle]}});
 await settle();openControls(app);
 const launch=app.ids.get('nexus-start').onclick();await settle();
 const other=bookmarkInput('https://team.example/other.rhai');
 app.sendNotification(other.method,other.params);
 assert.equal(app.ids.get('nexus-url').value,bookmarkUrl);
 app.releaseLaunch();await launch;await settle();
 app.sendNotification(other.method,other.params);await settle();
 assert.equal(app.ids.get('nexus-url').value,bookmarkUrl);
 assert.equal(app.ids.get('task').hidden,false);
 assert.equal(bookmarkRun(app).length,1);
});

test('Run again uses only the current report and accepts a fresh explicit URL after refusal',async()=>{
 const point='run-'+'a'.repeat(32)+':0';
 const report='019a5b30-0000-7000-8000-000000000001';
 const nexusTimeline={nexusObservations:[],point,recordedPoint:point,ancestors:[point],document:{frames:[]}};
 const app=fixture('motion',{ownOrigin:false,explicitReport:true,nexusTimeline,nexusReportId:report,
   nexusOrigin:'https://hub.example',refuseFirstRerun:true});
 await settle();openControls(app);
 const panel=app.ids.get('retained-controls');
 const rerun=panel.querySelectorAll('button').find(button=>button.textContent==='Run again');
 assert.ok(rerun);
 await rerun.onclick();
 const launched=()=>app.nativeCalls.filter(call=>call.method==='tools/call'&&call.params.name==='run')
  .map(call=>JSON.parse(JSON.stringify(call.params.arguments)));
 assert.deepEqual(launched(),[{parentReport:report}]);
 assert.equal(app.ids.get('nexus-url').value,'');
 assert.equal(app.ids.get('nexus-rerun-context').hidden,false);
 assert.match(app.ids.get('error').textContent,/fresh scenario URL/);
 const url='https://scenarios.example/expected.rhai';
 app.ids.get('nexus-url').value=url;
 await app.ids.get('nexus-url').onkeydown({key:'Enter',preventDefault(){}});
 await settle();
 assert.deepEqual(launched(),[{parentReport:report},{scenarioUrl:url,parentReport:report}]);
 assert.equal(app.ids.get('nexus-rerun-context').hidden,true);
});

test('Run again with URL binds only the current report and never submits until the URL is entered',async()=>{
 const report='019a5b30-0000-7000-8000-000000000001',other='019a5b30-0000-7000-8000-000000000002';
 const point='run-'+'a'.repeat(32)+':0',url='https://scenarios.example/expected.rhai';
 const nexusTimeline={nexusObservations:[],point,recordedPoint:point,ancestors:[point],document:{frames:[]}};
 const options={ownOrigin:false,explicitReport:true,nexusTimeline,nexusReportId:report,nexusTaskInputReuse:null,
  nexusOrigin:'https://hub.example',nexusAppOrigin:'https://sim.apps.example'};
 for(const placement of ['background','browser']){
  const app=fixture('motion',options);
  await settle();openControls(app);
  const panel=app.ids.get('retained-controls'),input=app.ids.get('nexus-url');
  const action=panel.querySelectorAll('button').find(button=>button.textContent==='Run again with URL').onclick;
  app.ids.get('nexus-execution').value=placement;
  await action();
  assert.equal(input.focused,true);
  assert.equal(input.value,'');
  assert.match(panel.textContent,/original Task inputs are unavailable for reuse/);
  const launched=()=>app.readRequests.filter(call=>call.name==='run').map(call=>JSON.parse(JSON.stringify(call.args)));
  assert.deepEqual(launched(),[]);
  input.value=url;
  await input.onkeydown({key:'Enter',preventDefault(){}});
  await settle();
  const expected={scenarioUrl:url,parentReport:report,...(placement==='browser'?{execution:placement}:{})};
  assert.deepEqual(launched(),[expected]);
  app.sendNotification('ui/resource-teardown',{});
 }
 const app=fixture('motion',options);
 await settle();openControls(app);
 const input=app.ids.get('nexus-url');
 const action=controlButtons(app).find(button=>button.textContent==='Run again with URL').onclick;
 await action();
 input.value=url;
 app.sendNotification('ui/notifications/tool-input',{arguments:{view:'runs',report:other}});
 await settle();
 await action();
 assert.equal(input.value,'');
 assert.equal(app.ids.get('nexus-rerun-context').hidden,true);
 assert.equal(app.calls.includes('run'),false);
 app.sendNotification('ui/resource-teardown',{});
});

test('Fork starts the ordinary Task at a checked native boundary and preserves it on a fresh URL retry',async()=>{
 const report='019a5b30-0000-7000-8000-000000000001',recording='019a5b30-0000-7000-8000-000000000002';
 const root='run-'+'a'.repeat(32)+':0',interior='run-'+'a'.repeat(32)+':1';
 const boundary='run-'+'b'.repeat(32)+':2',head='run-'+'c'.repeat(32)+':3';
 const nexusTimeline={point:head,recordedPoint:head,ancestors:[root,interior,boundary,head],
  continuationId:'ab'.repeat(32),nexusObservations:[
   {entity:'first',tick:299,point:interior},{entity:'second',tick:299,point:boundary},{entity:'last',tick:551,point:head},
  ],document:{frames:[{},{},{}]}};
 const app=fixture('motion',{ownOrigin:false,explicitReport:true,nexusTimeline,nexusReportId:report,
  nexusRecording:recording,nexusOrigin:'https://hub.example',nexusAppOrigin:'https://sim.apps.example',refuseFirstRerun:true});
 await settle();openControls(app);
 const fork=controlButtons(app).find(button=>button.textContent==='Fork at this point');
 assert.equal(fork.hidden,true);
 app.chooseNative(0,{point:interior,step:1});
 assert.equal(fork.hidden,true);
 app.chooseNative(0,{point:boundary,step:2});
 assert.equal(fork.hidden,false);
 const location=app.ids.get('nexus-execution');
 location.value='browser';location.emit('change');
 assert.equal(fork.disabled,true);
 assert.match(app.ids.get('control-warning').textContent,/Choose On the server in background.*Run again/);
 await fork.onclick();
 assert.equal(app.readRequests.some(call=>call.name==='run'),false);
 location.value='background';location.emit('change');
 assert.equal(fork.disabled,false);
 await fork.onclick();
 const launched=()=>app.nativeCalls.filter(call=>call.method==='tools/call'&&call.params.name==='run')
  .map(call=>JSON.parse(JSON.stringify(call.params.arguments)));
 assert.deepEqual(launched(),[{parentReport:report,forkPoint:boundary}]);
 const scenarioUrl='https://scenarios.example/same-source.rhai';
 app.ids.get('nexus-url').value=scenarioUrl;
 await app.ids.get('nexus-start').onclick();
 await settle();
 assert.deepEqual(launched(),[{parentReport:report,forkPoint:boundary},{scenarioUrl,parentReport:report,forkPoint:boundary}]);
});

test('a person can deliberate at a retained point before starting its child with one native move',async()=>{
 const report='019a5b30-0000-7000-8000-000000000001',recording='019a5b30-0000-7000-8000-000000000002';
 const root='run-'+'a'.repeat(32)+':0',head='run-'+'b'.repeat(32)+':1';
 const program='exchange("scan", #{rover: "rover/cart"}, 1)';
 const moveOffers={point:root,set:'warehouse/choices',sets:['warehouse/choices'],
  moves:[{candidate:{program,proposal:{assessment:{status:'applicable'}}}},
   {candidate:{program:'declined',proposal:{assessment:{status:'infeasible'}}}}]};
 const nexusTimeline={point:head,recordedPoint:head,ancestors:[root,head],
  continuationId:'ab'.repeat(32),nexusObservations:[{entity:'cart',tick:551,point:head}],
  document:{frames:[{}]},moveOffers};
 const app=fixture('motion',{ownOrigin:false,explicitReport:true,nexusTimeline,nexusReportId:report,
  nexusRecording:recording,nexusOrigin:'https://hub.example',nexusAppOrigin:'https://sim.apps.example',refuseFirstRerun:true});
 await settle();openControls(app);
 app.ids.get('nexus-execution').value='browser';
 app.ids.get('nexus-execution').emit('change');
 app.chooseNative(0,{point:root,step:0});
 const inspect=controlButtons(app).find(button=>button.textContent==='Choose a move');
 assert.equal(inspect.hidden,false);
 await inspect.onclick();
 const first=app.moveOffers.at(-1);
 assert.equal(first.offers[1].candidate.proposal.assessment.status,'infeasible');
 const launched=()=>app.readRequests.filter(request=>request.name==='run')
  .map(call=>JSON.parse(JSON.stringify(call.args)));
 assert.deepEqual(launched(),[]);
 await first.apply(program);
 await first.apply(program);
 assert.equal(launched().length,2);
 assert.deepEqual(launched()[0],launched()[1],'explicit retry keeps the same command ID');
 assert.deepEqual(launched()[0],{parentReport:report,forkPoint:root,execution:'browser',
  forkMove:{set:moveOffers.set,program,commandId:'4fde0aa1-a93c-4e30-8143-73da433ba923'}});
});

test('Nexus success opens its report while Recent runs waits and keeps a newer selection',async()=>{
 const parent='019a5b30-0000-7000-8000-000000000001',report='019a5b30-0000-7000-8000-000000000002';
 const newer='019a5b30-0000-7000-8000-000000000003',run='019a5b30-0000-7000-8000-000000000007';
 const recording='019a5b30-0000-7000-8000-000000000009',handle='gtr_'+'X'.repeat(43),point='run-'+'a'.repeat(32)+':0';
 const observations='sim://runs/'+run+'/observations';
 for(const reopened of [false,true]){
  const liveFamily={launchIds:[handle],manualPoll:true,statuses:{[run]:{run,state:'running',observations}},
   tasks:{[handle]:{taskId:handle,status:'working',_meta:{'ai.veoveo/sim-live':{uri:observations}}}}};
  const app=fixture('motion',{ownOrigin:false,explicitReport:true,nexusOrigin:'https://hub.example',nexusReportId:parent,
   nexusRecording:recording,nexusGeographic:true,holdListing:true,holdRunRead:true,liveFamily,
   nexusTimeline:{point,recordedPoint:point,ancestors:[point],nexusObservations:[],document:{frames:[]}}});
  const inspection=app.ids.get('inspection');
  const action=label=>label==='Run again'?controlAction(app,label):inspection.querySelectorAll('button').find(item=>item.textContent===label);
  await settle();app.releaseListingReads();await settle();app.releaseRunReads();await settle();openControls(app);
  assert.ok(action('Replay in Earth'));
  if(reopened){
   app.sendNotification('ui/notifications/tool-input',{arguments:{view:'runs',task:run}});
   await settle();
  }else await action('Run again').onclick();
  liveFamily.tasks[handle]={taskId:handle,status:'completed',result:{structuredContent:{metadata:{report}}}};
  liveFamily.statuses[run]={run,state:'completed',report};
  const pending=app.pollTask();
  await settle();
  assert.equal(app.openedReports.at(-1),report);
  assert.equal(inspection.querySelector('h1')?.textContent,'Opening the selected run');
  assert.equal(action('Replay in Earth'),undefined);
  if(reopened){
   app.sendNotification('ui/notifications/tool-input',{arguments:{view:'runs',report:newer}});
   await settle();
   app.releaseRunRead(1);
   await settle();
   app.releaseRunRead(0);
  }else app.releaseRunReads();
  await settle();
  assert.equal(app.ids.get('report-id').value,reopened?newer:report);
  app.releaseListingReads();await pending;
  assert.equal(app.ids.get('report-id').value,reopened?newer:report);
  app.sendNotification('ui/resource-teardown',{});
 }
});

test('returning to the parent can launch a second child while the first keeps running',async()=>{
 const report='019a5b30-0000-7000-8000-000000000001',a='019a5b30-0000-7000-8000-000000000005',b='019a5b30-0000-7000-8000-000000000006';
 const root='run-'+'a'.repeat(32)+':0',head='run-'+'a'.repeat(32)+':1';
 const nexusTimeline={point:head,recordedPoint:head,ancestors:[root,head],continuationId:'ab'.repeat(32),
  nexusObservations:[{entity:'first',tick:20,point:head}],document:{frames:[{}]}};
 const task=(id,tick)=>({taskId:id,status:'working',pollIntervalMs:500,_meta:{'ai.veoveo/sim-live':{uri:'sim://runs/'+id+'/observations',lastTick:tick,point:head}}});
 const liveFamily={launchIds:[a,b],launchDelay:1000,holdTaskReads:true,tasks:{[a]:task(a,48),[b]:task(b,2)}};
 const app=fixture('motion',{ownOrigin:false,explicitReport:true,nexusTimeline,nexusReportId:report,nexusRecording:'019a5b30-0000-7000-8000-000000000002',taskTiming:true,nexusOrigin:'https://hub.example',nexusAppOrigin:'https://sim.apps.example',liveFamily});
 const find=text=>controlButtons(app).find(button=>button.textContent===text);
 await settle();openControls(app);
 app.ids.get('nexus-execution').value='browser';
 await find('Run again').onclick();await settle();
 assert.equal(app.readRequests.find(call=>call.name==='run').args.execution,'browser');
 assert.ok(app.nativeCalls.some(call=>call.method==='tasks/get'&&call.params.taskId===a));
 assert.equal(app.ids.get('task-parent').hidden,false);
 app.ids.get('task-parent').onclick();await settle();openControls(app);
 assert.equal(app.ids.get('task').hidden,true);
 app.ids.get('nexus-execution').value='background';
 app.ids.get('nexus-execution').emit('change');
 app.chooseNative(app.selectedHistories.length-1,{point:head,step:1});
 assert.equal(find('Fork at this point').hidden,false);
 await find('Fork at this point').onclick();await settle();
 assert.deepEqual(app.nativeCalls.filter(call=>call.params.name==='run').map(call=>call.params.arguments.parentReport),[report,report]);
 assert.equal(app.nativeCalls.filter(call=>call.params.name==='run').at(-1).params.arguments.forkPoint,head);
 assert.ok(app.nativeCalls.some(call=>call.method==='tasks/get'&&call.params.taskId===b));
 app.releaseTaskReads();await settle();
 assert.match(app.ids.get('task-native').textContent,/Observed tick 2 ·/);
 assert.ok(!app.nativeCalls.some(call=>call.method==='tasks/cancel'));
 const detail=JSON.parse(app.ids.get('task-detail').textContent);
 assert.equal(detail.taskId,b);
 app.sendNotification('ui/resource-teardown',{});
});

test('a page-created opaque Task handle never becomes a native control ID',async()=>{
 const report='019a5b30-0000-7000-8000-000000000001';
 const taskId='gtr_'+'X'.repeat(43),run='019a5b30-0000-7000-8000-000000000007';
 const wrong='019a5b30-0000-7000-8000-000000000008',point='run-'+'a'.repeat(32)+':0';
 const nexusTimeline={point,recordedPoint:point,ancestors:[point],nexusObservations:[],document:{frames:[]}};
 const snapshot=uri=>({taskId,status:'working',pollIntervalMs:1000,_meta:{'ai.veoveo/sim-live':{uri,lastTick:48,point,moves:true,canApply:true}}});
 const liveFamily={launchIds:[taskId],manualPoll:true,launchDelay:1000,tasks:{[taskId]:snapshot('sim://runs/'+run+'/observations')},
  offers:{point,set:'choices',sets:['choices'],moves:[{candidate:{program:'exchange',proposal:{assessment:{status:'applicable'}}}}]},appliedPoint:point};
 const app=fixture('motion',{ownOrigin:false,explicitReport:true,nexusReportId:report,nexusTimeline,nexusOrigin:'https://hub.example',nexusAppOrigin:'https://sim.apps.example',liveFamily});
 await settle();openControls(app);
 const start=controlButtons(app).find(button=>button.textContent==='Run again');
 await start.onclick();await app.pollTask();
 assert.equal(app.nativeCalls.filter(call=>call.method==='tasks/get').at(-1).params.taskId,taskId);
 assert.match(app.ids.get('task-native').textContent,/tick 48/);
 assert.equal(app.ids.get('nexus-live').hidden,false);
 const observe=app.ids.get('nexus-live').onclick;
 await observe();
 assert.deepEqual(app.nativeCalls.filter(call=>call.method==='ui/open-link').map(call=>call.params.url),
  ['https://sim.apps.example/live/'+run+'/3d']);
 assert.equal(app.nativeCalls.some(call=>call.method==='ai.veoveo/app-location'),false);
 await app.ids.get('live-moves').onclick();
 await app.moveOffers.at(-1).apply('exchange');
 assert.ok(app.readRequests.filter(call=>['inspect_moves','apply_move'].includes(call.name)).every(call=>call.args.run===run));
 for(const bad of ['sim://runs/'+wrong+'/observations','sim://runs/'+run+'/observations?malformed=yes',null]){
  liveFamily.tasks[taskId]=bad?snapshot(bad):{taskId,status:'working',pollIntervalMs:1000};
  await app.pollTask();
  assert.equal(app.ids.get('task-status').textContent,'Working');
  assert.equal(app.ids.get('cancel').hidden,false);
  assert.equal(app.ids.get('live-moves').hidden,true);
  assert.equal(app.ids.get('earth-live').hidden,true);
  assert.equal(app.ids.get('nexus-live').hidden,true);
  await observe();
  assert.equal(app.nativeCalls.filter(call=>call.method==='ui/open-link').length,1);
  assert.equal(app.ids.get('task-native').hidden,true);
 }
 liveFamily.tasks[taskId]=snapshot('sim://runs/'+run+'/observations');
 await app.pollTask();
 assert.equal(app.ids.get('live-moves').hidden,false);
 const before=app.calls.filter(name=>name==='inspect_run').length;
 liveFamily.tasks[taskId]={taskId,status:'completed',result:{structuredContent:{metadata:{report}}}};
 await app.pollTask();
 assert.equal(app.ids.get('task-status').textContent,'Completed');
 assert.equal(app.ids.get('live-moves').hidden,true);
 assert.equal(app.ids.get('cancel').hidden,true);
 assert.equal(app.calls.filter(name=>name==='inspect_run').length,before+1);
 app.sendNotification('ui/resource-teardown',{});
});

test('an authorized retry from a failed Task opens only its freshly readable retained report',async()=>{
 const report='019a5b30-0000-7000-8000-000000000001';
 const run='019a5b30-0000-7000-8000-000000000007',handle='gtr_'+'X'.repeat(43);
 const point='run-'+'a'.repeat(32)+':0';
 const product={resultUri:'artifact://artifacts/'+report,metadata:{report,missionOutcome:'completed'}};
 const liveFamily={launchIds:[handle],manualPoll:true,statuses:{[run]:{run,state:'failed',canRetryRetention:true}},
  tasks:{[handle]:{taskId:handle,status:'failed',error:{data:{taskCode:'simulation_retention_pending',details:{run}}}}},
  retry:({run:target})=>{
   assert.equal(target,run);
   liveFamily.statuses[run]={run,state:'failed',report};
   return {structuredContent:product,content:[]};
  }};
 const app=fixture('motion',{ownOrigin:false,explicitReport:true,nexusReportId:report,nexusOrigin:'https://hub.example',
  nexusTimeline:{point,recordedPoint:point,ancestors:[point],nexusObservations:[],document:{frames:[]}},liveFamily});
 await settle();openControls(app);
 const before=app.calls.filter(name=>name==='inspect_run').length;
 const start=controlButtons(app).find(button=>button.textContent==='Run again');
 await start.onclick();await app.pollTask();
 const action=app.ids.get('task-report');
 assert.equal(action.hidden,false);
 assert.equal(action.textContent,'Retry report publication');
 assert.equal(app.ids.get('task-status').textContent,'Failed');
 assert.equal(app.calls.includes('retry_run_retention'),false);
 assert.equal(app.calls.filter(name=>name==='inspect_run').length,before);
 await action.onclick();
 assert.deepEqual(app.readRequests.filter(call=>call.name==='retry_run_retention').map(call=>call.args.run),[run]);
 assert.equal(action.textContent,'Open retained report');
 assert.equal(app.ids.get('task-status').textContent,'Failed');
 assert.equal(app.calls.filter(name=>name==='inspect_run').length,before+1);
 assert.equal(app.readRequests.filter(call=>call.name==='inspect_run').at(-1).args.report,report);
 assert.equal(app.nativeCalls.filter(call=>call.method==='tasks/get').at(-1).params.taskId,handle);
 app.sendNotification('ui/resource-teardown',{});
});

test('a normal mission failure still opens its report when the run status resource is unavailable',async()=>{
 const report='019a5b30-0000-7000-8000-000000000001';
 const run='019a5b30-0000-7000-8000-000000000007',handle='gtr_'+'X'.repeat(43);
 const point='run-'+'a'.repeat(32)+':0';
 const liveFamily={launchIds:[handle],manualPoll:true,tasks:{[handle]:{
  taskId:handle,status:'working',_meta:{'ai.veoveo/sim-live':{uri:'sim://runs/'+run+'/observations'}}
 }}};
 const app=fixture('motion',{ownOrigin:false,explicitReport:true,nexusReportId:report,nexusOrigin:'https://hub.example',
  nexusTimeline:{point,recordedPoint:point,ancestors:[point],nexusObservations:[],document:{frames:[]}},liveFamily});
 await settle();openControls(app);
 const before=app.calls.filter(name=>name==='inspect_run').length;
 const start=controlButtons(app).find(button=>button.textContent==='Run again');
 await start.onclick();await app.pollTask();
 liveFamily.tasks[handle]={taskId:handle,status:'failed',error:{data:{
  taskCode:'mission_failed',details:{report:'artifact://artifacts/'+report}
 }}};
 await app.pollTask();
 assert.equal(app.ids.get('task-status').textContent,'Failed');
 assert.equal(app.ids.get('task-report').hidden,true);
 assert.equal(app.calls.includes('retry_run_retention'),false);
 assert.equal(app.calls.filter(name=>name==='inspect_run').length,before+1);
 app.sendNotification('ui/resource-teardown',{});
});

test('startup and an immediate Recent runs click share one native list request',async()=>{
 const app=fixture('motion',{ownOrigin:false,bareEntry:true,holdListing:true});await settle();
 assert.equal(app.readRequests.filter(call=>call.name==='list_runs').length,1);
 app.ids.get('view-runs').onclick();await settle();assert.equal(app.readRequests.filter(call=>call.name==='list_runs').length,1);
 app.releaseListingReads();await settle();assert.deepEqual(app.openedReports,['fixture-report']);app.sendNotification('ui/resource-teardown',{});
});
test('a hidden control never submits, an explicit independent launch is single-use while its Task is pending',async()=>{
 const app=fixture('motion',{ownOrigin:false,nexusOrigin:'https://hub.example',holdLaunch:true,liveFamily:{manualPoll:true,launchIds:['gtr_'+'X'.repeat(43)]}});await settle();
 assert.equal(app.ids.get('control-view').hidden,true);const launch=app.ids.get('nexus-start');app.ids.get('nexus-url').value='https://example.test/scenario.rhai';
 await launch.onclick();assert.equal(app.calls.includes('run'),false);
 openControls(app);const sent=launch.onclick();await settle();await launch.onclick();assert.equal(app.readRequests.filter(call=>call.name==='run').length,1);
 app.ids.get('control-back').onclick();assert.equal(app.ids.get('run-view').hidden,false);await launch.onclick();assert.equal(app.readRequests.filter(call=>call.name==='run').length,1);
 app.releaseLaunch();await sent;await settle();assert.equal(app.ids.get('task').hidden,false);assert.equal(app.ids.get('cancel').hidden,true);
 app.sendNotification('ui/resource-teardown',{});
});
test('initial focus is passive; a return from blur does not supersede a pending newer report',async()=>{
 const app=fixture('motion',{ownOrigin:false,holdRunRead:true});await settle();app.releaseRunReads();await settle();
 const before=app.openedReports.length;app.emitWindow('focus');assert.equal(app.openedReports.length,before);
 const other='019a5b30-0000-7000-8000-000000000099';app.sendNotification('ui/notifications/tool-input',{arguments:{view:'runs',report:other}});await settle();
 app.emitWindow('blur');app.emitWindow('focus');assert.deepEqual(app.openedReports.slice(before),[other]);app.releaseRunReads();await settle();assert.equal(app.ids.get('report-id').value,other);app.sendNotification('ui/resource-teardown',{});
});

test('a pinned Project selection opens controls explicitly and leaving clears only the untouched prefill',async()=>{
 const app=fixture('motion',{ownOrigin:false,projectsFixture:true,nexusOrigin:'https://hub.example'});await settle();
 const project=app.ids.get('project-inspection'),choose=()=>project.querySelectorAll('button').find(button=>button.textContent==='Use this pinned scenario with Nexus');
 assert.ok(choose());choose().onclick();const field=app.ids.get('nexus-url');
 assert.match(field.value,/\/files\/@[a-f0-9]{64}\/scenarios\/locomotion\.rhai$/);assert.equal(app.ids.get('control-view').hidden,false);assert.equal(app.ids.get('scenario-entry-controls').open,true);assert.ok(field.focused);assert.equal(app.calls.includes('run'),false);
 app.ids.get('control-back').onclick();assert.equal(field.value,'');assert.equal(app.ids.get('project-view').hidden,false);
 choose().onclick();field.value='https://example.test/edited.rhai';field.emit('input');app.ids.get('control-back').onclick();assert.equal(field.value,'https://example.test/edited.rhai');
 assert.equal(app.calls.includes('run'),false);app.sendNotification('ui/resource-teardown',{});
});


test('trusted iframe pointer focus bounce preserves the actual measured point with no new native reads',async()=>{
 const report='019a5b30-0000-7000-8000-000000000001',opening='run-'+'a'.repeat(32)+':0',west='run-'+'a'.repeat(32)+':1',east='run-'+'a'.repeat(32)+':2';
 const nexusTimeline={point:east,recordedPoint:east,ancestors:[opening,west,east],lastTick:348,nexusObservations:[{point:west,tick:309,entity:'west'},{point:east,tick:348,entity:'east'}],document:{frames:[{},{}]}};
 const app=fixture('motion',{ownOrigin:false,explicitReport:true,nexusReportId:report,nexusTimeline,deferWorkspaceFrames:true});await settle();app.emitWindow('focus');
 const panel=app.ids.get('inspection'),marker=point=>panel.querySelectorAll('.tick-marker').find(control=>control.dataset.point===point);
 const pointer={isTrusted:true,isPrimary:true,pointerId:1};
 const reads=()=>app.readRequests.filter(call=>['inspect_run','inspect_timeline','list_runs'].includes(call.name)).length;
 const baseline=reads(),pressed=marker(west);assert.match(pressed.className,/tick-observation/);assert.ok(!pressed.className.split(' ').includes('observation'));
 // Actual Chrome ordering: window blur, in-frame pointerdown, focus, pointerup, click.
 app.emitWindow('blur');app.flushWorkspaceFrames();app.emitWindow('pointerdown',pointer);app.emitWindow('focus');
 assert.equal(marker(west),pressed);assert.equal(reads(),baseline);
 app.emitWindow('pointerup',pointer);pressed.onclick();app.flushWorkspaceFrames();await settle();
 assert.equal(marker(west),pressed);assert.equal(marker(west).attributes['aria-pressed'],'true');assert.match(panel.textContent,/Tick 309 · native step 1/);assert.equal(reads(),baseline);
 // This one really departs: the blur persists through the render checkpoint.
 app.emitWindow('blur');app.flushWorkspaceFrames();app.flushWorkspaceFrames();app.emitWindow('pointerdown',pointer);app.emitWindow('focus');
 const second=marker(east);assert.equal(reads(),baseline);app.emitWindow('pointerup',pointer);second.onclick();assert.equal(reads(),baseline);
 app.flushWorkspaceFrames();await settle();assert.match(panel.textContent,/Tick 348 · native step 2/);
 assert.equal(reads(),baseline+3);assert.equal(marker(east).attributes['aria-pressed'],'true');app.sendNotification('ui/resource-teardown',{});
});

test('genuine hidden or non-pointer focus return reauthorizes the exact current point and removes denied content',async()=>{
 const report='019a5b30-0000-7000-8000-000000000001',opening='run-'+'a'.repeat(32)+':0',west='run-'+'a'.repeat(32)+':1',head='run-'+'a'.repeat(32)+':2';
 const nexusTimeline={point:head,recordedPoint:head,ancestors:[opening,west,head],lastTick:348,nexusObservations:[{point:west,tick:309,entity:'west'},{point:head,tick:348,entity:'east'}],document:{frames:[{},{}]}};
 const denied=[],app=fixture('motion',{ownOrigin:false,explicitReport:true,nexusReportId:report,nexusTimeline,reportFailureIds:denied,deferWorkspaceFrames:true});await settle();app.emitWindow('focus');
 const panel=app.ids.get('inspection'),find=point=>panel.querySelectorAll('.tick-marker').find(control=>control.dataset.point===point);
 find(west).onclick();const count=app.openedReports.length;
 // Keyboard or programmatic real refocus need not wait for a rendering checkpoint.
 app.emitWindow('blur');app.emitWindow('focus');await settle();app.flushWorkspaceFrames();
 assert.equal(app.openedReports.length,count+1);assert.match(panel.textContent,/Tick 309 · native step 1/);
 denied.push(report);app.setHidden(true);app.setHidden(false);await settle();
 assert.equal(app.openedReports.length,count+2);assert.equal(panel.querySelectorAll('.tick-marker').length,0);assert.match(panel.textContent,/selected run could not be opened/);assert.doesNotMatch(panel.textContent,/west · tick 309|private provider diagnostic/);
 app.emitWindow('focus');await settle();assert.equal(app.openedReports.length,count+2);app.sendNotification('ui/resource-teardown',{});
});

test('a genuine return after activating a newer report does not replace its in-flight selection',async()=>{
 const app=fixture('motion',{ownOrigin:false,holdRunRead:true,deferWorkspaceFrames:true});await settle();app.releaseRunReads();await settle();app.emitWindow('focus');
 const other='019a5b30-0000-7000-8000-000000000099',pointer={isTrusted:true,isPrimary:true,pointerId:1},before=app.openedReports.length;
 app.emitWindow('blur');app.flushWorkspaceFrames();app.flushWorkspaceFrames();app.emitWindow('pointerdown',pointer);app.emitWindow('focus');app.emitWindow('pointerup',pointer);
 app.sendNotification('ui/notifications/tool-input',{arguments:{view:'runs',report:other}});await settle();app.flushWorkspaceFrames();await settle();
 assert.deepEqual(app.openedReports.slice(before),[other]);app.releaseRunReads();await settle();assert.equal(app.ids.get('report-id').value,other);app.sendNotification('ui/resource-teardown',{});
});

test('retained control context keeps the raw independent launch form collapsed until chosen',async()=>{
 const report='019a5b30-0000-7000-8000-000000000001',point='run-'+'a'.repeat(32)+':0';
 const app=fixture('motion',{ownOrigin:false,explicitReport:true,nexusOrigin:'https://hub.example',nexusReportId:report,nexusTimeline:{point,recordedPoint:point,ancestors:[point],nexusObservations:[],document:{frames:[]}},nexusTaskInputReuse:null});await settle();
 openControls(app);assert.equal(app.ids.get('scenario-entry-controls').open,false);assert.equal(app.calls.includes('run'),false);
 await controlAction(app,'Run again with URL').onclick();assert.equal(app.ids.get('scenario-entry-controls').open,true);assert.equal(app.ids.get('nexus-url').focused,true);assert.equal(app.calls.includes('run'),false);app.sendNotification('ui/resource-teardown',{});
});
