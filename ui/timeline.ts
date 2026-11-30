import type { TreeBranch } from './native/TimelineTree';

/** Keep intermediate ref names in navigation, clear of the following native circles. */
export function timelinePointLabels(branches: TreeBranch[], namedRefs: readonly string[]): TreeBranch[] {
  const names = new Set(namedRefs);
  return branches.map(branch => ({
    ...branch,
    labels: branch.labels?.map(label => {
      if (!label.name || !names.has(label.name) || label.step >= branch.last) return label;
      // Retain this native layout key so compression cannot hide its named point.
      // The adapter hides the empty tag; the existing ref button owns navigation.
      return { ...label, text: '', onClick: undefined };
    }),
  }));
}

/** Join native tip-to-only-child continuations for display, retaining every real fork. */
export function timelineOverview(native: TreeBranch[]) {
  const children = new Map<string, TreeBranch[]>();
  for (const branch of native) {
    if (!branch.parent) continue;
    const siblings = children.get(branch.parent.id) ?? [];
    siblings.push(branch);
    children.set(branch.parent.id, siblings);
  }
  const continued = new Set<string>();
  for (const branch of native) {
    const next = children.get(branch.id);
    if (next?.length === 1 && next[0].parent?.step === branch.last) continued.add(next[0].id);
  }
  const lanes = new Map<string, TreeBranch[]>();
  const laneOf = new Map<string, string>();
  const branches: TreeBranch[] = [];
  for (const first of native) {
    if (continued.has(first.id)) continue;
    const chain = [first];
    let last = first;
    while (true) {
      const next = children.get(last.id);
      if (next?.length !== 1 || next[0].parent?.step !== last.last) break;
      if (chain.some(branch => branch.id === next[0].id)) throw Error('Cyclic native timeline');
      last = next[0];
      chain.push(last);
    }
    const id = last.id;
    for (const branch of chain) laneOf.set(branch.id, id);
    lanes.set(id, chain);
    branches.push({
      ...first, id, last: last.last, title: last.title, tone: last.tone,
      labels: chain.flatMap(branch => branch.labels ?? []),
    });
  }
  for (const branch of branches) {
    if (branch.parent) branch.parent = { ...branch.parent, id: laneOf.get(branch.parent.id) ?? branch.parent.id };
  }
  return {
    branches,
    laneOf,
    /** Resolve a drawn step through its original native segment, including fork boundaries. */
    pointAt(id: string, step: number): string | undefined {
      if (!Number.isSafeInteger(step)) return undefined;
      const chain = lanes.get(id);
      if (!chain) return undefined;
      for (const branch of chain) {
        if (step > branch.first && step <= branch.last) return `${branch.id}:${step}`;
        if (step === branch.first) {
          return branch.parent ? `${branch.parent.id}:${branch.parent.step}` : `${branch.id}:${step}`;
        }
      }
      return undefined;
    },
  };
}

/** Bound the native body's fixed-position portal after its content has been laid out. */
export function positionTimelineTooltip(child: HTMLElement, viewport: { innerWidth: number; innerHeight: number }) {
  const popup = child.closest<HTMLElement>('.tree-hover');
  if (!popup) return;
  const client = child.ownerDocument?.documentElement;
  const width = Math.min(viewport.innerWidth, client?.clientWidth || viewport.innerWidth);
  const height = Math.min(viewport.innerHeight, client?.clientHeight || viewport.innerHeight);
  popup.style.maxWidth = `${Math.max(0, Math.min(320, width - 16))}px`;
  popup.style.maxHeight = `${Math.max(0, height - 16)}px`;
  const box = popup.getBoundingClientRect();
  popup.style.left = `${Math.max(8, Math.min(box.left, width - box.width - 8))}px`;
  popup.style.top = `${Math.max(8, Math.min(box.top, height - box.height - 8))}px`;
}

/** Keep the open body portal within its own viewport; the caller disposes the listener. */
export function observeTimelineTooltip(child: HTMLElement, viewport: Window) {
  const place = () => positionTimelineTooltip(child, viewport);
  place();
  viewport.addEventListener('resize', place);
  return () => viewport.removeEventListener('resize', place);
}
