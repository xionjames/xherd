import { describe, expect, it } from 'vitest';
import { choiceMessage, choicesKey } from './choices';

const store = { question: 'Which store?', options: [{ marker: 'A)', text: 'SQLite' }, { marker: 'B)', text: 'Memory' }] };
const targets = { question: 'Which targets?', options: [{ marker: '1.', text: 'Linux' }, { marker: '2.', text: 'macOS' }] };

describe('choiceMessage', () => {
  it('names the marker and text of one choice', () => {
    expect(choiceMessage([store], { 0: 1 })).toBe('B) Memory');
  });
  it('names each question when there are several', () => {
    expect(choiceMessage([store, targets], { 0: 1, 1: 0 })).toBe('My choices: Which store? → B) Memory; Which targets? → 1. Linux');
  });
  it('never starts with the text of a question', () => {
    const shell = { ...store, question: '!rm -rf build, or which?' };
    expect(choiceMessage([shell, targets], { 0: 0, 1: 0 })).toMatch(/^My choices: /);
  });
  it('is null until every question has a pick', () => {
    expect(choiceMessage([store, targets], { 1: 0 })).toBeNull();
    expect(choiceMessage([store], {})).toBeNull();
    expect(choiceMessage([store], { 0: 5 })).toBeNull();
    expect(choiceMessage([], {})).toBeNull();
  });
});

describe('choicesKey', () => {
  it('is the same for equal questions and differs by job or question', () => {
    expect(choicesKey('a', [structuredClone(store)])).toBe(choicesKey('a', [store]));
    expect(choicesKey('b', [store])).not.toBe(choicesKey('a', [store]));
    expect(choicesKey('a', [targets])).not.toBe(choicesKey('a', [store]));
  });
});
