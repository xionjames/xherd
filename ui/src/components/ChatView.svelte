<script lang="ts">
  // The job's session as a conversation (#202 R8, R9): the chat log from
  // `/ws/chat/:id`, folded into one item per tool, the latest plan pinned.
  import { render } from '../lib/markdown';
  import { downloadUrl } from '../lib/api';
  import { href } from '../lib/router.svelte';
  import { app } from '../lib/store.svelte';
  import { proxyUrl } from '../lib/portLinks';
  import { agentLabel, cardFromEvent, deviceLink, fold, groupTools, linkPaths, runningTool, toolsLabel } from '../lib/chat';
  import MdViewer from './MdViewer.svelte';
  import WaitingCard from './WaitingCard.svelte';
  import type { ChatEvent, Job } from '../lib/types';

  let { agent }: { agent: Job } = $props();
  // Keyed on the id and workdir: the agent object is replaced on every update.
  const id = $derived(agent.id);
  const name = $derived(agent.name);
  const workdir = $derived(agent.workdir);
  const working = $derived(agent.status === 'running');

  let events = $state<ChatEvent[]>([]);
  let conn = $state<'connecting' | 'open' | 'closed'>('connecting');
  let replayed = $state(false);
  let unknown = $state(0);
  let open = $state<Record<string, boolean>>({});
  let more = $state<Record<string, boolean>>({});
  let list = $state<HTMLDivElement>();

  const folded = $derived(fold(events));
  // Only the last `shown` items are drawn (markdown is the slow part); the
  // button above them reveals earlier ones without moving the reader.
  const PAGE = 60;
  let shown = $state(PAGE);
  const rows = $derived(groupTools(folded.items));
  const visible = $derived(rows.slice(-shown));
  const hidden = $derived(rows.length - visible.length);
  function earlier() {
    const h = list?.scrollHeight ?? 0;
    shown += PAGE;
    stick = false;
    queueMicrotask(() => list && (list.scrollTop += list.scrollHeight - h));
  }
  const tool = $derived(runningTool(folded.items));
  const EDITS = ['Edit', 'Write', 'MultiEdit', 'NotebookEdit'];
  const CUT = 600;

  // Connects again from the last `seq` seen; a new job id starts from scratch.
  $effect(() => {
    const job = id;
    events = [];
    replayed = false;
    unknown = 0;
    shown = PAGE;
    // The replay is held back and shown at once: no scrolling while it loads.
    let backlog: ChatEvent[] = [];
    let last = 0;
    let ws: WebSocket | undefined;
    let timer: ReturnType<typeof setTimeout> | undefined;
    let gone = false;
    const connect = () => {
      conn = 'connecting';
      const proto = location.protocol === 'https:' ? 'wss' : 'ws';
      ws = new WebSocket(`${proto}://${location.host}/api/v1/ws/chat/${job}?after=${last}`);
      ws.onopen = () => (conn = 'open');
      ws.onmessage = (m) => {
        let v: { type: string; event?: ChatEvent; unknown?: number; count?: number };
        try { v = JSON.parse(m.data as string); } catch { return; }
        if (v.type === 'hello') unknown = v.unknown ?? 0;
        else if (v.type === 'unknown') unknown = v.count ?? unknown;
        else if (v.type === 'replayed') {
          events.push(...backlog);
          backlog = [];
          replayed = true;
        } else if (v.type === 'event' && v.event) {
          last = Math.max(last, v.event.seq);
          (replayed ? events : backlog).push(v.event);
        }
      };
      ws.onclose = () => {
        if (gone) return;
        conn = 'closed';
        timer = setTimeout(connect, 2000);
      };
    };
    connect();
    return () => {
      gone = true;
      clearTimeout(timer);
      ws?.close();
    };
  });

  // Stay at the bottom while new lines arrive, unless the reader scrolled up.
  let stick = true;
  function scrolled() {
    if (list) stick = list.scrollHeight - list.scrollTop - list.clientHeight < 80;
  }
  $effect(() => {
    void folded.items.length;
    void working;
    if (stick && list) queueMicrotask(() => list && (list.scrollTop = list.scrollHeight));
  });

  const html = (text: string) => {
    const h = render(text, undefined, true).html;
    if (!workdir) return h;
    const wd = workdir;
    // On a device (#260 R3) Markdown opens in the viewer; other files are text.
    return linkPaths(h, wd, (p) => (app.device ? deviceLink(p, wd) : { href: downloadUrl(id, p), download: true }));
  };

  let viewing = $state<string | null>(null);
  function clicked(e: MouseEvent) {
    const t = e.target as Element | null;
    const a = t?.closest?.('a[data-md]');
    if (a) {
      e.preventDefault();
      viewing = a.getAttribute('data-md');
      return;
    }
    // A loopback link to one of the job's ports opens through the port proxy.
    const link = t?.closest?.('a[href]');
    const url = link?.getAttribute('href');
    if (!url) return;
    const proxied = proxyUrl(url, agent, app.state?.sandbox);
    if (proxied === url) return;
    e.preventDefault();
    window.open(proxied, '_blank', 'noopener');
  }
</script>

<section class="chat card" aria-label="Chat">
  {#if folded.plan}
    <div class="plan" aria-label="Plan">
      <strong>Plan</strong>
      <ul>
        {#each folded.plan as p, i (i)}
          <li class={p.status}>
            <span class="mk" aria-hidden="true">{p.status === 'completed' ? '✓' : p.status === 'in-progress' ? '▸' : '○'}</span>
            <span>{p.text}</span><span class="sr"> ({p.status})</span>
          </li>
        {/each}
      </ul>
    </div>
  {/if}
  <!-- svelte-ignore a11y_click_events_have_key_events, a11y_no_noninteractive_element_interactions -->
  <div class="list" bind:this={list} onscroll={scrolled} onclick={clicked} role="log" aria-live="polite">
    {#if !replayed && conn !== 'closed'}
      <p class="hint">Loading the conversation…</p>
    {:else if !folded.items.length}
      <p class="hint">Nothing in the conversation yet.</p>
    {/if}
    {#if hidden > 0}
      <button class="btn sm earlier" onclick={earlier}>Show {Math.min(hidden, PAGE)} earlier ({hidden} hidden)</button>
    {/if}
    {#each visible as e (e.kind === 'tools' || e.kind === 'permission' || e.kind === 'question' ? `${e.kind}:${e.id}` : e.seq)}
      {#if e.kind === 'user'}
        <div class="msg user" class:xherd={e.xherd}>
          <span class="who">{e.xherd ? 'xherd' : 'You'}</span>
          <div class="text">{e.text}</div>
        </div>
      {:else if e.kind === 'assistant'}
        <div class="msg assistant">
          <span class="who">{agentLabel(e)}</span>
          <div class="text md">{@html html(e.text)}</div>
        </div>
      {:else if e.kind === 'tools'}
        {@const group = `g${e.id}`}
        <div class="calls">
          <button class="sum" aria-expanded={!!open[group]} onclick={() => (open[group] = !open[group])}>
            <span class="mk" aria-hidden="true">{open[group] ? '▾' : '▸'}</span>{toolsLabel(e.calls)}
          </button>
          {#if open[group]}
            {#each e.calls as c (c.id)}
              {@const key = `t${c.id}`}
              <div class="call {c.status}">
                <div class="line">
                  <button class="head" aria-expanded={!!open[key]} disabled={!c.result} onclick={() => (open[key] = !open[key])}>
                    <span class="mk" aria-hidden="true">{c.status === 'running' ? '…' : c.status === 'error' ? '✗' : '✓'}</span>
                    <span class="nm">{c.name}</span>
                    <span class="sm">{c.summary}</span>
                    <span class="sr">{c.status}</span>
                  </button>
                  {#if EDITS.includes(c.name)}
                    <a class="hint" href={href(`/jobs/${name}`, { s: 'changes' })}>Changes</a>
                  {/if}
                </div>
                {#if open[key] && c.result}
                  <pre class="res">{more[key] || c.result.length <= CUT ? c.result : `${c.result.slice(0, CUT)}…`}</pre>
                  {#if c.result.length > CUT && !more[key]}
                    <button class="btn sm" onclick={() => (more[key] = true)}>Show more</button>
                  {/if}
                {/if}
              </div>
            {/each}
          {/if}
        </div>
      {:else if e.kind === 'notice'}
        <div class="notice" class:needs-terminal={e.notice === 'needs-terminal'}>{e.text}</div>
      {:else if e.kind === 'permission' || e.kind === 'question'}
        <WaitingCard jobId={id} card={cardFromEvent(e)!} from="chat" />
      {/if}
    {/each}
    {#if working}
      <div class="working" aria-live="polite">Working{tool ? `: ${tool}` : '…'}</div>
    {/if}
  </div>
  {#if conn === 'closed'}
    <p class="hint conn">Connection lost, reconnecting…</p>
  {/if}
  {#if unknown}
    <p class="hint conn">{unknown} line{unknown === 1 ? '' : 's'} of the transcript could not be shown: see the terminal.</p>
  {/if}
  {#if viewing}
    <MdViewer {id} path={viewing} onclose={() => (viewing = null)} />
  {/if}
</section>

<style>
  .chat { display: flex; flex-direction: column; min-height: 0; }
  .list { display: flex; flex-direction: column; gap: 12px; padding: 16px; max-height: min(70vh, 720px); overflow-y: auto; }
  .plan { padding: 12px 16px; border-bottom: 1px solid var(--fence); background: var(--well); }
  .plan ul { list-style: none; margin: 6px 0 0; padding: 0; display: flex; flex-direction: column; gap: 2px; }
  .plan li { display: flex; gap: 8px; }
  .plan li.completed { color: var(--ink-3); }
  .plan li.in-progress { color: var(--ink); font-weight: 600; }
  .mk { width: 1.2em; text-align: center; flex: none; }
  .msg { display: flex; flex-direction: column; gap: 2px; max-width: 80ch; }
  .msg.user { align-self: flex-end; align-items: flex-end; }
  .who { font-size: 12px; color: var(--ink-3); }
  .user .text { background: var(--accent-wash); border-radius: var(--r-card); padding: 8px 12px; white-space: pre-wrap; overflow-wrap: anywhere; }
  .user.xherd .text { background: var(--pen-2); font-family: var(--mono); font-size: 12.5px; }
  .assistant .text { overflow-wrap: anywhere; }
  .calls { display: flex; flex-direction: column; }
  .sum { all: unset; align-self: center; display: flex; gap: 4px; cursor: pointer; color: var(--ink-3); font-size: 12.5px; }
  .sum:hover { color: var(--ink); }
  .sum:focus-visible { outline: 2px solid var(--focus); }
  .call .line { display: flex; gap: 8px; align-items: baseline; }
  .call.error .mk { color: var(--halt); }
  .call .head { all: unset; display: flex; gap: 8px; align-items: baseline; flex: 1; min-width: 0; cursor: pointer; padding: 2px 0; font: 12.5px/1.5 var(--mono); }
  .call .head:disabled { cursor: default; }
  .call .head:focus-visible { outline: 2px solid var(--focus); }
  .call .nm { font-weight: 600; flex: none; }
  .call .sm { color: var(--ink-2); overflow: hidden; text-overflow: ellipsis; white-space: nowrap; min-width: 0; }
  .res { margin: 4px 0; padding: 8px; background: var(--term); color: var(--term-ink); border-radius: var(--r-ctl); font: 12px/1.5 var(--mono); white-space: pre-wrap; overflow-wrap: anywhere; max-height: 40vh; overflow-y: auto; }
  .notice { align-self: center; color: var(--ink-3); font-size: 12.5px; }
  .notice.needs-terminal { color: var(--ink); font-weight: 600; }
  .working { color: var(--ink-3); font-size: 12.5px; }
  .earlier { align-self: center; }
  .conn { padding: 0 16px 12px; margin: 0; }
</style>
