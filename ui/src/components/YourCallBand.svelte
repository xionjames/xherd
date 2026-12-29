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
  import { href, go } from '../lib/router.svelte';
  import { agentFor } from '../lib/agents';
  import { offersCommitFirst } from '../lib/changes';
  import CommitFirst from './CommitFirst.svelte';
  import TextChoices from './TextChoices.svelte';
  import { pendingOf, clearPending, pending } from '../lib/pending.svelte';
  import { pendingCount, bandButton, changeRequest } from '../lib/pending';

  // `chat`: the job's session tab shows the chat, not the terminal.
  let { agent, flow, tabId, chat }: { agent: Job; flow?: FlowInfo; tabId?: string; chat: boolean } = $props();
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
  let answerBox = $state<HTMLTextAreaElement>();
  // The text box grows with its text, from its CSS height up to its max-height.
  $effect(() => {
    text;
    if (!answerBox) return;
    answerBox.style.height = '';
    if (text) answerBox.style.height = `${answerBox.scrollHeight + 2}px`;
  });
  const who = $derived(agentFor(agent));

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
    (app.state?.flows ?? []).filter((f) => f.selectable !== false && f.description && f.flow !== 'auto' && f.flow !== 'none'),
  );
  let chosen = $state('');
  let chosenFor = '';
  $effect(() => {
    const key = g?.kind === 'flow-pick' ? `${agent.id}|${g.pack}/${g.flow}` : `${agent.id}|`;
    if (key !== chosenFor) { chosenFor = key; chosen = g?.kind === 'flow-pick' ? `${g.pack}/${g.flow}` : ''; }
  });
  const chosenFlow = $derived(candidates.find((f) => `${f.pack}/${f.flow}` === chosen));
  const flowName = (f: FlowInfo) => (f.pack === 'xherd' ? f.flow : `${f.pack} / ${f.flow}`);
  function pickFlow(f: FlowInfo) {
    run('pick-flow', { flow: f.flow, pack: f.pack }, 'Could not pick the flow');
  }
  // Comments and answers written on the tabs and not sent yet: the one button sends them.
  const askedNow = $derived(g?.kind === 'docs' ? (g.asked ?? []) : []);
  const count = $derived(pendingCount(pendingOf(agentId), askedNow));
  let discarding = $state(false);
  const approvable = $derived(g?.kind === 'docs' || g?.kind === 'commit');
  // The user approves what they read: the controls show on the tab that
  // holds it; elsewhere the band offers a button that goes there.
  // A PR round's plan is decided comment by comment in the Pull request tab.
  const prRound = $derived(prGate(g));
  const reviewTab = $derived(prRound ? 'pr' : g?.kind === 'docs' ? 'spec' : g?.kind === 'commit' ? 'changes' : undefined);
  const reviewing = $derived(!approvable || tabId === reviewTab);
  // Pending comments are sent from any tab (R8); the commit message stays on the review tab.
  const sending = $derived(approvable && (reviewing || count > 0));
  const openLabel = $derived(
    prRound ? 'Decide the PR comments' : g?.kind === 'docs' ? `Open ${g.files[0]?.path.split('/').pop() ?? 'the document'}` : 'Review the changes',
  );
  const reviewHref = $derived(
    href(`/jobs/${agent.name}`, !prRound && g?.kind === 'docs' && g.files[0] ? { s: 'spec', doc: g.files[0].path } : { s: reviewTab ?? 'changes' }),
  );

  const title = $derived.by(() => {
    if (!g) return agent.status === 'blocked' ? (agent.blockReason ? `Blocked: ${agent.blockReason}` : 'The agent is blocked') : `${who ?? 'The agent'} asks a question`;
    switch (g.kind) {
      case 'docs': {
        if (prRound) return 'Plan for the PR comments ready';
        if (g.role === 'review') return 'Review ready — decide on the findings';
        if (g.role === 'ship') return 'Pull request draft ready — ship it?';
        const stage = flow?.stages.find((s) => s.id === g.stage);
        const name = stage ? stageLabel(stage) : g.stage;
        return `${name[0].toUpperCase()}${name.slice(1)} ready — approve it?`;
      }
      case 'commit': return `Commit ${g.id} ready — approve it?`;
      case 'question': return `${who ?? 'The agent'} asks a question`;
      case 'flow-pick': return `Triage picked the ${g.flow} flow`;
      case 'pr-triage': return `${g.count} new PR review comments`;
      case 'pr-replies': return `${g.count} PR replies to approve`;
    }
  });
  // What happens next, under the title.
  const line = $derived.by(() => {
    // Nothing to approve while questions wait for an answer, even once one is
    // typed; at a review, a findings load error still shows.
    if (!g || (decision ? button.kind === 'answer' && !decision.disabled : !prRound && openQuestions)) return '';
    if (decision) return decision.line;
    if (g.kind === 'docs') {
      const how = fresh ? ' in a fresh session' : '';
      if (prRound) return `Check fix, reply or skip on each comment, then send the decisions: replies are posted on the PR, fixes go to the agent${how}.`;
      if (g.role === 'ship') return `Approve to push the branch and open the draft PR${how}.`;
      return nextStage ? `Approve to start the ${stageLabel(nextStage).toLowerCase()} step${how}.` : '';
    }
    if (g.kind === 'flow-pick') return `Use it or pick another flow. The job continues in that flow${fresh ? ', in a fresh session' : ''}.`;
    return '';
  });
  const held = $derived(g && 'needsHuman' in g ? g.needsHuman : undefined);
  const question = $derived(g?.kind === 'question' ? g.text : agent.lastMessage);
  const others = $derived(candidates.filter((f) => `${f.pack}/${f.flow}` !== chosen));
  const notePlaceholder = $derived(`Note for ${who ?? 'the agent'} (needed to request changes)`);
  const approveLabel = $derived(
    g?.kind === 'commit' ? `Approve ${g.id}` : g?.kind === 'docs' ? (g.role === 'ship' ? 'Approve and ship' : prRound ? 'Send decisions to the agent' : `Approve ${g.stage}`) : 'Approve',
  );

  // A PR round cannot be sent while a comment still has no decision or reply text.
  const prMissing = $derived(prRound ? (pending[agentId]?.prMissing ?? 0) : 0);
  const button = $derived(bandButton({ count, note: text, approveLabel, review: decision, open: prRound ? 0 : openQuestions }));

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

  /** The note and the pending comments, with the fix and skip lists when findings are on fix. */
  const changes = () => {
    const body = changeRequest(pendingOf(agentId), askedNow, text);
    return button.kind === 'fix' && current ? fixMessage(current.findings, current.choices, body) : body;
  };
  async function requestChanges(label: string) {
    const id = agent.id;
    const fix = button.kind === 'fix';
    // Comments and choices are spent only when they went out.
    if (await run('request-changes', { comment: changes() }, label)) {
      clearPending(id);
      if (fix) clearChoices(id);
    }
  }
  /** Goes to the first empty answer box; a new `q` each time, so every click jumps. */
  function answer() {
    const doc = g?.kind === 'docs' ? g.files[0]?.path : undefined;
    go(`/jobs/${agent.name}`, { s: 'spec', doc, q: String(Date.now()) });
  }
  function decide() {
    if (button.kind === 'answer') answer();
    else if (button.kind === 'fix') requestChanges('Could not send the findings');
    else if (button.kind === 'comments' || button.kind === 'changes') requestChanges('Could not send the comments');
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

<section class="gband call" aria-label="Your call">
  <div class="ghand" aria-hidden="true"><Icon name="handSolid" size={20} solid /></div>
  <div class="ghead">
    <h2>{title}</h2>
    <span class="gmeta">{#if who}{who}{' · '}{/if}waiting {ago(agent.statusSince)}</span>
  </div>
  <div class="gbody">
    {#if g?.kind === 'commit' && !reviewing}<p><b>{g.subject}</b></p>{/if}
    {#if g?.kind === 'flow-pick'}<p class="glong"><b>Why:</b> {g.reason}</p>{/if}
    {#if answering && question}<p class="gask glong">{question}</p>{/if}
    {#if answering && agent.choices?.length}<TextChoices jobId={agent.id} choices={agent.choices} />{/if}
    {#if g?.kind === 'docs' && !prRound && g.files.length}
      <p>{who ?? 'The agent'} wrote {#each g.files as f, i (f.path)}{i ? (i === g.files.length - 1 ? ' and ' : ', ') : ''}<code title={f.path}>{f.path.split('/').pop()}</code>{/each}. {line}</p>
    {:else if line}<p>{line}</p>{/if}
    {#if held}<p><b>Held:</b> {held}</p>{/if}
    {#if gitBlocked && doctor}
      <p>
        {#if doctor.checking}Checking git access…
        {:else if doctor.error}Could not run the git doctor: {doctor.error}
        {:else if doctor.first}{doctor.host}: {doctor.first.label} — {doctor.first.detail}{#if doctor.first.fix?.kind === 'command'} <span class="mono">{doctor.first.fix.text}</span>{:else if doctor.first.fix} ({doctor.first.fix.label}, in Settings){/if}
        {:else}The doctor finds nothing wrong with {doctor.host} now; message the agent to carry on.{/if}
        {#if !doctor.checking}<button class="btn ghost sm" onclick={checkGit}>Check again</button>{/if}
      </p>
    {/if}
    {#if agent.memoryProposal}
      <p>The agent proposes an update of AGENTS.md (shared memory):
        {#if tabId === 'memory'}accept or dismiss it below; it never blocks the PR.
        {:else}<a href={href(`/jobs/${agent.name}`, { s: 'memory' })}>review it</a>; it never blocks the PR.{/if}</p>
    {/if}
    {#if openQuestions}
      <p>{openQuestions} open question{openQuestions === 1 ? '' : 's'}:
        {#if tabId === 'spec'}answer {openQuestions === 1 ? 'it' : 'them'} in the document, then send with your comments.
        {:else}<a href={href(`/jobs/${agent.name}`, { s: 'spec', ...(g?.kind === 'docs' && g.files[0] ? { doc: g.files[0].path } : {}), q: '1' })}>answer {openQuestions === 1 ? 'it' : 'them'} in the document</a>.{/if}
      </p>
    {/if}
    {#if sending && button.kind !== 'approve' && button.kind !== 'continue' && button.kind !== 'answer'}<p>{button.line}</p>{/if}
    {#if g?.kind === 'commit' && reviewing}
      <label class="gmsg">
        <span class="lbl">Commit message · {g.files.length} {g.files.length === 1 ? 'file' : 'files'}</span>
        <textarea class="mono" rows="3" bind:value={msg} aria-label="Commit message"></textarea>
        {#if msg.trim() !== proposed.trim()}<span class="hint">Edited: your text replaces the agent's.</span>{/if}
      </label>
    {/if}
  </div>
  <div class="gform">
    {#if sending}
      <textarea bind:this={answerBox} bind:value={text} placeholder={notePlaceholder} aria-label="What to change"></textarea>
    {:else if answering && !approvable}
      <textarea bind:this={answerBox} bind:value={text} placeholder="Your answer…" aria-label="Your answer"></textarea>
    {/if}
    <div class="gbtns">
      {#if agent.status === 'blocked'}
        {#if agent.blockReason === 'git access'}
          <a class="btn gate" href={href('/settings', { tab: 'git' })}>Fix git access</a>
        {/if}
        <a class="btn" class:gate={agent.blockReason !== 'git access'} href={href(`/jobs/${agent.name}`, { s: 'terminal' })}>
          <Icon name="term" />{chat ? 'Open the chat' : 'Open the terminal'}</a>
      {/if}
      {#if approvable && !reviewing && !sending && button.kind === 'answer'}
        <button class="btn gate" onclick={answer}><Icon name="doc" />{button.label}</button>
      {:else if approvable && !reviewing}
        <a class="btn" class:gate={!sending} href={reviewHref}><Icon name={reviewTab === 'spec' ? 'doc' : reviewTab === 'pr' ? 'pr' : 'diff'} />{openLabel}</a>
      {/if}
      {#if sending}
        <button class="btn gate" disabled={busy || prMissing > 0 || (prRound && agent.status === 'blocked') || (button.kind !== 'comments' && button.kind !== 'changes' && button.kind !== 'answer' && decision?.disabled) || (button.kind === 'fix' && agent.status === 'blocked')} onclick={decide}><Icon name={button.kind === 'answer' ? 'doc' : 'check'} />{button.label}</button>
        {#if count}<button class="btn ghost" disabled={busy} onclick={() => (discarding = true)}>Discard comments</button>{/if}
      {:else if answering && !approvable}
        <button class="btn gate" disabled={busy || !text.trim()}
          onclick={() => run('send', { text: text.trim() }, 'Could not send')}>Send answer</button>
      {:else if !approvable && !picking}
        <span class="muted">PR follow-up is not in the UI yet.</span>
      {/if}
      {#if canPick}
        {#if chosenFlow}
          <button class="btn gate" disabled={busy} title={chosenFlow.description} onclick={() => pickFlow(chosenFlow)}>Use {flowName(chosenFlow)}</button>
        {/if}
        {#each others as f (`${f.pack}/${f.flow}`)}
          <button class="btn" disabled={busy} title={f.description} onclick={() => pickFlow(f)}>{flowName(f)}</button>
        {/each}
      {/if}
    </div>
  </div>
</section>

{#if discarding}
  <Dialog title="Discard {count} comment{count === 1 ? '' : 's'}?" onclose={() => (discarding = false)}>
    <p>The comments and answers you wrote on the documents and the diff are removed. They are not sent.</p>
    {#snippet actions()}
      <button class="btn ghost" onclick={() => (discarding = false)}>Keep them</button>
      <button class="btn gate" onclick={() => { clearPending(agentId); discarding = false; }}>Discard comments</button>
    {/snippet}
  </Dialog>
{/if}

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
