// Pure helpers of the chat view (#202): the log folded into the list the page
// draws, the Chat / Terminal choice, the slash menu and path links.

import { pathUnder } from './termLinks';
import type { AnsweredFrom, ChatEvent, ChatQuestion, JobView, PermOption, PlanItem, Resolution, Waiting } from './types';

/** An event the list shows; `xherd` marks a message the flow typed, not the person. */
export type Item = ChatEvent & { xherd?: boolean };

/** Who an agent message is from: its session's saved agent, when it had one. */
export const agentLabel = (e: ChatEvent) => e.agent ?? 'Agent';

/** A slash command as Claude Code records it: the whole message is these tags,
 * with the message tag before or after the name. */
const COMMAND =
  /^\s*(?:<command-message>[^<]*<\/command-message>\s*)?<command-name>([^<]*)<\/command-name>\s*(?:<command-message>[^<]*<\/command-message>\s*)?(?:<command-args>([\s\S]*)<\/command-args>\s*)?$/;

/** A recorded slash command as `/name args`; any other text unchanged. */
function commandText(text: string): string {
  const m = COMMAND.exec(text);
  return m ? `${m[1]} ${m[2] ?? ''}`.trim() : text;
}

/** The log as the page draws it: one item per tool / permission / question
 * id (the latest event, at the place the id first appeared), the latest plan
 * apart, live status and unknown lines left out. */
export function fold(events: ChatEvent[]): { items: Item[]; plan: PlanItem[] | null } {
  const items: Item[] = [];
  const at = new Map<string, number>();
  let plan: PlanItem[] | null = null;
  for (const e of events) {
    if (e.kind === 'plan') {
      plan = e.items;
      continue;
    }
    if (e.kind === 'status' || e.kind === 'unknown') continue;
    const item: Item = e.kind === 'user' ? { ...e, text: commandText(e.text), ...(e.source === 'xherd' && { xherd: true }) } : e;
    if (e.kind === 'tool' || e.kind === 'permission' || e.kind === 'question') {
      const key = `${e.kind}:${e.id}`;
      const i = at.get(key);
      if (i !== undefined) {
        items[i] = item;
        continue;
      }
      at.set(key, items.length);
    }
    items.push(item);
  }
  return { items, plan };
}

export type ToolItem = Extract<Item, { kind: 'tool' }>;
export type Row = Exclude<Item, ToolItem> | { kind: 'tools'; id: string; calls: ToolItem[] };

/** Consecutive tool calls as one row; its id is the first call's, so it stays
 * the same while the run grows. */
export function groupTools(items: Item[]): Row[] {
  const rows: Row[] = [];
  for (const e of items) {
    const prev = rows[rows.length - 1];
    if (e.kind !== 'tool') rows.push(e);
    else if (prev?.kind === 'tools') prev.calls.push(e);
    else rows.push({ kind: 'tools', id: e.id, calls: [e] });
  }
  return rows;
}

/** The line a group of calls folds into. */
export function toolsLabel(calls: ToolItem[]): string {
  const running = calls.some((c) => c.status === 'running');
  const failed = calls.filter((c) => c.status === 'error').length;
  const label = `${running ? 'Running' : 'Ran'} ${calls.length} command${calls.length === 1 ? '' : 's'}`;
  return failed ? `${label} · ${failed} failed` : label;
}

/** The tool the agent is running now, for the "working…" line. */
export function runningTool(items: Item[]): string | null {
  for (let i = items.length - 1; i >= 0; i--) {
    const e = items[i];
    if (e.kind === 'tool' && e.status === 'running') return e.summary;
  }
  return null;
}

const ANSWERED_FROM: Record<AnsweredFrom, string> = {
  chat: 'in the chat', inbox: 'in the Inbox', terminal: 'in the terminal', cli: 'from the CLI',
};

/** What a resolved card says; null while it waits. */
export function resolutionText(r: Resolution): string | null {
  switch (r.state) {
    case 'waiting': return null;
    case 'answered': return `${r.answer} · ${ANSWERED_FROM[r.from]}`;
    case 'in-terminal': return 'Answered in the terminal';
    case 'timed-out': return 'No answer in time: answer in the terminal';
    case 'lost': return 'Lost when xherd restarted: answer in the terminal';
    case 'session-ended': return 'The session ended before an answer';
  }
}

const key = (jobId: string) => `xherd.view.${jobId}`;

/** The view a job opens on: its own choice in this browser, else the config's
 * `ui.jobView`; always the terminal for a runtime without chat. */
export function jobView(jobId: string, hasChat: boolean, configView: unknown): JobView {
  if (!hasChat) return 'terminal';
  try {
    const v = localStorage.getItem(key(jobId));
    if (v === 'chat' || v === 'terminal') return v;
  } catch { /* storage blocked */ }
  return configView === 'chat' ? 'chat' : 'terminal';
}

export function saveJobView(jobId: string, view: JobView): void {
  try { localStorage.setItem(key(jobId), view); } catch { /* storage blocked */ }
}

/** Slash commands that start with what was typed (`/` + prefix, no space yet);
 * empty once the text has a space or does not start with `/`. */
export function slashMatches(input: string, commands: string[]): string[] {
  if (!input.startsWith('/') || /\s/.test(input)) return [];
  const p = input.toLowerCase();
  return commands.filter((c) => c.toLowerCase().startsWith(p));
}

const PATH = /(^|[\s"'(\[])(\/[\w@+.\-/]*[\w@+\-/])/g;

/** How `linkPaths` links a path: a download, or (on a device, #260 R3) a link
 * the chat opens in its Markdown viewer (`md`: the path as `./<rel>`). */
export interface PathLink {
  href: string;
  download: boolean;
  md?: string;
}

const esc = (s: string) => s.replace(/&/g, '&amp;').replace(/"/g, '&quot;');

/** Links the absolute paths under `workdir` in rendered HTML (R9). Only text
 * outside tags and outside existing links is touched; `link` builds the link
 * from the clean path, or returns `null` to leave the path as text. */
export function linkPaths(html: string, workdir: string, link: (path: string) => PathLink | null): string {
  let inLink = 0;
  return html
    .split(/(<[^>]*>)/)
    .map((part) => {
      if (part.startsWith('<')) {
        if (/^<a[\s>]/i.test(part)) inLink++;
        else if (/^<\/a\s*>/i.test(part)) inLink = Math.max(0, inLink - 1);
        return part;
      }
      if (inLink) return part;
      return part.replace(PATH, (whole, lead: string, p: string) => {
        const clean = pathUnder(workdir, p);
        const l = clean ? link(clean) : null;
        if (!l) return whole;
        const extra = (l.download ? ' download' : '') + (l.md ? ` data-md="${esc(l.md)}"` : '');
        return `${lead}<a href="${esc(l.href)}"${extra}>${p}</a>`;
      });
    })
    .join('');
}

/** A device's link for a clean path under `workdir` (#260 R3): Markdown files
 * open in the chat's viewer, read as `./<rel>`; any other file is not linked. */
export function deviceLink(path: string, workdir: string): PathLink | null {
  if (!/\.(md|markdown)$/i.test(path)) return null;
  const segs = workdir.split('/').filter((s) => s && s !== '.');
  const base = segs.length ? `/${segs.join('/')}/` : '/';
  if (!path.startsWith(base)) return null;
  return { href: '#', download: false, md: `./${path.slice(base.length)}` };
}

/** What `WaitingCard` draws: a permission or a question with how it stands. */
export interface Card {
  kind: 'permission' | 'question';
  id: string;
  /** A permission's tool, or a question's header. */
  title: string;
  /** A permission's one-line summary, or a question's text. */
  text: string;
  options: PermOption[];
  questions: ChatQuestion[];
  /** Whether it can be answered here: buttons, or the form of `cardForm`. */
  answerable: boolean;
  res: Resolution;
}

export function cardFromEvent(e: ChatEvent): Card | null {
  if (e.kind === 'permission') {
    return { kind: 'permission', id: e.id, title: e.tool, text: e.summary, options: e.options, questions: [], answerable: true, res: e.state };
  }
  if (e.kind === 'question') {
    const q = e.questions[0];
    return { kind: 'question', id: e.id, title: q?.header || 'Question', text: q?.question ?? '', options: [], questions: e.questions, answerable: e.answerable, res: e.state };
  }
  return null;
}

/** A card for what `Job.waiting` lists: always waiting. */
export function cardFromWaiting(w: Waiting): Card {
  const q = w.questions?.[0];
  return w.kind === 'permission'
    ? { kind: 'permission', id: w.id, title: w.tool ?? 'Tool', text: w.summary, options: w.options ?? [], questions: [], answerable: true, res: { state: 'waiting' } }
    : { kind: 'question', id: w.id, title: q?.header || 'Question', text: q?.question ?? w.summary, options: [], questions: w.questions ?? [], answerable: w.answerable, res: { state: 'waiting' } };
}

export const PERM_LABEL: Record<PermOption, string> = { allow: 'Allow', 'allow-always': 'Always allow', deny: 'Deny' };

/** The buttons of a card: one per option while it waits, none after.
 * `value` is what the route takes (the answer, or the 0-based option). */
export function cardButtons(c: Card): { label: string; value: PermOption | number }[] {
  if (c.res.state !== 'waiting' || !c.answerable) return [];
  if (c.kind === 'permission') return c.options.map((o) => ({ label: PERM_LABEL[o], value: o }));
  if (cardForm(c)) return [];
  return (c.questions[0]?.options ?? []).map((o, i) => ({ label: o.label, value: i }));
}

/** The questions of a waiting card that takes toggles and one Send button:
 * several questions, or a multi-select. Else null: a lone single-select keeps
 * one click. */
export function cardForm(c: Card): ChatQuestion[] | null {
  if (c.res.state !== 'waiting' || !c.answerable || c.kind !== 'question') return null;
  return c.questions.length > 1 || c.questions[0]?.multiSelect ? c.questions : null;
}

/** `picks` (chosen options per question) after a click on option `o` of question `q`. */
export function togglePick(picks: number[][], questions: ChatQuestion[], q: number, o: number): number[][] {
  const next = questions.map((_, i) => picks[i] ?? []);
  if (!questions[q].multiSelect) next[q] = [o];
  else next[q] = next[q].includes(o) ? next[q].filter((p) => p !== o) : [...next[q], o].sort((a, b) => a - b);
  return next;
}

/** The route's `answers`; null while a question has no option chosen. */
export function formAnswers(picks: number[][], questions: ChatQuestion[]): number[][] | null {
  return questions.every((_, i) => picks[i]?.length) ? questions.map((_, i) => picks[i]) : null;
}

/** The line under a waiting card that cannot be answered here. */
export function cardNote(c: Card): string | null {
  if (c.res.state === 'waiting' && !c.answerable) return 'Answer in the terminal.';
  return resolutionText(c.res);
}
