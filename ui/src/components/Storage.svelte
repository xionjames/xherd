<script lang="ts">
  // Storage (R1..R9, S1, S2): what jobs and xherd's own data take on disk, and
  // a cleanup of ended jobs' worktrees, ended jobs and unknown folders. The
  // cleanup runs in the daemon in the background; this page polls it.
  import { get, post } from '../lib/api';
  import { showError } from '../lib/errors.svelte';
  import { ago, STATUS_LABEL } from '../lib/format';
  import type { CleanupRun, JobUse, Size, StorageReport } from '../lib/types';
  import Panel from './Panel.svelte';
  import Seg from './Seg.svelte';
  import Dialog from './Dialog.svelte';
  import Callout from './Callout.svelte';

  type Choice = 'keep' | 'worktree' | 'delete';
  const DAY = 86_400_000;

  let report = $state<StorageReport | null>(null);
  let loading = $state(false);
  let choice = $state<Record<string, Choice>>({});
  let folders = $state<string[]>([]);
  let days = $state(30);
  let confirming = $state(false);
  let run = $state<CleanupRun | null>(null);
  let shownRun = $state(0);

  const units = ['B', 'KiB', 'MiB', 'GiB', 'TiB'];
  function human(n: number): string {
    let i = 0;
    while (n >= 1024 && i < units.length - 1) { n /= 1024; i++; }
    return `${i === 0 ? n : n.toFixed(n < 10 ? 1 : 0)} ${units[i]}`;
  }
  const size = (s: Size) => (s.partial ? `at least ${human(s.bytes)}` : human(s.bytes));
  const sum = (xs: Size[]): Size => ({ bytes: xs.reduce((a, s) => a + s.bytes, 0), partial: xs.some((s) => s.partial) });

  const jobs = $derived(report?.jobs ?? []);
  const onDisk = $derived(jobs.filter((j) => j.worktree));
  const total = $derived(sum(onDisk.map((j) => j.size)));
  const pick = (j: JobUse): Choice => choice[j.job] ?? 'keep';
  const picked = $derived(jobs.filter((j) => j.ended && pick(j) !== 'keep'));
  const pickedFolders = $derived((report?.unknown ?? []).filter((f) => folders.includes(f.path)));
  const freed = $derived(sum([...picked.map((j) => j.size), ...pickedFolders.map((f) => f.size)]));
  const count = $derived(picked.length + pickedFolders.length);
  const running = $derived(!!run && run.finishedAt == null);
  const failed = $derived(run?.finishedAt != null && run.startedAt === shownRun ? run.items.filter((i) => i.state === 'failed') : []);

  /** What a removal would lose (R3). */
  function warnings(j: JobUse): string[] {
    if (!j.worktree) return [];
    const w: string[] = [];
    if (j.dirty) w.push('uncommitted changes');
    if (j.noOrigin) w.push('no origin');
    else if (j.notOnOrigin) w.push(`${j.notOnOrigin} commit${j.notOnOrigin > 1 ? 's' : ''} not on origin`);
    if (j.dirty == null || (j.notOnOrigin == null && !j.noOrigin)) w.push('git could not tell what is unsaved');
    return w;
  }
  const options = (j: JobUse) => [
    { value: 'keep' as Choice, label: 'Keep' },
    ...(j.worktree ? [{ value: 'worktree' as Choice, label: 'Worktree' }] : []),
    { value: 'delete' as Choice, label: 'Delete job' },
  ];
  const WHAT: Record<Choice, string> = { keep: '', worktree: 'remove the worktree (branch and job stay)', delete: 'delete the job (worktree, record and logs; the branch stays)' };

  async function load() {
    loading = true;
    try {
      report = await get<StorageReport>('/storage');
      choice = {};
      folders = folders.filter((p) => report!.unknown.some((f) => f.path === p));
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

  function selectOld() {
    const before = Date.now() - days * DAY;
    const next = { ...choice };
    for (const j of jobs) if (j.ended && j.worktree && j.since < before && pick(j) === 'keep') next[j.job] = 'worktree';
    choice = next;
  }
  function toggleFolder(path: string, on: boolean) {
    folders = on ? [...folders, path] : folders.filter((p) => p !== path);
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
    confirming = false;
    const body = {
      worktrees: picked.filter((j) => pick(j) === 'worktree').map((j) => j.job),
      delete: picked.filter((j) => pick(j) === 'delete').map((j) => j.job),
      folders: pickedFolders.map((f) => f.path),
    };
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
      <p>{failed.length} item{failed.length > 1 ? 's' : ''} could not be cleaned up:</p>
      <ul>{#each failed as i (i.kind + i.target)}<li><b>{i.label}</b>: {i.message ?? i.code}</li>{/each}</ul>
    </Callout>
  {/if}
  {#if running && run}
    <Panel title="Cleaning up" hint="Runs in xherd; you can leave this page." flush>
      <ul class="list">
        {#each run.items as i (i.kind + i.target)}
          <li><div class="row"><span class="grow wrap-any">{i.label}</span><span class="hint">{i.kind === 'worktree' ? 'worktree' : i.kind === 'delete' ? 'delete job' : 'folder'}</span>
            <span class="pill {i.state === 'failed' ? 'halt' : i.state === 'running' ? 'live' : i.state === 'done' ? 'done' : ''}">{i.state === 'done' ? '✓ done' : i.state === 'failed' ? '✕ failed' : i.state}</span></div></li>
        {/each}
      </ul>
    </Panel>
  {/if}

  <Panel title="Jobs" hint={report ? `Worktrees on disk: ${size(total)}. Measured ${ago(report.measuredAt)}.` : 'Worktrees on disk, largest first.'} flush>
    {#snippet head()}<button class="btn sm" disabled={loading} onclick={load}>{loading ? 'Measuring…' : 'Refresh'}</button>{/snippet}
    {#if !report}
      <div class="cb"><p class="empty">{loading ? 'Measuring…' : 'Not measured.'}</p></div>
    {:else if !jobs.length}
      <div class="cb"><p class="empty">No job has a worktree on disk.</p></div>
    {:else}
      <div class="cb tight">
        <div class="row">
          <span>Remove worktrees of jobs ended more than</span>
          <span class="unit" style="width:9em"><input type="number" min="0" bind:value={days} aria-label="Days" /><span>days</span></span>
          <span>ago</span>
          <button class="btn sm" disabled={running} onclick={selectOld}>Select</button>
        </div>
      </div>
      <ul class="list">
        {#each jobs as j (j.job)}
          {@const w = warnings(j)}
          <li>
            <div class="row">
              <span class="grow wrap-any"><b>{j.name}</b> <span class="hint">{j.repo ?? ''}</span></span>
              <span class="pill">{STATUS_LABEL[j.status]}</span>
              <span class="hint num">{j.worktree ? size(j.size) : `no worktree · logs ${size(j.size)}`} · {j.ended ? 'ended' : 'active'} {ago(j.since)}</span>
            </div>
            {#if j.ended}
              <div class="row">
                <Seg label={`What to do with ${j.name}`} options={options(j)} value={pick(j)} onchange={(v) => (choice = { ...choice, [j.job]: v })} />
                {#if w.length}<span class="hint">⚠ {w.join(', ')}</span>{/if}
              </div>
            {:else}
              <span class="hint">Not done or cancelled: nothing to remove.</span>
            {/if}
          </li>
        {/each}
      </ul>
    {/if}
  </Panel>

  {#if report?.unknown.length}
    <Panel title="Unknown folders" hint="Folders under the worktrees folder that no job points to." flush>
      <ul class="list">
        {#each report.unknown as f (f.path)}
          <li><div class="row">
            <label class="f chk grow wrap-any"><input type="checkbox" checked={folders.includes(f.path)} disabled={running} onchange={(e) => toggleFolder(f.path, e.currentTarget.checked)} /><span class="mono">{f.path}</span></label>
            <span class="hint num">{size(f.size)}</span>
          </div></li>
        {/each}
      </ul>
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

  {#if report}
    <div class="row end">
      <span class="hint">{count ? `${count} selected · frees ${size(freed)}` : 'Nothing selected.'}</span>
      <button class="btn primary" disabled={!count || running} onclick={() => (confirming = true)}>Clean up…</button>
    </div>
  {/if}
</div>

{#if confirming}
  <Dialog title="Clean up" onclose={() => (confirming = false)}>
    <p>This frees {size(freed)}. It cannot be undone.</p>
    <ul>
      {#each picked as j (j.job)}
        {@const w = warnings(j)}
        <li><b>{j.name}</b>: {WHAT[pick(j)]}{#if w.length}. <b>⚠ Lost: {w.join(', ')}</b>{/if}</li>
      {/each}
      {#each pickedFolders as f (f.path)}<li><span class="mono wrap-any">{f.path}</span>: delete the folder</li>{/each}
    </ul>
    {#snippet actions()}
      <button class="btn" onclick={() => (confirming = false)}>Cancel</button>
      <button class="btn primary" onclick={start}>Clean up {count} item{count > 1 ? 's' : ''}</button>
    {/snippet}
  </Dialog>
{/if}
