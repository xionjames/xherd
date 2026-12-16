// Totals and selections for the Storage page (R1, R4, R5).
import type { JobUse, Size } from './types';

const DAY = 86_400_000;

export const sum = (sizes: Size[]): Size => ({
  bytes: sizes.reduce((a, s) => a + s.bytes, 0),
  partial: sizes.some((s) => s.partial),
});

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
