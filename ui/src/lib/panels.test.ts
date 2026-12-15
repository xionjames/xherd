// @vitest-environment jsdom
import { describe, expect, it } from 'vitest';
import { agentTabs } from './panels';
import type { Job } from './types';

const ids = (j: Partial<Job>) => agentTabs({ flow: 'feature', ...j } as Job).map((t) => t.id);

describe('the Pull request tab', () => {
  it('is hidden while there is no remote and no PR', () => {
    expect(ids({ noOrigin: true })).not.toContain('pr');
  });
  it('shows with a remote, or when a PR exists', () => {
    expect(ids({})).toContain('pr');
    expect(ids({ noOrigin: true, prUrl: 'https://x/pr/1' })).toContain('pr');
  });
});
