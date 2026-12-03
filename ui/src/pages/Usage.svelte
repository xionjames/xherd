<script lang="ts">
  // Token usage (R4, R5): tokens per day, the daily budget, and the jobs and
  // saved agents that used the most in the period.
  import { get } from '../lib/api';
  import { href } from '../lib/router.svelte';
  import { showError } from '../lib/errors.svelte';
  import { tokens, axisMax, average, overBudget, bars } from '../lib/usage';
  import type { UsageReport } from '../lib/types';
  import PageHead from '../components/PageHead.svelte';
  import Panel from '../components/Panel.svelte';
  import Seg from '../components/Seg.svelte';

  const W = 600;
  const H = 160;
  let data = $state<UsageReport | null>(null);
  let days = $state<'7' | '30' | '90'>('30');
  $effect(() => {
    const n = days;
    let current = true;
    get<UsageReport>(`/usage?days=${n}`).then((r) => { if (current) data = r; }).catch((e) => showError('Could not load the token usage', e));
    return () => { current = false; };
  });
  const budget = $derived(data?.dailyBudget ?? 0);
  const top = $derived(data ? axisMax(Math.max(0, ...data.days.map((d) => d.tokens)), budget) : 1);
  const drawn = $derived(data ? bars(data.days, top, W, H) : []);
  const over = $derived(data ? overBudget(data.days, budget) : 0);
  const pct = (share: number) => `${Math.round(share * 100)} %`;
</script>

<PageHead width="mid" title="Token usage" sub="Tokens the agents reported, per day. Days are UTC.">
  {#snippet actions()}
    <Seg label="Period" value={days} onchange={(v) => (days = v)}
      options={[{ value: '7', label: '7 days' }, { value: '30', label: '30 days' }, { value: '90', label: '90 days' }]} />
  {/snippet}
</PageHead>

<div class="stack mid">
  {#if !data}
    <p class="empty">Loading…</p>
  {:else if data.total === 0}
    <Panel><p class="empty">No token usage recorded in the last {data.days.length} days. Tokens are counted as the agents report them.</p></Panel>
  {:else}
    <dl class="figs">
      <div><dt>Last {data.days.length} days</dt><dd class="num">{tokens(data.total)}</dd></div>
      <div><dt>Daily average</dt><dd class="num">{tokens(average(data.days))}</dd></div>
      <div><dt>Today</dt><dd class="num">{tokens(data.today)}{#if budget}{' '}<span class="hint">of {tokens(budget)} ({pct(data.today / budget)})</span>{/if}</dd></div>
      {#if budget}<div><dt>Over budget</dt><dd class="num">{over} {over === 1 ? 'day' : 'days'}</dd></div>{/if}
    </dl>

    <Panel title="Per day" hint={budget ? `The dashed line is the daily budget, ${tokens(budget)}: jobs pause at a stop once a day reaches it.` : 'No daily budget is set (dailyTokenBudget in config.json).'}>
      <div class="chart">
        <div class="yaxis hint num" aria-hidden="true">
          {#if !budget || budget / top < 0.8}<span class="ymax">{tokens(top)}</span>{/if}
          {#if budget}<span class="blabel" title="Daily budget" style:top="{(1 - budget / top) * 100}%">{tokens(budget)}</span>{/if}
        </div>
        <div class="plot">
          <svg viewBox="0 0 {W} {H}" preserveAspectRatio="none" role="img" aria-label="Tokens per day, {data.days[0].day} to {data.days[data.days.length - 1].day}. Axis top {tokens(top)}.{budget ? ` Dashed line: daily budget ${tokens(budget)}.` : ''}">
            {#each drawn as b (b.day)}
              <rect x={b.x} y={b.y} width={b.width} height={b.height} class:over={budget > 0 && b.tokens >= budget}>
                <title>{b.day}: {b.tokens.toLocaleString()} tokens{budget > 0 && b.tokens >= budget ? ' (over budget)' : ''}</title>
              </rect>
            {/each}
            {#if budget}<line x1="0" x2={W} y1={H - (budget / top) * H} y2={H - (budget / top) * H} class="budget" />{/if}
          </svg>
        </div>
        <div class="xaxis hint mono"><span>{data.days[0].day}</span><span>{data.days[data.days.length - 1].day}</span></div>
      </div>
    </Panel>

    <div class="tops">
      <Panel title="Top jobs" hint="Per-job history starts with this version; earlier days count in the totals only." flush>
        {#if !data.jobs.length}<div class="cb"><p class="empty">No job recorded in this period.</p></div>{:else}
          <ol class="rank">
            {#each data.jobs as j (j.name)}
              <li>
                <span class="nm">{#if j.lifetime !== null}<a href={href(`/jobs/${j.name}`)}>{j.name}</a>{:else}<span title="This job was deleted">{j.name}</span>{/if}</span>
                <span class="num">{tokens(j.tokens)} · {pct(j.share)}</span>
                <span class="track"><span style:width="{j.share * 100}%"></span></span>
                {#if j.lifetime !== null}<span class="hint num">lifetime {tokens(j.lifetime)}</span>{/if}
              </li>
            {/each}
          </ol>
        {/if}
      </Panel>
      <Panel title="Top agents" hint="Saved agents only; a job without one counts in the totals." flush>
        {#if !data.agents.length}<div class="cb"><p class="empty">No saved agent recorded in this period.</p></div>{:else}
          <ol class="rank">
            {#each data.agents as a (a.id)}
              <li>
                <span class="nm" title={a.name !== a.label ? a.name : undefined}>{a.label}</span>
                <span class="num">{tokens(a.tokens)} · {pct(a.share)}</span>
                <span class="track"><span style:width="{a.share * 100}%"></span></span>
              </li>
            {/each}
          </ol>
        {/if}
      </Panel>
    </div>

    <details class="card">
      <summary>Every day as a table</summary>
      <div class="tscroll">
        <table class="tbl">
          <thead><tr><th>Day</th><th class="r">Tokens</th>{#if budget}<th>Budget</th>{/if}</tr></thead>
          <tbody>
            {#each [...data.days].reverse() as d (d.day)}
              <tr><td class="mono">{d.day}</td><td class="num r">{d.tokens.toLocaleString()}</td>{#if budget}<td>{d.tokens >= budget ? 'over' : ''}</td>{/if}</tr>
            {/each}
          </tbody>
        </table>
      </div>
    </details>
  {/if}
</div>

<style>
  .figs { display: grid; grid-template-columns: repeat(4, minmax(0, 1fr)); gap: 12px; margin: 0; }
  .figs div { background: var(--pen); border: 1px solid var(--fence); border-radius: var(--r-card); padding: 12px var(--pad); }
  .figs dt { font-size: 12px; color: var(--ink-3); }
  .figs dd { margin: 4px 0 0; font-size: 22px; font-weight: 600; color: var(--ink); }
  .figs dd .hint { font-size: 12px; white-space: nowrap; }
  .chart { display: grid; grid-template-columns: auto 1fr; gap: 4px 8px; }
  .yaxis { display: grid; height: 180px; text-align: right; white-space: nowrap; }
  .yaxis span { grid-area: 1 / 1; align-self: start; }
  .blabel { position: relative; transform: translateY(-50%); }
  .plot { height: 180px; border-bottom: 1px solid var(--fence); }
  .plot svg { display: block; width: 100%; height: 100%; }
  rect { fill: var(--accent); }
  rect.over { fill: var(--halt); }
  .budget { stroke: var(--ink-3); stroke-width: 1.5; stroke-dasharray: 6 4; vector-effect: non-scaling-stroke; }
  .xaxis { grid-column: 2; display: flex; justify-content: space-between; }
  .tops { display: grid; grid-template-columns: 1fr 1fr; gap: 16px; align-items: start; }
  .rank { list-style: none; margin: 0; padding: 0; }
  .rank li { display: grid; grid-template-columns: minmax(0, 1fr) auto; gap: 4px 12px; padding: 10px var(--pad); border-bottom: 1px solid var(--fence-soft); }
  .rank li:last-child { border-bottom: 0; }
  .nm { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; font-weight: 600; }
  .track { grid-column: 1 / -1; height: 6px; border-radius: 3px; background: var(--pen-2); overflow: hidden; }
  .track span { display: block; height: 100%; background: var(--accent); }
  details summary { cursor: pointer; padding: 12px var(--pad); font-weight: 600; }
  @media (max-width: 760px) {
    .figs { grid-template-columns: repeat(2, minmax(0, 1fr)); }
    .tops { grid-template-columns: 1fr; }
    .plot, .yaxis { height: 140px; }
  }
</style>
