import { describe, expect, it, vi } from 'vitest';
const go = vi.hoisted(() => vi.fn());
vi.mock('./store.svelte', () => ({ jobByName: (id: string) => (id === 'A1' ? { name: 'a' } : undefined) }));
vi.mock('./router.svelte', () => ({ go }));
import { addNotice, BLOCK_TEXT, browserBlock, notices, open, settle, showInPage } from './notices.svelte';
import type { Job } from './types';

const agent = (status: Job['status'], gate?: Job['gate']) =>
  ({ id: 'A1', name: 'a', status, gate }) as Job;
const read = (kind: string) => notices.list.find((n) => n.jobId === 'A1' && n.kind === kind)!.read;

describe('settle', () => {
  it('marks read the notices whose wait is over, and only those', () => {
    notices.list = [];
    for (const k of ['gate', 'blocked', 'idle', 'pr']) addNotice('A1', k, k);
    addNotice('B2', 'gate', 'other agent');
    const gate = { kind: 'question', text: 'q' } as const;

    settle(agent('blocked', gate)); // still blocked at its gate
    expect(['gate', 'blocked', 'idle', 'pr'].map(read)).toEqual([false, false, true, false]);

    settle(agent('running', gate)); // changes requested: running again
    expect(['gate', 'blocked', 'pr'].map(read)).toEqual([true, true, false]);
    expect(notices.list.find((n) => n.jobId === 'B2')!.read).toBe(false);
  });

  it('marks a gate notice read once the gate is approved', () => {
    notices.list = [];
    addNotice('A1', 'gate', 'held');
    settle(agent('waiting-input', { kind: 'question', text: 'q' }));
    expect(read('gate')).toBe(false);
    settle(agent('waiting-input'));
    expect(read('gate')).toBe(true);
  });
});

describe('browserBlock', () => {
  const env = (secure: boolean, notification: boolean, permission?: NotificationPermission) =>
    ({ secure, notification, permission });

  it('says why browser notifications cannot be on, the insecure page first', () => {
    expect(browserBlock(env(false, false))).toBe('insecure');
    expect(browserBlock(env(false, true, 'denied'))).toBe('insecure');
    expect(browserBlock(env(true, false))).toBe('unsupported');
    expect(browserBlock(env(true, true, 'denied'))).toBe('denied');
  });

  it('is null on a secure page that may still ask or already may', () => {
    expect(browserBlock(env(true, true, 'default'))).toBeNull();
    expect(browserBlock(env(true, true, 'granted'))).toBeNull();
  });

  it('has a sentence for each reason, the insecure one naming localhost', () => {
    expect(BLOCK_TEXT.insecure).toContain('127.0.0.1');
    expect(BLOCK_TEXT.denied).toContain('blocked');
    expect(BLOCK_TEXT.unsupported).toContain('does not support');
  });
});

describe('showInPage', () => {
  it('shows a browser notification only when it is on and push is not (R15)', () => {
    expect(showInPage(true, false)).toBe(true);
    expect(showInPage(true, true)).toBe(false);
    expect(showInPage(false, false)).toBe(false);
    expect(showInPage(false, true)).toBe(false);
  });
});

describe('open', () => {
  it('opens the Pull request tab for a pull request notice, the job page for the rest', () => {
    notices.list = [];
    addNotice('A1', 'pr', 'conflict');
    addNotice('A1', 'gate', 'gate');
    open(notices.list.find((n) => n.kind === 'pr')!);
    expect(go).toHaveBeenLastCalledWith('/jobs/a', { s: 'pr' });
    open(notices.list.find((n) => n.kind === 'gate')!);
    expect(go).toHaveBeenLastCalledWith('/jobs/a', {});
  });
});
