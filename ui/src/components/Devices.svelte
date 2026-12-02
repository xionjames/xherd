<script lang="ts">
  // Paired devices (R-672): pair a phone with a one-time code and QR, list the
  // devices, revoke one, or rotate the user token (which signs everything out).
  import { devices, pairDevice, revokeDevice, rotateUserToken, type DeviceInfo, type PairCode } from '../lib/api';
  import { showError } from '../lib/errors.svelte';
  import { agoText } from '../lib/format';
  import Panel from './Panel.svelte';
  import Callout from './Callout.svelte';

  let { hosts }: { hosts: string[] } = $props();

  let list = $state<DeviceInfo[]>([]);
  let loaded = $state(false);
  let host = $state('');
  let code = $state<PairCode | null>(null);
  let busy = $state(false);
  let confirmRotate = $state(false);

  const hostPick = $derived(host && hosts.includes(host) ? host : (hosts[0] ?? ''));
  const qr = $derived(code ? `data:image/svg+xml;charset=utf-8,${encodeURIComponent(code.qrSvg)}` : '');
  const until = $derived(code ? new Date(code.expiresAt).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' }) : '');

  async function load() {
    try {
      list = await devices();
      loaded = true;
    } catch (e) {
      showError('Could not list devices', e);
    }
  }
  async function pair() {
    busy = true;
    try {
      code = await pairDevice(hostPick || undefined);
    } catch (e) {
      showError('Could not create a pairing code', e);
    } finally {
      busy = false;
    }
  }
  async function revoke(d: DeviceInfo) {
    try {
      await revokeDevice(d.id);
      await load();
    } catch (e) {
      showError('Could not revoke the device', e);
    }
  }
  async function rotate() {
    busy = true;
    try {
      await rotateUserToken();
      location.reload();
    } catch (e) {
      showError('Could not rotate the user token', e);
      busy = false;
    }
  }
  $effect(() => { load(); });
</script>

<Panel title="Paired devices" hint="A phone or tablet as a remote control: it reads and steers your jobs and starts new ones on this computer (never with tool permission all). No settings, no terminals." flush>
  <div class="cb tight">
    {#if !hosts.length}
      <Callout tone="info">Add a trusted host in Remote access first: a device pairs only through one.</Callout>
    {:else}
      {#if hosts.length > 1}
        <label class="f">Host
          <select bind:value={host}>{#each hosts as h (h)}<option value={h}>{h}</option>{/each}</select></label>
      {/if}
      <div class="row"><button class="btn primary sm" disabled={busy} onclick={pair}>{code ? 'New code' : 'Pair a device'}</button><span class="hint">A code works once, for 10 minutes; a new one replaces it.</span></div>
    {/if}
    {#if code}
      <div class="row">
        <img src={qr} alt="QR code of the pairing link" width="160" height="160" />
        <div class="grow">
          <p class="muted">Scan it with the phone, or open this link there:</p>
          <p class="mono wrap-any">{code.url}</p>
          <p class="hint">Code <span class="mono">{code.code}</span> for {code.host}, valid until {until}.</p>
        </div>
      </div>
    {/if}
    {#if loaded && !list.length}<p class="empty">No paired devices.</p>{/if}
  </div>
  {#if list.length}
    <ul class="list">
      {#each list as d (d.id)}
        <li><div class="row">
          <span class="grow wrap-any"><b style="font-weight:500">{d.name}</b> <span class="hint">{d.host}</span></span>
          <span class="hint num">{d.lastSeen ? `seen ${agoText(d.lastSeen)}` : `paired ${agoText(d.pairedAt)}`}</span>
          <button class="btn sm" onclick={() => revoke(d)} aria-label={`Revoke ${d.name}`}>Revoke</button>
        </div></li>
      {/each}
    </ul>
  {/if}
  <div class="cb tight">
    {#if confirmRotate}
      <Callout tone="info">
        <div class="row">
          <span class="grow">Rotating gives xherd a new user token and signs out every browser and paired device. Run <span class="mono">xherd user-token</span> to read the new one.</span>
          <button class="btn sm" disabled={busy} onclick={rotate}>Rotate now</button>
          <button class="btn sm" disabled={busy} onclick={() => (confirmRotate = false)}>Cancel</button>
        </div>
      </Callout>
    {:else}
      <div class="row"><button class="btn sm" onclick={() => (confirmRotate = true)}>Rotate the user token</button><span class="hint">If the token or a device may have leaked.</span></div>
    {/if}
  </div>
</Panel>
