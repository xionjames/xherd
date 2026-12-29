import { describe, expect, it } from 'vitest';
import { changes, nameFromTicket, nextName, toolsAll, unsentAutonomy, waits } from './newJob';

describe('changes', () => {
  const base = { pack: 'xherd', flow: 'auto', agent: '', base: '', own: true, runtime: '', driver: '', model: '', mode: '', stageAgents: 0, override: false };
  it('is empty for what the form sends by default', () => {
    expect(changes(base)).toEqual([]);
    expect(changes({ ...base, model: '  ', base: ' ' })).toEqual([]);
  });
  it('names each setting that differs', () => {
    expect(changes({ ...base, flow: 'feature', base: 'dev', runtime: 'codex', driver: 'acp', model: ' opus ', mode: 'auto', stageAgents: 1, override: true }))
      .toEqual(['flow feature', 'base dev', 'runtime codex', 'driver acp', 'model opus', 'tools auto', 'stage agents', 'override for all stages']);
  });
  it('names no flow, the agent and another pack', () => {
    expect(changes({ ...base, flow: 'none', agent: 'coder' })).toEqual(['no flow', 'agent coder']);
    expect(changes({ ...base, pack: 'acme' })).toEqual(['flow acme / auto']);
  });
  it("leaves out what each stage's agent owns, which is not sent", () => {
    expect(changes({ ...base, own: false, runtime: 'codex', driver: 'acp', model: 'opus', mode: 'all' })).toEqual([]);
  });
});

describe('toolsAll', () => {
  const base = { own: true, mode: '', settings: 'edits', runners: [undefined] };
  const loose = { name: 'loose', permissionMode: 'all' as const };
  const plain = { name: 'plain' };
  it('is empty when nobody runs with all', () => {
    expect(toolsAll(base)).toEqual([]);
  });
  it('reads the form first, over Settings and the agent', () => {
    expect(toolsAll({ ...base, mode: 'all' })).toEqual(['this form']);
    expect(toolsAll({ ...base, mode: 'edits', settings: 'all', runners: [loose] })).toEqual([]);
  });
  it("takes the job agent's mode, else Settings", () => {
    expect(toolsAll({ ...base, runners: [loose] })).toEqual(['agent loose']);
    expect(toolsAll({ ...base, settings: 'all', runners: [plain] })).toEqual(['Settings']);
    expect(toolsAll({ ...base, settings: 'all', runners: [{ name: 'safe', permissionMode: 'ask' }] })).toEqual([]);
  });
  it('checks every stage and names each source once', () => {
    expect(toolsAll({ ...base, own: false, settings: 'all', runners: [undefined, plain, loose, loose] }))
      .toEqual(['Settings', 'agent loose']);
  });
  it("ignores the form's mode while each stage's agent owns it", () => {
    expect(toolsAll({ ...base, own: false, mode: 'all', runners: [plain] })).toEqual([]);
  });
  it('applies an override to all stages', () => {
    expect(toolsAll({ ...base, mode: 'edits', runners: [loose, plain] })).toEqual([]);
  });
  it('is lowered by the profile, which never raises', () => {
    expect(toolsAll({ ...base, mode: 'all', profile: 'auto' })).toEqual([]);
    expect(toolsAll({ ...base, profile: 'all' })).toEqual([]);
    expect(toolsAll({ ...base, mode: 'all', profile: 'all' })).toEqual(['this form']);
  });
});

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
