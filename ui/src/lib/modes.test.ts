import { describe, expect, it } from 'vitest';
import { deviceModes, modes } from './modes';

describe('modes', () => {
  it('offers all only in the container', () => {
    expect(modes(false)).toEqual(['ask', 'edits', 'auto']);
    expect(modes(true)).toEqual(['ask', 'edits', 'auto', 'all']);
  });
});

describe('deviceModes', () => {
  it('never offers all, even in the container', () => {
    expect(deviceModes(true)).toEqual(['ask', 'edits', 'auto']);
    expect(deviceModes(false)).toEqual(['ask', 'edits', 'auto']);
  });
});
