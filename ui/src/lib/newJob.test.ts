import { describe, expect, it } from 'vitest';
import { nameFromTicket, nextName, unsentAutonomy, waits } from './newJob';

describe('nameFromTicket', () => {
  it('lower-cases a key and a number', () => {
    expect(nameFromTicket('PAY-412')).toBe('pay-412');
    expect(nameFromTicket('#252')).toBe('252');
  });
  it('drops what a branch name cannot hold and leading dashes', () => {
    expect(nameFromTicket('  --PAY 412!')).toBe('pay412');
    expect(nameFromTicket('#')).toBe('');
    expect(nameFromTicket('')).toBe('');
  });
  it('cuts to 41 characters', () => {
    expect(nameFromTicket('a'.repeat(60))).toBe('a'.repeat(41));
  });
});

describe('nameFromTicket with a title', () => {
  it('appends a slug of the title', () => {
    expect(nameFromTicket('PAY-412', 'Fix: refund retry ignores timeout!')).toBe('pay-412-fix-refund-retry-ignores-timeout');
  });
  it('cuts at a word boundary within 41 characters', () => {
    const n = nameFromTicket('PAY-412', 'Refund retry loop ignores the configured timeout value');
    expect(n.length).toBeLessThanOrEqual(41);
    expect(n).toBe('pay-412-refund-retry-loop-ignores-the');
  });
  it('ignores an empty or symbol-only title', () => {
    expect(nameFromTicket('PAY-412', '!!!')).toBe('pay-412');
    expect(nameFromTicket('PAY-412', null)).toBe('pay-412');
  });
});

describe('nextName', () => {
  const base = { name: '', filled: '', key: 'PAY-412', agent: false };
  it('fills an empty name from the ticket', () => {
    expect(nextName(base)).toEqual({ name: 'pay-412', filled: 'pay-412' });
  });
  it('follows a new key while the name is its own fill', () => {
    expect(nextName({ ...base, name: 'pay-412', filled: 'pay-412', key: 'PAY-9' })).toEqual({ name: 'pay-9', filled: 'pay-9' });
  });
  it('never replaces what the user typed', () => {
    expect(nextName({ ...base, name: 'my-job', filled: 'pay-412', key: 'PAY-9' })).toEqual({ name: 'my-job', filled: 'pay-412' });
    expect(nextName({ ...base, name: 'my-job', filled: '' })).toEqual({ name: 'my-job', filled: '' });
  });
  it('clearing the ticket empties only its own fill', () => {
    expect(nextName({ ...base, name: 'pay-412', filled: 'pay-412', key: '' })).toEqual({ name: '', filled: '' });
    expect(nextName({ ...base, name: 'my-job', filled: '', key: '' })).toEqual({ name: 'my-job', filled: '' });
  });
  it('replaces its own key-only fill with the title name', () => {
    expect(nextName({ ...base, name: 'pay-412', filled: 'pay-412', title: 'Fix refund retry' })).toEqual({ name: 'pay-412-fix-refund-retry', filled: 'pay-412-fix-refund-retry' });
  });
  it('leaves the name alone when an agent names the job', () => {
    expect(nextName({ ...base, agent: true })).toEqual({ name: '', filled: '' });
  });
});

describe('unsentAutonomy', () => {
  it('is the configured value', () => {
    expect(unsentAutonomy('important')).toBe('important');
    expect(unsentAutonomy('ask')).toBe('ask');
  });
  it('is capped by the profile, which never raises it', () => {
    expect(unsentAutonomy('important', 'ask')).toBe('ask');
    expect(unsentAutonomy('ask', 'important')).toBe('ask');
  });
  it('is the default while the settings are not loaded', () => expect(unsentAutonomy(undefined)).toBe('important'));
});

describe('waits', () => {
  const gate = (cls: string) => ({ gate: true, class: cls });
  it('never marks a stage without a gate', () => {
    for (const a of ['ask', 'important', 'never']) expect(waits({ gate: false, class: 'critical' }, false, a)).toBeNull();
  });
  it('ask marks every gated stage', () => {
    for (const c of ['critical', 'routine', 'code', 'human-only']) expect(waits(gate(c), false, 'ask')).not.toBeNull();
  });
  it('important marks critical and human-only', () => {
    expect(waits(gate('critical'), false, 'important')).not.toBeNull();
    expect(waits(gate('human-only'), false, 'important')).not.toBeNull();
    expect(waits(gate('routine'), false, 'important')).toBeNull();
    expect(waits(gate('code'), false, 'important')).toBeNull();
  });
  it('never marks only human-only', () => {
    expect(waits(gate('critical'), false, 'never')).toBeNull();
    expect(waits(gate('human-only'), false, 'never')).not.toBeNull();
  });
  it('a human stage always waits', () => {
    expect(waits(gate('routine'), true, 'never')).not.toBeNull();
  });
});
