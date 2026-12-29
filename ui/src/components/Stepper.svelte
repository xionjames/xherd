<script lang="ts">
  import type { Job, FlowInfo } from '../lib/types';
  import { steps, stageLabel } from '../lib/flow';
  import { stageRuns } from '../lib/agents';
  import { initials } from '../lib/jobs';
  let { agent, flow }: { agent: Job; flow?: FlowInfo } = $props();
  // Each stage names its agent when the job has any (D26, R42).
  const runs = $derived(flow ? stageRuns(agent, flow.stages) : []);
  const named = $derived(runs.some((r) => r.agent));
</script>

{#if flow}
  <ol class="stepper" aria-label="Progress">
    {#each steps(agent, flow) as s, i (s.stage.id)}
      <!-- A waiting stage is only the current one here: the band and the status badge say "needs you" (R3). -->
      {@const state = s.state === 'now' ? 'cur' : s.state}
      {#if i > 0}<li class="wire" class:ok={state !== 'todo'} aria-hidden="true"></li>{/if}
      <li class="st {state === 'todo' ? '' : state}" aria-current={state === 'cur' ? 'step' : undefined}>
        <i>{#if state === 'ok'}✓{:else if state === 'skip'}–{:else}{i + 1}{/if}</i>
        {stageLabel(s.stage)}
        {#if named && runs[i]?.agent}<span class="t mono" title={runs[i].agent + (runs[i].human ? ' (its gate always waits for you)' : ' runs this stage')}>{initials(runs[i].agent)}{runs[i].human ? ' ✋' : ''}</span>{/if}
        {#if state === 'cur' && agent.status === 'running'}<span class="t">running</span>{:else if state === 'skip'}<span class="t">skipped</span>{/if}
      </li>
    {/each}
  </ol>
{:else}
  <div><span class="pill">No flow</span></div>
{/if}
