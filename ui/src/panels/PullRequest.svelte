<script lang="ts">
  import Panel from '../components/Panel.svelte';
  import type { CheckLog, Job, PrCheck, PrReviewer } from '../lib/types';
  import { agoText } from '../lib/format';
  import { conflictsAction, fixChecksAction, unpushed } from '../lib/flow';
  import { get, post } from '../lib/api';
  import { upsertJob } from '../lib/store.svelte';
  import { showError } from '../lib/errors.svelte';
  import PrComments from '../components/PrComments.svelte';
  let { agent }: { agent: Job } = $props();
  // Effects key on the id: the agent object is replaced on every update.
  const id = $derived(agent.id);
  // The check-now button (issue #131): poll the pull request on demand.
  let checking = $state(false);
  async function checkNow() {
    checking = true;
    try {
      const r = await post<{ job: Job }>(`/jobs/${id}/pr-check`);
      upsertJob(r.job);
    } catch (e) {
      showError('Could not check the pull request', e);
    } finally {
      checking = false;
    }
  }
  // Resolve conflicts (issue #139): a clean session merges the base branch in.
  const conflicts = $derived(conflictsAction(agent));
  let resolving = $state(false);
  async function resolveConflicts() {
    resolving = true;
    try {
      const r = await post<{ job: Job }>(`/jobs/${id}/resolve-conflicts`);
      upsertJob(r.job);
    } catch (e) {
      showError('Could not start resolving the conflicts', e);
    } finally {
      resolving = false;
    }
  }
  // Fix failing checks: a clean session reproduces the failures and fixes them.
  const fixable = $derived(fixChecksAction(agent));
  let fixing = $state(false);
  async function fixChecks() {
    fixing = true;
    try {
      const r = await post<{ job: Job }>(`/jobs/${id}/fix-checks`);
      upsertJob(r.job);
    } catch (e) {
      showError('Could not start fixing the checks', e);
    } finally {
      fixing = false;
    }
  }
  // The log tail of a failing check, fetched when its row is opened.
  let logs = $state<Record<string, CheckLog | 'loading'>>({});
  async function toggleLog(name: string) {
    if (logs[name]) {
      delete logs[name];
      return;
    }
    logs[name] = 'loading';
    try {
      logs[name] = await get<CheckLog>(`/jobs/${id}/checks/log?name=${encodeURIComponent(name)}`);
    } catch (e) {
      delete logs[name];
      showError('Could not read the check log', e);
    }
  }
  const STATE_TONE ={ open: 'acc', merged: 'done', closed: '' };
  const STATE_GLYPH = { open: '●', merged: '✓', closed: '○' };
  const CI_TONE = { pending: '', failing: 'halt', passing: 'live' };
  const CI_GLYPH = { pending: '…', failing: '✕', passing: '✓' };
  // Each check result: tone, glyph and label; failing ones come first.
  const BUCKET: Record<string, [string, string, string]> = {
    fail: ['halt', '✕', 'failing'],
    pending: ['', '…', 'pending'],
    cancel: ['', '⊘', 'cancelled'],
    pass: ['live', '✓', 'passed'],
    skipping: ['done', '–', 'skipped'],
  };
  const bucketOrder = Object.keys(BUCKET);
  const REVIEW: Record<PrReviewer['state'], [string, string, string]> = {
    'changes-requested': ['halt', '✕', 'changes requested'],
    pending: ['', '…', 'review requested'],
    commented: ['acc', '●', 'commented'],
    approved: ['live', '✓', 'approved'],
    dismissed: ['done', '○', 'dismissed'],
  };
  const reviewOrder = Object.keys(REVIEW);
  const https = (u?: string) => (u && /^https:\/\//.test(u) ? u : undefined);
  const safe = $derived(https(agent.prUrl));
  const bucket = (c: PrCheck) => BUCKET[c.bucket] ?? ['', '?', c.bucket];
  const checks = $derived(
    [...(agent.prChecks ?? [])].sort((a, b) => rank(bucketOrder, a.bucket) - rank(bucketOrder, b.bucket)),
  );
  const reviewers = $derived(
    [...(agent.prReviewers ?? [])].sort((a, b) => rank(reviewOrder, a.state) - rank(reviewOrder, b.state)),
  );
  function rank(order: string[], k: string) {
    const i = order.indexOf(k);
    return i < 0 ? order.length : i;
  }
  // Agents polled before prMergeable existed only have the conflict flag.
  const merge = $derived(agent.prMergeable ?? (agent.prConflict ? 'no' : undefined));
  const open = $derived(agent.prState === 'open');
  const waiting = $derived(unpushed(agent));
</script>

<div class="stack">
  <Panel title="Pull request">
    {#if agent.prUrl}
      <p class="wrap-any">PR: {#if safe}<a href={safe} target="_blank" rel="noopener noreferrer">{agent.prUrl}</a>{:else}<span class="mono">{agent.prUrl}</span>{/if}</p>
      <p class="row">
        {#if agent.prState}
          <span class="pill {STATE_TONE[agent.prState]}">{STATE_GLYPH[agent.prState]} {agent.prState}</span>
          {#if agent.prCi}<span class="pill {CI_TONE[agent.prCi]}">{CI_GLYPH[agent.prCi]} checks {agent.prCi}</span>{/if}
          {#if open && merge === 'no'}<span class="pill halt">✕ merge conflict</span>
          {:else if open && merge === 'yes'}<span class="pill live">✓ no conflicts</span>
          {:else if open && merge === 'unknown'}<span class="pill">? conflicts unknown</span>{/if}
          {#if agent.prPolledAt}<span class="hint">checked {agoText(agent.prPolledAt)}</span>{/if}
        {/if}
        {#if conflicts.show}
          <button class="btn sm" disabled={resolving || !conflicts.enabled} title={conflicts.why} onclick={resolveConflicts}>Resolve conflicts</button>
        {/if}
        {#if fixable.show}
          <button class="btn sm" disabled={fixing || !fixable.enabled} title={fixable.why} onclick={fixChecks}>Fix failing checks</button>
        {/if}
        <button class="btn sm" disabled={checking} onclick={checkNow}>↻ Check now</button>
      </p>
      {#if waiting}<p class="hint">{waiting} commit{waiting === 1 ? '' : 's'} not pushed: push them from the Commits tab.</p>{/if}
      {#if conflicts.show && conflicts.why}<p class="hint">Resolve conflicts: {conflicts.why}</p>{/if}
      {#if fixable.show && fixable.why}<p class="hint">Fix failing checks: {fixable.why}</p>{/if}
      {#if !agent.prState && agent.status === 'watching'}
        <p class="empty">Waiting for the first check of the pull request.</p>
      {/if}
      <p class="muted">New comments on the pull request wake the agent to triage them; you approve its plan before it changes anything.</p>
    {:else}
      <p class="empty">No pull request yet. The agent opens a draft PR after you approve the ship step.</p>
    {/if}
  </Panel>
  {#if agent.prUrl && agent.prState}
    <Panel title="Checks" hint={checks.length ? `${checks.length} reported by the host` : undefined} flush={checks.length > 0}>
      {#if checks.length}
        <div class="tscroll">
          <table class="tbl">
            <thead><tr><th>Result</th><th>Check</th><th>Details</th></tr></thead>
            <tbody>
              {#each checks as c, i (i)}
                {@const [tone, glyph, label] = bucket(c)}
                <tr>
                  <td><span class="pill {tone}">{glyph} {label}</span></td>
                  <td class="wrap-any">{#if c.workflow}<span class="muted">{c.workflow} /</span> {/if}{c.name}</td>
                  <td>
                    {#if https(c.link)}<a href={https(c.link)} target="_blank" rel="noopener noreferrer">open</a>{/if}
                    {#if c.bucket === 'fail'}<button class="btn sm" aria-expanded={!!logs[c.name]} onclick={() => toggleLog(c.name)}>{logs[c.name] ? 'Hide log' : 'Show log'}</button>{/if}
                  </td>
                </tr>
                {#if logs[c.name]}
                  {@const l = logs[c.name]}
                  <tr>
                    <td colspan="3">
                      {#if l === 'loading'}<p class="hint">Loading the log…</p>
                      {:else if l.log}
                        {#if l.truncated}<p class="hint">Only the end of the log is shown.</p>{/if}
                        <pre class="mono pre wrap-any">{l.log}</pre>
                      {:else}<p class="empty">No log available{l.reason ? `: ${l.reason}` : '.'}</p>{/if}
                    </td>
                  </tr>
                {/if}
              {/each}
            </tbody>
          </table>
        </div>
      {:else}
        <p class="empty">No checks reported for this pull request.</p>
      {/if}
    </Panel>
    <Panel title="Reviewers" flush={reviewers.length > 0}>
      {#if reviewers.length}
        <ul class="list">
          {#each reviewers as r (r.name)}
            {@const [tone, glyph, label] = REVIEW[r.state]}
            <li><div class="row"><span class="pill {tone}">{glyph} {label}</span> <span class="wrap-any">{r.name}</span></div></li>
          {/each}
        </ul>
      {:else}
        <p class="empty">No reviewers asked and no reviews yet.</p>
      {/if}
    </Panel>
  {/if}
  <!-- The PR round reads and writes files of the worktree. -->
  {#if agent.prUrl && !agent.worktreeRemovedAt}<PrComments {agent} />{/if}
</div>
