<script lang="ts">
  // `documents` panel: the agent's spec documents, rendered as paper, with
  // "changed since you approved" against the last approved text (R-107).
  import type { Job } from '../lib/types';
  import { get, getImage } from '../lib/api';
  import { docBase } from '../lib/images';
    import { questionBlocks, type MdNote } from '../lib/notes';
  import { pendingOf, setAnswer, setPending } from '../lib/pending.svelte';
  import { tick } from 'svelte';
  import MdBlocks from '../components/MdBlocks.svelte';
  import { frontmatter, render } from '../lib/markdown';
  import { lineDiff } from '../lib/diff';
  import { markRead } from '../lib/reads.svelte';
  import { route, go } from '../lib/router.svelte';
  import DiffLines from '../components/DiffLines.svelte';
  import Findings from '../components/Findings.svelte';
  import Seg from '../components/Seg.svelte';
  import { prGate } from '../lib/flow';
  import { waitsAtGate } from '../lib/format';

  let { agent }: { agent: Job } = $props();
  // Effects key on the id: the agent object is replaced on every update.
  const id = $derived(agent.id);

  interface Doc { path: string; text: string; sha256: string; reviewed: string | null }
  let docs = $state<string[]>([]);
  let doc = $state<Doc | null>(null);
  let error = $state<string | null>(null);
  // Counts document loads: a reload fetches the images again.
  let loads = $state(0);
  // When the document changed since the user read it, the changes are marked
  // in the page; "Show changes" switches to a line diff.
  let showDiff = $state(false);

  const gateFiles = $derived(agent.gate?.kind === 'docs' ? agent.gate.files.map((f) => f.path) : []);
  const selected = $derived(route.query.get('doc') ?? docs[0]);
  // Reload when the gate's hashes change (the agent rewrote a document).
  // The PR-comment plan is decided in the Pull request tab, not read here
  // (a string, so the effect below does not rerun on every agent update).
  const hidden = $derived(prGate(agent.gate) ? gateFiles.join('\n') : '');
  const gateKey = $derived(agent.gate?.kind === 'docs' ? agent.gate.files.map((f) => f.sha256).join() : '');

  $effect(() => {
    void gateKey;
    const hide = hidden.split('\n');
    get<{ docs: string[] }>(`/jobs/${id}/docs`).then((r) => (docs = r.docs.filter((d) => !hide.includes(d))), (e) => (error = e.message));
  });
  $effect(() => {
    void gateKey;
    const path = selected;
    if (!path) return;
    get<Doc>(`/jobs/${id}/file?path=${encodeURIComponent(path)}`).then(
      (d) => { doc = d; loads++; error = null; markRead(id, d.path, d.sha256); },
      (e) => { doc = null; error = e.message; },
    );
  });

  // Inline review comments (#25) and answers live in the job's pending store;
  // the "Your call" band sends them.
  const notes = $derived.by(() => {
    const out: Record<string, MdNote> = {};
    for (const i of Object.values(pendingOf(id).items))
      if (i.scope === 'doc' && i.path === selected) out[i.key] = { text: i.text, quote: i.quote };
    return out;
  });
  const setNote = (key: string, text: string | null, quote: string) => {
    if (selected) setPending(id, { scope: 'doc', path: selected, key, text: text ?? '', quote });
  };
  // Questions the agent asked outside the documents (R-105a), answered here.
  const asked = $derived(agent.gate?.kind === 'docs' ? (agent.gate.asked ?? []) : []);
  const parsed = $derived(doc ? frontmatter(doc.text) : null);
  const changed = $derived(!!doc?.reviewed && doc.reviewed !== doc.text);
  const added = $derived(
    new Set(
      changed && doc?.reviewed != null
        ? lineDiff(doc.reviewed, doc.text).filter((l) => l.kind === 'a').map((l) => l.text.trim()).filter(Boolean)
        : [],
    ),
  );
  const rendered = $derived(parsed && doc ? render(parsed.body, added, false, docBase(doc.path)) : null);
  const loadImage = (path: string) => getImage(`/jobs/${id}/image?path=${encodeURIComponent(path)}`);
  // Open questions of a gate document get their answer boxes (R-105a).
  const questions = $derived(rendered && selected && gateFiles.includes(selected) ? questionBlocks(rendered.blocks) : []);
  // `?q=…` (the band's link) goes to the first empty answer box. Each value is
  // used once: a job update must not take the focus back.
  let jumped: string | null = null;
  $effect(() => {
    const q = route.query.get('q');
    if (!q) jumped = null;
    if (!q || q === jumped || doc?.path !== selected || !(questions.length || asked.length)) return;
    if (showDiff) { showDiff = false; return; }
    jumped = q;
    tick().then(() => {
      const boxes = [...document.querySelectorAll<HTMLTextAreaElement>('.asked textarea, .qblk + .lnote textarea')];
      const box = boxes.find((b) => !b.value.trim()) ?? boxes[0];
      box?.focus({ preventScroll: true });
      box?.scrollIntoView({ behavior: 'smooth', block: 'center' });
    });
  });
</script>

<div class="body">
  <div class="colmain">
    {#if docs.length}
      <div class="row">
        <Seg label="Document" value={selected ?? ''} onchange={(d) => go(`/jobs/${agent.name}`, { s: 'spec', doc: d })}
          options={docs.map((d) => ({ value: d, label: waitsAtGate(agent) && gateFiles.includes(d) ? `${d} ✋` : d }))} />
        <span class="grow"></span>
        {#if changed}
          <span class="pill acc">Changed since you last reviewed it</span>
          <button class="btn sm" onclick={() => (showDiff = !showDiff)}>{showDiff ? 'Show document' : 'Show changes'}</button>
        {:else if doc?.reviewed}
          <span class="pill live">✓ as you last reviewed it</span>
        {/if}
      </div>
    {/if}
    {#if error}
      <div class="card cb"><p class="err">{error}</p></div>
    {:else if !docs.length}
      <div class="card cb"><p class="empty">No documents yet.</p></div>
    {:else if doc && showDiff && changed}
      <div class="card"><DiffLines lines={lineDiff(doc.reviewed ?? '', doc.text)} /></div>
    {:else if parsed && rendered}
      {#if doc?.path === 'review.md'}<Findings {agent} />{/if}
      {#if asked.length}
        <div class="card cb asked">
          <span class="lbl">Questions from the agent · not in the document</span>
          {#each asked as q (q)}
            <label class="gbox">
              <span>{q}</span>
              <textarea rows="2" value={pendingOf(id).answers[q] ?? ''} oninput={(e) => setAnswer(id, q, e.currentTarget.value)} aria-label={`Answer: ${q}`} placeholder="Your answer"></textarea>
            </label>
          {/each}
        </div>
      {/if}
      <article class="paper">
        {#if parsed.meta.length}
          <div class="row meta">
            {#each parsed.meta as [k, v] (k)}<span class="pill">{k}: {v}</span>{/each}
          </div>
        {/if}
        <div class="md"><MdBlocks blocks={rendered.blocks} {notes} onnote={setNote} {questions} load={loadImage} reload={`${doc?.sha256}:${loads}`} /></div>
      </article>
    {/if}
  </div>
  {#if rendered?.headings.length}
    <aside class="colside">
      <nav class="card cb outline" aria-label="On this page">
        <span class="lbl">On this page</span>
        <div>
          {#each rendered.headings.filter((h) => h.level <= 2) as h (h.id)}
            <a href={`#${route.path}?${route.query}`} onclick={(e) => { e.preventDefault(); document.getElementById(h.id)?.scrollIntoView({ behavior: 'smooth' }); }}>{h.text}</a>
          {/each}
        </div>
      </nav>
    </aside>
  {/if}
</div>

<style>
  .md :global(pre) { background: var(--pen-2); padding: 10px 12px; border-radius: 8px; overflow-x: auto; font: 12px/1.55 var(--mono); }
  .md :global(code) { font-family: var(--mono); font-size: 12.5px; }
  .md :global(table) { border-collapse: collapse; }
  .md :global(th), .md :global(td) { border: 1px solid var(--fence); padding: 4px 8px; }
  .md :global(h3) { font-size: 13px; margin: 6px 0 0; }
  .md :global(.chg) { border-left: 3px solid var(--accent); background: color-mix(in srgb, var(--accent) 9%, transparent); padding-left: 10px; margin-left: -13px; border-radius: 2px; }
  .md :global(p), .md :global(ul), .md :global(ol) { margin: 0; }
  .meta { margin-bottom: 12px; }
  .asked { display: grid; gap: 10px; margin-bottom: 12px; }
  .asked .gbox { display: grid; gap: 4px; }
</style>
