<script lang="ts">
  // Shown instead of the app when a request came through a trusted host
  // (a local HTTPS proxy) without a session: the user token signs this browser
  // in for 30 days (#230, R5).
  import Logo from '../components/Logo.svelte';
  import Callout from '../components/Callout.svelte';
  import Panel from '../components/Panel.svelte';
  import { ApiError, signIn } from '../lib/api';

  let token = $state('');
  let busy = $state(false);
  let error = $state('');

  async function submit(e: SubmitEvent) {
    e.preventDefault();
    if (!token.trim() || busy) return;
    busy = true;
    error = '';
    try {
      await signIn(token.trim());
      // The cookie is set: load the app again from scratch.
      location.reload();
    } catch (err) {
      error = err instanceof ApiError && err.code === 'bad_token'
        ? 'That is not the user token.'
        : err instanceof Error ? err.message : String(err);
      busy = false;
    }
  }
</script>

<div class="x">
  <header class="bar whead"><span class="logo row"><Logo /><b>XHERD</b></span></header>
  <main class="stack narrow">
    <h1>Sign in</h1>
    <p class="muted">This address is reached through a proxy, so xherd asks for the user token once. The browser then stays signed in for 30 days.</p>
    <form class="stack" onsubmit={submit}>
      <label class="f">User token
        <input class="mono" type="password" bind:value={token} autocomplete="off" autocapitalize="off" spellcheck="false" />
      </label>
      {#if error}<Callout tone="bad">{error}</Callout>{/if}
      <div><button class="btn primary lg" type="submit" disabled={busy || !token.trim()}>{busy ? 'Signing in…' : 'Sign in'}</button></div>
    </form>
    <Panel label="Where to find the token">
      <p class="hint">Native: the <span class="mono">userToken</span> value in <span class="mono">config.json</span> in the xherd data folder, or run <span class="mono">xherd user-token</span> on that computer.</p>
      <p class="hint">Docker: run <span class="mono">docker exec -u xherd-daemon xherd xherd user-token</span>.</p>
    </Panel>
  </main>
</div>

<style>
  .whead { padding: 16px var(--gut); }
  .whead .logo { gap: 9px; }
  main { padding-top: 36px; }
  form { padding: 0; }
</style>
