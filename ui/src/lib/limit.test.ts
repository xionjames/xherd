import { describe, expect, it } from 'vitest';
import { limitMovedText, limitWaitText } from './limit';

const NOW = Date.UTC(2026, 0, 1, 12, 0, 0);

describe('limitWaitText', () => {
  it('names the runtime and the reset time the banner gave', () => {
    const t = limitWaitText({ runtime: 'claude-code', retryAt: NOW + 90 * 60_000, resetFromBanner: true }, NOW);
    expect(t).toBe('claude-code hit its usage limit. It resumes on its own in 1h 30m, when the limit resets.');
  });

  it('says the time is a guess when the banner gave none', () => {
    const t = limitWaitText({ runtime: 'codex', retryAt: NOW + 30 * 60_000, resetFromBanner: false }, NOW);
    expect(t).toBe('codex hit its usage limit. It tries again in 30m (no reset time was shown).');
  });

  it('says so when the retry time has come', () => {
    expect(limitWaitText({ runtime: 'codex', retryAt: NOW - 1000, resetFromBanner: false }, NOW)).toBe(
      'codex hit its usage limit. It tries again now.',
    );
  });
});

describe('limitMovedText', () => {
  it('says where the job moved', () => {
    expect(limitMovedText({ from: 'claude-code', to: 'opencode', at: NOW })).toBe(
      'claude-code hit its usage limit, so the job moved to opencode.',
    );
  });
});
