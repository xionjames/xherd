import { describe, expect, it } from 'vitest';
import { experimentalMark, runtimeLabel } from './runtimes';
import type { PluginInfo } from './types';

const plugin = (more: Partial<PluginInfo>) => ({ name: 'codex', ...more }) as PluginInfo;

describe('runtimeLabel', () => {
  it('uses the label, else the name', () => {
    expect(runtimeLabel(plugin({ label: 'Codex' }))).toBe('Codex');
    expect(runtimeLabel(plugin({}))).toBe('codex');
  });
  it('marks an experimental runtime', () => {
    expect(runtimeLabel(plugin({ label: 'Codex', experimental: true }))).toBe('Codex (experimental)');
  });
});

describe('experimentalMark', () => {
  it('marks by name, switched off too', () => {
    const list = [plugin({ experimental: true, enabled: false })];
    expect(experimentalMark(list, 'codex')).toBe(' (experimental)');
    expect(experimentalMark(list, 'opencode')).toBe('');
    expect(experimentalMark(undefined, 'codex')).toBe('');
  });
});
