<script lang="ts">
  import Icon from './Icon.svelte';
  import Logo from './Logo.svelte';
  import JumpBox from './JumpBox.svelte';
  import ThemeButton from './ThemeButton.svelte';
  import Bell from './Bell.svelte';
  import { route, href } from '../lib/router.svelte';
  import { failingRequired } from '../lib/setup.svelte';
  import { app } from '../lib/store.svelte';
  import { watchAttention, attentionCount, tabTitle } from '../lib/attention.svelte';
  import { keys } from '../lib/shortcuts.svelte';
  import { reclaim, watchReclaimable } from '../lib/reclaimable.svelte';
  import { human } from '../lib/storage';
  let { blocked = false }: { blocked?: boolean } = $props();
  const failing = $derived(failingRequired().length);
  const attn = $derived(attentionCount());
  $effect(() => { if (!blocked) watchAttention(); });
  $effect(() => { document.title = tabTitle(attn); });
  // Waits for the state: before it, a paired device is not yet known to be one.
  const owner = $derived(!!app.state && !blocked && !app.device);
  $effect(() => { if (owner) return watchReclaimable(); });
  const freeable = $derived(owner && reclaim.size?.bytes ? reclaim.size : null);
  const freeLabel = $derived(freeable ? `${freeable.partial ? 'At least ' : ''}${human(freeable.bytes)} of storage can be deleted` : '');
  const onInbox = $derived(route.path === '/inbox');
  const onTeam = $derived(['/agents', '/flows', '/skills'].some((p) => route.path === p || route.path.startsWith(`${p}/`)));
</script>

<header class="bar">
  <a class="logo" href={href('/')} aria-label="xherd home"><Logo /><b>XHERD</b>{#if app.state?.buildVersion}<span class="ver mono" title="xherd version">{app.state.buildVersion}</span>{/if}</a>
  <nav class="gnav" aria-label="Main">
    {#if !blocked}<a class="gt attn" class:on={onInbox} aria-current={onInbox ? 'page' : undefined}
       href={href('/inbox')} title={attn ? `${attn} need your attention` : 'Nothing needs you'}>Inbox{#if attn}<span class="gcount g">{attn}</span>{/if}</a>{/if}
    <a class="gt home" class:on={route.path === '/' || route.path.startsWith('/jobs')}
       aria-current={route.path === '/' ? 'page' : undefined}
       aria-disabled={blocked} href={blocked ? undefined : href('/')}>Jobs</a>
    {#if !blocked}<a class="gt" class:on={route.path === '/board'} aria-current={route.path === '/board' ? 'page' : undefined}
       href={href('/board')}>Board</a>{/if}
    {#if !blocked && !app.device}<a class="gt" class:on={onTeam} aria-current={onTeam ? 'page' : undefined}
       href={href('/agents')}>Team</a>{/if}
    {#if !blocked}<a class="gt" class:on={route.path === '/todos'} aria-current={route.path === '/todos' ? 'page' : undefined}
       href={href('/todos')}>TODOs</a>{/if}
    {#if !blocked && !app.device}<a class="gt" class:on={route.path === '/time'} aria-current={route.path === '/time' ? 'page' : undefined}
       href={href('/time')}>Time</a>{/if}
    {#if !blocked && !app.device}<a class="gt" class:on={route.path === '/usage'} aria-current={route.path === '/usage' ? 'page' : undefined}
       href={href('/usage')}>Usage</a>{/if}
    {#if !app.device && (failing || route.path === '/setup')}<a class="gt" class:on={route.path === '/setup'} aria-current={route.path === '/setup' ? 'page' : undefined}
       href={href('/setup')}>Setup checks{#if failing}<span class="gcount g">{failing}</span>{/if}</a>{/if}
  </nav>
  <div class="grow"></div>
  {#if app.device && app.deviceName}<span class="muted mono" title="This browser is a paired device: a remote control for this machine, without settings or terminals">{app.deviceName}</span>{/if}
  {#if !blocked && !app.device}<JumpBox />{/if}
  {#if !blocked}<Bell />{/if}
  <button class="bb hide-sm" aria-label="Keyboard shortcuts (?)" title="Keyboard shortcuts (?)" onclick={() => (keys.overlay = true)}><Icon name="keyboard" /></button>
  {#if freeable}<a class="bb disk" href={href('/settings', { tab: 'storage' })} aria-label={freeLabel} title={freeLabel}>
    <Icon name="disk" /><span class="num hide-sm">{human(freeable.bytes)}</span></a>{/if}
  <ThemeButton />
  {#if !app.device}<a class="bb" class:on={route.path === '/settings'} href={href('/settings')} aria-label="Settings"
     aria-current={route.path === '/settings' ? 'page' : undefined}><Icon name="settings" /></a>{/if}
  {#if !blocked}
    <a class="btn primary newb" href={href('/new')} aria-label="New job"><Icon name="plus" /><span class="nl">New job</span></a>
  {/if}
</header>
