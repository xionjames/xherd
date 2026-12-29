import { describe, expect, it } from 'vitest';
import { bandButton, changeRequest, pendingCount, type Pending } from './pending';
import type { ReviewDecision } from './review';

const empty = (): Pending => ({ items: {}, answers: {} });
const item = (scope: 'doc' | 'diff', path: string, key: string, text: string, quote = 'quoted', ref?: string) =>
  ({ scope, path, key, text, quote, ref });
const withItems = (...items: ReturnType<typeof item>[]): Pending => ({
  items: Object.fromEntries(items.map((i) => [`${i.scope}|${i.path}|${i.key}`, i])),
  answers: {},
});

const fix: ReviewDecision = { action: 'fix', label: 'Fix 2 findings', line: 'Sends 2 findings to the agent.', disabled: false, confirm: [] };
const cont: ReviewDecision = { action: 'continue', label: 'Continue to ship', line: 'Starts the ship step.', disabled: false, confirm: [] };

const button = (count: number, note: string, review?: ReviewDecision) =>
  bandButton({ count, note, approveLabel: 'Approve spec', review });

describe('pendingCount (R2, R6)', () => {
  it('is zero for nothing pending', () => {
    expect(pendingCount(empty(), [])).toBe(0);
  });

  it('counts notes with text, a draft included, and not blank ones', () => {
    const p = withItems(item('doc', 'spec.md', '1', 'why?'), item('diff', 'a.rs', '3', 'half writ'), item('diff', 'a.rs', '4', '   '));
    expect(pendingCount(p, [])).toBe(2);
  });

  it('counts answers to the gate\'s questions only', () => {
    const p: Pending = { items: {}, answers: { 'Which db?': 'sqlite', 'Old question?': 'yes', 'Blank?': ' ' } };
    expect(pendingCount(p, ['Which db?', 'Blank?'])).toBe(1);
  });
});

describe('bandButton (R1-R4, R9)', () => {
  it('approves when nothing is pending (R1)', () => {
    expect(button(0, '')).toMatchObject({ kind: 'approve', label: 'Approve spec' });
    expect(button(0, '   ')).toMatchObject({ kind: 'approve', label: 'Approve spec' });
  });

  it('sends comments when some are pending (R2)', () => {
    expect(button(1, '')).toMatchObject({ kind: 'comments', label: 'Send 1 comment' });
    expect(button(3, '')).toMatchObject({ kind: 'comments', label: 'Send 3 comments' });
  });

  it('sends comments with the note when both are pending (R2)', () => {
    const b = button(2, 'also fix the title');
    expect(b).toMatchObject({ kind: 'comments', label: 'Send 2 comments' });
    expect(b.line).toContain('note');
  });

  it('requests changes for a note alone (R3)', () => {
    expect(button(0, 'please redo')).toMatchObject({ kind: 'changes', label: 'Request changes' });
  });

  it('never offers approval while something is pending (R4)', () => {
    expect(button(1, '').kind).not.toBe('approve');
    expect(button(0, 'x').kind).not.toBe('approve');
    expect(button(1, '', cont).kind).not.toBe('continue');
  });

  it('says what it sends (R4)', () => {
    expect(button(2, '').line).toMatch(/2 comments/);
  });

  it('review gate: findings on fix win, comments are added (R9)', () => {
    expect(button(0, '', fix)).toMatchObject({ kind: 'fix', label: 'Fix 2 findings' });
    const b = button(2, 'note', fix);
    expect(b).toMatchObject({ kind: 'fix', label: 'Fix 2 findings' });
    expect(b.line).toContain('Sends 2 findings to the agent.');
    expect(b.line).toMatch(/2 comments/);
  });

  it('review gate: none on fix falls back to comments, note, then continue (R9)', () => {
    expect(button(1, '', cont)).toMatchObject({ kind: 'comments', label: 'Send 1 comment' });
    expect(button(0, 'x', cont)).toMatchObject({ kind: 'changes', label: 'Request changes' });
    expect(button(0, '', cont)).toMatchObject({ kind: 'continue', label: 'Continue to ship', line: 'Starts the ship step.' });
  });
});

describe('bandButton with open questions (R1, R3)', () => {
  const open = (n: number, count = 0, note = '', review?: ReviewDecision) =>
    bandButton({ count, note, approveLabel: 'Approve plan', review, open: n });

  it('offers to answer instead of approve or continue', () => {
    expect(open(1)).toMatchObject({ kind: 'answer', label: 'Answer 1 open question' });
    expect(open(2, 0, '', cont)).toMatchObject({ kind: 'answer', label: 'Answer 2 open questions' });
  });

  it('gives way to anything pending', () => {
    expect(open(2, 1).kind).toBe('comments');
    expect(open(2, 0, 'redo').kind).toBe('changes');
    expect(open(2, 0, '', fix).kind).toBe('fix');
  });
});

describe('changeRequest', () => {
  it('is empty for nothing pending', () => {
    expect(changeRequest(empty(), [], '  ')).toBe('');
  });

  it('is the note alone', () => {
    expect(changeRequest(empty(), [], ' redo it ')).toBe('redo it');
  });

  it('orders note, document comments and diff comments', () => {
    const p = withItems(
      item('diff', 'src/a.rs', '7', 'rename', 'let x = 1;', 'src/a.rs:7'),
      item('doc', 'spec.md', '2', 'why?', 'The system shall'),
    );
    p.answers = { 'Which db?': ' sqlite ' };
    expect(changeRequest(p, ['Which db?'], 'my note')).toBe(
      [
        'my note',
        '',
        'Review comments on the documents:',
        '',
        'Q: Which db?\nA: sqlite',
        '',
        'spec.md\n> The system shall\nwhy?',
        '',
        'Review comments on the diff:',
        '',
        'src/a.rs:7\n> let x = 1;\nrename',
      ].join('\n'),
    );
  });

  it('leaves out an empty section and a blank comment', () => {
    const p = withItems(item('diff', 'a.rs', '1', 'fix', 'q', 'a.rs:1'), item('diff', 'a.rs', '2', ' ', 'q', 'a.rs:2'));
    expect(changeRequest(p, [], '')).toBe('Review comments on the diff:\n\na.rs:1\n> q\nfix');
  });

  it('writes a Markdown note on the Changes tab under its path', () => {
    const p = withItems(item('diff', 'doc/x.md', '0', 'typo', 'teh'));
    expect(changeRequest(p, [], '')).toBe('Review comments on the diff:\n\ndoc/x.md\n> teh\ntypo');
  });

  it('ignores answers to questions the gate no longer asks', () => {
    const p: Pending = { items: {}, answers: { 'Old?': 'yes' } };
    expect(changeRequest(p, ['New?'], '')).toBe('');
  });
});
