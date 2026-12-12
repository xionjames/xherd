<script lang="ts">
  // Before Mark done, Finish locally or a ship/pr approve (#296, R7): when the
  // user has uncommitted files, say so and offer to commit them. Never blocks.
  import type { Job } from '../lib/types';
  import { go } from '../lib/router.svelte';
  import { loadChanges, yourChanges } from '../lib/changes.svelte';
  import { bandText } from '../lib/changes';
  import Dialog from './Dialog.svelte';

  let { agent }: { agent: Job } = $props();
  const id = $derived(agent.id);
  let pending = $state<{ count: number; proceed: () => void } | null>(null);
  let checking = false;
  // A question about one job never runs its action on another.
  $effect(() => { void id; pending = null; });

  /** Runs `proceed`, after asking when there are files it would leave behind. */
  export async function before(proceed: () => void) {
    if (checking) return;
    checking = true;
    const asked = id;
    // Read now: the user may have just saved a file in another program.
    await loadChanges(asked);
    checking = false;
    if (id !== asked) return;
    const count = yourChanges(asked)?.files.length ?? 0;
    if (count) pending = { count, proceed };
    else proceed();
  }

  function commitFirst() {
    pending = null;
    go(`/jobs/${agent.name}`, { s: 'changes', view: 'yours' });
  }

  function carryOn() {
    const proceed = pending?.proceed;
    pending = null;
    proceed?.();
  }
</script>

{#if pending}
  <Dialog title={bandText(pending.count)} onclose={() => (pending = null)}>
    <p>They are not committed, so they are not part of the branch. If you continue they stay only in the worktree.</p>
    {#snippet actions()}
      <button class="btn ghost" onclick={carryOn}>Continue</button>
      <button class="btn primary" onclick={commitFirst}>Commit my changes first</button>
    {/snippet}
  </Dialog>
{/if}
