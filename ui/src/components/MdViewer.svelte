<script lang="ts">
  // A Markdown file of the worktree, opened from a chat path link on a paired
  // device (#260 R3). The file is agent-written: rendered as untrusted.
  import { get } from '../lib/api';
  import { frontmatter, render } from '../lib/markdown';
  import Dialog from './Dialog.svelte';

  let { id, path, onclose }: { id: string; /** `./<rel>` */ path: string; onclose: () => void } = $props();
  let text = $state<string | null>(null);
  let error = $state<string | null>(null);

  $effect(() => {
    const [i, p] = [id, path];
    text = null;
    error = null;
    get<{ text: string }>(`/jobs/${i}/file?path=${encodeURIComponent(p)}`)
      .then((r) => (text = r.text))
      .catch((e) => (error = (e as Error).message));
  });
</script>

<Dialog title={path.slice(2)} {onclose}>
  {#if error}
    <p class="muted">{error}</p>
  {:else if text === null}
    <p class="muted">Loading…</p>
  {:else}
    <div class="md">{@html render(frontmatter(text).body, undefined, true).html}</div>
  {/if}
  {#snippet actions()}
    <button class="btn" onclick={onclose}>Close</button>
  {/snippet}
</Dialog>
