<script lang="ts" module>
  export interface PreviewRow { id: string; label: string; agent?: string; wait: string | null }
</script>

<script lang="ts">
  // The stages a new job will go through, the agent's initials under each, and
  // a hand on the stages that wait for you (the reason is its title).
  import Icon from './Icon.svelte';
  import { initials } from '../lib/jobs';
  let { rows }: { rows: PreviewRow[] } = $props();
</script>

{#if rows.length}
  <ol class="fpv" aria-label="Stages of this flow">
    {#each rows as r (r.id)}
      <li class="stc" title={r.wait ?? undefined}>
        <span class="stp" class:now={r.wait}>{r.label}{#if r.wait}<span aria-hidden="true"> <Icon name="handSolid" size={12} solid /></span><span class="sr-only"> (waits for you: {r.wait})</span>{/if}</span>
        <i>{initials(r.agent)}</i>
      </li>
    {/each}
  </ol>
{:else}
  <span class="muted">no stages</span>
{/if}

<style>
  .fpv { display: flex; flex-wrap: wrap; gap: 4px; row-gap: 8px; align-items: flex-start; margin: 0; padding: 0; list-style: none; }
  .sr-only { position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%); white-space: nowrap; }
</style>
