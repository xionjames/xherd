import { describe, expect, it } from 'vitest';
import { runtimeLabel } from './runtimes';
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
