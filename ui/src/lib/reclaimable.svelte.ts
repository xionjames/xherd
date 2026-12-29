// What the Storage page can delete now, for the top bar. Measuring walks every
// worktree, so the bar asks rarely and the Storage page shares each report it gets.
import { get } from './api';
import { reclaimable } from './storage';
import type { Size, StorageReport } from './types';

const HOUR = 3_600_000;

export const reclaim = $state<{ size: Size | null }>({ size: null });

export function noteReport(report: StorageReport) {
  reclaim.size = reclaimable(report);
}

/** Measure now and then hourly; returns the stop function. */
export function watchReclaimable() {
  const measure = () => get<StorageReport>('/storage').then(noteReport).catch((e) => console.error('storage', e));
  measure();
  const timer = setInterval(measure, HOUR);
  return () => clearInterval(timer);
}
