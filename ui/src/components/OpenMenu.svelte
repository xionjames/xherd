<script lang="ts">
  // Open in… for a job's worktree, or for one of its files when `path` is given
  // (R-701, R-702, R-706, R-707, R-709): links that work because the workspace
  // has the same path on this computer; the browser opens them. A `run` entry
  // (the file manager) is a button: the daemon opens it, only for a request
  // from this computer.
  import { get, post } from '../lib/api';
  import { showError } from '../lib/errors.svelte';
  import { href } from '../lib/router.svelte';

  let { job, path, label, small = false }: { job: string; path?: string; label: string; small?: boolean } = $props();

  type Target = { id: string; label: string; kind: 'url' | 'run'; url?: string };
  let open = $state(false);
  let targets = $state<Target[] | null>(null);
  const query = $derived(path ? `?path=${encodeURIComponent(path)}` : '');

  async function toggle() {
    open = !open;
    if (!open) return;
    targets = null;
    try { targets = (await get<{ targets: Target[] }>(`/jobs/${job}/open-targets${query}`)).targets; }
    catch (e) { open = false; showError('Could not list editors', e); }
  }
  async function openFiles() {
    open = false;
    try { await post(`/jobs/${job}/open-files${query}`, {}); }
    catch (e) { showError(path ? 'Could not show the file' : 'Could not open the folder', e); }
  }
  // A press anywhere outside closes the menu, so only one is open at a time.
  let root = $state<HTMLElement>();
  const outside = (e: PointerEvent) => { if (open && root && !root.contains(e.target as Node)) open = false; };
</script>

<svelte:window onkeydown={(e) => { if (e.key === 'Escape') open = false; }} onpointerdown={outside} />

<div class="anchor" bind:this={root}>
  <button class="btn" class:sm={small} aria-haspopup="menu" aria-expanded={open} onclick={toggle}>{label}</button>
  {#if open}
    <div class="pop" role="menu">
      {#if !targets}<span class="muted mpad">Loading…</span>{/if}
      {#each targets ?? [] as t (t.id)}
        {#if t.kind === 'run'}
          <button role="menuitem" class="btn ghost" onclick={openFiles}>{t.label}</button>
        {:else}
          <a role="menuitem" class="btn ghost" href={t.url} onclick={() => (open = false)}>{t.label}</a>
        {/if}
      {/each}
      <a class="hint mpad" href={href('/settings', { tab: 'openin' })} onclick={() => (open = false)}>Manage these…</a>
    </div>
  {/if}
</div>

<style>
  .anchor { position: relative; }
  .mpad { padding: 6px 10px; }
</style>
