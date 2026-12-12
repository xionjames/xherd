// The "Your changes" set of each job (#296, R2), read on demand and shared by
// the job page's band and the Changes panel. Never fetched on a device (R9).
import { get } from './api';
import { app } from './store.svelte';
import type { ChangesAnswer } from './types';

const sets = $state<Record<string, ChangesAnswer>>({});
// The newest request of each job wins: an older answer may arrive later.
const latest: Record<string, number> = {};

export function yourChanges(jobId: string): ChangesAnswer | undefined {
  return sets[jobId];
}

export async function loadChanges(jobId: string): Promise<void> {
  if (app.device) return;
  const n = (latest[jobId] = (latest[jobId] ?? 0) + 1);
  try {
    const r = await get<ChangesAnswer>(`/jobs/${encodeURIComponent(jobId)}/changes`);
    if (latest[jobId] === n) sets[jobId] = r;
  } catch {
    // No worktree (removed, or not made yet): there is nothing to offer.
    if (latest[jobId] === n) delete sets[jobId];
  }
}
