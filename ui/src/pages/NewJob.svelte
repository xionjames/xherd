<script lang="ts">
  // New job (POST /jobs): instructions, an optional ticket, the repository and
  // the name; the flow and the rest under "More options" (#114, #115, #374).
  import Icon from '../components/Icon.svelte';
  import { onMount, untrack } from 'svelte';
  import { get, post, postForm } from '../lib/api';
  import { attachedProblem, sizeLabel, transferFiles, uploadLimits } from '../lib/upload';
  import { upsertJob, app } from '../lib/store.svelte';
  import { go, href, route } from '../lib/router.svelte';
  import { showError } from '../lib/errors.svelte';
  import type { FlowInfo, Job, FlowView, TicketFound, TicketPreview } from '../lib/types';
  import { stageLabel } from '../lib/flow';
  import PageHead from '../components/PageHead.svelte';
  import Panel from '../components/Panel.svelte';
  import Seg from '../components/Seg.svelte';
  import TicketChip from '../components/TicketChip.svelte';
  import FlowPreview, { type PreviewRow } from '../components/FlowPreview.svelte';
  import Dialog from '../components/Dialog.svelte';
  import Callout from '../components/Callout.svelte';
  import { MODE_HINT, deviceModes, modes, type PermissionMode } from '../lib/modes';
  import { runtimes, runtimeLabel, experimentalMark } from '../lib/runtimes';
  import ModelInput from '../components/ModelInput.svelte';
  import { canChooseModel, jobModel, validModel } from '../lib/models';
  import { FORM_DEFAULTS, fillFromAgent, pickable, resolveStages, setsNothing, stageOverrides, unmark, type FormField } from '../lib/agents';
  import { nextRepo } from '../lib/repoFromTicket';
  import { changes, nextName, toolsAll, unsentAutonomy, waits } from '../lib/newJob';
  import { isMac, keyLabel } from '../lib/shortcuts';

  // The (pack, flow) pairs a job can start on: `flow` for the built-in pack, `pack / flow` for a plugin's.
  // Auto (triage), the default, comes first whatever the packs are called.
  const isAuto = (x: FlowInfo) => x.pack === 'xherd' && x.flow === 'auto';
  const flows = $derived((app.state?.flows ?? []).filter((x) => x.selectable !== false).sort((a, b) => Number(isAuto(b)) - Number(isAuto(a))));
  let f = $state({ name: '', ticket: '', repo: '', base: '', pack: 'xherd', flow: 'auto', prompt: '', autonomy: '', mode: '' as PermissionMode | '', runtime: '', model: '' });
  let busy = $state(false);
  // New project (R2, R8): no repository; the daemon makes a git folder under
  // the workspace's projects/ (named after the job unless a name is given).
  let target = $state<'repo' | 'project'>('repo');
  let projectName = $state('');
  const isProject = $derived(target === 'project');
  const projectOk = $derived(projectName.trim() === '' || /^[a-z0-9][a-z0-9-]{0,40}$/.test(projectName.trim()));

  // Agent (R23): for a job with no workflow. It fills the fields it sets and marks them
  // "from agent"; each can still be changed for this job only. The last
  // choice is remembered in this browser.
  const AGENT_KEY = 'xherd.newJob.agent';
  const agents = $derived((app.state?.agents ?? []).filter(pickable));
  let agentName = $state('');
  let marks = $state<FormField[]>([]);
  const agent = $derived(agents.find((a) => a.name === agentName));
  const from = (k: FormField) => marks.includes(k);
  const edited = (k: FormField) => { marks = unmark(marks, k); };
  function pickAgent(name: string, remember = true) {
    agentName = name;
    if (remember) { try { localStorage.setItem(AGENT_KEY, name); } catch { /* private mode */ } }
    const r = fillFromAgent(agents.find((a) => a.name === name), { runtime: f.runtime, model: f.model, autonomy: f.autonomy, mode: f.mode }, marks);
    f.runtime = r.form.runtime;
    f.model = r.form.model; f.autonomy = r.form.autonomy; f.mode = r.form.mode;
    marks = r.marks;
    // A paired device never sends `all` (R9). An empty mode would let the daemon take the
    // agent's `all` again (request, then agent, then Settings), so send Settings' default
    // instead; when that is `all` too, leave it empty and the Callout asks for a mode.
    if (app.device && f.mode === 'all') {
      const def = String(app.state?.config?.permissionMode ?? 'edits') as PermissionMode;
      f.mode = def === 'all' ? '' : def;
      marks = unmark(marks, 'mode');
    }
    autonomyTouched = false;
  }
  let agentRestored = false;
  $effect(() => {
    // Wait for the list: /state may still be loading on a direct visit.
    if (agentRestored || !app.state) return;
    agentRestored = true;
    // ?agent= (the Agents page's Start job) means a job with no workflow.
    const want = route.query.get('agent') ?? '';
    if (want && agents.some((a) => a.name === want)) untrack(() => { f.flow = 'none'; more = true; });
  });
  // Only a job with no workflow has an agent: leaving "No workflow" drops it
  // (the remembered choice stays), coming back picks the remembered one.
  $effect(() => {
    if (!app.state) return;
    const none = f.flow === 'none';
    untrack(() => {
      if (!none) { if (agentName) pickAgent('', false); return; }
      if (agentName) return;
      let want = route.query.get('agent') ?? '';
      if (!want) { try { want = localStorage.getItem(AGENT_KEY) ?? ''; } catch { /* private mode */ } }
      if (want && agents.some((a) => a.name === want)) pickAgent(want);
    });
  });
  // Agent per stage (D26, R35, R37): what each stage of the workflow runs with
  // (its assignment, else the agent picked above, else the stage before's), and
  // a way to give one stage another agent for this job only.
  let flowView = $state<FlowView | null>(null);
  let stagePick = $state<Record<string, string>>({});
  let stagesOpen = $state(false); // "Change agents for this job"; opens by itself once a stage has its own pick
  const flowPack = $derived(f.pack);
  $effect(() => {
    const pack = flowPack, flow = f.flow;
    stagePick = {};
    stagesOpen = false;
    if (!pack || flow === 'none') { flowView = null; return; }
    get<FlowView>(`/flows/${encodeURIComponent(pack)}/${encodeURIComponent(flow)}`)
      .then((v) => { if (f.flow === flow) flowView = v; })
      .catch(() => { flowView = null; });
  });
  const flowDesc = $derived(f.flow === 'none' ? '' : (flows.find((x) => x.pack === f.pack && x.flow === f.flow)?.description ?? ''));
  const picks = $derived(flowView ? resolveStages(flowView.stages, agentName || undefined, stagePick) : []);
  const stageNames = $derived(flowView ? Object.fromEntries(flowView.stages.map((x) => [x.id, stageLabel({ ...x, gate: false })])) : {});
  const anyStageAgent = $derived(picks.some((x) => x.agent));
  // With agents on the stages, each owns its autonomy, runtime, model and
  // tools: the form sends none of them unless "Override for all stages" is on.
  // Agents that set none of these (the built-in ones) leave them to the form.
  const staged = $derived(!agent && picks.some((x) => {
    const a = app.state?.agents.find((y) => y.name === x.agent);
    return !!x.agent && !(a && setsNothing(a));
  }));
  let override = $state(false);
  $effect(() => { void f.flow; override = false; });
  const own = $derived(!staged || override);
  // The flow's stages with the agent under each and, on a gate that waits for
  // you, why (R6): the stage agent's own autonomy while it owns it, else the footer's.
  const flowInfo = $derived(flows.find((x) => x.pack === f.pack && x.flow === f.flow));
  const rows = $derived<PreviewRow[]>(picks.map((pk) => {
    const info = flowInfo?.stages.find((s) => s.id === pk.stage);
    const autonomy = own ? shownAutonomy : (agents.find((a) => a.name === pk.agent)?.autonomy ?? defaultAutonomy);
    return { id: pk.stage, label: stageNames[pk.stage] ?? pk.stage, agent: pk.agent, wait: info ? waits(info, pk.human, autonomy) : null };
  }));
  let autonomyTouched = $state(false); // a profile's autonomy fills the selector until the user picks one
  const nameOk = $derived(/^[a-z0-9][a-z0-9-]{0,40}$/.test(f.name));
  // With an agent the name may be left out: <agent>-<ticket key>, else <agent>-<n> (R21).
  const nameFine = $derived(nameOk || (!!agent && f.name === ''));

  // Ticket: a key or an issue URL; the daemon says which tracker reads it
  // and the key a URL stands for (POST /tickets/resolve).
  let tk = $state<{ input: string; data: TicketFound | null; title?: string; error: string | null }>({ input: '', data: null, error: null });
  const ticketIn = $derived(f.ticket.trim());
  const ticketBad = $derived(tk.input === ticketIn && tk.error !== null);
  async function resolveTicket() {
    const want = ticketIn;
    if (!want) { tk = { input: '', data: null, error: null }; useTicketRepo(null); return; }
    tk = { input: want, data: null, error: null };
    try {
      const d = await post<TicketFound>('/tickets/resolve', repo.data && !isProject ? { ticket: want, repo: repo.data.path } : { ticket: want });
      if (tk.input === want) { tk.data = d; useTicketRepo(d.repo); }
      // The title, when a tracker reads it, completes the name; no title keeps the key alone.
      if (d.tracker && d.key) {
        const p = await post<TicketPreview>('/tickets/preview', repo.data && !isProject ? { ticket: want, repo: repo.data.path } : { ticket: want }).catch(() => null);
        if (p?.title && tk.input === want) tk.title = p.title;
      }
    } catch (e) {
      if (tk.input === want) tk.error = e instanceof Error ? e.message : String(e);
    }
  }
  // The repository the ticket names fills the field until the user types
  // their own (#148); `filled` is what we put there last.
  let filled = $state<string | null>(null);
  function useTicketRepo(ticketRepo: string | null) {
    if (isProject) return;
    const n = nextRepo({ typed: f.repo, filled, ticketRepo });
    filled = n.filled;
    if (n.repo === f.repo) return;
    f.repo = n.repo;
    if (n.repo.trim()) resolve();
  }
  // The ticket, else the description, fills the name until the user types
  // their own (R2a); `nameFilled` is what we put there last ('' = nothing).
  let nameFilled = $state('');
  $effect(() => {
    // Keep the name until the ticket in the field has been read.
    if (ticketIn && (tk.input !== ticketIn || (!tk.data && !tk.error))) return;
    const key = ticketIn ? (tk.data?.key ?? '') : '';
    const title = ticketIn ? tk.title : undefined;
    const description = f.prompt;
    const withAgent = !!agent;
    untrack(() => {
      const n = nextName({ name: f.name, filled: nameFilled, key, agent: withAgent, title, description });
      f.name = n.name;
      nameFilled = n.filled;
    });
  });
  // Same rule as the daemon's `new::branch_name`: the ticket key (without
  // `#`) prefixes the name, unless the name already starts with it.
  function branchName(key: string | null | undefined, name: string): string {
    const k = key?.replace(/^#/, '');
    if (!k) return name;
    const lower = k.toLowerCase();
    if (name === lower || name.startsWith(`${lower}-`)) return k + name.slice(lower.length);
    return `${k}-${name}`;
  }
  const branch = $derived(branchName(tk.input === ticketIn ? tk.data?.key : null, f.name));

  // Repository: a local path or a remote URL, which the daemon clones into
  // the workspace once and fetches later (POST /repos/resolve).
  type Resolved = { path: string; cloned: boolean; warning: string | null; branches: string[]; base: string | null; profile: { id: string; name: string; autonomy?: string; permissionMode?: PermissionMode; runtime?: string; models?: Record<string, string>; provider?: string; drivers?: Record<string, 'terminal' | 'acp'> } | null; suggestedMatch: string };
  let known = $state<{ path: string }[]>([]);
  let repo = $state<{ input: string; busy: boolean; data: Resolved | null; error: string | null }>(
    { input: '', busy: false, data: null, error: null });
  // Sent only when something chose one; else the daemon resolves it, and the form shows what that gives.
  const sentAutonomy = $derived(!agent || autonomyTouched || from('autonomy') ? f.autonomy : '');
  const defaultAutonomy = $derived(unsentAutonomy(app.state?.config?.autonomy, repo.data?.profile?.autonomy));
  const shownAutonomy = $derived(sentAutonomy || defaultAutonomy);
  const isHttp = (s: string) => /^https?:\/\//i.test(s);
  const isUrl = (s: string) => s.includes('://') || /^[A-Za-z0-9._-]+@[A-Za-z0-9.-]+:/.test(s);
  const input = $derived(f.repo.trim());
  const repoBad = $derived(repo.input === input && repo.error !== null);
  onMount(async () => {
    try { known = (await get<{ repos: { path: string }[] }>('/repos')).repos; } catch { /* the field still works */ }
  });

  let pending: Promise<Resolved | null> | null = null;
  // One call per input: Create waits for a clone already under way.
  function resolve(): Promise<Resolved | null> {
    const want = input;
    if (!want) return Promise.resolve(null);
    if (repo.input === want && repo.data) return Promise.resolve(repo.data);
    if (repo.input === want && repo.busy && pending) return pending;
    repo = { input: want, busy: true, data: null, error: null };
    pending = fetchRepo(want);
    return pending;
  }
  async function fetchRepo(want: string): Promise<Resolved | null> {
    try {
      const d = await post<Resolved>('/repos/resolve', { repo: want });
      if (repo.input === want) {
        repo.data = d;
        if (d.profile?.autonomy && !autonomyTouched && !from('autonomy')) f.autonomy = d.profile.autonomy;
        // A key's tracker can depend on the repository's host.
        if (ticketIn && !isHttp(ticketIn)) resolveTicket();
      }
      return d;
    } catch (e) {
      if (repo.input === want) repo.error = e instanceof Error ? e.message : String(e);
      return null;
    } finally {
      if (repo.input === want) repo.busy = false;
    }
  }

  // The repository's profile, only while the job starts from that repository:
  // a kept one would hide what applies to a new project or another path.
  const prof = $derived(!isProject && repo.input === input ? repo.data?.profile : undefined);
  // The runtime the agent will get, for its model suggestions and the
  // profile's default model (Settings' own default is applied by the daemon).
  const runtime = $derived(f.runtime || prof?.runtime || String(app.state?.config.defaultRuntime ?? 'claude-code'));
  const canModel = $derived(canChooseModel(app.state?.plugins, runtime));
  const profileModel = $derived(prof?.models?.[runtime]);
  // The agent the job starts with: the first stage's, else the one picked.
  const firstAgent = $derived(f.flow === 'none' ? agent : agents.find((a) => a.name === picks[0]?.agent));
  const modelOk = $derived(!own || validModel(f.model)); // not sent, and hidden, without `own`
  // ACP driver (opt-in): the job has a chat and no terminal. '' = the profile's or Settings' default.
  let driver = $state<'' | 'terminal' | 'acp'>('');
  const canAcp = $derived(!!app.state?.plugins.find((p) => p.name === runtime)?.acp);

  // What applies when More options stays closed, and where it comes from.
  const cfg = $derived(app.state?.config ?? {});
  const runtimeText = $derived.by(() => {
    const rt = runtimes(app.state?.plugins).find((r) => r.name === runtime);
    const drv = (canAcp && driver) || prof?.drivers?.[runtime] || (cfg.defaultDrivers as Record<string, string> | undefined)?.[runtime];
    const model = jobModel({ plugins: app.state?.plugins, config: cfg, runtime, typed: f.model, driver: drv, agent: firstAgent, profile: prof ?? undefined });
    return [rt ? runtimeLabel(rt) : runtime + experimentalMark(app.state?.plugins, runtime), ...(canModel && model ? [model] : [])].join(' · ');
  });
  const modeText = $derived(f.mode || prof?.permissionMode || String(cfg.permissionMode ?? 'edits'));
  const summary = $derived(`${runtimeText} · ${modeText}`);
  // A paired device (R9) never offers mode `all` and confirms what it starts on the PC.
  const modeList = $derived(app.device ? deviceModes(!!app.state?.sandbox) : modes(!!app.state?.sandbox));
  // Settings' default is `all` and the profile (a ceiling) does not lower it: the daemon would refuse.
  const deviceAll = $derived(app.device && own && !f.mode && String(cfg.permissionMode ?? 'edits') === 'all'
    && (!prof?.permissionMode || prof.permissionMode === 'all'));
  // More options: closed on every visit. It opens, and stays open, while
  // something in it blocks Start job.
  let more = $state(false);
  const brokenStage = $derived(picks.some((x) => x.broken));
  // Until the flow is read, its stage agents are unknown and `deviceAll` can be wrong.
  const blocked = $derived(!modelOk || (deviceAll && (f.flow === 'none' || !!flowView)) || brokenStage);
  $effect(() => { if (blocked) more = true; });
  const stagesShown = $derived(stagesOpen || Object.keys(stagePick).length > 0 || brokenStage);
  const changed = $derived(changes({
    pack: f.pack, flow: f.flow, agent: agentName, base: isProject ? '' : f.base, own, runtime: f.runtime,
    driver: canAcp ? driver : '', model: canModel ? f.model : '', mode: f.mode,
    stageAgents: Object.keys(stageOverrides(stagePick)).length, override,
  }));
  const allFrom = $derived(toolsAll({
    // A mode copied from the saved agent is the agent's, not the form's.
    own, mode: from('mode') ? '' : f.mode, settings: String(cfg.permissionMode ?? 'edits'), profile: prof?.permissionMode,
    runners: !agent && picks.length ? picks.map((pk) => app.state?.agents.find((a) => a.name === pk.agent)) : [agent],
  }));
  let confirming = $state(false);
  const facts = $derived({
    source: isProject ? `New project projects/${projectName.trim() || f.name || 'name'}` : `${repo.data?.path ?? input}${f.base.trim() ? ` (base ${f.base.trim()})` : ''}`,
    flow: f.flow === 'none' ? `No flow${agent ? `, agent ${agent.name}` : ''}` : f.pack === 'xherd' ? f.flow : `${f.pack} / ${f.flow}`,
    runtime: own ? runtimeText : "Each stage's agent",
    autonomy: own ? shownAutonomy : "Each stage's agent",
    mode: own ? modeText : "Each stage's agent",
  });

  // Files attached to the instructions (R1): dropped on the label or pasted into
  // the text. They travel with the create request (multipart) and land in the
  // new worktree; the limits are the daemon's, read from /state (R5).
  let attached = $state<File[]>([]);
  let dropping = $state(false);
  const attachedBad = $derived(attachedProblem(attached, uploadLimits(app.state?.config)));
  const hasFiles = (e: DragEvent) => !!e.dataTransfer?.types.includes('Files');
  function attach(files: File[], problem: string | null) {
    if (problem) showError('Folder not attached', problem);
    attached = [...attached, ...files];
  }
  function onpaste(e: ClipboardEvent) {
    const { files, problem } = transferFiles(e.clipboardData);
    if (!files.length && !problem) return;
    e.preventDefault();
    attach(files, problem);
  }
  function ondragover(e: DragEvent) {
    if (!hasFiles(e)) return;
    e.preventDefault();
    dropping = true;
  }
  function ondrop(e: DragEvent) {
    if (!hasFiles(e)) return;
    e.preventDefault();
    dropping = false;
    const { files, problem } = transferFiles(e.dataTransfer);
    attach(files, problem);
  }

  const sourceOk = $derived(isProject ? projectOk : input !== '' && !repoBad);
  const ready = $derived(nameFine && !ticketBad && modelOk && sourceOk && !deviceAll && !attachedBad && (f.flow !== 'none' || f.prompt.trim() !== ''));

  // Escape leaves (not while typing or with a dialog open), Ctrl/⌘+Enter starts the job.
  let form = $state<HTMLFormElement>();
  const submitKey = keyLabel('Mod+Enter', isMac());
  function onKey(e: KeyboardEvent) {
    if (e.defaultPrevented) return;
    if (e.key === 'Escape') {
      const t = e.target as HTMLElement | null;
      if (t && /^(INPUT|SELECT|TEXTAREA)$/.test(t.tagName)) return;
      if (document.querySelector('[role="dialog"]')) return;
      history.back();
    } else if (e.key === 'Enter' && (e.metaKey || e.ctrlKey) && ready && !busy) {
      e.preventDefault();
      form?.requestSubmit();
    }
  }

  function submit(e: SubmitEvent) {
    e.preventDefault();
    if (app.device) confirming = true;
    else create();
  }

  async function create() {
    confirming = false;
    busy = true;
    const body: Record<string, string> = { flow: f.flow };
    if (isProject) body.newProject = projectName.trim();
    else {
      const r = await resolve();
      if (!r) { busy = false; return; }
      body.repo = r.path;
      if (f.base.trim()) body.base = f.base.trim();
    }
    if (f.flow !== 'none' && f.pack !== 'xherd') body.pack = f.pack;
    if (f.name) body.name = f.name;
    if (ticketIn) body.ticket = ticketIn;
    if (f.prompt.trim()) body.prompt = f.prompt.trim();
    // An override replaces each stage agent's autonomy, so it sends what the form shows.
    if (staged && override) body.autonomy = shownAutonomy;
    else if (own && sentAutonomy) body.autonomy = sentAutonomy;
    const ov = stageOverrides(stagePick);
    if (Object.keys(ov).length) (body as Record<string, unknown>).agents = ov;
    if (own && f.mode) body.permissionMode = f.mode;
    if (own && f.runtime) body.runtime = f.runtime;
    if (own && canModel && f.model.trim()) body.model = f.model.trim();
    if (own && canAcp && driver) body.driver = driver;
    try {
      const path = agent ? `/agents/${agent.id}/jobs` : '/jobs';
      let r: { job: Job };
      if (attached.length) {
        const form = new FormData();
        form.append('job', new Blob([JSON.stringify(body)], { type: 'application/json' }));
        for (const file of attached) form.append('files', file, file.name);
        r = await postForm<{ job: Job }>(path, form);
      } else r = await post<{ job: Job }>(path, body);
      upsertJob(r.job);
      go(`/jobs/${r.job.name}`);
    } catch (err) {
      showError('Could not create the job', err);
    } finally {
      busy = false;
    }
  }
</script>

<PageHead width="narrow" title="New job" sub="One job, one worktree, one branch." />
<svelte:window onkeydown={onKey} />
<form class="stack narrow" bind:this={form} onsubmit={submit}>
  <Panel>
    <label class="f" class:dropping {ondragover} {ondrop} ondragleave={() => (dropping = false)}>{f.flow === 'none' ? 'Instructions' : 'Instructions (optional)'}
      <textarea rows="4" bind:value={f.prompt} required={f.flow === 'none'} {onpaste}
        placeholder={f.flow === 'none' ? 'Typed into the agent as its first message' : 'Context for the spec step'}></textarea>
      {#if attachedBad}<span class="hint err">✕ {attachedBad}</span>
      {:else}<span class="hint">Drop or paste files to attach them: their paths end the first message.</span>{/if}</label>
    {#if attached.length}
      <ul class="attached" aria-label="Attached files">
        {#each attached as file, i (i)}
          <li><span class="mono wrap-any">{file.name}</span><span class="hint num">{sizeLabel(file.size)}</span>
            <button type="button" class="btn ghost sm" aria-label="Remove {file.name}" onclick={() => { attached = attached.filter((_, j) => j !== i); }}>Remove</button></li>
        {/each}
      </ul>
    {/if}
    <label class="f">Ticket (optional)
      <input class="mono" bind:value={f.ticket} onchange={resolveTicket} autocomplete="off"
        placeholder="https://acme.atlassian.net/browse/PAY-412 or PAY-412" />
      {#if ticketBad}<span class="hint err">✕ {tk.error}</span>
      {:else if !(tk.data && tk.input === ticketIn)}<span class="hint">An issue URL or a key. Its key starts the branch name.</span>{/if}</label>
    {#if tk.data && tk.input === ticketIn && !ticketBad}
      <TicketChip data={tk.data} ticket={ticketIn} repo={repo.data && !isProject ? repo.data.path : null} />
    {/if}
    <div class="f">Start from
      <Seg label="Start from" value={target} onchange={(v) => { target = v; }}
        options={[{ value: 'repo', label: 'Repository' }, { value: 'project', label: 'New project' }]} /></div>
    {#if isProject}
    <label class="f">Project name (optional)
      <input class="mono" bind:value={projectName} placeholder={f.name || 'the job name'} autocomplete="off"
        oninput={() => (projectName = projectName.toLowerCase())} />
      {#if !projectOk}<span class="hint err">Lowercase letters, digits and -, up to 41.</span>
      {:else}<span class="hint wrap-any">A new git folder, <span class="mono">projects/{projectName.trim() || f.name || 'name'}</span> in the workspace, with one empty commit on <span class="mono">main</span>. No repository is cloned.</span>{/if}</label>
    {:else}
      <label class="f">Repository: URL or local path
        <input class="mono" bind:value={f.repo} list="known-repos" required={!(tk.input === ticketIn && tk.data?.repo)} onchange={resolve}
          placeholder="https://github.com/acme/payments-api or /Users/you/xherd/payments-api" />
        <datalist id="known-repos">{#each known as k (k.path)}<option value={k.path}></option>{/each}</datalist>
        {#if repo.busy && repo.input === input}
          <span class="hint">{isUrl(input) ? `Cloning or fetching ${input}…` : 'Checking…'}</span>
        {:else if repoBad}
          <span class="hint err">✕ {repo.error}</span>
        {:else if repo.data && repo.input === input}
          <span class="hint wrap-any">✓ <span class="mono">{repo.data.path}</span>{repo.data.cloned ? ' (cloned now)' : ''}{filled !== null && f.repo === filled ? ' · ✓ from the ticket' : ''}</span>
          {#if repo.data.warning}<span class="hint wrap-any">⚠ {repo.data.warning}</span>{/if}
        {:else}
          <span class="hint">A URL is cloned into the workspace once and fetched before each new job.</span>
        {/if}</label>
    {#if prof}<span class="hint">Profile <b>{prof.name}</b> applies.</span>
    {:else if repo.data && repo.input === input}<span class="hint">No profile for this repository, so the global settings apply.
      <a href={href('/settings', { tab: 'profiles', new: repo.data.suggestedMatch })}>Create one</a> for a base branch, test command or sensitive paths.</span>{/if}
    {/if}
    <label class="f">Name
      <input class="mono" bind:value={f.name} placeholder={agent ? `${agent.name}-1` : 'refund-retry'} required={!agent} autocomplete="off"
        oninput={() => (f.name = f.name.toLowerCase())} />
      {#if f.name && !nameOk}<span class="hint err">Lowercase letters, digits and -, up to 41.</span>
      {:else if f.name}<span class="hint">Branch <span class="mono">{branch}</span>{nameFilled !== '' && f.name === nameFilled ? ` · from the ${ticketIn && tk.data?.key ? 'ticket' : 'description'}, edit freely` : ''}</span>
      {:else if agent}<span class="hint">Empty: <span class="mono">{agent.name}</span>-ticket key, else a number.</span>
      {:else}<span class="hint">Job, session and worktree folder.</span>{/if}</label>
    {#if more}
    <div class="more">
      <div class="f">Flow
        <Seg wrap label="Flow" value={f.flow === 'none' ? 'none' : `${f.pack}/${f.flow}`}
          onchange={(v) => { const [p, ...r] = v.split('/'); if (v === 'none') f.flow = 'none'; else { f.pack = p; f.flow = r.join('/'); } }}
          options={[...flows.map((x) => ({ value: `${x.pack}/${x.flow}`, label: x.pack === 'xherd' ? (x.flow === 'auto' ? 'Auto (triage)' : x.flow) : `${x.pack} / ${x.flow}` })), { value: 'none', label: 'No flow' }]} /></div>
      {#if flowView}
        <FlowPreview {rows} />
      {/if}
      {#if flowDesc}<span class="hint">{flowDesc}</span>{/if}
      {#if flowView && !anyStageAgent}
        <span class="hint">No agents on this flow, so your defaults apply. Tools {modeText}: {MODE_HINT[modeText as PermissionMode]} <a href={href(`/flows/${flowPack}/${f.flow}`)}>Assign agents</a></span>
      {/if}
      {#if flowView && (agents.length || anyStageAgent)}
        <div class="stages">
          <!-- A broken stage holds the list open: closing it would only drop the other picks. -->
          <button type="button" class="btn ghost sm" aria-expanded={stagesShown} disabled={brokenStage}
            onclick={() => { stagesOpen = !stagesShown; if (!stagesOpen) stagePick = {}; }}>Change agents for this job</button>
          {#if stagesShown}
          <ul class="list">
            {#each picks as pk (pk.stage)}
              <li>
                <span class="sn">{stageNames[pk.stage]}</span>
                <select aria-label="Agent for {stageNames[pk.stage]}" value={stagePick[pk.stage] ?? ''}
                  onchange={(e) => { const v = e.currentTarget.value; const n = { ...stagePick }; if (v) n[pk.stage] = v; else delete n[pk.stage]; stagePick = n; stagesOpen = true; }}>
                  <option value="">{pk.agent && pk.from !== 'override' ? `${pk.agent} (${pk.from === 'assignment' ? 'assigned' : pk.from === 'job' ? 'job agent' : 'as before'})` : 'No agent'}</option>
                  {#each agents as a (a.id)}<option value={a.name}>{a.name}</option>{/each}
                </select>
                {#if pk.human}<span class="hint" title="Its gate always waits for you"><Icon name="handSolid" size={12} solid /></span>{/if}
                {#if pk.broken}<span class="hint err">✕ {pk.broken}</span>{/if}
              </li>
            {/each}
          </ul>
          <span class="hint">Assignments are edited on <a href={href(flowPack ? `/flows/${flowPack}/${f.flow}` : '/flows')}>Flows</a>. Agents of one job must share a runtime.</span>
          {/if}
        </div>
      {/if}
      {#if f.flow === 'none'}
      <label class="f">Agent (optional)
        <select value={agentName} onchange={(e) => pickAgent(e.currentTarget.value)}>
          <option value="">No agent</option>
          {#each agents as a (a.id)}<option value={a.name}>{a.name}{a.description ? ` · ${a.description}` : ''}</option>{/each}
        </select>
        {#if agent}<span class="hint">Fields marked <span class="frm">from agent</span> come from <a href={href(`/agents/${agent.name}`)}>{agent.name}</a> v{agent.version}; change any of them for this job only.
          {#if agent.liveJobs >= agent.maxLiveJobs}It has {agent.liveJobs} live job{agent.liveJobs === 1 ? '' : 's'} (limit {agent.maxLiveJobs}): this one waits in the queue.{/if}</span>
        {:else if agents.length}<span class="hint">A saved setup for a job with no flow. With a flow, agents are assigned per stage.</span>
        {:else}<span class="hint">No saved agents yet. <a href={href('/agents/new')}>Create one</a>.</span>{/if}</label>
      {/if}
      {#if !isProject}
      <label class="f">Base branch (optional)
        <input class="mono" bind:value={f.base} list="repo-branches"
          placeholder={repo.data?.base ?? "origin's default branch"} />
        <datalist id="repo-branches">{#each repo.data?.branches ?? [] as b (b)}<option value={b}></option>{/each}</datalist></label>
      {/if}
      {#if own}
      <label class="f">Runtime {#if from('runtime')}<span class="frm">from agent</span>{/if}
        <select bind:value={f.runtime} onchange={() => edited('runtime')}>
          <option value="">{prof?.runtime ? `${prof.runtime}${experimentalMark(app.state?.plugins, prof.runtime)} (profile)` : 'Default (Settings)'}</option>
          {#each runtimes(app.state?.plugins) as r (r.name)}<option value={r.name}>{runtimeLabel(r)}</option>{/each}
        </select>
        <span class="hint">The agent runtime that runs in the terminal. Set the default in Settings → Gates &amp; autonomy.</span></label>
      {#if canAcp}
        <label class="f">Driver
          <select bind:value={driver}>
            <option value="">Default (profile, else Settings)</option>
            <option value="terminal">Terminal</option>
            <option value="acp">Chat (ACP)</option>
          </select>
          <span class="hint">Chat (ACP) talks to {runtime} directly: the job has a chat and no terminal.</span></label>
      {/if}
      {#if canModel}
        <label class="f">Model (optional) {#if from('model')}<span class="frm">from agent</span>{/if}
          <ModelInput {runtime} bind:value={f.model} onchange={() => edited('model')} placeholder={profileModel ? `${profileModel} (profile)` : 'Default (Settings, else the runtime’s)'} />
          {#if !modelOk}<span class="hint err">Letters, digits and . _ : / @ - [ ] only.</span>
          {:else}<span class="hint">Pick one, or Other… for any model {runtime} knows. Set a default per runtime in Settings → Plugins → Options. Each job can change it later.</span>{/if}</label>
      {/if}
      <label class="f">Tool permissions {#if from('mode')}<span class="frm">from agent</span>{/if}
        <select bind:value={f.mode} onchange={() => edited('mode')}>
          <option value="">{prof?.permissionMode ? `${prof.permissionMode} (profile)` : 'Default (Settings)'}</option>
          {#each modeList as m (m)}<option value={m}>{m}</option>{/each}
        </select>
        <span class="hint">{f.mode || prof?.permissionMode ? MODE_HINT[(f.mode || prof?.permissionMode)!] :'The mode set in Settings → Gates & autonomy (edits unless you changed it).'} Each job can change it later.</span></label>
      {/if}
      {#if staged}<label class="inl"><input type="checkbox" bind:checked={override} /> Override for all stages</label>{/if}
    </div>
    {:else if changed.length}
      <span class="hint wrap-any">Changed: {changed.join(' · ')}</span>
    {/if}
    {#if allFrom.length && !deviceAll}<Callout tone="bad">Tool permissions <b>all</b> (from {allFrom.join(', ')}).</Callout>{/if}
    {#if deviceAll}<Callout tone="bad">Tool permissions default to <b>all</b> in Settings, and a paired device never starts a job with all: pick another mode under More options.</Callout>{/if}
    {#snippet foot()}
      <div class="fl">
        {#if staged && !override}
          <span class="hint">Autonomy, runtime, model and tools: set by each stage's agent.</span>
        {:else}
          <span class="hint">Autonomy {#if from('autonomy')}<span class="frm">from agent</span>{/if}</span>
          <Seg label="Autonomy" value={shownAutonomy} onchange={(v) => { autonomyTouched = true; f.autonomy = v; edited('autonomy'); }}
            options={[{ value: 'ask', label: 'ask', title: 'Every gate waits for you.' },
              { value: 'important', label: 'important', title: 'Tasks, review and commit gates are approved by xherd when nothing needs you; spec, plan, design and ship always wait.' }]} />
        {/if}
        {#if !more}<span class="hint">Flow {f.flow === 'none' ? 'No flow' : f.pack === 'xherd' ? (f.flow === 'auto' ? 'Auto (triage)' : f.flow) : `${f.pack} / ${f.flow}`}</span>{/if}
        <button type="button" class="btn ghost sm" aria-expanded={more} title={own ? summary : undefined} onclick={() => (more = blocked || !more)}>More options</button>
      </div>
      <button type="button" class="btn ghost" onclick={() => history.back()}>Cancel</button>
      <button class="btn primary" disabled={!ready || busy}>{busy && repo.busy && !isProject ? 'Getting the repository…' : 'Start job'}<span class="kh" aria-hidden="true">{submitKey}</span></button>
    {/snippet}
  </Panel>
</form>

{#if confirming}
  <Dialog title="Start this job on the PC?" onclose={() => (confirming = false)}>
    <dl class="facts">
      <dt>Repository</dt><dd class="mono wrap-any">{facts.source}</dd>
      <dt>Flow</dt><dd>{facts.flow}</dd>
      <dt>Runtime</dt><dd>{facts.runtime}</dd>
      <dt>Autonomy</dt><dd>{facts.autonomy}</dd>
      <dt>Tool permissions</dt><dd>{facts.mode}</dd>
    </dl>
    {#snippet actions()}
      <button type="button" class="btn ghost" onclick={() => (confirming = false)}>Cancel</button>
      <button type="button" class="btn primary" onclick={create}>Start job</button>
    {/snippet}
  </Dialog>
{/if}

<style>
  .more { display: flex; flex-direction: column; gap: 14px; padding-top: 12px; border-top: 1px solid var(--line); }
  .inl { display: inline-flex; align-items: center; gap: 6px; }
  .frm { font-size: 11px; font-weight: 600; margin-left: 6px; padding: 0 6px; border: 1px solid var(--line); border-radius: 8px; color: var(--ink); }
  .fl { display: flex; align-items: center; gap: 8px 12px; flex-wrap: wrap; margin-right: auto; min-width: 0; }
  .kh { margin-left: 8px; font: 11px var(--mono); padding: 0 5px; border: 1px solid currentColor; border-radius: 4px; opacity: .8; }
  @media (max-width: 760px) { .kh { display: none; } }
  .stages { display: flex; flex-direction: column; gap: 8px; align-items: flex-start; }
  .stages .list li { display: flex; gap: 10px; align-items: center; flex-wrap: wrap; }
  .stages .sn { min-width: 90px; font-weight: 600; }
  .facts { display: grid; grid-template-columns: max-content 1fr; gap: 4px 16px; margin: 0; }
  .facts dd { margin: 0; min-width: 0; }
</style>
