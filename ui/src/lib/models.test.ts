import { describe, expect, it, vi } from 'vitest';
import { providerModels } from './api';
import { canChooseModel, connectionModels, jobModel, modelText, tierModel, validModel } from './models';
import type { PluginInfo, ProviderConnection, ProviderModels } from './types';

vi.mock('./api', () => ({ get: vi.fn(), providerModels: vi.fn() }));

describe('models', () => {
  it('accepts the names the daemon accepts', () => {
    for (const ok of ['', ' sonnet ', 'opencode/big-pickle', 'claude-opus-5-5[1m]', 'm@2025', 'gpt-5.1:high']) expect(validModel(ok)).toBe(true);
    for (const bad of ['--x', 'a b', 'x;y', '$(x)', 'm'.repeat(101)]) expect(validModel(bad)).toBe(false);
  });
  it('knows which runtimes can choose a model', () => {
    const p = (name: string, kind: string, chooseModel?: boolean) =>
      ({ name, kind, chooseModel, version: '1', builtin: true, settings: [], enabled: true, login: false }) as PluginInfo;
    const plugins = [p('claude-code', 'runtime', true), p('old', 'runtime', false), p('github', 'host', true)];
    expect(canChooseModel(plugins, 'claude-code')).toBe(true);
    expect(canChooseModel(plugins, 'old')).toBe(false);
    expect(canChooseModel(plugins, 'github')).toBe(false);
    expect(canChooseModel(plugins, 'missing')).toBe(false);
  });
  it('shows the label, else the id, with the tier', () => {
    expect(modelText({ id: 'opus', label: 'Opus (latest)', tier: 'high' })).toBe('Opus (latest) · high');
    expect(modelText({ id: 'opencode/big-pickle' })).toBe('opencode/big-pickle');
    expect(modelText({ id: 'x', tier: 'low' })).toBe('x · low');
  });
  it("gives a tier's model: Settings' over the runtime's own", () => {
    const plugins = [{ name: 'claude-code', kind: 'runtime', tierModels: { high: 'opus', low: 'haiku' } } as unknown as PluginInfo];
    const config = { runtimeTierModels: { 'claude-code': { high: 'mine' } } };
    expect(tierModel(plugins, config, 'claude-code', 'high')).toBe('mine');
    expect(tierModel(plugins, config, 'claude-code', 'low')).toBe('haiku');
    expect(tierModel(plugins, undefined, 'claude-code', 'medium')).toBe('');
    expect(tierModel(plugins, config, 'codex', 'high')).toBe('');
  });
  it("gives a new job's model: typed, agent's, tier's, profile's, Settings'; no tier under a provider", () => {
    const plugins = [{ name: 'claude-code', kind: 'runtime', tierModels: { medium: 'sonnet', low: 'haiku' } } as unknown as PluginInfo];
    const base = { plugins, config: { runtimeModels: { 'claude-code': 'set' } }, runtime: 'claude-code', typed: '' };
    const profile = { models: { 'claude-code': 'prof' } };
    const agent = { tier: 'low' as const };
    expect(jobModel({ ...base, typed: ' mine ', agent })).toBe('mine');
    expect(jobModel({ ...base, agent: { ...agent, models: { 'claude-code': 'own' } } })).toBe('own');
    expect(jobModel({ ...base, agent, profile })).toBe('haiku');
    expect(jobModel({ ...base, agent: {} })).toBe('sonnet');
    expect(jobModel({ ...base, profile })).toBe('prof');
    expect(jobModel({ ...base })).toBe('set');
    expect(jobModel({ ...base, agent: { ...agent, provider: 'or' } })).toBe('set');
    expect(jobModel({ ...base, agent, profile: { provider: 'or' } })).toBe('set');
    expect(jobModel({ ...base, agent, config: { defaultProvider: 'or' } })).toBe('');
    const builtin = { ...agent, source: 'xherd' };
    expect(jobModel({ ...base, agent: builtin })).toBe('haiku');
    expect(jobModel({ ...base, agent: builtin, driver: 'acp' })).toBe('set');
    expect(jobModel({ ...base, agent, driver: 'acp' })).toBe('haiku');
  });
  it("suggests a connection's models, asked once per runtime", async () => {
    const ask = vi.mocked(providerModels).mockReset();
    ask.mockResolvedValue({ status: 'ok', models: ['openrouter/a/b'], dropped: 0, message: 'fine' });
    const conn = { name: 'or' } as ProviderConnection;
    const want = { models: [{ id: 'openrouter/a/b' }], why: '' };
    expect(await connectionModels(conn, 'opencode')).toEqual(want);
    expect(await connectionModels(conn, 'opencode')).toEqual(want);
    expect(ask.mock.calls).toEqual([['or', 'opencode']]);
  });
  it('says why there are no suggestions, and asks again after a failure', async () => {
    const ask = vi.mocked(providerModels).mockReset();
    const conn = { name: 'lab' } as ProviderConnection;
    const answer = (status: ProviderModels['status'], message: string): ProviderModels => ({ status, models: [], dropped: 0, message });
    ask.mockResolvedValueOnce(answer('key-refused', 'the key was refused (HTTP 401)'));
    expect(await connectionModels(conn, 'codex')).toEqual({ models: [], why: 'the key was refused (HTTP 401)' });
    ask.mockRejectedValueOnce(new Error('lab lacks a required value'));
    expect(await connectionModels(conn, 'codex')).toEqual({ models: [], why: 'lab lacks a required value' });
    ask.mockResolvedValueOnce(answer('ok', 'fine'));
    expect(await connectionModels(conn, 'codex')).toEqual({ models: [], why: 'the provider lists no usable model' });
    expect(ask).toHaveBeenCalledTimes(3);
  });
});
