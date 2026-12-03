import { describe, expect, it } from 'vitest';
import { average, axisMax, bars, overBudget, tokens } from './usage';
import type { UsageDay } from './types';

const d = (...t: number[]): UsageDay[] => t.map((tokens, i) => ({ day: `2026-12-0${i + 1}`, tokens }));

describe('tokens (R4)', () => {
  it('writes small counts as they are', () => {
    expect(tokens(0)).toBe('0');
    expect(tokens(950)).toBe('950');
  });
  it('writes thousands with k, one decimal under ten', () => {
    expect(tokens(1500)).toBe('1.5k');
    expect(tokens(2000)).toBe('2k');
    expect(tokens(34_200)).toBe('34k');
  });
  it('writes millions with M, one decimal under ten', () => {
    expect(tokens(1_200_000)).toBe('1.2M');
    expect(tokens(1_000_000)).toBe('1M');
    expect(tokens(23_400_000)).toBe('23M');
  });
  it('never shows 1000k', () => {
    expect(tokens(999_700)).toBe('1M');
  });
});

describe('axisMax (R4)', () => {
  it('is a round ceiling at or above the largest day and the budget', () => {
    expect(axisMax(412_000, 0)).toBe(500_000);
    expect(axisMax(412_000, 600_000)).toBe(1_000_000);
    expect(axisMax(180, 0)).toBe(200);
    expect(axisMax(2_100_000, 0)).toBe(2_500_000);
    expect(axisMax(500_000, 0)).toBe(500_000);
  });
  it('is 1 when there is nothing to draw', () => {
    expect(axisMax(0, 0)).toBe(1);
  });
});

describe('average (R4)', () => {
  it('is the rounded mean per day', () => {
    expect(average(d(10, 20, 31))).toBe(20);
  });
  it('is 0 for no days', () => {
    expect(average([])).toBe(0);
  });
});

describe('overBudget (R4)', () => {
  it('counts the days that reached the budget, as the daemon pauses at it', () => {
    expect(overBudget(d(100, 99, 150, 0), 100)).toBe(2);
  });
  it('is 0 without a budget', () => {
    expect(overBudget(d(100, 200), 0)).toBe(0);
  });
});

describe('bars (R4)', () => {
  it('gives each day an equal slot and a height scaled to the axis', () => {
    const b = bars(d(50, 100, 0, 25), 100, 400, 200);
    expect(b).toHaveLength(4);
    expect(b.map((x) => x.height)).toEqual([100, 200, 0, 50]);
    expect(b.map((x) => x.y)).toEqual([100, 0, 200, 150]);
    for (const [i, x] of b.entries()) {
      expect(x.x).toBeGreaterThanOrEqual(i * 100);
      expect(x.x + x.width).toBeLessThanOrEqual((i + 1) * 100);
      expect(x.width).toBeGreaterThan(0);
    }
    expect(b[1]).toMatchObject({ day: '2026-12-02', tokens: 100 });
  });
  it('draws nothing tall when the axis is 0', () => {
    expect(bars(d(5), 0, 100, 50)[0].height).toBe(0);
  });
});
