<script lang="ts">
  // Git access per host (spec R-685, R-686): how HTTPS gets its token (gh or
  // glab login, or a token kept by xherd), SSH, optional URL rewrites, and the
  // doctor with a fix for the first failure. Used by Settings and Welcome (the commit identity is GitIdentity.svelte).
  // Rows with `from` are implicit: a Git provider plugin that is on covers that
  // host; they are never saved, and Customise turns one into an ordinary row.
  // One line per host, one editor open at a time (R3-R5).
  import { get, put, post } from '../lib/api';
  import { app } from '../lib/store.svelte';
  import { showError } from '../lib/errors.svelte';
  import TermView from './TermView.svelte';
  import Panel from './Panel.svelte';
  import SaveBar from './SaveBar.svelte';
  import Callout from './Callout.svelte';
  import StatusBadge from './StatusBadge.svelte';
  import { claims, boundProvider } from '../lib/gitProviders';
  import { hostsStatus, mergeHosts, type Status } from '../lib/gitAccess';
  import type { GitHost, GitHostsView, GitFinding, GitImport } from '../lib/types';

  // `heading` off where the page already has this title (Welcome).
  // `bar` off in Welcome, whose single button saves through `save()`; `unsaved`
  // and `status` (R1, R2) are read back by the page. `pluginsHref` is where Git
  // provider plugins are switched on; `onlogin` runs after a browser login ends
  // (Welcome reloads its checks).
  let { heading = true, bar = true, unsaved = $bindable(false),
    status = $bindable({ state: 'busy', label: 'Loading git access…' } as Status),
    pluginsHref = '#/settings?tab=plugins', onlogin }: {
    heading?: boolean; bar?: boolean; unsaved?: boolean; status?: Status;
    pluginsHref?: string; onlogin?: () => void;
  } = $props();

  type Row = GitHost & { token: string };
  let view = $state<GitHostsView | null>(null);
  let rows = $state<Row[]>([]);
  let saved = $state('');
  let busy = $state(false);
  let newHost = $state('');
  let open = $state<string | null>(null);
  let doctor = $state<Record<string, { repo: string; findings: GitFinding[] | null; running: boolean }>>({});
  let login = $state<string | null>(null);

  // The provider a host is bound to: the one named, else the first claiming
  // its name (as the daemon does).
  const providers = $derived(view?.providers ?? []);
  const claimedBy = (host: string) => providers.find((p) => claims(p, host));
  const providerOf = (r: Row) => boundProvider(providers, r);
  // A provider with no credential helper cannot be the token's source.
  function bind(r: Row) {
    if (r.credential === 'provider' && !providerOf(r)?.helper) r.credential = 'xherd';
  }
  const credOptions = (r: Row): [GitHost['credential'], string][] => {
    const p = providerOf(r);
    return [
      ...(p?.helper ? [['provider', `${p.name}'s login`] as [GitHost['credential'], string]] : []),
      ['xherd', 'A token kept by xherd'],
      ['none', 'git decides (your own config)'],
    ];
  };
  const PRESETS = ['github.com', 'gitlab.com', 'bitbucket.org'];

  const strip = (r: Row): GitHost => {
    const { token: _t, hasToken: _h, from: _f, ...h } = r;
    return { ...h, provider: h.provider || undefined, username: h.username || undefined, caFile: h.caFile || undefined };
  };
  const toRow = (h: GitHost): Row => ({ ...h, provider: h.provider ?? '', username: h.username ?? '', caFile: h.caFile ?? '', token: '' });
  // What is saved: the user's rows, never the implicit ones.
  const own = () => rows.filter((r) => !r.from).map(strip);
  const snapshot = () => JSON.stringify(own());
  const pluginLabel = (name: string) => app.state?.plugins.find((p) => p.name === name)?.label ?? name;
  const dirty = $derived(snapshot() !== saved || rows.some((r) => r.token !== ''));
  const hs = $derived(hostsStatus(rows, doctor));
  const failing = $derived(rows.filter((r) => hs.hosts[r.host]?.state === 'bad'));
  $effect(() => {
    unsaved = dirty;
    status = !view ? { state: 'busy', label: 'Loading git access…' }
      : dirty ? { state: 'bad', label: 'Unsaved changes to git access' }
      : { state: hs.state, label: hs.label };
  });
  export async function saveAll() { if (dirty) await save(); return !dirty; }

  /** Writes the ticked hosts of an import into the list, unsaved (R12). */
  export function applyImport(from: GitImport, ticked: Set<string>) {
    rows = mergeHosts(rows, from, ticked, toRow);
  }

  // Where a host's access comes from, in a few words (R3).
  function source(r: Row) {
    if (r.from) return `${pluginLabel(r.from)} plugin`;
    const out: string[] = [];
    if (r.protocols.includes('https')) {
      const p = providerOf(r);
      out.push(r.credential === 'provider' && p ? `${pluginLabel(p.name)} plugin`
        : r.credential === 'xherd' ? 'token kept by xherd' : 'your own git config');
    }
    if (r.protocols.includes('ssh')) out.push('SSH agent');
    return out.join(' · ') || 'no protocol';
  }

  function fill(v: GitHostsView) {
    view = v;
    rows = v.hosts.map(toRow);
    saved = snapshot();
  }
  async function load() {
    try { fill(await get<GitHostsView>('/git/hosts')); checkAll(); } catch (e) { showError('Could not load git access', e); }
  }
  $effect(() => { load(); });

  // Check every host as soon as the screen opens and after each save, so the
  // status is current without pressing "Check access".
  function checkAll() { for (const r of rows) runDoctor(r.host); }

  function add(host: string) {
    host = host.trim().toLowerCase();
    if (!host) return;
    if (!rows.some((r) => r.host === host)) {
      const p = providers.find((p) => claims(p, host));
      const credential: GitHost['credential'] = p?.helper ? 'provider' : 'xherd';
      rows.push({ host, protocols: ['https', 'ssh'], credential, username: '', caFile: '', preferHttps: false, preferSsh: false, token: '' });
    }
    open = host;
    newHost = '';
  }

  async function save() {
    busy = true;
    const tokens = Object.fromEntries(rows.filter((r) => r.token !== '').map((r) => [r.host, r.token]));
    try {
      fill(await put<GitHostsView>('/git/hosts', { hosts: own(), tokens }));
      checkAll();
    } catch (e) {
      showError('Could not save git access', e);
    } finally {
      busy = false;
    }
  }
  async function forget(r: Row) {
    try { fill(await put<GitHostsView>('/git/hosts', { hosts: own(), tokens: { [r.host]: null } })); } catch (e) { showError('Could not remove the token', e); }
  }

  function toggle(r: Row, p: 'https' | 'ssh') {
    r.protocols = r.protocols.includes(p) ? r.protocols.filter((x) => x !== p) : [...r.protocols, p];
  }
  function rewrite(r: Row, v: string) {
    r.preferHttps = v === 'https';
    r.preferSsh = v === 'ssh';
  }

  async function runDoctor(host: string) {
    // Read back through the store: `a ??= b` evaluates to the raw `b`, not
    // the reactive proxy, so changes to it would never show.
    doctor[host] ??= { repo: '', findings: null, running: false };
    const d = doctor[host];
    d.running = true;
    try {
      d.findings = (await post<{ findings: GitFinding[] }>('/git/doctor', { host, repo: d.repo.trim() || undefined })).findings;
    } catch (e) {
      showError(`Could not check ${host}`, e);
    } finally {
      d.running = false;
    }
  }
  async function fix(host: string, f: GitFinding) {
    if (f.fix?.kind !== 'action') return;
    try {
      if (f.id === 'ssh-host-key') {
        const fingerprint = f.fix.label.replace(/^Accept /, '');
        await post('/git/known-hosts', { host, fingerprint });
        await runDoctor(host);
      } else {
        await post('/git/login', { host });
        login = host;
      }
    } catch (e) {
      showError(f.fix.label, e);
    }
  }
  async function startLogin(host: string) {
    try { await post('/git/login', { host }); login = host; } catch (e) { showError(`Could not log in to ${host}`, e); }
  }
  function loginEnded() {
    const h = login;
    login = null;
    if (h) runDoctor(h);
    onlogin?.();
  }
</script>

{#snippet loginButton(r: Row)}
  <div class="row"><button class="btn" onclick={() => startLogin(r.host)}>Log in to {r.host} in the browser</button>
    <span class="hint">Shows a one-time code to enter on {r.host}.</span></div>
{/snippet}

{#if !view}
  <p class="empty">Loading…</p>
{:else}
  {@const callout = !rows.length || failing.length > 0}
  {#if heading}<div class="sect"><h2>Git hosts</h2>{#if !callout || dirty}<StatusBadge {status} />{/if}</div>
  {:else if !callout || dirty}<div><StatusBadge {status} /></div>{/if}
  {#if !rows.length}
    {#if !providers.length}
      <Callout>Configure access by hand below (SSH key, token), or
        <a href={pluginsHref}>switch on a Git provider plugin</a> to do it for you.</Callout>
    {:else}
      <Callout tone="bad">No host yet: add the hosts your repositories live on.</Callout>
    {/if}
  {:else if failing.length}
    <Callout tone="bad">Access fails for {failing.map((r) => r.host).join(', ')}: its fix is under the host.</Callout>
  {/if}

  <Panel label="Git hosts" flush>
    <ul class="list hosts">
      {#each rows as r (r.host)}
        {@const d = doctor[r.host]}
        {@const st = hs.hosts[r.host] ?? { state: 'busy' }}
        {@const isOpen = open === r.host}
        <li>
          <button class="hline" aria-expanded={isOpen} aria-controls="host-{r.host}" onclick={() => (open = isOpen ? null : r.host)}>
            <span class="ckst {st.state === 'busy' ? '' : st.state}" role="img"
              aria-label={st.state === 'ok' ? 'access works' : st.state === 'bad' ? 'access fails' : 'checking'}>{st.state === 'ok' ? '✓' : st.state === 'bad' ? '✕' : '…'}</span>
            <b class="mono hname">{r.host}</b>
            {#each r.protocols as p (p)}<span class="pill">{p.toUpperCase()}</span>{/each}
            <span class="hint hsrc">{source(r)}</span>
            <span class="chev" aria-hidden="true">{isOpen ? '▾' : '▸'}</span>
          </button>
          {#if st.failure}
            <div class="hfail">
              <div class="wrap-any"><b style="font-weight:500">{st.failure.label}</b>
                <p class="hint wrap-any">{st.failure.detail}</p>
                {#if st.failure.fix?.kind === 'command'}<div class="fix"><span>{st.failure.fix.text}</span></div>{/if}</div>
              {#if st.failure.fix?.kind === 'action'}
                {@const f = st.failure}
                <button class="btn primary sm" onclick={() => fix(r.host, f)}>{f.fix?.kind === 'action' ? f.fix.label : ''}</button>
              {/if}
            </div>
          {/if}

          {#if isOpen}
            <div class="hedit" id="host-{r.host}">
              {#if r.from}
                <p class="hint">The {pluginLabel(r.from)} plugin gives git its login for {r.host} over HTTPS while it is on.</p>
                <div class="row">
                  {#if providerOf(r)?.login}{@render loginButton(r)}{/if}
                  <span class="grow"></span>
                  <button class="btn ghost sm" title="Make this host your own row, to change how it is reached" onclick={() => (r.from = undefined)}>Customise</button>
                </div>
              {:else}
                <div class="grp">
                  <header><h3>How git connects</h3></header>
                  <div class="row" style="gap:18px">
                    {#each ['https', 'ssh'] as const as p (p)}
                      <label class="f chk"><input type="checkbox" checked={r.protocols.includes(p)} onchange={() => toggle(r, p)} />{p.toUpperCase()}</label>
                    {/each}
                  </div>
                  {#if r.protocols.includes('https')}
                    <div class="g3">
                      <label class="f">HTTPS token from
                        <select bind:value={r.credential}>
                          {#each credOptions(r) as [v, label] (v)}<option value={v}>{label}</option>{/each}
                        </select></label>
                      {#if r.credential === 'xherd'}
                        <label class="f">Token
                          <input type="password" autocomplete="off" bind:value={r.token}
                            placeholder={r.hasToken ? 'stored · type to replace' : 'paste a token'} />
                          {#if r.hasToken}<button class="btn ghost danger sm" style="align-self:flex-start" onclick={() => forget(r)}>Forget the stored token</button>{/if}</label>
                      {/if}
                    </div>
                    {#if r.credential === 'provider' && providerOf(r)?.login}{@render loginButton(r)}{/if}
                  {/if}
                  <details class="fold">
                    <summary>Advanced</summary>
                    <div class="grp">
                      {#if r.protocols.includes('https')}
                        <div class="g3">
                          <label class="f">Provider
                            <select bind:value={r.provider} onchange={() => bind(r)}>
                              <option value="">{claimedBy(r.host) ? `Automatic (${claimedBy(r.host)?.name})` : 'None'}</option>
                              {#each providers as p (p.name)}<option value={p.name}>{p.name}</option>{/each}
                            </select>
                            {#if providerOf(r)}<a class="hint" href={`#/settings?tab=plugins&plugin=${providerOf(r)?.name}`}>{providerOf(r)?.name} plugin options</a>{/if}</label>
                          <label class="f">Username <input bind:value={r.username} placeholder="automatic" /></label>
                        </div>
                        <label class="f">CA bundle (optional)
                          <input class="mono" bind:value={r.caFile} placeholder="/path/to/ca.pem, for a host with its own certificate authority" /></label>
                      {/if}
                      <label class="f">Rewrite remotes of this host
                        <select value={r.preferHttps ? 'https' : r.preferSsh ? 'ssh' : ''} onchange={(e) => rewrite(r, e.currentTarget.value)}>
                          <option value="">No: use remote URLs as they are</option>
                          <option value="https">SSH remotes over HTTPS</option>
                          <option value="ssh">HTTPS remotes over SSH</option>
                        </select></label>
                    </div>
                  </details>
                  <div><button class="btn ghost danger sm" onclick={() => { rows = rows.filter((x) => x !== r); open = null; }}>Remove {r.host}</button></div>
                </div>
              {/if}

              {#if login === r.host}
                <TermView path="/ws/setup/git-login" title={`Log in to ${r.host}`} height="360px" onclose={loginEnded}
                  hint="Follow the steps; the check runs again when it ends." />
              {/if}

              <details class="fold">
                <summary>Details</summary>
                <div class="grp">
                  <div class="row" style="flex-wrap:nowrap">
                    <input class="mono" aria-label="Repository URL to test" placeholder="repository URL to test (optional)"
                      value={d?.repo ?? ''} oninput={(e) => { doctor[r.host] ??= { repo: '', findings: null, running: false }; doctor[r.host].repo = e.currentTarget.value; }} />
                    <button class="btn" disabled={d?.running || dirty} title={dirty ? 'Save first' : ''} onclick={() => runDoctor(r.host)}>
                      {d?.running ? 'Checking…' : 'Check access'}</button>
                  </div>
                  {#if d?.findings}
                    <div class="card">
                      {#each d.findings as f, i (f.id + i)}
                        <div class="ck" class:first={i === 0} class:fail={!f.ok}>
                          <span class="ckst {f.ok ? 'ok' : 'bad'}" aria-label={f.ok ? 'passes' : 'fails'}>{f.ok ? '✓' : '✕'}</span>
                          <div class="wrap-any">
                            <b style="font-weight:500">{f.label}</b>
                            <p class="wrap-any" class:mono={f.ok} class:muted={f.ok}>{f.detail}</p>
                            {#if !f.ok && f.fix?.kind === 'command'}<div class="fix"><span>{f.fix.text}</span></div>{/if}
                          </div>
                          {#if !f.ok && f.fix?.kind === 'action'}
                            <button class="btn primary sm" onclick={() => fix(r.host, f)}>{f.fix.label}</button>
                          {:else}<span></span>{/if}
                        </div>
                      {/each}
                    </div>
                  {/if}
                </div>
              </details>
            </div>
          {/if}
        </li>
      {/each}
      <li>
        <div class="row" style="flex-wrap:nowrap">
          <input class="mono" list="git-host-presets" aria-label="Host to add" placeholder="Add a host: github.com, git.example.com…"
            bind:value={newHost} onkeydown={(e) => e.key === 'Enter' && add(newHost)} />
          <datalist id="git-host-presets">
            {#each PRESETS.filter((p) => !rows.some((r) => r.host === p)) as p (p)}<option value={p}></option>{/each}
          </datalist>
          <button class="btn" disabled={!newHost.trim()} onclick={() => add(newHost)}>+ Add host</button>
        </div>
      </li>
    </ul>
  </Panel>

  {#if bar}<SaveBar {dirty} {busy} onsave={save} ondiscard={() => view && fill(view)}
    saveLabel="Save git access" saved="Saved; applies right away" />{/if}
{/if}

<style>
  .hosts > li { gap: 10px; }
  .hline { display: flex; flex-wrap: wrap; align-items: center; gap: 8px; width: 100%; padding: 0; border: 0; background: none; color: inherit; font: inherit; text-align: left; cursor: pointer; min-width: 0; }
  .hname { overflow-wrap: anywhere; }
  .hsrc { flex: 1; min-width: 0; }
  .chev { color: var(--ink-3); margin-left: auto; }
  .hfail { display: grid; grid-template-columns: minmax(0, 1fr) auto; gap: 12px; align-items: start; padding: 10px 12px; border-radius: var(--r-card); background: var(--halt-wash); }
  .hedit { display: flex; flex-direction: column; gap: 14px; padding-top: 6px; }
  .fold summary { cursor: pointer; font-weight: 500; }
  .fold[open] > summary { margin-bottom: 12px; }
  @media (max-width: 560px) { .hfail { grid-template-columns: minmax(0, 1fr); } .hfail > .btn { justify-self: start; } }
</style>
