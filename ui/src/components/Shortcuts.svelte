<script lang="ts">
  // Global keyboard shortcuts (#265): one capture-phase listener (R1, R2, R3, R6) and the
  // overlay listing them (R4), both from the `SHORTCUTS` table.
  import Dialog from './Dialog.svelte';
  import { SHORTCUTS, ignore, step, allowed, tabIndex, isMac, keyLabel } from '../lib/shortcuts';
  import type { Action, Ctx, KeyLike, SeqState, Shortcut } from '../lib/shortcuts';
  import { keys } from '../lib/shortcuts.svelte';
  import { deviceAllows } from '../lib/device';
  import { app } from '../lib/store.svelte';
  import { route, go } from '../lib/router.svelte';

  let { blocked = false }: { blocked?: boolean } = $props();
  const mac = isMac();
  let seq: SeqState = {};

  const ctx = (path: string): Ctx => ({ device: !!app.device, blocked, path });

  function run(a: Action) {
    if (a.kind === 'go') go(a.path);
    else if (a.kind === 'overlay') keys.overlay = true;
    else if (a.kind === 'jump') {
      // Hidden under 760px (no offsetParent): nothing to focus there.
      const el = document.getElementById('jump-input') as HTMLInputElement | null;
      if (el?.offsetParent) { el.focus(); el.select(); }
    } else if (a.kind === 'tab') {
      // The job page marks its visible tabs; the current one has aria-current.
      const links = [...document.querySelectorAll<HTMLElement>('nav.vnav [data-job-tab]')];
      const i = tabIndex(a.to, links.length, links.findIndex((l) => l.getAttribute('aria-current') === 'page'));
      if (i !== undefined) links[i].click();
    }
    // `hints` is wired with hint mode.
  }

  function onkey(e: KeyboardEvent) {
    // The event's target is an element (or the window): the fields KeyLike reads.
    if (ignore(e as KeyLike, !!document.querySelector('[role="dialog"]'))) { seq = {}; return; }
    const r = step(seq, e.key, Date.now());
    seq = r.state;
    if (!r.consumed) return;
    // Only keys acted on lose their default (`/` is not typed, quick-find does not open);
    // propagation is never stopped, so the pages' own handlers keep working.
    if (r.action && !allowed(r.action, ctx(route.path))) return;
    e.preventDefault();
    if (r.action) run(r.action);
  }

  $effect(() => {
    addEventListener('keydown', onkey, { capture: true });
    return () => removeEventListener('keydown', onkey, { capture: true });
  });

  // The overlay lists what works for this user (R6); the job page group as on a job page.
  function listed(s: Shortcut): boolean {
    if (s.action) return allowed(s.action, ctx('/jobs/-'));
    if (blocked) return s.group === 'Dialogs';
    if (s.group === 'New job') return !app.device || deviceAllows('/new');
    if (s.group === 'Terminal') return !app.device;
    return true;
  }
  const groups = $derived.by(() => {
    const out = new Map<string, Shortcut[]>();
    for (const s of SHORTCUTS.filter(listed)) out.set(s.group, [...(out.get(s.group) ?? []), s]);
    return [...out];
  });
  // `g i` and `1 … 9` are sequences of keys; `Mod+K` is one chord.
  const parts = (k: string) => (k.includes('+') ? [keyLabel(k, mac)] : k.split(' '));
</script>

{#if keys.overlay}
  <Dialog title="Keyboard shortcuts" onclose={() => (keys.overlay = false)}>
    {#each groups as [group, list] (group)}
      <h3 class="kgh">{group}</h3>
      <dl class="klist">
        {#each list as s (s.label)}
          <dt>
            {#each s.keys as k, i (k)}
              {#if i}<span class="muted"> or </span>{/if}
              {#each parts(k) as p, j (j)}{#if p === '…'}<span class="muted"> … </span>{:else}<kbd>{p}</kbd>{/if}{/each}
            {/each}
          </dt>
          <dd>{s.label}</dd>
        {/each}
      </dl>
    {/each}
    {#snippet actions()}<button class="btn primary" onclick={() => (keys.overlay = false)}>Close</button>{/snippet}
  </Dialog>
{/if}
