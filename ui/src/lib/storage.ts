// Totals and selections for the Storage page (R1, R4, R5).
import type { JobUse, Size, StorageReport } from './types';

const DAY = 86_400_000;

export const sum = (sizes: Size[]): Size => ({
  bytes: sizes.reduce((a, s) => a + s.bytes, 0),
  partial: sizes.some((s) => s.partial),
});

const UNITS = ['B', 'KiB', 'MiB', 'GiB', 'TiB'];
export function human(n: number): string {
  let i = 0;
  while (n >= 1024 && i < UNITS.length - 1) { n /= 1024; i++; }
  return `${i === 0 ? n : n.toFixed(n < 10 ? 1 : 0)} ${UNITS[i]}`;
}

/** What can be deleted now: worktrees of ended jobs and unknown folders. */
export const reclaimable = (r: StorageReport): Size =>
  sum([totals(r.jobs).worktrees.size, ...r.unknown.map((f) => f.size)]);

/** Worktrees and job data of ended jobs, and worktrees of the others. */
export function totals(jobs: JobUse[]) {
  const ended = jobs.filter((j) => j.ended);
  const worktrees = ended.filter((j) => j.worktree);
  const live = jobs.filter((j) => !j.ended && j.worktree);
  return {
    worktrees: { count: worktrees.length, size: sum(worktrees.map((j) => j.size)) },
    data: { count: ended.length, size: sum(ended.map((j) => j.logs)) },
    live: { count: live.length, size: sum(live.map((j) => j.size)) },
  };
}

/** Jobs that ended more than `days` days before `now`. */
export const oldJobs = (jobs: JobUse[], days: number, now: number): JobUse[] =>
  jobs.filter((j) => j.ended && j.since < now - days * DAY);

/** Unsaved: a worktree with uncommitted or untracked files, or git could not tell. */
export function splitUnsaved(jobs: JobUse[]) {
  const unsaved = (j: JobUse) => j.worktree && j.dirty !== false;
  return { saved: jobs.filter((j) => !unsaved(j)), unsaved: jobs.filter(unsaved) };
}
