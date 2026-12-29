import { describe, expect, it } from 'vitest';
import { choiceOf, decidable, fixMessage, reviewDecision } from './review';
import type { Finding, Severity } from './types';

const f = (id: string, severity: Severity, extra: Partial<Finding> = {}): Finding =>
  ({ id, severity, title: `Title ${id}`, resolved: false, ...extra });

const decide = (findings: Finding[] | null, extra: Partial<Parameters<typeof reviewDecision>[0]> = {}) =>
  reviewDecision({ findings, error: null, choices: {}, next: 'Ship', fresh: false, ...extra });

describe('choices', () => {
  it('defaults blocker and major to fix, minor and left to skip (R1)', () => {
    expect(choiceOf(f('F01', 'blocker'), {})).toBe('fix');
    expect(choiceOf(f('F02', 'major'), {})).toBe('fix');
    expect(choiceOf(f('F03', 'minor'), {})).toBe('skip');
    expect(choiceOf(f('F04', 'blocker', { left: 'by design' }), {})).toBe('skip');
  });

  it("keeps the user's choice (R1)", () => {
    expect(choiceOf(f('F01', 'major'), { F01: 'skip' })).toBe('skip');
    expect(choiceOf(f('F02', 'minor'), { F02: 'fix' })).toBe('fix');
  });

  it('cannot decide a fixed finding or one with a fix task', () => {
    expect(decidable(f('F01', 'major', { resolved: true }))).toBe(false);
    expect(decidable(f('F01', 'major', { fixed: ['T02'] }))).toBe(false);
    expect(decidable(f('F01', 'major'))).toBe(true);
  });
});

describe('reviewDecision', () => {
  it('offers to fix while a finding is on fix (R2, R3)', () => {
    const d = decide([f('F01', 'major'), f('F02', 'blocker')]);
    expect(d).toMatchObject({ action: 'fix', label: 'Fix 2 findings', disabled: false, confirm: [] });
    expect(d.line).toBe('Sends 2 findings to the agent; you come back to this gate when they are fixed.');
  });

  it('says what stays unfixed beside the fixes (R3)', () => {
    const d = decide([f('F01', 'major'), f('F02', 'minor')]);
    expect(d.label).toBe('Fix 1 finding');
    expect(d.line).toBe('Sends 1 finding to the agent; you come back to this gate when it is fixed. 1 finding stays unfixed.');
  });

  it('counts the majors and blockers left unfixed beside the fixes (R3)', () => {
    const d = decide([f('F01', 'major'), f('F02', 'blocker', { left: 'x' }), f('F03', 'minor')]);
    expect(d.line).toBe('Sends 1 finding to the agent; you come back to this gate when it is fixed. 2 findings stay unfixed (1 blocker).');
  });

  it('continues to the next stage when nothing is on fix (R2, R3)', () => {
    const d = decide([f('F01', 'major', { left: 'later' }), f('F02', 'minor'), f('F03', 'minor')]);
    expect(d).toMatchObject({ action: 'continue', label: 'Continue to ship', disabled: false });
    expect(d.line).toBe('Starts the ship step; 3 findings stay unfixed (1 major).');
  });

  it('names blockers and majors, and the fresh session', () => {
    const d = decide([f('F01', 'blocker', { left: 'x' }), f('F02', 'major', { left: 'x' })], { fresh: true });
    expect(d.line).toBe('Starts the ship step in a fresh session; 2 findings stay unfixed (1 blocker, 1 major).');
  });

  it('continues with no findings, or all fixed', () => {
    expect(decide([]).line).toBe('Starts the ship step.');
    expect(decide([f('F01', 'major', { resolved: true })])).toMatchObject({ line: 'Starts the ship step.', confirm: [] });
  });

  it("uses the flow's stage name, or none", () => {
    expect(decide([], { next: 'Release' })).toMatchObject({ label: 'Continue to release', line: 'Starts the release step.' });
    expect(decide([], { next: undefined })).toMatchObject({ label: 'Continue', line: 'Approves the review.' });
  });

  it('asks to confirm only for unfixed majors and blockers (R8)', () => {
    const left = f('F01', 'major', { left: 'later' });
    const pending = f('F02', 'blocker', { fixed: ['T09'] });
    expect(decide([left, pending, f('F03', 'minor')]).confirm).toEqual([left, pending]);
    expect(decide([f('F03', 'minor')]).confirm).toEqual([]);
    expect(decide([f('F01', 'major')], { choices: { F01: 'skip' } }).confirm).toHaveLength(1);
  });

  it('is disabled while loading or unreadable (R7)', () => {
    expect(decide(null)).toMatchObject({ disabled: true, line: 'Loading the findings…', confirm: [] });
    expect(decide([], { error: 'F01 has no severity' })).toMatchObject({
      disabled: true,
      line: 'The findings cannot be read: F01 has no severity',
    });
  });
});

describe('fixMessage', () => {
  const findings = [f('F01', 'major', { location: 'a.rs:3' }), f('F02', 'minor'), f('F03', 'major', { resolved: true })];

  it('lists what to fix and what to leave', () => {
    const m = fixMessage(findings, {}, '');
    expect(m).toMatch(/^Fix these review findings\./);
    expect(m).toContain('(tasks.md, or plan.md in a plan job)');
    expect(m).toContain('\n- F01 (major) Title F01 at a.rs:3\n');
    expect(m).toContain('Do not fix these; leave them in review.md as left, with the reason:\n- F02 (minor) Title F02');
    expect(m).not.toContain('F03');
  });

  it('includes the typed text (R5)', () => {
    expect(fixMessage(findings, {}, '  Rename the helper too. ')).toMatch(/^Rename the helper too\.\n\nFix these review findings\./);
  });
});
