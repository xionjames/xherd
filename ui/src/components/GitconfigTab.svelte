<script lang="ts">
  // Settings → Git access → Your gitconfig: what xherd can take from the user's
  // gitconfig (read from the machine, the container's mount, or pasted text) as
  // a checklist. Import selected fills the Identity and Hosts forms, unsaved
  // (R12); nothing is written here and the gitconfig is never edited.
  import { get, post } from '../lib/api';
  import { showError } from '../lib/errors.svelte';
  import { IDENTITY, hostKey, ruleKey } from '../lib/gitAccess';
  import Panel from './Panel.svelte';
  import Callout from './Callout.svelte';
  import type { GitHostsView, GitImport } from '../lib/types';

  let { onimport }: { onimport: (imp: GitImport, ticked: Set<string>) => void } = $props();

  let imp = $state<GitImport | null>(null);
  let managed = $state('');
  let ticked = $state<Set<string>>(new Set());
  let paste = $state('');
  let busy = $state(false);
  let copied = $state(false);
  let done = $state(false);

  const SOURCE: Record<GitImport['source'], string> = {
    global: 'your global gitconfig', mounted: 'the gitconfig mounted into the container',
    pasted: 'the pasted text', none: 'nothing',
  };
  const items = $derived(imp ? [
    ...(imp.identity ? [{ key: IDENTITY, label: 'Default identity', detail: `${imp.identity.name} <${imp.identity.email}>` }] : []),
    ...imp.rules.map((r) => ({ key: ruleKey(r.scope), label: `Identity for ${r.scope}`, detail: `${r.name} <${r.email}>` })),
    ...imp.hosts.map((h) => ({ key: hostKey(h.host), label: `Host ${h.host}`, detail: `${h.protocols.join(' + ').toUpperCase()} · ${h.credential === 'xherd' ? 'token kept by xherd' : h.credential === 'provider' ? 'provider login' : 'your own git config'}` })),
  ] : []);
  const include = $derived(managed ? `[include] path = ${managed}` : '');

  function show(v: GitImport) {
    imp = v;
    done = false;
    ticked = new Set([
      ...(v.identity ? [IDENTITY] : []),
      ...v.rules.map((r) => ruleKey(r.scope)),
      ...v.hosts.map((h) => hostKey(h.host)),
    ]);
  }
  async function load(text?: string) {
    busy = true;
    try { show(await post<GitImport>('/git/import', text === undefined ? undefined : { text })); }
    catch (e) { showError('Could not read the gitconfig', e); }
    finally { busy = false; }
  }
  $effect(() => {
    load();
    get<GitHostsView>('/git/hosts').then((v) => { managed = !v.sandbox && v.gitconfig ? v.gitconfig : ''; }).catch(() => {});
  });

  function toggle(key: string) {
    const next = new Set(ticked);
    if (next.has(key)) next.delete(key); else next.add(key);
    ticked = next;
  }
  function apply() {
    if (!imp) return;
    onimport(imp, ticked);
    done = true;
  }
  async function copy() {
    try { await navigator.clipboard.writeText(include); copied = true; setTimeout(() => (copied = false), 2000); }
    catch { /* the line is selectable as shown */ }
  }
</script>

<Panel title="Import" hint="Fills the Identity and Hosts forms from your gitconfig. Nothing is saved until you save there, and xherd never edits your gitconfig. Signing settings are not imported.">
  <div class="cb">
    {#if !imp}
      <p class="hint">Reading the gitconfig…</p>
    {:else}
      <p>Read from {SOURCE[imp.source]}.</p>
      {#if items.length}
        <ul class="imp" aria-label="What can be imported">
          {#each items as it (it.key)}
            <li><label class="f chk"><input type="checkbox" checked={ticked.has(it.key)} onchange={() => toggle(it.key)} />
              <span><b>{it.label}</b> <span class="mono">{it.detail}</span></span></label></li>
          {/each}
        </ul>
        <div class="row">
          <button class="btn primary" disabled={!ticked.size} onclick={apply}>Import selected</button>
          {#if done}<span class="hint" role="status">Filled in Identity and Hosts, unsaved: review and save them there.</span>{/if}
        </div>
      {:else if imp.source === 'none'}
        <p class="hint">No gitconfig to read. Paste its text below.</p>
      {:else}
        <p class="hint">Nothing to import: no identity or host settings found.</p>
      {/if}
      {#if imp.skipped.length}
        <div>
          <b>Not imported</b>
          <ul class="skip">
            {#each imp.skipped as s (s.item)}<li><span class="mono">{s.item}</span> <span class="hint">{s.reason}</span></li>{/each}
          </ul>
        </div>
      {/if}
    {/if}
  </div>
</Panel>

<Panel title="Paste a gitconfig" hint="Paste the text of a gitconfig to read it instead (includes are not followed). In the container, mount your gitconfig read-only or paste it here.">
  <div class="cb">
    <textarea class="mono" rows="8" aria-label="gitconfig text" bind:value={paste} placeholder="[user]&#10;  name = Your Name&#10;  email = you@example.com" spellcheck="false"></textarea>
    <div><button class="btn" disabled={busy || !paste.trim()} onclick={() => load(paste)}>Read pasted text</button>
      {#if imp?.source === 'pasted'}<button class="btn ghost" onclick={() => { paste = ''; load(); }}>Back to the default source</button>{/if}</div>
  </div>
</Panel>

{#if include}
  <Panel title="Use xherd's settings in your git">
    <div class="cb">
      {#if imp?.includesManaged}
        <Callout tone="ok">Your <span class="mono">~/.gitconfig</span> includes <span class="mono">{managed}</span>, so the identity and hosts saved here apply to your own git too.</Callout>
      {:else}
        <p>xherd runs natively, so what you save goes to <span class="mono">{managed}</span>. To use it in your own git, add this to <span class="mono">~/.gitconfig</span>:</p>
        <div class="row">
          <span class="mono grow" style="user-select:all">{include}</span>
          <button class="btn sm" onclick={copy}>{copied ? 'Copied' : 'Copy'}</button>
        </div>
        <p class="hint">Hosts shown as coming from a Git provider plugin are not written there, so your own git setup for them stays as it is.</p>
      {/if}
    </div>
  </Panel>
{/if}

<style>
  .imp, .skip { list-style: none; margin: 0; padding: 0; display: grid; gap: 8px; }
  .skip { margin-top: 6px; }
</style>
