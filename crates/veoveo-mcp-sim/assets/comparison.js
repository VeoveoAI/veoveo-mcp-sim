/* comparison-model:start */
function comparisonCreatedAt(projection){
 const value=projection?.report?.createdAt;
 if(typeof value!=='string')return 'Publication time unavailable';
 const date=new Date(value);if(!Number.isFinite(date.getTime()))return 'Publication time unavailable';
 return 'Report created '+new Intl.DateTimeFormat(undefined,{year:'numeric',month:'short',day:'numeric',hour:'2-digit',minute:'2-digit',second:'2-digit',timeZoneName:'short'}).format(date);
}

function comparisonEvents(projection){
 const document=projection?.history?.document,mission=projection?.report?.document?.physical?.mission||{};
 if(!document)return [];
 const observations=mission.observations||[],cues=projection.media?.cues||[],source=document.source?.key;
 const namespace=[...new Set([projection.history.package?.name,source].filter(value=>typeof value==='string'&&value.length))].join(' / ')||'unknown ontology';
 const events=[],occurrences=new Map();let observationIndex=0,previous=projection.media?.initialFrame||null;
 for(let index=0;index<(document.frames||[]).length;index++){
  const qualified=document.frames[index].exchange?.rate?.key;if(typeof qualified!=='string')continue;
  const rate=qualified.replace(source+'/rate/',''),parts=rate.split('/'),observed=observations[observationIndex];
  let cue=null;
  const measured=observed&&(observed.semanticRate?observed.semanticRate===rate:
   parts[0]==='observe'&&parts[1]===observed.waypoint&&parts.at(-1)===observed.outcome?.replaceAll('_','-'));
  if(measured){cue=cues.find(value=>value.sequence===observed.sequence)||null;previous=cue;observationIndex++}
  else if(parts[0]==='request'&&parts.slice(1).join('/')===(observed?.waypoint||observed?.action))cue=previous;
  const occurrence=(occurrences.get(rate)||0)+1;occurrences.set(rate,occurrence);
  events.push({id:rate+'#'+occurrence,namespace,rate,occurrence,step:index+1,cue,
   seekable:!!cue&&Number.isFinite(cue.videoTimeSeconds)&&Number.isFinite(cue.capturedPhysicsStep)});
 }
 return events;
}
function commonComparisonEvents(left,right){
 const other=new Map(comparisonEvents(right).map(event=>[event.id,event]));
 return comparisonEvents(left).filter(event=>other.has(event.id)).map(event=>({id:event.id,rate:event.rate,occurrence:event.occurrence,
  left:event,right:other.get(event.id),seekable:event.seekable&&other.get(event.id).seekable}));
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
  const ids=[...comparisonSelections];
  const admitted=selected?.report===ids[0]&&assets?.reviewUri?assets:await tool('inspect_assets',{report:ids[0]});
  if(!admitted.reviewUri)throw Error('Authenticated comparison is not available for this server.');
  const target=new URL(admitted.reviewUri);target.searchParams.set('compare',ids[1]);
  await request('ui/open-link',{url:target.href});
 }catch(reason){error(reason)}finally{updateComparisonButton()}
}
function compareBoundary(cue){
 if(!cue||cue.videoTimeSeconds===null)return 'This event is outside the retained recording.';
 return `Boundary ${cue.observedTimeSeconds.toFixed(3)} simulated s / step ${cue.observedPhysicsStep}. Captured ${cue.capturedTimeSeconds.toFixed(3)} simulated s / step ${cue.capturedPhysicsStep}. Media ${cue.videoTimeSeconds.toFixed(3)} s.`;
}
function renderComparison(){
 const projections=[fullReview,fullReview.comparison],root=$('inspection');root.replaceChildren();
 const title=node('h1','Compare simulation runs');root.append(title,node('p','Each recording keeps its own clock. Select a shared native event to align recorded frames.','muted'));
 const toolbar=node('div',undefined,'comparison-toolbar'),play=node('button','Play available recordings','primary'),pause=node('button','Pause both');
 const label=node('label','Align to native event '),events=node('select');events.setAttribute('aria-label','Shared native semantic event');
 const independent=node('option','Independent clocks');independent.value='';events.append(independent);
 const shared=commonComparisonEvents(...projections);
 for(const event of shared){const option=node('option',event.left.namespace+' ↔ '+event.right.namespace+' · '+event.rate+(event.occurrence>1?' · occurrence '+event.occurrence:'')+(event.seekable?'':' · semantic only'));option.value=event.id;events.append(option)}
 label.append(events);toolbar.append(play,pause,label);root.append(toolbar);
 const joint=node('label','Media seconds after selected event '),slider=node('input');slider.type='range';slider.step='0.01';slider.disabled=true;slider.min='0';slider.max='0';slider.value='0';slider.setAttribute('aria-label','Seek both recordings relative to selected event');
 const elapsed=node('output','0.00 s');joint.append(slider,elapsed);root.append(joint);
 const status=node('p',shared.length?'Choose a shared event, or use either player independently.':'No shared recorded semantic event is available. Use each recording’s own controls.','comparison-status');root.append(status);
 const facts=comparisonProvenance(...projections);
 const grid=node('div',undefined,'comparison-grid'),panes=[],state={alignment:null,updating:false,driftSince:null};root.append(grid);
 const pauseAll=()=>panes.forEach(pane=>{if(pane.video&&!pane.video.paused){pane.programmaticPause=true;pane.video.pause()}});
 function clearAlignment(){state.alignment=null;state.driftSince=null;events.value='';slider.disabled=true;status.textContent='Independent clocks. Each player and native history can be inspected separately.'}
 function refreshRange(){
  const range=pairedMediaRange(state.alignment,panes[0]?.video?.duration,panes[1]?.video?.duration);
  slider.disabled=!range;if(range){slider.min=String(range.minimum);slider.max=String(range.maximum);slider.value='0';elapsed.textContent='0.00 s'}
 }
 function seek(pane,cue){
  if(!pane.video||!cue||cue.videoTimeSeconds===null)return;
  const apply=()=>{pane.programmaticSeek=cue.videoTimeSeconds;pane.video.currentTime=cue.videoTimeSeconds};
  if(pane.video.readyState>=1)apply();else pane.video.addEventListener('loadedmetadata',apply,{once:true});
  pane.clock.textContent=compareBoundary(cue);
 }
 function chosen(pane,event){
  const native=comparisonEvents(pane.projection).find(item=>item.step===event.step);
  if(state.alignment&&native?.id!==state.alignment.id)clearAlignment();
  if(native?.cue)seek(pane,native.cue);
  else pane.clock.textContent=native?'Native event '+native.namespace+' · '+native.rate+' is semantic-only. No recorded frame is associated.':'Initial semantic state. Inspect the recording with its own media clock.';
  const url=new URL(location.href);url.searchParams.set(pane.index===0?'point':'comparePoint',event.point);window.history.replaceState(null,'',url);
 }
 for(const [index,projection]of projections.entries()){
  const pane={projection,index,video:null,clock:null,history:null,programmaticSeek:null,programmaticPause:false,stallTimer:null};panes.push(pane);
  const section=node('section',undefined,'comparison-pane');grid.append(section);
  if(projection?.unavailable||!projection?.report){section.append(node('h2','Run unavailable'),node('p','This report is unavailable or not readable by the current caller.','muted'));continue}
  const report=projection.report,r=report.document,m=r.physical?.mission,selection=projection.assets?.selection;
  const header=node('div',undefined,'comparison-run-header'),heading=node('div');
  heading.append(node('div',index===0?'First run':'Second run','eyebrow'),node('h2',runTitle(report,selection)));
  const published=node('time',comparisonCreatedAt(projection),'comparison-published');
  if(typeof report.createdAt==='string'&&Number.isFinite(new Date(report.createdAt).getTime()))published.dateTime=report.createdAt;
  heading.append(published);if(selection?.projectName)heading.append(node('div',selection.projectName,'comparison-source-name'));header.append(heading,link('Open this run ↗','/apps/sim/runs?report='+encodeURIComponent(report.report)));section.append(header);
  const identity=node('div',undefined,'comparison-identity');
  if(selection?.thumbnailDataUri){const thumbnail=node('img');thumbnail.src=selection.thumbnailDataUri;thumbnail.alt=selection.robot.name+' static source-model preview';identity.append(thumbnail)}
  identity.append(node('span',selection?.robot?.name||'Selected robot not verified'));
  if(selection?.scene)identity.append(link(selection.scene.name+' environment ↗',selection.scene.viewUri));section.append(identity);

  pane.clock=node('p','Independent media clock.','comparison-clock');
  if(projection.media?.video){
   const video=node('video');video.controls=true;video.preload='metadata';video.src=projection.media.video;video.setAttribute('aria-label',(index===0?'First':'Second')+' run recording');section.append(video);pane.video=video;
   video.addEventListener('loadedmetadata',refreshRange);
   video.addEventListener('seeking',()=>{if(state.alignment&&(pane.programmaticSeek===null||Math.abs(video.currentTime-pane.programmaticSeek)>.002))clearAlignment()});
   video.addEventListener('seeked',()=>{pane.programmaticSeek=null});
   video.addEventListener('ratechange',()=>{if(state.alignment)clearAlignment()});
   video.addEventListener('pause',()=>{if(pane.programmaticPause){pane.programmaticPause=false;return}if(state.alignment&&!video.ended)clearAlignment()});
   const stalled=()=>{clearTimeout(pane.stallTimer);if(state.alignment)pane.stallTimer=setTimeout(()=>{if(state.alignment&&video.readyState<3){pauseAll();status.textContent='A recording stalled. Both players were paused. Align again or continue with independent controls.'}},1500)};
   video.addEventListener('waiting',stalled);video.addEventListener('stalled',stalled);video.addEventListener('playing',()=>clearTimeout(pane.stallTimer));
   video.addEventListener('error',()=>{pauseAll();clearAlignment();pane.clock.textContent='Recording unavailable. Current report and member access are checked on every media request.'});
   video.addEventListener('ended',()=>{if(state.alignment){pauseAll();status.textContent='One recording ended. Use the individual controls to review any remaining footage.'}});
   video.addEventListener('timeupdate',()=>{if(state.alignment&&index===0&&!state.updating){const relative=video.currentTime-state.alignment.left.cue.videoTimeSeconds;slider.value=String(relative);elapsed.textContent=relative.toFixed(2)+' s'}});
  }else{const visual=sceneContext(m,selection);section.append(visual)}
  section.append(pane.clock,node('span',m?.status||'interrupted','outcome '+(m?.status||'interrupted')),node('p',describeRun(m,selection),'comparison-narrative'),sourceContext(selection));
  const evidence=recordingEvidence(r,projection.assets);section.append(node('p',evidence.text,'recording-status'+(evidence.warning?' warning':'')));
  const history=node('div');section.append(node('h3','Decisions and observations'),history);pane.history=history;
  if(projection.history){
   const evidence={...projection.history,focusStep:projection.focusNativeStep??0};
   window.SimNativeHistory.show(history,evidence,point=>{
    const url=new URL(location.href);url.searchParams.set(index===0?'point':'comparePoint',point);location.assign(url.href);
   },event=>chosen(pane,event));
  }else{const retry=node('button','Reload history','history-retry');retry.onclick=()=>location.reload();history.append(node('p','The native history did not load for this request. This recording keeps an independent clock.','muted'),retry)}
  const details=node('details',undefined,'technical');details.append(node('summary','Inputs and retained evidence'),detail('Verified selected assets',selection),detail('Original retained report',r));section.append(details);
 }
 if(facts.length)root.append(node('p',facts.join(' · '),'source-note'));
 play.disabled=!panes.some(pane=>pane.video);pause.disabled=play.disabled;
 play.onclick=()=>{Promise.all(panes.filter(pane=>pane.video).map(pane=>pane.video.play())).catch(()=>{pauseAll();status.textContent='A recording could not play. Inspect its current access or use the available player independently.'})};
 pause.onclick=pauseAll;
 events.onchange=()=>{
  pauseAll();const selected=shared.find(event=>event.id===events.value);
  if(!selected){clearAlignment();return}
  state.alignment=selected.seekable?selected:null;
  for(const pane of panes){const event=pane.index===0?selected.left:selected.right;if(selected.seekable)seek(pane,event.cue);if(pane.history)window.SimNativeHistory.choose(pane.history,event.step)}
  refreshRange();status.textContent=selected.seekable?'Aligned to '+selected.rate+'. Relative controls use media seconds; captured simulation steps are listed for each run.':'Selected '+selected.rate+' in both native histories. No verified frame mapping is available for both sides; playback clocks remain independent.';
 };
 slider.oninput=()=>{
  if(!state.alignment)return;const relative=Number(slider.value);state.updating=true;
  for(const pane of panes){const anchor=(pane.index===0?state.alignment.left:state.alignment.right).cue.videoTimeSeconds;if(pane.video){pane.programmaticSeek=anchor+relative;pane.video.currentTime=anchor+relative}}
  elapsed.textContent=relative.toFixed(2)+' s';state.updating=false;
 };
 const driftMonitor=setInterval(()=>{
  if(!state.alignment||panes.some(pane=>!pane.video||pane.video.paused||pane.video.seeking)){state.driftSince=null;return}
  const drift=comparisonClockDrift(state.alignment,panes[0].video.currentTime,panes[1].video.currentTime,projections[0].media?.framePeriodSeconds,projections[1].media?.framePeriodSeconds);
  if(drift&&drift.difference>drift.tolerance){state.driftSince??=performance.now();if(performance.now()-state.driftSince>500){pauseAll();status.textContent=`Playback drift exceeded the retained frame tolerance (${drift.tolerance.toFixed(3)} media s). Both players were paused. Align again before paired playback.`;state.driftSince=null}}else state.driftSince=null;
 },200);
 addEventListener('pagehide',()=>{clearInterval(driftMonitor);pauseAll();for(const pane of panes){clearTimeout(pane.stallTimer);if(pane.history)window.SimNativeHistory.close(pane.history)}},{once:true});
}
