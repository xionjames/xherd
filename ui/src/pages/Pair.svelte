<script lang="ts">
  // Shown instead of the app on a `#/pair/<code>` link when the daemon asked
  // for a credential: the code (from the QR) pairs this browser as a device
  // with steering rights, for 90 days (#230 part 2, R4).
  import Logo from '../components/Logo.svelte';
  import Callout from '../components/Callout.svelte';
  import { ApiError, redeemPair } from '../lib/api';
  import { defaultDeviceName } from '../lib/device';

  let { code }: { code: string } = $props();
  let name = $state(defaultDeviceName(navigator.userAgent));
  let busy = $state(false);
  let error = $state('');

  async function submit(e: SubmitEvent) {
    e.preventDefault();
    if (!name.trim() || busy) return;
    busy = true;
    error = '';
    try {
      await redeemPair(code, name.trim());
      // The device cookie is set: leave the pair route and load the app again from scratch.
      location.replace(`${location.pathname}${location.search}#/inbox`);
      location.reload();
    } catch (err) {
      error = err instanceof ApiError && err.code === 'bad_code'
        ? 'This code is wrong, used or expired. Run xherd pair on the computer for a new one.'
        : err instanceof ApiError && err.code === 'bad_name'
          ? 'Give the device a shorter name, without special characters.'
          : err instanceof Error ? err.message : String(err);
      busy = false;
    }
  }
</script>

<div class="x">
  <header class="bar whead"><span class="logo row"><Logo /><b>XHERD</b></span></header>
  <main class="stack narrow">
    <h1>Pair this device</h1>
    <p class="muted">This device becomes a remote control for this computer: it can read your jobs, answer the agents, approve what waits for you and start new jobs, which run here (never with tool permission all). It cannot change settings or open terminals. You can revoke it from Settings on your computer.</p>
    <form class="stack" onsubmit={submit}>
      <label class="f">Device name
        <input type="text" bind:value={name} maxlength="40" autocomplete="off" />
      </label>
      {#if error}<Callout tone="bad">{error}</Callout>{/if}
      <div><button class="btn primary lg" type="submit" disabled={busy || !name.trim()}>{busy ? 'Pairing…' : 'Pair this device'}</button></div>
    </form>
  </main>
</div>

<style>
  .whead { padding: 16px var(--gut); }
  .whead .logo { gap: 9px; }
  main { padding-top: 36px; }
  form { padding: 0; }
</style>
