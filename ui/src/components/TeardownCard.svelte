<script lang="ts">
  // Teardown before the worktree is removed (#362, R3-R5): the current step,
  // the failed step's output with the two ways on, and a removal that failed.
  import Panel from './Panel.svelte';
  import Callout from './Callout.svelte';
  import Dialog from './Dialog.svelte';
  import Icon from './Icon.svelte';
  import { app } from '../lib/store.svelte';
  import type { Job } from '../lib/types';

  let { job, onremove }: { job: Job; onremove: (skipTeardown: boolean) => void } = $props();
  const t = $derived(job.teardown);
  const running = $derived(t?.state === 'running');
  const failed = $derived(t?.state === 'failed');
  // Succeeded, but the worktree could not be removed afterwards.
  const removalError = $derived(t?.state === 'done' ? t.output : undefined);
  let confirm = $state(false);
  $effect(() => { void job.id; confirm = false; });
</script>

{#snippet choices()}
  {#if failed}<button class="btn" onclick={() => onremove(false)}><Icon name="play" />Run teardown again</button>{/if}
  <button class="btn danger" onclick={() => (confirm = true)}>Remove without teardown…</button>
{/snippet}

{#if t && (running || failed || removalError || t.warnings?.length)}
  <div class="stack teardown">
    {#if running || failed}
      <Panel title={failed ? 'Teardown failed' : 'Tearing down the worktree'}
        hint={failed ? 'The worktree is kept. Running teardown again runs every command again, as the profile is now.' : 'The worktree is removed when every step has succeeded.'}
        foot={app.device ? undefined : choices}>
        {#if t.step}<div>Step {t.index} of {t.total}: <span class="mono wrap-any">{t.step}</span></div>{/if}
        {#if failed && t.output}<pre class="mono output">{t.output}</pre>{/if}
      </Panel>
    {/if}
    {#if removalError}
      <Callout tone="info"><div class="wrap-any">Teardown succeeded, but the worktree could not be removed: {removalError}</div></Callout>
    {/if}
    {#if t.warnings?.length}
      <Callout tone="info">{#each t.warnings as w}<div class="wrap-any">{w}</div>{/each}</Callout>
    {/if}
  </div>
{/if}

{#if confirm && (running || failed)}
  <Dialog title="Remove the worktree of {job.name} without teardown?" onclose={() => (confirm = false)}>
    <p>{running ? 'The running command is stopped. ' : ''}What teardown would have removed, such as a database, stays. Uncommitted changes and the spec documents in <span class="mono">.xherd/</span> are deleted. The branch <span class="mono">{job.branch}</span> is kept.</p>
    {#snippet actions()}
      <button class="btn ghost" onclick={() => (confirm = false)}>Keep it</button>
      <button class="btn danger" onclick={() => { confirm = false; onremove(true); }}>Remove without teardown</button>
    {/snippet}
  </Dialog>
{/if}

<style>
  /* The tab's panel below brings its own top padding. */
  .teardown { padding-bottom: 0; }
  .output { margin: 8px 0 0; max-height: 40vh; overflow: auto; white-space: pre-wrap; word-break: break-all; }
</style>
