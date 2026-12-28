import { describe, expect, it } from 'vitest';
import { nameFromTicket, nextName, waits } from './newJob';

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
  it('clears its own fill when an agent is picked, never a typed name', () => {
    expect(nextName({ ...base, agent: true, name: 'pay-412', filled: 'pay-412' })).toEqual({ name: '', filled: '' });
    expect(nextName({ ...base, agent: true, name: 'my-job', filled: 'pay-412' })).toEqual({ name: 'my-job', filled: 'pay-412' });
  });
});

describe('nextName without a ticket', () => {
  const base = { name: '', filled: '', key: '', agent: false };
  const fill = (description: string) => nextName({ ...base, description }).name;
  it('slugs the description', () => {
    expect(nextName({ ...base, description: 'Fix the refund retry' })).toEqual({ name: 'fix-the-refund-retry', filled: 'fix-the-refund-retry' });
  });
  it('lets the ticket win', () => {
    expect(nextName({ ...base, key: 'PAY-412', description: 'Fix the refund retry' }).name).toBe('pay-412');
    expect(nextName({ ...base, title: 'Retry ignores timeout', description: 'Fix it' }).name).toBe('retry-ignores-timeout');
  });
  it('keeps a typed name', () => {
    expect(nextName({ ...base, name: 'my-job', description: 'Fix it' })).toEqual({ name: 'my-job', filled: '' });
  });
  it('follows the text while the name is its own fill', () => {
    expect(nextName({ ...base, name: 'fix', filled: 'fix', description: 'Fix it' }).name).toBe('fix-it');
  });
  it('removes accents', () => {
    expect(fill('Arreglar la función de reintento')).toBe('arreglar-la-funcion-de-reintento');
  });
  it('reads the first line only', () => {
    expect(fill('\n\n  Fix the retry\nThe loop never stops.')).toBe('fix-the-retry');
  });
  it('cuts at a word boundary within 41 characters', () => {
    expect(fill('Refund retry loop ignores the configured timeout value')).toBe('refund-retry-loop-ignores-the-configured');
  });
  it('leaves it empty when nothing is usable', () => {
    expect(fill('')).toBe('');
    expect(fill('¿¡ … !?')).toBe('');
    expect(fill('修复重试')).toBe('');
  });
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
