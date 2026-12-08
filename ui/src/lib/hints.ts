// Hint mode (#265): `f` puts a letter label on each visible target, typing a label
// activates it (R9, R10). The pure part: labels and the key state machine with its timeout.

/** With no matching key, hint mode ends after this long (ms). */
export const HINT_MS = 4000;

/** What can get a label: links, buttons, tabs and form fields (R9). */
export const HINT_SELECTOR = 'a[href], button, [role="tab"], input, select, textarea, summary';

/** Characters for labels: the alphabet, then the digits. */
const POOL = 'abcdefghijklmnopqrstuvwxyz0123456789';

/** Top-bar links keep the same letter on every page (the `g` shortcut's letter where there is one), keyed by their `href`. */
export const FIXED_HINTS: Record<string, string> = {
  '#/': 'j', '#/inbox': 'i', '#/board': 'b', '#/agents': 'a', '#/todos': 't', '#/time': 'm',
  '#/usage': 'u', '#/setup': 'c', '#/settings': 's', '#/new': 'n',
};

/**
 * One single-character label per target, or undefined when none is left (no more labels
 * than characters: those targets get none). `fixed[i]` is the key of a target with a fixed
 * letter in FIXED_HINTS; the others take the unused characters in order.
 */
export function hintLabels(fixed: (string | undefined)[]): (string | undefined)[] {
  const used = new Set<string>();
  const out = fixed.map((k) => {
    const l = k === undefined ? undefined : FIXED_HINTS[k];
    if (l && !used.has(l)) used.add(l);
    else return undefined;
    return l;
  });
  const free = [...POOL].filter((c) => !used.has(c) && !Object.values(FIXED_HINTS).includes(c));
  return out.map((l) => l ?? free.shift());
}

/** `until`: when hint mode ends without a matching key (ms). */
export type HintState = { labels: string[]; until: number };

export function hintStart(labels: string[], now: number): HintState {
  return { labels, until: now + HINT_MS };
}

/**
 * R10: a key in hint mode. `match` is the index of the label this key names;
 * `keep` false ends hint mode (a match, Escape or the timeout). A key that matches no
 * label changes nothing.
 */
export function hintStep(state: HintState, key: string, now: number): { state: HintState; match?: number; keep: boolean } {
  if (now > state.until || key === 'Escape') return { state, keep: false };
  const match = key.length === 1 ? state.labels.indexOf(key.toLowerCase()) : -1;
  return match >= 0 ? { state, match, keep: false } : { state, keep: true };
}
