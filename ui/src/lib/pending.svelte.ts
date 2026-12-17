// The comments and answers a user has written at a docs or commit gate but not
// sent, per job: the tabs write them, the "Your call" band sends them.
import type { Item, Pending } from './pending';

interface Entry extends Pending {
  /** Pull request comments still without a decision (the band waits for them). */
  prMissing: number;
}

export const pending = $state<Record<string, Entry>>({});

const entry = (id: string): Entry => (pending[id] ??= { items: {}, answers: {}, prMissing: 0 });

const itemKey = (i: Pick<Item, 'scope' | 'path' | 'key'>) => `${i.scope}|${i.path}|${i.key}`;

/** The pending state of a job; read-only, never creates an entry. */
export const pendingOf = (id: string): Pending => pending[id] ?? { items: {}, answers: {} };

/** Store a comment, or remove it when its text is empty. Replaces the item whole. */
export function setPending(id: string, item: Item) {
  const e = entry(id);
  const k = itemKey(item);
  if (item.text.trim() === '') delete e.items[k];
  else e.items[k] = item;
}

export const pendingItem = (id: string, at: Pick<Item, 'scope' | 'path' | 'key'>): Item | undefined =>
  pending[id]?.items[itemKey(at)];

export function setAnswer(id: string, question: string, text: string) {
  const e = entry(id);
  if (text.trim() === '') delete e.answers[question];
  else e.answers[question] = text;
}

export function setPrMissing(id: string, n: number) {
  entry(id).prMissing = n;
}

/** Forget every comment and answer of the job (sent, or discarded). */
export function clearPending(id: string) {
  const e = pending[id];
  if (e) {
    e.items = {};
    e.answers = {};
  }
}
