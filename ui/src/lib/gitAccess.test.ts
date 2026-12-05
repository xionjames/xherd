import { describe, expect, it } from 'vitest';
import { IDENTITY, badge, hostKey, hostsStatus, identityStatus, mergeHosts, mergeIdentity, ruleKey, subOf } from './gitAccess';
import type { GitFinding, GitHost, GitImport } from './types';

describe('subOf', () => {
  it('reads the sub-tab from the query, else the first', () => {
    expect(subOf(new URLSearchParams('tab=git&sub=hosts'))).toBe('hosts');
    expect(subOf(new URLSearchParams('tab=git&sub=gitconfig'))).toBe('gitconfig');
    expect(subOf(new URLSearchParams('tab=git'))).toBe('identity');
    expect(subOf(new URLSearchParams('tab=git&sub=nope'))).toBe('identity');
  });
});

describe('identityStatus', () => {
  const own = { name: 'Own', email: 'own@example.com' };
  it('is ok once name and email are set and saved', () => {
    expect(identityStatus('Ann', 'ann@example.com', null, false)).toEqual({ state: 'ok', label: 'Agents commit as Ann <ann@example.com>' });
  });
  it('needs the user while changes are unsaved', () => {
    expect(identityStatus('Ann', 'ann@example.com', own, true).state).toBe('bad');
  });
  it('falls back on the global gitconfig identity, else is not set', () => {
    expect(identityStatus('', '', own, false)).toEqual({ state: 'ok', label: 'Using your gitconfig: Own <own@example.com>' });
    expect(identityStatus('Ann', ' ', null, false).state).toBe('bad');
  });
});

describe('hostsStatus', () => {
  const ok: GitFinding = { id: 'https', label: 'HTTPS', ok: true, detail: '' };
  const ssh: GitFinding = { id: 'ssh', label: 'SSH', ok: false, detail: 'denied' };
  const key: GitFinding = { id: 'ssh-host-key', label: 'Host key', ok: false, detail: '' };
  const rows = [{ host: 'github.com' }, { host: 'gitlab.com' }];

  it('needs a host', () => {
    expect(hostsStatus([], {}).state).toBe('bad');
  });
  it('is busy while a host is unchecked or running', () => {
    const s = hostsStatus(rows, { 'github.com': { findings: [ok], running: false } });
    expect(s.state).toBe('busy');
    expect(s.hosts['gitlab.com']).toEqual({ state: 'busy' });
    expect(hostsStatus(rows, {
      'github.com': { findings: [ok], running: false }, 'gitlab.com': { findings: [ok], running: true },
    }).state).toBe('busy');
  });
  it('names failing hosts with their first failure', () => {
    const s = hostsStatus(rows, { 'github.com': { findings: [ok], running: false }, 'gitlab.com': { findings: [ok, ssh, key], running: false } });
    expect(s).toMatchObject({ state: 'bad', label: 'Access fails for gitlab.com' });
    expect(s.hosts['gitlab.com']).toEqual({ state: 'bad', failure: ssh });
    expect(s.hosts['github.com']).toEqual({ state: 'ok' });
  });
  it('is ok when every host passes', () => {
    const s = hostsStatus(rows, { 'github.com': { findings: [ok], running: false }, 'gitlab.com': { findings: [ok], running: false } });
    expect(s).toMatchObject({ state: 'ok', label: 'Access works for github.com, gitlab.com' });
  });
});

describe('badge', () => {
  it('pairs the state with a glyph and a label', () => {
    expect(badge({ state: 'bad', label: 'x' })).toEqual({ n: '✕', tone: 'h', label: 'x' });
    expect(badge({ state: 'ok', label: 'y' })).toEqual({ n: '✓', tone: '', label: 'y' });
    expect(badge({ state: 'busy', label: 'z' }).n).toBe('…');
  });
});

const host = (h: string, extra: Partial<GitHost> = {}): GitHost =>
  ({ host: h, protocols: ['https'], credential: 'provider', preferHttps: false, preferSsh: false, ...extra });

const imp: GitImport = {
  source: 'global',
  identity: { name: 'Imp', email: 'imp@example.com' },
  rules: [
    { scope: 'github.com/acme', name: 'Work', email: 'w@acme.com', from: '~/.gitconfig-acme' },
    { scope: 'gitlab.com/me', name: 'Me', email: 'me@example.com', from: '~/.gitconfig' },
  ],
  hosts: [
    { ...host('github.com', { username: 'imp' }), from: '~/.gitconfig' },
    { ...host('git.acme.dev', { credential: 'none', caFile: '/ca.pem' }), from: '~/.gitconfig' },
  ],
  skipped: [],
  includesManaged: false,
};

describe('mergeIdentity', () => {
  const form = { name: 'Ann', email: 'ann@example.com', rules: [{ scope: 'GitHub.com/acme/', name: 'Old', email: 'old@acme.com' }] };

  it('changes nothing when nothing is ticked', () => {
    expect(mergeIdentity(form, imp, new Set())).toEqual(form);
  });
  it('replaces the identity and a present owner, appends a new one', () => {
    const out = mergeIdentity(form, imp, new Set([IDENTITY, ruleKey('github.com/acme'), ruleKey('gitlab.com/me')]));
    expect(out).toEqual({
      name: 'Imp', email: 'imp@example.com',
      rules: [
        { scope: 'github.com/acme', name: 'Work', email: 'w@acme.com' },
        { scope: 'gitlab.com/me', name: 'Me', email: 'me@example.com' },
      ],
    });
    expect(form.rules[0].name).toBe('Old');
  });
  it('keeps a present owner that is not ticked', () => {
    const out = mergeIdentity(form, imp, new Set([ruleKey('gitlab.com/me')]));
    expect(out.name).toBe('Ann');
    expect(out.rules.map((r) => r.name)).toEqual(['Old', 'Me']);
  });
});

describe('mergeHosts', () => {
  type Row = GitHost & { token: string };
  const toRow = (h: GitHost): Row => ({ ...h, token: '' });
  const rows: Row[] = [
    { ...host('github.com'), from: 'github', token: '' },
    { ...host('bitbucket.org'), token: 'kept' },
  ];

  it('changes nothing when nothing is ticked', () => {
    expect(mergeHosts(rows, imp, new Set(), toRow)).toEqual(rows);
  });
  it('replaces a present host in place, appends a new one, and drops the file name', () => {
    const out = mergeHosts(rows, imp, new Set([hostKey('GitHub.com'), hostKey('git.acme.dev')]), toRow);
    expect(out.map((r) => r.host)).toEqual(['github.com', 'bitbucket.org', 'git.acme.dev']);
    expect(out[0]).toEqual({ ...host('github.com', { username: 'imp' }), token: '' });
    expect(out[0].from).toBeUndefined();
    expect(out[1].token).toBe('kept');
    expect(out[2]).toMatchObject({ credential: 'none', caFile: '/ca.pem' });
    expect(out[2].from).toBeUndefined();
  });
});
