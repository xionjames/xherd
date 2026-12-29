const NAME_MAX = 41;

/**
 * A branch-safe job name from a ticket key (`PAY-412` → `pay-412`), followed
 * by a slug of the ticket's title when there is one (`pay-412-fix-refund-retry`,
 * cut at a word boundary); `''` when nothing valid is left.
 */
export function nameFromTicket(key: string, title?: string | null): string {
  const k = key.toLowerCase().replace(/[^a-z0-9-]/g, '').replace(/^-+/, '').slice(0, NAME_MAX);
  const words = (title ?? '').toLowerCase().normalize('NFKD').replace(/\p{M}/gu, '').replace(/[^a-z0-9]+/g, ' ').trim().split(' ').filter(Boolean);
  let name = k;
  for (const w of words) {
    const next = name ? `${name}-${w}` : w;
    if (next.length > NAME_MAX) break;
    name = next;
  }
  return name;
}

/**
 * The name field after the ticket or the description changed. A name the user
 * typed is never replaced; a name this helper filled follows the ticket, or
 * without one the description's first line. An agent names its own job, so its
 * form keeps only a typed name. `filled` is the value last filled in, or `''`.
 */
export function nextName(i: { name: string; filled: string; key: string; agent: boolean; title?: string | null; description?: string }): { name: string; filled: string } {
  if (i.name !== '' && i.name !== i.filled) return { name: i.name, filled: i.filled };
  const name = i.agent ? '' : nameFromTicket(i.key, i.title) || nameFromTicket('', i.description?.trim().split('\n')[0]);
  return { name, filled: name };
}

/**
 * What the New job form will send that differs from its defaults, for the
 * closed More options summary. Without `own` (each stage's agent decides) the
 * runtime, driver, model and tools are not sent.
 */
export function changes(f: {
  pack: string; flow: string; agent: string; base: string; own: boolean; runtime: string;
  driver: string; model: string; mode: string; stageAgents: number; override: boolean;
}): string[] {
  const out: string[] = [];
  const add = (label: string, value: string) => { if (value.trim()) out.push(`${label} ${value.trim()}`); };
  if (f.flow === 'none') out.push('no flow');
  else if (f.pack !== 'xherd') out.push(`flow ${f.pack} / ${f.flow}`);
  else if (f.flow !== 'auto') out.push(`flow ${f.flow}`);
  add('agent', f.agent);
  add('base', f.base);
  if (f.own) {
    add('runtime', f.runtime);
    add('driver', f.driver);
    add('model', f.model);
    add('tools', f.mode);
  }
  if (f.stageAgents > 0) out.push('stage agents');
  if (f.override) out.push('override for all stages');
  return out;
}

/**
 * Where tool permissions `all` come from for the job about to start; empty when
 * nothing runs with it. Same order as `effective` in
 * `crates/xherd-core/src/resolve.rs`: the form's mode (only when `own`), else
 * the agent's, else Settings'; the profile is a ceiling. `runners` has one
 * entry per stage, or the job's agent alone; undefined = no agent.
 */
export function toolsAll(i: {
  own: boolean; mode: string; settings: string; profile?: string;
  runners: readonly ({ name: string; permissionMode?: string } | undefined)[];
}): string[] {
  if (i.profile && i.profile !== 'all') return [];
  if (i.own && i.mode) return i.mode === 'all' ? ['this form'] : [];
  const from = i.runners
    .filter((a) => (a?.permissionMode || i.settings) === 'all')
    .map((a) => (a?.permissionMode ? `agent ${a.name}` : 'Settings'));
  return [...new Set(from)];
}

/**
 * The autonomy a job gets when the request names none: the configured one,
 * which a profile's `ask` lowers (`crates/xherd-core/src/resolve.rs`, R4).
 */
export function unsentAutonomy(configured: unknown, ceiling?: string): 'ask' | 'important' {
  return configured === 'ask' || ceiling === 'ask' ? 'ask' : 'important';
}

/**
 * Why a stage waits for you, or null when it does not. Mirrors
 * `may_auto_approve` in `crates/xherd-core/src/autonomy.rs`: a gate waits when
 * a human is required or the autonomy level does not let it pass.
 */
export function waits(stage: { gate: boolean; class: string }, human: boolean, autonomy: string): string | null {
  if (!stage.gate) return null;
  if (human) return 'Waits for you: this agent needs a human';
  if (stage.class === 'human-only') return 'Waits for you: this stage is always human-only';
  if (autonomy === 'ask') return 'Waits for you: autonomy is Ask';
  if (autonomy === 'important' && stage.class === 'critical') return 'Waits for you: a critical stage';
  return null;
}
