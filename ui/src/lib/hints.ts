// Hint mode (#265): `f` puts a letter label on each visible target, typing a label
// activates it (R9, R10). The pure part: labels and the key state machine with its timeout.

/** With no matching key, hint mode ends after this long (ms). */
export const HINT_MS = 4000;

/** What can get a label: links, buttons, tabs and form fields (R9). */
export const HINT_SELECTOR = 'a[href], button, [role="tab"], input, select, textarea, summary';

const ABC = 'abcdefghijklmnopqrstuvwxyz';

/** One label per target: single letters up to 26, else two letters (at most 676). All the same length, so none is a prefix of another. */
export function hintLabels(n: number): string[] {
  if (n <= ABC.length) return ABC.slice(0, Math.max(0, n)).split('');
  const out: string[] = [];
  for (const a of ABC) for (const b of ABC) if (out.length < n) out.push(a + b);
  return out;
}

/** `typed`: the letters typed so far; `until`: when hint mode ends without a matching key (ms). */
export type HintState = { labels: string[]; typed: string; until: number };

export function hintStart(labels: string[], now: number): HintState {
  return { labels, typed: '', until: now + HINT_MS };
}

/**
 * R10: a key in hint mode. `match` is the index of the label completed by this key;
 * `keep` false ends hint mode (a match, Escape or the timeout). A key that matches no
 * label changes nothing; a matching first letter restarts the timeout.
 */
export function hintStep(state: HintState, key: string, now: number): { state: HintState; match?: number; keep: boolean } {
  if (now > state.until || key === 'Escape') return { state, keep: false };
  if (key.length !== 1) return { state, keep: true };
  const typed = state.typed + key.toLowerCase();
  const match = state.labels.indexOf(typed);
  if (match >= 0) return { state: { ...state, typed }, match, keep: false };
  if (state.labels.some((l) => l.startsWith(typed))) return { state: { ...state, typed, until: now + HINT_MS }, keep: true };
  return { state, keep: true };
}
