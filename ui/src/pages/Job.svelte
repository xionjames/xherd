<script lang="ts">
  // Job page: your-call band, hero (name, meta, actions, progress), tabs of
  // panels from the registry.
  import Icon from '../components/Icon.svelte';
  import TicketPill from '../components/TicketPill.svelte';
  import AgentDot from '../components/AgentDot.svelte';
  import Stepper from '../components/Stepper.svelte';
  import StatusPill from '../components/StatusPill.svelte';
  import YourCallBand from '../components/YourCallBand.svelte';
  import Dialog from '../components/Dialog.svelte';
  import Callout from '../components/Callout.svelte';
  import SetupCard from '../components/SetupCard.svelte';
  import TeardownCard from '../components/TeardownCard.svelte';
  import TicketPrompt from '../components/TicketPrompt.svelte';
  import ProfilePrompt from '../components/ProfilePrompt.svelte';
  import SuggestAgent from '../components/SuggestAgent.svelte';
  import type { Job } from '../lib/types';
  import { app, upsertJob } from '../lib/store.svelte';
  import { route, href, go } from '../lib/router.svelte';
  import { PANELS, agentTabs } from '../lib/panels';
  import { viewOf } from '../lib/jobView.svelte';
  import { canPush, flowOf, prGate } from '../lib/flow';
  import { defaultTab } from '../lib/jobs';
  import { agentRunning, agoText, holdsComments, needsYou, repoName, shortBase, waitsAtGate } from '../lib/format';
  import { pendingOf } from '../lib/pending.svelte';
  import { pendingCount } from '../lib/pending';
  import { continueJob, get, post } from '../lib/api';
  import { showError } from '../lib/errors.svelte';
  import { MODE_HINT, modes } from '../lib/modes';
  import { limitMovedText, limitWaitText } from '../lib/limit';
  import ModelInput from '../components/ModelInput.svelte';
  import { canChooseModel, validModel } from '../lib/models';
  import NoOrigin from '../components/NoOrigin.svelte';
  import OpenMenu from '../components/OpenMenu.svelte';
  import { loadChanges, yourChanges } from '../lib/changes.svelte';
  import { bandText, changedOutside } from '../lib/changes';
  import { agentLabel, agentOf, canContinue, canMarkDone, canShipWithoutOrigin, changedSince, hasAgents, jobAgent, promoteTargets, waitsForAgent } from '../lib/agents';
  import ActionPanel from '../panels/Action.svelte';
  import SaveActions from '../components/SaveActions.svelte';
  import CommitFirst from '../components/CommitFirst.svelte';
  import { actionOfTab, defaultOpen, groups, headerMarks, headerText, lastResult, MARK_ICON, tabId as actionTab, visible, type GroupKind } from '../lib/actions';

  let { agent }: { agent: Job } = $props();
  // Work log (spec §16.4): while this page is visible and focused, tell the
  // daemon every 30 s so the user's time on the agent is counted.
  const timeId = $derived(agent.id);
  $effect(() => {
    const id = timeId;
    if (app.device) return; // the heartbeat is for the user only
    const t = setInterval(() => {
      if (document.visibilityState === 'visible' && document.hasFocus()) post(`/jobs/${id}/user-time`, { ms: 30000 }).catch(() => {});
    }, 30000);
    return () => clearInterval(t);
  });
  // "Your changes" (#296, R2): read again when the job moves (a stop, a gate, a
  // commit) and when the user comes back from another program.
  const changesKey = $derived(
    `${agent.id}|${agent.status}|${agent.lastActivity}|${JSON.stringify(agent.gate ?? null)}|${JSON.stringify(agent.commits ?? [])}|${agent.worktreeRemovedAt}`,
  );
  $effect(() => { void changesKey; loadChanges(timeId); });
  const yoursCount = $derived(
    app.device ? 0 : changedOutside(agent, yourChanges(agent.id)?.files.length ?? 0),
  );
  let commitFirst = $state<CommitFirst>();
  let confirmCancel = $state(false);
  let saveOpen = $state(false);
  let menu = $state(false);
  const flow = $derived(flowOf(agent, app.state?.flows ?? []));
  // The saved agent this job started from (R23): a link while it exists, plain
  // text after it was deleted; "changed since" opens the diff of its versions.
  const curAgent = $derived(jobAgent(agent));
  const def = $derived(agentOf(agent, app.state?.agents));
  const newer = $derived(changedSince(agent, def));
  const queuedForAgent = $derived(waitsForAgent(agent, app.state?.agents ?? []));
  // The first tab is the chat when the job opens in it (the choice of this job, else Settings).
  // An ACP job has only the chat.
  const chatOn = $derived(agent.driver === 'acp' ||
    viewOf(agent.id, !!app.state?.plugins.find((p) => p.name === agent.runtime)?.chat,
      (app.state?.config.ui as { jobView?: unknown } | undefined)?.jobView) === 'chat');
  const chatTab = $derived(chatOn || app.device);
  // A device reaches the chat and the read-only tabs, not terminals, tickets or agent memory (R5).
  const hasChat = $derived(agent.driver === 'acp' || !!app.state?.plugins.find((p) => p.name === agent.runtime)?.chat);
  const tabs = $derived(agentTabs(agent)
    .filter((t) => !app.device || (t.id === 'terminal' ? hasChat : !['ticket', 'agent-memory'].includes(t.id)))
    .map((t) => (t.id === 'terminal' && chatTab ? { ...t, label: 'Chat' } : t)));
  const stageRole = $derived(flow?.stages.find((s) => s.id === agent.stage)?.role);
  const fallback = $derived(defaultTab(agent.gate, stageRole, !!agent.tasks?.length));
  const tabId = $derived(tabs.find((t) => t.id === route.query.get('s'))?.id ?? fallback);
  const tab = $derived(tabs.find((t) => t.id === tabId) ?? tabs[0]);
  const Panel = $derived(tab ? PANELS[tab.panel] : undefined);
  // Services and Actions after the tabs (R24): open by default with at most 4
  // entries; the choice is kept per viewer; under 760px a group is a sheet.
  const KINDS: GroupKind[] = ['service', 'task'];
  const grouped = $derived(groups(app.device ? [] : agent.actions));
  const openKey = (k: GroupKind) => `xherd.actions.${k}`;
  let openSet = $state<Partial<Record<GroupKind, boolean>>>({});
  let showAll = $state<Partial<Record<GroupKind, boolean>>>({});
  let sheet = $state<GroupKind | null>(null);
  function isOpen(k: GroupKind): boolean {
    const o = openSet[k];
    if (o !== undefined) return o;
    try {
      const s = localStorage.getItem(openKey(k));
      if (s === '1' || s === '0') return s === '1';
    } catch { /* private mode */ }
    return defaultOpen(grouped[k].length);
  }
  function toggleGroup(k: GroupKind) {
    if (window.matchMedia('(max-width: 760px)').matches) { sheet = sheet === k ? null : k; return; }
    const next = !isOpen(k);
    openSet[k] = next;
    try { localStorage.setItem(openKey(k), next ? '1' : '0'); } catch { /* private mode */ }
  }
  const actionSel = $derived(route.query.get('s'));
  // `?s=act-<id>` opens an action's page instead of a tab's panel (R25).
  const openAction = $derived(actionOfTab(actionSel));
  const live = $derived(['running', 'waiting-input', 'blocked', 'idle'].includes(agent.status));

  function badge(id: string): { n: string | number; tone: string } | undefined {
    // A gate autonomy will approve at the stop gets no ✋ (R4).
    const g = waitsAtGate(agent) ? agent.gate : undefined;
    if (id === 'spec' && g?.kind === 'docs' && !prGate(g)) return { n: '✋', tone: 'g' };
    if (id === 'pr' && prGate(g)) return { n: '✋', tone: 'g' };
    if (id === 'changes' && g?.kind === 'commit') return { n: '✋', tone: 'g' };
    if (id === 'tasks' && agent.tasks?.length) {
      const blocked = agent.tasks.filter((t) => t.status === 'blocked').length;
      return blocked ? { n: blocked, tone: 'h' } : { n: `${agent.tasks.filter((t) => t.status === 'done').length}/${agent.tasks.length}`, tone: '' };
    }
    if (id === 'commits' && canPush(agent)) return { n: '✋', tone: 'g' };
    if (id === 'commits' && agent.commits?.length) return { n: agent.commits.length, tone: '' };
    if (id === 'memory' && agent.memoryProposal) return { n: '✋', tone: 'g' };
    if (id === 'agent-memory' && agent.agentMemoryProposal) return { n: '✋', tone: 'g' };
    return undefined;
  }

  const finished = $derived(['done', 'cancelled'].includes(agent.status));
  // A job with agents gets its runtime, model, autonomy and tools from them:
  // shown as facts. Changing one here pins the job to the current agent (it
  // stops switching agents per stage), so it takes a deliberate click.
  let override = $state(false);
  // Branch, runtime, times and the controls are behind Details, closed on each job.
  let details = $state(false);
  $effect(() => { void timeId; override = false; details = false; });
  const owned = $derived(hasAgents(agent) && !agent.pinned && !override && !finished);
  async function setAutonomy(e: Event) {
    const level = (e.currentTarget as HTMLSelectElement).value;
    try { upsertJob((await post<{ job: Job }>(`/jobs/${agent.id}/autonomy`, { level })).job); }
    catch (err) { showError('Could not change the autonomy', err); }
  }

  async function setMode(e: Event) {
    const mode = (e.currentTarget as HTMLSelectElement).value;
    try { upsertJob((await post<{ job: Job }>(`/jobs/${agent.id}/mode`, { mode })).job); }
    catch (err) { showError('Could not change the tool permissions', err); }
  }

  const canModel = $derived(canChooseModel(app.state?.plugins, agent.runtime ?? 'claude-code'));
  async function setModel(model: string) {
    if (!validModel(model)) { showError('Could not change the model', new Error('Letters, digits and . _ : / @ - [ ] only')); return; }
    if (model.trim() === (agent.model ?? '')) return;
    try { upsertJob((await post<{ job: Job }>(`/jobs/${agent.id}/model`, { model: model.trim() })).job); }
    catch (err) { showError('Could not change the model', err); }
  }

  async function act(action: string, label: string, body?: unknown) {
    menu = false;
    try { upsertJob((await post<{ job: Job }>(`/jobs/${agent.id}/${action}`, body)).job); }
    catch (e) { showError(label, e); }
  }

  // Continue a done or cancelled job as a new one (the daemon creates it), then open it.
  const from = $derived(agent.continuedFrom ? app.state?.jobs.find((j) => j.id === agent.continuedFrom) : undefined);
  const continuations = $derived((app.state?.jobs ?? []).filter((j) => j.continuedFrom === agent.id));
  async function continueAsNew() {
    try {
      const r = await continueJob(agent.id);
      upsertJob(r.job);
      go(`/jobs/${r.job.name}`);
      if (r.warning) showError('Continued, with a note', r.warning);
    } catch (e) { showError('Could not continue the job', e); }
  }

  // Comments and answers not sent yet keep the band on every tab (R8).
  const unsent = $derived(pendingCount(pendingOf(agent.id), agent.gate?.kind === 'docs' ? (agent.gate.asked ?? []) : []));

  // Worktree removal (R12–R14): by hand only, the branch and record stay.
  let removeWithCancel = $state(false);
  let confirmRemove = $state(false);
  const removed = $derived(agent.worktreeRemovedAt != null);
  const canRemove = $derived(finished && !removed && !!agent.workdir);
  const tearingDown = $derived(agent.teardown?.state === 'running');
  function openCancel() { menu = false; removeWithCancel = false; confirmCancel = true; }
</script>

<svelte:window onfocus={() => loadChanges(agent.id)} />

{#if needsYou(agent) || holdsComments(agent, unsent)}<YourCallBand {agent} {flow} tabId={tab?.id} chat={chatTab} />{/if}
{#if !app.device}
  <TicketPrompt {agent} />
  <ProfilePrompt {agent} />
  <SuggestAgent {agent} bind:open={saveOpen} />
{/if}
{#if curAgent?.skills?.some((s) => !s.installed)}
  <Callout tone="info">{#each curAgent.skills.filter((s) => !s.installed) as s (s.name)}<div>
    Skill <b>{s.name}</b> was not installed: {s.skipped ?? 'skipped'}.</div>{/each}</Callout>
{/if}
{#if yoursCount}
  <Callout tone="info">{bandText(yoursCount)}. <a href={href(`/jobs/${agent.name}`, { s: 'changes', view: 'yours' })}>See your changes</a></Callout>
{/if}
{#if agent.mcpWarning}
  <Callout tone="info">{agent.mcpWarning}</Callout>
{/if}
{#if agent.lowered?.length}
  <Callout tone="info">{#each agent.lowered as l (l.field)}<div>
    {l.field === 'autonomy' ? 'Autonomy' : 'Tool permissions'} was lowered from <b>{l.from}</b> to <b>{l.to}</b> by the repository profile <b>{l.profile}</b> ("at most").</div>{/each}</Callout>
{/if}
{#if agent.limitWait && agent.status === 'paused'}
  <Callout tone="info">
    <div class="row">
      <span>{limitWaitText(agent.limitWait)}</span>
      <button class="btn" onclick={() => act('resume', 'Could not resume')}>Resume now</button>
      <button class="btn" onclick={() => act('cancel-wait', 'Could not cancel the wait')}>Cancel wait</button>
    </div>
  </Callout>
{:else if agent.limitMove}
  <Callout tone="info">{limitMovedText(agent.limitMove)}</Callout>
{/if}

<header class="hero">
  <div class="htop">
    <div class="hid">
      <div class="row">
        <span class="lbl">{repoName(agent)} · {agent.flow ?? 'no flow'}</span>
        <TicketPill ticket={agent.ticket} />
      </div>
      <div class="hline">
        <h1 class="hname"><AgentDot {agent} />{agent.name}</h1><StatusPill {agent} />
          {#if curAgent}
            <span class="hagent">agent {#if def}<a href={href(`/agents/${def.name}`)}>{agentLabel(curAgent.name, curAgent.source)}</a>{:else}{agentLabel(curAgent.name, curAgent.source)}{/if} <span class="muted">v{curAgent.version}</span>
              {#if newer && def}<a class="hint" href={href(`/agents/${def.name}`, { s: 'versions', since: String(curAgent.version) })} title="This job keeps the settings it started with">· agent changed since this job started (now v{def.version})</a>{/if}
              {#if curAgent.fellBack}<span class="hint" title="The agent's runtime was off when the job started"> · fell back to {curAgent.runtime}</span>{/if}
              {#if queuedForAgent}<span class="hint"> · waits for its agent: {def?.liveJobs} of {def?.maxLiveJobs} live jobs</span>{/if}</span>
          {/if}
        {#if !finished && agent.permissionMode === 'all'}<span class="pill halt" title={MODE_HINT.all}><Icon name="alert" />tools all</span>{/if}
        {#if !finished && agent.autonomy === 'important' && agent.flow && agent.flow !== 'none'}<span class="pill" title="Autonomy">autonomy important</span>{/if}
        <button class="btn ghost sm" aria-expanded={details} onclick={() => (details = !details)}>Details<span class="hchev" class:shut={!details}><Icon name="chevron" size={14} /></span></button>
      </div>
      {#if details}<div class="hmeta">
        <div class="hfacts">
          {#if agent.base}<span class="mono">{agent.branch} ← {shortBase(agent)}</span>{/if}
          <span>{agent.runtime ?? 'claude-code'}</span>
          {#if curAgent?.provider ?? agent.provider}<span class="mono" title="Model provider">via {curAgent?.provider ?? agent.provider}</span>{/if}
          {#if !canModel && agent.model}<span class="mono">{agent.model}</span>{/if}
          {#if owned}
            {#if canModel && agent.model}<span class="mono" title="Model">{agent.model}</span>{/if}
            {#if agent.flow && agent.flow !== 'none'}<span title="Autonomy">autonomy {agent.autonomy ?? 'ask'}</span>{/if}
            {#if agent.permissionMode}<span title={MODE_HINT[agent.permissionMode]}>tools {agent.permissionMode}</span>{/if}
          {/if}
          {#if agent.triage}<span title="The flow was chosen by triage">Flow chosen by triage: {agent.triage.flow} — {agent.triage.reason}</span>{/if}
          {#if from}<span>continues <a href={href(`/jobs/${from.name}`)}>{from.name}</a></span>{/if}
          {#each continuations as c (c.id)}<span>continued by <a href={href(`/jobs/${c.name}`)}>{c.name}</a></span>{/each}
          <span>started {agoText(agent.createdAt)}</span>
          <span>active {agoText(agent.lastActivity)}</span>
        </div>
        <div class="hctl">
          {#if app.device}
            <!-- a device does not change model, autonomy or tools -->
          {:else if owned}
            <!-- "Override for this job" lives in the More menu -->
          {:else}
          {#if canModel}
            {#key agent.model}
              <label class="hfield" title="Empty = the runtime's default. A change applies from the next session start (approved gate, resume)."><span>model</span>
                <ModelInput inline runtime={agent.runtime ?? 'claude-code'} value={agent.model ?? ''} placeholder="default" disabled={finished} onchange={setModel} /></label>
            {/key}
          {/if}
          {#if agent.flow && agent.flow !== 'none'}
            <label class="hfield"><span>autonomy</span>
              <select aria-label="Autonomy" value={agent.autonomy ?? 'ask'} disabled={finished} onchange={setAutonomy}>
                <option value="ask">ask</option><option value="important">important</option>
              </select></label>
          {/if}
          {#if agent.permissionMode}
            <label class="hfield" title={`${MODE_HINT[agent.permissionMode]} A change applies from the next session start (approved gate, resume).`}><span>tools</span>
              <select aria-label="Tool permissions" value={agent.permissionMode} disabled={finished} onchange={setMode}>
                {#each modes(!!app.state?.sandbox) as m (m)}<option value={m}>{m}</option>{/each}
              </select></label>
          {/if}
          {/if}
        </div>
      </div>{/if}
    </div>
    <div class="row">
      {#if agent.askHold}
        <button class="btn" title="End the session you started with Ask" onclick={() => act('finish', 'Could not finish')}><Icon name="pause" />Finish</button>
      {:else if agent.status === 'paused' || agent.status === 'parked' || agent.status === 'error' || agent.status === 'watching'}
        <button class="btn" onclick={() => act('resume', 'Could not resume')}><Icon name="play" />Resume</button>
      {:else if live && agent.pauseRequestedAt}
        <button class="btn" disabled title="Waiting for the agent to write its handoff note"><Icon name="pause" />Pausing…</button>
      {:else if live}
        <button class="btn" onclick={() => act('pause', 'Could not pause')}><Icon name="pause" />Pause</button>
      {/if}
      {#each promoteTargets(agent) as to (to)}
        <button class="btn" title={`This change needs more than the ${agent.flow} flow: continue it in the ${to} flow, at the ${to === 'plan' ? 'plan' : 'spec'} step. The branch and commits are kept.`} onclick={() => act('promote', 'Could not promote it', { flow: to })}>Promote to {to}</button>
      {/each}
      {#if canContinue(agent) && !app.device}
        <button class="btn" title="Start a new job from this one: same repository and settings, on this job's branch, with its memory.md. This job is left as it is." onclick={continueAsNew}>Continue as new job</button>
      {/if}
      {#if agent.workdir && !removed && !app.device}
        <OpenMenu job={agent.id} label="Open worktree in…" />
      {/if}
      {#if canRemove && !app.device}
        <button class="btn danger" title={tearingDown ? 'Teardown is running' : 'Delete the worktree folder; the branch is kept'} disabled={tearingDown} onclick={() => (confirmRemove = true)}>Remove worktree…</button>
      {/if}
      {#if !app.device}<div class="anchor">
        <button class="btn icon" aria-label="More actions" aria-expanded={menu} onclick={() => (menu = !menu)}><Icon name="more" /></button>
        {#if menu}
          <div class="pop" role="menu">
            {#if canMarkDone(agent)}
              <button role="menuitem" class="btn ghost" title="This job has no pull request to merge: end it here" onclick={() => { menu = false; commitFirst?.before(() => act('mark-done', 'Could not mark it done')); }}>Mark done</button>
            {/if}
            {#if owned && !app.device}
              <button role="menuitem" class="btn ghost" title="Set the model, autonomy or tools for this job only. The job then stops switching agents at each stage." onclick={() => { menu = false; override = true; details = true; }}>Override for this job…</button>
            {/if}
            {#if !hasAgents(agent)}
              <button role="menuitem" class="btn ghost" onclick={() => { menu = false; saveOpen = true; }}>Save as agent…</button>
            {/if}
            <button role="menuitem" class="btn ghost danger" disabled={finished} onclick={openCancel}>Cancel job…</button>
          </div>
        {/if}
      </div>{/if}
    </div>
  </div>
  <Stepper {agent} {flow} />
</header>

<div class="aview">
  <nav class="vnav" aria-label="Job">
    {#each tabs as t (t.id)}
      {@const b = badge(t.id)}
      <a class="vtb" data-job-tab class:on={t.id === tab?.id} aria-current={t.id === tab?.id ? 'page' : undefined}
        href={href(`/jobs/${agent.name}`, { s: t.id })}>
        <Icon name={t.icon} />{t.label}{#if t.id === 'terminal' && agentRunning(agent.status)}<span class="tdot" title="Agent running"></span><span class="sr">Agent running</span>{/if}{#if b?.n === '✋'}<span class="tc mark {b.tone}" title="Needs you"><Icon name="handSolid" size={16} solid /></span>{:else if b}<span class="tc {b.tone}">{b.n}</span>{/if}
      </a>
    {/each}
    {#each KINDS as k (k)}
      {#if grouped[k].length}
        {@const marks = headerMarks(grouped[k])}
        {@const open = isOpen(k)}
        {@const list = visible(grouped[k], !!showAll[k])}
        <div class="agrp">
          <button class="agh" aria-expanded={open || sheet === k} aria-label={headerText(k, grouped[k])} title={headerText(k, grouped[k])} onclick={() => toggleGroup(k)}>
            <span class="agc" class:shut={!(open || sheet === k)} aria-hidden="true"><Icon name="chevron" size={14} /></span>
            <span class="agt">{k === 'service' ? 'Services' : 'Actions'}</span>
            <span class="agn">
              {#if marks.running && k === 'service'}<span class="tdot" aria-hidden="true"></span>{marks.running} of {grouped[k].length}{:else}{grouped[k].length}{/if}
              {#if !open && marks.approval}<span class="am gt" title="Waiting for your approval">?</span>{/if}
            </span>
          </button>
          <div class="agl" class:open class:sheet={sheet === k}>
            {#each list.shown as a (a.def.id)}
              {@const r = lastResult(a)}
              <a class="vtb act" class:on={actionSel === actionTab(a.def.id)} href={href(`/jobs/${agent.name}`, { s: actionTab(a.def.id) })}
                aria-current={actionSel === actionTab(a.def.id) ? 'page' : undefined} onclick={() => (sheet = null)}>
                <span class="ad {r.tone}" title={r.text}><span aria-hidden="true"><Icon name={MARK_ICON[r.icon] ?? 'circle'} size={14} /></span><span class="sr">{r.text}</span></span>
                <span class="al">{a.def.label || a.def.id}</span>
                {#if a.source === 'profile'}<span class="tc" title="From the repository profile">repo</span>{/if}
              </a>
            {/each}
            {#if list.hidden}
              <button class="btn ghost aall" onclick={() => (showAll[k] = true)}>Show all ({grouped[k].length})</button>
            {/if}
          </div>
        </div>
      {/if}
    {/each}
  </nav>
  <div class="apanel">
    <SetupCard job={agent} onretry={() => act('resume', 'Could not retry the setup')} />
    <TeardownCard job={agent} onremove={(skipTeardown) => act('remove-worktree', 'Could not remove the worktree', { skipTeardown })} />
    {#if removed && tab?.worktree}
      <Callout tone="plain">The worktree was removed {agoText(agent.worktreeRemovedAt ?? 0)}. The branch <span class="mono">{agent.branch}</span> is kept.</Callout>
    {:else if openAction}
      {#key `${agent.id}/${openAction}`}<ActionPanel {agent} actionId={openAction} />{/key}
    {:else if Panel}
      {#key agent.id}{#if !app.device}<SaveActions {agent} />{/if}{#if canShipWithoutOrigin(agent) && !app.device}<NoOrigin {agent} />{/if}<Panel {agent} />{/key}
    {/if}
  </div>
</div>

{#snippet removeWarning()}
  {#if agent.status === 'done' && agent.noOrigin && agent.repo}Your files are saved in <span class="mono">{agent.repo}</span>. Removing the worktree only deletes this job's working copy and its notes.{:else}Uncommitted changes and the spec documents in <span class="mono">.xherd/</span> are deleted. The branch <span class="mono">{agent.branch}</span> and the job's record are kept.{/if}
{/snippet}

<CommitFirst bind:this={commitFirst} {agent} />

{#if confirmCancel}
  <Dialog title="Cancel {agent.name}?" onclose={() => (confirmCancel = false)}>
    <p>The job's session ends and it will not run again. Its branch stays{removeWithCancel ? '' : ', and so does its worktree'}.</p>
    {#if agent.workdir && !removed}
      <label class="f chk"><input type="checkbox" bind:checked={removeWithCancel} /> Also remove the worktree</label>
      {#if removeWithCancel}<p class="hint">{@render removeWarning()}</p>{/if}
    {/if}
    {#snippet actions()}
      <button class="btn ghost" onclick={() => (confirmCancel = false)}>Keep it</button>
      <button class="btn danger" onclick={() => { confirmCancel = false; act('cancel', 'Could not cancel', removeWithCancel ? { removeWorktree: true } : undefined); }}>Cancel job</button>
    {/snippet}
  </Dialog>
{/if}

{#if confirmRemove}
  <Dialog title="Remove the worktree of {agent.name}?" onclose={() => (confirmRemove = false)}>
    <p>{@render removeWarning()}</p>
    {#snippet actions()}
      <button class="btn ghost" onclick={() => (confirmRemove = false)}>Keep it</button>
      <button class="btn danger" onclick={() => { confirmRemove = false; act('remove-worktree', 'Could not remove the worktree'); }}>Remove worktree</button>
    {/snippet}
  </Dialog>
{/if}

<style>
  .hagent { font-size: 12px; color: var(--ink-3); }
  .hchev { display: inline-flex; transition: transform .15s var(--ease); }
  .hchev.shut { transform: rotate(-90deg); }
</style>
