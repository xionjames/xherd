import { describe, it, expect } from 'vitest';
import { phoneInbox, waitTitle } from './inbox';
import type { Job } from './types';
import type { Todo } from './attention.svelte';

const job = (name: string, o: Partial<Job> = {}): Job => ({ id: name, name, status: 'running', statusSince: 0, ...o }) as Job;
const todo = (id: string, due: number): Todo => ({ id, title: id, due, status: 'due' });

describe('waitTitle', () => {
  const docs = (stage: string, role?: string) => job('a', { gate: { kind: 'docs', stage, role } as Job['gate'] });

  it('titles the review gate as a decision, by role', () => {
    expect(waitTitle(docs('check', 'review'))).toBe('Decide the review');
  });

  it('keeps "Approve" for other documents gates', () => {
    expect(waitTitle(docs('spec'))).toBe('Approve spec');
  });
});

describe('phoneInbox', () => {
  it('lists what needs you oldest first', () => {
    const a = job('a', { status: 'waiting-input', statusSince: 30 });
    const b = job('b', { status: 'waiting-input', statusSince: 10 });
    expect(phoneInbox([a, b], [], [a, b]).needs.map((j) => j.name)).toEqual(['b', 'a']);
  });

  it('lists live jobs by name, without the ones in needs and without finished ones', () => {
    const need = job('need', { status: 'waiting-input' });
    const jobs = [job('zed'), need, job('amy', { status: 'watching' }), job('old', { status: 'done' }), job('cut', { status: 'cancelled' })];
    expect(phoneInbox([need], [], jobs).live.map((j) => j.name)).toEqual(['amy', 'zed']);
  });

  it('keeps a job with a waiting card in needs only', () => {
    const q = job('q', { statusSince: 5 });
    const r = phoneInbox([q], [], [q, job('r')]);
    expect(r.needs.map((j) => j.name)).toEqual(['q']);
    expect(r.live.map((j) => j.name)).toEqual(['r']);
  });

  it('lists due TODOs earliest first', () => {
    const r = phoneInbox([], [todo('late', 20), todo('early', 5)], []);
    expect(r.todos.map((t) => t.id)).toEqual(['early', 'late']);
  });

  it('does not change its arguments', () => {
    const jobs = [job('b'), job('a')];
    phoneInbox([], [], jobs);
    expect(jobs.map((j) => j.name)).toEqual(['b', 'a']);
  });
});
