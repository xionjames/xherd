// Answering choices written as text (R-518): which option was picked for each
// question, and the one message that says so.
import type { TextQuestion } from './types';

/** The picked option of each question, by question index. */
export type Picks = Record<number, number>;

/** Changes when the job or its questions do: picks never carry over. The job
 * object is replaced on every update, so compare contents, not references. */
export const choicesKey = (jobId: string, choices: TextQuestion[]) => `${jobId}|${JSON.stringify(choices)}`;

/** The message for the picks, on one line so no runtime reads a newline as
 * Enter; `null` until every question has a pick. It starts with a marker or a
 * fixed prefix, never a question's text: a leading `!` or `/` is a command. */
export function choiceMessage(choices: TextQuestion[], picks: Picks): string | null {
  const parts: string[] = [];
  for (const [i, q] of choices.entries()) {
    const o = q.options[picks[i]];
    if (!o) return null;
    const answer = `${o.marker} ${o.text}`;
    parts.push(choices.length > 1 ? `${q.question} → ${answer}` : answer);
  }
  if (!parts.length) return null;
  return `${choices.length > 1 ? 'My choices: ' : ''}${parts.join('; ')}`;
}
