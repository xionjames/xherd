// The "Your changes" set of each job (#296, R2), read on demand and shared by
// the job page's band and the Changes panel. Never fetched on a device (R9).
import { get } from './api';
import { app } from './store.svelte';
import type { ChangesAnswer } from './types';

const sets = $state<Record<string, ChangesAnswer>>({});
// The newest request of each job wins: an older answer may arrive later.
const latest: Record<string, Promise<void>> = {};

export function yourChanges(jobId: string): ChangesAnswer | undefined {
  return sets[jobId];
}

/** Resolves once the newest answer is in, also when a later call overtook this one. */
export function loadChanges(jobId: string): Promise<void> {
  if (app.device) return Promise.resolve();
  const request: Promise<void> = get<ChangesAnswer>(`/jobs/${encodeURIComponent(jobId)}/changes`).then(
    (r) => {
      if (latest[jobId] !== request) return latest[jobId];
      sets[jobId] = r;
    },
    () => {
      if (latest[jobId] !== request) return latest[jobId];
      // No worktree (removed, or not made yet): there is nothing to offer.
      delete sets[jobId];
    },
  );
  return (latest[jobId] = request);
}
