// Keyboard shortcuts (#265): the table the global handler and the overlay share (R4),
// and the pure rules: which key events to ignore (R3), the `g` sequence (R1),
// what a device or the blocked state allows (R6), job tab moves (R2) and OS labels (R5).
import { deviceAllows } from './device';

export type Action =
  | { kind: 'go'; path: string }
  | { kind: 'jump' }
  | { kind: 'overlay' }
  | { kind: 'hints' }
  | { kind: 'tab'; to: number | 'prev' | 'next' };

/** `g`: when `g` was pressed (ms), while a second key is awaited. */
export type SeqState = { g?: number };

export type Ctx = { device: boolean; blocked: boolean; path: string };

export type Shortcut = {
  group: 'Global' | 'Job page' | 'New job' | 'Dialogs' | 'Terminal';
  /** Alternatives, each written as `keyLabel` reads it: `g i` is a sequence, `Mod+K` a chord. */
  keys: string[];
  label: string;
  /** Absent: listed only (handled elsewhere). */
  action?: Action;
};

/** How long the second key of a `g` sequence is awaited. */
export const SEQ_MS = 1500;

export const SHORTCUTS: Shortcut[] = [
  { group: 'Global', keys: ['?'], label: 'Show keyboard shortcuts', action: { kind: 'overlay' } },
  { group: 'Global', keys: ['g i'], label: 'Go to Inbox', action: { kind: 'go', path: '/inbox' } },
  { group: 'Global', keys: ['g j'], label: 'Go to Jobs', action: { kind: 'go', path: '/' } },
  { group: 'Global', keys: ['g b'], label: 'Go to Board', action: { kind: 'go', path: '/board' } },
  { group: 'Global', keys: ['g t'], label: 'Go to TODOs', action: { kind: 'go', path: '/todos' } },
  { group: 'Global', keys: ['g a'], label: 'Go to Team', action: { kind: 'go', path: '/agents' } },
  { group: 'Global', keys: ['g m'], label: 'Go to Time', action: { kind: 'go', path: '/time' } },
  { group: 'Global', keys: ['g s'], label: 'Go to Settings', action: { kind: 'go', path: '/settings' } },
  { group: 'Global', keys: ['n'], label: 'New job', action: { kind: 'go', path: '/new' } },
  { group: 'Global', keys: ['/', 'Mod+K'], label: 'Find a job or an agent', action: { kind: 'jump' } },
  { group: 'Global', keys: ['f'], label: 'Show a letter on each link and button, type it to click', action: { kind: 'hints' } },
  { group: 'Job page', keys: ['1 … 9'], label: 'Open the n-th tab', action: { kind: 'tab', to: 1 } },
  { group: 'Job page', keys: ['['], label: 'Previous tab', action: { kind: 'tab', to: 'prev' } },
  { group: 'Job page', keys: [']'], label: 'Next tab', action: { kind: 'tab', to: 'next' } },
  { group: 'New job', keys: ['Mod+Enter'], label: 'Start the job' },
  { group: 'New job', keys: ['Escape'], label: 'Go back' },
  { group: 'Dialogs', keys: ['Escape'], label: 'Close' },
  { group: 'Terminal', keys: ['Shift+drag'], label: 'Select text (shortcuts are off while the terminal has focus)' },
];

/** The fields of a `KeyboardEvent` the rules read (a plain object in tests). */
export type KeyLike = {
  key: string;
  ctrlKey?: boolean;
  metaKey?: boolean;
  altKey?: boolean;
  repeat?: boolean;
  isComposing?: boolean;
  getModifierState?: (key: string) => boolean;
  target?: TargetLike | null;
};

export type TargetLike = {
  tagName?: string;
  isContentEditable?: boolean;
  closest?: (selector: string) => unknown;
};

/** R3: whether a key must not trigger a single-key shortcut. `dialog`: a `[role="dialog"]` is open. */
export function ignore(e: KeyLike, dialog: boolean): boolean {
  if (dialog || e.repeat || e.isComposing || e.key === 'Process' || e.key === 'Dead') return true;
  // AltGr (Ctrl+Alt on Windows) types characters: it is not a modifier here.
  const altGr = e.getModifierState?.('AltGraph') ?? false;
  if (!altGr && (e.ctrlKey || e.altKey)) return true;
  if (e.metaKey) return true;
  const t = e.target;
  if (!t) return false;
  if (t.isContentEditable) return true;
  if (t.tagName && /^(INPUT|SELECT|TEXTAREA)$/.test(t.tagName)) return true;
  return !!t.closest?.('.term');
}

const SINGLE = new Map<string, Action>();
const AFTER_G = new Map<string, Action>();
for (const s of SHORTCUTS) {
  if (!s.action) continue;
  for (const k of s.keys) {
    if (/^g .$/.test(k)) AFTER_G.set(k[2], s.action);
    else if (k.length === 1) SINGLE.set(k, s.action);
  }
}

/**
 * R1, R2: the action a key starts. `consumed` says the key was used (an action, or a `g`
 * now waiting for its second key), so the handler prevents its default.
 */
export function step(state: SeqState, key: string, now: number): { state: SeqState; action?: Action; consumed: boolean } {
  if (state.g !== undefined && now - state.g <= SEQ_MS) {
    const a = AFTER_G.get(key);
    if (a) return { state: {}, action: a, consumed: true };
  }
  if (key === 'g') return { state: { g: now }, consumed: true };
  if (/^[1-9]$/.test(key)) return { state: {}, action: { kind: 'tab', to: Number(key) }, consumed: true };
  const a = SINGLE.get(key);
  return a ? { state: {}, action: a, consumed: true } : { state: {}, consumed: false };
}

/** R6: whether the user may run an action here (blocked: only Settings; device: its pages, no jump box). */
export function allowed(a: Action, ctx: Ctx): boolean {
  if (a.kind === 'overlay' || a.kind === 'hints') return true;
  if (ctx.blocked) return a.kind === 'go' && a.path === '/settings';
  if (a.kind === 'go') return !ctx.device || deviceAllows(a.path);
  if (a.kind === 'jump') return !ctx.device;
  return /^\/jobs\/[^/]+/.test(ctx.path);
}

/** R2: the index of the tab to open among `count` tabs (`current` -1 when none), or undefined (no wrap). */
export function tabIndex(to: number | 'prev' | 'next', count: number, current: number): number | undefined {
  if (to === 'prev' && current < 0) return undefined;
  const i = to === 'prev' ? current - 1 : to === 'next' ? current + 1 : to - 1;
  return i >= 0 && i < count ? i : undefined;
}

type NavLike = { platform?: string; userAgentData?: { platform?: string } };

/** Whether the user's OS is macOS (or iOS), as `navigator` says. */
export function isMac(nav: NavLike | undefined = typeof navigator === 'undefined' ? undefined : (navigator as NavLike)): boolean {
  if (!nav) return false;
  return /Mac|iPhone|iPad/i.test(nav.userAgentData?.platform || nav.platform || '');
}

/** R5: a key written for the user's OS: `Mod+K` is `⌘K` on macOS and `Ctrl K` elsewhere. */
export function keyLabel(key: string, mac: boolean): string {
  const parts = key.split('+');
  if (parts.length === 1) return key;
  const names = parts.map((p) => {
    if (p === 'Mod') return mac ? '⌘' : 'Ctrl';
    if (p === 'Enter') return '↵';
    if (p === 'Shift' && parts.includes('drag')) return mac ? '⌥' : 'Shift';
    return p;
  });
  // macOS writes symbols together (⌘K), other systems with a space (Ctrl K).
  return names.reduce((out, n, i) => out + (mac && n.length === 1 && names[i - 1].length === 1 ? '' : ' ') + n);
}
