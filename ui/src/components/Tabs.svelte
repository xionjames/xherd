<script lang="ts" module>
  // `badge.label` names a glyph badge (✓, ✕, …) for screen readers and as a tooltip.
  export type Tab = { id: string; label: string; href: string; badge?: { n: string | number; tone?: '' | 'g' | 'h'; label?: string } };
</script>

<script lang="ts">
  // Page or section tabs: links, so each tab has its own URL. Scrolls
  // sideways on a narrow screen.
  let { items, current, label }: { items: Tab[]; current: string; label: string } = $props();
</script>

<nav class="tabs" aria-label={label}>
  {#each items as t (t.id)}
    <a class="tb" class:on={t.id === current} aria-current={t.id === current ? 'page' : undefined} href={t.href}>
      {t.label}{#if t.badge}<span class="tc {t.badge.tone ?? ''}" role={t.badge.label ? 'img' : undefined}
        aria-label={t.badge.label} title={t.badge.label}>{t.badge.n}</span>{/if}
    </a>
  {/each}
</nav>
