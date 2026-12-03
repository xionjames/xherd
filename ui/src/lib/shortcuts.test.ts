import { describe, expect, it } from 'vitest';
import { SEQ_MS, SHORTCUTS, allowed, ignore, isMac, keyLabel, step, tabIndex, type Ctx, type KeyLike } from './shortcuts';

const el = (tagName: string, inTerm = false, isContentEditable = false) => ({
  tagName,
  isContentEditable,
  closest: (s: string) => (s === '.term' && inTerm ? {} : null),
});
const key = (k: string, more: Partial<KeyLike> = {}): KeyLike => ({ key: k, target: el('BODY'), ...more });

describe('step', () => {
  it('maps single keys', () => {
    expect(step({}, '?', 0).action).toEqual({ kind: 'overlay' });
    expect(step({}, 'n', 0).action).toEqual({ kind: 'go', path: '/new' });
    expect(step({}, '/', 0).action).toEqual({ kind: 'jump' });
    expect(step({}, 'f', 0).action).toEqual({ kind: 'hints' });
    expect(step({}, '3', 0).action).toEqual({ kind: 'tab', to: 3 });
    expect(step({}, '[', 0).action).toEqual({ kind: 'tab', to: 'prev' });
    expect(step({}, ']', 0).action).toEqual({ kind: 'tab', to: 'next' });
  });
  it('leaves other keys alone', () => {
    for (const k of ['0', 'x', 'i', 'Enter', 'Escape', 'G']) {
      const r = step({}, k, 0);
      expect(r.consumed).toBe(false);
      expect(r.action).toBeUndefined();
    }
  });
  it('runs a g sequence within its window', () => {
    const g = step({}, 'g', 1000);
    expect(g).toEqual({ state: { g: 1000 }, consumed: true });
    const targets: Record<string, string> = { i: '/inbox', j: '/', b: '/board', t: '/todos', a: '/agents', m: '/time', s: '/settings' };
    for (const [k, path] of Object.entries(targets)) {
      const r = step(g.state, k, 1000 + SEQ_MS);
      expect(r.action).toEqual({ kind: 'go', path });
      expect(r.state).toEqual({});
    }
  });
  it('drops a g sequence after its window', () => {
    const r = step({ g: 1000 }, 'i', 1000 + SEQ_MS + 1);
    expect(r.action).toBeUndefined();
    expect(r.state).toEqual({});
  });
  it('treats a non-target second key as a plain key', () => {
    expect(step({ g: 1000 }, 'n', 1100).action).toEqual({ kind: 'go', path: '/new' });
    expect(step({ g: 1000 }, 'x', 1100)).toEqual({ state: {}, consumed: false });
    expect(step({ g: 1000 }, 'g', 1100).state).toEqual({ g: 1100 });
  });
});

describe('ignore', () => {
  it('lets plain keys through', () => {
    expect(ignore(key('g'), false)).toBe(false);
    expect(ignore(key('?', { target: null }), false)).toBe(false);
    expect(ignore(key('g', { target: el('A') }), false)).toBe(false);
  });
  it('ignores typing in fields, contenteditable and the terminal', () => {
    for (const t of ['INPUT', 'SELECT', 'TEXTAREA']) expect(ignore(key('g', { target: el(t) }), false)).toBe(true);
    expect(ignore(key('g', { target: el('DIV', false, true) }), false)).toBe(true);
    expect(ignore(key('g', { target: el('DIV', true) }), false)).toBe(true);
  });
  it('ignores keys while a dialog is open, composing or repeating', () => {
    expect(ignore(key('g'), true)).toBe(true);
    expect(ignore(key('g', { isComposing: true }), false)).toBe(true);
    expect(ignore(key('Process'), false)).toBe(true);
    expect(ignore(key('g', { repeat: true }), false)).toBe(true);
  });
  it('ignores Ctrl, Meta and Alt, but not AltGr', () => {
    expect(ignore(key('g', { ctrlKey: true }), false)).toBe(true);
    expect(ignore(key('g', { metaKey: true }), false)).toBe(true);
    expect(ignore(key('g', { altKey: true }), false)).toBe(true);
    const altGr = (k: string) => k === 'AltGraph';
    expect(ignore(key('[', { ctrlKey: true, altKey: true, getModifierState: altGr }), false)).toBe(false);
  });
});

describe('allowed', () => {
  const ctx = (c: Partial<Ctx>): Ctx => ({ device: false, blocked: false, path: '/', ...c });
  const go = (path: string) => ({ kind: 'go', path }) as const;
  it('allows everything on a desktop', () => {
    for (const s of SHORTCUTS) if (s.action && s.action.kind !== 'tab') expect(allowed(s.action, ctx({}))).toBe(true);
  });
  it('limits a device to its pages and no jump box', () => {
    const d = ctx({ device: true });
    for (const p of ['/', '/inbox', '/board', '/todos', '/new']) expect(allowed(go(p), d)).toBe(true);
    for (const p of ['/agents', '/time', '/settings']) expect(allowed(go(p), d)).toBe(false);
    expect(allowed({ kind: 'jump' }, d)).toBe(false);
    expect(allowed({ kind: 'overlay' }, d)).toBe(true);
    expect(allowed({ kind: 'hints' }, d)).toBe(true);
    expect(allowed({ kind: 'tab', to: 1 }, ctx({ device: true, path: '/jobs/a' }))).toBe(true);
  });
  it('allows only Settings while blocked', () => {
    const b = ctx({ blocked: true, path: '/jobs/a' });
    expect(allowed(go('/settings'), b)).toBe(true);
    for (const p of ['/', '/inbox', '/new', '/agents']) expect(allowed(go(p), b)).toBe(false);
    expect(allowed({ kind: 'jump' }, b)).toBe(false);
    expect(allowed({ kind: 'tab', to: 'next' }, b)).toBe(false);
    expect(allowed({ kind: 'overlay' }, b)).toBe(true);
  });
  it('allows tab moves only on a job page', () => {
    expect(allowed({ kind: 'tab', to: 2 }, ctx({ path: '/jobs/fix-login' }))).toBe(true);
    expect(allowed({ kind: 'tab', to: 'prev' }, ctx({ path: '/jobs/fix-login/diff' }))).toBe(true);
    expect(allowed({ kind: 'tab', to: 2 }, ctx({ path: '/inbox' }))).toBe(false);
    expect(allowed({ kind: 'tab', to: 2 }, ctx({ path: '/jobs' }))).toBe(false);
  });
});

describe('tabIndex', () => {
  it('opens the n-th tab when it exists', () => {
    expect(tabIndex(1, 4, 2)).toBe(0);
    expect(tabIndex(4, 4, 0)).toBe(3);
    expect(tabIndex(5, 4, 0)).toBeUndefined();
  });
  it('moves to the previous and next tab without wrapping', () => {
    expect(tabIndex('prev', 4, 2)).toBe(1);
    expect(tabIndex('next', 4, 2)).toBe(3);
    expect(tabIndex('prev', 4, 0)).toBeUndefined();
    expect(tabIndex('next', 4, 3)).toBeUndefined();
  });
  it('starts from the first tab when none is current', () => {
    expect(tabIndex('next', 4, -1)).toBe(0);
    expect(tabIndex('prev', 4, -1)).toBeUndefined();
    expect(tabIndex('next', 0, -1)).toBeUndefined();
  });
});

describe('isMac and keyLabel', () => {
  it('reads the platform', () => {
    expect(isMac({ platform: 'MacIntel' })).toBe(true);
    expect(isMac({ platform: 'iPhone' })).toBe(true);
    expect(isMac({ userAgentData: { platform: 'macOS' }, platform: '' })).toBe(true);
    expect(isMac({ userAgentData: { platform: 'Windows' }, platform: 'MacIntel' })).toBe(false);
    expect(isMac({ platform: 'Win32' })).toBe(false);
    expect(isMac({ platform: 'Linux x86_64' })).toBe(false);
    expect(isMac({})).toBe(false);
  });
  it('writes keys for macOS', () => {
    expect(keyLabel('Mod+K', true)).toBe('⌘K');
    expect(keyLabel('Mod+Enter', true)).toBe('⌘↵');
    expect(keyLabel('Shift+drag', true)).toBe('⌥ drag');
    expect(keyLabel('g i', true)).toBe('g i');
    expect(keyLabel('?', true)).toBe('?');
  });
  it('writes keys for other systems', () => {
    expect(keyLabel('Mod+K', false)).toBe('Ctrl K');
    expect(keyLabel('Mod+Enter', false)).toBe('Ctrl ↵');
    expect(keyLabel('Shift+drag', false)).toBe('Shift drag');
    expect(keyLabel('Escape', false)).toBe('Escape');
  });
});
