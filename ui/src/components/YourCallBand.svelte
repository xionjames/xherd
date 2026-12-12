<script lang="ts">
  // The full-width band shown when the agent waits on the human: what to
  // decide, why it is held, and the decision controls.
  import Icon from './Icon.svelte';
  import Dialog from './Dialog.svelte';
  import type { Job, FlowInfo, GitFinding } from '../lib/types';
  import { get, post } from '../lib/api';
  import { app, upsertJob } from '../lib/store.svelte';
  import { reads } from '../lib/reads.svelte';
  import { showError } from '../lib/errors.svelte';
  import { ago } from '../lib/format';
  import { prGate, stageLabel } from '../lib/flow';
  import { reviewDecision, fixMessage } from '../lib/review';
  import { reviews, loadFindings, findingsKey, clearChoices } from '../lib/reviewState.svelte';
  import { href } from '../lib/router.svelte';
  import { offersCommitFirst } from '../lib/changes';
  import CommitFirst from './CommitFirst.svelte';

  let { agent, flow, tabId }: { agent: Job; flow?: FlowInfo; tabId?: string } = $props();
  let text = $state('');
  let busy = $state(false);
  // Open questions are answered in the Documents panel, on their items (R-105a).
  const openQuestions = $derived(agent.gate?.kind === 'docs' ? (agent.gate.questions?.length ?? 0) + (agent.gate.asked?.length ?? 0) : 0);
  // R-688: what the git doctor says about the host a git-access block is about.
  const gitBlocked = $derived(agent.status === 'blocked' && agent.blockReason === 'git access');
  const agentId = $derived(agent.id);
  let doctor = $state<{ host: string; first?: GitFinding; checking: boolean; error?: string } | null>(null);
  async function checkGit() {
    doctor = { host: '', checking: true };
    try {
      const r = await get<{ host: string; findings: GitFinding[] }>(`/jobs/${agentId}/git-access`);
      doctor = { host: r.host, first: r.findings.find((f) => !f.ok), checking: false };
    } catch (e) {
      doctor = { host: '', checking: false, error: e instanceof Error ? e.message : String(e) };
    }
  }
  $effect(() => { if (gitBlocked && agentId) checkGit(); else doctor = null; });
  // The band stays one line high; long text opens on demand.
  let open = $state(false);
  let answerBox = $state<HTMLTextAreaElement>();
  // The answer box grows with its text, from one line up to four.
  $effect(() => {
    text;
    if (!answerBox) return;
    answerBox.style.height = 'auto';
    answerBox.style.height = `${Math.min(answerBox.scrollHeight, 98)}px`;
  });

  const g = $derived(agent.gate);
  // Commit gate: the message xherd commits with, editable before approving.
  let msg = $state('');
  let msgFor = '';
  const proposed = $derived(g?.kind === 'commit' ? (g.message ?? g.subject) : '');
  $effect(() => {
    const key = g?.kind === 'commit' ? `${g.id}|${proposed}` : '';
    if (key !== msgFor) { msgFor = key; msg = proposed; }
  });
  const fresh = $derived(app.state?.config.freshSessions !== false);
  const nextStage = $derived.by(() => {
    if (!flow || !g || g.kind !== 'docs') return undefined;
    const i = flow.stages.findIndex((s) => s.id === g.stage);
    return i >= 0 ? flow.stages[i + 1] : undefined;
  });
  // The review gate has one button, which follows the fix/skip choices. The
  // band loads the findings itself: the table may not be open.
  const atReview = $derived(g?.kind === 'docs' && g.role === 'review');
  const key = $derived(findingsKey(agent));
  $effect(() => { if (atReview) loadFindings(agentId, key); });
  const review = $derived(reviews[agentId]);
  // Findings of an older round count as still loading.
  const current = $derived(review?.loaded === key ? review : undefined);
  const decision = $derived(atReview ? reviewDecision({
    findings: current?.findings ?? null,
    error: current?.error ?? null,
    choices: current?.choices ?? {},
    next: nextStage && stageLabel(nextStage),
    fresh,
  }) : undefined);
  // Continuing with a major or blocker unfixed is confirmed first. Holds the
  // job and round it was asked for, so the question never carries over.
  let asked = $state('');
  const asking = $derived(asked === `${agentId}|${key}` && decision?.action === 'continue' && !decision.disabled);
  const answering = $derived(!g || g.kind === 'question');
  // Triage (R6, R10): an `auto` job's flow is chosen by confirming the agent's
  // pick (flow-pick gate) or, on its question, by picking one here.
  const picking = $derived(g?.kind === 'flow-pick');
  const autoJob = $derived(agent.pack === 'xherd' && agent.flow === 'auto' && !agent.triage);
  const canPick = $derived(picking || (autoJob && answering));
  const candidates = $derived(
    (app.state?.flows ?? []).filter((f) => f.pack === (g?.kind === 'flow-pick' ? g.pack : agent.pack) && f.description && f.flow !== 'auto' && f.flow !== 'none'),
  );
  let chosen = $state('');
  let chosenFor = '';
  $effect(() => {
    const key = g?.kind === 'flow-pick' ? `${agent.id}|${g.pack}/${g.flow}` : `${agent.id}|`;
    if (key !== chosenFor) { chosenFor = key; chosen = g?.kind === 'flow-pick' ? `${g.pack}/${g.flow}` : ''; }
  });
  const chosenFlow = $derived(candidates.find((f) => `${f.pack}/${f.flow}` === chosen));
  function pickFlow() {
    if (!chosenFlow) return;
    run('pick-flow', { flow: chosenFlow.flow, pack: chosenFlow.pack }, 'Could not pick the flow');
  }
  const approvable = $derived(g?.kind === 'docs' || g?.kind === 'commit');
  // The user approves what they read: the controls show on the tab that
  // holds it; elsewhere the band offers a button that goes there.
  // A PR round's plan is decided comment by comment in the Pull request tab.
  const prRound = $derived(prGate(g));
  const reviewTab = $derived(prRound ? 'pr' : g?.kind === 'docs' ? 'spec' : g?.kind === 'commit' ? 'changes' : undefined);
  const reviewing = $derived(!approvable || tabId === reviewTab);
  const openLabel = $derived(
    prRound ? 'Decide the PR comments' : g?.kind === 'docs' ? `Open ${g.files[0]?.path.split('/').pop() ?? 'the document'}` : 'Review the changes',
  );
  const reviewHref = $derived(
    href(`/jobs/${agent.name}`, !prRound && g?.kind === 'docs' && g.files[0] ? { s: 'spec', doc: g.files[0].path } : { s: reviewTab ?? 'changes' }),
  );

  const title = $derived.by(() => {
    if (!g) return agent.status === 'blocked' ? (agent.blockReason ? `the agent is blocked: ${agent.blockReason}` : 'the agent is blocked') : 'the agent asks you';
    switch (g.kind) {
      case 'docs': if (prRound) return 'the agent\'s plan for the PR comments is ready';
        return `${g.files.map((f) => f.path).join(', ') || g.stage} ${g.files.length > 1 ? 'are' : 'is'} ready for review`;
      case 'commit': return `commit ${g.id} is ready`;
      case 'question': return 'the agent asks you';
      case 'flow-pick': return `triage picked the ${g.flow} flow`;
      case 'pr-triage': return `${g.count} new PR review comments`;
      case 'pr-replies': return `${g.count} PR replies to approve`;
    }
  });
  const line = $derived.by(() => {
    const wait = `Waiting ${ago(agent.statusSince)}.`;
    if (!g) return wait;
    if (decision) return `${decision.line} ${wait}`;
    if (g.kind === 'docs') {
      const how = fresh ? ' in a fresh session' : '';
      if (prRound) return `Check fix, reply or skip on each comment, then send the decisions: replies are posted on the PR, fixes go to the agent${how}. ${wait}`;
      if (g.role === 'ship') return `Approve to push the branch and open the draft PR${how}. ${wait}`;
      return nextStage ? `Approve to start the ${stageLabel(nextStage).toLowerCase()} step${how}. ${wait}` : `${wait}`;
    }
    if (g.kind === 'flow-pick') return `Use it, or choose another flow: the job then continues in that flow${fresh ? ', in a fresh session' : ''}. ${wait}`;
    if (g.kind === 'commit') return `${g.subject} · ${g.files.length} files. Approve to let the agent commit them. ${wait}`;
    return wait;
  });
  const held = $derived(g && 'needsHuman' in g ? g.needsHuman : undefined);
  const question = $derived(g?.kind === 'question' ? g.text : agent.lastMessage);
  const approveLabel = $derived(
    g?.kind === 'commit' ? `Approve ${g.id}` : g?.kind === 'docs' ? (g.role === 'ship' ? 'Approve and ship' : prRound ? 'Send decisions to the agent' : `Approve ${g.stage}`) : 'Approve',
  );

  async function run(action: string, body: Record<string, unknown>, label: string): Promise<boolean> {
    busy = true;
    try {
      const r = await post<{ job: Job }>(`/jobs/${agent.id}/${action}`, body);
      upsertJob(r.job);
      text = '';
      return true;
    } catch (e) {
      showError(label, e);
      return false;
    } finally {
      busy = false;
    }
  }

  /** The typed text, with the fix and skip lists when findings are on fix. */
  const changes = () =>
    decision?.action === 'fix' && current ? fixMessage(current.findings, current.choices, text) : text.trim();
  async function requestChanges(label: string) {
    const id = agent.id;
    // The choices are spent only when the lists went out; with text alone they stay (R1).
    const sent = decision?.action === 'fix';
    if (await run('request-changes', { comment: changes() }, label) && sent) clearChoices(id);
  }
  function decide() {
    if (decision?.action === 'fix') requestChanges('Could not send the findings');
    else if (decision?.confirm.length) asked = `${agentId}|${key}`;
    else approve();
  }
  function confirmContinue() {
    asked = '';
    approve();
  }

  function approve() {
    const expect: Record<string, string> = {};
    // A PR round is approved from the comments as shown (reloaded on every
    // change of the plan), not from a read of the plan's file.
    if (g?.kind === 'docs' && !prRound) {
      for (const f of g.files) {
        const sha = reads[agent.id]?.[f.path];
        if (sha) expect[f.path] = sha;
      }
    }
    const body: Record<string, unknown> = { expect };
    if (g?.kind === 'commit' && msg.trim() && msg.trim() !== proposed.trim()) body.message = msg.trim();
    const send = () => run('approve', body, 'Could not approve');
    if (offersCommitFirst(g)) commitFirst?.before(send);
    else send();
  }
  let commitFirst = $state<CommitFirst>();
</script>

<section class="gband" aria-label="Your call">
  <div class="gtop">
    <div class="ghand" aria-hidden="true"><Icon name="handSolid" size={28} solid /></div>
    <div class="gtitle" class:open class:more={true}>
      <h2>Your call: {title}</h2>
      <p class="muted">{line}</p>
      {#if held}<p class="gwhy">Held: {held}</p>{/if}
      {#if gitBlocked && doctor}
        <p class="gwhy">
          {#if doctor.checking}Checking git access…
          {:else if doctor.error}Could not run the git doctor: {doctor.error}
          {:else if doctor.first}{doctor.host}: {doctor.first.label} — {doctor.first.detail}{#if doctor.first.fix?.kind === 'command'} <span class="mono">{doctor.first.fix.text}</span>{:else if doctor.first.fix} ({doctor.first.fix.label}, in Settings){/if}
          {:else}The doctor finds nothing wrong with {doctor.host} now; message the agent to carry on.{/if}
          {#if !doctor.checking}<button class="btn ghost sm" onclick={checkGit}>Check again</button>{/if}
        </p>
      {/if}
      {#if g?.kind === 'flow-pick'}<p class="gwhy">Why: {g.reason}</p>{/if}
      {#if answering && question}<p class="gwhy">“{question}”</p>{/if}
      {#if agent.memoryProposal}
        <p class="gwhy">The agent proposes an update of AGENTS.md (shared memory):
          {#if tabId === 'memory'}accept or dismiss it below; it never blocks the PR.
          {:else}<a href={href(`/jobs/${agent.name}`, { s: 'memory' })}>review it</a>; it never blocks the PR.{/if}</p>
      {/if}
      {#if openQuestions}
        <p class="gwhy">{openQuestions} open question{openQuestions === 1 ? '' : 's'}:
          {#if tabId === 'spec'}answer them in the document, then send them with your comments.
          {:else}<a href={href(`/jobs/${agent.name}`, { s: 'spec', ...(g?.kind === 'docs' && g.files[0] ? { doc: g.files[0].path } : {}), q: '1' })}>answer them in the document</a>.{/if}
        </p>
      {/if}
      <button class="gtoggle" aria-expanded={open} onclick={() => (open = !open)}>{open ? 'Show less' : 'Show more'}</button>
    </div>
    <div class="gact">
      {#if agent.status === 'blocked'}
        {#if agent.blockReason === 'git access'}
          <a class="btn gate lg" href={href('/settings', { tab: 'git' })}>Fix git access</a>
        {/if}
        <a class="btn gate lg" href={href(`/jobs/${agent.name}`, { s: 'terminal' })}>
          <Icon name="term" />{agent.driver === 'acp' ? 'Open the chat' : 'Open the terminal'}</a>
      {/if}
      {#if approvable && !reviewing}
        <a class="btn gate lg" href={reviewHref}><Icon name={reviewTab === 'spec' ? 'doc' : reviewTab === 'pr' ? 'pr' : 'diff'} />{openLabel}</a>
      {:else if approvable}
        <textarea bind:value={text} placeholder="Or tell the agent what to change…" aria-label="What to change"></textarea>
        <button class="btn lg" disabled={busy || !text.trim()}
          onclick={() => requestChanges('Could not request changes')}>Request changes</button>
        <button class="btn gate lg" disabled={busy || decision?.disabled || (decision?.action === 'fix' && agent.status === 'blocked')} onclick={decide}><Icon name="check" />{decision?.label ?? approveLabel}</button>
      {:else if picking}
        <!-- the flow choice is below, see .ganswer -->
      {:else if answering}
        <!-- the answer box sits below the question, see .ganswer -->
      {:else}
        <span class="muted">PR follow-up is not in the UI yet.</span>
      {/if}
    </div>
  </div>
  {#if canPick}
    <div class="ganswer">
      <select bind:value={chosen} aria-label="Flow" style="flex:1 1 auto;min-width:0">
        {#if !picking}<option value="" disabled>Choose a flow…</option>{/if}
        {#each candidates as f (`${f.pack}/${f.flow}`)}<option value={`${f.pack}/${f.flow}`}>{f.flow} — {f.description}</option>{/each}
      </select>
      <button class="btn gate lg" disabled={busy || !chosenFlow} onclick={pickFlow}>{picking ? `Use ${chosenFlow?.flow ?? 'this flow'}` : 'Pick a flow'}</button>
    </div>
  {/if}
  {#if answering && !approvable}
    <div class="ganswer">
      <textarea bind:this={answerBox} rows="1" bind:value={text} placeholder="Your answer" aria-label="Your answer"></textarea>
      <button class="btn gate lg" disabled={busy || !text.trim()}
        onclick={() => run('send', { text: text.trim() }, 'Could not send')}>Send answer</button>
    </div>
  {/if}
  {#if g?.kind === 'commit' && reviewing}
    <div class="gmore">
      <label class="gbox" style="flex:1 1 100%">
        <span class="lbl">Commit message · xherd commits {g.files.length} {g.files.length === 1 ? 'file' : 'files'} with it when you approve</span>
        <textarea class="mono" rows="4" bind:value={msg} aria-label="Commit message"></textarea>
        {#if msg.trim() !== proposed.trim()}<span class="hint">Edited: your text replaces the agent's.</span>{/if}
      </label>
    </div>
  {/if}
</section>

{#if asking && decision}
  <Dialog title="{decision.label} with findings unfixed?" onclose={() => (asked = '')}>
    <p>These stay unfixed:</p>
    <ul>
      {#each decision.confirm as f (f.id)}<li><span class="mono">{f.id}</span> ({f.severity}) {f.title}</li>{/each}
    </ul>
    {#snippet actions()}
      <button class="btn ghost" onclick={() => (asked = '')}>Cancel</button>
      <button class="btn gate" disabled={busy} onclick={confirmContinue}>{decision.label}</button>
    {/snippet}
  </Dialog>
{/if}
<CommitFirst bind:this={commitFirst} {agent} />
