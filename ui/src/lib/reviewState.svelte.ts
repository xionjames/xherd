// The findings of `review.md` and the user's fix/skip choices, per job: the
// findings table sets the choices and the "Your call" band acts on them.
import { get } from './api';
import type { Job, Finding } from './types';
import type { Choices } from './review';

interface Review {
  findings: Finding[];
  error: string | null;
  /** The `findingsKey` that `findings` and `error` answer; '' before the first load. */
  loaded: string;
  choices: Choices;
}

export const reviews = $state<Record<string, Review>>({});

/** Changes when `review.md` or the tasks that fix its findings do. */
export function findingsKey(job: Job): string {
  const files = job.gate?.kind === 'docs' ? job.gate.files.map((f) => f.sha256).join() : '';
  return `${files}|${(job.tasks ?? []).map((t) => t.status).join()}`;
}

// The last key asked per job, so a late answer to an older one is dropped.
const asked: Record<string, string> = {};

export async function loadFindings(id: string, key: string) {
  asked[id] = key;
  let findings: Finding[] = [];
  let error: string | null = null;
  try {
    const r = await get<{ findings: Finding[]; error?: string }>(`/jobs/${id}/findings`);
    findings = r.findings;
    error = r.error ?? null;
  } catch (e) {
    error = e instanceof Error ? e.message : String(e);
  }
  if (asked[id] !== key) return;
  reviews[id] = { findings, error, loaded: key, choices: reviews[id]?.choices ?? {} };
}

export function choose(id: string, finding: string, choice: Choices[string]) {
  const r = reviews[id];
  if (r) r.choices[finding] = choice;
}

export function clearChoices(id: string) {
  const r = reviews[id];
  if (r) r.choices = {};
}
