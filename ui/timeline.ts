import type { TreeBranch } from './native/TimelineTree';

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
