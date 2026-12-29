<script lang="ts">
  // Repo profiles (spec §16.1): per-repository settings, matched by remote URL
  // then path when an agent is created. An empty field uses the global setting.
  import { untrack } from 'svelte';
  import { get, post, put, del } from '../lib/api';
  import { showError } from '../lib/errors.svelte';
  import { route } from '../lib/router.svelte';
  import Panel from './Panel.svelte';
  import Callout from './Callout.svelte';
  import Dialog from './Dialog.svelte';
  import { modes } from '../lib/modes';
  import { runtimes, runtimeLabel, experimentalMark } from '../lib/runtimes';
  import { app } from '../lib/store.svelte';
  import ModelInput from './ModelInput.svelte';
  import { validModel } from '../lib/models';
  import type { ActionDef } from '../lib/types';

  const MAX_ACTIONS = 20;

  type Profile = {
    id: string; name: string; match: string[];
    baseBranch?: string; stagingBranch?: string;
    autonomy?: string; permissionMode?: string; runtime?: string; models?: Record<string, string>; sensitivePaths?: string[]; mcpTools?: string[]; maxDiffLines?: number;
    jobTokenBudget?: number; testCommand?: string; lintCommand?: string; instructions?: string;
    actions?: ActionDef[];
    copy?: string[]; setup?: string[]; teardown?: string[];
  };
  type Form = {
    id: string; name: string; match: string; baseBranch: string; stagingBranch: string;
    autonomy: string; permissionMode: string; runtime: string; models: Record<string, string>; sensitivePaths: string; mcpTools: string; maxDiffLines: string; jobTokenBudget: string;
    testCommand: string; lintCommand: string; instructions: string;
    actions: ActionDef[];
    copy: string; setup: string; teardown: string;
  };

  let profiles = $state<Profile[]>([]);
  let loaded = $state(false);
  let form = $state<Form | null>(null);
  let busy = $state(false);
  let importText = $state('');
  let importing = $state(false);
  let imported = $state('');

  // Runtimes that can choose a model get a model field each.
  const modelRuntimes = $derived(runtimes(app.state?.plugins).filter((r) => r.chooseModel));

  const blank = (): Form => ({ id: '', name: '', match: '', baseBranch: '', stagingBranch: '', autonomy: '', permissionMode: '', runtime: '', models: {}, sensitivePaths: '', mcpTools: '', maxDiffLines: '', jobTokenBudget: '', testCommand: '', lintCommand: '', instructions: '', actions: [], copy: '', setup: '', teardown: '' });
  const lines = (s: string) => s.split('\n').map((x) => x.trim()).filter(Boolean);
  const opt = (s: string) => (s.trim() ? s.trim() : undefined);
  const num = (s: string) => (s.trim() === '' ? undefined : Number(s));

  function toForm(p: Profile): Form {
    return {
      id: p.id, name: p.name, match: p.match.join('\n'), baseBranch: p.baseBranch ?? '', stagingBranch: p.stagingBranch ?? '',
      autonomy: p.autonomy ?? '', permissionMode: p.permissionMode ?? '', runtime: p.runtime ?? '', models: { ...(p.models ?? {}) },
      sensitivePaths: p.sensitivePaths ? p.sensitivePaths.join('\n') : '', mcpTools: (p.mcpTools ?? []).join('\n'), maxDiffLines: p.maxDiffLines?.toString() ?? '',
      jobTokenBudget: p.jobTokenBudget?.toString() ?? '', testCommand: p.testCommand ?? '', lintCommand: p.lintCommand ?? '', instructions: p.instructions ?? '',
      actions: (p.actions ?? []).map((a) => ({ ...a })),
      copy: (p.copy ?? []).join('\n'), setup: (p.setup ?? []).join('\n'), teardown: (p.teardown ?? []).join('\n'),
    };
  }
  // An empty "sensitive paths" box means the global list; the checkbox below
  // makes it an explicit empty list (the profile switches the tripwire off).
  let noSensitive = $state(false);
  function edit(p: Profile | null) {
    form = p ? toForm(p) : blank();
    drafted = '';
    // ModelInput's bindable value has a '' fallback: binding undefined throws props_invalid_value.
    for (const r of modelRuntimes) form.models[r.name] ??= '';
    noSensitive = !!p && Array.isArray(p.sensitivePaths) && p.sensitivePaths.length === 0;
  }
  // An id is a slug of a-z, 0-9 and -: made from the label when left empty.
  const slug = (s: string) => s.toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-+|-+$/g, '').slice(0, 32).replace(/-+$/, '');
  function addAction() {
    if (form && form.actions.length < MAX_ACTIONS) form.actions.push({ id: '', label: '', description: '', run: '', cwd: '', kind: 'task', icon: '' });
  }
  const actionsReady = (f: Form) => f.actions.every((a) => a.label.trim() && a.run.trim() && (a.id.trim() || slug(a.label)));
  function body(f: Form) {
    return {
      name: f.name, match: lines(f.match),
      baseBranch: opt(f.baseBranch), stagingBranch: opt(f.stagingBranch),
      autonomy: opt(f.autonomy),
      permissionMode: opt(f.permissionMode),
      runtime: opt(f.runtime),
      // Entries of runtimes not shown (switched off) are kept; empty ones are dropped by the daemon.
      models: f.models,
      sensitivePaths: noSensitive ? [] : lines(f.sensitivePaths).length ? lines(f.sensitivePaths) : undefined,
      mcpTools: lines(f.mcpTools),
      maxDiffLines: num(f.maxDiffLines), jobTokenBudget: num(f.jobTokenBudget),
      testCommand: opt(f.testCommand), lintCommand: opt(f.lintCommand), instructions: opt(f.instructions),
      // The profile is replaced as a whole: always send the list, or saving would clear it.
      actions: f.actions.map((a) => ({ ...a, id: a.id.trim() || slug(a.label) })),
      copy: lines(f.copy), setup: lines(f.setup), teardown: lines(f.teardown),
    };
  }

  async function load() {
    try {
      profiles = (await get<{ profiles: Profile[] }>('/profiles')).profiles;
      loaded = true;
    } catch (e) {
      showError('Could not list profiles', e);
    }
  }
  async function save() {
    if (!form) return;
    busy = true;
    try {
      if (form.id) await put(`/profiles/${form.id}`, body(form));
      else await post('/profiles', body(form));
      form = null;
      await load();
    } catch (e) {
      showError('The profile was not saved', e);
    } finally {
      busy = false;
    }
  }
  let removing = $state<Profile | null>(null);
  async function remove(p: Profile) {
    removing = null;
    try {
      await del(`/profiles/${p.id}`);
      if (form?.id === p.id) form = null;
      await load();
    } catch (e) {
      showError('The profile was not deleted', e);
    }
  }
  async function exportJson() {
    try {
      const v = await get<unknown>('/profiles/export');
      const a = document.createElement('a');
      a.href = URL.createObjectURL(new Blob([JSON.stringify(v, null, 2)], { type: 'application/json' }));
      a.download = 'xherd-profiles.json';
      a.click();
      URL.revokeObjectURL(a.href);
    } catch (e) {
      showError('Could not export profiles', e);
    }
  }
  async function doImport() {
    try {
      const r = await post<{ added: number; replaced: number }>('/profiles/import', JSON.parse(importText));
      importText = '';
      importing = false;
      imported = `Imported: ${r.added} added, ${r.replaced} replaced.`;
      await load();
    } catch (e) {
      showError('The import failed', e);
    }
  }
  // Arriving from New agent with ?new=<match>: open the form with it filled in.
  $effect(() => {
    const m = route.query.get('new');
    if (!m) return;
    untrack(() => {
      edit(null);
      if (form) { form.match = m; form.name = m.split('/').filter(Boolean).pop() ?? ''; }
    });
  });
  // Arriving from a job's "Draft a profile" with ?draft=<job id>: open the
  // form with what xherd drafted from that job. Nothing is saved until Save.
  let drafted = $state('');
  $effect(() => {
    const jid = route.query.get('draft');
    if (!jid) return;
    let stale = false;
    get<{ matched: string | null; profile: Profile | null }>(`/jobs/${jid}/profile-draft`)
      .then((v) => {
        if (stale) return;
        if (v.profile) { edit({ ...v.profile, id: '' }); drafted = jid; }
        else if (v.matched) imported = `The profile ${v.matched} already applies to this repository.`;
      })
      .catch((e) => { if (!stale) showError('Could not draft the profile', e); });
    return () => { stale = true; };
  });
  $effect(() => { load(); });
</script>

<div class="secs">
  <Panel title="Repo profiles" hint="Settings per repository, found by its remote URL, then its path, when a job is created. An empty field uses the global setting." flush>
    {#if loaded && !profiles.length}<div class="cb"><p class="empty">No profiles yet. Every repository uses the global settings.</p></div>{/if}
    {#if profiles.length}
      <ul class="list">
        {#each profiles as p (p.id)}
          <li class:sel={form?.id === p.id}>
            <div class="row" style="flex-wrap:nowrap">
              <div class="grow wrap-any"><b>{p.name}</b><div class="hint mono">{p.match.join(' · ')}</div></div>
              <button class="btn sm" onclick={() => edit(p)}>Edit</button>
              <button class="btn ghost danger sm" onclick={() => (removing = p)}>Delete</button>
            </div>
          </li>
        {/each}
      </ul>
    {/if}
    {#if importing}
      <div class="cb" style="border-top:1px solid var(--fence-soft)">
        <label class="f">Exported profiles
          <textarea class="mono" rows="6" bind:value={importText} placeholder={'{"profiles": [...]}'}></textarea>
          <span class="hint">A profile with an existing name replaces it. Nothing is imported if one is invalid.</span></label>
        <div class="row end">
          <button class="btn ghost" onclick={() => (importing = false)}>Cancel</button>
          <button class="btn primary" disabled={!importText.trim()} onclick={doImport}>Import</button>
        </div>
      </div>
    {/if}
    {#if imported}<div class="cb"><Callout tone="ok">{imported}</Callout></div>{/if}
    {#snippet foot()}
      <button class="btn ghost" onclick={exportJson} disabled={!profiles.length}>Export JSON</button>
      <button class="btn ghost" onclick={() => { importing = !importing; imported = ''; }}>Import JSON</button>
      <button class="btn primary" onclick={() => edit(null)}>New profile</button>
    {/snippet}
  </Panel>

  {#if form}
    <Panel title={form.id ? `Edit ${form.name || 'profile'}` : 'New profile'}>
      {#if !form.id && drafted}<div class="cb"><Callout tone="info">Drafted from what the job learned: its base branch, the actions you allowed, and the test and lint commands that passed. Check every field; saving approves these actions for every new job in this repository.</Callout></div>{/if}
      <div class="grp">
        <header><h3>Profile</h3><span class="hint">Which repositories it applies to.</span></header>
        <label class="f">Name <input bind:value={form.name} maxlength="60" /></label>
        <label class="f">Applies to
          <textarea class="mono" rows="3" bind:value={form.match} placeholder={'github.com/acme/*\n/work/acme'}></textarea>
          <span class="hint">One per line: a remote URL (<span class="mono">github.com/owner/repo</span>, any scheme, <span class="mono">*</span> allowed) or an absolute folder. A URL match wins over a folder; the longest pattern wins.</span></label>
      </div>
      <div class="grp">
        <header><h3>Branches</h3></header>
        <div class="g2">
          <label class="f">Base branch <input class="mono" bind:value={form.baseBranch} placeholder="the repository's default" />
            <span class="hint">Where new jobs start when the request names none.</span></label>
          <label class="f">Staging branch <input class="mono" bind:value={form.stagingBranch} />
            <span class="hint">Stored for the flows that will use it; nothing reads it yet.</span></label>
        </div>
      </div>
      <div class="grp">
        <header><h3>Autonomy &amp; limits</h3><span class="hint">Empty fields use the global setting.</span></header>
        <div class="g3">
          <label class="f">Autonomy, at most
            <select bind:value={form.autonomy}><option value="">global setting</option><option value="ask">ask</option><option value="important">important</option></select>
            <span class="hint">A ceiling: a job or agent that asks for more is lowered to this, also when changed later.</span></label>
          <label class="f">Tool permissions, at most
            <select bind:value={form.permissionMode}><option value="">global setting</option>{#each modes(!!app.state?.sandbox) as m (m)}<option value={m}>{m}</option>{/each}</select></label>
          <label class="f">Runtime of new jobs
            <select bind:value={form.runtime}><option value="">global setting</option>
              {#each runtimes(app.state?.plugins) as r (r.name)}<option value={r.name}>{runtimeLabel(r)}</option>{/each}
              {#if form.runtime && !runtimes(app.state?.plugins).some((r) => r.name === form?.runtime)}<option value={form.runtime}>{form.runtime}{experimentalMark(app.state?.plugins, form.runtime)} (switched off)</option>{/if}
            </select></label>
          {#each modelRuntimes as r (r.name)}
            <label class="f">Model of new {runtimeLabel(r)} jobs
              <ModelInput runtime={r.name} bind:value={form.models[r.name]} placeholder="global setting" />
              {#if !validModel(form.models[r.name] ?? '')}<span class="hint err">Letters, digits and . _ : / @ - [ ] only.</span>{/if}</label>
          {/each}
        </div>
        <div class="g2">
          <label class="f">Largest commit
            <span class="unit"><input type="number" min="1" bind:value={form.maxDiffLines} placeholder="global" /><span>changed lines</span></span></label>
          <label class="f">Token budget per job
            <span class="unit"><input type="number" min="0" bind:value={form.jobTokenBudget} placeholder="global" /><span>tokens</span></span>
            <span class="hint">0 turns it off for this repository.</span></label>
        </div>
        <label class="f">Sensitive paths
          <textarea class="mono" rows="3" bind:value={form.sensitivePaths} disabled={noSensitive} placeholder="global list"></textarea>
          <span class="hint">Globs, one per line; a commit touching one waits for you. Replaces the global list.</span></label>
        <label class="f chk"><input type="checkbox" bind:checked={noSensitive} /> No sensitive paths for this repository</label>
        <label class="f">MCP tools
          <textarea class="mono" rows="3" bind:value={form.mcpTools} placeholder="mcp__jira__get_issue"></textarea>
          <span class="hint">One per line. These tools run without asking, added to the agent's. Nothing is written in the ask mode; a change applies at the next session start.</span></label>
      </div>
      <div class="grp">
        <header><h3>Worktrees</h3><span class="hint">Prepare a job's worktree, and clean up before it is removed.</span></header>
        <label class="f">Files to copy
          <textarea class="mono" rows="3" bind:value={form.copy} placeholder={'.env\nconfig/local.json'}></textarea>
          <span class="hint">One file or folder per line, relative to the repository root, up to 50. Only untracked files are copied. The agent can read them: use dev and test credentials only.</span></label>
        <label class="f">Setup commands
          <textarea class="mono" rows="3" bind:value={form.setup} placeholder={'pnpm install'}></textarea>
          <span class="hint">One per line, run in order in the worktree before the agent starts, up to 10, 30 minutes each.</span></label>
        <label class="f">Teardown commands
          <textarea class="mono" rows="3" bind:value={form.teardown} placeholder={'docker compose down -v'}></textarea>
          <span class="hint">Run the same way before the worktree is removed, to undo what setup made. If one fails, the worktree is kept. Make them safe to run twice.</span></label>
      </div>
      <div class="grp">
        <header><h3>Checks before every commit</h3><span class="hint">Optional. Leave both empty to run nothing.</span></header>
        <p class="hint">xherd runs these itself, in the worktree, each time an agent proposes a commit: lint first, then test. If one fails or times out, the commit waits for you. The agent cannot skip them.</p>
        <label class="f">Lint command
          <input class="mono" bind:value={form.lintCommand} maxlength="500" placeholder="cargo clippy -- -D warnings" /></label>
        <label class="f">Test command
          <input class="mono" bind:value={form.testCommand} maxlength="500" placeholder="cargo test" />
          <span class="hint">One line each; chain steps with <span class="mono">&amp;&amp;</span>.</span></label>
      </div>
      <div class="grp">
        <header><h3>Instructions for the agent</h3></header>
        <label class="f">Instructions
          <textarea rows="6" bind:value={form.instructions} placeholder={'How to build: make build\nHow to lint: make lint, before every commit\nConventions, folders to avoid…'}></textarea>
          <span class="hint">Advice for the agent, added to its <span class="mono">instructions.md</span> at its next start. Unlike the checks above, xherd does not run these.</span></label>
      </div>
      <div class="grp">
        <header><h3>Actions</h3><span class="hint">Commands the user runs from a job: a dev server, a build, a test run.</span></header>
        <p class="hint">Every new job gets a copy, already approved, so Run starts it without asking. The agent cannot change these; a job's own actions are separate. Up to {MAX_ACTIONS}.</p>
        {#each form.actions as a, i (i)}
          <div class="actrow">
            <div class="row" style="flex-wrap:nowrap">
              <label class="f grow">Label <input bind:value={a.label} maxlength="60" placeholder="Dev server" /></label>
              <label class="f">Kind
                <select bind:value={a.kind}><option value="task">task (runs, then ends)</option><option value="service">service (keeps running)</option></select></label>
              <button class="btn ghost danger sm" aria-label="Remove action {a.label || i + 1}" onclick={() => form?.actions.splice(i, 1)}>Remove</button>
            </div>
            <label class="f">Command
              <input class="mono" bind:value={a.run} maxlength="500" placeholder={'npm run dev -- --port $XHERD_PORT_BASE'} />
              <span class="hint">One line, run with a shell in the worktree.</span></label>
            <div class="row" style="flex-wrap:nowrap">
              <label class="f grow">Folder <input class="mono" bind:value={a.cwd} placeholder="the worktree root" />
                <span class="hint">Relative to the worktree.</span></label>
              <label class="f grow">Id <input class="mono" bind:value={a.id} maxlength="32" placeholder={slug(a.label) || 'from the label'} /></label>
            </div>
            <label class="f">Description <input bind:value={a.description} maxlength="300" /></label>
          </div>
        {/each}
        {#if !form.actions.length}<p class="empty">No actions. Jobs of this repository start with none.</p>{/if}
        <div><button class="btn" disabled={form.actions.length >= MAX_ACTIONS} onclick={addAction}>Add action</button></div>
      </div>
      {#snippet foot()}
        <button class="btn ghost" onclick={() => (form = null)}>Cancel</button>
        <button class="btn primary" disabled={busy || !form?.name.trim() || !form?.match.trim() || !form || !actionsReady(form)} onclick={save}>{busy ? 'Saving…' : 'Save profile'}</button>
      {/snippet}
    </Panel>
  {/if}
</div>

{#if removing}
  {@const r = removing}
  <Dialog title="Delete profile {r.name}?" onclose={() => (removing = null)}>
    <p>Its jobs keep running with the global settings.</p>
    {#snippet actions()}
      <button class="btn ghost" onclick={() => (removing = null)}>Keep it</button>
      <button class="btn danger" onclick={() => remove(r)}>Delete profile</button>
    {/snippet}
  </Dialog>
{/if}

<style>
  .actrow { display: grid; gap: 8px; padding: 10px 0; border-top: 1px solid var(--fence-soft); }
  .list > li.sel { background: var(--accent-wash); box-shadow: inset 3px 0 0 var(--accent); }
</style>
