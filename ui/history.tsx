// Sim's read-only adapter. All tree, exchange, quantity and ledger components are native Studio.
import { useEffect, useState } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { HistoryTree } from './native/HistoryTree';
import { branchesOf, parsePoint } from './native/packageTree';
import { ExchangeView } from './native/ExchangeView';
import { AccountView, AssetView, StateList } from './native/Ledger';
import { InspectionProvider, InspectorDock, subjectKey, type Subject } from './native/Inspectors';
import { QuantityFormats } from './native/Quantity';
import { RateView } from './native/RateView';
import type { ViewDocument } from './native/api';
import type { PackageView, HistoriesView } from './native/packageEngine';

type Evidence = {
  report: string; snapshot: string; snapshotSha256: string; snapshotBytes: number;
  engineRevision: string; document: ViewDocument; package: PackageView;
  histories: HistoriesView; point: string; recordedPoint: string; ancestors: string[]; focusStep?: number;
};
const roots = new WeakMap<HTMLElement, Root>();
const selectors = new WeakMap<HTMLElement, (step:number)=>void>();
type SelectedStep = {step:number;point:string;rate?:string};
export function choose(container:HTMLElement,step:number){selectors.get(container)?.(step)}

export function show(container: HTMLElement, data: Evidence, choosePoint: (point: string) => void, onStep?: (step:SelectedStep)=>void) {
  const head = parsePoint(data.point);
  if (!Number.isSafeInteger(head.step) || data.document.frames.length !== head.step || data.ancestors.length !== head.step + 1) throw Error('Native document does not reach the recorded point');
  let root=roots.get(container);
  if(!root){root=createRoot(container);roots.set(container,root)}
  root.render(<Viewer key={`${data.report}:${data.point}`} evidence={data} choosePoint={choosePoint} onStep={onStep} register={select=>selectors.set(container,select)} />);
}
export function close(container: HTMLElement) {
  roots.get(container)?.unmount(); roots.delete(container); selectors.delete(container);
}

function Viewer({ evidence, choosePoint, onStep, register }: { evidence: Evidence; choosePoint: (point: string) => void; onStep?:(step:SelectedStep)=>void; register:(select:(step:number)=>void)=>void }) {
  const doc=evidence.document, head=parsePoint(evidence.point);
  const [step,setStep]=useState(evidence.focusStep??Math.min(2,head.step));
  const [pinned,setPinned]=useState<Subject[]>([]);
  useEffect(()=>{register(at=>{if(Number.isSafeInteger(at)&&at>=0&&at<=head.step)setStep(at)})},[register,head.step]);
  useEffect(()=>{onStep?.({step,point:evidence.ancestors[step],rate:step?doc.frames[step-1].exchange.rate.key:undefined})},[step,evidence,onStep,doc]);
  const current=step===0?doc.initial:doc.frames[step-1].after;
  const before=step>0?(step===1?doc.initial:doc.frames[step-2].after):undefined;
  const frame=step>0?doc.frames[step-1]:undefined;
  const pick=(run:string,at:number)=>{
    const point=`${run}:${at}`;
    if(evidence.ancestors[at]===point)setStep(at);
    else choosePoint(point);
  };
  const tree=branchesOf(evidence.histories.segments,evidence.package,[],new Map(),name=>{
    const ref=evidence.package.refs.find(ref=>ref.name===name);
    if(ref)pick(parsePoint(ref.point).run,parsePoint(ref.point).step);
  });
  const pin=(subject:Subject)=>setPinned(values=>values.some(value=>subjectKey(value)===subjectKey(subject))?values:[...values,subject]);
  const inspect=(subject:Subject)=>{
    if(subject.kind==='account')return <AccountView account={current.accounts.find(account=>account.account.key===subject.id.key)} before={before?.accounts.find(account=>account.account.key===subject.id.key)} />;
    if(subject.kind==='asset'){
      const holders=current.accounts.map(account=>({account:account.account,now:account.balances.find(balance=>balance.asset.key===subject.id.key)?.quantity,before:before?.accounts.find(prior=>prior.account.key===account.account.key)?.balances.find(balance=>balance.asset.key===subject.id.key)?.quantity})).filter(holding=>holding.now!==undefined||holding.before!==undefined);
      return <AssetView asset={subject.id} holders={holders} />;
    }
    if(subject.kind==='rate'){
      const rate=doc.model?.rates.find(rate=>rate.rate.key===subject.id.key);
      return rate?<RateView rate={rate}/>:<code>{subject.id.key}</code>;
    }
    if(subject.kind==='step')return <p>Native semantic step {subject.step}.</p>;
    return <code>{'path' in subject?subject.path:''}</code>;
  };
  const label=(value:string)=>value==='dock'?'dock':value.length===1?value.toUpperCase():value.replaceAll('-',' ');
  const event=(frame:ViewDocument['frames'][number])=>{
    const rate=frame.exchange.rate.key.replace(`${doc.source.key}/rate/`,'').split('/');
    if(rate[0]==='request')return {name:`Request ${label(rate.slice(1).join('/'))}`,kind:'Rhai decision'};
    if(rate[0]==='observe')return {name:`${label(rate[1]||'result')} · ${rate.at(-1)}`,kind:'Accepted observation'};
    if(rate[0]==='cancel'||rate[0]==='interrupt'||rate[0]==='halt')return {name:rate.at(-1)||rate[0],kind:'Run lifecycle'};
    return {name:frame.exchange.rate.label,kind:'Native exchange'};
  };
  return <QuantityFormats.Provider value={doc.formats??{}}><InspectionProvider value={{inspect,pin}}><div className="native-history">
    <div className="decision-strip" aria-label="Actual committed decisions and observations">{doc.frames.map((frame,index)=>{
      const item=event(frame);return <button key={index} aria-pressed={step===index+1} onClick={()=>setStep(index+1)}><small>{item.kind}</small><strong>{item.name}</strong><span>Step {index+1}</span></button>;
    })}</div>
    <details className="native-tree-detail"><summary>Native history tree</summary><HistoryTree branches={tree.branches} selection={{id:head.run,end:head.step,cursor:step}} onSelect={pick} label="Retained native semantic history" height={Math.max(130,Math.min(330,50+tree.branches.length*30))} describe={(branch,at)=><><strong>{branch.title}</strong><p>Step {at}</p><code>{branch.id}</code></>}/></details>
    <nav className="history-controls" aria-label="Native semantic steps"><button onClick={()=>setStep(0)} disabled={step===0}>Start</button><button onClick={()=>setStep(step-1)} disabled={step===0}>Previous</button><label>Step <select value={step} onChange={event=>setStep(Number(event.target.value))}>{Array.from({length:head.step+1},(_,i)=><option key={i} value={i}>{i} · {i===0?'initial state':doc.frames[i-1].exchange.rate.label}</option>)}</select></label><button onClick={()=>setStep(step+1)} disabled={step===head.step}>Next</button><button onClick={()=>setStep(head.step)} disabled={step===head.step}>Head</button></nav>
    <div className="history-columns"><div><h3>Applied exchange</h3>{frame?<><code className="literal-rate">{frame.exchange.rate.key.replace(`${doc.source.key}/rate/`,'')}</code><ExchangeView exchange={frame.exchange} assessment={frame.assessment} deltas={frame.receipt.deltas} form="full" recorded/><details><summary>Native exchange and receipt JSON</summary><pre>{JSON.stringify({exchange:frame.exchange,receipt:frame.receipt},null,2)}</pre></details></>:<p>Initial semantic state.</p>}</div><div><h3>Account changes</h3><StateList accounts={current.accounts} before={before?.accounts}/><details open><summary>All balances at this step</summary>{current.accounts.map(account=><div className="history-account" key={account.account.key}><h4>{account.account.label}</h4><AccountView account={account} before={before?.accounts.find(prior=>prior.account.key===account.account.key)}/></div>)}</details></div></div>
    <details><summary>Native snapshot provenance</summary><dl><dt>Snapshot Artifact</dt><dd>{evidence.snapshot}</dd><dt>SHA-256</dt><dd>{evidence.snapshotSha256}</dd><dt>Bytes</dt><dd>{evidence.snapshotBytes}</dd><dt>Engine revision</dt><dd>{evidence.engineRevision}</dd><dt>Selected semantic point</dt><dd>{evidence.point}</dd><dt>Report’s recorded physical/semantic boundary</dt><dd>{evidence.recordedPoint}</dd></dl></details>
    <InspectorDock pinned={pinned} inspect={inspect} onClose={subject=>setPinned(values=>values.filter(value=>subjectKey(value)!==subjectKey(subject)))}/>
  </div></InspectionProvider></QuantityFormats.Provider>;
}
