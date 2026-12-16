// "Your changes" (#296): the worktree's uncommitted files the user may commit.
import type { Job, YourChange } from './types';

const GROUPS: [YourChange['status'], string][] = [
  ['conflicted', 'Conflicted'],
  ['modified', 'Modified'],
  ['added', 'Added'],
  ['deleted', 'Deleted'],
];

export function groupByStatus(files: YourChange[]): { label: string; files: YourChange[] }[] {
  return GROUPS.map(([status, label]) => ({ label, files: files.filter((f) => f.status === status) }))
    .filter((g) => g.files.length);
}

/** What a commit would take: everything not unticked. A conflicted file is refused by the daemon (R4). */
export function committable(files: YourChange[], unticked: Record<string, boolean>): YourChange[] {
  return files.filter((f) => f.status !== 'conflicted' && !unticked[f.path]);
}

/** The subject offered for the chosen files (R3). */
export function defaultSubject(files: YourChange[]): string {
  if (!files.length) return '';
  return files.length === 1 ? `Update ${files[0].path}` : `Update ${files.length} files`;
}

/** Approving these gates sends the branch out, so uncommitted files would be left behind (R7). */
export function offersCommitFirst(g: Job['gate']): boolean {
  return g?.kind === 'docs' && (g.role === 'ship' || g.role === 'pr');
}

/** How many of the `n` uncommitted files to report as changed outside xherd: none while the agent may still be working. */
export function changedOutside(job: Job, n: number): number {
  const working = job.status === 'running' || job.status === 'queued' || job.status === 'blocked' || !!job.backgroundTasks;
  return job.worktreeRemovedAt || working ? 0 : n;
}

export function bandText(n: number): string {
  return `${n} file${n === 1 ? '' : 's'} changed outside xherd`;
}
