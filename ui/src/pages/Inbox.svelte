<script lang="ts">
  // Inbox: a list of notifications, one sentence each, led by the job's name.
  // First what stops a job (gates, questions, blocks, due TODOs): it leaves
  // when you decide. Then what xherd approved by itself (R-111): it leaves when
  // marked read, the ledger keeps it. Approvals never count as needing you (R1).
  import { app } from '../lib/store.svelte';
  import { post } from '../lib/api';
  import { href, route } from '../lib/router.svelte';
  import { ago } from '../lib/format';
  import { showError } from '../lib/errors.svelte';
  import { refresh, waitingAgents, dueTodos, unseenApprovals, approvalHref, type AutoApproval } from '../lib/attention.svelte';
  import { byTime, decisionTab, needs, savedOrder, saveOrder, waitDetail, waitSays, type Order } from '../lib/inbox';
  import { cardFromWaiting } from '../lib/chat';
  import PageHead from '../components/PageHead.svelte';
  import Seg from '../components/Seg.svelte';
  import WaitingCard from '../components/WaitingCard.svelte';
  import TextChoices from '../components/TextChoices.svelte';

  $effect(() => { refresh(); });

  let order = $state(savedOrder());
  const setOrder = (o: Order) => { order = o; saveOrder(o); };

  const need = $derived(needs(waitingAgents(), dueTodos(), order));
  const approved = $derived(byTime(unseenApprovals(), order));
  const nameOf = (id: string) => app.state?.jobs.find((j) => j.id === id)?.name;
  const gateText = (gate: string) => (gate.startsWith('commit ') ? gate : `the ${gate}`);

  // `?item=` (a push link) marks its item and brings it into view.
  const picked = $derived(route.query.get('item'));
  const reveal = (el: HTMLElement, on: boolean) => {
    if (on) el.scrollIntoView({ block: 'nearest' });
    return { update: (now: boolean) => { if (now) el.scrollIntoView({ block: 'nearest' }); } };
  };

  async function markRead(list: AutoApproval[]) {
    try {
      await post('/reviews/seen', { items: list.map(({ jobId, at, gate }) => ({ jobId, at, gate })) });
      await refresh();
    } catch (e) { showError('Could not mark them read', e); }
  }
</script>

{#snippet body(name: string, at: number, says: string, detail: string)}
  <span class="top"><b class="name">{name}</b><span class="when num">{ago(at)}</span></span>
  <span class="says">{says}</span>
  {#if detail}<span class="detail">{detail}</span>{/if}
{/snippet}

<PageHead title="Inbox">
  {#snippet actions()}
    <Seg label="Sort" value={order} onchange={setOrder}
      options={[{ value: 'newest', label: 'Newest first' }, { value: 'oldest', label: 'Oldest first' }]} />
  {/snippet}
</PageHead>

<div class="stack"><div class="jcols">
  <section aria-labelledby="ibx-need">
    <h2 id="ibx-need" class:gate={need.length > 0}>Needs you{#if need.length}{' '}<span class="num">{need.length}</span>{/if}</h2>
    {#if need.length}
      <ul>
        {#each need as n (n.id)}
          <li class="card need" class:on={picked === n.id} use:reveal={picked === n.id}>
            {#if n.kind === 'job'}
              <a href={href(`/jobs/${n.job.name}`, { s: decisionTab(n.job) })}>{@render body(n.job.name, n.at, waitSays(n.job), waitDetail(n.job))}</a>
              {#if n.job.waiting?.length}
                <div class="cards">{#each n.job.waiting as w (w.id)}<WaitingCard jobId={n.job.id} card={cardFromWaiting(w)} from="inbox" />{/each}</div>
              {/if}
              {#if n.job.choices?.length}
                <div class="cards"><TextChoices jobId={n.job.id} choices={n.job.choices}
                  full={n.job.gate?.kind === 'question' ? n.job.gate.text : n.job.lastMessage} /></div>
              {/if}
            {:else}
              <a href={href('/todos')}>{@render body(n.todo.title, n.at, n.todo.status === 'error' ? 'TODO: its check failed' : 'TODO: it is due', '')}</a>
            {/if}
          </li>
        {/each}
      </ul>
    {:else}
      <p class="empty">Nothing needs you right now.</p>
    {/if}
  </section>

  <aside class="card" aria-labelledby="ibx-approved">
    <div class="row head">
      <h2 id="ibx-approved">Approved by xherd{#if approved.length}{' '}<span class="num">{approved.length}</span>{/if}</h2>
      <span class="grow"></span>
      {#if approved.length}<button class="btn ghost sm" onclick={() => markRead(approved)}>Mark all read</button>{/if}
    </div>
    {#if approved.length}
      <ul>
        {#each approved as it (`${it.jobId}:${it.at}:${it.gate}`)}
          {@const name = nameOf(it.jobId)}
          {@const detail = [it.reason, it.files?.join(', ')].filter(Boolean).join(' · ')}
          <li>
            {#if name}
              <a href={approvalHref(it, name)}>{@render body(name, it.at, `xherd approved ${gateText(it.gate)}`, detail)}</a>
            {:else}
              <div class="gone">{@render body('removed job', it.at, `xherd approved ${gateText(it.gate)}`, detail)}</div>
            {/if}
            <button class="btn ghost sm" aria-label="Mark read: {name ?? 'removed job'}, {it.gate}" onclick={() => markRead([it])}>Mark read</button>
          </li>
        {/each}
      </ul>
    {:else}
      <p class="empty">Nothing new. Approvals xherd makes for you are listed here.</p>
    {/if}
  </aside>
</div></div>

<style>
  section { display: flex; flex-direction: column; gap: 8px; min-width: 0; }
  h2 { margin: 0; font-size: 13px; font-weight: 600; color: var(--ink-2); }
  h2.gate { color: var(--gate); }
  ul { list-style: none; margin: 0; padding: 0; display: flex; flex-direction: column; gap: 10px; }
  li.need { overflow: hidden; }
  li.need { box-shadow: inset 3px 0 0 var(--gate); }
  li.on { background: var(--gate-wash); }
  li > a, .gone { display: flex; flex-direction: column; gap: 3px; min-width: 0; padding: 14px 18px; color: var(--ink); text-decoration: none; }
  li > a:hover { background: var(--pen-2); }
  li > a:focus-visible { outline: 2px solid var(--focus); outline-offset: -2px; }
  .top { display: flex; align-items: baseline; gap: 12px; }
  .name { flex: 1; min-width: 0; font: 700 17px var(--sans); letter-spacing: -.01em; overflow-wrap: anywhere; }
  .when { flex: none; font-size: 12px; color: var(--ink-3); }
  .says { font-size: 13.5px; color: var(--ink-2); }
  .detail { font-size: 12.5px; color: var(--ink-3); overflow-wrap: anywhere; }
  .cards { display: flex; flex-direction: column; gap: 8px; padding: 0 18px 14px; }
  /* The side panel is news, quieter than what needs you: plain rows, a smaller name. */
  aside { overflow: hidden; }
  aside .head { padding: 10px 8px 10px 14px; border-bottom: 1px solid var(--fence-soft); }
  aside ul { gap: 0; }
  aside li { display: flex; flex-direction: column; padding-bottom: 8px; }
  aside li + li { border-top: 1px solid var(--fence-soft); }
  aside li > a, .gone { padding: 12px 14px 6px; }
  aside li > .btn { align-self: flex-start; margin-left: 3px; }
  aside .name { font-size: 14px; font-weight: 600; }
  aside .says { font-size: 13px; }
  aside .empty { padding: 14px; }
</style>
