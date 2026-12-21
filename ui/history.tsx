// Sim's read-only adapter. Timeline, exchange, quantity and ledger components are native Studio.
import { useEffect, useLayoutEffect, useRef, useState } from 'react';
import { createRoot, type Root } from 'react-dom/client';
import { TimelineTree } from './native/TimelineTree';
import { branchesOf, lastPart, parsePoint } from './native/packageTree';
import { ExchangeView, Effects } from './native/ExchangeView';
import { AccountView, AssetView, StateList } from './native/Ledger';
import { InspectionProvider, InspectorDock, IdLink, subjectKey, type Subject } from './native/Inspectors';
import { QuantityFormats } from './native/Quantity';
import { RateView } from './native/RateView';
import type { ViewDocument } from './native/api';
import type { Candidate, PackageView, TimelinesView } from './native/packageEngine';
import { observeTimelineTooltip, timelineOverview, timelinePointLabels } from './timeline';

type Evidence = {
  report: string; snapshot: string; snapshotSha256: string; snapshotBytes: number;
  engineRevision: string; producerEngineRevision: string; document: ViewDocument;
  package: PackageView; timelines: TimelinesView; point: string;
  recordedPoint: string; ancestors: string[]; focusStep?: number; measuredTimeline?: boolean;
};
const roots = new WeakMap<HTMLElement, Root>();
const selectors = new WeakMap<HTMLElement, (step: number) => void>();
type SelectedStep = { step: number; point: string; rate?: string };
export function choose(container: HTMLElement, step: number) { selectors.get(container)?.(step); }

export function show(container: HTMLElement, data: Evidence, choosePoint: (point: string) => void, onStep?: (step: SelectedStep) => void) {
  const head = parsePoint(data.point);
  if (!Number.isSafeInteger(head.step) || data.document.frames.length !== head.step || data.ancestors.length !== head.step + 1) {
    throw Error('Native document does not reach the recorded point');
  }
  let root = roots.get(container);
  if (!root) { root = createRoot(container); roots.set(container, root); }
  root.render(<TimelineReview key={`${data.report}:${data.point}`} evidence={data} choosePoint={choosePoint} onStep={onStep} register={select => selectors.set(container, select)} />);
}
export function close(container: HTMLElement) {
  roots.get(container)?.unmount(); roots.delete(container); selectors.delete(container);
}

type MoveOffer = { candidate: Candidate; reroute?: { entity: string; destinationXzM: [number, number] } };

export function showMoves(container: HTMLElement, offers: MoveOffer[], apply?: (program: string) => Promise<void>, options = { label: 'Fork and apply', canApply: true }) {
  let root = roots.get(container);
  if (!root) { root = createRoot(container); roots.set(container, root); }
  root.render(<MoveOffers offers={offers} apply={apply} {...options} />);
}

function MoveOffers({ offers, apply, label, canApply }: { offers: MoveOffer[]; apply?: (program: string) => Promise<void>; label: string; canApply: boolean }) {
  const [applying, setApplying] = useState(false);
  const applyingRef = useRef(false);
  if (!offers.length) return <p>No moves are offered at this point.</p>;
  return <ul className="move-list">{offers.map(({candidate, reroute}, index) => {
    const { exchange, assessment } = candidate.proposal;
    return <li className={`move move-${assessment.status}`} key={index}>
      <ExchangeView exchange={exchange} assessment={assessment} />
      {reroute && <p>Reroute {reroute.entity} to [{reroute.destinationXzM.join(', ')}] m</p>}
      {apply && <button type="button" className="primary" disabled={!canApply || applying || assessment.status !== 'applicable'} onClick={async () => {
        if (!apply || applyingRef.current || !canApply || assessment.status !== 'applicable') return;
        applyingRef.current = true; setApplying(true);
        try { await apply(candidate.program); } finally { applyingRef.current = false; setApplying(false); }
      }}>{label}</button>}
      <details><summary>Exact candidate program</summary><pre>{candidate.program}</pre></details>
    </li>;
  })}</ul>;
}

export function TimelineReview({ evidence, choosePoint, onStep, register }: {
  evidence: Evidence;
  choosePoint: (point: string) => void;
  onStep?: (step: SelectedStep) => void;
  register: (select: (step: number) => void) => void;
}) {
  const doc = evidence.document, head = parsePoint(evidence.point);
  const [step, setStep] = useState(evidence.focusStep ?? Math.min(2, head.step));
  const [overview, setOverview] = useState(true);
  const [pinned, setPinned] = useState<Subject[]>([]);
  useEffect(() => {
    register(at => { if (Number.isSafeInteger(at) && at >= 0 && at <= head.step) setStep(at); });
  }, [register, head.step]);
  useEffect(() => {
    onStep?.({ step, point: evidence.ancestors[step], rate: step ? doc.frames[step - 1].exchange.rate.key : undefined });
  }, [step, evidence, onStep, doc]);
  const current = step === 0 ? doc.initial : doc.frames[step - 1].after;
  const before = step > 0 ? (step === 1 ? doc.initial : doc.frames[step - 2].after) : undefined;
  const frame = step > 0 ? doc.frames[step - 1] : undefined;
  const pick = (run: string, at: number) => {
    const point = `${run}:${at}`;
    if (evidence.ancestors[at] === point) setStep(at);
    else choosePoint(point);
  };
  const tree = branchesOf(evidence.timelines.segments, evidence.package, [], new Map(), name => {
    const ref = evidence.package.refs.find(ref => ref.name === name);
    if (ref) { const point = parsePoint(ref.point); pick(point.run, point.step); }
  });
  const names = evidence.package.refs.map(ref => ref.name);
  const readableName = (name: string) => names.filter(candidate => lastPart(candidate) === lastPart(name)).length === 1 ? lastPart(name) : name;
  for (const branch of tree.branches) {
    if (names.includes(branch.title)) branch.title = readableName(branch.title);
    branch.labels = branch.labels?.map(label => label.name ? { ...label, text: readableName(label.name) } : label);
  }
  const compact = timelineOverview(tree.branches);
  const shown = timelinePointLabels(overview ? compact.branches : tree.branches, names);
  const selectedBranch = overview ? compact.laneOf.get(head.run) ?? head.run : head.run;
  const selectNativePoint = (id: string, at: number) => {
    const point = overview ? compact.pointAt(id, at) : `${id}:${at}`;
    if (point) { const parsed = parsePoint(point); pick(parsed.run, parsed.step); }
  };
  const pin = (subject: Subject) => setPinned(values => values.some(value => subjectKey(value) === subjectKey(subject)) ? values : [...values, subject]);
  const inspect = (subject: Subject) => {
    if (subject.kind === 'account') return <AccountView account={current.accounts.find(account => account.account.key === subject.id.key)} before={before?.accounts.find(account => account.account.key === subject.id.key)} />;
    if (subject.kind === 'asset') {
      const holders = current.accounts.map(account => ({ account: account.account, now: account.balances.find(balance => balance.asset.key === subject.id.key)?.quantity, before: before?.accounts.find(prior => prior.account.key === account.account.key)?.balances.find(balance => balance.asset.key === subject.id.key)?.quantity })).filter(holding => holding.now !== undefined || holding.before !== undefined);
      return <AssetView asset={subject.id} holders={holders} />;
    }
    if (subject.kind === 'rate') {
      const rate = doc.model?.rates.find(rate => rate.rate.key === subject.id.key);
      return rate ? <RateView rate={rate} /> : <code>{subject.id.key}</code>;
    }
    if (subject.kind === 'step') return <StepInspection document={doc} step={subject.step} />;
    return <code>{'path' in subject ? subject.path : ''}</code>;
  };
  const selectStep = (at: number) => setStep(at);
  const nativeTimeline = <section className="native-timeline" aria-label="Timeline">
      <p>Selected step {step} of {head.step}. {frame ? frame.exchange.rate.label : 'Initial state.'}</p>
      <nav className="timeline-view-controls" aria-label="Timeline view">
        <button aria-pressed={overview} onClick={() => setOverview(true)}>Branch overview</button>
        <button aria-pressed={!overview} onClick={() => setOverview(false)}>All native segments</button>
      </nav>
      <nav className="timeline-refs" aria-label="Named native timelines">{evidence.package.refs.map(ref => <button key={ref.name} title={ref.name} aria-label={ref.name} onClick={() => { const point = parsePoint(ref.point); pick(point.run, point.step); }}>{readableName(ref.name)}</button>)}</nav>
      <TimelineTree key={overview ? 'overview' : 'selected'} branches={shown} selection={{ id: selectedBranch, end: head.step, cursor: step }} onSelect={selectNativePoint} label="Retained native Timeline" describe={(branch, at) => {
        const point = overview ? compact.pointAt(branch.id, at) : `${branch.id}:${at}`;
        const event = point === evidence.ancestors[at] && at > 0 ? doc.frames[at - 1]?.exchange.rate.label : undefined;
        return <TimelineTooltip name={branch.title} step={at} event={event} />;
      }} />
      <p className="timeline-help">{overview ? 'Each line joins uninterrupted native segments. Forks, named points and the selected step remain visible. Select a step to inspect its exchange.' : 'Every native segment is shown. Return to Branch overview for the retained timelines and their forks.'}</p>
    </section>;
  return <QuantityFormats.Provider value={doc.formats ?? {}}><InspectionProvider value={{ inspect, pin }}><div className="native-history">
    {evidence.measuredTimeline ? <details className="native-timeline-disclosure"><summary>Native branch and step view</summary>{nativeTimeline}</details> : nativeTimeline}
    <nav className="history-controls" aria-label="Timeline steps">
      <button onClick={() => selectStep(0)} disabled={step === 0}>Start</button>
      <button onClick={() => selectStep(step - 1)} disabled={step === 0}>Previous</button>
      <label>Step <select value={step} onChange={event => selectStep(Number(event.target.value))}>{Array.from({ length: head.step + 1 }, (_, i) => <option key={i} value={i}>{i} · {i === 0 ? 'initial state' : doc.frames[i - 1].exchange.rate.label}</option>)}</select></label>
      <button onClick={() => selectStep(step + 1)} disabled={step === head.step}>Next</button>
      <button onClick={() => selectStep(head.step)} disabled={step === head.step}>End</button>
    </nav>
    <details className="recorded-exchanges"><summary>Recorded exchanges · {doc.frames.length}</summary><div className="decision-strip" aria-label="Recorded exchanges">{doc.frames.map((candidate, index) => <button key={index} aria-pressed={step === index + 1} onClick={() => selectStep(index + 1)}><strong>{candidate.exchange.rate.label}</strong><span>Step {index + 1}</span></button>)}</div></details>
    <div className="history-columns">
      <SelectedExchange document={doc} step={step} total={head.step} />
      <section className="step-accounts" aria-label="Accounts at selected step"><h3>Accounts <small>{current.accounts.length}</small></h3><StateList accounts={current.accounts} before={before?.accounts} /></section>
    </div>
    <details><summary>Native snapshot provenance</summary><dl><dt>Snapshot Artifact</dt><dd>{evidence.snapshot}</dd><dt>SHA-256</dt><dd>{evidence.snapshotSha256}</dd><dt>Bytes</dt><dd>{evidence.snapshotBytes}</dd><dt>Producer engine revision</dt><dd>{evidence.producerEngineRevision}</dd><dt>Reader engine revision</dt><dd>{evidence.engineRevision}</dd><dt>Selected semantic point</dt><dd>{evidence.ancestors[step]}</dd><dt>Report’s recorded physical/semantic boundary</dt><dd>{evidence.recordedPoint}</dd></dl></details>
    <InspectorDock pinned={pinned} inspect={inspect} onClose={subject => setPinned(values => values.filter(value => subjectKey(value) !== subjectKey(subject)))} />
  </div></InspectionProvider></QuantityFormats.Provider>;
}

/** Studio's compact step composition, using only the actual native frame. */
export function SelectedExchange({ document, step, total }: { document: ViewDocument; step: number; total: number }) {
  const frame = step > 0 ? document.frames[step - 1] : undefined;
  const cue = frame?.cues?.[0]?.label;
  return <section className="step-now" aria-label="Selected exchange">
    <h3>Step {frame ? <IdLink subject={{ kind: 'step', step }} label={`${step} / ${total}`} /> : `0 / ${total}`}</h3>
    {frame ? <>
      {cue && cue !== frame.exchange.rate.label && <p className="step-cue">{cue}</p>}
      <ExchangeView exchange={frame.exchange} assessment={frame.assessment} recorded />
      <Effects deltas={frame.receipt.deltas} />
      <details className="exchange-technical"><summary>Exchange details</summary><code className="literal-rate">{frame.exchange.rate.key}</code><pre>{JSON.stringify({ exchange: frame.exchange, receipt: frame.receipt }, null, 2)}</pre></details>
    </> : <p>Initial semantic state.</p>}
  </section>;
}

/** A pinned step always opens its own frame, independently of the current cursor. */
export function StepInspection({ document, step }: { document: ViewDocument; step: number }) {
  const frame = Number.isSafeInteger(step) && step > 0 ? document.frames[step - 1] : undefined;
  if (!frame) return <p className="muted">{step === 0 ? 'Initial semantic state.' : 'Not a step of this Timeline.'}</p>;
  return <div className="step-inspection">
    {frame.cues?.[0]?.label && <p className="step-cue">{frame.cues[0].label}</p>}
    <ExchangeView form="full" exchange={frame.exchange} assessment={frame.assessment} deltas={frame.receipt.deltas} recorded />
    <details><summary>Native frame and state</summary><pre>{JSON.stringify(frame, null, 2)}</pre></details>
  </div>;
}

/** Content for the upstream tree's body portal; detailed native IDs remain in provenance. */
export function TimelineTooltip({ name, step, event }: { name: string; step: number; event?: string }) {
  const element = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    if (element.current) return observeTimelineTooltip(element.current, window);
  });
  return <div className="sim-timeline-tooltip" ref={element}>
    <strong>{name}</strong><span>Step {step}</span>{event && <span>{event}</span>}
  </div>;
}
