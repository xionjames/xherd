import { describe, expect, it } from 'vitest';
import { bandText, committable, defaultSubject, groupByStatus } from './changes';
import type { YourChange } from './types';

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

  it('words the band', () => {
    expect(bandText(1)).toBe('1 file changed outside xherd');
    expect(bandText(4)).toBe('4 files changed outside xherd');
  });
});
