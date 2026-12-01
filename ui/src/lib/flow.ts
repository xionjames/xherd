import type { Job, FlowInfo, StageInfo } from './types';
import { waitsAtGate } from './format';

export type StepState = 'ok' | 'skip' | 'now' | 'cur' | 'todo';

export const STAGE_LABEL: Record<string, string> = {
  explore: 'Explore', spec: 'Spec', design: 'Design', tasks: 'Tasks', implement: 'Build',
  review: 'Review', ship: 'Ship', pr: 'PR',
};

/** A docs gate of a PR stage: the agent's plan for a round of PR comments.
 *  It is decided comment by comment in the Pull request tab, not read in Spec. */
export function prGate(g: Job['gate']): boolean {
  return g?.kind === 'docs' && g.role === 'pr';
}

export function flowOf(a: Job, flows: FlowInfo[]): FlowInfo | undefined {
  if (!a.flow) return undefined;
  return flows.find((f) => f.flow === a.flow && (!a.pack || f.pack === a.pack));
}

/** "Spec", "Build"…: the pack's label when it sets one ("Fix"); else a
 *  stage whose id is not its role names itself by its id, known words as
 *  their labels (`pr-review` → "PR Review"), so two stages with one role
 *  (pr-review, pr) read differently. */
export function stageLabel(s: StageInfo): string {
  if (s.label) return s.label;
  if (s.id === s.role) return STAGE_LABEL[s.role] ?? s.id;
  return s.id.split(/[-_]/).map((w) => STAGE_LABEL[w] ?? w.charAt(0).toUpperCase() + w.slice(1)).join(' ');
}

/** State of each stage: done (or skipped, when the agent never entered it)
 *  before the current one, waiting (`waitsAtGate`: the gate waits for the
 *  user) or running at the current one, nothing after. A done agent has every stage behind it; a watching one is
 *  at the flow's last PR stage (watching the PR is that stage's work), with
 *  the stages it went through done. Agents without a record of visited
 *  stages show all done. */
export function steps(a: Job, f: FlowInfo): { stage: StageInfo; state: StepState }[] {
  const cur = a.stage ? f.stages.findIndex((s) => s.id === a.stage) : -1;
  const visited = a.visitedStages ?? [];
  const passed = (id: string): StepState => (visited.length && !visited.includes(id) ? 'skip' : 'ok');
  const watchAt = a.status === 'watching' ? f.stages.map((s) => s.role).lastIndexOf('pr') : -1;
  const done = a.status === 'done' || (a.status === 'watching' && watchAt < 0);
  return f.stages.map((stage, i) => {
    let state: StepState = 'todo';
    if (done) state = i === cur ? 'ok' : passed(stage.id);
    else if (watchAt >= 0) {
      if (i === watchAt) state = 'cur';
      else if (i <= cur) state = passed(stage.id);
      else if (!visited.length || visited.includes(stage.id)) state = 'ok';
    } else if (i < cur) state = passed(stage.id);
    else if (i === cur) state = waitsAtGate(a) ? 'now' : 'cur';
    return { stage, state };
  });
}

/** The agent's current stage as the Herd shows it: its name ("Ship") and,
 *  while its gate is open, what waits there ("pr.md", "C05"). */
export function stageNow(a: Job, flows: FlowInfo[]): { name: string; waits?: string } | undefined {
  if (!a.stage) return undefined;
  const s = flowOf(a, flows)?.stages.find((x) => x.id === a.stage);
  const name = s ? stageLabel(s) : a.stage;
  const g = a.gate;
  const waits = !g ? undefined
    : g.kind === 'docs' ? g.files.map((f) => f.path.split('/').pop()).join(', ') || undefined
    : g.kind === 'commit' ? g.id
    : g.kind === 'pr-triage' ? `${g.count} comments`
    : g.kind === 'pr-replies' ? `${g.count} replies`
    : 'a question';
  return { name, waits };
}

/** Done commits the local `origin/<branch>` ref does not have yet. */
export function unpushed(a: Job): number {
  return (a.commits ?? []).filter((c) => c.pushed === false).length;
}

/** The Push button: something is unpushed, no turn is under way (the daemon
 *  refuses a running job) and the worktree still exists. */
export function canPush(a: Job): boolean {
  return unpushed(a) > 0 && a.status !== 'running' && !a.worktreeRemovedAt;
}

/** The Resolve conflicts button of the Pull request tab (#139): shown when an
 *  open flow agent's PR conflicts with its base, usable when the agent has no
 *  turn under way and no gate open (the daemon refuses otherwise). */
export function conflictsAction(a: Job): { show: boolean; enabled: boolean; why?: string } {
  const merge = a.prMergeable ?? (a.prConflict ? 'no' : undefined);
  const show = !!a.prUrl && !!a.flow && a.prState !== 'merged' && a.prState !== 'closed' && merge === 'no' && !a.worktreeRemovedAt;
  if (!show) return { show, enabled: false };
  if (a.gate) return { show, enabled: false, why: 'Decide the open gate first.' };
  if (!['watching', 'paused', 'error', 'idle'].includes(a.status)) {
    return { show, enabled: false, why: 'Wait until the agent stops.' };
  }
  return { show, enabled: true };
}

/** The Fix failing checks button of the Pull request tab: shown when an open
 *  flow agent's PR has a failing check, usable when the agent has no turn under
 *  way, no gate open and no command waiting (the daemon refuses otherwise). */
export function fixChecksAction(a: Job): { show: boolean; enabled: boolean; why?: string } {
  const failing = (a.prChecks ?? []).some((c) => c.bucket === 'fail');
  const show = !!a.prUrl && !!a.flow && a.prState === 'open' && failing && !a.worktreeRemovedAt;
  if (!show) return { show, enabled: false };
  if (a.gate) return { show, enabled: false, why: 'Decide the open gate first.' };
  if (!['watching', 'paused', 'error', 'idle'].includes(a.status)) {
    return { show, enabled: false, why: 'Wait until the agent stops.' };
  }
  return { show, enabled: true };
}
