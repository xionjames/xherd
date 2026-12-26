<script lang="ts">
  // Buttons for the options an agent wrote as text (R-518). One question: a
  // click sends. Several: one pick each, then Send. `full` (the Inbox, which
  // shows the question nowhere else) adds the whole text and a free answer.
  import Icon from './Icon.svelte';
  import { post } from '../lib/api';
  import { showError } from '../lib/errors.svelte';
  import { upsertJob } from '../lib/store.svelte';
  import { choiceMessage, choicesKey, type Picks } from '../lib/choices';
  import type { Job, TextQuestion } from '../lib/types';

  let { jobId, choices, full }: { jobId: string; choices: TextQuestion[]; full?: string } = $props();

  const key = $derived(choicesKey(jobId, choices));
  // Both are tied to the questions they were made for: new ones start clean.
  let picked = $state({ key: '', picks: {} as Picks });
  let sent = $state('');
  let text = $state('');
  const picks = $derived(picked.key === key ? picked.picks : {});
  const done = $derived(sent === key);
  const message = $derived(choiceMessage(choices, picks));

  async function send(answer: string) {
    sent = key;
    try {
      const r = await post<{ job: Job }>(`/jobs/${jobId}/send`, { text: answer });
      upsertJob(r.job);
      text = '';
    } catch (e) {
      sent = '';
      showError('Could not send', e);
    }
  }

  function pick(q: number, o: number) {
    picked = { key, picks: { ...picks, [q]: o } };
    if (choices.length === 1) {
      const answer = choiceMessage(choices, { 0: o });
      if (answer) send(answer);
    }
  }
</script>

<div class="tchoices">
  {#if full}
    <details>
      <summary>Full question</summary>
      <p class="full">{full}</p>
    </details>
  {/if}
  {#each choices as q, i (i)}
    <div class="q" role="group" aria-label={q.question}>
      <b>{q.question}</b>
      {#each q.options as o, j (j)}
        <button class="btn sm opt" disabled={done} aria-pressed={choices.length > 1 ? picks[i] === j : undefined} onclick={() => pick(i, j)}>
          <span class="mono">{o.marker}</span>
          <span class="label">{o.text}</span>
          {#if choices.length > 1 && picks[i] === j}<Icon name="check" />{/if}
        </button>
      {/each}
    </div>
  {/each}
  {#if choices.length > 1}
    <button class="btn sm gate submit" disabled={done || !message} onclick={() => message && send(message)}>Send choices</button>
  {/if}
  {#if full}
    <div class="free">
      <textarea bind:value={text} placeholder="Or type your answer…" aria-label="Your answer"></textarea>
      <button class="btn sm" disabled={done || !text.trim()} onclick={() => send(text.trim())}>Send answer</button>
    </div>
  {/if}
</div>

<style>
  .tchoices { display: flex; flex-direction: column; gap: 10px; min-width: 0; }
  .q { display: flex; flex-direction: column; align-items: flex-start; gap: 6px; }
  .q b { color: var(--ink); font-size: 13.5px; overflow-wrap: anywhere; }
  .opt { height: auto; min-height: 30px; max-width: 100%; padding-top: 5px; padding-bottom: 5px; justify-content: flex-start; text-align: left; white-space: normal; }
  .opt[aria-pressed='true'] { border-color: var(--accent); box-shadow: inset 0 0 0 1px var(--accent); }
  .label { min-width: 0; overflow-wrap: anywhere; }
  .submit { align-self: flex-start; }
  summary { cursor: pointer; font-size: 12.5px; color: var(--ink-2); }
  .full { margin: 6px 0 0; max-height: 14em; overflow-y: auto; white-space: pre-wrap; overflow-wrap: anywhere; font-size: 13px; color: var(--ink-2); }
  .free { display: flex; flex-wrap: wrap; align-items: flex-end; gap: 8px; }
  .free textarea { flex: 1 1 260px; min-width: 0; height: 36px; min-height: 36px; }
  /* Phone: thumb-sized, one option per row */
  @media (max-width: 760px) { .opt, .submit, .free .btn { min-height: 40px; align-self: stretch; } }
</style>
