<script lang="ts" module>
  // `badge.label` names a glyph badge (✓, ✕, …) for screen readers and as a tooltip.
  export type Tab = { id: string; label: string; href: string; badge?: { n: string | number; tone?: '' | 'g' | 'h'; label?: string } };
</script>

<script lang="ts">
  // Page or section tabs: links, so each tab has its own URL. Scrolls
  // sideways on a narrow screen. `vertical` is a side bar (put it in an
  // `.aview` next to the content) that folds into a row on a phone.
  let { items, current, label, vertical = false }: { items: Tab[]; current: string; label: string; vertical?: boolean } = $props();
</script>

<nav class={vertical ? 'vnav' : 'tabs'} aria-label={label}>
  {#each items as t (t.id)}
    <a class={vertical ? 'vtb' : 'tb'} class:on={t.id === current} aria-current={t.id === current ? 'page' : undefined} href={t.href}>
      {t.label}{#if t.badge}<span class="tc {t.badge.tone ?? ''}" role={t.badge.label ? 'img' : undefined}
        aria-label={t.badge.label} title={t.badge.label}>{t.badge.n}</span>{/if}
    </a>
  {/each}
</nav>
