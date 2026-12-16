import { describe, expect, it } from 'vitest';
import { oldJobs, splitUnsaved, sum, totals } from './storage';
import type { JobUse } from './types';

const DAY = 86_400_000;

function job(name: string, over: Partial<JobUse> = {}): JobUse {
  return {
    job: name, name, status: 'done', repo: null, path: null, worktree: true,
    size: { bytes: 100, partial: false }, logs: { bytes: 10, partial: false },
    since: 0, dirty: false, notOnOrigin: 0, noOrigin: false, ended: true, ...over,
  };
}
const names = (js: JobUse[]) => js.map((j) => j.name);

describe('sum', () => {
  it('is partial when any part is', () => {
    expect(sum([{ bytes: 1, partial: false }, { bytes: 2, partial: true }])).toEqual({ bytes: 3, partial: true });
    expect(sum([])).toEqual({ bytes: 0, partial: false });
  });
});

describe('totals', () => {
  it('adds up ended worktrees, ended job data and live worktrees', () => {
    const t = totals([
      job('a'),
      job('gone', { worktree: false, size: { bytes: 0, partial: false } }),
      job('live', { ended: false, status: 'running', size: { bytes: 7, partial: true } }),
    ]);
    expect(t.worktrees).toEqual({ count: 1, size: { bytes: 100, partial: false } });
    expect(t.data).toEqual({ count: 2, size: { bytes: 20, partial: false } });
    expect(t.live).toEqual({ count: 1, size: { bytes: 7, partial: true } });
  });
});

describe('oldJobs', () => {
  it('takes ended jobs that ended more than N days ago', () => {
    const now = 100 * DAY;
    const jobs = [
      job('older', { since: 10 * DAY - 1 }),
      job('boundary', { since: 10 * DAY }),
      job('live', { since: 0, ended: false }),
      job('gone', { since: 0, worktree: false }),
    ];
    expect(names(oldJobs(jobs, 90, now))).toEqual(['older', 'gone']);
  });
});

describe('splitUnsaved', () => {
  it('counts a dirty or unknown worktree as unsaved', () => {
    const { saved, unsaved } = splitUnsaved([
      job('clean'),
      job('dirty', { dirty: true }),
      job('unknown', { dirty: null }),
      job('gone', { worktree: false, dirty: null }),
    ]);
    expect(names(saved)).toEqual(['clean', 'gone']);
    expect(names(unsaved)).toEqual(['dirty', 'unknown']);
  });
});
