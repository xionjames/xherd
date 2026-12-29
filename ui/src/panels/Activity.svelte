<script lang="ts">
  import Panel from '../components/Panel.svelte';
  // `log` panel: the agent's recent events (GET /jobs/:id).
  import type { Job, AgentEvent } from '../lib/types';
  import { get } from '../lib/api';
  let { agent }: { agent: Job } = $props();
  // Effects key on the id: the agent object is replaced on every update.
  const id = $derived(agent.id);
  let events = $state<AgentEvent[]>([]);
  $effect(() => {
    void agent.lastActivity;
    void agent.status;
    get<{ events: AgentEvent[] }>(`/jobs/${id}`).then((r) => (events = r.events));
  });
  const time = (ms: number) => new Date(ms).toLocaleString();
  // R9: card entries say what was asked, so phones show it, uncut.
  const isCard = (kind: string) => /^(user\.)?(permission|question)\b/.test(kind);
  const summary = (kind: string, p: unknown) => {
    if (p == null) return '';
    const s = typeof p === 'string' ? p : JSON.stringify(p);
    return s.length > 160 && !isCard(kind) ? s.slice(0, 160) + '…' : s;
  };
</script>

<div class="stack">
  <Panel title="Activity" flush>
    {#snippet head()}<span class="hint">latest first</span>{/snippet}
    {#if events.length}
      <div class="tscroll">
        <table class="tbl">
          <tbody>
            {#each events as e (e.id)}
              <tr><td class="num muted" style="white-space:nowrap">{time(e.at)}</td><td class="mono">{e.kind}</td><td class={['mono muted', isCard(e.kind) ? 'ask-detail' : 'hide-sm']} style="word-break:break-all">{summary(e.kind, e.payload)}</td></tr>
            {/each}
          </tbody>
        </table>
      </div>
    {:else}
      <div class="cb"><p class="empty">Nothing yet.</p></div>
    {/if}
  </Panel>
</div>

<style>
  /* On a phone a card entry's detail takes its own line under time and kind.
     Table layout cannot do that, so every row becomes a flex line. */
  @media (max-width: 760px) {
    .tbl, .tbl tbody { display: block; }
    .tbl tr { display: flex; flex-wrap: wrap; align-items: baseline; border-bottom: 1px solid var(--fence-soft); }
    .tbl tr:last-child { border-bottom: 0; }
    .tbl td { border-bottom: 0; }
    .tbl td.ask-detail { flex: 1 0 100%; padding-top: 0; }
  }
</style>
