// What the Inbox says about a job waiting for the user, where its decision
// is, and the order of the list.
import type { Job } from './types';
import { prGate } from './flow';
import type { Todo } from './attention.svelte';

/** The tab that holds the decision for a waiting job. */
export function decisionTab(a: Job): string {
  const g = a.gate;
  if (!g) return 'terminal';
  if (g.kind === 'commit') return 'changes';
  if (g.kind === 'question' || g.kind === 'flow-pick') return 'terminal';
  if (prGate(g)) return 'pr';
  if (g.kind === 'docs') return 'spec';
  return 'pr';
}

const plural = (n: number, what: string) => `${n} ${what}${n === 1 ? '' : 's'}`;

/** What the job wants, as the rest of a sentence that starts with its name. */
export function waitSays(a: Job): string {
  if (a.waiting?.length) return a.waiting.some((w) => w.kind === 'permission') ? 'asks for your permission' : 'asks you a question';
  const g = a.gate;
  if (!g) return a.status === 'blocked' ? 'is blocked' : 'waits for your answer';
  switch (g.kind) {
    case 'commit': return `wants you to review commit ${g.id}`;
    case 'question': return 'asks you a question';
    case 'flow-pick': return `picked the ${g.flow} flow: confirm or change it`;
    case 'pr-triage': return `has ${plural(g.count, 'new PR comment')} to decide on`;
    case 'pr-replies': return `has ${g.count} PR ${g.count === 1 ? 'reply' : 'replies'} to approve`;
    case 'docs':
      if (prGate(g)) return 'wants you to decide on PR comments';
      return g.role === 'review' ? 'has its review ready for your decision' : `wants you to approve the ${g.stage}`;
  }
}

/** The facts under the sentence; empty when there is nothing to add. */
export function waitDetail(a: Job): string {
  const g = a.gate;
  if (!g) return a.status === 'blocked' && !a.waiting?.length ? (a.blockReason ?? '') : '';
  const parts: string[] = [];
  if (g.kind === 'commit') parts.push(g.subject, plural(g.files.length, 'file'));
  if (g.kind === 'question') parts.push(g.text);
  if (g.kind === 'flow-pick') parts.push(g.reason);
  if (g.kind === 'docs') {
    const n = (g.questions?.length ?? 0) + (g.asked?.length ?? 0);
    if (n) parts.push(plural(n, 'open question'));
  }
  if ('needsHuman' in g && g.needsHuman) parts.push(`held: ${g.needsHuman}`);
  return parts.join(' · ');
}

export type Order = 'newest' | 'oldest';
export type Need = { id: string; at: number } & ({ kind: 'job'; job: Job } | { kind: 'todo'; todo: Todo });

/** A new list by time. */
export const byTime = <T extends { at: number }>(list: T[], order: Order): T[] =>
  [...list].sort((a, b) => (order === 'newest' ? b.at - a.at : a.at - b.at));

/** Waiting jobs and due TODOs as one list. The ids are the `?item=` of a push link. */
export const needs = (jobs: Job[], todos: Todo[], order: Order): Need[] => byTime<Need>([
  ...jobs.map((job) => ({ id: `j:${job.name}`, at: job.statusSince, kind: 'job' as const, job })),
  ...todos.map((todo) => ({ id: `t:${todo.id}`, at: todo.due, kind: 'todo' as const, todo })),
], order);

const KEY = 'xherd.inbox.order';

/** The order chosen in this browser; newest first until one is chosen. */
export function savedOrder(): Order {
  try { return localStorage.getItem(KEY) === 'oldest' ? 'oldest' : 'newest'; } catch { return 'newest'; }
}

export function saveOrder(o: Order): void {
  try { localStorage.setItem(KEY, o); } catch { /* storage blocked */ }
}
