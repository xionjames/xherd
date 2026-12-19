// Text for a job that hit its runtime's usage limit (#280). No banner text: only names and times.
import { span } from './format';
import type { LimitMove, LimitWait } from './types';

/** The Job callout while it waits for a limit to reset. */
export function limitWaitText(w: LimitWait, now = Date.now()): string {
  const head = `${w.runtime} hit its usage limit.`;
  const left = w.retryAt - now;
  if (left <= 0) return `${head} It tries again now.`;
  return w.resetFromBanner
    ? `${head} It resumes on its own in ${span(left)}, when the limit resets.`
    : `${head} It tries again in ${span(left)} (no reset time was shown).`;
}

/** The Job note after a move to the fallback runtime. */
export const limitMovedText = (m: LimitMove): string =>
  `${m.from} hit its usage limit, so the job moved to ${m.to}.`;
