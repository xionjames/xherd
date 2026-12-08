import { describe, expect, it } from 'vitest';
import { FIXED_HINTS, HINT_MS, hintLabels, hintStart, hintStep } from './hints';

describe('hintLabels', () => {
  const dyn = (n: number) => hintLabels(Array(n).fill(undefined));
  it('uses single characters only: letters, then digits, none left for the fixed ones', () => {
    expect(dyn(0)).toEqual([]);
    const l = dyn(40);
    const given = l.filter(Boolean) as string[];
    expect(given).toHaveLength(36 - Object.keys(FIXED_HINTS).length);
    expect(given.every((x) => x.length === 1)).toBe(true);
    expect(given.slice(-3)).toEqual(['7', '8', '9']);
    expect(l.slice(given.length).every((x) => x === undefined)).toBe(true);
  });
  it('keeps the fixed letters on every page, never given to another target', () => {
    const a = hintLabels(['#/inbox', undefined, '#/settings', undefined]);
    const b = hintLabels(['#/inbox', undefined, undefined, undefined, '#/settings']);
    expect(a[0]).toBe(b[0]);
    expect(a[2]).toBe('s');
    expect(b[4]).toBe('s');
    expect(a.filter((x) => x === 's')).toHaveLength(1);
    const letters = Object.values(FIXED_HINTS);
    expect(hintLabels(Array(30).fill(undefined)).some((x) => x && letters.includes(x))).toBe(false);
  });
  it('gives a repeated fixed key to its first target only', () => {
    expect(hintLabels(['#/', '#/'])[0]).toBe('j');
    expect(hintLabels(['#/', '#/'])[1]).not.toBe('j');
  });
  it('makes unique labels', () => {
    const l = hintLabels(['#/inbox', ...Array(50).fill(undefined)]).filter(Boolean);
    expect(new Set(l).size).toBe(l.length);
  });
});

describe('hintStep', () => {
  const labels = ['a', 'b', 'c'];
  it('activates a label, either case', () => {
    const s = hintStart(labels, 0);
    expect(hintStep(s, 'b', 100)).toMatchObject({ match: 1, keep: false });
    expect(hintStep(s, 'B', 100)).toMatchObject({ match: 1, keep: false });
  });
  it('ignores a key that matches no label', () => {
    const s = hintStart(labels, 0);
    expect(hintStep(s, 'z', 100)).toEqual({ state: s, keep: true });
    expect(hintStep(s, 'Shift', 100)).toEqual({ state: s, keep: true });
  });
  it('ends on Escape and after the timeout', () => {
    const s = hintStart(labels, 0);
    expect(hintStep(s, 'Escape', 10).keep).toBe(false);
    const late = hintStep(s, 'a', HINT_MS + 1);
    expect(late.keep).toBe(false);
    expect(late.match).toBeUndefined();
    expect(hintStep(s, 'a', HINT_MS).match).toBe(0);
  });
});
