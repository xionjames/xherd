<script lang="ts">
  // Commit the user's own changes (#296, R3): the files (all ticked), a subject
  // and the button. Warnings ask for "Commit anyway" (R5); a failing hook shows
  // git's output (R6).
  import type { ChangesAnswer, Job } from '../lib/types';
  import { ApiError, post } from '../lib/api';
  import { upsertJob } from '../lib/store.svelte';
  import { loadChanges } from '../lib/changes.svelte';
  import { committable, defaultSubject, groupByStatus } from '../lib/changes';
  import Callout from './Callout.svelte';
  import FilePath from './FilePath.svelte';

  let { agent, set, primary, onpick }: { agent: Job; set: ChangesAnswer; primary: boolean; onpick: (path: string) => void } = $props();

  let unticked = $state<Record<string, boolean>>({});
  // Null until the user types: the default follows the ticked files.
  let typed = $state<string | null>(null);
  let busy = $state(false);
  let refusal = $state<{ code: string; message: string; for: string } | null>(null);

  const chosen = $derived(committable(set.files, unticked));
  const subject = $derived(typed ?? defaultSubject(chosen));
  const running = $derived(agent.status === 'running' || agent.status === 'queued');
  // A refusal is about one request: a different selection or subject drops it.
  const request = $derived(JSON.stringify([chosen.map((f) => f.path), subject]));
  const shown = $derived(refusal?.for === request ? refusal : null);

  async function commit(accept: boolean) {
    const sent = request;
    busy = true;
    refusal = null;
    try {
      const r = await post<{ job: Job }>(`/jobs/${agent.id}/commit-changes`, {
        files: chosen.map((f) => f.path), subject, accept,
      });
      typed = null;
      unticked = {};
      upsertJob(r.job);
    } catch (e) {
      refusal = { code: e instanceof ApiError ? e.code : '', message: (e as Error).message, for: sent };
    } finally {
      await loadChanges(agent.id);
      busy = false;
    }
  }
</script>

<section class="card" aria-label="Commit my changes">
  <div class="cb tight">
    <span class="lbl">Commit my changes · {chosen.length} of {set.files.length}</span>
    {#if set.merging}<p class="hint">A merge is in progress: choose every file it changes.</p>{/if}
    {#each groupByStatus(set.files) as g (g.label)}
      <span class="muted gl">{g.label}</span>
      <ul>
        {#each g.files as f (f.path)}
          <li>
            <input type="checkbox" aria-label="Commit {f.path}" disabled={busy || f.status === 'conflicted'}
              checked={f.status !== 'conflicted' && !unticked[f.path]}
              onchange={(e) => (unticked[f.path] = !e.currentTarget.checked)} />
            <button class="pick mono" title={f.path} onclick={() => onpick(f.path)}><FilePath path={f.path} /></button>
            {#if f.new}<span class="pill" title="Changed after the agent last stopped">new</span>{/if}
          </li>
        {/each}
      </ul>
    {/each}
    <label class="f">Subject
      <input value={subject} oninput={(e) => (typed = e.currentTarget.value)} disabled={busy} />
    </label>
    {#if shown?.code === 'needs_accept'}
      <Callout tone="info">Check before committing: {shown.message}</Callout>
    {:else if shown?.code === 'commit_failed'}
      <Callout tone="bad">Git refused the commit.</Callout>
      <pre class="mono pre out">{shown.message}</pre>
    {:else if shown}
      <Callout tone="bad">{shown.message}</Callout>
    {/if}
    {#if running}<p class="hint">The agent is {agent.status}: commit when it stops.</p>{/if}
  </div>
  <div class="cf">
    <button class="btn" class:primary disabled={busy || running || !chosen.length || !subject.trim()}
      onclick={() => commit(shown?.code === 'needs_accept')}>
      {shown?.code === 'needs_accept' ? 'Commit anyway' : 'Commit'}
    </button>
  </div>
</section>

<style>
  ul { list-style: none; margin: 0; padding: 0; }
  li { display: flex; align-items: center; gap: 8px; min-width: 0; }
  .gl { font-size: 12px; }
  .pick {
    flex: 1 1 auto; min-width: 0; padding: 4px 0; border: 0; background: none;
    color: var(--ink); font-size: 12.5px; text-align: left; cursor: pointer;
  }
  .pick:focus-visible { outline: 2px solid var(--accent); }
  .out { margin: 0; max-height: 240px; overflow: auto; font-size: 12px; }
  @media (max-width: 759px) { li { min-height: 40px; } }
</style>
