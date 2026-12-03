// Pure helpers for the Token usage page (R4).
import type { UsageDay } from './types';

function short(n: number, unit: number, suffix: string): string {
  const v = n / unit;
  return (v < 10 ? String(Math.round(v * 10) / 10) : String(Math.round(v))) + suffix;
}

/** A token count for people: `950`, `1.5k`, `34k`, `1.2M`. */
export function tokens(n: number): string {
  if (n < 1000) return String(Math.round(n));
  if (Math.round(n / 1000) < 1000) return short(n, 1000, 'k');
  return short(n, 1_000_000, 'M');
}

/** The chart's top: the smallest of 1, 2, 2.5, 5 × 10^k at or above the largest day and the budget. */
export function axisMax(max: number, budget: number): number {
  const m = Math.max(max, budget);
  if (m <= 0) return 1;
  const p = 10 ** Math.floor(Math.log10(m));
  return [1, 2, 2.5, 5, 10].map((s) => s * p).find((v) => v >= m)!;
}

/** Mean tokens per day, rounded. */
export function average(days: UsageDay[]): number {
  return days.length ? Math.round(days.reduce((s, d) => s + d.tokens, 0) / days.length) : 0;
}

/** Days that reached the daily budget (the daemon pauses jobs there); 0 without a budget. */
export function overBudget(days: UsageDay[], budget: number): number {
  return budget > 0 ? days.filter((d) => d.tokens >= budget).length : 0;
}

/** One bar per day in a `w`×`h` box: equal slots with a gap, height scaled to `max`. */
export function bars(days: UsageDay[], max: number, w: number, h: number) {
  const slot = days.length ? w / days.length : 0;
  const gap = slot * 0.2;
  return days.map((d, i) => {
    const height = max > 0 ? (Math.min(d.tokens, max) / max) * h : 0;
    return { ...d, x: i * slot + gap / 2, y: h - height, width: slot - gap, height };
  });
}
