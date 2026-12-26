<script lang="ts">
  // Floating way back up: the decision buttons of a gate are at the top of a long page.
  import Icon from './Icon.svelte';

  let y = $state(0);
  function up() {
    scrollTo({ top: 0, behavior: matchMedia('(prefers-reduced-motion: reduce)').matches ? 'auto' : 'smooth' });
  }
</script>

<svelte:window bind:scrollY={y} />

{#if y > 200}
  <button type="button" class="btn icon totop" aria-label="Back to top" title="Back to top" onclick={up}><Icon name="up" size={18} /></button>
{/if}

<style>
  /* Above a sticky save bar; under dialogs, sheets and popovers. */
  :global(.x) .totop { position: fixed; z-index: 20; right: 16px; bottom: calc(76px + env(safe-area-inset-bottom, 0px)); width: 40px; height: 40px; border-radius: 50%; box-shadow: var(--shadow); }
</style>
