<script lang="ts">
  // Settings → Model providers (R10): connections to a model provider, added from a preset
  // (an installed provider plugin). Secrets are write-only: a stored one shows as "stored".
  import { providers, providerPresets, providerCreate, providerUpdate, providerDelete, providerTest, providerModels, ApiError } from '../lib/api';
  import { showError } from '../lib/errors.svelte';
  import { experimentalMark } from '../lib/runtimes';
  import { app } from '../lib/store.svelte';
  import type { ProviderConnection, ProviderPreset, ProviderStatus } from '../lib/types';
  import Panel from './Panel.svelte';
  import Callout from './Callout.svelte';

  let list = $state<ProviderConnection[]>([]);
  let presets = $state<ProviderPreset[]>([]);
  let loaded = $state(false);
  // The form: `editing` is an existing connection's name, null while adding.
  let open = $state(false);
  let editing = $state<string | null>(null);
  let presetName = $state('');
  let name = $state('');
  let values = $state<Record<string, string>>({});
  let secrets = $state<Record<string, string>>({});
  let stored = $state<Record<string, boolean>>({});
  let busy = $state(false);
  let refusal = $state<{ name: string; message: string } | null>(null);

  const preset = $derived(presets.find((p) => p.name === presetName));
  const STATUS: Record<ProviderStatus, string> = {
    ok: 'Complete', 'missing-values': 'Missing a required value', 'provider-unavailable': 'Provider plugin missing or off',
  };

  // The last test of each connection, kept only while the page is open. `run` tells a late
  // answer that the connection was changed or tested again since.
  let tests = $state<Record<string, { run: number; busy: boolean; ok: boolean; text: string }>>({});
  let runs = 0;

  async function test(connection: string) {
    const run = ++runs;
    tests[connection] = { run, busy: true, ok: true, text: 'Testing…' };
    let ok = false;
    let text: string;
    try {
      const result = await providerTest(connection);
      ok = result.status === 'ok' || result.status === 'unsupported';
      text = result.message;
      if (ok) {
        const list = await providerModels(connection);
        if (list.status === 'ok') text += `, ${list.models.length} ${list.models.length === 1 ? 'model' : 'models'} found`;
        else if (list.status !== 'unsupported') text += `. Models: ${list.message}`;
      }
    } catch (e) {
      ok = false;
      text = e instanceof Error ? e.message : String(e);
    }
    if (tests[connection]?.run === run) tests[connection] = { run, busy: false, ok, text };
  }

  async function load() {
    try {
      [list, presets] = await Promise.all([providers(), providerPresets()]);
      loaded = true;
    } catch (e) {
      showError('Could not load model providers', e);
    }
  }
  function startAdd(p: ProviderPreset) {
    editing = null;
    presetName = p.name;
    name = p.name;
    values = Object.fromEntries(p.fields.filter((f) => !f.secret).map((f) => [f.id, f.default ?? '']));
    secrets = {};
    stored = {};
    open = true;
  }
  function startEdit(c: ProviderConnection) {
    const p = presets.find((x) => x.name === c.provider);
    editing = c.name;
    presetName = c.provider;
    name = c.name;
    values = { ...c.values };
    secrets = {};
    stored = Object.fromEntries(Object.entries(c.secrets).map(([k, v]) => [k, v.set]));
    open = !!p;
  }
  function close() { open = false; editing = null; secrets = {}; }
  async function save() {
    if (!preset) return;
    busy = true;
    // Only a typed secret is sent: leaving the box empty keeps the stored one.
    const typed = Object.fromEntries(Object.entries(secrets).filter(([, v]) => v !== ''));
    try {
      if (editing) await providerUpdate(editing, preset.name, values, typed);
      else await providerCreate(name.trim(), preset.name, values, typed);
      delete tests[editing ?? name.trim()];
      close();
      await load();
    } catch (e) {
      showError(editing ? 'Could not save the connection' : 'Could not add the connection', e);
    } finally {
      busy = false;
    }
  }
  async function forget(field: string) {
    if (!editing || !preset) return;
    try {
      await providerUpdate(editing, preset.name, values, { [field]: '' });
      stored[field] = false;
      delete tests[editing];
      await load();
    } catch (e) {
      showError('Could not forget the stored value', e);
    }
  }
  async function remove(c: ProviderConnection) {
    refusal = null;
    try {
      await providerDelete(c.name);
      delete tests[c.name];
      if (editing === c.name) close();
      await load();
    } catch (e) {
      if (e instanceof ApiError && e.code === 'provider_in_use') refusal = { name: c.name, message: e.message };
      else showError('Could not delete the connection', e);
    }
  }
  $effect(() => { load(); });
</script>

<Panel title="Model providers" hint="A connection gives an agent's runtime another model endpoint and key. An agent picks one in its form; without one the runtime uses its own login. Keys are kept in secrets.json and never shown again." flush>
  {#if loaded && !list.length}<p class="empty cb">No connections yet. Add one from a provider below.</p>{/if}
  {#if list.length}
    <ul class="list">
      {#each list as c (c.name)}
        <li><div class="row">
          <span class="grow wrap-any"><b style="font-weight:500">{c.name}</b> <span class="hint">{c.provider}{experimentalMark(app.state?.plugins, c.provider)}</span></span>
          <span class="hint" class:warn={c.status !== 'ok'}>{c.status === 'ok' ? '✓ ' : '! '}{STATUS[c.status]}</span>
          <button class="btn sm" disabled={tests[c.name]?.busy} onclick={() => test(c.name)} aria-label={`Test connection ${c.name}`}>Test connection</button>
          <button class="btn sm" onclick={() => startEdit(c)} aria-label={`Edit ${c.name}`}>Edit</button>
          <button class="btn sm" onclick={() => remove(c)} aria-label={`Delete ${c.name}`}>Delete</button>
        </div>
        {#if c.usedBy.length}<p class="hint">Used by {c.usedBy.join(', ')}.</p>{/if}
        <p class="hint wrap-any" role="status" class:warn={tests[c.name]?.ok === false}>{#if tests[c.name]}{tests[c.name].busy ? '' : tests[c.name].ok ? '✓ ' : '! '}{tests[c.name].text}{/if}</p></li>
      {/each}
    </ul>
  {/if}
  {#if refusal}
    <div class="cb tight">
      <Callout tone="info">{refusal.message}. Change those to another connection first, then delete {refusal.name}.</Callout>
    </div>
  {/if}
  <div class="cb tight">
    <div class="row">
      <span class="hint">Add from</span>
      {#each presets as p (p.name)}
        <button class="btn sm" title={p.description} onclick={() => startAdd(p)}>{p.label || p.name}{p.experimental ? ' (experimental)' : ''}</button>
      {/each}
      {#if loaded && !presets.length}<span class="hint">No provider plugin is installed.</span>{/if}
    </div>
  </div>
  {#if open && preset}
    <div class="cb tight">
      <h3>{editing ? `Edit ${editing}` : `New ${preset.label || preset.name} connection`}{#if preset.experimental} <span class="hint">experimental</span>{/if}</h3>
      {#if preset.description}<p class="hint">{preset.description}</p>{/if}
      <label class="f">Name
        <input bind:value={name} disabled={!!editing} autocomplete="off" spellcheck="false" />
        <span class="hint">Letters, digits, <span class="mono">.</span> <span class="mono">_</span> <span class="mono">-</span>. Agents refer to it by this name.</span></label>
      {#each preset.fields as f (f.id)}
        {#if f.secret}
          <label class="f">{f.label || f.id}{#if f.required} *{/if}
            <input type="password" autocomplete="off" bind:value={secrets[f.id]}
              placeholder={stored[f.id] ? 'stored · type to replace' : 'not set'} />
            {#if stored[f.id]}<button class="btn ghost danger sm" style="align-self:flex-start" onclick={(e) => { e.preventDefault(); forget(f.id); }}>Forget the stored value</button>{/if}</label>
        {:else}
          <label class="f">{f.label || f.id}{#if f.required} *{/if}
            <input bind:value={values[f.id]} autocomplete="off" spellcheck="false" placeholder={f.default ?? ''} /></label>
        {/if}
      {/each}
      {#each Object.entries(preset.runtimes) as [rt, r] (rt)}
        {#if r.notes}<p class="hint"><b>{rt}:</b> {r.notes}</p>{/if}
      {/each}
      <div class="row">
        <button class="btn ghost" disabled={busy} onclick={close}>Cancel</button>
        <button class="btn primary" disabled={busy || (!editing && !name.trim())} onclick={save}>{busy ? 'Saving…' : editing ? 'Save' : 'Add connection'}</button>
      </div>
    </div>
  {/if}
</Panel>
