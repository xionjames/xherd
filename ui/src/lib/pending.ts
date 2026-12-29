// What the user has written but not sent at a docs or commit gate, and the one
// decision button of the band that follows it.
import type { ReviewDecision } from './review';

/** One inline comment. `ref` (`path:line`) and `quote` are fixed when the comment is saved. */
export interface Item { scope: 'doc' | 'diff'; path: string; key: string; text: string; quote: string; ref?: string }

export interface Pending {
  items: Record<string, Item>;
  answers: Record<string, string>;
}

const filled = (i: Item) => i.text.trim() !== '';
const answered = (p: Pending, asked: string[]) => asked.filter((q) => p.answers[q]?.trim());

/** Comments with text (a draft counts) plus answers to the questions the gate asks now. */
export const pendingCount = (p: Pending, asked: string[]) =>
  Object.values(p.items).filter(filled).length + answered(p, asked).length;

export interface BandButton {
  kind: 'fix' | 'comments' | 'changes' | 'answer' | 'approve' | 'continue';
  label: string;
  line: string;
}

const plural = (n: number) => `${n} comment${n === 1 ? '' : 's'}`;

/**
 * The band's one button: findings on fix, else pending comments, else a typed
 * note, else the gate's open questions, else its approval. While anything is
 * pending or unanswered it never approves (R-105a).
 */
export function bandButton({ count, note, approveLabel, review, open = 0 }: {
  count: number;
  note: string;
  approveLabel: string;
  review?: ReviewDecision;
  open?: number;
}): BandButton {
  const hasNote = note.trim() !== '';
  const withNote = hasNote ? ' and your note' : '';
  if (review?.action === 'fix') {
    const extra = count ? ` Also sends ${plural(count)}${withNote}.` : hasNote ? ' Also sends your note.' : '';
    return { kind: 'fix', label: review.label, line: `${review.line}${extra}` };
  }
  if (count) {
    return {
      kind: 'comments',
      label: `Send ${plural(count)}`,
      line: `Sends ${plural(count)}${withNote} to the agent; you come back to this gate when it has changed things.`,
    };
  }
  if (hasNote) {
    return { kind: 'changes', label: 'Request changes', line: 'Sends your note to the agent; you come back to this gate when it has changed things.' };
  }
  if (open) return { kind: 'answer', label: `Answer ${open} open question${open === 1 ? '' : 's'}`, line: '' };
  if (review) return { kind: 'continue', label: review.label, line: review.line };
  return { kind: 'approve', label: approveLabel, line: '' };
}

const section = (title: string, parts: string[]) => (parts.length ? [`${title}\n\n${parts.join('\n\n')}`] : []);

/** The change request: the note, then the comments on the documents, then those on the diff. */
export function changeRequest(p: Pending, asked: string[], note: string): string {
  const items = Object.values(p.items).filter(filled);
  const text = (i: Item) => `${i.ref ?? i.path}\n> ${i.quote}\n${i.text}`;
  return [
    ...(note.trim() ? [note.trim()] : []),
    ...section('Review comments on the documents:', [
      ...answered(p, asked).map((q) => `Q: ${q}\nA: ${p.answers[q].trim()}`),
      ...items.filter((i) => i.scope === 'doc').map(text),
    ]),
    ...section('Review comments on the diff:', items.filter((i) => i.scope === 'diff').map(text)),
  ].join('\n\n');
}
