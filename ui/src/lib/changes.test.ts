import { describe, expect, it } from 'vitest';
import { bandText, changedOutside, committable, defaultSubject, groupByStatus, offersCommitFirst } from './changes';
import type { Job, Role, YourChange } from './types';

const f = (path: string, status: YourChange['status'] = 'modified'): YourChange => ({ path, status, new: false });

describe('your changes', () => {
  it('offers a subject naming one file, else the count', () => {
    expect(defaultSubject([f('art/my logo.svg')])).toBe('Update art/my logo.svg');
    expect(defaultSubject([f('a'), f('b'), f('c')])).toBe('Update 3 files');
    expect(defaultSubject([])).toBe('');
  });

  it('groups by status, conflicts first, without empty groups', () => {
    const g = groupByStatus([f('d', 'deleted'), f('m'), f('a', 'added'), f('c', 'conflicted'), f('n')]);
    expect(g.map((x) => [x.label, x.files.map((y) => y.path)])).toEqual([
      ['Conflicted', ['c']],
      ['Modified', ['m', 'n']],
      ['Added', ['a']],
      ['Deleted', ['d']],
    ]);
  });

  it('never commits a conflicted file, nor one the user unticked', () => {
    const files = [f('a'), f('b'), f('c', 'conflicted')];
    expect(committable(files, { b: true }).map((x) => x.path)).toEqual(['a']);
  });

  it('offers to commit first only before approving a ship or pr gate', () => {
    const docs = (role: Role) => ({ kind: 'docs' as const, stage: role, role, files: [] });
    expect(offersCommitFirst(docs('ship'))).toBe(true);
    expect(offersCommitFirst(docs('pr'))).toBe(true);
    expect(offersCommitFirst(docs('spec'))).toBe(false);
    expect(offersCommitFirst({ kind: 'question', text: '?' } as Job['gate'])).toBe(false);
    expect(offersCommitFirst(undefined)).toBe(false);
  });

  it('says nothing changed outside while the agent is still working', () => {
    const job = (status: Job['status'], backgroundTasks?: number) => ({ status, backgroundTasks }) as Job;
    expect(changedOutside(job('running'), 3)).toBe(0);
    expect(changedOutside(job('queued'), 3)).toBe(0);
    expect(changedOutside(job('blocked'), 3)).toBe(0);
    expect(changedOutside(job('idle', 1), 3)).toBe(0);
    expect(changedOutside(job('idle'), 3)).toBe(3);
  });

  it('words the band', () => {
    expect(bandText(1)).toBe('1 file changed outside xherd');
    expect(bandText(4)).toBe('4 files changed outside xherd');
  });
});
