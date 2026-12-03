<script lang="ts">
  // Once a job has its pull request or is done, and no repo profile matches
  // its repository, offer to draft one from what the job learned (its base
  // branch and the actions you allowed): a prompt on the job page that opens
  // Settings → Profiles with the draft filled in. "Not now" is remembered in
  // this browser for this job only, so the next job in the repository asks
  // again. Nothing is saved from here.
  import { get } from '../lib/api';
  import { href } from '../lib/router.svelte';
  import Callout from './Callout.svelte';
  import type { Job } from '../lib/types';

  let { agent }: { agent: Job } = $props();
  // Effects key on the id: the job object is replaced on every update.
  const id = $derived(agent.id);
  const ended = $derived(agent.status === 'done' || !!agent.prUrl);

  const key = $derived(`xherd.profilePrompt.${id}`);
  const dismissed = () => { try { return localStorage.getItem(key) === '1'; } catch { return false; } };
  let hidden = $state(false);
  let suggest = $state(false);

  $effect(() => {
    const jid = id;
    hidden = dismissed();
    suggest = false;
    if (!ended || hidden) return;
    let stale = false;
    get<{ matched: string | null; profile: unknown }>(`/jobs/${jid}/profile-draft`)
      .then((v) => { if (!stale) suggest = !v.matched && !!v.profile; })
      .catch(() => { if (!stale) suggest = false; });
    return () => { stale = true; };
  });
  function later() {
    hidden = true;
    try { localStorage.setItem(key, '1'); } catch { /* the prompt just comes back */ }
  }
</script>

{#if ended && !hidden && suggest}
  <Callout tone="info">
    This repository has no profile, so every new job starts from the global settings and finds its actions again.
    Draft one from what this job learned? You check it first; nothing is saved until you press Save.
    <a class="btn sm" href={href('/settings', { tab: 'profiles', draft: id })}>Draft a profile</a>
    <button class="btn ghost sm" onclick={later}>Not now</button>
  </Callout>
{/if}
