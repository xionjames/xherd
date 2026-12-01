/** A branch-safe job name from a ticket key (`PAY-412` → `pay-412`); `''` when nothing valid is left. */
export function nameFromTicket(key: string): string {
  return key.toLowerCase().replace(/[^a-z0-9-]/g, '').replace(/^-+/, '').slice(0, 41);
}

/**
 * The name field after the ticket changed. An agent names its own job, and a
 * name the user typed is never replaced; a name this helper filled follows the
 * ticket. `filled` is the value last filled in, or `''`.
 */
export function nextName(i: { name: string; filled: string; key: string; agent: boolean }): { name: string; filled: string } {
  if (i.agent || (i.name !== '' && i.name !== i.filled)) return { name: i.name, filled: i.filled };
  const name = nameFromTicket(i.key);
  return { name, filled: name };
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
