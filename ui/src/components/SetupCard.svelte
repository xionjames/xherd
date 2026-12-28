<script lang="ts">
  // Copy and setup before the agent starts (#340, R8, R10): the current step,
  // the failed step's output with Retry, and the entries that were skipped.
  import Panel from './Panel.svelte';
  import Callout from './Callout.svelte';
  import Icon from './Icon.svelte';
  import type { Job } from '../lib/types';

  let { job, onretry }: { job: Job; onretry: () => void } = $props();
  const s = $derived(job.setup);
  const step = $derived(s?.step === 'copy' ? 'Copying files' : s?.step);
  // A queued job was retried: its failure is old until setup starts again.
  const failed = $derived(s?.state === 'failed' && job.status !== 'queued');
</script>

{#snippet retry()}
  <button class="btn" onclick={onretry}><Icon name="play" />Retry</button>
{/snippet}

{#if s && (s.state === 'running' || failed || s.warnings?.length)}
  <div class="stack setup">
    {#if s.state === 'running' || failed}
      <Panel title={failed ? 'Setup failed' : 'Setting up the worktree'}
        hint={failed ? 'The agent did not start. Retry copies the files and runs the commands again, as the profile is now.' : 'The agent starts when every step has succeeded.'}
        foot={failed && job.status === 'error' ? retry : undefined}>
        {#if step}<div>Step {s.index} of {s.total}: <span class="mono wrap-any">{step}</span></div>{/if}
        {#if failed && s.output}<pre class="mono output">{s.output}</pre>{/if}
      </Panel>
    {/if}
    {#if s.warnings?.length}
      <Callout tone="info">{#each s.warnings as w}<div class="wrap-any">{w}</div>{/each}</Callout>
    {/if}
  </div>
{/if}

<style>
  /* The tab's panel below brings its own top padding. */
  .setup { padding-bottom: 0; }
  .output { margin: 8px 0 0; max-height: 40vh; overflow: auto; white-space: pre-wrap; word-break: break-all; }
</style>
