// Settings → Git access: its sub-tabs, the status each one shows as a badge,
// and how an import from the user's gitconfig merges into the forms (R1, R2,
// R7, R12). Pure, so the components and the tests share it.
import type { GitFinding, GitHost, GitImport } from './types';

export const SUBS = [
  { id: 'identity', label: 'Identity' },
  { id: 'hosts', label: 'Hosts' },
  { id: 'gitconfig', label: 'Your gitconfig' },
] as const;
export type Sub = (typeof SUBS)[number]['id'];

/** The sub-tab named by `?sub=`, else the first. */
export const subOf = (query: URLSearchParams): Sub =>
  SUBS.find((s) => s.id === query.get('sub'))?.id ?? 'identity';

/** ok: works; bad: needs the user; busy: being checked. Never shown by colour
 *  alone: `badge` pairs it with a glyph and a label. */
export type State = 'ok' | 'bad' | 'busy';
export interface Status { state: State; label: string }

const GLYPH: Record<State, string> = { ok: '✓', bad: '✕', busy: '…' };
export const badge = (s: Status) => ({ n: GLYPH[s.state], tone: s.state === 'bad' ? ('h' as const) : ('' as const), label: s.label });

type Identity = { name: string; email: string };

/** The commit identity's state. `own` is the user's global gitconfig identity,
 *  used natively when xherd has none (R12a). */
export function identityStatus(name: string, email: string, own: Identity | null, dirty: boolean): Status {
  if (dirty) return { state: 'bad', label: 'Unsaved changes to the identity' };
  if (name.trim() && email.trim()) return { state: 'ok', label: `Agents commit as ${name} <${email}>` };
  if (own) return { state: 'ok', label: `Using your gitconfig: ${own.name} <${own.email}>` };
  return { state: 'bad', label: 'Not set: git refuses to commit without a name and email' };
}

type Doctor = Record<string, { findings: GitFinding[] | null; running: boolean } | undefined>;
export interface HostStatus { state: State; failure?: GitFinding }

/** One host's state from its access check, with the first failure (R5). A
 *  host not checked yet counts as being checked: the check runs on open. */
export function hostStatus(d: Doctor[string]): HostStatus {
  if (!d || d.running || !d.findings) return { state: 'busy' };
  const failure = d.findings.find((f) => !f.ok);
  return failure ? { state: 'bad', failure } : { state: 'ok' };
}

/** The Hosts sub-tab's state and each host's. */
export function hostsStatus(rows: Pick<GitHost, 'host'>[], doctor: Doctor): Status & { hosts: Record<string, HostStatus> } {
  const hosts = Object.fromEntries(rows.map((r) => [r.host, hostStatus(doctor[r.host])]));
  const names = rows.map((r) => r.host);
  const failing = names.filter((h) => hosts[h].state === 'bad');
  if (!names.length) return { state: 'bad', label: 'No host: agents cannot clone or push', hosts };
  if (failing.length) return { state: 'bad', label: `Access fails for ${failing.join(', ')}`, hosts };
  if (names.some((h) => hosts[h].state === 'busy')) return { state: 'busy', label: 'Checking access…', hosts };
  return { state: 'ok', label: `Access works for ${names.join(', ')}`, hosts };
}

/** Checklist keys of an import's items. */
export const IDENTITY = 'identity';
export const ruleKey = (scope: string) => `rule:${norm(scope)}`;
export const hostKey = (host: string) => `host:${host.toLowerCase()}`;
const norm = (scope: string) => scope.trim().replace(/\/+$/, '').toLowerCase();

type IdentityForm = Identity & { rules: { scope: string; name: string; email: string }[] };

/** The identity form with the ticked import items applied: the default identity
 *  replaced, a rule for an owner already present replaced in place, a new one
 *  appended (R12). Unticked items change nothing. */
export function mergeIdentity(form: IdentityForm, imp: GitImport, ticked: Set<string>): IdentityForm {
  const out = { ...form, rules: form.rules.map((r) => ({ ...r })) };
  if (imp.identity && ticked.has(IDENTITY)) Object.assign(out, imp.identity);
  for (const { scope, name, email } of imp.rules) {
    if (!ticked.has(ruleKey(scope))) continue;
    const at = out.rules.findIndex((r) => norm(r.scope) === norm(scope));
    if (at >= 0) out.rules[at] = { scope, name, email };
    else out.rules.push({ scope, name, email });
  }
  return out;
}

/** The host rows with the ticked import rows applied, through `toRow` (the
 *  form's row shape): a host already present, implicit or not, is replaced in
 *  place by an ordinary row, a new one appended. The import's `from` (a file
 *  name) is dropped: on a row it would mark it implicit and never saved. */
export function mergeHosts<R extends GitHost>(rows: R[], imp: GitImport, ticked: Set<string>, toRow: (h: GitHost) => R): R[] {
  const out = [...rows];
  for (const { from: _f, ...h } of imp.hosts) {
    if (!ticked.has(hostKey(h.host))) continue;
    const at = out.findIndex((r) => r.host.toLowerCase() === h.host.toLowerCase());
    if (at >= 0) out[at] = toRow(h);
    else out.push(toRow(h));
  }
  return out;
}
