<script lang="ts">
  // A compact status (R2): a glyph and a short text, never colour alone. The one
  // badge kind for summary states; a Callout stays for failures the user must fix.
  import type { Status } from '../lib/gitAccess';
  const GLYPH = { ok: '✓', bad: '✕', busy: '…' } as const;
  let { status }: { status: Status } = $props();
</script>

<span class="tc sbadge {status.state === 'ok' ? 'ok' : status.state === 'bad' ? 'h' : ''}" role="status" title={status.label}>
  <span aria-hidden="true">{GLYPH[status.state]}</span>{status.label}</span>

<style>
  .sbadge { display: inline-flex; align-items: baseline; gap: 5px; max-width: 100%; white-space: normal; overflow-wrap: anywhere; }
</style>
