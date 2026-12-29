<script lang="ts">
  // Settings: General, Gates & autonomy, Git access and Plugins. Saved to
  // config.json; most apply at once.
  import { app, reload } from '../lib/store.svelte';
  import { put, restartDaemon, sessionInfo, signOut } from '../lib/api';
  import { startId, waitForRestart } from '../lib/restart';
  import { route, href, go } from '../lib/router.svelte';
  import { setup, loadConfig } from '../lib/setup.svelte';
  import { showError } from '../lib/errors.svelte';
  import GitIdentity from '../components/GitIdentity.svelte';
  import GitHosts from '../components/GitHosts.svelte';
  import GitconfigTab from '../components/GitconfigTab.svelte';
  import Backups from '../components/Backups.svelte';
  import Storage from '../components/Storage.svelte';
  import Devices from '../components/Devices.svelte';
  import Profiles from '../components/Profiles.svelte';
  import ProvidersSettings from '../components/ProvidersSettings.svelte';
  import OpenIn from '../components/OpenIn.svelte';
  import PluginList from '../components/PluginList.svelte';
  import PageHead from '../components/PageHead.svelte';
  import Panel from '../components/Panel.svelte';
  import AppearanceSettings from '../components/AppearanceSettings.svelte';
  import Tabs from '../components/Tabs.svelte';
  import SaveBar from '../components/SaveBar.svelte';
  import Callout from '../components/Callout.svelte';
  import type { ConfigView, GitImport } from '../lib/types';
  import { SUBS, badge, subOf, type Status } from '../lib/gitAccess';
  import { MODE_HINT, modes, type PermissionMode } from '../lib/modes';
  import { runtimes, runtimeLabel } from '../lib/runtimes';

  const TABS = ['general', 'remote', 'gates', 'notifications', 'openin', 'git', 'providers', 'profiles', 'backups', 'storage', 'plugins', 'about'];
  const tab = $derived(TABS.find((t) => t === route.query.get('tab')) ?? 'general');
  // Git access: the three sub-tabs stay mounted (hidden when inactive) so an import
  // fills both forms and each tab's badge knows its state before it is opened.
  const sub = $derived(subOf(route.query));
  let identity = $state<ReturnType<typeof GitIdentity>>();
  let hosts = $state<ReturnType<typeof GitHosts>>();
  let identityStatus = $state<Status>({ state: 'busy', label: 'Loading the identity…' });
  let hostsStatus = $state<Status>({ state: 'busy', label: 'Loading git access…' });
  const subItems = $derived(SUBS.map((s) => ({
    id: s.id, label: s.label, href: href('/settings', { tab: 'git', sub: s.id }),
    badge: s.id === 'identity' ? badge(identityStatus) : s.id === 'hosts' ? badge(hostsStatus) : undefined,
  })));
  function importInto(imp: GitImport, ticked: Set<string>) {
    identity?.applyImport(imp, ticked);
    hosts?.applyImport(imp, ticked);
  }
  const broken = $derived(app.state?.brokenPlugins ?? []);

  type Form = Record<string, string | boolean>;
  const FIELDS = ['maxConcurrentJobs', 'pauseTimeoutSec', 'workspace', 'eventRetentionDays', 'idleAlertMinutes', 'gateParkMinutes', 'freshSessions', 'autonomy', 'permissionMode', 'defaultRuntime', 'limitFallback', 'limitRetryMinutes', 'maxAutoApprovalsInRow', 'ntfyServer', 'ntfyTopic', 'mutedNotifications', 'desktopNotifications', 'suggestAgents', 'uploadMaxBytes', 'uploadMaxJobBytes', 'uploadMaxFiles', 'pluginCatalogs', 'trustedHosts'];
  // Upload sizes are shown in MiB and stored in bytes (R3a).
  const MIB = ['uploadMaxBytes', 'uploadMaxJobBytes'];
  // GitHub is always a catalogue source: the form lists only the other ones, and save puts `github` first again.
  const shown = (c: Record<string, unknown>, k: string): string | boolean =>
    k === 'pluginCatalogs' ? ((c[k] as string[] | undefined) ?? []).filter((s) => s !== 'github').join('\n')
    : k === 'limitFallback' ? Object.entries((c[k] ?? {}) as Record<string, boolean>).filter(([, on]) => on).map(([r]) => r).sort().join(',')
    : typeof c[k] === 'boolean' ? (c[k] as boolean) : Array.isArray(c[k]) ? (c[k] as string[]).join('\n') : MIB.includes(k) && c[k] != null ? String(Number(c[k]) / 1048576) : String(c[k] ?? '');
  let form = $state<Form>({});
  const KINDS: [string, string][] = [['gate', 'A gate needs your approval'], ['waiting', 'A chat permission request or question waits'], ['blocked', 'A job is blocked'], ['idle', 'A job went idle'], ['delivery', 'A message was not acknowledged'], ['error', 'An agent failed'], ['recovery', 'An agent was recovered'], ['budget', 'Token budget'], ['limit', 'A limit was reached'], ['pr', 'Pull request news'], ['pr-comments', 'New PR comments'], ['todo', 'A TODO came due'], ['suggestion', 'Save a job\'s setup as an agent'], ['outside-commit', 'A commit was made outside xherd']];
  const muted = $derived(new Set(String(form.mutedNotifications ?? '').split(',').filter(Boolean)));
  function toggleKind(k: string, on: boolean) {
    const next = new Set(muted);
    if (on) next.delete(k); else next.add(k);
    form.mutedNotifications = [...next].sort().join(',');
  }
  const fallbackOn = $derived(new Set(String(form.limitFallback ?? '').split(',').filter(Boolean)));
  function toggleFallback(r: string, on: boolean) {
    const next = new Set(fallbackOn);
    if (on) next.add(r); else next.delete(r);
    form.limitFallback = [...next].sort().join(',');
  }
  let saving = $state(false);
  let ready = $state(false);

  function fill(v: ConfigView) {
    const c = v.config;
    form = Object.fromEntries(FIELDS.map((k) => [k, shown(c, k)]));
    ready = true;
  }
  $effect(() => { if (setup.config && app.state && !ready) fill(setup.config); });
  $effect(() => { if (!setup.config) loadConfig().catch((e) => showError('Could not load settings', e)); });

  const saved = $derived.by(() => {
    if (!setup.config) return {} as Form;
    const c = setup.config.config;
    return Object.fromEntries(FIELDS.map((k) => [k, shown(c, k)])) as Form;
  });
  const changed = $derived(FIELDS.filter((k) => form[k] !== undefined && form[k] !== saved[k]));
  const dirty = $derived(changed.length);

  async function save() {
    saving = true;
    const body: Record<string, unknown> = {};
    for (const k of changed) body[k] = typeof form[k] === 'boolean' ? form[k] : k === 'mutedNotifications' ? String(form[k]).split(',').filter(Boolean) : k === 'pluginCatalogs' ? ['github', ...String(form[k]).split('\n').map((l) => l.trim()).filter((l) => l && l !== 'github')] : k === 'limitFallback' ? Object.fromEntries(String(form[k]).split(',').filter(Boolean).map((r) => [r, true])) : k === 'trustedHosts' ? String(form[k]).split('\n').map((l) => l.trim()).filter(Boolean) : k === 'workspace' || k === 'autonomy' || k === 'permissionMode' || k === 'defaultRuntime' || k === 'ntfyServer' || k === 'ntfyTopic' ? form[k] : MIB.includes(k) ? Math.round(Number(form[k]) * 1048576) : Number(form[k]);
    try {
      setup.config = await put<ConfigView>('/config', body);
      fill(setup.config);
      // The daemon does not announce config changes, and New job and Welcome read the state.
      await reload();
    } catch (e) {
      showError('Could not save settings', e);
    } finally {
      saving = false;
    }
  }
  // Sign out (R5): shown only when this browser is signed in with a session cookie (through a proxy).
  let hasSession = $state(false);
  $effect(() => { sessionInfo().then((s) => { hasSession = s.session; }).catch(() => {}); });
  async function leave() {
    try {
      await signOut();
      location.reload();
    } catch (e) {
      showError('Could not sign out', e);
    }
  }
  // Restart the daemon in place (R7a): ask, wait until /api/v1/healthz stops answering and
  // answers again (at most 60 s), then reload what the page shows. Agent sessions keep running.
  let restarting = $state(false);
  async function restart() {
    restarting = true;
    try {
      const before = await startId();
      await restartDaemon();
      await waitForRestart(before);
      await reload();
      await loadConfig();
    } catch (e) {
      showError('Could not restart xherd', e);
    } finally {
      restarting = false;
    }
  }
  const TAB_LABEL: Record<string, string> = { general: 'General', remote: 'Remote access', gates: 'Gates & autonomy', notifications: 'Notifications', openin: 'Open in', git: 'Git access', providers: 'Model providers', profiles: 'Repo profiles', backups: 'Backups', storage: 'Storage', plugins: 'Plugins', about: 'About' };
  const tabItems = $derived(TABS.map((t) => ({
    id: t, label: TAB_LABEL[t], href: href('/settings', t === 'general' ? {} : { tab: t }),
    badge: t === 'plugins' && broken.length ? { n: `${broken.length} error${broken.length > 1 ? 's' : ''}`, tone: 'h' as const } : undefined,
  })));
</script>

<PageHead title="Settings" sub="How many jobs run at once, how long xherd waits for you, git access, and the plugins it uses." />

<div class="aview">
<Tabs label="Settings" items={tabItems} current={tab} vertical />
<div class="stack">
  {#if setup.config?.restartNeeded}
    <Callout tone="info">
      <div class="row">
        <span class="grow">{#if restarting}Restarting…{:else}Saved settings or plugin changes differ from the running daemon. <b>Restart xherd</b> to apply them; running agents keep going.{/if}</span>
        <button class="btn sm" disabled={restarting} onclick={restart}>{restarting ? 'Restarting…' : 'Restart xherd'}</button>
      </div>
    </Callout>
  {/if}
  {#if tab === 'git'}
    <Tabs label="Git access" items={subItems} current={sub} />
    <div class="gsub" hidden={sub !== 'identity'}><GitIdentity bind:this={identity} bind:status={identityStatus} heading={false} /></div>
    <div class="gsub" hidden={sub !== 'hosts'}><GitHosts bind:this={hosts} bind:status={hostsStatus} heading={false} /></div>
    <div class="gsub" hidden={sub !== 'gitconfig'}><GitconfigTab onimport={importInto} /></div>
  {:else if tab === 'openin'}
    <OpenIn />
  {:else if tab === 'providers'}
    <ProvidersSettings />
  {:else if tab === 'profiles'}
    <Profiles />
  {:else if tab === 'backups'}
    <Backups />
  {:else if tab === 'storage'}
    <Storage />
  {:else if tab === 'about'}
    <Panel title="About xherd">
      <dl class="kv">
        <dt>Version</dt><dd class="mono">{app.state?.buildVersion}</dd>
        <dt>Runs</dt><dd>{#if app.state?.sandbox}In the Docker container{:else}Natively on {app.state?.platform}{/if}</dd>
        <dt>License</dt><dd>GPL-3.0-or-later</dd>
      </dl>
      <p class="hint">A release shows its tag (<span class="mono">0.2.0</span>); a development build shows the last tag, the commits since it and the commit hash (<span class="mono">0.2.0+3.abc1234</span>), with <span class="mono">dirty</span> for uncommitted changes.</p>
    </Panel>
  {:else if !setup.config || !ready}
    <p class="empty">Loading…</p>
  {:else if tab === 'general'}
    <div class="secs">
      <Panel title="Appearance" hint="Theme and what a job opens on.">
        <AppearanceSettings />
      </Panel>
      <Panel title="Jobs" hint="How many run at once.">
        <label class="f">Max jobs running at once
          <span class="unit"><input type="number" min="1" max="64" bind:value={form.maxConcurrentJobs} /><span>jobs</span></span>
          <span class="hint">More wait in Queued.</span></label>
        <label class="f">Pause timeout
          <span class="unit"><input type="number" min="5" max="3600" bind:value={form.pauseTimeoutSec} /><span>sec</span></span>
          <span class="hint">How long a pause waits for the agent to stop.</span></label>
      </Panel>
      <Panel title="Files and history" hint="Where work lives and how long events are kept.">
        <label class="f">Workspace folder
          <input class="mono" bind:value={form.workspace} placeholder="$XHERD_WORKSPACE, else ~/xherd" />
          <span class="hint">Holds <span class="mono">worktrees/&lt;repo&gt;/&lt;agent&gt;</span>. Absolute path; empty for the default.</span></label>
        <label class="f">Keep events
          <span class="unit"><input type="number" min="1" bind:value={form.eventRetentionDays} /><span>days</span></span></label>
      </Panel>
      <Panel title="Uploads" hint="Files dropped or pasted into an agent's terminal.">
        <label class="f">Max file size
          <span class="unit"><input type="number" min="1" max="30" step="any" bind:value={form.uploadMaxBytes} /><span>MiB</span></span>
          <span class="hint">At most 30 MiB, and not above the per-job limit.</span></label>
        <label class="f">Max per job
          <span class="unit"><input type="number" min="1" step="any" bind:value={form.uploadMaxJobBytes} /><span>MiB</span></span>
          <span class="hint">Total size of a job's uploads.</span></label>
        <label class="f">Max files per job
          <span class="unit"><input type="number" min="1" bind:value={form.uploadMaxFiles} /><span>files</span></span></label>
      </Panel>
    </div>
  {:else if tab === 'remote'}
    <div class="secs">
      <Panel title="Remote access" hint="Reaching xherd through a local HTTPS proxy such as tailscale serve or Caddy.">
        <label class="f">Trusted hosts
          <textarea class="mono" rows="3" bind:value={form.trustedHosts} placeholder="box.tail1234.ts.net"></textarea>
          <span class="hint">One host name per line, as the browser shows it (<span class="mono">xherd.example:8443</span> with a port). Requests through the proxy then sign in with the user token. A removed host loses its sessions. Applies at once.</span></label>
        {#if hasSession}
          <div class="row"><button class="btn sm" onclick={leave}>Sign out</button><span class="hint">This browser is signed in through the proxy.</span></div>
        {/if}
      </Panel>
      <Devices hosts={String(saved.trustedHosts ?? '').split('\n').filter(Boolean)} />
    </div>
  {:else if tab === 'gates'}
    <div class="secs">
      <Panel title="Waiting at a gate" hint="What happens while an agent sits at a gate.">
        <label class="f">Idle alert after
          <span class="unit"><input type="number" min="0" bind:value={form.idleAlertMinutes} /><span>min</span></span>
          <span class="hint">0 turns it off.</span></label>
        <label class="f">Park at a gate after
          <span class="unit"><input type="number" min="0" bind:value={form.gateParkMinutes} /><span>min</span></span>
          <span class="hint">Frees the slot; stays in Needs you. 0 never parks.</span></label>
        {#each [['freshSessions', 'Fresh session after each approved gate', 'The next step starts a new session that reloads everything from .xherd/.'], ['suggestAgents', 'Suggest saving a job\'s setup as an agent', 'When a job without an agent is done, or you start the same setup a third time. Never blocks anything; Save as agent is always in the job\'s menu.']] as [k, title, hint] (k)}
          <div class="tog">
            <button class="sw" class:on={form[k] === true} role="switch" aria-checked={form[k] === true} aria-label={title}
              onclick={() => (form[k] = !form[k])}></button>
            <div><b style="font-weight:500">{title}</b><div class="hint">{hint}</div></div>
          </div>
        {/each}
      </Panel>
      <Panel title="Autonomy" hint="What xherd may approve without you.">
        <label class="f">Autonomy of new agents
          <select bind:value={form.autonomy}><option value="ask">ask</option><option value="important">important</option></select>
          <span class="hint">important: xherd approves tasks, review and commit gates when no tripwire holds them. Spec, design and ship always wait. Each agent can change it.</span></label>
        <label class="f">Stop auto-approving after
          <span class="unit"><input type="number" min="0" bind:value={form.maxAutoApprovalsInRow} /><span>in a row</span></span>
          <span class="hint">The next gate waits for you. 0 = no limit.</span></label>
      </Panel>
      <Panel title="Agent runtime" hint="The runtime and tool permissions new agents start with.">
        <label class="f">Runtime of new agents
          <select bind:value={form.defaultRuntime}>{#each runtimes(app.state?.plugins) as r (r.name)}<option value={r.name}>{runtimeLabel(r)}</option>{/each}</select>
          <span class="hint">Also runs TODO condition checks. A repo profile or the New agent form can choose another; an agent keeps the runtime it was created with. Switch runtimes on or off in Plugins.</span></label>
        <label class="f">Tool permissions of new agents
          <select bind:value={form.permissionMode}>{#each modes(!!app.state?.sandbox) as m (m)}<option value={m}>{m}</option>{/each}</select>
          <span class="hint">{MODE_HINT[(form.permissionMode as PermissionMode) ?? 'edits']} A repo profile or the New agent form can choose another; each agent can change it.</span></label>
      </Panel>
      <Panel title="Usage limit" hint="What happens when a runtime reports that its usage limit is reached.">
        {#each runtimes(app.state?.plugins) as r (r.name)}
          <label class="f chk"><input type="checkbox" checked={fallbackOn.has(r.name)} onchange={(e) => toggleFallback(r.name, e.currentTarget.checked)} />
            Move {runtimeLabel(r)} jobs to the agent's fallback runtime</label>
        {/each}
        <span class="hint">Off: the job pauses and tries again later. A job moves once, and only when its agent names a fallback runtime that is switched on. A job with a model provider or on ACP always pauses.</span>
        <label class="f">Minutes to wait when no reset time is shown
          <span class="unit"><input type="number" min="1" max="1440" bind:value={form.limitRetryMinutes} /><span>min</span></span></label>
      </Panel>
    </div>
  {:else if tab === 'notifications'}
    <div class="secs">
      <Panel title="In this browser" hint="The bell in the top bar lists what happened while xherd was open.">
        <p class="muted">Turn browser notifications on from the bell; the browser asks for permission then. Each agent has one per kind (gate, blocked, idle…); a new one replaces the previous.</p>
      </Panel>
      <Panel title="Which ones" hint="Untick a kind to stop receiving it anywhere (bell, browser, ntfy, desktop).">
        <div class="vlist">
          {#each KINDS as [k, label] (k)}
            <label class="f chk"><input type="checkbox" checked={!muted.has(k)} onchange={(e) => toggleKind(k, e.currentTarget.checked)} /> {label}</label>
          {/each}
        </div>
      </Panel>
      <Panel title="Desktop" hint="System notifications from the daemon itself, also when no browser tab is open.">
        {#if app.state?.sandbox}
          <p class="muted">Not available in Docker: the daemon runs inside the container and cannot reach your desktop. Use the browser notifications (from the bell) or ntfy.</p>
        {:else}
          <label class="f chk"><input type="checkbox" checked={form.desktopNotifications === true} onchange={(e) => (form.desktopNotifications = e.currentTarget.checked)} /> Show system notifications</label>
          <span class="hint">Uses <code>osascript</code> (macOS) or <code>notify-send</code> (Linux) on the machine running the daemon.</span>
        {/if}
      </Panel>
      <Panel title="ntfy" hint="Also send them to your phone through an ntfy topic.">
        <label class="f">Server
          <input class="mono" bind:value={form.ntfyServer} placeholder="https://ntfy.example.com" />
          <span class="hint">Off until server and topic are both set. Messages carry agent names and reasons (never PR comments or documents) and go to this server, in plain text: use your own, or treat the topic as a password.</span></label>
        <label class="f">Topic
          <input class="mono" bind:value={form.ntfyTopic} placeholder="xherd-your-secret-name" />
          <span class="hint">Letters, digits, - and _.</span></label>
      </Panel>
    </div>
  {:else if tab === 'plugins'}
    {@const extra = String(form.pluginCatalogs ?? '').split('\n').filter((l) => l.trim()).length}
    <Panel>
      <details class="sources" open={saved.pluginCatalogs !== ''}>
        <summary class="muted">Available lists plugins from GitHub (repositories with the <code>xherd-plugin</code> topic){#if extra} and {extra} other source{extra === 1 ? '' : 's'}{/if}</summary>
        <label class="f">Other sources
          <textarea class="mono" rows="3" bind:value={form.pluginCatalogs} placeholder="https://example.com/xherd-plugins.json"></textarea>
          <span class="hint">One https:// link to an index file per line. Anonymous requests only.</span></label>
      </details>
    </Panel>
    <PluginList selected={route.query.get('plugin')} onselect={(n) => go('/settings', n ? { tab: 'plugins', plugin: n } : { tab: 'plugins' })} />
  {/if}
  {#if setup.config && ready && ['general', 'remote', 'gates', 'notifications', 'plugins'].includes(tab)}
    <SaveBar {dirty} busy={saving} onsave={save} ondiscard={() => setup.config && fill(setup.config)} />
  {/if}
</div>
</div>

<style>
  .gsub { display: flex; flex-direction: column; gap: 16px; }
  .gsub[hidden] { display: none; }
  .sources summary { cursor: pointer; }
  .sources[open] summary { margin-bottom: 12px; }
</style>
