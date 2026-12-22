import { describe, it, expect } from 'vitest';
import { decisionTab, needs, waitDetail, waitSays } from './inbox';
import type { Job } from './types';
import type { Todo } from './attention.svelte';

const job = (name: string, o: object = {}): Job => ({ id: name, name, status: 'waiting-input', statusSince: 0, ...o }) as Job;
const todo = (id: string, due: number): Todo => ({ id, title: id, due, status: 'due' });
const docs = (stage: string, role: string, o = {}) => job('a', { gate: { kind: 'docs', stage, role, files: [], ...o } });

describe('waitSays', () => {
  it('says what each gate wants', () => {
    expect(waitSays(docs('design', 'design'))).toBe('wants you to approve the design');
    expect(waitSays(docs('check', 'review'))).toBe('has its review ready for your decision');
    expect(waitSays(docs('pr-review', 'pr'))).toBe('wants you to decide on PR comments');
    expect(waitSays(job('a', { gate: { kind: 'commit', id: 'C03', subject: 's', files: [] } }))).toBe('wants you to review commit C03');
    expect(waitSays(job('a', { gate: { kind: 'pr-replies', count: 1 } }))).toBe('has 1 PR reply to approve');
    expect(waitSays(job('a', { status: 'blocked' }))).toBe('is blocked');
  });

  it('puts a waiting permission or question first', () => {
    expect(waitSays(job('a', { status: 'blocked', waiting: [{ kind: 'permission' }] }))).toBe('asks for your permission');
    expect(waitSays(job('a', { status: 'running', waiting: [{ kind: 'question' }] }))).toBe('asks you a question');
  });
});

describe('waitDetail', () => {
  it('lists the facts of a gate, and why it is held', () => {
    expect(waitDetail(job('a', { gate: { kind: 'commit', id: 'C03', subject: 'Add export', files: ['a', 'b'], needsHuman: 'sensitive path' } })))
      .toBe('Add export · 2 files · held: sensitive path');
    expect(waitDetail(docs('spec', 'spec', { questions: ['q'] }))).toBe('1 open question');
    expect(waitDetail(docs('spec', 'spec'))).toBe('');
  });

  it('gives the reason of a block', () => {
    expect(waitDetail(job('a', { status: 'blocked', blockReason: 'git access' }))).toBe('git access');
  });
});

describe('decisionTab', () => {
  it('opens a flow pick on the job, not on its pull request', () => {
    expect(decisionTab(job('a', { gate: { kind: 'flow-pick', pack: 'xherd', flow: 'bugfix', reason: '' } }))).toBe('terminal');
  });
});

describe('needs', () => {
  const jobs = [job('mid', { statusSince: 20 }), job('old', { statusSince: 10 })];
  const ids = (o: 'newest' | 'oldest') => needs(jobs, [todo('new', 30)], o).map((n) => n.id);

  it('mixes jobs and TODOs by time, either way', () => {
    expect(ids('newest')).toEqual(['t:new', 'j:mid', 'j:old']);
    expect(ids('oldest')).toEqual(['j:old', 'j:mid', 't:new']);
  });

  it('does not change its arguments', () => {
    ids('oldest');
    expect(jobs.map((j) => j.name)).toEqual(['mid', 'old']);
  });
});
