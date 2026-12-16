<script lang="ts">
  // Storage (R1..R9): what jobs and xherd's own data take on disk, and the bulk
  // cleanup of ended jobs and unknown folders. The cleanup runs in the daemon in
  // the background; this page polls it.
  import { get, post } from '../lib/api';
  import { showError } from '../lib/errors.svelte';
  import { ago } from '../lib/format';
  import { oldJobs, splitUnsaved, sum, totals } from '../lib/storage';
  import type { CleanupRun, JobUse, Size, StorageReport } from '../lib/types';
  import Panel from './Panel.svelte';
  import Dialog from './Dialog.svelte';
  import Callout from './Callout.svelte';

  type Action = 'worktrees' | 'delete' | 'folders';

  let report = $state<StorageReport | null>(null);
  let loading = $state(false);
  let days = $state<number | null>(90);
  // What the open dialog is about, taken when it opened.
  let confirm = $state<{ action: Action; jobs: JobUse[]; folders: StorageReport['unknown']; days: number } | null>(null);
  let include = $state(false);
  let run = $state<CleanupRun | null>(null);
  let shownRun = $state(0);

  const units = ['B', 'KiB', 'MiB', 'GiB', 'TiB'];
  function human(n: number): string {
    let i = 0;
    while (n >= 1024 && i < units.length - 1) { n /= 1024; i++; }
    return `${i === 0 ? n : n.toFixed(n < 10 ? 1 : 0)} ${units[i]}`;
  }
  const size = (s: Size) => (s.partial ? `at least ${human(s.bytes)}` : human(s.bytes));
  const plural = (n: number, one: string) => `${n} ${one}${n === 1 ? '' : 's'}`;

  const jobs = $derived(report?.jobs ?? []);
  const all = $derived(totals(jobs));
  const bars = $derived([
    { label: 'Worktrees', ...all.worktrees },
    { label: 'Job data', ...all.data },
  ]);
  const scale = $derived(Math.max(1, ...bars.map((b) => b.size.bytes)));
  const unknown = $derived(report?.unknown ?? []);
  const validDays = $derived(days != null && days >= 0);
  const oldCount = $derived(days != null && days >= 0 ? oldJobs(jobs, days, Date.now()).length : 0);

  const split = $derived(splitUnsaved(confirm?.jobs ?? []));
  const chosen = $derived(include ? (confirm?.jobs ?? []) : split.saved);
  const chosenFolders = $derived(confirm?.folders ?? []);
  const items = $derived(chosen.length + chosenFolders.length);
  const freed = $derived(sum([
    ...chosen.map((j) => j.size),
    ...(confirm?.action === 'delete' ? chosen.map((j) => j.logs) : []),
    ...chosenFolders.map((f) => f.size),
  ]));

  const running = $derived(!!run && run.finishedAt == null);
  const busy = $derived(running || loading);
  const settled = $derived(run?.items.filter((i) => i.state === 'done' || i.state === 'failed').length ?? 0);
  const failed = $derived(run?.finishedAt != null && run.startedAt === shownRun ? run.items.filter((i) => i.state === 'failed') : []);

  async function load() {
    loading = true;
    try {
      report = await get<StorageReport>('/storage');
      if (report.cleanup) {
        run = report.cleanup;
        if (run.finishedAt == null) { shownRun = run.startedAt; poll(); }
      }
    } catch (e) {
      showError('Could not measure the storage', e);
    } finally {
      loading = false;
    }
  }

  function ask(action: Action) {
    const ended = jobs.filter((j) => j.ended);
    include = false;
    confirm = {
      action,
      jobs: action === 'worktrees' ? ended.filter((j) => j.worktree)
        : action === 'delete' ? oldJobs(jobs, days!, Date.now())
        : [],
      folders: action === 'folders' ? unknown : [],
      days: days ?? 0,
    };
  }

  let timer: ReturnType<typeof setTimeout> | undefined;
  function poll() {
    clearTimeout(timer);
    timer = setTimeout(async () => {
      try {
        const r = await get<{ cleanup: CleanupRun | null }>('/storage/cleanup');
        run = r.cleanup;
      } catch (e) {
        showError('Could not read the cleanup', e);
      }
      if (run && run.finishedAt == null) poll();
      else await load();
    }, 2000);
  }
  $effect(() => () => clearTimeout(timer));

  async function start() {
    const ids = chosen.map((j) => j.job);
    const body = {
      worktrees: confirm?.action === 'worktrees' ? ids : [],
      delete: confirm?.action === 'delete' ? ids : [],
      folders: chosenFolders.map((f) => f.path),
      keepUnsaved: !include,
    };
    confirm = null;
    try {
      run = (await post<{ cleanup: CleanupRun }>('/storage/cleanup', body)).cleanup;
      shownRun = run.startedAt;
      poll();
    } catch (e) {
      showError('Could not start the cleanup', e);
    }
  }

  $effect(() => { load(); });
</script>

<div class="secs">
  {#if report?.timedOut}<Callout tone="info">Measuring took too long: some sizes are partial (shown as "at least").</Callout>{/if}
  {#if failed.length}
    <Callout tone="bad">
      <p>{plural(failed.length, 'item')} could not be cleaned up:</p>
      <ul>{#each failed as i (i.kind + i.target)}<li><b>{i.label}</b>: {i.message ?? i.code}</li>{/each}</ul>
    </Callout>
  {/if}
  {#if running && run}
    <Callout tone="info">Cleaning up: {settled} of {run.items.length} done. It runs in xherd; you can leave this page.</Callout>
  {/if}

  <Panel title="Ended jobs" hint={report ? `Done and cancelled jobs. Measured ${ago(report.measuredAt)}.` : 'Done and cancelled jobs.'}>
    {#snippet head()}<button class="btn sm" disabled={loading} onclick={load}>{loading ? 'Measuring…' : 'Refresh'}</button>{/snippet}
    {#if !report}
      <p class="empty">{loading ? 'Measuring…' : 'Not measured.'}</p>
    {:else}
      <div class="bars">
        {#each bars as b (b.label)}
          <span>{b.label}</span>
          <span class="hint num">{size(b.size)} · {plural(b.count, 'job')}</span>
          <div class="track" aria-hidden="true"><span style="width:{(b.size.bytes / scale) * 100}%"></span></div>
        {/each}
      </div>
      <p class="hint">Worktrees of jobs not ended: {size(all.live.size)} ({plural(all.live.count, 'job')}). They cannot be removed here.</p>
      <div class="row">
        <button class="btn primary" disabled={busy || !all.worktrees.count} onclick={() => ask('worktrees')}>Delete worktrees…</button>
        <span class="hint">Branches, job records and job data stay.</span>
      </div>
      <div class="row">
        <span>Jobs ended more than</span>
        <input type="number" min="0" style="width:6em" bind:value={days} aria-label="Days" />
        <span>days ago</span>
        <button class="btn" disabled={busy || !oldCount} onclick={() => ask('delete')}>Delete old jobs…</button>
        <span class="hint">{validDays ? plural(oldCount, 'job') : 'Enter a number of days.'}</span>
      </div>
    {/if}
  </Panel>

  {#if unknown.length}
    <Panel title="Unknown folders" hint="Folders under the worktrees folder that no job points to.">
      <div class="row">
        <span class="grow">{plural(unknown.length, 'folder')} · <span class="num">{size(sum(unknown.map((f) => f.size)))}</span></span>
        <button class="btn" disabled={busy} onclick={() => ask('folders')}>Delete folders…</button>
      </div>
    </Panel>
  {/if}

  {#if report}
    <Panel title="xherd data">
      <p class="muted wrap-any">Data folder: <span class="mono">{report.data.root}</span></p>
      <dl class="kv">
        <dt>Database</dt><dd class="num">{size(report.data.database)}</dd>
        <dt>Backups</dt><dd class="num">{size(report.data.backups)}</dd>
        <dt>Chat logs</dt><dd class="num">{size(report.data.chat)}</dd>
        <dt>Action logs</dt><dd class="num">{size(report.data.actionLogs)}</dd>
        <dt>Other</dt><dd class="num">{size(report.data.other)}</dd>
        <dt>Repo clones</dt><dd class="num">{size(report.repos.size)} <span class="hint mono wrap-any">{report.repos.path}</span></dd>
      </dl>
    </Panel>
  {/if}
</div>

{#if confirm}
  {@const title = confirm.action === 'worktrees' ? 'Delete worktrees' : confirm.action === 'delete' ? 'Delete old jobs' : 'Delete unknown folders'}
  <Dialog {title} onclose={() => (confirm = null)}>
    {#if confirm.action === 'worktrees'}
      <p>Remove the worktrees of <b>{plural(chosen.length, 'ended job')}</b>, freeing {size(freed)}.</p>
      <p>Lost: the worktree folders, with the spec documents and the files git ignores (build output, local <span class="mono">.env</span>). Branches, job records and job data stay.</p>
    {:else if confirm.action === 'delete'}
      <p>Delete <b>{plural(chosen.length, 'job')}</b> ended more than {plural(confirm.days, 'day')} ago, freeing {size(freed)}.</p>
      <p>Lost: each job's record, approvals, chat and action logs, and its worktree with the spec documents and the files git ignores. They also leave the Time page's per-ticket delivery figures. The branches, the work log and budgets stay.</p>
    {:else}
      <p>Delete <b>{plural(chosenFolders.length, 'folder')}</b> with everything in them, freeing {size(freed)}.</p>
      <ul>{#each chosenFolders as f (f.path)}<li class="mono wrap-any">{f.path}</li>{/each}</ul>
    {/if}
    {#if split.unsaved.length}
      <p>{include ? '⚠ Included, their unsaved work will be lost' : 'Skipped, they have unsaved work'} (uncommitted or untracked files, or git could not tell):</p>
      <ul>{#each split.unsaved as j (j.job)}<li class="wrap-any"><b>{j.name}</b></li>{/each}</ul>
      <label class="f chk"><input type="checkbox" bind:checked={include} />Include them</label>
    {/if}
    <p><b>This cannot be undone.</b></p>
    {#snippet actions()}
      <button class="btn" onclick={() => (confirm = null)}>Cancel</button>
      <button class="btn primary" disabled={!items || busy} onclick={start}>{title}</button>
    {/snippet}
  </Dialog>
{/if}

<style>
  .bars { display: grid; grid-template-columns: minmax(0, 1fr) auto; gap: 4px 12px; }
  .track { grid-column: 1 / -1; height: 8px; margin-bottom: 8px; border-radius: 4px; background: var(--pen-2); overflow: hidden; }
  .track span { display: block; height: 100%; background: var(--accent); }
</style>
