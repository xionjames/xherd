<script lang="ts">
  // Global keyboard shortcuts (#265): one capture-phase listener (R1, R2, R3, R6) and the
  // overlay listing them (R4), both from the `SHORTCUTS` table.
  import Dialog from './Dialog.svelte';
  import { SHORTCUTS, ignore, step, allowed, tabIndex, isMac, keyLabel } from '../lib/shortcuts';
  import type { Action, Ctx, KeyLike, SeqState, Shortcut } from '../lib/shortcuts';
  import { keys } from '../lib/shortcuts.svelte';
  import { HINT_SELECTOR, hintLabels, hintStart, hintStep } from '../lib/hints';
  import type { HintState } from '../lib/hints';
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
    } else if (a.kind === 'hints') startHints();
  }

  // Hint mode (R9, R10, R11): a label on each visible target; typing one activates it.
  type Hint = { label: string; x: number; y: number };
  let hs: HintState | null = $state(null);
  let hints: Hint[] = $state([]);
  let targets: HTMLElement[] = [];
  let timer: ReturnType<typeof setTimeout> | undefined;

  function visible(el: HTMLElement): boolean {
    if (el.closest('.term') || (el as HTMLButtonElement).disabled || el.getAttribute('aria-disabled') === 'true') return false;
    const r = el.getBoundingClientRect();
    if (!r.width || !r.height || r.bottom <= 0 || r.right <= 0 || r.top >= innerHeight || r.left >= innerWidth) return false;
    return getComputedStyle(el).visibility !== 'hidden';
  }

  function startHints() {
    const found = [...document.querySelectorAll<HTMLElement>(HINT_SELECTOR)].filter(visible);
    // The top bar's links keep one letter on every page; a target with no character left gets none.
    const all = hintLabels(found.map((el) => (el.closest('header.bar') && !el.classList.contains('logo') ? el.getAttribute('href') ?? undefined : undefined)));
    targets = found.filter((_, i) => all[i]);
    const labels = all.filter((l): l is string => !!l);
    if (!labels.length) return;
    hints = targets.map((el, i) => {
      const r = el.getBoundingClientRect();
      return { label: labels[i], x: Math.max(0, r.left), y: Math.max(0, r.top) };
    });
    setHints(hintStart(labels, Date.now()));
  }

  function setHints(s: HintState) {
    hs = s;
    clearTimeout(timer);
    timer = setTimeout(endHints, Math.max(0, s.until - Date.now()));
  }

  function endHints() {
    clearTimeout(timer);
    hs = null;
    hints = [];
    targets = [];
  }

  function hintKey(e: KeyboardEvent) {
    // A key with Ctrl, ⌘ or Alt (not AltGr) is meant for the page or the browser (⌘K,
    // Ctrl+R…): it ends hint mode and passes through, so it can never click a label.
    if (e.metaKey || ((e.ctrlKey || e.altKey) && !e.getModifierState('AltGraph'))) {
      endHints();
      return;
    }
    // Otherwise hint mode owns every key: no page handler sees it (Escape included).
    e.preventDefault();
    e.stopImmediatePropagation();
    if (!hs || e.repeat || ['Shift', 'Control', 'Alt', 'Meta', 'AltGraph', 'CapsLock'].includes(e.key)) return;
    const r = hintStep(hs, e.key, Date.now());
    const el = r.match !== undefined ? targets[r.match] : undefined;
    if (!r.keep) endHints();
    if (el) {
      if (el.matches('input, select, textarea')) el.focus();
      else el.click();
    }
  }

  // A click, scrolling or a route change ends hint mode (label positions go stale).
  $effect(() => {
    if (!hs) return;
    const end = () => endHints();
    const opts = { capture: true, passive: true };
    for (const t of ['pointerdown', 'scroll', 'wheel', 'resize']) addEventListener(t, end, opts);
    return () => { for (const t of ['pointerdown', 'scroll', 'wheel', 'resize']) removeEventListener(t, end, opts); };
  });
  $effect(() => {
    void route.path;
    endHints();
  });
  $effect(() => () => clearTimeout(timer));

  function onkey(e: KeyboardEvent) {
    if (hs) { hintKey(e); return; }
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

<div class="sr" role="status" aria-live="polite">{hs ? 'Hints on: type a letter or digit' : ''}</div>
{#if hs}
  <div class="hints" aria-hidden="true">
    {#each hints as h (h.label)}
      <span class="hintlbl" style:left="{h.x}px" style:top="{h.y}px">{h.label}</span>
    {/each}
  </div>
{/if}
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
