<script lang="ts">
  // The diff of two texts with a few lines around each change; the rest opens
  // on request, as in the Changes tab.
  import DiffLines from './DiffLines.svelte';
  import { expand, hunkDiff, sourceLines, STEP, type Reveal } from '../lib/diff';

  let { before, after }: { before: string; after: string } = $props();
  const diff = $derived(hunkDiff(before, after));
  const src = $derived(sourceLines(after));
  let reveal = $state<Record<number, Reveal>>({});
  // Gap ids belong to one pair of texts.
  $effect(() => { void before; void after; reveal = {}; });

  function more(gap: number, side: 'up' | 'down') {
    const r = reveal[gap] ?? { up: 0, down: 0 };
    reveal[gap] = { up: r.up + (side === 'up' ? STEP : 0), down: r.down + (side === 'down' ? STEP : 0) };
  }
</script>

{#if diff.lines.length}
  <DiffLines lines={expand(diff, src, reveal)} onexpand={more} />
{:else}
  <p class="hint">No changes.</p>
{/if}
