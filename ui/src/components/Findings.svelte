<script lang="ts">
  // Findings of `review.md` with a colour per severity (R-114). The colour is
  // never the only signal: each severity also has a glyph and its name.
  import type { Job, Finding, Severity } from '../lib/types';
  import { choiceOf, decidable } from '../lib/review';
  import { reviews, loadFindings, findingsKey, choose } from '../lib/reviewState.svelte';
  import Seg from './Seg.svelte';

  let { agent }: { agent: Job } = $props();
  // Effects key on the id: the agent object is replaced on every update.
  const id = $derived(agent.id);
  const key = $derived(findingsKey(agent));

  const GLYPH: Record<Severity, string> = { blocker: '■', major: '▲', minor: '●' };
  const ORDER: Severity[] = ['blocker', 'major', 'minor'];

  const review = $derived(reviews[id]);
  const findings = $derived(review?.findings ?? []);
  const error = $derived(review?.error ?? null);

  $effect(() => { loadFindings(id, key); });

  const sorted = $derived([...findings].sort((a, b) => ORDER.indexOf(a.severity) - ORDER.indexOf(b.severity)));
  const count = (s: Severity) => findings.filter((f) => f.severity === s && !f.resolved).length;

  // Fix or skip per open finding; the "Your call" band sends them.
  const canDecide = $derived(agent.gate?.kind === 'docs' && agent.gate.role === 'review' && agent.status !== 'blocked');

  function stateText(f: Finding): string {
    if (f.resolved) return `fixed by ${f.fixed?.join(', ')} ✓`;
    if (f.fixed?.length) return `waiting for ${f.fixed.join(', ')}`;
    if (f.left) return `left: ${f.left}`;
    return 'not fixed';
  }
</script>

{#if error}
  <div class="card cb"><p class="err">review.md: {error}</p></div>
{:else if findings.length}
  <section class="card" aria-label="Review findings">
    <div class="ch">
      <h2>Findings</h2>
      <span class="row">
        {#each ORDER as s (s)}
          {#if count(s)}<span class="pill sev-{s}">{GLYPH[s]} {count(s)} {s}</span>{/if}
        {/each}
        {#if !findings.some((f) => !f.resolved)}<span class="pill live">✓ all fixed</span>{/if}
      </span>
    </div>
    <div class="tscroll">
      <table class="tbl">
        <thead><tr><th>Severity</th><th>Finding</th><th class="hide-sm">Location</th><th>State</th><th>Action</th></tr></thead>
        <tbody>
          {#each sorted as f (f.id)}
            <tr class="sev-{f.severity}" class:done={f.resolved}>
              <td><span class="pill sev-{f.severity}">{GLYPH[f.severity]} {f.severity}</span></td>
              <td><span class="mono muted">{f.id}</span> {f.title}
                {#if f.location}<div class="hint mono sm-only">{f.location}</div>{/if}</td>
              <td class="mono muted hide-sm">{f.location ?? ''}</td>
              <td class="muted state">{stateText(f)}</td>
              <td>
                {#if decidable(f) && canDecide}
                  <Seg label={`Action for ${f.id}`} value={choiceOf(f, review?.choices ?? {})} onchange={(c) => choose(id, f.id, c)}
                    options={[{ value: 'fix', label: '✎ fix', tone: 'acc' }, { value: 'skip', label: '○ skip' }]} />
                {/if}
              </td>
            </tr>
          {/each}
        </tbody>
      </table>
    </div>
  </section>
{/if}

<style>
  tr td:first-child { box-shadow: inset 3px 0 0 var(--sev-minor); }
  tr.sev-blocker td:first-child { box-shadow: inset 3px 0 0 var(--sev-blocker); }
  tr.sev-major td:first-child { box-shadow: inset 3px 0 0 var(--sev-major); }
  tr.done td { opacity: .6; }
  .state { font-size: 12px; }
  .sm-only { display: none; }
  @media (max-width: 760px) { .sm-only { display: block; } }
</style>
