/* comparison-model:start */
function comparisonCreatedAt(projection){
 const value=projection?.report?.createdAt;
 if(typeof value!=='string')return 'Publication time unavailable';
 const date=new Date(value);if(!Number.isFinite(date.getTime()))return 'Publication time unavailable';
 return 'Report created '+new Intl.DateTimeFormat(undefined,{year:'numeric',month:'short',day:'numeric',hour:'2-digit',minute:'2-digit',second:'2-digit',timeZoneName:'short'}).format(date);
}

function comparisonMission(projection){
 const mission=projection?.report?.document?.physical?.mission;
 if(!Array.isArray(mission?.trials))return mission;
 const trial=projection.trial||'trial-0000';
 if(!/^trial-000[0-3]$/.test(trial))return null;
 const matches=mission.trials.filter(row=>row.trialId===trial);
 return matches.length===1?matches[0]:null;
}
function comparisonTrialDocument(projection){
 const report=projection?.report?.document;
 if(!Array.isArray(report?.physical?.mission?.trials))return report;
 const trial=comparisonMission(projection);
 if(!trial)return null;
 return {...report,outputs:report.outputs?.trials?.find(row=>row.trialId===trial.trialId)||{},
  physical:{...report.physical,mission:trial,recording:report.physical.recording?.trials?.find(row=>row.trialId===trial.trialId)}};
}
function pairedObservationStep(mission, data, round, team) {
 const source = data?.document?.source?.key;
 const frames = data?.document?.frames;
 if (typeof source !== 'string' || !Array.isArray(frames)) return null;
 const prefix = source + '/rate/';
 let cursor = 0;
 for (const observation of mission?.observations || []) {
  for (const participant of ['red', 'blue']) {
   const expected = observation[participant + 'SemanticRate'];
   if (typeof expected !== 'string') return null;
   while (cursor < frames.length) {
    const key = frames[cursor].exchange?.rate?.key;
    const literal = typeof key === 'string' && key.startsWith(prefix)
     ? key.slice(prefix.length) : null;
    const step = ++cursor;
    if (literal !== expected) continue;
    if (observation.physical?.round === round && participant === team) return step;
    break;
   }
  }
 }
 return null;
}
function firstTrialTag(mission, data) {
 if (!mission?.trialId || !Array.isArray(mission.observations)) return null;
 const candidates = [];
 for (const observation of mission.observations) {
  const round = observation.physical?.round;
  if (!Number.isSafeInteger(round) || round < 0) continue;
  for (const team of ['red', 'blue']) {
   const rate = observation[team + 'SemanticRate'];
   if (rate === `observe/${team}/tag/tagged` || rate === `observe/${team}/tag/missed`) {
    candidates.push({round, team, rate});
   }
  }
 }
 const scored = candidates.find(event => event.rate.endsWith('/tagged'));
 const zero = value => value === 0 || value === '0';
 const scoreless = zero(mission.redScore) && zero(mission.blueScore);
 const event = scored || (scoreless ? candidates.find(event => event.rate.endsWith('/missed')) : null);
 if (!event) return null;
 const step = pairedObservationStep(mission, data, event.round, event.team);
 const point = nativePointId(data?.ancestors?.[step]);
 if (step === null || !point || Number(point.split(':')[1]) !== step) return null;
 return {...event, step, point, label: scored ? 'Review first score' : 'Review first missed tag'};
}
function pairedComparisonCue(rate,observation,cue){
 if(!observation?.physical)return undefined;
 const valid=cue&&cue.sequence===observation.physical.sequence&&cue.round===observation.physical.round;
 for(const team of ['red','blue']){
  const observed=observation[team+'SemanticRate'];
  if(typeof observed!=='string')continue;
  if(rate===observed)return valid&&cue.observedPhysicsStep===observation.physical.endPhysicsStep?cue:null;
  const parts=observed.split('/');
  if(parts.length===4&&parts[0]==='observe'&&parts[1]===team&&rate===`choose/${team}/${parts[2]}`)
   return valid&&cue.startFrame?.observedPhysicsStep===observation.physical.startPhysicsStep?cue.startFrame:null;
 }
 return undefined;
}
function comparisonEvents(projection){
 const document=projection?.history?.document,mission=comparisonMission(projection)||{};
 if(!document)return [];
 const observations=mission.observations||[],cues=projection.media?.cues||[],source=document.source?.key;
 const namespace=[...new Set([projection.history.package?.name,source].filter(value=>typeof value==='string'&&value.length))].join(' / ')||'unknown ontology';
 const events=[],occurrences=new Map(),pairedOccurrences=new Map();let observationIndex=0,previous=projection.media?.initialFrame||null;
 for(let index=0;index<(document.frames||[]).length;index++){
  const qualified=document.frames[index].exchange?.rate?.key;if(typeof qualified!=='string')continue;
  const rate=qualified.replace(source+'/rate/',''),parts=rate.split('/'),observed=observations[observationIndex];
  let cue=null,measuredEvent=false;
  if(mission.trialId){
   const mapped=[];
   for(const observation of observations){
    const interval=cues.find(cue=>cue.sequence===observation.physical?.sequence&&cue.round===observation.physical?.round);
    const candidate=pairedComparisonCue(rate,observation,interval);
    if(candidate!==undefined)mapped.push(candidate);
   }
   const occurrence=pairedOccurrences.get(rate)||0;
   measuredEvent=mapped.length>occurrence;cue=mapped[occurrence]||null;pairedOccurrences.set(rate,occurrence+1);
  }
  const measured=!mission.trialId&&observed&&(observed.semanticRate?observed.semanticRate===rate:
   parts[0]==='observe'&&parts[1]===observed.waypoint&&parts.at(-1)===observed.outcome?.replaceAll('_','-'));
  if(measured){measuredEvent=true;cue=cues.find(value=>value.sequence===observed.sequence)||null;previous=cue;observationIndex++}
  else if(!mission.trialId&&parts[0]==='request'&&parts.slice(1).join('/')===(observed?.waypoint||observed?.action)){measuredEvent=true;cue=previous;}
  const occurrence=(occurrences.get(rate)||0)+1;occurrences.set(rate,occurrence);
  const mapping=cue?(Number.isFinite(cue.videoTimeSeconds)?'recorded':'outside-recording'):projection.semanticOnly?'semantic-only':(!projection.media||measuredEvent)?'unavailable':'semantic-only';
  events.push({id:rate+'#'+occurrence,namespace,rate,occurrence,step:index+1,cue,mapping,
   seekable:!!cue&&Number.isFinite(cue.videoTimeSeconds)&&Number.isFinite(cue.capturedPhysicsStep)});
 }
 return events;
}
function comparisonEventSuffix(event){
 const sides=(event.sides||[event.left,event.right]).filter(Boolean);
 return event.seekable?'':sides.some(side=>side.mapping==='unavailable')?' · frame mapping unavailable':sides.some(side=>side.mapping==='outside-recording')?' · outside retained recording':' · semantic only';
}
function comparisonEventClock(event,reload='Reload comparison'){
 if(!event)return 'Initial semantic state. Inspect the recording with its own media clock.';
 const prefix='Native event '+event.namespace+' · '+event.rate;
 return event.mapping==='unavailable'?prefix+' has no verified frame mapping for this request. Use '+reload+' to check current access.':prefix+' is semantic-only. No recorded frame is associated.';
}
function comparisonRecordingUnavailable(projection){const outputs=comparisonTrialDocument(projection)?.outputs;return !projection.media&&!projection.semanticOnly&&!projection.pointUnavailable&&!!(outputs?.video?.artifact||outputs?.frameTimeMap?.artifact)}
function commonComparisonEvents(left,right){
 const other=new Map(comparisonEvents(right).map(event=>[event.id,event]));
 return comparisonEvents(left).filter(event=>other.has(event.id)).map(event=>({id:event.id,rate:event.rate,occurrence:event.occurrence,
  left:event,right:other.get(event.id),sides:[event,other.get(event.id)],seekable:event.seekable&&other.get(event.id).seekable}));
}
function sharedComparisonEvents(projections){
 const participants=projections.map((projection,index)=>({projection,index})).filter(({projection})=>projection?.history?.document&&projection?.media?.video);
 if(participants.length<2)return [];
 const indexed=participants.map(({projection,index})=>({index,events:new Map(comparisonEvents(projection).map(event=>[event.id,event]))}));
 return [...indexed[0].events.values()].filter(event=>indexed.every(side=>side.events.has(event.id))).map(event=>{
  const sides=projections.map(()=>null);for(const side of indexed)sides[side.index]=side.events.get(event.id);
  return {id:event.id,rate:event.rate,occurrence:event.occurrence,sides,seekable:sides.filter(Boolean).every(side=>side.seekable)};
 });
}
function sharedMediaRange(event,durations){
 if(!event?.seekable||!Array.isArray(event.sides))return null;
 const sides=event.sides.map((side,index)=>side?{cue:side.cue,duration:durations[index]}:null).filter(Boolean);
 if(sides.length<2||sides.some(side=>!Number.isFinite(side.duration)||side.cue.videoTimeSeconds>side.duration))return null;
 return {minimum:Math.max(...sides.map(side=>-side.cue.videoTimeSeconds)),maximum:Math.min(...sides.map(side=>side.duration-side.cue.videoTimeSeconds))};
}
function recordedGridFrame(projection,step){
 const dt=comparisonMission(projection)?.physicsDtNs;
 if(!Number.isSafeInteger(step)||step<0||!Number.isSafeInteger(dt)||dt<=0)return null;
 const frame=projection.media?.frames?.find(frame=>frame[0]>=step);
 return frame?{observedPhysicsStep:step,observedTimeSeconds:step*dt/1e9,capturedPhysicsStep:frame[0],capturedTimeSeconds:frame[0]*dt/1e9,videoTimeSeconds:frame[1]}:null;
}
function recordedGridMaximum(projections){
 const ends=projections.filter(projection=>projection?.media?.video&&projection.media.frames?.length)
  .map(projection=>projection.media.frames.at(-1)[0]).filter(step=>Number.isSafeInteger(step)&&step>=0);
 return ends.length?Math.max(...ends):null;
}
function recordedGridPosition(projection,step){
 if(!projection?.media?.video||!Number.isSafeInteger(step)||step<0)return null;
 const last=projection.media.frames?.at(-1);if(!last)return null;
 const cue=recordedGridFrame(projection,Math.min(step,last[0]));if(!cue)return null;
 const mission=comparisonMission(projection),end=mission?.observations?.at(-1)?.physical?.endPhysicsStep;
 const terminal=['completed','failed','cancelled','interrupted'].includes(mission?.status)&&Number.isSafeInteger(end)&&end>=0;
 return {cue,held:step>last[0],physicalTerminal:terminal&&end===last[0],terminalStep:terminal?end:null};
}
function recordedGridEndLabel(position){
 const cue=position.cue;
 const frame=`${cue.capturedTimeSeconds.toFixed(3)} simulated s · ${cue.videoTimeSeconds.toFixed(3)} media s`;
 return position.physicalTerminal?'Trial ended at '+frame+'. Holding its final verified frame.':
  'Recording ends at '+frame+'. No later frame is retained.';
}
function comparisonClockDrift(event,leftTime,rightTime,leftPeriod,rightPeriod){
 if(!event?.seekable||![leftTime,rightTime,leftPeriod,rightPeriod].every(Number.isFinite)||leftPeriod<=0||rightPeriod<=0)return null;
 const left=leftTime-event.left.cue.videoTimeSeconds,right=rightTime-event.right.cue.videoTimeSeconds;
 return {left,right,difference:Math.abs(left-right),tolerance:Math.max(leftPeriod,rightPeriod)*1.5};
}

function governingSourceKey(projection){
 const mission=projection?.assets?.selection?.governingMission;
 if(!mission?.manifest?.path||!Array.isArray(mission.files)||!mission.files.length)return null;
 const prefix=mission.manifest.path.slice(0,mission.manifest.path.lastIndexOf('/')+1),rows=[];
 for(const file of mission.files){
  if(!file.path?.startsWith(prefix)||!file.sha256||!file.viewUri)return null;
  rows.push([file.path.slice(prefix.length),file.sha256]);
 }
 return JSON.stringify(rows.sort((a,b)=>a[0].localeCompare(b[0])));
}
function comparisonProvenance(left,right){
 const a=left?.report?.document,b=right?.report?.document;if(!a||!b)return [];
 const facts=[],same=(first,second)=>typeof first==='string'&&first.length>0&&first===second;
 const firstTrial=comparisonMission(left),secondTrial=comparisonMission(right);
 if(firstTrial?.trialId&&secondTrial?.trialId&&Number.isSafeInteger(firstTrial.seed)&&Number.isSafeInteger(secondTrial.seed)){
  facts.push(firstTrial.seed===secondTrial.seed?'Same recorded trial seed '+firstTrial.seed:'Different recorded trial seeds');
 }
 if(same(a.inputs?.project?.repository,b.inputs?.project?.repository)&&same(a.inputs?.project?.revision,b.inputs?.project?.revision))facts.push('Same pinned project revision');
 else if(a.inputs?.project&&b.inputs?.project)facts.push('Different project inputs');
 if(same(left.assets?.selection?.robot?.sha256,right.assets?.selection?.robot?.sha256))facts.push('Same selected URDF digest');
 const first=governingSourceKey(left),second=governingSourceKey(right);
 if(first&&second)facts.push(first===second?'Same governing mission source':'Governing mission source differs');
 if(same(a.controller?.sha256,b.controller?.sha256))facts.push('Reports record the same controller digest');
 if(same(a.executables?.runtimeImage,b.executables?.runtimeImage))facts.push('Same pinned runtime image');
 return facts;
}
function pairedMediaRange(event,leftDuration,rightDuration){
 if(!event?.seekable||![leftDuration,rightDuration].every(Number.isFinite))return null;
 const a=event.left.cue.videoTimeSeconds,b=event.right.cue.videoTimeSeconds;
 if(a>leftDuration||b>rightDuration)return null;
 return {minimum:Math.max(-a,-b),maximum:Math.min(leftDuration-a,rightDuration-b)};
}
/* comparison-model:end */

const comparisonSelections=new Set();
let comparisonButton=null;
function updateComparisonButton(){
 if(!comparisonButton)return;
 comparisonButton.disabled=comparisonSelections.size!==2;
 comparisonButton.textContent=`Compare selected runs (${comparisonSelections.size}/2)`;
}
async function openComparison(){
 if(comparisonSelections.size!==2)return;
 comparisonButton.disabled=true;
 try{
  const ids=[...comparisonSelections],leftTrial=listedTrial(rows.get(ids[0])),rightTrial=listedTrial(rows.get(ids[1]));
  const admitted=selected?.report===ids[0]&&assets?.reviewUri&&(assets.trial??null)===(leftTrial??null)?assets:await tool('inspect_assets',{report:ids[0],trial:leftTrial});
  if(!admitted.reviewUri)throw Error('Authenticated comparison is not available for this server.');
  const target=new URL(admitted.reviewUri);target.searchParams.set('compare',ids[1]);
  target.searchParams.delete('point');target.searchParams.delete('comparePoint');
  if(rightTrial)target.searchParams.set('compareTrial',rightTrial);else target.searchParams.delete('compareTrial');
  await request('ui/open-link',{url:target.href});
 }catch(reason){error(reason)}finally{updateComparisonButton()}
}
function compareBoundary(cue){
 if(!cue||cue.videoTimeSeconds===null)return 'This event is outside the retained recording.';
 return `Boundary ${cue.observedTimeSeconds.toFixed(3)} simulated s / step ${cue.observedPhysicsStep}. Captured ${cue.capturedTimeSeconds.toFixed(3)} simulated s / step ${cue.capturedPhysicsStep}. Media ${cue.videoTimeSeconds.toFixed(3)} s.`;
}
function comparisonTrialPicker(projection,index){
 const trials=projection.report.document.physical.mission.trials,panel=node('label','Recorded trial '),picker=node('select');
 picker.setAttribute('aria-label',(index===0?'First':'Second')+' recorded trial');
 const other=index===0?fullReview.comparison:fullReview;
 for(const trial of trials){const option=node('option',`${trial.trialId} · seed ${trial.seed} · ${trial.status}`);option.value=trial.trialId;option.disabled=other?.report?.report===projection.report.report&&comparisonMission(other)?.trialId===trial.trialId;picker.append(option)}
 picker.value=comparisonMission(projection)?.trialId;
 picker.onchange=()=>{
  if(!trials.some(trial=>trial.trialId===picker.value))return;
  const other=index===0?fullReview.comparison:fullReview;
  if(other?.report?.report===projection.report.report&&comparisonMission(other)?.trialId===picker.value)return;
  const url=new URL(location.href);url.searchParams.set(index===0?'trial':'compareTrial',picker.value);
  url.searchParams.delete(index===0?'point':'comparePoint');location.assign(url.href);
 };
 panel.append(picker);return panel;
}
function recordedTrial(value,trial){return /^trial-000[0-3]$/.test(trial||'')&&value?.document?.physical?.mission?.trials?.filter(row=>row.trialId===trial).length===1}
async function trialReviewUrl(value,current){
 if(selected?.report!==value?.report||selectedTrial!==current||!recordedTrial(value,current))return null;
 if(fullReview){
  if(fullReview.report?.report!==value.report)return null;
  const url=new URL('/review/'+encodeURIComponent(value.report),location.href),point=new URL(location.href).searchParams.get('point');
  url.searchParams.set('trial',current);if(point)url.searchParams.set('point',point);
  return url;
 }
 const generation=openGeneration;let admitted;
 try{admitted=assets?.report===value.report&&assets?.trial===current&&assets?.reviewUri?assets:await tool('inspect_assets',{report:value.report,trial:current})}catch(reason){if(generation!==openGeneration||selected?.report!==value.report||selectedTrial!==current)return null;throw reason}
 if(generation!==openGeneration||selected?.report!==value.report||selectedTrial!==current)return null;
 if(admitted.report!==value.report||admitted.trial!==current||!admitted.reviewUri)throw Error('Authenticated trial review is unavailable for this server.');
 return new URL(admitted.reviewUri);
}
async function openTrialComparison(value,current,other){
 if(current===other||!recordedTrial(value,other))return;
 try{
  const url=await trialReviewUrl(value,current);if(!url)return;
  url.searchParams.set('trial',current);url.searchParams.set('compare',value.report);url.searchParams.set('compareTrial',other);
  url.searchParams.delete('point');url.searchParams.delete('comparePoint');await request('ui/open-link',{url:url.href});
 }catch(reason){error(reason)}
}

function renderComparison(){
 const gridReview=Array.isArray(fullReview.trialsGrid),projections=gridReview?fullReview.trialsGrid:[fullReview,fullReview.comparison],root=$('inspection');root.replaceChildren();
 const title=node('h1',gridReview?'Four recorded trials':'Compare simulation runs');root.append(title,node('p',gridReview?'Ended recordings hold their final verified frame. Other independent recordings continue, while aligned players pause together at the first recording end.':'Each recording keeps its own clock. Select a shared native event to align recorded frames.','muted'));
 const toolbar=node('div',undefined,'comparison-toolbar'),play=node('button','Play available recordings','primary'),pause=node('button',gridReview?'Pause all':'Pause both');
 const label=node('label','Align to native event '),events=node('select');events.setAttribute('aria-label','Shared native semantic event');
 const independent=node('option','Independent clocks');independent.value='';events.append(independent);
 const shared=gridReview?sharedComparisonEvents(projections):commonComparisonEvents(...projections);
 for(const event of shared){const option=node('option',(event.sides||[event.left,event.right]).filter(Boolean).map(side=>side.namespace).join(' ↔ ')+' · '+event.rate+(event.occurrence>1?' · occurrence '+event.occurrence:'')+comparisonEventSuffix(event));option.value=event.id;events.append(option)}
 label.append(events);toolbar.append(play,pause,label);root.append(toolbar);
 const joint=node('label','Media seconds after selected event '),slider=node('input');slider.type='range';slider.step='0.01';slider.disabled=true;slider.min='0';slider.max='0';slider.value='0';slider.setAttribute('aria-label','Seek both recordings relative to selected event');
 const elapsed=node('output','0.00 s');joint.append(slider,elapsed);root.append(joint);
 const status=node('p',shared.length?'Choose a shared event, or use either player independently.':'No shared recorded semantic event is available. Use each recording’s own controls.','comparison-status');root.append(status);
 const facts=gridReview?['The native snapshot contains all four histories. Each recording requires its own current read access.']:comparisonProvenance(...projections);
 const grid=node('div',undefined,gridReview?'comparison-grid trial-grid':'comparison-grid'),panes=[],state={alignment:null,updating:false,driftSince:null};root.append(grid);
 const pauseAll=()=>panes.forEach(pane=>{if(pane.video&&!pane.video.paused){pane.programmaticPause=true;pane.video.pause()}});
 const playable=pane=>pane.video&&!pane.mediaFailed&&!pane.video.error&&!pane.holdingFinalFrame&&!pane.video.ended;
 function updatePlaybackControls(){
  const required=panes.filter(pane=>state.alignment?.sides[pane.index]);
  play.disabled=required.length?!required.every(playable):!panes.some(playable);
  if(required.some(pane=>pane.mediaFailed||pane.video?.error))slider.disabled=true;
  pause.disabled=!panes.some(pane=>pane.video);
 }
 function recordingFailed(pane){
  const coupled=!!state.alignment?.sides[pane.index];
  pane.mediaFailed=true;pane.retrying=false;pane.holdingFinalFrame=false;clearTimeout(pane.stallTimer);
  if(coupled){pauseAll();clearAlignment();status.textContent='A required recording could not play. Aligned playback was paused. Retry that recording and align again, or use independent controls.'}
  else{if(pane.video&&!pane.video.paused){pane.programmaticPause=true;pane.video.pause()}status.textContent=state.alignment?'A recording outside the alignment could not play. Aligned recordings can continue.':'A recording could not play. Other independent recordings can continue.'}
  pane.clock.textContent='Recording unavailable. Current report and member access are checked on every media request.';
  pane.retry.hidden=false;pane.retry.disabled=false;updatePlaybackControls();
 }
 function clearAlignment(){state.alignment=null;state.driftSince=null;events.value='';slider.disabled=true;status.textContent='Independent clocks. Each player and native history can be inspected separately.';updatePlaybackControls()}
 function refreshRange(){
  const range=sharedMediaRange(state.alignment,panes.map(pane=>pane.video?.duration));
  slider.disabled=!range;if(range){slider.min=String(range.minimum);slider.max=String(range.maximum);slider.value='0';elapsed.textContent='0.00 s'}
 }
 function seek(pane,cue){
  if(!pane.video||pane.mediaFailed||!cue||cue.videoTimeSeconds===null)return;
  pane.holdingFinalFrame=false;
  const apply=()=>{pane.programmaticSeek=cue.videoTimeSeconds;pane.video.currentTime=cue.videoTimeSeconds};
  if(pane.video.readyState>=1)apply();else pane.video.addEventListener('loadedmetadata',apply,{once:true});
  pane.clock.textContent=compareBoundary(cue);
 }
 function frameHistory(pane,cue){
  const event=comparisonEvents(pane.projection).filter(event=>event.seekable&&event.cue.capturedPhysicsStep<=cue.capturedPhysicsStep).at(-1),step=event?.step??0;
  if(pane.historyMounted)window.SimNativeHistory.choose(pane.history,step);else pane.pendingStep=step;
 }
 function chosen(pane,event){
  pane.holdingFinalFrame=false;
  const native=comparisonEvents(pane.projection).find(item=>item.step===event.step);
  if(state.alignment&&native?.id!==state.alignment.id)clearAlignment();
  if(native?.cue){if(native.seekable)seek(pane,native.cue);else pane.clock.textContent=compareBoundary(native.cue);}
  else pane.clock.textContent=comparisonEventClock(native,gridReview?'Reload trials':'Reload comparison');
  pane.lastPoint=event.point;const url=new URL(location.href);url.searchParams.set(gridReview?'point':pane.index===0?'point':'comparePoint',event.point);if(gridReview)url.searchParams.set('trial',comparisonMission(pane.projection).trialId);window.history.replaceState(null,'',url);
 }
 for(const [index,projection]of projections.entries()){
  const pane={projection,index,video:null,clock:null,history:null,mediaFailed:false,retrying:false,retry:null,holdingFinalFrame:false,programmaticSeek:null,programmaticPause:false,stallTimer:null};panes.push(pane);
  const section=node('section',undefined,'comparison-pane');grid.append(section);
  if(projection?.unavailable||!projection?.report){section.append(node('h2','Run unavailable'),node('p','This report is unavailable or not readable by the current caller.','muted'));continue}
  const report=projection.report,r=report.document,m=comparisonMission(projection),selection=projection.assets?.selection;
  const header=node('div',undefined,'comparison-run-header'),heading=node('div');
  heading.append(node('div',gridReview?m?.trialId||'Recorded trial':index===0?'First run':'Second run','eyebrow'),node('h2',runTitle(report,selection)));
  const published=node('time',comparisonCreatedAt(projection),'comparison-published');
  if(typeof report.createdAt==='string'&&Number.isFinite(new Date(report.createdAt).getTime()))published.dateTime=report.createdAt;
  heading.append(published);if(selection?.projectName)heading.append(node('div',selection.projectName,'comparison-source-name'));header.append(heading,link('Open this run ↗','/apps/sim/runs?report='+encodeURIComponent(report.report)+(projection.trial?'&trial='+encodeURIComponent(projection.trial):'')));section.append(header);
  if(m?.trialId){if(!gridReview)section.append(comparisonTrialPicker(projection,index));section.append(node('p',`${m.trialId} · seed ${m.seed} · Red score ${m.redScore} · Blue score ${m.blueScore}`,'comparison-source-name'))}
  const firstTag = projection.semanticOnly || projection.pointUnavailable
   ? null : firstTrialTag(m, projection.history);
  if (firstTag) {
   const reviewTag = node('button', firstTag.label, 'link');
   reviewTag.onclick = () => {
    if (pane.historyMounted) {
     window.SimNativeHistory.choose(pane.history, firstTag.step);
    } else {
     pane.pendingStep = firstTag.step;
     chosen(pane, firstTag);
    }
   };
   section.append(reviewTag);
  }
  const identity=node('div',undefined,'comparison-identity');
  if(selection?.thumbnailDataUri){const thumbnail=node('img');thumbnail.src=selection.thumbnailDataUri;thumbnail.alt=selection.robot.name+' static source-model preview';identity.append(thumbnail)}
  if(m?.trialId){for(const team of ['red','blue']){const participant=node('div');participant.append(node('span',human(team)+': '+(projection.assets?.participants?.[team]?.robot?.name||r.selection?.participants?.[team]?.name||'Selected model not verified')));const walking=relatedRun(team,projection.assets?.relatedRuns||{});if(walking)participant.append(walking);identity.append(participant)}}else identity.append(node('span',selection?.robot?.name||'Selected robot not verified'));
  if(selection?.scene)identity.append(link(selection.scene.name+' environment ↗',selection.scene.viewUri));section.append(identity);

  pane.clock=node('p','Independent media clock.','comparison-clock');
  const reloadLabel=gridReview?'Reload trials':'Reload comparison';
  if(comparisonRecordingUnavailable(projection))pane.clock.textContent='Playback or frame mapping is unavailable for this request. Use '+reloadLabel+' to check current access.';
  if(projection.media?.video){
   const video=node('video');video.controls=true;video.preload='metadata';video.src=projection.media.video;video.setAttribute('aria-label',gridReview?m.trialId+' recording':(index===0?'First':'Second')+' run recording');section.append(video);pane.video=video;
   const retry=node('button','Retry recording');retry.hidden=true;retry.setAttribute('aria-label','Retry '+(gridReview?m.trialId:index===0?'first run':'second run')+' recording');section.append(retry);pane.retry=retry;
   retry.onclick=()=>{
    if(state.alignment?.sides[index]){pauseAll();clearAlignment()}
    pane.retrying=true;retry.disabled=true;pane.clock.textContent='Reloading the same recording. Playback stays paused until you choose Play.';
    try{video.load()}catch{recordingFailed(pane)}
   };
   video.addEventListener('loadedmetadata',()=>{if(pane.retrying){pane.retrying=false;pane.mediaFailed=false;retry.hidden=true;retry.disabled=false;pane.clock.textContent='Recording reloaded. Use play to continue.'}refreshRange();updatePlaybackControls()});
   video.addEventListener('seeking',()=>{if(state.alignment?.sides[index]&&(pane.programmaticSeek===null||Math.abs(video.currentTime-pane.programmaticSeek)>.002))clearAlignment();const last=projection.media?.frames?.at(-1);if(gridReview&&pane.holdingFinalFrame&&last&&video.currentTime<last[1]){pane.holdingFinalFrame=false;pane.clock.textContent='Independent media clock.'}updatePlaybackControls()});
   video.addEventListener('seeked',()=>{pane.programmaticSeek=null});
   video.addEventListener('ratechange',()=>{if(state.alignment?.sides[index])clearAlignment()});
   video.addEventListener('pause',()=>{if(pane.programmaticPause){pane.programmaticPause=false;return}if(state.alignment?.sides[index]&&!video.ended)clearAlignment()});
   const stalled=()=>{clearTimeout(pane.stallTimer);if(state.alignment?.sides[index])pane.stallTimer=setTimeout(()=>{if(state.alignment?.sides[index]&&video.readyState<3){pauseAll();status.textContent='A recording stalled. The aligned players were paused. Align again or continue with independent controls.'}},1500)};
   video.addEventListener('waiting',stalled);video.addEventListener('stalled',stalled);video.addEventListener('playing',()=>clearTimeout(pane.stallTimer));
   video.addEventListener('error',()=>recordingFailed(pane));
   video.addEventListener('ended',()=>{if(gridReview){const last=projection.media?.frames?.at(-1),position=last?recordedGridPosition(projection,last[0]+1):null;if(position){seek(pane,position.cue);frameHistory(pane,position.cue);pane.holdingFinalFrame=true;pane.clock.textContent=recordedGridEndLabel(position)}}if(state.alignment?.sides[index]){pauseAll();status.textContent='One recording ended. Use the individual controls to review any remaining footage.'}updatePlaybackControls()});
   video.addEventListener('timeupdate',()=>{if(state.alignment&&!state.updating){const reference=state.alignment.sides.findIndex(Boolean);if(index!==reference)return;const relative=video.currentTime-state.alignment.sides[index].cue.videoTimeSeconds;slider.value=String(relative);elapsed.textContent=relative.toFixed(2)+' s'}});
  }else{if(projection.pointUnavailable)section.append(node('p','The requested native point could not be opened. No recording frame was selected. Other trial evidence remains available.','source-note'));else if(projection.semanticOnly)section.append(node('p','This native branch has no matching retained recording. Its semantic history remains inspectable.','source-note'));const visual=sceneContext(m,selection);section.append(visual)}
  section.append(pane.clock,node('span',m?.status||'interrupted','outcome '+(m?.status||'interrupted')),node('p',describeRun(m,m?.trialId?{...selection,participants:r.selection?.participants}:selection),'comparison-narrative'));
  if(!gridReview)section.append(sourceContext(selection,m?.trialId?'Vector environment seed':'Seed'));
  const evidence=comparisonRecordingUnavailable(projection)?{text:projection.assets?.video?'The recording was retained, but playback or frame mapping is unavailable for this request. Use '+reloadLabel+' to check current access.':'The retained recording is not currently readable in this review. Use '+reloadLabel+' to check current access.',warning:true}:recordingEvidence(comparisonTrialDocument(projection)||r,projection.assets);section.append(node('p',evidence.text,'recording-status'+(evidence.warning?' warning':'')));
  const history=node('div');pane.history=history;pane.pendingStep=null;pane.historyMounted=false;
  const mountHistory=()=>{
   if(pane.historyMounted)return;pane.historyMounted=true;
   if(projection.history){
    const evidence={...projection.history,focusStep:pane.pendingStep??projection.focusNativeStep??0};
    window.SimNativeHistory.show(history,evidence,point=>{
     const url=new URL(location.href);url.searchParams.set(gridReview?'point':index===0?'point':'comparePoint',point);if(gridReview)url.searchParams.set('trial',m.trialId);location.assign(url.href);
    },event=>chosen(pane,event));
   }else{const retry=node('button','Reload history','history-retry');retry.onclick=()=>location.reload();history.append(node('p','The native history did not load for this request. This recording keeps an independent clock.','muted'),retry)}
  };
  if(gridReview){
   const disclosure=node('details');disclosure.append(node('summary','Native decisions and observations'),history);disclosure.ontoggle=()=>{if(disclosure.open)mountHistory()};section.append(disclosure);
  }else{section.append(node('h3','Decisions and observations'),history);mountHistory()}
  if(gridReview&&Number.isSafeInteger(projection.focusNativeStep)&&projection.focusNativeStep>0){
   pane.pendingStep=projection.focusNativeStep;
   const event=comparisonEvents(projection).find(event=>event.step===projection.focusNativeStep);
   if(event?.cue)seek(pane,event.cue);
   pane.lastPoint=projection.history?.ancestors?.[projection.focusNativeStep];
  }
  const details=node('details',undefined,'technical');details.append(node('summary','Inputs and retained evidence'),detail('Verified selected assets',selection),detail('Original retained report',r));if(gridReview)details.append(sourceContext(selection,'Vector environment seed'));section.append(details);
 }
 if(facts.length)root.append(node('p',facts.join(' · '),'source-note'));
 if(gridReview){
  const label=node('label','Shared simulation clock '),clock=node('input'),readout=node('output','0.000 simulated s');clock.type='range';clock.step='1';clock.min='0';clock.value='0';clock.setAttribute('aria-label','Recorded batch physics step');
  const maximum=recordedGridMaximum(projections);
  clock.max=String(maximum??0);clock.disabled=maximum===null;
  clock.oninput=()=>{
   pauseAll();clearAlignment();const step=Number(clock.value);let observed=null;
   for(const pane of panes){
    const position=recordedGridPosition(pane.projection,step),cue=position?.cue;
    if(!cue||!pane.video){pane.holdingFinalFrame=false;pane.clock.textContent='No readable recorded frame is available at this simulation step.';continue}
    if(pane.mediaFailed){frameHistory(pane,cue);continue}
    if(!observed||cue.observedPhysicsStep>observed.observedPhysicsStep)observed=cue;seek(pane,cue);
    if(position.held){pane.holdingFinalFrame=true;pane.clock.textContent=recordedGridEndLabel(position);}
    frameHistory(pane,cue);
   }
   updatePlaybackControls();
   readout.textContent=observed?`${observed.observedTimeSeconds.toFixed(3)} simulated s · requested step ${step}`:'Frame unavailable';
   status.textContent='Players were positioned using their retained frame maps. Playback clocks remain independent until a native event is aligned.';
  };
  label.append(clock,readout);root.append(label);
 }
 updatePlaybackControls();
 play.onclick=()=>{
  const required=panes.filter(pane=>state.alignment?.sides[pane.index]);
  if(required.length&&!required.every(playable)){status.textContent='A required recording is not ready. Retry it or choose independent clocks.';return Promise.resolve()}
  return Promise.all(panes.filter(pane=>playable(pane)&&(!state.alignment||state.alignment.sides[pane.index])).map(async pane=>{
   try{await pane.video.play()}catch(error){if(error?.name==='AbortError'&&pane.video.paused&&!pane.video.error)return;recordingFailed(pane)}
  }));
 };
 pause.onclick=pauseAll;
 events.onchange=()=>{
  pauseAll();const selected=shared.find(event=>event.id===events.value);
  if(!selected){clearAlignment();return}
  state.alignment=selected.seekable?selected:null;
  for(const pane of panes){const event=selected.sides[pane.index];if(!event)continue;if(selected.seekable)seek(pane,event.cue);if(pane.historyMounted)window.SimNativeHistory.choose(pane.history,event.step);else pane.pendingStep=event.step}
  refreshRange();updatePlaybackControls();status.textContent=selected.seekable?'Aligned to '+selected.rate+'. Relative controls use media seconds; captured simulation steps are listed for each run.':'Selected '+selected.rate+' in both native histories. No verified frame mapping is available for both sides; playback clocks remain independent.';
 };
 slider.oninput=()=>{
  if(!state.alignment)return;const relative=Number(slider.value);state.updating=true;
  for(const pane of panes){const side=state.alignment.sides[pane.index];if(!side)continue;const anchor=side.cue.videoTimeSeconds;if(pane.video&&!pane.mediaFailed){if(pane.holdingFinalFrame){pane.holdingFinalFrame=false;pane.clock.textContent=compareBoundary(side.cue)}pane.programmaticSeek=anchor+relative;pane.video.currentTime=anchor+relative}}
  elapsed.textContent=relative.toFixed(2)+' s';state.updating=false;updatePlaybackControls();
 };
 const driftMonitor=setInterval(()=>{
  if(!state.alignment||panes.some(pane=>state.alignment.sides[pane.index]&&(!pane.video||pane.video.paused||pane.video.seeking))){state.driftSince=null;return}
  const indices=state.alignment.sides.map((side,index)=>side?index:null).filter(index=>index!==null),reference=indices[0];
  let excessive=null;
  for(const index of indices.slice(1)){
   const event={seekable:true,left:state.alignment.sides[reference],right:state.alignment.sides[index]};
   const drift=comparisonClockDrift(event,panes[reference].video.currentTime,panes[index].video.currentTime,projections[reference].media?.framePeriodSeconds,projections[index].media?.framePeriodSeconds);
   if(drift&&drift.difference>drift.tolerance){excessive=drift;break}
  }
  if(excessive){state.driftSince??=performance.now();if(performance.now()-state.driftSince>500){pauseAll();status.textContent=`Playback drift exceeded the retained frame tolerance (${excessive.tolerance.toFixed(3)} media s). The aligned players were paused. Align again before synchronized playback.`;state.driftSince=null}}else state.driftSince=null;
 },200);
 addEventListener('pagehide',()=>{clearInterval(driftMonitor);pauseAll();for(const pane of panes){clearTimeout(pane.stallTimer);if(pane.history)window.SimNativeHistory.close(pane.history)}},{once:true});
}
