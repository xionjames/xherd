<script lang="ts">
  // `diff` panel: what the user reviews before approving (GET /jobs/:id/diff):
  // the proposed commit, the branch at a ship gate, else every uncommitted change.
  import type { Job, DiffAnswer, DiffSource } from '../lib/types';
  import { get, post, ApiError } from '../lib/api';
  import type { MdNote } from '../lib/notes';
  import { pendingOf, setPending } from '../lib/pending.svelte';
  import { showError } from '../lib/errors.svelte';
  import { route, go } from '../lib/router.svelte';
  import { parseUnified, expand, fingerprint, matches, sourceLines, STEP, type FileDiff, type Line, type Reveal } from '../lib/diff';
  import { previewKind, hasPreview, imageSides, opensOnPreview } from '../lib/images';
  import DiffLines from '../components/DiffLines.svelte';
  import FilePreview from '../components/FilePreview.svelte';
  import ImageSide from '../components/ImageSide.svelte';
  import FilePath from '../components/FilePath.svelte';
  import Clamp from '../components/Clamp.svelte';
  import Seg from '../components/Seg.svelte';
  import FileNav from '../components/FileNav.svelte';
  import CommitChanges from '../components/CommitChanges.svelte';
  import OpenMenu from '../components/OpenMenu.svelte';
  import { loadChanges, yourChanges } from '../lib/changes.svelte';
  import { app } from '../lib/store.svelte';
  import { holdsComments, needsYou } from '../lib/format';
  import { pendingCount } from '../lib/pending';
  import { tick } from 'svelte';

  let { agent }: { agent: Job } = $props();
  // Effects key on the id: the agent object is replaced on every update.
  const id = $derived(agent.id);
  let d = $state<DiffAnswer | null>(null);
  let error = $state<string | null>(null);
  let loading = $state(false);
  // Inline review comments (#25) live in the job's pending store; the band sends them.
  // A diff line's comment keeps its `path:line` and the line's text from when it was saved.
  const noted = $derived.by(() => {
    const lines: Record<string, Record<string, string>> = {};
    const md: Record<string, Record<string, MdNote>> = {};
    for (const i of Object.values(pendingOf(id).items)) {
      if (i.scope !== 'diff') continue;
      if (i.ref) (lines[i.path] ??= {})[i.key] = i.text;
      else (md[i.path] ??= {})[i.key] = { text: i.text, quote: i.quote };
    }
    return { lines, md };
  });
  const setNote = (path: string) => (key: string, text: string | null, l: Line) =>
    setPending(id, {
      scope: 'diff', path, key, text: text ?? '', quote: l.text,
      ref: `${path}:${l.new ?? l.old}${l.kind === 'd' ? ' (removed line)' : ''}`,
    });
  const setMd = (path: string) => (key: string, text: string | null, quote: string) =>
    setPending(id, { scope: 'diff', path, key, text: text ?? '', quote });
  // "Viewed" marks (spec §16): a file's mark holds while its diff is unchanged.
  let viewed = $state<Record<string, string>>({});
  const isViewed = (f: FileDiff) => viewed[f.path] === fingerprint(f);
  async function toggleViewed(f: FileDiff) {
    const fp = isViewed(f) ? undefined : fingerprint(f);
    try {
      await post(`/jobs/${id}/viewed`, { path: f.path, ...(fp ? { fingerprint: fp } : {}) });
      const v = { ...viewed };
      if (fp) v[f.path] = fp; else delete v[f.path];
      viewed = v;
      if (fp) collapsed[f.path] = true;    } catch (e) { showError('Could not save the mark', e); }
  }
  $effect(() => {
    const a = id;
    get<{ viewed: Record<string, string> }>(`/jobs/${a}/viewed`).then((r) => { if (a === id) viewed = r.viewed; }, () => {});
  });
  // Expansion (unchanged lines around hunks): per file, tied to the diff it was made
  // for (fingerprint + query) so a reload of the same diff keeps it and a new one drops it.
  type Ex = { fp: string; q: string; reveal: Record<number, Reveal>; src: string[] | null; note?: string; sticky?: boolean; busy?: boolean };
  let ex = $state<Record<string, Ex>>({});
  const cur = (f: FileDiff) => {
    const e = ex[f.path];
    return e && e.fp === fingerprint(f) && e.q === query ? e : null;
  };
  const expandable = (f: FileDiff) => (f.status === 'modified' || f.status === 'renamed') && !f.binary && !f.note;
  const shown = (f: FileDiff) => {
    if (!expandable(f)) return f.lines;
    const e = cur(f);
    return expand(f, e?.src ?? null, e?.reveal ?? {});
  };
  const expandAt = (f: FileDiff) => async (gap: number, side: 'up' | 'down') => {
    const a = id;
    let e = cur(f);
    if (!e) { ex[f.path] = { fp: fingerprint(f), q: query, reveal: {}, src: null }; e = ex[f.path]; }
    if (e.note || e.busy) return;
    if (!e.src) {
      e.busy = true;
      try {
        const r = await get<DiffSource>(`/jobs/${a}/diff/source${query ? `${query}&` : '?'}path=${encodeURIComponent(f.path)}`);
        if (a !== id || ex[f.path] !== e) return;
        const src = sourceLines(r.text);
        if (matches(f, src)) e.src = src;
        else { e.note = 'The file changed since this diff was loaded: refresh.'; e.sticky = true; }
      } catch (err) {
        if (a !== id || ex[f.path] !== e) return;
        const big = err instanceof ApiError && err.code === 'too_large';
        e.note = big ? 'The file is too large to expand.' : `Could not load the file: ${(err as Error).message}`;
        e.sticky = big;
      } finally { e.busy = false; }
      if (!e.src) return;
    }
    const r = e.reveal[gap] ?? { up: 0, down: 0 };
    e.reveal[gap] = { up: r.up + (side === 'up' ? STEP : 0), down: r.down + (side === 'down' ? STEP : 0) };
  };
  let collapsed = $state<Record<string, boolean>>({});
  // A non-SVG image marked Viewed starts collapsed, so it loads nothing (R9).
  const isCollapsed = (f: FileDiff) => collapsed[f.path] ?? (opensOnPreview(f) && isViewed(f));
  let previewing = $state<Record<string, boolean>>({});
  const isPreview = (f: FileDiff) => previewing[f.path] ?? opensOnPreview(f);

  // Tabs: Uncommitted · All changes (branch against its base) · one commit.
  // Without a `view` in the URL the open gate decides, as before.
  type View = 'uncommitted' | 'branch' | 'commit' | 'yours';
  const gate = $derived(agent.gate);
  const defaultView = $derived<View>(
    gate?.kind === 'commit' ? 'commit' : gate?.kind === 'docs' && gate.role === 'ship' ? 'branch' : 'uncommitted',
  );
  const explicit = $derived(route.query.get('view') as View | null);
  const view = $derived<View>(explicit ?? defaultView);
  const commitId = $derived(
    route.query.get('commit') ?? (gate?.kind === 'commit' ? gate.id : agent.commits?.[agent.commits.length - 1]?.id ?? ''),
  );
  const pick = (v: View, c?: string) => go(`/jobs/${agent.name}`, { s: 'changes', view: v, ...(c ? { commit: c } : {}) });
  const query = $derived(
    explicit ? `?view=${explicit}${explicit === 'commit' ? `&commit=${encodeURIComponent(commitId)}` : ''}` : '',
  );

  // The user's own files (#296); not offered to a device or without a worktree.
  const offersYours = $derived(!app.device && !agent.worktreeRemovedAt);
  const set = $derived(offersYours ? yourChanges(id) : undefined);
  // Open one file in your own apps (R-709): the same jobs, when there is a worktree.
  const offersOpen = $derived(offersYours && !!agent.workdir);
  const setKey = $derived(view === 'yours' ? JSON.stringify(set?.files ?? []) : '');

  async function load() {
    loading = true;
    try {
      d = await get<DiffAnswer>(`/jobs/${id}/diff${query}`); error = null;
      // A failed fetch may have been transient: let the next click try again.
      for (const e of Object.values(ex)) if (e.note && !e.sticky) e.note = undefined;
    }
    catch (e) { error = (e as Error).message; }
    finally { loading = false; }
  }
  // Reload when what is reviewed changes (gate, commits, activity).
  const key = $derived(`${id}|${query}|${JSON.stringify(agent.gate ?? null)}|${agent.lastActivity}|${setKey}`);
  $effect(() => { void key; load(); });

  const files = $derived(d ? parseUnified(d.diff) : []);
  // R15: open the picked file's section and bring it into view.
  async function goTo(path: string) {
    collapsed[path] = false;
    await tick();
    const i = files.findIndex((f) => f.path === path);
    document.getElementById(`cf-${i}`)?.scrollIntoView({ behavior: 'smooth', block: 'start' });
  }
  // R2: the band above shows this commit's message, editable, so the panel does
  // not repeat it. Same condition as the band's in Job.svelte.
  const bandHasCommit = $derived(
    gate?.kind === 'commit' && !!d?.commit && !d.commit.sha && d.commit.id === gate.id
      && (needsYou(agent) || holdsComments(agent, pendingCount(pendingOf(id), []))),
  );
  // The open proposal's tasks, with what proved each one (title, evidence from the agent).
  const commitTasks = $derived(
    d?.commit && !d.commit.sha
      ? d.commit.tasks.map((tid) => agent.tasks?.find((t) => t.id === tid) ?? { id: tid, title: undefined, evidence: undefined })
      : [],
  );
  const what = $derived(
    !d ? '' : d.commit ? (d.commit.sha ? `Commit ${d.commit.id} (${d.commit.sha.slice(0, 8)})` : `Commit ${d.commit.id}: the proposed files against HEAD`)
      : d.branch ? (d.view === 'branch' ? `Everything changed since the base (${d.branch})` : `The branch as it will be pushed (${d.branch})`)
      : d.view === 'yours' ? 'Your uncommitted changes'
      : 'Every uncommitted change',
  );
</script>

<div class="body">
  <div class="colmain">
    <div class="row">
      <Seg label="What to show" value={view} onchange={(v) => (v === 'commit' ? pick('commit', commitId) : pick(v))}
        options={[
          { value: 'uncommitted', label: 'Uncommitted' },
          { value: 'branch', label: 'All changes', disabled: !agent.base, title: agent.base ? '' : 'No base branch' },
          ...(agent.commits?.length ? [{ value: 'commit' as const, label: 'One commit' }] : []),
          ...(offersYours ? [{ value: 'yours' as const, label: set?.files.length ? `Your changes (${set.files.length})` : 'Your changes' }] : []),
        ]} />
      {#if agent.commits?.length && view === 'commit'}
        <select aria-label="Commit" class="csel" value={commitId}
          onchange={(e) => e.currentTarget.value && pick('commit', e.currentTarget.value)}>
          {#each agent.commits as c (c.id)}<option value={c.id}>{c.id} · {c.subject} ({c.status})</option>{/each}
        </select>
      {/if}
      {#if d && !error}
        {#if !bandHasCommit}<h2 class="wrap-any">{what}</h2>{/if}
        <span class="grow"></span>
        <span class="mono muted">HEAD {d.head.slice(0, 8)}</span>
        <button class="btn sm" onclick={() => { if (offersYours) loadChanges(id); load(); }} disabled={loading}>Refresh</button>
      {/if}
    </div>
    {#if error}
      <div class="card cb"><p class="err">{error}</p></div>
    {:else if d}
      {#if !files.length}<div class="card cb"><p class="empty">No changes.</p></div>{/if}
      {#each files as f, i (f.path)}
        <section class="card" id="cf-{i}">
          <div class="ch">
            <button class="btn ghost sm icon" aria-label={isCollapsed(f) ? 'Expand' : 'Collapse'} aria-expanded={!isCollapsed(f)} onclick={() => (collapsed[f.path] = !isCollapsed(f))}>
              {isCollapsed(f) ? '▸' : '▾'}
            </button>
            <span class="fpath"><FilePath path={f.path} /></span>
            {#if f.status !== 'modified'}<span class="pill">{f.status}</span>{/if}
            {#if f.binary}<span class="pill">binary</span>{/if}
            <span class="grow"></span>
            {#if hasPreview(f)}
              <button class="btn sm" aria-pressed={isPreview(f)} onclick={() => (previewing[f.path] = !isPreview(f))}>
                {isPreview(f) ? 'Diff' : 'Preview'}
              </button>
            {/if}
            {#if offersOpen && f.status !== 'deleted'}<OpenMenu job={id} path={f.path} label="Open" small />{/if}
            <label class="f chk"><input type="checkbox" checked={isViewed(f)} onchange={() => toggleViewed(f)} /> Viewed</label>
            <span class="num adds">+{f.adds}</span><span class="num dels">−{f.dels}</span>
          </div>
          {#if !isCollapsed(f)}
            {@const k = previewKind(f.path)}
            {#if isPreview(f) && k === 'image'}
              {@const s = imageSides(f)}
              <div class="imgpair">
                {#if s.before}<ImageSide {id} path={s.before.path} side="old" {query} label="Before" expect={f.oldBlob} quiet={!!f.note} />{/if}
                {#if s.after === 'too large'}<figure class="imgside"><figcaption class="lbl">After</figcaption><span class="imgph">{f.path} — too large</span></figure>
                {:else if s.after}<ImageSide {id} path={s.after.path} side="new" {query} label="After" expect={f.newBlob} />{/if}
              </div>
            {:else if f.note}<p class="empty cb">{f.note}</p>
            {:else if isPreview(f) && k && k !== 'image'}<FilePreview {id} path={f.path} kind={k} {query} notes={noted.md[f.path]} onnote={setMd(f.path)} />
            {:else if f.binary && !f.lines.length}<p class="empty cb">Binary file: no text diff.</p>
            {:else}<DiffLines lines={shown(f)} notes={noted.lines[f.path]} onnote={setNote(f.path)}
                onexpand={expandable(f) ? expandAt(f) : undefined} expandNote={cur(f)?.note} />{/if}
          {/if}
        </section>
      {/each}
    {:else}
      <div class="card cb"><p class="empty">Loading…</p></div>
    {/if}
  </div>
  {#if d && (files.length || d.others.length || d.commit || (view === 'yours' && set?.files.length))}
    <aside class="colside">
      {#if view === 'yours' && set?.files.length}
        <CommitChanges {agent} {set} primary={!needsYou(agent)} onpick={goTo} />
      {/if}
      {#if d.commit && !bandHasCommit}
        <section class="card cb">
          <span class="lbl">Commit message</span>
          <pre class="mono pre msg">{d.commit.message ?? d.commit.subject}</pre>
        </section>
      {/if}
      {#if commitTasks.length}
        <section class="card cb">
          <span class="lbl">Tasks in this commit · {commitTasks.length}</span>
          <ul class="ctasks">
            {#each commitTasks as t (t.id)}
              <li>
                <span class="mono">{t.id}</span> {t.title ?? ''}
                {#if t.evidence}<div class="muted ev"><Clamp text={t.evidence} /></div>{/if}
              </li>
            {/each}
          </ul>
        </section>
      {/if}
      {#if files.length && view !== 'yours'}
        <FileNav {files} label={d.commit ? 'In this commit' : 'Files'} onpick={goTo} />
      {/if}
      {#if d.others.length && (d.commit || d.branch)}
        <section class="card cb">
          <span class="lbl">{d.branch ? 'Uncommitted, not pushed' : 'Left out of this commit'} · {d.others.length}</span>
          <ul class="mono muted">{#each d.others as f (f)}<li><FilePath path={f} /></li>{/each}</ul>
        </section>
      {/if}
    </aside>
  {/if}
</div>

<style>
  .body { padding-top: 12px; }
  .csel { width: auto; max-width: min(100%, 40ch); }
  .fpath { min-width: 0; flex: 1 1 200px; }
  .adds { color: var(--live); font-weight: 600; }
  .dels { color: var(--halt); font-weight: 600; }
  .msg { margin: 6px 0 0; font-size: 12.5px; line-height: 1.45; }
  .ctasks { margin: 6px 0 0; padding-left: 18px; font-size: 13px; line-height: 1.45; }
  .ctasks li + li { margin-top: 6px; }
  .ev { font-size: 12.5px; overflow-wrap: anywhere; }
  /* R17: on a phone the file list comes before the diff. */
  @media (max-width: 759px) { .colside { order: -1; } }
</style>
