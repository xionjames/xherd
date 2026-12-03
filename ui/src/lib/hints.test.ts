import { describe, expect, it } from 'vitest';
import { HINT_MS, hintLabels, hintStart, hintStep } from './hints';

describe('hintLabels', () => {
  it('uses single letters up to 26 targets', () => {
    expect(hintLabels(0)).toEqual([]);
    expect(hintLabels(3)).toEqual(['a', 'b', 'c']);
    const l = hintLabels(26);
    expect(l).toHaveLength(26);
    expect(l.every((x) => x.length === 1)).toBe(true);
  });
  it('uses two letters above 26, capped at 676', () => {
    const l = hintLabels(27);
    expect(l).toHaveLength(27);
    expect(l[0]).toBe('aa');
    expect(l[26]).toBe('ba');
    expect(l.every((x) => x.length === 2)).toBe(true);
    expect(hintLabels(1000)).toHaveLength(676);
  });
  it('makes unique labels, none a prefix of another', () => {
    for (const n of [5, 26, 27, 100, 676]) {
      const l = hintLabels(n);
      expect(new Set(l).size).toBe(l.length);
      for (const a of l) for (const b of l) if (a !== b) expect(b.startsWith(a)).toBe(false);
    }
  });
});

describe('hintStep', () => {
  it('activates a single-letter label', () => {
    const s = hintStart(hintLabels(3), 0);
    expect(hintStep(s, 'b', 100)).toMatchObject({ match: 1, keep: false });
    expect(hintStep(s, 'B', 100)).toMatchObject({ match: 1, keep: false });
  });
  it('ignores a key that matches no label', () => {
    const s = hintStart(hintLabels(3), 0);
    const r = hintStep(s, 'z', 100);
    expect(r).toEqual({ state: s, keep: true });
    expect(hintStep(s, 'Shift', 100)).toEqual({ state: s, keep: true });
  });
  it('waits for the second letter and restarts the timeout', () => {
    const s = hintStart(hintLabels(30), 0);
    const r = hintStep(s, 'b', 3000);
    expect(r.keep).toBe(true);
    expect(r.match).toBeUndefined();
    expect(r.state.typed).toBe('b');
    expect(r.state.until).toBe(3000 + HINT_MS);
    // Past the first window, still inside the restarted one.
    expect(hintStep(r.state, 'a', 3000 + HINT_MS)).toMatchObject({ match: 26, keep: false });
    // A second letter that completes no label is ignored.
    expect(hintStep(r.state, 'z', 3500)).toMatchObject({ keep: true, state: r.state });
  });
  it('ends on Escape and after the timeout', () => {
    const s = hintStart(hintLabels(3), 0);
    expect(hintStep(s, 'Escape', 10).keep).toBe(false);
    const late = hintStep(s, 'a', HINT_MS + 1);
    expect(late.keep).toBe(false);
    expect(late.match).toBeUndefined();
    expect(hintStep(s, 'a', HINT_MS).match).toBe(0);
  });
});
