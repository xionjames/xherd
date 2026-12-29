// The review gate's one decision: which findings go back to the agent, and what
// the band's button does about it.
import type { Finding } from './types';

export type Choice = 'fix' | 'skip';
export type Choices = Record<string, Choice>;

/** A finding the user can still send back: not fixed and without a fix task. */
export const decidable = (f: Finding) => !f.resolved && !f.fixed?.length;

/** The user's choice, else fix for blocker and major; a `left` finding stays skipped. */
export const choiceOf = (f: Finding, choices: Choices): Choice =>
  choices[f.id] ?? (f.left || f.severity === 'minor' ? 'skip' : 'fix');

const chosen = (findings: Finding[], choices: Choices, choice: Choice) =>
  findings.filter((f) => decidable(f) && choiceOf(f, choices) === choice);

const plural = (n: number) => `${n} finding${n === 1 ? '' : 's'}`;

export interface ReviewDecision {
  action: 'fix' | 'continue';
  label: string;
  line: string;
  disabled: boolean;
  /** Major and blocker findings that continuing would leave unfixed. */
  confirm: Finding[];
}

/** "1 finding stays unfixed (1 major)", or "" when nothing stays. */
function staying(findings: Finding[]): string {
  if (!findings.length) return '';
  const serious = (['blocker', 'major'] as const)
    .map((s) => [findings.filter((f) => f.severity === s).length, s] as const)
    .filter(([n]) => n)
    .map(([n, s]) => `${n} ${s}`)
    .join(', ');
  return `${plural(findings.length)} ${findings.length === 1 ? 'stays' : 'stay'} unfixed${serious ? ` (${serious})` : ''}`;
}

/** `findings` is null while loading; `next` is the label of the stage after the review. */
export function reviewDecision({ findings, error, choices, next, fresh }: {
  findings: Finding[] | null;
  error: string | null;
  choices: Choices;
  next?: string;
  fresh: boolean;
}): ReviewDecision {
  const stage = next?.toLowerCase();
  const onward = stage ? `Continue to ${stage}` : 'Continue';
  if (error || !findings) {
    const line = error ? `The findings cannot be read: ${error}` : 'Loading the findings…';
    return { action: 'continue', label: onward, line, disabled: true, confirm: [] };
  }
  const fix = chosen(findings, choices, 'fix').length;
  const unfixed = findings.filter((f) => !f.resolved);
  if (fix) {
    const skipped = staying(chosen(findings, choices, 'skip'));
    const rest = skipped ? ` ${skipped}.` : '';
    const line = `Sends ${plural(fix)} to the agent; you come back to this gate when ${fix === 1 ? 'it is' : 'they are'} fixed.${rest}`;
    return { action: 'fix', label: `Fix ${plural(fix)}`, line, disabled: false, confirm: [] };
  }
  const left = staying(unfixed);
  const rest = left ? `; ${left}` : '';
  const what = stage ? `Starts the ${stage} step${fresh ? ' in a fresh session' : ''}` : 'Approves the review';
  return {
    action: 'continue',
    label: onward,
    line: `${what}${rest}.`,
    disabled: false,
    confirm: unfixed.filter((f) => f.severity !== 'minor'),
  };
}

/** The change request that sends the fix and skip lists, after what the user typed. */
export function fixMessage(findings: Finding[], choices: Choices, text: string): string {
  const line = (f: Finding) => `- ${f.id} (${f.severity}) ${f.title}${f.location ? ` at ${f.location}` : ''}`;
  const skip = chosen(findings, choices, 'skip');
  return [
    ...(text.trim() ? [text.trim(), ''] : []),
    'Fix these review findings. For each, add a task with `source: review` to the task list (tasks.md, or plan.md in a plan job), run `xherd tasks sync`, implement them one by one, then run `xherd stage enter review` again and update review.md:',
    ...chosen(findings, choices, 'fix').map(line),
    ...(skip.length ? ['', 'Do not fix these; leave them in review.md as left, with the reason:', ...skip.map(line)] : []),
  ].join('\n');
}
