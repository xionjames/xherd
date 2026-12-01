<script lang="ts">
  // The ticket as a one-line chip: key pill, its title (when a tracker reads it)
  // and an Open link (POST /tickets/preview).
  // The title is untrusted: plain text only, never {@html}.
  import { post } from '../lib/api';
  import type { TicketFound, TicketPreview } from '../lib/types';

  let { data, ticket, repo }: { data: TicketFound; ticket: string; repo?: string | null } = $props();

  type Read = { state: 'reading' } | { state: 'done'; p: TicketPreview } | { state: 'failed' };
  let read = $state<Read>({ state: 'reading' });
  // Answers of an older ticket are dropped: only the latest request writes.
  let latest = 0;

  const key = $derived(data.key ?? ticket);
  const tracker = $derived(data.tracker);
  // The tracker's answer is untrusted: only an https link is offered.
  const https = (u?: string | null) => (u && /^https:\/\//.test(u) ? u : null);
  const link = $derived(https(data.url ?? (read.state === 'done' ? read.p.url : null)));

  $effect(() => {
    const want = ticket;
    const t = tracker;
    const r = repo;
    const mine = ++latest;
    if (!t) return;
    read = { state: 'reading' };
    post<TicketPreview>('/tickets/preview', r ? { ticket: want, repo: r } : { ticket: want })
      .then((p) => { if (mine === latest) read = { state: 'done', p }; })
      .catch(() => { if (mine === latest) read = { state: 'failed' }; });
  });
</script>

<div class="tchip">
  <span class="pill mono">{key}</span>
  {#if !tracker}<span class="hint">{data.url ? 'no tracker: kept as a link' : 'no issue tracker reads this: it names the branch only'}</span>
  {:else if read.state === 'reading'}<span class="hint" aria-live="polite">reading…</span>
  {:else if read.state === 'failed' || !read.p.title}<span class="hint" aria-live="polite">title not available</span>
  {:else}<span class="ttl" title="read by {tracker}">{read.p.title}</span>{/if}
  {#if link}<a href={link} target="_blank" rel="noopener noreferrer">Open</a>{/if}
</div>

<style>
  .tchip { display: flex; align-items: center; gap: 8px; min-width: 0; padding: 2px 8px; border: 1px solid var(--fence); border-radius: var(--r-ctl); background: var(--pen); font-size: 12px; align-self: flex-start; max-width: 100%; }
  .ttl { color: var(--ink); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; min-width: 0; }
  .tchip a { flex: none; }
</style>
