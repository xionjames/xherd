import { beforeEach, describe, expect, it } from 'vitest';
import { agentLabel, cardButtons, cardForm, cardFromEvent, cardFromWaiting, cardNote, deviceLink, fold, formAnswers, groupTools, jobView, linkPaths, resolutionText, runningTool, saveJobView, slashMatches, togglePick, toolsLabel } from './chat';
import type { ChatBody, ChatEvent } from './types';

let seq = 0;
const ev = (body: ChatBody): ChatEvent => ({ seq: ++seq, at: seq, ...body }) as ChatEvent;
const tool = (id: string, status: 'running' | 'ok' | 'error', result?: string) =>
  ev({ kind: 'tool', id, name: 'Bash', summary: `Bash: ${id}`, status, result });

describe('fold (R8)', () => {
  it('keeps the latest event per tool id at the first position', () => {
    const { items } = fold([ev({ kind: 'assistant', text: 'a' }), tool('t1', 'running'), ev({ kind: 'assistant', text: 'b' }), tool('t1', 'ok', 'done')]);
    expect(items.map((i) => i.kind)).toEqual(['assistant', 'tool', 'assistant']);
    expect(items[1]).toMatchObject({ status: 'ok', result: 'done' });
  });
  it('keeps the latest plan apart, drops status and unknown lines', () => {
    const { items, plan } = fold([
      ev({ kind: 'plan', items: [{ text: 'a', status: 'pending' }] }),
      ev({ kind: 'status', state: 'working' }),
      ev({ kind: 'unknown', raw: '{}' }),
      ev({ kind: 'plan', items: [{ text: 'a', status: 'completed' }] }),
    ]);
    expect(items).toEqual([]);
    expect(plan).toEqual([{ text: 'a', status: 'completed' }]);
  });
  it('marks messages xherd typed', () => {
    const { items } = fold([ev({ kind: 'user', text: '/xherd:next', source: 'xherd' }), ev({ kind: 'user', text: 'hi', source: 'user' })]);
    expect(items.map((i) => i.xherd)).toEqual([true, undefined]);
  });
  it('shows a recorded slash command as it was typed (#394 R4)', () => {
    const text = (t: string) => fold([ev({ kind: 'user', text: t, source: 'xherd' })]).items[0];
    const head = '<command-message>xherd:commit</command-message>\n<command-name>/xherd:commit</command-name>';
    expect(text(`${head}\n<command-args>C05</command-args>`)).toMatchObject({ text: '/xherd:commit C05', xherd: true });
    expect(text(head)).toMatchObject({ text: '/xherd:commit' });
    // The runtime's own commands: name first, empty arguments.
    const own = '<command-name>/compact</command-name>\n<command-message>compact</command-message>\n<command-args></command-args>';
    expect(fold([ev({ kind: 'user', text: own, source: 'user' })]).items[0]).toMatchObject({ text: '/compact' });
    expect(text(`${head}\n<command-args>a <b>\nc</command-args>`)).toMatchObject({ text: '/xherd:commit a <b>\nc' });
  });
  it('leaves a message that only mentions the tags, and agent text, alone', () => {
    const t = 'what is <command-name>/x</command-name>?';
    const { items } = fold([ev({ kind: 'user', text: t, source: 'user' }), ev({ kind: 'assistant', text: '<command-name>/x</command-name>' })]);
    expect(items.map((i) => (i.kind === 'user' || i.kind === 'assistant' ? i.text : ''))).toEqual([t, '<command-name>/x</command-name>']);
  });
  it('replaces a waiting card with its resolved one', () => {
    const q = { kind: 'permission' as const, id: 'p1', tool: 'Bash', summary: 'ls', options: ['allow' as const, 'deny' as const] };
    const { items } = fold([
      ev({ ...q, state: { state: 'waiting' } }),
      ev({ ...q, state: { state: 'answered', answer: 'allow', from: 'inbox' } }),
    ]);
    expect(items).toHaveLength(1);
    expect(items[0]).toMatchObject({ state: { state: 'answered', from: 'inbox' } });
  });
});

describe('agentLabel (#394 R1, R2)', () => {
  it('is the agent stored on the event, else Agent', () => {
    const e = ev({ kind: 'assistant', text: 'a' });
    expect(agentLabel({ ...e, agent: 'Coder' })).toBe('Coder');
    expect(agentLabel(e)).toBe('Agent');
  });
});

describe('runningTool', () => {
  it('is the last running tool, or null', () => {
    const { items } = fold([tool('a', 'running'), tool('b', 'ok'), tool('c', 'running')]);
    expect(runningTool(items)).toBe('Bash: c');
    expect(runningTool(fold([tool('a', 'ok')]).items)).toBeNull();
  });
});

describe('groupTools', () => {
  it('folds consecutive calls into one row, split by anything else', () => {
    const { items } = fold([tool('a', 'ok'), tool('b', 'error'), ev({ kind: 'assistant', text: 'x' }), tool('c', 'running')]);
    const rows = groupTools(items);
    expect(rows.map((r) => r.kind)).toEqual(['tools', 'assistant', 'tools']);
    expect(rows.flatMap((r) => (r.kind === 'tools' ? [[r.id, toolsLabel(r.calls)]] : []))).toEqual([
      ['a', 'Ran 2 commands · 1 failed'],
      ['c', 'Running 1 command'],
    ]);
  });
});

describe('resolutionText (R23)', () => {
  it('says who answered, or why nobody did', () => {
    expect(resolutionText({ state: 'waiting' })).toBeNull();
    expect(resolutionText({ state: 'answered', answer: 'Allow', from: 'inbox' })).toBe('Allow · in the Inbox');
    expect(resolutionText({ state: 'answered', answer: 'Deny', from: 'chat' })).toBe('Deny · in the chat');
    expect(resolutionText({ state: 'answered', answer: 'Allow', from: 'cli' })).toBe('Allow · from the CLI');
    expect(resolutionText({ state: 'in-terminal' })).toMatch(/terminal/);
    expect(resolutionText({ state: 'timed-out' })).toMatch(/No answer/);
    expect(resolutionText({ state: 'lost' })).toMatch(/restarted/);
    expect(resolutionText({ state: 'session-ended' })).toMatch(/session ended/);
  });
});

describe('jobView (R7)', () => {
  beforeEach(() => {
    const m = new Map<string, string>();
    Object.assign(globalThis, {
      localStorage: { getItem: (k: string) => m.get(k) ?? null, setItem: (k: string, v: string) => void m.set(k, v) },
    });
  });
  it('opens on the config view without a choice', () => {
    expect(jobView('a', true, 'chat')).toBe('chat');
    expect(jobView('a', true, 'terminal')).toBe('terminal');
    expect(jobView('a', true, undefined)).toBe('terminal');
  });
  it('remembers the choice per job', () => {
    saveJobView('a', 'terminal');
    expect(jobView('a', true, 'chat')).toBe('terminal');
    expect(jobView('b', true, 'chat')).toBe('chat');
  });
  it('is the terminal for a runtime without chat, whatever was chosen', () => {
    saveJobView('a', 'chat');
    expect(jobView('a', false, 'chat')).toBe('terminal');
  });
  it('survives blocked storage', () => {
    Object.assign(globalThis, { localStorage: { getItem: () => { throw new Error('no'); }, setItem: () => { throw new Error('no'); } } });
    expect(jobView('a', true, 'chat')).toBe('chat');
    expect(() => saveJobView('a', 'chat')).not.toThrow();
  });
});

describe('slashMatches (R12)', () => {
  const cmds = ['/xherd:next', '/xherd:review', '/compact', '/clear'];
  it('filters by prefix while the first word is typed', () => {
    expect(slashMatches('/', cmds)).toEqual(cmds);
    expect(slashMatches('/c', cmds)).toEqual(['/compact', '/clear']);
    expect(slashMatches('/XHERD:r', cmds)).toEqual(['/xherd:review']);
  });
  it('is empty for plain text or once arguments start', () => {
    expect(slashMatches('hello', cmds)).toEqual([]);
    expect(slashMatches('/compact now', cmds)).toEqual([]);
    expect(slashMatches('', cmds)).toEqual([]);
  });
});

describe('linkPaths (R9)', () => {
  const href = (p: string) => ({ href: `/f?path=${p}`, download: true });
  const wd = '/w/job';
  it('links a path under the worktree', () => {
    expect(linkPaths('<p>see /w/job/src/a.rs now</p>', wd, href)).toBe(
      '<p>see <a href="/f?path=/w/job/src/a.rs" download>/w/job/src/a.rs</a> now</p>',
    );
  });
  it('leaves other paths, the worktree itself and escapes out of it', () => {
    for (const t of ['/etc/passwd', '/w/job', '/w/job/../x/a', '/w/jobs/a']) {
      expect(linkPaths(`<p>${t}</p>`, wd, href)).toBe(`<p>${t}</p>`);
    }
  });
  it('does not touch tags, existing links or the path of a URL', () => {
    expect(linkPaths('<a href="/w/job/a.rs">/w/job/a.rs</a>', wd, href)).toBe('<a href="/w/job/a.rs">/w/job/a.rs</a>');
    expect(linkPaths('<p>https://x.io/w/job/a.rs</p>', wd, href)).toBe('<p>https://x.io/w/job/a.rs</p>');
  });
  it('does not take the closing parenthesis or a final dot', () => {
    expect(linkPaths('<p>(/w/job/a.rs).</p>', wd, href)).toContain('>/w/job/a.rs</a>).');
  });
});

describe('linkPaths on a device (#260 R3)', () => {
  const wd = '/w/job/';
  const link = (p: string) => deviceLink(p, wd);
  it('links Markdown files to the viewer by their ./ path', () => {
    expect(linkPaths('<p>see /w/job/doc/a.md</p>', wd, link)).toBe(
      '<p>see <a href="#" data-md="./doc/a.md">/w/job/doc/a.md</a></p>',
    );
    expect(deviceLink('/w/job/README.MARKDOWN', wd)?.md).toBe('./README.MARKDOWN');
  });
  it('leaves other files and paths outside the worktree as text', () => {
    for (const t of ['/w/job/src/a.rs', '/w/job/a.md.rs', '/etc/a.md', '/w/jobs/a.md']) {
      expect(linkPaths(`<p>${t}</p>`, wd, link)).toBe(`<p>${t}</p>`);
    }
  });
});

describe('cards (R23)', () => {
  const perm = (extra: object = {}) =>
    ev({ kind: 'permission', id: 'p1', tool: 'Bash', summary: 'ls', options: ['allow', 'allow-always', 'deny'], state: { state: 'waiting' }, ...extra } as ChatBody);
  const question = (answerable: boolean, extra: object = {}) =>
    ev({
      kind: 'question', id: 'q1', answerable, state: { state: 'waiting' },
      questions: [{ question: 'Which?', header: 'Pick', multiSelect: false, options: [{ label: 'A', description: '' }, { label: 'B', description: '' }] }],
      ...extra,
    } as ChatBody);

  it('offers one button per option while a permission waits', () => {
    const c = cardFromEvent(perm())!;
    expect(cardButtons(c)).toEqual([
      { label: 'Allow', value: 'allow' }, { label: 'Always allow', value: 'allow-always' }, { label: 'Deny', value: 'deny' },
    ]);
    expect(cardNote(c)).toBeNull();
  });
  it('offers the question options by index only when answerable', () => {
    expect(cardButtons(cardFromEvent(question(true))!)).toEqual([{ label: 'A', value: 0 }, { label: 'B', value: 1 }]);
    const c = cardFromEvent(question(false))!;
    expect(cardButtons(c)).toEqual([]);
    expect(cardNote(c)).toBe('Answer in the terminal.');
  });
  it('has no buttons once resolved and says how it ended', () => {
    const a = cardFromEvent(perm({ state: { state: 'answered', answer: 'allow', from: 'inbox' } }))!;
    expect(cardButtons(a)).toEqual([]);
    expect(cardNote(a)).toBe('allow · in the Inbox');
    expect(cardNote(cardFromEvent(perm({ state: { state: 'timed-out' } }))!)).toContain('No answer in time');
    expect(cardNote(cardFromEvent(question(true, { state: { state: 'in-terminal' } }))!)).toBe('Answered in the terminal');
  });
  it('reads the JSON the daemon writes (#256: state is nested)', () => {
    const line = (s: string) => JSON.parse(s) as ChatEvent;
    const waiting = cardFromEvent(
      line('{"seq":1,"at":5,"kind":"permission","id":"p1","tool":"Bash","summary":"Bash: ls","options":["allow","deny"],"state":{"state":"waiting"}}'),
    )!;
    expect(cardButtons(waiting)).toEqual([{ label: 'Allow', value: 'allow' }, { label: 'Deny', value: 'deny' }]);
    expect(cardNote(waiting)).toBeNull();
    const q = cardFromEvent(
      line('{"seq":2,"at":6,"kind":"question","id":"q1","answerable":true,"questions":[{"question":"Which?","header":"Pick","multiSelect":false,"options":[{"label":"A","description":""}]}],"state":{"state":"waiting"}}'),
    )!;
    expect(cardButtons(q)).toEqual([{ label: 'A', value: 0 }]);
    const done = cardFromEvent(
      line('{"seq":3,"at":7,"kind":"permission","id":"p1","tool":"Bash","summary":"Bash: ls","options":["allow","deny"],"state":{"state":"answered","answer":"allow","from":"chat"}}'),
    )!;
    expect(cardButtons(done)).toEqual([]);
    expect(cardNote(done)).toBe('allow · in the chat');
  });
  it('takes several questions or a multi-select as a form (R7, R8)', () => {
    const q = (multiSelect: boolean) => ({ question: 'Which?', header: 'Pick', multiSelect, options: [{ label: 'A', description: '' }, { label: 'B', description: '' }] });
    const card = (questions: ReturnType<typeof q>[], extra: object = {}) => cardFromEvent(question(true, { questions, ...extra }))!;
    expect(cardForm(card([q(false)]))).toBeNull();
    expect(cardForm(card([q(true)]))).toHaveLength(1);
    expect(cardButtons(card([q(true)]))).toEqual([]);
    expect(cardForm(card([q(false), q(true)]))).toHaveLength(2);
    expect(cardButtons(card([q(false), q(true)]))).toEqual([]);
    expect(cardForm(card([q(true)], { answerable: false }))).toBeNull();
    expect(cardForm(card([q(true)], { state: { state: 'in-terminal' } }))).toBeNull();
    expect(cardForm(cardFromEvent(perm())!)).toBeNull();
  });
  it('composes one list of options per question', () => {
    const qs = [false, true].map((multiSelect) => ({ question: 'Which?', header: '', multiSelect, options: [] }));
    expect(formAnswers([], qs)).toBeNull();
    let picks = togglePick([], qs, 0, 1);
    picks = togglePick(picks, qs, 0, 0); // single-select: replaces
    expect(formAnswers(picks, qs)).toBeNull();
    picks = togglePick(togglePick(picks, qs, 1, 2), qs, 1, 0); // multi: adds, in option order
    expect(formAnswers(picks, qs)).toEqual([[0], [0, 2]]);
    picks = togglePick(togglePick(picks, qs, 1, 0), qs, 1, 2); // and removes
    expect(formAnswers(picks, qs)).toBeNull();
  });
  it('builds a waiting card from Job.waiting', () => {
    const c = cardFromWaiting({ id: 'p2', kind: 'permission', since: 1, tool: 'Edit', summary: 'a.rs', options: ['allow', 'deny'], answerable: true });
    expect(c).toMatchObject({ title: 'Edit', text: 'a.rs' });
    expect(cardButtons(c).map((b) => b.value)).toEqual(['allow', 'deny']);
    const q = cardFromWaiting({ id: 'q2', kind: 'question', since: 1, summary: 'Which?', answerable: false, questions: [] });
    expect(cardNote(q)).toBe('Answer in the terminal.');
  });
  it('is not a card for other events', () => {
    expect(cardFromEvent(ev({ kind: 'assistant', text: 'x' }))).toBeNull();
  });
});
