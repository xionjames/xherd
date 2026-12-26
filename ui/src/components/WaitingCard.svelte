<script lang="ts">
  // A permission request or a question the agent waits on (#202 R23): one
  // button per option while it waits, how it ended afterwards. Several
  // questions or a multi-select take toggles and one Send button (R-518). Used
  // in the chat (`chat`), the Inbox (`inbox`) and above the terminal
  // (`terminal`).
  import Icon from './Icon.svelte';
  import { post } from '../lib/api';
  import { showError } from '../lib/errors.svelte';
  import { cardButtons, cardForm, cardNote, formAnswers, togglePick, type Card } from '../lib/chat';
  import type { AnsweredFrom } from '../lib/types';

  let { jobId, card, from }: { jobId: string; card: Card; from: AnsweredFrom } = $props();
  let busy = $state(false);
  const buttons = $derived(cardButtons(card));
  const note = $derived(cardNote(card));
  const form = $derived(cardForm(card));
  // Tied to the question they were made for: a new one starts clean.
  let picked = $state({ id: '', picks: [] as number[][] });
  const picks = $derived(picked.id === card.id ? picked.picks : []);
  const answers = $derived(form && formAnswers(picks, form));

  async function send(body: { answer: string | number } | { answers: number[][] }) {
    busy = true;
    try {
      await post(
        card.kind === 'permission' ? `/jobs/${jobId}/permissions/${card.id}` : `/jobs/${jobId}/questions/${card.id}`,
        { ...body, from },
      );
    } catch (e) { showError('Could not send the answer', e); }
    finally { busy = false; }
  }

  function answer(value: string | number) {
    send(card.kind === 'permission' ? { answer: value } : { answers: [[value as number]] });
  }
</script>

<div class="wcard" class:waiting={card.res.state === 'waiting'}>
  <div class="what">
    <b>{card.kind === 'permission' ? `Permission: ${card.title}` : form && form.length > 1 ? `${form.length} questions` : card.title}</b>
    {#if !form || form.length === 1}<span class="txt" class:cmd={card.kind === 'permission'}>{card.text}</span>{/if}
    {#if card.kind === 'question' && !form}
      {#each card.questions[0]?.options ?? [] as o, i (i)}
        {#if o.description}<span class="hint">{o.label}: {o.description}</span>{/if}
      {/each}
    {/if}
  </div>
  {#if form}
    {#each form as q, i (i)}
      <div class="q" role="group" aria-label={q.question}>
        {#if form.length > 1}<span class="txt">{q.question}</span>{/if}
        {#if q.multiSelect}<span class="hint">Pick one or more.</span>{/if}
        {#each q.options as o, j (j)}
          <button class="btn sm opt" disabled={busy} aria-pressed={picks[i]?.includes(j) ?? false} onclick={() => (picked = { id: card.id, picks: togglePick(picks, form, i, j) })}>
            <span class="label">{o.label}</span>
            {#if picks[i]?.includes(j)}<Icon name="check" />{/if}
          </button>
          {#if o.description}<span class="hint">{o.description}</span>{/if}
        {/each}
      </div>
    {/each}
    <button class="btn sm gate submit" disabled={busy || !answers} onclick={() => answers && send({ answers })}>Send answers</button>
  {/if}
  {#if buttons.length}
    <div class="row btns">
      {#each buttons as b, i (b.label)}
        <button class="btn sm" class:gate={card.kind === 'permission' && i === 0} disabled={busy} onclick={() => answer(b.value)}>{b.label}</button>
      {/each}
    </div>
  {/if}
  {#if note}<span class="hint">{note}</span>{/if}
</div>

<style>
  .wcard { display: flex; flex-direction: column; gap: 8px; padding: 10px 12px; border: 1px solid var(--fence); border-radius: var(--r-ctl); background: var(--well); }
  .wcard.waiting { border-color: var(--gate-line); background: var(--gate-wash); box-shadow: inset 4px 0 0 var(--gate); padding: 12px 14px 12px 16px; }
  .what { display: flex; flex-direction: column; gap: 6px; min-width: 0; }
  .q { display: flex; flex-direction: column; align-items: flex-start; gap: 6px; }
  .opt { height: auto; min-height: 30px; max-width: 100%; padding-top: 5px; padding-bottom: 5px; justify-content: flex-start; text-align: left; white-space: normal; }
  .opt[aria-pressed='true'] { border-color: var(--accent); box-shadow: inset 0 0 0 1px var(--accent); }
  .label { min-width: 0; overflow-wrap: anywhere; }
  .submit { align-self: flex-start; }
  .txt { font-family: var(--mono); font-size: 12.5px; overflow-wrap: anywhere; white-space: pre-wrap; }
  /* Phone: one answer per row, full width, thumb-sized */
  @media (max-width: 760px) { .wcard .btns.btns { display: flex; grid-template-columns: none; flex-direction: column; flex-wrap: nowrap; align-items: stretch; } .wcard .btns.btns :global(.btn) { flex: none; width: 100%; height: 44px; justify-content: center; } .opt, .submit { min-height: 40px; align-self: stretch; } }
  .txt.cmd { padding: 8px 12px; border-radius: var(--r-ctl); background: var(--pen); }
</style>
