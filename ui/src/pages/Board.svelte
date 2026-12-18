<script lang="ts">
  // Board (spec §17): every unit of work by state, Pending / In progress /
  // Done, plus your TODOs. A unit is a flow stage (spec, design, tasks,
  // review, ship…), or, once an agent has a task list, each of its tasks in
  // place of the implement stage. Fix tasks from a review or the PR carry a
  // tag; a pending task names the tasks it waits on. Where an agent waits for
  // you the card is outlined. Read-only. Filters and swimlanes live in the URL:
  // `?agent=NAME&repo=NAME&needs=1&finished=1&upcoming=0|1&lanes=none|agent|agent-def|repo|flow`.
  // A flow with several implement-role stages (bugfix: Reproduce, Fix) shows
  // its task list once, in place of the first.
  import Icon from '../components/Icon.svelte';
  import PageHead from '../components/PageHead.svelte';
  import Seg from '../components/Seg.svelte';
  import { app } from '../lib/store.svelte';
  import { route, href } from '../lib/router.svelte';
  import { get } from '../lib/api';
  import { flowOf, steps, stageLabel } from '../lib/flow';
  import { agentHue, agoText, needsYou, repoName, waitsAtGate } from '../lib/format';
  import { NO_AGENT_LANE, agentFor } from '../lib/agents';
  import { LANES, TODO_LANE, boardLane, laneOrder, todoLane } from '../lib/board';
  import type { Job, StageInfo, Task } from '../lib/types';

  type Todo = { id: string; title: string; due: number; status: 'open' | 'checking' | 'due' | 'done' | 'error'; condition?: string; completedAt?: number };
  type Col = 'pending' | 'doing' | 'done';
  type Card =
    | { kind: 'stage'; key: string; lane: string; col: Col; agent: Job; by?: string; label: string; tab: string; hint: string; needs: boolean }
    | { kind: 'task'; key: string; lane: string; col: Col; agent: Job; by?: string; task: Task; needs: boolean }
    | { kind: 'todo'; key: string; lane: string; col: Col; todo: Todo; needs: boolean };

  const lanes = $derived(LANES.find((l) => l === route.query.get('lanes')) ?? 'none');
  const only = $derived(route.query.get('agent') ?? '');
  const repo = $derived(route.query.get('repo') ?? '');
  const needsOnly = $derived(route.query.get('needs') === '1');
  const finished = $derived(route.query.get('finished') === '1');
  // Stages not reached yet repeat in every agent's lane: shown by default only
  // with lanes by agent, where they read as that agent's plan.
  const upcoming = $derived(route.query.has('upcoming') ? route.query.get('upcoming') === '1' : lanes === 'agent');
  const KEYS = ['agent', 'repo', 'needs', 'finished', 'upcoming', 'lanes'];
  const go = (q: Record<string, string | undefined>) => {
    const keep = Object.fromEntries(KEYS.map((k) => [k, route.query.get(k) ?? undefined]));
    location.hash = href('/board', { ...keep, ...q });
  };

  let todos = $state<Todo[]>([]);
  // On a phone: the filters fold behind a button and one column shows at a
  // time (the In progress one first).
  let filtersOpen = $state(false);
  let phoneCol = $state<Col>('doing');
  $effect(() => {
    const load = () => get<{ todos: Todo[] }>('/todos').then((r) => (todos = r.todos)).catch(() => {});
    load();
    const t = setInterval(load, 30000);
    return () => clearInterval(t);
  });

  const COLS: [Col, string][] = [['pending', 'Pending'], ['doing', 'In progress'], ['done', 'Done']];
  const TASK_COL: Record<Task['status'], Col> = { todo: 'pending', doing: 'doing', blocked: 'doing', done: 'done' };
  // TODOs: scheduled = Pending, due (or its check failed) = In progress and
  // needs you, completed = Done. A check running is in progress too.
  const TODO_COL: Record<Todo['status'], Col> = { open: 'pending', checking: 'doing', due: 'doing', error: 'doing', done: 'done' };
  const DAY = 86_400_000;
  const SOURCE_TAG: Record<string, string> = { review: 'review fix', pr: 'PR fix' };

  // Cancelled agents are left out: their work is neither pending nor done.
  // Finished ones (done, watching their PR) only on request.
  const isFinished = (a: Job) => a.status === 'done' || a.status === 'watching';
  const everyone = $derived((app.state?.jobs ?? []).filter((a) => a.status !== 'cancelled'));
  const repos = $derived([...new Set(everyone.map(repoName))].sort());
  const shown = $derived(everyone.filter((a) => (!only || a.name === only) && (!repo || repoName(a) === repo) && (finished || only || !isFinished(a))));
  const laneOf = (a: Job) => boardLane(a, lanes);

  /** The agent tab that shows a stage's work. */
  function stageTab(s: StageInfo): string {
    if (s.role === 'implement') return 'tasks';
    if (s.role === 'pr') return 'pr';
    return s.gate ? 'spec' : 'activity';
  }

  function agentCards(a: Job): Card[] {
    const lane = laneOf(a);
    const waits = needsYou(a);
    const flow = flowOf(a, app.state?.flows ?? []);
    if (!flow) {
      // Flow `none`: the agent is the one unit of work.
      const col: Col = a.status === 'done' || a.status === 'watching' ? 'done' : a.status === 'queued' ? 'pending' : 'doing';
      return [{ kind: 'stage', key: a.id, lane, col, agent: a, by: agentFor(a), label: a.name, tab: 'terminal', hint: 'no flow', needs: waits }];
    }
    const tasks = a.tasks ?? [];
    const gateTasks = a.gate?.kind === 'commit' ? a.gate.tasks : [];
    const out: Card[] = [];
    let nextShown = false;
    let tasksShown = false;
    const atTasks = flow.stages.find((s) => s.id === a.stage)?.role === 'implement';
    for (const { stage, state } of steps(a, flow)) {
      const current = stage.id === a.stage;
      if (stage.role === 'implement' && tasks.length) {
        // The task list replaces the first implement stage; a later one
        // (bugfix: Fix after Reproduce) works on the same tasks and gets no
        // card. A commit gate marks its tasks; any other wait at such a stage
        // marks the tasks being worked on.
        if (tasksShown) continue;
        tasksShown = true;
        for (const t of tasks) {
          const needs = atTasks && waits && (gateTasks.length ? gateTasks.includes(t.id) : t.status === 'doing');
          out.push({ kind: 'task', key: `${a.id}/${t.id}`, lane, col: TASK_COL[t.status], agent: a, by: agentFor(a, stage.id), task: t, needs });
        }
        continue;
      }
      const col: Col = state === 'ok' || state === 'skip' ? 'done' : state === 'todo' ? 'pending' : 'doing';
      // Without upcoming stages, the next one still shows (a queued agent
      // would otherwise vanish).
      if (col === 'pending' && !upcoming && (nextShown || out.some((c) => c.col === 'doing'))) continue;
      if (col === 'pending') nextShown = true;
      // A later stage already visited: the agent was sent back (review → fix).
      const again = state === 'todo' && (a.visitedStages ?? []).includes(stage.id);
      const hint = state === 'skip' ? 'skipped' : again ? 'again after the fixes' : current && waitsAtGate(a) ? 'waiting for you' : '';
      out.push({ kind: 'stage', key: `${a.id}:${stage.id}`, lane, col, agent: a, by: agentFor(a, stage.id), label: stageLabel(stage), tab: stageTab(stage), hint, needs: current && waits });
    }
    // Fix tasks of a later stage (review, PR) when the implement stage had none.
    if (!flow.stages.some((s) => s.role === 'implement')) {
      for (const t of tasks) out.push({ kind: 'task', key: `${a.id}/${t.id}`, lane, col: TASK_COL[t.status], agent: a, by: agentFor(a, a.stage), task: t, needs: false });
    }
    return out;
  }

  const cards = $derived.by((): Card[] => {
    const out = shown.flatMap(agentCards);
    // TODOs belong to no agent or repository. Completed ones: the last day's,
    // or all with "Finished".
    if (!only && !repo) {
      const now = Date.now();
      for (const t of todos) {
        if (t.status === 'done' && !finished && now - (t.completedAt ?? 0) > DAY) continue;
        const needs = t.status === 'due' || t.status === 'error';
        out.push({ kind: 'todo', key: `todo:${t.id}`, lane: todoLane(lanes), col: TODO_COL[t.status], todo: t, needs });
      }
    }
    return out.filter((c) => !needsOnly || c.needs);
  });
  const when = (ms: number) => new Date(ms).toLocaleString([], { dateStyle: 'short', timeStyle: 'short' });
  /** The unfinished tasks a pending task waits on. */
  function waitsOn(a: Job, t: Task): string[] {
    if (t.status !== 'todo') return [];
    return t.depends.filter((d) => a.tasks?.find((x) => x.id === d)?.status !== 'done');
  }
  const filtered = $derived(!!(only || repo || needsOnly));
  const active = $derived([needsOnly, finished, !!only, !!repo].filter(Boolean).length);
  const laneNames = $derived(laneOrder(cards.map((c) => c.lane)));
</script>

<PageHead title="Board">
  {#snippet actions()}
    <button class="btn sm fbtn" aria-expanded={filtersOpen} onclick={() => (filtersOpen = !filtersOpen)}>Filters{active ? ` (${active})` : ''}</button>
    <span class="fctl" class:open={filtersOpen}>
    <span class="filters">
      <label class="f chk"><input type="checkbox" checked={needsOnly} onchange={(e) => go({ needs: e.currentTarget.checked ? '1' : undefined })} /> <Icon name="handSolid" size={12} solid /> Needs you only</label>
      <label class="f chk"><input type="checkbox" checked={upcoming} onchange={(e) => go({ upcoming: e.currentTarget.checked === (lanes === 'agent') ? undefined : e.currentTarget.checked ? '1' : '0' })} /> Upcoming stages</label>
      <label class="f chk"><input type="checkbox" checked={finished} onchange={(e) => go({ finished: e.currentTarget.checked ? '1' : undefined })} /> Finished</label>
    </span>
    <select aria-label="Swimlanes" value={lanes} onchange={(e) => go({ lanes: e.currentTarget.value === 'none' ? undefined : e.currentTarget.value })}>
      <option value="none">No swimlanes</option><option value="agent">Lanes by job</option><option value="agent-def">Lanes by agent</option><option value="repo">Lanes by repository</option><option value="flow">Lanes by flow</option>
    </select>
    <select aria-label="Agent" value={only} onchange={(e) => go({ agent: e.currentTarget.value || undefined })}>
      <option value="">All jobs</option>
      {#each everyone.filter((a) => finished || !isFinished(a) || a.name === only) as a (a.id)}<option value={a.name}>{a.name}</option>{/each}
    </select>
    {#if repos.length > 1}
      <select aria-label="Repository" value={repo} onchange={(e) => go({ repo: e.currentTarget.value || undefined })}>
        <option value="">All repositories</option>
        {#each repos as r (r)}<option value={r}>{r}</option>{/each}
      </select>
    {/if}
    </span>
  {/snippet}
</PageHead>

<div class="stack">
  {#if cards.length}
    <div class="phonecols">
      <Seg label="Column" value={phoneCol} onchange={(v) => (phoneCol = v)}
        options={COLS.map(([c, n]) => ({ value: c, label: `${n} ${cards.filter((x) => x.col === c).length}` }))} />
    </div>
  {/if}
  {#if !cards.length}
    {#if filtered || everyone.length}
      <p class="empty">Nothing matches these filters.</p>
    {:else}
      <p class="empty">No jobs yet. <a href={href('/new')}>Start one</a> or run <span class="mono">xherd new</span>.</p>
    {/if}
  {:else}
    {#each laneNames as lane (lane)}
      <section class="lane" aria-label={lane || 'Board'}>
        {#if lane}<h2 class="lh">{#if (lanes === 'agent' || lanes === 'agent-def') && lane !== TODO_LANE && lane !== NO_AGENT_LANE}<span class="hue" style:background={agentHue(lane)}></span>{/if}{lane}</h2>{/if}
        <div class="cols" data-show={phoneCol}>
          {#each COLS as [col, name] (col)}
            {@const list = cards.filter((c) => c.lane === lane && c.col === col)}
            <section class="col" data-col={col} aria-label={name}>
              <h3>{name} <span class="hint num">{list.length}</span></h3>
              {#each list as c (c.key)}
                {#if c.kind === 'stage'}
                  <a class="card tk" class:needs={c.needs} style:--hue={agentHue(c.agent.name)} href={href(`/jobs/${c.agent.name}`, { s: c.tab })}>
                    {#if lanes !== 'agent'}<span class="hint mono who">{c.agent.name}</span>{/if}
                    <span class="top"><b>{c.label}</b>{#if c.by}<span class="hint mono by">{c.by}</span>{/if}</span>
                    {#if c.needs}<span class="hint"><Icon name="handSolid" size={12} solid /> {c.hint || 'needs you'}</span>{:else if c.hint}<span class="hint">{c.hint}</span>{/if}
                  </a>
                {:else if c.kind === 'task'}
                  {@const after = waitsOn(c.agent, c.task)}
                  <a class="card tk" class:needs={c.needs} style:--hue={agentHue(c.agent.name)} href={href(`/jobs/${c.agent.name}`, { s: 'tasks' })}>
                    <span class="top"><span class="hint mono" class:who={lanes !== 'agent'}>{lanes === 'agent' ? '' : `${c.agent.name} · `}{c.task.id}</span><span class="right">{#if c.task.source && SOURCE_TAG[c.task.source]}<span class="pill">{SOURCE_TAG[c.task.source]}</span>{/if}{#if c.by}<span class="hint mono by">{c.by}</span>{/if}</span></span>
                    <span>{c.task.title}</span>
                    {#if after.length}<span class="hint">after {after.join(', ')}</span>{/if}
                    {#if c.task.status === 'blocked'}<span class="hint">⛔ Blocked{c.task.blockedReason ? `: ${c.task.blockedReason}` : ''}</span>{/if}
                    {#if c.needs}<span class="hint"><Icon name="handSolid" size={12} solid /> needs you</span>{/if}
                  </a>
                {:else}
                  {@const t = c.todo}
                  <a class="card tk" class:needs={c.needs} href={href('/todos')}>
                    {#if !lane}<span class="hint">TODO</span>{/if}
                    <span>{t.title}</span>
                    <span class="hint">{#if c.needs}<Icon name="handSolid" size={12} solid /> {/if}{t.status === 'done' ? `completed ${agoText(t.completedAt ?? t.due)}` : t.status === 'error' ? 'check failed' : t.status === 'checking' ? 'checking now…' : `${t.status === 'due' ? 'due' : t.condition ? 'next check' : 'scheduled'} ${when(t.due)}`}</span>
                  </a>
                {/if}
              {/each}
            </section>
          {/each}
        </div>
      </section>
    {/each}
  {/if}
</div>

<style>
  .lane { display: flex; flex-direction: column; gap: 8px; margin-bottom: 18px; }
  .lh { font-size: 14px; margin: 0; padding-bottom: 4px; border-bottom: 1px solid var(--fence-soft); }
  /* Columns side by side; they scroll sideways when they do not fit (on a
     phone, one column and a bit of the next). */
  .cols { display: grid; grid-auto-flow: column; grid-auto-columns: minmax(180px, 1fr); gap: 12px; align-items: start; overflow-x: auto; padding-bottom: 6px; }
  .fctl { display: contents; }
  .fbtn, .phonecols { display: none; }
  /* A phone shows one column, chosen above the lanes, and folds the filters. */
  @media (max-width: 760px) {
    .fbtn { display: inline-flex; }
    .fctl { display: none; }
    .fctl.open { display: flex; flex-wrap: wrap; gap: 8px; width: 100%; }
    .fctl select { flex: 1 1 140px; }
    .phonecols { display: block; }
    .phonecols :global(.seg) { width: 100%; }
    .phonecols :global(.seg button) { flex: 1; }
    .cols { grid-auto-flow: row; grid-auto-columns: auto; overflow: visible; }
    .cols[data-show="pending"] .col:not([data-col="pending"]),
    .cols[data-show="doing"] .col:not([data-col="doing"]),
    .cols[data-show="done"] .col:not([data-col="done"]) { display: none; }
  }
  .col { display: flex; flex-direction: column; gap: 8px; min-height: 40px; background: var(--pen-2); border-radius: var(--r-card); padding: 8px; }
  .col h3 { font-size: 13px; margin: 0; padding: 2px 4px; }
  a.tk { display: flex; flex-direction: column; gap: 4px; padding: 10px 12px; color: inherit; text-decoration: none; font-size: 13px; }
  .tk:hover { border-color: var(--accent); }
  .filters { display: flex; flex-wrap: wrap; align-items: center; gap: 6px 16px; margin-right: 8px; }
  .hue { display: inline-block; width: 9px; height: 9px; border-radius: 50%; margin-right: 8px; }
  /* Without lanes by agent, the agent's colour marks whose card it is. */
  .who::before { content: ''; display: inline-block; width: 8px; height: 8px; border-radius: 50%; background: var(--hue); margin-right: 6px; }
  .right { display: inline-flex; align-items: center; gap: 6px; min-width: 0; }
  .by { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }
  .top { display: flex; align-items: center; justify-content: space-between; gap: 6px; }
  .tk.needs { border-color: var(--gate); box-shadow: inset 3px 0 0 var(--gate); }
</style>
