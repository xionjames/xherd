<script lang="ts">
  // The ticket as a chip: key pill, the tracker that reads it, an Open link and,
  // when a tracker reads it, its title and state (POST /tickets/preview).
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
  <div class="trow">
    <span class="pill mono">{key}</span>
    <span class="hint">{tracker ? `read by ${tracker}` : (data.url ? 'no tracker: kept as a link' : 'no issue tracker reads this: it names the branch only')}</span>
    {#if link}<a href={link} target="_blank" rel="noopener noreferrer">Open</a>{/if}
  </div>
  {#if tracker}
    <div class="tline" aria-live="polite">
      {#if read.state === 'reading'}<span class="hint">reading…</span>
      {:else if read.state === 'failed' || !read.p.title}<span class="hint">title not available</span>
      {:else}<span class="ttl">{read.p.title}</span>{#if read.p.state}<span class="pill">{read.p.state}</span>{/if}{/if}
    </div>
  {/if}
</div>

<style>
  .tchip { display: flex; flex-direction: column; gap: 6px; padding: 8px 10px; border: 1px solid var(--fence); border-radius: var(--r-ctl); background: var(--pen); }
  .trow, .tline { display: flex; align-items: center; gap: 8px; flex-wrap: wrap; min-width: 0; }
  .ttl { color: var(--ink); font-size: 13px; overflow-wrap: anywhere; }
</style>
