// Models per runtime (issue #112). Whether a runtime takes a model is in
// `/state`; its suggestions (a fixed list, or what its list command prints)
// come from `GET /runtimes/{name}/models`. Names stay free text.
import { get, providerModels } from './api';
import type { ModelSuggestion, PluginInfo, ProviderConnection, ProviderPreset, Tier } from './types';

export const canChooseModel = (plugins: PluginInfo[] | undefined, runtime: string): boolean =>
  !!plugins?.find((p) => p.name === runtime && p.kind === 'runtime')?.chooseModel;

/** The model an agent's tier gives on `runtime`: Settings' (`runtimeTierModels`),
 *  else the runtime's own; empty when neither names one. Mirrors the daemon. */
export function tierModel(plugins: PluginInfo[] | undefined, config: Record<string, unknown> | undefined, runtime: string, tier: Tier): string {
  const set = config?.runtimeTierModels as Record<string, Partial<Record<Tier, string>>> | undefined;
  return set?.[runtime]?.[tier] || plugins?.find((p) => p.name === runtime && p.kind === 'runtime')?.tierModels?.[tier] || '';
}

/** The model a new job will start with, for the form's summary; empty = the
 *  runtime's own, or one the form cannot tell. Mirrors the daemon's order:
 *  typed, the agent's, its tier's, the profile's, Settings'. A provider
 *  connection skips the tier; whether Settings' default connection serves
 *  `runtime` is not known here, so it skips the tier too. An ACP job runs
 *  without the built-in agents. */
export function jobModel(o: {
  plugins: PluginInfo[] | undefined; config: Record<string, unknown> | undefined; runtime: string; typed: string; driver?: string;
  agent?: { models?: Record<string, string>; tier?: Tier; provider?: string; source?: string };
  profile?: { models?: Record<string, string>; provider?: string };
}): string {
  const { profile, config, runtime } = o;
  const agent = o.driver === 'acp' && o.agent?.source === 'xherd' ? undefined : o.agent;
  const tiered = agent && !agent.provider && !profile?.provider && !config?.defaultProvider;
  return o.typed.trim() || agent?.models?.[runtime]
    || (tiered ? tierModel(o.plugins, config, runtime, agent.tier ?? 'medium') : '')
    || profile?.models?.[runtime] || (config?.runtimeModels as Record<string, string> | undefined)?.[runtime] || '';
}

/** Same rule as the daemon (`xherd_core::model::clean`): it goes on a command line. */
export const validModel = (m: string): boolean => {
  const t = m.trim();
  return t === '' || (t.length <= 100 && !t.startsWith('-') && /^[A-Za-z0-9._:/@\-[\]]+$/.test(t));
};

/** The connections that can serve `runtime`: their plugin declares what it does for it (R9, R11). */
export const compatibleProviders = (conns: ProviderConnection[], presets: ProviderPreset[], runtime: string): ProviderConnection[] =>
  conns.filter((c) => presets.find((p) => p.name === c.provider)?.runtimes[runtime]);

/** What a connection's plugin says about `runtime`: its model names (which replace the runtime's suggestions) and its notes. */
export function providerRuntime(conns: ProviderConnection[], presets: ProviderPreset[], name: string, runtime: string): { models: ModelSuggestion[]; notes: string } | undefined {
  const conn = conns.find((c) => c.name === name);
  const r = presets.find((p) => p.name === conn?.provider)?.runtimes[runtime];
  return r ? { models: r.models.map((id) => ({ id })), notes: r.notes } : undefined;
}

/** What an option shows: the label (else the id) and the tier. */
export const modelText = (s: ModelSuggestion): string =>
  [s.label || s.id, s.tier].filter(Boolean).join(' · ');

export type ModelList = { choose: boolean; models: ModelSuggestion[]; error?: string };

// One request per runtime while the page is open (a list command may be slow);
// a failed one is asked again next time.
const lists = new Map<string, Promise<ModelList>>();
export function modelList(runtime: string): Promise<ModelList> {
  let p = lists.get(runtime);
  if (!p) {
    p = get<ModelList>(`/runtimes/${encodeURIComponent(runtime)}/models`);
    lists.set(runtime, p);
    p.then((l) => { if (l.error) lists.delete(runtime); }, () => lists.delete(runtime));
  }
  return p;
}

/** A connection's model names for a runtime; `why` says why there are none (R-1524). */
export type ConnectionModels = { models: ModelSuggestion[]; why: string };

// One request per loaded connection and runtime: a reload of the connections asks again, and
// so does a failed one.
const connLists = new WeakMap<ProviderConnection, Map<string, Promise<ConnectionModels>>>();
export function connectionModels(conn: ProviderConnection, runtime: string): Promise<ConnectionModels> {
  const lists = connLists.get(conn) ?? new Map<string, Promise<ConnectionModels>>();
  connLists.set(conn, lists);
  let p = lists.get(runtime);
  if (!p) {
    p = providerModels(conn.name, runtime).then(
      (a) => {
        if (a.status !== 'ok') lists.delete(runtime);
        const models = a.status === 'ok' ? a.models.map((id) => ({ id })) : [];
        return { models, why: models.length ? '' : a.status === 'ok' ? 'the provider lists no usable model' : a.message };
      },
      (e: unknown) => {
        lists.delete(runtime);
        return { models: [], why: e instanceof Error ? e.message : String(e) };
      },
    );
    lists.set(runtime, p);
  }
  return p;
}
