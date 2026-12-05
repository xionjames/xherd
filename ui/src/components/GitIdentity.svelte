<script lang="ts">
  // Who agents commit as (written to the managed gitconfig; per-owner rules
  // become includeIf blocks). Separate from the git hosts: git refuses to
  // commit without it, whatever the remote. Used by Settings and Welcome.
  import { get, post, put } from '../lib/api';
  import { showError } from '../lib/errors.svelte';
  import { boundProvider } from '../lib/gitProviders';
  import { IDENTITY, identityStatus, mergeIdentity, type Status } from '../lib/gitAccess';
  import Panel from './Panel.svelte';
  import SaveBar from './SaveBar.svelte';
  import Callout from './Callout.svelte';
  import StatusBadge from './StatusBadge.svelte';
  import GitconfigNote from './GitconfigNote.svelte';
  import type { ConfigView, GitAccount, GitHostsView, GitImport } from '../lib/types';

  // `bar` off in Welcome, whose single button saves through `save()`; `unsaved`,
  // `ready` (an identity agents can commit with) and `status` (R1, R2) are read
  // back by the page.
  let { heading = true, bar = true, unsaved = $bindable(false), ready = $bindable(false),
    status = $bindable({ state: 'busy', label: 'Loading the identity…' } as Status) }: {
    heading?: boolean; bar?: boolean; unsaved?: boolean; ready?: boolean; status?: Status;
  } = $props();

  // Who agents commit as: git refuses to commit without it, and the container
  // has no identity of its own.
  let idName = $state('');
  let idEmail = $state('');
  let idRules = $state<{ scope: string; name: string; email: string }[]>([]);
  let idSaved = $state('');
  let loaded = $state(false);
  const idSnapshot = () => `${idName}\n${idEmail}\n${JSON.stringify(idRules)}`;
  let idBusy = $state(false);
  const idDirty = $derived(idSnapshot() !== idSaved);

  // What the hosts' accounts (R7) and the user's gitconfig (R12a) offer.
  let accounts = $state<GitAccount[]>([]);
  let imp = $state<GitImport | null>(null);
  // Natively, git falls back to the user's global identity when xherd has none.
  const own = $derived(imp?.source === 'global' ? imp.identity : null);
  const fromImport = $derived(imp?.identity && (imp.identity.name !== idName || imp.identity.email !== idEmail) ? imp.identity : null);
  // The account the default identity was prefilled from, while it still shows its values.
  let prefill = $state<GitAccount | null>(null);
  const prefilled = $derived(prefill && idName === prefill.name && idEmail === prefill.email ? prefill : null);

  const empty = $derived(!idName.trim() && !idEmail.trim());
  $effect(() => {
    unsaved = idDirty;
    ready = (!!idName.trim() && !!idEmail.trim()) || (empty && !!own);
    status = loaded ? identityStatus(idName, idEmail, empty ? own : null, idDirty) : { state: 'busy', label: 'Loading the identity…' };
  });

  async function loadIdentity() {
    try {
      const c = (await get<ConfigView>('/config')).config;
      idName = String(c.gitUserName ?? '');
      idEmail = String(c.gitUserEmail ?? '');
      idRules = ((c.gitIdentities ?? []) as typeof idRules).map((r) => ({ ...r }));
      idSaved = idSnapshot();
      loaded = true;
    } catch (e) { showError('Could not load the commit identity', e); }
  }
  // The user's gitconfig, then each host whose provider maps its API user to an
  // account, in order. A host without a token or whose API fails offers nothing.
  async function loadOffers() {
    let view: GitHostsView;
    try { view = await get<GitHostsView>('/git/hosts'); } catch { return; }
    try { imp = await post<GitImport>('/git/import'); } catch { imp = null; }
    const found: GitAccount[] = [];
    for (const h of view.hosts) {
      if (!boundProvider(view.providers, h)?.account) continue;
      try { found.push(await get<GitAccount>(`/git/account?host=${encodeURIComponent(h.host)}`)); } catch { /* no offer */ }
    }
    accounts = found;
    // Prefill only an empty, unsaved identity that git has no fallback for;
    // saving stays the user's.
    const first = found.find((a) => a.name && a.email);
    if (first && loaded && empty && !idDirty && !own) fill(first);
  }
  $effect(() => { loadIdentity().then(loadOffers); });

  function fill(a: GitAccount) { idName = a.name || idName; idEmail = a.email || idEmail; prefill = a; }
  function fillRule(r: (typeof idRules)[number], a: GitAccount) {
    r.scope = `${a.host}/${a.login}`;
    r.name = a.name || r.name;
    r.email = a.email || r.email;
  }

  /** Writes the ticked items of an import into the form, unsaved (R12). */
  export function applyImport(from: GitImport, ticked: Set<string>) {
    const f = mergeIdentity({ name: idName, email: idEmail, rules: idRules }, from, ticked);
    idName = f.name; idEmail = f.email; idRules = f.rules;
  }

  export async function save() { if (idDirty) await saveIdentity(); return !idDirty; }
  async function saveIdentity() {
    idBusy = true;
    try {
      await put('/config', { gitUserName: idName, gitUserEmail: idEmail, gitIdentities: idRules });
      idRules = idRules.map((r) => ({ ...r, scope: r.scope.trim().replace(/\/+$/, ''), name: r.name.trim(), email: r.email.trim() }));
      idSaved = idSnapshot();
    } catch (e) { showError('Could not save the commit identity', e); }
    finally { idBusy = false; }
  }
</script>

  <GitconfigNote />
  {#if heading}<div class="sect"><h2>Commit identity</h2>{#if !(status.state === 'bad' && !idDirty)}<StatusBadge {status} />{/if}</div>
  {:else if !(status.state === 'bad' && !idDirty)}<div><StatusBadge {status} /></div>{/if}
  {#if loaded && status.state === 'bad' && !idDirty}
    <Callout tone="bad">Not set: git refuses to commit without a name and email.</Callout>
  {/if}
  <Panel title="Name and email" hint="Agents commit as this name and email. Without it git refuses to commit (“unable to auto-detect email address”). Other identities apply to repositories under an owner or a host (for example work on the same github.com), matched on the remote URL, HTTPS or SSH." flush>
    <table class="tbl idt">
      <thead><tr><th>Owner</th><th>Name</th><th>Email</th><th><span class="sr">Actions</span></th></tr></thead>
      <tbody>
        <tr>
          <td data-l="Owner"><b>Default</b> <span class="hint">all other repositories</span></td>
          <td data-l="Name"><input aria-label="Default name" bind:value={idName} placeholder={own?.name || 'Your Name'} autocomplete="off" /></td>
          <td data-l="Email"><input aria-label="Default email" type="email" bind:value={idEmail} placeholder={own?.email || 'you@example.com'} autocomplete="off" /></td>
          <td class="acts"><div class="btns">
            {#each accounts as a (a.host)}<button class="btn ghost sm" onclick={() => fill(a)}>Fill from {a.host} account</button>{/each}
            {#if fromImport}<button class="btn ghost sm" onclick={() => imp && applyImport(imp, new Set([IDENTITY]))}>Fill from your gitconfig</button>{/if}
          </div></td>
        </tr>
        {#each idRules as r, i (i)}
          <tr>
            <td data-l="Owner"><input class="mono" aria-label="Owner" bind:value={r.scope} placeholder="github.com/my-company" autocomplete="off" /></td>
            <td data-l="Name"><input aria-label="Name for {r.scope || 'this owner'}" bind:value={r.name} autocomplete="off" /></td>
            <td data-l="Email"><input aria-label="Email for {r.scope || 'this owner'}" type="email" bind:value={r.email} autocomplete="off" /></td>
            <td class="acts"><div class="btns">
              {#each accounts as a (a.host)}<button class="btn ghost sm" onclick={() => fillRule(r, a)}>Fill from {a.host} account</button>{/each}
              <button class="btn ghost danger sm" onclick={() => idRules.splice(i, 1)}>Remove</button>
            </div></td>
          </tr>
        {/each}
      </tbody>
    </table>
    <div class="cb idfoot">
      {#if prefilled}<p class="hint">Default filled from the {prefilled.host} account ({prefilled.login}); save to use it.</p>{/if}
      <div><button class="btn" onclick={() => idRules.push({ scope: '', name: '', email: '' })}>+ Add an identity by owner</button></div>
    </div>
  </Panel>

{#if bar}<SaveBar dirty={idDirty} busy={idBusy} onsave={saveIdentity} ondiscard={loadIdentity}
  saveLabel="Save identity" saved="Saved; applies right away" />{/if}

<style>
  .idt td:first-child { width: 30%; }
  .idt .acts { width: 1%; }
  .btns { display: flex; flex-wrap: wrap; justify-content: flex-end; gap: 6px; }
  .idfoot { display: grid; gap: 10px; }
  @media (max-width: 760px) {
    .idt thead { display: none; }
    .idt tr, .idt td { display: block; width: auto; }
    .idt tr { padding: 10px 0; border-bottom: 1px solid var(--fence-soft); }
    .idt td, .idt td:first-child, .idt .acts { width: auto; border: 0; padding-top: 4px; padding-bottom: 4px; }
    .idt td[data-l]::before { content: attr(data-l); display: block; font-size: 12px; color: var(--ink-3); margin-bottom: 4px; }
    .btns { justify-content: flex-start; }
  }
</style>
